use std::env;
use std::path::{Path, PathBuf};

use crate::error::{ErrorCode, HiveError};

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
