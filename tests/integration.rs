use std::fs;
use std::process::Command;

fn slopgate_bin() -> &'static str {
    env!("CARGO_BIN_EXE_slopgate")
}

#[test]
fn end_to_end_git_staged_blocks_slop_and_passes_clean_fix() {
    let dir = std::env::temp_dir().join(format!("slopgate_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();

    // 1. Initialize real git repo with clean baseline commit
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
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

    // 2. Stage real AI-slop edits (empty catch + @ts-ignore + it.skip + tautology)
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

    // Agent format must block (exit 1)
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

    // SARIF output must be valid SARIF 2.1.0 JSON
    let out_sarif = Command::new(slopgate_bin())
        .args(["check", "--staged", "--format", "sarif"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(out_sarif.status.code(), Some(1));
    let sarif: serde_json::Value = serde_json::from_slice(&out_sarif.stdout).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert!(!sarif["runs"][0]["results"].as_array().unwrap().is_empty());

    // 3. Replace with clean real fix -> must PASS (exit 0)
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

    // 4. Verify `rules` and `bench` subcommands succeed
    let out_bench = Command::new(slopgate_bin())
        .args(["bench", "--iterations", "5"])
        .output()
        .unwrap();
    assert_eq!(out_bench.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out_bench.stdout).contains("0 ($0.00 / diff)"));

    let _ = fs::remove_dir_all(&dir);
}
