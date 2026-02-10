use crate::dag::Dag;
use crate::remote::{
    collect_step_hashes, has_etag, parse_s3_url, resolve_cache_files, s3_key,
};
use crate::step::StepStatus;
use crate::{Executor, RvcConfig, RvcLock};
use anyhow::{Context, Result};
use colored::Colorize;
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;

/// Machine-readable status for a single step.
#[derive(Debug, Serialize)]
pub struct StepStatusEntry {
    pub name: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed: Option<bool>,
}

/// Top-level machine-readable status output.
#[derive(Debug, Serialize)]
pub struct StatusOutput {
    pub steps: Vec<StepStatusEntry>,
}

pub(super) fn run_status(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    filter_steps: &[String],
    json: bool,
    yaml: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let algorithm = config.algorithm();
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let dag = Dag::build(&config).with_context(|| "Failed to build DAG")?;

    let executor = Executor::new(
        dag,
        lock.clone(),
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

    let mut statuses = executor.check_status()?;

    if !filter_steps.is_empty() {
        statuses.retain(|(name, _)| filter_steps.contains(name));
    }

    // Resolve push state per step if a remote is configured
    let push_states = resolve_push_states(&config, &lock, base_dir);

    if json || yaml {
        let output = build_status_output(&statuses, &push_states);
        if json {
            println!("{}", serde_json::to_string_pretty(&output)?);
        } else {
            println!("{}", serde_yaml::to_string(&output)?);
        }
    } else {
        print_status(&statuses, &push_states);
    }

    Ok(())
}

/// For each step, check whether all its cached outputs have etag sidecars
/// matching the configured remote. Returns step_name -> pushed.
/// Returns empty map if no remote is configured.
fn resolve_push_states(
    config: &RvcConfig,
    lock: &RvcLock,
    base_dir: &Path,
) -> std::collections::HashMap<String, bool> {
    let mut result = std::collections::HashMap::new();

    let remote_url = match config.settings.remote.as_deref() {
        Some(url) => url,
        None => return result,
    };

    let (bucket_name, prefix) = match parse_s3_url(remote_url) {
        Ok(v) => v,
        Err(_) => return result,
    };

    let cache_dir = base_dir.join(".rvc").join("cache");

    for step_name in lock.steps.keys() {
        let hashes = collect_step_hashes(lock, &[step_name.clone()]);
        if hashes.is_empty() {
            // No cached artifacts (e.g. step only has deps/metrics)
            continue;
        }

        let cache_files = match resolve_cache_files(&hashes, &cache_dir) {
            Ok(f) => f,
            Err(_) => {
                result.insert(step_name.clone(), false);
                continue;
            }
        };

        let all_pushed = !cache_files.is_empty()
            && cache_files.iter().all(|f| {
                let s3_uri = format!("s3://{}/{}", bucket_name, s3_key(&prefix, &f.cache_rel));
                has_etag(&cache_dir, &f.cache_rel, &s3_uri)
            });

        result.insert(step_name.clone(), all_pushed);
    }

    result
}

fn status_label(status: &StepStatus) -> &'static str {
    match status {
        StepStatus::UpToDate => "up_to_date",
        StepStatus::Frozen => "frozen",
        StepStatus::NewStep => "new_step",
        StepStatus::AlwaysRun => "always_run",
        StepStatus::AlgorithmChanged => "algorithm_changed",
        StepStatus::CmdChanged => "cmd_changed",
        StepStatus::InputsChanged(_) => "inputs_changed",
        StepStatus::InputsMissing(_) => "inputs_missing",
        StepStatus::DepsChanged(_) => "deps_changed",
        StepStatus::DepsMissing(_) => "deps_missing",
        StepStatus::ParamsChanged(_) => "params_changed",
        StepStatus::UpstreamChanged(_) => "upstream_changed",
        StepStatus::OutputsMissing(_) => "outputs_missing",
        StepStatus::OutputsChanged(_) => "outputs_changed",
        StepStatus::MetricsMissing(_) => "metrics_missing",
        StepStatus::MetricsChanged(_) => "metrics_changed",
    }
}

fn status_detail(status: &StepStatus) -> Option<Vec<String>> {
    match status {
        StepStatus::InputsChanged(v)
        | StepStatus::InputsMissing(v)
        | StepStatus::DepsChanged(v)
        | StepStatus::DepsMissing(v)
        | StepStatus::ParamsChanged(v)
        | StepStatus::UpstreamChanged(v)
        | StepStatus::OutputsMissing(v)
        | StepStatus::OutputsChanged(v)
        | StepStatus::MetricsMissing(v)
        | StepStatus::MetricsChanged(v) => Some(v.clone()),
        _ => None,
    }
}

fn build_status_output(
    statuses: &[(String, StepStatus)],
    push_states: &std::collections::HashMap<String, bool>,
) -> StatusOutput {
    let steps = statuses
        .iter()
        .map(|(name, status)| StepStatusEntry {
            name: name.clone(),
            status: status_label(status).to_string(),
            detail: status_detail(status),
            pushed: push_states.get(name).copied(),
        })
        .collect();
    StatusOutput { steps }
}

/// Print step statuses using cache-style symbols.
/// - ⏺ green: up-to-date + pushed
/// - ◒ yellow: up-to-date + not pushed
/// - ○ red: not up-to-date
fn print_status(
    statuses: &[(String, StepStatus)],
    push_states: &std::collections::HashMap<String, bool>,
) {
    if statuses.is_empty() {
        println!("{}", "No steps found".yellow());
        return;
    }

    let max_name_len = statuses.iter().map(|(n, _)| n.len()).max().unwrap_or(10);

    for (name, status) in statuses {
        let up_to_date = matches!(status, StepStatus::UpToDate);
        let pushed = push_states.get(name).copied().unwrap_or(false);

        let (marker, detail) = if up_to_date {
            if pushed {
                (
                    format!("{}", "⏺".green()),
                    format!("{}", "up to date".green()),
                )
            } else {
                (
                    format!("{}", "◒".yellow()),
                    format!("{}", "up to date".yellow()),
                )
            }
        } else {
            let text = match status {
                StepStatus::Frozen => "frozen".to_string(),
                StepStatus::NewStep => "new step".to_string(),
                StepStatus::AlwaysRun => "always run".to_string(),
                StepStatus::AlgorithmChanged => "algorithm changed".to_string(),
                StepStatus::CmdChanged => "command changed".to_string(),
                StepStatus::InputsChanged(inputs) => {
                    format!("inputs changed ({})", inputs.join(", "))
                }
                StepStatus::InputsMissing(inputs) => {
                    format!("inputs missing ({})", inputs.join(", "))
                }
                StepStatus::DepsChanged(deps) => format!("deps changed ({})", deps.join(", ")),
                StepStatus::DepsMissing(deps) => format!("deps missing ({})", deps.join(", ")),
                StepStatus::ParamsChanged(params) => {
                    format!("params changed ({})", params.join(", "))
                }
                StepStatus::UpstreamChanged(steps) => {
                    format!("upstream changed ({})", steps.join(", "))
                }
                StepStatus::OutputsMissing(outputs) => {
                    format!("outputs missing ({})", outputs.join(", "))
                }
                StepStatus::OutputsChanged(outputs) => {
                    format!("outputs changed ({})", outputs.join(", "))
                }
                StepStatus::MetricsMissing(metrics) => {
                    format!("metrics missing ({})", metrics.join(", "))
                }
                StepStatus::MetricsChanged(metrics) => {
                    format!("metrics changed ({})", metrics.join(", "))
                }
                StepStatus::UpToDate => "up to date".to_string(),
            };
            (format!("{}", "○".red()), format!("{}", text.red()))
        };

        println!("{} {:width$} {}", marker, name, detail, width = max_name_len);
    }
}
