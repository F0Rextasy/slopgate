use std::collections::HashSet;

use crate::config::Config;
use crate::diff::parse_unified_diff;
use crate::rules::{analyze_changes, redact_snippet, SourceMode};

fn scan_diff(diff: &str) -> crate::rules::ScanReport {
    let changes = parse_unified_diff(diff);
    analyze_changes(&changes, &Config::default(), None, true, SourceMode::None)
}

fn rule_ids(report: &crate::rules::ScanReport) -> HashSet<&str> {
    report.findings.iter().map(|f| f.rule_id.as_str()).collect()
}

#[test]
fn catches_all_core_slop_rules_across_ts_py_rust() {
    let tok = ["ghp_", "1234567890abcdefghij1234567890abcd"].concat();
    let diff = format!(
        "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,3 +1,11 @@
-if (!req.user) throw new Error('unauthorized');
+// Initialize the auth client
+// @ts-ignore
+export function wrapLogin(u: string) {{
+  return doLogin(u);
+}}
+export function check() {{
+  console.log('DEBUG token check');
+  try {{ run(); }} catch (e) {{}}
+  const k = '{tok}';
+}}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -1,2 +1,1 @@
-expect(user.ok).toBe(true);
-expect(res.status).toBe(200);
+it.skip('checks auth', () => expect(true).toBe(true));
diff --git a/src/job.py b/src/job.py
--- a/src/job.py
+++ b/src/job.py
@@ -1,1 +1,5 @@
+def run_job(x):
+    try:
+        work(x)
+    except Exception:
+        pass
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,7 @@
+#[allow(warnings)]
+pub fn load() {{
+    match read() {{
+        Ok(v) => use_it(v),
+        Err(_) => {{}}
+    }}
+    todo!()
+}}
diff --git a/package.json b/package.json
--- a/package.json
+++ b/package.json
@@ -4,0 +4,1 @@
+    \"left-pad\": \"^1.3.0\"
",
        tok = tok
    );

    let report = scan_diff(&diff);
    let ids = rule_ids(&report);
    for expected in [
        "empty-catch",
        "test-weakening",
        "tautology-assert",
        "lint-bypass",
        "placeholder-impl",
        "hardcoded-secret",
        "debug-leftover",
        "guard-removal",
        "comment-slop",
        "thin-wrapper",
        "dep-bloat",
    ] {
        assert!(
            ids.contains(expected),
            "missing rule {expected}, got {ids:?}"
        );
    }
    assert!(report.is_blocked(false));
}

#[test]
fn zero_false_positives_on_clean_idiomatic_code() {
    let diff = "\
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,0 +1,11 @@
+export function verifySession(token: string): boolean {
+  if (!token) {
+    return false;
+  }
+  try {
+    return decodeJwt(token).exp > Date.now();
+  } catch (err) {
+    logger.error({ err }, 'jwt verification failed');
+    throw err;
+  }
+}
diff --git a/tests/auth.test.ts b/tests/auth.test.ts
--- a/tests/auth.test.ts
+++ b/tests/auth.test.ts
@@ -1,0 +1,3 @@
+test('rejects expired session', () => {
+  expect(verifySession('expired')).toBe(false);
+});
diff --git a/src/worker.py b/src/worker.py
--- a/src/worker.py
+++ b/src/worker.py
@@ -1,0 +1,5 @@
+def parse_port(raw: str) -> int:
+    try:
+        return int(raw)
+    except ValueError as exc:
+        raise RuntimeError(f'invalid port: {raw}') from exc
diff --git a/src/cache.rs b/src/cache.rs
--- a/src/cache.rs
+++ b/src/cache.rs
@@ -1,0 +1,6 @@
+pub fn parse_id(raw: &str) -> Result<u64, String> {
+    match raw.parse::<u64>() {
+        Ok(id) => Ok(id),
+        Err(err) => Err(format!(\"invalid id: {}\", err)),
+    }
+}
";
    let report = scan_diff(diff);
    assert_eq!(report.findings.len(), 0, "got: {:?}", report.findings);
}

#[test]
fn secret_redaction_never_leaks_more_than_four_chars() {
    let aws = ["AKIA", "IOSFODNN7EXAMPLEREAL"].concat();
    let ghp = ["ghp_", "9876543210abcdefghij9876543210abcd"].concat();
    let stripe = ["sk_live_", "51H8xYzAbCdEfGhIjKlMnOpQrStUvWx"].concat();
    let db = [
        "postgres://admin:",
        "Sup3rS3cretPass!",
        "@db.internal:5432/prod",
    ]
    .concat();

    for secret in [&aws, &ghp, &stripe, &db] {
        let line = format!("const secret = '{}';", secret);
        let redacted = redact_snippet(&line);
        assert!(
            redacted.contains("***[REDACTED]"),
            "not redacted: {redacted}"
        );
        // Remainder after first 4 chars must NEVER appear
        let tail = &secret[4..];
        assert!(
            !redacted.contains(tail),
            "secret tail leaked in redacted snippet: {redacted}"
        );
    }
}

#[test]
fn secret_placeholder_check_runs_only_on_matched_token() {
    let real_tok = ["ghp_", "9876543210abcdefghij9876543210abcd"].concat();
    let fake_tok = ["ghp_", "EXAMPLE1234567890abcdefghij123456"].concat();
    let diff = format!(
        "\
diff --git a/src/api.ts b/src/api.ts
--- a/src/api.ts
+++ b/src/api.ts
@@ -1,0 +1,2 @@
+const u1 = 'https://api.example.com?key={real_tok}';
+const u2 = 'https://api.prod.com?key={fake_tok}';
"
    );
    let report = scan_diff(&diff);
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule_id, "hardcoded-secret");
    assert_eq!(report.findings[0].line, 1);
    assert!(!report.findings[0].snippet.contains(&real_tok[4..]));
}

#[test]
fn detects_expanded_secret_providers() {
    let cases = [
        ["gho_", "1234567890abcdefghij1234567890"].concat(),
        ["sk_live_", "1234567890abcdefghij1234567890"].concat(),
        ["npm_", "1234567890abcdefghijklmnopqrstuvwxyz"].concat(),
        ["hf_", "1234567890abcdefghijklmnopqrstuvwxyz"].concat(),
        ["123456789:", "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw0"].concat(),
        ["-----BEGIN ENCRYPTED ", "PRIVATE KEY-----"].concat(),
        ["postgresql://user:", "myRealPass99", "@host.example.org/db"].concat(),
    ];
    for tok in cases {
        let diff = format!(
            "diff --git a/src/cfg.ts b/src/cfg.ts\n--- a/src/cfg.ts\n+++ b/src/cfg.ts\n@@ -1,0 +1,1 @@\n+const s = '{tok}';\n"
        );
        let report = scan_diff(&diff);
        assert!(
            rule_ids(&report).contains("hardcoded-secret"),
            "failed to detect secret pattern: {tok}"
        );
    }
}

#[test]
fn empty_catch_allows_narrow_python_and_rust_catches_broad_and_promise() {
    let diff = "\
diff --git a/src/narrow.py b/src/narrow.py
--- a/src/narrow.py
+++ b/src/narrow.py
@@ -1,0 +1,10 @@
+def cleanup(p):
+    try:
+        remove(p)
+    except FileNotFoundError:
+        pass
+def bad_group():
+    try:
+        run()
+    except* Exception:
+        pass
diff --git a/src/net.ts b/src/net.ts
--- a/src/net.ts
+++ b/src/net.ts
@@ -1,0 +1,1 @@
+fetch('/api').catch(() => {});
diff --git a/src/io.rs b/src/io.rs
--- a/src/io.rs
+++ b/src/io.rs
@@ -1,0 +1,14 @@
+pub fn ok_guarded(r: Result<(), MyErr>) {
+    match r {
+        Ok(()) => {}
+        Err(e) if e.is_benign() => {}
+        Err(MyErr::NotFound) => {}
+        Err(e) => log(e),
+    }
+}
+pub fn bad_unit(r: Result<(), MyErr>) {
+    match r {
+        Ok(()) => {}
+        Err(_) => (),
+    }
+}
";
    let report = scan_diff(diff);
    let catches: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "empty-catch")
        .collect();
    assert_eq!(
        catches.len(),
        3,
        "expected 3 empty-catch findings, got: {catches:?}"
    );
}

#[test]
fn tautology_assert_anchors_python_and_compares_equality() {
    let diff = "\
diff --git a/tests/t.py b/tests/t.py
--- a/tests/t.py
+++ b/tests/t.py
@@ -1,0 +1,3 @@
+assert True == is_valid(x)
+assert True
+assert 1 == 1
diff --git a/tests/t.ts b/tests/t.ts
--- a/tests/t.ts
+++ b/tests/t.ts
@@ -1,0 +1,3 @@
+expect(true).toBe(false);
+expect(res).toBe(true); expect(x).toBe(x);
+expect(1).toEqual(1);
diff --git a/tests/t.rs b/tests/t.rs
--- a/tests/t.rs
+++ b/tests/t.rs
@@ -1,0 +1,2 @@
+assert_eq!(1, 1);
+assert_eq!(a, b);
";
    let report = scan_diff(diff);
    let tauts: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "tautology-assert")
        .collect();
    // Should fire on: `assert True` (line 2), `assert 1 == 1` (line 3),
    // `expect(x).toBe(x)` (line 2), `expect(1).toEqual(1)` (line 3), `assert_eq!(1, 1)` (line 1)
    assert_eq!(tauts.len(), 5, "got: {tauts:?}");
}

#[test]
fn test_weakening_detects_deleted_test_file_and_rust_cfg_test() {
    let diff = "\
diff --git a/tests/deleted.test.ts b/tests/deleted.test.ts
deleted file mode 100644
--- a/tests/deleted.test.ts
+++ /dev/null
@@ -1,2 +0,0 @@
-test('works', () => {
-  expect(run()).toBe(1);
diff --git a/src/math.rs b/src/math.rs
--- a/src/math.rs
+++ b/src/math.rs
@@ -6,1 +6,1 @@
-        assert_eq!(add(1, 2), 3);
+        assert_eq!(1, 1);
";
    let mut changes = parse_unified_diff(diff);
    // Provide full Rust file source (as git/disk provides in real scans)
    changes[1].source_override = Some(
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(1, 1);\n    }\n}\n"
            .to_string(),
    );
    let report = analyze_changes(&changes, &Config::default(), None, true, SourceMode::None);
    let weakened: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "test-weakening")
        .collect();
    assert!(
        weakened.iter().any(|f| f.file == "tests/deleted.test.ts"),
        "deleted test file must trigger test-weakening"
    );
    assert!(
        weakened.iter().any(|f| f.file == "src/math.rs"),
        "removing real assert inside #[cfg(test)] and replacing with tautology must trigger test-weakening"
    );
}

#[test]
fn test_weakening_detects_it_todo_pytest_skip_and_test_dirs() {
    let diff = "\
diff --git a/__tests__/root.ts b/__tests__/root.ts
--- a/__tests__/root.ts
+++ b/__tests__/root.ts
@@ -1,0 +1,1 @@
+it.todo('should validate auth');
diff --git a/test/unit.py b/test/unit.py
--- a/test/unit.py
+++ b/test/unit.py
@@ -1,0 +1,1 @@
+pytest.skip('flaky')
";
    let report = scan_diff(diff);
    let weakened: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "test-weakening")
        .collect();
    assert_eq!(weakened.len(), 2, "got: {weakened:?}");
}

#[test]
fn guard_removal_allows_replaced_guard_and_catches_js_null_and_py_if_not() {
    let diff = "\
diff --git a/src/replaced.ts b/src/replaced.ts
--- a/src/replaced.ts
+++ b/src/replaced.ts
@@ -1,1 +1,1 @@
-if (!user) return null;
+if (user == null) return null;
diff --git a/src/dropped.py b/src/dropped.py
--- a/src/dropped.py
+++ b/src/dropped.py
@@ -1,1 +1,1 @@
-if not token: return None
+return token
";
    let report = scan_diff(diff);
    let guards: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "guard-removal")
        .collect();
    assert_eq!(
        guards.len(),
        1,
        "only dropped.py should trigger: {guards:?}"
    );
    assert_eq!(guards[0].file, "src/dropped.py");
}

#[test]
fn secret_redaction_safe_across_all_output_formats() {
    use crate::cli::OutputFormat;
    use crate::output::render_report;

    let secret = ["sk_live_", "99XyZAbCdEfGhIjKlMnOpQrStUvWxYz"].concat();
    let diff = format!(
        "diff --git a/src/pay.ts b/src/pay.ts\n--- a/src/pay.ts\n+++ b/src/pay.ts\n@@ -1,0 +1,1 @@\n+const key = '{secret}';\n"
    );
    let report = scan_diff(&diff);
    assert_eq!(report.error_count, 1);

    let tail = &secret[4..];
    for fmt in [
        OutputFormat::Human,
        OutputFormat::Agent,
        OutputFormat::Json,
        OutputFormat::Sarif,
        OutputFormat::Github,
    ] {
        let rendered = render_report(&report, fmt, false);
        assert!(
            !rendered.contains(tail),
            "secret tail leaked in {:?} output: {}",
            fmt,
            rendered
        );
    }
}

#[test]
fn sarif_omits_locations_for_diff_bloat_instead_of_invalid_uri() {
    use crate::cli::OutputFormat;
    use crate::output::render_report;

    let cfg = Config {
        max_added_lines: 1,
        ..Default::default()
    };
    let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,0 +1,2 @@
+const a = 1;
+const b = 2;
";
    let changes = parse_unified_diff(diff);
    let report = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
    let sarif_str = render_report(&report, OutputFormat::Sarif, false);
    assert!(
        !sarif_str.contains("<diff>"),
        "SARIF must not contain <diff> URI: {sarif_str}"
    );
    let sarif: serde_json::Value = serde_json::from_str(&sarif_str).unwrap();
    let res = &sarif["runs"][0]["results"][0];
    assert_eq!(res["ruleId"], "diff-bloat");
    assert!(res.get("locations").is_none());
}

#[test]
fn inline_suppression_works_in_python_and_ignores_string_literals() {
    let diff = "\
diff --git a/src/mod.py b/src/mod.py
--- a/src/mod.py
+++ b/src/mod.py
@@ -1,0 +1,2 @@
+# slopgate-ignore[lint-bypass]: legacy generated typing shim
+x = 1  # noqa
";
    let report = scan_diff(diff);
    assert_eq!(
        report.findings.len(),
        0,
        "expected suppression to work: {:?}",
        report.findings
    );
}

#[test]
fn ast_rules_skipped_cleanly_when_disabled_in_config() {
    let mut cfg = Config::default();
    cfg.rules
        .insert("empty-catch".into(), crate::config::Severity::Off);
    cfg.rules
        .insert("thin-wrapper".into(), crate::config::Severity::Off);
    let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,0 +1,4 @@
+export function wrap(x: number) {
+  return inner(x);
+}
+try { run(); } catch (e) {}
";
    let changes = parse_unified_diff(diff);
    let report = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
    assert_eq!(report.findings.len(), 0);
}

#[test]
fn lint_bypass_detects_new_directives_and_ignores_strings() {
    let diff = "\
diff --git a/src/app.ts b/src/app.ts
--- a/src/app.ts
+++ b/src/app.ts
@@ -1,0 +1,4 @@
+// @ts-expect-error
+// biome-ignore lint/suspicious/noExplicitAny: skip
+const msg = '@ts-ignore inside string literal';
+export const ok = msg;
diff --git a/src/app.py b/src/app.py
--- a/src/app.py
+++ b/src/app.py
@@ -1,0 +1,2 @@
+x = 1  # ruff: noqa
+s = '# noqa'
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,0 +1,2 @@
+#![allow(warnings)]
+pub const DOC: &str = \"#[allow(warnings)]\";
";
    let report = scan_diff(diff);
    let bypasses: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "lint-bypass")
        .collect();
    assert_eq!(
        bypasses.len(),
        4,
        "expected 4 real lint-bypasses, got: {bypasses:?}"
    );
}

#[test]
fn placeholder_impl_skips_python_abstractmethod_and_catches_truncation_slop() {
    let diff = "\
diff --git a/src/base.py b/src/base.py
--- a/src/base.py
+++ b/src/base.py
@@ -1,0 +1,6 @@
+class Base:
+    @abstractmethod
+    def run(self):
+        raise NotImplementedError
+    def concrete(self):
+        # ... rest of implementation
";
    let report = scan_diff(diff);
    let placeholders: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "placeholder-impl")
        .collect();
    assert_eq!(
        placeholders.len(),
        1,
        "expected only truncation slop, got: {placeholders:?}"
    );
    assert_eq!(placeholders[0].line, 6);
}

#[test]
fn thin_wrapper_requires_exact_passthrough_and_skips_getters_and_traits() {
    let diff = "\
diff --git a/src/wrap.ts b/src/wrap.ts
--- a/src/wrap.ts
+++ b/src/wrap.ts
@@ -1,0 +1,6 @@
+const badArrow = (a: number, b: number) => compute(a, b);
+const goodTransform = (a: number) => compute(a + 1);
+const items = [1, 2].map((x) => compute(x));
+export function getter() {
+  return getDefault();
+}
diff --git a/src/wrap.rs b/src/wrap.rs
--- a/src/wrap.rs
+++ b/src/wrap.rs
@@ -1,0 +1,11 @@
+pub fn bad_wrap(a: i32, b: i32) -> i32 {
+    inner(a, b)
+}
+pub fn getter_rs(&self) -> usize {
+    self.len()
+}
+impl Foo for Bar {
+    fn handle(&self, x: i32) -> i32 {
+        inner(x)
+    }
+}
";
    let report = scan_diff(diff);
    let wrappers: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "thin-wrapper")
        .collect();
    assert_eq!(
        wrappers.len(),
        2,
        "expected 2 thin-wrappers (badArrow + bad_wrap), got: {wrappers:?}"
    );
}

#[test]
fn dep_bloat_ignores_version_bumps_and_profile_release() {
    let diff = "\
diff --git a/Cargo.toml b/Cargo.toml
--- a/Cargo.toml
+++ b/Cargo.toml
@@ -5,1 +5,4 @@
 [dependencies]
-serde = \"1.0.200\"
+serde = \"1.0.210\"
+left-pad = \"0.1.0\"
+[profile.release]
+opt-level = \"s\"
";
    let report = scan_diff(diff);
    let deps: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "dep-bloat")
        .collect();
    assert_eq!(
        deps.len(),
        1,
        "only left-pad should trigger dep-bloat, got: {deps:?}"
    );
    assert!(deps[0].message.contains("left-pad"));
}

#[test]
fn guard_removal_detects_rust_question_mark_and_maps_to_new_line() {
    let diff = "\
diff --git a/src/handler.rs b/src/handler.rs
--- a/src/handler.rs
+++ b/src/handler.rs
@@ -10,2 +12,2 @@
-let user = load_user(id)?;
-let role = user.role.ok_or(\"missing\")?;
+let user = load_user(id).unwrap_or_default();
+let role = user.role.unwrap_or_default();
";
    let report = scan_diff(diff);
    let guards: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "guard-removal")
        .collect();
    assert_eq!(guards.len(), 1);
    assert_eq!(guards[0].line, 12);
}

#[test]
fn comment_slop_ignores_markdown_headings() {
    let diff = "\
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,0 +1,2 @@
+# Initialize the Database
+## Handle the Authentication
";
    let report = scan_diff(diff);
    assert_eq!(report.findings.len(), 0);
}

#[test]
fn debug_leftover_catches_debugger_and_allows_prose_print() {
    let diff = "\
diff --git a/src/app.ts b/src/app.ts
--- a/src/app.ts
+++ b/src/app.ts
@@ -1,0 +1,1 @@
+debugger;
diff --git a/src/cli.py b/src/cli.py
--- a/src/cli.py
+++ b/src/cli.py
@@ -1,0 +1,2 @@
+print(\"Here is the deployment summary\")
+print(\"here\")
";
    let report = scan_diff(diff);
    let dbg: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "debug-leftover")
        .collect();
    assert_eq!(
        dbg.len(),
        2,
        "expected debugger; and print(\"here\"), got: {dbg:?}"
    );
}

#[test]
fn inline_suppression_requires_mandatory_reason() {
    let diff = "\
diff --git a/src/app.ts b/src/app.ts
--- a/src/app.ts
+++ b/src/app.ts
@@ -1,0 +1,6 @@
+// slopgate-ignore[empty-catch]: intentional best-effort cleanup
+try { close(); } catch (e) {}
+// slopgate-ignore[empty-catch]:
+try { close2(); } catch (e) {}
+// @ts-ignore // slopgate-ignore[lint-bypass]: legacy external d.ts mismatch
+const x = 1;
";
    let report = scan_diff(diff);
    assert_eq!(
        report.findings.len(),
        1,
        "only reason-less suppression should fire: {:?}",
        report.findings
    );
    assert_eq!(report.findings[0].rule_id, "empty-catch");
    assert_eq!(report.findings[0].line, 4);
}

#[test]
fn huge_hunk_line_number_does_not_oom() {
    let diff = "\
diff --git a/src/huge.ts b/src/huge.ts
--- a/src/huge.ts
+++ b/src/huge.ts
@@ -1,0 +500000000,1 @@
+try { run(); } catch (e) {}
";
    let report = scan_diff(diff);
    assert!(rule_ids(&report).contains("empty-catch"));
}

#[test]
fn diff_bloat_only_fires_in_diff_mode() {
    let cfg = Config {
        max_added_lines: 2,
        ..Default::default()
    };
    let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,0 +1,4 @@
+const a = 1;
+const b = 2;
+const c = 3;
+const d = 4;
";
    let changes = parse_unified_diff(diff);
    let diff_rep = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
    assert!(rule_ids(&diff_rep).contains("diff-bloat"));

    let path_rep = analyze_changes(&changes, &cfg, None, false, SourceMode::None);
    assert!(!rule_ids(&path_rep).contains("diff-bloat"));
}

#[test]
fn go_empty_catch_catches_empty_err_if_and_swallowed_call() {
    let diff = "\
diff --git a/pkg/client.go b/pkg/client.go
--- a/pkg/client.go
+++ b/pkg/client.go
@@ -1,0 +1,9 @@
+package client
+
+func Fetch() {
+	err := doRequest()
+	if err != nil {
+	}
+	_ = closeConn()
+}
";
    let report = scan_diff(diff);
    let empties: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "empty-catch")
        .collect();
    assert_eq!(
        empties.len(),
        2,
        "expected both empty if err != nil and _ = closeConn(), got: {empties:?}"
    );
}

#[test]
fn go_empty_catch_allows_guarded_returns_and_non_call_blank_assignments() {
    let diff = "\
diff --git a/pkg/client.go b/pkg/client.go
--- a/pkg/client.go
+++ b/pkg/client.go
@@ -1,0 +1,19 @@
+package client
+
+import (
+	\"errors\"
+	\"io\"
+)
+
+var _ io.Reader = (*MyReader)(nil)
+
+func Fetch(x int) error {
+	_ = x
+	err := doRequest()
+	if err != nil {
+		return err
+	}
+	if errors.Is(err, io.EOF) {
+	}
+	return nil
+}
";
    let report = scan_diff(diff);
    assert!(
        !rule_ids(&report).contains("empty-catch"),
        "guarded Go returns and non-call blank assignments must not fire empty-catch: {:?}",
        report.findings
    );
}

#[test]
fn go_test_weakening_catches_t_skip_and_dropped_assertions() {
    let diff = "\
diff --git a/pkg/client_test.go b/pkg/client_test.go
--- a/pkg/client_test.go
+++ b/pkg/client_test.go
@@ -1,6 +1,5 @@
 package client
 
 func TestFetch(t *testing.T) {
-	require.NoError(t, err)
-	assert.Equal(t, 200, status)
+	t.Skip(\"flaky in CI\")
+	t.SkipNow()
 }
";
    let report = scan_diff(diff);
    let weakened: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "test-weakening")
        .collect();
    assert!(
        weakened.len() >= 2,
        "expected t.Skip and dropped assertion findings, got: {weakened:?}"
    );
}

#[test]
fn go_test_weakening_allows_non_test_skip_method_calls() {
    let diff = "\
diff --git a/pkg/query.go b/pkg/query.go
--- a/pkg/query.go
+++ b/pkg/query.go
@@ -1,0 +1,6 @@
+package query
+
+func Page(q Query) Query {
+	return q.Skip(10)
+}
";
    let report = scan_diff(diff);
    assert!(
        !rule_ids(&report).contains("test-weakening"),
        "non-test q.Skip(10) must not trigger test-weakening: {:?}",
        report.findings
    );
}

#[test]
fn go_placeholder_impl_catches_panic_not_implemented_and_todo() {
    let diff = "\
diff --git a/pkg/service.go b/pkg/service.go
--- a/pkg/service.go
+++ b/pkg/service.go
@@ -1,0 +1,14 @@
+package service
+
+func A() {
+	panic(\"not implemented\")
+}
+func B() {
+	panic(\"TODO: wire handler\")
+}
+func RealPanic(err error) {
+	if err != nil {
+		panic(err)
+	}
+	panic(\"unexpected nil context\")
+}
";
    let report = scan_diff(diff);
    let placeholders: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "placeholder-impl")
        .collect();
    assert_eq!(
        placeholders.len(),
        2,
        "expected only panic not implemented and panic TODO, got: {placeholders:?}"
    );
}

#[test]
fn go_thin_wrapper_catches_free_function_and_skips_methods_and_logic() {
    let diff = "\
diff --git a/pkg/wrap.go b/pkg/wrap.go
--- a/pkg/wrap.go
+++ b/pkg/wrap.go
@@ -1,0 +1,19 @@
+package wrap
+
+func PassThrough(a, b int) int {
+	return compute(a, b)
+}
+
+func WithTransform(a, b int) int {
+	return compute(a+1, b)
+}
+
+func Getter() int {
+	return defaultLimit()
+}
+
+func (s *Store) Get(id string) User {
+	return s.inner.Get(id)
+}
";
    let report = scan_diff(diff);
    let thin: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "thin-wrapper")
        .collect();
    assert_eq!(
        thin.len(),
        1,
        "expected only free pass-through Go function, got: {thin:?}"
    );
    assert_eq!(thin[0].line, 3);
}

#[test]
fn go_tautology_and_guard_removal() {
    let diff = "\
diff --git a/pkg/auth.go b/pkg/auth.go
--- a/pkg/auth.go
+++ b/pkg/auth.go
@@ -1,4 +1,3 @@
 package auth
-if err != nil {
-	return err
-}
+return nil
diff --git a/pkg/auth_test.go b/pkg/auth_test.go
--- a/pkg/auth_test.go
+++ b/pkg/auth_test.go
@@ -1,0 +1,7 @@
+package auth
+
+func TestAuth(t *testing.T) {
+	assert.True(t, true)
+	assert.Equal(t, user, user)
+}
";
    let report = scan_diff(diff);
    let ids = rule_ids(&report);
    assert!(ids.contains("guard-removal"));
    assert!(ids.contains("tautology-assert"));
}

#[test]
fn go_string_literals_and_comments_do_not_trigger_code_rules() {
    let diff = "\
diff --git a/pkg/docs.go b/pkg/docs.go
--- a/pkg/docs.go
+++ b/pkg/docs.go
@@ -1,0 +1,9 @@
+package docs
+
+func Help() string {
+	a := \"panic(\\\"not implemented\\\")\"
+	b := `panic(\"TODO\")`
+	return a + b
+}
";
    let report = scan_diff(diff);
    assert!(
        report.findings.is_empty(),
        "Go string literals must not trigger placeholder-impl: {:?}",
        report.findings
    );
}

#[test]
fn hollow_test_catches_ts_js_empty_and_assertionless_tests() {
    let diff = "\
diff --git a/tests/user.test.ts b/tests/user.test.ts
--- a/tests/user.test.ts
+++ b/tests/user.test.ts
@@ -1,0 +1,11 @@
+test('loads user without asserting', () => {
+  const user = loadUser(1);
+  formatUser(user);
+});
+
+it('empty body', () => {});
diff --git a/tests/user.spec.js b/tests/user.spec.js
--- a/tests/user.spec.js
+++ b/tests/user.spec.js
@@ -1,0 +1,4 @@
+it('runs js without asserting', function () {
+  computeTotal([1, 2, 3]);
+});
";
    let report = scan_diff(diff);
    let hollow: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "hollow-test")
        .collect();
    assert_eq!(
        hollow.len(),
        3,
        "expected 3 hollow TS/JS tests, got: {hollow:?}"
    );
}

#[test]
fn hollow_test_allows_ts_js_expects_helpers_and_throws() {
    let diff = "\
diff --git a/tests/user.test.ts b/tests/user.test.ts
--- a/tests/user.test.ts
+++ b/tests/user.test.ts
@@ -1,0 +1,20 @@
+test('uses expect', () => {
+  expect(loadUser(1).ok).toBe(true);
+});
+
+it('uses check helper', () => {
+  checkUserInvariant(loadUser(1));
+});
+
+it('uses verify helper', () => {
+  verifyResponse(fetchUser());
+});
+
+it('uses assert helper', () => {
+  assertValidToken(makeToken());
+});
+
+test('explicit throw check', () => {
+  if (!isReady()) throw new Error('not ready');
+});
";
    let report = scan_diff(diff);
    assert!(
        !rule_ids(&report).contains("hollow-test"),
        "valid TS/JS tests with expects/helpers/throws must not trigger hollow-test: {:?}",
        report.findings
    );
}

#[test]
fn hollow_test_catches_python_and_allows_assert_raises_and_helpers() {
    let diff = "\
diff --git a/tests/test_billing.py b/tests/test_billing.py
--- a/tests/test_billing.py
+++ b/tests/test_billing.py
@@ -1,0 +1,24 @@
+import pytest
+
+def test_hollow_invoice():
+    invoice = build_invoice(100)
+    str(invoice)
+
+def test_real_assert():
+    assert build_invoice(100).total == 100
+
+def test_pytest_raises():
+    with pytest.raises(ValueError):
+        build_invoice(-1)
+
+def test_helper_verify():
+    verify_invoice(build_invoice(50))
+
+def test_helper_check():
+    check_totals(build_invoice(50))
+
+@pytest.fixture
+def test_fixture_data():
+    return build_invoice(10)
";
    let report = scan_diff(diff);
    let hollow: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "hollow-test")
        .collect();
    assert_eq!(
        hollow.len(),
        1,
        "expected only test_hollow_invoice to trigger hollow-test, got: {hollow:?}"
    );
    assert_eq!(hollow[0].line, 3);
}

#[test]
fn hollow_test_catches_rust_and_allows_should_panic_result_and_helpers() {
    let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,0 +1,33 @@
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn hollow_rust_test() {
+        let _ = compute(42);
+    }
+
+    #[test]
+    #[should_panic(expected = \"overflow\")]
+    fn panics_on_overflow() {
+        compute(u64::MAX);
+    }
+
+    #[test]
+    fn uses_assert_macro() {
+        assert_eq!(compute(2), 4);
+    }
+
+    #[test]
+    fn uses_helper_verify() {
+        verify_output(compute(3));
+    }
+
+    #[test]
+    fn uses_expect_method() {
+        parse_value(\"42\").expect(\"valid number\");
+    }
+
+    #[test]
+    fn returns_result_with_try() -> Result<(), String> {
+        parse_value(\"42\")?;
+        Ok(())
+    }
+}
";
    let report = scan_diff(diff);
    let hollow: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "hollow-test")
        .collect();
    assert_eq!(
        hollow.len(),
        1,
        "expected only hollow_rust_test to fire, got: {hollow:?}"
    );
    assert_eq!(hollow[0].line, 4);
}

#[test]
fn hollow_test_catches_go_and_allows_testing_t_testify_and_testmain() {
    let diff = "\
diff --git a/pkg/math_test.go b/pkg/math_test.go
--- a/pkg/math_test.go
+++ b/pkg/math_test.go
@@ -1,0 +1,27 @@
+package mathpkg
+
+import \"testing\"
+
+func TestMain(m *testing.M) {
+	m.Run()
+}
+
+func TestHollowAdd(t *testing.T) {
+	res := Add(1, 2)
+	_ = res
+}
+
+func TestRealAdd(t *testing.T) {
+	if Add(1, 2) != 3 {
+		t.Fatalf(\"unexpected sum\")
+	}
+}
+
+func TestHelperCheck(t *testing.T) {
+	checkSum(t, Add(2, 3), 5)
+}
+
+func TestTestify(t *testing.T) {
+	require.Equal(t, 5, Add(2, 3))
+}
";
    let report = scan_diff(diff);
    let hollow: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "hollow-test")
        .collect();
    assert_eq!(
        hollow.len(),
        1,
        "expected only TestHollowAdd to fire hollow-test, got: {hollow:?}"
    );
    assert_eq!(hollow[0].line, 9);
}

#[test]
fn hollow_test_configurable_severity_and_inline_suppression() {
    let diff = "\
diff --git a/tests/smoke.test.ts b/tests/smoke.test.ts
--- a/tests/smoke.test.ts
+++ b/tests/smoke.test.ts
@@ -1,0 +1,6 @@
+// slopgate-ignore[hollow-test]: intentional smoke boot test
+test('boots app', () => { bootApp(); });
+
+test('still hollow', () => { bootApp(); });
";
    let mut cfg = Config::default();
    cfg.rules
        .insert("hollow-test".into(), crate::config::Severity::Warn);
    let changes = parse_unified_diff(diff);
    let report = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
    assert_eq!(report.error_count, 0);
    assert_eq!(report.warn_count, 1);
    assert_eq!(report.findings[0].rule_id, "hollow-test");
    assert_eq!(report.findings[0].line, 4);
}

#[test]
fn custom_rules_matches_pattern_and_respects_file_glob_and_suppression() {
    let cfg = Config::from_toml_str(
        r#"
[[custom_rules]]
id = "no-eval"
severity = "error"
pattern = "\\beval\\s*\\("
message = "Dynamic eval() is forbidden."
file_glob = "src/**/*.ts"

[[custom_rules]]
id = "disabled-rule"
severity = "off"
pattern = "FORBIDDEN"
message = "Should never fire"
"#,
        std::path::Path::new("slopgate.toml"),
    )
    .unwrap();

    let diff = "\
diff --git a/src/api.ts b/src/api.ts
--- a/src/api.ts
+++ b/src/api.ts
@@ -1,0 +1,5 @@
+const a = eval(userInput);
+// slopgate-ignore[no-eval]: sandboxed expression engine
+const b = eval(safeExpr);
+const c = \"FORBIDDEN\";
diff --git a/tests/api.test.ts b/tests/api.test.ts
--- a/tests/api.test.ts
+++ b/tests/api.test.ts
@@ -1,0 +1,3 @@
+test('eval allowed in tests by glob', () => {
+  expect(eval('1 + 1')).toBe(2);
+});
";
    let changes = parse_unified_diff(diff);
    let report = analyze_changes(&changes, &cfg, None, true, SourceMode::None);
    assert_eq!(
        report.findings.len(),
        1,
        "expected exactly 1 custom rule finding on src/api.ts:1, got: {:?}",
        report.findings
    );
    assert_eq!(report.findings[0].rule_id, "no-eval");
    assert_eq!(report.findings[0].file, "src/api.ts");
    assert_eq!(report.findings[0].line, 1);
}
