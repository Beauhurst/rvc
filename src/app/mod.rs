use crate::{CacheCommands, Cli, Commands};
use anyhow::Result;
use std::path::Path;

mod dag;
mod metrics;
mod pipeline;
pub(crate) mod plots;
mod remote;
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
        Commands::Status { steps, json, yaml } => {
            if json && yaml {
                return Err(anyhow::anyhow!("Choose only one of --json or --yaml"));
            }
            status::run_status(&cli.file, &lock_path, &base_dir, &steps, json, yaml)?;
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
        Commands::Cache { command } => match command {
            CacheCommands::Push {
                steps,
                jobs,
                force,
            } => {
                let jobs = jobs.unwrap_or_else(|| {
                    std::thread::available_parallelism()
                        .map(|p| p.get())
                        .unwrap_or(4)
                });
                remote::run_push(
                    &cli.file,
                    &lock_path,
                    &base_dir,
                    cli.dry_run,
                    cli.verbose,
                    &steps,
                    jobs,
                    force,
                )
                .await?;
            }
            CacheCommands::Pull {
                steps,
                jobs,
                force,
            } => {
                let jobs = jobs.unwrap_or_else(|| {
                    std::thread::available_parallelism()
                        .map(|p| p.get())
                        .unwrap_or(4)
                });
                remote::run_pull(
                    &cli.file,
                    &lock_path,
                    &base_dir,
                    cli.dry_run,
                    cli.verbose,
                    &steps,
                    jobs,
                    force,
                )
                .await?;
            }
            CacheCommands::Status {
                steps,
                json,
                yaml,
            } => {
                if json && yaml {
                    return Err(anyhow::anyhow!("Choose only one of --json or --yaml"));
                }
                remote::run_cache_status(
                    &cli.file,
                    &lock_path,
                    &base_dir,
                    &steps,
                    json,
                    yaml,
                )?;
            }
            CacheCommands::Clean {
                ignore_tags,
                ignore_branches,
            } => {
                remote::run_cache_clean(
                    &cli.file,
                    &lock_path,
                    &base_dir,
                    ignore_tags,
                    ignore_branches,
                    cli.dry_run,
                    cli.verbose,
                )?;
            }
        },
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
