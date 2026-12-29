use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Device {
    Source,
    Receiver,
}

impl Device {
    pub(super) fn peer(self) -> Self {
        match self {
            Self::Source => Self::Receiver,
            Self::Receiver => Self::Source,
        }
    }
}

#[derive(Args)]
pub(crate) struct Enrollment {
    /// Fixed installation identity on both trips. Only source supplies --workspace.
    #[arg(long)]
    pub device: Device,
    /// Private GitHub repository, OWNER/NAME.
    #[arg(long)]
    pub repo: String,
    #[arg(long)]
    pub repo_id: u64,
    #[arg(long)]
    pub node_id: String,
    #[arg(long)]
    pub account: String,
    #[arg(long)]
    pub release_id: u64,
    #[arg(long, default_value = "hive-control")]
    pub control_branch: String,
    /// Trusted initial control branch tip.
    #[arg(long)]
    pub seed: String,
    /// Original writer's primary OpenPGP fingerprint.
    #[arg(long)]
    pub source_key: String,
    /// Original receiver's primary OpenPGP fingerprint.
    #[arg(long)]
    pub receiver_key: String,
    /// Confirm the sole initial writer, both keys, destination and retained history.
    #[arg(long, required = true)]
    pub approve_pair: bool,
}

#[derive(Args)]
pub(crate) struct Scope {
    /// Operator's evidence reference for stopped workers and quiescent editors.
    #[arg(long)]
    pub stop_evidence: String,
    /// Transfer private conversations too. Requires matching receiver opt-in.
    #[arg(long)]
    pub include_conversations: bool,
}

#[derive(Args)]
pub(crate) struct SyncViewArgs {
    #[arg(long = "task", value_name = "TASK")]
    pub issue: String,
    /// Reviewed publication time in UTC, YYYY-MM-DDTHH:MM:SSZ.
    #[arg(long)]
    pub timestamp: String,
    #[arg(long)]
    pub progress: String,
    #[arg(long)]
    pub result: String,
    #[arg(long)]
    pub handoff: String,
    #[arg(long)]
    pub verification: String,
    /// Approve the exact preview and its retention in Git history.
    #[arg(long)]
    pub approve: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum SyncCommand {
    /// Enroll one installation. Both must pin the same source, keys and seed.
    Enroll {
        #[arg(long)]
        workspace_id: String,
        #[command(flatten)]
        enrollment: Enrollment,
    },
    /// Inspect the local journal. Add --remote to verify the control chain.
    Status {
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        remote: bool,
    },
    /// Verify an older page of decisions on a blocked peer, without granting writes.
    CatchUp {
        #[arg(long)]
        workspace_id: String,
    },
    /// Review all Projects and history at the stopped revisions.
    Preview {
        #[arg(long)]
        workspace_id: String,
        #[command(flatten)]
        scope: Scope,
    },
    /// Freeze the reviewed source and publish a signed encrypted backup.
    Offer {
        #[arg(long)]
        workspace_id: String,
        #[command(flatten)]
        scope: Scope,
        /// Approval digest from sync preview.
        #[arg(long)]
        approve: String,
    },
    /// Restore the offered backup to a fresh inactive root.
    Receive {
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        transfer_id: String,
        #[arg(long)]
        target: PathBuf,
        #[arg(long)]
        include_conversations: bool,
    },
    /// Accept the exact verified offer and register the new root, without starting.
    Activate {
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        target: PathBuf,
        /// Approval digest from sync receive.
        #[arg(long)]
        approve: String,
    },
    /// Abort this transfer or cancel its offer unless the peer accepted.
    Cancel {
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        transfer_id: String,
    },
    /// Preview or separately approve a Task summary on the private main README.
    View {
        #[arg(long)]
        workspace_id: String,
        #[command(flatten)]
        view: SyncViewArgs,
    },
}
