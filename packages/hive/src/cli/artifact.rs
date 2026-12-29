use std::ffi::OsString;
use std::path::PathBuf;

use clap::{ArgAction, ArgMatches, Args, builder::OsStringValueParser, error::ErrorKind};

use super::{
    CommonArgs, DoltTargetArgs, Invocation, ParseFailure, WriteReview, add_leaf_options,
    decode_args, matched_leaf, parse_invocation, recovery, requested_format, safe_parse_message,
};

pub(crate) enum DoltArtifactCommand {
    List(ArtifactListArgs),
    Show(ArtifactShowArgs),
    Create(ArtifactCreateArgs),
    Update(ArtifactUpdateArgs),
}

#[derive(Args)]
pub(crate) struct ArtifactCreateArgs {
    /// An exact Area UUIDv7 for a direct link. Omit for a standalone Artifact.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Expected revision of the selected Area as AREA=REV.
    #[arg(long)]
    pub(crate) if_match: Option<String>,
    #[arg(long)]
    pub(crate) kind: String,
    #[arg(long)]
    pub(crate) title: String,
    /// UTF-8 Markdown file, up to 64 KiB.
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    /// Current direct-Area delegation. Requires its saved --evidence-file reference.
    #[arg(long, requires = "evidence_file", conflicts_with_all = ["preview", "decision"])]
    pub(crate) delegation_source: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ArtifactUpdateArgs {
    /// Exact Artifact UUIDv7.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    /// The Artifact's single direct Area link. Omit for a standalone Artifact.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Expected Artifact revision as ARTIFACT=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    /// Replacement UTF-8 Markdown file, up to 64 KiB.
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ArtifactListArgs {
    /// Select one direct scope as area:UUID, project:UUID, task:UUID, or resource:UUID.
    #[arg(long, value_name = "KIND:ID", allow_negative_numbers = true)]
    pub(crate) scope: Option<String>,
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
pub(crate) struct ArtifactShowArgs {
    /// Exact Artifact UUIDv7.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) id: String,
    /// Cover a direct link as KIND:ID, for example task:UUID. Repeat for every linked scope.
    #[arg(long, value_name = "KIND:ID", allow_negative_numbers = true)]
    pub(crate) scope: Vec<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

pub(super) fn add_commands(cli: clap::Command) -> clap::Command {
    cli.subcommand(
        clap::Command::new("artifact")
            .about("Inspect and manage committed Artifacts.")
            .subcommand_required(true)
            .subcommand(CommonArgs::augment_args(ArtifactListArgs::augment_args(
                clap::Command::new("list").about("List committed Artifact metadata in one scope."),
            )))
            .subcommand(CommonArgs::augment_args(ArtifactShowArgs::augment_args(
                clap::Command::new("show")
                    .about("Read one committed Artifact with explicit scope coverage."),
            )))
            .subcommand(add_leaf_options(ArtifactCreateArgs::augment_args(
                clap::Command::new("create")
                    .about("Create a standalone or directly Area-linked Artifact."),
            )))
            .subcommand(add_leaf_options(ArtifactUpdateArgs::augment_args(
                clap::Command::new("update").about("Replace the Markdown body of one Artifact."),
            ))),
    )
}

pub(super) fn decode(
    artifact: &ArgMatches,
    leaf: &ArgMatches,
) -> Result<DoltArtifactCommand, &'static str> {
    Ok(match artifact.subcommand_name() {
        Some("list") => DoltArtifactCommand::List(decode_args(leaf)?),
        Some("show") => DoltArtifactCommand::Show(decode_args(leaf)?),
        Some("create") => DoltArtifactCommand::Create(decode_args(leaf)?),
        Some("update") => DoltArtifactCommand::Update(decode_args(leaf)?),
        _ => return Err(safe_parse_message(ErrorKind::InvalidSubcommand)),
    })
}

pub(super) fn parse(
    cli: &clap::Command,
    args: &[OsString],
) -> Option<Result<Invocation, ParseFailure>> {
    if !args.iter().any(|arg| arg == "artifact") {
        return None;
    }
    let strict = cli.clone();

    // Recover the output format after malformed options.
    // Only the strict parser can supply arguments to dispatch.
    let recover_value = |arg: clap::Arg| {
        arg.value_parser(OsStringValueParser::new())
            .action(ArgAction::Append)
            .allow_negative_numbers(true)
            .num_args(0..=1)
    };
    let recover_common = |command: clap::Command| {
        command.mut_args(|arg| match arg.get_id().as_str() {
            "project" | "workspace" => recover_value(arg),
            _ => arg,
        })
    };
    let probe = recover_common(strict.clone()).mut_subcommand("artifact", |artifact| {
        artifact.mut_subcommands(|leaf| {
            if matches!(leaf.get_name(), "create" | "update") {
                return recovery::write_error_options(leaf).mut_args(|arg| {
                    if arg.get_id() == "id" {
                        arg.num_args(0..=1)
                    } else {
                        arg
                    }
                });
            }
            if !matches!(leaf.get_name(), "list" | "show") {
                return leaf;
            }
            let list = leaf.get_name() == "list";
            let leaf = recover_common(leaf)
                .disable_help_flag(true)
                .arg(
                    clap::Arg::new("help")
                        .long("help")
                        .short('h')
                        .action(ArgAction::SetTrue),
                )
                .mut_args(|arg| match arg.get_id().as_str() {
                    "database" | "workspace_id" | "port" | "scope" | "limit" | "cursor"
                    | "work_root" => recover_value(arg),
                    "id" => arg
                        .value_parser(OsStringValueParser::new())
                        .required(false)
                        .num_args(0..),
                    _ => arg,
                });
            let leaf = ["kind", "file", "actor"]
                .into_iter()
                .fold(leaf, |leaf, name| {
                    leaf.arg(recover_value(clap::Arg::new(name).long(name)))
                });
            if list {
                leaf.arg(
                    clap::Arg::new("extra")
                        .value_parser(OsStringValueParser::new())
                        .num_args(0..),
                )
            } else {
                leaf
            }
        })
    });
    // Keep Artifact-specific value boundaries when the caller marker
    // itself is invalid. The strict grammar still decides dispatch.
    let matched = probe.clone().try_get_matches_from(args).or_else(|error| {
        recovery::caller_error_options(&probe, args, error.kind())
            .ok_or(error)?
            .try_get_matches_from(args)
    });
    let (matched, recovery_error) = match matched {
        Ok(matches) => (matches, None),
        Err(error) if error.kind() == ErrorKind::UnknownArgument => {
            let partial = probe
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            // Keep probe-only positionals from absorbing a detached value.
            let retry = probe.mut_subcommand("artifact", |artifact| {
                artifact
                    .mut_subcommand("list", |list| list.mut_arg("extra", |arg| arg.last(true)))
                    .mut_subcommand("show", |show| show.mut_arg("id", |arg| arg.num_args(0..=1)))
            });
            let matches = recovery::retry_write_failure(
                &strict,
                args,
                error.kind(),
                "artifact",
                &["create", "update"],
            )
            .or_else(|| recovery::recover_unknown_long(&retry, args, &partial, &error, "artifact"))
            .unwrap_or(partial);
            (matches, Some(error.kind()))
        }
        Err(_) => return None,
    };
    let (command_name, leaf) = matched_leaf(&strict, &matched)?;
    if !matches!(
        command_name.as_str(),
        "artifact list" | "artifact show" | "artifact create" | "artifact update"
    ) {
        return None;
    }
    let format = requested_format(Some(&matched), Some(leaf));
    let invalid = |message: &str| ParseFailure::Invalid {
        format,
        command: Some(command_name.clone()),
        message: message.to_owned(),
    };

    if let Some(error) = recovery_error {
        return Some(Err(invalid(safe_parse_message(error))));
    }

    let matches = match strict.try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::DisplayHelp => {
            return Some(Err(ParseFailure::Display(error)));
        }
        Err(error) => return Some(Err(invalid(safe_parse_message(error.kind())))),
    };
    let (_, leaf) = matched_leaf(cli, &matches).expect("matched Dolt Artifact command");
    Some(parse_invocation(&matches, leaf, command_name, format))
}
