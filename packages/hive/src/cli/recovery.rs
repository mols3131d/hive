//! Partial matches for reporting parse failures. Never used for dispatch.
use super::{Format, defer_project_check, matched_leaf, review};
use clap::{
    Arg, ArgAction, ArgMatches,
    builder::{OsStringValueParser, StringValueParser, TypedValueParser},
    error::{ContextKind, ContextValue, ErrorKind},
    parser::ValueSource,
};
use std::ffi::OsString;

pub(super) fn partial_matches(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    config_error_matches: Option<ArgMatches>,
) -> Option<ArgMatches> {
    // Only use output options recognized by Clap, including on retry.
    // Values and positionals that resemble switches stay literal.
    let caller_probe = caller_error_options(cli, args, error.kind());
    // Use the error from the grammar being probed. Only the original
    // error is reported to the caller, even when this parse succeeds.
    let next_error;
    let (cli, error) = if let Some(probe) = &caller_probe {
        match probe.clone().try_get_matches_from(args) {
            Ok(matches) => return Some(matches),
            Err(next) => next_error = next,
        }
        // The initial config retry used the dispatch grammar, which stopped
        // at the caller option before it could inspect config show.
        let mut partial = None;
        if let Some(result) = super::config::retry_show(probe, args, &mut partial) {
            return result.ok().or(partial);
        }
        (probe, &next_error)
    } else {
        (cli, error)
    };
    let area_matches = match error.kind() {
        ErrorKind::UnknownArgument | ErrorKind::ValueValidation => retry_area_read(cli, args),
        _ => None,
    };
    config_error_matches
        .or(area_matches)
        .or_else(|| retry_write_failure(cli, args, error.kind(), "area", &["create"]))
        .or_else(|| retry_scoped_read_failure(cli, args, error, "bot"))
        .or_else(|| retry_scoped_read_failure(cli, args, error, "directive"))
        .or_else(|| retry_scoped_read_failure(cli, args, error, "context"))
        .or_else(|| retry_conversation_failure(cli, args, error.kind(), "show"))
        .or_else(|| retry_conversation_failure(cli, args, error.kind(), "export"))
        .or_else(|| {
            ["issue", "bot", "resource", "label", "operation"]
                .into_iter()
                .find_map(|domain| retry_domain_failure(cli, args, error, domain))
        })
        .or_else(|| {
            // A root error can stop the dedicated parsers before they
            // recognize their own domain.
            let probe = caller_probe.as_ref()?;
            ["project", "artifact", "conversation"]
                .into_iter()
                .find_map(|domain| retry_domain_failure(probe, args, error, domain))
        })
        .or_else(|| retry_workspace_conflict(cli, args, error.kind()))
        .or_else(|| {
            let partial = cli
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            recover_unknown_long(cli, args, &partial, error, "workspace")
                .or_else(|| recover_unknown_long(cli, args, &partial, error, "area"))
                .or_else(|| recover_unknown_long(cli, args, &partial, error, "backup"))
                .or_else(|| recover_context_resolve(cli, args, &partial, error))
                .or(Some(partial))
        })
}

// Retired options and repeated markers never enter the dispatch grammar.
// Preserve their original boundaries for every output probe, including when
// another option also fails validation or requests help.
pub(super) fn caller_error_options(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
) -> Option<clap::Command> {
    if !matches!(
        kind,
        ErrorKind::UnknownArgument | ErrorKind::ArgumentConflict
    ) {
        return None;
    }
    let obsolete = args.iter().any(|arg| {
        let key = arg.as_encoded_bytes().split(|c| *c == b'=').next();
        matches!(key, Some(b"--agent-role" | b"--role"))
    });
    if !obsolete && args.iter().filter(|arg| *arg == "--agent").count() < 2 {
        return None;
    }
    fn probe(command: clap::Command) -> clap::Command {
        extended_help_probe(command)
            .disable_help_subcommand(true)
            .disable_version_flag(true)
            .mut_subcommands(probe)
    }
    let retired = |name| Arg::new(name).long(name).action(ArgAction::Append);
    Some(
        probe(cli.clone())
            .mut_arg("agent", |arg| arg.action(ArgAction::Count))
            .arg(retired("agent-role"))
            .mut_subcommand("context", |context| {
                context.mut_subcommand("resolve", |resolve| resolve.arg(retired("role")))
            })
            .mut_subcommand("workspace", |workspace| {
                workspace.mut_subcommand("readiness", |check| check.arg(retired("role")))
            }),
    )
}

fn retry_workspace_conflict(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
) -> Option<ArgMatches> {
    if kind != ErrorKind::ArgumentConflict {
        return None;
    }
    cli.find_subcommand("workspace")?;
    // Accept repeated selection options only to recover output flags.
    // Workspace commands take no positional values. A standalone -- ends options, while
    // attached values stay intact for Clap. Keep the original parse error.
    let end = args
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, arg)| *arg == "--")
        .map_or(args.len(), |(index, _)| index);
    cli.clone()
        .mut_subcommand("workspace", |workspace| {
            workspace.mut_subcommands(|leaf| {
                leaf.mut_args(|arg| match arg.get_id().as_str() {
                    "target" | "workspace_id" | "database" | "port" | "dolt_bin" => {
                        arg.action(ArgAction::Append)
                    }
                    _ => arg,
                })
            })
        })
        .try_get_matches_from(&args[..end])
        .ok()
}

fn unknown_long_name<'a>(leaf: &clap::Command, invalid: &'a str) -> Option<&'a str> {
    let long = invalid.strip_prefix("--")?.split('=').next()?;
    (long.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && long
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && !leaf.get_arguments().any(|arg| {
            arg.get_long() == Some(long)
                || arg
                    .get_all_aliases()
                    .is_some_and(|aliases| aliases.contains(&long))
        }))
    .then_some(long)
}

fn unknown_short_name(leaf: &clap::Command, invalid: &str) -> Option<char> {
    let mut chars = invalid.strip_prefix('-')?.chars();
    let flag = chars.next()?;
    (chars.next().is_none()
        && !matches!(flag, '-' | '=')
        && !flag.is_whitespace()
        && !flag.is_control()
        && !leaf.get_arguments().any(|arg| {
            arg.get_short() == Some(flag)
                || arg
                    .get_all_short_aliases()
                    .is_some_and(|aliases| aliases.contains(&flag))
        }))
    .then_some(flag)
}

fn recover_context_resolve(
    cli: &clap::Command,
    args: &[OsString],
    partial: &ArgMatches,
    error: &clap::Error,
) -> Option<ArgMatches> {
    let ("context", context) = partial.subcommand()? else {
        return None;
    };
    let ("resolve", _) = context.subcommand()? else {
        return None;
    };
    replay_unknown_options(cli, args, error, ("context", "resolve"), true, false)
}

fn replay_unknown_options(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    (domain, action): (&str, &str),
    require_equals: bool,
    allow_missing: bool,
) -> Option<ArgMatches> {
    let mut retry = cli.clone();
    let mut error = error;
    let mut next_error;
    let mut recovered_ids = Vec::new();
    // Each replay adds one distinct option. Cap reparsing even for very long
    // argument lists and retain the original error and partial matches on failure.
    const MAX_RECOVERED_OPTIONS: usize = 32;
    for _ in 0..MAX_RECOVERED_OPTIONS {
        if error.kind() != ErrorKind::UnknownArgument {
            return None;
        }
        let Some(ContextValue::String(invalid)) = error.get(ContextKind::InvalidArg) else {
            return None;
        };
        let leaf = retry.find_subcommand(domain)?.find_subcommand(action)?;
        let option = if let Some(long) = unknown_long_name(leaf, invalid) {
            Arg::new(format!("recovered_unknown_--{long}")).long(long.to_owned())
        } else {
            let flag = unknown_short_name(leaf, invalid)?;
            Arg::new(format!("recovered_unknown_-{flag}")).short(flag)
        };
        recovered_ids.push(option.get_id().clone());
        // Clap keeps equals values opaque, walks short clusters, and
        // leaves separated values and the option terminator in place.
        let option = option
            .action(ArgAction::Append)
            .num_args(0..=1)
            .require_equals(require_equals)
            .value_parser(OsStringValueParser::new())
            .hide(true);
        retry = retry.mut_subcommand(domain, |command| {
            command.mut_subcommand(action, |leaf| leaf.arg(option))
        });
        let matches = match retry.clone().try_get_matches_from(args) {
            Ok(matches) => matches,
            Err(error) if allow_missing && error.kind() == ErrorKind::MissingRequiredArgument => {
                retry.ignore_errors(true).try_get_matches_from(args).ok()?
            }
            Err(failure) => {
                next_error = failure;
                error = &next_error;
                continue;
            }
        };
        let leaf = matches
            .subcommand_matches(domain)?
            .subcommand_matches(action)?;
        return recovered_ids
            .iter()
            .all(|id| leaf.value_source(id.as_str()) == Some(ValueSource::CommandLine))
            .then_some(matches);
    }
    None
}

pub(super) fn recover_unknown_long(
    cli: &clap::Command,
    args: &[OsString],
    partial: &ArgMatches,
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let (matched_domain, matched) = partial.subcommand()?;
    if matched_domain != domain {
        return None;
    }
    let (action, _) = matched.subcommand()?;
    if matches!(
        (domain, action),
        (
            "issue",
            "set-parent"
                | "release"
                | "recover"
                | "submit"
                | "cancel"
                | "reopen"
                | "submit-epic"
                | "request-changes"
                | "accept"
        )
    ) {
        return [true, false].into_iter().find_map(|equals| {
            replay_unknown_options(cli, args, error, (domain, action), equals, true)
        });
    }
    let named_write = matches!(
        (domain, action),
        ("area" | "project", "create") | ("bot", "register")
    );
    let positional_write = matches!(
        (domain, action),
        ("project", "add-issue" | "set-slug")
            | (
                "issue",
                "add-dependency" | "remove-dependency" | "select" | "claim"
            )
            | ("bot", "retire")
    );
    if !(named_write
        || positional_write
        || (domain == "issue" && super::issue::LIST_ACTIONS.contains(&action))
        || matches!(
            (domain, action),
            (
                "workspace",
                "init"
                    | "doctor"
                    | "status"
                    | "start"
                    | "stop"
                    | "recover"
                    | "migrate-project-slugs"
                    | "migrate-task-schemas"
                    | "migrate-task-artifacts"
            ) | ("artifact", "create")
                | ("backup", "create" | "restore")
                | ("conversation", "import")
                | (_, "list" | "show")
        ))
    {
        return None;
    }
    let Some(ContextValue::String(invalid)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    let leaf = cli.find_subcommand(domain)?.find_subcommand(action)?;
    const UNKNOWN_OPTION: &str = "recovered_unknown_long";
    let recovered = Arg::new(UNKNOWN_OPTION).long(unknown_long_name(leaf, invalid)?.to_owned());

    let workspace_init = (domain, action) == ("workspace", "init");
    let backup = domain == "backup";
    let allow_incomplete = named_write || positional_write || backup;
    let accept_value = workspace_init
        || named_write
        || backup
        || matches!(
            (domain, action),
            ("label", "list") | ("artifact", "create") | ("conversation", "import")
        );
    // When the command has positional IDs, first let those slots consume
    // ordinary tokens. Try a separated unknown-option value if that fails.
    let modes: &[bool] = if positional_write {
        &[false, true]
    } else {
        &[accept_value]
    };
    let build_retry = |accept_value: bool| {
        cli.clone().mut_subcommand(domain, |command| {
            command.mut_subcommand(action, |leaf| {
                let leaf = if workspace_init {
                    leaf.mut_arg("target", |arg| arg.required(false))
                } else {
                    leaf
                };
                leaf.arg(
                    recovered
                        .clone()
                        .num_args(0..=1)
                        .require_equals(!accept_value)
                        .value_parser(OsStringValueParser::new())
                        .hide(true),
                )
            })
        })
    };
    let end = if workspace_init {
        args.iter()
            .enumerate()
            .skip(1)
            .find(|(_, arg)| *arg == "--")
            .map_or(args.len(), |(index, _)| index)
    } else {
        args.len()
    };
    let recognized = |matches: &ArgMatches| {
        matches
            .subcommand_matches(domain)
            .and_then(|command| command.subcommand_matches(action))
            .is_some_and(|leaf| leaf.value_source(UNKNOWN_OPTION) == Some(ValueSource::CommandLine))
    };
    let mut missing = None;
    for &accept_value in modes {
        let retry = build_retry(accept_value);
        match retry.clone().try_get_matches_from(&args[..end]) {
            Ok(matches) if recognized(&matches) => return Some(matches),
            Err(error)
                if allow_incomplete
                    && missing.is_none()
                    && error.kind() == ErrorKind::MissingRequiredArgument =>
            {
                missing = retry
                    .ignore_errors(true)
                    .try_get_matches_from(&args[..end])
                    .ok()
                    .filter(recognized);
            }
            _ => {}
        }
    }
    missing
}

fn retry_domain_failure(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if !args.iter().skip(1).any(|arg| arg == domain) {
        return None;
    }

    let writes: &[&str] = match domain {
        "issue" => &[
            "note",
            "create",
            "update",
            "select",
            "claim",
            "cancel",
            "reopen",
            "set-parent",
            "release",
            "recover",
            "submit",
            "submit-epic",
            "request-changes",
            "accept",
            "add-dependency",
            "remove-dependency",
        ],
        "bot" => &["register", "retire"],
        "project" => &["create", "add-issue", "set-slug"],
        "artifact" => &["create", "update"],
        _ => &[],
    };
    if !writes.is_empty()
        && let Some(matches) = retry_write_failure(cli, args, error.kind(), domain, writes)
    {
        return Some(matches);
    }

    let recovery = extended_error_options(cli.clone()).mut_subcommand(domain, |command| {
        if domain == "resource" {
            // Options used on the wrong leaf still have known value boundaries.
            let list_options = command
                .find_subcommand("list")
                .expect("resource list is registered")
                .get_arguments()
                .filter(|arg| {
                    matches!(
                        arg.get_id().as_str(),
                        "all" | "area" | "issue" | "limit" | "cursor"
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            return extended_help_probe(command)
                .mut_subcommand("list", extended_error_options)
                .mut_subcommand("show", |show| {
                    extended_error_options(show.args(list_options))
                });
        }
        extended_help_probe(command).mut_subcommands(extended_error_options)
    });
    let matches = recovery
        .clone()
        .try_get_matches_from(args)
        .ok()
        .or_else(|| {
            let partial = recovery
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            recover_unknown_long(&recovery, args, &partial, error, domain).or(Some(partial))
        })?;
    matches.subcommand_matches(domain)?.subcommand()?;
    Some(matches)
}

fn extended_error_options(command: clap::Command) -> clap::Command {
    // Recover only output selection. Keep Clap's token boundaries, including
    // attached literal values and everything after the end-of-options marker.
    extended_help_probe(command)
        .args_override_self(true)
        .mut_args(|arg| {
            let arg = match arg.get_id().as_str() {
                "json" => {
                    // A bare switch has an empty occurrence. Keep attached
                    // values inert and retain all independent occurrences.
                    return arg
                        .action(ArgAction::Append)
                        .overrides_with(clap::builder::Resettable::Reset)
                        .value_parser(OsStringValueParser::new())
                        .num_args(0..=1)
                        .require_equals(true);
                }
                "project" => arg.value_parser(StringValueParser::new()),
                "format" => arg.value_parser(StringValueParser::new().map(|value| {
                    if value == "json" {
                        Format::Json
                    } else {
                        Format::Text
                    }
                })),
                _ => arg,
            };
            if arg.is_positional() || arg.get_id() == "extended_help_probe" {
                arg
            } else if arg.get_action().takes_values() {
                arg.allow_negative_numbers(true).num_args(0..=1)
            } else {
                // Recover from a malformed attached flag value without
                // consuming a subsequent token.
                arg.action(ArgAction::Set)
                    .value_parser(StringValueParser::new())
                    .num_args(0..=1)
                    .require_equals(true)
            }
        })
}

fn extended_help_probe(command: clap::Command) -> clap::Command {
    let command = command.disable_help_flag(true);
    if command
        .get_arguments()
        .any(|arg| arg.get_long() == Some("help"))
    {
        return command;
    }
    command.arg(
        Arg::new("extended_help_probe")
            .short('h')
            .long("help")
            .action(ArgAction::SetTrue),
    )
}

fn retry_scoped_read_failure(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if !matches!(
        error.kind(),
        ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::UnknownArgument
            | ErrorKind::ArgumentConflict
            | ErrorKind::TooManyValues
    ) {
        return None;
    }
    // Recover the output envelope from Clap's actual option boundaries. The
    // original parse error still applies and these values never reach dispatch.
    let recover_value = |arg: clap::Arg| {
        arg.action(ArgAction::Append)
            .allow_negative_numbers(true)
            .num_args(0..=1)
    };
    let recover_scope = |command| {
        defer_project_check(command).mut_args(|arg| match arg.get_id().as_str() {
            "project" => recover_value(arg),
            "workspace" => recover_value(arg.value_parser(StringValueParser::new())),
            "workspace_scope" if domain == "directive" => {
                recover_value(arg.value_parser(StringValueParser::new())).require_equals(true)
            }
            _ => arg,
        })
    };
    let retry = recover_scope(cli.clone().mut_subcommand(domain, |command| {
        command.mut_subcommands(|leaf| {
            recover_scope(leaf).mut_args(|arg| match arg.get_id().as_str() {
                "database" | "workspace_id" | "port" | "cursor" | "area" | "asset_commit"
                | "include_artifact" | "evidence_file" | "invocation_id" => recover_value(arg),
                "status" | "limit" | "actor" | "issue" | "bot" | "budget" | "policy_root" => {
                    recover_value(arg.value_parser(StringValueParser::new()))
                }
                "bot_id" | "id" => arg
                    .value_parser(StringValueParser::new())
                    .allow_negative_numbers(true),
                _ => arg,
            })
        })
    }));
    let matches = retry.clone().try_get_matches_from(args).ok().or_else(|| {
        if domain != "directive" || error.kind() != ErrorKind::UnknownArgument {
            return None;
        }
        let partial = retry
            .clone()
            .ignore_errors(true)
            .try_get_matches_from(args)
            .ok()?;
        // Recovery only needs output metadata, even if show has no ID.
        let retry = retry.mut_subcommand(domain, |command| {
            command.mut_subcommand("show", |show| show.mut_arg("id", |id| id.required(false)))
        });
        recover_unknown_long(&retry, args, &partial, error, domain)
    })?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (command
        .split_once(' ')
        .is_some_and(|(matched, _)| matched == domain))
    .then_some(matches)
}

pub(super) fn retry_conversation_failure(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
    action: &str,
) -> Option<ArgMatches> {
    if !matches!(
        kind,
        ErrorKind::UnknownArgument
            | ErrorKind::ArgumentConflict
            | ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::InvalidUtf8
            | ErrorKind::TooManyValues
    ) {
        return None;
    }
    const SCOPED_VALUES: &[&str] = &["workspace", "project", "project-root", "at"];
    let leaf_values: &[&str] = match action {
        "list" => &["bot", "limit", "cursor", "workspace-id", "database", "port"],
        "import" => &[
            "bot",
            "file",
            "title",
            "session-ref",
            "workspace-id",
            "database",
            "port",
        ],
        "export" => &[
            "bot",
            "id",
            "workspace-id",
            "database",
            "port",
            "destination",
        ],
        _ => &["bot", "id", "workspace-id", "database", "port"],
    };
    let recover_metadata = |command: clap::Command, leaf: bool| {
        command.mut_args(|arg| {
            let Some(long) = arg.get_long() else {
                return arg;
            };
            if !SCOPED_VALUES.contains(&long)
                && !(leaf && leaf_values.contains(&long))
                && long != "authority"
            {
                return arg;
            }
            let attached_only = long == "authority";
            arg.action(ArgAction::Append)
                .value_parser(OsStringValueParser::new())
                .num_args(0..=1)
                .require_equals(attached_only)
        })
    };
    let retry = recover_metadata(cli.clone(), false)
        .mut_subcommand("conversation", |conversation| {
            conversation.mut_subcommand(action, |leaf| recover_metadata(leaf, true))
        });
    // Join a split single-dash value only after a known value-taking option.
    // Clap still recognizes all long options, equals values and the -- boundary.
    // These matches supply output metadata only. The original error is retained.
    let mut args = args.iter().cloned().peekable();
    let mut normalized = Vec::new();
    normalized.extend(args.next());
    while let Some(mut arg) = args.next() {
        if arg == "--" {
            normalized.push(arg);
            normalized.extend(args);
            break;
        }
        if arg
            .to_str()
            .and_then(|arg| arg.strip_prefix("--"))
            .is_some_and(|name| SCOPED_VALUES.contains(&name) || leaf_values.contains(&name))
            && args.peek().is_some_and(
                |value| matches!(value.as_encoded_bytes(), [b'-', next, ..] if *next != b'-'),
            )
        {
            arg.push("=");
            arg.push(args.next().expect("peeked selector value"));
        }
        normalized.push(arg);
    }
    let matches = retry.try_get_matches_from(normalized).ok()?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (command == format!("conversation {action}")).then_some(matches)
}

// Only recover output flags. Keep the strict parser's error even when a
// malformed decision would normally require or conflict with other options.
pub(super) fn write_error_options(command: clap::Command) -> clap::Command {
    use clap::builder::Resettable::Reset;
    extended_error_options(command).mut_args(|arg| {
        if (arg.get_long().is_some() || arg.is_positional())
            && !matches!(
                arg.get_id().as_str(),
                "format" | "json" | "extended_help_probe"
            )
        {
            arg.required(false)
                .required_unless_present(Reset)
                .requires(Reset)
                .conflicts_with(Reset)
                .value_parser(OsStringValueParser::new())
        } else {
            arg
        }
    })
}

pub(super) fn retry_write_failure(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
    domain: &str,
    actions: &[&str],
) -> Option<ArgMatches> {
    if !matches!(
        kind,
        ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::ArgumentConflict
            | ErrorKind::UnknownArgument
            | ErrorKind::TooManyValues
            | ErrorKind::InvalidUtf8
    ) {
        return None;
    }
    let retry = write_error_options(cli.clone().disable_help_subcommand(true)).mut_subcommand(
        domain,
        |command| {
            extended_help_probe(command).mut_subcommands(|leaf| {
                if !actions.contains(&leaf.get_name()) {
                    return leaf;
                }
                write_error_options(leaf).arg(
                    Arg::new("write_error_extra_values")
                        .num_args(0..)
                        .action(ArgAction::Append)
                        .value_parser(OsStringValueParser::new())
                        .hide(true),
                )
            })
        },
    );
    let matches = match retry.clone().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::UnknownArgument => {
            // A malformed review can also include unknown switches. Use the
            // same bounded replay as transitions on this output-only parser.
            let partial = retry
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            let (matched_domain, action) = review::inline_command(&partial)?;
            if matched_domain != domain || !actions.contains(&action) {
                return None;
            }
            replay_unknown_options(&retry, args, &error, (domain, action), true, false)?
        }
        Err(_) => return None,
    };
    let (command, _) = matched_leaf(cli, &matches)?;
    let (actual_domain, action) = command.split_once(' ')?;
    (actual_domain == domain && actions.contains(&action)).then_some(matches)
}

fn retry_area_read(cli: &clap::Command, args: &[OsString]) -> Option<ArgMatches> {
    // Recover the output options for the original error. A forbidden Project
    // or negative cursor can stop the initial parse before it sees them.
    let retry = defer_project_check(cli.clone().mut_subcommand("area", |area| {
        area.mut_subcommand("list", |list| {
            defer_project_check(list).mut_arg("cursor", |arg| arg.allow_negative_numbers(true))
        })
        .mut_subcommand("tree", defer_project_check)
        .mut_subcommand("show", defer_project_check)
    }));
    let matches = retry.try_get_matches_from(args).ok()?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (matches!(command.as_str(), "area list" | "area tree" | "area show")).then_some(matches)
}
