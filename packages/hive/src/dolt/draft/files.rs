//! The file name is a local convenience. Identity and review follow the
//! request UUID. No successful or failed operation rewrites an editor's file.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;

use rustix::fs::Dir;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::draft::Record;
use crate::config_file::ScopedDirectory;
use crate::dolt::{
    artifact::ScopeKind,
    context_resolve::observe_time,
    is_uuid, is_uuid_v7,
    receipt_history::valid_sha256,
    records::{is_artifact_kind, is_issue_type},
    writes::{digest, invalid, new_uuid_v7, valid_revision, valid_title},
};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config::publication::{self, Failure};

const MAX_BYTES: usize = 768 * 1024;
pub(super) const MAX_FILES: usize = 64;
const MAX_SCAN_BYTES: usize = 8 * 1024 * 1024;

impl Record {
    fn folder(self) -> &'static str {
        match self {
            Self::Issue => "issues",
            Self::Artifact => "artifacts",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Relation {
    Area,
    #[serde(rename = "task", alias = "issue")]
    Issue,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Link {
    #[serde(rename = "type")]
    pub relation: Relation,
    pub id: String,
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_index: Option<u16>,
}

impl Link {
    pub fn target(&self) -> (ScopeKind, &str) {
        (
            match self.relation {
                Relation::Issue => ScopeKind::Issue,
                Relation::Area => ScopeKind::Area,
            },
            &self.id,
        )
    }

    pub fn parse(value: &str) -> Result<Self, HiveError> {
        let (relation, id) = match value.split_once(':') {
            Some(("area", id)) if is_uuid_v7(id) => (Relation::Area, id),
            Some(("task", id)) if is_uuid_v7(id) => (Relation::Issue, id),
            _ => {
                return Err(invalid(
                    "Use area:UUID or task:UUID with one exact lowercase UUIDv7.",
                ));
            }
        };
        Ok(Self {
            relation,
            id: id.to_owned(),
            revision: None,
            name: None,
            document_index: None,
        })
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Base {
    pub id: String,
    pub revision: String,
    kind: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub link: Option<Link>,
    title_sha256: String,
    body_sha256: String,
    acceptance_sha256: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    version: u8,
    pub request_id: String,
    pub workspace_id: String,
    pub record: Record,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<crate::task_schema::TaskSchema>,
    pub area_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub base: Option<Base>,
    pub kind: String,
    pub title: String,
    pub acceptance_criteria: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub link: Option<Link>,
}

pub(super) struct Draft {
    pub header: Header,
    pub body: String,
}

fn hash(text: &str) -> String {
    digest(text.as_bytes())
}

impl Draft {
    pub fn new(
        record: Record,
        workspace: &str,
        area: &str,
        kind: &str,
        title: &str,
        link: Option<Link>,
    ) -> Result<Self, HiveError> {
        Ok(Self {
            header: Header {
                version: 2,
                schema: None,
                request_id: new_uuid_v7(observe_time()?)?,
                workspace_id: workspace.to_owned(),
                record,
                area_id: (record == Record::Issue).then(|| area.to_owned()),
                base: None,
                kind: kind.to_owned(),
                title: title.to_owned(),
                acceptance_criteria: None,
                link,
            },
            body: String::new(),
        })
    }

    pub fn bind(&mut self, id: &str, revision: String) {
        let h = &mut self.header;
        h.base = Some(Base {
            id: id.to_owned(),
            revision,
            kind: h.kind.clone(),
            link: h.link.clone(),
            title_sha256: hash(&h.title),
            body_sha256: hash(&self.body),
            acceptance_sha256: h.acceptance_criteria.as_deref().map(hash),
        });
    }

    pub fn changes(&self) -> Vec<&'static str> {
        let h = &self.header;
        let mut fields = vec![];
        if let Some(base) = &h.base {
            if hash(&h.title) != base.title_sha256 {
                fields.push("title");
            }
            if hash(&self.body) != base.body_sha256 {
                fields.push("body");
            }
            if h.acceptance_criteria.as_deref().map(hash) != base.acceptance_sha256 {
                fields.push("acceptance_criteria");
            }
        } else {
            fields.push("create");
        }
        if self.adds_link() {
            fields.push("link");
        }
        fields
    }

    pub fn adds_link(&self) -> bool {
        self.header.link.is_some()
            && self
                .header
                .base
                .as_ref()
                .is_none_or(|base| base.link.is_none())
    }

    pub fn validate(&self, workspace: &str, area: &str) -> Result<(), HiveError> {
        let h = &self.header;
        if h.workspace_id != workspace
            || h.area_id.as_deref().is_some_and(|id| id != area)
            || h.link
                .as_ref()
                .is_some_and(|link| link.relation == Relation::Area && link.id != area)
        {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "Draft and selected workspace or Area disagree.",
            ));
        }
        let issue = h.record == Record::Issue;
        if (h.version == 2 && issue && h.base.is_none()) != h.schema.is_some() {
            return Err(invalid(
                "Only a new Task draft must include an effective schema.",
            ));
        }
        if !matches!(h.version, 1 | 2)
            || !is_uuid(&h.request_id)
            || !valid_title(&h.title)
            || self.body.contains('\0')
            || issue != h.area_id.is_some()
            || (issue && (!is_issue_type(&h.kind) || h.link.is_some()))
            || (!issue && (!is_artifact_kind(&h.kind) || h.acceptance_criteria.is_some()))
            || h.acceptance_criteria.as_ref().is_some_and(|text| {
                text.contains('\0') || !crate::dolt::issue::update::valid_text(text)
            })
        {
            return Err(invalid(
                "Invalid draft metadata, kind, content or unsupported field for this record.",
            ));
        }
        if let Some(base) = &h.base
            && (!is_uuid_v7(&base.id)
                || !valid_revision(&base.revision)
                || base.kind != h.kind
                || !valid_sha256(&base.title_sha256)
                || !valid_sha256(&base.body_sha256)
                || base
                    .acceptance_sha256
                    .as_deref()
                    .is_some_and(|hash| !valid_sha256(hash) || h.acceptance_criteria.is_none())
                || (!issue && hash(&h.title) != base.title_sha256)
                || (base.link.is_some() && base.link != h.link))
        {
            return Err(invalid(
                "Invalid edit base or unsupported change to kind, Artifact title, link or acceptance criteria.",
            ));
        }
        if let Some(link) = &h.link
            && (!is_uuid_v7(&link.id)
                || link.name.is_some() != link.document_index.is_some()
                || (link.name.is_some() && (link.relation != Relation::Issue || h.base.is_some()))
                || link.revision.is_some() != self.adds_link()
                || link.revision.as_deref().is_some_and(|r| !valid_revision(r)))
        {
            return Err(invalid(
                "A new Artifact link requires an exact target UUIDv7 and revision. Existing links must stay unchanged.",
            ));
        }
        if self.body.len() > if issue { 256 * 1024 } else { 64 * 1024 } {
            return Err(limit());
        }
        Ok(())
    }

    fn encode(&self) -> Result<String, HiveError> {
        let header = serde_json::to_string_pretty(&self.header)
            .map_err(|_| invalid("Cannot encode draft metadata."))?;
        let text = format!("---\n{header}\n---\n{}", self.body);
        if text.len() > MAX_BYTES {
            return Err(limit());
        }
        Ok(text)
    }

    fn parse(bytes: &[u8], record: Record) -> Result<Self, HiveError> {
        let malformed = || {
            invalid(
                "Expected strict JSON front matter between --- lines and a UTF-8 Markdown body.",
            )
        };
        let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
        let text = text
            .strip_prefix("---\n")
            .or_else(|| text.strip_prefix("---\r\n"))
            .ok_or_else(malformed)?;
        let (header, rest) = text.split_once("\n---").ok_or_else(malformed)?;
        let body = rest
            .strip_prefix('\n')
            .or_else(|| rest.strip_prefix("\r\n"))
            .ok_or_else(malformed)?;
        if !header.trim_start().starts_with('{') {
            return Err(malformed());
        }
        // Decode the original bytes (including duplicate-key checks), then
        // confine legacy aliases to v1. Never accept mixed writable dialects.
        let raw: Value = serde_json::from_str(header).map_err(|_| malformed())?;
        let header: Header = serde_json::from_str(header).map_err(|_| malformed())?;
        let spelling = match header.version {
            1 if raw.get("schema").is_none() => "issue",
            2 => "task",
            _ => return Err(malformed()),
        };
        if (record == Record::Issue && raw["record"] != spelling)
            || [&raw["link"], &raw["base"]["link"]]
                .iter()
                .any(|link| !link.is_null() && link["type"] != "area" && link["type"] != spelling)
            || raw.get("schema").is_some_and(|schema| !schema.is_object())
            || (!raw["base"].is_null() && !raw["base"].is_object())
        {
            return Err(malformed());
        }
        if header.record != record || !is_uuid(&header.request_id) {
            return Err(malformed());
        }
        Ok(Self {
            header,
            body: body.to_owned(),
        })
    }

    pub fn publish(&self, root: &ScopedDirectory) -> Result<Value, HiveError> {
        let h = &self.header;
        let folder = h.record.folder();
        let name = format!("{}.md", h.request_id);
        let text = self.encode()?;
        // Serialize concurrent publishers on the same inode as config setup.
        let current = ScopedDirectory::open_absolute(&root.path)?;
        if !root.same_directory(&current)? {
            return Err(HiveError::new(
                ErrorCode::ConcurrentChange,
                "The work root changed during draft creation.",
            ));
        }
        current.handle().try_lock().map_err(|_| {
            HiveError::new(ErrorCode::LockBusy, "Work root busy. Retry draft creation.")
        })?;
        let store = DraftStore::select(&current)?;
        scan_with_reservation(&store, Some((folder, text.len())))?;
        store.publish(folder, &name, text.as_bytes(), File::sync_all)?;
        Ok(
            json!({"request_id":h.request_id,"path":store.path(folder, &name),"record":h.record,
            "id":h.base.as_ref().map(|base| &base.id),"base_revision":h.base.as_ref().map(|base| &base.revision)}),
        )
    }
}

fn limit() -> HiveError {
    HiveError::new(
        ErrorCode::ContextLimit,
        "Check draft size limits and move completed files out of the draft directories before retrying (64 files, 8 MiB total).",
    )
}

fn unavailable() -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        "Could not read the local draft directory or regular file.",
    )
}

pub(super) struct Entry {
    pub path: String,
    pub draft: Result<Draft, HiveError>,
}

fn read(
    directory: &ScopedDirectory,
    name: &str,
    record: Record,
    total: &mut usize,
) -> Result<Draft, HiveError> {
    let file = directory
        .open_regular(OsStr::new(name))?
        .ok_or_else(unavailable)?;
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if metadata.nlink() != 1 {
        return Err(invalid("A draft must be a single regular file."));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    *total += bytes.len();
    if bytes.len() > MAX_BYTES {
        return Err(limit());
    }
    Draft::parse(&bytes, record)
}

enum DraftStore<'a> {
    Worktree(&'a ScopedDirectory),
    Development { base: ScopedDirectory, key: String },
}

impl<'a> DraftStore<'a> {
    fn select(root: &'a ScopedDirectory) -> Result<Self, HiveError> {
        if !crate::local_path::development() {
            return Ok(Self::Worktree(root));
        }
        let data = crate::workspace::config::xdg_root(
            "XDG_DATA_HOME",
            crate::local_path::absolute_env("HOME").as_deref(),
            ".local/share",
        )?;
        let base = ScopedDirectory::open_absolute(&data)?;
        crate::local_path::json_path(&base.path)?;
        Ok(Self::Development {
            base,
            key: hash(crate::local_path::json_path(&root.path)?),
        })
    }

    fn base(&self) -> &ScopedDirectory {
        match self {
            Self::Worktree(root) => root,
            Self::Development { base, .. } => base,
        }
    }

    fn directories(&self) -> [&str; 2] {
        match self {
            Self::Worktree(_) => [".local", "hive"],
            Self::Development { key, .. } => ["drafts", key],
        }
    }

    fn publish(
        &self,
        folder: &str,
        name: &str,
        data: &[u8],
        mut sync: impl FnMut(&File) -> io::Result<()>,
    ) -> Result<(), HiveError> {
        let ensure = |parent: &ScopedDirectory, name: &str| {
            publication::ensure_directory(parent, OsStr::new(name)).map_err(draft_error)
        };
        let [first, second] = self.directories();
        let outer = ensure(self.base(), first)?;
        let inner = ensure(&outer, second)?;
        let directory = ensure(&inner, folder)?;
        publication::install(&directory, OsStr::new(name), data, || Ok(()), &mut sync)
            .map_err(draft_error)?;
        for parent in [&directory, &inner, &outer, self.base()] {
            sync(parent.directory_file()).map_err(|_| {
                HiveError::new(
                    ErrorCode::UnknownWriteOutcome,
                    "The draft may have been saved. Inspect draft status before retrying.",
                )
            })?;
        }
        Ok(())
    }

    fn path(&self, folder: &str, name: &str) -> String {
        let [first, second] = self.directories();
        let relative = format!("{first}/{second}/{folder}/{name}");
        match self {
            Self::Worktree(_) => relative,
            Self::Development { base, .. } => base.path.join(relative).display().to_string(),
        }
    }
}

fn draft_error(failure: Failure) -> HiveError {
    match failure {
        Failure::Io(_) => HiveError::new(ErrorCode::IoError, "Could not save the local draft."),
        Failure::UnsafeDirectory => HiveError::new(
            ErrorCode::InvalidConfig,
            "The draft directory must be owned by the caller and protected from other users' writes.",
        ),
        Failure::DirectoryChanged => HiveError::new(
            ErrorCode::ConcurrentChange,
            "The draft directory changed during draft creation.",
        ),
        Failure::AlreadyExists => HiveError::new(
            ErrorCode::AlreadyExists,
            "The draft destination already exists. The existing file is preserved.",
        ),
        Failure::Inspection(error) => error,
    }
}

pub(super) fn scan(root: &ScopedDirectory) -> Result<Vec<Entry>, HiveError> {
    scan_with_reservation(&DraftStore::select(root)?, None)
}

fn scan_with_reservation(
    store: &DraftStore<'_>,
    reserved: Option<(&str, usize)>,
) -> Result<Vec<Entry>, HiveError> {
    let mut files = Vec::new();
    let mut total = reserved.map_or(0, |(_, size)| size);
    let [first, second] = store.directories();
    let Some(local) = store.base().open_child_directory(OsStr::new(first))? else {
        return Ok(files);
    };
    let Some(hive) = local.open_child_directory(OsStr::new(second))? else {
        return Ok(files);
    };
    for record in [Record::Issue, Record::Artifact] {
        let folder = record.folder();
        let Some(dir) = hive.open_child_directory(OsStr::new(folder))? else {
            continue;
        };
        for (index, entry) in Dir::read_from(dir.handle())
            .map_err(|_| unavailable())?
            .enumerate()
        {
            if index + usize::from(reserved.is_some_and(|(name, _)| name == folder)) >= 4096 {
                return Err(limit());
            }
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name().to_str().map_err(|_| unavailable())?;
            if !name.ends_with(".md") {
                continue;
            }
            if files.len() + usize::from(reserved.is_some()) >= MAX_FILES {
                return Err(limit());
            }
            let draft = read(&dir, name, record, &mut total);
            if total > MAX_SCAN_BYTES {
                return Err(limit());
            }
            files.push(Entry {
                path: store.path(folder, name),
                draft,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    const AREA: &str = "01900000-0000-7000-8000-000000000001";
    const WORKSPACE: &str = "01900000-0000-7000-8000-000000000002";

    fn issue() -> Draft {
        Draft::new(Record::Issue, WORKSPACE, AREA, "task", "Synthetic", None).unwrap()
    }

    #[test]
    fn strict_header_keeps_markdown_bytes_and_excludes_workflow_fields() {
        let body = "first\r\n---\nλ\n";
        let mut draft = issue();
        draft.body = body.into();
        let data = draft.encode().unwrap();
        for sample in [
            data.clone(),
            data.replace("---\n{", "---\r\n{")
                .replace("}\n---\n", "}\r\n---\r\n"),
        ] {
            assert_eq!(
                Draft::parse(sample.as_bytes(), Record::Issue).unwrap().body,
                body
            );
        }
        for field in [
            "version",
            "claim",
            "status",
            "decision",
            "directive",
            "request_id",
        ] {
            let invalid = data.replacen('{', &format!("{{\"{field}\":1,"), 1);
            assert!(Draft::parse(invalid.as_bytes(), Record::Issue).is_err());
        }
        assert!(Draft::parse(data.as_bytes(), Record::Artifact).is_err());
        assert!(Draft::parse(&[0xff], Record::Issue).is_err());
        assert!(draft.validate(WORKSPACE, WORKSPACE).is_err());
        assert!(draft.validate(AREA, AREA).is_err());
        draft.header.link = Some(Link::parse(&format!("area:{AREA}")).unwrap());
        assert!(draft.validate(WORKSPACE, AREA).is_err());
        for prefix in ["project", "resource", "directive", "claim", "unknown"] {
            assert!(Link::parse(&format!("{prefix}:{AREA}")).is_err());
        }
    }

    #[test]
    fn draft_versions_do_not_mix_legacy_and_public_task_links() {
        let link = Link::parse(&format!("task:{AREA}")).unwrap();
        assert!(Link::parse(&format!("issue:{AREA}")).is_err());
        let draft = Draft::new(
            Record::Artifact,
            WORKSPACE,
            AREA,
            "report",
            "Synthetic",
            Some(link),
        )
        .unwrap();
        let new = draft.encode().unwrap();
        let old = new.replace(r#""version": 2"#, r#""version": 1"#);
        let parse = |text: &str| Draft::parse(text.as_bytes(), Record::Artifact);
        assert!(parse(&new).is_ok());
        assert!(parse(&old).is_err());
        assert!(parse(&new.replace("task", "issue")).is_err());
        assert!(parse(&old.replace("task", "issue")).is_ok());
    }

    #[test]
    fn draft_sync_failures_report_whether_the_name_is_visible() {
        for failed in 0..=4 {
            let dir = tempfile::tempdir().unwrap();
            let root = ScopedDirectory::open_absolute(dir.path()).unwrap();
            let store = DraftStore::Worktree(&root);
            let mut synced = 0;
            let error = store
                .publish("issues", "example.md", b"draft", |file| {
                    assert_eq!(file.metadata()?.is_file(), synced == 0);
                    if synced == failed {
                        return Err(io::Error::other("injected sync failure"));
                    }
                    synced += 1;
                    file.sync_all()
                })
                .unwrap_err();
            let folder = dir.path().join(".local/hive/issues");
            assert!(error.to_string().contains("draft"));
            assert!(!error.to_string().contains("settings"));
            if failed == 0 {
                assert!(matches!(error.code, ErrorCode::IoError));
                assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
            } else {
                assert!(matches!(error.code, ErrorCode::UnknownWriteOutcome));
                assert!(error.to_string().contains("draft status"));
                assert_eq!(fs::read(folder.join("example.md")).unwrap(), b"draft");
            }
        }
    }

    #[test]
    fn publication_preserves_old_files_and_reserves_scan_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let root = ScopedDirectory::open_absolute(dir.path()).unwrap();
        let draft = issue();
        draft.publish(&root).unwrap();
        assert!(matches!(
            draft.publish(&root).unwrap_err().code,
            ErrorCode::AlreadyExists
        ));
        let folder = dir.path().join(".local/hive/issues");
        for index in 1..MAX_FILES {
            fs::write(folder.join(format!("{index}.md")), b"not a draft").unwrap();
        }
        assert!(matches!(
            issue().publish(&root).unwrap_err().code,
            ErrorCode::ContextLimit
        ));
        assert_eq!(scan(&root).unwrap().len(), MAX_FILES);
    }

    #[test]
    fn never_follow_aliased_files_or_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = ScopedDirectory::open_absolute(dir.path()).unwrap();
        let folder = dir.path().join(".local/hive/issues");
        fs::create_dir_all(&folder).unwrap();
        let other = dir.path().join("other");
        fs::write(&other, issue().encode().unwrap()).unwrap();
        symlink(&other, folder.join("soft.md")).unwrap();
        fs::hard_link(&other, folder.join("hard.md")).unwrap();
        let entries = scan(&root).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.draft.is_err()));
        symlink(&folder, dir.path().join(".local/hive/artifacts")).unwrap();
        assert!(scan(&root).is_err());
    }
}
