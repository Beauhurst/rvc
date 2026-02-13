//! CLI-level smoke tests and flag validation.
//!
//! These tests verify CLI argument handling and basic command integration.
//! Behavioural tests for DAG execution, staleness, parallelism, and error
//! handling live in `e2e_dag_properties.rs`.

mod common;

use common::{run_rvc, write_file};
use tempfile::TempDir;

#[test]
fn e2e_cli_status_run_and_dag() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      echo 1 > "$A_OUT"
      echo '{"x":1}' > "$A_METRIC"
    outputs:
      A_OUT: out/a.txt
    metrics:
      A_METRIC: out/a.json

  b:
    cmd: |
      mkdir -p out
      echo 2 > "$B_OUT"
      echo 'metric,value\ny,2' > "$B_METRIC"
    deps:
      - out/a.txt
    outputs:
      B_OUT: out/b.txt
    metrics:
      B_METRIC: out/b.csv
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, status1) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{status1}");
    assert!(status1.contains("a"));
    assert!(status1.contains("b"));

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{run_out}");

    let (ok, status2) = run_rvc(root, &["status"]);
    assert!(ok, "status2 failed:\n{status2}");
    assert!(status2.contains("up to date"), "{status2}");

    let (ok, dag_out) = run_rvc(root, &["dag"]);
    assert!(ok, "dag failed:\n{dag_out}");
    assert!(dag_out.contains("flowchart"), "{dag_out}");
    assert!(dag_out.contains("a"), "{dag_out}");
    assert!(dag_out.contains("b"), "{dag_out}");

    let (ok, metrics_out) = run_rvc(root, &["metrics"]);
    assert!(ok, "metrics failed:\n{metrics_out}");
    assert!(metrics_out.contains("a:A_METRIC"), "{metrics_out}");
    assert!(metrics_out.contains("b:B_METRIC"), "{metrics_out}");
}

#[test]
fn e2e_cli_metrics_output_mode_validation() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  s:
    cmd: |
      mkdir -p out
      echo '{"m":1}' > "$M"
    metrics:
      M: out/m.json
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["metrics", "--json", "--yaml"]);
    assert!(!ok, "expected failure when combining output modes");
    assert!(
        out.contains("Choose only one of --json, --yaml, or --markdown"),
        "{out}"
    );
}
