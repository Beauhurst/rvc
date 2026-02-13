use crate::error::{Result, RvcError};
use crate::hash::HashAlgorithm;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Root configuration structure for rvc.yaml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RvcConfig {
    #[serde(default)]
    pub settings: Settings,

    /// Reusable variables that can be referenced as ${VAR_NAME} or ${namespace.VAR_NAME} in steps
    /// Supports both flat and nested (namespaced) variables
    #[serde(default)]
    pub vars: serde_yaml::Value,

    #[serde(default)]
    pub steps: IndexMap<String, StepConfig>,

    /// Flattened variables for substitution (computed after parsing)
    #[serde(skip)]
    pub flat_vars: IndexMap<String, String>,
}

/// Global settings for the pipeline
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Settings {
    /// Hash algorithm: md5, sha256, blake2b
    #[serde(default)]
    pub algorithm: AlgorithmSetting,

    /// Remote storage URL for push/pull (e.g. s3://bucket/prefix)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,

    /// Custom S3 endpoint URL for S3-compatible services (e.g. MinIO, R2).
    /// Optional when AWS configuration already provides an endpoint URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,

    /// AWS region for remote cache operations.
    /// Optional when a default region is resolved by AWS configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AlgorithmSetting {
    #[default]
    Md5,
    Sha256,
    Blake2b,
}

impl From<AlgorithmSetting> for HashAlgorithm {
    fn from(setting: AlgorithmSetting) -> Self {
        match setting {
            AlgorithmSetting::Md5 => HashAlgorithm::Md5,
            AlgorithmSetting::Sha256 => HashAlgorithm::Sha256,
            AlgorithmSetting::Blake2b => HashAlgorithm::Blake2b,
        }
    }
}

/// Output configuration — supports both short form (just a path string)
/// and long form (map with path and optional flags).
///
/// Short: `MODEL: models/model.pkl`
/// Long:  `REPORT: { path: out/report.txt, persist: true }`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OutputConfig {
    Short(String),
    Long {
        path: String,
        #[serde(default)]
        persist: bool,
    },
}

impl OutputConfig {
    pub fn path(&self) -> &str {
        match self {
            OutputConfig::Short(p) => p,
            OutputConfig::Long { path, .. } => path,
        }
    }

    pub fn persist(&self) -> bool {
        match self {
            OutputConfig::Short(_) => false,
            OutputConfig::Long { persist, .. } => *persist,
        }
    }

    /// Mutably access the path for variable substitution.
    pub fn set_path(&mut self, new_path: String) {
        match self {
            OutputConfig::Short(p) => *p = new_path,
            OutputConfig::Long { path, .. } => *path = new_path,
        }
    }
}

/// Metric configuration — just a path to the metric file.
/// Format is auto-detected from content (JSON, YAML, CSV, or plain text).
///
/// Example: `ACCURACY: metrics/accuracy.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MetricConfig(String);

impl MetricConfig {
    pub fn path(&self) -> &str {
        &self.0
    }

    pub fn set_path(&mut self, new_path: String) {
        self.0 = new_path;
    }
}

/// Configuration for a single pipeline step
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepConfig {
    /// Command to execute
    pub cmd: String,

    /// Working directory for the command
    #[serde(default)]
    pub wdir: Option<String>,

    /// Named input data files: ENV_VAR_NAME -> file_path
    /// Hashed, cached, and exposed as environment variables
    #[serde(default)]
    pub inputs: IndexMap<String, String>,

    /// Dependency file paths (e.g. scripts, configs)
    /// Hashed for change detection, but not cached or named
    #[serde(default)]
    pub deps: Vec<String>,

    /// Named outputs: ENV_VAR_NAME -> path (short form) or { path, persist } (long form)
    /// Hashed, cached, and exposed as environment variables
    #[serde(default)]
    pub outputs: IndexMap<String, OutputConfig>,

    /// Named parameters: ENV_VAR_NAME -> value
    /// Exposed as environment variables
    #[serde(default)]
    pub params: IndexMap<String, String>,

    /// Metrics exported by this step (not cached)
    /// Short: `ACCURACY: metrics/acc.json` (flat)
    /// Long: `LOSS: { path: metrics/loss.csv, kind: timeseries }`
    #[serde(default)]
    pub metrics: IndexMap<String, MetricConfig>,

    /// If true, step is skipped during run
    #[serde(default)]
    pub frozen: bool,

    /// If true, step always runs regardless of dependency changes
    #[serde(default)]
    pub always_changed: bool,

    /// If true, step runs in isolation (not in parallel with other steps in the same level)
    #[serde(default)]
    pub sequential: bool,
}

impl StepConfig {
    /// Get environment variables for this step (inputs + outputs + params + metrics)
    pub fn env_vars(&self) -> IndexMap<String, String> {
        let mut env = IndexMap::new();
        for (name, path) in &self.inputs {
            env.insert(name.clone(), path.clone());
        }
        for (name, output) in &self.outputs {
            env.insert(name.clone(), output.path().to_string());
        }
        for (name, value) in &self.params {
            env.insert(name.clone(), value.clone());
        }
        for (name, metric) in &self.metrics {
            env.insert(name.clone(), metric.path().to_string());
        }
        env
    }
}

/// Substitute variables in a string using ${VAR_NAME} or ${namespace.VAR_NAME} syntax
fn substitute_vars(s: &str, vars: &IndexMap<String, String>) -> String {
    let mut result = s.to_string();
    for (name, value) in vars {
        let pattern = format!("${{{name}}}");
        result = result.replace(&pattern, value);
    }
    result
}

/// Flatten nested YAML values into dot-notation keys
/// e.g., { data: { RAW: "file.txt" } } becomes { "data.RAW": "file.txt" }
fn flatten_vars_recursive(
    value: &serde_yaml::Value,
    prefix: &str,
    result: &mut IndexMap<String, String>,
) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                if let serde_yaml::Value::String(key) = k {
                    let new_prefix = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    flatten_vars_recursive(v, &new_prefix, result);
                }
            }
        }
        serde_yaml::Value::String(s) => {
            if !prefix.is_empty() {
                result.insert(prefix.to_string(), s.clone());
            }
        }
        serde_yaml::Value::Number(n) => {
            if !prefix.is_empty() {
                result.insert(prefix.to_string(), n.to_string());
            }
        }
        serde_yaml::Value::Bool(b) => {
            if !prefix.is_empty() {
                result.insert(prefix.to_string(), b.to_string());
            }
        }
        _ => {}
    }
}

/// Flatten nested YAML values and resolve internal variable references
/// First flattens to dot-notation, then resolves ${var} references within values
fn flatten_vars(value: &serde_yaml::Value, result: &mut IndexMap<String, String>) {
    // Step 1: Flatten the structure to dot-notation
    flatten_vars_recursive(value, "", result);

    // Step 2: Resolve variable references within the flattened values
    // Keep iterating until no more substitutions are made (handles chained references)
    let max_iterations = 100; // Prevent infinite loops from circular references
    for _ in 0..max_iterations {
        let mut changed = false;
        let current_vars = result.clone();

        for value in result.values_mut() {
            let new_value = substitute_vars(value, &current_vars);
            if new_value != *value {
                *value = new_value;
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }
}

impl RvcConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RvcError::ConfigNotFound(path.display().to_string())
            } else {
                RvcError::FileRead {
                    path: path.display().to_string(),
                    source: e,
                }
            }
        })?;

        let mut config: RvcConfig =
            serde_yaml::from_str(&content).map_err(|e| RvcError::YamlParse {
                path: path.display().to_string(),
                source: e,
            })?;

        // Apply variable substitution to all steps
        config.apply_vars();

        Ok(config)
    }

    /// Flatten nested vars into dot-notation and apply variable substitution to all steps
    fn apply_vars(&mut self) {
        // Flatten the vars into dot-notation and resolve internal references
        flatten_vars(&self.vars, &mut self.flat_vars);

        if self.flat_vars.is_empty() {
            return;
        }

        for step in self.steps.values_mut() {
            // Substitute in command
            step.cmd = substitute_vars(&step.cmd, &self.flat_vars);

            // Substitute in working directory
            if let Some(ref wdir) = step.wdir {
                step.wdir = Some(substitute_vars(wdir, &self.flat_vars));
            }

            // Substitute in input paths
            for path in step.inputs.values_mut() {
                *path = substitute_vars(path, &self.flat_vars);
            }

            // Substitute in dependency paths
            for path in step.deps.iter_mut() {
                *path = substitute_vars(path, &self.flat_vars);
            }

            // Substitute in output paths
            for output in step.outputs.values_mut() {
                let new_path = substitute_vars(output.path(), &self.flat_vars);
                output.set_path(new_path);
            }

            // Substitute in metric paths
            for metric in step.metrics.values_mut() {
                let new_path = substitute_vars(metric.path(), &self.flat_vars);
                metric.set_path(new_path);
            }

            // Substitute in params
            for value in step.params.values_mut() {
                *value = substitute_vars(value, &self.flat_vars);
            }
        }
    }

    pub fn algorithm(&self) -> HashAlgorithm {
        self.settings.algorithm.clone().into()
    }
}

impl RvcConfig {
    /// Load config from a string
    pub fn from_str(content: &str, path: &str) -> Result<Self> {
        let mut config: RvcConfig =
            serde_yaml::from_str(content).map_err(|e| RvcError::YamlParse {
                path: path.to_string(),
                source: e,
            })?;
        config.apply_vars();
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_rvc_yaml() {
        let yaml = r#"
settings:
  algorithm: sha256

steps:
  prepare:
    cmd: python prepare.py
    inputs:
      RAW_DATA: data/raw.csv
    outputs:
      PREPARED: data/prepared.csv
    params:
      MODE: fast

  train:
    cmd: python train.py
    deps:
      - src/train.py
    inputs:
      DATA: data/prepared.csv
    outputs:
      MODEL: model.pkl
"#;
        let config: RvcConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.steps.len(), 2);
        assert!(config.steps.contains_key("prepare"));
        assert!(config.steps.contains_key("train"));

        // Check settings
        assert!(matches!(
            config.settings.algorithm,
            AlgorithmSetting::Sha256
        ));

        // Check named inputs/outputs
        let prepare = &config.steps["prepare"];
        assert_eq!(
            prepare.inputs.get("RAW_DATA"),
            Some(&"data/raw.csv".to_string())
        );
        assert_eq!(prepare.outputs["PREPARED"].path(), "data/prepared.csv");
        assert_eq!(prepare.params.get("MODE"), Some(&"fast".to_string()));

        // Check deps
        let train = &config.steps["train"];
        assert_eq!(train.deps, vec!["src/train.py"]);
    }

    #[test]
    fn test_env_vars() {
        let yaml = r#"
steps:
  process:
    cmd: python process.py
    inputs:
      INPUT_FILE: data/input.csv
    deps:
      - config.yaml
    outputs:
      OUTPUT_FILE: data/output.csv
    params:
      MODE: fast
"#;
        let config: RvcConfig = serde_yaml::from_str(yaml).unwrap();
        let step = &config.steps["process"];

        let env = step.env_vars();
        assert_eq!(env.get("INPUT_FILE"), Some(&"data/input.csv".to_string()));
        // deps are NOT env vars
        assert_eq!(env.get("config.yaml"), None);
        assert_eq!(env.get("OUTPUT_FILE"), Some(&"data/output.csv".to_string()));
        assert_eq!(env.get("MODE"), Some(&"fast".to_string()));
    }

    #[test]
    fn test_default_algorithm() {
        let yaml = r#"
steps:
  test:
    cmd: echo hello
"#;
        let config: RvcConfig = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(config.settings.algorithm, AlgorithmSetting::Md5));
    }

    #[test]
    fn test_vars_substitution() {
        let yaml = r#"
vars:
  DATA_DIR: data/processed
  MODEL_DIR: models/v1

steps:
  train:
    cmd: python train.py --data ${DATA_DIR}
    inputs:
      DATA: ${DATA_DIR}/train.csv
    deps:
      - ${DATA_DIR}/schema.py
    outputs:
      MODEL: ${MODEL_DIR}/model.pkl
"#;
        let config = RvcConfig::from_str(yaml, "<test>").unwrap();
        let train = &config.steps["train"];

        assert_eq!(train.cmd, "python train.py --data data/processed");
        assert_eq!(
            train.inputs.get("DATA"),
            Some(&"data/processed/train.csv".to_string())
        );
        assert_eq!(train.deps, vec!["data/processed/schema.py"]);
        assert_eq!(train.outputs["MODEL"].path(), "models/v1/model.pkl");
    }

    #[test]
    fn test_namespaced_vars_substitution() {
        let yaml = r#"
vars:
  data:
    RAW: data/raw.txt
    PREPARED: data/prepared.txt
  output:
    REPORT: output/report.txt

steps:
  prepare:
    cmd: cat ${data.RAW} > ${data.PREPARED}
    inputs:
      RAW: ${data.RAW}
    outputs:
      PREPARED: ${data.PREPARED}

  report:
    cmd: echo "Report" > ${output.REPORT}
    inputs:
      INPUT: ${data.PREPARED}
    outputs:
      REPORT: ${output.REPORT}
"#;
        let config = RvcConfig::from_str(yaml, "<test>").unwrap();

        let prepare = &config.steps["prepare"];
        assert_eq!(prepare.cmd, "cat data/raw.txt > data/prepared.txt");
        assert_eq!(prepare.inputs.get("RAW"), Some(&"data/raw.txt".to_string()));
        assert_eq!(prepare.outputs["PREPARED"].path(), "data/prepared.txt");

        let report = &config.steps["report"];
        assert_eq!(
            report.inputs.get("INPUT"),
            Some(&"data/prepared.txt".to_string())
        );
        assert_eq!(report.outputs["REPORT"].path(), "output/report.txt");
    }

    #[test]
    fn test_nested_vars_interpolation() {
        let yaml = r#"
vars:
  base_dir: /project
  data_dir: ${base_dir}/data
  paths:
    data:
      RAW: ${data_dir}/raw.txt
      PREPARED: ${data_dir}/prepared.txt
    output:
      REPORT: ${base_dir}/output/report.txt

steps:
  prepare:
    cmd: cat $RAW > $PREPARED
    inputs:
      RAW: ${paths.data.RAW}
    outputs:
      PREPARED: ${paths.data.PREPARED}

  report:
    cmd: echo "Report" > $REPORT
    inputs:
      INPUT: ${paths.data.PREPARED}
    outputs:
      REPORT: ${paths.output.REPORT}
"#;
        let config = RvcConfig::from_str(yaml, "<test>").unwrap();

        // Check that nested interpolation worked
        let prepare = &config.steps["prepare"];
        assert_eq!(
            prepare.inputs.get("RAW"),
            Some(&"/project/data/raw.txt".to_string())
        );
        assert_eq!(
            prepare.outputs["PREPARED"].path(),
            "/project/data/prepared.txt"
        );

        let report = &config.steps["report"];
        assert_eq!(
            report.inputs.get("INPUT"),
            Some(&"/project/data/prepared.txt".to_string())
        );
        assert_eq!(
            report.outputs["REPORT"].path(),
            "/project/output/report.txt"
        );
    }

    #[test]
    fn test_numeric_and_bool_vars() {
        let yaml = r#"
vars:
  epochs: 20
  learning_rate: 0.001
  verbose: true

steps:
  train:
    cmd: python train.py --epochs ${epochs} --lr ${learning_rate} --verbose ${verbose}
    outputs:
      MODEL: model.pkl
"#;
        let config = RvcConfig::from_str(yaml, "<test>").unwrap();
        let train = &config.steps["train"];
        assert_eq!(
            train.cmd,
            "python train.py --epochs 20 --lr 0.001 --verbose true"
        );
    }
}
