use std::str;

use serde::{Deserialize, Deserializer, de};
use serde_saphyr::{DuplicateKeyPolicy, MergeKeyPolicy, Tagged};

use crate::cli::Format;
use crate::error::{ErrorCode, HiveError};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use filesystem::open_regular_child;
#[cfg(unix)]
pub(crate) use filesystem::{
    ScopedDirectory, has_nonempty_regular, open_scoped_directory, read_regular,
};

pub(crate) const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_YAML_DEPTH: usize = 8;
const MAX_YAML_NODES: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutputFields {
    #[serde(default, deserialize_with = "present")]
    format: Option<String>,
}

pub(crate) fn output_format(output: Option<OutputFields>) -> Result<Option<Format>, HiveError> {
    match output.and_then(|output| output.format).as_deref() {
        None => Ok(None),
        Some("text") => Ok(Some(Format::Text)),
        Some("json") => Ok(Some(Format::Json)),
        Some(_) => Err(invalid("User output.format must be text or json")),
    }
}

#[cfg(unix)]
pub(crate) fn parse_strict_yaml<T: de::DeserializeOwned>(
    bytes: &[u8],
    source: &str,
) -> Result<T, HiveError> {
    use serde_saphyr::granit_parser::{self, Event, Parser};

    let input = yaml_input(bytes, source)?;
    // serde-saphyr 2.2.0 allows explicit string tags on struct fields even
    // with reject_tagged_field_names. Check the original node events before deserializing.
    let options = granit_parser::options! {
        strict_indentation: true,
        flow_nesting_limit: MAX_YAML_DEPTH,
        block_nesting_limit: MAX_YAML_DEPTH,
    };
    let malformed = || invalid(format!("{source} contains invalid YAML or fields"));
    let mut depth = 0;
    let mut nodes = 0;
    for result in Parser::new_from_str_with_options(input, options) {
        let (event, _) = result.map_err(|_| malformed())?;
        if event.is_node() {
            nodes += 1;
            if nodes > MAX_YAML_NODES || depth > MAX_YAML_DEPTH {
                return Err(malformed());
            }
            if event.tag().is_some() {
                return Err(invalid(format!("{source} contains a YAML tag")));
            }
        }
        match event {
            Event::MappingStart(..) | Event::SequenceStart(..) => depth += 1,
            Event::MappingEnd | Event::SequenceEnd => depth -= 1,
            _ => {}
        }
    }
    deserialize_yaml(input, source)
}

fn yaml_input<'a>(bytes: &'a [u8], source: &str) -> Result<&'a str, HiveError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid(format!("{source} exceeds the 64 KiB size limit")));
    }
    str::from_utf8(bytes).map_err(|_| invalid(format!("{source} must be UTF-8")))
}

fn deserialize_yaml<T: de::DeserializeOwned>(input: &str, source: &str) -> Result<T, HiveError> {
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_documents: 1,
            max_depth: MAX_YAML_DEPTH,
            max_nodes: MAX_YAML_NODES,
            max_anchors: 0,
            max_aliases: 0,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        no_schema: true,
        strict_booleans: true,
        strict_indentation: true,
        reject_unsupported_tags: true,
        reject_tagged_field_names: true,
        with_snippet: false,
    };
    // Parser diagnostics may include source text or unrecognized field names.
    serde_saphyr::from_str_with_options(input, options)
        .map_err(|_| invalid(format!("{source} contains invalid YAML or fields")))
}

pub(crate) fn untagged<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    let Tagged(value, tag) = Tagged::deserialize(deserializer)?;
    if tag.is_some() {
        return Err(de::Error::custom("configuration values must be untagged"));
    }
    Ok(value)
}

pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    // Missing fields use the defaults. Present fields must have the declared type.
    untagged(deserializer).map(Some)
}

fn invalid(message: impl Into<String>) -> HiveError {
    HiveError::new(ErrorCode::InvalidConfig, message)
}

#[cfg(unix)]
mod filesystem {
    use std::ffi::{CString, OsStr};
    use std::fs::{self, File, OpenOptions};
    use std::io::{Error, ErrorKind, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    use std::path::{Component, Path, PathBuf};

    use super::{MAX_FILE_BYTES, invalid};
    use crate::error::{ErrorCode, HiveError};

    pub(crate) fn read_regular(path: &Path) -> Result<Option<Vec<u8>>, HiveError> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(read_error(error)),
        };
        if !metadata.is_file() {
            return Err(invalid("Configuration source must be a regular file"));
        }

        // Recheck the final path while opening in case the initial file was replaced.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(read_error)?;
        read_file(file, MAX_FILE_BYTES).map(Some)
    }

    fn open_scoped_file(
        directory: &File,
        name: &OsStr,
        directories: &[&OsStr],
    ) -> Result<Option<File>, HiveError> {
        let Some((first, rest)) = directories.split_first() else {
            return open_child(directory, name, libc::O_NONBLOCK);
        };
        let Some(parent) = open_scoped_directory(directory, first, rest)? else {
            return Ok(None);
        };
        open_child(&parent, name, libc::O_NONBLOCK)
    }

    pub(crate) fn open_scoped_directory(
        directory: &impl AsRawFd,
        first: &OsStr,
        rest: &[&OsStr],
    ) -> Result<Option<File>, HiveError> {
        // Open each child relative to the descriptor so replacing a path component
        // cannot redirect a subsequent open through a symlink.
        let Some(mut current) = open_child(directory, first, libc::O_DIRECTORY)? else {
            return Ok(None);
        };
        for component in rest {
            let Some(child) = open_child(&current, component, libc::O_DIRECTORY)? else {
                return Ok(None);
            };
            current = child;
        }
        Ok(Some(current))
    }

    pub(crate) struct ScopedDirectory {
        file: File,
        pub(crate) path: PathBuf,
    }

    impl AsRawFd for ScopedDirectory {
        fn as_raw_fd(&self) -> std::os::fd::RawFd {
            self.file.as_raw_fd()
        }
    }

    impl ScopedDirectory {
        pub(crate) fn directory_file(&self) -> &File {
            &self.file
        }

        pub(crate) fn open_absolute(path: &Path) -> Result<Self, HiveError> {
            let mut components = path.components();
            if components.next() != Some(Component::RootDir) {
                return Err(invalid("Workspace root must be absolute"));
            }
            let mut resolved = PathBuf::from("/");
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY)
                .open(&resolved)
                .map_err(read_error)?;
            let mut ancestors = Vec::new();
            // Open each component before processing any following ".." so
            // missing directories and symlinks cannot be hidden by normalization.
            for component in components {
                match component {
                    Component::CurDir => {}
                    Component::Normal(name) => {
                        let child =
                            open_child(&file, name, libc::O_DIRECTORY)?.ok_or_else(|| {
                                HiveError::new(
                                    ErrorCode::NotFound,
                                    "Workspace directory does not exist",
                                )
                            })?;
                        ancestors.push(std::mem::replace(&mut file, child));
                        resolved.push(name);
                    }
                    Component::ParentDir => {
                        // A directory moved after open may have a different OS
                        // parent. Return to the ancestor we already traversed.
                        if let Some(parent) = ancestors.pop() {
                            file = parent;
                            resolved.pop();
                        }
                    }
                    _ => return Err(invalid("Workspace root has an invalid path component")),
                }
            }
            Ok(Self {
                file,
                path: resolved,
            })
        }

        pub(crate) fn open_child_directory(&self, name: &OsStr) -> Result<Option<Self>, HiveError> {
            Ok(
                open_child(&self.file, name, libc::O_DIRECTORY)?.map(|file| Self {
                    file,
                    path: self.path.join(name),
                }),
            )
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn require_child_directory(&self, name: &OsStr) -> Result<Self, HiveError> {
            self.open_child_directory(name)?.ok_or_else(|| {
                HiveError::new(
                    ErrorCode::NotFound,
                    "A required scoped directory is missing",
                )
            })
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn verify_git_objects(&self) -> Result<(), HiveError> {
            // Git stores objects in loose-object fanout directories and pack files.
            // Its info directory may also have a split commit-graph chain.
            self.check_object_entries(0)
        }

        #[cfg(target_os = "linux")]
        fn check_object_entries(&self, depth: usize) -> Result<(), HiveError> {
            use rustix::fs::{AtFlags, Dir, FileType, statat};

            let unsafe_store =
                || invalid("The assets Git object store must use local regular files");
            if depth > 2 {
                return Err(unsafe_store());
            }
            let entries = Dir::read_from(&self.file).map_err(|_| unsafe_store())?;
            for entry in entries {
                let entry = entry.map_err(|_| unsafe_store())?;
                let name = entry.file_name();
                match name.to_bytes() {
                    b"." | b".." => continue,
                    b"alternates" | b"http-alternates" => return Err(unsafe_store()),
                    _ => {}
                }
                let metadata = statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|_| unsafe_store())?;
                match FileType::from_raw_mode(metadata.st_mode) {
                    FileType::RegularFile => {}
                    FileType::Directory => self
                        .require_child_directory(OsStr::from_bytes(name.to_bytes()))?
                        .check_object_entries(depth + 1)?,
                    _ => return Err(unsafe_store()),
                }
            }
            Ok(())
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn same_directory(&self, other: &Self) -> Result<bool, HiveError> {
            Ok(Self::same_inode(
                &self.file.metadata().map_err(read_error)?,
                &other.file.metadata().map_err(read_error)?,
            ))
        }

        #[cfg(target_os = "linux")]
        fn same_inode(first: &fs::Metadata, second: &fs::Metadata) -> bool {
            use std::os::unix::fs::MetadataExt;
            first.dev() == second.dev() && first.ino() == second.ino()
        }

        /// The caller must keep this directory open until the command is spawned.
        #[cfg(target_os = "linux")]
        pub(crate) unsafe fn inherit_directory(
            &self,
            command: &mut std::process::Command,
        ) -> Result<PathBuf, HiveError> {
            use std::os::unix::process::CommandExt;

            let fd = self.file.as_raw_fd();
            let path = PathBuf::from(format!("/proc/self/fd/{fd}"));
            let metadata = self.file.metadata().map_err(read_error)?;
            if !fs::metadata(&path).is_ok_and(|linked| Self::same_inode(&metadata, &linked)) {
                return Err(HiveError::new(
                    ErrorCode::NotImplemented,
                    "Soul inspection requires access to Linux /proc/self/fd.",
                ));
            }
            // SAFETY: The caller keeps the descriptor alive. fcntl changes only
            // the child descriptor so it remains available after exec.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                        return Err(Error::last_os_error());
                    }
                    Ok(())
                });
            }
            Ok(path)
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn handle(&self) -> &File {
            &self.file
        }

        pub(crate) fn contains(&self, name: &std::ffi::CStr) -> Result<bool, HiveError> {
            Ok(scoped_metadata(&self.file, name)?.is_some())
        }

        pub(crate) fn read(&self, name: &OsStr) -> Result<Option<Vec<u8>>, HiveError> {
            open_child(&self.file, name, libc::O_NONBLOCK)?
                .map(|file| read_file(file, MAX_FILE_BYTES))
                .transpose()
        }

        pub(crate) fn try_lock_shared(&self) -> Result<(), HiveError> {
            // SAFETY: The candidate retains its directory descriptor.
            if unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
                return Ok(());
            }
            let error = Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                return Err(HiveError::new(
                    ErrorCode::ConcurrentChange,
                    "Workspace initialization is still being verified.",
                ));
            }
            Err(read_error(error))
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        pub(crate) fn open_directory(
            &self,
            components: &[&OsStr],
        ) -> Result<Option<File>, HiveError> {
            let Some((first, rest)) = components.split_first() else {
                return Ok(None);
            };
            open_scoped_directory(&self.file, first, rest)
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        pub(crate) fn file_identity(&self) -> Result<(u64, u64), HiveError> {
            use std::os::unix::fs::MetadataExt;
            let info = self.file.metadata().map_err(read_error)?;
            Ok((info.dev(), info.ino()))
        }

        pub(crate) fn read_bounded(
            &self,
            components: &[&OsStr],
            limit: usize,
        ) -> Result<Option<Vec<u8>>, HiveError> {
            let (name, directories) = components
                .split_last()
                .ok_or_else(|| invalid("Scoped source requires a file path"))?;
            open_scoped_file(&self.file, name, directories)?
                .map(|file| read_file(file, limit))
                .transpose()
        }

        #[cfg(any(target_os = "linux", target_os = "macos"))]
        pub(crate) fn open_regular(&self, name: &OsStr) -> Result<Option<File>, HiveError> {
            open_regular_child(&self.file, name)
        }
    }

    pub(crate) fn has_nonempty_regular(
        directory: &File,
        name: &std::ffi::CStr,
    ) -> Result<bool, HiveError> {
        Ok(scoped_metadata(directory, name)?.is_some_and(|metadata| {
            metadata.st_mode & libc::S_IFMT == libc::S_IFREG && metadata.st_size > 0
        }))
    }

    fn scoped_metadata(
        directory: &File,
        name: &std::ffi::CStr,
    ) -> Result<Option<libc::stat>, HiveError> {
        let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The directory descriptor, name, and output buffer are valid.
        let result = unsafe {
            libc::fstatat(
                directory.as_raw_fd(),
                name.as_ptr(),
                metadata.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result == 0 {
            // SAFETY: fstatat initialized the structure.
            return Ok(Some(unsafe { metadata.assume_init() }));
        }
        let error = Error::last_os_error();
        if error.kind() == ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(read_error(error))
        }
    }

    fn open_child(
        directory: &impl AsRawFd,
        name: &OsStr,
        flags: libc::c_int,
    ) -> Result<Option<File>, HiveError> {
        let name = child_name(name)?;
        // SAFETY: The descriptor and NUL-terminated component remain valid for this call.
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if descriptor == -1 {
            let error = Error::last_os_error();
            return if error.kind() == ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(read_error(error))
            };
        }
        // SAFETY: openat returned a newly owned descriptor.
        Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
    }

    fn child_name(name: &OsStr) -> Result<CString, HiveError> {
        if name.is_empty()
            || matches!(name.as_bytes(), b"." | b"..")
            || name.as_bytes().contains(&b'/')
        {
            return Err(invalid("Scoped source has an invalid path component"));
        }
        CString::new(name.as_bytes())
            .map_err(|_| invalid("Configuration source has an invalid path component"))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn open_regular_child(
        directory: &File,
        name: &OsStr,
    ) -> Result<Option<File>, HiveError> {
        let c_name = child_name(name)?;
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: The anchored descriptor, name and output buffer are valid.
        let result = unsafe {
            libc::fstatat(
                directory.as_raw_fd(),
                c_name.as_ptr(),
                info.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            let error = Error::last_os_error();
            return if error.kind() == ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(read_error(error))
            };
        }
        // SAFETY: fstatat succeeded and initialized the metadata.
        if unsafe { info.assume_init() }.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(invalid("Scoped source must be a regular file"));
        }
        let file = open_child(directory, name, libc::O_NONBLOCK)?;
        if let Some(file) = &file
            && !file.metadata().map_err(read_error)?.is_file()
        {
            return Err(invalid("Scoped source must be a regular file"));
        }
        Ok(file)
    }

    fn read_file(file: File, limit: usize) -> Result<Vec<u8>, HiveError> {
        if !file.metadata().map_err(read_error)?.is_file() {
            return Err(invalid("Configuration source must be a regular file"));
        }

        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        if bytes.len() > limit {
            return Err(invalid(if limit == MAX_FILE_BYTES {
                "Configuration source exceeds the 64 KiB size limit"
            } else {
                "Scoped source exceeds its size limit"
            }));
        }
        Ok(bytes)
    }

    fn read_error(error: Error) -> HiveError {
        if error.kind() == ErrorKind::NotADirectory || error.raw_os_error() == Some(libc::ELOOP) {
            return invalid("Configuration source must be a regular file within its directory");
        }
        HiveError::new(ErrorCode::IoError, "Could not read configuration source")
    }
}
