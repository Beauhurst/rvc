mod common;

use common::{
    commit_all, init_git, run_git, run_rvc, setup_flat_pipeline, setup_hist_pipeline,
    setup_timeseries_pipeline, write_file,
};
use jsonschema::{Draft, JSONSchema};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn setup_hist_multi_ref_diff(root: &Path) {
    let template = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '[{"bin_start":0,"bin_end":10,"count":10,"rate":0.5},{"bin_start":10,"bin_end":20,"count":8,"rate":0.6}]\n' > "$HIST"
      else
        printf '[{"bin_start":0,"bin_end":10,"count":12,"rate":0.55},{"bin_start":10,"bin_end":20,"count":7,"rate":0.58}]\n' > "$HIST"
      fi
    params:
      VER: '{ver}'
    metrics:
      HIST: out/hist.json
"#;

    write_file(root, "rvc.yaml", &template.replace("{ver}", "1"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v1 run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "2"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);
}

fn setup_timeseries_multi_ref_diff(root: &Path) {
    let template = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":0}\n{"timestamp":"2026-01-01T00:00:01Z","n":1}\n{"timestamp":"2026-01-01T00:00:02Z","n":2}\n' > "$LOG"
      elif [ "$VER" = "2" ]; then
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":10}\n{"timestamp":"2026-01-01T00:00:01Z","n":11}\n{"timestamp":"2026-01-01T00:00:02Z","n":12}\n' > "$LOG"
      else
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":20}\n{"timestamp":"2026-01-01T00:00:01Z","n":21}\n{"timestamp":"2026-01-01T00:00:02Z","n":22}\n' > "$LOG"
      fi
    params:
      VER: '{ver}'
    metrics:
      LOG: out/log.ndjson
"#;

    write_file(root, "rvc.yaml", &template.replace("{ver}", "1"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v1 run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "2"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "3"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v3 run failed:\n{out}");
    commit_all(root, "v3");
    run_git(root, &["tag", "v3"]);
}

fn load_schema(path: &str) -> serde_json::Value {
    let text = fs::read_to_string(path).unwrap_or_else(|_| panic!("read {path}"));
    serde_json::from_str(&text).expect("parse schema json")
}

fn assert_valid_schema(instance: &serde_json::Value, schema_path: &str) {
    let schema = load_schema(schema_path);
    let compiled = JSONSchema::options()
        .with_draft(Draft::Draft7)
        .compile(&schema)
        .expect("compile schema");

    let details = match compiled.validate(instance) {
        Ok(()) => return,
        Err(errors) => errors
            .map(|e| format!("{} at {}", e, e.instance_path))
            .collect::<Vec<_>>()
            .join("\n"),
    };

    panic!(
        "schema validation failed ({schema_path}):\n{details}\ninstance:\n{}",
        serde_json::to_string_pretty(instance).unwrap()
    );
}

fn schema_for_args(args: &[&str]) -> &'static str {
    if args.contains(&"--diff") {
        "schema/metrics-diff-output.schema.json"
    } else {
        "schema/metrics-output.schema.json"
    }
}

fn validate_json_output(root: &Path, args: &[&str]) {
    let (ok, out) = run_rvc(root, args);
    assert!(ok, "command failed:\n{out}");
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid json: {e}\n{out}"));
    assert_valid_schema(&v, schema_for_args(args));
}

fn validate_yaml_output(root: &Path, args: &[&str]) {
    let (ok, out) = run_rvc(root, args);
    assert!(ok, "command failed:\n{out}");
    let y: serde_yaml::Value =
        serde_yaml::from_str(&out).unwrap_or_else(|e| panic!("invalid yaml: {e}\n{out}"));
    let v: serde_json::Value = serde_json::to_value(y).expect("yaml->json");
    assert_valid_schema(&v, schema_for_args(args));
}

#[test]
fn metrics_outputs_validate_against_schema_json_and_yaml() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());
    validate_json_output(td.path(), &["metrics", "--json"]);
    validate_yaml_output(td.path(), &["metrics", "--yaml"]);

    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());
    validate_json_output(td.path(), &["metrics", "--json"]);
    validate_yaml_output(td.path(), &["metrics", "--yaml"]);

    let td = TempDir::new().unwrap();
    setup_hist_pipeline(td.path());
    validate_json_output(td.path(), &["metrics", "--json"]);
    validate_yaml_output(td.path(), &["metrics", "--yaml"]);
}

#[test]
fn metrics_diff_outputs_validate_against_schema_json_and_yaml() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    // 2-way default (deltas on)
    validate_json_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--json",
            "gen:LOG:n",
        ],
    );
    validate_yaml_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--yaml",
            "gen:LOG:n",
        ],
    );

    // 2-way explicit deltas
    validate_json_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );

    // multi-way default (deltas off)
    validate_json_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--json",
            "gen:LOG:n",
        ],
    );
    validate_yaml_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--yaml",
            "gen:LOG:n",
        ],
    );

    // multi-way explicit deltas
    validate_json_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    validate_yaml_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--yaml",
            "--deltas",
            "gen:LOG:n",
        ],
    );

    let td = TempDir::new().unwrap();
    setup_hist_multi_ref_diff(td.path());
    validate_json_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--json",
            "--deltas",
            "analyze:HIST",
        ],
    );
    validate_yaml_output(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--yaml",
            "--deltas",
            "analyze:HIST",
        ],
    );
}
