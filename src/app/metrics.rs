use anyhow::{Context, Result};
use colored::Colorize;
use indexmap::IndexMap;
use std::path::{Path, PathBuf};

use crate::git::{default_diff_targets, read_metrics_from_ref, GitState};
use crate::metrics::{
    format_diff, read_current_metrics, DiffOpts, MetricContent, ParsedMetric,
};
use crate::RvcConfig;

// ============================================================================
// Output mode
// ============================================================================

enum OutputMode {
    Plain,
    Json,
    Yaml,
    Markdown,
}

impl OutputMode {
    fn from_flags(json: bool, yaml: bool, markdown: bool) -> Self {
        if json {
            Self::Json
        } else if yaml {
            Self::Yaml
        } else if markdown {
            Self::Markdown
        } else {
            Self::Plain
        }
    }

}

// ============================================================================
// run_metrics (current working tree)
// ============================================================================

pub(super) fn run_metrics(
    config_path: &str,
    base_dir: &Path,
    filter_steps: &[String],
    json_output: bool,
    yaml_output: bool,
    markdown_output: bool,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let all_metrics = read_current_metrics(&config, base_dir);
    let mode = OutputMode::from_flags(json_output, yaml_output, markdown_output);

    let (steps_only, selector_step, selector_metric, label_filter) =
        parse_selector_from_steps(filter_steps);

    let mut has_metrics = false;
    let mut json_steps: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    let mut markdown_blocks: Vec<String> = Vec::new();

    for (step_name, step_metrics) in &all_metrics {
        if !steps_only.is_empty() && !steps_only.contains(step_name) {
            continue;
        }
        if let Some(step) = selector_step.as_deref() {
            if step_name != step {
                continue;
            }
        }

        has_metrics = true;

        for (metric_name, data) in step_metrics {
            if let Some(metric) = selector_metric.as_deref() {
                if metric_name != metric {
                    continue;
                }
            }

            let title = format_metric_title(step_name, metric_name, &label_filter);

            match mode {
                OutputMode::Json | OutputMode::Yaml => {
                    let entry = metric_to_json_entry(data, &label_filter, points, show_all);
                    json_steps
                        .entry(step_name.clone())
                        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
                        .as_object_mut()
                        .unwrap()
                        .insert(metric_name.clone(), entry);
                }
                OutputMode::Markdown => {
                    let mut block = format!("### {}\n\n", title);
                    if let Some(parsed) = crate::metrics::parse_metric(data) {
                        let parsed = crate::metrics::filter_parsed_metric(&parsed, &label_filter);
                        block.push_str(&crate::metrics::format_parsed_metric_markdown(
                            &parsed, points, show_all, show_timestamps,
                        ));
                    } else {
                        block.push_str("```\n");
                        block.push_str(&data.content);
                        if !data.content.ends_with('\n') {
                            block.push('\n');
                        }
                        block.push_str("```\n");
                    }
                    markdown_blocks.push(block);
                }
                OutputMode::Plain => {
                    if let Some(parsed) = crate::metrics::parse_metric(data) {
                        let parsed = crate::metrics::filter_parsed_metric(&parsed, &label_filter);
                        print!(
                            "{}",
                            crate::metrics::format_parsed_metric_with_options(
                                step_name, metric_name, &parsed, points, show_all, show_timestamps,
                            )
                        );
                    } else {
                        print!("{}", crate::metrics::format_metric(step_name, metric_name, data));
                    }
                }
            }
        }
    }

    emit_output(&mode, &json_steps, &markdown_blocks, has_metrics, filter_steps)
}

// ============================================================================
// run_metrics_diff
// ============================================================================

pub(super) fn run_metrics_diff(
    config_path: &str,
    base_dir: &Path,
    filter_steps: &[String],
    refs: &[String],
    json_output: bool,
    yaml_output: bool,
    markdown_output: bool,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let config_abs = if Path::new(config_path).is_absolute() {
        PathBuf::from(config_path)
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| base_dir.to_path_buf())
            .join(config_path)
    };

    let (base_ref, current_ref) = resolve_diff_refs(base_dir, refs)?;
    let mode = OutputMode::from_flags(json_output, yaml_output, markdown_output);
    let opts = DiffOpts { points, show_all, show_timestamps };

    let (steps_only, selector_step, selector_metric, label_filter) =
        parse_selector_from_steps(filter_steps);

    let base_metrics = load_and_filter_metrics(
        base_dir, &base_ref, &config_abs, None,
        &steps_only, selector_step.as_deref(), selector_metric.as_deref(),
    );
    let current_metrics = if current_ref == "(working)" {
        let all = read_current_metrics(&config, base_dir);
        filter_metrics_map(
            filter_by_steps(all, &steps_only),
            selector_step.as_deref(),
            selector_metric.as_deref(),
        )
    } else {
        load_and_filter_metrics(
            base_dir, &current_ref, &config_abs, None,
            &steps_only, selector_step.as_deref(), selector_metric.as_deref(),
        )
    };

    match mode {
        OutputMode::Json | OutputMode::Yaml => {
            let steps_json = build_diff_json(&base_metrics, &current_metrics, &label_filter, &opts);
            let output = serde_json::json!({
                "base": base_ref,
                "current": current_ref,
                "steps": steps_json,
            });
            if matches!(mode, OutputMode::Json) {
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                let yaml = serde_yaml::to_string(&output)?;
                println!("{}", yaml.trim_end());
            }
        }
        OutputMode::Markdown => {
            let blocks = build_diff_markdown(&base_metrics, &current_metrics, &label_filter, &opts);
            if blocks.is_empty() {
                println!("{}", "No metrics to compare".dimmed());
            } else {
                println!("{}", blocks.join("\n\n"));
            }
        }
        OutputMode::Plain => {
            if base_metrics.is_empty() && current_metrics.is_empty() {
                println!("{}", "No metrics to compare".dimmed());
            } else {
                print!(
                    "{}",
                    format_diff(
                        &base_ref, &current_ref,
                        &base_metrics, &current_metrics,
                        points, show_all, show_timestamps, &label_filter,
                    )
                );
            }
        }
    }

    Ok(())
}

// ============================================================================
// Diff data assembly (shared across formats)
// ============================================================================

type MetricsMap = IndexMap<String, IndexMap<String, MetricContent>>;

/// Iterate all (step, metric) pairs present in either side.
fn iter_metric_pairs<'a>(
    base: &'a MetricsMap,
    current: &'a MetricsMap,
) -> Vec<(&'a str, &'a str, Option<&'a MetricContent>, Option<&'a MetricContent>)> {
    let mut all_step_names: Vec<&String> = base.keys().chain(current.keys()).collect();
    all_step_names.sort();
    all_step_names.dedup();

    let mut pairs = Vec::new();
    for step_name in all_step_names {
        let base_step = base.get(step_name);
        let curr_step = current.get(step_name);

        let mut all_metric_names: Vec<&String> = base_step
            .into_iter().flat_map(|m| m.keys())
            .chain(curr_step.into_iter().flat_map(|m| m.keys()))
            .collect();
        all_metric_names.sort();
        all_metric_names.dedup();

        for metric_name in all_metric_names {
            let base_val = base_step.and_then(|m| m.get(metric_name));
            let curr_val = curr_step.and_then(|m| m.get(metric_name));
            pairs.push((step_name.as_str(), metric_name.as_str(), base_val, curr_val));
        }
    }
    pairs
}

fn parse_and_filter(
    data: Option<&MetricContent>,
    label_filter: &[String],
) -> Option<ParsedMetric> {
    data.and_then(|d| crate::metrics::parse_metric(d))
        .map(|p| crate::metrics::filter_parsed_metric(&p, label_filter))
}

// ============================================================================
// Diff — markdown rendering
// ============================================================================

fn build_diff_markdown(
    base: &MetricsMap,
    current: &MetricsMap,
    label_filter: &[String],
    opts: &DiffOpts,
) -> Vec<String> {
    let mut blocks = Vec::new();

    for (step_name, metric_name, base_val, curr_val) in iter_metric_pairs(base, current) {
        let title = format_metric_title(step_name, metric_name, label_filter);
        let base_parsed = parse_and_filter(base_val, label_filter);
        let curr_parsed = parse_and_filter(curr_val, label_filter);

        let mut block = format!("### {}\n\n", title);
        block.push_str(&crate::metrics::format_metric_pair_diff_markdown(
            base_parsed,
            curr_parsed,
            base_val.map(|d| d.content.as_str()),
            curr_val.map(|d| d.content.as_str()),
            opts,
        ));

        blocks.push(block);
    }

    blocks
}

// ============================================================================
// Diff — JSON rendering
// ============================================================================

fn build_diff_json(
    base: &MetricsMap,
    current: &MetricsMap,
    label_filter: &[String],
    opts: &DiffOpts,
) -> serde_json::Value {
    let mut steps = serde_json::Map::new();

    // Use force_all for structured output
    let json_opts = DiffOpts {
        points: opts.points,
        show_all: opts.show_all || true, // structured output always shows all
        show_timestamps: opts.show_timestamps,
    };

    for (step_name, metric_name, base_val, curr_val) in iter_metric_pairs(base, current) {
        let base_parsed = parse_and_filter(base_val, label_filter);
        let curr_parsed = parse_and_filter(curr_val, label_filter);

        let metric_json = crate::metrics::metric_pair_diff_to_json(
            base_parsed, curr_parsed, &json_opts,
        );

        steps
            .entry(step_name.to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .unwrap()
            .insert(metric_name.to_string(), metric_json);
    }

    serde_json::Value::Object(steps)
}

// ============================================================================
// Helpers
// ============================================================================

fn metric_to_json_entry(
    data: &MetricContent,
    label_filter: &[String],
    points: usize,
    show_all: bool,
) -> serde_json::Value {
    if let Some(parsed) = crate::metrics::parse_metric(data) {
        let parsed = crate::metrics::filter_parsed_metric(&parsed, label_filter);
        crate::metrics::parsed_metric_to_json(&parsed, points, show_all || true)
    } else {
        serde_json::json!({"kind": "text", "content": data.content})
    }
}

fn format_metric_title(step_name: &str, metric_name: &str, label_filter: &[String]) -> String {
    if label_filter.is_empty() {
        format!("{}:{}", step_name, metric_name)
    } else {
        format!("{}:{}:{}", step_name, metric_name, label_filter.join(":"))
    }
}

fn emit_output(
    mode: &OutputMode,
    json_steps: &serde_json::Map<String, serde_json::Value>,
    markdown_blocks: &[String],
    has_metrics: bool,
    filter_steps: &[String],
) -> Result<()> {
    match mode {
        OutputMode::Json => {
            let output = serde_json::json!({"steps": serde_json::Value::Object(json_steps.clone())});
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
        OutputMode::Yaml => {
            let output = serde_json::json!({"steps": serde_json::Value::Object(json_steps.clone())});
            let yaml = serde_yaml::to_string(&output)?;
            println!("{}", yaml.trim_end());
        }
        OutputMode::Markdown => {
            if markdown_blocks.is_empty() {
                println!("{}", "No metrics found".dimmed());
            } else {
                println!("{}", markdown_blocks.join("\n\n"));
            }
        }
        OutputMode::Plain => {
            if !has_metrics {
                if filter_steps.is_empty() {
                    println!("{}", "No metrics found".dimmed());
                } else {
                    println!(
                        "{}",
                        format!("No metrics found for steps: {}", filter_steps.join(", ")).dimmed()
                    );
                }
            }
        }
    }
    Ok(())
}

fn resolve_diff_refs(base_dir: &Path, refs: &[String]) -> Result<(String, String)> {
    if refs.is_empty() {
        let git_state = GitState::detect(base_dir)
            .ok_or_else(|| anyhow::anyhow!("Not a git repository or git not available"))?;
        Ok(default_diff_targets(&git_state))
    } else if refs.len() == 1 {
        Ok((refs[0].clone(), "(working)".to_string()))
    } else {
        Ok((refs[0].clone(), refs[1].clone()))
    }
}

fn load_and_filter_metrics(
    base_dir: &Path,
    git_ref: &str,
    config_abs: &Path,
    _config: Option<&RvcConfig>,
    steps_only: &[String],
    selector_step: Option<&str>,
    selector_metric: Option<&str>,
) -> MetricsMap {
    let all = read_metrics_from_ref(base_dir, git_ref, config_abs);
    filter_metrics_map(filter_by_steps(all, steps_only), selector_step, selector_metric)
}

fn filter_by_steps(
    metrics: MetricsMap,
    steps_only: &[String],
) -> MetricsMap {
    if steps_only.is_empty() {
        metrics
    } else {
        metrics.into_iter().filter(|(name, _)| steps_only.contains(name)).collect()
    }
}

fn parse_selector_from_steps(
    filter_steps: &[String],
) -> (Vec<String>, Option<String>, Option<String>, Vec<String>) {
    let mut steps_only = Vec::new();
    let mut selector_step = None;
    let mut selector_metric = None;
    let mut selector_labels = Vec::new();

    for item in filter_steps {
        if item.contains(':') {
            let parts: Vec<&str> = item.split(':').collect();
            if selector_step.is_none() {
                selector_step = parts.first().map(|s| s.to_string());
                selector_metric = parts.get(1).map(|s| s.to_string());
                if let Some(label_part) = parts.get(2) {
                    selector_labels = label_part
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .collect();
                }
                if let Some(step) = parts.first() {
                    steps_only.push(step.to_string());
                }
            }
        } else {
            steps_only.push(item.clone());
        }
    }

    (steps_only, selector_step, selector_metric, selector_labels)
}

fn filter_metrics_map(
    metrics: MetricsMap,
    step_filter: Option<&str>,
    metric_filter: Option<&str>,
) -> MetricsMap {
    let mut out = IndexMap::new();

    for (step, step_metrics) in metrics {
        if let Some(step_name) = step_filter {
            if step != step_name {
                continue;
            }
        }

        let mut filtered_metrics = IndexMap::new();
        for (metric_name, data) in step_metrics {
            if let Some(metric) = metric_filter {
                if metric_name != metric {
                    continue;
                }
            }
            filtered_metrics.insert(metric_name, data);
        }

        if !filtered_metrics.is_empty() {
            out.insert(step, filtered_metrics);
        }
    }

    out
}
