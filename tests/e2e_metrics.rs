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

fn run_git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed:\n{}\n{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn e2e_ndjson_timeseries_and_label_filter() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out models
      printf '{"timestamp":"2026-01-01T00:00:00Z","epoch":1,"loss":0.9,"acc":0.5}\n{"timestamp":"2026-01-01T00:00:01Z","epoch":2,"loss":0.8,"acc":0.6}\n' > "$TRAIN_LOG"
      printf '{"final_acc":0.6}\n' > "$FINAL"
      touch "$MODEL"
    outputs:
      MODEL: models/model.bin
    metrics:
      TRAIN_LOG: out/train_log.ndjson
      FINAL: out/final.json
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{run_out}");

    let (ok, metrics_out) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "train:TRAIN_LOG:acc"]);
    assert!(ok, "rvc metrics failed:\n{metrics_out}");
    assert!(metrics_out.contains("train:TRAIN_LOG"));
    assert!(metrics_out.contains("(timeseries)"));
    assert!(metrics_out.contains("0.500000"));
    assert!(metrics_out.contains("0.600000"));
    assert!(!metrics_out.contains("loss"), "label filter should hide other columns:\n{metrics_out}");
}

#[test]
fn e2e_histogram_supports_bin_and_boundaries() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      printf '[{"bin_start":0,"bin_end":10,"count":4,"rate":0.5},{"bin_start":10,"bin_end":20,"count":6,"rate":0.6}]\n' > "$HIST_JSON"
      printf 'bin,count,rate\n0..10,4,0.5\n10..20,6,0.6\n' > "$HIST_CSV"
    metrics:
      HIST_JSON: out/hist.json
      HIST_CSV: out/hist.csv
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{run_out}");

    let (ok, json_out) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "analyze:HIST_JSON"]);
    assert!(ok, "metrics HIST_JSON failed:\n{json_out}");
    assert!(json_out.contains("0..10"));
    assert!(json_out.contains("10..20"));

    let (ok, csv_out) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "analyze:HIST_CSV"]);
    assert!(ok, "metrics HIST_CSV failed:\n{csv_out}");
    assert!(csv_out.contains("0..10"));
    assert!(csv_out.contains("10..20"));
}

#[test]
fn e2e_timeseries_diff_shows_empty_when_one_side_finishes_early() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      if [ "$POINTS" = "3" ]; then
        printf '{"timestamp":"2026-01-01T00:00:00Z","val":1}\n{"timestamp":"2026-01-01T00:00:01Z","val":2}\n{"timestamp":"2026-01-01T00:00:02Z","val":3}\n' > "$TS"
      else
        printf '{"timestamp":"2026-01-01T00:00:00Z","val":1}\n{"timestamp":"2026-01-01T00:00:01Z","val":2}\n' > "$TS"
      fi
    params:
      POINTS: '3'
    metrics:
      TS: out/ts.ndjson
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{run_out}");

    run_git(root, &["init"]);
    run_git(root, &["config", "user.email", "test@example.com"]);
    run_git(root, &["config", "user.name", "Test"]);
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-m", "baseline"]);

    let yaml2 = yaml.replace("POINTS: '3'", "POINTS: '2'");
    write_file(root, "rvc.yaml", &yaml2);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "second run failed:\n{run_out}");

    let (ok, diff_out) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "gen:TS:val", "--diff"]);
    assert!(ok, "diff failed:\n{diff_out}");
    assert!(diff_out.contains("gen:TS:val"));
    assert!(diff_out.contains("points: 3 → 2"), "{diff_out}");
    assert!(diff_out.contains("∅"), "expected empty placeholder:\n{diff_out}");
}

#[test]
fn e2e_markdown_histogram_diff_is_column_oriented() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      if [ "$OFFSET" = "0" ]; then
        printf '[{"bin_start":0,"bin_end":10,"count":10,"rate":0.50},{"bin_start":10,"bin_end":20,"count":8,"rate":0.60}]\n' > "$HIST"
      else
        printf '[{"bin_start":0,"bin_end":10,"count":12,"rate":0.55},{"bin_start":10,"bin_end":20,"count":7,"rate":0.58}]\n' > "$HIST"
      fi
    params:
      OFFSET: '0'
    metrics:
      HIST: out/hist.json
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{run_out}");

    run_git(root, &["init"]);
    run_git(root, &["config", "user.email", "test@example.com"]);
    run_git(root, &["config", "user.name", "Test"]);
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-m", "baseline"]);

    let yaml2 = yaml.replace("OFFSET: '0'", "OFFSET: '1'");
    write_file(root, "rvc.yaml", &yaml2);

    let (ok, run_out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "second run failed:\n{run_out}");

    let (ok, diff_md) = run_rvc(
        root,
        &["-d", "rvc.yaml", "metrics", "analyze:HIST", "--diff", "--markdown"],
    );
    assert!(ok, "markdown diff failed:\n{diff_md}");
    assert!(diff_md.contains("### analyze:HIST"));
    assert!(diff_md.contains("base.count"), "{diff_md}");
    assert!(diff_md.contains("curr.count"), "{diff_md}");
    assert!(!diff_md.contains("| metric |"), "should not be row-oriented:\n{diff_md}");
}
