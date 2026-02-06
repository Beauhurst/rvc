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

fn init_repo_and_commit_all(root: &Path, msg: &str) {
    run_git(root, &["init"]);
    run_git(root, &["config", "user.email", "test@example.com"]);
    run_git(root, &["config", "user.name", "Test"]);
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-m", msg]);
}

#[test]
fn e2e_timeseries_summary_and_all_views() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      i=0
      : > "$TS"
      while [ $i -lt 30 ]; do
        printf '{"timestamp":"2026-01-01T00:00:%02dZ","val":%d}\n' "$i" "$i" >> "$TS"
        i=$((i+1))
      done
    metrics:
      TS: out/ts.ndjson
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "run failed:\n{out}");

    // Default summary should contain gap markers.
    let (ok, summary) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "gen:TS:val"]);
    assert!(ok, "metrics failed:\n{summary}");
    assert!(summary.contains("gen:TS"));
    assert!(summary.contains("(timeseries)"));
    assert!(summary.contains("..."), "summary should include gaps:\n{summary}");

    // --all should show full sequence with no gap markers.
    let (ok, full) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "gen:TS:val", "--all"]);
    assert!(ok, "metrics --all failed:\n{full}");
    assert!(!full.contains("..."), "--all should not include gaps:\n{full}");
    assert!(full.contains("+0µs") || full.contains("+0s"));
    assert!(full.contains("+29.000s"), "expected full duration endpoint:\n{full}");
}

#[test]
fn e2e_timeseries_diff_resampling_points_and_no_interpolation() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      i=0
      : > "$TS"
      while [ $i -lt $POINTS ]; do
        v=$((i + OFFSET))
        printf '{"timestamp":"2026-01-01T00:00:%02dZ","val":%d}\n' "$i" "$v" >> "$TS"
        i=$((i+1))
      done
    params:
      POINTS: '30'
      OFFSET: '0'
    metrics:
      TS: out/ts.ndjson
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");
    init_repo_and_commit_all(root, "baseline");

    let yaml2 = yaml.replace("OFFSET: '0'", "OFFSET: '100'");
    write_file(root, "rvc.yaml", &yaml2);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "second run failed:\n{out}");

    let (ok, diff) = run_rvc(
        root,
        &[
            "-d",
            "rvc.yaml",
            "metrics",
            "gen:TS:val",
            "--diff",
            "--points",
            "5",
        ],
    );
    assert!(ok, "diff failed:\n{diff}");

    // 30s range sampled at 5 points includes a +14.500s target.
    assert!(diff.contains("+14.500s"), "expected resampled midpoint:\n{diff}");

    // Nearest-neighbor behavior (no interpolation): midpoint uses existing points (14 and 114),
    // not fractional values like 14.5.
    assert!(diff.contains("       14") || diff.contains("     14.000"), "{diff}");
    assert!(diff.contains("      114") || diff.contains("    114.000"), "{diff}");
    assert!(diff.contains("+100"), "expected integer delta:\n{diff}");
}

#[test]
fn e2e_histogram_formatting_and_diff_missing_bins() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      if [ "$MODE" = "base" ]; then
        printf '[{"bin_start":0,"bin_end":10,"count":10,"rate":0.5},{"bin_start":10,"bin_end":20,"count":8,"rate":0.6}]\n' > "$HIST_BOUNDS"
        printf '[{"bin":"young","bin_start":0,"bin_end":10,"count":10,"rate":0.5},{"bin":"adult","bin_start":10,"bin_end":20,"count":8,"rate":0.6}]\n' > "$HIST_BIN"
      else
        printf '[{"bin_start":10,"bin_end":20,"count":9,"rate":0.58},{"bin_start":20,"bin_end":30,"count":7,"rate":0.62}]\n' > "$HIST_BOUNDS"
        printf '[{"bin":"adult","bin_start":10,"bin_end":20,"count":9,"rate":0.58},{"bin":"senior","bin_start":20,"bin_end":30,"count":7,"rate":0.62}]\n' > "$HIST_BIN"
      fi
    params:
      MODE: 'base'
    metrics:
      HIST_BOUNDS: out/hist_bounds.json
      HIST_BIN: out/hist_bin.json
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");

    // Bounds should render as start..end labels.
    let (ok, b1) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "analyze:HIST_BOUNDS"]);
    assert!(ok, "metrics HIST_BOUNDS failed:\n{b1}");
    assert!(b1.contains("0..10"));
    assert!(b1.contains("10..20"));

    // If explicit `bin` exists, it should be used as display label.
    let (ok, b2) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "analyze:HIST_BIN"]);
    assert!(ok, "metrics HIST_BIN failed:\n{b2}");
    assert!(b2.contains("young"), "explicit bin labels should be preferred:\n{b2}");
    assert!(b2.contains("adult"), "{b2}");

    init_repo_and_commit_all(root, "baseline");

    let yaml2 = yaml.replace("MODE: 'base'", "MODE: 'curr'");
    write_file(root, "rvc.yaml", &yaml2);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "second run failed:\n{out}");

    let (ok, diff) = run_rvc(root, &["-d", "rvc.yaml", "metrics", "analyze:HIST_BOUNDS", "--diff"]);
    assert!(ok, "hist diff failed:\n{diff}");
    assert!(diff.contains("analyze:HIST_BOUNDS"));
    assert!(diff.contains("∅"), "missing bins should show placeholders:\n{diff}");

    let (ok, diff_md) = run_rvc(
        root,
        &["-d", "rvc.yaml", "metrics", "analyze:HIST_BIN", "--diff", "--markdown"],
    );
    assert!(ok, "hist markdown diff failed:\n{diff_md}");
    assert!(diff_md.contains("base.count"), "column-oriented markdown expected:\n{diff_md}");
    assert!(diff_md.contains("curr.count"), "{diff_md}");
}
