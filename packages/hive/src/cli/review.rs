//! Review inputs and per-command requirements for reviewable writers.

use std::path::PathBuf;

use clap::{ArgMatches, Args, ValueEnum};

// Only these writers accept a preview or inline decision. Match the
// canonical names supplied by Clap, including during error recovery.
fn supports_inline(domain: &str, action: &str) -> bool {
    matches!(
        (domain, action),
        ("area", "create")
            | ("project", "create" | "add-issue")
            | ("artifact", "create" | "update")
            | (
                "issue",
                "create" | "update" | "note" | "select" | "claim" | "release" | "submit" | "accept"
            )
    )
}

pub(super) fn inline_command(matches: &ArgMatches) -> Option<(&str, &str)> {
    let (domain, subcommand) = matches.subcommand()?;
    let action = subcommand.subcommand_name()?;
    supports_inline(domain, action).then_some((domain, action))
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Decision {
    Allow,
    Deny,
    Withdrawn,
}

#[derive(Args, Default)]
pub(crate) struct WriteReview {
    // Bound by the strict root parser or the draft caller, never by a file.
    #[arg(skip)]
    pub(crate) caller: super::Caller,
    /// Existing workflow evidence file.
    #[arg(long, required_unless_present_any = ["preview", "decision"], conflicts_with_all = ["preview", "inline_decision"])]
    pub(crate) evidence_file: Option<PathBuf>,
    /// Inspect this exact request without granting, writing or recovering.
    #[arg(long, conflicts_with = "inline_decision")]
    pub(crate) preview: bool,
    // Directory status already holds one verified snapshot for the whole set.
    #[cfg(target_os = "linux")]
    #[arg(skip)]
    pub(crate) draft_preview: bool,
    #[command(flatten)]
    pub(crate) inline: InlineDecision,
}

impl WriteReview {
    pub(crate) fn routine_agent(&self) -> bool {
        self.routine_agent_for(self.caller)
    }

    pub(super) fn routine_agent_for(&self, caller: super::Caller) -> bool {
        #[cfg(target_os = "linux")]
        if self.draft_preview {
            return false;
        }
        caller == super::Caller::Agent
            && !self.preview
            && self.evidence_file.is_none()
            && self.permits_agent()
    }

    pub(super) fn permits_agent(&self) -> bool {
        self.inline.decision.is_none()
    }
}

#[derive(Args, Default)]
#[group(id = "inline_decision", multiple = true)]
pub(crate) struct InlineDecision {
    /// Operator or trusted host only. Allow executes the reviewed request.
    #[arg(long, value_enum, requires = "review_id")]
    pub(crate) decision: Option<Decision>,
    /// Copy review_id from the inspected preview, including on retry.
    #[arg(long, requires = "decision")]
    pub(crate) review_id: Option<String>,
    /// Nonsecret authorization reference for this decision.
    #[arg(long, requires = "decision")]
    pub(crate) authorization: Option<String>,
    #[arg(long, requires = "decision")]
    pub(crate) evidence_id: Option<String>,
    #[arg(long, requires = "decision")]
    pub(crate) evidence_revision: Option<String>,
    #[arg(long, requires = "decision")]
    pub(crate) source_ref: Option<String>,
    #[arg(long, requires = "decision")]
    pub(crate) issuer_ref: Option<String>,
    /// Inclusive RFC 3339 start of validity.
    #[arg(long, requires = "decision")]
    pub(crate) valid_from: Option<String>,
    /// Exclusive RFC 3339 end of validity.
    #[arg(long, requires = "decision")]
    pub(crate) expires_at: Option<String>,
}

// A shared argument struct does not give every command inline support.
pub(super) fn configure(domain: clap::Command) -> clap::Command {
    let name = domain.get_name().to_owned();
    domain.mut_subcommands(|command| {
        if name == "project" && matches!(command.get_name(), "create" | "add-issue") {
            command.mut_arg("evidence_file", |arg| {
                arg.required_unless_present(clap::builder::Resettable::Reset)
            })
        } else if name == "area" && command.get_name() == "create" {
            command.mut_arg("evidence_file", |arg| arg.required_unless_present("direct"))
        } else if supports_inline(&name, command.get_name()) {
            command
        } else {
            file_only(command)
        }
    })
}

// Keep the operator grammar intact. Agent calls may omit a decision only
// for ordinary writes, never for recovery or Project slug assignment.
pub(super) fn agent_options(domain: &str, command: clap::Command) -> clap::Command {
    let routine = matches!(
        (domain, command.get_name()),
        ("area", "create")
            | ("artifact", "create" | "update")
            | (
                "issue",
                "create"
                    | "update"
                    | "note"
                    | "select"
                    | "claim"
                    | "release"
                    | "submit"
                    | "accept"
                    | "cancel"
                    | "reopen"
                    | "request-changes"
                    | "submit-epic"
                    | "add-dependency"
                    | "remove-dependency"
                    | "set-parent"
            )
    );
    let command = match (domain, command.get_name()) {
        ("issue", "accept" | "request-changes") => command.after_help(
            "For direct review, supply --reviewer-ref matching --actor and the actual --reviewed-at time. The reviewer must differ from both submitter and execution holder.",
        ),
        ("issue", "release" | "submit") => command.after_help(
            "For direct execution, supply --stop-source-ref and --stopped-at for this exact Claim. If the stop is uncertain, leave the Claim in place.",
        ),
        ("issue", "add-dependency" | "remove-dependency" | "set-parent") => command.after_help(
            "Direct edits require all endpoints in one Area. Cross-Area edits require --evidence-file covering every endpoint.",
        ),
        _ => command,
    };
    let review = command
        .get_groups()
        .find(|group| Some(group.get_id()) == InlineDecision::group_id().as_ref())
        .map(|group| group.get_args().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    command.mut_args(|arg| match arg.get_id().as_str() {
        "evidence_file" if routine => arg
            .required(false)
            .required_unless_present(clap::builder::Resettable::Reset),
        "reviewer_ref" | "reviewed_at" if routine => arg.hide(false),
        _ if review.contains(arg.get_id()) => arg.hide(true),
        _ => arg,
    })
}

fn file_only(command: clap::Command) -> clap::Command {
    let Some(group) = command
        .get_groups()
        .find(|group| Some(group.get_id()) == InlineDecision::group_id().as_ref())
    else {
        return command;
    };
    let review = group.get_args().cloned().collect::<Vec<_>>();
    command.mut_args(|arg| {
        if arg.get_id() == "evidence_file" {
            arg.required(true)
                .required_unless_present(clap::builder::Resettable::Reset)
        } else if review.contains(arg.get_id())
            || matches!(
                arg.get_id().as_str(),
                "preview" | "stop_source_ref" | "stopped_at" | "reviewer_ref" | "reviewed_at"
            )
        {
            arg.hide(true)
        } else {
            arg
        }
    })
}

#[cfg(test)]
mod tests {
    use crate::cli::{
        Format, ParseFailure, command_tree, matched_leaf, parse_args,
        recovery::retry_write_failure, requested_format,
    };

    #[test]
    fn only_trial_writers_offer_inline_review() {
        let expected = [
            ("area", "create"),
            ("project", "create"),
            ("project", "add-issue"),
            ("artifact", "create"),
            ("artifact", "update"),
            ("issue", "create"),
            ("issue", "update"),
            ("issue", "note"),
            ("issue", "select"),
            ("issue", "claim"),
            ("issue", "release"),
            ("issue", "submit"),
            ("issue", "accept"),
        ];
        let mut found = 0;
        for domain in command_tree().get_subcommands() {
            for action in domain.get_subcommands() {
                let pair = (domain.get_name(), action.get_name());
                let supported = expected.contains(&pair);
                assert_eq!(
                    super::supports_inline(pair.0, pair.1),
                    supported,
                    "{pair:?}"
                );
                if !action
                    .get_arguments()
                    .any(|arg| arg.get_id() == "evidence_file")
                {
                    continue;
                }
                found += usize::from(supported);
                let args = ["hive", pair.0, pair.1, "--help"];
                let Err(ParseFailure::Display(help)) = parse_args(args.map(Into::into).into())
                else {
                    panic!("expected help for {pair:?}");
                };
                let text = help.to_string();
                for option in ["--preview", "--decision", "--review-id"] {
                    assert_eq!(text.contains(option), supported, "{pair:?} {option}");
                }
                assert!(text.contains("--evidence-file"), "{pair:?}");
            }
        }
        assert_eq!(found, expected.len());
    }

    #[test]
    fn late_json_recovery_uses_the_canonical_action_even_if_help_changes() {
        for (action, supported) in [("claim", true), ("recover", false)] {
            let cli = command_tree().mut_subcommand("issue", |issue| {
                issue.mut_subcommand(action, |leaf| {
                    leaf.alias("alternate")
                        .mut_arg("preview", |arg| arg.hide(supported))
                })
            });
            let args = [
                "hive",
                "issue",
                "alternate",
                "--decision",
                "invalid",
                "--unknown=literal",
                "--json",
            ]
            .map(Into::into);
            let matches = retry_write_failure(
                &cli,
                &args,
                clap::error::ErrorKind::InvalidValue,
                "issue",
                &[action],
            );
            assert_eq!(matches.is_some(), supported, "{action}");
            if let Some(matches) = matches {
                let (_, leaf) = matched_leaf(&cli, &matches).unwrap();
                assert_eq!(requested_format(Some(&matches), Some(leaf)), Format::Json);
            }
        }
    }

    #[test]
    fn file_only_transitions_require_legacy_evidence_during_parse() {
        for (action, fields) in [
            ("cancel", "--reason reason"),
            ("reopen", "--reason reason"),
            (
                "recover",
                "--reason reason --holder h --claim c --stop-evidence s",
            ),
            ("submit-epic", "--file f --evidence e"),
            (
                "request-changes",
                "--file f --submission s --approval approval",
            ),
        ] {
            let parse = |mode| {
                format!("hive issue {action} i --actor a --request-id r --if-match i=v {fields} {mode} --json")
                    .split_whitespace()
                    .map(Into::into)
                    .collect()
            };
            assert!(
                parse_args(parse("--evidence-file file")).is_ok(),
                "{action}"
            );
            for mode in [
                "--preview",
                "--decision allow --review-id id",
                "--evidence-file file --review-id id",
            ] {
                assert!(
                    matches!(
                        parse_args(parse(mode)),
                        Err(ParseFailure::Invalid {
                            format: Format::Json,
                            ..
                        })
                    ),
                    "{action} {mode}"
                );
            }
        }
    }
}
