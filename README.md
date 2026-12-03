<p>
  <img src="https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/logo.svg" alt="slopgate Red-Ink AST Diff-Gate logo" width="242" />
</p>

# slopgate

**Stop burning Frontier LLM tokens to catch AI coding slop.**

A deterministic Rust + `tree-sitter` diff gate that catches empty `catch {}` blocks, `it.skip`, deleted test files, dropped assertions, tautologies, `@ts-ignore`, truncation comments, and hardcoded secrets across TypeScript, JavaScript, Python, and Rust in milliseconds with **0 LLM tokens**.

[![CI](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml/badge.svg)](https://github.com/F0Rextasy/slopgate/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/slopgate.svg)](https://crates.io/crates/slopgate)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Rust 1.87+](https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust)](https://www.rust-lang.org)
[![Telegram Community](https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white)](https://t.me/BigBull_App)
[![Support on Kreosus](https://img.shields.io/badge/Kreosus-Support-E91E63)](https://kreosus.com/f0rextasy)

---

## Why Not Just Use an LLM Reviewer or ESLint?

| Dimension | LLM Code Reviewer | Classic Linters (`eslint` / `ruff` / `clippy`) | `slopgate` (`v0.2.0`) |
|---|---|---|---|
| In-Memory AST + Diff Engine (`slopgate bench`) | 5,000-15,000 ms | 300-2,000 ms | **0.46 ms p50 (0.59 ms avg)** |
| End-to-End CLI Scan (disk/git + 12 Rust files) | 5,000-15,000 ms | 500-3,000 ms | **~8-45 ms** (`45.39 ms` on own `src/`) |
| Token / API Cost per Diff | `$0.02-$0.08` | `$0.00` | **$0.00 (0 LLM tokens)** |
| Determinism | Probabilistic (skips rules) | Deterministic | **100% deterministic AST + diff** |
| Catches Deleted Tests & Net Removed Assertions | Unreliable | No | **Yes (`test-weakening`)** |
| Catches Removed Auth/Null/Error Guards | Unreliable | No | **Yes (`guard-removal`)** |
| Claude Code `PostToolUse` Hook | Manual prompt | Slow / noisy | **Native JSON blocker (`hook run claude`)** |
| Footprint | Cloud API | Node + Python + Cargo | **Single 6.37 MB Rust binary** |

> Note on timing: `slopgate bench` measures pure in-memory diff parsing + `tree-sitter` AST + rule execution (`0.46 ms p50` on a 4-language diff), excluding OS process spawn and `git diff` I/O. End-to-end CLI runs including `git` or full-directory disk reads typically complete in `8-45 ms`. `slopgate check src --strict` passes with **0 errors and 0 warnings** on its own codebase in CI.

## Live Terminal Capture (Real `slopgate.exe` Output)

Unedited Windows console capture of `slopgate.exe` blocking an AI-slop diff (`human` + `--format agent`), passing a clean real fix with 0 false positives, and running a 50-iteration local benchmark:

![Real Windows terminal capture of slopgate.exe blocking AI slop, passing clean diff, and running benchmark](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/demo.gif)

<details>
<summary>View still capture of live <code>SLOPGATE BLOCKED</code> output</summary>

![Real Windows terminal capture of slopgate blocking empty-catch, lint-bypass, test-weakening, and tautology-assert](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/demo-blocked.png)

</details>

## Pipeline Architecture

![slopgate Red-Ink AST Diff-Gate pipeline: git diff to rayon + tree-sitter AST engine to 12 deterministic rules](https://raw.githubusercontent.com/F0Rextasy/slopgate/main/assets/architecture.svg)

## All 12 Built-In Rules (`slopgate rules`)

High-confidence anti-cheating rules default to `error` (exit `1`). Advisory smell rules default to `warn` (exit `0` unless `--strict` is passed). Code rules are AST-gated so string literals and Markdown headings do not trigger false alarms.

| Rule ID | Default | Engine | What AI Slop It Catches |
|---|---:|---|---|
| `empty-catch` | `error` | AST | Empty `catch {}`, `.catch(() => {})`, broad `except:`/`except* Exception: pass`, unconditional `Err(_) => {}` / `Err(_) => ()` |
| `test-weakening` | `error` | Diff+AST | Added `it.skip`/`it.todo`/`pytest.skip`/`#[ignore]`, deleted test files, or net assertions removed (including Rust `#[cfg(test)]`) |
| `tautology-assert` | `error` | AST+Pattern | `expect(true).toBe(true)`, `expect(x).toBe(x)`, anchored `assert True`, `assert_eq!(1, 1)` |
| `lint-bypass` | `error` | AST+Diff | Added `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `eslint-disable`, `biome-ignore`, `#[allow(warnings)]`, `#![allow(warnings)]`, `# noqa`, `# ruff: noqa` |
| `placeholder-impl` | `error` | AST+Diff | Added `unimplemented!()`, `todo!()`, `NotImplementedError` (skips Python `@abstractmethod`), `TODO: implement`, `// ... rest of implementation` |
| `hardcoded-secret` | `error` | Diff | GitHub (`ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`), OpenAI/Anthropic, Stripe (`sk_live_`), AWS, DB password URLs, Telegram/npm/PyPI/HF tokens, private keys (strictly redacted to 4 prefix chars + `***[REDACTED]`) |
| `debug-leftover` | `warn` | AST+Diff | `dbg!()`, `debugger;`, `breakpoint()`, `console.log("debug")`, `print("here")` in non-test code |
| `guard-removal` | `warn` | Diff | Removed `if (!`, `== null`, `if not `, `is None:`, `?`, `.ok_or(`, `return Err(`, `throw new` guard without replacement |
| `comment-slop` | `warn` | AST+Diff | Obvious AI narration comments in code (`// Initialize the ...`, `# This function returns ...`) |
| `thin-wrapper` | `warn` | AST | Newly added single-statement pass-through function or JS/TS arrow function forwarding exact parameters with zero logic (skips getters and Rust trait impls) |
| `dep-bloat` | `warn` | Diff | New dependency added in `package.json` or `Cargo.toml` (ignores version bumps and `[profile.release]`) |
| `diff-bloat` | `warn` | Diff | Single diff touching `>15` files or `>600` added lines (diff mode only) |

## Install

```bash
# Install from crates.io (Rust 1.87+)
cargo install slopgate

# Or download a prebuilt binary via cargo-binstall
cargo binstall slopgate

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

# 4. Wire Claude Code PostToolUse or Git pre-commit hooks in one command
slopgate hook install claude
slopgate hook install git

# 5. Pipe any unified diff from stdin
git diff -U0 origin/main...HEAD | slopgate check --diff-file -

# 6. Reproduce local in-memory engine latency on your own machine
slopgate bench --iterations 50
```

## Configuration (`slopgate.toml`)

`slopgate` automatically searches the current directory and parent directories up to `.git` for `slopgate.toml` (or pass `--config <path>`). Unknown fields and unknown rule IDs fail fast with a clear error.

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
thin-wrapper = "off"
```

## Inline Suppression (Accountable Opt-Out)

When a specific line is intentional, suppress it with a **mandatory reason** on the same line or the line immediately above. Suppressions without a reason are ignored.

```ts
// slopgate-ignore[empty-catch]: best-effort socket teardown during shutdown
try { socket.close(); } catch {}
```

```python
# slopgate-ignore[lint-bypass]: legacy generated typing shim
value = load_legacy()  # noqa
```

## Claude Code Hook & GitHub Actions

### Claude Code `PostToolUse`

`slopgate hook install claude` registers `slopgate hook run claude` in `~/.claude/settings.json` (preserving existing hooks and refusing to overwrite invalid JSON). On every `Edit`, `Write`, or `MultiEdit`:

- Reads Claude's stdin JSON (`tool_input.file_path`, `cwd`).
- Scans tracked files via `git diff -- <file>` and newly created untracked files via full-file scan.
- Emits `{"decision":"block","reason":"..."}` when blocking errors are found, and exits `0` cleanly outside git repositories.

### GitHub Actions

```yaml
- name: Run slopgate on PR diff
  run: slopgate check --base origin/${{ github.base_ref }} --format github

# Or upload SARIF 2.1.0 to GitHub Code Scanning:
- name: Generate SARIF
  run: slopgate check --base origin/${{ github.base_ref }} --format sarif > slopgate.sarif
```

## Exit Codes

| Exit Code | Meaning |
|---:|---|
| `0` | Passed (0 errors; warnings allowed unless `--strict` is set). |
| `1` | Blocked (one or more `error` findings, or `warn` findings with `--strict`). |
| `2` | Usage, configuration, missing path, or git execution error. |

## Who is this NOT for?

- If you want formatting or style linting (semicolons, import sorting, unused variables), keep using `eslint`, `ruff`, `rustfmt`, and `clippy`. `slopgate` is intentionally not a general-purpose style linter; it exists specifically to block LLM cheating patterns and diff slop in milliseconds.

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
