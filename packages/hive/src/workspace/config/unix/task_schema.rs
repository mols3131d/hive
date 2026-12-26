//! Resolve one effective Task definition without opening a workspace.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TaskSchema {
    name: String,
    artifacts: Vec<String>,
    skills: Vec<String>,
}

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

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.contains(char::is_control)
}

fn unique(names: &[String]) -> bool {
    let mut seen = HashSet::new();
    !names.is_empty()
        && names
            .iter()
            .all(|name| identifier(name) && seen.insert(name))
}

impl TaskSchema {
    fn from_file(file: &Path) -> Result<Self, HiveError> {
        let path = resolve_path(file, &current_dir()?, absolute_env("HOME").as_deref())?;
        // Preserve the literal final component. Path::file_name normalizes away "/." and "/".
        let bytes = path.as_os_str().as_bytes();
        let slash = bytes
            .iter()
            .rposition(|&b| b == b'/')
            .ok_or_else(|| invalid("Select a Task schema file."))?;
        let (directory, name) = bytes.split_at(slash + 1);
        let missing = || invalid("Task schema file not found.");
        let directory =
            match ScopedDirectory::open_absolute(Path::new(OsStr::from_bytes(directory))) {
                Err(error) if matches!(error.code, ErrorCode::NotFound) => return Err(missing()),
                result => result?,
            };
        let bytes = directory
            .read(OsStr::from_bytes(name))?
            .ok_or_else(missing)?;
        let schema: Self = parse_strict_yaml(&bytes, "Task schema")?;
        if !identifier(&schema.name) || builtin(&schema.name).is_some() {
            return Err(invalid(
                "Use a valid custom schema name distinct from both built-ins.",
            ));
        }
        Ok(schema)
    }

    fn resolve(
        selected: Option<&str>,
        file: Option<&Path>,
        extra: &[String],
        disabled: &[String],
    ) -> Result<Self, HiveError> {
        let mut schema = match (selected, file) {
            (Some(name), None) => {
                let names =
                    builtin(name).ok_or_else(|| invalid("Unknown built-in Task schema."))?;
                if disabled.iter().any(|id| id == name) {
                    return Err(invalid("This Task schema is disabled in local settings."));
                }
                Self {
                    name: name.to_owned(),
                    artifacts: names.iter().map(|s| (*s).to_owned()).collect(),
                    skills: vec![name.to_owned()],
                }
            }
            (None, Some(file)) => Self::from_file(file)?,
            _ => return Err(invalid("Select one built-in or one schema file.")),
        };
        if !unique(&schema.artifacts)
            || schema
                .artifacts
                .iter()
                .any(|name| !name.strip_suffix(".md").is_some_and(identifier))
        {
            return Err(invalid(
                "Provide unique Markdown document names ending in .md.",
            ));
        }
        if schema.skills.is_empty() {
            return Err(invalid("The schema must declare a governing Skill."));
        }
        schema.skills.extend_from_slice(extra);
        if !unique(&schema.skills) {
            return Err(invalid("Provide valid, distinct Task-level Skill names."));
        }
        Ok(schema)
    }
}

pub(crate) fn preview_task_schema(
    options: &CommonOptions,
    selected: Option<&str>,
    file: Option<&Path>,
    extra: &[String],
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = read_user(absolute_env("HOME").as_deref()).and_then(|user| {
        if let Some(user) = &user {
            format = options.format.or(user.format).unwrap_or_default();
        }
        let disabled = user.map(|u| u.disabled_task_schemas).unwrap_or_default();
        let schema = TaskSchema::resolve(selected, file, extra, &disabled)?;
        let disabled_skills: Vec<_> = schema
            .skills
            .iter()
            .filter(|s| disabled.contains(s))
            .collect();
        Ok(json!({"schema": schema, "disabled_skills": disabled_skills}))
    });
    (format, result)
}
