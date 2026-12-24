//! Only github.com via the operator's installed gh. Keep bodies out of argv
//! and return fixed diagnostics, including on non-JSON host failures.
use std::io::{Read, Write};
use std::process::{Command, Stdio};

use serde_json::Value;
use tempfile::NamedTempFile;

use super::{Result, unverified};

const MAX_RESPONSE: usize = 1024 * 1024;

pub(super) fn get(endpoint: &str) -> Result<Value> {
    json(endpoint, MAX_RESPONSE)
}

pub(super) fn json<T: serde::de::DeserializeOwned>(endpoint: &str, limit: usize) -> Result<T> {
    let bytes = request(endpoint, "Accept: application/vnd.github+json", None, limit)?;
    serde_json::from_slice(&bytes).map_err(|_| unverified())
}

pub(super) fn raw(endpoint: &str, accept: &str, limit: usize) -> Result<Vec<u8>> {
    request(endpoint, accept, None, limit)
}

pub(super) fn query(request_body: &Value) -> Result<Value> {
    let bytes = request(
        "graphql",
        "Content-Type: application/json",
        Some(request_body.to_string().as_bytes()),
        MAX_RESPONSE,
    )?;
    serde_json::from_slice(&bytes).map_err(|_| unverified())
}

pub(super) fn post(endpoint: &str, content_type: &str, body: &[u8]) -> Result<()> {
    request(endpoint, content_type, Some(body), MAX_RESPONSE).map(drop)
}

fn request(endpoint: &str, header: &str, body: Option<&[u8]>, limit: usize) -> Result<Vec<u8>> {
    let mut command = Command::new("gh");
    command
        .args(["api", endpoint, "--hostname", "github.com", "-H", header])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GH_DEBUG")
        .env_remove("GH_FORCE_TTY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // GitHub uploads require a known Content-Length. Keep the private
    // regular file alive through process exit, including failed requests.
    let mut input;
    if let Some(bytes) = body {
        input = NamedTempFile::new().map_err(|_| unverified())?;
        input.write_all(bytes).map_err(|_| unverified())?;
        command
            .args(["--method", "POST", "--input"])
            .arg(input.path());
    }
    let mut child = command.spawn().map_err(|_| unverified())?;
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(limit as u64 + 1)
        .read_to_end(&mut output);
    if read.is_err() || output.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(unverified());
    }
    if !child.wait().is_ok_and(|status| status.success()) {
        return Err(unverified());
    }
    Ok(output)
}
