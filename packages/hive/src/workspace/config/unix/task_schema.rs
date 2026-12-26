//! Resolve one effective Task definition without opening a workspace.

use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use serde_json::{Value, json};

use crate::cli::TaskSchemaArgs;
use crate::task_schema::TaskSchema;

use super::{
    CommonOptions, ErrorCode, Format, HiveError, ScopedDirectory, absolute_env, current_dir,
    invalid, parse_strict_yaml, read_user, resolve_path,
};

const BUILTINS: [(&str, &[&str]); 2] = [
    (
        "hivetask-rpi",
        &["research.md", "plan.md", "implementation.md", "review.md"],
    ),
    ("hivetask-rpi-lite", &["plan.md", "result.md"]),
];

fn builtin(name: &str) -> Option<&'static [&'static str]> {
    BUILTINS
        .iter()
        .find(|(id, _)| *id == name)
        .map(|(_, names)| *names)
}

pub(super) fn validate_disabled(names: &[String]) -> Result<(), HiveError> {
    if names.iter().any(|name| builtin(name).is_none()) {
        return Err(invalid("Only built-in Task schemas can be disabled."));
    }
    Ok(())
}

fn read_definition(file: &Path) -> Result<Vec<u8>, HiveError> {
    let path = resolve_path(file, &current_dir()?, absolute_env("HOME").as_deref())?;
    // Expansion and Path components can discard a trailing slash or "/.".
    // The selected filename must be the literal last component of the input.
    let (parent, name) = path
        .parent()
        .zip(path.file_name())
        .filter(|(_, name)| file.as_os_str().as_bytes().ends_with(name.as_bytes()))
        .ok_or_else(|| invalid("Select a Task schema file."))?;
    let missing = || invalid("Task schema file not found.");
    let directory = match ScopedDirectory::open_absolute(parent) {
        Err(error) if matches!(error.code, ErrorCode::NotFound) => return Err(missing()),
        result => result?,
    };
    directory.read(name)?.ok_or_else(missing)
}

impl TaskSchema {
    fn resolve(args: &TaskSchemaArgs, disabled: &[String]) -> Result<Self, HiveError> {
        // Saved definitions include the original supplemental references. Never
        // re-resolve their source or replace them with a newer built-in.
        if let Some(file) = &args.snapshot {
            return Self::from_snapshot(&read_definition(file)?).map_err(invalid);
        }

        let mut schema = if let Some(file) = &args.file {
            let schema: Self = parse_strict_yaml(&read_definition(file)?, "Task schema")?;
            if builtin(&schema.name).is_some() {
                return Err(invalid(
                    "Choose a custom schema name distinct from both built-ins.",
                ));
            }
            schema
        } else {
            let name = args
                .builtin
                .as_deref()
                .expect("one schema source is required");
            let names = builtin(name).ok_or_else(|| invalid("Unknown built-in Task schema."))?;
            if disabled.iter().any(|id| id == name) {
                return Err(invalid("This Task schema is disabled in local settings."));
            }
            Self {
                name: name.to_owned(),
                artifacts: names.iter().map(|s| (*s).to_owned()).collect(),
                skills: vec![name.to_owned()],
            }
        };
        if schema.skills.is_empty() {
            return Err(invalid("The schema must declare a governing Skill."));
        }
        schema.skills.extend_from_slice(&args.skills);
        schema.validate().map_err(invalid)
    }

    fn handoff(&self, disabled: &[String], reports: &[String]) -> Result<Value, HiveError> {
        // Host observations never change the definition or local enablement.
        let mut host = BTreeMap::new();
        for report in reports {
            let Some((state, name)) = report.split_once(':') else {
                return Err(invalid("Expected --host-skill STATE:NAME."));
            };
            if !matches!(
                state,
                "loaded" | "missing" | "conflict" | "version-mismatch"
            ) {
                return Err(invalid("Unknown host Skill state."));
            }
            if !self.skills.iter().any(|skill| skill == name) || host.insert(name, state).is_some()
            {
                return Err(invalid("Report each referenced Skill at most once."));
            }
        }
        let disabled_skills: Vec<_> = self
            .skills
            .iter()
            .filter(|s| disabled.contains(s))
            .collect();
        Ok(json!({"schema": self, "disabled_skills": disabled_skills, "host_skills": host}))
    }
}

pub(crate) fn preview_task_schema(
    options: &CommonOptions,
    args: &TaskSchemaArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = read_user(absolute_env("HOME").as_deref()).and_then(|user| {
        if let Some(user) = &user {
            format = options.format.or(user.format).unwrap_or_default();
        }
        let disabled = user.map(|u| u.disabled_task_schemas).unwrap_or_default();
        TaskSchema::resolve(args, &disabled)?.handoff(&disabled, &args.host_skills)
    });
    (format, result)
}
