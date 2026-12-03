# Changelog

All notable changes to `slopgate` are documented in this file.

## [0.3.0] - 2026-12-03

### Added
- **Go language support (`tree-sitter-go`):** Added `Lang::Go` (`.go`, `*_test.go`) across AST and line rules:
  - `empty-catch`: catches empty `if err != nil {}` blocks and swallowed `_ = fn()` error calls while allowing guarded returns (`if err != nil { return err }`), narrow checks (`if errors.Is(...)`), and non-call blank assignments (`_ = x`, `var _ io.Reader = ...`).
  - `test-weakening`: catches `t.Skip`/`t.Skipf`/`t.SkipNow` in `*_test.go` (ignoring non-test `.Skip()` calls) and dropped `t.Error`/`t.Fatal`/`assert.`/`require.` assertions.
  - `placeholder-impl`: catches `panic("not implemented")` and `panic("TODO...")` while allowing real runtime panics.
  - `thin-wrapper`: catches exact pass-through free Go functions while skipping methods (implicit interfaces).
  - `tautology-assert`, `guard-removal`, `lint-bypass` (`//nolint`), and `debug-leftover` (`fmt.Println("debug")`) support for Go.
- **`hollow-test` rule (13th built-in rule, default `error`):** Deterministic AST rule across TypeScript, JavaScript, Python, Rust, and Go that blocks newly added test functions containing zero assertions, expects, panics, or verification helper calls (`assert*`/`expect*`/`check*`/`verify*`/`require*`). Automatically skips Rust `#[should_panic]`, `-> Result` tests with `?`, Python `@pytest.fixture`, and Go `TestMain`.
- **`[[custom_rules]]` in `slopgate.toml`:** User-defined regex rules (`id`, `severity`, `pattern`, `message`, optional `file_glob`), validated and compiled eagerly on `Config::load` (rejecting invalid regexes, empty fields, duplicate IDs, and collisions with built-in rules). Respects inline `slopgate-ignore[<id>]: <reason>` suppressions and emits valid SARIF 2.1.0 rule entries.
- **Multi-agent hook support (`cursor`, `codex`):** Extended `slopgate hook install/uninstall/run` to support Cursor (`~/.cursor/hooks.json`, `afterFileEdit`) and OpenAI Codex CLI (`~/.codex/hooks.json`, `PostToolUse`) alongside Claude Code and Git pre-commit.
- **`slopgate audit-history --commits <N> [--repo <path>] [--format human|json]`:** Replays the last N non-merge git commits in any repository against exact historical blobs (`<sha>:<path>`) and reports commit counts, file counts, flagged commits, per-rule counts, and false-positive audit summary.
- **CI, Pre-Commit & Distribution:** Added root `.pre-commit-hooks.yaml`, composite GitHub Action (`action.yml` with SHA-256 verification), `install.sh`, `packaging/homebrew/slopgate.rb`, `packaging/scoop/slopgate.json`, and `1280x640` Red-Ink Open Graph preview (`assets/og-social.png`).

## [0.2.0] - 2026-12-03

### Security
- Fixed `redact_snippet` to redact matched secret substrings via regex `replace_all`, preserving at most 4 prefix characters + `***[REDACTED]` across all output formats (`human`, `agent`, `json`, `sarif`, `github`).
- Scoped `looks_like_placeholder_secret` strictly to the matched secret token (and only the password segment of database URLs) instead of the entire line.
- Expanded `hardcoded-secret` detection to cover GitHub `gho_`/`ghu_`/`ghs_`/`ghr_`, Stripe `sk_live_`/`rk_live_`, database URLs with passwords, Telegram bot tokens, npm/PyPI/HuggingFace tokens, and `BEGIN ENCRYPTED PRIVATE KEY`.
- Prevented `--base` git option injection by validating refs and passing `--end-of-options` and `--`.
- Isolated `--diff-file` from disk reads (`repo_root = None`), enforced canonical path containment inside `repo_root`, skipped symlinks via `symlink_metadata`, and capped file/reconstructed buffer sizes (`max_file_bytes`, default 2 MB) to prevent OOM/DoS.

### Added
- `slopgate hook run claude`: native Claude Code `PostToolUse` handler reading stdin JSON (`tool_input.file_path`, `cwd`), scanning both tracked diffs and newly created untracked files, emitting structured `{"decision":"block","reason":"..."}` JSON, and exiting `0` cleanly outside git repositories.
- Inline suppression with mandatory reason: `// slopgate-ignore[rule-id]: <reason>` and `# slopgate-ignore[rule-id]: <reason>`.
- `--format github` for native GitHub Actions `::error` / `::warning` annotations.
- `--diff-file -` to read unified diffs directly from stdin.
- Parent-directory `slopgate.toml` discovery, glob pattern matching in `ignore`, `#[serde(deny_unknown_fields)]`, and rule ID validation.
- `[package.metadata.binstall]`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and issue template.

### Fixed
- Unified diff parser now tracks `old_rem`/`new_rem` hunk counters (preventing `++ ` / `-- ` corruption), retains deleted files (`+++ /dev/null`) so deleted test files trigger `test-weakening`, unquotes C-escaped UTF-8 paths, strips timestamps/`[abciwo]/`, and runs git with `-c core.quotepath=false --no-ext-diff --no-textconv --src-prefix=a/ --dst-prefix=b/`.
- `--staged` now loads blobs from the git index via `git show :<path>` (and `--base` via `git show HEAD:<path>`) relative to `git rev-parse --show-toplevel`.
- AST-gated line rules so string literals and Markdown headings never trigger false positives; `slopgate check src --strict` now passes with 0 errors and 0 warnings on its own codebase.
- Improved rule accuracy across `empty-catch`, `test-weakening` (including Rust `#[cfg(test)]`), `tautology-assert`, `lint-bypass`, `placeholder-impl` (skips Python `@abstractmethod`, detects truncation slop), `thin-wrapper` (exact pass-through args + JS/TS arrows), `dep-bloat` (ignores version bumps and `[profile.release]`), `guard-removal`, `debug-leftover`, and `diff-bloat` (diff mode only).
- Fixed Claude/Git hook installation & uninstallation: refuses to overwrite corrupt `settings.json`, preserves existing backups and sibling hooks, resolves Git hook path via `git rev-parse --git-path hooks/pre-commit`, emits `slopgate check --staged || exit $?`, and fixes marker slicing.
- Fixed SARIF 2.1.0 output (`tool.driver.rules`, percent-encoded URIs, no invalid `<diff>` URI) and `NO_COLOR`/TTY handling.
- Optimized AST traversal with thread-local parser reuse and `partition_point` subtree pruning; split `src/rules.rs` into `src/rules/{mod.rs, line.rs, ast.rs, diff_delta.rs}`.

## [0.1.0] - 2026-04-01

- Initial release with 12 deterministic AST + diff rules across TypeScript, JavaScript, Python, and Rust.
