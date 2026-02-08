use crate::cli::DagFormat;
use crate::{Dag, RvcConfig};
use anyhow::{Context, Result};
use colored::Colorize;
use std::fs;
use std::path::Path;

pub(super) fn run_dag(
    config_path: &str,
    format: DagFormat,
    direction: crate::Direction,
    output: Option<String>,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let dag = Dag::build(&config).with_context(|| "Failed to build DAG")?;

    let rendered = match format {
        DagFormat::Mermaid => dag.to_mermaid(direction),
        DagFormat::Ascii => dag.to_ascii(),
    };

    match output {
        Some(path) => {
            fs::write(&path, &rendered).with_context(|| format!("Failed to write to {}", path))?;
            println!("{} {}", "Wrote DAG to".green(), path);
        }
        None => {
            println!("{}", rendered);
        }
    }

    Ok(())
}
