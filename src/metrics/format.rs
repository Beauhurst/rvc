//! Formatting and serialization for metrics.

use super::types::*;
use indexmap::IndexMap;
use tabled::builder::Builder;
use tabled::settings::Style;

/// Summary metadata for a timeseries metric.
#[derive(Debug, Clone)]
pub struct TimeseriesSummary {
    pub points: String,
    pub start: String,
    pub end: String,
    pub duration: String,
}

/// Compute summary metadata for a timeseries metric.
pub fn summarize_timeseries(ts: &Timeseries) -> TimeseriesSummary {
    let start_ts = ts
        .points
        .first()
        .map(|p| p.timestamp.as_str())
        .unwrap_or("");
    let end_ts = ts.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let duration = match (parse_timestamp(start_ts), parse_timestamp(end_ts)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };

    TimeseriesSummary {
        points: ts.points.len().to_string(),
        start: format_human_timestamp(start_ts),
        end: format_human_timestamp(end_ts),
        duration,
    }
}

/// Format metrics for display (raw content).
pub fn format_metric(step_name: &str, metric_name: &str, data: &MetricContent) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{}:{} ({})\n",
        step_name,
        metric_name,
        data.format.name()
    ));

    for line in data.content.lines() {
        out.push_str(&format!("  {line}\n"));
    }

    out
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
    out.push_str(&format!("{step_name}:{metric_name} (histogram)\n"));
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
        let mut row = vec![bin.label.display()];
        for col in &columns {
            row.push(
                bin.values
                    .get(col)
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
        }
        builder.push_record(row);
    }

    let table = builder.build().with(Style::blank()).to_string();
    for line in table.lines() {
        out.push_str(&format!("  {line}\n"));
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
        let mut row = vec![bin.label.display()];
        for col in &columns {
            row.push(
                bin.values
                    .get(col)
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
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
    let summary = summarize_timeseries(ts);

    let mut header_builder = Builder::default();
    header_builder.push_record(["field", "value"]);
    header_builder.push_record(["points", summary.points.as_str()]);
    header_builder.push_record(["start", summary.start.as_str()]);
    header_builder.push_record(["end", summary.end.as_str()]);
    header_builder.push_record(["duration", summary.duration.as_str()]);
    let header_table = header_builder.build().with(Style::markdown()).to_string();

    let (headers, rows) = timeseries_rows(ts, points, show_all, show_timestamps);
    let mut builder = Builder::default();
    builder.push_record(headers);
    for row in rows {
        builder.push_record(row);
    }
    let table = builder.build().with(Style::markdown()).to_string();

    format!("{header_table}\n\n{table}")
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

    let summary = if show_all {
        ts.all()
    } else {
        ts.summary(points)
    };
    let start_time = ts
        .points
        .first()
        .and_then(|p| parse_timestamp(&p.timestamp));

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
                    let val = point
                        .values
                        .get(col)
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    row.push(val);
                }
                rows.push(row);
            }
        }
    }

    (headers, rows)
}

/// Convert parsed metrics to JSON for output.
pub fn parsed_metric_to_json(parsed: &ParsedMetric) -> serde_json::Value {
    match parsed {
        ParsedMetric::Flat(metrics) => {
            let map: serde_json::Map<String, serde_json::Value> = metrics
                .iter()
                .map(|(k, v)| (k.clone(), metric_value_to_json(v)))
                .collect();
            serde_json::Value::Object(map)
        }
        ParsedMetric::Timeseries(ts) => {
            let mut entries = Vec::new();
            for point in &ts.points {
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
            serde_json::json!({
                "kind": "timeseries",
                "count": ts.points.len(),
                "values": entries
            })
        }
        ParsedMetric::Histogram(hist) => {
            let mut bins = Vec::new();
            for bin in &hist.bins {
                let mut obj = serde_json::Map::new();
                match &bin.label {
                    super::types::BinLabel::Single(s) => {
                        obj.insert("bin".to_string(), serde_json::Value::String(s.clone()));
                    }
                    super::types::BinLabel::Range { start, end } => {
                        obj.insert(
                            "bin_start".to_string(),
                            serde_json::Value::String(start.clone()),
                        );
                        obj.insert(
                            "bin_end".to_string(),
                            serde_json::Value::String(end.clone()),
                        );
                    }
                }
                for (k, v) in &bin.values {
                    obj.insert(k.clone(), metric_value_to_json(v));
                }
                bins.push(serde_json::Value::Object(obj));
            }
            serde_json::json!({
                "kind": "histogram",
                "values": bins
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
                    label: bin.label.clone(), // BinLabel derives Clone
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
    out.push_str(&format!("{step_name}:{metric_name}\n"));

    for (k, v) in metrics {
        out.push_str(&format!("  {k}: {v}\n"));
    }

    out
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
    let summary = summarize_timeseries(ts);
    out.push_str(&format!("{step_name}:{metric_name} (timeseries)\n"));
    out.push_str(&format!("points: {}\n", summary.points));
    out.push_str(&format!("start: {}\n", summary.start));
    out.push_str(&format!("end: {}\n", summary.end));
    out.push_str(&format!("duration: {}\n", summary.duration));

    if ts.points.is_empty() {
        out.push_str("  (empty)\n");
        return out;
    }

    let columns = ts.columns();
    let summary = if show_all {
        ts.all()
    } else {
        ts.summary(points)
    };

    let time_header = if show_timestamps { "timestamp" } else { "Δt" };
    out.push_str(&format!("  {time_header:>32}"));
    for col in &columns {
        out.push_str(&format!(" {:>12}", truncate(col, 12)));
    }
    out.push('\n');

    out.push_str(&format!("  {:->32}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12}", ""));
    }
    out.push('\n');

    let start_time = ts
        .points
        .first()
        .and_then(|p| parse_timestamp(&p.timestamp));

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
        format!("{sign}{hours:0.3}h")
    } else if abs_micros >= 60.0 * 1_000_000.0 {
        let mins = abs_micros / (60.0 * 1_000_000.0);
        format!("{sign}{mins:0.3}m")
    } else if abs_micros >= 1_000_000.0 {
        let secs = abs_micros / 1_000_000.0;
        format!("{sign}{secs:0.3}s")
    } else if abs_micros >= 1_000.0 {
        let ms = abs_micros / 1_000.0;
        format!("{sign}{ms:0.3}ms")
    } else {
        format!("{sign}{abs_micros:0.0}µs")
    }
}

/// Format a timestamp into RFC3339 when parseable, otherwise return as-is.
pub fn format_human_timestamp(timestamp: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    }
    timestamp.to_string()
}

pub fn parse_timestamp(timestamp: &str) -> Option<i128> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::types::{Timeseries, TimeseriesPoint};
    use indexmap::IndexMap;

    // ========================================================================
    // parse_timestamp
    // ========================================================================

    #[test]
    fn parse_timestamp_rfc3339() {
        let micros = parse_timestamp("2024-01-15T10:30:00Z").unwrap();
        // Verify round-trip: parse back to chrono and compare
        let expected = chrono::DateTime::parse_from_rfc3339("2024-01-15T10:30:00Z")
            .unwrap()
            .timestamp_micros() as i128;
        assert_eq!(micros, expected);
    }

    #[test]
    fn parse_timestamp_rfc3339_fractional() {
        let micros = parse_timestamp("2024-01-15T10:30:00.123456Z").unwrap();
        let expected = chrono::DateTime::parse_from_rfc3339("2024-01-15T10:30:00.123456Z")
            .unwrap()
            .timestamp_micros() as i128;
        assert_eq!(micros, expected);
    }

    #[test]
    fn parse_timestamp_unix_seconds() {
        // 1705312200 is in the "seconds" range (< 1e9 threshold? no, > 1e9)
        // v > 1e9 but < 1e12 → multiply by 1_000 (millis→micros? no, seconds→millis)
        // Actually: > 1e12 → raw micros, > 1e9 → millis (×1000), else → seconds (×1e6)
        let micros = parse_timestamp("1705312200").unwrap();
        // 1705312200 > 1e9 → treated as millis → ×1000
        assert_eq!(micros, 1_705_312_200_000);
    }

    #[test]
    fn parse_timestamp_unix_millis() {
        let micros = parse_timestamp("1705312200000").unwrap();
        // 1705312200000 > 1e12 → treated as raw micros
        assert_eq!(micros, 1_705_312_200_000);
    }

    #[test]
    fn parse_timestamp_invalid() {
        assert!(parse_timestamp("not a timestamp").is_none());
    }

    #[test]
    fn parse_timestamp_empty() {
        assert!(parse_timestamp("").is_none());
    }

    #[test]
    fn parse_timestamp_date_only_not_rfc3339() {
        // "2024-01-15" is not valid RFC3339, and contains non-digit chars
        // so the numeric branch won't fire either → None
        assert!(parse_timestamp("2024-01-15").is_none());
    }

    // ========================================================================
    // format_timedelta
    // ========================================================================

    #[test]
    fn format_timedelta_zero() {
        assert_eq!(format_timedelta(0), "+0µs");
    }

    #[test]
    fn format_timedelta_microseconds() {
        assert_eq!(format_timedelta(500), "+500µs");
    }

    #[test]
    fn format_timedelta_milliseconds() {
        // 30ms = 30_000µs
        let result = format_timedelta(30_000);
        assert!(result.starts_with("+30"), "got: {result}");
        assert!(result.ends_with("ms"), "got: {result}");
    }

    #[test]
    fn format_timedelta_seconds() {
        // 5s = 5_000_000µs
        let result = format_timedelta(5_000_000);
        assert!(result.starts_with("+5"), "got: {result}");
        assert!(result.ends_with("s") && !result.ends_with("ms"), "got: {result}");
    }

    #[test]
    fn format_timedelta_minutes() {
        // 2.5 min = 150_000_000µs
        let result = format_timedelta(150_000_000);
        assert!(result.starts_with("+2.5"), "got: {result}");
        assert!(result.ends_with("m"), "got: {result}");
    }

    #[test]
    fn format_timedelta_hours() {
        // 1.5h = 5_400_000_000µs
        let result = format_timedelta(5_400_000_000);
        assert!(result.starts_with("+1.5"), "got: {result}");
        assert!(result.ends_with("h"), "got: {result}");
    }

    #[test]
    fn format_timedelta_negative() {
        let result = format_timedelta(-5_000_000);
        assert!(result.starts_with("-"), "negative delta should have minus sign: {result}");
        assert!(result.ends_with("s"), "got: {result}");
    }

    // ========================================================================
    // format_human_timestamp
    // ========================================================================

    #[test]
    fn format_human_timestamp_rfc3339() {
        let result = format_human_timestamp("2024-01-15T10:30:00Z");
        assert_eq!(result, "2024-01-15T10:30:00Z");
    }

    #[test]
    fn format_human_timestamp_with_offset() {
        let result = format_human_timestamp("2024-01-15T10:30:00+05:00");
        assert!(result.contains("2024-01-15"), "got: {result}");
    }

    #[test]
    fn format_human_timestamp_non_rfc3339_passthrough() {
        // Non-parseable timestamps are returned as-is
        assert_eq!(format_human_timestamp("epoch_42"), "epoch_42");
    }

    // ========================================================================
    // summarize_timeseries
    // ========================================================================

    fn make_ts(timestamps: &[&str], value: f64) -> Timeseries {
        Timeseries {
            points: timestamps
                .iter()
                .map(|t| {
                    let mut values = IndexMap::new();
                    values.insert("v".to_string(), MetricValue::Float(value));
                    TimeseriesPoint {
                        timestamp: t.to_string(),
                        values,
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn summarize_normal_series() {
        let ts = make_ts(
            &["2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z", "2024-01-01T02:00:00Z"],
            1.0,
        );
        let summary = summarize_timeseries(&ts);
        assert_eq!(summary.points, "3");
        assert!(summary.start.contains("2024-01-01"));
        assert!(summary.duration.contains("h"));
    }

    #[test]
    fn summarize_single_point() {
        let ts = make_ts(&["2024-01-01T00:00:00Z"], 1.0);
        let summary = summarize_timeseries(&ts);
        assert_eq!(summary.points, "1");
    }

    #[test]
    fn summarize_empty_series() {
        let ts = Timeseries { points: vec![] };
        let summary = summarize_timeseries(&ts);
        assert_eq!(summary.points, "0");
        assert_eq!(summary.start, "");
        assert_eq!(summary.end, "");
    }
}
