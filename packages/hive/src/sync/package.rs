//! The transport authenticates a paired backup. Only the normal inactive
//! restore path can validate the contained Git and Dolt histories.

mod archive;
mod gpg;
#[cfg(test)]
mod tests;

use std::path::Path;

use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::error::{ErrorCode, HiveError};

pub(crate) use gpg::{check_keys, sign, verify};
#[cfg(test)]
pub(super) use tests::{isolated_keys, isolated_keys_with};

pub(crate) const MAX_CIPHERTEXT_BYTES: usize = 128 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = MAX_CIPHERTEXT_BYTES - 64 * 1024;
const MAX_CONTROL_BYTES: usize = 64 * 1024;

pub(crate) fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

// Include the exact expected decision context and both primary fingerprints
// inside the signature. Re-encrypting an old signed payload cannot rebind it.
fn header(context: &[u8], signer: &str, recipient: &str) -> Result<Vec<u8>, HiveError> {
    if context.is_empty() || context.len() > MAX_CONTROL_BYTES || signer == recipient {
        return Err(invalid());
    }
    gpg::fingerprint(signer)?;
    gpg::fingerprint(recipient)?;
    Ok(format!("HIVE-SYNC-1\n{signer}\n{recipient}\n{}\n", digest(context)).into_bytes())
}

pub(crate) fn seal(
    backup: &Path,
    context: &[u8],
    signer: &str,
    recipient: &str,
) -> Result<Vec<u8>, HiveError> {
    let mut data = header(context, signer, recipient)?;
    archive::pack(backup, &mut data)?;
    gpg::encrypt(&data, signer, recipient)
}

pub(crate) fn open(
    ciphertext: &[u8],
    expected_context: &[u8],
    signer: &str,
    recipient: &str,
) -> Result<TempDir, HiveError> {
    let expected = header(expected_context, signer, recipient)?;
    if ciphertext.is_empty() || ciphertext.len() > MAX_CIPHERTEXT_BYTES {
        return Err(invalid());
    }
    let data = gpg::decrypt(ciphertext, signer, recipient)?;
    archive::unpack(data.strip_prefix(&expected[..]).ok_or_else(invalid)?)
}

fn invalid() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "The handoff package is unsafe, incomplete, too large or does not match this transfer.",
    )
}

fn io_error(_: std::io::Error) -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        "Could not stage the private handoff package.",
    )
}
