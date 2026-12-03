use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: String,
    pub added_lines: Vec<(usize, String)>,
    pub removed_lines: Vec<(usize, String)>,
    /// Optional full file content when available (from disk or reconstructed from diff hunks).
    pub source_override: Option<String>,
    /// True when the file was deleted in the diff (`+++ /dev/null`).
    pub is_deleted: bool,
}

/// Parse a standard unified git diff (`git diff -U0`, `git diff --cached`, etc.)
/// into per-file added and removed line tuples `(1_based_line_no, line_text)`.
pub fn parse_unified_diff(raw: &str) -> Vec<FileChange> {
    let mut changes: Vec<FileChange> = Vec::new();
    let mut current: Option<FileChange> = None;
    let mut pending_old_path: Option<String> = None;
    let mut old_line: usize = 0;
    let mut new_line: usize = 0;
    let mut old_rem: usize = 0;
    let mut new_rem: usize = 0;
    let mut in_hunk = false;

    for raw_line in raw.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if in_hunk && (old_rem > 0 || new_rem > 0) {
            if line.starts_with('\\') {
                // "\ No newline at end of file" does not consume hunk lines.
                continue;
            }
            if let Some(added) = line.strip_prefix('+') {
                if let Some(file) = current.as_mut() {
                    file.added_lines.push((new_line, added.to_string()));
                }
                new_line += 1;
                new_rem = new_rem.saturating_sub(1);
                if old_rem == 0 && new_rem == 0 {
                    in_hunk = false;
                }
                continue;
            }
            if let Some(removed) = line.strip_prefix('-') {
                if let Some(file) = current.as_mut() {
                    file.removed_lines.push((old_line, removed.to_string()));
                }
                old_line += 1;
                old_rem = old_rem.saturating_sub(1);
                if old_rem == 0 && new_rem == 0 {
                    in_hunk = false;
                }
                continue;
            }
            if line.starts_with(' ') || line.is_empty() {
                old_line += 1;
                new_line += 1;
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
                if old_rem == 0 && new_rem == 0 {
                    in_hunk = false;
                }
                continue;
            }
            // Unexpected non-hunk line terminates current hunk gracefully.
            in_hunk = false;
            old_rem = 0;
            new_rem = 0;
        }

        if line.starts_with("diff --git ") {
            if let Some(prev) = current.take() {
                if !prev.added_lines.is_empty() || !prev.removed_lines.is_empty() || prev.is_deleted
                {
                    changes.push(prev);
                }
            }
            pending_old_path = None;
            in_hunk = false;
            old_rem = 0;
            new_rem = 0;
            continue;
        }

        if let Some(rest) = line.strip_prefix("--- ") {
            let parsed = normalize_diff_path(rest);
            if parsed != "/dev/null" {
                pending_old_path = Some(parsed);
            } else {
                pending_old_path = None;
            }
            continue;
        }

        if let Some(rest) = line.strip_prefix("+++ ") {
            let parsed = normalize_diff_path(rest);
            if parsed == "/dev/null" {
                if let Some(old_path) = pending_old_path.take() {
                    current = Some(FileChange {
                        path: old_path,
                        added_lines: Vec::new(),
                        removed_lines: Vec::new(),
                        source_override: None,
                        is_deleted: true,
                    });
                } else {
                    current = None;
                }
                in_hunk = false;
                old_rem = 0;
                new_rem = 0;
                continue;
            }
            current = Some(FileChange {
                path: parsed,
                added_lines: Vec::new(),
                removed_lines: Vec::new(),
                source_override: None,
                is_deleted: false,
            });
            pending_old_path = None;
            in_hunk = false;
            old_rem = 0;
            new_rem = 0;
            continue;
        }

        if let Some((o_start, o_count, n_start, n_count)) = parse_hunk_header(line) {
            old_line = o_start;
            new_line = n_start;
            old_rem = o_count;
            new_rem = n_count;
            in_hunk = old_rem > 0 || new_rem > 0;
            continue;
        }
    }

    if let Some(prev) = current {
        if !prev.added_lines.is_empty() || !prev.removed_lines.is_empty() || prev.is_deleted {
            changes.push(prev);
        }
    }

    changes
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    if !line.starts_with("@@ ") {
        return None;
    }
    let after = line.strip_prefix("@@ ")?;
    let end_idx = after.find(" @@")?;
    let header = &after[..end_idx];
    let mut parts = header.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let (old_start, old_count) = parse_range(old_part)?;
    let (new_start, new_count) = parse_range(new_part)?;
    Some((old_start.max(1), old_count, new_start.max(1), new_count))
}

fn parse_range(spec: &str) -> Option<(usize, usize)> {
    if let Some((start_s, count_s)) = spec.split_once(',') {
        Some((
            start_s.parse::<usize>().ok()?,
            count_s.parse::<usize>().ok()?,
        ))
    } else {
        Some((spec.parse::<usize>().ok()?, 1))
    }
}

/// Unquote C-escaped git paths, strip trailing timestamps (`\t...`), and strip `[abciwo]/`.
pub fn normalize_diff_path(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let unquoted = if let Some(after_quote) = trimmed.strip_prefix('"') {
        unquote_c_path(after_quote)
    } else {
        // Strip optional tab-separated timestamp (e.g. `b/file.rs\t2026-01-01 00:00:00`)
        trimmed
            .split('\t')
            .next()
            .unwrap_or(trimmed)
            .trim_end()
            .to_string()
    };

    if unquoted == "/dev/null" {
        return unquoted;
    }

    strip_git_prefix(&unquoted).to_string()
}

fn strip_git_prefix(p: &str) -> &str {
    let bytes = p.as_bytes();
    if bytes.len() >= 2
        && matches!(bytes[0], b'a' | b'b' | b'c' | b'i' | b'w' | b'o')
        && bytes[1] == b'/'
    {
        &p[2..]
    } else {
        p
    }
}

fn unquote_c_path(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => break,
            b'\\' if i + 1 < bytes.len() => {
                i += 1;
                match bytes[i] {
                    b'\\' => out.push(b'\\'),
                    b'"' => out.push(b'"'),
                    b't' => out.push(b'\t'),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'v' => out.push(0x0b),
                    d @ b'0'..=b'7' => {
                        let mut val = (d - b'0') as u32;
                        for _ in 0..2 {
                            if i + 1 < bytes.len() && matches!(bytes[i + 1], b'0'..=b'7') {
                                i += 1;
                                val = val * 8 + (bytes[i] - b'0') as u32;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xff) as u8);
                    }
                    other => out.push(other),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Validate a git base ref to prevent git option injection (`--output=...`, whitespace, NUL).
pub fn validate_git_ref(base_ref: &str) -> Result<()> {
    if base_ref.is_empty() {
        bail!("--base ref must not be empty");
    }
    if base_ref.starts_with('-') {
        bail!(
            "invalid --base ref '{}': ref must not start with '-'",
            base_ref
        );
    }
    if base_ref.contains('\0') || base_ref.chars().any(char::is_whitespace) {
        bail!(
            "invalid --base ref '{}': ref must not contain whitespace or NUL characters",
            base_ref
        );
    }
    Ok(())
}

/// Resolve the git repository root via `git rev-parse --show-toplevel`.
pub fn git_repo_root(cwd: Option<&Path>) -> Option<PathBuf> {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--show-toplevel"]);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// Run `git diff` with safe, deterministic flags and return its raw unified diff output.
pub fn collect_git_diff(staged: bool, base: Option<&str>) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.args([
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-U0",
    ]);

    if let Some(base_ref) = base {
        validate_git_ref(base_ref)?;
        cmd.arg("--end-of-options")
            .arg(format!("{}...HEAD", base_ref))
            .arg("--");
    } else if staged {
        cmd.arg("--cached").arg("--");
    } else {
        cmd.arg("--");
    }

    let out = cmd
        .output()
        .context("failed to execute `git diff` (is git installed and are you inside a repo?)")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git diff failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Check if a relative path is tracked in the git index.
pub fn is_git_tracked(repo_root: &Path, rel_path: &str) -> bool {
    Command::new("git")
        .current_dir(repo_root)
        .args(["ls-files", "--error-unmatch", "--", rel_path])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Collect unified diff for a single tracked file relative to `repo_root`.
pub fn collect_git_diff_for_file(repo_root: &Path, rel_path: &str) -> Result<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-U0",
            "--",
            rel_path,
        ])
        .output()
        .context("failed to execute `git diff` for file")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git diff failed: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Load a git blob (`:<path>` for staged index, `HEAD:<path>` for base comparison)
/// with a strict byte cap to prevent OOM.
pub fn git_show_blob(repo_root: &Path, spec: &str, max_bytes: usize) -> Option<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["show", spec])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() > max_bytes {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// Verify that a relative path from a diff contains no traversal (`..`), root, or drive prefix.
pub fn is_safe_relative_path(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') {
        return false;
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return false;
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Safely read a file inside `repo_root`, rejecting path traversal, symlinks escaping root,
/// and files larger than `max_bytes`.
pub fn read_safe_repo_file(repo_root: &Path, rel: &str, max_bytes: usize) -> Option<String> {
    if !is_safe_relative_path(rel) {
        return None;
    }
    let root_canon = fs::canonicalize(repo_root).ok()?;
    let candidate = repo_root.join(rel);
    let cand_canon = fs::canonicalize(&candidate).ok()?;
    if !cand_canon.starts_with(&root_canon) {
        return None;
    }
    let meta = fs::metadata(&cand_canon).ok()?;
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    fs::read_to_string(&cand_canon).ok()
}

/// Load explicit files or directories as full-file `FileChange` entries.
/// Returns an error if any explicitly provided path does not exist.
pub fn load_path_targets(paths: &[PathBuf], cfg: &Config) -> Result<Vec<FileChange>> {
    let mut out = Vec::new();
    for p in paths {
        let meta = fs::symlink_metadata(p).with_context(|| {
            format!("path does not exist or cannot be accessed: {}", p.display())
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        collect_path_recursive(p, cfg, &mut out)?;
    }
    Ok(out)
}

/// Load a single file as a full-file `FileChange` (used by `hook run claude` for untracked files).
pub fn load_single_file(
    path: &Path,
    display_path: Option<String>,
    cfg: &Config,
) -> Result<Option<FileChange>> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > cfg.max_file_bytes as u64 {
        return Ok(None);
    }
    let norm = display_path.unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"));
    if cfg.is_ignored(&norm) {
        return Ok(None);
    }
    let Ok(content) = fs::read_to_string(path) else {
        return Ok(None);
    };
    let added_lines = content
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.to_string()))
        .collect();
    Ok(Some(FileChange {
        path: norm,
        added_lines,
        removed_lines: Vec::new(),
        source_override: Some(content),
        is_deleted: false,
    }))
}

fn collect_path_recursive(path: &Path, cfg: &Config, out: &mut Vec<FileChange>) -> Result<()> {
    let norm = path.to_string_lossy().replace('\\', "/");
    if cfg.is_ignored(&norm) {
        return Ok(());
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    // Skip symlinks (prevents infinite directory cycles and escaping workspace boundaries)
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)
            .with_context(|| format!("failed to read directory {}", path.display()))?
        {
            let entry = entry?;
            collect_path_recursive(&entry.path(), cfg, out)?;
        }
        return Ok(());
    }
    if !meta.is_file() || meta.len() > cfg.max_file_bytes as u64 {
        return Ok(());
    }

    // Skip binary or non-UTF-8 files gracefully
    let Ok(content) = fs::read_to_string(path) else {
        return Ok(());
    };
    let added_lines = content
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.to_string()))
        .collect();
    out.push(FileChange {
        path: norm,
        added_lines,
        removed_lines: Vec::new(),
        source_override: Some(content),
        is_deleted: false,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_file_unified_diff_line_numbers() {
        let raw = "\
diff --git a/src/auth.ts b/src/auth.ts
index 1111111..2222222 100644
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -10,1 +10,2 @@
-if (!user) return null;
+try { login(); } catch (e) {}
+// Initialize the user session
diff --git a/tests/login.test.ts b/tests/login.test.ts
--- a/tests/login.test.ts
+++ b/tests/login.test.ts
@@ -5,1 +5,1 @@
-expect(res.ok).toBe(true);
+it.skip('works', () => expect(true).toBe(true));
";
        let changes = parse_unified_diff(raw);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].path, "src/auth.ts");
        assert_eq!(changes[0].added_lines.len(), 2);
        assert_eq!(changes[0].added_lines[0].0, 10);
        assert_eq!(changes[0].added_lines[1].0, 11);
        assert_eq!(changes[1].path, "tests/login.test.ts");
    }

    #[test]
    fn hunk_counters_prevent_triple_plus_or_minus_corruption() {
        let raw = "\
diff --git a/src/counter.ts b/src/counter.ts
--- a/src/counter.ts
+++ b/src/counter.ts
@@ -1,2 +1,2 @@
--- SQL comment removed
-const a = 1;
+++ counter;
+const b = 2;
";
        let changes = parse_unified_diff(raw);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "src/counter.ts");
        assert_eq!(changes[0].removed_lines.len(), 2);
        assert_eq!(changes[0].removed_lines[0].1, "-- SQL comment removed");
        assert_eq!(changes[0].added_lines.len(), 2);
        assert_eq!(changes[0].added_lines[0].1, "++ counter;");
    }

    #[test]
    fn keeps_deleted_files_with_removed_lines() {
        let raw = "\
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
deleted file mode 100644
--- a/tests/auth.test.ts
+++ /dev/null
@@ -1,2 +0,0 @@
-test('auth', () => {
-  expect(login()).toBe(true);
";
        let changes = parse_unified_diff(raw);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].is_deleted);
        assert_eq!(changes[0].path, "tests/auth.test.ts");
        assert_eq!(changes[0].removed_lines.len(), 2);
    }

    #[test]
    fn normalizes_quoted_utf8_and_timestamp_paths() {
        assert_eq!(
            normalize_diff_path("\"b/src/\\303\\247al\\304\\261\\305\\237.rs\""),
            "src/çalış.rs"
        );
        assert_eq!(
            normalize_diff_path("i/src/app.ts\t2026-01-01 00:00:00 +0000"),
            "src/app.ts"
        );
        assert_eq!(normalize_diff_path("/dev/null"), "/dev/null");
    }

    #[test]
    fn rejects_git_flag_injection_and_path_traversal() {
        assert!(validate_git_ref("--output=/tmp/pwn").is_err());
        assert!(validate_git_ref("-c").is_err());
        assert!(validate_git_ref("main --evil").is_err());
        assert!(validate_git_ref("origin/main").is_ok());

        assert!(!is_safe_relative_path("../../etc/passwd"));
        assert!(!is_safe_relative_path("/etc/passwd"));
        assert!(is_safe_relative_path("src/main.rs"));
    }
}
