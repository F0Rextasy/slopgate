use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn slopgate_bin() -> &'static str {
    env!("CARGO_BIN_EXE_slopgate")
}

fn init_git_repo(dir: &Path) {
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git must be installed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "ci@slopgate.dev"]);
    run_git(&["config", "user.name", "Slopgate CI"]);
}

#[test]
fn end_to_end_git_staged_blocks_slop_and_passes_clean_fix() {
    let dir = std::env::temp_dir().join(format!("slopgate_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();

    init_git_repo(&dir);
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success());
    };

    fs::write(
        dir.join("src/auth.ts"),
        "export function login(u: string) {\n  if (!u) return false;\n  return true;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/auth.test.ts"),
        "test('login', () => {\n  expect(login('a')).toBe(true);\n});\n",
    )
    .unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "initial clean"]);

    // Stage real AI-slop edits
    fs::write(
        dir.join("src/auth.ts"),
        "export function login(u: string) {\n  // @ts-ignore\n  try { return Boolean(u); } catch (e) {}\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/auth.test.ts"),
        "it.skip('login', () => {\n  expect(true).toBe(true);\n});\n",
    )
    .unwrap();
    run_git(&["add", "."]);

    // Also modify working tree to a clean version WITHOUT staging -> `--staged` MUST read git index (`git show :<path>`), still blocking!
    fs::write(
        dir.join("src/auth.ts"),
        "export function login(u: string): boolean { return u.length > 0; }\n",
    )
    .unwrap();

    let out_agent = Command::new(slopgate_bin())
        .args(["check", "--staged", "--format", "agent"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out_agent.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out_agent.stdout);
    assert!(stdout.contains("SLOPGATE BLOCKED"));
    assert!(stdout.contains("[empty-catch]"));
    assert!(stdout.contains("[lint-bypass]"));
    assert!(stdout.contains("[test-weakening]"));
    assert!(stdout.contains("[tautology-assert]"));

    // SARIF 2.1.0 must include tool.driver.rules and valid URIs
    let out_sarif = Command::new(slopgate_bin())
        .args(["check", "--staged", "--format", "sarif"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out_sarif.status.code(), Some(1));
    let sarif: serde_json::Value = serde_json::from_slice(&out_sarif.stdout).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(
        sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .unwrap()
            .len(),
        12
    );
    assert!(!sarif["runs"][0]["results"].as_array().unwrap().is_empty());

    // GitHub Actions annotation format
    let out_gh = Command::new(slopgate_bin())
        .args(["check", "--staged", "--format", "github"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out_gh.status.code(), Some(1));
    let gh_stdout = String::from_utf8_lossy(&out_gh.stdout);
    assert!(gh_stdout.contains("::error file=src/auth.ts,line="));

    // Replace with clean real fix -> must PASS (exit 0)
    fs::write(
        dir.join("src/auth.ts"),
        "export function login(u: string): boolean {\n  if (!u) return false;\n  return u.trim().length > 0;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/auth.test.ts"),
        "test('login', () => {\n  expect(login('alice')).toBe(true);\n  expect(login('')).toBe(false);\n});\n",
    )
    .unwrap();
    run_git(&["add", "."]);

    let out_pass = Command::new(slopgate_bin())
        .args(["check", "--staged", "--format", "agent"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out_pass.status.code(),
        Some(0),
        "Clean fix should pass, stdout={}",
        String::from_utf8_lossy(&out_pass.stdout)
    );
    assert!(String::from_utf8_lossy(&out_pass.stdout).contains("SLOPGATE PASSED"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn claude_hook_run_blocks_tracked_and_untracked_and_exits_clean_outside_git() {
    let dir = std::env::temp_dir().join(format!("slopgate_claude_hook_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    init_git_repo(&dir);

    let tracked = dir.join("src/tracked.ts");
    fs::write(&tracked, "export function ok() { return 1; }\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(&dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(&dir)
        .output()
        .unwrap();

    // 1. Edit tracked file with empty-catch
    fs::write(
        &tracked,
        "export function ok() { try { run(); } catch (e) {} }\n",
    )
    .unwrap();
    let payload_tracked = serde_json::json!({
        "cwd": dir.to_string_lossy(),
        "tool_input": { "file_path": tracked.to_string_lossy() }
    })
    .to_string();

    let mut child = Command::new(slopgate_bin())
        .args(["hook", "run", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(payload_tracked.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let decision: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(decision["decision"], "block");
    assert!(decision["reason"].as_str().unwrap().contains("empty-catch"));

    // 2. Brand-new UNTRACKED file written by Claude Write tool -> must ALSO block!
    let untracked = dir.join("src/brand_new.ts");
    fs::write(&untracked, "// @ts-ignore\nexport const x = 1;\n").unwrap();
    let payload_untracked = serde_json::json!({
        "cwd": dir.to_string_lossy(),
        "tool_input": { "file_path": untracked.to_string_lossy() }
    })
    .to_string();

    let mut child2 = Command::new(slopgate_bin())
        .args(["hook", "run", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child2
        .stdin
        .as_mut()
        .unwrap()
        .write_all(payload_untracked.as_bytes())
        .unwrap();
    let out2 = child2.wait_with_output().unwrap();
    assert_eq!(out2.status.code(), Some(0));
    let decision2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(decision2["decision"], "block");
    assert!(decision2["reason"]
        .as_str()
        .unwrap()
        .contains("lint-bypass"));

    // 3. Outside git repo -> exits 0 silently (never breaks non-git scratch files)
    let non_git = std::env::temp_dir().join(format!("slopgate_nongit_{}", std::process::id()));
    let _ = fs::remove_dir_all(&non_git);
    fs::create_dir_all(&non_git).unwrap();
    let scratch = non_git.join("scratch.ts");
    fs::write(&scratch, "try { x(); } catch (e) {}\n").unwrap();
    let payload_nongit = serde_json::json!({
        "cwd": non_git.to_string_lossy(),
        "tool_input": { "file_path": scratch.to_string_lossy() }
    })
    .to_string();

    let mut child3 = Command::new(slopgate_bin())
        .args(["hook", "run", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child3
        .stdin
        .as_mut()
        .unwrap()
        .write_all(payload_nongit.as_bytes())
        .unwrap();
    let out3 = child3.wait_with_output().unwrap();
    assert_eq!(out3.status.code(), Some(0));
    assert!(out3.stdout.is_empty());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&non_git);
}

#[test]
fn diff_file_stdin_and_sarif_no_invalid_diff_uri() {
    let diff = "\
diff --git a/src/a b.ts b/src/a b.ts
--- a/src/a b.ts
+++ b/src/a b.ts
@@ -1,0 +1,2 @@
+try { run(); } catch (e) {}
+// @ts-ignore
";
    let mut child = Command::new(slopgate_bin())
        .args(["check", "--diff-file", "-", "--format", "sarif"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(diff.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let sarif: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    // Space in filename must be percent-encoded as %20
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/a%20b.ts"
    );
}

#[test]
fn cli_rejects_git_flag_injection_missing_path_and_conflicting_flags() {
    // 1. Flag injection via --base
    let out_inj = Command::new(slopgate_bin())
        .args(["check", "--base", "--output=/tmp/pwn"])
        .output()
        .unwrap();
    assert_eq!(out_inj.status.code(), Some(2));

    // 2. Missing explicit path must error (exit 2)
    let out_missing = Command::new(slopgate_bin())
        .args(["check", "this_path_definitely_does_not_exist_12345.rs"])
        .output()
        .unwrap();
    assert_eq!(out_missing.status.code(), Some(2));

    // 3. Conflicting flags rejected by clap (exit 2)
    let out_conflict = Command::new(slopgate_bin())
        .args(["check", "--staged", "--diff"])
        .output()
        .unwrap();
    assert_eq!(out_conflict.status.code(), Some(2));
}

#[test]
fn self_dogfood_scan_of_slopgate_src_passes_with_zero_findings() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(slopgate_bin())
        .args(["check", "src", "--strict", "--format", "json"])
        .current_dir(manifest_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "slopgate check src --strict must pass with 0 errors and 0 warnings, got: {}",
        stdout
    );
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["error_count"], 0);
    assert_eq!(report["warn_count"], 0);
}

#[test]
fn bench_and_rules_subcommands_succeed() {
    let out_rules = Command::new(slopgate_bin())
        .args(["rules"])
        .output()
        .unwrap();
    assert_eq!(out_rules.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out_rules.stdout).contains("empty-catch"));

    let out_bench = Command::new(slopgate_bin())
        .args(["bench", "--iterations", "5"])
        .output()
        .unwrap();
    assert_eq!(out_bench.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out_bench.stdout).contains("0 ($0.00 / diff)"));
}
