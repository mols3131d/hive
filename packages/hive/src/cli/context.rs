use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::{CommonOptions, DoltTargetArgs};

#[derive(Subcommand)]
pub(crate) enum ContextCommand {
    /// Resolve bounded current workspace context.
    Resolve(ContextResolveArgs),
}

#[derive(Args, Default)]
pub(crate) struct ContextResolveArgs {
    /// Reviewed local Hive system checkout at the workspace's policy pin.
    #[arg(long, value_name = "PATH")]
    pub(crate) policy_root: Option<PathBuf>,
    /// Exact commit of the selected workspace asset tree.
    #[arg(long, value_name = "OID")]
    pub(crate) asset_commit: Option<String>,
    /// Exact workflow participant reference.
    #[arg(long, value_name = "REF")]
    pub(crate) actor: Option<String>,
    /// Include the verified Soul of this active registered Bot.
    #[arg(long, value_name = "UUID")]
    pub(crate) bot: Option<String>,
    #[arg(long, value_name = "UUID")]
    pub(crate) area: Option<String>,
    /// Read a Task by UUID or quoted number such as '#42', including its saved schema and documents.
    #[arg(long = "task", value_name = "UUID-OR-#NUMBER")]
    pub(crate) issue: Option<String>,
    /// Inspect current Task handoff references without resolving bodies.
    #[arg(long)]
    pub(crate) list_handoffs: bool,
    /// Exact UUIDv7 of an Artifact body to include. Repeat up to 25 times.
    #[arg(long, value_name = "UUID")]
    pub(crate) include_artifact: Vec<String>,
    /// Bounded versioned nonsecret JSON provenance for this request.
    #[arg(long, value_name = "PATH")]
    pub(crate) evidence_file: Option<PathBuf>,
    /// Independent invocation UUID required for current body declarations.
    #[arg(long, value_name = "UUID")]
    pub(crate) invocation_id: Option<String>,
    /// Continue one reference list using its previous next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    /// Total inline body budget in UTF-8 bytes.
    #[arg(long, value_name = "BYTES", allow_negative_numbers = true)]
    pub(crate) budget: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

pub(crate) const MAX_CONTEXT_ARTIFACTS: usize = 25;

impl ContextResolveArgs {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if self.policy_root.is_none() {
            if common.workspace.is_some() && self.target.has_all() && common.work_root.is_none() {
                return Err(
                    "Context resolve requires --workspace, --workspace-id, --database, --port, and --policy-root.",
                );
            }
            return Err("Context resolve requires an explicit --policy-root.");
        }
        Ok(())
    }
}
