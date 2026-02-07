//! Metrics CLI orchestration.
//!
//! ## Diff pipeline
//!
//! The diff pipeline has three stages:
//!
//! 1. **Load** — read metrics from git refs and/or the working tree.
//! 2. **Compute** — `compute_metric_diffs` produces a `Vec<MetricDiff>`, the
//!    format-neutral diff for every metric across all refs. This calls
//!    `build_multi_ref_table` once per metric — the single code path for
//!    all diff computation regardless of output format.
//! 3. **Render** — a thin format-specific renderer (`render_diffs_json`,
//!    `render_diffs_markdown`, `render_diffs_plain`) serialises the
//!    pre-computed `MetricDiff` values. Renderers never compute diffs.
//!
//! ## Metric kinds
//!
//! `build_multi_ref_table` handles flat, timeseries, and histogram metrics
//! uniformly across any number of refs (2-way and multi-way share the same
//! code path). When all refs agree on the metric kind (or are missing), a
//! structured table is produced:
//!
//! - **Flat**: rows are metric keys; columns are ref values (+ optional deltas).
//! - **Timeseries**: rows are resampled time points aligned across all refs;
//!   a separate summary table shows start/end/duration/points metadata.
//! - **Histogram**: rows are bin labels; columns are ref values per bin
//!   (+ optional deltas).
//!
//! When refs disagree on metric kind (e.g. one is flat, another is
//! timeseries), `build_multi_ref_table` returns `None` and the renderer
//! falls back to showing each ref's snapshot independently.
//!
//! ## Deltas
//!
//! Delta columns (`ref.Δ(col)` / `ref.Δ`) compare each non-base ref against the base.
//! By default, deltas are shown for 2-way diffs (one base, one target) and
//! hidden for 3+ way diffs to keep the table readable. This can be
//! overridden with `--deltas` / `--no-deltas`.
//!
//! ## JSON structure
//!
//! In JSON/YAML output, flat metrics are emitted as plain key/value objects.
//! Timeseries and histogram metrics use `"kind"` + `"values"`. Timeseries
//! diffs additionally include a `"summary"` object keyed by ref.
//!
//! Schemas are defined in `schema/metrics-output.schema.json` (non-diff)
//! and `schema/metrics-diff-output.schema.json` (diff).

use anyhow::{Context, Result};
use colored::Colorize;
use indexmap::IndexMap;
use std::path::{Path, PathBuf};
use tabled::builder::Builder;
use tabled::settings::Style;

use crate::git::{default_diff_targets, read_metrics_from_ref, GitState};
use crate::metrics::{
    compute_delta_opt, read_current_metrics, DiffOpts, MetricContent, ParsedMetric,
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
// run_metrics (current working tree — no diff)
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
                    let entry = metric_snapshot_to_json(Some(data), &label_filter);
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
                            &parsed,
                            points,
                            show_all,
                            show_timestamps,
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
                                step_name,
                                metric_name,
                                &parsed,
                                points,
                                show_all,
                                show_timestamps,
                            )
                        );
                    } else {
                        print!(
                            "{}",
                            crate::metrics::format_metric(step_name, metric_name, data)
                        );
                    }
                }
            }
        }
    }

    emit_output(
        &mode,
        &json_steps,
        &markdown_blocks,
        has_metrics,
        filter_steps,
    )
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
    show_deltas_override: Option<bool>,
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

    // Stage 1: Load metrics from all refs.
    let (base_ref, target_refs) = resolve_diff_refs(base_dir, refs)?;
    let base_display_ref = display_ref_label(&base_ref);
    let target_display_refs: Vec<String> =
        target_refs.iter().map(|r| display_ref_label(r)).collect();
    let show_deltas = show_deltas_override.unwrap_or(target_refs.len() == 1);
    let mode = OutputMode::from_flags(json_output, yaml_output, markdown_output);
    let opts = DiffOpts {
        points,
        show_all,
        show_timestamps,
    };

    let (steps_only, selector_step, selector_metric, label_filter) =
        parse_selector_from_steps(filter_steps);

    let base_metrics = load_and_filter_metrics(
        base_dir,
        &base_ref,
        &config_abs,
        &steps_only,
        selector_step.as_deref(),
        selector_metric.as_deref(),
    );

    let mut targets: Vec<(String, MetricsMap)> = Vec::new();
    for target_ref in &target_refs {
        let metrics = if target_ref == "(working)" {
            let all = read_current_metrics(&config, base_dir);
            filter_metrics_map(
                filter_by_steps(all, &steps_only),
                selector_step.as_deref(),
                selector_metric.as_deref(),
            )
        } else {
            load_and_filter_metrics(
                base_dir,
                target_ref,
                &config_abs,
                &steps_only,
                selector_step.as_deref(),
                selector_metric.as_deref(),
            )
        };
        targets.push((display_ref_label(target_ref), metrics));
    }

    // Stage 2: Compute diffs (format-independent).
    let diffs = compute_metric_diffs(
        &base_display_ref,
        &targets,
        &base_metrics,
        &label_filter,
        &opts,
        show_deltas,
    );

    // Stage 3: Render in the chosen format.
    match mode {
        OutputMode::Json | OutputMode::Yaml => {
            let output = render_diffs_json(
                &diffs,
                &base_display_ref,
                &target_display_refs,
                &label_filter,
            );
            if matches!(mode, OutputMode::Json) {
                println!("{}", serde_json::to_string_pretty(&output)?);
            } else {
                let yaml = serde_yaml::to_string(&output)?;
                println!("{}", yaml.trim_end());
            }
        }
        OutputMode::Markdown => {
            let blocks = render_diffs_markdown(&diffs, &label_filter, &opts);
            if blocks.is_empty() {
                println!("{}", "No metrics to compare".dimmed());
            } else {
                println!("{}", blocks.join("\n\n"));
            }
        }
        OutputMode::Plain => {
            let output = render_diffs_plain(
                &diffs,
                &base_display_ref,
                &target_display_refs,
                show_deltas,
                &label_filter,
                &opts,
            );
            if output.trim().is_empty() {
                println!("{}", "No metrics to compare".dimmed());
            } else {
                print!("{}", output);
            }
        }
    }

    Ok(())
}

// ============================================================================
// Stage 2: Diff computation (format-independent)
// ============================================================================

type MetricsMap = IndexMap<String, IndexMap<String, MetricContent>>;

/// The computed diff for a single metric across all refs.
struct MetricDiff<'a> {
    step_name: String,
    metric_name: String,
    /// Ref labels in order (base first, then targets).
    refs: Vec<String>,
    /// The structured diff table, or None if metric kinds are mixed
    /// across refs and no structured comparison is possible.
    table: Option<MultiRefTable>,
    /// Raw per-ref content for fallback rendering when table is None.
    raw_rows: Vec<(String, Option<&'a MetricContent>)>,
}

/// Compute diffs for all metrics across all refs.
///
/// Each metric is diffed exactly once here. The returned `MetricDiff`
/// values are format-neutral and consumed by the renderers.
fn compute_metric_diffs<'a>(
    base_ref: &str,
    targets: &'a [(String, MetricsMap)],
    base: &'a MetricsMap,
    label_filter: &[String],
    opts: &DiffOpts,
    include_deltas: bool,
) -> Vec<MetricDiff<'a>> {
    collect_metric_keys(base, targets)
        .into_iter()
        .map(|(step_name, metric_name)| {
            let base_data = base.get(&step_name).and_then(|m| m.get(&metric_name));
            let mut parsed_rows: Vec<(String, Option<ParsedMetric>, Option<&MetricContent>)> =
                Vec::new();
            parsed_rows.push((
                base_ref.to_string(),
                parse_and_filter(base_data, label_filter),
                base_data,
            ));
            for (target_ref, target_metrics) in targets {
                let data = target_metrics
                    .get(&step_name)
                    .and_then(|m| m.get(&metric_name));
                parsed_rows.push((
                    target_ref.clone(),
                    parse_and_filter(data, label_filter),
                    data,
                ));
            }

            let refs: Vec<String> = parsed_rows.iter().map(|(l, _, _)| l.clone()).collect();
            let table = build_multi_ref_table(&parsed_rows, opts, include_deltas);
            let raw_rows: Vec<(String, Option<&MetricContent>)> = parsed_rows
                .into_iter()
                .map(|(label, _, raw)| (label, raw))
                .collect();

            MetricDiff {
                step_name,
                metric_name,
                refs,
                table,
                raw_rows,
            }
        })
        .collect()
}

fn parse_and_filter(data: Option<&MetricContent>, label_filter: &[String]) -> Option<ParsedMetric> {
    data.and_then(|d| crate::metrics::parse_metric(d))
        .map(|p| crate::metrics::filter_parsed_metric(&p, label_filter))
}

// ============================================================================
// Multi-ref table builder
// ============================================================================

/// A format-neutral table: headers + string rows, ready for any renderer.
///
/// Timeseries diffs include a `summary` (start/end/duration/points
/// metadata). Flat and histogram diffs do not.
struct MultiRefTable {
    kind: &'static str,
    summary: Option<(Vec<String>, Vec<Vec<String>>)>,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    /// When true, the first column contains "start..end" labels that should
    /// be split into `bin_start`/`bin_end` keys in structured output (JSON/YAML).
    bin_range: bool,
}

/// Build a structured diff table for one metric across all refs.
///
/// Returns `Some(table)` when all refs share the same metric kind (or are
/// missing). Returns `None` when kinds are mixed — the caller should fall
/// back to per-ref snapshot rendering.
///
/// The table structure is identical for 2-way and multi-way diffs: each
/// non-base ref gets value columns, plus optional delta columns when
/// `include_deltas` is true. Headers use ref labels, not generic
/// "base"/"current" placeholders.
fn build_multi_ref_table(
    rows: &[(String, Option<ParsedMetric>, Option<&MetricContent>)],
    opts: &DiffOpts,
    include_deltas: bool,
) -> Option<MultiRefTable> {
    let all_flat_or_missing = rows
        .iter()
        .all(|(_, parsed, _)| parsed.is_none() || matches!(parsed, Some(ParsedMetric::Flat(_))));
    let all_timeseries_or_missing = rows.iter().all(|(_, parsed, _)| {
        parsed.is_none() || matches!(parsed, Some(ParsedMetric::Timeseries(_)))
    });
    let all_hist_or_missing = rows.iter().all(|(_, parsed, _)| {
        parsed.is_none() || matches!(parsed, Some(ParsedMetric::Histogram(_)))
    });

    if all_flat_or_missing {
        Some(build_flat_table(rows, include_deltas))
    } else if all_timeseries_or_missing {
        Some(build_timeseries_table(rows, opts, include_deltas))
    } else if all_hist_or_missing {
        Some(build_histogram_table(rows, include_deltas))
    } else {
        None
    }
}

fn build_flat_table(
    rows: &[(String, Option<ParsedMetric>, Option<&MetricContent>)],
    include_deltas: bool,
) -> MultiRefTable {
    let mut keys: Vec<String> = Vec::new();
    for (_, parsed, _) in rows {
        if let Some(ParsedMetric::Flat(metrics)) = parsed {
            for key in metrics.keys() {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
    }
    keys.sort();

    let mut headers = vec!["field".to_string(), rows[0].0.clone()];
    for (label, _, _) in rows.iter().skip(1) {
        headers.push(label.clone());
        if include_deltas {
            headers.push(format!("{}.Δ", label));
        }
    }

    let mut table_rows = Vec::new();
    for key in keys {
        let base_val = match &rows[0].1 {
            Some(ParsedMetric::Flat(metrics)) => metrics.get(&key),
            _ => None,
        };
        let mut row = vec![
            key.clone(),
            base_val
                .map(|v| v.to_string())
                .unwrap_or_else(|| "∅".to_string()),
        ];
        for (_, parsed, _) in rows.iter().skip(1) {
            let curr_val = match parsed {
                Some(ParsedMetric::Flat(metrics)) => metrics.get(&key),
                _ => None,
            };
            row.push(
                curr_val
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "∅".to_string()),
            );
            if include_deltas {
                row.push(compute_delta_opt(base_val, curr_val));
            }
        }
        table_rows.push(row);
    }

    MultiRefTable {
        kind: "flat",
        summary: None,
        headers,
        rows: table_rows,
        bin_range: false,
    }
}

fn build_timeseries_table(
    rows: &[(String, Option<ParsedMetric>, Option<&MetricContent>)],
    opts: &DiffOpts,
    include_deltas: bool,
) -> MultiRefTable {
    let mut columns: Vec<String> = Vec::new();
    for (_, parsed, _) in rows {
        if let Some(ParsedMetric::Timeseries(ts)) = parsed {
            for col in ts.columns() {
                if !columns.contains(&col) {
                    columns.push(col);
                }
            }
        }
    }
    columns.sort();

    let series: Vec<Option<&crate::metrics::Timeseries>> = rows
        .iter()
        .map(|(_, parsed, _)| match parsed {
            Some(ParsedMetric::Timeseries(ts)) => Some(ts),
            _ => None,
        })
        .collect();

    let aligned = crate::metrics::build_resampled_multi(
        &series,
        opts.points,
        opts.show_all,
        opts.show_timestamps,
    );

    // Data headers: time + (base.col, target.col [, Δ]) per column.
    let mut headers = vec![if opts.show_timestamps {
        "time".to_string()
    } else {
        "Δt".to_string()
    }];
    for col in &columns {
        headers.push(format!("{}.{}", rows[0].0, col));
        for (label, _, _) in rows.iter().skip(1) {
            headers.push(format!("{}.{}", label, col));
            if include_deltas {
                headers.push(format!("{}.Δ({})", label, col));
            }
        }
    }

    let mut table_rows = Vec::new();
    for (time_label, aligned_points) in aligned {
        let mut row = vec![time_label];
        for col in &columns {
            let base_val = aligned_points
                .first()
                .and_then(|p| *p)
                .and_then(|p| p.values.get(col));
            row.push(
                base_val
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "∅".to_string()),
            );
            for p in aligned_points.iter().skip(1) {
                let curr_val = p.and_then(|pp| pp.values.get(col));
                row.push(
                    curr_val
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "∅".to_string()),
                );
                if include_deltas {
                    row.push(compute_delta_opt(base_val, curr_val));
                }
            }
        }
        table_rows.push(row);
    }

    // Summary: start/end/duration/points per ref.
    let mut summary_headers = vec!["field".to_string(), rows[0].0.clone()];
    for (label, _, _) in rows.iter().skip(1) {
        summary_headers.push(label.clone());
        if include_deltas {
            summary_headers.push(format!("{}.Δ", label));
        }
    }

    let metas: Vec<TimeseriesMeta> = rows.iter().map(timeseries_meta_for_row).collect();
    let mut summary_rows = Vec::new();
    for field in ["start", "end", "duration", "points"] {
        let mut row = vec![field.to_string(), timeseries_meta_field(&metas[0], field)];
        for meta in metas.iter().skip(1) {
            row.push(timeseries_meta_field(meta, field));
            if include_deltas {
                row.push(timeseries_meta_delta(&metas[0], meta, field));
            }
        }
        summary_rows.push(row);
    }

    MultiRefTable {
        kind: "timeseries",
        summary: Some((summary_headers, summary_rows)),
        headers,
        rows: table_rows,
        bin_range: false,
    }
}

fn build_histogram_table(
    rows: &[(String, Option<ParsedMetric>, Option<&MetricContent>)],
    include_deltas: bool,
) -> MultiRefTable {
    let mut bin_labels: Vec<String> = Vec::new();
    let mut columns: Vec<String> = Vec::new();
    let mut has_range_bins = false;
    for (_, parsed, _) in rows {
        if let Some(ParsedMetric::Histogram(hist)) = parsed {
            for bin in &hist.bins {
                let display = bin.label.display();
                if !bin_labels.contains(&display) {
                    bin_labels.push(display);
                }
                if bin.label.is_range() {
                    has_range_bins = true;
                }
                for key in bin.values.keys() {
                    if !columns.contains(key) {
                        columns.push(key.clone());
                    }
                }
            }
        }
    }
    bin_labels.sort();
    columns.sort();

    let mut headers = vec!["bin".to_string()];
    for col in &columns {
        headers.push(format!("{}.{}", rows[0].0, col));
        for (label, _, _) in rows.iter().skip(1) {
            headers.push(format!("{}.{}", label, col));
            if include_deltas {
                headers.push(format!("{}.Δ({})", label, col));
            }
        }
    }

    let mut table_rows = Vec::new();
    for bin_display in &bin_labels {
        let mut row = vec![bin_display.clone()];
        for col in &columns {
            let base_val = match &rows[0].1 {
                Some(ParsedMetric::Histogram(hist)) => hist
                    .bins
                    .iter()
                    .find(|b| b.label.display() == *bin_display)
                    .and_then(|b| b.values.get(col)),
                _ => None,
            };
            row.push(
                base_val
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "∅".to_string()),
            );
            for (_, parsed, _) in rows.iter().skip(1) {
                let curr_val = match parsed {
                    Some(ParsedMetric::Histogram(hist)) => hist
                        .bins
                        .iter()
                        .find(|b| b.label.display() == *bin_display)
                        .and_then(|b| b.values.get(col)),
                    _ => None,
                };
                row.push(
                    curr_val
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "∅".to_string()),
                );
                if include_deltas {
                    row.push(compute_delta_opt(base_val, curr_val));
                }
            }
        }
        table_rows.push(row);
    }

    MultiRefTable {
        kind: "histogram",
        summary: None,
        headers,
        rows: table_rows,
        bin_range: has_range_bins,
    }
}

// ============================================================================
// Timeseries metadata helpers
// ============================================================================

struct TimeseriesMeta {
    start_raw: Option<String>,
    end_raw: Option<String>,
    start_display: String,
    end_display: String,
    duration_display: String,
    duration_micros: Option<i128>,
    points: Option<usize>,
}

fn timeseries_meta_for_row(
    row: &(String, Option<ParsedMetric>, Option<&MetricContent>),
) -> TimeseriesMeta {
    if let Some(ParsedMetric::Timeseries(ts)) = &row.1 {
        let start_raw = ts.points.first().map(|p| p.timestamp.clone());
        let end_raw = ts.points.last().map(|p| p.timestamp.clone());

        let start_display = start_raw
            .as_deref()
            .map(crate::metrics::format_human_timestamp)
            .unwrap_or_else(|| "∅".to_string());
        let end_display = end_raw
            .as_deref()
            .map(crate::metrics::format_human_timestamp)
            .unwrap_or_else(|| "∅".to_string());

        let duration_micros = match (start_raw.as_deref(), end_raw.as_deref()) {
            (Some(s), Some(e)) => match (
                crate::metrics::parse_timestamp(s),
                crate::metrics::parse_timestamp(e),
            ) {
                (Some(ss), Some(ee)) => Some(ee - ss),
                _ => None,
            },
            _ => None,
        };

        let duration_display = duration_micros
            .map(crate::metrics::format_timedelta)
            .unwrap_or_else(|| "∅".to_string());

        TimeseriesMeta {
            start_raw,
            end_raw,
            start_display,
            end_display,
            duration_display,
            duration_micros,
            points: Some(ts.points.len()),
        }
    } else {
        TimeseriesMeta {
            start_raw: None,
            end_raw: None,
            start_display: "∅".to_string(),
            end_display: "∅".to_string(),
            duration_display: "∅".to_string(),
            duration_micros: None,
            points: None,
        }
    }
}

fn timeseries_meta_field(meta: &TimeseriesMeta, field: &str) -> String {
    match field {
        "start" => meta.start_display.clone(),
        "end" => meta.end_display.clone(),
        "duration" => meta.duration_display.clone(),
        "points" => meta
            .points
            .map(|p| p.to_string())
            .unwrap_or_else(|| "∅".to_string()),
        _ => String::new(),
    }
}

fn timeseries_meta_delta(base: &TimeseriesMeta, curr: &TimeseriesMeta, field: &str) -> String {
    fn timestamp_delta(base_raw: Option<&str>, curr_raw: Option<&str>) -> String {
        match (
            base_raw.and_then(crate::metrics::parse_timestamp),
            curr_raw.and_then(crate::metrics::parse_timestamp),
        ) {
            (Some(b), Some(c)) => crate::metrics::format_timedelta(c - b),
            _ => String::new(),
        }
    }

    match field {
        "start" => timestamp_delta(base.start_raw.as_deref(), curr.start_raw.as_deref()),
        "end" => timestamp_delta(base.end_raw.as_deref(), curr.end_raw.as_deref()),
        "duration" => match (base.duration_micros, curr.duration_micros) {
            (Some(b), Some(c)) => crate::metrics::format_timedelta(c - b),
            _ => String::new(),
        },
        "points" => match (base.points, curr.points) {
            (Some(b), Some(c)) => format!("{:+}", c as i64 - b as i64),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

// ============================================================================
// Stage 3: Renderers (format-specific, no diff logic)
// ============================================================================

// --- JSON/YAML renderer ---

fn render_diffs_json(
    diffs: &[MetricDiff],
    base_ref: &str,
    target_refs: &[String],
    label_filter: &[String],
) -> serde_json::Value {
    let mut steps = serde_json::Map::new();

    for diff in diffs {
        let metric_json = if let Some(table) = &diff.table {
            let mut obj = serde_json::Map::new();
            if table.kind != "flat" {
                obj.insert(
                    "kind".to_string(),
                    serde_json::Value::String(table.kind.to_string()),
                );
            }
            let values = table_to_json_values_for_kind(table, &diff.refs);
            if table.kind == "flat" {
                if let serde_json::Value::Object(flat_obj) = values {
                    for (k, v) in flat_obj {
                        obj.insert(k, v);
                    }
                }
            } else {
                obj.insert("values".to_string(), values);
            }
            if let Some((summary_headers, summary_rows)) = &table.summary {
                obj.insert(
                    "summary".to_string(),
                    table_summary_to_json_for_kind(
                        table,
                        &diff.refs,
                        summary_headers,
                        summary_rows,
                    ),
                );
            }
            serde_json::Value::Object(obj)
        } else {
            let mut values = serde_json::Map::new();
            for (label, raw) in &diff.raw_rows {
                values.insert(label.clone(), metric_snapshot_to_json(*raw, label_filter));
            }
            serde_json::json!({
                "kind": "mixed",
                "values": values,
            })
        };

        steps
            .entry(diff.step_name.clone())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .unwrap()
            .insert(diff.metric_name.clone(), metric_json);
    }

    serde_json::json!({
        "base": base_ref,
        "targets": target_refs,
        "steps": serde_json::Value::Object(steps),
    })
}

// --- Markdown renderer ---

fn render_diffs_markdown(
    diffs: &[MetricDiff],
    label_filter: &[String],
    opts: &DiffOpts,
) -> Vec<String> {
    let mut blocks = Vec::new();

    for diff in diffs {
        let mut block = format!(
            "### {}\n\n",
            format_metric_title(&diff.step_name, &diff.metric_name, label_filter)
        );
        if let Some(table) = &diff.table {
            block.push_str(&table_to_markdown(table));
        } else {
            for (label, raw) in &diff.raw_rows {
                block.push_str(&format!("#### {}\n\n", label));
                block.push_str(&metric_snapshot_to_markdown(*raw, label_filter, opts));
                block.push_str("\n\n");
            }
        }
        blocks.push(block.trim_end().to_string());
    }

    blocks
}

// --- Plain text renderer ---

fn render_diffs_plain(
    diffs: &[MetricDiff],
    base_ref: &str,
    target_refs: &[String],
    show_deltas: bool,
    label_filter: &[String],
    opts: &DiffOpts,
) -> String {
    let mut out = String::new();
    let target_names: Vec<&str> = target_refs.iter().map(|s| s.as_str()).collect();
    let header = if show_deltas {
        format!("Comparing {} against {}", base_ref, target_names.join(", "))
    } else {
        format!(
            "Comparing snapshots: base ({}) + {}",
            base_ref,
            target_names.join(", ")
        )
    };
    out.push_str(&format!("{}\n\n", header));

    for diff in diffs {
        out.push_str(&format!(
            "{}\n",
            format_metric_title(&diff.step_name, &diff.metric_name, label_filter)
        ));

        if let Some(table) = &diff.table {
            out.push_str(&table_to_plain(table));
        } else {
            for (label, raw) in &diff.raw_rows {
                out.push_str(&format!("  {}:\n", label));
                for line in metric_snapshot_to_plain(*raw, label_filter, opts).lines() {
                    out.push_str(&format!("    {}\n", line));
                }
            }
        }

        out.push('\n');
    }

    out
}

// ============================================================================
// Table serialisation helpers
// ============================================================================

fn display_headers_for_text(headers: &[String]) -> Vec<String> {
    let delta_refs: Vec<&str> = headers
        .iter()
        .filter_map(|h| h.strip_suffix(".Δ"))
        .chain(
            headers
                .iter()
                .filter_map(|h| h.split_once(".Δ(").map(|(r, _)| r)),
        )
        .collect();

    let mut unique = delta_refs.clone();
    unique.sort_unstable();
    unique.dedup();

    if unique.len() != 1 {
        return headers.to_vec();
    }

    headers
        .iter()
        .map(|h| {
            if h.ends_with(".Δ") {
                "Δ".to_string()
            } else if let Some((_, inner)) = h.split_once(".Δ(") {
                format!("Δ({}", inner)
            } else {
                h.clone()
            }
        })
        .collect()
}

fn table_to_markdown(table: &MultiRefTable) -> String {
    let mut sections = Vec::new();

    if let Some((headers, rows)) = &table.summary {
        let mut summary_builder = Builder::default();
        summary_builder.push_record(display_headers_for_text(headers));
        for row in rows {
            summary_builder.push_record(row.clone());
        }
        sections.push(summary_builder.build().with(Style::markdown()).to_string());
    }

    let mut display_headers = display_headers_for_text(&table.headers);
    if table.kind == "flat" && display_headers.first().map(|h| h.as_str()) == Some("field") {
        display_headers[0] = "metric".to_string();
    }

    let mut builder = Builder::default();
    builder.push_record(display_headers);
    for row in &table.rows {
        builder.push_record(row.clone());
    }
    sections.push(builder.build().with(Style::markdown()).to_string());

    sections.join("\n\n")
}

fn table_to_plain(table: &MultiRefTable) -> String {
    let mut out = String::new();

    if let Some((headers, rows)) = &table.summary {
        let display = display_headers_for_text(headers);
        out.push_str(&render_plain_table(&display, rows));
        out.push('\n');
    }

    let mut display = display_headers_for_text(&table.headers);
    if table.kind == "flat" && display.first().map(|h| h.as_str()) == Some("field") {
        display[0] = "metric".to_string();
    }
    out.push_str(&render_plain_table(&display, &table.rows));
    out
}

fn render_plain_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let cols = headers.len();
    let mut widths = vec![0usize; cols];

    for (i, h) in headers.iter().enumerate() {
        widths[i] = widths[i].max(h.len());
    }
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.len());
        }
    }

    let mut out = String::new();
    out.push_str("  ");
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{:>width$}", h, width = widths[i]));
    }
    out.push('\n');

    out.push_str("  ");
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&"-".repeat(*w));
    }
    out.push('\n');

    for row in rows {
        out.push_str("  ");
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&format!("{:>width$}", cell, width = widths[i]));
        }
        out.push('\n');
    }

    out
}

fn parse_ref_delta_header(header: &str) -> Option<&str> {
    header
        .strip_suffix(".Δ")
        .or_else(|| header.strip_prefix("Δ(").and_then(|h| h.strip_suffix(')')))
}

fn parse_ref_metric_delta_header(header: &str) -> Option<(&str, &str)> {
    if let Some((ref_name, metric)) = header.split_once(".Δ(") {
        if let Some(metric_name) = metric.strip_suffix(')') {
            return Some((ref_name, metric_name));
        }
    }

    header
        .strip_prefix("Δ(")
        .and_then(|h| h.strip_suffix(')'))
        .and_then(|inner| inner.split_once('.'))
}

fn table_to_json_values_for_kind(table: &MultiRefTable, refs: &[String]) -> serde_json::Value {
    if table.kind == "flat" {
        return serde_json::Value::Object(field_rows_to_nested_object(
            &table.headers,
            &table.rows,
            refs,
        ));
    }
    if table.kind == "histogram" {
        let kind = RowKeyKind::BinKey {
            split_range: table.bin_range,
        };
        return serde_json::Value::Array(rows_to_nested_json(
            &table.headers,
            &table.rows,
            refs,
            &kind,
        ));
    }
    if table.kind == "timeseries" {
        return serde_json::Value::Array(rows_to_nested_json(
            &table.headers,
            &table.rows,
            refs,
            &RowKeyKind::TimeKey,
        ));
    }
    serde_json::Value::Array(table_to_json_rows(table))
}

fn table_summary_to_json_for_kind(
    table: &MultiRefTable,
    refs: &[String],
    summary_headers: &[String],
    summary_rows: &[Vec<String>],
) -> serde_json::Value {
    if table.kind == "timeseries" {
        return serde_json::Value::Object(field_rows_to_nested_object(
            summary_headers,
            summary_rows,
            refs,
        ));
    }
    serde_json::Value::Array(rows_to_json(summary_headers, summary_rows))
}

/// What the first column of a row represents, and how non-first-column
/// headers map to refs. The three row-level kinds (flat, timeseries,
/// histogram) differ only in these two aspects.
enum RowKeyKind {
    /// First column is "field"; non-key headers are bare ref names.
    /// Used for flat values and timeseries summary.
    FieldKey,
    /// First column is a time label ("Δt"/"time"); non-key headers are
    /// "ref.col" or "ref.Δ(col)". Used for timeseries data rows.
    TimeKey,
    /// First column is "bin"; non-key headers are "ref.col" or "ref.Δ(col)".
    /// Used for histogram data rows.
    BinKey { split_range: bool },
}

/// Convert tabular rows into nested per-ref JSON objects.
///
/// This single function replaces the four former `*_rows_to_json_nested`
/// helpers whose bodies were structurally identical.
fn rows_to_nested_json(
    headers: &[String],
    rows: &[Vec<String>],
    refs: &[String],
    kind: &RowKeyKind,
) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|row| {
            let mut out = serde_json::Map::new();
            let mut per_ref: IndexMap<String, serde_json::Map<String, serde_json::Value>> = refs
                .iter()
                .map(|r| (r.clone(), serde_json::Map::new()))
                .collect();

            let first_col_key = row.first().cloned().unwrap_or_default();

            for (header, value) in headers.iter().zip(row.iter()) {
                // --- Handle the first column based on kind ---
                match kind {
                    RowKeyKind::FieldKey => {
                        if header == "field" {
                            continue;
                        }
                        // Bare delta: "ref.Δ"
                        if let Some(ref_name) = parse_ref_delta_header(header) {
                            if let Some(ref_obj) = per_ref.get_mut(ref_name) {
                                ref_obj.insert(
                                    format!("Δ({})", first_col_key),
                                    serde_json::Value::String(value.clone()),
                                );
                            }
                            continue;
                        }
                        // Bare ref name
                        if let Some(ref_obj) = per_ref.get_mut(header.as_str()) {
                            ref_obj.insert(
                                first_col_key.clone(),
                                serde_json::Value::String(value.clone()),
                            );
                        }
                        continue;
                    }
                    RowKeyKind::TimeKey => {
                        if header == "Δt" || header == "time" {
                            out.insert(
                                header.clone(),
                                serde_json::Value::String(value.clone()),
                            );
                            continue;
                        }
                    }
                    RowKeyKind::BinKey { split_range } => {
                        if header == "bin" {
                            if *split_range {
                                if let Some((start, end)) = value.split_once("..") {
                                    out.insert(
                                        "bin_start".to_string(),
                                        serde_json::Value::String(start.to_string()),
                                    );
                                    out.insert(
                                        "bin_end".to_string(),
                                        serde_json::Value::String(end.to_string()),
                                    );
                                } else {
                                    out.insert(
                                        "bin".to_string(),
                                        serde_json::Value::String(value.clone()),
                                    );
                                }
                            } else {
                                out.insert(
                                    "bin".to_string(),
                                    serde_json::Value::String(value.clone()),
                                );
                            }
                            continue;
                        }
                    }
                }

                // --- Shared: "ref.Δ(col)" headers ---
                if let Some((ref_name, metric_name)) = parse_ref_metric_delta_header(header) {
                    if let Some(ref_obj) = per_ref.get_mut(ref_name) {
                        ref_obj.insert(
                            format!("Δ({})", metric_name),
                            serde_json::Value::String(value.clone()),
                        );
                    }
                    continue;
                }

                // --- Shared: "ref.col" headers ---
                if let Some((ref_name, metric_name)) = header.split_once('.') {
                    if let Some(ref_obj) = per_ref.get_mut(ref_name) {
                        ref_obj.insert(
                            metric_name.to_string(),
                            serde_json::Value::String(value.clone()),
                        );
                    }
                }
            }

            for ref_name in refs {
                let ref_obj = per_ref.swap_remove(ref_name).unwrap_or_default();
                out.insert(ref_name.clone(), serde_json::Value::Object(ref_obj));
            }

            serde_json::Value::Object(out)
        })
        .collect()
}

/// Convert rows with FieldKey layout into a single per-ref object
/// (used for flat diffs and timeseries summaries where the output is
/// an object keyed by ref, not an array of rows).
fn field_rows_to_nested_object(
    headers: &[String],
    rows: &[Vec<String>],
    refs: &[String],
) -> serde_json::Map<String, serde_json::Value> {
    let arr = rows_to_nested_json(headers, rows, refs, &RowKeyKind::FieldKey);
    // Merge all row objects into a single per-ref map
    let mut out = serde_json::Map::new();
    let mut per_ref: IndexMap<String, serde_json::Map<String, serde_json::Value>> = refs
        .iter()
        .map(|r| (r.clone(), serde_json::Map::new()))
        .collect();

    for item in arr {
        if let serde_json::Value::Object(obj) = item {
            for ref_name in refs {
                if let Some(serde_json::Value::Object(ref_obj)) = obj.get(ref_name) {
                    if let Some(target) = per_ref.get_mut(ref_name) {
                        target.extend(ref_obj.iter().map(|(k, v)| (k.clone(), v.clone())));
                    }
                }
            }
        }
    }

    for ref_name in refs {
        let ref_obj = per_ref.swap_remove(ref_name).unwrap_or_default();
        out.insert(ref_name.clone(), serde_json::Value::Object(ref_obj));
    }

    out
}

fn table_to_json_rows(table: &MultiRefTable) -> Vec<serde_json::Value> {
    if table.bin_range {
        // Split the "bin" column ("start..end") into separate "bin_start"/"bin_end" keys.
        return table
            .rows
            .iter()
            .map(|row| {
                let mut obj = serde_json::Map::new();
                for (header, value) in table.headers.iter().zip(row.iter()) {
                    if header == "bin" {
                        if let Some((start, end)) = value.split_once("..") {
                            obj.insert(
                                "bin_start".to_string(),
                                serde_json::Value::String(start.to_string()),
                            );
                            obj.insert(
                                "bin_end".to_string(),
                                serde_json::Value::String(end.to_string()),
                            );
                        } else {
                            obj.insert("bin".to_string(), serde_json::Value::String(value.clone()));
                        }
                    } else {
                        obj.insert(header.clone(), serde_json::Value::String(value.clone()));
                    }
                }
                serde_json::Value::Object(obj)
            })
            .collect();
    }
    rows_to_json(&table.headers, &table.rows)
}

fn rows_to_json(headers: &[String], rows: &[Vec<String>]) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|row| {
            let mut obj = serde_json::Map::new();
            for (header, value) in headers.iter().zip(row.iter()) {
                obj.insert(header.clone(), serde_json::Value::String(value.clone()));
            }
            serde_json::Value::Object(obj)
        })
        .collect()
}

// ============================================================================
// Metric key enumeration
// ============================================================================

fn collect_metric_keys(
    base: &MetricsMap,
    targets: &[(String, MetricsMap)],
) -> Vec<(String, String)> {
    let mut keys = Vec::new();

    for (step, metrics) in base {
        for metric in metrics.keys() {
            let key = (step.clone(), metric.clone());
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }

    for (_, metrics_map) in targets {
        for (step, metrics) in metrics_map {
            for metric in metrics.keys() {
                let key = (step.clone(), metric.clone());
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
    }

    keys.sort();
    keys
}

// ============================================================================
// Per-ref snapshot helpers (for non-diff display and fallback rendering)
// ============================================================================

fn metric_snapshot_to_json(
    data: Option<&MetricContent>,
    label_filter: &[String],
) -> serde_json::Value {
    if let Some(data) = data {
        if let Some(parsed) = crate::metrics::parse_metric(data) {
            let parsed = crate::metrics::filter_parsed_metric(&parsed, label_filter);
            crate::metrics::parsed_metric_to_json(&parsed)
        } else {
            serde_json::json!({"kind": "text", "content": data.content})
        }
    } else {
        serde_json::json!({"kind": "missing"})
    }
}

fn metric_snapshot_to_markdown(
    data: Option<&MetricContent>,
    label_filter: &[String],
    opts: &DiffOpts,
) -> String {
    if let Some(data) = data {
        if let Some(parsed) = crate::metrics::parse_metric(data) {
            let parsed = crate::metrics::filter_parsed_metric(&parsed, label_filter);
            crate::metrics::format_parsed_metric_markdown(
                &parsed,
                opts.points,
                opts.show_all,
                opts.show_timestamps,
            )
        } else {
            let mut block = String::new();
            block.push_str("```\n");
            block.push_str(&data.content);
            if !data.content.ends_with('\n') {
                block.push('\n');
            }
            block.push_str("```\n");
            block
        }
    } else {
        "_missing_".to_string()
    }
}

fn metric_snapshot_to_plain(
    data: Option<&MetricContent>,
    label_filter: &[String],
    opts: &DiffOpts,
) -> String {
    if let Some(data) = data {
        if let Some(parsed) = crate::metrics::parse_metric(data) {
            let parsed = crate::metrics::filter_parsed_metric(&parsed, label_filter);
            match parsed {
                ParsedMetric::Flat(metrics) => metrics
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect::<Vec<String>>()
                    .join("\n"),
                _ => crate::metrics::format_parsed_metric_with_options(
                    "",
                    "",
                    &parsed,
                    opts.points,
                    opts.show_all,
                    opts.show_timestamps,
                )
                .lines()
                .map(|line| line.trim().to_string())
                .collect::<Vec<String>>()
                .join("\n"),
            }
        } else {
            data.content.trim_end().to_string()
        }
    } else {
        "∅".to_string()
    }
}

// ============================================================================
// CLI helpers
// ============================================================================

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
            let output =
                serde_json::json!({"steps": serde_json::Value::Object(json_steps.clone())});
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
        OutputMode::Yaml => {
            let output =
                serde_json::json!({"steps": serde_json::Value::Object(json_steps.clone())});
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

fn display_ref_label(git_ref: &str) -> String {
    if git_ref == "(working)" {
        "working".to_string()
    } else {
        git_ref.to_string()
    }
}

fn resolve_diff_refs(base_dir: &Path, refs: &[String]) -> Result<(String, Vec<String>)> {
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

fn load_and_filter_metrics(
    base_dir: &Path,
    git_ref: &str,
    config_abs: &Path,
    steps_only: &[String],
    selector_step: Option<&str>,
    selector_metric: Option<&str>,
) -> MetricsMap {
    let all = read_metrics_from_ref(base_dir, git_ref, config_abs);
    filter_metrics_map(
        filter_by_steps(all, steps_only),
        selector_step,
        selector_metric,
    )
}

fn filter_by_steps(metrics: MetricsMap, steps_only: &[String]) -> MetricsMap {
    if steps_only.is_empty() {
        metrics
    } else {
        metrics
            .into_iter()
            .filter(|(name, _)| steps_only.contains(name))
            .collect()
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
