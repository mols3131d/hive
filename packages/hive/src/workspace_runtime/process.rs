//! Process identity, listener and store ownership, and pidfd operations.

use super::{HiveError, RETRY, ScopedDirectory, WAIT, io_error, regular, unavailable, unverified};
use std::fs;
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

pub(super) fn owns_store(proc: &Path, noms: &ScopedDirectory, pid: i32) -> Result<bool, HiveError> {
    let store_lock = regular(noms, "LOCK")?.metadata().map_err(io_error)?;
    for entry in fs::read_dir(proc.join("fd")).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let Ok(file) = fs::metadata(entry.path()) else {
            continue;
        };
        if (file.dev(), file.ino()) != (store_lock.dev(), store_lock.ino()) {
            continue;
        }
        let info =
            fs::read_to_string(proc.join("fdinfo").join(entry.file_name())).map_err(io_error)?;
        let pid = pid.to_string();
        if info.lines().filter_map(|line| line.strip_prefix("lock:")).any(|lock| {
            let fields: Vec<_> = lock.split_ascii_whitespace().collect();
            matches!(fields.get(1..5), Some(["FLOCK", "ADVISORY", "WRITE", owner]) if *owner == pid)
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn owns_listener(proc: &Path, port: NonZeroU16) -> Result<bool, HiveError> {
    let ours = fs::metadata("/proc/self/ns/net").map_err(io_error)?;
    let theirs = fs::metadata(proc.join("ns/net")).map_err(io_error)?;
    if (ours.dev(), ours.ino()) != (theirs.dev(), theirs.ino()) {
        return Ok(false);
    }
    let sockets: Vec<_> = fs::read_dir(proc.join("fd"))
        .map_err(io_error)?
        .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
        .filter_map(|target| {
            target
                .to_str()?
                .strip_prefix("socket:[")?
                .strip_suffix(']')
                .map(str::to_owned)
        })
        .collect();
    let mut listeners = Vec::new();
    for protocol in ["tcp", "tcp6"] {
        let table = fs::read_to_string(proc.join("net").join(protocol)).map_err(io_error)?;
        for line in table.lines().skip(1) {
            let fields: Vec<_> = line.split_ascii_whitespace().collect();
            if fields.len() >= 10
                && fields[3] == "0A"
                && sockets.iter().any(|inode| inode == fields[9])
            {
                listeners.push(fields[1].to_owned());
            }
        }
    }
    let unix = fs::read_to_string(proc.join("net/unix")).map_err(io_error)?;
    let unix_listener = unix.lines().skip(1).any(|line| {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        fields.len() >= 7
            && fields[3] == "00010000"
            && sockets.iter().any(|inode| inode == fields[6])
    });
    Ok(!unix_listener && listeners == [format!("0100007F:{:04X}", port.get())])
}

pub(super) fn wait_for_listener(
    handle: &OwnedFd,
    process: &Path,
    port: NonZeroU16,
) -> Result<(), HiveError> {
    let deadline = Instant::now() + WAIT;
    loop {
        if exited(handle, Duration::ZERO)? {
            return Err(unavailable("Dolt exited before becoming ready."));
        }
        if owns_listener(process, port)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(unavailable(
                "Dolt did not acquire the requested loopback listener.",
            ));
        }
        thread::sleep(RETRY);
    }
}

pub(super) fn pidfd(pid: i32) -> Result<OwnedFd, HiveError> {
    // SAFETY: pidfd_open takes a PID and flags only.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(unavailable("Could not acquire a Linux process handle."));
    }
    // SAFETY: successful pidfd_open returned a new owned descriptor.
    let handle = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    verify_pidfd(&handle, pid)?;
    Ok(handle)
}

pub(super) fn verify_pidfd(handle: &OwnedFd, pid: i32) -> Result<(), HiveError> {
    // The kernel translates Pid to this procfs mount's PID namespace.
    // Match that view before trusting evidence from /proc/<pid>.
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", handle.as_raw_fd()))
        .map_err(|_| unverified("The pidfd's procfs identity is unavailable."))?;
    if !pidfd_matches(&info, pid) {
        return Err(unverified(
            "The pidfd does not identify the selected PID in procfs.",
        ));
    }
    Ok(())
}

fn pidfd_matches(info: &str, pid: i32) -> bool {
    let mut fields = info.lines().filter_map(|line| line.strip_prefix("Pid:"));
    pid > 0
        && fields
            .next()
            .and_then(|value| value.trim().parse::<i32>().ok())
            == Some(pid)
        && fields.next().is_none()
}

pub(super) fn send_signal(handle: &OwnedFd, signal: i32) -> Result<(), HiveError> {
    // SAFETY: the descriptor remains open and the optional siginfo pointer is null.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            handle.as_raw_fd(),
            signal,
            0usize,
            0,
        )
    };
    if result != 0 {
        return Err(unavailable(
            "Could not signal the owned Linux process handle.",
        ));
    }
    Ok(())
}

pub(super) fn exited(handle: &OwnedFd, timeout: Duration) -> Result<bool, HiveError> {
    let mut fd = libc::pollfd {
        fd: handle.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll receives one initialized descriptor held alive by handle.
    let result = unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as i32) };
    if result < 0 || fd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
        return Err(unavailable("Could not observe Linux process exit."));
    }
    Ok(fd.revents & libc::POLLIN != 0)
}

pub(super) fn stop_child(handle: &OwnedFd, child: &mut Child) -> Result<(), HiveError> {
    if !exited(handle, Duration::ZERO)? {
        send_signal(handle, libc::SIGTERM)?;
        if !exited(handle, WAIT)? {
            return Err(unavailable("Dolt exit was not confirmed."));
        }
    }
    child.wait().map_err(io_error)?;
    Ok(())
}

pub(super) fn proc_dir(pid: i32) -> PathBuf {
    PathBuf::from(format!("/proc/{pid}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pidfd_requires_one_matching_positive_procfs_pid() {
        assert!(pidfd_matches("pos:\t0\nPid:\t123\nNSpid:\t123\t45\n", 123));
        for info in [
            "Pid:\t45\nNSpid:\t45\t123\n",
            "NSpid:\t123\n",
            "Pid:\t0\n",
            "Pid:\t-1\n",
            "Pid:\tabc\n",
            "Pid:\t123\nPid:\t123\n",
        ] {
            assert!(!pidfd_matches(info, 123), "{info:?}");
        }
        assert!(!pidfd_matches("Pid:\t0\n", 0));
    }
}
