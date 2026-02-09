use crate::{Cli, Commands};
use anyhow::Result;
use std::path::Path;

mod dag;
mod metrics;
mod pipeline;
pub(crate) mod plots;
mod shared;
mod status;

/// Run the CLI app.
pub async fn run(cli: Cli) -> Result<()> {
    let config_path = Path::new(&cli.file);
    let base_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();

    let lock_path = base_dir.join("rvc.lock");

    match cli.command {
        Commands::Status { steps } => {
            status::run_status(&cli.file, &lock_path, &base_dir, &steps)?;
        }
        Commands::Run {
            steps,
            force,
            no_parallel,
            single,
            live,
            refs,
        } => {
            pipeline::run_pipeline(
                &cli.file,
                &lock_path,
                &base_dir,
                cli.dry_run,
                cli.verbose,
                &steps,
                force,
                no_parallel,
                single,
                live,
                &refs,
            )
            .await?;
        }
        Commands::Dag {
            format,
            direction,
            output,
        } => {
            dag::run_dag(&cli.file, format, direction.into(), output)?;
        }
        Commands::Plots {
            steps,
            refs,
            no_open,
            no_diff,
        } => {
            plots::run_plots(
                &cli.file,
                &base_dir,
                &steps,
                &refs,
                no_open,
                no_diff,
            )?;
        }
        Commands::Metrics {
            steps,
            diff,
            refs,
            points,
            all,
            json,
            yaml,
            markdown,
            timestamps,
            deltas,
            no_deltas,
        } => {
            if (json as u8 + yaml as u8 + markdown as u8) > 1 {
                return Err(anyhow::anyhow!(
                    "Choose only one of --json, --yaml, or --markdown"
                ));
            }
            if diff || !refs.is_empty() {
                let show_deltas = if deltas {
                    Some(true)
                } else if no_deltas {
                    Some(false)
                } else {
                    None
                };

                metrics::run_metrics_diff(
                    &cli.file,
                    &base_dir,
                    &steps,
                    &refs,
                    json,
                    yaml,
                    markdown,
                    points,
                    all,
                    timestamps,
                    show_deltas,
                )?;
            } else {
                metrics::run_metrics(
                    &cli.file, &base_dir, &steps, json, yaml, markdown, points, all, timestamps,
                )?;
            }
        }
    }

    Ok(())
}
