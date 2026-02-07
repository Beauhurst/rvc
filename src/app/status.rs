use crate::{Executor, RvcConfig, RvcLock};
use anyhow::{Context, Result};
use std::path::Path;

pub(super) fn run_status(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    filter_steps: &[String],
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let algorithm = config.algorithm();
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let executor = Executor::new(
        &config, lock, base_dir, algorithm, false, false, false, false,
    )
    .with_context(|| "Failed to initialize executor")?;

    let mut statuses = executor.check_status()?;

    if !filter_steps.is_empty() {
        statuses.retain(|(name, _)| filter_steps.contains(name));
    }

    crate::executor::print_status(&statuses);

    Ok(())
}
