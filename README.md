<p>
  <img src="https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/logo.svg" alt="slopgate Red-Ink AST Diff-Gate logo" width="242" />
</p>

# slopgate

**Stop burning Frontier LLM tokens to catch AI coding slop.**

A deterministic Rust + `tree-sitter` diff gate that catches empty `catch {}` / `if err != nil {}` blocks, hollow tests with zero assertions, `it.skip` / `t.Skip`, deleted test files, dropped assertions, tautologies, `@ts-ignore`, truncation comments, hardcoded secrets, and custom regex policies across TypeScript, JavaScript, Python, Rust, and Go in milliseconds with **0 LLM tokens**.

[![CI](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml/badge.svg)](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/slopgate.svg)](https://crates.io/crates/slopgate)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Rust 1.87+](https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust)](https://www.rust-lang.org)
[![Telegram Community](https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white)](https://t.me/BigBull_App)
[![Support on Kreosus](https://img.shields.io/badge/Kreosus-Support-E91E63)](https://kreosus.com/f0rextasy)

---

## Why Not Just Use an LLM Reviewer or ESLint?

| Dimension | LLM Code Reviewer | Classic Linters (`eslint` / `ruff` / `clippy` / `golangci-lint`) | `slopgate` (`v0.3.0`) |
|---|---|---|---|
| In-Memory AST + Diff Engine (`slopgate bench`) | 5,000-15,000 ms | 300-2,000 ms | **0.78 ms p50 (1.44 ms avg, 5 langs)** |
| End-to-End CLI Scan (disk/git + 13 Rust files) | 5,000-15,000 ms | 500-3,000 ms | **~8-61 ms** (`60.88 ms` on own `src/`) |
| Token / API Cost per Diff | `$0.02-$0.08` | `$0.00` | **$0.00 (0 LLM tokens)** |
| Determinism | Probabilistic (skips rules) | Deterministic | **100% deterministic AST + diff** |
| Catches Hollow Tests (`0` assertions) | Unreliable | No | **Yes (`hollow-test`, 5 languages)** |
| Catches Deleted Tests & Net Removed Assertions | Unreliable | No | **Yes (`test-weakening`)** |
| Catches Removed Auth/Null/Error Guards | Unreliable | No | **Yes (`guard-removal`)** |
| Agent Hooks (Claude, Cursor, Codex) | Manual prompt | Slow / noisy | **Native JSON blockers (`hook install`)** |
| Footprint | Cloud API | Node + Python + Cargo + Go | **Single 7.00 MB Rust binary** |

> Note on timing: `slopgate bench --iterations 50` measures pure in-memory diff parsing + `tree-sitter` AST + rule execution (`0.78 ms p50`, `1.44 ms avg` across a 5-language TS/JS/Py/Rust/Go diff), excluding OS process spawn and `git diff` I/O. End-to-end CLI runs including `git` or full-directory disk reads complete in `8-61 ms`. `slopgate check src --strict` passes with **0 errors and 0 warnings** on its own codebase in CI.

## Live Terminal Capture (Real `slopgate.exe` Output)

Unedited Windows console capture of `slopgate.exe` blocking an AI-slop diff (`human` + `--format agent`), passing a clean real fix with 0 false positives, and running a 50-iteration local benchmark:

![Real Windows terminal capture of slopgate.exe blocking AI slop, passing clean diff, and running benchmark](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/demo.gif)

<details>
<summary>View still capture of live <code>SLOPGATE BLOCKED</code> output</summary>

![Real Windows terminal capture of slopgate blocking empty-catch, lint-bypass, test-weakening, and tautology-assert](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/demo-blocked.png)

</details>

## Pipeline Architecture

![slopgate Red-Ink AST Diff-Gate pipeline: git diff to rayon + tree-sitter AST engine to 13 deterministic rules and custom_rules](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/architecture.svg)

## All 13 Built-In Rules (`slopgate rules`)

High-confidence anti-cheating rules default to `error` (exit `1`). Advisory smell rules default to `warn` (exit `0` unless `--strict` is passed). Code rules are AST-gated so string literals and Markdown headings do not trigger false alarms.

| Rule ID | Default | Engine | What AI Slop It Catches |
|---|---:|---|---|
| `empty-catch` | `error` | AST | Empty `catch {}`, `.catch(() => {})`, broad `except:`/`except* Exception: pass`, unconditional Rust `Err(_) => {}` / `()`, Go empty `if err != nil {}` and swallowed `_ = fn()` (allows guarded returns) |
| `test-weakening` | `error` | Diff+AST | Added `it.skip`/`it.todo`/`pytest.skip`/`#[ignore]`/`t.Skip*`, deleted test files, or net assertions removed (including Rust `#[cfg(test)]` and Go `*_test.go`) |
| `hollow-test` | `error` | AST | Newly added test functions (`it`/`test`, `def test_*`, `#[test] fn`, `func Test*(t *testing.T)`) with zero assertions, expects, panics, or `assert*`/`expect*`/`check*`/`verify*` helper calls (skips `#[should_panic]`, `-> Result` with `?`, `@pytest.fixture`, `TestMain`) |
| `tautology-assert` | `error` | AST+Pattern | `expect(true).toBe(true)`, `expect(x).toBe(x)`, anchored `assert True`, `assert_eq!(1, 1)`, Go `assert.True(t, true)` / `assert.Equal(t, x, x)` |
| `lint-bypass` | `error` | AST+Diff | Added `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `eslint-disable`, `biome-ignore`, `#[allow(warnings)]`, `#![allow(warnings)]`, `# noqa`, `# ruff: noqa`, Go `//nolint` |
| `placeholder-impl` | `error` | AST+Diff | Added `unimplemented!()`, `todo!()`, `NotImplementedError` (skips Python `@abstractmethod`), Go `panic("not implemented")` / `panic("TODO")`, `TODO: implement`, `// ... rest of implementation` |
| `hardcoded-secret` | `error` | Diff | GitHub (`ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`), OpenAI/Anthropic, Stripe (`sk_live_`), AWS, DB password URLs, Telegram/npm/PyPI/HF tokens, private keys (redacted to 4 prefix chars + `***[REDACTED]`) |
| `debug-leftover` | `warn` | AST+Diff | `dbg!()`, `debugger;`, `breakpoint()`, `console.log("debug")`, `print("here")`, Go `fmt.Println("debug")` in non-test code |
| `guard-removal` | `warn` | Diff | Removed `if (!`, `== null`, `if not `, `is None:`, `?`, `.ok_or(`, `return Err(`, `throw new`, or Go `if err != nil` guard without replacement |
| `comment-slop` | `warn` | AST+Diff | Obvious AI narration comments in code (`// Initialize the ...`, `# This function returns ...`) |
| `thin-wrapper` | `warn` | AST | Newly added single-statement pass-through function (TS/JS/Py/Rust/Go free functions) forwarding exact parameters with zero logic (skips getters, Rust trait impls, and Go methods) |
| `dep-bloat` | `warn` | Diff | New dependency added in `package.json` or `Cargo.toml` (ignores version bumps and `[profile.release]`) |
| `diff-bloat` | `warn` | Diff | Single diff touching `>15` files or `>600` added lines (diff mode only) |

## Real-World Commit History Audit (`slopgate audit-history`)

Every number below is reproducible locally by replaying real non-merge commits against their exact historical git blobs (`<sha>:<path>`) with zero LLM calls:

```bash
slopgate audit-history --commits 50 --repo /path/to/repo
slopgate audit-history --commits 50 --repo /path/to/repo --format json
```

Measured across 6 real repositories in this portfolio (**74 commits, 2,804 files scanned** with default `v0.3.0` config):

| Repository | Languages | Commits | Files | Clean Commits | Blocking Commits | `hollow-test` / `test-weakening` / `placeholder-impl` | Notes on Blocking Findings |
|---|---|---:|---:|---:|---:|---:|---|
| `slopgate` | Rust | 3 | 43 | 1 / 3 | 1 | **0 / 0 / 0** | `v0.1.0` initial commit had 1 synthetic test token + 1 lint directive (`v0.2.0` had **0 errors**) |
| `mcpdiet` | Rust | 6 | 48 | 4 / 6 | **0** | **0 / 0 / 0** | 0 blocking errors across entire history |
| `hudpill` | Rust | 5 | 47 | 3 / 5 | **0** | **0 / 0 / 0** | 0 blocking errors across entire history |
| `readmeclip` | Rust | 5 | 39 | 3 / 5 | **0** | **0 / 0 / 0** | 0 blocking errors across entire history |
| `shellveil` | Rust | 5 | 62 | 2 / 5 | 2 | **0 / 0 / 0** | Synthetic secret test fixtures (`hardcoded-secret`) |
| `bigbullui` | TS / TSX / JS | 50 | 2,565 | 35 / 50 | 7 | **0 / 0 / 0** | Real `empty-catch` (23) and `lint-bypass` (3) in UI/CLI commits |
| **Total** | **Rust + TS/JS** | **74** | **2,804** | **48 / 74** | **10** | **0 / 0 / 0** | **0 false positives on `hollow-test`, `test-weakening`, `tautology-assert`, `placeholder-impl`, `debug-leftover`** |

## Install

```bash
# Install from crates.io (Rust 1.87+)
cargo install slopgate

# Or download a prebuilt binary via cargo-binstall
cargo binstall slopgate

# Or universal Unix installer (Linux x86_64 musl, macOS arm64/x86_64, verifies SHA-256)
curl -fsSL https://raw.githubusercontent.com/F0Rextasy/slopgate/main/install.sh | sh

# Packaging manifests included in repo:
#   Homebrew: packaging/homebrew/slopgate.rb
#   Scoop:    packaging/scoop/slopgate.json

# Optional: install the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/slopgate

# Prebuilt binaries (Linux gnu/musl, macOS arm64/x64, Windows x64) + SHA256SUMS:
# https://github.com/F0Rextasy/slopgate/releases
```

## Quick Start

```bash
# 1. Create a starter slopgate.toml in your repository root
slopgate init

# 2. Gate staged changes before committing (reads git index blobs directly)
slopgate check --staged

# 3. Compact 1-line-per-finding feedback for coding agents
slopgate check --diff --format agent

# 4. Wire Claude Code, Cursor, Codex CLI, or Git pre-commit hooks in one command
slopgate hook install claude
slopgate hook install cursor
slopgate hook install codex
slopgate hook install git

# 5. Pipe any unified diff from stdin
git diff -U0 origin/main...HEAD | slopgate check --diff-file -

# 6. Audit the last 50 real commits in any repo for false positives
slopgate audit-history --commits 50

# 7. Reproduce local in-memory engine latency on your own machine
slopgate bench --iterations 50
```

## Configuration (`slopgate.toml`) & Custom Regex Rules

`slopgate` searches the current directory and parent directories up to `.git` for `slopgate.toml` (or pass `--config <path>`). Unknown fields, unknown rule IDs, invalid regexes, and duplicate rule IDs fail fast with exit code `2`.

```toml
max_files = 15
max_added_lines = 600
max_file_bytes = 2097152 # 2 MB cap per file

ignore = [
  "node_modules",
  "target",
  "dist",
  "*.generated.ts",
  "**/fixtures/**",
]

[rules]
# Valid values: "error", "warn", "off"
empty-catch = "error"
hollow-test = "error"
thin-wrapper = "off"

# User-defined regex rules (validated and compiled eagerly on load)
[[custom_rules]]
id = "no-eval"
severity = "error"
pattern = "\\beval\\s*\\("
message = "Dynamic eval() is forbidden in application code."
file_glob = "src/**/*.ts"
```

## Inline Suppression (Accountable Opt-Out)

When a specific line is intentional, suppress it with a **mandatory reason** on the same line or the line immediately above. Suppressions without a reason are ignored. Works for built-in and `[[custom_rules]]` IDs alike.

```ts
// slopgate-ignore[empty-catch]: best-effort socket teardown during shutdown
try { socket.close(); } catch {}
```

```go
// slopgate-ignore[empty-catch]: best-effort temp file cleanup on exit
_ = os.Remove(tmpPath)
```

## Multi-Agent Hooks, Pre-Commit & GitHub Action

### Agent Hooks (`claude`, `cursor`, `codex`)

All three agent hook installers preserve existing hooks, create a one-time `.json.bak` backup before first edit, and refuse to overwrite invalid JSON:

| Target | Config File | Event | Run Command |
|---|---|---|---|
| `claude` | `~/.claude/settings.json` | `PostToolUse` (`Edit\|Write\|MultiEdit`) | `slopgate hook run claude` |
| `cursor` | `~/.cursor/hooks.json` | `afterFileEdit` | `slopgate hook run cursor` |
| `codex` | `~/.codex/hooks.json` (`$CODEX_HOME/hooks.json`) | `PostToolUse` (`apply_patch\|Edit\|Write\|MultiEdit`) | `slopgate hook run codex` |
| `git` | `.git/hooks/pre-commit` (via `git rev-parse --git-path`) | `pre-commit` | `slopgate check --staged` |

Each agent handler reads the tool JSON payload from stdin, scans tracked files via `git diff -- <file>` and newly created untracked files via full-file scan, emits `{"decision":"block","reason":"..."}` on blocking errors, and exits `0` cleanly outside git repositories.

### Pre-Commit Framework (`.pre-commit-hooks.yaml`)

```yaml
repos:
  - repo: https://github.com/F0Rextasy/slopgate
    rev: v0.3.0
    hooks:
      - id: slopgate
      # Or fail on warnings too:
      # - id: slopgate-strict
```

### Composite GitHub Action (`action.yml`)

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0

- name: Gate PR diff for AI slop
  uses: F0Rextasy/slopgate@v0.3.0
  with:
    format: github
    strict: "false"
```

Or generate SARIF 2.1.0 for GitHub Code Scanning:

```yaml
- name: Generate SARIF
  run: slopgate check --base origin/${{ github.base_ref }} --format sarif > slopgate.sarif
```

## Exit Codes

| Exit Code | Meaning |
|---:|---|
| `0` | Passed (0 errors; warnings allowed unless `--strict` is set). |
| `1` | Blocked (one or more `error` findings, or `warn` findings with `--strict`). |
| `2` | Usage, configuration, invalid custom regex, missing path, or git execution error. |

## Who is this NOT for?

- If you want formatting or style linting (semicolons, import sorting, unused variables), keep using `eslint`, `ruff`, `rustfmt`, `clippy`, and `golangci-lint`. `slopgate` is intentionally not a general-purpose style linter; it exists specifically to block LLM cheating patterns and diff slop in milliseconds.

## More F0Rextasy Open-Source Tools

| Project | Purpose |
|---|---|
| [`bigbullui`](https://github.com/F0Rextasy/bigbullui) | Copy-paste React + Tailwind UI components & blocks with local MCP catalog |
| [`mcpdiet`](https://github.com/F0Rextasy/mcpdiet) | Cut MCP tool schema token bloat by compiling heavy servers into lean skills |
| [`hudpill`](https://github.com/F0Rextasy/hudpill) | Lightweight desktop Dynamic Island HUD for monitoring coding agents |
| [`shellveil`](https://github.com/F0Rextasy/shellveil) | Zero-trust secret-redacting wrapper and proxy for AI coding agents |
| [`readmeclip`](https://github.com/F0Rextasy/readmeclip) | Record crisp, auto-zooming terminal and desktop demo GIFs for READMEs |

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
