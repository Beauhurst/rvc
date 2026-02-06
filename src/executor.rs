use crate::config::RvcConfig;
use crate::dag::Dag;
use crate::error::{Result, RvcError};
use crate::hash::{collect_directory_entries, hash_path, HashAlgorithm};
use crate::lock::RvcLock;
use crate::step::{Step, StepStatus};
use colored::Colorize;
use indexmap::IndexMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::Semaphore;

pub struct Executor {
    dag: Dag,
    lock: RvcLock,
    base_dir: std::path::PathBuf,
    algorithm: HashAlgorithm,
    dry_run: bool,
    verbose: bool,
    force: bool,
    no_parallel: bool,
}

#[derive(Debug)]
pub struct ExecutionResult {
    pub step_name: String,
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
}

impl Executor {
    pub fn new(
        config: &RvcConfig,
        lock: RvcLock,
        base_dir: &Path,
        algorithm: HashAlgorithm,
        dry_run: bool,
        verbose: bool,
        force: bool,
        no_parallel: bool,
    ) -> Result<Self> {
        let dag = Dag::build(config)?;

        Ok(Self {
            dag,
            lock,
            base_dir: base_dir.to_path_buf(),
            algorithm,
            dry_run,
            verbose,
            force,
            no_parallel,
        })
    }

    pub fn check_status(&self) -> Result<Vec<(String, StepStatus)>> {
        let mut statuses_by_name: IndexMap<String, StepStatus> = IndexMap::new();

        // First pass: compute direct status for each step
        for step in self.dag.steps() {
            let status = step.check_status(&self.lock, &self.base_dir, self.algorithm)?;
            statuses_by_name.insert(step.name.clone(), status);
        }

        // Second pass: propagate upstream changes based on dependency graph
        for step in self.dag.topological_sort() {
            let status = statuses_by_name.get(&step.name).cloned().unwrap_or(StepStatus::NewStep);
            if matches!(status, StepStatus::UpToDate) {
                let upstream_changed: Vec<String> = self
                    .dag
                    .get_dependencies(&step.name)
                    .into_iter()
                    .filter(|dep| {
                        statuses_by_name
                            .get(*dep)
                            .map(|s| s.needs_run())
                            .unwrap_or(true)
                    })
                    .map(|dep| dep.to_string())
                    .collect();

                if !upstream_changed.is_empty() {
                    statuses_by_name
                        .insert(step.name.clone(), StepStatus::UpstreamChanged(upstream_changed));
                }
            }
        }

        // Preserve original order
        let statuses = self
            .dag
            .steps()
            .iter()
            .filter_map(|step| {
                statuses_by_name
                    .get(&step.name)
                    .cloned()
                    .map(|status| (step.name.clone(), status))
            })
            .collect();

        Ok(statuses)
    }

    pub async fn run(&mut self) -> Result<Vec<ExecutionResult>> {
        let levels = self.dag.topological_levels();
        let mut results = Vec::new();

        for level in levels {
            let steps_to_run: Vec<&Step> = level
                .into_iter()
                .filter(|step| {
                    if self.force {
                        return true;
                    }
                    let status = step
                        .check_status(&self.lock, &self.base_dir, self.algorithm)
                        .unwrap_or(StepStatus::NewStep);
                    status.needs_run()
                })
                .collect();

            if steps_to_run.is_empty() {
                continue;
            }

            // Split into batches: parallel steps together, each sequential step alone
            let batches = self.split_into_batches(&steps_to_run);

            for batch in batches {
                let batch_results = self.run_level(&batch).await?;

                for result in &batch_results {
                    if result.success {
                        if let Some(step) = self.dag.get_step(&result.step_name) {
                            let wdir = step
                                .config
                                .wdir
                                .as_ref()
                                .map(|w| self.base_dir.join(w))
                                .unwrap_or_else(|| self.base_dir.clone());

                            cache_step_source_inputs(step, &self.dag, &wdir, &self.base_dir, self.algorithm)?;
                            cache_step_outputs(step, &wdir, &self.base_dir, self.algorithm)?;

                            let step_lock = step.create_lock(&wdir, self.algorithm)?;
                            self.lock.set_step(result.step_name.clone(), step_lock);
                        }
                    }
                }

                results.extend(batch_results);
            }
        }

        Ok(results)
    }

    /// Split a level's steps into execution batches.
    /// Non-sequential steps are grouped together; each sequential step gets its own batch.
    fn split_into_batches<'a>(&self, steps: &[&'a Step]) -> Vec<Vec<&'a Step>> {
        let mut parallel: Vec<&'a Step> = Vec::new();
        let mut sequential: Vec<&'a Step> = Vec::new();

        for &step in steps {
            if step.config.sequential {
                sequential.push(step);
            } else {
                parallel.push(step);
            }
        }

        let mut batches: Vec<Vec<&'a Step>> = Vec::new();

        if !parallel.is_empty() {
            batches.push(parallel);
        }

        for step in sequential {
            batches.push(vec![step]);
        }

        batches
    }

    async fn run_level(&self, steps: &[&Step]) -> Result<Vec<ExecutionResult>> {
        if self.dry_run {
            let mut results = Vec::new();
            for step in steps {
                let wdir = step
                    .config
                    .wdir
                    .as_ref()
                    .map(|w| self.base_dir.join(w))
                    .unwrap_or_else(|| self.base_dir.clone());
                let env_vars = step.env_vars();

                print_command(&step.name, &step.config.cmd, &wdir, &env_vars, self.verbose, true);

                results.push(ExecutionResult {
                    step_name: step.name.clone(),
                    success: true,
                    output: "(dry run)".to_string(),
                    error: None,
                });
            }

            return Ok(results);
        }

        let max_concurrent = if self.no_parallel { 1 } else { num_cpus() };
        let semaphore = Arc::new(Semaphore::new(max_concurrent));
        let mut handles = Vec::new();

        for step in steps {
            let step_name = step.name.clone();
            let cmd = step.config.cmd.clone();
            let wdir = step
                .config
                .wdir
                .as_ref()
                .map(|w| self.base_dir.join(w))
                .unwrap_or_else(|| self.base_dir.clone());
            let verbose = self.verbose;
            let semaphore = Arc::clone(&semaphore);
            let env_vars = step.env_vars();

            // Ensure output directories exist before running command
            ensure_output_dirs(step, &wdir)?;

            let handle = tokio::spawn(async move {
                let _permit = semaphore.acquire().await.unwrap();
                run_command(&step_name, &cmd, &wdir, &env_vars, verbose)
            });

            handles.push(handle);
        }

        let mut results = Vec::new();
        for handle in handles {
            let result = handle.await.map_err(|e| RvcError::CommandFailed {
                step: "unknown".to_string(),
                message: e.to_string(),
            })??;
            results.push(result);
        }

        Ok(results)
    }

    pub fn get_lock(&self) -> &RvcLock {
        &self.lock
    }

    pub fn into_lock(self) -> RvcLock {
        self.lock
    }
}

fn print_command(
    step_name: &str,
    cmd: &str,
    wdir: &Path,
    env_vars: &IndexMap<String, String>,
    verbose: bool,
    dry_run: bool,
) {
    if verbose {
        let label = if dry_run { "Dry run:" } else { "Running:" };
        println!("{} {}", label.cyan(), step_name);
        println!("  {} {}", "Command:".dimmed(), cmd);
        println!("  {} {}", "Working dir:".dimmed(), wdir.display());
        if !env_vars.is_empty() {
            println!("  {}", "Environment:".dimmed());
            for (name, value) in env_vars {
                println!("    {}={}", name, value);
            }
        }
    } else {
        let label = if dry_run { "Dry run" } else { "Running" };
        println!("{} {}", label.cyan(), step_name);
    }
}

fn ensure_output_dirs(step: &Step, wdir: &Path) -> Result<()> {
    for (_, output) in &step.config.outputs {
        let output_path = wdir.join(output.path());
        if let Some(parent) = output_path.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|e| RvcError::FileWrite {
                    path: parent.display().to_string(),
                    source: e,
                })?;
            }
        }
    }
    Ok(())
}

fn cache_path(target: &Path, base_dir: &Path, algorithm: HashAlgorithm) -> Result<()> {
    if !target.exists() {
        return Ok(());
    }

    if target.is_dir() {
        cache_directory(target, base_dir, algorithm)
    } else {
        cache_single_file(target, base_dir, algorithm)
    }
}

fn cache_single_file(file_path: &Path, base_dir: &Path, algorithm: HashAlgorithm) -> Result<()> {
    let cache_root = base_dir.join(".rvc").join("cache");
    let hash = hash_path(file_path, algorithm)?;
    let (prefix, _) = hash.split_at(2.min(hash.len()));
    let cache_dir = cache_root.join(prefix);
    let cached = cache_dir.join(&hash);

    std::fs::create_dir_all(&cache_dir).map_err(|e| RvcError::FileWrite {
        path: cache_dir.display().to_string(),
        source: e,
    })?;

    if !cached.exists() {
        std::fs::copy(file_path, &cached).map_err(|e| RvcError::FileWrite {
            path: cached.display().to_string(),
            source: e,
        })?;
    }

    std::fs::remove_file(file_path).map_err(|e| RvcError::FileWrite {
        path: file_path.display().to_string(),
        source: e,
    })?;

    create_cache_link(&cached, file_path)
}

fn cache_directory(dir_path: &Path, base_dir: &Path, algorithm: HashAlgorithm) -> Result<()> {
    let cache_root = base_dir.join(".rvc").join("cache");
    let entries = collect_directory_entries(dir_path, algorithm)?;
    let dir_hash = hash_path(dir_path, algorithm)?;

    // Cache each individual file
    for entry in &entries {
        let file_path = dir_path.join(&entry.relative_path);
        let (prefix, _) = entry.hash.split_at(2.min(entry.hash.len()));
        let cache_dir = cache_root.join(prefix);
        let cached = cache_dir.join(&entry.hash);

        std::fs::create_dir_all(&cache_dir).map_err(|e| RvcError::FileWrite {
            path: cache_dir.display().to_string(),
            source: e,
        })?;

        if !cached.exists() {
            std::fs::copy(&file_path, &cached).map_err(|e| RvcError::FileWrite {
                path: cached.display().to_string(),
                source: e,
            })?;
        }
    }

    // Write manifest alongside cached files using the same prefix structure
    let (prefix, _) = dir_hash.split_at(2.min(dir_hash.len()));
    let manifest_dir = cache_root.join(prefix);
    std::fs::create_dir_all(&manifest_dir).map_err(|e| RvcError::FileWrite {
        path: manifest_dir.display().to_string(),
        source: e,
    })?;

    let manifest_path = manifest_dir.join(format!("{}.manifest", dir_hash));
    let manifest_content = entries
        .iter()
        .map(|e| format!("{}\t{}", e.relative_path, e.hash))
        .collect::<Vec<_>>()
        .join("\n");

    std::fs::write(&manifest_path, &manifest_content).map_err(|e| RvcError::FileWrite {
        path: manifest_path.display().to_string(),
        source: e,
    })?;

    // Remove original directory and recreate with links
    std::fs::remove_dir_all(dir_path).map_err(|e| RvcError::FileWrite {
        path: dir_path.display().to_string(),
        source: e,
    })?;

    restore_directory(&dir_path, &manifest_content, &cache_root)
}

fn restore_directory(
    dir: &Path,
    manifest_content: &str,
    cache_root: &Path,
) -> Result<()> {
    for line in manifest_content.lines() {
        let mut parts = line.splitn(2, '\t');
        let rel_path = parts.next().unwrap_or("");
        let hash = parts.next().unwrap_or("");

        if rel_path.is_empty() || hash.is_empty() {
            continue;
        }

        let file_path = dir.join(rel_path);
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RvcError::FileWrite {
                path: parent.display().to_string(),
                source: e,
            })?;
        }

        let (prefix, _) = hash.split_at(2.min(hash.len()));
        let cached = cache_root.join(prefix).join(hash);

        create_cache_link(&cached, &file_path)?;
    }

    Ok(())
}

fn cache_step_outputs(
    step: &Step,
    wdir: &Path,
    base_dir: &Path,
    algorithm: HashAlgorithm,
) -> Result<()> {
    for (_, output) in &step.config.outputs {
        if output.persist() {
            continue;
        }
        cache_path(&wdir.join(output.path()), base_dir, algorithm)?;
    }
    Ok(())
}

fn cache_step_source_inputs(
    step: &Step,
    dag: &Dag,
    wdir: &Path,
    base_dir: &Path,
    algorithm: HashAlgorithm,
) -> Result<()> {
    for (_, path) in &step.config.inputs {
        if dag.is_source_path(path) {
            cache_path(&wdir.join(path), base_dir, algorithm)?;
        }
    }
    Ok(())
}

fn create_cache_link(src: &Path, dst: &Path) -> Result<()> {
    if try_reflink(src, dst).is_ok() {
        return Ok(());
    }

    if dst.exists() {
        std::fs::remove_file(dst).map_err(|e| RvcError::FileWrite {
            path: dst.display().to_string(),
            source: e,
        })?;
    }

    create_symlink(src, dst)
}

fn create_symlink(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).map_err(|e| RvcError::FileWrite {
            path: dst.display().to_string(),
            source: e,
        })
    }

    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(src, dst).map_err(|e| RvcError::FileWrite {
            path: dst.display().to_string(),
            source: e,
        })
    }
}

fn try_reflink(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let src_c = CString::new(src.as_os_str().as_bytes()).map_err(|e| RvcError::FileWrite {
            path: src.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, e),
        })?;
        let dst_c = CString::new(dst.as_os_str().as_bytes()).map_err(|e| RvcError::FileWrite {
            path: dst.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, e),
        })?;

        let result = unsafe { libc::clonefile(src_c.as_ptr(), dst_c.as_ptr(), 0) };
        if result == 0 {
            return Ok(());
        }

        return Err(RvcError::FileWrite {
            path: dst.display().to_string(),
            source: std::io::Error::last_os_error(),
        });
    }

    #[cfg(target_os = "linux")]
    {
        use std::fs::OpenOptions;
        use std::os::unix::io::AsRawFd;

        const FICLONE: libc::c_ulong = 0x40049409;

        let src_file = OpenOptions::new().read(true).open(src).map_err(|e| RvcError::FileRead {
            path: src.display().to_string(),
            source: e,
        })?;
        let dst_file = OpenOptions::new()
            .write(true)
            .create(true)
            .open(dst)
            .map_err(|e| RvcError::FileWrite {
                path: dst.display().to_string(),
                source: e,
            })?;

        let result = unsafe { libc::ioctl(dst_file.as_raw_fd(), FICLONE, src_file.as_raw_fd()) };
        if result == 0 {
            return Ok(());
        }

        return Err(RvcError::FileWrite {
            path: dst.display().to_string(),
            source: std::io::Error::last_os_error(),
        });
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err(RvcError::FileWrite {
            path: dst.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::Unsupported, "reflink unsupported"),
        })
    }
}

fn run_command(
    step_name: &str,
    cmd: &str,
    wdir: &Path,
    env_vars: &IndexMap<String, String>,
    verbose: bool,
) -> Result<ExecutionResult> {
    print_command(step_name, cmd, wdir, env_vars, verbose, false);

    let output = if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", cmd])
            .current_dir(wdir)
            .envs(env_vars.iter())
            .output()
    } else {
        Command::new("sh")
            .args(["-c", cmd])
            .current_dir(wdir)
            .envs(env_vars.iter())
            .output()
    };

    match output {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();

            if !stdout.is_empty() {
                println!("{}", stdout);
            }

            if !stderr.is_empty() {
                eprintln!("{}", stderr);
            }

            if output.status.success() {
                Ok(ExecutionResult {
                    step_name: step_name.to_string(),
                    success: true,
                    output: stdout,
                    error: if stderr.is_empty() {
                        None
                    } else {
                        Some(stderr)
                    },
                })
            } else {
                let error_msg = if stderr.is_empty() {
                    format!("Command exited with status: {}", output.status)
                } else {
                    format!("Command failed with status: {}", output.status)
                };

                eprintln!("{} {}: {}", "Error".red(), step_name, error_msg);

                Ok(ExecutionResult {
                    step_name: step_name.to_string(),
                    success: false,
                    output: stdout,
                    error: Some(if stderr.is_empty() { error_msg } else { stderr }),
                })
            }
        }
        Err(e) => Err(RvcError::CommandFailed {
            step: step_name.to_string(),
            message: e.to_string(),
        }),
    }
}

fn num_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|p| p.get())
        .unwrap_or(4)
}

/// Print step statuses in a compact, colorized table-like view.
pub fn print_status(statuses: &[(String, StepStatus)]) {
    if statuses.is_empty() {
        println!("{}", "No steps found".yellow());
        return;
    }

    let max_name_len = statuses.iter().map(|(n, _)| n.len()).max().unwrap_or(10);

    for (name, status) in statuses {
        let status_str = match status {
            StepStatus::UpToDate => format!("{}", "✓ up to date".green()),
            StepStatus::Frozen => format!("{}", "❄ frozen".blue()),
            StepStatus::NewStep => format!("{}", "● new step".yellow()),
            StepStatus::AlwaysRun => format!("{}", "↻ always run".cyan()),
            StepStatus::AlgorithmChanged => format!("{}", "⚡ algorithm changed".red()),
            StepStatus::CmdChanged => format!("{}", "⚡ command changed".red()),
            StepStatus::InputsChanged(inputs) => {
                format!("{} ({})", "⚡ inputs changed".red(), inputs.join(", "))
            }
            StepStatus::InputsMissing(inputs) => {
                format!("{} ({})", "✗ inputs missing".red(), inputs.join(", "))
            }
            StepStatus::DepsChanged(deps) => {
                format!("{} ({})", "⚡ deps changed".red(), deps.join(", "))
            }
            StepStatus::DepsMissing(deps) => {
                format!("{} ({})", "✗ deps missing".red(), deps.join(", "))
            }
            StepStatus::ParamsChanged(params) => {
                format!("{} ({})", "⚡ params changed".red(), params.join(", "))
            }
            StepStatus::UpstreamChanged(steps) => {
                format!("{} ({})", "⚡ upstream changed".red(), steps.join(", "))
            }
            StepStatus::OutputsMissing(outputs) => {
                format!("{} ({})", "✗ outputs missing".red(), outputs.join(", "))
            }
            StepStatus::OutputsChanged(outputs) => {
                format!("{} ({})", "⚡ outputs changed".red(), outputs.join(", "))
            }
        };

        println!("{:width$}  {}", name, status_str, width = max_name_len);
    }
}
