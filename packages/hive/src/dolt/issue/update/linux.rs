use std::path::Path;

use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{CommonOptions, DoltSuccess, IssueUpdateArgs, MAX_TEXT_BYTES, valid_text};
use crate::cli::WriteReview;
use crate::dolt::{
    DoltTarget, Snapshot,
    context_evidence::read_evidence_bytes,
    is_commit_hash, is_uuid, is_uuid_v7, read_error,
    receipt_history::{HistoricalReceipt, valid_sha256, verify_delta},
    scope::{require_active_area, require_active_area_at},
    workflow,
    writes::{
        self, Kind, Mutation, Proof, StagedMutation, TextInput, VerifiedReceipt, WriteIdentity,
        digest, invalid, new_uuid_v7, valid_revision, valid_title,
    },
};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain};

pub(in crate::dolt) const KIND: &str = "issue.update";
const MAX_REQUEST_BYTES: usize = 256 * 1024;
const ARCHIVED_AREA: &str = "Issue updates require active Area ancestry.";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Field {
    Title,
    Body,
    AcceptanceCriteria,
    Priority,
    HoldReason,
}

impl Field {
    const ALL: [Self; 5] = [
        Self::Title,
        Self::Body,
        Self::AcceptanceCriteria,
        Self::Priority,
        Self::HoldReason,
    ];
}

type Values = [Value; 5];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateResult {
    version: u8,
    area_id: String,
    issue_id: String,
    issue_revision: String,
    fields: Vec<Field>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    bot_id: Option<String>,
    area_id: String,
    issue_id: String,
    expected_issue_revision: String,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

type UpdateProof = Proof<UpdateEvidence, crate::dolt::issue::relation::Endpoint>;

impl UpdateProof {
    fn endpoint(&self) -> (&str, &str, &str) {
        match self {
            Self::Reviewed(e) => (&e.area_id, &e.issue_id, &e.expected_issue_revision),
            Self::Routine { scope, .. } => (
                &scope.area_id,
                &scope.issue_id,
                &scope.expected_issue_revision,
            ),
        }
    }
}

struct Scope<'a> {
    workspace: &'a str,
    actor: &'a str,
    area: &'a str,
    issue: &'a str,
}

impl Scope<'_> {
    fn fingerprint(&self, expected: &str, values: &Values) -> String {
        digest(
            json!([
                1,
                KIND,
                self.workspace,
                self.area,
                self.issue,
                self.actor,
                expected,
                values
            ])
            .to_string()
            .as_bytes(),
        )
    }

    fn verify(
        &self,
        proof: &UpdateProof,
        request: &str,
        fingerprint: &str,
        expected: &str,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        let evidence = match proof {
            Proof::Routine { routine, .. } => {
                return (proof.endpoint() == (self.area, self.issue, expected)
                    && valid_revision(expected)
                    && routine.verifies(
                        Kind::Update,
                        self.workspace,
                        self.actor,
                        request,
                        fingerprint,
                    ))
                .then_some(())
                .ok_or_else(workflow::unverified);
            }
            Proof::Reviewed(e) => e,
        };
        if evidence.version != 1
            || evidence.operation != KIND
            || evidence.workspace_id != self.workspace
            || evidence.request_id != request
            || evidence.fingerprint != fingerprint
            || evidence.actor_ref != self.actor
            || evidence.area_id != self.area
            || evidence.issue_id != self.issue
            || evidence.expected_issue_revision != expected
            || !valid_revision(expected)
            || evidence.bot_id.is_some()
            || evidence.withdrawn
            || ![
                &evidence.authorization_ref,
                &evidence.evidence_id,
                &evidence.revision,
                &evidence.source_ref,
                &evidence.issuer_ref,
            ]
            .into_iter()
            .all(|value| workflow::valid_ref(value))
            || !matches!((workflow::parse_time(&evidence.valid_from), workflow::parse_time(&evidence.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
        {
            return Err(workflow::unverified());
        }
        Ok(())
    }
}

pub(in crate::dolt) struct Input<'a> {
    pub(in crate::dolt) area: &'a str,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) request_id: &'a str,
    pub(in crate::dolt) issue: &'a str,
    pub(in crate::dolt) expected: Option<&'a str>,
    pub(in crate::dolt) title: Option<&'a str>,
    pub(in crate::dolt) body: Option<TextInput<'a>>,
    pub(in crate::dolt) acceptance: Option<TextInput<'a>>,
    pub(in crate::dolt) priority: Option<u8>,
    pub(in crate::dolt) hold: Option<&'a str>,
    pub(in crate::dolt) clear_hold: bool,
}

struct Update<'a> {
    scope: Scope<'a>,
    expected: &'a str,
    request_id: &'a str,
    title: Option<&'a str>,
    priority: Option<u8>,
    hold: Option<&'a str>,
    clear_hold: bool,
    body: Option<&'a str>,
    acceptance: Option<&'a str>,
    values: Values,
    fingerprint: String,
    decision: UpdateProof,
}

pub(super) fn write(
    common: &CommonOptions,
    args: &IssueUpdateArgs,
) -> Result<DoltSuccess, HiveError> {
    let target = DoltTarget::parse(&args.target)?;
    let workspace = crate::workspace::config::read_explicit(
        common.workspace.as_deref().expect("validated workspace"),
    )?;
    let area = args
        .area
        .as_deref()
        .ok_or_else(|| invalid("Select an exact Area UUIDv7."))?;
    write_resolved(&workspace, target.into(), args, area)
}

pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    args: &IssueUpdateArgs,
    area: &str,
) -> Result<DoltSuccess, HiveError> {
    Input {
        area,
        actor: &args.actor,
        request_id: &args.request_id,
        body: args.file.as_deref().map(TextInput::File),
        issue: &args.issue,
        expected: writes::matched_revision(&args.issue, &args.if_match),
        title: args.title.as_deref(),
        acceptance: args.acceptance_file.as_deref().map(TextInput::File),
        priority: args.priority,
        hold: args.hold.as_deref(),
        clear_hold: args.clear_hold,
    }
    .write(workspace, target, &args.review)
}

impl Input<'_> {
    pub(in crate::dolt) fn write(
        self,
        workspace: &crate::workspace::config::Candidate,
        target: crate::workspace::runtime::RuntimeTarget<'_>,
        review: &WriteReview,
    ) -> Result<DoltSuccess, HiveError> {
        let area = self.area;
        if !is_uuid_v7(area)
            || !is_uuid_v7(self.issue)
            || !is_uuid(self.request_id)
            || !workflow::valid_ref(self.actor)
        {
            return Err(invalid(
                "Select exact Area and Issue UUIDv7s, a request UUID and an actor reference.",
            ));
        }
        let expected = self
            .expected
            .filter(|revision| valid_revision(revision))
            .ok_or_else(|| invalid("Supply one Issue revision as --if-match ISSUE=REV."))?;
        let scope = Scope {
            workspace: workspace.workspace_id(),
            actor: self.actor,
            area,
            issue: self.issue,
        };

        if self.title.is_some_and(|title| !valid_title(title)) {
            return Err(invalid(
                "Supply a nonblank Issue title of at most 255 characters without control characters.",
            ));
        }
        if self.hold.is_some_and(|hold| !valid_hold(hold)) {
            return Err(invalid(
                "Supply a nonblank Issue hold reason without control characters, within the supported byte limit.",
            ));
        }
        let body = self
            .body
            .map(|input| input.read(|path| read_file(path, MAX_REQUEST_BYTES)))
            .transpose()?;
        let acceptance = self
            .acceptance
            .map(|input| input.read(|path| read_file(path, MAX_TEXT_BYTES)))
            .transpose()?;
        let (body, acceptance) = (body.as_deref(), acceptance.as_deref());
        if acceptance.is_some_and(|text| !valid_text(text)) {
            return Err(invalid(
                "An explicit Issue acceptance file must contain nonblank criteria.",
            ));
        }
        let bytes = [self.title, body, acceptance, self.hold]
            .into_iter()
            .flatten()
            .map(str::len)
            .sum::<usize>();
        if bytes > MAX_REQUEST_BYTES {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Issue edit exceeds the supported byte limit.",
            ));
        }
        let hold = match self.hold {
            Some(reason) => json!([digest(reason.as_bytes())]),
            None if self.clear_hold => json!([null]),
            None => Value::Null,
        };
        let values = [
            json!(self.title),
            json!(text_digest(body)),
            json!(text_digest(acceptance)),
            json!(self.priority),
            hold,
        ];
        if values.iter().all(Value::is_null) {
            return Err(invalid("Supply at least one Issue edit."));
        }
        let [title, body_sha256, acceptance_sha256, priority, hold_edit] = &values;
        writes::review::Request {
            kind: Kind::Update,
            actor: scope.actor,
            request_id: self.request_id,
            fingerprint: scope.fingerprint(expected, &values),
            scope: json!({"area_id": area, "issue_id": self.issue, "expected_issue_revision": expected}),
            content: json!({
                "title": title, "body_sha256": body_sha256, "acceptance_sha256": acceptance_sha256,
                "priority": priority, "hold_edit": hold_edit,
            }),
            effect: "Update specified fields and advance the Issue revision. Null keeps a field. A hold edit of [null] clears it.",
        }
        .run_routine(workspace, target, review, |fingerprint, decision| {
            let update = Update {
                scope,
                expected,
                request_id: self.request_id,
                title: self.title,
                priority: self.priority,
                hold: self.hold,
                clear_hold: self.clear_hold,
                body,
                acceptance,
                values,
                fingerprint,
                decision,
            };
            writes::execute(workspace, target, &update)
        })
    }
}

fn read_file(path: &Path, limit: usize) -> Result<String, HiveError> {
    let bytes = read_evidence_bytes(path, limit).map_err(|error| {
        let message = if matches!(error.code, ErrorCode::ContextLimit) {
            "An Issue edit file exceeds its supported byte limit."
        } else {
            "Could not read the explicit regular Issue edit file."
        };
        HiveError::new(error.code, message)
    })?;
    String::from_utf8(bytes).map_err(|_| invalid("Issue edit files must be UTF-8."))
}

fn valid_hold(reason: &str) -> bool {
    valid_text(reason) && !reason.chars().any(char::is_control)
}

fn text_digest(text: Option<&str>) -> Option<String> {
    text.map(|value| digest(value.as_bytes()))
}

impl Mutation for Update<'_> {
    type Guard = ();

    fn routine(&self) -> Option<&writes::Routine> {
        self.decision.routine()
    }

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::Update,
            request_id: self.request_id,
            area_id: Some(self.scope.area),
            record_id: Some(self.scope.issue),
            actor: self.scope.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.decision.authorization_ref(|e| &e.authorization_ref),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        self.scope.verify(
            &self.decision,
            self.request_id,
            &self.fingerprint,
            self.expected,
            now,
        )
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.decision, Kind::Update)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let owners: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT i.area_id FROM issues AS OF '{commit}' i
                 JOIN areas AS OF '{commit}' a ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
                 WHERE CAST(i.id AS BINARY) = ? LIMIT 2"
                )
            },
            (self.scope.issue,),
        )?;
        if matches!(owners.as_slice(), [owner] if owner == self.scope.area) {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        require_active_area(db, self.scope.area, ARCHIVED_AREA)?;
        let issue = Issue::read(db, self.scope.issue, None)?;
        if issue.area != self.scope.area {
            return Err(workflow::unverified());
        }
        if issue.revision != self.expected {
            return Err(stale());
        }
        let before = issue.values();
        let changed = Field::ALL
            .into_iter()
            .filter(|field| {
                let index = *field as usize;
                !self.values[index].is_null() && self.values[index] != before[index]
            })
            .collect::<Vec<_>>();
        issue.check_changes(&changed, self.acceptance.or(issue.acceptance.as_deref()))
    }

    fn stage(
        &self,
        db: &mut Transaction<'_>,
        (): (),
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError> {
        let result = UpdateResult {
            version: 1,
            area_id: self.scope.area.to_owned(),
            issue_id: self.scope.issue.to_owned(),
            issue_revision: new_uuid_v7(now)?,
            fields: Field::ALL
                .into_iter()
                .filter(|field| !self.values[*field as usize].is_null())
                .collect(),
        };
        db.exec_drop(
            "UPDATE issues SET title = COALESCE(?, title), body = COALESCE(?, body),
             acceptance_criteria = COALESCE(?, acceptance_criteria), priority = COALESCE(?, priority),
             hold_reason = CASE WHEN ? THEN NULL ELSE COALESCE(?, hold_reason) END,
             revision = ?, updated_at = ?
             WHERE CAST(id AS BINARY) = ? AND CAST(area_id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
            (self.title, self.body, self.acceptance, self.priority,
             self.clear_hold, self.hold, &result.issue_revision, sql_time,
             self.scope.issue, self.scope.area, self.expected),
        ).map_err(read_error)?;
        if db.affected_rows() != 1 {
            return Err(stale());
        }
        let encoded = writes::encode(&result, Kind::Update)?;
        Ok(StagedMutation {
            record_id: result.issue_id,
            result: encoded,
        })
    }
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The expected Issue revision is stale.",
    )
}

struct Issue {
    area: String,
    revision: String,
    status: String,
    updated_at: String,
    protected_fields: String,
    claimed: bool,
    title: String,
    body_sha256: Option<String>,
    body_bytes: Option<usize>,
    acceptance: Option<String>,
    priority: Option<u8>,
    hold: Option<String>,
}

impl Issue {
    fn read(db: &mut impl Queryable, issue: &str, commit: Option<&str>) -> Result<Self, HiveError> {
        let as_of = match commit {
            None => String::new(),
            Some(commit) if is_commit_hash(commit) => format!(" AS OF '{commit}'"),
            _ => return Err(workflow::unverified()),
        };
        type Row = (
            String,
            String,
            String,
            String,
            String,
            bool,
            String,
            Option<String>,
            Option<usize>,
            Option<String>,
            Option<u8>,
            Option<String>,
        );
        let row: Row = db.exec_first(
            format!(
                "SELECT i.area_id, i.revision, i.status,
                 DATE_FORMAT(i.updated_at, '%Y-%m-%dT%H:%i:%s.%fZ'),
                 JSON_ARRAY(i.number, i.parent_id, i.type, i.created_at, i.closed_at, i.closed_by_ref,
                            LOWER(SHA2(CAST(i.resolution_note AS BINARY), 256))),
                 EXISTS (SELECT 1 FROM issue_claims{as_of} c WHERE CAST(c.issue_id AS BINARY) = i.id),
                 i.title, LOWER(SHA2(CAST(i.body AS BINARY), 256)), OCTET_LENGTH(i.body),
                 i.acceptance_criteria, i.priority, i.hold_reason
                 FROM issues{as_of} i WHERE CAST(i.id AS BINARY) = ?"
            ),
            (issue,),
        ).map_err(read_error)?.ok_or_else(workflow::unverified)?;
        let (
            area,
            revision,
            status,
            updated_at,
            protected_fields,
            claimed,
            title,
            body_sha256,
            body_bytes,
            acceptance,
            priority,
            hold,
        ) = row;
        Ok(Self {
            area,
            revision,
            status,
            updated_at,
            protected_fields,
            claimed,
            title,
            body_sha256,
            body_bytes,
            acceptance,
            priority,
            hold,
        })
    }

    fn values(&self) -> Values {
        [
            json!(self.title),
            json!(self.body_sha256),
            json!(text_digest(self.acceptance.as_deref())),
            json!(self.priority),
            json!([text_digest(self.hold.as_deref())]),
        ]
    }

    fn check_changes(&self, changed: &[Field], acceptance: Option<&str>) -> Result<(), HiveError> {
        if self.claimed != (self.status == "in-progress")
            || !matches!(
                self.status.as_str(),
                "backlog" | "todo" | "in-progress" | "review" | "done" | "cancelled"
            )
        {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The Issue lifecycle or Claim state is invalid.",
            ));
        }
        if changed.is_empty() {
            return Err(invalid("The Issue edit would make no change."));
        }
        if !matches!(self.status.as_str(), "backlog" | "todo") && changed != [Field::Priority] {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "Only priority changes are allowed outside backlog or todo.",
            ));
        }
        if self.status == "todo" && !acceptance.is_some_and(valid_text) {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "A todo Issue requires nonblank acceptance criteria.",
            ));
        }
        Ok(())
    }
}

pub(in crate::dolt) struct ScopedUpdate {
    result: UpdateResult,
    expected: String,
}

impl ScopedUpdate {
    pub(in crate::dolt) fn verify_write_effect(
        &self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        let result = verify_effect(snapshot, introduced, receipt, self)?;
        Ok(VerifiedReceipt {
            result,
            scope: json!({"area_id": self.result.area_id, "issue_id": self.result.issue_id}),
        })
    }
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    area: &str,
    issue: &str,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedUpdate, HiveError> {
    if receipt.kind != KIND || receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result = receipt.decode_result::<UpdateResult>();
    let evidence = receipt.decode_evidence::<UpdateProof>();
    if result
        .as_ref()
        .is_ok_and(|r| r.area_id != area || r.issue_id != issue)
        || evidence
            .as_ref()
            .is_ok_and(|e| e.endpoint().0 != area || e.endpoint().1 != issue)
    {
        return Err(workflow::unverified());
    }
    let (result, evidence) = (result?, evidence?);
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor,
        area,
        issue,
    };
    if result.version != 1
        || !is_uuid_v7(&result.issue_revision)
        || result.fields.is_empty()
        || !result
            .fields
            .windows(2)
            .all(|pair| (pair[0] as usize) < pair[1] as usize)
        || evidence.authorization_ref(|e| &e.authorization_ref) != receipt.authorization_ref
    {
        return Err(pending_commit_uncertain());
    }
    let created = workflow::parse_time(&receipt.created_at).ok_or_else(pending_commit_uncertain)?;
    scope
        .verify(
            &evidence,
            request,
            &receipt.fingerprint,
            evidence.endpoint().2,
            created,
        )
        .map_err(|_| pending_commit_uncertain())?;
    Ok(ScopedUpdate {
        result,
        expected: evidence.endpoint().2.to_owned(),
    })
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    scoped: &ScopedUpdate,
) -> Result<Value, HiveError> {
    let result = &scoped.result;
    let base = &receipt.base_commit;
    let db = &mut snapshot.connection;
    let before = Issue::read(db, &result.issue_id, Some(base))?;
    let after = Issue::read(db, &result.issue_id, Some(introduced))?;
    if before.area != result.area_id
        || after.area != result.area_id
        || before.revision != scoped.expected
        || after.revision != result.issue_revision
        || after.revision == before.revision
        || after.updated_at != receipt.created_at
        || before.status != after.status
        || before.claimed != after.claimed
        || before.protected_fields != after.protected_fields
    {
        return Err(workflow::unverified());
    }

    require_active_area_at(db, &result.area_id, base, ARCHIVED_AREA)?;

    let old_values = before.values();
    let new_values = after.values();
    let changed = Field::ALL
        .into_iter()
        .filter(|field| old_values[*field as usize] != new_values[*field as usize])
        .collect::<Vec<_>>();
    if !changed.iter().all(|field| result.fields.contains(field)) {
        return Err(workflow::unverified());
    }
    before.check_changes(&changed, after.acceptance.as_deref())?;
    let mut values = Values::default();
    let mut bytes = 0;
    for &field in &result.fields {
        bytes += match field {
            Field::Title => valid_title(&after.title).then_some(after.title.len()),
            Field::Body => after.body_bytes.filter(|bytes| {
                *bytes <= MAX_REQUEST_BYTES
                    && after.body_sha256.as_deref().is_some_and(valid_sha256)
            }),
            Field::AcceptanceCriteria => after
                .acceptance
                .as_deref()
                .filter(|text| valid_text(text))
                .map(str::len),
            Field::Priority => after.priority.filter(|priority| *priority <= 3).map(|_| 0),
            Field::HoldReason => match after.hold.as_deref() {
                None => Some(0),
                Some(reason) if valid_hold(reason) => Some(reason.len()),
                Some(_) => None,
            },
        }
        .ok_or_else(workflow::unverified)?;
        values[field as usize] = new_values[field as usize].clone();
    }
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor: &receipt.actor_ref,
        area: &result.area_id,
        issue: &result.issue_id,
    };
    if bytes > MAX_REQUEST_BYTES
        || scope.fingerprint(&scoped.expected, &values) != receipt.fingerprint
    {
        return Err(workflow::unverified());
    }
    verify_delta(
        db,
        base,
        introduced,
        &[("issues", 0, 0, 1), ("operation_receipts", 1, 0, 0)],
    )?;
    Ok(json!({
        "version": result.version, "area_id": result.area_id,
        "issue_id": result.issue_id, "issue_revision": result.issue_revision,
    }))
}
