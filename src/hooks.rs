use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

const CLAUDE_HOOK_CMD: &str = "slopgate check --diff --format agent";
const GIT_MARKER_START: &str = "# >>> slopgate pre-commit >>>";
const GIT_MARKER_END: &str = "# <<< slopgate pre-commit <<<";

pub fn default_claude_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("settings.json")
}

pub fn default_git_pre_commit_path() -> PathBuf {
    PathBuf::from(".git").join("hooks").join("pre-commit")
}

/// Idempotently install a Claude Code `PostToolUse` hook for Edit/Write/MultiEdit.
/// Writes a `.bak` backup before modifying an existing `settings.json`.
pub fn install_claude_hook(path: &Path) -> Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut root: Value = if path.exists() {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let bak = path.with_extension("json.bak");
        fs::write(&bak, &raw)
            .with_context(|| format!("failed to write backup {}", bak.display()))?;
        serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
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
            .is_some_and(|arr| {
                arr.iter().any(|h| {
                    h.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.contains("slopgate"))
                })
            })
    });

    if already {
        return Ok(false);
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
    let raw = fs::read_to_string(path)?;
    let mut root: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    let mut removed = 0;

    if let Some(post) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|h| h.get_mut("PostToolUse"))
        .and_then(Value::as_array_mut)
    {
        let before = post.len();
        post.retain(|entry| {
            !entry
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    arr.iter().any(|h| {
                        h.get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|c| c.contains("slopgate"))
                    })
                })
        });
        removed = before - post.len();
    }

    if removed > 0 {
        fs::write(path, serde_json::to_string_pretty(&root)?)?;
    }
    Ok(removed)
}

/// Idempotently install a Git pre-commit hook invoking `slopgate check --staged`.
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
        "\n{}\nslopgate check --staged\n{}\n",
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
    let end = existing
        .find(GIT_MARKER_END)
        .map(|i| i + GIT_MARKER_END.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_hook_install_is_idempotent_and_preserves_existing() {
        let dir = std::env::temp_dir().join(format!("slopgate_hook_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.json");
        fs::write(
            &settings,
            r#"{"hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo user"}]}]}}"#,
        )
        .unwrap();

        assert!(install_claude_hook(&settings).unwrap());
        assert!(!install_claude_hook(&settings).unwrap());
        assert!(settings.with_extension("json.bak").exists());

        let content = fs::read_to_string(&settings).unwrap();
        assert!(content.contains("echo user"));
        assert!(content.contains("slopgate check --diff --format agent"));

        assert_eq!(uninstall_claude_hook(&settings).unwrap(), 1);
        let after = fs::read_to_string(&settings).unwrap();
        assert!(after.contains("echo user"));
        assert!(!after.contains("slopgate"));

        let _ = fs::remove_dir_all(&dir);
    }
}
