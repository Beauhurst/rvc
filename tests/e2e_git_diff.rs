mod common;

use common::{commit_all, init_git, run_git, run_rvc, write_file};
use std::fs;
use tempfile::TempDir;

fn simple_yaml(value: i32) -> String {
    format!(
        r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      printf '{{"value": {}}}\n' > "$M"
    params:
      VALUE: '{}'
    metrics:
      M: out/m.json
"#,
        value, value
    )
}

#[test]
fn e2e_git_diff_default_targets_dirty_working_tree() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    write_file(root, "rvc.yaml", &simple_yaml(1));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    init_git(root);
    commit_all(root, "baseline");

    // Change and run, but do not commit -> dirty working tree.
    write_file(root, "rvc.yaml", &simple_yaml(2));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");

    let (ok, diff_out) = run_rvc(root, &["metrics", "--diff"]);
    assert!(ok, "metrics --diff failed:\n{diff_out}");
    assert!(
        diff_out.contains("Comparing HEAD against working"),
        "expected dirty-tree default target:\n{diff_out}"
    );
}

#[test]
fn e2e_git_diff_default_targets_clean_default_branch() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    write_file(root, "rvc.yaml", &simple_yaml(1));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    init_git(root);
    commit_all(root, "baseline");

    write_file(root, "rvc.yaml", &simple_yaml(2));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "second run failed:\n{out}");
    commit_all(root, "second");

    let (ok, diff_out) = run_rvc(root, &["metrics", "--diff"]);
    assert!(ok, "metrics --diff failed:\n{diff_out}");
    assert!(
        diff_out.contains("Comparing HEAD~1 against HEAD"),
        "expected clean-default-branch default target:\n{diff_out}"
    );
}

#[test]
fn e2e_git_diff_default_targets_feature_branch() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    write_file(root, "rvc.yaml", &simple_yaml(1));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    init_git(root);
    commit_all(root, "baseline");

    run_git(root, &["checkout", "-b", "feat"]);

    write_file(root, "rvc.yaml", &simple_yaml(2));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "feature run failed:\n{out}");
    commit_all(root, "feature change");

    let default_branch = if root.join(".git/refs/heads/main").exists() {
        "main"
    } else {
        "master"
    };

    let (ok, diff_out) = run_rvc(root, &["metrics", "--diff"]);
    assert!(ok, "metrics --diff failed:\n{diff_out}");
    assert!(
        diff_out.contains(&format!("Comparing {} against feat", default_branch)),
        "expected feature-branch default target:\n{diff_out}"
    );
}

#[test]
fn e2e_gitignore_updates_config_local_gitignore_for_nested_config() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      echo ok > "$O"
      printf '{"value": 1}\n' > "$M"
    outputs:
      O: out/o.txt
    metrics:
      M: out/m.json
"#;

    write_file(root, "proj/rvc.yaml", yaml);

    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "proj/rvc.yaml", "run"]);
    assert!(ok, "run failed:\n{out}");

    let local_gitignore =
        fs::read_to_string(root.join("proj/.gitignore")).expect("read local .gitignore");
    assert!(
        local_gitignore.contains("# BEGIN RVC managed"),
        "{local_gitignore}"
    );
    assert!(local_gitignore.contains("/.rvc"), "{local_gitignore}");
    assert!(local_gitignore.contains("/out/o.txt"), "{local_gitignore}");
}

#[test]
fn e2e_git_diff_works_with_nested_config_path() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    write_file(root, "proj/rvc.yaml", &simple_yaml(1));
    let (ok, out) = run_rvc(root, &["-d", "proj/rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");

    init_git(root);
    commit_all(root, "baseline");

    write_file(root, "proj/rvc.yaml", &simple_yaml(2));
    let (ok, out) = run_rvc(root, &["-d", "proj/rvc.yaml", "run"]);
    assert!(ok, "second run failed:\n{out}");

    let (ok, diff_out) = run_rvc(root, &["-d", "proj/rvc.yaml", "metrics", "--diff"]);
    assert!(ok, "nested-config metrics --diff failed:\n{diff_out}");
    assert!(
        diff_out.contains("Comparing HEAD against working"),
        "{diff_out}"
    );
    assert!(
        diff_out.contains("gen:M"),
        "expected metric present from nested config:\n{diff_out}"
    );
}
