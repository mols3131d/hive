use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

use super::DoltTargetArgs;

#[derive(Subcommand)]
pub(crate) enum OperationCommand {
    /// Inspect the durable outcome of one request.
    Show(OperationShowArgs),
}

#[derive(Args)]
pub(crate) struct OperationShowArgs {
    #[arg(value_name = "REQUEST_ID")]
    pub(crate) request_id: Option<String>,
    /// Inspect a planning receipt as the workspace operator or agent.
    #[arg(long, value_enum, conflicts_with_all = ["invocation_id", "evidence_file"])]
    pub(crate) planning: Option<PlanningOperation>,
    /// Exact destination of an inspected Project membership request.
    #[arg(long, requires = "planning")]
    pub(crate) target_project: Option<String>,
    /// Require the original request fingerprint in the planning receipt.
    #[arg(long, requires = "planning")]
    pub(crate) fingerprint: Option<String>,
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Exact Task UUIDv7 for workflow or project-add-task inspection.
    #[arg(long = "task", value_name = "UUID")]
    pub(crate) issue: Option<String>,
    #[arg(long)]
    pub(crate) actor: Option<String>,
    #[arg(long)]
    pub(crate) invocation_id: Option<String>,
    #[arg(long)]
    pub(crate) evidence_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum PlanningOperation {
    AreaCreate,
    ProjectCreate,
    #[value(name = "project-add-task")]
    ProjectAddIssue,
}
