pub mod ast;
pub mod diff_delta;
pub mod line;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use rayon::prelude::*;
use regex::Regex;
use serde::Serialize;

use crate::config::{Config, Severity};
use crate::diff::{git_show_blob, is_safe_relative_path, read_safe_repo_file, FileChange};
use crate::parser::{is_test_file, parse_tree, Lang};
use crate::rules::ast::{run_ast_rules, SourceIndex};
use crate::rules::diff_delta::{run_diff_bloat_rule, run_file_diff_delta_rules};
use crate::rules::line::{has_tautology_in_code, run_line_rules};

const MAX_RECONSTRUCT_LINES: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceMode {
    /// Load files from disk inside `repo_root` (working-tree diff).
    WorkingTree,
    /// Load blobs from git index via `git show :<path>` (`--staged`).
    Staged,
    /// Load blobs from `HEAD` via `git show HEAD:<path>` (`--base`).
    Head,
    /// Do not touch disk/git (used for `--diff-file` and benchmarks).
    None,
}

#[derive(Debug, Clone, Copy)]
pub struct RuleMeta {
    pub id: &'static str,
    pub default_severity: Severity,
    pub engine: &'static str,
    pub description: &'static str,
}

pub fn built_in_rules() -> &'static [RuleMeta] {
    &[
        RuleMeta {
            id: "empty-catch",
            default_severity: Severity::Error,
            engine: "AST",
            description: "Empty catch/except/Err(_)/if err != nil {} or swallowed _ = fn() silently hides errors.",
        },
        RuleMeta {
            id: "test-weakening",
            default_severity: Severity::Error,
            engine: "Diff+AST",
            description:
                "Added test.skip/#[ignore]/t.Skip/it.todo, deleted test file, or net assertions removed.",
        },
        RuleMeta {
            id: "hollow-test",
            default_severity: Severity::Error,
            engine: "AST",
            description:
                "Newly added test function contains zero assertions, expects, panics, or verification calls.",
        },
        RuleMeta {
            id: "tautology-assert",
            default_severity: Severity::Error,
            engine: "AST+Pattern",
            description:
                "Tautological assertion (expect(true).toBe(true), assert True, assert_eq!(1, 1)).",
        },
        RuleMeta {
            id: "lint-bypass",
            default_severity: Severity::Error,
            engine: "AST+Diff",
            description:
                "Added @ts-ignore/@ts-expect-error, eslint/biome-ignore, #[allow(warnings)], or # noqa.",
        },
        RuleMeta {
            id: "placeholder-impl",
            default_severity: Severity::Error,
            engine: "AST+Diff",
            description:
                "Added unimplemented!(), todo!(), NotImplementedError, panic(\"TODO\"), TODO: implement, or truncation slop.",
        },
        RuleMeta {
            id: "hardcoded-secret",
            default_severity: Severity::Error,
            engine: "Diff",
            description:
                "Added API token, DB password URL, or private key literal (redacted in output).",
        },
        RuleMeta {
            id: "debug-leftover",
            default_severity: Severity::Warn,
            engine: "AST+Diff",
            description:
                "Added dbg!(), debugger, breakpoint(), or debug console.log/print in non-test code.",
        },
        RuleMeta {
            id: "guard-removal",
            default_severity: Severity::Warn,
            engine: "Diff",
            description:
                "Removed an existing null/auth/error guard without adding a replacement guard.",
        },
        RuleMeta {
            id: "comment-slop",
            default_severity: Severity::Warn,
            engine: "AST+Diff",
            description:
                "Generic LLM comment restating obvious code (e.g. '// Initialize the ...').",
        },
        RuleMeta {
            id: "thin-wrapper",
            default_severity: Severity::Warn,
            engine: "AST",
            description:
                "Single-statement pass-through wrapper function with exact parameter forwarding.",
        },
        RuleMeta {
            id: "dep-bloat",
            default_severity: Severity::Warn,
            engine: "Diff",
            description:
                "New dependency added to package.json or Cargo.toml (ignores version bumps).",
        },
        RuleMeta {
            id: "diff-bloat",
            default_severity: Severity::Warn,
            engine: "Diff",
            description: "Diff exceeds max_files or max_added_lines threshold.",
        },
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub file: String,
    pub line: usize,
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub files_scanned: usize,
    pub error_count: usize,
    pub warn_count: usize,
    pub elapsed_ms: f64,
    pub llm_tokens_used: u64,
    pub findings: Vec<Finding>,
}

impl ScanReport {
    pub fn is_blocked(&self, strict: bool) -> bool {
        self.error_count > 0 || (strict && self.warn_count > 0)
    }
}

pub type SuppressionMap = HashMap<usize, HashSet<String>>;

pub(crate) struct FileScanCtx<'a> {
    pub fc: &'a FileChange,
    pub lang: Lang,
    pub in_test_file: bool,
    pub source_opt: Option<&'a str>,
    pub source_idx: Option<&'a SourceIndex>,
    pub suppressions: &'a SuppressionMap,
    pub cfg: &'a Config,
}

pub(crate) struct CompiledPatterns {
    pub test_skip: Regex,
    pub go_test_skip: Regex,
    pub assert_call: Regex,
    pub tautology_literal: Regex,
    pub tautology_expect: Regex,
    pub tautology_assert_eq: Regex,
    pub tautology_go_equal: Regex,
    pub lint_bypass: Regex,
    pub placeholder_code: Regex,
    pub placeholder_comment: Regex,
    pub secret: Regex,
    pub debug_left: Regex,
    pub guard_line: Regex,
    pub comment_slop: Regex,
    pub dep_entry_json: Regex,
    pub dep_entry_toml: Regex,
    pub inline_suppress: Regex,
}

pub(crate) fn patterns() -> &'static CompiledPatterns {
    static PATS: OnceLock<CompiledPatterns> = OnceLock::new();
    PATS.get_or_init(|| CompiledPatterns {
        test_skip: Regex::new(
            r"\b(?:it|test|describe)\.(?:skip|todo)\s*\(|\b(?:xit|xtest|xdescribe)\s*\(|@pytest\.mark\.skip\b|\bpytest\.skip\s*\(|@unittest\.skip\b|#\[\s*ignore\b",
        )
        .unwrap(),
        go_test_skip: Regex::new(r"\b(?:t|b|tb)\.Skip(?:Now|f)?\s*\(").unwrap(),
        assert_call: Regex::new(
            r"\b(?:expect|assert|assert_eq|assert_ne|assertEqual|assertTrue|assertFalse)\s*!?\s*\(|\bassert\s+\S|\b(?:t|b|tb)\.(?:Error|Errorf|Fatal|Fatalf|Fail|FailNow)\s*\(|\b(?:assert|require)\.[A-Z][A-Za-z0-9_]*\s*\(",
        )
        .unwrap(),
        tautology_literal: Regex::new(
            r"\bassert\s+True\s*(?:$|#|;|,)|\bassert\s+1\s*==\s*1\b|\bassert!\s*\(\s*true\s*\)|\b(?:assert|require)\.True\s*\([^,]+,\s*true\s*\)",
        )
        .unwrap(),
        tautology_expect: Regex::new(
            r"expect\s*\(\s*([A-Za-z0-9_]+)\s*\)\s*\.\s*(?:toBe|toEqual)\s*\(\s*([A-Za-z0-9_]+)\s*\)",
        )
        .unwrap(),
        tautology_assert_eq: Regex::new(
            r"assert_eq!\s*\(\s*([A-Za-z0-9_]+)\s*,\s*([A-Za-z0-9_]+)\s*\)",
        )
        .unwrap(),
        tautology_go_equal: Regex::new(
            r"\b(?:assert|require)\.Equal\s*\([^,]+,\s*([A-Za-z0-9_]+)\s*,\s*([A-Za-z0-9_]+)\s*\)",
        )
        .unwrap(),
        lint_bypass: Regex::new(
            r"@ts-ignore\b|@ts-expect-error\b|@ts-nocheck\b|eslint-disable\b|biome-ignore\b|#!?\[\s*allow\s*\(\s*(?:warnings|clippy::all)\s*\)\s*\]|#\s*(?:ruff:\s*)?noqa\s*$|#\s*type:\s*ignore\s*$|#\s*pylint:\s*disable=|//\s*nolint(?::all)?\s*$",
        )
        .unwrap(),
        placeholder_code: Regex::new(
            r#"(?i)\bunimplemented!\s*\(|\btodo!\s*\(|\braise\s+NotImplementedError\b|throw\s+new\s+Error\s*\(\s*['"][^'"]*not\s+implemented|\bpanic\s*\(\s*["`][^"`]*(?:not\s+implemented|\btodo\b)"#,
        )
        .unwrap(),
        placeholder_comment: Regex::new(
            r"(?i)(?://|#|/\*)\s*TODO:\s*implement\b|(?://|#|/\*)\s*\.{3}\s*(?:rest\s+of\s+(?:the\s+)?(?:implementation|code|file|logic)|remaining\s+(?:code|implementation|methods?)|unchanged\s+code)",
        )
        .unwrap(),
        secret: Regex::new(
            r#"(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-proj-[A-Za-z0-9\-_]{20,}|sk-ant-[A-Za-z0-9\-_]{20,}|[sr]k_live_[0-9A-Za-z]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----|xox[baprs]-[A-Za-z0-9\-]{10,}|AIza[0-9A-Za-z\-_]{35}|(?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?|rediss?)://[^/\s:@'"]+:[^/\s@'"]{4,}@[^\s'"]+|\b\d{8,10}:AA[A-Za-z0-9_-]{33}\b|\bnpm_[A-Za-z0-9]{36}\b|\bpypi-AgEIcHlwaS5vcmc[A-Za-z0-9\-_]{20,}\b|\bhf_[A-Za-z0-9]{30,}\b)"#,
        )
        .unwrap(),
        debug_left: Regex::new(
            r"(?i)\bdbg!\s*\(|\bdebugger\s*;|\bbreakpoint\s*\(\s*\)|\bpdb\.set_trace\s*\(\s*\)|console\.log\s*\(\s*['\x22](?:debug|here|test123)\b|\bprint\s*\(\s*['\x22](?:debug\b|here[!.\s]*['\x22]|test123\b)|fmt\.Print(?:ln|f)?\s*\(\s*[\x22`](?:debug\b|here[!.\s]*[\x22`]|test123\b)",
        )
        .unwrap(),
        guard_line: Regex::new(
            r"\bif\s*\(\s*!|\bis\s+None\s*:|\bif\s+not\s+\w|\bif\s+let\s+Err\s*\(|\breturn\s+Err\s*\(|\bthrow\s+new\s+\w*Error|\.(?:ok_or|ok_or_else)\s*\(|===?\s*(?:null|undefined)\b|[^\s?]\?\s*[;,\)]|\bif\s+\w+\s*!=\s*nil\b",
        )
        .unwrap(),
        comment_slop: Regex::new(
            r"(?i)^\s*(?://|#)\s*(?:initialize|define|return|import|handle|set|create|get)\s+the\s+\w+|^\s*(?://|#)\s*this\s+function\s+(?:takes|returns|handles|is\s+used\s+to)\b",
        )
        .unwrap(),
        dep_entry_json: Regex::new(r#"^\s*"[a-zA-Z0-9@/_.-]+"\s*:\s*"[\^~0-9*][^"]*""#).unwrap(),
        dep_entry_toml: Regex::new(r#"^\s*[a-zA-Z0-9_-]+\s*=\s*(?:"[0-9][^"]*"|\{\s*version\s*=)"#)
            .unwrap(),
        inline_suppress: Regex::new(
            r"(?://|#|/\*)\s*slopgate-ignore\[([^\]]+)\]\s*:\s*(.+)",
        )
        .unwrap(),
    })
}

pub fn analyze_changes(
    changes: &[FileChange],
    cfg: &Config,
    repo_root: Option<&Path>,
    is_diff_mode: bool,
    source_mode: SourceMode,
) -> ScanReport {
    let start = Instant::now();
    let active: Vec<&FileChange> = changes
        .iter()
        .filter(|c| !cfg.is_ignored(&c.path))
        .collect();

    let mut findings: Vec<Finding> = active
        .par_iter()
        .flat_map(|fc| scan_single_file(fc, cfg, repo_root, source_mode))
        .collect();

    // #12 diff-bloat (only in diff mode)
    run_diff_bloat_rule(&active, is_diff_mode, cfg, &mut findings);

    findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });

    let error_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warn_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Warn)
        .count();

    ScanReport {
        files_scanned: active.len(),
        error_count,
        warn_count,
        elapsed_ms: (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
        llm_tokens_used: 0,
        findings,
    }
}

fn scan_single_file(
    fc: &FileChange,
    cfg: &Config,
    repo_root: Option<&Path>,
    source_mode: SourceMode,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let lang = Lang::from_path(&fc.path);
    let in_test_file = is_test_file(&fc.path);

    let needs_ast =
        lang.is_ast_supported() && (!fc.added_lines.is_empty() || !fc.removed_lines.is_empty());
    let loaded_source = if needs_ast || lang == Lang::Config {
        load_source(fc, repo_root, source_mode, cfg.max_file_bytes)
    } else {
        None
    };

    let mut sorted_added_lines: Vec<usize> = fc.added_lines.iter().map(|(l, _)| *l).collect();
    sorted_added_lines.sort_unstable();
    sorted_added_lines.dedup();

    // Parse AST once when supported and needed
    let parsed = if needs_ast {
        loaded_source.as_ref().and_then(|(src, aligned)| {
            parse_tree(lang, src).map(|tree| {
                let idx = if *aligned {
                    Some(SourceIndex::build(lang, &tree, src))
                } else {
                    None
                };
                (tree, idx)
            })
        })
    } else {
        None
    };

    let source_ref = loaded_source.as_ref().map(|(s, _)| s.as_str());
    let source_idx = parsed.as_ref().and_then(|(_, idx)| idx.as_ref());
    let suppressions = collect_suppressions(fc, source_ref, source_idx);

    let ctx = FileScanCtx {
        fc,
        lang,
        in_test_file,
        source_opt: source_ref,
        source_idx,
        suppressions: &suppressions,
        cfg,
    };

    // 1. Line-based rules (AST-gated)
    run_line_rules(&ctx, &mut out);

    // 2. Per-file diff-delta rules (test-weakening net assertions / deleted tests, guard-removal, dep-bloat)
    run_file_diff_delta_rules(&ctx, &mut out);

    // 3. Tree-sitter AST rules (empty-catch, hollow-test, thin-wrapper)
    if !fc.added_lines.is_empty() {
        let ast_rules_active = enabled(cfg, "empty-catch", Severity::Error).is_some()
            || enabled(cfg, "hollow-test", Severity::Error).is_some()
            || (!in_test_file && enabled(cfg, "thin-wrapper", Severity::Warn).is_some());
        if ast_rules_active {
            if let (Some((src, aligned)), Some((tree, _))) = (&loaded_source, &parsed) {
                let fallback_idx = SourceIndex::default();
                let idx_ref = source_idx.unwrap_or(&fallback_idx);
                if *aligned {
                    run_ast_rules(&ctx, tree, src, &sorted_added_lines, idx_ref, &mut out);
                } else {
                    // Compact-reconstructed source: all lines in `src` are added lines
                    let all_lines: Vec<usize> = (1..=src.lines().count().max(1)).collect();
                    run_ast_rules(&ctx, tree, src, &all_lines, idx_ref, &mut out);
                }
            }
        }
    }

    out
}

/// Returns `(source_text, is_line_aligned)`.
fn load_source(
    fc: &FileChange,
    repo_root: Option<&Path>,
    source_mode: SourceMode,
    max_bytes: usize,
) -> Option<(String, bool)> {
    if let Some(src) = &fc.source_override {
        if src.len() <= max_bytes {
            return Some((src.clone(), true));
        }
        return None;
    }

    if let Some(root) = repo_root {
        match source_mode {
            SourceMode::Staged => {
                if is_safe_relative_path(&fc.path) {
                    let spec = format!(":{}", fc.path);
                    if let Some(blob) = git_show_blob(root, &spec, max_bytes) {
                        return Some((blob, true));
                    }
                }
            }
            SourceMode::Head => {
                if is_safe_relative_path(&fc.path) {
                    let spec = format!("HEAD:{}", fc.path);
                    if let Some(blob) = git_show_blob(root, &spec, max_bytes) {
                        return Some((blob, true));
                    }
                }
            }
            SourceMode::WorkingTree => {
                if let Some(disk) = read_safe_repo_file(root, &fc.path, max_bytes) {
                    return Some((disk, true));
                }
            }
            SourceMode::None => {}
        }
    }

    // Reconstruct source from diff hunks when scanning standalone diff files,
    // strictly capped against OOM (e.g. malicious `@@ -1,1 +500000000,1 @@`).
    if fc.added_lines.is_empty() {
        return None;
    }
    let total_text_bytes: usize = fc.added_lines.iter().map(|(_, s)| s.len() + 1).sum();
    if total_text_bytes > max_bytes {
        return None;
    }
    let max_line = fc.added_lines.iter().map(|(l, _)| *l).max().unwrap_or(0);
    if max_line <= MAX_RECONSTRUCT_LINES && max_line + total_text_bytes <= max_bytes {
        let mut lines = vec![String::new(); max_line];
        for (line_no, text) in &fc.added_lines {
            if *line_no > 0 && *line_no <= lines.len() {
                lines[*line_no - 1] = text.clone();
            }
        }
        Some((lines.join("\n"), true))
    } else {
        // Fallback: compact join without padding millions of empty lines
        let joined: String = fc
            .added_lines
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Some((joined, false))
    }
}

pub(crate) fn collect_suppressions(
    fc: &FileChange,
    source_opt: Option<&str>,
    source_idx: Option<&SourceIndex>,
) -> SuppressionMap {
    let mut map: SuppressionMap = HashMap::new();
    let pats = patterns();

    let mut parse_line = |line_no: usize, raw: &str| {
        if let Some(cap) = pats.inline_suppress.captures(raw) {
            let Some(full) = cap.get(0) else { return };
            // If we have an AST index, ignore `slopgate-ignore` inside string literals.
            if let Some(idx) = source_idx {
                if let Some(lb) = idx.line_byte_offset(line_no) {
                    if idx.is_in_string(lb + full.start()) {
                        return;
                    }
                }
            }
            let rules_raw = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let reason_raw = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            let reason = reason_raw.trim_end_matches("*/").trim();
            // Mandatory reason: at least 3 non-whitespace characters
            if reason.len() < 3 {
                return;
            }
            for rule_id in rules_raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                map.entry(line_no).or_default().insert(rule_id.to_string());
                map.entry(line_no + 1)
                    .or_default()
                    .insert(rule_id.to_string());
            }
        }
    };

    if let Some(src) = source_opt {
        for (idx, line) in src.lines().enumerate() {
            parse_line(idx + 1, line);
        }
    } else {
        for (line_no, line) in &fc.added_lines {
            parse_line(*line_no, line);
        }
    }

    map
}

pub(crate) fn is_suppressed(map: &SuppressionMap, line_no: usize, rule_id: &str) -> bool {
    map.get(&line_no)
        .is_some_and(|set| set.contains(rule_id) || set.contains("*"))
}

pub(crate) fn is_tautology_line(line: &str) -> bool {
    has_tautology_in_code(line.trim(), &|_| true)
}

pub(crate) fn enabled(cfg: &Config, rule_id: &str, default: Severity) -> Option<Severity> {
    let sev = cfg.severity_for(rule_id, default);
    if sev == Severity::Off {
        None
    } else {
        Some(sev)
    }
}

/// Placeholder check MUST be invoked ONLY on the matched secret token substring,
/// never on the surrounding line (so `https://api.example.com?key=ghp_REAL...` is NOT bypassed).
/// For database URLs (`scheme://user:pass@host/db`), checks only the password component.
pub(crate) fn looks_like_placeholder_secret(matched_token: &str) -> bool {
    let target = if let Some((_, rest)) = matched_token.split_once("://") {
        if let Some((userinfo, _host)) = rest.split_once('@') {
            if let Some((_, pass)) = userinfo.split_once(':') {
                pass
            } else {
                matched_token
            }
        } else {
            matched_token
        }
    } else {
        matched_token
    };
    let upper = target.to_ascii_uppercase();
    upper.contains("EXAMPLE")
        || upper.contains("DUMMY")
        || upper.contains("YOUR_KEY")
        || upper.contains("YOUR_TOKEN")
        || upper.contains("XXXX")
        || upper.contains("PLACEHOLDER")
}

pub(crate) fn trim_snippet(s: &str) -> String {
    let max = 88;
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

/// Redact every matched secret in `s` keeping at most 4 prefix chars + `***[REDACTED]`.
/// Guarantees zero secret leakage across human, agent, json, sarif, and github outputs.
pub fn redact_snippet(s: &str) -> String {
    let pats = patterns();
    let redacted = pats.secret.replace_all(s, |caps: &regex::Captures<'_>| {
        let m = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        if m.starts_with("-----BEGIN ") {
            "----***[REDACTED]".to_string()
        } else {
            let prefix: String = m.chars().take(4).collect();
            format!("{}***[REDACTED]", prefix)
        }
    });
    trim_snippet(&redacted)
}
