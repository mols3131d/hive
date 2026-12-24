//! Local workspace configuration, lifecycle and recovery.

#[cfg(target_os = "linux")]
pub(crate) mod backup;
pub(crate) mod config;
pub(crate) mod doctor;
pub(crate) mod init;
pub(crate) mod restore;
#[cfg(target_os = "linux")]
pub(crate) mod runtime;
#[cfg(unix)]
pub(crate) mod state;
pub(crate) mod status;
