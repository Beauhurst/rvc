//! Formatting and serialization for metrics.

use super::types::*;
use indexmap::IndexMap;
use tabled::builder::Builder;
use tabled::settings::Style;

/// Format metrics for display (raw content).
pub fn format_metric(step_name: &str, metric_name: &str, data: &MetricContent) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{} ({})\n", step_name, metric_name, format_name(data.format)));

    for line in data.content.lines() {
        out.push_str(&format!("  {}\n", line));
    }

    out
}

/// Format parsed metrics (flat or timeseries).
pub fn format_parsed_metric(step_name: &str, metric_name: &str, parsed: &ParsedMetric) -> String {
    format_parsed_metric_with_options(step_name, metric_name, parsed, 12, false, false)
}

/// Format parsed metrics with options.
pub fn format_parsed_metric_with_options(
    step_name: &str,
    metric_name: &str,
    parsed: &ParsedMetric,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    match parsed {
        ParsedMetric::Flat(metrics) => format_flat_metrics(step_name, metric_name, metrics),
        ParsedMetric::Timeseries(ts) => format_timeseries_with_options(
            step_name,
            metric_name,
            ts,
            points,
            show_all,
            show_timestamps,
        ),
        ParsedMetric::Histogram(hist) => format_histogram(step_name, metric_name, hist),
    }
}

fn format_histogram(step_name: &str, metric_name: &str, hist: &Histogram) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{} (histogram)\n", step_name, metric_name));
    if hist.bins.is_empty() {
        out.push_str("  (empty)\n");
        return out;
    }

    let mut columns: Vec<String> = hist
        .bins
        .iter()
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    let mut builder = Builder::default();
    let mut header = vec!["bin".to_string()];
    header.extend(columns.clone());
    builder.push_record(header);

    for bin in &hist.bins {
        let mut row = vec![bin.label.clone()];
        for col in &columns {
            row.push(bin.values.get(col).map(|v| v.to_string()).unwrap_or_default());
        }
        builder.push_record(row);
    }

    let table = builder.build().with(Style::blank()).to_string();
    for line in table.lines() {
        out.push_str(&format!("  {}\n", line));
    }

    out
}

/// Format parsed metrics as markdown.
pub fn format_parsed_metric_markdown(
    parsed: &ParsedMetric,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    match parsed {
        ParsedMetric::Flat(metrics) => flat_metrics_markdown(metrics),
        ParsedMetric::Timeseries(ts) => timeseries_markdown(ts, points, show_all, show_timestamps),
        ParsedMetric::Histogram(hist) => histogram_markdown(hist),
    }
}

/// Format a histogram diff as a markdown table.
pub fn format_histogram_diff_markdown(base: &Histogram, current: &Histogram) -> String {
    let mut columns: Vec<String> = base
        .bins
        .iter()
        .chain(current.bins.iter())
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    let mut bin_labels: Vec<String> = Vec::new();
    for bin in &base.bins {
        if !bin_labels.contains(&bin.label) {
            bin_labels.push(bin.label.clone());
        }
    }
    for bin in &current.bins {
        if !bin_labels.contains(&bin.label) {
            bin_labels.push(bin.label.clone());
        }
    }

    let base_map: std::collections::HashMap<&str, &HistogramBin> =
        base.bins.iter().map(|b| (b.label.as_str(), b)).collect();
    let curr_map: std::collections::HashMap<&str, &HistogramBin> =
        current.bins.iter().map(|b| (b.label.as_str(), b)).collect();

    let mut builder = Builder::default();

    let mut header = vec!["bin".to_string()];
    for col in &columns {
        header.push(format!("base.{}", col));
        header.push(format!("curr.{}", col));
        header.push("Δ".to_string());
    }
    builder.push_record(header);

    for label in &bin_labels {
        let base_bin = base_map.get(label.as_str());
        let curr_bin = curr_map.get(label.as_str());

        let mut row = vec![label.clone()];
        for col in &columns {
            let base_val = base_bin.and_then(|b| b.values.get(col));
            let curr_val = curr_bin.and_then(|b| b.values.get(col));

            let base_str = base_val
                .map(|v| v.to_string())
                .unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val
                .map(|v| v.to_string())
                .unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => super::diff::compute_delta(bv, cv),
                _ => String::new(),
            };

            row.push(base_str);
            row.push(curr_str);
            row.push(delta);
        }
        builder.push_record(row);
    }

    builder.build().with(Style::markdown()).to_string()
}

fn histogram_markdown(hist: &Histogram) -> String {
    let mut columns: Vec<String> = hist
        .bins
        .iter()
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    let mut builder = Builder::default();
    let mut header = vec!["bin".to_string()];
    header.extend(columns.clone());
    builder.push_record(header);

    for bin in &hist.bins {
        let mut row = vec![bin.label.clone()];
        for col in &columns {
            row.push(bin.values.get(col).map(|v| v.to_string()).unwrap_or_default());
        }
        builder.push_record(row);
    }

    builder.build().with(Style::markdown()).to_string()
}

fn flat_metrics_markdown(metrics: &FlatMetrics) -> String {
    let mut builder = Builder::default();
    builder.push_record(["metric", "value"]);
    for (k, v) in metrics {
        builder.push_record([k.as_str(), v.to_string().as_str()]);
    }
    builder.build().with(Style::markdown()).to_string()
}

fn timeseries_markdown(
    ts: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let start_ts = ts.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let end_ts = ts.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let duration = match (parse_timestamp(start_ts), parse_timestamp(end_ts)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };

    let mut header_builder = Builder::default();
    header_builder.push_record(["field", "value"]);
    header_builder.push_record(["points", ts.points.len().to_string().as_str()]);
    header_builder.push_record(["start", format_human_timestamp(start_ts).as_str()]);
    header_builder.push_record(["end", format_human_timestamp(end_ts).as_str()]);
    header_builder.push_record(["duration", duration.as_str()]);
    let header_table = header_builder.build().with(Style::markdown()).to_string();

    let (headers, rows) = timeseries_rows(ts, points, show_all, show_timestamps);
    let mut builder = Builder::default();
    builder.push_record(headers);
    for row in rows {
        builder.push_record(row);
    }
    let table = builder.build().with(Style::markdown()).to_string();

    format!("{}\n\n{}", header_table, table)
}

fn timeseries_rows(
    ts: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> (Vec<String>, Vec<Vec<String>>) {
    let time_label = if show_timestamps { "time" } else { "Δt" };
    let mut headers = Vec::new();
    headers.push(time_label.to_string());
    let columns = ts.columns();
    headers.extend(columns.iter().map(|c| c.to_string()));

    let summary = if show_all { ts.all() } else { ts.summary(points) };
    let start_time = ts.points.first().and_then(|p| parse_timestamp(&p.timestamp));

    let mut rows = Vec::new();
    for (_idx, point_opt) in &summary {
        match point_opt {
            None => rows.push(vec!["...".to_string(); headers.len()]),
            Some(point) => {
                let display_ts = if show_timestamps {
                    format_human_timestamp(&point.timestamp)
                } else {
                    format_timedelta_from_start(&point.timestamp, start_time)
                };
                let mut row = Vec::new();
                row.push(display_ts);
                for col in &columns {
                    let val = point.values.get(col).map(|v| v.to_string()).unwrap_or_default();
                    row.push(val);
                }
                rows.push(row);
            }
        }
    }

    (headers, rows)
}

/// Convert parsed metrics to JSON for output.
pub fn parsed_metric_to_json(
    parsed: &ParsedMetric,
    points: usize,
    show_all: bool,
) -> serde_json::Value {
    match parsed {
        ParsedMetric::Flat(metrics) => {
            let map: serde_json::Map<String, serde_json::Value> = metrics
                .iter()
                .map(|(k, v)| (k.clone(), metric_value_to_json(v)))
                .collect();
            serde_json::json!({
                "kind": "flat",
                "values": serde_json::Value::Object(map)
            })
        }
        ParsedMetric::Timeseries(ts) => {
            let points_data = if show_all { ts.all() } else { ts.summary(points) };
            let mut entries = Vec::new();
            for (_idx, point_opt) in points_data {
                match point_opt {
                    None => entries.push(serde_json::json!({"gap": true})),
                    Some(point) => {
                        let mut obj = serde_json::Map::new();
                        obj.insert(
                            "timestamp".to_string(),
                            serde_json::Value::String(point.timestamp.clone()),
                        );
                        for (k, v) in &point.values {
                            obj.insert(k.clone(), metric_value_to_json(v));
                        }
                        entries.push(serde_json::Value::Object(obj));
                    }
                }
            }
            serde_json::json!({
                "kind": "timeseries",
                "count": ts.points.len(),
                "columns": ts.columns(),
                "points": entries
            })
        }
        ParsedMetric::Histogram(hist) => {
            let mut bins = Vec::new();
            for bin in &hist.bins {
                let mut obj = serde_json::Map::new();
                obj.insert("bin".to_string(), serde_json::Value::String(bin.label.clone()));
                for (k, v) in &bin.values {
                    obj.insert(k.clone(), metric_value_to_json(v));
                }
                bins.push(serde_json::Value::Object(obj));
            }
            serde_json::json!({
                "kind": "histogram",
                "bins": bins
            })
        }
    }
}

/// Filter a parsed metric to a subset of labels/columns.
pub fn filter_parsed_metric(parsed: &ParsedMetric, labels: &[String]) -> ParsedMetric {
    if labels.is_empty() {
        return parsed.clone();
    }

    match parsed {
        ParsedMetric::Flat(metrics) => {
            let mut filtered = FlatMetrics::new();
            for label in labels {
                if let Some(value) = metrics.get(label) {
                    filtered.insert(label.clone(), value.clone());
                }
            }
            ParsedMetric::Flat(filtered)
        }
        ParsedMetric::Timeseries(ts) => {
            let mut points = Vec::new();
            for point in &ts.points {
                let mut values = IndexMap::new();
                for label in labels {
                    if let Some(value) = point.values.get(label) {
                        values.insert(label.clone(), value.clone());
                    }
                }
                points.push(TimeseriesPoint {
                    timestamp: point.timestamp.clone(),
                    values,
                });
            }
            ParsedMetric::Timeseries(Timeseries { points })
        }
        ParsedMetric::Histogram(hist) => {
            let mut bins = Vec::new();
            for bin in &hist.bins {
                let mut values = IndexMap::new();
                for label in labels {
                    if let Some(value) = bin.values.get(label) {
                        values.insert(label.clone(), value.clone());
                    }
                }
                bins.push(HistogramBin {
                    label: bin.label.clone(),
                    values,
                });
            }
            ParsedMetric::Histogram(Histogram { bins })
        }
    }
}

/// Convert a metric value to JSON.
pub fn metric_value_to_json(value: &MetricValue) -> serde_json::Value {
    match value {
        MetricValue::Int(i) => serde_json::Value::Number((*i).into()),
        MetricValue::Float(f) => serde_json::Value::Number(
            serde_json::Number::from_f64(*f).unwrap_or_else(|| serde_json::Number::from(0)),
        ),
        MetricValue::String(s) => serde_json::Value::String(s.clone()),
    }
}

/// Format parsed flat metrics.
pub fn format_flat_metrics(step_name: &str, metric_name: &str, metrics: &FlatMetrics) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{}\n", step_name, metric_name));

    for (k, v) in metrics {
        out.push_str(&format!("  {}: {}\n", k, v));
    }

    out
}

/// Format timeseries with summary.
pub fn format_timeseries(step_name: &str, metric_name: &str, ts: &Timeseries) -> String {
    format_timeseries_with_options(step_name, metric_name, ts, 12, false, false)
}

/// Format timeseries with configurable options.
pub fn format_timeseries_with_options(
    step_name: &str,
    metric_name: &str,
    ts: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let mut out = String::new();
    let start_ts = ts.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let end_ts = ts.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let duration = match (parse_timestamp(start_ts), parse_timestamp(end_ts)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    out.push_str(&format!("{}:{} (timeseries)\n", step_name, metric_name));
    out.push_str(&format!("points: {}\n", ts.points.len()));
    out.push_str(&format!("start: {}\n", format_human_timestamp(start_ts)));
    out.push_str(&format!("end: {}\n", format_human_timestamp(end_ts)));
    out.push_str(&format!("duration: {}\n", duration));

    if ts.points.is_empty() {
        out.push_str("  (empty)\n");
        return out;
    }

    let columns = ts.columns();
    let summary = if show_all { ts.all() } else { ts.summary(points) };

    let time_header = if show_timestamps { "timestamp" } else { "Δt" };
    out.push_str(&format!("  {:>32}", time_header));
    for col in &columns {
        out.push_str(&format!(" {:>12}", truncate(col, 12)));
    }
    out.push('\n');

    out.push_str(&format!("  {:->32}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12}", ""));
    }
    out.push('\n');

    let start_time = parse_timestamp(start_ts);

    for (_idx, point_opt) in &summary {
        match point_opt {
            None => {
                out.push_str(&format!("  {:>32}", "..."));
                for _ in &columns {
                    out.push_str(&format!(" {:>12}", ""));
                }
                out.push('\n');
            }
            Some(point) => {
                let display_ts = if show_timestamps {
                    format_human_timestamp(&point.timestamp)
                } else {
                    format_timedelta_from_start(&point.timestamp, start_time)
                };

                out.push_str(&format!("  {:>32}", truncate(&display_ts, 32)));
                for col in &columns {
                    let formatted = point
                        .values
                        .get(col)
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    out.push_str(&format!(" {:>12}", truncate(&formatted, 12)));
                }
                out.push('\n');
            }
        }
    }

    out
}

pub(crate) fn format_timedelta_from_start(timestamp: &str, start: Option<i128>) -> String {
    let current = parse_timestamp(timestamp);
    match (start, current) {
        (Some(s), Some(c)) => format_timedelta(c - s),
        _ => "".to_string(),
    }
}

/// Format a microsecond delta in a human-readable unit with sign.
pub fn format_timedelta(delta_micros: i128) -> String {
    let sign = if delta_micros < 0 { "-" } else { "+" };
    let abs_micros = delta_micros.abs() as f64;

    if abs_micros >= 60.0 * 60.0 * 1_000_000.0 {
        let hours = abs_micros / (60.0 * 60.0 * 1_000_000.0);
        format!("{}{:0.3}h", sign, hours)
    } else if abs_micros >= 60.0 * 1_000_000.0 {
        let mins = abs_micros / (60.0 * 1_000_000.0);
        format!("{}{:0.3}m", sign, mins)
    } else if abs_micros >= 1_000_000.0 {
        let secs = abs_micros / 1_000_000.0;
        format!("{}{:0.3}s", sign, secs)
    } else if abs_micros >= 1_000.0 {
        let ms = abs_micros / 1_000.0;
        format!("{}{:0.3}ms", sign, ms)
    } else {
        format!("{}{:0.0}µs", sign, abs_micros)
    }
}

/// Format a timestamp into RFC3339 when parseable, otherwise return as-is.
pub fn format_human_timestamp(timestamp: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    }
    timestamp.to_string()
}

pub(crate) fn parse_timestamp(timestamp: &str) -> Option<i128> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return Some(dt.timestamp_micros() as i128);
    }

    let trimmed = timestamp.trim();
    if trimmed.chars().all(|c| c.is_ascii_digit() || c == '.') {
        if let Ok(v) = trimmed.parse::<f64>() {
            let micros = if v > 1e12 {
                v
            } else if v > 1e9 {
                v * 1_000.0
            } else {
                v * 1_000_000.0
            };
            return Some(micros as i128);
        }
    }

    None
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max - 1])
    }
}

pub(crate) fn format_name(format: MetricFormat) -> &'static str {
    format.name()
}
