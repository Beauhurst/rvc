//! Metrics capture and comparison.
//!
//! Metrics are text files exported by steps. Any text format is supported.
//! Structured formats (JSON, NDJSON, YAML, CSV) enable additional diff functionality.

mod diff;
mod format;
mod parse;
mod types;

pub use diff::*;
pub use format::*;
pub use parse::{parse_flat, parse_metric};
pub use types::*;

use crate::config::RvcConfig;
use crate::error::{Result, RvcError};
use indexmap::IndexMap;
use std::path::Path;

/// Read a metric file from disk.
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

/// Read current metrics from disk based on config.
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
        assert_eq!(
            MetricFormat::detect("a,b,c\n1,2,3\n4,5,6"),
            MetricFormat::Csv
        );
    }

    #[test]
    fn test_detect_yaml() {
        assert_eq!(
            MetricFormat::detect("accuracy: 0.95\nloss: 0.05"),
            MetricFormat::Yaml
        );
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
        let data = MetricContent::from_content(
            r#"{"train": {"loss": 0.1}, "val": {"loss": 0.2}}"#.to_string(),
        );
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("train.loss"), Some(&MetricValue::Float(0.1)));
        assert_eq!(flat.get("val.loss"), Some(&MetricValue::Float(0.2)));
    }

    #[test]
    fn test_parse_csv_flat() {
        let data =
            MetricContent::from_content("metric,value\naccuracy,0.95\nloss,0.05".to_string());
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("accuracy"), Some(&MetricValue::Float(0.95)));
        assert_eq!(flat.get("loss"), Some(&MetricValue::Float(0.05)));
    }

    #[test]
    fn test_parse_csv_multi_column() {
        let data = MetricContent::from_content(
            "metric,min,max\naccuracy,0.90,0.95\nloss,0.01,0.05".to_string(),
        );
        let flat = parse_flat(&data).unwrap();
        assert_eq!(flat.get("accuracy.min"), Some(&MetricValue::Float(0.90)));
        assert_eq!(flat.get("accuracy.max"), Some(&MetricValue::Float(0.95)));
        assert_eq!(flat.get("loss.min"), Some(&MetricValue::Float(0.01)));
        assert_eq!(flat.get("loss.max"), Some(&MetricValue::Float(0.05)));
    }
}
