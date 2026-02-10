mod common;

use common::{run_rvc, write_file};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Helper: build a simple pipeline and run it so we have a populated cache
// ---------------------------------------------------------------------------
fn setup_pipeline(root: &std::path::Path) {
    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  produce:
    cmd: |
      mkdir -p out
      echo "hello world" > "$OUTPUT"
    outputs:
      OUTPUT: out/data.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}

fn walkdir(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files.extend(walkdir(&path));
            } else {
                files.push(path);
            }
        }
    }
    files
}

// ---------------------------------------------------------------------------
// push/pull error without remote configured
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_no_remote_errors() {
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

    let (ok, out) = run_rvc(root, &["cache", "push"]);
    assert!(!ok, "push should fail without remote:\n{out}");
    assert!(
        out.contains("No remote configured"),
        "Expected 'No remote configured', got:\n{out}"
    );
}

#[test]
fn e2e_pull_no_remote_errors() {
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

    let (ok, out) = run_rvc(root, &["cache", "pull"]);
    assert!(!ok, "pull should fail without remote:\n{out}");
    assert!(
        out.contains("No remote configured"),
        "Expected 'No remote configured', got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// push/pull error with empty lock
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_empty_lock_errors() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://bucket/prefix

steps: {}
"#;
    write_file(root, "rvc.yaml", yaml);
    write_file(root, "rvc.lock", "");

    let (ok, out) = run_rvc(root, &["cache", "push"]);
    assert!(!ok, "push should fail with empty lock:\n{out}");
    assert!(
        out.contains("empty"),
        "Expected 'empty' in output, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// push --dry-run shows what would be pushed
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_dry_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "push dry-run failed:\n{out}");
    assert!(
        out.contains("would push"),
        "Expected 'would push' in output, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// push with invalid step name errors
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_invalid_step_errors() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    let (ok, out) = run_rvc(root, &["cache", "push", "nonexistent"]);
    assert!(!ok, "push should fail for nonexistent step:\n{out}");
    assert!(
        out.contains("No artifacts match selector"),
        "Expected selector mismatch error, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// pull --dry-run shows what would be pulled
// ---------------------------------------------------------------------------
#[test]
fn e2e_pull_dry_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    // Remove the output file (but keep cache)
    std::fs::remove_file(root.join("out/data.txt")).unwrap();

    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "pull"]);
    assert!(ok, "pull dry-run failed:\n{out}");
    assert!(
        out.contains("up to date") || out.contains("Would restore") || out.contains("would pull"),
        "Expected dry-run info, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// cache populated after run (foundation for pull)
// ---------------------------------------------------------------------------
#[test]
fn e2e_cache_populated_after_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    // Verify output exists
    assert!(root.join("out/data.txt").exists());

    // The cache should have the file
    let cache_dir = root.join(".rvc/cache");
    assert!(cache_dir.exists(), "Cache directory should exist");

    let cache_files: Vec<_> = walkdir(cache_dir.as_path());
    assert!(
        !cache_files.is_empty(),
        "Cache should contain files after run"
    );

    // Lock should reference the output
    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(lock_content.contains("out/data.txt"));
}

// ---------------------------------------------------------------------------
// remote from config
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_remote_from_config() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root); // config has remote: s3://test-bucket/prefix

    // Dry-run push should succeed (remote from config)
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "dry-run push with config remote failed:\n{out}");
    assert!(
        out.contains("would push") || out.contains("up to date"),
        "Expected push output, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// directory output push collects manifest + sub-files
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_directory_output() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  produce:
    cmd: |
      mkdir -p out/dir
      echo "file1" > out/dir/a.txt
      echo "file2" > out/dir/b.txt
    outputs:
      OUTPUT: out/dir
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    // Should have a manifest in cache
    let cache_dir = root.join(".rvc/cache");
    let manifests: Vec<_> = walkdir(&cache_dir)
        .into_iter()
        .filter(|p| p.to_string_lossy().contains(".manifest"))
        .collect();
    assert!(
        !manifests.is_empty(),
        "Expected manifest file in cache for directory output"
    );

    // Non-verbose dry-run push should show only top-level manifest artifact
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "dry-run push failed:\n{out}");

    let push_lines: Vec<&str> = out.lines().filter(|l| l.contains("would push")).collect();
    assert_eq!(
        push_lines.len(),
        1,
        "Expected only top-level manifest artifact in non-verbose mode, got {}:\n{}",
        push_lines.len(),
        push_lines.join("\n")
    );
    assert!(
        push_lines[0].contains("manifest:"),
        "Expected manifest file count in output, got: {}",
        push_lines[0]
    );

    // Verbose dry-run should include manifest members too
    let (ok, out) = run_rvc(root, &["-v", "--dry-run", "cache", "push"]);
    assert!(ok, "verbose dry-run push failed:\n{out}");
    let verbose_push_lines: Vec<&str> = out.lines().filter(|l| l.contains("would push")).collect();
    assert!(
        verbose_push_lines.len() >= 3,
        "Expected manifest + member files in verbose mode, got {}:\n{}",
        verbose_push_lines.len(),
        verbose_push_lines.join("\n")
    );
}

// ---------------------------------------------------------------------------
// etag sidecar skips already-pushed files
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_skips_with_etag_sidecar() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    // Find the cache file and manually write an etag sidecar for it
    let cache_dir = root.join(".rvc/cache");
    let lock_content = std::fs::read_to_string(root.join("rvc.lock")).unwrap();

    // Parse the hash from the lock file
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
    let s3_uri = format!("s3://test-bucket/prefix/cache/{}", cache_rel);

    // Write a fake etag sidecar
    let etag_file = cache_dir.join(format!("{}.etag", cache_rel));
    std::fs::write(&etag_file, format!("{}\tfake-etag-12345", s3_uri)).unwrap();

    // Dry-run push should say everything is up to date
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "dry-run push failed:\n{out}");
    assert!(
        out.contains("up to date"),
        "Expected 'up to date' when etag sidecar exists, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// etag sidecar for different remote does not skip
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_etag_wrong_remote_does_not_skip() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    let cache_dir = root.join(".rvc/cache");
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

    // Write etag for a DIFFERENT remote
    let etag_file = cache_dir.join(format!("{}.etag", cache_rel));
    std::fs::write(
        &etag_file,
        "s3://other-bucket/other-prefix/cache/xx/xxx\tfake-etag",
    )
    .unwrap();

    // Dry-run push should still want to push (etag is for different remote)
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "dry-run push failed:\n{out}");
    assert!(
        out.contains("would push"),
        "Expected 'would push' when etag is for different remote, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// --force push ignores etag sidecars
// ---------------------------------------------------------------------------
#[test]
fn e2e_push_force_ignores_etag() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    let cache_dir = root.join(".rvc/cache");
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
    let s3_uri = format!("s3://test-bucket/prefix/cache/{}", cache_rel);

    // Write a fake etag sidecar
    let etag_file = cache_dir.join(format!("{}.etag", cache_rel));
    std::fs::write(&etag_file, format!("{}\tfake-etag-12345", s3_uri)).unwrap();

    // Without --force: up to date
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok);
    assert!(out.contains("up to date"), "Expected up to date:\n{out}");

    // With --force: should want to push again
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push", "--force"]);
    assert!(ok, "force push dry-run failed:\n{out}");
    assert!(
        out.contains("would push"),
        "Expected 'would push' with --force, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// --force pull re-downloads even when cached
// ---------------------------------------------------------------------------
#[test]
fn e2e_pull_force_dry_run() {
    let td = TempDir::new().unwrap();
    let root = td.path();
    setup_pipeline(root);

    // Without --force, everything is in cache, dry-run shows nothing to pull
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "pull"]);
    assert!(ok);
    // Should NOT list anything to pull (already in cache)
    assert!(
        !out.contains("would pull"),
        "Should not want to pull when in cache:\n{out}"
    );

    // With --force, should want to re-download
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "pull", "--force"]);
    assert!(ok, "force pull dry-run failed:\n{out}");
    assert!(
        out.contains("would pull"),
        "Expected 'would pull' with --force, got:\n{out}"
    );
}

// ---------------------------------------------------------------------------
// push step filter
// ---------------------------------------------------------------------------
#[test]
fn e2e_cache_push_selector_granularity() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  split:
    cmd: |
      mkdir -p out
      echo "aaa" > "$A_OUT"
      echo "bbb" > "$B_OUT"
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

    // Full step selector
    let (ok, out_step) = run_rvc(root, &["--dry-run", "cache", "push", "split"]);
    assert!(ok, "dry-run push by step failed:\n{out_step}");

    // Kind selector
    let (ok, out_kind) = run_rvc(root, &["--dry-run", "cache", "push", "split.output"]);
    assert!(ok, "dry-run push by kind failed:\n{out_kind}");

    // Name selector should be narrower
    let (ok, out_name) = run_rvc(root, &["--dry-run", "cache", "push", "split.output.A_OUT"]);
    assert!(ok, "dry-run push by name failed:\n{out_name}");

    let c_step = out_step
        .lines()
        .filter(|l| l.contains("would push"))
        .count();
    let c_kind = out_kind
        .lines()
        .filter(|l| l.contains("would push"))
        .count();
    let c_name = out_name
        .lines()
        .filter(|l| l.contains("would push"))
        .count();

    assert!(
        c_step >= c_kind && c_kind >= c_name,
        "selector narrowing failed"
    );
    assert_eq!(c_name, 1, "name selector should target one artifact");
}

#[test]
fn e2e_cache_push_pull_ignore_persisted_outputs() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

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

    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push"]);
    assert!(ok, "dry-run cache push failed:\n{out}");
    assert!(
        out.contains("Nothing to push") || !out.contains("would push"),
        "persist output should be ignored in push:\n{out}"
    );

    let lock = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    assert!(
        lock.contains("persist: true"),
        "lock should store persist flag for outputs:\n{lock}"
    );

    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "pull"]);
    assert!(ok, "dry-run cache pull failed:\n{out}");
    assert!(
        out.contains("Nothing to pull") || !out.contains("would pull"),
        "persist output should be ignored in pull:\n{out}"
    );

    let (ok, out) = run_rvc(root, &["cache", "pull", "-f"]);
    assert!(ok, "force pull should ignore persisted outputs:\n{out}");
}

#[test]
fn e2e_cache_pull_selector_granularity() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  split:
    cmd: |
      mkdir -p out
      echo "aaa" > "$A_OUT"
      echo "bbb" > "$B_OUT"
    outputs:
      A_OUT: out/a.txt
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let (ok, out_name) = run_rvc(
        root,
        &[
            "--dry-run",
            "cache",
            "pull",
            "--force",
            "split.output.A_OUT",
        ],
    );
    assert!(ok, "dry-run pull by name failed:\n{out_name}");
    let c_name = out_name
        .lines()
        .filter(|l| l.contains("would pull"))
        .count();
    assert_eq!(c_name, 1);
}

#[test]
fn e2e_push_step_filter() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
settings:
  remote: s3://test-bucket/prefix

steps:
  a:
    cmd: |
      mkdir -p out
      echo "aaa" > "$A_OUT"
    outputs:
      A_OUT: out/a.txt

  b:
    cmd: |
      mkdir -p out
      echo "bbb" > "$B_OUT"
    outputs:
      B_OUT: out/b.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    // Push only step a
    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "push", "a"]);
    assert!(ok, "dry-run push failed:\n{out}");

    let push_lines: Vec<&str> = out.lines().filter(|l| l.contains("would push")).collect();
    // Should only push 1 file (step a's output), not 2
    assert_eq!(
        push_lines.len(),
        1,
        "Expected 1 file for step a, got {}:\n{}",
        push_lines.len(),
        push_lines.join("\n")
    );
}
