use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use rayon::prelude::*;
use regex::Regex;
use serde::Serialize;

use crate::config::{Config, Severity};
use crate::diff::FileChange;
use crate::parser::{is_test_file, parse_tree, walk_ast, Lang};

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
            description: "Empty catch/except/Err(_) block silently swallows errors.",
        },
        RuleMeta {
            id: "test-weakening",
            default_severity: Severity::Error,
            engine: "Diff+AST",
            description: "Added test.skip/#[ignore] or net assertions removed from a test file.",
        },
        RuleMeta {
            id: "tautology-assert",
            default_severity: Severity::Error,
            engine: "Pattern",
            description:
                "Tautological assertion (expect(true).toBe(true), assert True, assert_eq!(x, x)).",
        },
        RuleMeta {
            id: "lint-bypass",
            default_severity: Severity::Error,
            engine: "Diff",
            description:
                "Added @ts-ignore, @ts-nocheck, eslint-disable, #[allow(warnings)], or bare # noqa.",
        },
        RuleMeta {
            id: "placeholder-impl",
            default_severity: Severity::Error,
            engine: "Diff",
            description:
                "Added unimplemented!(), todo!(), NotImplementedError, or TODO: implement stub.",
        },
        RuleMeta {
            id: "hardcoded-secret",
            default_severity: Severity::Error,
            engine: "Diff",
            description: "Added API token, cloud key, or private key literal in diff.",
        },
        RuleMeta {
            id: "debug-leftover",
            default_severity: Severity::Warn,
            engine: "Diff",
            description: "Added dbg!(), breakpoint(), or debug console.log/print in non-test code.",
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
            engine: "Diff",
            description:
                "Generic LLM comment restating obvious code (e.g. '// Initialize the ...').",
        },
        RuleMeta {
            id: "thin-wrapper",
            default_severity: Severity::Warn,
            engine: "AST",
            description: "Single-statement pass-through wrapper function with zero added logic.",
        },
        RuleMeta {
            id: "dep-bloat",
            default_severity: Severity::Warn,
            engine: "Diff",
            description: "New dependency added to package.json or Cargo.toml (verify necessity).",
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

struct CompiledPatterns {
    test_skip: Regex,
    assert_call: Regex,
    tautology: Regex,
    tautology_same_expect: Regex,
    tautology_same_assert_eq: Regex,
    lint_bypass: Regex,
    placeholder: Regex,
    secret: Regex,
    debug_left: Regex,
    guard_line: Regex,
    comment_slop: Regex,
    dep_entry_json: Regex,
    dep_entry_toml: Regex,
}

fn patterns() -> &'static CompiledPatterns {
    static PATS: OnceLock<CompiledPatterns> = OnceLock::new();
    PATS.get_or_init(|| CompiledPatterns {
        test_skip: Regex::new(
            r"\b(?:it|test|describe)\.skip\s*\(|\b(?:xit|xtest|xdescribe)\s*\(|@pytest\.mark\.skip|@unittest\.skip|#\[\s*ignore\b",
        )
        .unwrap(),
        assert_call: Regex::new(
            r"\b(?:expect|assert|assert_eq|assert_ne|assertEqual|assertTrue|assertFalse)\s*!?\s*\(|\bassert\s+\S",
        )
        .unwrap(),
        tautology: Regex::new(
            r"expect\s*\(\s*(?:true|false|1|0)\s*\)\s*\.\s*(?:toBe|toEqual)\s*\(\s*(?:true|false|1|0)\s*\)|\bassert\s+True\b|\bassert\s+1\s*==\s*1\b|\bassert!\s*\(\s*true\s*\)",
        )
        .unwrap(),
        tautology_same_expect: Regex::new(
            r"expect\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)\s*\.\s*(?:toBe|toEqual)\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)",
        )
        .unwrap(),
        tautology_same_assert_eq: Regex::new(
            r"assert_eq!\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*,\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)",
        )
        .unwrap(),
        lint_bypass: Regex::new(
            r"@ts-ignore\b|@ts-nocheck\b|eslint-disable\b|#\[\s*allow\s*\(\s*(?:warnings|clippy::all)\s*\)\s*\]|#\s*noqa\s*$|#\s*type:\s*ignore\s*$|#\s*pylint:\s*disable=",
        )
        .unwrap(),
        placeholder: Regex::new(
            r"(?i)\bunimplemented!\s*\(|\btodo!\s*\(|\braise\s+NotImplementedError\b|throw\s+new\s+Error\s*\(\s*['\x22][^'\x22]*not\s+implemented|(?://|#)\s*TODO:\s*implement\b",
        )
        .unwrap(),
        secret: Regex::new(
            r"(?:ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-proj-[A-Za-z0-9\-_]{20,}|sk-ant-[A-Za-z0-9\-_]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----|xox[baprs]-[A-Za-z0-9\-]{10,}|AIza[0-9A-Za-z\-_]{35})",
        )
        .unwrap(),
        debug_left: Regex::new(
            r"(?i)\bdbg!\s*\(|\bbreakpoint\s*\(\s*\)|\bpdb\.set_trace\s*\(\s*\)|console\.log\s*\(\s*['\x22](?:debug|here|test123)|\bprint\s*\(\s*['\x22](?:debug|here)",
        )
        .unwrap(),
        guard_line: Regex::new(
            r"\bif\s*\(\s*!|\bis\s+None\s*:|\bif\s+let\s+Err\s*\(|\breturn\s+Err\s*\(|\bthrow\s+new\s+\w*Error",
        )
        .unwrap(),
        comment_slop: Regex::new(
            r"(?i)^\s*(?://|#)\s*(?:initialize|define|return|import|handle|set|create|get)\s+the\s+\w+|^\s*(?://|#)\s*this\s+function\s+(?:takes|returns|handles|is\s+used\s+to)\b",
        )
        .unwrap(),
        dep_entry_json: Regex::new(r#"^\s*"[a-zA-Z0-9@/_.-]+"\s*:\s*"[\^~0-9*][^"]*""#).unwrap(),
        dep_entry_toml: Regex::new(r#"^\s*[a-zA-Z0-9_-]+\s*=\s*(?:"[0-9][^"]*"|\{\s*version\s*=)"#)
            .unwrap(),
    })
}

pub fn analyze_changes(
    changes: &[FileChange],
    cfg: &Config,
    repo_root: Option<&Path>,
) -> ScanReport {
    let start = Instant::now();
    let active: Vec<&FileChange> = changes
        .iter()
        .filter(|c| !cfg.is_ignored(&c.path))
        .collect();

    let mut findings: Vec<Finding> = active
        .par_iter()
        .flat_map(|fc| scan_single_file(fc, cfg, repo_root))
        .collect();

    // #12 diff-bloat (diff-level rule)
    let sev = cfg.severity_for("diff-bloat", Severity::Warn);
    if sev != Severity::Off {
        let total_added: usize = active.iter().map(|c| c.added_lines.len()).sum();
        if active.len() > cfg.max_files || total_added > cfg.max_added_lines {
            findings.push(Finding {
                file: "<diff>".to_string(),
                line: 1,
                rule_id: "diff-bloat".to_string(),
                severity: sev,
                message: format!(
                    "Diff touches {} files and {} added lines (thresholds: {} files / {} lines).",
                    active.len(),
                    total_added,
                    cfg.max_files,
                    cfg.max_added_lines
                ),
                snippet: String::new(),
            });
        }
    }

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

fn scan_single_file(fc: &FileChange, cfg: &Config, repo_root: Option<&Path>) -> Vec<Finding> {
    let mut out = Vec::new();
    let pats = patterns();
    let lang = Lang::from_path(&fc.path);
    let in_test = is_test_file(&fc.path);

    let added_set: HashSet<usize> = fc.added_lines.iter().map(|(l, _)| *l).collect();

    // Line-based rules over added lines
    for (line_no, text) in &fc.added_lines {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }

        // #2 test-weakening (explicit skip/ignore)
        if let Some(sev) = enabled(cfg, "test-weakening", Severity::Error) {
            if pats.test_skip.is_match(trimmed) {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "test-weakening".into(),
                    severity: sev,
                    message:
                        "Added skipped/ignored test; fix the failing test instead of silencing it."
                            .into(),
                    snippet: trim_snippet(trimmed),
                });
            }
        }

        // #3 tautology-assert
        if let Some(sev) = enabled(cfg, "tautology-assert", Severity::Error) {
            let is_taut = pats.tautology.is_match(trimmed)
                || pats
                    .tautology_same_expect
                    .captures(trimmed)
                    .is_some_and(|c| c[1] == c[2])
                || pats
                    .tautology_same_assert_eq
                    .captures(trimmed)
                    .is_some_and(|c| c[1] == c[2]);
            if is_taut {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "tautology-assert".into(),
                    severity: sev,
                    message: "Tautological assertion always passes; assert real behavior instead."
                        .into(),
                    snippet: trim_snippet(trimmed),
                });
            }
        }

        // #4 lint-bypass
        if let Some(sev) = enabled(cfg, "lint-bypass", Severity::Error) {
            if pats.lint_bypass.is_match(trimmed) {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "lint-bypass".into(),
                    severity: sev,
                    message:
                        "Added lint/type suppression in diff; resolve the underlying diagnostic."
                            .into(),
                    snippet: trim_snippet(trimmed),
                });
            }
        }

        // #5 placeholder-impl
        if let Some(sev) = enabled(cfg, "placeholder-impl", Severity::Error) {
            if pats.placeholder.is_match(trimmed) {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "placeholder-impl".into(),
                    severity: sev,
                    message: "Added unimplemented placeholder stub in diff.".into(),
                    snippet: trim_snippet(trimmed),
                });
            }
        }

        // #6 hardcoded-secret
        if let Some(sev) = enabled(cfg, "hardcoded-secret", Severity::Error) {
            if pats.secret.is_match(trimmed) && !looks_like_placeholder_secret(trimmed) {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "hardcoded-secret".into(),
                    severity: sev,
                    message: "Potential hardcoded secret or private key detected in diff.".into(),
                    snippet: redact_snippet(trimmed),
                });
            }
        }

        // #7 debug-leftover (non-test files)
        if !in_test {
            if let Some(sev) = enabled(cfg, "debug-leftover", Severity::Warn) {
                if pats.debug_left.is_match(trimmed) {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: "debug-leftover".into(),
                        severity: sev,
                        message: "Debug logging/breakpoint leftover in non-test code.".into(),
                        snippet: trim_snippet(trimmed),
                    });
                }
            }
        }

        // #9 comment-slop
        if let Some(sev) = enabled(cfg, "comment-slop", Severity::Warn) {
            if pats.comment_slop.is_match(trimmed) {
                out.push(Finding {
                    file: fc.path.clone(),
                    line: *line_no,
                    rule_id: "comment-slop".into(),
                    severity: sev,
                    message: "Generic AI narration comment adds noise; explain 'why' or delete it."
                        .into(),
                    snippet: trim_snippet(trimmed),
                });
            }
        }

        // #11 dep-bloat (package.json / Cargo.toml)
        if lang == Lang::Config {
            if let Some(sev) = enabled(cfg, "dep-bloat", Severity::Warn) {
                let lower = fc.path.to_ascii_lowercase();
                let is_dep = if lower.ends_with("package.json") {
                    pats.dep_entry_json.is_match(trimmed)
                        && !trimmed.starts_with("\"version\"")
                        && !trimmed.starts_with("\"node\"")
                } else if lower.ends_with("cargo.toml") {
                    pats.dep_entry_toml.is_match(trimmed)
                        && !trimmed.starts_with("version")
                        && !trimmed.starts_with("edition")
                        && !trimmed.starts_with("rust-version")
                } else {
                    false
                };
                if is_dep {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: "dep-bloat".into(),
                        severity: sev,
                        message:
                            "New dependency added in manifest; verify stdlib cannot handle this."
                                .into(),
                        snippet: trim_snippet(trimmed),
                    });
                }
            }
        }
    }

    // #2 test-weakening (net removed assertions in test files)
    if in_test {
        if let Some(sev) = enabled(cfg, "test-weakening", Severity::Error) {
            let removed_asserts = fc
                .removed_lines
                .iter()
                .filter(|(_, l)| pats.assert_call.is_match(l))
                .count();
            let added_asserts = fc
                .added_lines
                .iter()
                .filter(|(_, l)| pats.assert_call.is_match(l))
                .count();
            if removed_asserts > added_asserts {
                let line = fc
                    .added_lines
                    .first()
                    .or_else(|| fc.removed_lines.first())
                    .map(|(l, _)| *l)
                    .unwrap_or(1);
                out.push(Finding {
                    file: fc.path.clone(),
                    line,
                    rule_id: "test-weakening".into(),
                    severity: sev,
                    message: format!(
                        "Removed {} assertion(s) while adding only {} in test file.",
                        removed_asserts, added_asserts
                    ),
                    snippet: String::new(),
                });
            }
        }
    }

    // #8 guard-removal (non-test code)
    if !in_test && !fc.removed_lines.is_empty() {
        if let Some(sev) = enabled(cfg, "guard-removal", Severity::Warn) {
            let removed_guards: Vec<&(usize, String)> = fc
                .removed_lines
                .iter()
                .filter(|(_, l)| pats.guard_line.is_match(l))
                .collect();
            let added_guards = fc
                .added_lines
                .iter()
                .filter(|(_, l)| pats.guard_line.is_match(l))
                .count();
            if removed_guards.len() > added_guards {
                if let Some((line, snippet)) = removed_guards.first() {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line,
                        rule_id: "guard-removal".into(),
                        severity: sev,
                        message: format!(
                            "Removed {} guard check(s) with only {} added back; verify error/auth handling.",
                            removed_guards.len(),
                            added_guards
                        ),
                        snippet: trim_snippet(snippet.trim()),
                    });
                }
            }
        }
    }

    // AST Rules (#1 empty-catch & #10 thin-wrapper) via tree-sitter
    if lang.is_ast_supported() && !fc.added_lines.is_empty() {
        let source = load_source_for_ast(fc, repo_root);
        if let Some(tree) = parse_tree(lang, &source) {
            let src_bytes = source.as_bytes();
            let empty_catch_sev = enabled(cfg, "empty-catch", Severity::Error);
            let thin_wrapper_sev = if in_test {
                None
            } else {
                enabled(cfg, "thin-wrapper", Severity::Warn)
            };

            walk_ast(tree.root_node(), &mut |node| {
                let start_line = node.start_position().row + 1;
                let end_line = node.end_position().row + 1;
                let touches_added = (start_line..=end_line).any(|l| added_set.contains(&l));
                if !touches_added {
                    return;
                }

                if let Some(sev) = empty_catch_sev {
                    if is_empty_catch(lang, node, src_bytes) {
                        let snippet = node
                            .utf8_text(src_bytes)
                            .unwrap_or("")
                            .lines()
                            .next()
                            .unwrap_or("")
                            .trim();
                        out.push(Finding {
                            file: fc.path.clone(),
                            line: start_line,
                            rule_id: "empty-catch".into(),
                            severity: sev,
                            message: "Empty catch/except/Err(_) block silently swallows error; handle or propagate it.".into(),
                            snippet: trim_snippet(snippet),
                        });
                    }
                }

                if let Some(sev) = thin_wrapper_sev {
                    if added_set.contains(&start_line) && is_thin_wrapper(lang, node) {
                        let snippet = node
                            .utf8_text(src_bytes)
                            .unwrap_or("")
                            .lines()
                            .next()
                            .unwrap_or("")
                            .trim();
                        out.push(Finding {
                            file: fc.path.clone(),
                            line: start_line,
                            rule_id: "thin-wrapper".into(),
                            severity: sev,
                            message: "Single-statement pass-through wrapper adds indirection without logic.".into(),
                            snippet: trim_snippet(snippet),
                        });
                    }
                }
            });
        }
    }

    out
}

fn load_source_for_ast(fc: &FileChange, repo_root: Option<&Path>) -> String {
    if let Some(src) = &fc.source_override {
        return src.clone();
    }
    if let Some(root) = repo_root {
        let candidate = root.join(&fc.path);
        if let Ok(disk) = fs::read_to_string(candidate) {
            return disk;
        }
    }
    // Reconstruct line-aligned source from diff hunks when scanning standalone diff files
    let max_line = fc.added_lines.iter().map(|(l, _)| *l).max().unwrap_or(0);
    let mut lines = vec![String::new(); max_line];
    for (line_no, text) in &fc.added_lines {
        if *line_no > 0 && *line_no <= lines.len() {
            lines[*line_no - 1] = text.clone();
        }
    }
    lines.join("\n")
}

fn is_empty_catch(lang: Lang, node: tree_sitter::Node<'_>, src: &[u8]) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if node.kind() != "catch_clause" {
                return false;
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "statement_block" {
                        return count_non_comment_named(child) == 0;
                    }
                }
            }
            false
        }
        Lang::Python => {
            if node.kind() != "except_clause" {
                return false;
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "block" {
                        let stmts = non_comment_named_children(child);
                        if stmts.is_empty() {
                            return true;
                        }
                        return stmts.iter().all(|s| {
                            s.kind() == "pass_statement"
                                || (s.kind() == "expression_statement"
                                    && s.utf8_text(src).unwrap_or("").trim() == "...")
                        });
                    }
                }
            }
            false
        }
        Lang::Rust => {
            if node.kind() != "match_arm" {
                return false;
            }
            let text = node.utf8_text(src).unwrap_or("");
            if !text.trim_start().starts_with("Err(") {
                return false;
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    if child.kind() == "block" {
                        return count_non_comment_named(child) == 0;
                    }
                }
            }
            false
        }
        Lang::Config | Lang::Unknown => false,
    }
}

fn is_thin_wrapper(lang: Lang, node: tree_sitter::Node<'_>) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if node.kind() != "function_declaration" {
                return false;
            }
            let Some(body) = child_by_kind(node, "statement_block") else {
                return false;
            };
            let stmts = non_comment_named_children(body);
            if stmts.len() != 1 || stmts[0].kind() != "return_statement" {
                return false;
            }
            let ret_exprs = non_comment_named_children(stmts[0]);
            ret_exprs.len() == 1 && ret_exprs[0].kind() == "call_expression"
        }
        Lang::Python => {
            if node.kind() != "function_definition" {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            let stmts = non_comment_named_children(body);
            if stmts.len() != 1 || stmts[0].kind() != "return_statement" {
                return false;
            }
            let ret_exprs = non_comment_named_children(stmts[0]);
            ret_exprs.len() == 1 && ret_exprs[0].kind() == "call"
        }
        Lang::Rust => {
            if node.kind() != "function_item" {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            let stmts = non_comment_named_children(body);
            stmts.len() == 1 && stmts[0].kind() == "call_expression"
        }
        Lang::Config | Lang::Unknown => false,
    }
}

fn child_by_kind<'a>(node: tree_sitter::Node<'a>, kind: &str) -> Option<tree_sitter::Node<'a>> {
    for i in 0..node.child_count() {
        if let Some(c) = node.child(i) {
            if c.kind() == kind {
                return Some(c);
            }
        }
    }
    None
}

fn non_comment_named_children<'a>(node: tree_sitter::Node<'a>) -> Vec<tree_sitter::Node<'a>> {
    let mut res = Vec::new();
    for i in 0..node.named_child_count() {
        if let Some(c) = node.named_child(i) {
            if !c.kind().contains("comment") {
                res.push(c);
            }
        }
    }
    res
}

fn count_non_comment_named(node: tree_sitter::Node<'_>) -> usize {
    non_comment_named_children(node).len()
}

fn enabled(cfg: &Config, rule_id: &str, default: Severity) -> Option<Severity> {
    let sev = cfg.severity_for(rule_id, default);
    if sev == Severity::Off {
        None
    } else {
        Some(sev)
    }
}

fn looks_like_placeholder_secret(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    upper.contains("EXAMPLE")
        || upper.contains("DUMMY")
        || upper.contains("YOUR_KEY")
        || upper.contains("YOUR_TOKEN")
        || upper.contains("XXXX")
        || upper.contains("PLACEHOLDER")
}

fn trim_snippet(s: &str) -> String {
    let max = 88;
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn redact_snippet(s: &str) -> String {
    let mut out: String = s.chars().take(24).collect();
    out.push_str("...[REDACTED]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_unified_diff;

    #[test]
    fn catches_all_core_slop_rules_across_ts_py_rust() {
        let diff = "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,3 +1,11 @@
-if (!req.user) throw new Error('unauthorized');
+// Initialize the auth client
+// @ts-ignore
+export function wrapLogin(u: string) {
+  return doLogin(u);
+}
+export function check() {
+  console.log('DEBUG token check');
+  try { run(); } catch (e) {}
+  const k = 'ghp_1234567890abcdefghij1234567890abcd';
+}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -1,3 +1,2 @@
-expect(user.ok).toBe(true);
-expect(res.status).toBe(200);
+it.skip('checks auth', () => expect(true).toBe(true));
diff --git a/src/job.py b/src/job.py
--- a/src/job.py
+++ b/src/job.py
@@ -1,1 +1,6 @@
+def run_job(x):
+    try:
+        work(x)
+    except Exception:
+        pass
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,8 @@
+#[allow(warnings)]
+pub fn load() {
+    match read() {
+        Ok(v) => use_it(v),
+        Err(_) => {}
+    }
+    todo!()
+}
diff --git a/package.json b/package.json
--- a/package.json
+++ b/package.json
@@ -4,1 +4,2 @@
+    \"left-pad\": \"^1.3.0\"
";
        let changes = parse_unified_diff(diff);
        let report = analyze_changes(&changes, &Config::default(), None);
        let ids: HashSet<&str> = report.findings.iter().map(|f| f.rule_id.as_str()).collect();

        for expected in [
            "empty-catch",
            "test-weakening",
            "tautology-assert",
            "lint-bypass",
            "placeholder-impl",
            "hardcoded-secret",
            "debug-leftover",
            "guard-removal",
            "comment-slop",
            "thin-wrapper",
            "dep-bloat",
        ] {
            assert!(
                ids.contains(expected),
                "Expected rule '{}' to trigger, got: {:?}",
                expected,
                ids
            );
        }
        assert!(report.is_blocked(false));
    }

    #[test]
    fn zero_false_positives_on_clean_idiomatic_code() {
        let diff = "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,2 +1,11 @@
+export function verifySession(token: string): boolean {
+  if (!token) {
+    return false;
+  }
+  try {
+    return decodeJwt(token).exp > Date.now();
+  } catch (err) {
+    logger.error({ err }, 'jwt verification failed');
+    throw err;
+  }
+}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -1,1 +1,4 @@
+test('rejects expired session', () => {
+  expect(verifySession('expired')).toBe(false);
+});
diff --git a/src/worker.py b/src/worker.py
--- a/src/worker.py
+++ b/src/worker.py
@@ -1,1 +1,7 @@
+def parse_port(raw: str) -> int:
+    try:
+        return int(raw)
+    except ValueError as exc:
+        raise RuntimeError(f'invalid port: {raw}') from exc
diff --git a/src/cache.rs b/src/cache.rs
--- a/src/cache.rs
+++ b/src/cache.rs
@@ -1,1 +1,7 @@
+pub fn parse_id(raw: &str) -> Result<u64, String> {
+    match raw.parse::<u64>() {
+        Ok(id) => Ok(id),
+        Err(err) => Err(format!(\"invalid id: {}\", err)),
+    }
+}
";
        let changes = parse_unified_diff(diff);
        let report = analyze_changes(&changes, &Config::default(), None);
        assert_eq!(
            report.findings.len(),
            0,
            "Expected 0 false positives on clean code, got: {:?}",
            report.findings
        );
        assert!(!report.is_blocked(true));
    }
}
