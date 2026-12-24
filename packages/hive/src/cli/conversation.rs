use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Arg, ArgAction, Args, Subcommand};

use super::{
    CommonArgs, CommonOptions, DoltTargetArgs, Invocation, ParseFailure, matched_leaf, recovery,
    requested_format, safe_parse_message,
};

#[derive(Subcommand)]
pub(crate) enum ConversationCommand {
    /// Show one preserved Queen conversation.
    Show(ConversationSelectionArgs),
    /// Export one preserved Queen conversation to a new Markdown file.
    Export {
        #[command(flatten)]
        selection: ConversationSelectionArgs,
        /// Explicit path to a new Markdown file.
        #[arg(long, value_name = "PATH")]
        destination: Option<PathBuf>,
    },
}

#[derive(Args)]
pub(crate) struct ConversationSelectionArgs {
    /// Canonical lowercase UUIDv7 of the registered Queen.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) bot: Option<OsString>,
    /// Canonical lowercase UUIDv7 of the preserved conversation.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) id: Option<OsString>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ConversationListArgs {
    /// Canonical lowercase UUIDv7 of the registered Queen.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) bot: Option<OsString>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ConversationImportArgs {
    /// Canonical lowercase UUIDv7 of the active registered Queen.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) bot: Option<OsString>,
    /// Read Markdown from this regular file.
    #[arg(long, value_name = "PATH")]
    pub(crate) file: Option<PathBuf>,
    /// Read Markdown from standard input.
    #[arg(long)]
    pub(crate) stdin: bool,
    /// Optional single-line title.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Optional opaque host session reference.
    #[arg(long)]
    pub(crate) session_ref: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

impl ConversationCommand {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            Self::Export {
                destination: None, ..
            } => Err("Conversation export requires --destination."),
            Self::Export { .. } if common.project.is_some() => Err(
                "Conversation export accepts only explicit workspace and conversation selection.",
            ),
            Self::Show(_) if common.project.is_some() => {
                Err("Conversation show accepts only explicit workspace and conversation selection.")
            }
            _ => Ok(()),
        }
    }
}

impl ConversationImportArgs {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.project.is_some() {
            return Err("Conversation import accepts only explicit workspace and Queen selection.");
        }
        if self.file.is_some() == self.stdin {
            return Err("Conversation import requires exactly one of --file or --stdin.");
        }
        Ok(())
    }
}

pub(super) fn parse(
    cli: &clap::Command,
    args: &[OsString],
) -> Option<Result<Invocation, ParseFailure>> {
    if !args.iter().skip(1).any(|arg| arg == "conversation")
        || !args
            .iter()
            .skip(1)
            .any(|arg| arg == "list" || arg == "import")
    {
        return None;
    }
    let cli = cli.clone();
    let (matches, error) = match cli.clone().try_get_matches_from(args) {
        Ok(matches) => (matches, None),
        Err(error) => {
            let partial = cli
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok();
            let matches = recovery::retry_conversation_failure(&cli, args, error.kind(), "list")
                .or_else(|| {
                    recovery::retry_conversation_failure(&cli, args, error.kind(), "import")
                })
                .or_else(|| {
                    recovery::recover_unknown_long(
                        &cli,
                        args,
                        partial.as_ref()?,
                        &error,
                        "conversation",
                    )
                })
                .or(partial)?;
            (matches, Some(error.kind()))
        }
    };
    let (name, leaf) = matched_leaf(&cli, &matches)?;
    let action = match name.as_str() {
        "conversation list" => "list",
        "conversation import" => "import",
        _ => return None,
    };

    if error.is_none() && leaf.get_flag("help") {
        let help = cli.mut_subcommand("conversation", |command| {
            command.mut_subcommand(action, |leaf| {
                leaf.mut_arg("help", |arg| arg.action(ArgAction::Help))
            })
        });
        return Some(Err(ParseFailure::Display(
            help.try_get_matches_from(args)
                .expect_err("matched conversation help"),
        )));
    }
    let format = requested_format(Some(&matches), Some(leaf));
    if let Some(error) = error {
        return Some(Err(ParseFailure::Invalid {
            format,
            command: Some(name),
            message: safe_parse_message(error).to_owned(),
        }));
    }
    Some(super::parse_invocation(&matches, leaf, name, format))
}

pub(super) fn add_commands(cli: clap::Command) -> clap::Command {
    let leaf = |name, about| {
        clap::Command::new(name)
            .about(about)
            .disable_help_flag(true)
            .arg(
                Arg::new("help")
                    .short('h')
                    .long("help")
                    .action(ArgAction::SetTrue)
                    .help("Print help"),
            )
    };
    let list =
        ConversationListArgs::augment_args(leaf("list", "List published metadata for one Queen."));
    let import = ConversationImportArgs::augment_args(leaf(
        "import",
        "Import explicitly selected Markdown for an active registered Queen.",
    ));
    cli.mut_subcommand("conversation", |command| {
        command
            .subcommand(CommonArgs::augment_args(list))
            .subcommand(CommonArgs::augment_args(import))
    })
}
