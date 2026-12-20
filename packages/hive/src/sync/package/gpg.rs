//! Trust is established out of band by exact primary fingerprints. GnuPG
//! selects subkeys and verifies the bindings. Only accept machine status
//! records (GnuPG DETAILS), never a display name, short key ID or exit alone.

use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

use super::{MAX_ARCHIVE_BYTES, MAX_CIPHERTEXT_BYTES, MAX_CONTROL_BYTES, io_error};
use crate::config_file::ScopedDirectory;
use crate::error::{ErrorCode, HiveError};

fn failed() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "GnuPG could not authenticate the handoff with the selected installation keys.",
    )
}

pub(super) fn fingerprint(value: &str) -> Result<(), HiveError> {
    if value.len() != 40
        || !value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
    {
        return Err(failed());
    }
    Ok(())
}

struct Status(String);

impl Status {
    fn one(&self, name: &str) -> Result<Vec<&str>, HiveError> {
        let mut matches = self.0.lines().filter_map(|line| {
            let mut fields = line.strip_prefix("[GNUPG:] ")?.split_ascii_whitespace();
            (fields.next()? == name).then_some(fields)
        });
        let record = matches.next().ok_or_else(failed)?;
        if matches.next().is_some() {
            return Err(failed());
        }
        Ok(record.collect())
    }

    fn signature(&self, signer: &str) -> Result<(), HiveError> {
        self.one("NEWSIG")?;
        self.one("GOODSIG")?;
        // Binary signatures using SHA-256, SHA-384 or SHA-512 only.
        match self.one("VALIDSIG")?.as_slice() {
            [_, _, _, _, _, _, _, "8" | "9" | "10", "00", primary] if *primary == signer => Ok(()),
            _ => Err(failed()),
        }
    }

    fn recipient(&self, recipient: &str) -> Result<(), HiveError> {
        self.one("ENC_TO")?;
        self.one("PLAINTEXT")?;
        self.one("DECRYPTION_OKAY")?;
        self.one("GOODMDC")?;
        match self.one("DECRYPTION_KEY")?.as_slice() {
            [_, primary, _] if *primary == recipient => Ok(()),
            _ => Err(failed()),
        }
    }
}

fn read_limited(pipe: impl Read, limit: usize) -> Result<Vec<u8>, HiveError> {
    let mut bytes = Vec::new();
    pipe.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > limit {
        return Err(failed());
    }
    Ok(bytes)
}

fn run(args: &[&str], input: &[u8], limit: usize) -> Result<(Vec<u8>, Status), HiveError> {
    let home = PathBuf::from(std::env::var_os("GNUPGHOME").ok_or_else(failed)?);
    let dir = ScopedDirectory::open_absolute(&home)?;
    let meta = dir.directory_file().metadata().map_err(io_error)?;
    // SAFETY: geteuid has no preconditions.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
        return Err(failed());
    }
    let mut child = Command::new("gpg")
        .env_clear()
        .env("GNUPGHOME", &dir.path)
        .env("LC_ALL", "C")
        .args([
            "--no-options",
            "--batch",
            "--no-tty",
            "--pinentry-mode",
            "error",
            "--disable-dirmngr",
            "--no-auto-key-locate",
            "--no-auto-key-retrieve",
            "--no-auto-key-import",
            "--no-encrypt-to",
            "--no-groups",
            "--no-auto-check-trustdb",
            "--logger-file",
            "/dev/null",
            "--status-fd",
            "2",
            "--max-output",
            &limit.to_string(),
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| failed())?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let status = child.stderr.take().expect("piped status");
    let output = child.stdout.take().expect("piped output");
    // Drain both pipes independently, discarding any unauthenticated output
    // on failure. Never let diagnostics containing user IDs reach the caller.
    let (sent, messages, data) = thread::scope(|scope| {
        let sent = scope.spawn(move || stdin.write_all(input));
        let messages = scope.spawn(move || read_limited(status, MAX_CONTROL_BYTES));
        let data = read_limited(output, limit);
        (sent.join(), messages.join(), data)
    });
    if !child.wait().map_err(io_error)?.success() || !matches!(sent, Ok(Ok(()))) {
        return Err(failed());
    }
    let messages = String::from_utf8(messages.map_err(|_| failed())??).map_err(|_| failed())?;
    Ok((data?, Status(messages)))
}

fn key(primary: &str, secret: bool) -> Result<(), HiveError> {
    fingerprint(primary)?;
    let list = if secret {
        "--list-secret-keys"
    } else {
        "--list-keys"
    };
    let (bytes, _) = run(&["--with-colons", list, primary], &[], MAX_CONTROL_BYTES)?;
    let listing = std::str::from_utf8(&bytes).map_err(|_| failed())?;
    let mut keys = listing
        .lines()
        .filter(|line| line.starts_with("pub:") || line.starts_with("sec:"));
    let caps = keys
        .next()
        .and_then(|line| line.split(':').nth(11))
        .ok_or_else(failed)?;
    let first = listing
        .lines()
        .find(|line| line.starts_with("fpr:"))
        .and_then(|line| line.split(':').nth(9));
    if keys.next().is_some() || first != Some(primary)
        || !caps.contains('S') || !caps.contains('E') || caps.contains('D')
        // Restricted encryption subkeys can add another decryption recipient.
        || listing.lines().any(|line| {
            (line.starts_with("sub:") || line.starts_with("ssb:"))
                && line.split(':').nth(11).is_some_and(|caps| caps.contains('r'))
        })
    {
        return Err(failed());
    }
    Ok(())
}

pub(crate) fn check_keys(local: &str, peer: &str) -> Result<(), HiveError> {
    if local == peer {
        return Err(failed());
    }
    key(local, true)?;
    key(peer, false)
}

pub(super) fn encrypt(input: &[u8], signer: &str, recipient: &str) -> Result<Vec<u8>, HiveError> {
    check_keys(signer, recipient)?;
    let (data, status) = run(
        &[
            "--trust-model",
            "always",
            "--compress-algo",
            "none",
            "--local-user",
            signer,
            "--recipient",
            recipient,
            "--sign",
            "--encrypt",
        ],
        input,
        MAX_CIPHERTEXT_BYTES,
    )?;
    status.one("SIG_CREATED")?;
    status.one("END_ENCRYPTION")?;
    Ok(data)
}

pub(super) fn decrypt(input: &[u8], signer: &str, recipient: &str) -> Result<Vec<u8>, HiveError> {
    let (data, status) = run(&["--decrypt"], input, MAX_ARCHIVE_BYTES)?;
    status.recipient(recipient)?;
    status.signature(signer)?;
    Ok(data)
}

pub(crate) fn sign(control: &[u8], signer: &str) -> Result<String, HiveError> {
    if control.is_empty() || control.len() > MAX_CONTROL_BYTES {
        return Err(failed());
    }
    key(signer, true)?;
    let (data, status) = run(
        &["--armor", "--local-user", signer, "--detach-sign"],
        control,
        MAX_CONTROL_BYTES,
    )?;
    status.one("SIG_CREATED")?;
    String::from_utf8(data).map_err(|_| failed())
}

pub(crate) fn verify(control: &[u8], signature: &str, signer: &str) -> Result<(), HiveError> {
    if control.is_empty()
        || control.len() > MAX_CONTROL_BYTES
        || signature.len() > MAX_CONTROL_BYTES
        || !signature.starts_with("-----BEGIN PGP SIGNATURE-----\n")
    {
        return Err(failed());
    }
    fingerprint(signer)?;
    let mut file = tempfile::NamedTempFile::new().map_err(io_error)?;
    file.write_all(signature.as_bytes()).map_err(io_error)?;
    let path = file.path().to_str().ok_or_else(failed)?;
    let (_, status) = run(&["--verify", path, "-"], control, MAX_CONTROL_BYTES)?;
    status.signature(signer)
}
