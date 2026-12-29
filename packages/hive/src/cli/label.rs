use clap::{Args, Subcommand};

use super::DoltTargetArgs;

#[derive(Subcommand)]
pub(crate) enum LabelCommand {
    /// List committed Labels in one explicit scope.
    List(LabelListArgs),
}

#[derive(Args)]
pub(crate) struct LabelListArgs {
    /// Select all workspace Labels, including unlinked Labels.
    #[arg(long)]
    pub(crate) all: bool,
    /// Select Labels on Tasks owned directly by this Area UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    /// Select Labels linked directly to this Task UUIDv7.
    #[arg(long = "task", value_name = "ID", allow_negative_numbers = true)]
    pub(crate) issue: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}
