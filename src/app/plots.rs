//! Plots CLI orchestration.
//!
//! Handles two modes:
//! - **`rvc plots`**: one-shot chart generation. Writes `index.html`
//!   and individual Vega-Lite spec files (`specs/`).
//! - **`rvc run --live`**: background live plotter started before pipeline
//!   execution, updating charts as metric files change on disk. Filtered
//!   to the steps being executed.

use anyhow::{Context, Result};
use colored::Colorize;
use indexmap::IndexMap;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::shared;
use crate::config::RvcConfig;
use crate::dag::Dag;
use crate::metrics::read_current_metrics;
use crate::plots;

const DATA_JS_FILENAME: &str = "data.js";

// ============================================================================
// rvc plots (one-shot)
// ============================================================================

pub(super) fn run_plots(
    config_path: &str,
    base_dir: &Path,
    filter_steps: &[String],
    refs: &[String],
    no_open: bool,
    no_diff: bool,
) -> Result<()> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;
    let config_abs = shared::resolve_config_abs(config_path, base_dir);

    let metrics_by_ref = if no_diff {
        let current =
            shared::filter_metrics_by_steps(read_current_metrics(&config, base_dir), filter_steps);
        vec![("working".to_string(), current)]
    } else {
        shared::load_metrics_by_ref(&config, base_dir, &config_abs, filter_steps, refs)?
    };

    let charts = plots::build_charts(&metrics_by_ref);
    let charts = order_charts_by_execution(&config, charts);

    let plots_dir = base_dir.join("plots");
    let html_path = plots_dir.join("index.html");
    let output_dir = html_path.parent().unwrap_or(Path::new(".")).to_path_buf();

    let project_name = derive_project_name(base_dir);
    let mermaid_dag = build_mermaid_dag(&config, base_dir);

    let html = plots::render_html(&charts, &project_name, mermaid_dag.as_deref(), None);
    std::fs::create_dir_all(&output_dir)
        .with_context(|| format!("Failed to create directory {}", output_dir.display()))?;
    atomic_write(&html_path, &html)?;

    // Write individual Vega-Lite spec files for reuse.
    write_spec_files(&output_dir, &charts)?;

    let spec_count = charts.len();
    eprintln!(
        "{} {} ({} chart{}, specs/)",
        "Wrote".green(),
        html_path.display(),
        spec_count,
        if spec_count == 1 { "" } else { "s" },
    );

    if !no_open {
        open_in_browser(&html_path)?;
    }

    crate::gitignore::update_gitignore(base_dir, &config)
        .with_context(|| "Failed to update .gitignore")?;

    Ok(())
}

// ============================================================================
// Spec + metrics file output
// ============================================================================

/// Write each chart's Vega-Lite spec as a standalone `.vl.json` file.
fn write_spec_files(output_dir: &Path, charts: &[plots::Chart]) -> Result<()> {
    let specs_dir = output_dir.join("specs");
    std::fs::create_dir_all(&specs_dir)
        .with_context(|| format!("Failed to create {}", specs_dir.display()))?;

    let mut seen = IndexMap::<String, usize>::new();
    for chart in charts {
        // Derive a meaningful filename from step + title + optional column.
        let column = extract_column(&chart.spec);
        let base = match &column {
            Some(col) => format!("{}-{}-{}", chart.step, chart.title, col),
            None => format!("{}-{}", chart.step, chart.title),
        };
        let safe_base = sanitize_filename(&base);

        let count = seen.entry(safe_base.clone()).or_insert(0);
        let filename = if *count == 0 {
            format!("{}.vl.json", safe_base)
        } else {
            format!("{}-{}.vl.json", safe_base, count)
        };
        *count += 1;

        let json = serde_json::to_string_pretty(&chart.spec)
            .with_context(|| format!("Failed to serialize spec {}", filename))?;
        atomic_write(&specs_dir.join(&filename), &json)?;
    }

    Ok(())
}

/// Extract the y-axis column name from a Vega-Lite spec (for filename derivation).
fn extract_column(spec: &Value) -> Option<String> {
    spec.pointer("/encoding/y/title")
        .or_else(|| spec.pointer("/spec/encoding/y/title"))
        .or_else(|| spec.pointer("/layer/0/encoding/y/title"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | ' ' | '<' | '>' | '"' | '|' | '?' | '*' => '-',
            c => c,
        })
        .collect()
}

// ============================================================================
// rvc run --live (background live plotter)
// ============================================================================

/// Handle returned by `start_live_plots`. Drop or call `signal_done()` to
/// terminate the background polling thread.
pub(crate) struct LivePlotHandle {
    stop_flag: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    #[allow(dead_code)]
    html_path: PathBuf,
    js_path: PathBuf,
    config_path: String,
    base_dir: PathBuf,
    config_abs: PathBuf,
    filter_steps: Vec<String>,
    refs: Vec<String>,
}

impl LivePlotHandle {
    /// Stop the background thread, perform a final chart update, and signal
    /// completion status to the browser page.
    pub fn signal_done(mut self, success: bool) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }

        let status = if success { "done" } else { "failed" };
        if let Err(e) = do_live_update(
            &self.config_path,
            &self.base_dir,
            &self.config_abs,
            &self.js_path,
            &self.filter_steps,
            &self.refs,
            u64::MAX,
            Some(status),
        ) {
            eprintln!("{}: {}", "Error in final plot update".red(), e);
        }
    }
}

impl Drop for LivePlotHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

/// Start the live plotter: write initial HTML, open browser, spawn background
/// polling thread that updates the companion JS file as metric files change.
///
/// `filter_steps` limits charts to the steps being executed (empty = all).
pub(crate) fn start_live_plots(
    config_path: &str,
    base_dir: &Path,
    filter_steps: &[String],
    refs: &[String],
) -> Result<LivePlotHandle> {
    let config = RvcConfig::load(Path::new(config_path))
        .with_context(|| format!("Failed to load {}", config_path))?;
    let config_abs = shared::resolve_config_abs(config_path, base_dir);

    // In live mode with explicit refs, always include working tree as a target.
    let mut live_refs = refs.to_vec();
    if !live_refs.is_empty() && !live_refs.iter().any(|r| r == "(working)") {
        live_refs.push("(working)".to_string());
    }

    let dir = base_dir.join("plots");
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create directory {}", dir.display()))?;
    let html_path = dir.join("index.html");
    let js_path = dir.join(DATA_JS_FILENAME);

    let charts =
        build_diff_charts_ignore_errors(&config, base_dir, &config_abs, filter_steps, &live_refs);
    let project_name = derive_project_name(base_dir);
    let mermaid_dag = build_mermaid_dag(&config, base_dir);

    let html = plots::render_html(
        &charts,
        &project_name,
        mermaid_dag.as_deref(),
        Some(DATA_JS_FILENAME),
    );
    atomic_write(&html_path, &html)?;
    atomic_write(
        &js_path,
        &plots::render_data_js(&charts, 1, None, mermaid_dag.as_deref()),
    )?;

    open_in_browser(&html_path)?;

    crate::gitignore::update_gitignore(base_dir, &config)
        .with_context(|| "Failed to update .gitignore")?;

    eprintln!("{} Live plots at {}", "●".red(), html_path.display());

    let stop_flag = Arc::new(AtomicBool::new(false));
    let metric_paths = collect_metric_paths(&config, base_dir, filter_steps);

    let thread_stop = stop_flag.clone();
    let thread_config_path = config_path.to_string();
    let thread_base_dir = base_dir.to_path_buf();
    let thread_config_abs = config_abs.clone();
    let thread_js_path = js_path.clone();
    let thread_filter_steps = filter_steps.to_vec();
    let thread_refs = live_refs.clone();

    let join = std::thread::spawn(move || {
        live_poll_loop(
            &thread_config_path,
            &thread_base_dir,
            &thread_config_abs,
            &thread_js_path,
            &metric_paths,
            &thread_filter_steps,
            &thread_refs,
            &thread_stop,
        );
    });

    Ok(LivePlotHandle {
        stop_flag,
        join: Some(join),
        html_path,
        js_path,
        config_path: config_path.to_string(),
        base_dir: base_dir.to_path_buf(),
        config_abs,
        filter_steps: filter_steps.to_vec(),
        refs: live_refs,
    })
}

fn live_poll_loop(
    config_path: &str,
    base_dir: &Path,
    config_abs: &Path,
    js_path: &Path,
    metric_paths: &[PathBuf],
    filter_steps: &[String],
    refs: &[String],
    stop_flag: &AtomicBool,
) {
    let mut last_mtimes = snapshot_mtimes(metric_paths);
    let mut version: u64 = 1;

    while !stop_flag.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(500));

        let current_mtimes = snapshot_mtimes(metric_paths);
        if current_mtimes == last_mtimes {
            continue;
        }
        last_mtimes = current_mtimes;
        version += 1;

        if let Err(e) = do_live_update(
            config_path,
            base_dir,
            config_abs,
            js_path,
            filter_steps,
            refs,
            version,
            None,
        ) {
            eprintln!("{}: {}", "Plot update error".red(), e);
        }
    }
}

fn do_live_update(
    config_path: &str,
    base_dir: &Path,
    config_abs: &Path,
    js_path: &Path,
    filter_steps: &[String],
    refs: &[String],
    version: u64,
    status: Option<&str>,
) -> Result<()> {
    let config =
        RvcConfig::load(Path::new(config_path)).with_context(|| "Failed to reload config")?;
    let charts = build_diff_charts_ignore_errors(&config, base_dir, config_abs, filter_steps, refs);
    let mermaid_dag = build_mermaid_dag(&config, base_dir);
    let data_js = plots::render_data_js(&charts, version, status, mermaid_dag.as_deref());
    atomic_write(js_path, &data_js)?;
    Ok(())
}

fn build_diff_charts_ignore_errors(
    config: &RvcConfig,
    base_dir: &Path,
    config_abs: &Path,
    filter_steps: &[String],
    refs: &[String],
) -> Vec<plots::Chart> {
    match shared::load_metrics_by_ref(config, base_dir, config_abs, filter_steps, refs) {
        Ok(metrics_by_ref) => {
            let charts = plots::build_charts(&metrics_by_ref);
            order_charts_by_execution(config, charts)
        }
        Err(_) => {
            let current = shared::filter_metrics_by_steps(
                read_current_metrics(config, base_dir),
                filter_steps,
            );
            let charts = plots::build_charts(&[("working".to_string(), current)]);
            order_charts_by_execution(config, charts)
        }
    }
}

// ============================================================================
// Helpers
// ============================================================================

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content).with_context(|| format!("Failed to write {}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .with_context(|| format!("Failed to rename to {}", path.display()))?;
    Ok(())
}

fn snapshot_mtimes(paths: &[PathBuf]) -> Vec<Option<SystemTime>> {
    paths
        .iter()
        .map(|p| p.metadata().ok().and_then(|m| m.modified().ok()))
        .collect()
}

/// Collect metric file paths, optionally filtered to specific steps.
fn collect_metric_paths(
    config: &RvcConfig,
    base_dir: &Path,
    filter_steps: &[String],
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for (step_name, step_config) in &config.steps {
        if !filter_steps.is_empty() && !filter_steps.contains(step_name) {
            continue;
        }
        let wdir = step_config
            .wdir
            .as_ref()
            .map(|w| base_dir.join(w))
            .unwrap_or_else(|| base_dir.to_path_buf());
        for (_, metric_config) in &step_config.metrics {
            paths.push(wdir.join(metric_config.path()));
        }
    }
    paths
}

fn derive_project_name(base_dir: &Path) -> String {
    let abs = std::fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
    abs.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rvc")
        .to_string()
}

fn build_mermaid_dag(config: &RvcConfig, base_dir: &Path) -> Option<String> {
    let dag = Dag::build(config).ok()?;
    let statuses = shared::compute_step_statuses(config, base_dir).ok();

    let mermaid_md = if let Some(statuses) = statuses {
        let status_map: std::collections::HashMap<String, crate::step::StepStatus> =
            statuses.into_iter().collect();
        dag.to_mermaid_with_status(crate::mermaid::Direction::TopDown, &status_map)
    } else {
        dag.to_mermaid(crate::mermaid::Direction::TopDown)
    };

    let inner = mermaid_md
        .strip_prefix("```mermaid\n")
        .unwrap_or(&mermaid_md);
    let inner = inner.strip_suffix("```\n").unwrap_or(inner);
    Some(inner.trim().to_string())
}

fn order_charts_by_execution(
    config: &RvcConfig,
    mut charts: Vec<plots::Chart>,
) -> Vec<plots::Chart> {
    let config_idx: IndexMap<String, usize> = config
        .steps
        .keys()
        .enumerate()
        .map(|(idx, name)| (name.clone(), idx))
        .collect();

    let order: IndexMap<String, usize> = if let Ok(dag) = Dag::build(config) {
        let mut seq = Vec::new();
        for level in dag.topological_levels() {
            let mut names: Vec<String> = level.iter().map(|s| s.name.clone()).collect();
            names.sort_by_key(|n| config_idx.get(n).copied().unwrap_or(usize::MAX));
            seq.extend(names);
        }
        seq.into_iter().enumerate().map(|(i, n)| (n, i)).collect()
    } else {
        config_idx.clone()
    };

    charts.sort_by(|a, b| {
        let ia = order.get(&a.step).copied().unwrap_or(usize::MAX);
        let ib = order.get(&b.step).copied().unwrap_or(usize::MAX);
        ia.cmp(&ib).then(a.title.cmp(&b.title))
    });
    charts
}

fn open_in_browser(path: &Path) -> Result<()> {
    if std::env::var("RVC_NO_OPEN").ok().as_deref() == Some("1") {
        return Ok(());
    }

    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(abs_path.as_os_str())
            .spawn()
            .with_context(|| "Failed to open browser")?;
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(abs_path.as_os_str())
            .spawn()
            .with_context(|| "Failed to open browser")?;
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start"])
            .arg(abs_path.as_os_str())
            .spawn()
            .with_context(|| "Failed to open browser")?;
    }

    Ok(())
}
