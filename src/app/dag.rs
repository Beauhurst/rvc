use super::shared;
use crate::{Dag, RvcConfig};
use anyhow::{Context, Result};
use colored::Colorize;
use std::collections::HashMap;
use std::path::Path;

pub(super) fn run_dag(
    config_path: &str,
    base_dir: &Path,
    plain: bool,
    direction: crate::mermaid::Direction,
    show_status: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {config_path}"))?;

    let dag = Dag::build(&config).with_context(|| "Failed to build DAG")?;

    let rendered = if show_status {
        let statuses = shared::compute_step_statuses(&config, base_dir)?;
        let status_map: HashMap<String, crate::step::StepStatus> =
            statuses.into_iter().collect();

        if plain {
            dag.to_plain_with_status(&status_map)
        } else {
            dag.to_mermaid_with_status(direction, &status_map)
        }
    } else if plain {
        dag.to_plain()
    } else {
        dag.to_mermaid(direction)
    };

    if plain {
        println!("{}", colourise_plain_status_markers(&rendered));
    } else {
        println!("{rendered}");
    }

    Ok(())
}

fn colourise_plain_status_markers(text: &str) -> String {
    let up = format!("{}", "⏺".green());
    let needs = format!("{}", "○".red());
    let unknown = format!("{}", "·".yellow());

    text.replace("⏺", &up)
        .replace("○", &needs)
        .replace("·", &unknown)
}
