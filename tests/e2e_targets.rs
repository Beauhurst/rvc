mod common;

use common::{run_rvc, write_file};
use std::fs;
use tempfile::TempDir;

#[test]
fn e2e_run_target_and_dependencies() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > out/b.txt
    inputs:
      A: out/a.txt
    outputs:
      B_OUT: out/b.txt

  c:
    cmd: |
      mkdir -p out
      echo c > out/c.txt
    inputs:
      B: out/b.txt
    outputs:
      C_OUT: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    // Run specific target 'b'. Should run 'a' and 'b', but not 'c'.
    let (ok, out) = run_rvc(root, &["run", "b"]);
    assert!(ok, "run b failed:\n{out}");

    assert!(root.join("out/a.txt").exists(), "a should run");
    assert!(root.join("out/b.txt").exists(), "b should run");
    assert!(!root.join("out/c.txt").exists(), "c should NOT run");
}

#[test]
fn e2e_run_target_single() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > out/b.txt
    inputs:
      A: out/a.txt
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    // Manually create 'out/a.txt' so 'b' can run successfully,
    // but do NOT run 'a' via rvc. So 'a' is "NewStep" (outdated).
    // If we run 'b' normally, it would run 'a'.
    // If we run 'b' --single, it should skip 'a'.
    fs::create_dir_all(root.join("out")).unwrap();
    fs::write(root.join("out/a.txt"), "manual").unwrap();

    let (ok, out) = run_rvc(root, &["run", "b", "--single"]);
    assert!(ok, "run b --single failed:\n{out}");

    assert!(root.join("out/b.txt").exists(), "b should run");

    // Check that 'a' was not executed by RVC.
    // If 'a' ran, it would overwrite "manual" with "a".
    let content = fs::read_to_string(root.join("out/a.txt")).unwrap();
    assert_eq!(content, "manual", "a should NOT have run");
}

#[test]
fn e2e_run_algorithm_change_does_not_fail_dependency_checks() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml_md5 = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > out/b.txt
    inputs:
      A: out/a.txt
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml_md5);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    let yaml_blake = r#"
settings:
  algorithm: blake2b

steps:
  a:
    cmd: |
      mkdir -p out
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > out/b.txt
    inputs:
      A: out/a.txt
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml_blake);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(
        ok,
        "run after algorithm change should not fail dependency checks:\n{out}"
    );
    assert!(
        !out.contains("Dependency") && !out.contains("not up to date"),
        "unexpected dependency failure:\n{out}"
    );
}

#[test]
fn e2e_run_target_force_downstream() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    // Use append (>>) to logs to verify execution even if outputs are cached/same.
    // We need to ensure 'inputs' are present though.
    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a >> out/a.log
      touch out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      echo b >> out/b.log
      touch out/b.txt
    inputs:
      A: out/a.txt
    outputs:
      B_OUT: out/b.txt

  c:
    cmd: |
      echo c >> out/c.log
      touch out/c.txt
    inputs:
      B: out/b.txt
    outputs:
      C_OUT: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    // First run all to establish state (all UpToDate)
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    // Clear logs to verify subsequent runs
    let _ = fs::remove_file(root.join("out/a.log"));
    let _ = fs::remove_file(root.join("out/b.log"));
    let _ = fs::remove_file(root.join("out/c.log"));

    // Now state is UpToDate.
    // Run 'b' --force.
    // Expect: 'a' NOT run (UpToDate). 'b' run (Forced). 'c' run (Forced downstream).

    let (ok, out) = run_rvc(root, &["run", "b", "--force"]);
    assert!(ok, "run b --force failed:\n{out}");

    assert!(!root.join("out/a.log").exists(), "a should NOT run");
    assert!(root.join("out/b.log").exists(), "b should run");
    assert!(
        root.join("out/c.log").exists(),
        "c should run (forced downstream)"
    );
}
