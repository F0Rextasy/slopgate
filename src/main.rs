mod cli;
mod config;
mod diff;
mod hooks;
mod output;
mod parser;
mod rules;

use std::fs;
use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::Parser;

use crate::cli::{Cli, Command, HookAction, HookTarget, OutputFormat};
use crate::config::Config;
use crate::diff::{collect_git_diff, load_path_targets, parse_unified_diff};
use crate::hooks::{
    default_claude_settings_path, default_git_pre_commit_path, install_claude_hook,
    install_git_hook, uninstall_claude_hook, uninstall_git_hook,
};
use crate::output::{enable_windows_vt, render_report};
use crate::rules::{analyze_changes, built_in_rules};

const EXAMPLE_CONFIG: &str = include_str!("../slopgate.example.toml");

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
            let changes = if let Some(df) = diff_file {
                let raw = fs::read_to_string(&df)
                    .with_context(|| format!("failed to read diff file {}", df.display()))?;
                parse_unified_diff(&raw)
            } else if !paths.is_empty() && !staged && !diff && base.is_none() {
                load_path_targets(&paths, &cfg)?
            } else {
                let raw = collect_git_diff(staged, base.as_deref())?;
                parse_unified_diff(&raw)
            };

            let repo_root = if !paths.is_empty() {
                None
            } else {
                Some(Path::new("."))
            };
            let report = analyze_changes(&changes, &cfg, repo_root);
            print!("{}", render_report(&report, format, strict));

            if report.is_blocked(strict) {
                Ok(1)
            } else {
                Ok(0)
            }
        }

        Command::Rules => {
            println!("{:<18} {:<7} {:<10} DESCRIPTION", "RULE", "LEVEL", "ENGINE");
            println!("{}", "-".repeat(78));
            for r in built_in_rules() {
                println!(
                    "{:<18} {:<7} {:<10} {}",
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
                            "Installed Claude Code PostToolUse hook in {} (backup saved as .bak)",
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
        },

        Command::Bench { iterations } => {
            let iters = iterations.max(1);
            let sample = bench_sample_diff();
            let cfg = Config::default();

            // Warmup once
            let changes = parse_unified_diff(sample);
            let warmup = analyze_changes(&changes, &cfg, None);

            let mut times_ms = Vec::with_capacity(iters);
            for _ in 0..iters {
                let t0 = Instant::now();
                let parsed = parse_unified_diff(sample);
                let _ = analyze_changes(&parsed, &cfg, None);
                times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            times_ms.sort_by(|a, b| a.total_cmp(b));
            let avg = times_ms.iter().sum::<f64>() / (times_ms.len() as f64);
            let p50 = times_ms[times_ms.len() / 2];
            let p95 = times_ms[((times_ms.len() - 1) * 95) / 100];

            println!(
                "slopgate benchmark ({} iterations, 4 languages: TS/JS/Py/Rust)",
                iters
            );
            println!(
                "  Findings caught : {} errors, {} warnings (deterministic)",
                warmup.error_count, warmup.warn_count
            );
            println!("  Latency (avg)   : {:.2} ms", avg);
            println!("  Latency (p50)   : {:.2} ms", p50);
            println!("  Latency (p95)   : {:.2} ms", p95);
            println!("  LLM tokens used : 0 ($0.00 / diff)");
            let _ = OutputFormat::Human;
            Ok(0)
        }
    }
}

fn bench_sample_diff() -> &'static str {
    "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -12,2 +12,6 @@
-if (!session) return null;
+// Initialize the auth handler
+export function login(token: string) {
+  // @ts-ignore
+  try { verify(token); } catch (e) {}
+}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -4,3 +4,2 @@
-expect(user.isAdmin).toBe(true);
-expect(res.status).toBe(200);
+it.skip('verifies admin login', () => expect(true).toBe(true));
diff --git a/src/worker.py b/src/worker.py
--- a/src/worker.py
+++ b/src/worker.py
@@ -8,1 +8,5 @@
+def process_job(payload):
+    try:
+        run_task(payload)
+    except Exception:
+        pass
diff --git a/src/cache.rs b/src/cache.rs
--- a/src/cache.rs
+++ b/src/cache.rs
@@ -20,1 +20,6 @@
+#[allow(warnings)]
+pub fn load_item(id: u64) {
+    match fetch(id) {
+        Ok(v) => use_val(v),
+        Err(_) => {}
+    }
+}
"
}
