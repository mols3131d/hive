use clap::{Args, Subcommand};

use super::{CommonOptions, DoltTargetArgs};

#[derive(Subcommand)]
pub(crate) enum ResourceCommand {
    /// List committed Resource metadata in one explicit scope.
    List(ResourceListArgs),
    /// Show one committed Resource and its stored URI.
    Show(ResourceShowArgs),
}

#[derive(Args)]
pub(crate) struct ResourceListArgs {
    /// Select Resources across the workspace.
    #[arg(long)]
    pub(crate) all: bool,
    /// Select Resources directly linked to this Area UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    /// Select Resources directly linked to this Task UUIDv7.
    #[arg(long = "task", value_name = "ID", allow_negative_numbers = true)]
    pub(crate) issue: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ResourceShowArgs {
    /// Canonical lowercase UUIDv7 Resource selector.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) resource: String,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

impl ResourceCommand {
    pub(super) fn validate_dolt_selection(
        &self,
        common: &CommonOptions,
    ) -> Result<(), &'static str> {
        if common.project.is_some() {
            return Err(
                "Dolt Resource reads accept only an explicit local database and workspace ID.",
            );
        }
        Ok(())
    }
}
