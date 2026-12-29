use serde::Serialize;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum ErrorCode {
    InternalError,
    InvalidArgument,
    InvalidConfig,
    AmbiguousScope,
    ContextLimit,
    NotFound,
    InvalidRecord,
    InvalidTransition,
    Blocked,
    IncompatiblePolicy,
    SchemaIncompatible,
    ConstraintViolation,
    AlreadyExists,
    RequestConflict,
    AlreadyClaimed,
    ClaimConflict,
    ClaimMismatch,
    StaleRevision,
    StaleCursor,
    ConcurrentChange,
    LockBusy,
    DirtyConflict,
    Unauthorized,
    AuthorityUnverified,
    RuntimeUnavailable,
    ObjectUnavailable,
    PolicyUnavailable,
    IoError,
    NotImplemented,
    UnknownWriteOutcome,
    CommitUncertain,
}

impl ErrorCode {
    pub(crate) const fn exit_status(self) -> u8 {
        match self {
            Self::InternalError => 1,
            Self::InvalidArgument
            | Self::InvalidConfig
            | Self::AmbiguousScope
            | Self::ContextLimit => 2,
            Self::NotFound => 3,
            Self::InvalidRecord
            | Self::Blocked
            | Self::InvalidTransition
            | Self::IncompatiblePolicy
            | Self::SchemaIncompatible
            | Self::ConstraintViolation => 4,
            Self::AlreadyExists
            | Self::RequestConflict
            | Self::ClaimConflict
            | Self::AlreadyClaimed
            | Self::ClaimMismatch
            | Self::StaleRevision
            | Self::StaleCursor
            | Self::ConcurrentChange
            | Self::LockBusy
            | Self::DirtyConflict => 5,
            Self::Unauthorized => 6,
            Self::AuthorityUnverified
            | Self::RuntimeUnavailable
            | Self::ObjectUnavailable
            | Self::PolicyUnavailable
            | Self::IoError
            | Self::NotImplemented => 7,
            Self::UnknownWriteOutcome | Self::CommitUncertain => 8,
        }
    }
}

#[derive(Clone, Debug, Error, Serialize)]
#[error("{message}")]
pub(crate) struct HiveError {
    pub(crate) code: ErrorCode,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<ErrorDetails>,
    #[cfg(unix)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) input: Option<Box<ErrorInput>>,
}

#[cfg(target_os = "linux")]
pub(crate) fn pending_commit_uncertain() -> HiveError {
    HiveError::new(
        ErrorCode::CommitUncertain,
        "The pending Dolt write outcome could not be established.",
    )
}

#[cfg(unix)]
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ErrorInput {
    pub(crate) kind: &'static str,
    pub(crate) source: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
enum ErrorDetails {
    #[cfg(target_os = "linux")]
    Blockers {
        blockers: Vec<crate::dolt::issue::transition::Blocker>,
    },
    #[cfg(any(test, unix))]
    ContextReference { kind: &'static str, id: String },
    Records {
        diagnostics: Vec<RecordDiagnostic>,
        truncated: bool,
    },
    #[cfg(unix)]
    Areas {
        candidates: Vec<AreaCandidate>,
        truncated: bool,
    },
}

#[cfg(unix)]
#[derive(Clone, Debug, Serialize)]
pub(crate) struct AreaCandidate {
    pub(crate) id: String,
    pub(crate) slug: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct RecordDiagnostic {
    pub(crate) code: &'static str,
    pub(crate) severity: &'static str,
    pub(crate) table: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) record_ids: Vec<String>,
    pub(crate) message: &'static str,
}

impl HiveError {
    #[cfg(target_os = "linux")]
    pub(crate) fn add_hint(&mut self, hint: &str) {
        // A multiline diagnostic can end with a per-request outcome row.
        self.message.push(if self.message.contains('\n') {
            '\n'
        } else {
            ' '
        });
        self.message.push_str(hint);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn blocked(blockers: Vec<crate::dolt::issue::transition::Blocker>) -> Self {
        let mut error = Self::new(ErrorCode::Blocked, "The Task is blocked.");
        error.details = Some(ErrorDetails::Blockers { blockers });
        error
    }

    #[cfg(unix)]
    pub(crate) fn with_input(mut self, kind: &'static str, source: &'static str) -> Self {
        self.input = Some(Box::new(ErrorInput { kind, source }));
        self
    }

    #[cfg(unix)]
    pub(crate) fn ambiguous_areas(candidates: Vec<AreaCandidate>, truncated: bool) -> Self {
        Self {
            code: ErrorCode::AmbiguousScope,
            message:
                "The selected Resource is linked to multiple Areas. Select an Area with --area."
                    .into(),
            details: Some(ErrorDetails::Areas {
                candidates,
                truncated,
            }),
            input: None,
        }
    }

    #[cfg(unix)]
    pub(crate) fn area_candidates(&self) -> Option<(&[AreaCandidate], bool)> {
        match &self.details {
            Some(ErrorDetails::Areas {
                candidates,
                truncated,
            }) => Some((candidates, *truncated)),
            _ => None,
        }
    }

    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
            #[cfg(unix)]
            input: None,
        }
    }

    #[cfg(any(test, unix))]
    pub(crate) fn context_limit_ref(mut self, kind: &'static str, id: &str) -> Self {
        if matches!(self.code, ErrorCode::ContextLimit) && self.details.is_none() {
            self.details = Some(ErrorDetails::ContextReference {
                kind,
                id: id.to_owned(),
            });
        }
        self
    }

    pub(crate) fn record_violations(diagnostics: Vec<RecordDiagnostic>, truncated: bool) -> Self {
        Self {
            code: ErrorCode::ConstraintViolation,
            message: "Record validation failed at the selected Dolt commit.".to_owned(),
            details: Some(ErrorDetails::Records {
                diagnostics,
                truncated,
            }),
            #[cfg(unix)]
            input: None,
        }
    }

    pub(crate) fn record_diagnostics(&self) -> Option<(&[RecordDiagnostic], bool)> {
        match &self.details {
            Some(ErrorDetails::Records {
                diagnostics,
                truncated,
            }) => Some((diagnostics, *truncated)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    #[test]
    fn error_codes_match_their_wire_names_and_exit_statuses() {
        use ErrorCode::*;

        for (code, name, status) in [
            (InternalError, "INTERNAL_ERROR", 1),
            (InvalidArgument, "INVALID_ARGUMENT", 2),
            (InvalidConfig, "INVALID_CONFIG", 2),
            (AmbiguousScope, "AMBIGUOUS_SCOPE", 2),
            (ContextLimit, "CONTEXT_LIMIT", 2),
            (NotFound, "NOT_FOUND", 3),
            (InvalidRecord, "INVALID_RECORD", 4),
            (InvalidTransition, "INVALID_TRANSITION", 4),
            (IncompatiblePolicy, "INCOMPATIBLE_POLICY", 4),
            (AlreadyExists, "ALREADY_EXISTS", 5),
            (AlreadyClaimed, "ALREADY_CLAIMED", 5),
            (ClaimMismatch, "CLAIM_MISMATCH", 5),
            (StaleRevision, "STALE_REVISION", 5),
            (ConcurrentChange, "CONCURRENT_CHANGE", 5),
            (DirtyConflict, "DIRTY_CONFLICT", 5),
            (Unauthorized, "UNAUTHORIZED", 6),
            (ObjectUnavailable, "OBJECT_UNAVAILABLE", 7),
            (PolicyUnavailable, "POLICY_UNAVAILABLE", 7),
            (IoError, "IO_ERROR", 7),
            (NotImplemented, "NOT_IMPLEMENTED", 7),
            (UnknownWriteOutcome, "UNKNOWN_WRITE_OUTCOME", 8),
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), name);
            assert_eq!(code.exit_status(), status, "{name}");
        }
    }
}
