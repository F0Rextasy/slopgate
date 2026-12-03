use std::fs;
use std::path::{Path, PathBuf};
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
}

/// Parse a standard unified git diff (`git diff -U0`, `git diff --cached`, etc.)
/// into per-file added and removed line tuples `(1_based_line_no, line_text)`.
pub fn parse_unified_diff(raw: &str) -> Vec<FileChange> {
    let mut changes: Vec<FileChange> = Vec::new();
    let mut current: Option<FileChange> = None;
    let mut old_line: usize = 0;
    let mut new_line: usize = 0;
    let mut in_hunk = false;

    for line in raw.lines() {
        if line.starts_with("diff --git ") {
            if let Some(prev) = current.take() {
                if !prev.added_lines.is_empty() || !prev.removed_lines.is_empty() {
                    changes.push(prev);
                }
            }
            in_hunk = false;
            continue;
        }

        if let Some(rest) = line.strip_prefix("+++ ") {
            let trimmed = rest.trim();
            if trimmed == "/dev/null" {
                current = None;
                in_hunk = false;
                continue;
            }
            let path = trimmed.strip_prefix("b/").unwrap_or(trimmed).to_string();
            current = Some(FileChange {
                path,
                added_lines: Vec::new(),
                removed_lines: Vec::new(),
                source_override: None,
            });
            in_hunk = false;
            continue;
        }

        if line.starts_with("--- ") {
            continue;
        }

        if let Some((o_start, n_start)) = parse_hunk_header(line) {
            old_line = o_start;
            new_line = n_start;
            in_hunk = true;
            continue;
        }

        if !in_hunk {
            continue;
        }

        let Some(file) = current.as_mut() else {
            continue;
        };

        if let Some(added) = line.strip_prefix('+') {
            file.added_lines.push((new_line, added.to_string()));
            new_line += 1;
        } else if let Some(removed) = line.strip_prefix('-') {
            file.removed_lines.push((old_line, removed.to_string()));
            old_line += 1;
        } else if line.starts_with(' ') {
            old_line += 1;
            new_line += 1;
        }
    }

    if let Some(prev) = current {
        if !prev.added_lines.is_empty() || !prev.removed_lines.is_empty() {
            changes.push(prev);
        }
    }

    changes
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    if !line.starts_with("@@ ") {
        return None;
    }
    let after = line.strip_prefix("@@ ")?;
    let end_idx = after.find(" @@")?;
    let header = &after[..end_idx];
    let mut parts = header.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start.max(1), new_start.max(1)))
}

/// Run `git diff` and return its raw unified diff output.
pub fn collect_git_diff(staged: bool, base: Option<&str>) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("diff").arg("--no-color").arg("-U0");
    if let Some(base_ref) = base {
        cmd.arg(format!("{}...HEAD", base_ref));
    } else if staged {
        cmd.arg("--cached");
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

/// Load explicit files or directories as full-file `FileChange` entries.
pub fn load_path_targets(paths: &[PathBuf], cfg: &Config) -> Result<Vec<FileChange>> {
    let mut out = Vec::new();
    for p in paths {
        collect_path_recursive(p, cfg, &mut out)?;
    }
    Ok(out)
}

fn collect_path_recursive(path: &Path, cfg: &Config, out: &mut Vec<FileChange>) -> Result<()> {
    let norm = path.to_string_lossy().replace('\\', "/");
    if cfg.is_ignored(&norm) {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path)
            .with_context(|| format!("failed to read directory {}", path.display()))?
        {
            let entry = entry?;
            collect_path_recursive(&entry.path(), cfg, out)?;
        }
        return Ok(());
    }
    if !path.is_file() {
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
@@ -10,2 +10,3 @@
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
        assert_eq!(changes[0].removed_lines.len(), 1);
        assert_eq!(changes[1].path, "tests/login.test.ts");
        assert_eq!(changes[1].added_lines[0].0, 5);
    }
}
