use anyhow::{Context, Result};
use clap::Parser;
use colored::Colorize;
use rvc::{Cli, Commands, Dag, RvcConfig, RvcLock, Executor};
use std::fs;
use std::path::Path;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let config_path = Path::new(&cli.file);
    let base_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();

    let lock_path = base_dir.join("rvc.lock");

    match cli.command {
        Commands::Status { steps } => {
            run_status(&cli.file, &lock_path, &base_dir, &steps)?;
        }
        Commands::Run {
            steps,
            force,
            single_item: _,
        } => {
            run_pipeline(
                &cli.file,
                &lock_path,
                &base_dir,
                cli.dry_run,
                cli.verbose,
                &steps,
                force,
            )
            .await?;
        }
        Commands::Dag {
            format: _,
            direction,
            output,
        } => {
            run_dag(&cli.file, direction.into(), output)?;
        }
    }

    Ok(())
}

fn run_dag(
    config_path: &str,
    direction: rvc::Direction,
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

fn run_status(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    filter_steps: &[String],
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let algorithm = config.algorithm();
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let executor = Executor::new(&config, lock, base_dir, algorithm, false, false, false)
        .with_context(|| "Failed to initialize executor")?;

    let mut statuses = executor.check_status()?;

    if !filter_steps.is_empty() {
        statuses.retain(|(name, _)| filter_steps.contains(name));
    }

    rvc::executor::print_status(&statuses);

    Ok(())
}

async fn run_pipeline(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    dry_run: bool,
    verbose: bool,
    _filter_steps: &[String],
    force: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let algorithm = config.algorithm();
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let mut executor = Executor::new(&config, lock, base_dir, algorithm, dry_run, verbose, force)
        .with_context(|| "Failed to initialize executor")?;

    if dry_run {
        println!("{}", "Dry run mode - no commands will be executed".yellow());
    }

    let results = executor.run().await?;

    let success_count = results.iter().filter(|r| r.success).count();
    let fail_count = results.iter().filter(|r| !r.success).count();

    if results.is_empty() {
        println!("{}", "Pipeline is up to date, nothing to run".green());
        
        // Still update the lock file if algorithm changed (to record the current algorithm)
        if !dry_run {
            let mut lock = executor.into_lock();
            let needs_update = lock.get_algorithm() != Some(algorithm.as_str());
            if needs_update {
                lock.set_algorithm(algorithm);
                lock.save(lock_path)
                    .with_context(|| "Failed to save rvc.lock")?;
                println!("{}", "Updated rvc.lock algorithm".dimmed());
            }
        }
    } else if fail_count == 0 {
        println!(
            "\n{} {} step(s) completed successfully",
            "✓".green(),
            success_count
        );

        if !dry_run {
            let mut lock = executor.into_lock();
            lock.set_algorithm(algorithm);
            lock.save(lock_path)
                .with_context(|| "Failed to save rvc.lock")?;
            println!("{}", "Updated rvc.lock".dimmed());
        }
    } else {
        println!(
            "\n{} {} step(s) succeeded, {} step(s) failed",
            "✗".red(),
            success_count,
            fail_count
        );

        if !dry_run && success_count > 0 {
            let mut lock = executor.into_lock();
            lock.set_algorithm(algorithm);
            lock.save(lock_path)
                .with_context(|| "Failed to save rvc.lock")?;
            println!("{}", "Updated rvc.lock with successful steps".dimmed());
        }

        std::process::exit(1);
    }

    // Always update .gitignore to reflect current config
    if !dry_run {
        rvc::gitignore::update_gitignore(base_dir, &config)
            .with_context(|| "Failed to update .gitignore")?;
    }

    Ok(())
}
