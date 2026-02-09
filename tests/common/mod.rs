#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::process::Command;

pub fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write file");
}

pub fn run_rvc(root: &Path, args: &[&str]) -> (bool, String) {
    let bin = env!("CARGO_BIN_EXE_rvc");
    let out = Command::new(bin)
        .current_dir(root)
        .env("RVC_NO_OPEN", "1")
        .args(args)
        .output()
        .expect("run rvc");

    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

pub fn run_git(root: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub fn init_git(root: &Path) {
    run_git(root, &["init"]);
    run_git(root, &["config", "user.email", "test@example.com"]);
    run_git(root, &["config", "user.name", "Test"]);
}

pub fn commit_all(root: &Path, msg: &str) {
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-m", msg]);
}

// ============================================================================
// Shared pipeline setup helpers
// ============================================================================

/// Pipeline that produces flat JSON metrics.
pub fn setup_flat_pipeline(root: &Path) {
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

/// Pipeline that produces timeseries NDJSON metrics.
pub fn setup_timeseries_pipeline(root: &Path) {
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

/// Pipeline that produces histogram JSON metrics.
pub fn setup_hist_pipeline(root: &Path) {
    let yaml = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      printf '[{"bin_start":0,"bin_end":10,"count":10,"rate":0.5},{"bin_start":10,"bin_end":20,"count":8,"rate":0.6}]\n' > "$HIST"
    metrics:
      HIST: out/hist.json
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}
