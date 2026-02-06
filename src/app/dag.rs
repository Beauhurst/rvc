use anyhow::{Context, Result};
use colored::Colorize;
use crate::{Dag, RvcConfig};
use std::fs;
use std::path::Path;

pub(super) fn run_dag(
    config_path: &str,
    direction: crate::Direction,
    output: Option<String>,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let dag = Dag::build(&config).with_context(|| "Failed to build DAG")?;

    let mermaid = dag.to_mermaid(direction);

    match output {
        Some(path) => {
            fs::write(&path, &mermaid)
                .with_context(|| format!("Failed to write to {}", path))?;
            println!("{} {}", "Wrote DAG to".green(), path);
        }
        None => {
            println!("{}", mermaid);
        }
    }

    Ok(())
}
