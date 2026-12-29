use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Args, Subcommand, ValueEnum, builder::OsStringValueParser};

use super::{CommonOptions, DoltTargetArgs, defer_project_check, matched_leaf};

#[derive(Subcommand)]
#[allow(
    dead_code,
    reason = "Configuration operations follow the CLI bootstrap"
)]
pub(crate) enum ConfigCommand {
    /// Show configuration and its provenance.
    Show(ConfigShowArgs),
    /// Preview a Task definition without creating records or loading Skills.
    #[cfg(unix)]
    TaskSchema(TaskSchemaArgs),
    /// Save the first scope for a work root in XDG configuration.
    ///
    /// Use --workspace-slug ALIAS --area AREA --project PROJECT or --from-file PATH
    /// with a local scope-bindings.yml entry. Setup no longer accepts --workspace
    /// paths. Existing work-root files remain readable.
    ///
    /// Start the registered workspace first. Find existing IDs with area list
    /// and project list. For an empty workspace, review area create and project
    /// create separately with --preview. Setup never replaces a saved selection.
    /// Verify it with config show --scope work-root --verify-runtime.
    /// See docs/guides/getting-started.md#first-ready-task.
    Setup(ConfigSetupArgs),
    /// Export the current verified work-root selection to a new file.
    Export(ConfigExportArgs),
}

#[cfg(unix)]
#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["builtin", "file", "snapshot"])))]
pub(crate) struct TaskSchemaArgs {
    /// Select a built-in schema by name.
    #[arg(long)]
    pub(crate) builtin: Option<String>,
    /// Read one local YAML definition.
    #[arg(long, value_name = "PATH")]
    pub(crate) file: Option<PathBuf>,
    /// Inspect a saved data.schema JSON object with its original Skill list.
    #[arg(long, value_name = "PATH")]
    pub(crate) snapshot: Option<PathBuf>,
    /// Append a Skill to a new definition. Repeat for more Skills.
    #[arg(long = "skill", value_name = "NAME", conflicts_with = "snapshot")]
    pub(crate) skills: Vec<String>,
    /// Report loaded, missing, conflict or version-mismatch for this session only.
    #[arg(long = "host-skill", value_name = "STATE:NAME")]
    pub(crate) host_skills: Vec<String>,
    /// Include the Markdown sources for enabled built-in Skills referenced by this Task.
    #[arg(long)]
    pub(crate) include_skills: bool,
}

#[derive(Args)]
pub(crate) struct ConfigExportArgs {
    #[arg(long, value_name = "PATH")]
    pub(crate) destination: PathBuf,
}

#[derive(Args)]
#[allow(
    dead_code,
    reason = "Configuration operations follow the CLI bootstrap"
)]
pub(crate) struct ConfigScopeArgs {
    #[arg(long, value_enum, default_value = "resolved")]
    pub(crate) scope: ConfigScope,
}

#[derive(Args)]
pub(crate) struct ConfigShowArgs {
    #[command(flatten)]
    pub(crate) target: ConfigScopeArgs,
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[arg(long)]
    pub(crate) resource: Option<PathBuf>,
    /// Verify and show the current owned endpoint for work-root settings.
    #[arg(long)]
    pub(crate) verify_runtime: bool,
    #[command(flatten)]
    pub(crate) dolt_target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ConfigSetupArgs {
    /// Select an exact Area UUIDv7 or root-relative slug path.
    #[arg(long, value_name = "UUID-OR-SLUG-PATH")]
    pub(crate) area: Option<String>,
    /// Select an active workspace from the local scope bindings.
    #[arg(long, conflicts_with_all = ["workspace", "from_file"])]
    pub(crate) workspace_slug: Option<String>,
    /// Apply a pathless selection using the local binding for its workspace UUID.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["workspace", "area", "project"])]
    pub(crate) from_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) dolt_target: DoltTargetArgs,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ConfigScope {
    Workspace,
    Resolved,
    WorkRoot,
}

impl ConfigCommand {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            #[cfg(unix)]
            Self::TaskSchema(_)
                if common.workspace.is_some()
                    || common.project.is_some()
                    || common.work_root.is_some() =>
            {
                Err("Task schema preview uses local configuration without workspace overrides.")
            }
            Self::Export(_) if common.workspace.is_some() || common.project.is_some() => {
                Err("Config export uses the saved selection without overrides.")
            }
            Self::Setup(args)
                if (args.workspace_slug.is_some() && common.workspace.is_some())
                    || (args.from_file.is_some()
                        && (common.workspace.is_some() || common.project.is_some())) =>
            {
                Err("Select one workspace or apply a portable selection without overrides.")
            }
            Self::Show(args) if matches!(args.target.scope, ConfigScope::WorkRoot) => {
                if args.resource.is_some() {
                    return Err("Work-root configuration does not accept --resource.");
                }
                if !args.verify_runtime && args.dolt_target.has_any() && !args.dolt_target.has_all()
                {
                    return Err(
                        "Dolt verification requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Show(args) if common.work_root.is_some() || args.verify_runtime => {
                Err("Use --work-root and --verify-runtime with config show --scope work-root.")
            }
            Self::Show(args) if args.dolt_target.has_any() => {
                if !matches!(args.target.scope, ConfigScope::Resolved) {
                    return Err("Dolt verification requires config show --scope resolved.");
                }
                if !args.dolt_target.has_all() {
                    return Err(
                        "Dolt verification requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn retry_show(
    cli: &clap::Command,
    args: &[OsString],
    error_matches: &mut Option<ArgMatches>,
) -> Option<Result<ArgMatches, clap::Error>> {
    // Relax Project parsing to recover output flags and preserve the original error.
    let accept_numeric_project = |command: clap::Command| {
        defer_project_check(command).mut_arg("project", |arg| arg.allow_negative_numbers(true))
    };
    let retry = accept_numeric_project(cli.clone().mut_subcommand("config", |config| {
        config.mut_subcommand("show", accept_numeric_project)
    }));
    let is_config_show = |matches: &ArgMatches| {
        matched_leaf(cli, matches).is_some_and(|(command, _)| command == "config show")
    };
    match retry.clone().try_get_matches_from(args) {
        Ok(matches) => is_config_show(&matches).then_some(Ok(matches)),
        Err(error) => {
            // Recover metadata past duplicate, missing, or empty values.
            // Clap still distinguishes flags from values.
            let relaxed = |arg: Arg| {
                arg.action(ArgAction::Append)
                    .num_args(0..=1)
                    .value_parser(OsStringValueParser::new())
            };
            *error_matches = retry
                .mut_subcommand("config", |config| {
                    config.mut_subcommand("show", |show| {
                        show.mut_args(|arg| match arg.get_id().as_str() {
                            "scope" | "area" | "resource" | "workspace_id" | "database"
                            | "port" => relaxed(arg),
                            _ => arg,
                        })
                    })
                })
                .try_get_matches_from(args)
                .ok()
                .filter(is_config_show);
            error_matches.as_ref().map(|_| Err(error))
        }
    }
}
