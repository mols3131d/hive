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
            [
                "task",
                "draft",
                "bot",
                "resource",
                "label",
                "operation",
                #[cfg(target_os = "linux")]
                "sync",
            ]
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
        ErrorKind::UnknownArgument
            | ErrorKind::ArgumentConflict
            | ErrorKind::InvalidSubcommand
            | ErrorKind::InvalidValue
    ) {
        return None;
    }
    let obsolete = args.iter().any(|arg| {
        let key = arg.as_encoded_bytes().split(|c| *c == b'=').next();
        matches!(key, Some(b"--agent-role" | b"--role" | b"--issue"))
            || matches!(arg.to_str(), Some("issue" | "add-issue"))
    });
    if !obsolete && args.iter().filter(|arg| *arg == "--agent").count() < 2 {
        return None;
    }
    fn probe(command: clap::Command) -> clap::Command {
        extended_help_probe(command)
            .disable_help_subcommand(true)
            .disable_version_flag(true)
            // Only this error probe recognizes the retired selector.
            .mut_args(|arg| {
                if arg.get_long() == Some("task") {
                    arg.alias("issue").action(ArgAction::Append)
                } else {
                    arg
                }
            })
            .mut_subcommands(probe)
    }
    let retired = |name| Arg::new(name).long(name).action(ArgAction::Append);
    Some(
        probe(cli.clone())
            .mut_subcommand("task", |task| task.alias("issue"))
            .mut_subcommand("project", |project| {
                project.mut_subcommand("add-task", |add| add.alias("add-issue"))
            })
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
            workspace
                .mut_subcommand("readiness", write_error_options)
                .mut_subcommands(|leaf| {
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
            "task",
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
        ("project", "add-task" | "set-slug")
            | (
                "task",
                "add-dependency" | "remove-dependency" | "select" | "claim"
            )
            | ("bot", "retire")
    );
    if !(named_write
        || positional_write
        || (domain == "task" && super::issue::LIST_ACTIONS.contains(&action))
        || matches!(
            (domain, action),
            (
                "workspace",
                "init"
                    | "doctor"
                    | "readiness"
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
    let allow_incomplete = named_write
        || positional_write
        || backup
        || matches!(
            (domain, action),
            ("task" | "resource", "show") | ("workspace", "readiness")
        );
    let accept_value = workspace_init
        || (domain == "task" && super::issue::LIST_ACTIONS.contains(&action))
        || named_write
        || backup
        || matches!(
            (domain, action),
            ("label", "list") | ("artifact", "create") | ("conversation", "import")
        );
    // When the command has positional IDs, first let those slots consume
    // ordinary tokens. Try a separated unknown-option value if that fails.
    let modes: &[bool] = if positional_write
        || matches!(
            (domain, action),
            ("task", "show") | ("workspace", "readiness")
        ) {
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
    // The output probe may know a retired spelling. Match its canonical
    // domain here and leave token boundaries to the full Clap retry below.
    if !args.iter().skip(1).any(|arg| {
        cli.find_subcommand(arg)
            .is_some_and(|command| command.get_name() == domain)
    }) {
        return None;
    }

    let writes: &[&str] = match domain {
        "task" => &[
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
        "draft" => &["new", "edit", "status", "apply"],
        #[cfg(target_os = "linux")]
        "sync" => &["view"],
        "bot" => &["register", "retire"],
        "project" => &["create", "add-task", "set-slug"],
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
                "project" | "planning" => arg.value_parser(StringValueParser::new()),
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
    // The schema selectors form a required, exclusive group on task create.
    // A conflicting pair must not stop this output-only parse at the group.
    let command = if command
        .get_groups()
        .any(|group| group.get_id() == "task_schema")
    {
        command.mut_group("task_schema", |group| group.required(false).multiple(true))
    } else {
        command
    };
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
            let (matched_domain, action) = match partial.subcommand()? {
                (domain @ ("draft" | "sync"), subcommand) => {
                    (domain, subcommand.subcommand_name()?)
                }
                _ => review::inline_command(&partial)?,
            };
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

#[cfg(test)]
mod tests {
    use crate::cli::{Format, ParseFailure, parse_args};

    fn invalid(input: &str, expected: Format) {
        let args = input.split_whitespace().map(Into::into).collect();
        let Err(ParseFailure::Invalid { format, .. }) = parse_args(args) else {
            panic!("expected invalid invocation: {input}");
        };
        assert_eq!(format, expected, "{input}");
    }

    #[test]
    fn malformed_requests_recover_only_independent_output_flags() {
        for input in [
            "hive draft new artifact --title A --scope task:x --name a.md --name b.md",
            "hive draft edit artifact X --scope task:x --scope task:y",
            "hive draft status --actor A --actor B",
            "hive draft apply --actor A --item X --unknown=literal",
            "hive draft new invalid --title A",
            "hive workspace readiness --task A --task B",
            #[cfg(target_os = "linux")]
            "hive sync view --task A --task B",
            "hive workspace readiness --unknown=literal",
            "hive task list --task X",
            "hive task ready --unknown value",
            "hive task blocked --unknown value",
            "hive task show --unknown=literal",
        ] {
            for suffix in ["--json", "--format json"] {
                invalid(&format!("{input} {suffix}"), Format::Json);
            }
            for suffix in ["--actor=--json", "-- --json", "--json=false"] {
                invalid(&format!("{input} {suffix}"), Format::Text);
            }
        }
    }

    #[test]
    fn separated_unknown_values_preserve_late_output_and_original_rejection() {
        for (input, expected) in [
            ("hive task show X --task T", "task show"),
            ("hive task show --task X", "task show"),
            (
                "hive workspace readiness --unknown value",
                "workspace readiness",
            ),
        ] {
            for suffix in ["--json", "--format json"] {
                let args = format!("{input} {suffix}")
                    .split_whitespace()
                    .map(Into::into)
                    .collect();
                let Err(ParseFailure::Invalid {
                    format,
                    command,
                    message,
                }) = parse_args(args)
                else {
                    panic!("expected invalid invocation: {input}");
                };
                assert_eq!(format, Format::Json, "{input}");
                assert_eq!(command.as_deref(), Some(expected));
                assert_eq!(message, "An argument or command is not recognized.");
            }
            invalid(&format!("{input} -- --json"), Format::Text);
        }
        for input in [
            "hive task show X --task=--json",
            "hive workspace readiness --unknown=--json",
            "hive task show X --task T --workspace=--json",
            "hive workspace readiness --unknown value --actor=--json",
        ] {
            invalid(input, Format::Text);
        }
    }

    #[test]
    fn malformed_schema_selection_keeps_late_output_options() {
        for command in [
            "task create --title T --type task --actor A --request-id R --preview",
            "draft new task --title T",
        ] {
            for options in [
                "--builtin hivetask-rpi --builtin hivetask-rpi-lite",
                "--schema-file first.yml --schema-file second.yml",
                "--builtin hivetask-rpi --schema-file custom.yml",
                "--builtin unknown --skill issue --skill task",
                "--schema-file custom.yml --skill one --skill",
            ] {
                let input = format!("hive {command} {options}");
                invalid(&format!("{input} --json"), Format::Json);
                invalid(&format!("{input} --format json"), Format::Json);
                invalid(&format!("{input} -- --json"), Format::Text);
            }
        }
    }

    #[test]
    fn retired_task_route_keeps_the_original_error_after_a_second_parse_failure() {
        for (input, command) in [
            ("hive issue list --limit 2 --limit 2", "task list"),
            (
                "hive issue create --type bad --title X --actor A --request-id C --preview",
                "task create",
            ),
        ] {
            for suffix in ["--json", "--format json"] {
                let args = format!("{input} {suffix}")
                    .split_whitespace()
                    .map(Into::into)
                    .collect();
                let Err(ParseFailure::Invalid {
                    format,
                    command: name,
                    message,
                }) = parse_args(args)
                else {
                    panic!("retired command accepted: {input}");
                };
                assert_eq!(format, Format::Json);
                assert_eq!(name.as_deref(), Some(command));
                assert_eq!(message, "An argument or command is not recognized.");
            }
            invalid(&format!("{input} -- --json"), Format::Text);
        }
        invalid(
            "hive issue list --limit 2 --limit 2 --cursor=--json",
            Format::Text,
        );
        invalid("hive issue create --type bad --title=--json", Format::Text);
    }

    #[test]
    fn invalid_planning_before_retired_selector_keeps_output_boundaries() {
        let input = "hive operation show R --planning project-add-issue --target-project P --area A --issue T";
        for suffix in ["--actor planner --json", "--actor planner --format json"] {
            invalid(&format!("{input} {suffix}"), Format::Json);
        }
        for suffix in ["--actor=--json", "--actor planner -- --json"] {
            invalid(&format!("{input} {suffix}"), Format::Text);
        }
    }

    #[test]
    fn retired_routes_and_selectors_are_diagnostic_only() {
        invalid("hive --json issue list", Format::Json);
        invalid("hive issue list --json", Format::Json);
        invalid("hive project add-issue P T --json", Format::Json);
        invalid("hive --json project add-issue P T", Format::Json);
        invalid(
            "hive operation show --planning project-add-issue --json",
            Format::Json,
        );
        for command in [
            "resource list",
            "label list",
            "workspace readiness",
            "context resolve",
            "operation show",
        ] {
            invalid(&format!("hive {command} --issue T --json"), Format::Json);
            invalid(
                &format!("hive {command} --task A --issue B --json"),
                Format::Json,
            );
            invalid(&format!("hive {command} --issue=--json"), Format::Text);
        }
    }
}
