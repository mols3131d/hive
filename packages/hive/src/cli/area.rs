use clap::{Args, Subcommand};

use super::{CommonOptions, DoltTargetArgs, WriteReview};

#[derive(Subcommand)]
pub(crate) enum AreaCommand {
    /// List committed root Areas or the direct children of one Area.
    List(AreaListArgs),
    /// Show the committed Area hierarchy or one subtree.
    Tree(AreaTreeArgs),
    /// Show one committed Area.
    Show(AreaShowArgs),
    /// Create a root Area or a direct child of an explicit parent.
    Create(AreaCreateArgs),
}

#[derive(Args)]
pub(crate) struct AreaCreateArgs {
    #[arg(long)]
    pub(crate) slug: String,
    #[arg(long)]
    pub(crate) name: String,
    /// Exact parent UUIDv7. Omit for a root Area.
    #[arg(long)]
    pub(crate) parent: Option<String>,
    /// Expected revision of the selected parent as PARENT=REV.
    #[arg(long)]
    pub(crate) if_match: Option<String>,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Create directly (the default for an assigned Queen).
    #[arg(long, conflicts_with_all = ["evidence_file", "preview", "inline_decision"])]
    pub(crate) direct: bool,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct AreaListArgs {
    /// Select the direct children of this canonical lowercase UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) parent: Option<String>,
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
pub(crate) struct AreaTreeArgs {
    /// Select the subtree rooted at this canonical lowercase UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) root: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct AreaShowArgs {
    /// Canonical lowercase UUIDv7 Area selector.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

impl AreaCommand {
    pub(super) fn validate_dolt_selection(
        &self,
        common: &CommonOptions,
    ) -> Result<(), &'static str> {
        match self {
            Self::Create(_) => {
                if common.project.is_some() {
                    return Err("Area create requires explicit workspace or exact parent scope.");
                }
            }
            _ if common.project.is_some() => {
                return Err(
                    "Dolt Area reads accept only an explicit local database and workspace ID.",
                );
            }
            _ => {}
        }
        Ok(())
    }
}
