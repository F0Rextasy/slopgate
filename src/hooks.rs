use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::cli::OutputFormat;
use crate::config::Config;
use crate::diff::{
    collect_git_diff, collect_git_diff_for_file, git_repo_root, is_git_tracked, load_single_file,
    parse_unified_diff,
};
use crate::output::render_report;
use crate::rules::{analyze_changes, SourceMode};

const CLAUDE_HOOK_CMD: &str = "slopgate hook run claude";
const CURSOR_HOOK_CMD: &str = "slopgate hook run cursor";
const CODEX_HOOK_CMD: &str = "slopgate hook run codex";
const GIT_MARKER_START: &str = "# >>> slopgate pre-commit >>>";
const GIT_MARKER_END: &str = "# <<< slopgate pre-commit <<<";
const MAX_HOOK_STDIN_BYTES: u64 = 1024 * 1024; // 1 MB

pub fn default_claude_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("settings.json")
}

pub fn default_cursor_hooks_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cursor")
        .join("hooks.json")
}

pub fn default_codex_hooks_path() -> PathBuf {
    if let Ok(home) = std::env::var("CODEX_HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join("hooks.json");
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("hooks.json")
}

/// Resolve `.git/hooks/pre-commit` safely across worktrees, submodules, and subdirectories
/// using `git rev-parse --git-path hooks/pre-commit`.
pub fn default_git_pre_commit_path() -> PathBuf {
    if let Ok(out) = Command::new("git")
        .args(["rev-parse", "--git-path", "hooks/pre-commit"])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
    }
    PathBuf::from(".git").join("hooks").join("pre-commit")
}

/// Idempotently install a Claude Code `PostToolUse` hook for Edit/Write/MultiEdit.
/// Never overwrites corrupt JSON; creates a `.json.bak` only when modifying and no backup exists.
pub fn install_claude_hook(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing_raw = if path.exists() {
        Some(
            fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?,
        )
    } else {
        None
    };

    let mut root: Value = match &existing_raw {
        Some(raw) => serde_json::from_str(raw).with_context(|| {
            format!(
                "refusing to overwrite invalid JSON in {} (fix syntax first)",
                path.display()
            )
        })?,
        None => json!({}),
    };

    let obj = root
        .as_object_mut()
        .context("Claude settings.json root must be a JSON object")?;
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks field must be a JSON object")?;
    let post = hooks
        .entry("PostToolUse")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("PostToolUse must be a JSON array")?;

    let already = post.iter().any(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(is_slopgate_hook_entry))
    });

    if already {
        return Ok(false);
    }

    if let Some(raw) = &existing_raw {
        let bak = path.with_extension("json.bak");
        if !bak.exists() {
            fs::write(&bak, raw)
                .with_context(|| format!("failed to write backup {}", bak.display()))?;
        }
    }

    post.push(json!({
        "matcher": "Edit|Write|MultiEdit",
        "hooks": [{
            "type": "command",
            "command": CLAUDE_HOOK_CMD
        }]
    }));

    fs::write(path, serde_json::to_string_pretty(&root)?)?;
    Ok(true)
}

pub fn uninstall_claude_hook(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Ok(0);
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut root: Value = serde_json::from_str(&raw).with_context(|| {
        format!(
            "refusing to modify invalid JSON in {} (fix syntax first)",
            path.display()
        )
    })?;
    let mut removed = 0;

    if let Some(post) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|h| h.get_mut("PostToolUse"))
        .and_then(Value::as_array_mut)
    {
        for entry in post.iter_mut() {
            if let Some(arr) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = arr.len();
                arr.retain(|h| !is_slopgate_hook_entry(h));
                removed += before - arr.len();
            }
        }
        // Only remove outer matcher entries whose `hooks` array became empty
        post.retain(|entry| {
            entry
                .get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|arr| !arr.is_empty())
        });
    }

    if removed > 0 {
        fs::write(path, serde_json::to_string_pretty(&root)?)?;
    }
    Ok(removed)
}

fn is_slopgate_hook_entry(h: &Value) -> bool {
    h.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.contains("slopgate"))
}

/// Idempotently install a Cursor `afterFileEdit` hook in `~/.cursor/hooks.json` (or `.cursor/hooks.json`).
/// Never overwrites corrupt JSON; creates a `.json.bak` once when modifying.
pub fn install_cursor_hook(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing_raw = if path.exists() {
        Some(
            fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?,
        )
    } else {
        None
    };

    let mut root: Value = match &existing_raw {
        Some(raw) => serde_json::from_str(raw).with_context(|| {
            format!(
                "refusing to overwrite invalid JSON in {} (fix syntax first)",
                path.display()
            )
        })?,
        None => json!({ "version": 1, "hooks": {} }),
    };

    let obj = root
        .as_object_mut()
        .context("Cursor hooks.json root must be a JSON object")?;
    obj.entry("version").or_insert_with(|| json!(1));
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks field must be a JSON object")?;
    let after_edit = hooks
        .entry("afterFileEdit")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("afterFileEdit must be a JSON array")?;

    if after_edit.iter().any(is_slopgate_hook_entry) {
        return Ok(false);
    }

    if let Some(raw) = &existing_raw {
        let bak = path.with_extension("json.bak");
        if !bak.exists() {
            fs::write(&bak, raw)
                .with_context(|| format!("failed to write backup {}", bak.display()))?;
        }
    }

    after_edit.push(json!({
        "command": CURSOR_HOOK_CMD
    }));

    fs::write(path, serde_json::to_string_pretty(&root)?)?;
    Ok(true)
}

pub fn uninstall_cursor_hook(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Ok(0);
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut root: Value = serde_json::from_str(&raw).with_context(|| {
        format!(
            "refusing to modify invalid JSON in {} (fix syntax first)",
            path.display()
        )
    })?;
    let mut removed = 0;

    if let Some(after_edit) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|h| h.get_mut("afterFileEdit"))
        .and_then(Value::as_array_mut)
    {
        let before = after_edit.len();
        after_edit.retain(|h| !is_slopgate_hook_entry(h));
        removed += before - after_edit.len();
    }

    if removed > 0 {
        fs::write(path, serde_json::to_string_pretty(&root)?)?;
    }
    Ok(removed)
}

/// Idempotently install a Codex CLI `PostToolUse` hook in `~/.codex/hooks.json`.
/// Never overwrites corrupt JSON; creates a `.json.bak` once when modifying.
pub fn install_codex_hook(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing_raw = if path.exists() {
        Some(
            fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?,
        )
    } else {
        None
    };

    let mut root: Value = match &existing_raw {
        Some(raw) => serde_json::from_str(raw).with_context(|| {
            format!(
                "refusing to overwrite invalid JSON in {} (fix syntax first)",
                path.display()
            )
        })?,
        None => json!({}),
    };

    let obj = root
        .as_object_mut()
        .context("Codex hooks.json root must be a JSON object")?;
    let post = obj
        .entry("PostToolUse")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("PostToolUse must be a JSON array")?;

    let already = post.iter().any(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(is_slopgate_hook_entry))
    });

    if already {
        return Ok(false);
    }

    if let Some(raw) = &existing_raw {
        let bak = path.with_extension("json.bak");
        if !bak.exists() {
            fs::write(&bak, raw)
                .with_context(|| format!("failed to write backup {}", bak.display()))?;
        }
    }

    post.push(json!({
        "matcher": "apply_patch|Edit|Write|MultiEdit",
        "hooks": [{
            "type": "command",
            "command": CODEX_HOOK_CMD
        }]
    }));

    fs::write(path, serde_json::to_string_pretty(&root)?)?;
    Ok(true)
}

pub fn uninstall_codex_hook(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Ok(0);
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut root: Value = serde_json::from_str(&raw).with_context(|| {
        format!(
            "refusing to modify invalid JSON in {} (fix syntax first)",
            path.display()
        )
    })?;
    let mut removed = 0;

    if let Some(post) = root.get_mut("PostToolUse").and_then(Value::as_array_mut) {
        for entry in post.iter_mut() {
            if let Some(arr) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = arr.len();
                arr.retain(|h| !is_slopgate_hook_entry(h));
                removed += before - arr.len();
            }
        }
        post.retain(|entry| {
            entry
                .get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|arr| !arr.is_empty())
        });
    }

    if removed > 0 {
        fs::write(path, serde_json::to_string_pretty(&root)?)?;
    }
    Ok(removed)
}

/// Idempotently install a Git pre-commit hook invoking `slopgate check --staged || exit $?`.
pub fn install_git_hook(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let existing = if path.exists() {
        fs::read_to_string(path)?
    } else {
        "#!/bin/sh\n".to_string()
    };

    if existing.contains(GIT_MARKER_START) {
        return Ok(false);
    }

    let block = format!(
        "\n{}\nslopgate check --staged || exit $?\n{}\n",
        GIT_MARKER_START, GIT_MARKER_END
    );
    let updated = format!("{}{}", existing.trim_end(), block);
    fs::write(path, updated)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }

    Ok(true)
}

pub fn uninstall_git_hook(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(path)?;
    let Some(start) = existing.find(GIT_MARKER_START) else {
        return Ok(false);
    };
    let end = existing[start..]
        .find(GIT_MARKER_END)
        .map(|rel| start + rel + GIT_MARKER_END.len())
        .unwrap_or(existing.len());

    let mut updated = String::new();
    updated.push_str(existing[..start].trim_end());
    updated.push('\n');
    let tail = existing[end..].trim_start();
    if !tail.is_empty() {
        updated.push_str(tail);
        if !updated.ends_with('\n') {
            updated.push('\n');
        }
    }
    fs::write(path, updated)?;
    Ok(true)
}

/// Execute the Claude Code `PostToolUse` hook protocol:
/// - Reads JSON payload from stdin (`tool_input.file_path`, `cwd`).
/// - Exits 0 cleanly outside git repositories or when no file path is present.
/// - Scans tracked files via `git diff -- <file>` and untracked (newly written) files via full-file scan.
/// - On blocking findings, emits Claude Code blocking JSON `{"decision":"block","reason":"..."}` on stdout.
pub fn run_claude_hook() -> Result<i32> {
    let mut raw = String::new();
    std::io::stdin()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_string(&mut raw)?;
    if let Some(blocking_json) = evaluate_claude_hook_payload(&raw)? {
        println!("{}", blocking_json);
    }
    Ok(0)
}

/// Execute the Cursor `afterFileEdit` hook protocol (`file_path`, `workspace_roots`, `cwd`).
pub fn run_cursor_hook() -> Result<i32> {
    let mut raw = String::new();
    std::io::stdin()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_string(&mut raw)?;
    if let Some(blocking_json) = evaluate_cursor_hook_payload(&raw)? {
        println!("{}", blocking_json);
    }
    Ok(0)
}

/// Execute the Codex CLI `PostToolUse` hook protocol (`tool_input.path`/`file_path`, `cwd`).
pub fn run_codex_hook() -> Result<i32> {
    let mut raw = String::new();
    std::io::stdin()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_string(&mut raw)?;
    if let Some(blocking_json) = evaluate_codex_hook_payload(&raw)? {
        println!("{}", blocking_json);
    }
    Ok(0)
}

/// Core testable implementation of `slopgate hook run claude`.
/// Returns `Ok(Some(json_string))` when blocking, `Ok(None)` when clean or skipped.
pub fn evaluate_claude_hook_payload(raw_stdin: &str) -> Result<Option<String>> {
    evaluate_agent_hook_payload(raw_stdin, false)
}

/// Core testable implementation of `slopgate hook run cursor`.
/// Accepts Cursor `afterFileEdit` payloads (`file_path`, `workspace_roots`).
pub fn evaluate_cursor_hook_payload(raw_stdin: &str) -> Result<Option<String>> {
    evaluate_agent_hook_payload(raw_stdin, false)
}

/// Core testable implementation of `slopgate hook run codex`.
/// Accepts Codex `PostToolUse` payloads (`tool_input.path`, `tool_input.file_path`, or working-tree fallback for `apply_patch`).
pub fn evaluate_codex_hook_payload(raw_stdin: &str) -> Result<Option<String>> {
    evaluate_agent_hook_payload(raw_stdin, true)
}

fn evaluate_agent_hook_payload(
    raw_stdin: &str,
    allow_working_diff_fallback: bool,
) -> Result<Option<String>> {
    let trimmed = raw_stdin.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Ok(payload) = serde_json::from_str::<Value>(trimmed) else {
        return Ok(None);
    };

    let file_path_str = payload
        .get("tool_input")
        .and_then(|ti| {
            ti.get("file_path")
                .or_else(|| ti.get("path"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            payload
                .get("file_path")
                .or_else(|| payload.get("path"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");

    let cwd = payload
        .get("cwd")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("workspace_roots")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_str)
        })
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    if file_path_str.is_empty() {
        if !allow_working_diff_fallback {
            return Ok(None);
        }
        // Codex `apply_patch` payloads may omit a single `file_path`; scan working diff in `cwd`.
        let Some(repo_root) = git_repo_root(Some(&cwd)) else {
            return Ok(None);
        };
        let cfg = Config::load_from_dir(None, &cwd).unwrap_or_default();
        let diff_text = collect_git_diff_in_dir(&repo_root)?;
        if diff_text.trim().is_empty() {
            return Ok(None);
        }
        let changes = parse_unified_diff(&diff_text);
        if changes.is_empty() {
            return Ok(None);
        }
        let report = analyze_changes(
            &changes,
            &cfg,
            Some(&repo_root),
            true,
            SourceMode::WorkingTree,
        );
        if report.is_blocked(false) {
            let reason = render_report(&report, OutputFormat::Agent, false)
                .trim_end()
                .to_string();
            let decision = json!({
                "decision": "block",
                "reason": reason
            });
            return Ok(Some(serde_json::to_string(&decision)?));
        }
        return Ok(None);
    }

    let raw_file = PathBuf::from(file_path_str);
    let abs_file = if raw_file.is_absolute() {
        raw_file
    } else {
        cwd.join(&raw_file)
    };

    // Outside git repos: exit cleanly (fail-open for non-git scratch files)
    let search_dir = abs_file.parent().unwrap_or(&cwd);
    let Some(repo_root) = git_repo_root(Some(search_dir)).or_else(|| git_repo_root(Some(&cwd)))
    else {
        return Ok(None);
    };

    let cfg = Config::load_from_dir(None, &cwd).unwrap_or_default();

    let rel_path = compute_repo_relative_path(&repo_root, &abs_file);
    let Some(rel_str) = rel_path else {
        return Ok(None);
    };
    if cfg.is_ignored(&rel_str) {
        return Ok(None);
    }

    let (changes, is_diff_mode, source_mode) = if is_git_tracked(&repo_root, &rel_str) {
        let diff_text = collect_git_diff_for_file(&repo_root, &rel_str)?;
        if diff_text.trim().is_empty() {
            return Ok(None);
        }
        (
            parse_unified_diff(&diff_text),
            true,
            SourceMode::WorkingTree,
        )
    } else {
        // Untracked file (e.g., created by `Write` tool) -> full-file scan!
        match load_single_file(&abs_file, Some(rel_str.clone()), &cfg)? {
            Some(fc) => (vec![fc], false, SourceMode::None),
            None => return Ok(None),
        }
    };

    if changes.is_empty() {
        return Ok(None);
    }

    let report = analyze_changes(&changes, &cfg, Some(&repo_root), is_diff_mode, source_mode);
    if report.is_blocked(false) {
        let reason = render_report(&report, OutputFormat::Agent, false)
            .trim_end()
            .to_string();
        let decision = json!({
            "decision": "block",
            "reason": reason
        });
        return Ok(Some(serde_json::to_string(&decision)?));
    }

    Ok(None)
}

fn collect_git_diff_in_dir(repo_root: &Path) -> Result<String> {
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
        ])
        .output()
        .context("failed to execute `git diff`")?;
    if !out.status.success() {
        return Ok(String::new());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Execute the Git pre-commit hook (`slopgate hook run git`).
pub fn run_git_hook() -> Result<i32> {
    let cfg = Config::load(None)?;
    let raw = collect_git_diff(true, None)?;
    let changes = parse_unified_diff(&raw);
    let repo_root = git_repo_root(None);
    let report = analyze_changes(
        &changes,
        &cfg,
        repo_root.as_deref(),
        true,
        SourceMode::Staged,
    );
    print!("{}", render_report(&report, OutputFormat::Human, false));
    if report.is_blocked(false) {
        Ok(1)
    } else {
        Ok(0)
    }
}

fn compute_repo_relative_path(repo_root: &Path, abs_file: &Path) -> Option<String> {
    let root_canon = fs::canonicalize(repo_root).ok()?;
    let file_canon = fs::canonicalize(abs_file).ok()?;
    let rel = file_canon.strip_prefix(&root_canon).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_hook_install_is_idempotent_and_preserves_existing() {
        let dir = std::env::temp_dir().join(format!("slopgate_hook_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");
        let original = r#"{"hooks":{"PostToolUse":[{"matcher":"Edit|Write|MultiEdit","hooks":[{"type":"command","command":"echo user"}]}]}}"#;
        fs::write(&settings, original).unwrap();

        assert!(install_claude_hook(&settings).unwrap());
        // Second install is a no-op and must not overwrite .bak
        let bak = settings.with_extension("json.bak");
        assert!(bak.exists());
        assert_eq!(fs::read_to_string(&bak).unwrap(), original);
        assert!(!install_claude_hook(&settings).unwrap());

        let content = fs::read_to_string(&settings).unwrap();
        assert!(content.contains("slopgate hook run claude"));
        assert!(content.contains("echo user"));

        // Uninstall must remove ONLY slopgate, preserving "echo user"
        assert_eq!(uninstall_claude_hook(&settings).unwrap(), 1);
        let after = fs::read_to_string(&settings).unwrap();
        assert!(!after.contains("slopgate"));
        assert!(after.contains("echo user"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_hook_refuses_to_overwrite_corrupt_json() {
        let dir =
            std::env::temp_dir().join(format!("slopgate_corrupt_hook_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");
        fs::write(&settings, "{ invalid json !!!").unwrap();

        assert!(install_claude_hook(&settings).is_err());
        assert_eq!(fs::read_to_string(&settings).unwrap(), "{ invalid json !!!");
        assert!(!settings.with_extension("json.bak").exists());

        assert!(uninstall_claude_hook(&settings).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_hook_handles_stray_end_marker_before_start() {
        let dir = std::env::temp_dir().join(format!("slopgate_git_hook_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let hook = dir.join("pre-commit");
        fs::write(
            &hook,
            format!(
                "#!/bin/sh\n{}\n{}\nslopgate check --staged || exit $?\n{}\necho after\n",
                GIT_MARKER_END, GIT_MARKER_START, GIT_MARKER_END
            ),
        )
        .unwrap();

        assert!(uninstall_git_hook(&hook).unwrap());
        let after = fs::read_to_string(&hook).unwrap();
        assert!(!after.contains(GIT_MARKER_START));
        assert!(after.contains("echo after"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cursor_hook_install_is_idempotent_preserves_siblings_and_rejects_corrupt_json() {
        let dir = std::env::temp_dir().join(format!("slopgate_cursor_hook_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let hooks_file = dir.join("hooks.json");
        let original =
            r#"{"version":1,"hooks":{"afterFileEdit":[{"command":"npx prettier --write"}]}}"#;
        fs::write(&hooks_file, original).unwrap();

        assert!(install_cursor_hook(&hooks_file).unwrap());
        assert!(!install_cursor_hook(&hooks_file).unwrap());
        let content = fs::read_to_string(&hooks_file).unwrap();
        assert!(content.contains("slopgate hook run cursor"));
        assert!(content.contains("prettier"));
        assert!(hooks_file.with_extension("json.bak").exists());

        assert_eq!(uninstall_cursor_hook(&hooks_file).unwrap(), 1);
        let after = fs::read_to_string(&hooks_file).unwrap();
        assert!(!after.contains("slopgate"));
        assert!(after.contains("prettier"));

        // Corrupt JSON must not be overwritten
        fs::write(&hooks_file, "{ bad json").unwrap();
        assert!(install_cursor_hook(&hooks_file).is_err());
        assert!(uninstall_cursor_hook(&hooks_file).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_hook_install_is_idempotent_preserves_siblings_and_rejects_corrupt_json() {
        let dir = std::env::temp_dir().join(format!("slopgate_codex_hook_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let hooks_file = dir.join("hooks.json");
        let original = r#"{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo audit"}]}]}"#;
        fs::write(&hooks_file, original).unwrap();

        assert!(install_codex_hook(&hooks_file).unwrap());
        assert!(!install_codex_hook(&hooks_file).unwrap());
        let content = fs::read_to_string(&hooks_file).unwrap();
        assert!(content.contains("slopgate hook run codex"));
        assert!(content.contains("echo audit"));

        assert_eq!(uninstall_codex_hook(&hooks_file).unwrap(), 1);
        let after = fs::read_to_string(&hooks_file).unwrap();
        assert!(!after.contains("slopgate"));
        assert!(after.contains("echo audit"));

        fs::write(&hooks_file, "{ invalid").unwrap();
        assert!(install_codex_hook(&hooks_file).is_err());
        assert!(uninstall_codex_hook(&hooks_file).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
