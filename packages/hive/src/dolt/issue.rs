pub(crate) mod create;
pub(crate) mod dependency;
pub(super) mod list;
pub(crate) mod note;
pub(crate) mod parent;
pub(super) mod readiness;
#[cfg(target_os = "linux")]
pub(super) mod relation;
pub(crate) mod transition;
pub(crate) mod update;

pub(crate) use list::{IssueView, list};

use serde::Serialize;
use serde_json::json;

use super::artifact::named;
use crate::error::{ErrorCode, HiveError};
use crate::task_schema::TaskSchema;

use super::records::{Diagnostics, IssueStatus, is_issue_type};
use super::{DoltFailure, DoltSuccess, IssueShowArgs, ReadSource, Snapshot, is_uuid_v7};

const RELATION_REF_LIMIT: usize = 25;
pub(super) const MAX_INLINE_BYTES: usize = 65_536;
const MAX_RESPONSE_BYTES: usize = 524_288;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum IssueSelector {
    Uuid(String),
    Number(u64),
}

type IssueMetaRow = (
    String,
    u64,
    String,
    Option<String>,
    String,
    String,
    Option<i8>,
    String,
    String,
    String,
    u64,
    u8,
);

type IssueTextRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

#[derive(Serialize)]
pub(super) struct IssueDetail {
    pub(super) id: String,
    number: u64,
    pub(super) area_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parent_id: Option<String>,
    pub(super) title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) acceptance_criteria: Option<String>,
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    priority: Option<i8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hold_reason: Option<String>,
    pub(super) revision: String,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    closed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    closed_by_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolution_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<TaskSchema>,
    #[serde(skip_serializing_if = "Option::is_none")]
    documents: Option<Vec<named::Document>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    next_steps: Vec<&'static str>,
}

impl IssueDetail {
    // Only full reads include the selected definition. Draft edits and
    // handoff discovery need neither its contents nor its context budget.
    pub(super) fn load_schema(
        &mut self,
        snapshot: &mut Snapshot,
        area: Option<&str>,
        project: Option<&str>,
    ) -> Result<usize, HiveError> {
        let bytes = self.load_documents(snapshot, area, project)?;
        // Static guidance counts toward the serialized envelope, not the
        // inline budget for the selected record bodies.
        self.next_steps = crate::task_resume::next_steps(
            &self.status,
            &self.kind,
            self.schema.is_some(),
            self.documents.is_some(),
        );
        Ok(bytes)
    }

    fn load_documents(
        &mut self,
        snapshot: &mut Snapshot,
        area: Option<&str>,
        project: Option<&str>,
    ) -> Result<usize, HiveError> {
        if snapshot.storage_schema_version < super::TASK_SCHEMA_VERSION {
            return Ok(0);
        }
        let head = snapshot.commit.clone();
        let Some((schema, bytes)) = named::schema(snapshot, &head, &self.id)? else {
            return Ok(0);
        };
        self.documents = named::documents(snapshot, &self.id, &schema, area, project)?;
        self.schema = Some(schema);
        let document_bytes = self
            .documents
            .as_ref()
            .map_or(0, |items| json!(items).to_string().len());
        Ok(bytes + document_bytes)
    }

    pub(super) fn inline_bytes(&self) -> usize {
        [
            Some(self.title.as_str()),
            self.body.as_deref(),
            self.acceptance_criteria.as_deref(),
            self.hold_reason.as_deref(),
            self.resolution_note.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::len)
        .sum()
    }

    #[cfg(any(test, target_os = "linux"))]
    pub(super) fn omit_closure_author(&mut self) {
        self.closed_by_ref = None;
    }
}

/// An Issue selected at the caller's committed snapshot, before its body is read.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug)]
pub(super) struct SelectedIssue {
    meta: IssueMetaRow,
}

#[cfg(any(test, target_os = "linux"))]
impl SelectedIssue {
    pub(super) fn read(snapshot: &mut Snapshot, selector: &str) -> Result<Self, HiveError> {
        let meta = load_issue_meta(snapshot, &parse_selector(selector)?)?;
        if !is_uuid_v7(&meta.0) || !is_uuid_v7(&meta.2) {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The selected Task has an invalid ID or owning Area.",
            ));
        }
        Ok(Self { meta })
    }

    pub(super) fn id(&self) -> &str {
        &self.meta.0
    }

    pub(super) fn area_id(&self) -> &str {
        &self.meta.2
    }

    pub(super) fn parent_id(&self) -> Option<&str> {
        self.meta.3.as_deref()
    }

    pub(super) fn read_context_detail(
        &self,
        snapshot: &mut Snapshot,
        byte_limit: usize,
    ) -> Result<IssueDetail, HiveError> {
        load_issue_detail(snapshot, self.meta.clone(), byte_limit)
    }

    /// Validate the selected Issue and return whether it has a current Claim.
    pub(super) fn validate_context(&self, snapshot: &mut Snapshot) -> Result<bool, HiveError> {
        let mut diagnostics = Diagnostics::default();
        let claimed = validate_issue_and_claim(snapshot, &self.meta, &mut diagnostics)?.is_some();
        let revision = &self.meta.7;
        if !diagnostics.items.is_empty() || revision.trim().is_empty() {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The selected Task or its current Claim is invalid.",
            ));
        }
        Ok(claimed)
    }
}

#[derive(Serialize)]
struct BoundedIds {
    items: Vec<String>,
    truncated: bool,
}

#[derive(Serialize)]
struct IssueShowData {
    #[serde(rename = "task")]
    issue: IssueDetail,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim_id: Option<String>,
    children: BoundedIds,
    prerequisites: BoundedIds,
    dependents: BoundedIds,
    projects: BoundedIds,
    labels: BoundedIds,
    resources: BoundedIds,
    artifacts: BoundedIds,
    updates: BoundedIds,
}

impl IssueShowData {
    fn into_response(self) -> Result<serde_json::Value, HiveError> {
        serde_json::to_value(self).map_err(|_| {
            HiveError::new(
                ErrorCode::InternalError,
                "Failed to build Task response value.",
            )
        })
    }
}

pub(crate) fn show(args: &IssueShowArgs) -> Result<DoltSuccess, Box<DoltFailure>> {
    show_selected(args, ReadSource::Explicit(&args.target))
}

pub(super) fn show_selected(
    args: &IssueShowArgs,
    source: ReadSource<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let selector = parse_selector(&args.issue).map_err(DoltFailure::without_context)?;
    source.read(|snapshot, workspace_id| {
        let context = json!({
            "workspace_id": workspace_id,
            "db_commit": snapshot.commit,
            "scope": "task",
        });

        match show_in_snapshot(snapshot, &selector).and_then(IssueShowData::into_response) {
            Ok(data) => Ok(DoltSuccess { context, data }),
            Err(error) => Err(DoltFailure::with_context(context, error)),
        }
    })
}

/// Only the fields needed to bind a progress summary to a committed Issue.
#[cfg(target_os = "linux")]
pub(crate) struct IssueRevision {
    pub(crate) id: String,
    pub(crate) revision: String,
    pub(crate) status: String,
    pub(crate) commit: String,
}

#[cfg(target_os = "linux")]
pub(super) fn read_revision(
    selector: &IssueSelector,
    source: ReadSource<'_>,
) -> Result<IssueRevision, Box<DoltFailure>> {
    source.read(|snapshot, _| {
        revision_in_snapshot(snapshot, selector).map_err(DoltFailure::without_context)
    })
}

#[cfg(target_os = "linux")]
fn revision_in_snapshot(
    snapshot: &mut Snapshot,
    selector: &IssueSelector,
) -> Result<IssueRevision, HiveError> {
    // A summary neither discloses Issue text nor lists related records.
    let meta = load_issue_meta(snapshot, selector)?;
    let mut diagnostics = Diagnostics::default();
    validate_issue_and_claim(snapshot, &meta, &mut diagnostics)?;
    check_diagnostics(diagnostics)?;
    let (id, _, _, _, _, status, _, revision, ..) = meta;
    if revision.trim().is_empty() {
        return Err(HiveError::new(
            ErrorCode::StaleRevision,
            "The selected committed Task revision could not be verified.",
        ));
    }
    Ok(IssueRevision {
        id,
        revision,
        status,
        commit: snapshot.commit.clone(),
    })
}

fn show_in_snapshot(
    snapshot: &mut Snapshot,
    selector: &IssueSelector,
) -> Result<IssueShowData, HiveError> {
    let meta = load_issue_meta(snapshot, selector)?;
    let mut issue = load_issue_detail(snapshot, meta.clone(), MAX_INLINE_BYTES)?;
    issue.load_schema(snapshot, None, None)?;
    let mut diagnostics = Diagnostics::default();
    let claim_id = validate_issue_and_claim(snapshot, &meta, &mut diagnostics)?;
    let children = load_child_ids(snapshot, &issue.id, &mut diagnostics)?;
    let prerequisites = load_relation_ids(
        snapshot,
        "issue_dependencies",
        "prerequisite_id",
        "issue_id",
        "prerequisite_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let dependents = load_relation_ids(
        snapshot,
        "issue_dependencies",
        "issue_id",
        "prerequisite_id",
        "issue_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let projects = load_relation_ids(
        snapshot,
        "project_issues",
        "project_id",
        "issue_id",
        "project_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let labels = load_relation_ids(
        snapshot,
        "issue_labels",
        "label_id",
        "issue_id",
        "label_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let resources = load_relation_ids(
        snapshot,
        "issue_resources",
        "resource_id",
        "issue_id",
        "resource_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let artifacts = load_relation_ids(
        snapshot,
        "artifact_issues",
        "artifact_id",
        "issue_id",
        "artifact_id ASC",
        &issue.id,
        &mut diagnostics,
    )?;
    let updates = load_relation_ids(
        snapshot,
        "issue_updates",
        "id",
        "issue_id",
        "created_at DESC, id ASC",
        &issue.id,
        &mut diagnostics,
    )?;

    check_diagnostics(diagnostics)?;

    let detail = IssueShowData {
        issue,
        claim_id,
        children,
        prerequisites,
        dependents,
        projects,
        labels,
        resources,
        artifacts,
        updates,
    };

    let encoded = serde_json::to_vec(&detail).map_err(|_| {
        HiveError::new(
            ErrorCode::InternalError,
            "Failed to encode Task details as JSON.",
        )
    })?;
    if encoded.len() > MAX_RESPONSE_BYTES {
        return Err(HiveError::new(
            ErrorCode::ContextLimit,
            format!(
                "The selected Task response exceeds the maximum payload size of {MAX_RESPONSE_BYTES} bytes."
            ),
        ));
    }
    Ok(detail)
}

fn load_issue_detail(
    snapshot: &mut Snapshot,
    meta: IssueMetaRow,
    byte_limit: usize,
) -> Result<IssueDetail, HiveError> {
    let (
        id,
        number,
        area_id,
        parent_id,
        kind,
        status,
        priority,
        revision,
        created_at,
        updated_at,
        inline_bytes,
        _,
    ) = meta;

    if inline_bytes > byte_limit as u64 {
        return Err(HiveError::new(
            ErrorCode::ContextLimit,
            format!(
                "The selected Task exceeds the maximum inline detail size of {byte_limit} bytes."
            ),
        ));
    }

    let (title, body, acceptance_criteria, hold_reason, closed_at, closed_by_ref, resolution_note) =
        load_issue_text(snapshot, &id)?;
    let issue = IssueDetail {
        id,
        number,
        area_id,
        parent_id,
        title,
        body,
        acceptance_criteria,
        kind,
        status,
        priority,
        hold_reason,
        revision,
        created_at,
        updated_at,
        closed_at,
        closed_by_ref,
        resolution_note,
        schema: None,
        documents: None,
        next_steps: Vec::new(),
    };

    if issue.inline_bytes() > byte_limit {
        return Err(HiveError::new(
            ErrorCode::ContextLimit,
            format!(
                "The selected Task exceeds the maximum inline detail size of {byte_limit} bytes."
            ),
        ));
    }

    Ok(issue)
}

pub(super) fn parse_selector(value: &str) -> Result<IssueSelector, HiveError> {
    if is_uuid_v7(value) {
        return Ok(IssueSelector::Uuid(value.to_owned()));
    }
    if let Some(digits) = value.strip_prefix('#')
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(number) = digits.parse::<u64>()
        && number > 0
    {
        return Ok(IssueSelector::Number(number));
    }
    Err(HiveError::new(
        ErrorCode::InvalidArgument,
        "Supply a canonical lowercase UUIDv7 or positive decimal #number Task selector.",
    ))
}

fn load_issue_meta(
    snapshot: &mut Snapshot,
    selector: &IssueSelector,
) -> Result<IssueMetaRow, HiveError> {
    let columns = "id, number, area_id, parent_id, type, status, priority, revision, \
        DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ'), \
        DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%s.%fZ'), \
        COALESCE(OCTET_LENGTH(title), 0) + COALESCE(OCTET_LENGTH(body), 0) \
        + COALESCE(OCTET_LENGTH(acceptance_criteria), 0) \
        + COALESCE(OCTET_LENGTH(hold_reason), 0) \
        + COALESCE(OCTET_LENGTH(resolution_note), 0), \
        (closed_at IS NOT NULL) + (closed_by_ref IS NOT NULL) + (resolution_note IS NOT NULL)";
    let mut rows: Vec<IssueMetaRow> = match selector {
        IssueSelector::Uuid(id) => snapshot.exec_rows(
            |commit| format!("SELECT {columns} FROM issues AS OF '{commit}' WHERE id = ? LIMIT 2"),
            (id,),
        )?,
        IssueSelector::Number(number) => snapshot.exec_rows(
            |commit| {
                format!("SELECT {columns} FROM issues AS OF '{commit}' WHERE number = ? LIMIT 2")
            },
            (*number,),
        )?,
    };
    if rows.len() > 1 {
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            "Dolt returned multiple rows for a unique Task selector.",
        ));
    }
    let Some(row) = rows.pop() else {
        return Err(not_found());
    };
    if let IssueSelector::Uuid(expected_id) = selector
        && row.0 != *expected_id
    {
        // Preserve exact lowercase UUIDv7 identity under case-insensitive collations.
        return Err(not_found());
    }
    Ok(row)
}

fn load_issue_text(snapshot: &mut Snapshot, id: &str) -> Result<IssueTextRow, HiveError> {
    let mut rows: Vec<IssueTextRow> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT title, body, acceptance_criteria, hold_reason, \
                 IF(closed_at IS NULL, NULL, DATE_FORMAT(closed_at, '%Y-%m-%dT%H:%i:%s.%fZ')), \
                 closed_by_ref, resolution_note \
                 FROM issues AS OF '{commit}' WHERE id = ? LIMIT 2"
            )
        },
        (id,),
    )?;
    match rows.len() {
        1 => Ok(rows.pop().expect("single row")),
        0 => Err(not_found()),
        _ => Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            "Dolt returned multiple rows for a unique Task selector.",
        )),
    }
}

fn not_found() -> HiveError {
    HiveError::new(
        ErrorCode::NotFound,
        "The requested Task was not found at the selected Dolt commit.",
    )
}

fn check_diagnostics(diagnostics: Diagnostics) -> Result<(), HiveError> {
    if diagnostics.items.is_empty() {
        return Ok(());
    }
    Err(HiveError::record_violations(
        diagnostics.items,
        diagnostics.truncated,
    ))
}

fn validate_issue_and_claim(
    snapshot: &mut Snapshot,
    meta: &IssueMetaRow,
    diagnostics: &mut Diagnostics,
) -> Result<Option<String>, HiveError> {
    validate_issue(meta, diagnostics);
    load_claim_id(snapshot, meta, diagnostics)
}

fn validate_issue(meta: &IssueMetaRow, diagnostics: &mut Diagnostics) {
    let (id, number, area_id, parent_id, kind, status, priority, .., closure_fields) = meta;
    let id = id.as_str();
    diagnostics.check_id("issues", id, &[]);
    if *number == 0 {
        diagnostics.add(
            "INVALID_TASK_NUMBER",
            "issues",
            &[id],
            "Task numbers must be positive and unique within the workspace.",
        );
    }
    if !is_uuid_v7(area_id) {
        diagnostics.check_id("issues", area_id, &[id]);
    }
    if let Some(parent_id) = parent_id.as_deref() {
        if !is_uuid_v7(parent_id) {
            diagnostics.check_id("issues", parent_id, &[id]);
        } else if parent_id == id {
            diagnostics.add(
                "TASK_PARENT_CYCLE",
                "issues",
                &[id],
                "Task parentage contains a cycle.",
            );
        }
    }
    if !is_issue_type(kind) {
        diagnostics.add(
            "INVALID_TASK_TYPE",
            "issues",
            &[id],
            "Use a canonical lowercase Task type.",
        );
    }
    let Some(status) = IssueStatus::parse(status) else {
        diagnostics.add(
            "INVALID_TASK_STATUS",
            "issues",
            &[id],
            "Use a canonical lowercase Task status.",
        );
        return;
    };
    if let Some(priority) = priority
        && !(0..=3).contains(priority)
    {
        diagnostics.add(
            "INVALID_TASK_PRIORITY",
            "issues",
            &[id],
            "Task priority must be between 0 and 3 when set.",
        );
    }
    let required_fields = if status.is_terminal() { 3 } else { 0 };
    if *closure_fields != required_fields {
        diagnostics.add(
            "INVALID_TASK_CLOSURE",
            "issues",
            &[id],
            "Done and cancelled Tasks require all closure fields. Other statuses require them to be unset.",
        );
    }
}

fn load_claim_id(
    snapshot: &mut Snapshot,
    meta: &IssueMetaRow,
    diagnostics: &mut Diagnostics,
) -> Result<Option<String>, HiveError> {
    let (id, _, _, _, kind, status, ..) = meta;
    let rows: Vec<(String, String)> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT issue_id, claim_id FROM issue_claims AS OF '{commit}' \
                 WHERE issue_id = ? ORDER BY claim_id ASC LIMIT 2"
            )
        },
        (id,),
    )?;
    for (owner_id, claim_id) in &rows {
        if owner_id != id {
            diagnostics.check_id("issue_claims", owner_id, &[id]);
        }
        diagnostics.check_id("issue_claims", claim_id, &[id]);
    }
    let claimed = !rows.is_empty();
    let in_progress = IssueStatus::parse(status) == Some(IssueStatus::InProgress);
    if rows.len() > 1 || claimed != in_progress || (kind == "epic" && in_progress) {
        diagnostics.add(
            "INVALID_CLAIM_STATE",
            "issue_claims",
            &[id],
            "An active Claim is required exactly when a non-epic Task is in progress.",
        );
    }
    Ok(rows.into_iter().next().map(|(_, claim_id)| claim_id))
}

fn load_child_ids(
    snapshot: &mut Snapshot,
    issue_id: &str,
    diagnostics: &mut Diagnostics,
) -> Result<BoundedIds, HiveError> {
    let rows: Vec<(String, Option<String>)> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT id, parent_id FROM issues AS OF '{commit}' \
                 WHERE parent_id = ? ORDER BY id ASC LIMIT {}",
                RELATION_REF_LIMIT + 1
            )
        },
        (issue_id,),
    )?;
    Ok(collect_bounded_ids(
        "issues",
        issue_id,
        rows.into_iter()
            .map(|(child_id, parent_id)| (child_id, parent_id.unwrap_or_default())),
        diagnostics,
    ))
}

fn load_relation_ids(
    snapshot: &mut Snapshot,
    table: &'static str,
    target_col: &'static str,
    owner_col: &'static str,
    order_by: &'static str,
    issue_id: &str,
    diagnostics: &mut Diagnostics,
) -> Result<BoundedIds, HiveError> {
    let rows: Vec<(String, String)> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT {target_col}, {owner_col} FROM {table} AS OF '{commit}' \
                 WHERE {owner_col} = ? ORDER BY {order_by} LIMIT {}",
                RELATION_REF_LIMIT + 1
            )
        },
        (issue_id,),
    )?;
    Ok(collect_bounded_ids(table, issue_id, rows, diagnostics))
}

fn collect_bounded_ids(
    table: &'static str,
    issue_id: &str,
    rows: impl IntoIterator<Item = (String, String)>,
    diagnostics: &mut Diagnostics,
) -> BoundedIds {
    let mut items = Vec::new();
    let mut truncated = false;
    for (target_id, owner_id) in rows {
        if owner_id != issue_id {
            diagnostics.check_id(table, &owner_id, &[issue_id]);
        }
        if !is_uuid_v7(&target_id) {
            diagnostics.check_id(table, &target_id, &[issue_id]);
        }
        if items.len() == RELATION_REF_LIMIT {
            truncated = true;
            break;
        }
        items.push(target_id);
    }
    BoundedIds { items, truncated }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostics, IssueDetail, IssueSelector, parse_selector, validate_issue};

    #[test]
    fn issue_metadata_rejects_noncanonical_status_even_without_detail() {
        let meta = (
            "01900000-0000-7000-8000-00000000001a".into(),
            1,
            "01900000-0000-7000-8000-000000000003".into(),
            None,
            "task".into(),
            "TODO".into(),
            None,
            "r1".into(),
            "2026-01-01T00:00:00Z".into(),
            "2026-01-01T00:00:00Z".into(),
            65_542,
            0,
        );
        let mut diagnostics = Diagnostics::default();
        validate_issue(&meta, &mut diagnostics);
        assert_eq!(diagnostics.items[0].code, "INVALID_TASK_STATUS");
    }

    #[test]
    fn measures_whole_utf8_issue_fields() {
        let at = "2026-01-01 00:00:00";
        let issue = IssueDetail {
            id: "01900000-0000-7000-8000-00000000001a".to_owned(),
            number: 1,
            area_id: "01900000-0000-7000-8000-000000000003".to_owned(),
            parent_id: None,
            title: "Task".to_owned(),
            body: Some("é".to_owned()),
            acceptance_criteria: Some("OK".to_owned()),
            kind: "task".to_owned(),
            status: "todo".to_owned(),
            priority: None,
            hold_reason: None,
            revision: "r1".to_owned(),
            created_at: at.to_owned(),
            updated_at: at.to_owned(),
            closed_at: None,
            closed_by_ref: None,
            resolution_note: None,
            schema: None,
            documents: None,
            next_steps: Vec::new(),
        };
        assert_eq!(issue.inline_bytes(), 8);
    }

    #[test]
    fn parses_canonical_uuidv7_and_positive_decimal_issue_selectors() {
        let uuid = "01900000-0000-7000-8000-00000000000a";
        assert_eq!(
            parse_selector(uuid).unwrap(),
            IssueSelector::Uuid(uuid.to_owned())
        );
        assert_eq!(parse_selector("#1").unwrap(), IssueSelector::Number(1));
        assert_eq!(parse_selector("#42").unwrap(), IssueSelector::Number(42));
        assert_eq!(
            parse_selector(&format!("#{}", u64::MAX)).unwrap(),
            IssueSelector::Number(u64::MAX)
        );
    }

    #[test]
    fn rejects_invalid_issue_selectors_without_echoing_input() {
        let uppercase = "01900000-0000-7000-8000-00000000000A";
        let uuidv4 = "01900000-0000-4000-8000-00000000000a";
        for bad in [
            "",
            "1",
            "42",
            "#",
            "#0",
            "#00",
            "#-1",
            "#+1",
            "#1a",
            "# 1",
            "#18446744073709551616",
            uppercase,
            uuidv4,
            "task-fixture",
            "project/task",
            "' OR '1'='1",
        ] {
            let err = parse_selector(bad).unwrap_err();
            assert!(
                matches!(err.code, crate::error::ErrorCode::InvalidArgument),
                "{bad:?}: {:?}",
                err.code
            );
            if !bad.is_empty() && bad != "#" {
                assert!(!err.to_string().contains(bad), "{bad:?}");
            }
        }
    }
}
