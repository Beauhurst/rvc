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
    let cache_rel = format!("{}/{}", prefix, hash);
    let etag_file = root.join(".rvc/cache").join(format!("{}.etag", cache_rel));
    let s3_uri = format!("s3://test-bucket/prefix/cache/{}", cache_rel);
    std::fs::write(etag_file, format!("{}\tetag-123", s3_uri)).unwrap();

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
    let etag_file = root.join(".rvc/cache").join(format!("{}.etag", cache_rel));
    let s3_uri = format!("s3://test-bucket/prefix/cache/{}", cache_rel);
    std::fs::write(etag_file, format!("{}\tetag-123", s3_uri)).unwrap();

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
