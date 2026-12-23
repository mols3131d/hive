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

#[cfg(unix)]
fn xdg_roots() -> impl Iterator<Item = PathBuf> {
    let home = absolute_env("HOME");
    [
        xdg_base("XDG_CONFIG_HOME", home.as_deref(), ".config"),
        xdg_base("XDG_DATA_HOME", home.as_deref(), ".local/share"),
        xdg_base("XDG_STATE_HOME", home.as_deref(), ".local/state"),
        absolute_env("XDG_RUNTIME_DIR"),
    ]
    .into_iter()
    .flatten()
    .map(|base| base.join(namespace()))
}

// Never open a legacy entry. Even an empty directory or dangling link may
// represent an interrupted installation with a different lifecycle lock.
#[cfg(unix)]
pub(crate) fn check_layout() -> Result<(), HiveError> {
    for root in xdg_roots() {
        let directory = match crate::config_file::ScopedDirectory::open_absolute(&root) {
            Ok(directory) => directory,
            Err(error) if matches!(error.code, ErrorCode::NotFound) => continue,
            Err(error) => return Err(error),
        };
        if directory.contains(c"v2")? {
            return Err(invalid(
                "Legacy XDG v2 state detected. Keep it intact and use the previous Hive build with its original environment.",
            ));
        }
    }
    Ok(())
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
    let path = normalized_root(path);
    if xdg_roots().any(|root| path.starts_with(normalized_root(&root).join("v2"))) {
        return Err(invalid("The legacy XDG v2 path is reserved."));
    }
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
    let managed = normalized_root(&data).join("hive-dev");
    if development() {
        if path == managed
            || !path.starts_with(&managed)
            || path.starts_with(managed.join("drafts"))
        {
            return Err(invalid(
                "Select a development workspace below XDG_DATA_HOME/hive-dev, outside drafts and v2.",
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
