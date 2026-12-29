//! Worktree-local drafts. Reads use a committed snapshot. Each selected
//! request independently acquires the normal writer lock and verifies evidence.

mod files;
mod request;

use std::collections::HashSet;
use std::path::Path;

use super::{
    DoltFailure, DoltSuccess, Snapshot,
    artifact::writes::verify_direct,
    is_uuid, is_uuid_v7,
    issue::SelectedIssue,
    receipt_history::receipt_at,
    scope::{require_active_area_at, verify_scope_at},
    workflow,
    writes::invalid,
};
use crate::cli::{
    Caller, CommonOptions, Format,
    draft::{DraftCommand, Record},
};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain};
use crate::workspace::config::{Candidate, record_output_preferences, resolve_drafts};
use crate::workspace::runtime::{RuntimeTarget, with_operation_snapshot, with_owned_snapshot};
use files::{Draft, Entry, Link, Relation};
use serde_json::{Value, json};

struct Context<'a> {
    workspace: &'a Candidate,
    area: &'a str,
    target: RuntimeTarget<'a>,
    caller: Caller,
}

pub(crate) fn run(
    command: &DraftCommand,
    common: &CommonOptions,
    caller: Caller,
    format: &mut Format,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let selection = match command {
        DraftCommand::New { selection, .. }
        | DraftCommand::Edit { selection, .. }
        | DraftCommand::Status { selection, .. }
        | DraftCommand::Apply { selection, .. } => selection,
    };
    let fail = DoltFailure::without_context;
    if let DraftCommand::New {
        record,
        schema,
        scope,
        ..
    } = command
    {
        let selected = schema.builtin.is_some() || schema.schema_file.is_some();
        match record {
            Record::Issue if !selected => {
                return Err(fail(invalid(
                    "Choose exactly one Task schema with --builtin or --schema-file.",
                )));
            }
            Record::Issue if scope.is_some() => {
                return Err(fail(invalid("Only an Artifact takes --scope.")));
            }
            Record::Artifact if selected || !schema.skills.is_empty() => {
                return Err(fail(invalid(
                    "Use --builtin, --schema-file and --skill only with draft new task.",
                )));
            }
            _ => {}
        }
    }
    record_output_preferences(common, format).map_err(fail)?;
    let target = RuntimeTarget::registered(&selection.target).map_err(fail)?;
    let (root, selected) = resolve_drafts(common, selection.area.as_deref()).map_err(fail)?;
    let workspace = &selected.workspace;
    let area = selected.area.as_deref().expect("required draft Area");
    let ctx = Context {
        workspace,
        area,
        target,
        caller,
    };
    let check_scope = |snapshot: &mut Snapshot| {
        verify_scope_at(snapshot, None, selected.area_ref(), selected.project_ref())?;
        Ok(
            json!({"workspace_id":workspace.workspace_id(),"area_id":area,"project_id":selected.project,"observed_revision":snapshot.commit}),
        )
    };
    if let DraftCommand::Apply { actor, .. } | DraftCommand::Status { actor, .. } = command {
        if !workflow::valid_ref(actor) {
            return Err(fail(invalid("Supply a valid actor reference.")));
        }
        let entries = files::scan(&root).map_err(fail)?;
        if let DraftCommand::Apply { item, .. } = command {
            let selected = select(item, caller).map_err(fail)?;
            // The read must not clear or block a pending marker. Only the
            // approved writer can reconcile it, under the exclusive lock.
            let (context, requests) = with_operation_snapshot(workspace, target, |snapshot, _| {
                let context = check_scope(snapshot)?;
                let requests = selected
                    .into_iter()
                    .map(|(id, evidence)| {
                        let entry = unique(&entries, id).and_then(|draft| {
                            draft.validate(workspace.workspace_id(), area)?;
                            check_apply_base(&ctx, snapshot, draft)?;
                            Ok(draft)
                        });
                        Selected {
                            id,
                            evidence,
                            entry,
                        }
                    })
                    .collect();
                Ok((context, requests))
            })
            .map_err(fail)?;
            return apply(&ctx, actor, context, requests);
        }
        return with_owned_snapshot(workspace, target, |snapshot| {
            let context = check_scope(snapshot)?;
            let items = status(&ctx, snapshot, actor, &entries);
            Ok(DoltSuccess {
                context,
                data: json!({"items":items}),
            })
        })
        .map_err(fail);
    }
    let (context, draft) = with_owned_snapshot(workspace, target, |snapshot| {
        let context = check_scope(snapshot)?;
        let draft = match command {
            DraftCommand::New {
                record,
                title,
                kind,
                name,
                scope,
                schema,
                ..
            } => {
                let definition = match record {
                    Record::Issue => {
                        super::issue::create::require_storage(snapshot.storage_schema_version)?;
                        Some(crate::task_schema::TaskSchema::select(
                            schema.builtin.as_deref(),
                            schema.schema_file.as_deref(),
                            &schema.skills,
                        )?)
                    }
                    Record::Artifact => None,
                };
                let mut link = scope.as_deref().map(Link::parse).transpose()?;
                if let Some(link) = &mut link {
                    link.revision = Some(target_revision(snapshot, area, link)?);
                    if let Some(name) = name {
                        if *record != Record::Artifact || link.relation != Relation::Issue {
                            return Err(invalid(
                                "Use --name only with a new Artifact and --scope task:UUID.",
                            ));
                        }
                        link.document_index =
                            Some(super::artifact::named::select(snapshot, &link.id, name)?);
                        link.name = Some(name.clone());
                    }
                }
                let default = match record {
                    Record::Issue => "task",
                    Record::Artifact => "report",
                };
                let mut draft = Draft::new(
                    *record,
                    workspace.workspace_id(),
                    area,
                    kind.as_deref().unwrap_or(default),
                    title,
                    link,
                )?;
                draft.header.schema = definition;
                draft
            }
            DraftCommand::Edit {
                record, id, scope, ..
            } => checkout(
                snapshot,
                *record,
                id,
                area,
                scope.as_deref().map(Link::parse).transpose()?,
            )?,
            _ => unreachable!("status and apply handled above"),
        };
        Ok((context, draft))
    })
    .map_err(fail)?;
    draft
        .validate(workspace.workspace_id(), area)
        .map_err(fail)?;
    Ok(DoltSuccess {
        context,
        data: draft.publish(&root).map_err(fail)?,
    })
}

fn status(
    ctx: &Context<'_>,
    snapshot: &mut Snapshot,
    actor: &str,
    entries: &[Entry],
) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            let mut item = json!({"path":entry.path});
            if let Ok(draft) = &entry.draft {
                let h = &draft.header;
                item["request_id"] = json!(h.request_id);
                item["record"] = json!(h.record);
                item["id"] = json!(h.base.as_ref().map(|base| &base.id));
                item["base_revision"] = json!(h.base.as_ref().map(|base| &base.revision));
                item["changes"] = json!(draft.changes());
            }
            match inspect(ctx, snapshot, actor, entries, entry, &mut item) {
                Ok(state) => item["state"] = json!(state),
                Err(error) => {
                    item["state"] = json!(if matches!(
                        error.code,
                        ErrorCode::StaleRevision | ErrorCode::RequestConflict
                    ) {
                        "conflict"
                    } else {
                        "blocked"
                    });
                    item["error"] = json!(error);
                }
            }
            item
        })
        .collect()
}

fn target_revision(snapshot: &mut Snapshot, area: &str, link: &Link) -> Result<String, HiveError> {
    match link.relation {
        Relation::Area if link.id != area => return Err(workflow::unverified()),
        Relation::Issue => {
            let issue = SelectedIssue::read(snapshot, &link.id)?;
            if issue.area_id() != area {
                return Err(workflow::unverified());
            }
            issue.validate_context(snapshot)?;
        }
        _ => {}
    }
    let (table, _, _) = link.target().0.tables();
    revision(snapshot, table, &link.id)
}

fn revision(snapshot: &mut Snapshot, table: &'static str, id: &str) -> Result<String, HiveError> {
    let rows: Vec<String> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT revision FROM {table} AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 1"
            )
        },
        (id,),
    )?;
    rows.into_iter()
        .next()
        .ok_or_else(|| HiveError::new(ErrorCode::NotFound, "Draft record or target not found."))
}

fn checkout(
    snapshot: &mut Snapshot,
    record: Record,
    id: &str,
    area: &str,
    link: Option<Link>,
) -> Result<Draft, HiveError> {
    if record == Record::Artifact && !is_uuid_v7(id) {
        return Err(invalid("Supply an exact Artifact UUIDv7."));
    }
    match record {
        Record::Issue => {
            if link.is_some() {
                return Err(invalid("Only an Artifact takes --scope."));
            }
            let issue = SelectedIssue::read(snapshot, id)?;
            if issue.area_id() != area {
                return Err(workflow::unverified());
            }
            issue.validate_context(snapshot)?;
            let detail = issue.read_context_detail(snapshot, 512 * 1024)?;
            if !matches!(detail.status.as_str(), "backlog" | "todo") {
                return Err(HiveError::new(
                    ErrorCode::InvalidTransition,
                    "Only backlog and todo Tasks support title, body or acceptance edits.",
                ));
            }
            let mut draft = Draft::new(
                record,
                &snapshot.workspace_id,
                area,
                &detail.kind,
                &detail.title,
                None,
            )?;
            draft.body = detail.body.unwrap_or_default();
            draft.header.acceptance_criteria = detail.acceptance_criteria;
            draft.bind(issue.id(), detail.revision);
            Ok(draft)
        }
        Record::Artifact => {
            if let Some(link) = &link {
                target_revision(snapshot, area, link)?;
            }
            let commit = snapshot.commit.clone();
            verify_direct(snapshot, &commit, id, link.as_ref().map(Link::target))?;
            let rows: Vec<(String, String, String, Option<String>, bool)> = snapshot.exec_rows(
                |commit| {
                    format!(
                "SELECT kind, title, revision, CASE WHEN OCTET_LENGTH(body) <= 65536 THEN body END,
                        archived_at IS NULL AND archive_reason IS NULL
                 FROM artifacts AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 1")
                },
                (id,),
            )?;
            let (kind, title, revision, body, active) = rows
                .into_iter()
                .next()
                .ok_or_else(|| HiveError::new(ErrorCode::NotFound, "Artifact not found."))?;
            if !active {
                return Err(HiveError::new(
                    ErrorCode::InvalidTransition,
                    "Only active Artifacts can be edited.",
                ));
            }
            let mut draft = Draft::new(record, &snapshot.workspace_id, area, &kind, &title, link)?;
            draft.body = body.ok_or_else(|| {
                HiveError::new(ErrorCode::ContextLimit, "The Artifact body exceeds 64 KiB.")
            })?;
            draft.bind(id, revision);
            Ok(draft)
        }
    }
}

fn unique<'a>(entries: &'a [Entry], id: &str) -> Result<&'a Draft, HiveError> {
    let mut matched = entries.iter().filter_map(|entry| {
        let draft = entry.draft.as_ref().ok()?;
        (draft.header.request_id == id).then_some(draft)
    });
    let draft = matched.next().ok_or_else(|| {
        HiveError::new(
            ErrorCode::NotFound,
            "No readable local draft matches this request UUID.",
        )
    })?;
    if matched.next().is_some() {
        return Err(HiveError::new(
            ErrorCode::RequestConflict,
            "More than one draft uses this request UUID.",
        ));
    }
    Ok(draft)
}

fn inspect(
    ctx: &Context<'_>,
    snapshot: &mut Snapshot,
    actor: &str,
    entries: &[Entry],
    entry: &Entry,
    item: &mut Value,
) -> Result<&'static str, HiveError> {
    let draft = entry.draft.as_ref().map_err(Clone::clone)?;
    let h = &draft.header;
    unique(entries, &h.request_id)?;
    draft.validate(ctx.workspace.workspace_id(), ctx.area)?;
    let changed = !draft.changes().is_empty();
    let head = snapshot.commit.clone();
    let recorded = receipt_at(snapshot, &h.request_id, &head, None)?;
    if recorded.is_none() {
        check_base(ctx, snapshot, draft)?;
    }
    let request = if changed {
        draft.request(ctx, actor, request::Mode::Preview)?.data["request"].clone()
    } else {
        Value::Null
    };
    if let Some(receipt) = recorded {
        if request["binding"]["fingerprint"] != receipt.fingerprint {
            return Err(HiveError::new(
                ErrorCode::RequestConflict,
                "This request ID already has a different receipt. Start a fresh draft.",
            ));
        }
        item["request"] = request;
        return Ok("recorded");
    }
    if !changed {
        return Ok("unchanged");
    }
    item["request"] = request;
    Ok(if h.base.is_some() { "edit" } else { "add" })
}

// A retry need not match today's revisions. Leave all receipt contents to
// the locked writer after it checks the current decision and scope.
fn check_apply_base(
    ctx: &Context<'_>,
    snapshot: &mut Snapshot,
    draft: &Draft,
) -> Result<(), HiveError> {
    let present: Vec<u8> = snapshot
        .exec_rows(
            |commit| format!(
                "SELECT 1 FROM operation_receipts AS OF '{commit}' WHERE CAST(request_id AS BINARY) = ? LIMIT 1"
            ),
            (&draft.header.request_id,),
        )
        .map_err(|_| pending_commit_uncertain())?;
    if present.is_empty() {
        check_base(ctx, snapshot, draft)?;
    }
    Ok(())
}

fn check_base(ctx: &Context<'_>, snapshot: &mut Snapshot, draft: &Draft) -> Result<(), HiveError> {
    let h = &draft.header;
    let head = snapshot.commit.clone();
    let stale = || {
        HiveError::new(
            ErrorCode::StaleRevision,
            "The draft base or link target changed. Keep the file and compare against a fresh edit.",
        )
    };
    // Only unrecorded drafts pass through this check. A recorded draft
    // still needs its original schema to reconstruct the exact fingerprint.
    if let Some(schema) = &h.schema {
        schema.require_enabled()?;
    }
    if h.record == Record::Issue && h.base.is_none() && h.schema.is_none() {
        return Err(invalid(
            "Keep this legacy draft and copy its content into a new draft with --builtin or --schema-file.",
        ));
    }
    if let Some(base) = &h.base {
        let table = match h.record {
            Record::Issue => "issues",
            Record::Artifact => "artifacts",
        };
        if revision(snapshot, table, &base.id)? != base.revision {
            return Err(stale());
        }
        let current = checkout(snapshot, h.record, &base.id, ctx.area, base.link.clone())?;
        if current.header.base != h.base {
            return Err(invalid(
                "The draft base does not match the selected record.",
            ));
        }
    }
    if let Some(link) = &h.link
        && let Some(expected) = &link.revision
    {
        if target_revision(snapshot, ctx.area, link)? != *expected {
            return Err(stale());
        }
        if let Some(name) = &link.name
            && Some(super::artifact::named::select(snapshot, &link.id, name)?)
                != link.document_index
        {
            return Err(invalid(
                "The document name must match its saved schema position.",
            ));
        }
    }
    if h.area_id.is_some() || h.link.is_some() {
        require_active_area_at(
            &mut snapshot.connection,
            ctx.area,
            &head,
            "Draft changes require active Area ancestry.",
        )?;
    }
    Ok(())
}

struct Selected<'a> {
    id: &'a str,
    evidence: Option<&'a Path>,
    entry: Result<&'a Draft, HiveError>,
}

fn select(items: &[String], caller: Caller) -> Result<Vec<(&str, Option<&Path>)>, HiveError> {
    let mut seen = HashSet::new();
    let mut selected = vec![];
    for item in items {
        let (id, path) = match item.split_once('=') {
            Some((id, path)) if !path.is_empty() => (id, Some(Path::new(path))),
            None if caller == Caller::Agent => (item.as_str(), None),
            _ => return Err(invalid("Supply --item REQUEST_UUID=EVIDENCE_FILE.")),
        };
        if !is_uuid(id) || !seen.insert(id) || seen.len() > files::MAX_FILES {
            return Err(invalid("Select 1 to 64 distinct request UUIDs."));
        }
        selected.push((id, path));
    }
    Ok(selected)
}

fn apply(
    ctx: &Context<'_>,
    actor: &str,
    mut context: Value,
    selected: Vec<Selected<'_>>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let mut results = vec![];
    let mut failure = None;
    let mut stop = false;
    for Selected {
        id,
        evidence,
        entry,
    } in selected
    {
        if stop {
            results.push(json!({"request_id":id,"outcome":"not_attempted"}));
            continue;
        }
        match entry.and_then(|draft| draft.request(ctx, actor, request::Mode::Apply(evidence))) {
            Ok(success) => results.push(success.data),
            Err(error) => {
                stop = matches!(
                    error.code,
                    ErrorCode::CommitUncertain | ErrorCode::UnknownWriteOutcome
                );
                let outcome = if stop { "uncertain" } else { "failed" };
                results.push(json!({"request_id":id,"outcome":outcome,"error":error}));
                if failure.is_none() || stop {
                    failure = Some(error);
                }
            }
        }
    }
    if let Some(mut error) = failure {
        // Text errors omit the JSON context. Show only the request UUID and
        // outcome, never the file paths, evidence, or draft content.
        let mut summary = String::from("Request outcomes");
        for result in &results {
            let id = result["request_id"].as_str().expect("draft request UUID");
            let outcome = result["outcome"].as_str().expect("draft outcome");
            summary.push_str(&format!("\n{id} {outcome}"));
        }
        error.add_hint(&summary);
        context["items"] = json!(results);
        Err(DoltFailure::with_context(context, error))
    } else {
        Ok(DoltSuccess {
            context,
            data: json!({"items":results}),
        })
    }
}
