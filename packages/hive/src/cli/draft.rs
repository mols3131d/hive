//! Local Markdown editing is separate from approval and applying a write.
use clap::{Args, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

use super::DoltTargetArgs;

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Record {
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
    New {
        record: Record,
        #[arg(long)]
        title: String,
        /// Issue type (default task) or Artifact kind (default report).
        #[arg(long)]
        kind: Option<String>,
        /// Explicit Artifact link to create, area:UUID or issue:UUID.
        #[arg(long)]
        scope: Option<String>,
        #[command(flatten)]
        selection: Selection,
    },
    /// Copy one record and its base revision into a fresh local file.
    Edit {
        record: Record,
        /// Exact Issue or Artifact UUIDv7.
        id: String,
        /// Existing direct Artifact link, area:UUID or issue:UUID.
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
    /// Apply selected drafts in order, with separate reviewed evidence for each.
    ///
    /// An operator or trusted host supplies each decision. Each request commits
    /// separately. Exit 8 marks an uncertain outcome and stops later requests.
    /// Keep the local files and retry unchanged requests with the same IDs and
    /// current evidence. For stale revisions, compare with a fresh draft and
    /// obtain a new review.
    Apply {
        /// Actor reference bound to the reviewed requests.
        #[arg(long)]
        actor: String,
        /// Repeat once per selected request. Reuse the same IDs on retry.
        #[arg(long, required = true, value_name = "REQUEST_UUID=EVIDENCE_FILE")]
        item: Vec<String>,
        #[command(flatten)]
        selection: Selection,
    },
}
