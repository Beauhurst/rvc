//! Diff formatting and computation for metrics.

use super::format::{
    format_human_timestamp, format_parsed_metric_with_options, format_timedelta,
    metric_value_to_json, parse_timestamp, truncate,
};
use super::types::*;
use indexmap::IndexMap;

// ============================================================================
// Shared diff data structures
// ============================================================================

/// Metadata computed for a timeseries diff (shared across all output formats).
struct TimeseriesDiffMeta {
    base_start: String,
    curr_start: String,
    base_end: String,
    curr_end: String,
    base_duration: String,
    curr_duration: String,
    start_delta: String,
    end_delta: String,
    duration_delta: String,
    base_points: usize,
    curr_points: usize,
    points_delta: i64,
    columns: Vec<String>,
}

/// A single row in a diff table (base value, current value, delta per column).
struct DiffRow {
    time_label: String,
    cells: Vec<DiffCell>,
}

struct DiffCell {
    base: String,
    current: String,
    delta: String,
    base_value: Option<MetricValue>,
    current_value: Option<MetricValue>,
}

fn build_timeseries_diff_meta(base: &Timeseries, current: &Timeseries) -> TimeseriesDiffMeta {
    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => String::new(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => String::new(),
    };
    let start_delta = match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => String::new(),
    };
    let end_delta = match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => String::new(),
    };
    let duration_delta = match (
        parse_timestamp(base_end).and_then(|e| parse_timestamp(base_start).map(|s| e - s)),
        parse_timestamp(curr_end).and_then(|e| parse_timestamp(curr_start).map(|s| e - s)),
    ) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => String::new(),
    };

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    TimeseriesDiffMeta {
        base_start: format_human_timestamp(base_start),
        curr_start: format_human_timestamp(curr_start),
        base_end: format_human_timestamp(base_end),
        curr_end: format_human_timestamp(curr_end),
        base_duration,
        curr_duration,
        start_delta,
        end_delta,
        duration_delta,
        base_points: base.points.len(),
        curr_points: current.points.len(),
        points_delta: current.points.len() as i64 - base.points.len() as i64,
        columns,
    }
}

fn build_diff_rows(
    base: &Timeseries,
    current: &Timeseries,
    columns: &[String],
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Vec<DiffRow> {
    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);
    samples
        .into_iter()
        .map(|(time_label, base_point, curr_point)| {
            let cells = columns
                .iter()
                .map(|col| {
                    let base_val = base_point.and_then(|p| p.values.get(col));
                    let curr_val = curr_point.and_then(|p| p.values.get(col));
                    let base_str = base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
                    let curr_str = curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
                    let delta = match (base_val, curr_val) {
                        (Some(bv), Some(cv)) => compute_delta(bv, cv),
                        _ => String::new(),
                    };
                    DiffCell {
                        base: base_str,
                        current: curr_str,
                        delta,
                        base_value: base_val.cloned(),
                        current_value: curr_val.cloned(),
                    }
                })
                .collect();
            DiffRow { time_label, cells }
        })
        .collect()
}

// ============================================================================
// Timeseries diff — plain text
// ============================================================================

fn format_timeseries_diff(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let meta = build_timeseries_diff_meta(base, current);
    let rows = build_diff_rows(base, current, &meta.columns, points, show_all, show_timestamps);

    let mut out = String::new();

    out.push_str(&format!(
        "start: {} → {} ({})\n", meta.base_start, meta.curr_start, meta.start_delta
    ));
    out.push_str(&format!(
        "end: {} → {} ({})\n", meta.base_end, meta.curr_end, meta.end_delta
    ));
    out.push_str(&format!(
        "duration: {} → {} ({})\n", meta.base_duration, meta.curr_duration, meta.duration_delta
    ));
    out.push_str(&format!(
        "points: {} → {} ({:+})\n", meta.base_points, meta.curr_points, meta.points_delta
    ));

    let time_label = if show_timestamps { "time" } else { "Δt" };
    out.push_str(&format!("{:>10}", time_label));
    for col in &meta.columns {
        out.push(' ');
        out.push_str(&format!(
            "{:>12} {:>12} {:>10}",
            truncate(&format!("base.{}", col), 12),
            truncate(&format!("curr.{}", col), 12),
            "Δ"
        ));
    }
    out.push('\n');

    out.push_str(&format!("{:->10}", ""));
    for _ in &meta.columns {
        out.push(' ');
        out.push_str(&format!("{:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    for row in &rows {
        out.push_str(&format!("{:>10}", truncate(&row.time_label, 10)));
        for cell in &row.cells {
            out.push(' ');
            out.push_str(&format!(
                "{:>12} {:>12} {:>10}",
                truncate(&cell.base, 12),
                truncate(&cell.current, 12),
                truncate(&cell.delta, 10)
            ));
        }
        out.push('\n');
    }

    out
}

// ============================================================================
// Timeseries diff — markdown
// ============================================================================

/// Format a timeseries diff as markdown, including metadata and sampled rows.
pub fn format_timeseries_diff_markdown(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let meta = build_timeseries_diff_meta(base, current);
    let rows = build_diff_rows(base, current, &meta.columns, points, show_all, show_timestamps);

    let mut header_builder = tabled::builder::Builder::default();
    header_builder.push_record(["field", "base", "current", "Δ"]);
    header_builder.push_record(["start", &meta.base_start, &meta.curr_start, &meta.start_delta]);
    header_builder.push_record(["end", &meta.base_end, &meta.curr_end, &meta.end_delta]);
    header_builder.push_record(["duration", &meta.base_duration, &meta.curr_duration, &meta.duration_delta]);
    header_builder.push_record([
        "points",
        &meta.base_points.to_string(),
        &meta.curr_points.to_string(),
        &meta.points_delta.to_string(),
    ]);
    let header_table = header_builder
        .build()
        .with(tabled::settings::Style::markdown())
        .to_string();

    let time_label = if show_timestamps { "time" } else { "Δt" };
    let mut headers = vec![time_label.to_string()];
    for col in &meta.columns {
        headers.push(format!("base.{}", col));
        headers.push(format!("curr.{}", col));
        headers.push("Δ".to_string());
    }

    let mut builder = tabled::builder::Builder::default();
    builder.push_record(headers);
    for row in &rows {
        let mut record = vec![row.time_label.clone()];
        for cell in &row.cells {
            record.push(cell.base.clone());
            record.push(cell.current.clone());
            record.push(cell.delta.clone());
        }
        builder.push_record(record);
    }
    let table = builder
        .build()
        .with(tabled::settings::Style::markdown())
        .to_string();

    format!("{}\n\n{}", header_table, table)
}

// ============================================================================
// Timeseries diff — JSON
// ============================================================================

/// Convert a timeseries diff into structured JSON output.
pub fn timeseries_diff_to_json(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> serde_json::Value {
    let meta = build_timeseries_diff_meta(base, current);
    let rows = build_diff_rows(base, current, &meta.columns, points, show_all, show_timestamps);

    let base_meta = serde_json::json!({
        "points": meta.base_points,
        "start": meta.base_start,
        "end": meta.base_end,
        "duration": meta.base_duration,
    });
    let current_meta = serde_json::json!({
        "points": meta.curr_points,
        "start": meta.curr_start,
        "end": meta.curr_end,
        "duration": meta.curr_duration,
    });
    let delta_meta = serde_json::json!({
        "points": meta.points_delta,
        "start": meta.start_delta,
        "end": meta.end_delta,
        "duration": meta.duration_delta,
    });

    let sample_values: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let mut entry = serde_json::Map::new();
            entry.insert("time".to_string(), serde_json::Value::String(row.time_label.clone()));

            let mut base_vals = serde_json::Map::new();
            let mut curr_vals = serde_json::Map::new();
            let mut delta_vals = serde_json::Map::new();

            for (col, cell) in meta.columns.iter().zip(&row.cells) {
                base_vals.insert(
                    col.clone(),
                    cell.base_value.as_ref().map(metric_value_to_json).unwrap_or(serde_json::Value::Null),
                );
                curr_vals.insert(
                    col.clone(),
                    cell.current_value.as_ref().map(metric_value_to_json).unwrap_or(serde_json::Value::Null),
                );
                delta_vals.insert(col.clone(), serde_json::Value::String(cell.delta.clone()));
            }

            entry.insert("base".to_string(), serde_json::Value::Object(base_vals));
            entry.insert("current".to_string(), serde_json::Value::Object(curr_vals));
            entry.insert("delta_values".to_string(), serde_json::Value::Object(delta_vals));
            serde_json::Value::Object(entry)
        })
        .collect();

    serde_json::json!({
        "kind": "timeseries",
        "base": base_meta,
        "current": current_meta,
        "delta": delta_meta,
        "samples": sample_values
    })
}

// ============================================================================
// Histogram diff
// ============================================================================

fn collect_histogram_layout(base: &Histogram, current: &Histogram) -> (Vec<String>, Vec<String>) {
    let mut columns: Vec<String> = base
        .bins.iter().chain(current.bins.iter())
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    let mut bin_labels: Vec<String> = Vec::new();
    for bin in base.bins.iter().chain(current.bins.iter()) {
        if !bin_labels.contains(&bin.label) {
            bin_labels.push(bin.label.clone());
        }
    }

    (columns, bin_labels)
}

fn build_histogram_diff_rows(
    base: &Histogram,
    current: &Histogram,
    columns: &[String],
    bin_labels: &[String],
) -> Vec<DiffRow> {
    let base_map: std::collections::HashMap<&str, &HistogramBin> =
        base.bins.iter().map(|b| (b.label.as_str(), b)).collect();
    let curr_map: std::collections::HashMap<&str, &HistogramBin> =
        current.bins.iter().map(|b| (b.label.as_str(), b)).collect();

    bin_labels
        .iter()
        .map(|label| {
            let base_bin = base_map.get(label.as_str());
            let curr_bin = curr_map.get(label.as_str());
            let cells = columns
                .iter()
                .map(|col| {
                    let base_val = base_bin.and_then(|b| b.values.get(col));
                    let curr_val = curr_bin.and_then(|b| b.values.get(col));
                    DiffCell {
                        base: base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string()),
                        current: curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string()),
                        delta: match (base_val, curr_val) {
                            (Some(bv), Some(cv)) => compute_delta(bv, cv),
                            _ => String::new(),
                        },
                        base_value: base_val.cloned(),
                        current_value: curr_val.cloned(),
                    }
                })
                .collect();
            DiffRow { time_label: label.clone(), cells }
        })
        .collect()
}

fn format_histogram_diff(base: &Histogram, current: &Histogram) -> String {
    let (columns, bin_labels) = collect_histogram_layout(base, current);
    let rows = build_histogram_diff_rows(base, current, &columns, &bin_labels);

    let mut out = String::new();

    out.push_str(&format!("  {:>12}", "bin"));
    for col in &columns {
        out.push_str(&format!(
            " {:>12} {:>12} {:>10}",
            truncate(&format!("base.{}", col), 12),
            truncate(&format!("curr.{}", col), 12),
            "Δ"
        ));
    }
    out.push('\n');

    out.push_str(&format!("  {:->12}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    for row in &rows {
        out.push_str(&format!("  {:>12}", truncate(&row.time_label, 12)));
        for cell in &row.cells {
            out.push_str(&format!(
                " {:>12} {:>12} {:>10}",
                truncate(&cell.base, 12),
                truncate(&cell.current, 12),
                truncate(&cell.delta, 10)
            ));
        }
        out.push('\n');
    }

    out
}

/// Format a histogram diff as a markdown table.
pub fn format_histogram_diff_markdown(base: &Histogram, current: &Histogram) -> String {
    let (columns, bin_labels) = collect_histogram_layout(base, current);
    let rows = build_histogram_diff_rows(base, current, &columns, &bin_labels);

    let mut builder = tabled::builder::Builder::default();

    let mut header = vec!["bin".to_string()];
    for col in &columns {
        header.push(format!("base.{}", col));
        header.push(format!("curr.{}", col));
        header.push("Δ".to_string());
    }
    builder.push_record(header);

    for row in &rows {
        let mut record = vec![row.time_label.clone()];
        for cell in &row.cells {
            record.push(cell.base.clone());
            record.push(cell.current.clone());
            record.push(cell.delta.clone());
        }
        builder.push_record(record);
    }

    builder.build().with(tabled::settings::Style::markdown()).to_string()
}

// ============================================================================
// Flat diff
// ============================================================================

fn format_flat_compare(base: &FlatMetrics, current: &FlatMetrics) -> String {
    let mut out = String::new();

    let mut all_keys: Vec<&String> = base.keys().chain(current.keys()).collect();
    all_keys.sort();
    all_keys.dedup();

    for key in all_keys {
        let b = base.get(key);
        let c = current.get(key);

        let base_str = b.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
        let curr_str = c.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());

        if b == c {
            out.push_str(&format!("  {}: {}\n", key, curr_str));
        } else {
            let delta = match (b, c) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };
            out.push_str(&format!("  {}: {} → {} {}\n", key, base_str, curr_str, delta));
        }
    }

    out
}

// ============================================================================
// Flat diff — markdown
// ============================================================================

/// Format a flat diff as a markdown table.
pub fn format_flat_diff_markdown(base: &FlatMetrics, current: &FlatMetrics) -> String {
    let mut builder = tabled::builder::Builder::default();
    builder.push_record(["metric", "base", "current", "Δ"]);

    let mut keys: Vec<&String> = base.keys().chain(current.keys()).collect();
    keys.sort();
    keys.dedup();

    for key in keys {
        let base_v = base.get(key).map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
        let curr_v = current.get(key).map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
        let delta = match (base.get(key), current.get(key)) {
            (Some(bv), Some(cv)) => compute_delta(bv, cv),
            _ => String::new(),
        };
        builder.push_record([key.as_str(), base_v.as_str(), curr_v.as_str(), delta.as_str()]);
    }

    builder.build().with(tabled::settings::Style::markdown()).to_string()
}

// ============================================================================
// Per-metric-pair diff dispatchers (markdown + JSON)
// ============================================================================

/// Options controlling diff rendering.
pub struct DiffOpts {
    pub points: usize,
    pub show_all: bool,
    pub show_timestamps: bool,
}

/// Render the diff of a single metric pair as markdown.
/// `base_parsed`/`curr_parsed` are the parsed+filtered metrics (or None if missing/unparseable).
/// `base_raw`/`curr_raw` are the raw content strings for the fallback case.
pub fn format_metric_pair_diff_markdown(
    base_parsed: Option<ParsedMetric>,
    curr_parsed: Option<ParsedMetric>,
    base_raw: Option<&str>,
    curr_raw: Option<&str>,
    opts: &DiffOpts,
) -> String {
    match (base_parsed, curr_parsed) {
        (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Timeseries(ct))) => {
            let override_points = bt.points.len().max(ct.points.len());
            format_timeseries_diff_markdown(&bt, &ct, override_points, opts.show_all, opts.show_timestamps)
        }
        (Some(ParsedMetric::Histogram(bh)), Some(ParsedMetric::Histogram(ch))) => {
            format_histogram_diff_markdown(&bh, &ch)
        }
        (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Flat(cf))) => {
            format_flat_diff_markdown(&bf, &cf)
        }
        (None, Some(ParsedMetric::Histogram(ch))) => {
            format_histogram_diff_markdown(&Histogram { bins: vec![] }, &ch)
        }
        (Some(ParsedMetric::Histogram(bh)), None) => {
            format_histogram_diff_markdown(&bh, &Histogram { bins: vec![] })
        }
        (base_opt, curr_opt) => {
            // For one-sided or mismatched types, show each side individually.
            // If neither side parsed, fall back to raw text.
            if base_opt.is_none() && curr_opt.is_none() {
                return format_raw_text_diff_markdown(base_raw, curr_raw);
            }
            let mut out = String::new();
            if let Some(parsed) = base_opt.or(curr_opt) {
                out.push_str(&super::format::format_parsed_metric_markdown(
                    &parsed, opts.points, opts.show_all, opts.show_timestamps,
                ));
            }
            out
        }
    }
}

fn format_raw_text_diff_markdown(base_raw: Option<&str>, curr_raw: Option<&str>) -> String {
    let mut block = String::new();
    block.push_str("#### base\n\n```\n");
    if let Some(b) = base_raw {
        block.push_str(b);
        if !b.ends_with('\n') {
            block.push('\n');
        }
    }
    block.push_str("```\n\n#### current\n\n```\n");
    if let Some(c) = curr_raw {
        block.push_str(c);
        if !c.ends_with('\n') {
            block.push('\n');
        }
    }
    block.push_str("```\n");
    block
}

/// Render the diff of a single metric pair as a JSON value.
pub fn metric_pair_diff_to_json(
    base_parsed: Option<ParsedMetric>,
    curr_parsed: Option<ParsedMetric>,
    opts: &DiffOpts,
) -> serde_json::Value {
    match (base_parsed, curr_parsed) {
        (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Timeseries(ct))) => {
            let override_points = bt.points.len().max(ct.points.len());
            timeseries_diff_to_json(&bt, &ct, override_points, opts.show_all, false)
        }
        (Some(ParsedMetric::Histogram(bh)), Some(ParsedMetric::Histogram(ch))) => {
            histogram_diff_to_json(&bh, &ch)
        }
        (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Flat(cf))) => {
            flat_diff_to_json(&bf, &cf)
        }
        (Some(ParsedMetric::Flat(bf)), None) => {
            flat_diff_to_json(&bf, &FlatMetrics::new())
        }
        (None, Some(ParsedMetric::Flat(cf))) => {
            flat_diff_to_json(&FlatMetrics::new(), &cf)
        }
        (Some(base), None) => serde_json::json!({
            "base": super::format::parsed_metric_to_json(&base, opts.points, opts.show_all),
            "current": {"kind": "missing"}
        }),
        (None, Some(curr)) => serde_json::json!({
            "base": {"kind": "missing"},
            "current": super::format::parsed_metric_to_json(&curr, opts.points, opts.show_all)
        }),
        (Some(base), Some(curr)) => serde_json::json!({
            "base": super::format::parsed_metric_to_json(&base, opts.points, opts.show_all),
            "current": super::format::parsed_metric_to_json(&curr, opts.points, opts.show_all)
        }),
        (None, None) => serde_json::json!({"kind": "missing"}),
    }
}

fn flat_diff_to_json(base: &FlatMetrics, current: &FlatMetrics) -> serde_json::Value {
    let mut values = serde_json::Map::new();
    let mut keys: Vec<&String> = base.keys().chain(current.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let base_v = base.get(key).map(|v| serde_json::json!(v.to_string())).unwrap_or(serde_json::Value::Null);
        let curr_v = current.get(key).map(|v| serde_json::json!(v.to_string())).unwrap_or(serde_json::Value::Null);
        values.insert(key.clone(), serde_json::json!({"base": base_v, "current": curr_v}));
    }
    serde_json::json!({"kind": "flat", "values": serde_json::Value::Object(values)})
}

fn histogram_diff_to_json(base: &Histogram, current: &Histogram) -> serde_json::Value {
    let mut bins = serde_json::Map::new();
    let mut bin_labels: Vec<String> = base.bins.iter().map(|b| b.label.clone()).collect();
    for b in &current.bins {
        if !bin_labels.contains(&b.label) {
            bin_labels.push(b.label.clone());
        }
    }
    bin_labels.sort();
    for label in bin_labels {
        let base_bin = base.bins.iter().find(|b| b.label == label);
        let curr_bin = current.bins.iter().find(|b| b.label == label);
        let mut kv = serde_json::Map::new();
        let mut keys: Vec<String> = base_bin
            .into_iter().flat_map(|b| b.values.keys().cloned())
            .chain(curr_bin.into_iter().flat_map(|b| b.values.keys().cloned()))
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let base_v = base_bin.and_then(|b| b.values.get(&key)).map(|v| v.to_string()).unwrap_or_default();
            let curr_v = curr_bin.and_then(|b| b.values.get(&key)).map(|v| v.to_string()).unwrap_or_default();
            kv.insert(key, serde_json::json!({"base": base_v, "current": curr_v}));
        }
        bins.insert(label, serde_json::Value::Object(kv));
    }
    serde_json::json!({"kind": "histogram", "bins": serde_json::Value::Object(bins)})
}

// ============================================================================
// Top-level format_diff (plain text)
// ============================================================================

/// Format a diff between two sets of metrics (plain text output).
pub fn format_diff(
    base_label: &str,
    current_label: &str,
    base: &IndexMap<String, IndexMap<String, MetricContent>>,
    current: &IndexMap<String, IndexMap<String, MetricContent>>,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
    label_filter: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("Comparing {} → {}\n\n", base_label, current_label));

    let mut all_keys: Vec<(String, String)> = Vec::new();
    for (step, metrics) in base.iter().chain(current.iter()) {
        for metric in metrics.keys() {
            let key = (step.clone(), metric.clone());
            if !all_keys.contains(&key) {
                all_keys.push(key);
            }
        }
    }

    for (step, metric) in all_keys {
        let base_data = base.get(&step).and_then(|m| m.get(&metric));
        let curr_data = current.get(&step).and_then(|m| m.get(&metric));

        let title = if label_filter.is_empty() {
            format!("{}:{}", step, metric)
        } else {
            format!("{}:{}:{}", step, metric, label_filter.join(":"))
        };
        out.push_str(&format!("{}\n", title));

        match (base_data, curr_data) {
            (None, None) => {}
            (base_opt, curr_opt) => {
                let base_parsed = base_opt
                    .and_then(super::parse::parse_metric)
                    .map(|p| super::format::filter_parsed_metric(&p, label_filter));
                let curr_parsed = curr_opt
                    .and_then(super::parse::parse_metric)
                    .map(|p| super::format::filter_parsed_metric(&p, label_filter));

                match (base_parsed, curr_parsed) {
                    (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Flat(cf))) => {
                        out.push_str(&format_flat_compare(&bf, &cf));
                    }
                    (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Timeseries(ct))) => {
                        let diff = format_timeseries_diff(&bt, &ct, points, show_all, show_timestamps);
                        for line in diff.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("  {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Timeseries(ct))) => {
                        out.push_str("  base (flat):\n");
                        out.push_str(&format_flat_compare(&bf, &FlatMetrics::new()));
                        out.push_str("  current (timeseries):\n");
                        let curr_summary = format_parsed_metric_with_options(
                            "", "", &ParsedMetric::Timeseries(ct), points, show_all, show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Flat(cf))) => {
                        out.push_str("  base (timeseries):\n");
                        let base_summary = format_parsed_metric_with_options(
                            "", "", &ParsedMetric::Timeseries(bt), points, show_all, show_timestamps,
                        );
                        for line in base_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                        out.push_str("  current (flat):\n");
                        out.push_str(&format_flat_compare(&FlatMetrics::new(), &cf));
                    }
                    (None, Some(ParsedMetric::Flat(cf))) => {
                        out.push_str(&format_flat_compare(&FlatMetrics::new(), &cf));
                    }
                    (Some(ParsedMetric::Flat(bf)), None) => {
                        out.push_str(&format_flat_compare(&bf, &FlatMetrics::new()));
                    }
                    (None, Some(ParsedMetric::Timeseries(ct))) => {
                        out.push_str("  current:\n");
                        let curr_summary = format_parsed_metric_with_options(
                            "", "", &ParsedMetric::Timeseries(ct), points, show_all, show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), None) => {
                        out.push_str("  base:\n");
                        let base_summary = format_parsed_metric_with_options(
                            "", "", &ParsedMetric::Timeseries(bt), points, show_all, show_timestamps,
                        );
                        for line in base_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Histogram(bh)), Some(ParsedMetric::Histogram(ch))) => {
                        out.push_str(&format_histogram_diff(&bh, &ch));
                    }
                    (None, Some(ParsedMetric::Histogram(ch))) => {
                        out.push_str(&format_histogram_diff(&Histogram { bins: vec![] }, &ch));
                    }
                    (Some(ParsedMetric::Histogram(bh)), None) => {
                        out.push_str(&format_histogram_diff(&bh, &Histogram { bins: vec![] }));
                    }
                    _ => {
                        let base_content = base_opt.map(|b| b.content.as_str()).unwrap_or("");
                        let curr_content = curr_opt.map(|c| c.content.as_str()).unwrap_or("");
                        if base_content != curr_content {
                            out.push_str(&format!("  base: {}\n", base_content.trim()));
                            out.push_str(&format!("  current: {}\n", curr_content.trim()));
                        } else {
                            out.push_str("  (unchanged)\n");
                        }
                    }
                }
            }
        }
    }

    out
}

// ============================================================================
// Resampling
// ============================================================================

fn build_resampled_pairs<'a>(
    base: &'a Timeseries,
    current: &'a Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Vec<(String, Option<&'a TimeseriesPoint>, Option<&'a TimeseriesPoint>)> {
    let base_len = base.points.len();
    let curr_len = current.points.len();

    if base_len == 0 && curr_len == 0 {
        return vec![];
    }

    let sample_count = if show_all {
        base_len.max(curr_len)
    } else {
        points.max(2)
    };

    let base_times: Vec<Option<i128>> = base.points.iter().map(|p| parse_timestamp(&p.timestamp)).collect();
    let curr_times: Vec<Option<i128>> = current.points.iter().map(|p| parse_timestamp(&p.timestamp)).collect();

    let base_time_range = range_from_times(&base_times);
    let curr_time_range = range_from_times(&curr_times);

    let duration_base = base_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_curr = curr_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_max = duration_base.max(duration_curr);

    let mut out = Vec::new();

    for i in 0..sample_count {
        let frac = if sample_count <= 1 { 0.0 } else { i as f64 / (sample_count - 1) as f64 };
        let delta = if duration_max > 0 { (duration_max as f64 * frac) as i128 } else { 0 };

        let base_point = resample_point_by_delta(base, &base_times, delta, duration_base);
        let curr_point = resample_point_by_delta(current, &curr_times, delta, duration_curr);

        let delta_display = if show_timestamps {
            base_point.or(curr_point).map(|p| format_human_timestamp(&p.timestamp)).unwrap_or_default()
        } else if duration_max > 0 {
            format_timedelta(delta)
        } else {
            format!("+{}pt", i)
        };

        out.push((delta_display, base_point, curr_point));
    }

    out
}

fn range_from_times(times: &[Option<i128>]) -> Option<(i128, i128)> {
    let mut min = None;
    let mut max = None;
    for t in times.iter().flatten() {
        min = Some(min.map(|m: i128| m.min(*t)).unwrap_or(*t));
        max = Some(max.map(|m: i128| m.max(*t)).unwrap_or(*t));
    }
    match (min, max) {
        (Some(s), Some(e)) => Some((s, e)),
        _ => None,
    }
}

fn resample_point_by_delta<'a>(
    ts: &'a Timeseries,
    times: &[Option<i128>],
    delta: i128,
    duration: i128,
) -> Option<&'a TimeseriesPoint> {
    if ts.points.is_empty() {
        return None;
    }

    if duration > 0 && delta > duration {
        return None;
    }

    if duration > 0 {
        let start = times.iter().flatten().next().copied()?;
        let end = start + duration;
        let target = (start + delta).min(end);
        let mut best_idx = None;
        let mut best_diff = i128::MAX;
        for (idx, t) in times.iter().enumerate() {
            if let Some(t) = t {
                let diff = (*t - target).abs();
                if diff < best_diff {
                    best_diff = diff;
                    best_idx = Some(idx);
                }
            }
        }
        if let Some(idx) = best_idx {
            return ts.points.get(idx);
        }
    }

    let idx = if duration > 0 {
        ((ts.points.len() - 1) as f64 * (delta as f64 / duration as f64)).round() as usize
    } else {
        ts.points.len().saturating_sub(1)
    };
    ts.points.get(idx)
}

// ============================================================================
// Delta computation
// ============================================================================

/// Compute a textual delta between two metric values.
pub fn compute_delta(base: &MetricValue, current: &MetricValue) -> String {
    match (base, current) {
        (MetricValue::Int(b), MetricValue::Int(c)) => format!("{:+}", c - b),
        (MetricValue::Float(b), MetricValue::Float(c)) => format!("{:+.4}", c - b),
        (MetricValue::Int(b), MetricValue::Float(c)) => format!("{:+.4}", c - *b as f64),
        (MetricValue::Float(b), MetricValue::Int(c)) => format!("{:+.4}", *c as f64 - b),
        _ => String::new(),
    }
}
