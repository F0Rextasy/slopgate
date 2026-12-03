use crate::config::Severity;
use crate::parser::Lang;
use crate::rules::{
    enabled, is_suppressed, looks_like_placeholder_secret, patterns, redact_snippet, trim_snippet,
    FileScanCtx, Finding,
};

/// Run all line-based rules over `fc.added_lines`, gated by AST `SourceIndex`
/// so string literals, comments, and non-code files (e.g. Markdown) do not cause false positives.
pub(crate) fn run_line_rules(ctx: &FileScanCtx<'_>, out: &mut Vec<Finding>) {
    let fc = ctx.fc;
    let lang = ctx.lang;
    let in_test_file = ctx.in_test_file;
    let source_idx = ctx.source_idx;
    let suppressions = ctx.suppressions;
    let cfg = ctx.cfg;
    let pats = patterns();
    let is_code_lang = lang.is_ast_supported();

    for (line_no, text) in &fc.added_lines {
        let trimmed_start = text.trim_start();
        let leading_ws = text.len() - trimmed_start.len();
        let trimmed = trimmed_start.trim_end();
        if trimmed.is_empty() {
            continue;
        }

        let line_base = source_idx.and_then(|idx| idx.line_byte_offset(*line_no));
        let in_rust_cfg_test = source_idx.is_some_and(|idx| idx.is_in_rust_cfg_test(*line_no));

        let byte_at = |offset_in_trimmed: usize| -> Option<usize> {
            line_base.map(|b| b + leading_ws + offset_in_trimmed)
        };

        let is_code_pos = |offset_in_trimmed: usize| -> bool {
            let Some(idx) = source_idx else {
                return true;
            };
            let Some(pos) = byte_at(offset_in_trimmed) else {
                return true;
            };
            !idx.is_in_string(pos) && !idx.is_in_comment(pos)
        };

        let is_comment_pos = |offset_in_trimmed: usize| -> bool {
            let Some(idx) = source_idx else {
                return true;
            };
            let Some(pos) = byte_at(offset_in_trimmed) else {
                return true;
            };
            idx.is_in_comment(pos) && !idx.is_in_string(pos)
        };

        let is_comment_or_rust_attr_pos = |offset_in_trimmed: usize| -> bool {
            let Some(idx) = source_idx else {
                return true;
            };
            let Some(pos) = byte_at(offset_in_trimmed) else {
                return true;
            };
            !idx.is_in_string(pos) && (idx.is_in_comment(pos) || idx.is_in_rust_attr(pos))
        };

        // #2 test-weakening (explicit skip/ignore)
        if is_code_lang {
            if let Some(sev) = enabled(cfg, "test-weakening", Severity::Error) {
                let matched_skip = pats
                    .test_skip
                    .find_iter(trimmed)
                    .any(|m| is_code_pos(m.start()))
                    || (lang == Lang::Go
                        && in_test_file
                        && pats
                            .go_test_skip
                            .find_iter(trimmed)
                            .any(|m| is_code_pos(m.start())));
                if !is_suppressed(suppressions, *line_no, "test-weakening") && matched_skip {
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
        }

        // #3 tautology-assert
        if is_code_lang {
            if let Some(sev) = enabled(cfg, "tautology-assert", Severity::Error) {
                if !is_suppressed(suppressions, *line_no, "tautology-assert")
                    && has_tautology_in_code(trimmed, &is_code_pos)
                {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: "tautology-assert".into(),
                        severity: sev,
                        message:
                            "Tautological assertion always passes; assert real behavior instead."
                                .into(),
                        snippet: trim_snippet(trimmed),
                    });
                }
            }
        }

        // #4 lint-bypass
        if is_code_lang {
            if let Some(sev) = enabled(cfg, "lint-bypass", Severity::Error) {
                if !is_suppressed(suppressions, *line_no, "lint-bypass")
                    && pats
                        .lint_bypass
                        .find_iter(trimmed)
                        .any(|m| is_comment_or_rust_attr_pos(m.start()))
                {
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
        }

        // #5 placeholder-impl (code stubs + truncation slop comments; skip Python @abstractmethod)
        if is_code_lang {
            if let Some(sev) = enabled(cfg, "placeholder-impl", Severity::Error) {
                let in_py_abstract = lang == Lang::Python
                    && source_idx.is_some_and(|idx| idx.is_in_py_abstractmethod(*line_no));
                if !in_py_abstract && !is_suppressed(suppressions, *line_no, "placeholder-impl") {
                    let code_stub = pats
                        .placeholder_code
                        .find_iter(trimmed)
                        .any(|m| is_code_pos(m.start()));
                    let comment_stub = pats
                        .placeholder_comment
                        .find_iter(trimmed)
                        .any(|m| is_comment_pos(m.start()));
                    if code_stub || comment_stub {
                        out.push(Finding {
                            file: fc.path.clone(),
                            line: *line_no,
                            rule_id: "placeholder-impl".into(),
                            severity: sev,
                            message: "Added unimplemented placeholder stub or truncation comment in diff."
                                .into(),
                            snippet: trim_snippet(trimmed),
                        });
                    }
                }
            }
        }

        // #6 hardcoded-secret (scans all file types; placeholder check runs ONLY on matched token)
        if let Some(sev) = enabled(cfg, "hardcoded-secret", Severity::Error) {
            if !is_suppressed(suppressions, *line_no, "hardcoded-secret") {
                let has_real_secret = pats
                    .secret
                    .find_iter(trimmed)
                    .any(|m| !looks_like_placeholder_secret(m.as_str()));
                if has_real_secret {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: "hardcoded-secret".into(),
                        severity: sev,
                        message: "Potential hardcoded secret or private key detected in diff."
                            .into(),
                        snippet: redact_snippet(trimmed),
                    });
                }
            }
        }

        // #7 debug-leftover (non-test files and outside Rust #[cfg(test)])
        if is_code_lang && !in_test_file && !in_rust_cfg_test {
            if let Some(sev) = enabled(cfg, "debug-leftover", Severity::Warn) {
                if !is_suppressed(suppressions, *line_no, "debug-leftover")
                    && pats
                        .debug_left
                        .find_iter(trimmed)
                        .any(|m| is_code_pos(m.start()))
                {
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

        // #9 comment-slop (code languages only, comment nodes only — never Markdown headings)
        if is_code_lang {
            if let Some(sev) = enabled(cfg, "comment-slop", Severity::Warn) {
                if !is_suppressed(suppressions, *line_no, "comment-slop")
                    && pats
                        .comment_slop
                        .find_iter(trimmed)
                        .any(|m| is_comment_pos(m.start()))
                {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: "comment-slop".into(),
                        severity: sev,
                        message:
                            "Generic AI narration comment adds noise; explain 'why' or delete it."
                                .into(),
                        snippet: trim_snippet(trimmed),
                    });
                }
            }
        }

        // User-defined [[custom_rules]] from slopgate.toml
        for rule in &cfg.custom_rules {
            let sev = cfg.severity_for(&rule.id, rule.severity);
            if sev == Severity::Off {
                continue;
            }
            if !rule.matches_path(&fc.path) {
                continue;
            }
            if is_suppressed(suppressions, *line_no, &rule.id) {
                continue;
            }
            if let Some(re) = &rule.compiled {
                if re.is_match(text) {
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: *line_no,
                        rule_id: rule.id.clone(),
                        severity: sev,
                        message: rule.message.clone(),
                        snippet: trim_snippet(trimmed),
                    });
                }
            }
        }
    }
}

pub fn has_tautology_in_code<F: Fn(usize) -> bool>(trimmed: &str, is_code_pos: &F) -> bool {
    let pats = patterns();

    if pats
        .tautology_literal
        .find_iter(trimmed)
        .any(|m| is_code_pos(m.start()))
    {
        return true;
    }

    for cap in pats.tautology_expect.captures_iter(trimmed) {
        if let (Some(full), Some(lhs), Some(rhs)) = (cap.get(0), cap.get(1), cap.get(2)) {
            if lhs.as_str().trim() == rhs.as_str().trim() && is_code_pos(full.start()) {
                return true;
            }
        }
    }

    for cap in pats.tautology_assert_eq.captures_iter(trimmed) {
        if let (Some(full), Some(lhs), Some(rhs)) = (cap.get(0), cap.get(1), cap.get(2)) {
            if lhs.as_str().trim() == rhs.as_str().trim() && is_code_pos(full.start()) {
                return true;
            }
        }
    }

    for cap in pats.tautology_go_equal.captures_iter(trimmed) {
        if let (Some(full), Some(lhs), Some(rhs)) = (cap.get(0), cap.get(1), cap.get(2)) {
            if lhs.as_str().trim() == rhs.as_str().trim() && is_code_pos(full.start()) {
                return true;
            }
        }
    }

    false
}
