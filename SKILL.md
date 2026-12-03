---
name: slopgate
description: Deterministic Rust + tree-sitter gate that catches AI coding slop (empty catch blocks, test.skip, dropped assertions, tautologies, @ts-ignore, secret leaks) in milliseconds with 0 LLM tokens. Use before finishing any code edit or commit.
license: MIT
---

# slopgate

Use `slopgate` as a fast, deterministic local verification gate before completing any coding task or git commit.

## When to Run

1. After editing TypeScript, JavaScript, Python, or Rust files (`slopgate check --diff --format agent`).
2. Before committing staged changes (`slopgate check --staged --format agent`).
3. In CI or PR pipelines (`slopgate check --base origin/main --format github` or `--format sarif`).
4. Automatically after every Claude Code edit via `slopgate hook install claude` (`slopgate hook run claude`).

## Core Commands

```bash
# Compact 1-line-per-finding output for agent self-repair (0 LLM tokens)
slopgate check --diff --format agent

# Pre-commit check on staged changes (reads git index blobs directly)
slopgate check --staged --format agent

# Scan a unified diff piped from stdin
git diff -U0 | slopgate check --diff-file - --format agent

# List all 12 built-in AST + diff rules
slopgate rules

# Wire automatic Claude Code PostToolUse or Git pre-commit hooks
slopgate hook install claude
slopgate hook install git
```

## Rules Enforced

- **Blocking (`error`, exit 1):** `empty-catch`, `test-weakening`, `tautology-assert`, `lint-bypass`, `placeholder-impl`, `hardcoded-secret`.
- **Advisory (`warn`, exit 1 with `--strict`):** `debug-leftover`, `guard-removal`, `comment-slop`, `thin-wrapper`, `dep-bloat`, `diff-bloat`.

## Inline Suppression

When a finding is genuinely intentional, suppress it with a mandatory reason on the same line or the line above:

```ts
// slopgate-ignore[empty-catch]: best-effort socket teardown during shutdown
try { socket.close(); } catch {}
```

When `slopgate` returns exit code `1`, fix the root cause in code directly; never silence diagnostics with `@ts-ignore`, `#[allow(warnings)]`, or `it.skip`.
