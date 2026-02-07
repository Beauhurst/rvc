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
    assert!(out.contains("Choose only one of --json, --yaml, or --markdown"), "{out}");
}

#[test]
fn e2e_cli_run_no_parallel_flag() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  one:
    cmd: |
      mkdir -p out
      echo one > "$ONE_OUT"
    outputs:
      ONE_OUT: out/one.txt

  two:
    cmd: |
      mkdir -p out
      echo two > "$TWO_OUT"
    outputs:
      TWO_OUT: out/two.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["run", "--no-parallel"]);
    assert!(ok, "run --no-parallel failed:\n{out}");

    assert!(root.join("out/one.txt").exists());
    assert!(root.join("out/two.txt").exists());
}

/// Parse a timestamp file written by our test steps (float seconds).
fn read_timestamp(root: &Path, file: &str) -> f64 {
    let content = fs::read_to_string(root.join(file))
        .unwrap_or_else(|e| panic!("read {file}: {e}"));
    content.trim().parse::<f64>()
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

#[test]
fn e2e_parallel_steps_overlap() {
    // Two independent steps (same DAG level) should run concurrently by default.
    // Each records start/end timestamps with a sleep in between. If they ran in
    // parallel their time ranges will overlap.
    let td = TempDir::new().expect("temp dir");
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
    let a_end   = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end   = read_timestamp(root, "out/b_end");

    assert!(
        ranges_overlap(a_start, a_end, b_start, b_end),
        "steps a and b should overlap (parallel), but didn't:\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );
}

#[test]
fn e2e_sequential_step_does_not_overlap() {
    // Three independent steps at the same level: a, b (sequential), c.
    // a and c may run in parallel, but b must NOT overlap with either.
    let td = TempDir::new().expect("temp dir");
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
    let a_end   = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end   = read_timestamp(root, "out/b_end");
    let c_start = read_timestamp(root, "out/c_start");
    let c_end   = read_timestamp(root, "out/c_end");

    // b (sequential) must not overlap with a
    assert!(
        !ranges_overlap(a_start, a_end, b_start, b_end),
        "sequential step b should NOT overlap with a:\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );

    // b (sequential) must not overlap with c
    assert!(
        !ranges_overlap(c_start, c_end, b_start, b_end),
        "sequential step b should NOT overlap with c:\n  \
         b=[{b_start}..{b_end}], c=[{c_start}..{c_end}]"
    );

    // a and c (both non-sequential) should overlap (parallel)
    assert!(
        ranges_overlap(a_start, a_end, c_start, c_end),
        "steps a and c should overlap (parallel), but didn't:\n  \
         a=[{a_start}..{a_end}], c=[{c_start}..{c_end}]"
    );
}

#[test]
fn e2e_no_parallel_flag_prevents_overlap() {
    // With --no-parallel, even non-sequential steps must not overlap.
    let td = TempDir::new().expect("temp dir");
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
    let a_end   = read_timestamp(root, "out/a_end");
    let b_start = read_timestamp(root, "out/b_start");
    let b_end   = read_timestamp(root, "out/b_end");

    assert!(
        !ranges_overlap(a_start, a_end, b_start, b_end),
        "with --no-parallel, a and b should NOT overlap:\n  \
         a=[{a_start}..{a_end}], b=[{b_start}..{b_end}]"
    );
}

#[test]
fn e2e_status_detects_new_metric_needing_lock_hash() {
    let td = TempDir::new().expect("temp dir");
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

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{run_out}");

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

    let (ok, status_out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{status_out}");
    assert!(
        status_out.contains("metrics changed") || status_out.contains("metrics missing"),
        "expected status to detect new metric with no lock hash:\n{status_out}"
    );
}

#[test]
fn e2e_run_fails_if_step_does_not_create_declared_outputs_or_metrics() {
    let td = TempDir::new().expect("temp dir");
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

    let (ok, run_out) = run_rvc(root, &["run"]);
    assert!(!ok, "run should fail when declared artifacts are missing:\n{run_out}");
    assert!(run_out.contains("missing declared artifacts"), "{run_out}");
    assert!(run_out.contains("EXPECTED_OUT"), "{run_out}");
    assert!(run_out.contains("EXPECTED_METRIC"), "{run_out}");
}

#[test]
fn e2e_rerun_removes_stale_outputs_and_backs_up_persisted_outputs() {
    let td = TempDir::new().expect("temp dir");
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

    let (ok, out1) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out1}");
    assert!(root.join("out/report.txt").exists());

    let cache_root = root.join(".rvc/cache");
    let before_cache_files = count_files_recursive(&cache_root);
    assert_eq!(before_cache_files, 0, "persisted outputs should not be cached after normal run");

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

    let (ok, out2) = run_rvc(root, &["run"]);
    assert!(!ok, "second run should fail because REPORT was not recreated:\n{out2}");
    assert!(out2.contains("missing declared artifacts"), "{out2}");
    assert!(out2.contains("REPORT"), "{out2}");

    assert!(
        !root.join("out/report.txt").exists(),
        "stale output should be removed before rerun"
    );

    let after_cache_files = count_files_recursive(&cache_root);
    assert!(
        after_cache_files > 0,
        "previous persisted output should be backed up before rerun"
    );
}

#[test]
fn e2e_pipeline_stops_after_failure_and_skips_downstream_steps() {
    let td = TempDir::new().expect("temp dir");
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
    assert!(!ok, "run should fail because step a misses declared output:\n{out}");
    assert!(out.contains("missing declared artifacts"), "{out}");

    assert!(root.join("out/a-ran.txt").exists(), "step a should run");
    assert!(
        !root.join("out/b-ran.txt").exists(),
        "step b should not run after upstream failure"
    );
    assert!(
        !root.join("out/c-ran.txt").exists(),
        "step c should not run after upstream failure"
    );
}
