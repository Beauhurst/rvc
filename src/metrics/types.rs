//! Core types for metrics handling.

use indexmap::IndexMap;

/// Detected format of a metric file.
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
    /// Detect the format of metric content.
    pub fn detect(content: &str) -> Self {
        let trimmed = content.trim();
        let lines: Vec<&str> = trimmed.lines().collect();

        // Try NDJSON first (multiple lines, each is a JSON object)
        if !lines.is_empty() {
            let all_json_objects = lines.iter().all(|line| {
                let l = line.trim();
                l.starts_with('{')
                    && l.ends_with('}')
                    && serde_json::from_str::<serde_json::Value>(l).is_ok()
            });
            if all_json_objects && lines.len() > 1 {
                return MetricFormat::Ndjson;
            }
        }

        // Try JSON (single object or array)
        if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']')))
            && serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
                return MetricFormat::Json;
            }

        // Try CSV before YAML (YAML would match timestamps with colons)
        if lines.len() >= 2 {
            let first_cols = lines[0].split(',').count();
            if first_cols >= 2
                && lines[1..]
                    .iter()
                    .all(|l| l.split(',').count() == first_cols)
            {
                return MetricFormat::Csv;
            }
        }

        // Try YAML (if it parses and has key: value structure)
        if serde_yaml::from_str::<serde_yaml::Value>(trimmed).is_ok() {
            let has_yaml_mapping = trimmed.lines().any(|l| {
                let l = l.trim();
                if let Some(colon_pos) = l.find(':') {
                    let key = l[..colon_pos].trim();
                    !key.is_empty()
                        && !key.contains('T')
                        && !key
                            .chars()
                            .next()
                            .map(|c| c.is_ascii_digit())
                            .unwrap_or(true)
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

    /// Get format name for display.
    pub fn name(self) -> &'static str {
        match self {
            MetricFormat::Json => "json",
            MetricFormat::Ndjson => "ndjson",
            MetricFormat::Yaml => "yaml",
            MetricFormat::Csv => "csv",
            MetricFormat::Text => "text",
        }
    }
}

/// Metric content read from disk or git.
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

/// A parsed numeric value for comparison.
#[derive(Debug, Clone, PartialEq)]
pub enum MetricValue {
    Int(i64),
    Float(f64),
    String(String),
}

impl MetricValue {
    /// Try to extract a numeric value as `f64`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            MetricValue::Float(f) => Some(*f),
            MetricValue::Int(i) => Some(*i as f64),
            MetricValue::String(_) => None,
        }
    }
}

impl std::fmt::Display for MetricValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MetricValue::Int(i) => write!(f, "{i}"),
            MetricValue::Float(v) => write!(f, "{v:.6}"),
            MetricValue::String(s) => write!(f, "{s}"),
        }
    }
}

/// Flat key-value metrics extracted from structured formats.
pub type FlatMetrics = IndexMap<String, MetricValue>;

/// A single point in a timeseries.
#[derive(Debug, Clone)]
pub struct TimeseriesPoint {
    pub timestamp: String,
    pub values: IndexMap<String, MetricValue>,
}

/// Timeseries data.
#[derive(Debug, Clone)]
pub struct Timeseries {
    pub points: Vec<TimeseriesPoint>,
}

impl Timeseries {
    /// Get summary with indices, showing gaps with None entries.
    pub fn summary(&self, n: usize) -> Vec<(usize, Option<&TimeseriesPoint>)> {
        if self.points.is_empty() {
            return vec![];
        }

        let len = self.points.len();

        if len <= n {
            return self
                .points
                .iter()
                .enumerate()
                .map(|(i, p)| (i, Some(p)))
                .collect();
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
                    result.push((last + 1, None));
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
                                result.push((last + 1, None));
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
                    result.push((last + 1, None));
                }
            }
            if last_idx.map(|l| i > l).unwrap_or(true) {
                result.push((i, Some(&self.points[i])));
                last_idx = Some(i);
            }
        }

        result
    }

    /// Get all points.
    pub fn all(&self) -> Vec<(usize, Option<&TimeseriesPoint>)> {
        self.points
            .iter()
            .enumerate()
            .map(|(i, p)| (i, Some(p)))
            .collect()
    }

    /// Get all metric column names.
    pub fn columns(&self) -> Vec<String> {
        if self.points.is_empty() {
            return vec![];
        }
        self.points[0].values.keys().cloned().collect()
    }
}

/// Parsed metric - either flat key-values, timeseries, or histogram.
#[derive(Debug, Clone)]
pub enum ParsedMetric {
    Flat(FlatMetrics),
    Timeseries(Timeseries),
    Histogram(Histogram),
}

/// How a histogram bin is labelled in the source data.
#[derive(Debug, Clone)]
pub enum BinLabel {
    /// A single label (from a `bin` key/column), e.g. `"0..10"` or `"young"`.
    Single(String),
    /// A range (from `bin_start`/`bin_end` keys/columns).
    Range { start: String, end: String },
}

impl BinLabel {
    /// Display string used in plain-text/markdown tables.
    pub fn display(&self) -> String {
        match self {
            BinLabel::Single(s) => s.clone(),
            BinLabel::Range { start, end } => format!("{start}..{end}"),
        }
    }

    /// True when the source used `bin_start`/`bin_end`.
    pub fn is_range(&self) -> bool {
        matches!(self, BinLabel::Range { .. })
    }
}

/// Histogram bin.
#[derive(Debug, Clone)]
pub struct HistogramBin {
    pub label: BinLabel,
    pub values: IndexMap<String, MetricValue>,
}

/// Histogram data.
#[derive(Debug, Clone)]
pub struct Histogram {
    pub bins: Vec<HistogramBin>,
}

/// Common timestamp field names to look for in JSON/YAML.
pub const TIMESTAMP_KEYS: &[&str] = &["timestamp", "time", "datetime", "date"];
pub const TIMESTAMP_KEYS_EXACT: &[&str] = &["ts", "t"];

#[cfg(test)]
mod tests {
    use super::*;

    fn make_point(i: usize) -> TimeseriesPoint {
        let mut values = IndexMap::new();
        values.insert("v".to_string(), MetricValue::Int(i as i64));
        TimeseriesPoint {
            timestamp: format!("t{i}"),
            values,
        }
    }

    fn make_ts(n: usize) -> Timeseries {
        Timeseries {
            points: (0..n).map(make_point).collect(),
        }
    }

    #[test]
    fn summary_empty() {
        let ts = make_ts(0);
        assert!(ts.summary(5).is_empty());
    }

    #[test]
    fn summary_fewer_than_n_returns_all() {
        let ts = make_ts(3);
        let s = ts.summary(10);
        // All 3 points should be present (no gaps)
        let real_points: Vec<usize> = s.iter().filter(|(_, p)| p.is_some()).map(|(i, _)| *i).collect();
        assert_eq!(real_points, vec![0, 1, 2]);
    }

    #[test]
    fn summary_equal_to_n_returns_all() {
        let ts = make_ts(5);
        let s = ts.summary(5);
        let real_points: Vec<usize> = s.iter().filter(|(_, p)| p.is_some()).map(|(i, _)| *i).collect();
        assert_eq!(real_points, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn summary_samples_with_gaps() {
        let ts = make_ts(100);
        let s = ts.summary(10);
        // Should have exactly 10 real points
        let real_count = s.iter().filter(|(_, p)| p.is_some()).count();
        assert_eq!(real_count, 10);
        // Should include first and last indices
        let indices: Vec<usize> = s.iter().filter(|(_, p)| p.is_some()).map(|(i, _)| *i).collect();
        assert_eq!(*indices.first().unwrap(), 0);
        assert_eq!(*indices.last().unwrap(), 99);
    }

    #[test]
    fn summary_gap_markers_are_present() {
        let ts = make_ts(100);
        let s = ts.summary(5);
        // There should be None entries marking gaps between non-consecutive points
        let gap_count = s.iter().filter(|(_, p)| p.is_none()).count();
        assert!(gap_count > 0, "expected gap markers in summary");
    }

    #[test]
    fn summary_single_point() {
        let ts = make_ts(1);
        let s = ts.summary(5);
        assert_eq!(s.len(), 1);
        assert!(s[0].1.is_some());
        assert_eq!(s[0].0, 0);
    }

    #[test]
    fn all_returns_every_point() {
        let ts = make_ts(5);
        let a = ts.all();
        assert_eq!(a.len(), 5);
        for (i, (idx, p)) in a.iter().enumerate() {
            assert_eq!(*idx, i);
            assert!(p.is_some());
        }
    }

    #[test]
    fn columns_from_first_point() {
        let ts = make_ts(3);
        assert_eq!(ts.columns(), vec!["v"]);
    }

    #[test]
    fn columns_empty_series() {
        let ts = make_ts(0);
        assert!(ts.columns().is_empty());
    }

    // ========================================================================
    // MetricValue
    // ========================================================================

    #[test]
    fn metric_value_as_f64() {
        assert_eq!(MetricValue::Int(42).as_f64(), Some(42.0));
        assert_eq!(MetricValue::Float(3.14).as_f64(), Some(3.14));
        assert_eq!(MetricValue::String("x".into()).as_f64(), None);
    }

    #[test]
    fn metric_value_display() {
        assert_eq!(MetricValue::Int(42).to_string(), "42");
        assert_eq!(MetricValue::Float(3.14).to_string(), "3.140000");
        assert_eq!(MetricValue::String("hi".into()).to_string(), "hi");
    }

    // ========================================================================
    // MetricFormat::detect
    // ========================================================================

    #[test]
    fn detect_ndjson() {
        let input = r#"{"a": 1}
{"b": 2}"#;
        assert_eq!(MetricFormat::detect(input), MetricFormat::Ndjson);
    }

    #[test]
    fn detect_single_json_object_not_ndjson() {
        assert_eq!(MetricFormat::detect(r#"{"a": 1}"#), MetricFormat::Json);
    }

    #[test]
    fn detect_json_array() {
        assert_eq!(MetricFormat::detect("[1, 2, 3]"), MetricFormat::Json);
    }

    #[test]
    fn detect_plain_text() {
        assert_eq!(MetricFormat::detect("hello world"), MetricFormat::Text);
    }

    // ========================================================================
    // BinLabel
    // ========================================================================

    #[test]
    fn bin_label_display() {
        assert_eq!(BinLabel::Single("low".into()).display(), "low");
        assert_eq!(
            BinLabel::Range {
                start: "0".into(),
                end: "10".into()
            }
            .display(),
            "0..10"
        );
    }

    #[test]
    fn bin_label_is_range() {
        assert!(!BinLabel::Single("x".into()).is_range());
        assert!(BinLabel::Range {
            start: "0".into(),
            end: "1".into()
        }
        .is_range());
    }
}
