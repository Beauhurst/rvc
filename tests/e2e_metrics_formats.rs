//! Tests to pin metric output across all format modes (plain, JSON, YAML, markdown)
//! before refactoring format dispatch code.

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
    assert!(out.status.success(), "git {:?} failed", args);
}

/// Create a pipeline that produces flat JSON metrics and run it.
fn setup_flat_pipeline(root: &Path) {
    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      printf '{"accuracy": 0.95, "loss": 0.05}\n' > "$RESULTS"
    metrics:
      RESULTS: out/results.json
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}

/// Create a pipeline that produces timeseries NDJSON metrics and run it.
fn setup_timeseries_pipeline(root: &Path) {
    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      printf '{"timestamp":"2026-01-01T00:00:00Z","loss":0.9,"acc":0.1}\n{"timestamp":"2026-01-01T00:00:01Z","loss":0.5,"acc":0.5}\n{"timestamp":"2026-01-01T00:00:02Z","loss":0.2,"acc":0.8}\n' > "$LOG"
    metrics:
      LOG: out/log.ndjson
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}

// ============================================================================
// Flat metrics — all output modes
// ============================================================================

#[test]
fn flat_metrics_plain_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics"]);
    assert!(ok, "metrics failed:\n{out}");
    assert!(out.contains("eval:RESULTS"));
    assert!(out.contains("accuracy: 0.950000"));
    assert!(out.contains("loss: 0.050000"));
}

#[test]
fn flat_metrics_json_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--json"]);
    assert!(ok, "metrics --json failed:\n{out}");

    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let acc = &parsed["steps"]["eval"]["RESULTS"]["values"]["accuracy"];
    assert_eq!(acc, &serde_json::json!(0.95), "JSON output:\n{out}");
    let kind = parsed["steps"]["eval"]["RESULTS"]["kind"].as_str().unwrap();
    assert_eq!(kind, "flat");
}

#[test]
fn flat_metrics_yaml_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--yaml"]);
    assert!(ok, "metrics --yaml failed:\n{out}");
    assert!(out.contains("accuracy"));
    assert!(out.contains("0.95"));
    // Should be valid YAML
    let _: serde_yaml::Value = serde_yaml::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
}

#[test]
fn flat_metrics_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--markdown"]);
    assert!(ok, "metrics --markdown failed:\n{out}");
    assert!(out.contains("### eval:RESULTS"));
    assert!(out.contains("| metric"));
    assert!(out.contains("| accuracy"));
    assert!(out.contains("| loss"));
}

// ============================================================================
// Timeseries metrics — all output modes
// ============================================================================

#[test]
fn timeseries_metrics_plain_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics"]);
    assert!(ok, "metrics failed:\n{out}");
    assert!(out.contains("train:LOG (timeseries)"));
    assert!(out.contains("points: 3"));
    assert!(out.contains("loss"));
    assert!(out.contains("acc"));
}

#[test]
fn timeseries_metrics_json_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--json"]);
    assert!(ok, "metrics --json failed:\n{out}");

    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let kind = parsed["steps"]["train"]["LOG"]["kind"].as_str().unwrap();
    assert_eq!(kind, "timeseries");
    let count = parsed["steps"]["train"]["LOG"]["count"].as_i64().unwrap();
    assert_eq!(count, 3);
}

#[test]
fn timeseries_metrics_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--markdown"]);
    assert!(ok, "metrics --markdown failed:\n{out}");
    assert!(out.contains("### train:LOG"));
    assert!(out.contains("| points"));
    assert!(out.contains("| 3"));
}

// ============================================================================
// Flat diff — all output modes
// ============================================================================

fn setup_flat_diff(root: &Path) {
    let yaml_v1 = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '{"accuracy": 0.90, "loss": 0.10}\n' > "$RESULTS"
      else
        printf '{"accuracy": 0.95, "loss": 0.05}\n' > "$RESULTS"
      fi
    params:
      VER: '1'
    metrics:
      RESULTS: out/results.json
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    run_git(root, &["init"]);
    run_git(root, &["config", "user.email", "t@t.com"]);
    run_git(root, &["config", "user.name", "T"]);
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-m", "v1"]);

    let yaml_v2 = yaml_v1.replace("VER: '1'", "VER: '2'");
    write_file(root, "rvc.yaml", &yaml_v2);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
}

#[test]
fn flat_diff_plain_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff"]);
    assert!(ok, "diff failed:\n{out}");
    assert!(out.contains("accuracy"));
    assert!(out.contains("0.900000"));
    assert!(out.contains("0.950000"));
    assert!(out.contains("→")); // shows base → current
}

#[test]
fn flat_diff_json_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--json"]);
    assert!(ok, "diff --json failed:\n{out}");

    let parsed: serde_json::Value = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    assert!(parsed["base"].is_string());
    assert!(parsed["current"].is_string());
    let results = &parsed["steps"]["eval"]["RESULTS"];
    assert_eq!(results["kind"].as_str().unwrap(), "flat");
    assert!(results["values"]["accuracy"]["base"].is_string());
    assert!(results["values"]["accuracy"]["current"].is_string());
}

#[test]
fn flat_diff_yaml_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--yaml"]);
    assert!(ok, "diff --yaml failed:\n{out}");
    let _: serde_yaml::Value = serde_yaml::from_str(&out)
        .unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
    assert!(out.contains("accuracy"));
}

#[test]
fn flat_diff_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--markdown"]);
    assert!(ok, "diff --markdown failed:\n{out}");
    assert!(out.contains("### eval:RESULTS"));
    assert!(out.contains("| metric"));
    assert!(out.contains("| base"));
    assert!(out.contains("| current"));
    assert!(out.contains("| accuracy"));
}

// ============================================================================
// Exclusivity check
// ============================================================================

#[test]
fn multiple_format_flags_rejected() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, _) = run_rvc(td.path(), &["metrics", "--json", "--yaml"]);
    assert!(!ok, "should reject --json --yaml");

    let (ok, _) = run_rvc(td.path(), &["metrics", "--json", "--markdown"]);
    assert!(!ok, "should reject --json --markdown");
}
