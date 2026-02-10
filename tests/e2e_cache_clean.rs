mod common;

use common::{commit_all, init_git, run_git, run_rvc, write_file};
use tempfile::TempDir;

fn setup_basic(root: &std::path::Path, value: &str) {
    let yaml = format!(
        r#"
steps:
  build:
    cmd: |
      mkdir -p out
      echo "{}" > "$OUT"
    outputs:
      OUT: out/data.txt
"#,
        value
    );
    write_file(root, "rvc.yaml", &yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");
}

#[test]
fn e2e_cache_clean_dry_run_and_delete_etag() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    init_git(root);
    setup_basic(root, "v1");
    commit_all(root, "v1");

    // Create a stale object + sidecar not referenced by any lock
    let stale_rel = "zz/zzzzdeadbeef";
    let stale = root.join(".rvc/cache").join(stale_rel);
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, b"stale").unwrap();
    std::fs::write(
        root.join(".rvc/cache").join(format!("{}.etag", stale_rel)),
        "s3://x/cache/zz/zzzzdeadbeef\tetag",
    )
    .unwrap();

    let (ok, out) = run_rvc(root, &["--dry-run", "cache", "clean"]);
    assert!(ok, "cache clean dry-run failed:\n{out}");
    assert!(
        out.contains("would delete"),
        "expected dry-run summary:\n{out}"
    );
    assert!(
        out.contains("remaining"),
        "summary should include remaining size:\n{out}"
    );
    assert!(
        !out.contains(stale_rel),
        "non-verbose clean should not list entries:\n{out}"
    );
    assert!(stale.exists(), "dry-run should not delete file");

    let (ok, out) = run_rvc(root, &["--dry-run", "--verbose", "cache", "clean"]);
    assert!(ok, "cache clean dry-run verbose failed:\n{out}");
    assert!(
        out.contains("refs:"),
        "verbose should include refs header:\n{out}"
    );
    assert!(
        out.contains("  - (working tree)"),
        "verbose should include working tree ref:\n{out}"
    );
    assert!(
        out.contains("refs/heads"),
        "verbose should list git refs scanned:\n{out}"
    );
    assert!(
        out.contains("delete:"),
        "verbose should include delete header:\n{out}"
    );
    assert!(
        out.contains(stale_rel),
        "verbose should list cache entries considered for deletion:\n{out}"
    );

    let (ok, out) = run_rvc(root, &["cache", "clean"]);
    assert!(ok, "cache clean failed:\n{out}");
    assert!(!stale.exists(), "stale file should be deleted");
    assert!(
        !root
            .join(".rvc/cache")
            .join(format!("{}.etag", stale_rel))
            .exists(),
        "stale etag should be deleted"
    );
}

#[test]
fn e2e_cache_clean_keeps_current_lock_even_when_ignoring_refs() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    init_git(root);
    setup_basic(root, "v1");
    commit_all(root, "v1");

    let lock = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    let hash = lock
        .lines()
        .find(|l| l.contains("hash:"))
        .unwrap()
        .split("hash:")
        .nth(1)
        .unwrap()
        .trim()
        .to_string();
    let obj = root
        .join(".rvc/cache")
        .join(format!("{}/{}", &hash[..2], hash));
    assert!(obj.exists());

    let (ok, out) = run_rvc(
        root,
        &["cache", "clean", "--ignore-tags", "--ignore-branches"],
    );
    assert!(ok, "cache clean failed:\n{out}");
    assert!(obj.exists(), "current lock object must never be deleted");
}

#[test]
fn e2e_cache_clean_verbose_no_delete_section_when_empty() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    init_git(root);
    setup_basic(root, "v1");
    commit_all(root, "v1");

    // No stale objects, all in lock
    let (ok, out) = run_rvc(root, &["--verbose", "cache", "clean"]);
    assert!(ok, "cache clean verbose failed:\n{out}");
    assert!(out.contains("refs:"), "verbose should include refs:\n{out}");
    assert!(
        !out.contains("delete:"),
        "verbose should not show delete section when nothing to delete:\n{out}"
    );
    assert!(
        out.contains("deleted 0 files"),
        "summary should show 0 deleted:\n{out}"
    );
}

#[test]
fn e2e_cache_clean_ignore_branches_allows_removal_of_branch_only_hashes() {
    let td = TempDir::new().unwrap();
    let root = td.path();

    init_git(root);
    setup_basic(root, "main");
    commit_all(root, "main");

    // Branch with different lock/hash
    run_git(root, &["checkout", "-b", "feature"]);
    setup_basic(root, "feature");
    commit_all(root, "feature");

    let feature_lock = std::fs::read_to_string(root.join("rvc.lock")).unwrap();
    let feature_hash = feature_lock
        .lines()
        .find(|l| l.contains("hash:"))
        .unwrap()
        .split("hash:")
        .nth(1)
        .unwrap()
        .trim()
        .to_string();

    run_git(root, &["checkout", "-"]);
    // Ensure current lock different from feature
    setup_basic(root, "main-2");

    let feature_obj =
        root.join(".rvc/cache")
            .join(format!("{}/{}", &feature_hash[..2], feature_hash));
    assert!(feature_obj.exists());

    // With branch scanning enabled, feature hash should be kept
    let (ok, out) = run_rvc(root, &["cache", "clean"]);
    assert!(ok, "cache clean failed:\n{out}");
    assert!(feature_obj.exists(), "branch hash should be kept");

    // If branches are ignored, feature-only hash can be removed
    let (ok, out) = run_rvc(root, &["cache", "clean", "--ignore-branches"]);
    assert!(ok, "cache clean --ignore-branches failed:\n{out}");
    assert!(
        !feature_obj.exists(),
        "feature-only hash should be removed when branches ignored"
    );
}
