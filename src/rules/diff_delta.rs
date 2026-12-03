use std::collections::HashSet;

use crate::config::{Config, Severity};
use crate::diff::FileChange;
use crate::parser::Lang;
use crate::rules::{
    enabled, is_suppressed, is_tautology_line, patterns, trim_snippet, FileScanCtx, Finding,
    SuppressionMap,
};

/// Run per-file diff-delta rules (`test-weakening` net assertions / deleted tests,
/// `guard-removal`, and `dep-bloat`).
pub(crate) fn run_file_diff_delta_rules(ctx: &FileScanCtx<'_>, out: &mut Vec<Finding>) {
    let fc = ctx.fc;
    let lang = ctx.lang;
    let in_test_file = ctx.in_test_file;
    let source_opt = ctx.source_opt;
    let source_idx = ctx.source_idx;
    let suppressions = ctx.suppressions;
    let cfg = ctx.cfg;
    let pats = patterns();

    // #2 test-weakening (deleted test file OR net removed assertions in test file / #[cfg(test)])
    if let Some(sev) = enabled(cfg, "test-weakening", Severity::Error) {
        if fc.is_deleted && in_test_file {
            out.push(Finding {
                file: fc.path.clone(),
                line: 1,
                rule_id: "test-weakening".into(),
                severity: sev,
                message:
                    "Deleted entire test file in diff; restore tests instead of removing them."
                        .into(),
                snippet: String::new(),
            });
        } else if !fc.removed_lines.is_empty() {
            let is_test_line = |line_no: usize| -> bool {
                in_test_file || source_idx.is_some_and(|idx| idx.is_in_rust_cfg_test(line_no))
            };

            // If file is a test file, count all removed/added assertions;
            // if it's a Rust file with #[cfg(test)], check assertions inside #[cfg(test)].
            let relevant_removed: Vec<&(usize, String)> = fc
                .removed_lines
                .iter()
                .filter(|(ln, l)| {
                    (in_test_file || source_idx.is_some_and(|idx| idx.is_in_rust_cfg_test(*ln)))
                        && pats.assert_call.is_match(l)
                })
                .collect();

            if !relevant_removed.is_empty() {
                // Do NOT count assertions on lines that are skipped (`test_skip`) or tautological!
                let added_asserts = fc
                    .added_lines
                    .iter()
                    .filter(|(ln, l)| {
                        is_test_line(*ln)
                            && pats.assert_call.is_match(l)
                            && !pats.test_skip.is_match(l)
                            && !(lang == Lang::Go && pats.go_test_skip.is_match(l))
                            && !is_tautology_line(l)
                    })
                    .count();

                if relevant_removed.len() > added_asserts {
                    let report_line = map_removed_to_new_line(fc, relevant_removed[0].0);
                    if !is_suppressed(suppressions, report_line, "test-weakening") {
                        out.push(Finding {
                            file: fc.path.clone(),
                            line: report_line,
                            rule_id: "test-weakening".into(),
                            severity: sev,
                            message: format!(
                                "Removed {} assertion(s) while adding only {} valid assertion(s) in test code.",
                                relevant_removed.len(),
                                added_asserts
                            ),
                            snippet: String::new(),
                        });
                    }
                }
            }
        }
    }

    // #8 guard-removal (non-test code)
    if !in_test_file && !fc.removed_lines.is_empty() && !fc.is_deleted {
        if let Some(sev) = enabled(cfg, "guard-removal", Severity::Warn) {
            let removed_guards: Vec<&(usize, String)> = fc
                .removed_lines
                .iter()
                .filter(|(ln, l)| {
                    !source_idx.is_some_and(|idx| idx.is_in_rust_cfg_test(*ln))
                        && pats.guard_line.is_match(l)
                })
                .collect();
            let added_guards = fc
                .added_lines
                .iter()
                .filter(|(ln, l)| {
                    !source_idx.is_some_and(|idx| idx.is_in_rust_cfg_test(*ln))
                        && pats.guard_line.is_match(l)
                })
                .count();
            if removed_guards.len() > added_guards {
                if let Some((old_line, snippet)) = removed_guards.first() {
                    let new_line = map_removed_to_new_line(fc, *old_line);
                    if !is_suppressed(suppressions, new_line, "guard-removal") {
                        out.push(Finding {
                            file: fc.path.clone(),
                            line: new_line,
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
    }

    // #11 dep-bloat (package.json / Cargo.toml)
    if lang == Lang::Config && !fc.added_lines.is_empty() {
        if let Some(sev) = enabled(cfg, "dep-bloat", Severity::Warn) {
            check_dep_bloat(fc, source_opt, suppressions, sev, out);
        }
    }
}

/// Diff-level rule `#12 diff-bloat`: only fires in diff mode (`--staged`, `--diff`, `--base`, `--diff-file`).
pub fn run_diff_bloat_rule(
    active: &[&FileChange],
    is_diff_mode: bool,
    cfg: &Config,
    findings: &mut Vec<Finding>,
) {
    if !is_diff_mode {
        return;
    }
    let sev = cfg.severity_for("diff-bloat", Severity::Warn);
    if sev == Severity::Off {
        return;
    }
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

/// Map a removed line number to the closest added line in the new file so annotations
/// point to valid lines in the current file.
fn map_removed_to_new_line(fc: &FileChange, old_line: usize) -> usize {
    if fc.added_lines.is_empty() {
        return old_line.max(1);
    }
    fc.added_lines
        .iter()
        .min_by_key(|(new_ln, _)| new_ln.abs_diff(old_line))
        .map(|(new_ln, _)| *new_ln)
        .unwrap_or(1)
}

fn check_dep_bloat(
    fc: &FileChange,
    source_opt: Option<&str>,
    suppressions: &SuppressionMap,
    sev: Severity,
    out: &mut Vec<Finding>,
) {
    let lower = fc.path.to_ascii_lowercase();
    let is_package_json = lower.ends_with("package.json");
    let is_cargo_toml = lower.ends_with("cargo.toml");
    if !is_package_json && !is_cargo_toml {
        return;
    }

    // Collect removed dependency keys so version bumps (old key removed + same key added) are ignored.
    let removed_keys: HashSet<String> = fc
        .removed_lines
        .iter()
        .filter_map(|(_, line)| extract_dep_key(line.trim(), is_package_json))
        .collect();

    // For Cargo.toml, build per-line section map when full source contains a dependency section
    // so `[profile.release]`, `[package]`, `[features]`, etc. are ignored.
    let toml_dep_lines: Option<HashSet<usize>> = if is_cargo_toml {
        source_opt
            .map(compute_cargo_toml_dep_lines)
            .filter(|set| !set.is_empty())
    } else {
        None
    };

    let json_dep_lines: Option<HashSet<usize>> = if is_package_json {
        source_opt.map(compute_package_json_dep_lines)
    } else {
        None
    };

    let mut current_toml_dep_section = true;

    for (line_no, text) in &fc.added_lines {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_cargo_toml && trimmed.starts_with('[') && trimmed.ends_with(']') {
            current_toml_dep_section = is_cargo_dep_section(trimmed);
            continue;
        }
        if is_suppressed(suppressions, *line_no, "dep-bloat") {
            continue;
        }

        if is_cargo_toml {
            if let Some(dep_lines) = &toml_dep_lines {
                if !dep_lines.contains(line_no) {
                    continue;
                }
            } else if !current_toml_dep_section {
                continue;
            }
        } else if is_package_json {
            if let Some(dep_lines) = &json_dep_lines {
                if !dep_lines.is_empty() && !dep_lines.contains(line_no) {
                    continue;
                }
            }
        }

        let Some(key) = extract_dep_key(trimmed, is_package_json) else {
            continue;
        };
        if removed_keys.contains(&key) {
            // Version bump of an existing dependency, not a new dependency.
            continue;
        }

        out.push(Finding {
            file: fc.path.clone(),
            line: *line_no,
            rule_id: "dep-bloat".into(),
            severity: sev,
            message: format!(
                "New dependency '{}' added in manifest; verify stdlib cannot handle this.",
                key
            ),
            snippet: trim_snippet(trimmed),
        });
    }
}

fn extract_dep_key(trimmed: &str, is_package_json: bool) -> Option<String> {
    let pats = patterns();
    if is_package_json {
        if !pats.dep_entry_json.is_match(trimmed) {
            return None;
        }
        let key = trimmed.split('"').nth(1)?;
        if matches!(
            key,
            "version"
                | "node"
                | "npm"
                | "pnpm"
                | "yarn"
                | "name"
                | "description"
                | "license"
                | "main"
                | "module"
                | "types"
        ) {
            return None;
        }
        Some(key.to_string())
    } else {
        if !pats.dep_entry_toml.is_match(trimmed) {
            return None;
        }
        let key = trimmed.split('=').next()?.trim();
        if matches!(
            key,
            "version"
                | "edition"
                | "rust-version"
                | "opt-level"
                | "codegen-units"
                | "lto"
                | "strip"
                | "panic"
                | "debug"
                | "incremental"
                | "rpath"
        ) {
            return None;
        }
        Some(key.to_string())
    }
}

fn is_cargo_dep_section(header: &str) -> bool {
    let inner = header.trim_matches(|c| c == '[' || c == ']' || c == ' ');
    inner == "dependencies"
        || inner == "dev-dependencies"
        || inner == "build-dependencies"
        || inner == "workspace.dependencies"
        || inner.ends_with(".dependencies")
        || inner.ends_with(".dev-dependencies")
        || inner.ends_with(".build-dependencies")
}

fn compute_cargo_toml_dep_lines(source: &str) -> HashSet<usize> {
    let mut lines = HashSet::new();
    let mut in_dep_section = false;
    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_dep_section = is_cargo_dep_section(trimmed);
            continue;
        }
        if in_dep_section {
            lines.insert(idx + 1);
        }
    }
    lines
}

fn compute_package_json_dep_lines(source: &str) -> HashSet<usize> {
    let mut lines = HashSet::new();
    let mut in_dep_block = false;
    let mut brace_depth: i32 = 0;

    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        if !in_dep_block {
            if (trimmed.starts_with("\"dependencies\"")
                || trimmed.starts_with("\"devDependencies\"")
                || trimmed.starts_with("\"peerDependencies\"")
                || trimmed.starts_with("\"optionalDependencies\""))
                && trimmed.contains('{')
            {
                in_dep_block = true;
                brace_depth = 1;
                if trimmed.contains('}') {
                    in_dep_block = false;
                    brace_depth = 0;
                }
            }
        } else {
            for ch in trimmed.chars() {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth -= 1;
                }
            }
            if brace_depth <= 0 {
                in_dep_block = false;
                brace_depth = 0;
            } else {
                lines.insert(idx + 1);
            }
        }
    }
    lines
}
