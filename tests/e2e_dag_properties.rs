//! Comprehensive DAG property tests.
//!
//! These tests verify the fundamental properties of a directed acyclic graph
//! as applied to this pipeline tool. They are organised by behavioural
//! property rather than by CLI command, because what matters is the invariant
//! being tested, not which subcommand is used to observe it.
//!
//! Sections:
//!  1. Graph structure and topological properties
//!  2. Idempotency
//!  3. Staleness triggers
//!  4. Upstream propagation
//!  5. always_changed and frozen
//!  6. Error handling and partial state
//!  7. Target filtering and scope
//!  8. Dry run
//!  9. Self-dependency
//! 10. Wide graph
//! 11. Metrics change detection
//! 12. Param addition and removal
//! 13. Input / dep missing
//! 14. Deep chain selective recomputation
//! 15. Multiple outputs consumed by different steps
//! 16. Variable substitution
//! 17. Working directory (wdir)
//! 18. Content-addressed skipping
//! 19. Execution scheduling (parallel, sequential, no-parallel)
//! 20. DAG rendering (plain, mermaid, direction flags, status styles,
//!     frozen/always_changed shapes, fallback class styles)
//! 21. Caching behaviour (persist, stale artifact removal)

mod common;

use common::{run_rvc, write_file};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

// ============================================================================
// Helpers
// ============================================================================

/// Parse a timestamp file written by test steps (float seconds).
fn read_timestamp(root: &Path, file: &str) -> f64 {
    let content =
        fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
    content
        .trim()
        .parse::<f64>()
        .unwrap_or_else(|e| panic!("parse {file} ({:?}): {e}", content.trim()))
}

/// Check whether two time ranges [s1,e1] and [s2,e2] overlap.
fn ranges_overlap(s1: f64, e1: f64, s2: f64, e2: f64) -> bool {
    s1 < e2 && s2 < e1
}

fn count_files_recursive(path: &Path) -> usize {
    let mut count = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                count += count_files_recursive(&p);
            } else {
                count += 1;
            }
        }
    }
    count
}

// ============================================================================
// 1. Graph structure and topological properties
// ============================================================================

#[test]
fn dag_single_node_no_edges() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  solo:
    cmd: |
      mkdir -p out
      echo solo > "$O"
    outputs:
      O: out/solo.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("solo"), "{out}");
    assert!(out.contains("(none)"), "single node should have no edges:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert_eq!(
        fs::read_to_string(root.join("out/solo.txt")).unwrap().trim(),
        "solo"
    );
}

#[test]
fn dag_diamond_topology() {
    // Diamond: A → B, A → C, B → D, C → D.
    // D must run after both B and C; each step runs exactly once.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
      echo b >> "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$C"
      echo c >> "$C"
    inputs:
      A_IN: out/a.txt
    outputs:
      C: out/c.txt

  d:
    cmd: |
      mkdir -p out
      cat "$B_IN" "$C_IN" > "$D"
    inputs:
      B_IN: out/b.txt
      C_IN: out/c.txt
    outputs:
      D: out/d.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("a -> b"), "{out}");
    assert!(out.contains("a -> c"), "{out}");
    assert!(out.contains("b -> d"), "{out}");
    assert!(out.contains("c -> d"), "{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let d_content = fs::read_to_string(root.join("out/d.txt")).unwrap();
    assert!(d_content.contains("b"), "d should contain b's contribution");
    assert!(d_content.contains("c"), "d should contain c's contribution");
}

#[test]
fn dag_disconnected_subgraphs_are_independent() {
    // Two independent chains: (a→b) and (x→y).
    // Changing a should not cause x or y to rerun.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$A_OUT"
    inputs:
      A_IN: data/a_src.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$B_IN" > "$B_OUT"
    inputs:
      B_IN: out/a.txt
    outputs:
      B_OUT: out/b.txt

  x:
    cmd: |
      mkdir -p out
      cat "$X_IN" > "$X_OUT"
    inputs:
      X_IN: data/x_src.txt
    outputs:
      X_OUT: out/x.txt

  y:
    cmd: |
      mkdir -p out
      cat "$Y_IN" > "$Y_OUT"
    inputs:
      Y_IN: out/x.txt
    outputs:
      Y_OUT: out/y.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/a_src.txt"), "a_v1\n").unwrap();
    fs::write(root.join("data/x_src.txt"), "x_v1\n").unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(
        !out.contains("new step") && !out.contains("changed"),
        "all steps should be up to date:\n{out}"
    );

    // Change only a's input
    fs::write(root.join("data/a_src.txt"), "a_v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(out.contains("inputs changed") || out.contains("upstream changed"), "{out}");

    let x_before = fs::read_to_string(root.join("out/x.txt")).unwrap();
    let y_before = fs::read_to_string(root.join("out/y.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    assert!(out.contains("2 step(s) completed"), "expected 2 steps to run:\n{out}");

    let x_after = fs::read_to_string(root.join("out/x.txt")).unwrap();
    let y_after = fs::read_to_string(root.join("out/y.txt")).unwrap();
    assert_eq!(x_before, x_after, "x should not have been re-executed");
    assert_eq!(y_before, y_after, "y should not have been re-executed");
}

#[test]
fn dag_fan_out_change_one_branch() {
    // Fan-out: A → B, A → C. Change only B's dep (not A).
    // Only B should rerun; A and C stay up to date.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    deps:
      - scripts/b.sh
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$C"
    inputs:
      A_IN: out/a.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/b.sh"), "v1\n").unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    fs::write(root.join("scripts/b.sh"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    assert!(out.contains("1 step(s) completed"), "only b should rerun:\n{out}");
}

#[test]
fn dag_fan_in_multiple_producers() {
    // Fan-in: A → C, B → C. Both A and B are roots.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > "$B"
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$A_IN" "$B_IN" > "$C"
    inputs:
      A_IN: out/a.txt
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("[0]"), "{out}");
    assert!(out.contains("[1]"), "{out}");
    assert!(out.contains("a -> c"), "{out}");
    assert!(out.contains("b -> c"), "{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    let c_content = fs::read_to_string(root.join("out/c.txt")).unwrap();
    assert!(c_content.contains("a"));
    assert!(c_content.contains("b"));
}

#[test]
fn dag_edges_from_inputs_and_deps() {
    // Both named inputs and unnamed deps create edges.
    let td = TempDir::new().unwrap();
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
    assert!(dag_out.contains("produce") && dag_out.contains("consume_input"));
    assert!(dag_out.contains("produce") && dag_out.contains("consume_dep"));

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{run_out}");
    assert!(root.join("out/consumed.txt").exists());
    assert!(root.join("out/dep.txt").exists());
}

#[test]
fn dag_cycle_detection_fails_fast() {
    let td = TempDir::new().unwrap();
    let root = td.path();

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

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(!ok, "status should fail on cycle");
    assert!(
        out.contains("Circular dependency") || out.contains("circular"),
        "expected cycle error:\n{out}"
    );

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail on cycle");
    assert!(
        out.contains("Circular dependency") || out.contains("circular"),
        "expected cycle error:\n{out}"
    );
}

#[test]
fn dag_dependency_execution_order_enforced() {
    // If DAG order is wrong, `test -f` commands will fail.
    let td = TempDir::new().unwrap();
    let root = td.path();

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
    assert!(status_out.contains("up to date"), "{status_out}");
}

#[test]
fn dag_self_dependency_no_cycle() {
    // A step whose input matches its own output should NOT create a self-edge.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  self:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    inputs:
      I: out/o.txt
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag should build (no cycle):\n{out}");
    assert!(out.contains("(none)"), "no edges expected:\n{out}");
}

#[test]
fn dag_wide_graph_all_at_same_level() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s1:
    cmd: mkdir -p out && echo 1 > "$O"
    outputs:
      O: out/s1.txt
  s2:
    cmd: mkdir -p out && echo 2 > "$O"
    outputs:
      O: out/s2.txt
  s3:
    cmd: mkdir -p out && echo 3 > "$O"
    outputs:
      O: out/s3.txt
  s4:
    cmd: mkdir -p out && echo 4 > "$O"
    outputs:
      O: out/s4.txt
  s5:
    cmd: mkdir -p out && echo 5 > "$O"
    outputs:
      O: out/s5.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("[0]"), "{out}");
    assert!(!out.contains("[1]"), "no second level expected:\n{out}");
    assert!(out.contains("(none)"), "no edges expected:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(out.contains("5 step(s) completed"), "{out}");
}

#[test]
fn dag_multiple_outputs_consumed_by_different_steps() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  producer:
    cmd: |
      mkdir -p out
      echo model > "$MODEL"
      echo report > "$REPORT"
    outputs:
      MODEL: out/model.pkl
      REPORT: out/report.txt

  consumer_model:
    cmd: |
      mkdir -p out
      cat "$M" > "$O"
    inputs:
      M: out/model.pkl
    outputs:
      O: out/evaluated.txt

  consumer_report:
    cmd: |
      mkdir -p out
      cat "$R" > "$O"
    inputs:
      R: out/report.txt
    outputs:
      O: out/published.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("producer -> consumer_model"), "{out}");
    assert!(out.contains("producer -> consumer_report"), "{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(root.join("out/evaluated.txt").exists());
    assert!(root.join("out/published.txt").exists());
}

#[test]
fn dag_variable_substitution_resolves_edges() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
vars:
  DATA_DIR: out/data

steps:
  produce:
    cmd: |
      mkdir -p ${DATA_DIR}
      echo payload > "$O"
    outputs:
      O: ${DATA_DIR}/file.txt

  consume:
    cmd: |
      mkdir -p out
      cat "$I" > "$O"
    inputs:
      I: ${DATA_DIR}/file.txt
    outputs:
      O: out/result.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("produce -> consume"), "var substitution should create edge:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert_eq!(
        fs::read_to_string(root.join("out/result.txt")).unwrap().trim(),
        "payload"
    );
}

// ============================================================================
// 2. Idempotency — second run is a no-op
// ============================================================================

#[test]
fn dag_idempotent_second_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "first run failed:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    assert!(
        out.contains("up to date, nothing to run"),
        "second run should be a no-op:\n{out}"
    );
}

// ============================================================================
// 3. Staleness triggers — each trigger independently causes rerun
// ============================================================================

#[test]
fn dag_staleness_cmd_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo v1 > "$O"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo v2 > "$O"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("command changed"), "expected cmd change:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "rerun failed:\n{out}");
    assert_eq!(fs::read_to_string(root.join("out/o.txt")).unwrap().trim(), "v2");
}

#[test]
fn dag_staleness_input_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      cp "$I" "$O"
    inputs:
      I: data/input.txt
    outputs:
      O: out/output.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/input.txt"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("data/input.txt"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("inputs changed"), "expected input change:\n{out}");

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);
    assert_eq!(
        fs::read_to_string(root.join("out/output.txt")).unwrap().trim(),
        "v2"
    );
}

#[test]
fn dag_staleness_dep_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    deps:
      - scripts/run.sh
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/run.sh"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("scripts/run.sh"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("deps changed"), "expected dep change:\n{out}");
}

#[test]
fn dag_staleness_param_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo "$EPOCHS" > "$O"
    params:
      EPOCHS: "10"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo "$EPOCHS" > "$O"
    params:
      EPOCHS: "20"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("params changed"), "expected param change:\n{out}");

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);
    assert_eq!(fs::read_to_string(root.join("out/o.txt")).unwrap().trim(), "20");
}

#[test]
fn dag_staleness_output_tampered() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo original > "$O"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("out/o.txt"), "tampered\n").unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(
        out.contains("outputs changed"),
        "expected output change after tampering:\n{out}"
    );
}

#[test]
fn dag_staleness_output_deleted() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::remove_file(root.join("out/o.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(
        out.contains("outputs missing"),
        "expected outputs missing:\n{out}"
    );
}

#[test]
fn dag_staleness_input_missing() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    inputs:
      I: data/input.txt
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/input.txt"), "content\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::remove_file(root.join("data/input.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(
        out.contains("inputs missing"),
        "expected inputs missing:\n{out}"
    );
}

#[test]
fn dag_staleness_dep_missing() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    deps:
      - scripts/run.sh
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/run.sh"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::remove_file(root.join("scripts/run.sh")).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(
        out.contains("deps missing"),
        "expected deps missing:\n{out}"
    );
}

#[test]
fn dag_staleness_param_removed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    params:
      A: "1"
      B: "2"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    params:
      A: "1"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("params changed"), "removing a param should trigger change:\n{out}");
}

#[test]
fn dag_staleness_param_added() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    params:
      A: "1"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    params:
      A: "1"
      B: "2"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("params changed"), "adding a param should trigger change:\n{out}");
}

#[test]
fn dag_staleness_metric_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"acc": 0.9}' > "$M"
      echo ok > "$O"
    metrics:
      M: out/metrics.json
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("out/metrics.json"), r#"{"acc": 0.95}"#).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("metrics changed"), "expected metrics changed:\n{out}");
}

#[test]
fn dag_staleness_metric_deleted() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"acc": 0.9}' > "$M"
      echo ok > "$O"
    metrics:
      M: out/metrics.json
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::remove_file(root.join("out/metrics.json")).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("metrics missing"), "expected metrics missing:\n{out}");
}

#[test]
fn dag_staleness_new_metric_added() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      echo '{"acc":0.91}' > out/acc.json
      echo '{"loss":0.12}' > out/loss.json
    metrics:
      ACC: out/acc.json
"#;
    write_file(root, "rvc.yaml", yaml_v1);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      echo '{"acc":0.91}' > out/acc.json
      echo '{"loss":0.12}' > out/loss.json
    metrics:
      ACC: out/acc.json
      LOSS: out/loss.json
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(
        out.contains("metrics changed") || out.contains("metrics missing"),
        "expected status to detect new metric with no lock hash:\n{out}"
    );
}

#[test]
fn dag_staleness_algorithm_change() {
    let td = TempDir::new().unwrap();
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

    // Algorithm change should not cause dependency check failures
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

// ============================================================================
// 4. Upstream propagation
// ============================================================================

#[test]
fn dag_upstream_change_propagates_to_descendants() {
    // A → B → C. Change A's input.
    // Status: A inputs changed, B and C upstream changed.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      cp "$I" "$A"
    inputs:
      I: data/src.txt
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cp "$A_IN" "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cp "$B_IN" "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/src.txt"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("data/src.txt"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("inputs changed"), "{out}");
    assert!(out.contains("upstream changed"), "{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(out.contains("3 step(s) completed"), "all 3 should rerun:\n{out}");
    assert_eq!(fs::read_to_string(root.join("out/c.txt")).unwrap().trim(), "v2");
}

#[test]
fn dag_upstream_change_does_not_affect_unrelated_branch() {
    // Diamond: A → B, A → C, B → D, C → D.
    // Change B's dep so B produces different output. B and D rerun, C does not.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
      cat scripts/b_logic.sh >> "$B"
    inputs:
      A_IN: out/a.txt
    deps:
      - scripts/b_logic.sh
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$C"
      echo c >> "$C"
    inputs:
      A_IN: out/a.txt
    outputs:
      C: out/c.txt

  d:
    cmd: |
      mkdir -p out
      cat "$B_IN" "$C_IN" > "$D"
    inputs:
      B_IN: out/b.txt
      C_IN: out/c.txt
    outputs:
      D: out/d.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/b_logic.sh"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    fs::write(root.join("scripts/b_logic.sh"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(out.contains("2 step(s) completed"), "only b and d should rerun:\n{out}");
}

#[test]
fn dag_deep_chain_selective_recomputation() {
    // A → B → C → D → E. Change C's dep so C produces different output.
    // C, D, E rerun; A and B do not.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$B_IN" > "$C"
      cat scripts/c.sh >> "$C"
    inputs:
      B_IN: out/b.txt
    deps:
      - scripts/c.sh
    outputs:
      C: out/c.txt

  d:
    cmd: |
      mkdir -p out
      cat "$C_IN" > "$D"
    inputs:
      C_IN: out/c.txt
    outputs:
      D: out/d.txt

  e:
    cmd: |
      mkdir -p out
      cat "$D_IN" > "$E"
    inputs:
      D_IN: out/d.txt
    outputs:
      E: out/e.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/c.sh"), "v1\n").unwrap();

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok);
    assert!(out.contains("up to date, nothing to run"), "{out}");

    fs::write(root.join("scripts/c.sh"), "v2\n").unwrap();

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(out.contains("3 step(s) completed"), "c, d, e should rerun:\n{out}");
}

// ============================================================================
// 5. always_changed and frozen
// ============================================================================

#[test]
fn dag_always_changed_reruns_every_time() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    always_changed: true
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("always"), "expected always-run status:\n{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok);
    assert!(out.contains("1 step(s) completed"), "should rerun:\n{out}");
}

#[test]
fn dag_frozen_step_never_runs() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo should-not-run > out/sentinel.txt
      echo ok > "$O"
    frozen: true
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(
        out.contains("up to date, nothing to run"),
        "frozen step should be skipped:\n{out}"
    );
    assert!(
        !root.join("out/sentinel.txt").exists(),
        "frozen step should not have executed"
    );
}

#[test]
fn dag_always_changed_upstream_does_not_block_downstream() {
    // An always_changed step re-runs every time, but after execution its
    // outputs and lock entry are current. Downstream steps must not be
    // blocked by the AlwaysRun status.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo constant > "$A"
    always_changed: true
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run should succeed with always_changed upstream:\n{out}");

    // Both outputs should exist
    assert!(root.join("out/a.txt").exists(), "a.txt missing");
    assert!(root.join("out/b.txt").exists(), "b.txt missing");

    // Second run: a re-runs (always_changed), b may skip if content unchanged
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run should also succeed:\n{out}");
}

// ============================================================================
// 6. Error handling and partial state
// ============================================================================

#[test]
fn dag_failure_in_middle_saves_completed_steps_to_lock() {
    // A → B(fail) → C. After B fails, A's lock entry should be present.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      exit 1
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      echo c > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail:\n{out}");

    let lock_content = fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(lock_content.contains("a:"), "a should be in lock:\n{lock_content}");
    assert!(!lock_content.contains("b:"), "b should NOT be in lock:\n{lock_content}");
    assert!(!lock_content.contains("c:"), "c should NOT be in lock:\n{lock_content}");
    assert!(!root.join("out/c.txt").exists(), "c should not have executed");
}

#[test]
fn dag_failure_at_same_level_stops_pipeline() {
    // Two independent steps at the same level, one fails.
    // The next level should not execute.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  good:
    cmd: |
      mkdir -p out
      echo good > "$G"
    outputs:
      G: out/good.txt

  bad:
    cmd: |
      mkdir -p out
      exit 1
    outputs:
      B: out/bad.txt

  downstream:
    cmd: |
      mkdir -p out
      echo should-not-run > out/sentinel.txt
      echo ok > "$D"
    inputs:
      G_IN: out/good.txt
    outputs:
      D: out/d.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail:\n{out}");

    assert!(
        !root.join("out/sentinel.txt").exists(),
        "downstream should not execute after a failure at the same level"
    );
}

#[test]
fn dag_lock_is_updated_after_successful_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    params:
      MODE: fast
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    assert!(!root.join("rvc.lock").exists());

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);
    assert!(root.join("rvc.lock").exists());

    let lock_content = fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(lock_content.contains("s:"), "step should be in lock");
    assert!(lock_content.contains("echo ok"), "cmd should be recorded");
    assert!(lock_content.contains("MODE"), "params should be recorded");
    assert!(lock_content.contains("fast"), "param value should be recorded");
}

#[test]
fn dag_missing_declared_artifacts_fails_run() {
    // Step runs but doesn't create its declared outputs/metrics.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  broken:
    cmd: |
      mkdir -p out
      echo ok > out/actual.txt
    outputs:
      EXPECTED_OUT: out/expected.txt
    metrics:
      EXPECTED_METRIC: out/metric.json
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail when declared artifacts are missing:\n{out}");
    assert!(out.contains("missing declared artifacts"), "{out}");
    assert!(out.contains("EXPECTED_OUT"), "{out}");
    assert!(out.contains("EXPECTED_METRIC"), "{out}");
}

#[test]
fn dag_pipeline_stops_after_failure_skips_downstream() {
    // A (missing output) → B → C. A's step runs but doesn't create its
    // declared output, so pipeline stops. B and C never execute.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo "ran a" > out/a-ran.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo "ran b" > out/b-ran.txt
      echo ok > "$B_OUT"
    inputs:
      A_IN: out/a.txt
    outputs:
      B_OUT: out/b.txt

  c:
    cmd: |
      mkdir -p out
      echo "ran c" > out/c-ran.txt
      echo ok > "$C_OUT"
    inputs:
      B_IN: out/b.txt
    outputs:
      C_OUT: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail:\n{out}");
    assert!(out.contains("missing declared artifacts"), "{out}");
    assert!(root.join("out/a-ran.txt").exists(), "step a should run");
    assert!(!root.join("out/b-ran.txt").exists(), "step b should not run");
    assert!(!root.join("out/c-ran.txt").exists(), "step c should not run");
}

#[test]
fn dag_frozen_upstream_with_missing_output_blocks_downstream() {
    let td = TempDir::new().unwrap();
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

    // Freeze upstream and delete its output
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
    fs::remove_file(root.join("out/one.txt")).unwrap();
    let _ = fs::remove_file(root.join("out/two-ran.txt"));

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail when dependency is stale:\n{out}");
    assert!(out.contains("not up to date"), "{out}");
    assert!(
        !root.join("out/two-ran.txt").exists(),
        "downstream step should not execute when dependency is stale"
    );
}

// ============================================================================
// 7. Target filtering and scope
// ============================================================================

#[test]
fn dag_target_includes_ancestors_only() {
    // A → B → C → D. Target C: runs A, B, C but not D.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo a > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo b > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      echo c > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt

  d:
    cmd: |
      mkdir -p out
      echo d > "$D"
    inputs:
      C_IN: out/c.txt
    outputs:
      D: out/d.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run", "c"]);
    assert!(ok, "run c failed:\n{out}");

    assert!(root.join("out/a.txt").exists(), "a should run (ancestor)");
    assert!(root.join("out/b.txt").exists(), "b should run (ancestor)");
    assert!(root.join("out/c.txt").exists(), "c should run (target)");
    assert!(!root.join("out/d.txt").exists(), "d should NOT run (descendant)");
}

#[test]
fn dag_target_single_skips_ancestors() {
    // A → B. --single on B should skip A entirely.
    let td = TempDir::new().unwrap();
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

    // Pre-create a's output so b can run
    fs::create_dir_all(root.join("out")).unwrap();
    fs::write(root.join("out/a.txt"), "manual").unwrap();

    let (ok, out) = run_rvc(root, &["run", "b", "--single"]);
    assert!(ok, "run b --single failed:\n{out}");
    assert!(root.join("out/b.txt").exists(), "b should run");

    let content = fs::read_to_string(root.join("out/a.txt")).unwrap();
    assert_eq!(content, "manual", "a should NOT have run");
}

#[test]
fn dag_target_force_reruns_target_and_descendants() {
    // A → B → C. All up to date. Force B.
    // A should not run. B and C should run.
    let td = TempDir::new().unwrap();
    let root = td.path();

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

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    let _ = fs::remove_file(root.join("out/a.log"));
    let _ = fs::remove_file(root.join("out/b.log"));
    let _ = fs::remove_file(root.join("out/c.log"));

    let (ok, out) = run_rvc(root, &["run", "b", "--force"]);
    assert!(ok, "run b --force failed:\n{out}");

    assert!(!root.join("out/a.log").exists(), "a should NOT run");
    assert!(root.join("out/b.log").exists(), "b should run");
    assert!(root.join("out/c.log").exists(), "c should run (forced downstream)");
}

#[test]
fn dag_target_nonexistent_step_errors() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: echo ok
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run", "nonexistent"]);
    assert!(!ok, "should fail for unknown target:\n{out}");
    assert!(out.contains("not found"), "{out}");
}

// ============================================================================
// 8. Dry run does not mutate state
// ============================================================================

#[test]
fn dag_dry_run_does_not_create_outputs_or_lock() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (_ok, out) = run_rvc(root, &["run", "--dry-run"]);
    assert!(out.contains("Dry run"), "should indicate dry run:\n{out}");

    assert!(!root.join("out/o.txt").exists(), "dry run should not create outputs");
    assert!(!root.join("rvc.lock").exists(), "dry run should not create lock");
}

#[test]
fn dag_verbose_shows_command_and_env() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: echo ok > "$O"
    outputs:
      O: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run", "--verbose"]);
    assert!(ok, "run failed:\n{out}");
    assert!(out.contains("Command:"), "verbose should show command:\n{out}");
    assert!(out.contains("Working dir:"), "verbose should show wdir:\n{out}");
    assert!(out.contains("Environment:"), "verbose should show env:\n{out}");
    assert!(out.contains("O="), "verbose should show output env var:\n{out}");
}

// ============================================================================
// 9. Working directory (wdir)
// ============================================================================

#[test]
fn dag_wdir_step_resolves_paths_correctly() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    fs::create_dir_all(root.join("subdir")).unwrap();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo ok > "$O"
    wdir: subdir
    outputs:
      O: out/o.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(
        root.join("subdir/out/o.txt").exists(),
        "output should be relative to wdir"
    );
}

// ============================================================================
// 10. Content-addressed skipping — rerun produces identical output,
//     downstream should not re-execute
// ============================================================================

#[test]
fn dag_rerun_same_output_skips_downstream() {
    // A → B → C. Change A's command but keep its output identical.
    // A reruns (cmd changed), but output hash is unchanged so B and C skip.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo hello > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      date +%s%N > out/b_ran_at.txt
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      date +%s%N > out/c_ran_at.txt
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "first run failed:\n{out}");

    let b_ran_1 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();
    let c_ran_1 = fs::read_to_string(root.join("out/c_ran_at.txt")).unwrap();

    // Different command text, same output content
    let yaml_v2 = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      printf 'hello\n' > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      date +%s%N > out/b_ran_at.txt
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      date +%s%N > out/c_ran_at.txt
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok);
    assert!(out.contains("command changed"), "{out}");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    assert!(
        out.contains("1 step(s) completed"),
        "only a should rerun (output unchanged):\n{out}"
    );

    let b_ran_2 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();
    let c_ran_2 = fs::read_to_string(root.join("out/c_ran_at.txt")).unwrap();
    assert_eq!(b_ran_1, b_ran_2, "b should not have re-executed");
    assert_eq!(c_ran_1, c_ran_2, "c should not have re-executed");
}

#[test]
fn dag_rerun_different_output_triggers_downstream() {
    // A → B → C. A's new command produces different output. All 3 rerun.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo hello > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml_v1);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let yaml_v2 = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo world > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
    assert!(
        out.contains("3 step(s) completed"),
        "all 3 should rerun (output changed):\n{out}"
    );
    assert_eq!(
        fs::read_to_string(root.join("out/c.txt")).unwrap().trim(),
        "world"
    );
}

#[test]
fn dag_force_single_same_output_skips_unforced_downstream() {
    // A → B → C. Force-run A with --single --force. A produces same output.
    // B and C should not run. Full pipeline remains up to date.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo hello > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      date +%s%N > out/b_ran_at.txt
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      date +%s%N > out/c_ran_at.txt
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let b_ran_1 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();
    let c_ran_1 = fs::read_to_string(root.join("out/c_ran_at.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["run", "a", "--single", "--force"]);
    assert!(ok, "force single run failed:\n{out}");
    assert!(out.contains("1 step(s) completed"), "only a should run:\n{out}");

    let b_ran_2 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();
    let c_ran_2 = fs::read_to_string(root.join("out/c_ran_at.txt")).unwrap();
    assert_eq!(b_ran_1, b_ran_2, "b should not have re-executed");
    assert_eq!(c_ran_1, c_ran_2, "c should not have re-executed");

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok);
    assert!(
        out.contains("up to date, nothing to run"),
        "pipeline should be up to date:\n{out}"
    );
}

#[test]
fn dag_force_target_with_descendants_reruns_all() {
    // A → B → C. Force-run A (without --single). --force includes descendants
    // in force_steps, so B and C rerun regardless of output content.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo hello > "$A"
    outputs:
      A: out/a.txt

  b:
    cmd: |
      mkdir -p out
      date +%s%N > out/b_ran_at.txt
      cat "$A_IN" > "$B"
    inputs:
      A_IN: out/a.txt
    outputs:
      B: out/b.txt

  c:
    cmd: |
      mkdir -p out
      date +%s%N > out/c_ran_at.txt
      cat "$B_IN" > "$C"
    inputs:
      B_IN: out/b.txt
    outputs:
      C: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let b_ran_1 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["run", "a", "--force"]);
    assert!(ok, "force run failed:\n{out}");
    assert!(
        out.contains("3 step(s) completed"),
        "a, b, c should all rerun (forced downstream):\n{out}"
    );

    let b_ran_2 = fs::read_to_string(root.join("out/b_ran_at.txt")).unwrap();
    assert_ne!(b_ran_1, b_ran_2, "b should have re-executed (forced downstream)");
}

// ============================================================================
// 11. Execution scheduling (parallel, sequential, no-parallel)
// ============================================================================

#[test]
fn dag_parallel_steps_overlap() {
    // Two independent steps should run concurrently by default.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/a_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/a_end
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/b_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/b_end
      echo b > out/b.txt
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let a_start = read_timestamp(root, "out/a_start");
    let a_end = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end = read_timestamp(root, "out/b_end");

    assert!(
        ranges_overlap(a_start, a_end, b_start, b_end),
        "steps a and b should overlap (parallel):\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );
}

#[test]
fn dag_sequential_step_does_not_overlap() {
    // Three independent steps: a, b (sequential), c.
    // b must NOT overlap with a or c. a and c may overlap.
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/a_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/a_end
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/b_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/b_end
      echo b > out/b.txt
    outputs:
      B_OUT: out/b.txt
    sequential: true

  c:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/c_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/c_end
      echo c > out/c.txt
    outputs:
      C_OUT: out/c.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let a_start = read_timestamp(root, "out/a_start");
    let a_end = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end = read_timestamp(root, "out/b_end");
    let c_start = read_timestamp(root, "out/c_start");
    let c_end = read_timestamp(root, "out/c_end");

    assert!(
        !ranges_overlap(a_start, a_end, b_start, b_end),
        "sequential step b should NOT overlap with a:\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );
    assert!(
        !ranges_overlap(c_start, c_end, b_start, b_end),
        "sequential step b should NOT overlap with c:\n  \
         b=[{b_start}..{b_end}], c=[{c_start}..{c_end}]"
    );
    assert!(
        ranges_overlap(a_start, a_end, c_start, c_end),
        "steps a and c should overlap (parallel):\n  \
         a=[{a_start}..{a_end}], c=[{c_start}..{c_end}]"
    );
}

#[test]
fn dag_no_parallel_flag_prevents_overlap() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/a_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/a_end
      echo a > out/a.txt
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      python3 -c "import time; print(time.time())" > out/b_start
      sleep 0.5
      python3 -c "import time; print(time.time())" > out/b_end
      echo b > out/b.txt
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run", "--no-parallel"]);
    assert!(ok, "run --no-parallel failed:\n{out}");

    let a_start = read_timestamp(root, "out/a_start");
    let a_end = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end = read_timestamp(root, "out/b_end");

    assert!(
        !ranges_overlap(a_start, a_end, b_start, b_end),
        "with --no-parallel, a and b should NOT overlap:\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );
}

// ============================================================================
// 12. DAG rendering (plain, mermaid, direction, status styles)
// ============================================================================

#[test]
fn dag_plain_prints_levels_and_edges() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  prepare:
    cmd: echo p > "$P"
    outputs:
      P: out/p.txt

  train:
    cmd: echo t > "$T"
    inputs:
      P_IN: out/p.txt
    outputs:
      T: out/t.txt

  eval:
    cmd: echo e > "$E"
    inputs:
      T_IN: out/t.txt
    outputs:
      E: out/e.txt

  report:
    cmd: echo r > "$R"
    inputs:
      T_IN: out/t.txt
    outputs:
      R: out/r.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    // Without --show-status: no status markers
    let (ok, out) = run_rvc(root, &["dag", "--plain"]);
    assert!(ok, "dag --plain failed:\n{out}");

    assert!(out.contains("DAG (topological levels)"), "{out}");
    assert!(out.contains("prepare"), "{out}");
    assert!(out.contains("train"), "{out}");
    assert!(out.contains("eval"), "{out}");
    assert!(out.contains("report"), "{out}");
    assert!(!out.contains("○") && !out.contains("⏺"), "no status markers without --show-status:\n{out}");
    assert!(out.contains("Edges"), "{out}");
    assert!(out.contains("prepare -> train"), "{out}");
    assert!(out.contains("train") && out.contains("-> eval"), "{out}");
    assert!(out.contains("train") && out.contains("-> report"), "{out}");

    // With --show-status: status markers appear
    let (ok, out) = run_rvc(root, &["dag", "--plain", "--show-status"]);
    assert!(ok, "dag --plain --show-status failed:\n{out}");
    assert!(out.contains("○"), "expected status markers with --show-status:\n{out}");
}

#[test]
fn dag_mermaid_includes_status_styles() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  prep:
    cmd: |
      mkdir -p out
      echo prep > "$PREP"
    outputs:
      PREP: out/prep.txt

  train:
    cmd: |
      mkdir -p out
      cat "$PREP_IN" > "$MODEL"
    inputs:
      PREP_IN: out/prep.txt
    outputs:
      MODEL: out/model.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    // Make train stale while prep stays up to date
    fs::write(root.join("out/model.txt"), "changed\n").unwrap();

    // Without --show-status: no class styles
    let (ok, out) = run_rvc(root, &["dag"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(
        !out.contains("classDef"),
        "no class styles without --show-status:\n{out}"
    );

    // With --show-status: Dark2-palette status classes
    let (ok, out) = run_rvc(root, &["dag", "--show-status"]);
    assert!(ok, "dag --show-status failed:\n{out}");
    assert!(
        out.contains("rvcUpToDate") && out.contains("#66a61e"),
        "expected green (Dark2) up-to-date style for prep:\n{out}"
    );
    assert!(
        out.contains("rvcOutputsChanged") && out.contains("#e7298a"),
        "expected pink (Dark2) outputs-changed style for train:\n{out}"
    );
}

#[test]
fn dag_honors_direction_flag() {
    let td = TempDir::new().unwrap();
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

    let (ok, out) = run_rvc(root, &["dag", "--direction", "left-right"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(out.contains("flowchart LR"), "direction should be LR:\n{out}");
}

#[test]
fn dag_mermaid_frozen_step_uses_teal_class() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  prep:
    cmd: echo prep
    outputs:
      PREP: out/prep.txt

  fixed:
    cmd: echo fixed
    inputs:
      PREP_IN: out/prep.txt
    outputs:
      FIXED: out/fixed.txt
    frozen: true
"#;
    write_file(root, "rvc.yaml", yaml);

    // With --show-status, frozen step gets the teal Dark2 class
    let (ok, out) = run_rvc(root, &["dag", "--show-status"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(
        out.contains("rvcFrozen") && out.contains("#1b9e77"),
        "expected teal frozen class:\n{out}"
    );
    // All nodes use uniform rounded-rect shape (no hexagons)
    assert!(
        !out.contains("{{"),
        "no hexagon shapes expected:\n{out}"
    );
}

#[test]
fn dag_mermaid_always_changed_step_uses_purple_class() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  fetch:
    cmd: echo fetch
    outputs:
      FETCHED: out/fetched.txt
    always_changed: true

  process:
    cmd: echo process
    inputs:
      F: out/fetched.txt
    outputs:
      P: out/processed.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    // With --show-status, always_changed step gets the purple Dark2 class
    let (ok, out) = run_rvc(root, &["dag", "--show-status"]);
    assert!(ok, "dag failed:\n{out}");
    assert!(
        out.contains("rvcAlwaysRun") && out.contains("#7570b3"),
        "expected purple always-run class:\n{out}"
    );
    // All nodes use uniform rounded-rect shape (no circles)
    assert!(
        !out.contains("(("),
        "no circle shapes expected:\n{out}"
    );
}

// ============================================================================
// 13. Hash algorithm variants
// ============================================================================

#[test]
fn dag_sha256_algorithm_works() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  algorithm: sha256

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run with sha256 failed:\n{out}");
    assert!(root.join("out.txt").exists());

    // Lock should record sha256 algorithm
    let lock = fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(lock.contains("sha256"), "lock should record sha256:\n{lock}");

    // Second run should be up to date
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    assert!(
        out.contains("up to date") || !out.contains("Running"),
        "should be up to date on second run:\n{out}"
    );
}

#[test]
fn dag_blake2b_algorithm_works() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  algorithm: blake2b

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run with blake2b failed:\n{out}");

    let lock = fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(lock.contains("blake2b"), "lock should record blake2b:\n{lock}");
}

// ============================================================================
// 14. Caching behaviour (persist, stale artifact removal)
// ============================================================================

#[test]
fn dag_rerun_removes_stale_outputs_and_backs_up_persisted() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml_v1 = r#"
steps:
  report:
    cmd: |
      mkdir -p out
      echo "old" > "$REPORT"
    outputs:
      REPORT:
        path: out/report.txt
        persist: true
"#;
    write_file(root, "rvc.yaml", yaml_v1);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);
    assert!(root.join("out/report.txt").exists());

    let cache_root = root.join(".rvc/cache");
    assert_eq!(
        count_files_recursive(&cache_root),
        0,
        "persisted outputs should not be cached after normal run"
    );

    // Change command so report doesn't get recreated
    let yaml_v2 = r#"
steps:
  report:
    cmd: |
      mkdir -p out
      echo "did not recreate report" > out/other.txt
    outputs:
      REPORT:
        path: out/report.txt
        persist: true
"#;
    write_file(root, "rvc.yaml", yaml_v2);

    let (ok, out) = run_rvc(root, &["run"]);
    assert!(!ok, "should fail because REPORT was not recreated:\n{out}");
    assert!(out.contains("missing declared artifacts"), "{out}");

    assert!(
        !root.join("out/report.txt").exists(),
        "stale output should be removed before rerun"
    );
    assert!(
        count_files_recursive(&cache_root) > 0,
        "previous persisted output should be backed up before rerun"
    );
}
