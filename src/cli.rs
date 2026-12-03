use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "slopgate",
    version,
    about = "Deterministic Rust + tree-sitter gate for catching AI coding slop in milliseconds (0 LLM tokens)."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Human,
    Agent,
    Json,
    Sarif,
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookTarget {
    Claude,
    Git,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check staged diff, working diff, a unified diff file, or specific paths for AI slop.
    Check {
        /// Optional files or directories to scan directly (if omitted, scans git diff).
        #[arg(conflicts_with_all = ["staged", "diff", "base", "diff_file"])]
        paths: Vec<PathBuf>,

        /// Scan staged git changes (`git diff --cached -U0`).
        #[arg(long, conflicts_with_all = ["diff", "base", "diff_file", "paths"])]
        staged: bool,

        /// Scan unstaged git working-tree changes (`git diff -U0`).
        #[arg(long, conflicts_with_all = ["staged", "base", "diff_file", "paths"])]
        diff: bool,

        /// Scan diff against a git base ref (`git diff <base>...HEAD -U0`).
        #[arg(long, conflicts_with_all = ["staged", "diff", "diff_file", "paths"])]
        base: Option<String>,

        /// Scan a unified diff file directly (pass `-` to read unified diff from stdin).
        #[arg(long, conflicts_with_all = ["staged", "diff", "base", "paths"])]
        diff_file: Option<PathBuf>,

        /// Output format: human (default), agent (ultra-compact), json, sarif, or github.
        #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
        format: OutputFormat,

        /// Treat warnings as blocking errors (exit code 1).
        #[arg(long)]
        strict: bool,

        /// Path to a custom slopgate.toml config file.
        #[arg(long)]
        config: Option<PathBuf>,
    },

    /// List all 12 built-in deterministic slop rules.
    Rules,

    /// Create a default slopgate.toml in the current directory.
    Init {
        /// Overwrite existing slopgate.toml if present.
        #[arg(long)]
        force: bool,
    },

    /// Install, uninstall, or execute Claude Code / Git hooks.
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },

    /// Run a local multi-language AST + diff latency benchmark (0 LLM tokens).
    Bench {
        /// Number of benchmark iterations.
        #[arg(long, default_value_t = 25)]
        iterations: usize,
    },
}

#[derive(Debug, Subcommand)]
pub enum HookAction {
    /// Install slopgate hook into Claude Code settings or Git pre-commit hook.
    Install {
        #[arg(value_enum)]
        target: HookTarget,

        /// Optional explicit settings.json or hook file path (useful for testing).
        #[arg(long)]
        path: Option<PathBuf>,
    },

    /// Remove slopgate hook cleanly without touching other hooks.
    Uninstall {
        #[arg(value_enum)]
        target: HookTarget,

        /// Optional explicit settings.json or hook file path.
        #[arg(long)]
        path: Option<PathBuf>,
    },

    /// Run a hook handler directly (e.g., `slopgate hook run claude` reads PostToolUse JSON from stdin).
    Run {
        #[arg(value_enum)]
        target: HookTarget,
    },
}
