mod common;

use common::{run_rvc, write_file};
use jsonschema::{Draft, JSONSchema};
use tempfile::TempDir;

fn validate_schema(json_str: &str) {
    let schema_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("schema")
        .join("status.schema.json");
    let schema_text = std::fs::read_to_string(&schema_path).expect("read status schema");
    let schema: serde_json::Value = serde_json::from_str(&schema_text).unwrap();
    let compiled = JSONSchema::options()
        .with_draft(Draft::Draft7)
        .compile(&schema)
        .expect("valid schema");
    let instance: serde_json::Value = serde_json::from_str(json_str).unwrap();
    let result = compiled.validate(&instance);
    if let Err(errors) = result {
        let msgs: Vec<String> = errors
            .map(|e| format!("{} at {}", e, e.instance_path))
            .collect();
        panic!("Schema validation failed:\n  {}", msgs.join("\n  "));
    }
}

// ---------------------------------------------------------------------------
// --json output for new steps
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_new_steps() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
  b:
    cmd: echo ok2
    deps:
      - out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let steps = parsed["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["status"], "new_step");
    assert!(steps[0].get("needs_run").is_none());
    assert!(steps[0].get("pushed").is_none()); // no remote configured
}

// ---------------------------------------------------------------------------
// --json output after run
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_up_to_date() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let steps = parsed["steps"].as_array().unwrap();
    assert_eq!(steps[0]["status"], "up_to_date");
    assert!(steps[0].get("needs_run").is_none());
}

// ---------------------------------------------------------------------------
// --yaml output
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_yaml_output() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["status", "--yaml"]);
    assert!(ok, "status --yaml failed:\n{out}");
    // Should be valid YAML that round-trips
    let parsed: serde_yaml::Value = serde_yaml::from_str(&out).unwrap();
    assert!(parsed["steps"].is_sequence());
}

// ---------------------------------------------------------------------------
// --json shows detail for changed items
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_shows_detail() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
    params:
      MODE: fast
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    // Change a param
    let yaml2 = yaml.replace("fast", "slow");
    write_file(root, "rvc.yaml", &yaml2);

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let step = &parsed["steps"][0];
    assert_eq!(step["status"], "params_changed");
    assert!(step.get("needs_run").is_none());
    let detail = step["detail"].as_array().unwrap();
    assert!(detail.contains(&serde_json::Value::String("MODE".to_string())));
}

// ---------------------------------------------------------------------------
// --json shows pushed state when remote is configured
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_pushed_state() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let step = &parsed["steps"][0];
    // Not pushed yet (no etag sidecar)
    assert_eq!(step["pushed"], false);
}

// ---------------------------------------------------------------------------
// status json shows pushed=true when etag sidecar exists
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_pushed_true_with_etag() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    let hash = lock_content
        .lines()
        .find(|l| l.contains("hash:"))
        .unwrap()
        .split("hash:")
        .nth(1)
        .unwrap()
        .trim();
    let prefix = &hash[..2];
    let cache_rel = format!("{prefix}/{hash}");
    let etag_file = root.join(".rvc/cache").join(format!("{cache_rel}.etag"));
    let s3_uri = format!("s3://test-bucket/prefix/cache/{cache_rel}");
    std::fs::write(etag_file, format!("{s3_uri}\tetag-123")).unwrap();

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let step = &parsed["steps"][0];
    assert_eq!(step["pushed"], true);
}

// ---------------------------------------------------------------------------
// plain status shows push indicator when remote configured
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_plain_symbol_yellow_when_up_to_date_not_pushed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(out.contains("◒"), "Expected yellow ◒, got:\n{out}");
}

// ---------------------------------------------------------------------------
// plain status uses yellow symbol when no remote (not pushed)
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_plain_symbol_yellow_without_remote() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(out.contains("◒"), "Expected yellow ◒, got:\n{out}");
}

#[test]
fn e2e_status_plain_symbol_green_when_up_to_date_and_pushed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, _) = run_rvc(root, &["run"]);
    assert!(ok);

    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    let hash = lock_content
        .lines()
        .find(|l| l.contains("hash:"))
        .unwrap()
        .split("hash:")
        .nth(1)
        .unwrap()
        .trim();
    let cache_rel = format!("{}/{}", &hash[..2], hash);
    let etag_file = root.join(".rvc/cache").join(format!("{cache_rel}.etag"));
    let s3_uri = format!("s3://test-bucket/prefix/cache/{cache_rel}");
    std::fs::write(etag_file, format!("{s3_uri}\tetag-123")).unwrap();

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(out.contains("⏺"), "Expected green ⏺, got:\n{out}");
}

#[test]
fn e2e_status_plain_symbol_red_when_not_up_to_date() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["status"]);
    assert!(ok, "status failed:\n{out}");
    assert!(out.contains("○"), "Expected red ○, got:\n{out}");
}

// ---------------------------------------------------------------------------
// status rejects --json + --yaml together
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_rejects_json_and_yaml() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    write_file(root, "rvc.yaml", "steps: {}\n");

    let (ok, out) = run_rvc(root, &["status", "--json", "--yaml"]);
    assert!(!ok, "status should fail when both flags are set");
    assert!(
        out.contains("Choose only one of --json or --yaml"),
        "Unexpected error message:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// step filter works with --json
// ---------------------------------------------------------------------------
#[test]
fn e2e_status_json_step_filter() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo a
  b:
    cmd: echo b
"#;
    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["status", "--json", "a"]);
    assert!(ok, "status --json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let steps = parsed["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["name"], "a");
}

// ---------------------------------------------------------------------------
// --json status labels and detail for each staleness variant
// ---------------------------------------------------------------------------

/// Helper: get the status JSON for a single-step pipeline after running and
/// applying a mutation.
fn status_after_mutation(
    yaml: &str,
    setup: Option<&dyn Fn(&std::path::Path)>,
    mutate: impl FnOnce(&std::path::Path, &str) -> String,
) -> serde_json::Value {
    let td = TempDir::new().unwrap();
    let root = td.path();
    write_file(root, "rvc.yaml", yaml);
    if let Some(s) = setup {
        s(root);
    }
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");
    let yaml2 = mutate(root, yaml);
    write_file(root, "rvc.yaml", &yaml2);
    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status failed:\n{out}");
    serde_json::from_str(&out).unwrap()
}

fn step_status(v: &serde_json::Value, name: &str) -> (String, Vec<String>) {
    let steps = v["steps"].as_array().unwrap();
    let step = steps.iter().find(|s| s["name"] == name).unwrap();
    let status = step["status"].as_str().unwrap().to_string();
    let detail = step
        .get("detail")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    (status, detail)
}

#[test]
fn e2e_status_json_cmd_changed() {
    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    let v = status_after_mutation(yaml, None, |_, y| y.replace("echo ok", "echo changed"));
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "cmd_changed");
    assert!(detail.is_empty(), "cmd_changed should have no detail");
}

#[test]
fn e2e_status_json_outputs_missing() {
    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    let v = status_after_mutation(yaml, None, |root, y| {
        std::fs::remove_file(root.join("out.txt")).unwrap();
        y.to_string()
    });
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "outputs_missing");
    assert!(detail.contains(&"OUT".to_string()), "detail: {detail:?}");
}

#[test]
fn e2e_status_json_outputs_changed() {
    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
"#;
    let v = status_after_mutation(yaml, None, |root, y| {
        std::fs::write(root.join("out.txt"), "tampered\n").unwrap();
        y.to_string()
    });
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "outputs_changed");
    assert!(detail.contains(&"OUT".to_string()), "detail: {detail:?}");
}

#[test]
fn e2e_status_json_inputs_changed() {
    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      cat "$SRC" > "$OUT"
    inputs:
      SRC: data.txt
    outputs:
      OUT: out/result.txt
"#;
    let setup = |root: &std::path::Path| {
        write_file(root, "data.txt", "original\n");
    };
    let v = status_after_mutation(yaml, Some(&setup), |root, y| {
        std::fs::write(root.join("data.txt"), "changed content\n").unwrap();
        y.to_string()
    });
    let (status, _detail) = step_status(&v, "a");
    assert_eq!(status, "inputs_changed");
}

#[test]
fn e2e_status_json_inputs_missing() {
    let yaml = r#"
steps:
  a:
    cmd: |
      mkdir -p out
      cat "$SRC" > "$OUT"
    inputs:
      SRC: data.txt
    outputs:
      OUT: out/result.txt
"#;
    let setup = |root: &std::path::Path| {
        write_file(root, "data.txt", "original\n");
    };
    let v = status_after_mutation(yaml, Some(&setup), |root, y| {
        std::fs::remove_file(root.join("data.txt")).unwrap();
        y.to_string()
    });
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "inputs_missing");
    assert!(detail.contains(&"SRC".to_string()), "detail: {detail:?}");
}

#[test]
fn e2e_status_json_frozen() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
    frozen: true
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status failed:\n{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "frozen");
    assert!(detail.is_empty());
}

#[test]
fn e2e_status_json_always_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    outputs:
      OUT: out.txt
    always_changed: true
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status failed:\n{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "always_run");
    assert!(detail.is_empty());
}

#[test]
fn e2e_status_json_metrics_missing() {
    let yaml = r#"
steps:
  a:
    cmd: |
      echo '{"acc": 0.9}' > "$M"
      echo ok > "$OUT"
    outputs:
      OUT: out.txt
    metrics:
      M: metrics.json
"#;
    let v = status_after_mutation(yaml, None, |root, y| {
        std::fs::remove_file(root.join("metrics.json")).unwrap();
        y.to_string()
    });
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "metrics_missing");
    assert!(detail.contains(&"M".to_string()), "detail: {detail:?}");
}

#[test]
fn e2e_status_json_deps_changed() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    deps:
      - helper.sh
    outputs:
      OUT: out.txt
"#;
    write_file(root, "helper.sh", "#!/bin/sh\necho helper");
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    std::fs::write(root.join("helper.sh"), "#!/bin/sh\necho changed").unwrap();

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status failed:\n{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let (status, _) = step_status(&v, "a");
    assert_eq!(status, "deps_changed");
}

#[test]
fn e2e_status_json_deps_missing() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  a:
    cmd: echo ok > "$OUT"
    deps:
      - helper.sh
    outputs:
      OUT: out.txt
"#;
    write_file(root, "helper.sh", "#!/bin/sh\necho helper");
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    std::fs::remove_file(root.join("helper.sh")).unwrap();

    let (ok, out) = run_rvc(root, &["status", "--json"]);
    assert!(ok, "status failed:\n{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let (status, _) = step_status(&v, "a");
    assert_eq!(status, "deps_missing");
}

#[test]
fn e2e_status_json_metrics_changed() {
    let yaml = r#"
steps:
  a:
    cmd: |
      echo '{"acc": 0.9}' > "$M"
      echo ok > "$OUT"
    outputs:
      OUT: out.txt
    metrics:
      M: metrics.json
"#;
    let v = status_after_mutation(yaml, None, |root, y| {
        std::fs::write(root.join("metrics.json"), r#"{"acc": 0.5}"#).unwrap();
        y.to_string()
    });
    let (status, detail) = step_status(&v, "a");
    assert_eq!(status, "metrics_changed");
    assert!(detail.contains(&"M".to_string()), "detail: {detail:?}");
}
