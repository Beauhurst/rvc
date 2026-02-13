//! Parsing functions for different metric formats.

use super::types::{
    BinLabel, FlatMetrics, Histogram, HistogramBin, MetricContent, MetricFormat, MetricValue,
    ParsedMetric, Timeseries, TimeseriesPoint, TIMESTAMP_KEYS, TIMESTAMP_KEYS_EXACT,
};
use indexmap::IndexMap;

/// Parse metric content into a structured format.
pub fn parse_metric(data: &MetricContent) -> Option<ParsedMetric> {
    match data.format {
        MetricFormat::Json => parse_json_metric(&data.content),
        MetricFormat::Ndjson => parse_ndjson_metric(&data.content),
        MetricFormat::Yaml => {
            // Convert YAML to JSON and reuse the JSON parser, avoiding
            // a parallel set of YAML-specific parsing functions.
            let yaml_val: serde_yaml::Value = serde_yaml::from_str(&data.content).ok()?;
            let json_val: serde_json::Value = serde_json::to_value(yaml_val).ok()?;
            let json_str = serde_json::to_string(&json_val).ok()?;
            parse_json_metric(&json_str)
        }
        MetricFormat::Csv => parse_csv_metric(&data.content),
        MetricFormat::Text => None,
    }
}

/// Parse structured metrics into flat key-values for comparison.
pub fn parse_flat(data: &MetricContent) -> Option<FlatMetrics> {
    match parse_metric(data)? {
        ParsedMetric::Flat(f) => Some(f),
        ParsedMetric::Timeseries(ts) => Some(timeseries_to_flat(&ts)),
        ParsedMetric::Histogram(hist) => Some(histogram_to_flat(&hist)),
    }
}

fn histogram_to_flat(hist: &Histogram) -> FlatMetrics {
    let mut flat = FlatMetrics::new();
    for bin in &hist.bins {
        for (k, v) in &bin.values {
            flat.insert(format!("{}.{}", bin.label.display(), k), v.clone());
        }
    }
    flat
}

fn timeseries_to_flat(ts: &Timeseries) -> FlatMetrics {
    let mut flat = FlatMetrics::new();

    if ts.points.is_empty() {
        return flat;
    }

    flat.insert(
        "_count".to_string(),
        MetricValue::Int(ts.points.len() as i64),
    );
    flat.insert(
        "_start".to_string(),
        MetricValue::String(ts.points[0].timestamp.clone()),
    );
    flat.insert(
        "_end".to_string(),
        MetricValue::String(ts.points[ts.points.len() - 1].timestamp.clone()),
    );

    let last = &ts.points[ts.points.len() - 1];
    for (k, v) in &last.values {
        flat.insert(k.clone(), v.clone());
    }

    flat
}

// ============================================================================
// NDJSON parsing
// ============================================================================

fn parse_ndjson_metric(content: &str) -> Option<ParsedMetric> {
    let objects: Vec<serde_json::Value> = content
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                None
            } else {
                serde_json::from_str(trimmed).ok()
            }
        })
        .collect();

    if objects.is_empty() {
        return None;
    }

    if let Some(hist) = try_parse_json_histogram(&objects) {
        return Some(ParsedMetric::Histogram(hist));
    }
    if let Some(ts) = try_parse_json_timeseries(&objects) {
        return Some(ParsedMetric::Timeseries(ts));
    }

    if objects.len() == 1 {
        return Some(ParsedMetric::Flat(json_to_flat(&objects[0])));
    }

    None
}

// ============================================================================
// JSON parsing
// ============================================================================

fn parse_json_metric(content: &str) -> Option<ParsedMetric> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;

    if let serde_json::Value::Array(arr) = &value {
        if let Some(hist) = try_parse_json_histogram(arr) {
            return Some(ParsedMetric::Histogram(hist));
        }
        if let Some(ts) = try_parse_json_timeseries(arr) {
            return Some(ParsedMetric::Timeseries(ts));
        }
    }

    Some(ParsedMetric::Flat(json_to_flat(&value)))
}

fn try_parse_json_histogram(arr: &[serde_json::Value]) -> Option<Histogram> {
    if arr.is_empty() {
        return None;
    }

    let first = arr.first()?.as_object()?;
    let has_bin = first.contains_key("bin");
    let has_bin_start = first.contains_key("bin_start");
    let has_bin_end = first.contains_key("bin_end");

    if !has_bin && (!has_bin_start || !has_bin_end) {
        return None;
    }

    let mut bins = Vec::new();
    for item in arr {
        let obj = item.as_object()?;
        let label = if let Some(bin) = obj.get("bin") {
            BinLabel::Single(json_value_to_string(bin))
        } else {
            let start = obj
                .get("bin_start")
                .map(json_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            let end = obj
                .get("bin_end")
                .map(json_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            BinLabel::Range { start, end }
        };

        let mut values = IndexMap::new();
        for (k, v) in obj {
            if k == "bin" || k == "bin_start" || k == "bin_end" {
                continue;
            }
            values.insert(k.clone(), json_value_to_metric(v));
        }
        bins.push(HistogramBin { label, values });
    }

    Some(Histogram { bins })
}

fn try_parse_json_timeseries(arr: &[serde_json::Value]) -> Option<Timeseries> {
    if arr.is_empty() {
        return None;
    }

    let first = arr.first()?.as_object()?;
    let ts_key = TIMESTAMP_KEYS
        .iter()
        .chain(TIMESTAMP_KEYS_EXACT.iter())
        .find(|&k| first.contains_key(*k))?;

    let mut points = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_object()?;
        let timestamp = obj.get(*ts_key)?.as_str()?.to_string();

        let mut values = IndexMap::new();
        for (k, v) in obj {
            if k != *ts_key {
                values.insert(k.clone(), json_value_to_metric(v));
            }
        }

        points.push(TimeseriesPoint { timestamp, values });
    }

    Some(Timeseries { points })
}

fn json_value_to_metric(v: &serde_json::Value) -> MetricValue {
    match v {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                MetricValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                MetricValue::Float(f)
            } else {
                MetricValue::String(n.to_string())
            }
        }
        serde_json::Value::String(s) => parse_value(s),
        _ => MetricValue::String(v.to_string()),
    }
}

fn json_value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => v.to_string(),
    }
}

fn json_to_flat(value: &serde_json::Value) -> FlatMetrics {
    let mut metrics = FlatMetrics::new();
    flatten_json("", value, &mut metrics);
    metrics
}

fn flatten_json(prefix: &str, value: &serde_json::Value, out: &mut FlatMetrics) {
    match value {
        serde_json::Value::Object(obj) => {
            for (k, v) in obj {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten_json(&key, v, out);
            }
        }
        serde_json::Value::Array(arr) => {
            out.insert(
                if prefix.is_empty() {
                    "length".to_string()
                } else {
                    format!("{prefix}.length")
                },
                MetricValue::Int(arr.len() as i64),
            );
        }
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.insert(prefix.to_string(), MetricValue::Int(i));
            } else if let Some(f) = n.as_f64() {
                out.insert(prefix.to_string(), MetricValue::Float(f));
            }
        }
        serde_json::Value::String(s) => {
            out.insert(prefix.to_string(), parse_value(s));
        }
        serde_json::Value::Bool(b) => {
            out.insert(prefix.to_string(), MetricValue::String(b.to_string()));
        }
        serde_json::Value::Null => {}
    }
}

// ============================================================================
// CSV parsing
// ============================================================================

fn parse_csv_metric(content: &str) -> Option<ParsedMetric> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 2 {
        return None;
    }

    let first_line = lines[0];
    let first_col = first_line.split(',').next().unwrap_or("");

    if looks_like_timestamp(first_col) {
        return parse_csv_timeseries_headerless(content);
    }

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(content.as_bytes());

    let headers: Vec<String> = reader
        .headers()
        .ok()?
        .iter()
        .map(|s| s.to_string())
        .collect();

    if headers.len() < 2 {
        return None;
    }

    let headers_lower: Vec<String> = headers.iter().map(|h| h.to_lowercase()).collect();

    let has_bin = headers_lower.iter().any(|h| h == "bin");
    let has_bin_start = headers_lower.iter().any(|h| h == "bin_start");
    let has_bin_end = headers_lower.iter().any(|h| h == "bin_end");

    if has_bin || (has_bin_start && has_bin_end) {
        return parse_csv_histogram(&headers, reader);
    }

    let first_header = headers[0].to_lowercase();
    let is_timeseries = TIMESTAMP_KEYS.iter().any(|&k| first_header.contains(k))
        || TIMESTAMP_KEYS_EXACT.iter().any(|&k| first_header == k);

    if is_timeseries {
        parse_csv_timeseries_inner(&headers, reader)
    } else {
        parse_csv_flat_inner(&headers, reader)
    }
}

fn looks_like_timestamp(s: &str) -> bool {
    if s.contains('T') && (s.contains('-') || s.contains(':')) {
        return true;
    }
    if let Ok(n) = s.parse::<i64>() {
        return n > 1_000_000_000;
    }
    if s.len() >= 10 && (s.contains('-') || s.contains('/')) {
        return true;
    }
    false
}

fn parse_csv_timeseries_headerless(content: &str) -> Option<ParsedMetric> {
    let mut points = Vec::new();
    let col_count = content.lines().next()?.split(',').count();

    let col_names: Vec<String> = (1..col_count)
        .map(|i| {
            if i == 1 {
                "value".to_string()
            } else {
                format!("value{i}")
            }
        })
        .collect();

    for line in content.lines() {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.is_empty() {
            continue;
        }

        let timestamp = fields[0].to_string();
        let mut values = IndexMap::new();

        for (i, field) in fields.iter().enumerate().skip(1) {
            if let Some(col_name) = col_names.get(i - 1) {
                values.insert(col_name.clone(), parse_value(field));
            }
        }

        points.push(TimeseriesPoint { timestamp, values });
    }

    if points.is_empty() {
        None
    } else {
        Some(ParsedMetric::Timeseries(Timeseries { points }))
    }
}

fn parse_csv_histogram(headers: &[String], mut reader: csv::Reader<&[u8]>) -> Option<ParsedMetric> {
    let mut bins = Vec::new();
    let headers_lower: Vec<String> = headers.iter().map(|h| h.to_lowercase()).collect();

    let bin_idx = headers_lower.iter().position(|h| h == "bin");
    let bin_start_idx = headers_lower.iter().position(|h| h == "bin_start");
    let bin_end_idx = headers_lower.iter().position(|h| h == "bin_end");

    for result in reader.records() {
        let record = result.ok()?;
        let label = if let Some(idx) = bin_idx {
            BinLabel::Single(record.get(idx).unwrap_or("").to_string())
        } else if let (Some(start_idx), Some(end_idx)) = (bin_start_idx, bin_end_idx) {
            let start = record.get(start_idx).unwrap_or("").to_string();
            let end = record.get(end_idx).unwrap_or("").to_string();
            BinLabel::Range { start, end }
        } else {
            BinLabel::Single(String::new())
        };

        let mut values = IndexMap::new();
        for (i, field) in record.iter().enumerate() {
            let header = &headers[i];
            let header_lower = &headers_lower[i];
            if header_lower == "bin" || header_lower == "bin_start" || header_lower == "bin_end" {
                continue;
            }
            values.insert(header.clone(), parse_value(field));
        }

        bins.push(HistogramBin { label, values });
    }

    if bins.is_empty() {
        None
    } else {
        Some(ParsedMetric::Histogram(Histogram { bins }))
    }
}

fn parse_csv_timeseries_inner(
    headers: &[String],
    mut reader: csv::Reader<&[u8]>,
) -> Option<ParsedMetric> {
    let mut points = Vec::new();

    for result in reader.records() {
        let record = match result {
            Ok(r) => r,
            Err(_) => continue,
        };

        let timestamp = record.get(0)?.to_string();
        let mut values = IndexMap::new();

        for (i, field) in record.iter().enumerate().skip(1) {
            if let Some(header) = headers.get(i) {
                values.insert(header.clone(), parse_value(field));
            }
        }

        points.push(TimeseriesPoint { timestamp, values });
    }

    if points.is_empty() {
        None
    } else {
        Some(ParsedMetric::Timeseries(Timeseries { points }))
    }
}

fn parse_csv_flat_inner(
    headers: &[String],
    mut reader: csv::Reader<&[u8]>,
) -> Option<ParsedMetric> {
    let mut metrics = FlatMetrics::new();

    for result in reader.records() {
        let record = match result {
            Ok(r) => r,
            Err(_) => continue,
        };

        let metric_name = match record.get(0) {
            Some(name) if !name.is_empty() => name,
            _ => continue,
        };

        if headers.len() == 2 {
            if let Some(value) = record.get(1) {
                metrics.insert(metric_name.to_string(), parse_value(value));
            }
        } else {
            for (i, field) in record.iter().enumerate().skip(1) {
                if let Some(header) = headers.get(i) {
                    let key = format!("{metric_name}.{header}");
                    metrics.insert(key, parse_value(field));
                }
            }
        }
    }

    if metrics.is_empty() {
        None
    } else {
        Some(ParsedMetric::Flat(metrics))
    }
}

// ============================================================================
// Utilities
// ============================================================================

pub(crate) fn parse_value(s: &str) -> MetricValue {
    if let Ok(i) = s.parse::<i64>() {
        return MetricValue::Int(i);
    }
    if let Ok(f) = s.parse::<f64>() {
        return MetricValue::Float(f);
    }
    MetricValue::String(s.to_string())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::types::{BinLabel, MetricContent, MetricFormat};

    /// Helper: build a MetricContent from a string with auto-detected format.
    fn mc(s: &str) -> MetricContent {
        MetricContent::from_content(s.to_string())
    }

    /// Helper: build a MetricContent with an explicit format override.
    fn mc_fmt(s: &str, fmt: MetricFormat) -> MetricContent {
        MetricContent {
            content: s.to_string(),
            format: fmt,
        }
    }

    // ========================================================================
    // Format × structure matrix: JSON
    // ========================================================================

    #[test]
    fn json_flat() {
        let parsed = parse_metric(&mc(r#"{"accuracy": 0.95, "epochs": 10}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("accuracy"), Some(&MetricValue::Float(0.95)));
                assert_eq!(f.get("epochs"), Some(&MetricValue::Int(10)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn json_timeseries() {
        let input = r#"[
            {"timestamp": "2024-01-01T00:00:00Z", "loss": 0.5},
            {"timestamp": "2024-01-01T00:01:00Z", "loss": 0.3}
        ]"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Timeseries(ts) => {
                assert_eq!(ts.points.len(), 2);
                assert_eq!(ts.points[0].timestamp, "2024-01-01T00:00:00Z");
                assert_eq!(
                    ts.points[0].values.get("loss"),
                    Some(&MetricValue::Float(0.5))
                );
                assert_eq!(
                    ts.points[1].values.get("loss"),
                    Some(&MetricValue::Float(0.3))
                );
            }
            other => panic!("expected Timeseries, got {other:?}"),
        }
    }

    #[test]
    fn json_histogram_single_bin() {
        let input = r#"[
            {"bin": "0..10", "count": 5},
            {"bin": "10..20", "count": 12}
        ]"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Histogram(h) => {
                assert_eq!(h.bins.len(), 2);
                assert!(matches!(&h.bins[0].label, BinLabel::Single(s) if s == "0..10"));
                assert_eq!(
                    h.bins[0].values.get("count"),
                    Some(&MetricValue::Int(5))
                );
            }
            other => panic!("expected Histogram, got {other:?}"),
        }
    }

    #[test]
    fn json_histogram_range_bins() {
        let input = r#"[
            {"bin_start": "0", "bin_end": "10", "count": 5},
            {"bin_start": "10", "bin_end": "20", "count": 12}
        ]"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Histogram(h) => {
                assert_eq!(h.bins.len(), 2);
                assert!(matches!(
                    &h.bins[0].label,
                    BinLabel::Range { start, end } if start == "0" && end == "10"
                ));
            }
            other => panic!("expected Histogram, got {other:?}"),
        }
    }

    // ========================================================================
    // Format × structure matrix: NDJSON
    // ========================================================================

    #[test]
    fn ndjson_timeseries() {
        let input = r#"{"timestamp": "2024-01-01T00:00:00Z", "loss": 0.5}
{"timestamp": "2024-01-01T00:01:00Z", "loss": 0.3}"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Timeseries(ts) => {
                assert_eq!(ts.points.len(), 2);
                assert_eq!(ts.points[1].timestamp, "2024-01-01T00:01:00Z");
            }
            other => panic!("expected Timeseries, got {other:?}"),
        }
    }

    #[test]
    fn ndjson_histogram() {
        let input = r#"{"bin": "low", "count": 3}
{"bin": "mid", "count": 7}
{"bin": "high", "count": 2}"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Histogram(h) => {
                assert_eq!(h.bins.len(), 3);
                assert!(matches!(&h.bins[1].label, BinLabel::Single(s) if s == "mid"));
            }
            other => panic!("expected Histogram, got {other:?}"),
        }
    }

    #[test]
    fn ndjson_single_line_is_flat() {
        // A single NDJSON line (detected as JSON, not NDJSON) → Flat
        let input = r#"{"accuracy": 0.9}"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        assert!(matches!(parsed, ParsedMetric::Flat(_)));
    }

    // ========================================================================
    // Format × structure matrix: YAML
    // ========================================================================

    #[test]
    fn yaml_flat() {
        let input = "accuracy: 0.95\nloss: 0.05";
        let parsed = parse_metric(&mc_fmt(input, MetricFormat::Yaml)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("accuracy"), Some(&MetricValue::Float(0.95)));
                assert_eq!(f.get("loss"), Some(&MetricValue::Float(0.05)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn yaml_nested_flat() {
        let input = "train:\n  loss: 0.1\nval:\n  loss: 0.2";
        let parsed = parse_metric(&mc_fmt(input, MetricFormat::Yaml)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("train.loss"), Some(&MetricValue::Float(0.1)));
                assert_eq!(f.get("val.loss"), Some(&MetricValue::Float(0.2)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    // ========================================================================
    // Format × structure matrix: CSV
    // ========================================================================

    #[test]
    fn csv_flat_two_column() {
        let input = "metric,value\naccuracy,0.95\nloss,0.05";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("accuracy"), Some(&MetricValue::Float(0.95)));
                assert_eq!(f.get("loss"), Some(&MetricValue::Float(0.05)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn csv_flat_multi_column() {
        let input = "metric,min,max\naccuracy,0.90,0.95\nloss,0.01,0.05";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("accuracy.min"), Some(&MetricValue::Float(0.90)));
                assert_eq!(f.get("loss.max"), Some(&MetricValue::Float(0.05)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn csv_timeseries_with_header() {
        let input = "timestamp,loss,acc\n2024-01-01,0.5,0.7\n2024-01-02,0.3,0.85";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Timeseries(ts) => {
                assert_eq!(ts.points.len(), 2);
                assert_eq!(ts.points[0].timestamp, "2024-01-01");
                assert_eq!(
                    ts.points[0].values.get("loss"),
                    Some(&MetricValue::Float(0.5))
                );
                assert_eq!(
                    ts.points[1].values.get("acc"),
                    Some(&MetricValue::Float(0.85))
                );
            }
            other => panic!("expected Timeseries, got {other:?}"),
        }
    }

    #[test]
    fn csv_timeseries_headerless() {
        // First column looks like a timestamp → headerless timeseries
        let input = "2024-01-01T00:00:00Z,0.5\n2024-01-01T01:00:00Z,0.3";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Timeseries(ts) => {
                assert_eq!(ts.points.len(), 2);
                assert_eq!(ts.points[0].timestamp, "2024-01-01T00:00:00Z");
                // Headerless CSV gets auto-generated column name "value"
                assert_eq!(
                    ts.points[0].values.get("value"),
                    Some(&MetricValue::Float(0.5))
                );
            }
            other => panic!("expected Timeseries, got {other:?}"),
        }
    }

    #[test]
    fn csv_histogram_single_bin() {
        let input = "bin,count\nlow,5\nhigh,12";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Histogram(h) => {
                assert_eq!(h.bins.len(), 2);
                assert!(matches!(&h.bins[0].label, BinLabel::Single(s) if s == "low"));
                assert_eq!(h.bins[0].values.get("count"), Some(&MetricValue::Int(5)));
            }
            other => panic!("expected Histogram, got {other:?}"),
        }
    }

    #[test]
    fn csv_histogram_range_bins() {
        let input = "bin_start,bin_end,count\n0,10,5\n10,20,12";
        let parsed = parse_metric(&mc(input)).unwrap();
        match parsed {
            ParsedMetric::Histogram(h) => {
                assert_eq!(h.bins.len(), 2);
                assert!(matches!(
                    &h.bins[0].label,
                    BinLabel::Range { start, end } if start == "0" && end == "10"
                ));
            }
            other => panic!("expected Histogram, got {other:?}"),
        }
    }

    // ========================================================================
    // Value fidelity
    // ========================================================================

    #[test]
    fn integer_stays_int() {
        let parsed = parse_metric(&mc(r#"{"count": 42}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("count"), Some(&MetricValue::Int(42)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn float_stays_float() {
        let parsed = parse_metric(&mc(r#"{"score": 0.123456}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("score"), Some(&MetricValue::Float(0.123456)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn string_stays_string() {
        let parsed = parse_metric(&mc(r#"{"model": "resnet50"}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(
                    f.get("model"),
                    Some(&MetricValue::String("resnet50".to_string()))
                );
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn nested_json_flattens_with_dots() {
        let parsed = parse_metric(&mc(r#"{"a": {"b": {"c": 1}}}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("a.b.c"), Some(&MetricValue::Int(1)));
                // No intermediate keys
                assert!(f.get("a").is_none());
                assert!(f.get("a.b").is_none());
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn array_flattens_to_length() {
        let parsed = parse_metric(&mc(r#"{"items": [1, 2, 3]}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("items.length"), Some(&MetricValue::Int(3)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn boolean_becomes_string() {
        let parsed = parse_metric(&mc(r#"{"converged": true}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(
                    f.get("converged"),
                    Some(&MetricValue::String("true".to_string()))
                );
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn null_is_omitted() {
        let parsed = parse_metric(&mc(r#"{"a": 1, "b": null}"#)).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("a"), Some(&MetricValue::Int(1)));
                assert!(f.get("b").is_none());
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    // ========================================================================
    // Timestamp key detection
    // ========================================================================

    #[test]
    fn timestamp_key_variants() {
        for key in &["timestamp", "time", "datetime", "date", "ts", "t"] {
            let input = format!(
                r#"[{{"{key}": "2024-01-01T00:00:00Z", "v": 1}}, {{"{key}": "2024-01-02T00:00:00Z", "v": 2}}]"#
            );
            let parsed = parse_metric(&mc(&input));
            assert!(
                matches!(parsed, Some(ParsedMetric::Timeseries(_))),
                "key '{key}' should trigger timeseries detection"
            );
        }
    }

    #[test]
    fn non_timestamp_key_does_not_trigger_timeseries() {
        // "timestep" should NOT be detected as a timestamp key
        let input = r#"[{"timestep": 1, "loss": 0.5}, {"timestep": 2, "loss": 0.3}]"#;
        let parsed = parse_metric(&mc(input)).unwrap();
        // Should be interpreted as flat (single array → flattened) not timeseries
        assert!(
            !matches!(parsed, ParsedMetric::Timeseries(_)),
            "timestep should not trigger timeseries"
        );
    }

    // ========================================================================
    // Flat coercion from structured types
    // ========================================================================

    #[test]
    fn timeseries_to_flat_uses_last_point() {
        let input = r#"[
            {"timestamp": "2024-01-01T00:00:00Z", "loss": 0.5, "acc": 0.7},
            {"timestamp": "2024-01-01T00:01:00Z", "loss": 0.3, "acc": 0.9}
        ]"#;
        let flat = parse_flat(&mc(input)).unwrap();
        // Should use values from the last point
        assert_eq!(flat.get("loss"), Some(&MetricValue::Float(0.3)));
        assert_eq!(flat.get("acc"), Some(&MetricValue::Float(0.9)));
        // Should include summary keys
        assert_eq!(flat.get("_count"), Some(&MetricValue::Int(2)));
        assert!(flat.get("_start").is_some());
        assert!(flat.get("_end").is_some());
    }

    #[test]
    fn histogram_to_flat_uses_bin_label_prefix() {
        let input = r#"[
            {"bin": "low", "count": 5, "pct": 0.25},
            {"bin": "high", "count": 15, "pct": 0.75}
        ]"#;
        let flat = parse_flat(&mc(input)).unwrap();
        assert_eq!(flat.get("low.count"), Some(&MetricValue::Int(5)));
        assert_eq!(flat.get("high.pct"), Some(&MetricValue::Float(0.75)));
    }

    // ========================================================================
    // Graceful failure
    // ========================================================================

    #[test]
    fn empty_string_returns_none() {
        assert!(parse_metric(&mc("")).is_none());
    }

    #[test]
    fn malformed_json_returns_none() {
        assert!(parse_metric(&mc("{not json")).is_none());
    }

    #[test]
    fn csv_headers_only_returns_none() {
        assert!(parse_metric(&mc("metric,value")).is_none());
    }

    #[test]
    fn plain_text_returns_none() {
        let data = mc_fmt("this is just plain text", MetricFormat::Text);
        assert!(parse_metric(&data).is_none());
    }

    #[test]
    fn empty_json_array_is_flat() {
        // An empty array has no elements to detect structure from
        let parsed = parse_metric(&mc("[]")).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => {
                assert_eq!(f.get("length"), Some(&MetricValue::Int(0)));
            }
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    #[test]
    fn empty_json_object_returns_flat() {
        let parsed = parse_metric(&mc("{}")).unwrap();
        match parsed {
            ParsedMetric::Flat(f) => assert!(f.is_empty()),
            other => panic!("expected Flat, got {other:?}"),
        }
    }

    // ========================================================================
    // parse_value utility
    // ========================================================================

    #[test]
    fn parse_value_integer() {
        assert_eq!(parse_value("42"), MetricValue::Int(42));
        assert_eq!(parse_value("-7"), MetricValue::Int(-7));
        assert_eq!(parse_value("0"), MetricValue::Int(0));
    }

    #[test]
    fn parse_value_float() {
        assert_eq!(parse_value("3.14"), MetricValue::Float(3.14));
        assert_eq!(parse_value("-0.5"), MetricValue::Float(-0.5));
    }

    #[test]
    fn parse_value_string() {
        assert_eq!(
            parse_value("hello"),
            MetricValue::String("hello".to_string())
        );
    }
}
