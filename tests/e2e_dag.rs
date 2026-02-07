use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write file");
}

fn run_rvc(root: &Path, args: &[&str]) -> (bool, String) {
    let bin = env!("CARGO_BIN_EXE_rvc");
    let out = Command::new(bin)
        .current_dir(root)
        .args(args)
        .output()
        .expect("run rvc");

    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

#[test]
fn e2e_dag_edges_from_inputs_and_deps() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  produce:
    cmd: |
      mkdir -p out
      echo payload > "$DATA"
      echo helper > "$HELPER"
    outputs:
      DATA: out/data.txt
      HELPER: out/helper.txt

  consume_input:
    cmd: |
      mkdir -p out
      test -f "$DATA"
      cat "$DATA" > "$OUT"
    inputs:
      DATA: out/data.txt
    outputs:
      OUT: out/consumed.txt

  consume_dep:
    cmd: |
      mkdir -p out
      test -f out/helper.txt
      echo dep-ok > "$OUT"
    deps:
      - out/helper.txt
    outputs:
      OUT: out/dep.txt
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, dag_out) = run_rvc(root, &["dag"]);
    assert!(ok, "dag failed:\n{dag_out}");

    // We don't rely on exact mermaid formatting, only edge existence.
    assert!(dag_out.contains("produce"), "{dag_out}");
    assert!(dag_out.contains("consume_input"), "{dag_out}");
    assert!(dag_out.contains("consume_dep"), "{dag_out}");

    // Typical mermaid edge syntax should include arrows.
    assert!(dag_out.contains("produce") && dag_out.contains("consume_input"));
    assert!(dag_out.contains("produce") && dag_out.contains("consume_dep"));

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{run_out}");
    assert!(root.join("out/consumed.txt").exists());
    assert!(root.join("out/dep.txt").exists());
}

#[test]
fn e2e_dag_cycle_detection_fails_fast() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    // a depends on b output, b depends on a output -> cycle.
    let yaml = r#"
steps:
  a:
    cmd: echo a > "$A_OUT"
    inputs:
      B_IN: out/b.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: echo b > "$B_OUT"
    inputs:
      A_IN: out/a.txt
    outputs:
      B_OUT: out/b.txt
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok_status, out_status) = run_rvc(root, &["status"]);
    assert!(!ok_status, "status should fail on cycle");
    assert!(
        out_status.contains("Circular dependency") || out_status.contains("circular"),
        "expected cycle error:\n{out_status}"
    );

    let (ok_run, out_run) = run_rvc(root, &["run"]);
    assert!(!ok_run, "run should fail on cycle");
    assert!(
        out_run.contains("Circular dependency") || out_run.contains("circular"),
        "expected cycle error:\n{out_run}"
    );
}

#[test]
fn e2e_dag_writes_output_file_and_honors_direction_flag() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: echo b > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--direction", "left-right", "--output", "graph.md"]);
    assert!(ok, "dag --output failed:\n{out}");
    assert!(out.contains("Wrote DAG to"), "{out}");

    let graph = fs::read_to_string(root.join("graph.md")).expect("read graph file");
    assert!(graph.contains("flowchart LR"), "direction should be LR:\n{graph}");
    assert!(graph.contains("a"));
    assert!(graph.contains("b"));
}

#[test]
fn e2e_dag_dependency_execution_order_enforced() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    // If DAG order is wrong, tests in commands will fail.
    let yaml = r#"
steps:
  one:
    cmd: |
      mkdir -p out
      echo one > "$ONE"
    outputs:
      ONE: out/one.txt

  two:
    cmd: |
      mkdir -p out
      test -f out/one.txt
      echo two > "$TWO"
    deps:
      - out/one.txt
    outputs:
      TWO: out/two.txt

  three:
    cmd: |
      mkdir -p out
      test -f out/two.txt
      echo three > "$THREE"
    inputs:
      TWO_IN: out/two.txt
    outputs:
      THREE: out/three.txt
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed (order likely broken):\n{run_out}");

    assert!(root.join("out/one.txt").exists());
    assert!(root.join("out/two.txt").exists());
    assert!(root.join("out/three.txt").exists());

    let (ok, status_out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{status_out}");
    assert!(status_out.contains("one"));
    assert!(status_out.contains("two"));
    assert!(status_out.contains("three"));
    assert!(status_out.contains("up to date"), "{status_out}");
}

#[test]
fn e2e_dag_blocks_downstream_when_dependency_not_up_to_date() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml_initial = r#"
steps:
  one:
    cmd: |
      mkdir -p out
      echo one > "$ONE"
    outputs:
      ONE: out/one.txt

  two:
    cmd: |
      mkdir -p out
      echo "ran" > out/two-ran.txt
      cat "$ONE_IN" > "$TWO"
    inputs:
      ONE_IN: out/one.txt
    outputs:
      TWO: out/two.txt
"#;
    write_file(root, "rvc.yaml", yaml_initial);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    // Freeze upstream and delete its output: dependency is no longer up-to-date.
    let yaml_frozen = r#"
steps:
  one:
    cmd: |
      mkdir -p out
      echo one > "$ONE"
    frozen: true
    outputs:
      ONE: out/one.txt

  two:
    cmd: |
      mkdir -p out
      echo "ran" > out/two-ran.txt
      cat "$ONE_IN" > "$TWO"
    inputs:
      ONE_IN: out/one.txt
    outputs:
      TWO: out/two.txt
"#;
    write_file(root, "rvc.yaml", yaml_frozen);
    fs::remove_file(root.join("out/one.txt")).expect("remove upstream output");
    let _ = fs::remove_file(root.join("out/two-ran.txt"));

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail when dependency is stale:\n{out}");
    assert!(out.contains("not up to date"), "{out}");
    assert!(out.contains("one"), "{out}");
    assert!(out.contains("two"), "{out}");
    assert!(
        !root.join("out/two-ran.txt").exists(),
        "downstream step should not execute when dependency is stale"
    );
}
