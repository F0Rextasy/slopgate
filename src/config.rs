use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::rules::built_in_rules;

pub const DEFAULT_MAX_FILE_BYTES: usize = 2 * 1024 * 1024; // 2 MB

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Off,
    Warn,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Off => "off",
            Severity::Warn => "warn",
            Severity::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub max_files: usize,
    pub max_added_lines: usize,
    pub max_file_bytes: usize,
    pub ignore: Vec<String>,
    pub rules: BTreeMap<String, Severity>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_files: 15,
            max_added_lines: 600,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            ignore: vec![
                "node_modules".into(),
                "target".into(),
                "dist".into(),
                "build".into(),
                ".git".into(),
                "Cargo.lock".into(),
                "package-lock.json".into(),
                "pnpm-lock.yaml".into(),
                "yarn.lock".into(),
            ],
            rules: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::load_from_dir(explicit, &cwd)
    }

    pub fn load_from_dir(explicit: Option<&Path>, start_dir: &Path) -> Result<Self> {
        let candidate = match explicit {
            Some(p) => Some(p.to_path_buf()),
            None => find_config_in_ancestors(start_dir),
        };

        let Some(path) = candidate else {
            return Ok(Self::default());
        };

        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML in {}", path.display()))?;
        cfg.validate(&path)?;
        Ok(cfg)
    }

    pub fn validate(&self, path: &Path) -> Result<()> {
        let valid_ids: Vec<&str> = built_in_rules().iter().map(|r| r.id).collect();
        for rule_id in self.rules.keys() {
            if !valid_ids.contains(&rule_id.as_str()) {
                bail!(
                    "unknown rule '{}' in {} (valid rules: {})",
                    rule_id,
                    path.display(),
                    valid_ids.join(", ")
                );
            }
        }
        Ok(())
    }

    pub fn severity_for(&self, rule_id: &str, default: Severity) -> Severity {
        self.rules.get(rule_id).copied().unwrap_or(default)
    }

    pub fn is_ignored(&self, path: &str) -> bool {
        let norm = path.replace('\\', "/");
        let norm = norm.trim_start_matches("./");
        self.ignore.iter().any(|pat| {
            let clean = pat.replace('\\', "/");
            let clean = clean.trim_matches('/');
            if clean.is_empty() {
                return false;
            }
            if clean.contains('*') || clean.contains('?') {
                if glob_match(clean, norm) {
                    return true;
                }
                // If pattern has no slash (e.g. "*.generated.ts"), also match basename
                if !clean.contains('/') {
                    if let Some(base) = norm.rsplit('/').next() {
                        return glob_match(clean, base);
                    }
                }
                false
            } else {
                norm == clean
                    || norm.starts_with(&format!("{}/", clean))
                    || norm.ends_with(&format!("/{}", clean))
                    || norm.contains(&format!("/{}/", clean))
            }
        })
    }
}

fn find_config_in_ancestors(start_dir: &Path) -> Option<PathBuf> {
    let mut dir = Some(start_dir);
    while let Some(current) = dir {
        let candidate = current.join("slopgate.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if current.join(".git").exists() {
            break;
        }
        dir = current.parent();
    }
    None
}

/// Match a path against a glob pattern supporting `*` (non-slash), `**` (any), and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    glob_match_slice(&pat, &txt)
}

fn glob_match_slice(pat: &[char], txt: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    while pi < pat.len() {
        if pat[pi] == '*' {
            // Check for `**`
            if pi + 1 < pat.len() && pat[pi + 1] == '*' {
                pi += 2;
                // Collapse optional following '/'
                if pi < pat.len() && pat[pi] == '/' {
                    // `**/` can match zero directories or any prefix ending with `/`
                    if glob_match_slice(&pat[pi + 1..], &txt[ti..]) {
                        return true;
                    }
                    while ti < txt.len() {
                        if txt[ti] == '/' && glob_match_slice(&pat[pi + 1..], &txt[ti + 1..]) {
                            return true;
                        }
                        ti += 1;
                    }
                    return false;
                }
                // Trailing `**` matches anything
                for next_ti in ti..=txt.len() {
                    if glob_match_slice(&pat[pi..], &txt[next_ti..]) {
                        return true;
                    }
                }
                return false;
            }
            // Single `*` matches zero or more non-'/' characters
            pi += 1;
            let mut next_ti = ti;
            loop {
                if glob_match_slice(&pat[pi..], &txt[next_ti..]) {
                    return true;
                }
                if next_ti >= txt.len() || txt[next_ti] == '/' {
                    return false;
                }
                next_ti += 1;
            }
        } else if pat[pi] == '?' {
            if ti >= txt.len() || txt[ti] == '/' {
                return false;
            }
            pi += 1;
            ti += 1;
        } else {
            if ti >= txt.len() || pat[pi] != txt[ti] {
                return false;
            }
            pi += 1;
            ti += 1;
        }
    }
    ti == txt.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matching_handles_wildcards_and_segments() {
        let mut cfg = Config::default();
        cfg.ignore.push("*.generated.ts".into());
        cfg.ignore.push("**/fixtures/**".into());
        cfg.ignore.push("docs/*.md".into());

        assert!(cfg.is_ignored("src/api/client.generated.ts"));
        assert!(cfg.is_ignored("tests/fixtures/sample.rs"));
        assert!(cfg.is_ignored("fixtures/a/b.ts"));
        assert!(cfg.is_ignored("docs/guide.md"));
        assert!(!cfg.is_ignored("docs/sub/guide.md"));
        assert!(!cfg.is_ignored("src/main.rs"));
    }

    #[test]
    fn rejects_unknown_fields_and_unknown_rule_ids() {
        let bad_field = "max_filez = 10\n";
        assert!(toml::from_str::<Config>(bad_field).is_err());

        let bad_rule: Config = toml::from_str("[rules]\nnot-a-real-rule = \"error\"\n").unwrap();
        assert!(bad_rule.validate(Path::new("slopgate.toml")).is_err());
    }
}
