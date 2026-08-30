use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(name = "kiln", about = "Reproducible local experiment runner", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub global: GlobalArgs,
}

#[derive(Parser)]
pub struct GlobalArgs {
    /// Project root directory.
    #[arg(long, global = true)]
    pub root: Option<std::path::PathBuf>,

    /// Output format.
    #[arg(long, global = true, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Human,
    Json,
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Human => write!(f, "human"),
            Self::Json => write!(f, "json"),
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Initialize a new Kiln experiment directory.
    Init,

    /// Plan an experiment without running it.
    Plan(PlanArgs),

    /// Plan and execute an experiment.
    Run(RunArgs),

    /// Resume an interrupted experiment.
    Resume(ResumeArgs),

    /// Inspect an experiment or run.
    Inspect(InspectArgs),

    /// Compare two experiment campaigns.
    Compare(CompareArgs),

    /// Verify manifest integrity of an experiment.
    Verify(VerifyArgs),

    /// Run a fresh campaign from a completed campaign's immutable spec.
    Replicate(ReplicateArgs),

    /// Export a verified campaign as a directory bundle.
    Export(ExportArgs),

    /// Import a verified directory bundle without changing its evidence.
    Import(ImportArgs),
}

#[derive(Parser)]
pub struct PlanArgs {
    /// Path to the experiment TOML specification.
    pub spec: std::path::PathBuf,

    /// Filter matrix dimensions: key=value pairs.
    #[arg(short, long, num_args = 1..)]
    pub set: Vec<String>,
}

#[derive(Parser)]
pub struct RunArgs {
    /// Path to the experiment TOML specification.
    pub spec: std::path::PathBuf,

    /// Filter matrix dimensions: key=value pairs.
    #[arg(short, long, num_args = 1..)]
    pub set: Vec<String>,
}

#[derive(Parser)]
pub struct ResumeArgs {
    /// Full experiment ID (ULID) to resume.
    pub experiment_id: String,
}

#[derive(Parser)]
pub struct InspectArgs {
    /// Experiment ID or run ID (full ULID or EXPERIMENT/RUN form).
    pub id: String,
}

#[derive(Parser)]
pub struct CompareArgs {
    /// Previous experiment ID (ULID).
    pub previous: String,

    /// Current experiment ID (ULID).
    pub current: String,
}

#[derive(Parser)]
pub struct VerifyArgs {
    /// Full experiment ID (ULID) to verify.
    pub experiment_id: String,
}

#[derive(Parser)]
pub struct ReplicateArgs {
    /// Full source experiment ID (ULID).
    pub experiment_id: String,
}

#[derive(Parser)]
pub struct ExportArgs {
    /// Full experiment ID (ULID).
    pub experiment_id: String,
    /// New directory to create.
    pub destination: std::path::PathBuf,
}

#[derive(Parser)]
pub struct ImportArgs {
    /// Exported campaign directory containing plan.json and manifest.json.
    pub bundle: std::path::PathBuf,
}
