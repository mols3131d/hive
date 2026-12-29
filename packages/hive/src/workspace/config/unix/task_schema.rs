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

struct Builtin {
    name: &'static str,
    artifacts: &'static [&'static str],
    skill: &'static str,
}

const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "hivetask-rpi",
        artifacts: &["research.md", "plan.md", "implementation.md", "review.md"],
        skill: include_str!("../../../../assets/skills/hivetask-rpi/SKILL.md"),
    },
    Builtin {
        name: "hivetask-rpi-lite",
        artifacts: &["plan.md", "result.md"],
        skill: include_str!("../../../../assets/skills/hivetask-rpi-lite/SKILL.md"),
    },
];

fn builtin(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|pair| pair.name == name)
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

#[cfg(target_os = "linux")]
fn local_disabled() -> Result<Vec<String>, HiveError> {
    Ok(read_user(absolute_env("HOME").as_deref())?
        .map(|user| user.disabled_task_schemas)
        .unwrap_or_default())
}

fn check_enabled(name: &str, disabled: &[String]) -> Result<(), HiveError> {
    if disabled.iter().any(|id| id == name) {
        return Err(invalid(
            "This Task schema is disabled in local settings. Enable it or choose a different schema.",
        ));
    }
    Ok(())
}

impl TaskSchema {
    #[cfg(target_os = "linux")]
    pub(crate) fn select(
        builtin: Option<&str>,
        file: Option<&Path>,
        skills: &[String],
    ) -> Result<Self, HiveError> {
        let schema = Self::resolve(builtin, file, skills)?;
        schema.require_enabled()?;
        Ok(schema)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn require_enabled(&self) -> Result<(), HiveError> {
        check_enabled(&self.name, &local_disabled()?)
    }

    // Draft front matter is editable. A built-in name must still designate
    // that exact pair, even when the draft originated on another machine.
    #[cfg(target_os = "linux")]
    pub(crate) fn validate_selection(&self) -> Result<(), HiveError> {
        self.validate().map_err(invalid)?;
        if let Some(pair) = builtin(&self.name)
            && (self.artifacts != pair.artifacts || self.skills.first() != Some(&self.name))
        {
            return Err(invalid(
                "Use the original built-in Task schema or choose a custom name.",
            ));
        }
        Ok(())
    }

    // Reconstructing a request for receipt verification does not select a
    // workflow. Only a new choice or write requires local enablement.
    pub(crate) fn resolve(
        source: Option<&str>,
        file: Option<&Path>,
        skills: &[String],
    ) -> Result<Self, HiveError> {
        let mut schema = match (source, file) {
            (None, Some(file)) => {
                let schema: Self = parse_strict_yaml(&read_definition(file)?, "Task schema")?;
                if builtin(&schema.name).is_some() {
                    return Err(invalid(
                        "Choose a custom schema name distinct from both built-ins.",
                    ));
                }
                schema
            }
            (Some(name), None) => {
                let pair = builtin(name).ok_or_else(|| invalid("Unknown built-in Task schema."))?;
                Self {
                    name: name.to_owned(),
                    artifacts: pair.artifacts.iter().map(|s| (*s).to_owned()).collect(),
                    skills: vec![name.to_owned()],
                }
            }
            _ => {
                return Err(invalid(
                    "Choose exactly one Task schema with --builtin or --schema-file.",
                ));
            }
        };
        if schema.skills.is_empty() {
            return Err(invalid("The schema must declare a governing Skill."));
        }
        schema.skills.extend_from_slice(skills);
        schema.validate().map_err(invalid)?;
        Ok(schema)
    }

    fn handoff(&self, disabled: &[String], args: &TaskSchemaArgs) -> Result<Value, HiveError> {
        // Host observations never change the definition or local enablement.
        let mut host = BTreeMap::new();
        for report in &args.host_skills {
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
        let mut result =
            json!({"schema": self, "disabled_skills": disabled_skills, "host_skills": host});
        if args.include_skills {
            let sources: BTreeMap<_, _> = self
                .skills
                .iter()
                .filter(|name| !disabled.contains(name))
                .filter_map(|name| builtin(name))
                .map(|pair| (pair.name, pair.skill))
                .collect();
            result["bundled_skills"] = json!(sources);
        }
        Ok(result)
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
        let schema = if let Some(file) = &args.snapshot {
            TaskSchema::from_snapshot(&read_definition(file)?).map_err(invalid)?
        } else {
            let schema =
                TaskSchema::resolve(args.builtin.as_deref(), args.file.as_deref(), &args.skills)?;
            check_enabled(&schema.name, &disabled)?;
            schema
        };
        schema.handoff(&disabled, args)
    });
    (format, result)
}
