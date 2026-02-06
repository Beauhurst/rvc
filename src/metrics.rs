//! Metrics capture and comparison.
//!
//! Metrics are text files exported by steps. Any text format is supported.
//! Structured formats (JSON, YAML, CSV) enable additional diff functionality.

use crate::config::RvcConfig;
use crate::error::{Result, RvcError};
use indexmap::IndexMap;
use git2::{ObjectType, Repository, StatusOptions};
use std::path::{Path, PathBuf};
use tabled::builder::Builder;
use tabled::settings::Style;

/// Detected format of a metric file
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetricFormat {
    Json,
    Ndjson,
    Yaml,
    Csv,
    #[default]
    Text,
}

impl MetricFormat {
    pub fn detect(content: &str) -> Self {
        let trimmed = content.trim();
        let lines: Vec<&str> = trimmed.lines().collect();

        // Try NDJSON first (multiple lines, each is a JSON object)
        if lines.len() >= 1 {
            let all_json_objects = lines.iter().all(|line| {
                let l = line.trim();
                l.starts_with('{') && l.ends_with('}') && serde_json::from_str::<serde_json::Value>(l).is_ok()
            });
            if all_json_objects && (lines.len() > 1 || !trimmed.contains('\n') && trimmed.starts_with('{')) {
                // It's NDJSON if multiple lines of JSON objects, or single JSON object (treat as NDJSON for consistency)
                if lines.len() > 1 {
                    return MetricFormat::Ndjson;
                }
            }
        }

        // Try JSON (single object or array)
        if (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            if serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
                return MetricFormat::Json;
            }
        }

        // Try CSV before YAML (YAML would match timestamps with colons)
        if lines.len() >= 2 {
            let first_cols = lines[0].split(',').count();
            if first_cols >= 2 && lines[1..].iter().all(|l| l.split(',').count() == first_cols) {
                return MetricFormat::Csv;
            }
        }

        // Try YAML (if it parses and has key: value structure)
        if serde_yaml::from_str::<serde_yaml::Value>(trimmed).is_ok() {
            // Check if it's actually structured YAML (has "key: value" pattern, not just timestamps)
            let has_yaml_mapping = trimmed.lines().any(|l| {
                let l = l.trim();
                if let Some(colon_pos) = l.find(':') {
                    // Key should be simple identifier, not contain T (timestamp) or digits at start
                    let key = l[..colon_pos].trim();
                    !key.is_empty()
                        && !key.contains('T')
                        && !key.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true)
                } else {
                    false
                }
            });
            if has_yaml_mapping {
                return MetricFormat::Yaml;
            }
        }

        MetricFormat::Text
    }
}

/// Metric content read from disk or git
#[derive(Debug, Clone)]
pub struct MetricContent {
    pub content: String,
    pub format: MetricFormat,
}

impl MetricContent {
    pub fn from_content(content: String) -> Self {
        let format = MetricFormat::detect(&content);
        Self { content, format }
    }
}

/// A parsed numeric value for comparison
#[derive(Debug, Clone, PartialEq)]
pub enum MetricValue {
    Int(i64),
    Float(f64),
    String(String),
}

impl std::fmt::Display for MetricValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MetricValue::Int(i) => write!(f, "{}", i),
            MetricValue::Float(v) => write!(f, "{:.6}", v),
            MetricValue::String(s) => write!(f, "{}", s),
        }
    }
}

/// Flat key-value metrics extracted from structured formats
pub type FlatMetrics = IndexMap<String, MetricValue>;

/// A single point in a timeseries
#[derive(Debug, Clone)]
pub struct TimeseriesPoint {
    pub timestamp: String,
    pub values: IndexMap<String, MetricValue>,
}

/// Timeseries data
#[derive(Debug, Clone)]
pub struct Timeseries {
    pub points: Vec<TimeseriesPoint>,
}

impl Timeseries {
    /// Get summary with indices, showing gaps with None entries
    /// Returns (index, Option<&TimeseriesPoint>) - None indicates a gap
    pub fn summary(&self, n: usize) -> Vec<(usize, Option<&TimeseriesPoint>)> {
        if self.points.is_empty() {
            return vec![];
        }

        let len = self.points.len();

        // If we can show all, just return them
        if len <= n {
            return self.points.iter().enumerate().map(|(i, p)| (i, Some(p))).collect();
        }

        // Strategy: head (20%), middle samples (60%), tail (20%)
        let head_count = (n as f64 * 0.2).ceil() as usize;
        let tail_count = (n as f64 * 0.2).ceil() as usize;
        let middle_count = n.saturating_sub(head_count).saturating_sub(tail_count);

        let mut result = Vec::new();
        let mut last_idx: Option<usize> = None;

        // Head points
        for i in 0..head_count.min(len) {
            if let Some(last) = last_idx {
                if i > last + 1 {
                    result.push((last + 1, None)); // gap marker
                }
            }
            result.push((i, Some(&self.points[i])));
            last_idx = Some(i);
        }

        // Middle points (evenly sampled)
        if middle_count > 0 && len > head_count + tail_count {
            let middle_start = head_count;
            let middle_end = len.saturating_sub(tail_count);
            let middle_len = middle_end - middle_start;

            if middle_len > 0 {
                let step = middle_len as f64 / (middle_count + 1) as f64;
                for i in 1..=middle_count {
                    let idx = middle_start + (step * i as f64) as usize;
                    if idx < middle_end {
                        if let Some(last) = last_idx {
                            if idx > last + 1 {
                                result.push((last + 1, None)); // gap marker
                            }
                        }
                        result.push((idx, Some(&self.points[idx])));
                        last_idx = Some(idx);
                    }
                }
            }
        }

        // Tail points
        let tail_start = len.saturating_sub(tail_count);
        for i in tail_start..len {
            if let Some(last) = last_idx {
                if i > last + 1 {
                    result.push((last + 1, None)); // gap marker
                }
            }
            if last_idx.map(|l| i > l).unwrap_or(true) {
                result.push((i, Some(&self.points[i])));
                last_idx = Some(i);
            }
        }

        result
    }

    /// Get all points
    pub fn all(&self) -> Vec<(usize, Option<&TimeseriesPoint>)> {
        self.points.iter().enumerate().map(|(i, p)| (i, Some(p))).collect()
    }

    /// Get all metric column names
    pub fn columns(&self) -> Vec<String> {
        if self.points.is_empty() {
            return vec![];
        }
        self.points[0].values.keys().cloned().collect()
    }
}

/// Parsed metric - either flat key-values, timeseries, or histogram
#[derive(Debug, Clone)]
pub enum ParsedMetric {
    Flat(FlatMetrics),
    Timeseries(Timeseries),
    Histogram(Histogram),
}

/// Histogram bin
#[derive(Debug, Clone)]
pub struct HistogramBin {
    pub label: String,
    pub values: IndexMap<String, MetricValue>,
}

/// Histogram data
#[derive(Debug, Clone)]
pub struct Histogram {
    pub bins: Vec<HistogramBin>,
}

/// Common timestamp field names to look for in JSON/YAML (exact match or contains)
const TIMESTAMP_KEYS: &[&str] = &["timestamp", "time", "datetime", "date"];
const TIMESTAMP_KEYS_EXACT: &[&str] = &["ts", "t"];

/// Read a metric file from disk
pub fn read_metric_file(path: &Path) -> Result<MetricContent> {
    if !path.exists() {
        return Err(RvcError::FileNotFound(path.display().to_string()));
    }

    let content = std::fs::read_to_string(path).map_err(|e| RvcError::FileRead {
        path: path.display().to_string(),
        source: e,
    })?;

    Ok(MetricContent::from_content(content))
}

/// Read current metrics from disk based on config
pub fn read_current_metrics(
    config: &RvcConfig,
    base_dir: &Path,
) -> IndexMap<String, IndexMap<String, MetricContent>> {
    let mut all_metrics = IndexMap::new();

    for (step_name, step_config) in &config.steps {
        if step_config.metrics.is_empty() {
            continue;
        }

        let wdir = step_config
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        let mut step_metrics = IndexMap::new();
        for (metric_name, metric_config) in &step_config.metrics {
            let metric_path = wdir.join(metric_config.path());
            if let Ok(data) = read_metric_file(&metric_path) {
                step_metrics.insert(metric_name.clone(), data);
            }
        }

        if !step_metrics.is_empty() {
            all_metrics.insert(step_name.clone(), step_metrics);
        }
    }

    all_metrics
}

/// Parse structured metrics - returns either flat or timeseries
pub fn parse_metric(data: &MetricContent) -> Option<ParsedMetric> {
    match data.format {
        MetricFormat::Json => parse_json_metric(&data.content),
        MetricFormat::Ndjson => parse_ndjson_metric(&data.content),
        MetricFormat::Yaml => parse_yaml_metric(&data.content),
        MetricFormat::Csv => parse_csv_metric(&data.content),
        MetricFormat::Text => None,
    }
}

/// Parse structured metrics into flat key-values for comparison (legacy)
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

/// Convert timeseries to flat metrics (last values + summary stats)
fn timeseries_to_flat(ts: &Timeseries) -> FlatMetrics {
    let mut flat = FlatMetrics::new();

    if ts.points.is_empty() {
        return flat;
    }

    // Add count
    flat.insert("_count".to_string(), MetricValue::Int(ts.points.len() as i64));

    // Add start/end timestamps
    flat.insert("_start".to_string(), MetricValue::String(ts.points[0].timestamp.clone()));
    flat.insert("_end".to_string(), MetricValue::String(ts.points[ts.points.len() - 1].timestamp.clone()));

    // Add last values for each metric
    let last = &ts.points[ts.points.len() - 1];
    for (k, v) in &last.values {
        flat.insert(k.clone(), v.clone());
    }

    flat
}

fn parse_ndjson_metric(content: &str) -> Option<ParsedMetric> {
    // Parse each line as a JSON object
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

    // Try to parse as histogram or timeseries (same logic as JSON array)
    if let Some(hist) = try_parse_json_histogram(&objects) {
        return Some(ParsedMetric::Histogram(hist));
    }
    if let Some(ts) = try_parse_json_timeseries(&objects) {
        return Some(ParsedMetric::Timeseries(ts));
    }

    // If single object, treat as flat metrics
    if objects.len() == 1 {
        return Some(ParsedMetric::Flat(json_to_flat(&objects[0])));
    }

    None
}

fn parse_json_metric(content: &str) -> Option<ParsedMetric> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;

    // Check if it's a histogram or timeseries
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
            let start = obj.get("bin_start").map(json_value_to_string).unwrap_or_else(|| "?".to_string());
            let end = obj.get("bin_end").map(json_value_to_string).unwrap_or_else(|| "?".to_string());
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

    // Check first element for timestamp key
    let first = arr.first()?.as_object()?;
    let ts_key = TIMESTAMP_KEYS.iter().chain(TIMESTAMP_KEYS_EXACT.iter())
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

fn parse_yaml_metric(content: &str) -> Option<ParsedMetric> {
    let value: serde_yaml::Value = serde_yaml::from_str(content).ok()?;

    // Check if it's a histogram or timeseries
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

    // Check first element for timestamp key
    let first = arr.first()?.as_mapping()?;
    let ts_key = TIMESTAMP_KEYS.iter().chain(TIMESTAMP_KEYS_EXACT.iter())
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

fn parse_csv_metric(content: &str) -> Option<ParsedMetric> {
    // First, peek at the data to determine if it has headers
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 2 {
        return None;
    }

    let first_line = lines[0];
    let first_col = first_line.split(',').next().unwrap_or("");

    // Check if first value looks like a timestamp (headerless timeseries)
    let first_is_timestamp = looks_like_timestamp(first_col);

    if first_is_timestamp {
        // Headerless timeseries: first column is timestamp, others are values
        return parse_csv_timeseries_headerless(content);
    }

    // Has headers
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(content.as_bytes());

    let headers: Vec<String> = reader.headers().ok()?.iter().map(|s| s.to_string()).collect();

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

    // Detect if first column header is timestamp-like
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
    // ISO 8601 format
    if s.contains('T') && (s.contains('-') || s.contains(':')) {
        return true;
    }
    // Unix timestamp (large number)
    if let Ok(n) = s.parse::<i64>() {
        return n > 1_000_000_000; // After year 2001
    }
    // Date-like patterns
    if s.len() >= 10 && (s.contains('-') || s.contains('/')) {
        return true;
    }
    false
}

fn parse_csv_timeseries_headerless(content: &str) -> Option<ParsedMetric> {
    let mut points = Vec::new();
    let col_count = content.lines().next()?.split(',').count();

    // Generate column names: value, value2, value3, etc.
    let col_names: Vec<String> = (1..col_count)
        .map(|i| if i == 1 { "value".to_string() } else { format!("value{}", i) })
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

fn parse_csv_histogram(
    headers: &[String],
    mut reader: csv::Reader<&[u8]>,
) -> Option<ParsedMetric> {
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
            "".to_string()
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
    // First column is metric name, second column is value
    // Additional columns use header names as suffixes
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
            // For arrays, just store the length
            out.insert(
                if prefix.is_empty() { "length".to_string() } else { format!("{}.length", prefix) },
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
                if prefix.is_empty() { "length".to_string() } else { format!("{}.length", prefix) },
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

fn parse_value(s: &str) -> MetricValue {
    if let Ok(i) = s.parse::<i64>() {
        return MetricValue::Int(i);
    }
    if let Ok(f) = s.parse::<f64>() {
        return MetricValue::Float(f);
    }
    MetricValue::String(s.to_string())
}

// ============================================================================
// Git integration for diffs
// ============================================================================

/// Git repository state
pub struct GitState {
    pub has_uncommitted: bool,
    pub current_branch: String,
    pub default_branch: String,
}

impl GitState {
    pub fn detect(repo_dir: &Path) -> Option<Self> {
        let repo = open_repo(repo_dir)?;

        let mut status_opts = StatusOptions::new();
        status_opts.include_untracked(true).recurse_untracked_dirs(true);
        let statuses = repo.statuses(Some(&mut status_opts)).ok()?;
        let has_uncommitted = statuses.iter().any(|e| !e.status().is_empty());

        let current_branch = repo
            .head()
            .ok()
            .and_then(|h| h.shorthand().map(|s| s.to_string()))
            .unwrap_or_else(|| "HEAD".to_string());

        let default_branch = detect_default_branch(&repo);

        Some(Self {
            has_uncommitted,
            current_branch,
            default_branch,
        })
    }
}

fn detect_default_branch(repo: &Repository) -> String {
    if let Ok(head) = repo.find_reference("refs/remotes/origin/HEAD") {
        if let Some(target) = head.symbolic_target() {
            if let Some(branch) = target.strip_prefix("refs/remotes/origin/") {
                return branch.to_string();
            }
        }
    }

    if repo.find_reference("refs/heads/main").is_ok() {
        "main".to_string()
    } else {
        "master".to_string()
    }
}

fn git_root(repo_dir: &Path) -> Option<PathBuf> {
    let repo = open_repo(repo_dir)?;
    repo.workdir().map(|p| p.to_path_buf())
}

fn open_repo(repo_dir: &Path) -> Option<Repository> {
    Repository::discover(repo_dir).ok()
}

/// Read a file from a git ref
pub fn read_file_from_ref(repo_dir: &Path, git_ref: &str, file_path: &str) -> Option<String> {
    let repo = open_repo(repo_dir)?;
    let obj = repo.revparse_single(git_ref).ok()?;
    let tree = obj.peel_to_tree().ok()?;
    let entry = tree.get_path(Path::new(file_path)).ok()?;
    if entry.kind()? != ObjectType::Blob {
        return None;
    }
    let blob = repo.find_blob(entry.id()).ok()?;
    std::str::from_utf8(blob.content()).ok().map(|s| s.to_string())
}

/// Read rvc.lock from a git ref
pub fn read_lock_from_ref(repo_dir: &Path, git_ref: &str) -> Option<String> {
    read_file_from_ref(repo_dir, git_ref, "rvc.lock")
}

/// Read metrics from a git ref using lock + config (for wdir resolution)
pub fn read_metrics_from_ref(
    repo_dir: &Path,
    git_ref: &str,
    config_path: &Path,
) -> IndexMap<String, IndexMap<String, MetricContent>> {
    let mut all_metrics = IndexMap::new();

    let git_root = git_root(repo_dir).unwrap_or_else(|| repo_dir.to_path_buf());
    let config_abs = if config_path.is_absolute() {
        config_path.to_path_buf()
    } else {
        git_root.join(config_path)
    };
    let config_rel = config_abs
        .strip_prefix(&git_root)
        .unwrap_or(config_abs.as_path());
    let config_dir = config_rel.parent().unwrap_or_else(|| Path::new(""));
    let config_rel_dir = if config_dir.as_os_str().is_empty() {
        Path::new("")
    } else {
        config_dir
    };

    // Load lock from the config directory
    let lock_ref_path = if config_rel_dir.as_os_str().is_empty() {
        "rvc.lock".to_string()
    } else {
        config_rel_dir.join("rvc.lock").to_string_lossy().to_string()
    };
    let lock_content = match read_file_from_ref(&git_root, git_ref, &lock_ref_path) {
        Some(c) => c,
        None => return all_metrics,
    };
    let lock: crate::lock::RvcLock = match serde_yaml::from_str(&lock_content) {
        Ok(l) => l,
        Err(_) => return all_metrics,
    };

    // Load config for wdir resolution
    let config_ref_path = config_rel.to_string_lossy().to_string();
    let config_content = match read_file_from_ref(&git_root, git_ref, &config_ref_path) {
        Some(c) => c,
        None => return all_metrics,
    };
    let config = match RvcConfig::from_str(&config_content, &config_ref_path) {
        Ok(c) => c,
        Err(_) => return all_metrics,
    };

    // Resolve metrics based on lock + config wdir
    for (step_name, step_lock) in &lock.steps {
        let step_config = match config.steps.get(step_name) {
            Some(s) => s,
            None => continue,
        };
        if step_lock.metrics.is_empty() {
            continue;
        }

        let wdir = step_config
            .wdir
            .as_ref()
            .map(|w| Path::new(w))
            .unwrap_or_else(|| Path::new(""));
        let base_dir = config_rel_dir.join(wdir);

        let mut step_metrics = IndexMap::new();
        for (metric_name, file_lock) in &step_lock.metrics {
            let metric_path = base_dir.join(&file_lock.path).to_string_lossy().to_string();
            if let Some(content) = read_file_from_ref(&git_root, git_ref, &metric_path) {
                step_metrics.insert(metric_name.clone(), MetricContent::from_content(content));
            }
        }

        if !step_metrics.is_empty() {
            all_metrics.insert(step_name.clone(), step_metrics);
        }
    }

    all_metrics
}

/// Determine default diff targets based on git state
pub fn default_diff_targets(state: &GitState) -> (String, String) {
    if state.has_uncommitted {
        // Compare working dir to HEAD
        ("HEAD".to_string(), "(working)".to_string())
    } else if state.current_branch != state.default_branch {
        // Compare current branch to default branch
        (state.default_branch.clone(), state.current_branch.clone())
    } else {
        // On default branch, compare HEAD to previous commit
        ("HEAD~1".to_string(), "HEAD".to_string())
    }
}

// ============================================================================
// Formatting
// ============================================================================

/// Format metrics for display (raw content)
pub fn format_metric(step_name: &str, metric_name: &str, data: &MetricContent) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{} ({})\n", step_name, metric_name, format_name(data.format)));

    for line in data.content.lines() {
        out.push_str(&format!("  {}\n", line));
    }

    out
}

/// Format parsed metrics (flat or timeseries)
pub fn format_parsed_metric(step_name: &str, metric_name: &str, parsed: &ParsedMetric) -> String {
    format_parsed_metric_with_options(step_name, metric_name, parsed, 12, false, false)
}

/// Format parsed metrics with options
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

/// Format parsed metrics as markdown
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

pub fn format_histogram_diff_markdown(base: &Histogram, current: &Histogram) -> String {
    // Collect all columns from both histograms
    let mut columns: Vec<String> = base
        .bins
        .iter()
        .chain(current.bins.iter())
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    // Collect all bin labels, preserving order from base then current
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

    // Build lookup maps
    let base_map: std::collections::HashMap<&str, &HistogramBin> =
        base.bins.iter().map(|b| (b.label.as_str(), b)).collect();
    let curr_map: std::collections::HashMap<&str, &HistogramBin> =
        current.bins.iter().map(|b| (b.label.as_str(), b)).collect();

    let mut builder = Builder::default();

    // Header row
    let mut header = vec!["bin".to_string()];
    for col in &columns {
        header.push(format!("base.{}", col));
        header.push(format!("curr.{}", col));
        header.push("Δ".to_string());
    }
    builder.push_record(header);

    // Data rows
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
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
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
            None => {
                rows.push(vec!["...".to_string(); headers.len()]);
            }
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

pub fn format_timeseries_diff_markdown(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };

    let start_delta = match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => "".to_string(),
    };
    let end_delta = match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => "".to_string(),
    };
    let duration_delta = match (parse_timestamp(base_end), parse_timestamp(base_start), parse_timestamp(curr_end), parse_timestamp(curr_start)) {
        (Some(be), Some(bs), Some(ce), Some(cs)) => format_timedelta((ce - cs) - (be - bs)),
        _ => "".to_string(),
    };
    let points_delta = (current.points.len() as i64) - (base.points.len() as i64);

    let mut header_builder = Builder::default();
    header_builder.push_record(["field", "base", "current", "Δ"]);
    header_builder.push_record([
        "start",
        format_human_timestamp(base_start).as_str(),
        format_human_timestamp(curr_start).as_str(),
        start_delta.as_str(),
    ]);
    header_builder.push_record([
        "end",
        format_human_timestamp(base_end).as_str(),
        format_human_timestamp(curr_end).as_str(),
        end_delta.as_str(),
    ]);
    header_builder.push_record([
        "duration",
        base_duration.as_str(),
        curr_duration.as_str(),
        duration_delta.as_str(),
    ]);
    header_builder.push_record([
        "points",
        base.points.len().to_string().as_str(),
        current.points.len().to_string().as_str(),
        points_delta.to_string().as_str(),
    ]);
    let header_table = header_builder.build().with(Style::markdown()).to_string();

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    let time_label = if show_timestamps { "time" } else { "Δt" };
    let mut headers = Vec::new();
    headers.push(time_label.to_string());
    for col in &columns {
        headers.push(format!("base.{}", col));
        headers.push(format!("curr.{}", col));
        headers.push("Δ".to_string());
    }

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);
    let mut rows = Vec::new();
    for (delta_display, base_point, curr_point) in samples {
        let mut row = Vec::new();
        row.push(delta_display);
        for col in &columns {
            let base_val = base_point.and_then(|p| p.values.get(col));
            let curr_val = curr_point.and_then(|p| p.values.get(col));
            let base_str = base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };
            row.push(base_str);
            row.push(curr_str);
            row.push(delta);
        }
        rows.push(row);
    }

    let mut builder = Builder::default();
    builder.push_record(headers);
    for row in rows {
        builder.push_record(row);
    }
    let table = builder.build().with(Style::markdown()).to_string();

    format!("{}\n\n{}", header_table, table)
}


/// Convert parsed metrics to JSON for output
pub fn parsed_metric_to_json(parsed: &ParsedMetric, points: usize, show_all: bool) -> serde_json::Value {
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
                        obj.insert("timestamp".to_string(), serde_json::Value::String(point.timestamp.clone()));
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

pub fn metric_value_to_json(value: &MetricValue) -> serde_json::Value {
    match value {
        MetricValue::Int(i) => serde_json::Value::Number((*i).into()),
        MetricValue::Float(f) => serde_json::Value::Number(serde_json::Number::from_f64(*f).unwrap_or_else(|| serde_json::Number::from(0))),
        MetricValue::String(s) => serde_json::Value::String(s.clone()),
    }
}

/// Format parsed flat metrics
pub fn format_flat_metrics(step_name: &str, metric_name: &str, metrics: &FlatMetrics) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{}\n", step_name, metric_name));

    for (k, v) in metrics {
        out.push_str(&format!("  {}: {}\n", k, v));
    }

    out
}

/// Format timeseries with summary (configurable points)
pub fn format_timeseries(step_name: &str, metric_name: &str, ts: &Timeseries) -> String {
    format_timeseries_with_options(step_name, metric_name, ts, 12, false, false)
}

/// Format timeseries with configurable options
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

    // Header
    let time_header = if show_timestamps { "timestamp" } else { "Δt" };
    out.push_str(&format!("  {:>32}", time_header));
    for col in &columns {
        out.push_str(&format!(" {:>12}", truncate(col, 12)));
    }
    out.push('\n');

    // Separator
    out.push_str(&format!("  {:->32}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12}", ""));
    }
    out.push('\n');

    // Data rows (Δt always from start)
    let start_time = parse_timestamp(start_ts);

    for (_idx, point_opt) in &summary {
        match point_opt {
            None => {
                // Gap marker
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

fn format_timedelta_from_start(timestamp: &str, start: Option<i128>) -> String {
    let current = parse_timestamp(timestamp);
    match (start, current) {
        (Some(s), Some(c)) => format_timedelta(c - s),
        _ => "".to_string(),
    }
}

fn format_timeseries_diff(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let mut out = String::new();

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let start_delta = match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let end_delta = match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let duration_delta = match (
        parse_timestamp(base_end).and_then(|e| parse_timestamp(base_start).map(|s| e - s)),
        parse_timestamp(curr_end).and_then(|e| parse_timestamp(curr_start).map(|s| e - s)),
    ) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let count_delta = current.points.len() as isize - base.points.len() as isize;

    out.push_str(&format!(
        "start: {} → {} {}\n",
        format_human_timestamp(base_start),
        format_human_timestamp(curr_start),
        start_delta
    ));
    out.push_str(&format!(
        "end: {} → {} {}\n",
        format_human_timestamp(base_end),
        format_human_timestamp(curr_end),
        end_delta
    ));
    out.push_str(&format!(
        "duration: {} → {} {}\n",
        base_duration,
        curr_duration,
        duration_delta
    ));
    out.push_str(&format!(
        "points: {} → {} ({:+})\n",
        base.points.len(),
        current.points.len(),
        count_delta
    ));

    let time_label = if show_timestamps { "time" } else { "Δt" };
    out.push_str(&format!("{:>10}", time_label));
    for col in &columns {
        out.push(' ');
        out.push_str(&format!("{:>12} {:>12} {:>10}",
            truncate(&format!("base.{}", col), 12),
            truncate(&format!("curr.{}", col), 12),
            "Δ"
        ));
    }
    out.push('\n');

    out.push_str(&format!("{:->10}", ""));
    for _ in &columns {
        out.push(' ');
        out.push_str(&format!("{:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);

    for (delta_display, base_point, curr_point) in samples {
        out.push_str(&format!("{:>10}", truncate(&delta_display, 10)));

        for col in &columns {
            let base_val = base_point.and_then(|p| p.values.get(col));
            let curr_val = curr_point.and_then(|p| p.values.get(col));
            let base_str = base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };

            out.push(' ');
            out.push_str(&format!("{:>12} {:>12} {:>10}", truncate(&base_str, 12), truncate(&curr_str, 12), truncate(&delta, 10)));
        }
        out.push('\n');
    }

    out
}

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

    let base_times: Vec<Option<i128>> = base
        .points
        .iter()
        .map(|p| parse_timestamp(&p.timestamp))
        .collect();
    let curr_times: Vec<Option<i128>> = current
        .points
        .iter()
        .map(|p| parse_timestamp(&p.timestamp))
        .collect();

    let base_time_range = range_from_times(&base_times);
    let curr_time_range = range_from_times(&curr_times);

    let duration_base = base_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_curr = curr_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_max = duration_base.max(duration_curr);

    let mut out = Vec::new();

    for i in 0..sample_count {
        let frac = if sample_count <= 1 { 0.0 } else { i as f64 / (sample_count - 1) as f64 };

        let delta = if duration_max > 0 {
            (duration_max as f64 * frac) as i128
        } else {
            0
        };

        let base_point = resample_point_by_delta(base, &base_times, delta, duration_base);
        let curr_point = resample_point_by_delta(current, &curr_times, delta, duration_curr);

        let delta_display = if show_timestamps {
            base_point
                .or(curr_point)
                .map(|p| format_human_timestamp(&p.timestamp))
                .unwrap_or_default()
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

    // If this series is shorter than the requested delta, return None
    // This shows empty placeholder when one series finishes early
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

pub fn timeseries_diff_to_json(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> serde_json::Value {
    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => e - s,
        _ => 0,
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => e - s,
        _ => 0,
    };

    let base_meta = serde_json::json!({
        "start": format_human_timestamp(base_start),
        "end": format_human_timestamp(base_end),
        "duration": format_timedelta(base_duration),
        "points": base.points.len()
    });
    let current_meta = serde_json::json!({
        "start": format_human_timestamp(curr_start),
        "end": format_human_timestamp(curr_end),
        "duration": format_timedelta(curr_duration),
        "points": current.points.len()
    });
    let delta_meta = serde_json::json!({
        "start": match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
            (Some(b), Some(c)) => format_timedelta(c - b),
            _ => "".to_string(),
        },
        "end": match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
            (Some(b), Some(c)) => format_timedelta(c - b),
            _ => "".to_string(),
        },
        "duration": format_timedelta(curr_duration - base_duration),
        "points": (current.points.len() as i64) - (base.points.len() as i64)
    });

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);
    let mut sample_values = Vec::new();

    for (delta_label, base_point, curr_point) in samples {
        let mut entry = serde_json::Map::new();
        entry.insert("delta".to_string(), serde_json::Value::String(delta_label));

        let mut base_vals = serde_json::Map::new();
        let mut curr_vals = serde_json::Map::new();
        let mut delta_vals = serde_json::Map::new();

        let mut columns = base.columns();
        for col in current.columns() {
            if !columns.contains(&col) {
                columns.push(col);
            }
        }

        for col in columns {
            let base_val = base_point.and_then(|p| p.values.get(&col));
            let curr_val = curr_point.and_then(|p| p.values.get(&col));
            let base_json = base_val.map(metric_value_to_json).unwrap_or(serde_json::Value::Null);
            let curr_json = curr_val.map(metric_value_to_json).unwrap_or(serde_json::Value::Null);
            let delta_json = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => serde_json::Value::String(compute_delta(bv, cv)),
                _ => serde_json::Value::Null,
            };
            base_vals.insert(col.clone(), base_json);
            curr_vals.insert(col.clone(), curr_json);
            delta_vals.insert(col, delta_json);
        }

        entry.insert("base".to_string(), serde_json::Value::Object(base_vals));
        entry.insert("current".to_string(), serde_json::Value::Object(curr_vals));
        entry.insert("delta_values".to_string(), serde_json::Value::Object(delta_vals));

        sample_values.push(serde_json::Value::Object(entry));
    }

    serde_json::json!({
        "kind": "timeseries",
        "base": base_meta,
        "current": current_meta,
        "delta": delta_meta,
        "samples": sample_values
    })
}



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

pub fn format_human_timestamp(timestamp: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    }
    timestamp.to_string()
}

fn parse_timestamp(timestamp: &str) -> Option<i128> {
    // Try RFC3339
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(timestamp) {
        return Some(dt.timestamp_micros() as i128);
    }

    // Try numeric timestamps
    let trimmed = timestamp.trim();
    if trimmed.chars().all(|c| c.is_ascii_digit() || c == '.') {
        if let Ok(v) = trimmed.parse::<f64>() {
            // Heuristic: if value is large, treat as milliseconds or microseconds
            let micros = if v > 1e12 { v } else if v > 1e9 { v * 1_000.0 } else { v * 1_000_000.0 };
            return Some(micros as i128);
        }
    }

    None
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max - 1])
    }
}

fn format_name(format: MetricFormat) -> &'static str {
    match format {
        MetricFormat::Json => "json",
        MetricFormat::Ndjson => "ndjson",
        MetricFormat::Yaml => "yaml",
        MetricFormat::Csv => "csv",
        MetricFormat::Text => "text",
    }
}

/// Format a diff between two metric values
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

    // Collect all step/metric combinations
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
                let base_parsed = base_opt.and_then(parse_metric).map(|p| filter_parsed_metric(&p, label_filter));
                let curr_parsed = curr_opt.and_then(parse_metric).map(|p| filter_parsed_metric(&p, label_filter));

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
                        let curr_summary = format_timeseries_with_options(
                            "",
                            "",
                            &ct,
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Flat(cf))) => {
                        out.push_str("  base (timeseries):\n");
                        let base_summary = format_timeseries_with_options(
                            "",
                            "",
                            &bt,
                            points,
                            show_all,
                            show_timestamps,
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
                        let curr_summary = format_timeseries_with_options(
                            "",
                            "",
                            &ct,
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), None) => {
                        out.push_str("  base:\n");
                        let base_summary = format_timeseries_with_options(
                            "",
                            "",
                            &bt,
                            points,
                            show_all,
                            show_timestamps,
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

fn format_histogram_diff(base: &Histogram, current: &Histogram) -> String {
    let mut out = String::new();

    // Collect all columns from both histograms
    let mut columns: Vec<String> = base
        .bins
        .iter()
        .chain(current.bins.iter())
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    // Collect all bin labels, preserving order from base then current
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

    // Build lookup maps
    let base_map: std::collections::HashMap<&str, &HistogramBin> =
        base.bins.iter().map(|b| (b.label.as_str(), b)).collect();
    let curr_map: std::collections::HashMap<&str, &HistogramBin> =
        current.bins.iter().map(|b| (b.label.as_str(), b)).collect();

    // Header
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

    // Separator
    out.push_str(&format!("  {:->12}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    // Data rows
    for label in &bin_labels {
        let base_bin = base_map.get(label.as_str());
        let curr_bin = curr_map.get(label.as_str());

        out.push_str(&format!("  {:>12}", truncate(label, 12)));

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
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };

            out.push_str(&format!(
                " {:>12} {:>12} {:>10}",
                truncate(&base_str, 12),
                truncate(&curr_str, 12),
                truncate(&delta, 10)
            ));
        }
        out.push('\n');
    }

    out
}

fn format_flat_compare(base: &FlatMetrics, current: &FlatMetrics) -> String {
    let mut out = String::new();

    // Collect all keys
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

pub fn compute_delta(base: &MetricValue, current: &MetricValue) -> String {
    match (base, current) {
        (MetricValue::Int(b), MetricValue::Int(c)) => {
            let diff = c - b;
            format!("{:+}", diff)
        }
        (MetricValue::Float(b), MetricValue::Float(c)) => {
            let diff = c - b;
            format!("{:+.4}", diff)
        }
        (MetricValue::Int(b), MetricValue::Float(c)) => {
            let bf = *b as f64;
            let diff = c - bf;
            format!("{:+.4}", diff)
        }
        (MetricValue::Float(b), MetricValue::Int(c)) => {
            let cf = *c as f64;
            let diff = cf - b;
            format!("{:+.4}", diff)
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_json() {
        assert_eq!(MetricFormat::detect(r#"{"a": 1}"#), MetricFormat::Json);
        assert_eq!(MetricFormat::detect(r#"[1, 2, 3]"#), MetricFormat::Json);
    }

    #[test]
    fn test_detect_csv() {
        assert_eq!(MetricFormat::detect("a,b,c\n1,2,3\n4,5,6"), MetricFormat::Csv);
    }

    #[test]
    fn test_detect_yaml() {
        assert_eq!(MetricFormat::detect("accuracy: 0.95\nloss: 0.05"), MetricFormat::Yaml);
    }

    #[test]
    fn test_parse_json_flat() {
        let data = MetricContent::from_content(r#"{"accuracy": 0.95, "loss": 0.05}"#.to_string());
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("accuracy"), Some(&MetricValue::Float(0.95)));
        assert_eq!(flat.get("loss"), Some(&MetricValue::Float(0.05)));
    }

    #[test]
    fn test_parse_nested_json() {
        let data = MetricContent::from_content(r#"{"train": {"loss": 0.1}, "val": {"loss": 0.2}}"#.to_string());
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("train.loss"), Some(&MetricValue::Float(0.1)));
        assert_eq!(flat.get("val.loss"), Some(&MetricValue::Float(0.2)));
    }

    #[test]
    fn test_parse_csv_flat() {
        // Two columns: first is metric name, second is value
        let data = MetricContent::from_content("metric,value\naccuracy,0.95\nloss,0.05".to_string());
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("accuracy"), Some(&MetricValue::Float(0.95)));
        assert_eq!(flat.get("loss"), Some(&MetricValue::Float(0.05)));
    }

    #[test]
    fn test_parse_csv_multi_column() {
        // Multiple value columns: metric name + header suffixes
        let data = MetricContent::from_content("metric,min,max\naccuracy,0.90,0.95\nloss,0.01,0.05".to_string());
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("accuracy.min"), Some(&MetricValue::Float(0.90)));
        assert_eq!(flat.get("accuracy.max"), Some(&MetricValue::Float(0.95)));
        assert_eq!(flat.get("loss.min"), Some(&MetricValue::Float(0.01)));
        assert_eq!(flat.get("loss.max"), Some(&MetricValue::Float(0.05)));
    }
}
