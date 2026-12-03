<p>
  <img src="assets/logo.svg" alt="slopgate Red-Ink AST Diff-Gate logo" width="242" />
</p>

# slopgate

**Stop burning Frontier LLM tokens to catch AI coding slop.**

A deterministic Rust + `tree-sitter` diff gate that catches empty `catch {}` blocks, `it.skip`, dropped test assertions, tautologies, `@ts-ignore`, and hardcoded secrets across TypeScript, JavaScript, Python, and Rust in **<1 ms** with **0 LLM tokens**.

[![CI](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml/badge.svg)](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/slopgate.svg)](https://crates.io/crates/slopgate)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Rust 1.87+](https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust)](https://www.rust-lang.org)
[![Telegram Community](https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white)](https://t.me/BigBull_App)
[![Support on Kreosus](https://img.shields.io/badge/Kreosus-Support-E91E63)](https://kreosus.com/f0rextasy)

---

## Why Not Just Use an LLM Reviewer or ESLint?

| Dimension | LLM Code Reviewer | Classic Linters (`eslint` / `ruff` / `clippy`) | `slopgate` (`v0.1.0`) |
|---|---|---|---|
| Measured Latency (4-lang diff) | 5,000-15,000 ms | 300-2,000 ms (per-language toolchains) | **0.27 ms avg (0.51 ms p95)** |
| Token / API Cost per Diff | `$0.02-$0.08` | `$0.00` | **$0.00 (0 LLM tokens)** |
| Determinism | Probabilistic (skips rules) | Deterministic | **100% deterministic AST + diff** |
| Catches Net Removed Assertions | Unreliable | No | **Yes (`test-weakening`)** |
| Catches Removed Auth/Null Guards | Unreliable | No | **Yes (`guard-removal`)** |
| Agent Hook Feedback (`--format agent`) | Verbose prose | Multi-page noise | **1 line per finding** |
| Footprint | Cloud API | Node + Python + Cargo | **Single 6.28 MB Rust binary** |

## Live Terminal Capture (Real `slopgate.exe` Output)

Unedited Windows console capture of `slopgate.exe` blocking an AI-slop diff (`human` + `--format agent`), passing a clean real fix with 0 false positives, and running a 50-iteration local benchmark:

![Real Windows terminal capture of slopgate.exe blocking AI slop, passing clean diff, and running benchmark](assets/demo.gif)

<details>
<summary>View still capture of live <code>SLOPGATE BLOCKED</code> output</summary>

![Real Windows terminal capture of slopgate blocking empty-catch, lint-bypass, test-weakening, and tautology-assert](assets/demo-blocked.png)

</details>

## Pipeline Architecture

![slopgate Red-Ink AST Diff-Gate pipeline: git diff to rayon + tree-sitter AST engine to 12 deterministic rules](assets/architecture.svg)

## All 12 Built-In Rules (`slopgate rules`)

High-confidence anti-cheating rules default to `error` (exit 1). Advisory smell rules default to `warn` (exit 0 unless `--strict` is passed). Every rule can be tuned in `slopgate.toml`.

| Rule ID | Default | Engine | What AI Slop It Catches |
|---|---:|---|---|
| `empty-catch` | `error` | AST | Empty `catch {}`, `except: pass` / `...`, `Err(_) => {}` |
| `test-weakening` | `error` | Diff+AST | Added `it.skip` / `#[ignore]` / `@pytest.mark.skip`, or net assertions deleted |
| `tautology-assert` | `error` | Pattern | `expect(true).toBe(true)`, `assert True`, `assert_eq!(x, x)` |
| `lint-bypass` | `error` | Diff | Added `@ts-ignore`, `@ts-nocheck`, `eslint-disable`, `#[allow(warnings)]`, bare `# noqa` |
| `placeholder-impl` | `error` | Diff | Added `unimplemented!()`, `todo!()`, `NotImplementedError`, `TODO: implement` |
| `hardcoded-secret` | `error` | Diff | API tokens (`ghp_`, `sk-proj-`, `sk-ant-`, `AKIA...`), private keys (redacted in output) |
| `debug-leftover` | `warn` | Diff | `dbg!()`, `breakpoint()`, `console.log("debug")`, `print("here")` in non-test code |
| `guard-removal` | `warn` | Diff | Removed `if (!`, `is None:`, `return Err(`, `throw new` guard without replacement |
| `comment-slop` | `warn` | Diff | Obvious AI narration comments (`// Initialize the ...`, `// This function returns ...`) |
| `thin-wrapper` | `warn` | AST | Newly added single-statement pass-through wrapper function with zero logic |
| `dep-bloat` | `warn` | Diff | New dependency added in `package.json` or `Cargo.toml` |
| `diff-bloat` | `warn` | Diff | Single diff touching `>15` files or `>600` added lines |

## Install

```bash
# Install from crates.io (Rust 1.87+)
cargo install slopgate

# Optional: install the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/slopgate

# Prebuilt binaries for Windows, macOS, and Linux:
# https://github.com/F0Rextasy/slopgate/releases
```

## Quick Start

```bash
# 1. Gate staged changes before committing
slopgate check --staged

# 2. Compact 1-line-per-finding feedback for coding agents (PostToolUse hook)
slopgate check --diff --format agent

# 3. Wire Claude Code PostToolUse or Git pre-commit hooks in one command
slopgate hook install claude
slopgate hook install git

# 4. Emit GitHub Code Scanning SARIF 2.1.0 in CI
slopgate check --base origin/main --format sarif > slopgate.sarif

# 5. Reproduce local latency numbers on your own machine
slopgate bench --iterations 50
```

## Who is this NOT for?

- If you want formatting or style linting (semicolons, import sorting, unused variables), keep using `eslint`, `ruff`, `rustfmt`, and `clippy`. `slopgate` is intentionally not a general-purpose style linter; it exists specifically to block LLM cheating patterns and diff slop in milliseconds.

## Community & Support

- **Telegram Community:** https://t.me/BigBull_App
- **Support on Kreosus:** https://kreosus.com/f0rextasy
- **Issues & Feature Requests:** https://github.com/F0Rextasy/slopgate/issues

## Star History

<a href="https://star-history.com/#F0Rextasy/slopgate&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=F0Rextasy/slopgate&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=F0Rextasy/slopgate&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=F0Rextasy/slopgate&type=Date" />
  </picture>
</a>

## License

MIT © 2026 F0Rextasy.
