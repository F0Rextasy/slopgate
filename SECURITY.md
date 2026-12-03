# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.2.x` | Yes |
| `< 0.2.0` | No |

## Threat Model & Guarantees

- **Zero secret leakage in diagnostics:** `hardcoded-secret` redacts every matched secret via regex replacement, preserving at most 4 leading characters followed by `***[REDACTED]` across all output formats (`human`, `agent`, `json`, `sarif`, `github`).
- **Git option injection protection:** `--base` refs are validated against leading `-`, whitespace, and NUL characters and passed after `--end-of-options` and before `--`.
- **Untrusted diff isolation:** `--diff-file` never reads arbitrary files from disk. Repository reads canonicalize paths inside `git rev-parse --show-toplevel`, reject `..`/root/prefix components, skip symlinks, and enforce `max_file_bytes` (default 2 MB).
- **Offline & zero network:** `slopgate` makes zero outbound network calls and sends zero code or prompts to any LLM API.

## Reporting a Vulnerability

Please do not open a public GitHub issue for security vulnerabilities. Report them privately via GitHub Security Advisories at `https://github.com/F0Rextasy/slopgate/security/advisories/new`. We aim to acknowledge reports within 48 hours.
