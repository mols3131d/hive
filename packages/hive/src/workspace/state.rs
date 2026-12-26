//! Local record reads and identity observations. Launch authority requires runtime verification.

use std::ffi::OsStr;
use std::num::NonZeroU16;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::config_file::ScopedDirectory;
use crate::dolt::{is_database_name, is_uuid};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::absolute_env;
use crate::workspace::config::xdg_root;

#[derive(Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registration {
    pub(crate) version: u32,
    pub(crate) workspace_id: String,
    pub(crate) workspace_root: String,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Server {
    pub(crate) version: u32,
    pub(crate) workspace_id: String,
    pub(crate) workspace_root: String,
    pub(crate) pid: i32,
    pub(crate) boot_id: String,
    pub(crate) start_ticks: u64,
    pub(crate) nonce: String,
    pub(crate) endpoint: Loopback,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Loopback {
    pub(crate) port: NonZeroU16,
    pub(crate) database: String,
}

pub(crate) fn find_state(
    workspace_id: &str,
    root: &std::path::Path,
) -> Result<Option<ScopedDirectory>, HiveError> {
    lookup_state(workspace_id, Some(root))
}

pub(crate) fn lookup_state(
    workspace_id: &str,
    root: Option<&std::path::Path>,
) -> Result<Option<ScopedDirectory>, HiveError> {
    if !is_uuid(workspace_id) {
        return Err(invalid("Expected a canonical workspace UUID."));
    }
    let state_path = xdg_root(
        "XDG_STATE_HOME",
        absolute_env("HOME").as_deref(),
        ".local/state",
    )?;
    let state = match ScopedDirectory::open_absolute(&state_path) {
        Ok(directory) => directory,
        Err(error) if matches!(error.code, ErrorCode::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    if root.is_some_and(|root| {
        state
            .path
            .join("workspaces")
            .join(workspace_id)
            .starts_with(root)
    }) {
        return Err(invalid(
            "The runtime state directory must be outside the selected workspace.",
        ));
    }
    match state.open_child_directory(OsStr::new("workspaces"))? {
        Some(workspaces) => workspaces.open_child_directory(OsStr::new(workspace_id)),
        None => Ok(None),
    }
}

pub(crate) fn check_server(server: &Server, id: &str, root: &str) -> Result<(), HiveError> {
    check_identity(
        server.version,
        &server.workspace_id,
        &server.workspace_root,
        id,
        root,
    )?;
    if server.pid <= 0
        || server.start_ticks == 0
        || !is_uuid(&server.boot_id)
        || !is_uuid(&server.nonce)
        || !is_database_name(&server.endpoint.database)
    {
        return Err(invalid(
            "The server record has invalid process or endpoint fields.",
        ));
    }
    Ok(())
}

pub(crate) fn read_state(
    state: Option<&ScopedDirectory>,
    name: &str,
) -> Result<Option<Vec<u8>>, HiveError> {
    let Some(state) = state else { return Ok(None) };
    state.read(OsStr::new(name)).map_err(|error| {
        HiveError::new(error.code, format!("Could not safely read {name}. {error}"))
    })
}

pub(crate) fn read_json<T: DeserializeOwned>(
    state: Option<&ScopedDirectory>,
    name: &str,
) -> Result<Option<T>, HiveError> {
    read_state(state, name)?
        .map(|bytes| {
            serde_json::from_slice(&bytes).map_err(|_| invalid(format!("Malformed {name}.")))
        })
        .transpose()
}

pub(crate) fn check_identity(
    version: u32,
    recorded_id: &str,
    recorded_root: &str,
    workspace_id: &str,
    root: &str,
) -> Result<(), HiveError> {
    if version != 2 {
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            "Unsupported workspace runtime record version.",
        ));
    }
    if !is_uuid(recorded_id) {
        return Err(invalid(
            "The runtime record workspace ID must be a lowercase UUID.",
        ));
    }
    if recorded_id != workspace_id || recorded_root != root {
        return Err(unverified(
            "Local state does not match the selected workspace ID and canonical root.",
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn process_evidence(server: &Server) -> Result<&'static str, HiveError> {
    use std::{fs, io::ErrorKind};

    let Ok(boot_id) = fs::read_to_string("/proc/sys/kernel/random/boot_id") else {
        return Ok("recorded");
    };
    if boot_id.trim_end() != server.boot_id {
        return Err(unverified(
            "The recorded server belongs to a different boot. After a reboot, use workspace recover --previous-boot with the original --workspace.",
        ));
    }
    let stat = match fs::read_to_string(format!("/proc/{}/stat", server.pid)) {
        Ok(stat) => stat,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(unverified(
                "The recorded server PID is absent from the local process view.",
            ));
        }
        Err(_) => return Ok("recorded"),
    };
    let Some((state, ticks)) = process_start(&stat) else {
        return Ok("recorded");
    };
    if matches!(state, "Z" | "X" | "x") || ticks != server.start_ticks {
        return Err(unverified("The recorded server process identity is stale."));
    }
    Ok("pid_start_verified")
}

#[cfg(target_os = "linux")]
pub(crate) fn process_start(stat: &str) -> Option<(&str, u64)> {
    // comm is parenthesized and may contain spaces and parentheses.
    let (_, fields) = stat.rsplit_once(") ")?;
    let mut fields = fields.split_ascii_whitespace();
    Some((fields.next()?, fields.nth(18)?.parse().ok()?))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn process_evidence(_server: &Server) -> Result<&'static str, HiveError> {
    Ok("recorded")
}

fn invalid(message: impl Into<String>) -> HiveError {
    HiveError::new(ErrorCode::InvalidConfig, message)
}

fn unverified(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::AuthorityUnverified, message)
}
