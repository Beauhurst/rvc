//! Git integration helpers for metric diffs.

use crate::config::RvcConfig;
use crate::metrics::MetricContent;
use git2::{ObjectType, Repository, StatusOptions};
use indexmap::IndexMap;
use std::path::{Path, PathBuf};

/// Git repository state.
pub struct GitState {
    pub has_uncommitted: bool,
    pub current_branch: String,
    pub default_branch: String,
}

impl GitState {
    pub fn detect(repo_dir: &Path) -> Option<Self> {
        let repo = open_repo(repo_dir)?;

        let mut status_opts = StatusOptions::new();
        status_opts.include_untracked(true).recurse_untracked_dirs(true);
        let statuses = repo.statuses(Some(&mut status_opts)).ok()?;
        let has_uncommitted = statuses.iter().any(|e| !e.status().is_empty());

        let current_branch = repo
            .head()
            .ok()
            .and_then(|h| h.shorthand().map(|s| s.to_string()))
            .unwrap_or_else(|| "HEAD".to_string());

        let default_branch = detect_default_branch(&repo);

        Some(Self {
            has_uncommitted,
            current_branch,
            default_branch,
        })
    }
}

fn detect_default_branch(repo: &Repository) -> String {
    if let Ok(head) = repo.find_reference("refs/remotes/origin/HEAD") {
        if let Some(target) = head.symbolic_target() {
            if let Some(branch) = target.strip_prefix("refs/remotes/origin/") {
                return branch.to_string();
            }
        }
    }

    if repo.find_reference("refs/heads/main").is_ok() {
        "main".to_string()
    } else {
        "master".to_string()
    }
}

fn git_root(repo_dir: &Path) -> Option<PathBuf> {
    let repo = open_repo(repo_dir)?;
    repo.workdir().map(|p| p.to_path_buf())
}

fn open_repo(repo_dir: &Path) -> Option<Repository> {
    Repository::discover(repo_dir).ok()
}

/// Read a file from a git ref.
pub fn read_file_from_ref(repo_dir: &Path, git_ref: &str, file_path: &str) -> Option<String> {
    let repo = open_repo(repo_dir)?;
    let obj = repo.revparse_single(git_ref).ok()?;
    let tree = obj.peel_to_tree().ok()?;
    let entry = tree.get_path(Path::new(file_path)).ok()?;
    if entry.kind()? != ObjectType::Blob {
        return None;
    }
    let blob = repo.find_blob(entry.id()).ok()?;
    std::str::from_utf8(blob.content()).ok().map(|s| s.to_string())
}

/// Read rvc.lock from a git ref.
pub fn read_lock_from_ref(repo_dir: &Path, git_ref: &str) -> Option<String> {
    read_file_from_ref(repo_dir, git_ref, "rvc.lock")
}

/// Read metrics from a git ref using lock + config (for wdir resolution).
pub fn read_metrics_from_ref(
    repo_dir: &Path,
    git_ref: &str,
    config_path: &Path,
) -> IndexMap<String, IndexMap<String, MetricContent>> {
    let mut all_metrics = IndexMap::new();

    let git_root = git_root(repo_dir).unwrap_or_else(|| repo_dir.to_path_buf());
    let config_abs = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        git_root.join(config_path)
    };
    let config_rel = config_abs
        .strip_prefix(&git_root)
        .unwrap_or(config_abs.as_path());
    let config_dir = config_rel.parent().unwrap_or_else(|| Path::new(""));
    let config_rel_dir = if config_dir.as_os_str().is_empty() {
        Path::new("")
    } else {
        config_dir
    };

    let lock_ref_path = if config_rel_dir.as_os_str().is_empty() {
        "rvc.lock".to_string()
    } else {
        config_rel_dir.join("rvc.lock").to_string_lossy().to_string()
    };
    let lock_content = match read_file_from_ref(&git_root, git_ref, &lock_ref_path) {
        Some(c) => c,
        None => return all_metrics,
    };
    let lock: crate::lock::RvcLock = match serde_yaml::from_str(&lock_content) {
        Ok(l) => l,
        Err(_) => return all_metrics,
    };

    let config_ref_path = config_rel.to_string_lossy().to_string();
    let config_content = match read_file_from_ref(&git_root, git_ref, &config_ref_path) {
        Some(c) => c,
        None => return all_metrics,
    };
    let config = match RvcConfig::from_str(&config_content, &config_ref_path) {
        Ok(c) => c,
        Err(_) => return all_metrics,
    };

    for (step_name, step_lock) in &lock.steps {
        let step_config = match config.steps.get(step_name) {
            Some(s) => s,
            None => continue,
        };
        if step_lock.metrics.is_empty() {
            continue;
        }

        let wdir = step_config
            .wdir
            .as_ref()
            .map(Path::new)
            .unwrap_or_else(|| Path::new(""));
        let base_dir = config_rel_dir.join(wdir);

        let mut step_metrics = IndexMap::new();
        for (metric_name, file_lock) in &step_lock.metrics {
            let metric_path = base_dir.join(&file_lock.path).to_string_lossy().to_string();
            if let Some(content) = read_file_from_ref(&git_root, git_ref, &metric_path) {
                step_metrics.insert(metric_name.clone(), MetricContent::from_content(content));
            }
        }

        if !step_metrics.is_empty() {
            all_metrics.insert(step_name.clone(), step_metrics);
        }
    }

    all_metrics
}

/// Determine default diff targets based on git state.
pub fn default_diff_targets(state: &GitState) -> (String, String) {
    if state.has_uncommitted {
        ("HEAD".to_string(), "(working)".to_string())
    } else if state.current_branch != state.default_branch {
        (state.default_branch.clone(), state.current_branch.clone())
    } else {
        ("HEAD~1".to_string(), "HEAD".to_string())
    }
}
