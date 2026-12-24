use clap::{Args, Subcommand, ValueEnum};

use super::{DoltTargetArgs, ListArgs, parse_slug};

#[derive(Subcommand)]
pub(crate) enum DirectiveCommand {
    /// List directives in the selected scope.
    List {
        #[arg(long, value_enum, default_value = "active")]
        status: DirectiveStatus,
        #[command(flatten)]
        page: ListArgs,
        #[arg(long)]
        cursor: Option<String>,
        #[command(flatten)]
        selection: DirectiveSelection,
    },
    /// Read a directive in the selected scope.
    Show {
        #[arg(value_parser = parse_slug)]
        id: String,
        #[command(flatten)]
        selection: DirectiveSelection,
    },
}

#[derive(Args)]
pub(crate) struct DirectiveSelection {
    #[arg(long)]
    pub(crate) workspace_scope: bool,
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Clone, Debug, ValueEnum)]
pub(crate) enum DirectiveStatus {
    Proposed,
    Active,
    Superseded,
    Withdrawn,
    All,
}
