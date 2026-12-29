//! The effective Task definition shared by configuration and stored records.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaskSchema {
    pub(crate) name: String,
    pub(crate) artifacts: Vec<String>,
    pub(crate) skills: Vec<String>,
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
    pub(crate) fn from_snapshot(bytes: &[u8]) -> Result<Self, &'static str> {
        const INVALID: &str = "Expected a saved Task schema JSON object.";
        // Serde also accepts positional arrays for structs. Only named fields
        // are part of the persistent contract.
        if !bytes.trim_ascii_start().starts_with(b"{") {
            return Err(INVALID);
        }
        let schema: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        schema.validate()?;
        Ok(schema)
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !identifier(&self.name) {
            return Err("Supply a valid Task schema name.");
        }
        if !unique(&self.artifacts)
            || self
                .artifacts
                .iter()
                .any(|name| !name.strip_suffix(".md").is_some_and(identifier))
        {
            return Err("Provide unique Markdown document names ending in .md.");
        }
        if !unique(&self.skills) {
            return Err("Provide one or more valid, distinct Task-level Skill names.");
        }
        // The compact snapshot plus a newline must fit the same reader on resume.
        if serde_json::to_vec(&self)
            .map_err(|_| "Could not encode the Task schema.")?
            .len()
            >= crate::config_file::MAX_FILE_BYTES
        {
            return Err("The effective Task schema must fit in a 64 KiB JSON file.");
        }
        Ok(())
    }
}
