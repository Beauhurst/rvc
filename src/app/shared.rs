//! Shared helpers for CLI orchestration modules (metrics, plots).

use anyhow::{Context, Result};
use indexmap::IndexMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::dag::Dag;
use crate::step::StepStatus;
use crate::{Executor, RvcLock};

fn git_ref_exists(base_dir: &Path, name: &str) -> bool {
    if let Ok(repo) = git2::Repository::discover(base_dir) {
        repo.revparse_single(name).is_ok()
    } else {
        false
    }
}

fn expand_working_tokens(base_dir: &Path, refs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for r in refs {
        if r == "working" {
            // Always include working tree sentinel first.
            out.push("(working)".to_string());
            // If a real git ref named "working" exists, include it too.
            if git_ref_exists(base_dir, "working") {
                out.push("working".to_string());
            }
        } else {
            out.push(r.clone());
        }
    }
    out
}

use crate::git::{default_diff_targets, read_metrics_from_ref, GitState};
use crate::metrics::{read_current_metrics, MetricContent};
use crate::RvcConfig;

/// Metrics grouped by step name → metric name → content.
pub(super) type MetricsMap = IndexMap<String, IndexMap<String, MetricContent>>;

/// Compute step statuses using the same execution status pipeline as `rvc status`.
pub(super) fn compute_step_statuses(
    config: &RvcConfig,
    base_dir: &Path,
) -> Result<Vec<(String, StepStatus)>> {
    let algorithm = config.algorithm();
    let lock_path = base_dir.join("rvc.lock");
    let lock = RvcLock::load(&lock_path).with_context(|| "Failed to load rvc.lock")?;
    let dag = Dag::build(config).with_context(|| "Failed to build DAG")?;

    let executor = Executor::new(
        dag,
        lock,
        base_dir,
        algorithm,
        false,
        false,
        false,
        HashSet::new(),
        false,
        None,
        false,
    )
    .with_context(|| "Failed to initialize executor")?;

    executor
        .check_status()
        .with_context(|| "Failed to compute step status")
}

/// Resolve base and target refs from CLI arguments.
///
/// No refs → auto-detect from git state. One ref → base, working tree target.
/// Two+ refs → first is base, rest are targets.
pub(super) fn resolve_refs(base_dir: &Path, refs: &[String]) -> Result<(String, Vec<String>)> {
    let refs = expand_working_tokens(base_dir, refs);

    if refs.is_empty() {
        let git_state = GitState::detect(base_dir)
            .ok_or_else(|| anyhow::anyhow!("Not a git repository or git not available"))?;
        let (base, current) = default_diff_targets(&git_state);
        Ok((base, vec![current]))
    } else if refs.len() == 1 {
        Ok((refs[0].clone(), vec!["(working)".to_string()]))
    } else {
        Ok((refs[0].clone(), refs[1..].to_vec()))
    }
}

/// Display-friendly ref label ("(working)" → "working").
pub(super) fn display_ref_label(git_ref: &str) -> String {
    if git_ref == "(working)" {
        "working".to_string()
    } else {
        git_ref.to_string()
    }
}

/// Filter metrics to given steps. No-op when filter is empty.
pub(super) fn filter_metrics_by_steps(metrics: MetricsMap, steps: &[String]) -> MetricsMap {
    if steps.is_empty() {
        metrics
    } else {
        metrics
            .into_iter()
            .filter(|(name, _)| steps.contains(name))
            .collect()
    }
}

/// Resolve config path to absolute.
pub(super) fn resolve_config_abs(config_path: &str, base_dir: &Path) -> PathBuf {
    if Path::new(config_path).is_absolute() {
        PathBuf::from(config_path)
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| base_dir.to_path_buf())
            .join(config_path)
    }
}

/// Load metrics for all refs, filtered by steps.
///
/// Returns `(ref_label, metrics)` pairs. The first entry is the base ref.
/// Used by both the plots and metrics diff commands.
pub(super) fn load_metrics_by_ref(
    config: &RvcConfig,
    base_dir: &Path,
    config_abs: &Path,
    filter_steps: &[String],
    refs: &[String],
) -> Result<Vec<(String, MetricsMap)>> {
    let (base_ref, target_refs) = resolve_refs(base_dir, refs)?;
    let mut result = Vec::new();

    let base_metrics = filter_metrics_by_steps(
        read_metrics_from_ref(base_dir, &base_ref, config_abs),
        filter_steps,
    );
    result.push((display_ref_label(&base_ref), base_metrics));

    for target_ref in &target_refs {
        let target_metrics = if target_ref == "(working)" {
            filter_metrics_by_steps(read_current_metrics(config, base_dir), filter_steps)
        } else {
            filter_metrics_by_steps(
                read_metrics_from_ref(base_dir, target_ref, config_abs),
                filter_steps,
            )
        };
        result.push((display_ref_label(target_ref), target_metrics));
    }

    Ok(result)
}
