use crate::config::StepConfig;
use crate::error::Result;
use crate::hash::{get_path_size, hash_path, HashAlgorithm};
use crate::lock::{FileLock, RvcLock, StepLock};
use indexmap::IndexMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepStatus {
    UpToDate,
    CmdChanged,
    InputsChanged(Vec<String>),
    InputsMissing(Vec<String>),
    DepsChanged(Vec<String>),
    DepsMissing(Vec<String>),
    ParamsChanged(Vec<String>),
    UpstreamChanged(Vec<String>),
    OutputsMissing(Vec<String>),
    OutputsChanged(Vec<String>),
    MetricsMissing(Vec<String>),
    MetricsChanged(Vec<String>),
    NewStep,
    Frozen,
    AlwaysRun,
    AlgorithmChanged,
}

impl StepStatus {
    pub fn needs_run(&self) -> bool {
        !matches!(self, StepStatus::UpToDate | StepStatus::Frozen)
    }

    pub fn description(&self) -> String {
        match self {
            StepStatus::UpToDate => "up to date".to_string(),
            StepStatus::CmdChanged => "command changed".to_string(),
            StepStatus::InputsChanged(inputs) => {
                format!("inputs changed: {}", inputs.join(", "))
            }
            StepStatus::InputsMissing(inputs) => {
                format!("inputs missing: {}", inputs.join(", "))
            }
            StepStatus::DepsChanged(deps) => {
                format!("deps changed: {}", deps.join(", "))
            }
            StepStatus::DepsMissing(deps) => {
                format!("deps missing: {}", deps.join(", "))
            }
            StepStatus::ParamsChanged(params) => {
                format!("params changed: {}", params.join(", "))
            }
            StepStatus::UpstreamChanged(steps) => {
                format!("upstream changed: {}", steps.join(", "))
            }
            StepStatus::OutputsMissing(outputs) => {
                format!("outputs missing: {}", outputs.join(", "))
            }
            StepStatus::OutputsChanged(outputs) => {
                format!("outputs changed: {}", outputs.join(", "))
            }
            StepStatus::MetricsMissing(metrics) => {
                format!("metrics missing: {}", metrics.join(", "))
            }
            StepStatus::MetricsChanged(metrics) => {
                format!("metrics changed: {}", metrics.join(", "))
            }
            StepStatus::NewStep => "new step".to_string(),
            StepStatus::Frozen => "frozen".to_string(),
            StepStatus::AlwaysRun => "always changed".to_string(),
            StepStatus::AlgorithmChanged => "hash algorithm changed".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Step {
    pub name: String,
    pub config: StepConfig,
}

impl Step {
    pub fn new(name: String, config: StepConfig) -> Self {
        Self { name, config }
    }

    pub fn check_status(
        &self,
        lock: &RvcLock,
        base_dir: &Path,
        algorithm: HashAlgorithm,
    ) -> Result<StepStatus> {
        if self.config.frozen {
            return Ok(StepStatus::Frozen);
        }

        if self.config.always_changed {
            return Ok(StepStatus::AlwaysRun);
        }

        // Check if algorithm changed - if so, all hashes are invalid
        if lock.algorithm_changed(algorithm) {
            return Ok(StepStatus::AlgorithmChanged);
        }

        let step_lock = match lock.get_step(&self.name) {
            Some(l) => l,
            None => return Ok(StepStatus::NewStep),
        };

        if step_lock.cmd != self.config.cmd {
            return Ok(StepStatus::CmdChanged);
        }

        let wdir = self
            .config
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());

        // Check for missing inputs
        let missing_inputs: Vec<String> = self
            .config
            .inputs
            .iter()
            .filter(|(_, path)| !wdir.join(path).exists())
            .map(|(name, _)| name.clone())
            .collect();

        if !missing_inputs.is_empty() {
            return Ok(StepStatus::InputsMissing(missing_inputs));
        }

        // Check for changed inputs
        let changed_inputs = self.check_inputs_changed(step_lock, &wdir, algorithm)?;
        if !changed_inputs.is_empty() {
            return Ok(StepStatus::InputsChanged(changed_inputs));
        }

        // Check for missing deps
        let missing_deps: Vec<String> = self
            .config
            .deps
            .iter()
            .filter(|path| !wdir.join(path).exists())
            .cloned()
            .collect();

        if !missing_deps.is_empty() {
            return Ok(StepStatus::DepsMissing(missing_deps));
        }

        // Check for changed deps
        let changed_deps = self.check_deps_changed(step_lock, &wdir, algorithm)?;
        if !changed_deps.is_empty() {
            return Ok(StepStatus::DepsChanged(changed_deps));
        }

        // Check for changed params
        let changed_params = self.check_params_changed(step_lock);
        if !changed_params.is_empty() {
            return Ok(StepStatus::ParamsChanged(changed_params));
        }

        // Check for missing outputs
        let missing_outputs: Vec<String> = self
            .config
            .outputs
            .iter()
            .filter(|(_, output)| !wdir.join(output.path()).exists())
            .map(|(name, _)| name.clone())
            .collect();

        if !missing_outputs.is_empty() {
            return Ok(StepStatus::OutputsMissing(missing_outputs));
        }

        // Check for changed outputs
        let changed_outputs = self.check_outputs_changed(step_lock, &wdir, algorithm)?;
        if !changed_outputs.is_empty() {
            return Ok(StepStatus::OutputsChanged(changed_outputs));
        }

        // Check for missing metrics
        let missing_metrics: Vec<String> = self
            .config
            .metrics
            .iter()
            .filter(|(_, metric)| !wdir.join(metric.path()).exists())
            .map(|(name, _)| name.clone())
            .collect();

        if !missing_metrics.is_empty() {
            return Ok(StepStatus::MetricsMissing(missing_metrics));
        }

        // Check for changed metrics
        let changed_metrics = self.check_metrics_changed(step_lock, &wdir, algorithm)?;
        if !changed_metrics.is_empty() {
            return Ok(StepStatus::MetricsChanged(changed_metrics));
        }

        Ok(StepStatus::UpToDate)
    }

    fn check_inputs_changed(
        &self,
        step_lock: &StepLock,
        wdir: &Path,
        algorithm: HashAlgorithm,
    ) -> Result<Vec<String>> {
        let mut changed = Vec::new();

        for (name, path) in &self.config.inputs {
            let file_path = wdir.join(path);
            let current_hash = hash_path(&file_path, algorithm)?;

            let locked_hash = step_lock.inputs.get(name).map(|f| f.hash.as_str());

            if locked_hash != Some(current_hash.as_str()) {
                changed.push(name.clone());
            }
        }

        Ok(changed)
    }

    fn check_deps_changed(
        &self,
        step_lock: &StepLock,
        wdir: &Path,
        algorithm: HashAlgorithm,
    ) -> Result<Vec<String>> {
        let mut changed = Vec::new();

        for path in &self.config.deps {
            let file_path = wdir.join(path);
            let current_hash = hash_path(&file_path, algorithm)?;

            let locked_hash = step_lock.deps.get(path).map(|f| f.hash.as_str());

            if locked_hash != Some(current_hash.as_str()) {
                changed.push(path.clone());
            }
        }

        Ok(changed)
    }

    fn check_params_changed(&self, step_lock: &StepLock) -> Vec<String> {
        let mut changed = Vec::new();

        for (name, value) in &self.config.params {
            match step_lock.params.get(name) {
                Some(locked_value) if locked_value == value => {}
                _ => changed.push(name.clone()),
            }
        }

        // If lock has params that no longer exist, consider them changed
        for name in step_lock.params.keys() {
            if !self.config.params.contains_key(name) {
                changed.push(name.clone());
            }
        }

        changed.sort();
        changed.dedup();
        changed
    }

    fn check_outputs_changed(
        &self,
        step_lock: &StepLock,
        wdir: &Path,
        algorithm: HashAlgorithm,
    ) -> Result<Vec<String>> {
        let mut changed = Vec::new();

        for (name, output) in &self.config.outputs {
            let file_path = wdir.join(output.path());
            let current_hash = hash_path(&file_path, algorithm)?;

            let locked_hash = step_lock.outputs.get(name).map(|f| f.hash.as_str());

            if locked_hash != Some(current_hash.as_str()) {
                changed.push(name.clone());
            }
        }

        Ok(changed)
    }

    fn check_metrics_changed(
        &self,
        step_lock: &StepLock,
        wdir: &Path,
        algorithm: HashAlgorithm,
    ) -> Result<Vec<String>> {
        let mut changed = Vec::new();

        for (name, metric) in &self.config.metrics {
            let file_path = wdir.join(metric.path());
            let current_hash = hash_path(&file_path, algorithm)?;

            let locked_hash = step_lock.metrics.get(name).map(|f| f.hash.as_str());

            if locked_hash != Some(current_hash.as_str()) {
                changed.push(name.clone());
            }
        }

        Ok(changed)
    }

    pub fn create_lock(&self, wdir: &Path, algorithm: HashAlgorithm) -> Result<StepLock> {
        let mut inputs: IndexMap<String, FileLock> = IndexMap::new();
        let mut deps: IndexMap<String, FileLock> = IndexMap::new();
        let mut outputs: IndexMap<String, FileLock> = IndexMap::new();
        let mut metrics: IndexMap<String, FileLock> = IndexMap::new();

        for (name, path) in &self.config.inputs {
            let file_path = wdir.join(path);
            if file_path.exists() {
                let hash = hash_path(&file_path, algorithm)?;
                let size = get_path_size(&file_path).ok();
                inputs.insert(name.clone(), FileLock::new(path.clone(), hash, size));
            }
        }

        for path in &self.config.deps {
            let file_path = wdir.join(path);
            if file_path.exists() {
                let hash = hash_path(&file_path, algorithm)?;
                let size = get_path_size(&file_path).ok();
                deps.insert(path.clone(), FileLock::new(path.clone(), hash, size));
            }
        }

        for (name, output) in &self.config.outputs {
            let file_path = wdir.join(output.path());
            if file_path.exists() {
                let hash = hash_path(&file_path, algorithm)?;
                let size = get_path_size(&file_path).ok();
                outputs.insert(
                    name.clone(),
                    FileLock::with_persist(output.path().to_string(), hash, size, output.persist()),
                );
            }
        }

        // Capture metric file hashes
        for (name, metric_config) in &self.config.metrics {
            let file_path = wdir.join(metric_config.path());
            if file_path.exists() {
                let hash = hash_path(&file_path, algorithm)?;
                let size = get_path_size(&file_path).ok();
                metrics.insert(
                    name.clone(),
                    FileLock::new(metric_config.path().to_string(), hash, size),
                );
            }
        }

        Ok(StepLock {
            cmd: self.config.cmd.clone(),
            wdir: self.config.wdir.clone(),
            inputs,
            deps,
            outputs,
            params: self.config.params.clone(),
            metrics,
        })
    }

    /// Get environment variables for this step (deps + outputs)
    pub fn env_vars(&self) -> IndexMap<String, String> {
        self.config.env_vars()
    }
}
