use serde_json::Value;

use crate::error::{ErrorCode, HiveError};

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub(crate) use linux::cargo_supervisor;

pub(crate) fn run(use_standard_build: bool) -> Result<Value, HiveError> {
    if !use_standard_build {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Pass --use-standard-build to use Hive's standard Cargo install arguments and a fresh build directory. Current Cargo configuration and toolchain can affect the build. Cargo may keep the existing binary at the same commit.",
        ));
    }
    #[cfg(target_os = "linux")]
    return linux::run();
    #[cfg(not(target_os = "linux"))]
    Err(HiveError::new(
        ErrorCode::NotImplemented,
        "Cargo branch upgrades are supported on Ubuntu WSL2.",
    ))
}
