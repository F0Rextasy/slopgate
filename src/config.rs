use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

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
#[serde(default)]
pub struct Config {
    pub max_files: usize,
    pub max_added_lines: usize,
    pub ignore: Vec<String>,
    pub rules: BTreeMap<String, Severity>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_files: 15,
            max_added_lines: 600,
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
        let candidate = match explicit {
            Some(p) => Some(p.to_path_buf()),
            None => {
                let local = Path::new("slopgate.toml");
                if local.exists() {
                    Some(local.to_path_buf())
                } else {
                    None
                }
            }
        };

        let Some(path) = candidate else {
            return Ok(Self::default());
        };

        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML in {}", path.display()))?;
        Ok(cfg)
    }

    pub fn severity_for(&self, rule_id: &str, default: Severity) -> Severity {
        self.rules.get(rule_id).copied().unwrap_or(default)
    }

    pub fn is_ignored(&self, path: &str) -> bool {
        let norm = path.replace('\\', "/");
        self.ignore.iter().any(|pat| {
            let clean = pat.trim_matches('/');
            if clean.is_empty() {
                return false;
            }
            norm == clean
                || norm.starts_with(&format!("{}/", clean))
                || norm.ends_with(&format!("/{}", clean))
                || norm.contains(&format!("/{}/", clean))
        })
    }
}
