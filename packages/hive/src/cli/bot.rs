use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::{CommonOptions, DoltTargetArgs, ListArgs, add_leaf_options, parse_slug};

#[derive(Subcommand)]
pub(crate) enum BotCommand {
    /// Register a Queen from a reviewed, committed Soul.
    #[command(skip)]
    Register(BotRegisterArgs),
    /// Retire an execution-reconciled Queen.
    #[command(skip)]
    Retire(BotRetireArgs),
    /// List registered Queens.
    List {
        #[command(flatten)]
        page: ListArgs,
        /// Registry filter (active by default, retired, or all).
        #[arg(long)]
        status: Option<String>,
        /// Continue from next_cursor.
        #[arg(long)]
        cursor: Option<String>,
        #[command(flatten)]
        target: DoltTargetArgs,
    },
    /// Show a registered Bot's identity and routing metadata.
    Show {
        #[arg(value_name = "BOT-ID", value_parser = parse_slug)]
        bot_id: String,
        /// Inspect the Soul at this full asset Git commit.
        #[arg(long)]
        asset_commit: Option<String>,
        #[command(flatten)]
        target: DoltTargetArgs,
    },
}

#[derive(Args)]
pub(crate) struct BotRegisterArgs {
    /// Canonical lowercase kebab-case registry slug.
    #[arg(long)]
    pub(crate) slug: String,
    #[arg(long)]
    pub(crate) name: String,
    /// Exact lowercase Git commit object ID of the clean asset HEAD.
    #[arg(long, value_name = "REV")]
    pub(crate) asset_revision: String,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Current request-bound operator decision.
    #[arg(long)]
    pub(crate) evidence_file: PathBuf,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct BotRetireArgs {
    /// Exact lowercase Queen UUIDv7.
    pub(crate) bot_id: String,
    /// Expected active Queen revision.
    #[arg(long)]
    pub(crate) if_match: String,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Current request-bound review of the execution reconciliation.
    #[arg(long)]
    pub(crate) evidence_file: PathBuf,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

impl BotCommand {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.project.is_none() {
            return Ok(());
        }
        Err(match self {
            Self::Register(_) => "Bot register applies to the selected workspace.",
            Self::Retire(_) => "Bot retire applies to the selected workspace.",
            Self::Show {
                asset_commit: Some(_),
                ..
            } => "Soul inspection accepts only explicit workspace and Bot selection.",
            _ => "Dolt Bot inspection accepts only an explicit local database and workspace ID.",
        })
    }
}

pub(super) fn add_commands(cli: clap::Command) -> clap::Command {
    cli.mut_subcommand("bot", |bot| {
        bot.subcommand(add_leaf_options(BotRegisterArgs::augment_args(
            clap::Command::new("register")
                .about("Register a Queen from a reviewed, committed Soul."),
        )))
        .subcommand(add_leaf_options(BotRetireArgs::augment_args(
            clap::Command::new("retire").about("Retire an execution-reconciled Queen."),
        )))
    })
}
