use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::{CommonOptions, DoltTargetArgs};

#[cfg(target_os = "linux")]
#[derive(Subcommand)]
pub(crate) enum DevCommand {
    /// Print the supported hive-dev protocol.
    Capability,
    /// Register a backup copy in hive-dev without importing conversations.
    Import {
        /// Completed backup create directory.
        #[arg(long)]
        source: PathBuf,
        /// Fresh workspace under XDG_DATA_HOME/hive-dev.
        #[arg(long)]
        target: PathBuf,
    },
}

#[derive(Args)]
pub(crate) struct ReadinessArgs {
    /// Expected owning Area UUIDv7 in the saved work-root scope.
    #[arg(long, value_name = "UUID")]
    pub(crate) area: String,
    /// Exact Task UUIDv7 to check for readiness and Project membership.
    #[arg(long = "task", value_name = "UUID")]
    pub(crate) issue: String,
    /// Reviewed system checkout at the workspace policy pin.
    #[arg(long, value_name = "PATH")]
    pub(crate) policy_root: PathBuf,
    /// Reviewed commit of the workspace asset tree.
    #[arg(long, value_name = "OID")]
    pub(crate) asset_commit: String,
    /// Host-approved workflow participant for reference discovery.
    #[arg(long, value_name = "REF")]
    pub(crate) actor: String,
    /// Verify the Soul of this active registered Bot, when selected.
    #[arg(long, value_name = "UUID")]
    pub(crate) bot: Option<String>,
    /// Current Context evidence for Directive receipts only.
    #[arg(long, value_name = "PATH")]
    pub(crate) evidence_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum WorkspaceAction {
    /// Initialize a new workspace in an existing empty directory.
    Init {
        #[arg(long, value_name = "EMPTY_DIR")]
        target: PathBuf,
        /// Register this new workspace for the local runtime.
        #[arg(long)]
        register_runtime: bool,
    },
    /// Check an empty init target or inspect an explicit workspace without changes.
    Doctor {
        /// Existing empty directory to check before initialization.
        #[arg(long, value_name = "EMPTY_DIR")]
        target: Option<PathBuf>,
        #[command(flatten)]
        endpoint: DoltTargetArgs,
    },
    /// Check local prerequisites for one Task without starting work.
    ///
    /// Run inside --work-root. Supply --workspace, --workspace-id and --project
    /// to confirm the saved selection. A pass covers only this observation.
    Readiness(ReadinessArgs),
    #[command(flatten)]
    Runtime(WorkspaceCommand),
}

#[derive(Subcommand)]
pub(crate) enum WorkspaceCommand {
    /// Observe the selected workspace and local runtime evidence.
    Status(DoltTargetArgs),
    /// Start Dolt for an explicitly selected active workspace.
    Start {
        #[arg(long, value_name = "PATH")]
        dolt_bin: std::path::PathBuf,
        #[arg(long, value_name = "PORT")]
        port: OsString,
    },
    /// Gracefully stop the owned Dolt process for an explicitly selected workspace.
    Stop,
    /// Upgrade a stopped workspace to support shared Project slugs.
    MigrateProjectSlugs,
    /// Upgrade a stopped schema 2 workspace to store Task schema snapshots.
    MigrateTaskSchemas,
    /// Upgrade a stopped schema 3 workspace to bind named Task Artifacts.
    MigrateTaskArtifacts,
    /// Recover a previous boot's launch or resolve a pending request after a verified stop.
    Recover {
        /// Clear a stale Linux launch after a reboot. Refuse pending requests and exit proofs.
        #[arg(long, conflicts_with = "dolt_bin")]
        previous_boot: bool,
        /// Resolve a pending request with the original Dolt executable after a verified stop.
        #[arg(long, value_name = "PATH", required_unless_present = "previous_boot")]
        dolt_bin: Option<PathBuf>,
    },
}

impl WorkspaceAction {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            Self::Readiness(args) => {
                if common.work_root.is_none()
                    || common.workspace.is_none()
                    || common.project.is_none()
                    || args.target.workspace_id.is_none()
                {
                    return Err(
                        "Readiness requires --work-root, --workspace, --workspace-id and --project.",
                    );
                }
                Ok(())
            }
            Self::Runtime(WorkspaceCommand::Status(target)) => {
                if common.project.is_some() {
                    return Err(
                        "Workspace status accepts only workspace, database, and output selection.",
                    );
                }
                if target.has_any() && !target.has_all() {
                    return Err(
                        "Database inspection requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Doctor { target, endpoint } => {
                if common.project.is_some() {
                    return Err(
                        "Workspace doctor accepts only target, workspace, database, and output selection.",
                    );
                }
                if target.is_some() == common.workspace.is_some() {
                    return Err(
                        "Workspace doctor requires exactly one of --target or --workspace.",
                    );
                }
                if endpoint.has_any() && (target.is_some() || !endpoint.has_all()) {
                    return Err(
                        "Database inspection requires --workspace, --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Runtime(
                WorkspaceCommand::Start { .. }
                | WorkspaceCommand::Stop
                | WorkspaceCommand::Recover { .. }
                | WorkspaceCommand::MigrateProjectSlugs
                | WorkspaceCommand::MigrateTaskSchemas
                | WorkspaceCommand::MigrateTaskArtifacts,
            ) => {
                if common.workspace.is_none() || common.project.is_some() {
                    return Err(
                        "Workspace maintenance and runtime commands require an explicit --workspace and do not accept --project.",
                    );
                }
                Ok(())
            }
            Self::Init { .. } if common.workspace.is_some() || common.project.is_some() => {
                Err("workspace init accepts only --target and output selection.")
            }
            Self::Init { .. } => Ok(()),
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum BackupCommand {
    /// Create a local backup of a stopped, registered workspace.
    Create {
        #[arg(long, value_name = "NEW_DIR")]
        destination: PathBuf,
        /// Include verified private Bot conversation snapshots.
        #[arg(long)]
        include_conversations: bool,
    },
    /// Restore a local backup into a separate inactive workspace.
    Restore {
        #[arg(long, value_name = "SNAPSHOT")]
        source: PathBuf,
        #[arg(long, value_name = "EMPTY_DIR")]
        target: PathBuf,
        /// Restore the private Bot conversations listed in the backup.
        #[arg(long)]
        include_conversations: bool,
    },
}

impl BackupCommand {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            Self::Restore { .. } => {
                if common.workspace.is_some() || common.project.is_some() {
                    return Err("Backup restore accepts only --source and --target for selection.");
                }
                Ok(())
            }
            Self::Create { .. } => {
                if common.workspace.is_none() || common.project.is_some() {
                    return Err(
                        "Backup create requires an explicit --workspace and does not accept --project.",
                    );
                }
                Ok(())
            }
        }
    }
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    /// Validate the whole workspace.
    #[arg(long)]
    pub(crate) all: bool,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

impl ValidateArgs {
    pub(super) fn validate_dolt_selection(
        &self,
        common: &CommonOptions,
    ) -> Result<(), &'static str> {
        const ERROR: &str =
            "Dolt validation accepts only an explicit local database and whole-workspace scope.";
        if common.project.is_some() || (!self.all && common.workspace.is_some()) {
            return Err(ERROR);
        }
        if !self.all {
            return Err("Dolt validation requires --all, --workspace-id, --database, and --port.");
        }
        Ok(())
    }
}
