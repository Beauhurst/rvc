use crate::dag::Dag;
use crate::{Executor, RvcConfig, RvcLock};
use anyhow::{Context, Result};
use colored::Colorize;
use std::collections::HashSet;
use std::path::Path;

pub(super) async fn run_pipeline(
    config_path: &str,
    lock_path: &Path,
    base_dir: &Path,
    dry_run: bool,
    verbose: bool,
    target_steps: &[String],
    force: bool,
    no_parallel: bool,
    single: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;

    let algorithm = config.algorithm();
    let lock = RvcLock::load(lock_path).with_context(|| "Failed to load rvc.lock")?;

    let dag = Dag::build(&config).with_context(|| "Failed to build DAG")?;

    let (allowed_steps, force_steps, ignore_dependencies) = if target_steps.is_empty() {
        (None, HashSet::new(), false)
    } else {
        let targets: HashSet<String> = target_steps.iter().cloned().collect();

        for t in &targets {
            if dag.get_step(t).is_none() {
                return Err(anyhow::anyhow!("Target step '{}' not found", t));
            }
        }

        if single {
            let force_s = if force {
                targets.clone()
            } else {
                HashSet::new()
            };
            (Some(targets), force_s, true)
        } else {
            let ancestors = dag.get_ancestors(target_steps);
            let descendants = if force {
                dag.get_descendants(target_steps)
            } else {
                HashSet::new()
            };

            let mut scope = targets.clone();
            scope.extend(ancestors);
            scope.extend(descendants.clone());

            let force_s = if force {
                let mut f = targets.clone();
                f.extend(descendants);
                f
            } else {
                HashSet::new()
            };

            (Some(scope), force_s, false)
        }
    };

    // If targets are specified, 'force' flag applies selectively via force_steps,
    // so we disable the global force_all flag for the executor.
    let force_all = if !target_steps.is_empty() {
        false
    } else {
        force
    };

    let mut executor = Executor::new(
        dag,
        lock,
        base_dir,
        algorithm,
        dry_run,
        verbose,
        force_all,
        force_steps,
        no_parallel,
        allowed_steps,
        ignore_dependencies,
    )
    .with_context(|| "Failed to initialize executor")?;

    if dry_run {
        println!("{}", "Dry run mode - no commands will be executed".yellow());
    }

    let results = executor.run().await?;

    let success_count = results.iter().filter(|r| r.success).count();
    let fail_count = results.iter().filter(|r| !r.success).count();

    if results.is_empty() {
        println!("{}", "Pipeline is up to date, nothing to run".green());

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

    if !dry_run {
        crate::gitignore::update_gitignore(base_dir, &config)
            .with_context(|| "Failed to update .gitignore")?;
    }

    Ok(())
}
