# Contributing to `slopgate`

Thank you for your interest in improving `slopgate`.

## Development Setup

Requirements: Rust `1.87+` and `git`.

```bash
git clone https://github.com/F0Rextasy/slopgate.git
cd slopgate
cargo test --all-targets
```

## Required Quality Gates

Every pull request must pass all of the following checks with zero warnings:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo run -- check src --strict
```

## Rule Design Guidelines

1. **Deterministic only:** Every rule must run locally in milliseconds with 0 LLM tokens.
2. **Low false positives:** AST-gate code rules so string literals, comments, and Markdown headings do not trigger false alarms.
3. **Regression tests required:** Every bug fix or rule adjustment must include both positive (true slop caught) and negative (clean idiomatic code passes) test cases in `src/rules/tests.rs` or `tests/integration.rs`.
4. **Accountable suppression:** Never hardcode silent bypasses; users can suppress legitimate exceptions with `// slopgate-ignore[rule-id]: <reason>`.
