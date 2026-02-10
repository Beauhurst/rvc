use crate::error::{Result, RvcError};
use crate::hash::HashAlgorithm;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Lock file structure for rvc.lock
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RvcLock {
    #[serde(default = "default_version")]
    pub version: String,

    /// Hash algorithm used when creating the lock file
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,

    #[serde(default)]
    pub steps: IndexMap<String, StepLock>,
}

fn default_version() -> String {
    "1.0".to_string()
}

/// Locked state for a single step
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepLock {
    pub cmd: String,

    /// Working directory for the step (relative to config dir).
    /// Stored so historical metric diffs can resolve metric paths
    /// without re-reading rvc.yaml from that git ref.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wdir: Option<String>,

    /// Named input data files (keyed by env var name)
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub inputs: IndexMap<String, FileLock>,

    /// Dependency files (keyed by file path)
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub deps: IndexMap<String, FileLock>,

    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub outputs: IndexMap<String, FileLock>,

    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub params: IndexMap<String, String>,

    /// Metric file hashes from the last run (name -> FileLock)
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub metrics: IndexMap<String, FileLock>,
}

/// Locked state for a single file (input or output)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileLock {
    pub path: String,
    pub hash: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,

    /// Only present for outputs with persist: true (omitted if false)
    #[serde(default, skip_serializing_if = "is_false_option")]
    pub persist: Option<bool>,
}

fn is_false_option(v: &Option<bool>) -> bool {
    matches!(v, None | Some(false))
}

impl FileLock {
    pub fn new(path: String, hash: String, size: Option<u64>) -> Self {
        Self {
            path,
            hash,
            size,
            persist: None,
        }
    }

    pub fn with_persist(path: String, hash: String, size: Option<u64>, persist: bool) -> Self {
        Self {
            path,
            hash,
            size,
            persist: if persist { Some(true) } else { None },
        }
    }

    pub fn is_persist(&self) -> bool {
        self.persist.unwrap_or(false)
    }
}

impl RvcLock {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = std::fs::read_to_string(path).map_err(|e| RvcError::FileRead {
            path: path.display().to_string(),
            source: e,
        })?;

        if content.trim().is_empty() {
            return Ok(Self::default());
        }

        serde_yaml::from_str(&content).map_err(|e| RvcError::YamlParse {
            path: path.display().to_string(),
            source: e,
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let content = serde_yaml::to_string(self).map_err(|e| RvcError::YamlParse {
            path: path.display().to_string(),
            source: e,
        })?;

        std::fs::write(path, content).map_err(|e| RvcError::FileWrite {
            path: path.display().to_string(),
            source: e,
        })
    }

    pub fn get_step(&self, name: &str) -> Option<&StepLock> {
        self.steps.get(name)
    }

    pub fn set_step(&mut self, name: String, lock: StepLock) {
        self.steps.insert(name, lock);
    }

    /// Check if the algorithm has changed from what's stored in the lock file
    pub fn algorithm_changed(&self, current: HashAlgorithm) -> bool {
        match &self.algorithm {
            Some(stored) => stored != current.as_str(),
            None => false, // No algorithm stored yet, treat as not changed (will be set on save)
        }
    }

    /// Set the algorithm in the lock file
    pub fn set_algorithm(&mut self, algorithm: HashAlgorithm) {
        self.algorithm = Some(algorithm.as_str().to_string());
    }

    /// Get the stored algorithm name
    pub fn get_algorithm(&self) -> Option<&str> {
        self.algorithm.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_rvc_lock() {
        let yaml = r#"
version: "1.0"
steps:
  prepare:
    cmd: python prepare.py
    inputs:
      RAW_DATA:
        path: data/raw.csv
        hash: abc123
        size: 1024
    deps:
      src/prepare.py:
        path: src/prepare.py
        hash: script999
        size: 512
    outputs:
      PREPARED:
        path: data/prepared.csv
        hash: def456
        size: 2048
    params:
      EPOCHS: "10"
"#;
        let lock: RvcLock = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(lock.version, "1.0");
        assert_eq!(lock.steps.len(), 1);

        let prepare = &lock.steps["prepare"];
        assert_eq!(prepare.cmd, "python prepare.py");
        assert_eq!(prepare.wdir, None);
        assert_eq!(prepare.inputs.len(), 1);
        assert_eq!(prepare.inputs["RAW_DATA"].path, "data/raw.csv");
        assert_eq!(prepare.inputs["RAW_DATA"].hash, "abc123");
        assert_eq!(prepare.deps.len(), 1);
        assert_eq!(prepare.deps["src/prepare.py"].hash, "script999");
        assert_eq!(prepare.outputs["PREPARED"].path, "data/prepared.csv");
        assert_eq!(prepare.params["EPOCHS"], "10");
    }

    #[test]
    fn test_serialize_lock() {
        let mut lock = RvcLock::default();
        lock.set_step(
            "test".to_string(),
            StepLock {
                cmd: "echo hello".to_string(),
                wdir: Some("subdir".to_string()),
                inputs: IndexMap::new(),
                deps: IndexMap::new(),
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "OUTPUT".to_string(),
                        FileLock::new("output.txt".to_string(), "abc123".to_string(), Some(100)),
                    );
                    m
                },
                params: {
                    let mut m = IndexMap::new();
                    m.insert("MODE".to_string(), "fast".to_string());
                    m
                },
                metrics: IndexMap::new(),
            },
        );

        let yaml = serde_yaml::to_string(&lock).unwrap();
        assert!(yaml.contains("test:"));
        assert!(yaml.contains("echo hello"));
        assert!(yaml.contains("OUTPUT:"));
        assert!(yaml.contains("wdir: subdir"));
        assert!(yaml.contains("params:"));
        assert!(yaml.contains("MODE:"));
    }
}
