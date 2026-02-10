use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(name = "rvc")]
#[command(author, version, about = "RVC - Rust Version Control for data pipelines", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Path to rvc.yaml file
    #[arg(short = 'd', long = "dag", default_value = "rvc.yaml", global = true)]
    pub file: String,

    /// Show what would run without executing
    #[arg(short = 'n', long, global = true)]
    pub dry_run: bool,

    /// Verbose output
    #[arg(short = 'v', long, global = true)]
    pub verbose: bool,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Run the pipeline (execute steps that need updating)
    Run {
        /// Specific steps to run (and their dependencies)
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Force re-run of all steps
        #[arg(short, long)]
        force: bool,

        /// Disable parallel execution (run all steps one at a time)
        #[arg(long)]
        no_parallel: bool,

        /// Execute only the specified steps, ignoring dependencies
        #[arg(long)]
        single: bool,

        /// Open live-updating Vega-Lite plots in the browser during execution
        #[arg(long)]
        live: bool,

        /// Git refs to compare in live plots (base, then targets).
        /// Only used with --live.
        #[arg(long = "ref", value_name = "REF")]
        refs: Vec<String>,
    },

    /// Show pipeline status
    Status {
        /// Specific steps to check
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Output as JSON
        #[arg(long)]
        json: bool,

        /// Output as YAML
        #[arg(long)]
        yaml: bool,
    },

    /// Output the pipeline DAG
    Dag {
        /// Output format
        #[arg(long, value_enum, default_value = "mermaid")]
        format: DagFormat,

        /// Direction of the flowchart
        #[arg(long, value_enum, default_value = "top-down")]
        direction: DagDirection,

        /// Output to file instead of stdout
        #[arg(short, long)]
        output: Option<String>,
    },

    /// Generate Vega-Lite plots from metrics (diff vs HEAD by default)
    Plots {
        /// Specific steps to plot metrics for
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Git refs to compare (base, then targets).
        /// Default: diff working vs HEAD
        #[arg(long = "ref", value_name = "REF")]
        refs: Vec<String>,

        /// Do not open the browser
        #[arg(long)]
        no_open: bool,

        /// Show only current working tree (no diff)
        #[arg(long)]
        no_diff: bool,
    },

    /// Manage pipeline cache (push/pull/status)
    Cache {
        #[command(subcommand)]
        command: CacheCommands,
    },

    /// Show metrics from the current run
    Metrics {
        /// Specific steps to show metrics for
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Compare metrics between git states
        #[arg(long)]
        diff: bool,

        /// Git refs to compare (base, then targets).
        /// Default: uncommitted vs HEAD, or branch vs main, or HEAD vs HEAD~1
        #[arg(long = "ref", value_name = "REF")]
        refs: Vec<String>,

        /// Number of points to show in timeseries summaries
        #[arg(long, default_value = "12")]
        points: usize,

        /// Show all points in timeseries (disables summary)
        #[arg(long)]
        all: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,

        /// Output as YAML
        #[arg(long)]
        yaml: bool,

        /// Output as Markdown tables
        #[arg(long)]
        markdown: bool,

        /// Show timestamps instead of time deltas in timeseries
        #[arg(long)]
        timestamps: bool,

        /// Force showing deltas in diff output
        #[arg(long, conflicts_with = "no_deltas")]
        deltas: bool,

        /// Hide deltas in diff output
        #[arg(long, conflicts_with = "deltas")]
        no_deltas: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum CacheCommands {
    /// Push cache files to remote storage (S3-compatible)
    Push {
        /// Specific steps to push (default: all steps in lock)
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Number of concurrent transfers (default: number of CPU cores)
        #[arg(short, long)]
        jobs: Option<usize>,

        /// Ignore etag cache and re-upload all files
        #[arg(short, long)]
        force: bool,
    },

    /// Pull cache files from remote storage and restore to workspace
    Pull {
        /// Specific steps to pull (default: all steps in lock)
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Number of concurrent transfers (default: number of CPU cores)
        #[arg(short, long)]
        jobs: Option<usize>,

        /// Ignore local cache and re-download all files
        #[arg(short, long)]
        force: bool,
    },

    /// Show cache presence/push status for locked artifacts
    Status {
        /// Specific steps to inspect (default: all steps in lock)
        #[arg(value_name = "STEP")]
        steps: Vec<String>,

        /// Output as JSON
        #[arg(long)]
        json: bool,

        /// Output as YAML
        #[arg(long)]
        yaml: bool,
    },

    /// Clean cache entries that are not referenced by current lock/branches/tags
    Clean {
        /// Ignore tags when collecting referenced locks
        #[arg(long)]
        ignore_tags: bool,

        /// Ignore branches when collecting referenced locks
        #[arg(long)]
        ignore_branches: bool,
    },
}

#[derive(ValueEnum, Clone, Debug, Default)]
pub enum DagFormat {
    #[default]
    Mermaid,
    Ascii,
}

#[derive(ValueEnum, Clone, Debug, Default)]
pub enum DagDirection {
    #[default]
    #[value(name = "top-down", alias = "td")]
    TopDown,
    #[value(name = "bottom-up", alias = "bt")]
    BottomUp,
    #[value(name = "left-right", alias = "lr")]
    LeftRight,
    #[value(name = "right-left", alias = "rl")]
    RightLeft,
}

impl From<DagDirection> for crate::mermaid::Direction {
    fn from(dir: DagDirection) -> Self {
        match dir {
            DagDirection::TopDown => crate::mermaid::Direction::TopDown,
            DagDirection::BottomUp => crate::mermaid::Direction::BottomUp,
            DagDirection::LeftRight => crate::mermaid::Direction::LeftRight,
            DagDirection::RightLeft => crate::mermaid::Direction::RightLeft,
        }
    }
}
