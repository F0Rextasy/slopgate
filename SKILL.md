---
name: slopgate
description: Deterministic Rust + tree-sitter gate that catches AI coding slop (empty catch blocks, hollow tests, test.skip, dropped assertions, tautologies, @ts-ignore, secret leaks, custom regex rules) across TypeScript, JavaScript, Python, Rust, and Go in milliseconds with 0 LLM tokens. Use before finishing any code edit or commit.
license: MIT
---

# slopgate

Use `slopgate` as a fast, deterministic local verification gate before completing any coding task or git commit.

## When to Run

1. After editing TypeScript, JavaScript, Python, Rust, or Go files (`slopgate check --diff --format agent`).
2. Before committing staged changes (`slopgate check --staged --format agent`).
3. In CI or PR pipelines (`slopgate check --base origin/main --format github` or `--format sarif`, or via `F0Rextasy/slopgate@v0.3.0`).
4. Automatically after agent edits via `slopgate hook install claude|cursor|codex|git`.
5. To audit false-positive rates across real commit history (`slopgate audit-history --commits 50`).

## Core Commands

```bash
# Compact 1-line-per-finding output for agent self-repair (0 LLM tokens)
slopgate check --diff --format agent

# Pre-commit check on staged changes (reads git index blobs directly)
slopgate check --staged --format agent

# Scan a unified diff piped from stdin
git diff -U0 | slopgate check --diff-file - --format agent

# List all 13 built-in AST + diff rules
slopgate rules

# Wire automatic agent or Git hooks
slopgate hook install claude
slopgate hook install cursor
slopgate hook install codex
slopgate hook install git

# Replay the last 50 real git commits for a false-positive audit
slopgate audit-history --commits 50 --format json
```

## Rules Enforced

- **Blocking (`error`, exit 1):** `empty-catch`, `test-weakening`, `hollow-test`, `tautology-assert`, `lint-bypass`, `placeholder-impl`, `hardcoded-secret`.
- **Advisory (`warn`, exit 1 with `--strict`):** `debug-leftover`, `guard-removal`, `comment-slop`, `thin-wrapper`, `dep-bloat`, `diff-bloat`.
- **Custom Rules (`[[custom_rules]]` in `slopgate.toml`):** User-defined regex rules with optional `file_glob`.

## Inline Suppression

When a finding is genuinely intentional, suppress it with a mandatory reason on the same line or the line above:

```ts
// slopgate-ignore[empty-catch]: best-effort socket teardown during shutdown
try { socket.close(); } catch {}
```

When `slopgate` returns exit code `1`, fix the root cause in code directly; never silence diagnostics with `@ts-ignore`, `#[allow(warnings)]`, `t.Skip()`, or `it.skip`.
