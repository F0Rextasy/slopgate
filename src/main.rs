mod audit;
mod cli;
mod config;
mod diff;
mod hooks;
mod output;
mod parser;
mod rules;

use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::Parser;

use crate::audit::{render_audit_history, run_audit_history};
use crate::cli::{Cli, Command, HookAction, HookTarget};
use crate::config::Config;
use crate::diff::{collect_git_diff, git_repo_root, load_path_targets, parse_unified_diff};
use crate::hooks::{
    default_claude_settings_path, default_codex_hooks_path, default_cursor_hooks_path,
    default_git_pre_commit_path, install_claude_hook, install_codex_hook, install_cursor_hook,
    install_git_hook, run_claude_hook, run_codex_hook, run_cursor_hook, run_git_hook,
    uninstall_claude_hook, uninstall_codex_hook, uninstall_cursor_hook, uninstall_git_hook,
};
use crate::output::{enable_windows_vt, render_report};
use crate::rules::{analyze_changes, built_in_rules, SourceMode};

const EXAMPLE_CONFIG: &str = include_str!("../slopgate.example.toml");
const MAX_DIFF_STDIN_BYTES: u64 = 20 * 1024 * 1024; // 20 MB

fn main() {
    enable_windows_vt();
    match run() {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("slopgate error: {:#}", err);
            std::process::exit(2);
        }
    }
}

fn run() -> Result<i32> {
    let cli = Cli::parse();

    match cli.command {
        Command::Check {
            paths,
            staged,
            diff,
            base,
            diff_file,
            format,
            strict,
            config,
        } => {
            let cfg = Config::load(config.as_deref())?;
            let (changes, repo_root, is_diff_mode, source_mode) = if let Some(df) = diff_file {
                let raw = if df.as_os_str() == "-" {
                    let mut buf = String::new();
                    std::io::stdin()
                        .take(MAX_DIFF_STDIN_BYTES)
                        .read_to_string(&mut buf)
                        .context("failed to read unified diff from stdin")?;
                    buf
                } else {
                    fs::read_to_string(&df)
                        .with_context(|| format!("failed to read diff file {}", df.display()))?
                };
                // Never read arbitrary disk files when scanning an untrusted unified diff file.
                (parse_unified_diff(&raw), None, true, SourceMode::None)
            } else if !paths.is_empty() && !staged && !diff && base.is_none() {
                (
                    load_path_targets(&paths, &cfg)?,
                    None,
                    false,
                    SourceMode::None,
                )
            } else {
                let raw = collect_git_diff(staged, base.as_deref())?;
                let root = git_repo_root(None);
                let mode = if staged {
                    SourceMode::Staged
                } else if base.is_some() {
                    SourceMode::Head
                } else {
                    SourceMode::WorkingTree
                };
                (parse_unified_diff(&raw), root, true, mode)
            };

            let report = analyze_changes(
                &changes,
                &cfg,
                repo_root.as_deref(),
                is_diff_mode,
                source_mode,
            );
            print!("{}", render_report(&report, format, strict));

            if report.is_blocked(strict) {
                Ok(1)
            } else {
                Ok(0)
            }
        }

        Command::Rules => {
            println!("{:<18} {:<7} {:<11} DESCRIPTION", "RULE", "LEVEL", "ENGINE");
            println!("{}", "-".repeat(79));
            for r in built_in_rules() {
                println!(
                    "{:<18} {:<7} {:<11} {}",
                    r.id,
                    r.default_severity.as_str(),
                    r.engine,
                    r.description
                );
            }
            Ok(0)
        }

        Command::Init { force } => {
            let target = Path::new("slopgate.toml");
            if target.exists() && !force {
                bail!("slopgate.toml already exists (pass --force to overwrite)");
            }
            fs::write(target, EXAMPLE_CONFIG)?;
            println!("Created slopgate.toml");
            Ok(0)
        }

        Command::Hook { action } => match action {
            HookAction::Install { target, path } => match target {
                HookTarget::Claude => {
                    let p = path.unwrap_or_else(default_claude_settings_path);
                    let added = install_claude_hook(&p)?;
                    if added {
                        println!(
                            "Installed Claude Code PostToolUse hook in {} (backup saved as .json.bak if new)",
                            p.display()
                        );
                    } else {
                        println!(
                            "Claude Code slopgate hook already installed in {}",
                            p.display()
                        );
                    }
                    Ok(0)
                }
                HookTarget::Cursor => {
                    let p = path.unwrap_or_else(default_cursor_hooks_path);
                    let added = install_cursor_hook(&p)?;
                    if added {
                        println!(
                            "Installed Cursor afterFileEdit hook in {} (backup saved as .json.bak if new)",
                            p.display()
                        );
                    } else {
                        println!("Cursor slopgate hook already installed in {}", p.display());
                    }
                    Ok(0)
                }
                HookTarget::Codex => {
                    let p = path.unwrap_or_else(default_codex_hooks_path);
                    let added = install_codex_hook(&p)?;
                    if added {
                        println!(
                            "Installed Codex CLI PostToolUse hook in {} (backup saved as .json.bak if new)",
                            p.display()
                        );
                    } else {
                        println!(
                            "Codex CLI slopgate hook already installed in {}",
                            p.display()
                        );
                    }
                    Ok(0)
                }
                HookTarget::Git => {
                    let p = path.unwrap_or_else(default_git_pre_commit_path);
                    let added = install_git_hook(&p)?;
                    if added {
                        println!("Installed Git pre-commit hook in {}", p.display());
                    } else {
                        println!(
                            "Git pre-commit slopgate hook already installed in {}",
                            p.display()
                        );
                    }
                    Ok(0)
                }
            },
            HookAction::Uninstall { target, path } => match target {
                HookTarget::Claude => {
                    let p = path.unwrap_or_else(default_claude_settings_path);
                    let removed = uninstall_claude_hook(&p)?;
                    println!("Removed {} slopgate hook(s) from {}", removed, p.display());
                    Ok(0)
                }
                HookTarget::Cursor => {
                    let p = path.unwrap_or_else(default_cursor_hooks_path);
                    let removed = uninstall_cursor_hook(&p)?;
                    println!("Removed {} slopgate hook(s) from {}", removed, p.display());
                    Ok(0)
                }
                HookTarget::Codex => {
                    let p = path.unwrap_or_else(default_codex_hooks_path);
                    let removed = uninstall_codex_hook(&p)?;
                    println!("Removed {} slopgate hook(s) from {}", removed, p.display());
                    Ok(0)
                }
                HookTarget::Git => {
                    let p = path.unwrap_or_else(default_git_pre_commit_path);
                    let removed = uninstall_git_hook(&p)?;
                    if removed {
                        println!("Removed slopgate pre-commit block from {}", p.display());
                    } else {
                        println!("No slopgate block found in {}", p.display());
                    }
                    Ok(0)
                }
            },
            HookAction::Run { target } => match target {
                HookTarget::Claude => run_claude_hook(),
                HookTarget::Cursor => run_cursor_hook(),
                HookTarget::Codex => run_codex_hook(),
                HookTarget::Git => run_git_hook(),
            },
        },

        Command::AuditHistory {
            commits,
            repo,
            format,
            config,
        } => {
            let report = run_audit_history(commits, repo.as_deref(), config.as_deref())?;
            println!("{}", render_audit_history(&report, format).trim_end());
            Ok(0)
        }

        Command::Bench { iterations } => {
            let iters = iterations.max(1);
            let sample = bench_sample_diff();
            let cfg = Config::default();

            // Warmup once
            let changes = parse_unified_diff(&sample);
            let warmup = analyze_changes(&changes, &cfg, None, true, SourceMode::None);

            let mut times_ms = Vec::with_capacity(iters);
            for _ in 0..iters {
                let t0 = Instant::now();
                let parsed = parse_unified_diff(&sample);
                let _ = analyze_changes(&parsed, &cfg, None, true, SourceMode::None);
                times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            times_ms.sort_by(|a, b| a.total_cmp(b));
            let avg = times_ms.iter().sum::<f64>() / (times_ms.len() as f64);
            let p50 = times_ms[times_ms.len() / 2];
            let p95 = times_ms[((times_ms.len() - 1) * 95) / 100];

            println!(
                "slopgate in-memory engine benchmark ({} iterations, 5 languages: TS/JS/Py/Rust/Go)",
                iters
            );
            println!(
                "  Findings caught : {} errors, {} warnings (deterministic)",
                warmup.error_count, warmup.warn_count
            );
            println!(
                "  Engine avg      : {:.2} ms (excludes git/process startup)",
                avg
            );
            println!("  Engine p50      : {:.2} ms", p50);
            println!("  Engine p95      : {:.2} ms", p95);
            println!("  LLM tokens used : 0 ($0.00 / diff)");
            Ok(0)
        }
    }
}

fn bench_sample_diff() -> String {
    let synthetic_tok = ["ghp_", "1234567890abcdefghij1234567890abcd"].concat();
    format!(
        "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,3 +1,11 @@
-if (!req.user) throw new Error('unauthorized');
+// Initialize the auth client
+// @ts-ignore
+export function wrapLogin(u: string) {{
+  return doLogin(u);
+}}
+export function check() {{
+  console.log('DEBUG token check');
+  try {{ run(); }} catch (e) {{}}
+  const k = '{tok}';
+}}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -1,2 +1,1 @@
-expect(user.ok).toBe(true);
-expect(res.status).toBe(200);
+it.skip('checks auth', () => expect(true).toBe(true));
diff --git a/src/worker.py b/src/worker.py
--- a/src/worker.py
+++ b/src/worker.py
@@ -1,1 +1,5 @@
+def run_job(x):
+    try:
+        work(x)
+    except Exception:
+        pass
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,7 @@
+#[allow(warnings)]
+pub fn load() {{
+    match read() {{
+        Ok(v) => use_it(v),
+        Err(_) => {{}}
+    }}
+    todo!()
+}}
diff --git a/pkg/client.go b/pkg/client.go
--- a/pkg/client.go
+++ b/pkg/client.go
@@ -1,1 +1,6 @@
+func Fetch(url string) {{
+    if err != nil {{
+    }}
+    _ = closeConn()
+    panic(\"not implemented\")
+}}
",
        tok = synthetic_tok
    )
}
