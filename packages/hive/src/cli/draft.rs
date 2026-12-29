//! Local Markdown editing is separate from approval and applying a write.
use clap::{Args, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

use super::DoltTargetArgs;

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Record {
    #[value(name = "task")]
    #[serde(rename = "task", alias = "issue")]
    Issue,
    Artifact,
}

#[derive(Args)]
pub(crate) struct Selection {
    /// Override the configured Area with an exact Area UUIDv7.
    #[arg(long)]
    pub(crate) area: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum DraftCommand {
    /// Start a local Markdown file without writing to Hive.
    /// For a Task, supply exactly one of --builtin or --schema-file.
    New {
        record: Record,
        #[arg(long)]
        title: String,
        /// Task type (default task) or Artifact kind (default report).
        #[arg(long)]
        kind: Option<String>,
        /// Explicit Artifact link to create, area:UUID or task:UUID.
        #[arg(long)]
        scope: Option<String>,
        /// Exact Markdown name from the selected Task’s saved schema.
        #[arg(long, requires = "scope")]
        name: Option<String>,
        #[command(flatten)]
        schema: super::issue::SchemaSelection,
        #[command(flatten)]
        selection: Selection,
    },
    /// Copy one record and its base revision into a fresh local file.
    Edit {
        record: Record,
        /// Task UUIDv7 or quoted '#number', or Artifact UUIDv7.
        id: String,
        /// Existing direct Artifact link, area:UUID or task:UUID.
        #[arg(long)]
        scope: Option<String>,
        #[command(flatten)]
        selection: Selection,
    },
    /// Inspect local changes, conflicts and request bindings without approving.
    Status {
        /// Actor reference for the requests under review.
        #[arg(long)]
        actor: String,
        #[command(flatten)]
        selection: Selection,
    },
    /// Apply selected drafts in order. Each request commits separately.
    ///
    /// Assigned agents can supply --item REQUEST_UUID for permitted routine
    /// writes. Operators supply --item REQUEST_UUID=EVIDENCE_FILE for each
    /// reviewed request. Exit 8 stops later requests. Retry unchanged requests
    /// with the same IDs and current authority. Refresh stale drafts first.
    Apply {
        /// Actor reference bound to the selected requests.
        #[arg(long)]
        actor: String,
        /// Repeat once per selected request. Reuse the same IDs on retry.
        #[arg(long, required = true, value_name = "REQUEST_UUID=EVIDENCE_FILE")]
        item: Vec<String>,
        #[command(flatten)]
        selection: Selection,
    },
}
