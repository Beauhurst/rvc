mod common;

use common::{run_rvc, write_file};
use jsonschema::{Draft, JSONSchema};
use tempfile::TempDir;

fn validate_schema(json_str: &str) {
    let schema_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("schema")
        .join("cache-status.schema.json");
    let schema_text = std::fs::read_to_string(&schema_path).expect("read cache status schema");
    let schema: serde_json::Value = serde_json::from_str(&schema_text).unwrap();
    let compiled = JSONSchema::options()
        .with_draft(Draft::Draft7)
        .compile(&schema)
        .expect("valid schema");
    let instance: serde_json::Value = serde_json::from_str(json_str).unwrap();
    let validation = compiled.validate(&instance);
    if let Err(errors) = validation {
        let msgs: Vec<String> = errors
            .map(|e| format!("{} at {}", e, e.instance_path))
            .collect();
        panic!("Schema validation failed:\n  {}", msgs.join("\n  "));
    }
}

fn setup_pipeline(root: &std::path::Path, with_remote: bool) {
    let settings = if with_remote {
        "settings:\n  remote: s3://bucket/prefix\n"
    } else {
        ""
    };
    let yaml = format!(
        "{}steps:\n  split:\n    cmd: |\n      mkdir -p data/split\n      echo a > data/split/a.txt\n      echo b > data/split/b.txt\n    outputs:\n      SPLIT_DIR: data/split\n\n  report:\n    cmd: echo ok\n    inputs:\n      SPLIT_DIR: data/split\n",
        settings
    );
    write_file(root, "rvc.yaml", &yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}

#[test]
fn e2e_cache_status_json_schema() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root, false);

    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status json failed:\n{out}");
    validate_schema(&out);

    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let artifacts = parsed["artifacts"].as_array().unwrap();
    assert!(!artifacts.is_empty());
    assert!(artifacts[0]["cache"].is_string());
    assert!(artifacts[0].get("remote").is_none());
    assert!(artifacts[0]["roles"].is_array());
}

#[test]
fn e2e_cache_status_yaml() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root, false);

    let (ok, out) = run_rvc(root, &["cache", "status", "--yaml"]);
    assert!(ok, "cache status yaml failed:\n{out}");
    let parsed: serde_yaml::Value = serde_yaml::from_str(&out).unwrap();
    assert!(parsed["artifacts"].is_sequence());
}

#[test]
fn e2e_cache_status_pushed_false_then_true() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root, true);

    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status json failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let first = &parsed["artifacts"][0];
    assert!(first.get("remote").is_none());

    // Create etag sidecars for all required cache objects (including manifest members)
    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    for line in lock_content.lines().filter(|l| l.contains("hash:")) {
        let hash = line.split("hash:").nth(1).unwrap().trim();
        let prefix = &hash[..2];
        let file_rel = format!("{}/{}", prefix, hash);
        let manifest_rel = format!("{}/{}.manifest", prefix, hash);
        let cache_root = root.join(".rvc/cache");

        if cache_root.join(&manifest_rel).exists() {
            let manifest_uri = format!("s3://bucket/prefix/cache/{}", manifest_rel);
            std::fs::write(
                cache_root.join(format!("{}.etag", manifest_rel)),
                format!("{}\tetag", manifest_uri),
            )
            .unwrap();

            let content = std::fs::read_to_string(cache_root.join(&manifest_rel)).unwrap();
            for sub_hash in content.lines().filter_map(|l| l.split('\t').nth(1)) {
                let rel = format!("{}/{}", &sub_hash[..2], sub_hash);
                let uri = format!("s3://bucket/prefix/cache/{}", rel);
                std::fs::write(
                    cache_root.join(format!("{}.etag", rel)),
                    format!("{}\tetag", uri),
                )
                .unwrap();
            }
        } else if cache_root.join(&file_rel).exists() {
            let s3_uri = format!("s3://bucket/prefix/cache/{}", file_rel);
            std::fs::write(
                cache_root.join(format!("{}.etag", file_rel)),
                format!("{}\tetag", s3_uri),
            )
            .unwrap();
        }
    }

    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status json failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let artifacts = parsed["artifacts"].as_array().unwrap();
    assert!(artifacts.iter().all(|a| a["remote"].is_string()));
}

#[test]
fn e2e_cache_status_selector_filter() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  split:
    cmd: |
      mkdir -p out
      echo a > "$A_OUT"
      echo b > "$B_OUT"
    outputs:
      A_OUT: out/a.txt
      B_OUT: out/b.txt

  report:
    cmd: echo ok
    inputs:
      A_IN: out/a.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let (ok, out) = run_rvc(root, &["cache", "status", "--json", "split.output.A_OUT"]);
    assert!(ok, "cache status selector failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let artifacts = parsed["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["path"], "out/a.txt");
}

#[test]
fn e2e_cache_status_persisted_marked_ignored() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  keep:
    cmd: |
      mkdir -p out
      echo keep > "$KEPT"
    outputs:
      KEPT:
        path: out/kept.txt
        persist: true
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let art = &parsed["artifacts"][0];
    assert_eq!(art["path"], "out/kept.txt");
    assert_eq!(art["ignored"], true);
    assert!(art.get("cache").is_none());
}

#[test]
fn e2e_cache_status_manifest_expansion_in_json() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  split:
    cmd: |
      mkdir -p "$OUT_DIR"
      echo "a" > "$OUT_DIR/a.txt"
      echo "b" > "$OUT_DIR/b.txt"
      echo "c" > "$OUT_DIR/c.txt"
    outputs:
      OUT_DIR: out/split
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    // Plain text should show only the manifest entry
    let (ok, out) = run_rvc(root, &["cache", "status"]);
    assert!(ok, "cache status failed:\n{out}");
    assert_eq!(out.lines().count(), 1, "plain text should show 1 line");
    assert!(out.contains("(manifest, 3 files)"));

    // JSON should expand to manifest + 3 member entries = 4 total
    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status json failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let artifacts = parsed["artifacts"].as_array().unwrap();
    assert_eq!(
        artifacts.len(),
        4,
        "JSON should have 4 entries (1 manifest + 3 members)"
    );

    // Check manifest entry
    let manifest = &artifacts[0];
    assert_eq!(manifest["path"], "out/split");
    assert_eq!(manifest["manifest"], true);
    assert_eq!(manifest["manifest_files"], 3);

    // Check member entries have correct structure
    let members: Vec<_> = artifacts.iter().skip(1).collect();
    assert_eq!(members.len(), 3);
    for member in members {
        assert!(member["path"].as_str().unwrap().starts_with("out/split/"));
        assert!(member["cache"].as_str().is_some());
        assert_eq!(member.get("manifest").and_then(|v| v.as_bool()), None);
        // Members inherit roles from parent manifest
        let roles = member["roles"].as_array().unwrap();
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0], "split.output.OUT_DIR");
    }
}

#[test]
fn e2e_cache_status_in_cache_false_when_missing() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root, false);

    // Delete one cached object file (or manifest) referenced by lock
    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    let hash = lock_content
        .lines()
        .find(|l| l.contains("hash:"))
        .unwrap()
        .split("hash:")
        .nth(1)
        .unwrap()
        .trim();

    let cache_root = root.join(".rvc/cache");
    let file_path = cache_root.join(format!("{}/{}", &hash[..2], hash));
    let manifest_path = cache_root.join(format!("{}/{}.manifest", &hash[..2], hash));

    if file_path.exists() {
        std::fs::remove_file(file_path).unwrap();
    } else if manifest_path.exists() {
        std::fs::remove_file(manifest_path).unwrap();
    }

    let (ok, out) = run_rvc(root, &["cache", "status", "--json"]);
    assert!(ok, "cache status json failed:\n{out}");
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    let artifacts = parsed["artifacts"].as_array().unwrap();
    assert!(artifacts.iter().any(|a| a.get("cache").is_none()));
}
