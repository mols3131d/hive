use std::env;
#[cfg(unix)]
use std::path::Component;
use std::path::{Path, PathBuf};

use crate::error::{ErrorCode, HiveError};

pub(crate) fn development() -> bool {
    env::var_os("HIVE_DEV").is_some_and(|value| value == "1")
}

pub(crate) fn namespace() -> &'static str {
    if development() { "hive-dev" } else { "hive" }
}

// Compare an untrusted target to the explicit root without inspecting a
// different workspace. An equal spelling still needs a no-follow traversal.
#[cfg(unix)]
pub(crate) fn normalized_root(path: &Path) -> PathBuf {
    let mut root = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::Normal(name) => root.push(name),
            Component::ParentDir => {
                root.pop();
            }
            _ => {}
        }
    }
    root
}

// All callers also traverse components without following symlinks. Check the
// absolute spelling before opening a descriptor or staging a new workspace.
#[cfg(unix)]
pub(crate) fn check_workspace_path(path: &Path) -> Result<(), HiveError> {
    let Some(data) = xdg_base(
        "XDG_DATA_HOME",
        absolute_env("HOME").as_deref(),
        ".local/share",
    ) else {
        return if development() {
            Err(invalid(
                "Set an absolute XDG_DATA_HOME or HOME for development workspaces.",
            ))
        } else {
            Ok(())
        };
    };
    let managed = data.join("hive-dev/v2");
    let path = normalized_root(path);
    let managed = normalized_root(&managed);
    if development() {
        if path == managed || !path.starts_with(&managed) {
            return Err(invalid(
                "Select a development workspace under XDG_DATA_HOME/hive-dev/v2.",
            ));
        }
    } else if path.starts_with(&managed) {
        return Err(invalid("Use hive-dev to select a development workspace."));
    }
    Ok(())
}

pub(crate) fn json_path(path: &Path) -> Result<&str, HiveError> {
    path.to_str()
        .ok_or_else(|| invalid("A configuration path cannot be represented as UTF-8."))
}

pub(crate) fn absolute_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub(crate) fn xdg_base(variable: &str, home: Option<&Path>, fallback: &str) -> Option<PathBuf> {
    absolute_env(variable).or_else(|| home.map(|path| path.join(fallback)))
}

pub(crate) fn current_dir() -> Result<PathBuf, HiveError> {
    env::current_dir().map_err(|_| {
        HiveError::new(
            ErrorCode::IoError,
            "The invocation directory is unavailable.",
        )
    })
}

pub(crate) fn resolve_path(
    path: &Path,
    base: &Path,
    home: Option<&Path>,
) -> Result<PathBuf, HiveError> {
    let display = path.to_string_lossy();
    if path.as_os_str().is_empty()
        || display.contains("://")
        || display.chars().any(char::is_control)
    {
        return Err(invalid("A configured target must be a local path."));
    }
    if display.starts_with("~/") {
        let home =
            home.ok_or_else(|| invalid("Home expansion requires an absolute home directory."))?;
        let relative = path
            .strip_prefix("~")
            .map_err(|_| invalid("Invalid home-relative path."))?;
        Ok(home.join(relative))
    } else {
        Ok(base.join(path))
    }
}

fn invalid(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::InvalidConfig, message)
}
