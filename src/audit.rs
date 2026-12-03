use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use serde::Serialize;

use crate::cli::AuditFormat;
use crate::config::Config;
use crate::diff::{git_repo_root, git_show_blob, is_safe_relative_path, parse_unified_diff};
use crate::parser::Lang;
use crate::rules::{analyze_changes, SourceMode};

#[derive(Debug, Clone, Serialize)]
pub struct FlaggedCommit {
    pub sha: String,
    pub subject: String,
    pub files_scanned: usize,
    pub errors: usize,
    pub warnings: usize,
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditHistoryReport {
    pub repo: String,
    pub commits_requested: usize,
    pub commits_scanned: usize,
    pub total_files_scanned: usize,
    pub clean_commits: usize,
    pub flagged_commits: usize,
    pub blocked_commits: usize,
    pub warn_only_commits: usize,
    pub total_findings: usize,
    pub total_errors: usize,
    pub total_warnings: usize,
    pub flagged_commit_rate_pct: f64,
    pub error_commit_rate_pct: f64,
    pub elapsed_ms: f64,
    pub llm_tokens_used: u64,
    pub per_rule_counts: BTreeMap<String, usize>,
    pub flagged_details: Vec<FlaggedCommit>,
}

struct CommitAuditItem {
    index: usize,
    sha_short: String,
    subject: String,
    files_scanned: usize,
    errors: usize,
    warnings: usize,
    per_rule: BTreeMap<String, usize>,
}

pub fn run_audit_history(
    commits: usize,
    repo_opt: Option<&Path>,
    config_opt: Option<&Path>,
) -> Result<AuditHistoryReport> {
    if commits == 0 {
        bail!("--commits must be at least 1");
    }
    let start = Instant::now();
    let repo_root = git_repo_root(repo_opt).with_context(|| {
        format!(
            "not a git repository: {}",
            repo_opt
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| ".".to_string())
        )
    })?;

    let cfg = Config::load_from_dir(config_opt, &repo_root)?;
    let commit_list = list_recent_commits(&repo_root, commits)?;

    let mut items: Vec<CommitAuditItem> = commit_list
        .par_iter()
        .enumerate()
        .filter_map(|(idx, (full_sha, subject))| {
            let raw_diff = git_show_commit_diff(&repo_root, full_sha).ok()?;
            let mut changes = parse_unified_diff(&raw_diff);

            // Hydrate exact historical blobs at `<sha>:<path>` so AST rules match commit state.
            for fc in &mut changes {
                if fc.is_deleted || cfg.is_ignored(&fc.path) {
                    continue;
                }
                let lang = Lang::from_path(&fc.path);
                if (lang.is_ast_supported() || lang == Lang::Config)
                    && is_safe_relative_path(&fc.path)
                {
                    let spec = format!("{}:{}", full_sha, fc.path);
                    if let Some(blob) = git_show_blob(&repo_root, &spec, cfg.max_file_bytes) {
                        fc.source_override = Some(blob);
                    }
                }
            }

            let report = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
            let mut per_rule: BTreeMap<String, usize> = BTreeMap::new();
            for f in &report.findings {
                *per_rule.entry(f.rule_id.clone()).or_insert(0) += 1;
            }
            let sha_short: String = full_sha.chars().take(7).collect();
            Some(CommitAuditItem {
                index: idx,
                sha_short,
                subject: subject.clone(),
                files_scanned: report.files_scanned,
                errors: report.error_count,
                warnings: report.warn_count,
                per_rule,
            })
        })
        .collect();

    items.sort_by_key(|i| i.index);

    let commits_scanned = items.len();
    let mut total_files_scanned = 0usize;
    let mut flagged_commits = 0usize;
    let mut blocked_commits = 0usize;
    let mut warn_only_commits = 0usize;
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut per_rule_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut flagged_details: Vec<FlaggedCommit> = Vec::new();

    for item in items {
        total_files_scanned += item.files_scanned;
        total_errors += item.errors;
        total_warnings += item.warnings;
        for (rule_id, count) in &item.per_rule {
            *per_rule_counts.entry(rule_id.clone()).or_insert(0) += *count;
        }
        if item.errors > 0 || item.warnings > 0 {
            flagged_commits += 1;
            if item.errors > 0 {
                blocked_commits += 1;
            } else {
                warn_only_commits += 1;
            }
            let rules: Vec<String> = item
                .per_rule
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            flagged_details.push(FlaggedCommit {
                sha: item.sha_short,
                subject: item.subject,
                files_scanned: item.files_scanned,
                errors: item.errors,
                warnings: item.warnings,
                rules,
            });
        }
    }

    let clean_commits = commits_scanned.saturating_sub(flagged_commits);
    let total_findings = total_errors + total_warnings;
    let denom = commits_scanned.max(1) as f64;
    let flagged_commit_rate_pct = ((flagged_commits as f64 / denom) * 10000.0).round() / 100.0;
    let error_commit_rate_pct = ((blocked_commits as f64 / denom) * 10000.0).round() / 100.0;
    let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

    let repo_name = repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| repo_root.display().to_string());

    Ok(AuditHistoryReport {
        repo: repo_name,
        commits_requested: commits,
        commits_scanned,
        total_files_scanned,
        clean_commits,
        flagged_commits,
        blocked_commits,
        warn_only_commits,
        total_findings,
        total_errors,
        total_warnings,
        flagged_commit_rate_pct,
        error_commit_rate_pct,
        elapsed_ms,
        llm_tokens_used: 0,
        per_rule_counts,
        flagged_details,
    })
}

pub fn render_audit_history(report: &AuditHistoryReport, format: AuditFormat) -> String {
    match format {
        AuditFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        AuditFormat::Human => {
            let mut out = String::new();
            out.push_str(&format!(
                "SLOPGATE AUDIT-HISTORY ({}) · {} commits · {} files · {:.2}ms · 0 LLM tokens\n",
                report.repo, report.commits_scanned, report.total_files_scanned, report.elapsed_ms
            ));
            out.push_str(&format!(
                "  Clean commits    : {} / {} ({:.2}% clean)\n",
                report.clean_commits,
                report.commits_scanned,
                if report.commits_scanned == 0 {
                    100.0
                } else {
                    100.0 - report.flagged_commit_rate_pct
                }
            ));
            out.push_str(&format!(
                "  Flagged commits  : {} ({:.2}%) [{} blocking errors, {} warn-only]\n",
                report.flagged_commits,
                report.flagged_commit_rate_pct,
                report.blocked_commits,
                report.warn_only_commits
            ));
            out.push_str(&format!(
                "  Total findings   : {} ({} errors, {} warnings)\n",
                report.total_findings, report.total_errors, report.total_warnings
            ));

            if report.per_rule_counts.is_empty() {
                out.push_str("  Per-rule counts  : none (0 findings across audited commits)\n");
            } else {
                out.push_str("\n  Per-rule findings:\n");
                let mut sorted: Vec<(&String, &usize)> = report.per_rule_counts.iter().collect();
                sorted.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
                for (rule_id, count) in sorted {
                    out.push_str(&format!("    {:<18} {}\n", rule_id, count));
                }
            }

            if !report.flagged_details.is_empty() {
                out.push_str("\n  Flagged commits (up to 10 shown):\n");
                for fc in report.flagged_details.iter().take(10) {
                    let subj: String = fc.subject.chars().take(54).collect();
                    out.push_str(&format!(
                        "    {}  err={} warn={}  [{}]  {}\n",
                        fc.sha,
                        fc.errors,
                        fc.warnings,
                        fc.rules.join(","),
                        subj
                    ));
                }
            }
            out
        }
    }
}

fn list_recent_commits(repo_root: &Path, limit: usize) -> Result<Vec<(String, String)>> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args([
            "log",
            "--no-merges",
            "-n",
            &limit.to_string(),
            "--format=%H\t%s",
        ])
        .output()
        .context("failed to execute `git log`")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git log failed: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut commits = Vec::new();
    for line in stdout.lines() {
        if let Some((sha, subj)) = line.split_once('\t') {
            if !sha.trim().is_empty() {
                commits.push((sha.trim().to_string(), subj.trim().to_string()));
            }
        }
    }
    Ok(commits)
}

fn git_show_commit_diff(repo_root: &Path, sha: &str) -> Result<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args([
            "-c",
            "core.quotepath=false",
            "show",
            "--format=",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-U0",
            sha,
            "--",
        ])
        .output()
        .context("failed to execute `git show`")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git show failed for {}: {}", sha, stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
