use anyhow::{Context, Result};
use colored::Colorize;
use std::path::{Path, PathBuf};
use tabled::builder::Builder;
use tabled::settings::Style;

use crate::git::{default_diff_targets, read_metrics_from_ref, GitState};
use crate::metrics::{format_diff, read_current_metrics};
use crate::RvcConfig;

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

    let all_metrics = crate::metrics::read_current_metrics(&config, base_dir);

    let mut has_metrics = false;

    let (steps_only, selector_step, selector_metric, label_filter) =
        parse_selector_from_steps(filter_steps);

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

        if json_output || yaml_output {
            let mut metrics_json = serde_json::Map::new();
            for (metric_name, data) in step_metrics {
                if let Some(metric) = selector_metric.as_deref() {
                    if metric_name != metric {
                        continue;
                    }
                }
                if let Some(parsed) = crate::metrics::parse_metric(data) {
                    let parsed = crate::metrics::filter_parsed_metric(&parsed, &label_filter);
                    let parsed_json = crate::metrics::parsed_metric_to_json(
                        &parsed,
                        points,
                        show_all || json_output || yaml_output,
                    );
                    metrics_json.insert(metric_name.clone(), parsed_json);
                } else {
                    metrics_json.insert(
                        metric_name.clone(),
                        serde_json::json!({"kind": "text", "content": data.content}),
                    );
                }
            }
            if !metrics_json.is_empty() {
                json_steps.insert(step_name.clone(), serde_json::Value::Object(metrics_json));
            }
        } else if markdown_output {
            for (metric_name, data) in step_metrics {
                if let Some(metric) = selector_metric.as_deref() {
                    if metric_name != metric {
                        continue;
                    }
                }
                let mut block = String::new();
                let title = if label_filter.is_empty() {
                    format!("{}:{}", step_name, metric_name)
                } else {
                    format!("{}:{}:{}", step_name, metric_name, label_filter.join(":"))
                };
                block.push_str(&format!("### {}\n\n", title));
                if let Some(parsed) = crate::metrics::parse_metric(data) {
                    let parsed = crate::metrics::filter_parsed_metric(&parsed, &label_filter);
                    let table = crate::metrics::format_parsed_metric_markdown(
                        &parsed,
                        points,
                        show_all,
                        show_timestamps,
                    );
                    block.push_str(&table);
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
        } else {
            for (metric_name, data) in step_metrics {
                if let Some(metric) = selector_metric.as_deref() {
                    if metric_name != metric {
                        continue;
                    }
                }
                if let Some(parsed) = crate::metrics::parse_metric(data) {
                    let parsed = crate::metrics::filter_parsed_metric(&parsed, &label_filter);
                    print!(
                        "{}",
                        crate::metrics::format_parsed_metric_with_options(
                            step_name,
                            metric_name,
                            &parsed,
                            points,
                            show_all,
                            show_timestamps,
                        )
                    );
                } else {
                    print!("{}", crate::metrics::format_metric(step_name, metric_name, data));
                }
            }
        }
    }

    if json_output || yaml_output {
        let output = serde_json::json!({"steps": serde_json::Value::Object(json_steps)});
        if json_output {
            println!("{}", serde_json::to_string_pretty(&output)?);
        } else {
            let yaml = serde_yaml::to_string(&output)?;
            println!("{}", yaml.trim_end());
        }
    } else if markdown_output {
        if markdown_blocks.is_empty() {
            println!("{}", "No metrics found".dimmed());
        } else {
            println!("{}", markdown_blocks.join("\n\n"));
        }
    } else if !has_metrics {
        if filter_steps.is_empty() {
            println!("{}", "No metrics found".dimmed());
        } else {
            println!(
                "{}",
                format!("No metrics found for steps: {}", filter_steps.join(", ")).dimmed()
            );
        }
    }

    Ok(())
}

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

    let (base_ref, current_ref) = if refs.is_empty() {
        let git_state = GitState::detect(base_dir)
            .ok_or_else(|| anyhow::anyhow!("Not a git repository or git not available"))?;
        default_diff_targets(&git_state)
    } else if refs.len() == 1 {
        (refs[0].clone(), "(working)".to_string())
    } else {
        (refs[0].clone(), refs[1].clone())
    };

    let (steps_only, selector_step, selector_metric, label_filter) =
        parse_selector_from_steps(filter_steps);

    let base_metrics = {
        let all = read_metrics_from_ref(base_dir, &base_ref, &config_abs);
        let filtered = if steps_only.is_empty() {
            all
        } else {
            all.into_iter()
                .filter(|(name, _)| steps_only.contains(name))
                .collect()
        };
        filter_metrics_map(filtered, selector_step.as_deref(), selector_metric.as_deref())
    };

    let current_metrics = if current_ref == "(working)" {
        let all = read_current_metrics(&config, base_dir);
        let filtered = if steps_only.is_empty() {
            all
        } else {
            all.into_iter()
                .filter(|(name, _)| steps_only.contains(name))
                .collect()
        };
        filter_metrics_map(filtered, selector_step.as_deref(), selector_metric.as_deref())
    } else {
        let all = read_metrics_from_ref(base_dir, &current_ref, &config_abs);
        let filtered = if steps_only.is_empty() {
            all
        } else {
            all.into_iter()
                .filter(|(name, _)| steps_only.contains(name))
                .collect()
        };
        filter_metrics_map(filtered, selector_step.as_deref(), selector_metric.as_deref())
    };

    if json_output || yaml_output {
        let force_all = show_all || json_output || yaml_output;
        let paired = metrics_to_json_diff(
            &base_metrics,
            &current_metrics,
            points,
            force_all,
            &label_filter,
        );

        let output = serde_json::json!({
            "base": base_ref,
            "current": current_ref,
            "steps": paired,
        });
        if json_output {
            println!("{}", serde_json::to_string_pretty(&output)?);
        } else {
            let yaml = serde_yaml::to_string(&output)?;
            println!("{}", yaml.trim_end());
        }
    } else if markdown_output {
        let mut blocks: Vec<String> = Vec::new();
        let mut all_step_names: Vec<&String> = base_metrics.keys().chain(current_metrics.keys()).collect();
        all_step_names.sort();
        all_step_names.dedup();

        for step_name in all_step_names {
            let base_step = base_metrics.get(step_name);
            let curr_step = current_metrics.get(step_name);
            let mut all_metric_names: Vec<&String> = base_step
                .into_iter()
                .flat_map(|m| m.keys())
                .chain(curr_step.into_iter().flat_map(|m| m.keys()))
                .collect();
            all_metric_names.sort();
            all_metric_names.dedup();

            for metric_name in all_metric_names {
                let base_val = base_step.and_then(|m| m.get(metric_name));
                let curr_val = curr_step.and_then(|m| m.get(metric_name));

                let mut block = String::new();
                let title = if label_filter.is_empty() {
                    format!("{}:{}", step_name, metric_name)
                } else {
                    format!("{}:{}:{}", step_name, metric_name, label_filter.join(":"))
                };
                block.push_str(&format!("### {}\n\n", title));

                match (
                    base_val
                        .and_then(|d| crate::metrics::parse_metric(d))
                        .map(|p| crate::metrics::filter_parsed_metric(&p, &label_filter)),
                    curr_val
                        .and_then(|d| crate::metrics::parse_metric(d))
                        .map(|p| crate::metrics::filter_parsed_metric(&p, &label_filter)),
                ) {
                    (Some(crate::metrics::ParsedMetric::Timeseries(bt)), Some(crate::metrics::ParsedMetric::Timeseries(ct))) => {
                        let override_points = bt.points.len().max(ct.points.len());
                        let table = crate::metrics::format_timeseries_diff_markdown(
                            &bt,
                            &ct,
                            override_points,
                            show_all,
                            show_timestamps,
                        );
                        block.push_str(&table);
                    }
                    (Some(crate::metrics::ParsedMetric::Histogram(bh)), Some(crate::metrics::ParsedMetric::Histogram(ch))) => {
                        let table = crate::metrics::format_histogram_diff_markdown(&bh, &ch);
                        block.push_str(&table);
                    }
                    (Some(crate::metrics::ParsedMetric::Flat(bf)), Some(crate::metrics::ParsedMetric::Flat(cf))) => {
                        let mut builder = Builder::default();
                        builder.push_record(["metric", "base", "current", "Δ"]);
                        let mut keys: Vec<&String> = bf.keys().chain(cf.keys()).collect();
                        keys.sort();
                        keys.dedup();
                        for key in keys {
                            let base_v = bf.get(key).map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
                            let curr_v = cf.get(key).map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
                            let delta = match (bf.get(key), cf.get(key)) {
                                (Some(bv), Some(cv)) => crate::metrics::compute_delta(bv, cv),
                                _ => String::new(),
                            };
                            builder.push_record([
                                key.as_str(),
                                base_v.as_str(),
                                curr_v.as_str(),
                                delta.as_str(),
                            ]);
                        }
                        let table = builder.build().with(Style::markdown()).to_string();
                        block.push_str(&table);
                    }
                    (None, Some(crate::metrics::ParsedMetric::Histogram(ch))) => {
                        let bh = crate::metrics::Histogram { bins: vec![] };
                        let table = crate::metrics::format_histogram_diff_markdown(&bh, &ch);
                        block.push_str(&table);
                    }
                    (Some(crate::metrics::ParsedMetric::Histogram(bh)), None) => {
                        let ch = crate::metrics::Histogram { bins: vec![] };
                        let table = crate::metrics::format_histogram_diff_markdown(&bh, &ch);
                        block.push_str(&table);
                    }
                    (None, Some(crate::metrics::ParsedMetric::Timeseries(ct))) => {
                        let table = crate::metrics::format_parsed_metric_markdown(
                            &crate::metrics::ParsedMetric::Timeseries(ct),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        block.push_str(&table);
                    }
                    (Some(crate::metrics::ParsedMetric::Timeseries(bt)), None) => {
                        let table = crate::metrics::format_parsed_metric_markdown(
                            &crate::metrics::ParsedMetric::Timeseries(bt),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        block.push_str(&table);
                    }
                    (None, Some(crate::metrics::ParsedMetric::Flat(cf))) => {
                        let table = crate::metrics::format_parsed_metric_markdown(
                            &crate::metrics::ParsedMetric::Flat(cf),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        block.push_str(&table);
                    }
                    (Some(crate::metrics::ParsedMetric::Flat(bf)), None) => {
                        let table = crate::metrics::format_parsed_metric_markdown(
                            &crate::metrics::ParsedMetric::Flat(bf),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        block.push_str(&table);
                    }
                    _ => {
                        block.push_str("#### base\n\n```\n");
                        if let Some(b) = base_val {
                            block.push_str(&b.content);
                        }
                        if !block.ends_with('\n') {
                            block.push('\n');
                        }
                        block.push_str("```\n\n#### current\n\n```\n");
                        if let Some(c) = curr_val {
                            block.push_str(&c.content);
                        }
                        if !block.ends_with('\n') {
                            block.push('\n');
                        }
                        block.push_str("```\n");
                    }
                }

                blocks.push(block);
            }
        }

        if blocks.is_empty() {
            println!("{}", "No metrics to compare".dimmed());
        } else {
            println!("{}", blocks.join("\n\n"));
        }
    } else if base_metrics.is_empty() && current_metrics.is_empty() {
        println!("{}", "No metrics to compare".dimmed());
    } else {
        print!(
            "{}",
            format_diff(
                &base_ref,
                &current_ref,
                &base_metrics,
                &current_metrics,
                points,
                show_all,
                show_timestamps,
                &label_filter,
            )
        );
    }

    Ok(())
}

fn metrics_to_json_diff(
    base: &indexmap::IndexMap<String, indexmap::IndexMap<String, crate::metrics::MetricContent>>,
    current: &indexmap::IndexMap<String, indexmap::IndexMap<String, crate::metrics::MetricContent>>,
    points: usize,
    show_all: bool,
    labels: &[String],
) -> serde_json::Value {
    let mut steps = serde_json::Map::new();

    let mut all_step_names: Vec<&String> = base.keys().chain(current.keys()).collect();
    all_step_names.sort();
    all_step_names.dedup();

    for step_name in all_step_names {
        let base_metrics = base.get(step_name);
        let curr_metrics = current.get(step_name);

        let mut all_metric_names: Vec<&String> = base_metrics
            .into_iter()
            .flat_map(|m| m.keys())
            .chain(curr_metrics.into_iter().flat_map(|m| m.keys()))
            .collect();
        all_metric_names.sort();
        all_metric_names.dedup();

        let mut metric_map = serde_json::Map::new();
        for metric_name in all_metric_names {
            let base_val = base_metrics.and_then(|m| m.get(metric_name));
            let curr_val = curr_metrics.and_then(|m| m.get(metric_name));

            let base_parsed = base_val.and_then(crate::metrics::parse_metric);
            let curr_parsed = curr_val.and_then(crate::metrics::parse_metric);

            let base_parsed = base_parsed.map(|p| crate::metrics::filter_parsed_metric(&p, labels));
            let curr_parsed = curr_parsed.map(|p| crate::metrics::filter_parsed_metric(&p, labels));

            let metric_json = match (base_parsed, curr_parsed) {
                (
                    Some(crate::metrics::ParsedMetric::Timeseries(bt)),
                    Some(crate::metrics::ParsedMetric::Timeseries(ct)),
                ) => {
                    let override_points = bt.points.len().max(ct.points.len());
                    crate::metrics::timeseries_diff_to_json(&bt, &ct, override_points, show_all, false)
                }
                (
                    Some(crate::metrics::ParsedMetric::Histogram(bh)),
                    Some(crate::metrics::ParsedMetric::Histogram(ch)),
                ) => {
                    let mut bins = serde_json::Map::new();
                    let mut bin_labels: Vec<String> = bh.bins.iter().map(|b| b.label.clone()).collect();
                    for b in &ch.bins {
                        if !bin_labels.contains(&b.label) {
                            bin_labels.push(b.label.clone());
                        }
                    }
                    bin_labels.sort();
                    for label in bin_labels {
                        let base_bin = bh.bins.iter().find(|b| b.label == label);
                        let curr_bin = ch.bins.iter().find(|b| b.label == label);
                        let mut values = serde_json::Map::new();
                        let mut keys: Vec<String> = base_bin
                            .into_iter()
                            .flat_map(|b| b.values.keys().cloned())
                            .chain(curr_bin.into_iter().flat_map(|b| b.values.keys().cloned()))
                            .collect();
                        keys.sort();
                        keys.dedup();
                        for key in keys {
                            let base_v = base_bin
                                .and_then(|b| b.values.get(&key))
                                .map(|v| v.to_string())
                                .unwrap_or_default();
                            let curr_v = curr_bin
                                .and_then(|b| b.values.get(&key))
                                .map(|v| v.to_string())
                                .unwrap_or_default();
                            values.insert(key, serde_json::json!({"base": base_v, "current": curr_v}));
                        }
                        bins.insert(label, serde_json::Value::Object(values));
                    }
                    serde_json::json!({"kind": "histogram", "bins": serde_json::Value::Object(bins)})
                }
                (Some(crate::metrics::ParsedMetric::Flat(bf)), Some(crate::metrics::ParsedMetric::Flat(cf))) => {
                    let mut values = serde_json::Map::new();
                    let mut keys: Vec<&String> = bf.keys().chain(cf.keys()).collect();
                    keys.sort();
                    keys.dedup();
                    for key in keys {
                        let base_v = bf
                            .get(key)
                            .map(|v| serde_json::json!(v.to_string()))
                            .unwrap_or(serde_json::Value::Null);
                        let curr_v = cf
                            .get(key)
                            .map(|v| serde_json::json!(v.to_string()))
                            .unwrap_or(serde_json::Value::Null);
                        values.insert(key.clone(), serde_json::json!({"base": base_v, "current": curr_v}));
                    }
                    serde_json::json!({"kind": "flat", "values": serde_json::Value::Object(values)})
                }
                (Some(crate::metrics::ParsedMetric::Flat(bf)), None) => {
                    let mut values = serde_json::Map::new();
                    for (k, v) in bf {
                        values.insert(
                            k,
                            serde_json::json!({"base": v.to_string(), "current": serde_json::Value::Null}),
                        );
                    }
                    serde_json::json!({"kind": "flat", "values": serde_json::Value::Object(values)})
                }
                (None, Some(crate::metrics::ParsedMetric::Flat(cf))) => {
                    let mut values = serde_json::Map::new();
                    for (k, v) in cf {
                        values.insert(
                            k,
                            serde_json::json!({"base": serde_json::Value::Null, "current": v.to_string()}),
                        );
                    }
                    serde_json::json!({"kind": "flat", "values": serde_json::Value::Object(values)})
                }
                (Some(p), None) => serde_json::json!({
                    "base": crate::metrics::parsed_metric_to_json(&p, points, show_all),
                    "current": {"kind": "missing"}
                }),
                (None, Some(p)) => serde_json::json!({
                    "base": {"kind": "missing"},
                    "current": crate::metrics::parsed_metric_to_json(&p, points, show_all)
                }),
                (Some(pb), Some(pc)) => serde_json::json!({
                    "base": crate::metrics::parsed_metric_to_json(&pb, points, show_all),
                    "current": crate::metrics::parsed_metric_to_json(&pc, points, show_all)
                }),
                (None, None) => serde_json::json!({"kind": "missing"}),
            };

            metric_map.insert(metric_name.clone(), metric_json);
        }

        steps.insert(step_name.clone(), serde_json::Value::Object(metric_map));
    }

    serde_json::Value::Object(steps)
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
    metrics: indexmap::IndexMap<String, indexmap::IndexMap<String, crate::metrics::MetricContent>>,
    step_filter: Option<&str>,
    metric_filter: Option<&str>,
) -> indexmap::IndexMap<String, indexmap::IndexMap<String, crate::metrics::MetricContent>> {
    let mut out = indexmap::IndexMap::new();

    for (step, step_metrics) in metrics {
        if let Some(step_name) = step_filter {
            if step != step_name {
                continue;
            }
        }

        let mut filtered_metrics = indexmap::IndexMap::new();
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
