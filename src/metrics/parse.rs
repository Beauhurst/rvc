//! Parsing functions for different metric formats.

use super::types::{
    FlatMetrics, Histogram, HistogramBin, MetricContent, MetricFormat, MetricValue, ParsedMetric,
    Timeseries, TimeseriesPoint, TIMESTAMP_KEYS, TIMESTAMP_KEYS_EXACT,
};
use indexmap::IndexMap;

/// Parse metric content into a structured format.
pub fn parse_metric(data: &MetricContent) -> Option<ParsedMetric> {
    match data.format {
        MetricFormat::Json => parse_json_metric(&data.content),
        MetricFormat::Ndjson => parse_ndjson_metric(&data.content),
        MetricFormat::Yaml => parse_yaml_metric(&data.content),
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
            flat.insert(format!("{}.{}", bin.label, k), v.clone());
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

    if !has_bin && !(has_bin_start && has_bin_end) {
        return None;
    }

    let mut bins = Vec::new();
    for item in arr {
        let obj = item.as_object()?;
        let label = if let Some(bin) = obj.get("bin") {
            json_value_to_string(bin)
        } else {
            let start = obj
                .get("bin_start")
                .map(json_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            let end = obj
                .get("bin_end")
                .map(json_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            format!("{}..{}", start, end)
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
                    format!("{}.{}", prefix, k)
                };
                flatten_json(&key, v, out);
            }
        }
        serde_json::Value::Array(arr) => {
            out.insert(
                if prefix.is_empty() {
                    "length".to_string()
                } else {
                    format!("{}.length", prefix)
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
// YAML parsing
// ============================================================================

fn parse_yaml_metric(content: &str) -> Option<ParsedMetric> {
    let value: serde_yaml::Value = serde_yaml::from_str(content).ok()?;

    if let serde_yaml::Value::Sequence(arr) = &value {
        if let Some(hist) = try_parse_yaml_histogram(arr) {
            return Some(ParsedMetric::Histogram(hist));
        }
        if let Some(ts) = try_parse_yaml_timeseries(arr) {
            return Some(ParsedMetric::Timeseries(ts));
        }
    }

    Some(ParsedMetric::Flat(yaml_to_flat(&value)))
}

fn try_parse_yaml_histogram(arr: &[serde_yaml::Value]) -> Option<Histogram> {
    if arr.is_empty() {
        return None;
    }

    let first = arr.first()?.as_mapping()?;
    let has_bin = first.contains_key(&serde_yaml::Value::String("bin".to_string()));
    let has_bin_start = first.contains_key(&serde_yaml::Value::String("bin_start".to_string()));
    let has_bin_end = first.contains_key(&serde_yaml::Value::String("bin_end".to_string()));

    if !has_bin && !(has_bin_start && has_bin_end) {
        return None;
    }

    let mut bins = Vec::new();
    for item in arr {
        let obj = item.as_mapping()?;
        let label = if let Some(bin) = obj.get(&serde_yaml::Value::String("bin".to_string())) {
            yaml_value_to_string(bin)
        } else {
            let start = obj
                .get(&serde_yaml::Value::String("bin_start".to_string()))
                .map(yaml_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            let end = obj
                .get(&serde_yaml::Value::String("bin_end".to_string()))
                .map(yaml_value_to_string)
                .unwrap_or_else(|| "?".to_string());
            format!("{}..{}", start, end)
        };

        let mut values = IndexMap::new();
        for (k, v) in obj {
            let key_str = k.as_str()?;
            if key_str == "bin" || key_str == "bin_start" || key_str == "bin_end" {
                continue;
            }
            values.insert(key_str.to_string(), yaml_value_to_metric(v));
        }
        bins.push(HistogramBin { label, values });
    }

    Some(Histogram { bins })
}

fn try_parse_yaml_timeseries(arr: &[serde_yaml::Value]) -> Option<Timeseries> {
    if arr.is_empty() {
        return None;
    }

    let first = arr.first()?.as_mapping()?;
    let ts_key = TIMESTAMP_KEYS
        .iter()
        .chain(TIMESTAMP_KEYS_EXACT.iter())
        .find(|&k| first.contains_key(&serde_yaml::Value::String(k.to_string())))?;

    let mut points = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_mapping()?;
        let ts_yaml_key = serde_yaml::Value::String(ts_key.to_string());
        let timestamp = obj.get(&ts_yaml_key)?.as_str()?.to_string();

        let mut values = IndexMap::new();
        for (k, v) in obj {
            let key_str = k.as_str()?;
            if key_str != *ts_key {
                values.insert(key_str.to_string(), yaml_value_to_metric(v));
            }
        }

        points.push(TimeseriesPoint { timestamp, values });
    }

    Some(Timeseries { points })
}

fn yaml_value_to_metric(v: &serde_yaml::Value) -> MetricValue {
    match v {
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                MetricValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                MetricValue::Float(f)
            } else {
                MetricValue::String(n.to_string())
            }
        }
        serde_yaml::Value::String(s) => parse_value(s),
        _ => MetricValue::String(format!("{:?}", v)),
    }
}

fn yaml_value_to_string(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                f.to_string()
            } else {
                n.to_string()
            }
        }
        _ => format!("{:?}", v),
    }
}

fn yaml_to_flat(value: &serde_yaml::Value) -> FlatMetrics {
    let mut metrics = FlatMetrics::new();
    flatten_yaml("", value, &mut metrics);
    metrics
}

fn flatten_yaml(prefix: &str, value: &serde_yaml::Value, out: &mut FlatMetrics) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                let key_str = match k {
                    serde_yaml::Value::String(s) => s.clone(),
                    _ => continue,
                };
                let key = if prefix.is_empty() {
                    key_str
                } else {
                    format!("{}.{}", prefix, key_str)
                };
                flatten_yaml(&key, v, out);
            }
        }
        serde_yaml::Value::Sequence(arr) => {
            out.insert(
                if prefix.is_empty() {
                    "length".to_string()
                } else {
                    format!("{}.length", prefix)
                },
                MetricValue::Int(arr.len() as i64),
            );
        }
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.insert(prefix.to_string(), MetricValue::Int(i));
            } else if let Some(f) = n.as_f64() {
                out.insert(prefix.to_string(), MetricValue::Float(f));
            }
        }
        serde_yaml::Value::String(s) => {
            out.insert(prefix.to_string(), parse_value(s));
        }
        serde_yaml::Value::Bool(b) => {
            out.insert(prefix.to_string(), MetricValue::String(b.to_string()));
        }
        serde_yaml::Value::Null => {}
        serde_yaml::Value::Tagged(t) => {
            flatten_yaml(prefix, &t.value, out);
        }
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
                format!("value{}", i)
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
            record.get(idx).unwrap_or("").to_string()
        } else if let (Some(start_idx), Some(end_idx)) = (bin_start_idx, bin_end_idx) {
            let start = record.get(start_idx).unwrap_or("");
            let end = record.get(end_idx).unwrap_or("");
            format!("{}..{}", start, end)
        } else {
            String::new()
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

fn parse_csv_flat_inner(headers: &[String], mut reader: csv::Reader<&[u8]>) -> Option<ParsedMetric> {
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
                    let key = format!("{}.{}", metric_name, header);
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
