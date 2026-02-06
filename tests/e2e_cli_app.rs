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
