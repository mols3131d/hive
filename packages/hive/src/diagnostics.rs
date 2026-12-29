//! One optional, bounded observation per CLI invocation. Keep the recorder on
//! the dispatch thread and defer all output until after the command returns.
//! Never pass argv, error messages, result data or workspace values here.

use std::cell::RefCell;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write};
use std::time::Instant;

use serde::Serialize;

use crate::cli::Caller;
use crate::error::ErrorCode;

const MAX_STAGES: usize = 32;
const MAX_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Parse,
    Authorization,
    Operation,
    Configuration,
    Target,
    Runtime,
    Tools,
    Connect,
    Snapshot,
    Database,
    Validation,
    Workflow,
    Receipt,
    Write,
    Commit,
    Confirmation,
    Recovery,
}

#[derive(Serialize)]
struct Timing {
    stage: Stage,
    elapsed_us: u64,
}

#[derive(Default, Serialize)]
struct Receipts {
    confirmed: u64,
    replayed: u64,
}

#[derive(Default, Serialize)]
struct Recoveries {
    confirmed: u64,
    rolled_back: u64,
}

struct Trace {
    start: Instant,
    last_us: u64,
    stage: Stage,
    stages: Vec<Timing>,
    truncated: bool,
    caller: Option<&'static str>,
    receipts: Receipts,
    recoveries: Recoveries,
    pending_observed: bool,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

pub(crate) fn start() {
    if std::env::var_os("HIVE_DIAGNOSTICS").is_some_and(|value| value == "1") {
        TRACE.set(Some(Trace::new()));
    }
}

impl Trace {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            last_us: 0,
            stage: Stage::Parse,
            stages: Vec::new(),
            truncated: false,
            caller: None,
            receipts: Receipts::default(),
            recoveries: Recoveries::default(),
            pending_observed: false,
        }
    }
}

fn record(update: impl FnOnce(&mut Trace)) {
    TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            update(trace);
        }
    });
}

pub(crate) fn stage(stage: Stage) {
    record(|trace| {
        if trace.stage != stage {
            trace.close_stage();
            trace.stage = stage;
        }
    });
}

pub(crate) fn authorize(caller: Caller) {
    stage(Stage::Authorization);
    record(|trace| {
        trace.caller = Some(match caller {
            Caller::Operator => "operator",
            Caller::Agent => "agent",
        });
    });
}

#[cfg(unix)]
pub(crate) fn pending_observed() {
    record(|trace| trace.pending_observed = true);
}

#[cfg(target_os = "linux")]
pub(crate) fn receipt(outcome: &'static str) {
    record(|trace| match outcome {
        "confirmed" => trace.receipts.confirmed += 1,
        "replayed" => trace.receipts.replayed += 1,
        _ => {}
    });
}

#[cfg(target_os = "linux")]
pub(crate) fn recovered(outcome: &'static str) {
    record(|trace| match outcome {
        "confirmed" => trace.recoveries.confirmed += 1,
        "rolled_back" => trace.recoveries.rolled_back += 1,
        _ => {}
    });
}

impl Trace {
    fn close_stage(&mut self) {
        let now = self.start.elapsed().as_micros() as u64;
        if self.stages.len() == MAX_STAGES {
            self.stages.pop();
            self.truncated = true;
        }
        self.stages.push(Timing {
            stage: self.stage,
            elapsed_us: now.saturating_sub(self.last_us),
        });
        self.last_us = now;
    }
}

// The command is the canonical Clap tree name from cli::matched_leaf.
pub(crate) fn finish(command: Option<&str>, error: Option<ErrorCode>, response_written: bool) {
    let Some(trace) = TRACE.take() else {
        return;
    };
    let event = summary(trace, command, error, response_written);
    if let Ok(mut bytes) = serde_json::to_vec(&event)
        && bytes.len() < MAX_BYTES
    {
        bytes.push(b'\n');
        let _ = io::stderr().lock().write_all(&bytes);
    }
}

fn summary(
    mut trace: Trace,
    command: Option<&str>,
    error: Option<ErrorCode>,
    response_written: bool,
) -> serde_json::Value {
    trace.close_stage();
    // Local correlation only. No process, request, user or machine identifier.
    let id = RandomState::new().hash_one(());
    let mut event = serde_json::json!({
        "event": "hive.diagnostic",
        "version": 1,
        "invocation_id": format!("{id:016x}"),
        "stage": trace.stage,
        "elapsed_us": trace.last_us,
        "stages": trace.stages,
        "response_written": response_written,
        "outcome": match error {
            None => "success",
            Some(ErrorCode::CommitUncertain | ErrorCode::UnknownWriteOutcome) => "uncertain",
            Some(_) => "failure",
        },
    });
    for (key, value) in [
        ("command", command.filter(|name| name.len() <= 64)),
        ("caller", trace.caller),
    ] {
        if let Some(value) = value {
            event[key] = value.into();
        }
    }
    let has_receipts = trace.receipts.confirmed != 0 || trace.receipts.replayed != 0;
    if has_receipts {
        event["receipts"] = serde_json::json!(trace.receipts);
    }
    if trace.recoveries.confirmed != 0 || trace.recoveries.rolled_back != 0 {
        event["recoveries"] = serde_json::json!(trace.recoveries);
    }
    if trace.pending_observed {
        event["pending_observed"] = true.into();
    }
    if trace.truncated {
        event["truncated"] = true.into();
    }
    if let Some(code) = error {
        event["error_code"] = serde_json::json!(code);
        // Draft apply keeps the first failure even when a later request
        // reaches a different stage. Uncertain writes still stop the batch.
        let hint = if command.is_some_and(|name| name.starts_with("sync "))
            && matches!(
                code,
                ErrorCode::AuthorityUnverified
                    | ErrorCode::UnknownWriteOutcome
                    | ErrorCode::ConcurrentChange
            ) {
            "Inspect hive sync status and verify the paired destination before retrying. Preserve the registration and all copies."
        } else if has_receipts
            && command == Some("draft apply")
            && !matches!(
                code,
                ErrorCode::CommitUncertain | ErrorCode::UnknownWriteOutcome
            )
        {
            "Compare the selected requests in context.items (JSON) or stderr (text) with hive draft status --actor REF."
        } else {
            next_step(code, trace.stage)
        };
        event["next_step"] = if has_receipts {
            format!("Review individual results. Some requests have verified receipts. {hint}")
                .into()
        } else {
            hint.into()
        };
    } else if !response_written {
        event["next_step"] = "Check the output destination. Verify any published result before repeating the command.".into();
    }
    event
}

fn next_step(code: ErrorCode, stage: Stage) -> &'static str {
    use ErrorCode::*;
    match code {
        InternalError => {
            "Keep the exit status and reproduce with synthetic inputs on the same CLI version."
        }
        InvalidArgument if stage == Stage::Connect => {
            "Check the dedicated Dolt reader account and its credential settings without sharing them."
        }
        InvalidArgument => {
            "Check the selected command's --help for required arguments and valid combinations."
        }
        InvalidConfig => {
            "Inspect the selected settings with hive config show. Check the file format and permissions."
        }
        AmbiguousScope => "Inspect hive config show and select the intended scope explicitly.",
        ContextLimit => "Narrow the requested scope or reduce the selected inputs.",
        NotFound if stage == Stage::Receipt => {
            "Verify the original request and workspace. A missing receipt does not prove rollback."
        }
        NotFound => {
            "Verify the selected workspace, scope and target with hive config show and a scoped read."
        }
        InvalidRecord | ConstraintViolation => {
            "Inspect hive validate --all at the same workspace and review the affected records."
        }
        InvalidTransition | Blocked => {
            "Inspect the Task state, dependencies and children with hive task show."
        }
        IncompatiblePolicy => "Check the workspace policy revision against the installed CLI.",
        SchemaIncompatible => {
            "Compare the descriptor, committed schema and supported versions with hive workspace doctor."
        }
        AlreadyExists => "Inspect the existing destination or record before selecting a new one.",
        RequestConflict => {
            "Compare the original request and its payload. Do not reuse its ID for a different operation."
        }
        AlreadyClaimed | ClaimConflict | ClaimMismatch => {
            "Check the current Claim ID with hive task show. Verify the execution holder with an authorized hive operation show before acting."
        }
        StaleRevision | ConcurrentChange => {
            "Read the current state again and review the change against the latest revision."
        }
        StaleCursor => "Restart the same scoped listing without the cursor.",
        LockBusy => "Check for an active workspace operation and wait for its lock to be released.",
        DirtyConflict => {
            "Inspect working changes with hive workspace doctor and the authenticated endpoint. Preserve uncommitted work."
        }
        Unauthorized if stage == Stage::Authorization => {
            "Check the permitted agent operations. Refer restricted work to the authorized operator."
        }
        Unauthorized if matches!(stage, Stage::Connect | Stage::Snapshot) => {
            "Check the selected Dolt account and its grants without sharing credentials."
        }
        Unauthorized => {
            "Review the selected scope, required permissions and current workflow evidence for this operation."
        }
        AuthorityUnverified if stage == Stage::Workflow => {
            "Check the decision, reviewed request, current scope and evidence validity with the authorized operator."
        }
        AuthorityUnverified => {
            "Verify the selected workspace with hive workspace status and check the operation's authority evidence."
        }
        RuntimeUnavailable => {
            "Check hive workspace status and hive workspace doctor for the selected workspace and endpoint."
        }
        ObjectUnavailable => {
            "Verify the referenced object and its recorded revision are available locally."
        }
        PolicyUnavailable => "Check that the pinned policy revision is available locally.",
        IoError => "Check local file permissions, free space and the selected destination.",
        NotImplemented => {
            "Check the installed CLI version and platform support for this operation."
        }
        UnknownWriteOutcome => {
            "Inspect the publication destination and preserve recovery evidence before retrying."
        }
        CommitUncertain => {
            "Do not retry or clear markers. Check hive workspace status and, for supported requests, hive operation show. Follow verified recovery."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_recovery_distinguishes_the_visible_id_from_the_authorized_holder() {
        use ErrorCode::*;
        for code in [AlreadyClaimed, ClaimConflict, ClaimMismatch] {
            let hint = next_step(code, Stage::Write);
            assert!(hint.contains("Claim ID with hive task show"));
            assert!(hint.contains("holder with an authorized hive operation show"));
        }
    }

    #[test]
    fn draft_failure_and_final_replay_can_belong_to_different_requests() {
        let mut trace = Trace::new();
        trace.stage = Stage::Receipt;
        trace.receipts.replayed = 1;
        let event = summary(trace, Some("draft apply"), Some(ErrorCode::NotFound), true);
        assert_eq!(event["error_code"], "NOT_FOUND");
        assert_eq!(event["stage"], "receipt");
        assert_eq!(event["receipts"]["replayed"], 1);
        let hint = event["next_step"].as_str().unwrap();
        assert!(!hint.contains("missing receipt"), "{hint}");
        assert!(hint.contains("context.items") && hint.contains("draft status"));
    }

    #[test]
    fn preserve_preflight_receipt_and_uncertain_write_hints() {
        use ErrorCode::*;
        let hint = |command, code, stage, confirmed| {
            let mut trace = Trace::new();
            trace.stage = stage;
            trace.receipts.confirmed = confirmed;
            summary(trace, Some(command), Some(code), true)["next_step"].clone()
        };
        for (command, code, stage) in [
            ("operation show", NotFound, Stage::Receipt),
            ("draft apply", InvalidConfig, Stage::Configuration),
            ("draft apply", RuntimeUnavailable, Stage::Runtime),
            ("draft apply", InvalidArgument, Stage::Connect),
        ] {
            assert_eq!(hint(command, code, stage, 0), next_step(code, stage));
        }
        for code in [CommitUncertain, UnknownWriteOutcome] {
            assert_eq!(
                hint("draft apply", code, Stage::Commit, 1),
                hint("task create", code, Stage::Commit, 1)
            );
        }
    }

    #[test]
    fn late_uncertainty_preserves_prior_results_with_bounded_timings() {
        TRACE.set(Some(Trace::new()));
        authorize(Caller::Agent);
        for _ in 0..100 {
            stage(Stage::Workflow);
            stage(Stage::Write);
            stage(Stage::Confirmation);
            #[cfg(target_os = "linux")]
            receipt("confirmed");
        }
        #[cfg(target_os = "linux")]
        {
            receipt("replayed");
            recovered("rolled_back");
        }
        stage(Stage::Commit);
        let event = summary(
            TRACE.take().unwrap(),
            Some("task create"),
            Some(ErrorCode::CommitUncertain),
            true,
        );
        assert_eq!(event["outcome"], "uncertain");
        assert_eq!(event["stage"], "commit");
        assert_eq!(event["stages"].as_array().unwrap().len(), MAX_STAGES);
        assert_eq!(event["stages"][MAX_STAGES - 1]["stage"], "commit");
        assert_eq!(event["truncated"], true);
        assert!(event.to_string().len() < MAX_BYTES);
        #[cfg(target_os = "linux")]
        {
            assert_eq!(event["receipts"]["confirmed"], 100);
            assert_eq!(event["receipts"]["replayed"], 1);
            assert_eq!(event["recoveries"]["rolled_back"], 1);
            assert!(
                event["next_step"]
                    .as_str()
                    .unwrap()
                    .contains("individual results")
            );
        }
    }
}
