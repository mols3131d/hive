//! Shared workflow limits, strict input decoding and timestamp checks.

mod declaration;

#[cfg(test)]
pub(super) use declaration::Locator;
pub(super) use declaration::{CurrentBinding, Declaration, Operation, RecordKind};
#[cfg(any(test, target_os = "linux"))]
pub(super) use declaration::{CurrentInput, Expected, Request, verify};

use serde::{Deserialize, de};
use serde_json::value::RawValue;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::error::{ErrorCode, HiveError};

pub(super) const MAX_DECLARATION_BYTES: usize = 16 * 1024;
const MAX_REF_BYTES: usize = 255;

pub(super) fn parse_json_object<'de, T: Deserialize<'de>, E: de::Error>(
    value: &'de RawValue,
) -> Result<T, E> {
    if !value.get().trim_start().starts_with('{') {
        return Err(E::custom("Expected a JSON object."));
    }
    // Parse the original JSON so the derived types still reject duplicate and unknown keys.
    serde_json::from_str(value.get()).map_err(E::custom)
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn format_observed_at(observed: OffsetDateTime) -> String {
    let observed = observed.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}Z",
        observed.year(),
        u8::from(observed.month()),
        observed.day(),
        observed.hour(),
        observed.minute(),
        observed.second(),
        observed.nanosecond()
    )
}

pub(super) fn parse_time(value: &str) -> Option<OffsetDateTime> {
    if value.len() > 35 {
        return None;
    }
    OffsetDateTime::parse(value, &Rfc3339).ok()
}

pub(super) fn valid_ref(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_REF_BYTES
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub(super) fn unverified() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "The current workflow evidence is unavailable, stale, or withdrawn.",
    )
}
