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

        /// Run steps sequentially (disable parallelism)
        #[arg(short, long)]
        single_item: bool,
    },

    /// Show pipeline status
    Status {
        /// Specific steps to check
        #[arg(value_name = "STEP")]
        steps: Vec<String>,
    },

    /// Output the pipeline DAG in Mermaid format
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
}

#[derive(ValueEnum, Clone, Debug, Default)]
pub enum DagFormat {
    #[default]
    Mermaid,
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
