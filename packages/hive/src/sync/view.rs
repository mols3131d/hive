//! The only data projected from an Issue are status and a revision
//! fingerprint. Free text is supplied separately for the operator to review.
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::dolt::{DoltSuccess, is_commit_hash, is_uuid_v7};
use crate::error::{ErrorCode, HiveError};

pub(crate) fn render(
    read: &DoltSuccess,
    revision: &str,
    timestamp: &str,
    progress: &str,
    result: &str,
    handoff: &str,
    verification: &str,
) -> Result<String, HiveError> {
    let issue = &read.data["issue"];
    let id = issue["id"].as_str().unwrap_or_default();
    let status = issue["status"].as_str().unwrap_or_default();
    let commit = read.context["db_commit"].as_str().unwrap_or_default();
    if !is_uuid_v7(id)
        || !is_commit_hash(commit)
        || revision.trim().is_empty()
        || issue["revision"] != revision
        || !matches!(
            status,
            "backlog" | "todo" | "in-progress" | "review" | "done" | "cancelled"
        )
    {
        return Err(HiveError::new(
            ErrorCode::StaleRevision,
            "The selected committed Issue revision could not be verified.",
        ));
    }
    if timestamp.len() != 20
        || !timestamp.ends_with('Z')
        || timestamp.as_bytes()[10] != b'T'
        || OffsetDateTime::parse(timestamp, &Rfc3339).is_err()
        || ![progress, result, handoff, verification]
            .into_iter()
            .all(plain)
    {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Use YYYY-MM-DDTHH:MM:SSZ and short plain summaries with letters, digits, spaces, commas and sentence periods.",
        ));
    }
    let source = Sha256::digest(format!("{commit}{id}{revision}"));
    Ok(format!(
        "## Hive Issue progress\n\n\
        - Status: {status}\n\
        - Progress: {progress}\n\
        - Result: {result}\n\
        - Handoff: {handoff}\n\
        - Verification: {verification}\n\
        - Source revision (SHA-256): `{source:x}`\n\
        - Publication time: {timestamp}"
    ))
}

fn plain(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= 240
        && text.split(' ').all(|word| {
            let bare = word.strip_suffix(['.', ',']).unwrap_or(word);
            !bare.is_empty()
                && bare.len() < 32
                && bare
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ('가'..='힣').contains(&c))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn summary(revision: &str, progress: &str, stamp: &str) -> Result<String, HiveError> {
        let read = DoltSuccess {
            context: json!({"db_commit":"a".repeat(32),"workspace_id":"private"}),
            data: json!({"issue":{
                "id":"0195f1b2-5000-7000-8000-000000000001", "revision":"private-revision",
                "status":"review", "body":"private", "title":"private", "resolution_note":"private",
                "area_id":"private", "closed_by_ref":"private"
            }, "claim_id":"private", "updates":["private"], "artifacts":["private"]}),
        };
        render(
            &read,
            revision,
            stamp,
            progress,
            "Ready",
            "검토 완료",
            "Tests passed",
        )
    }

    #[test]
    fn project_only_reviewed_fields_at_the_selected_revision() {
        let stamp = "2026-12-01T00:00:00Z";
        let text = summary("private-revision", "Work complete.", stamp).unwrap();
        for visible in [
            "review",
            "Work complete.",
            "Ready",
            "검토 완료",
            "Tests passed",
            stamp,
            "SHA-256",
        ] {
            assert!(text.contains(visible));
        }
        for hidden in ["private", "0195f1b2", &"a".repeat(32)] {
            assert!(!text.contains(hidden));
        }
        assert!(summary("stale", "Work complete", stamp).is_err());
        assert!(summary("private-revision", "Work complete", "2026-02-31T00:00:00Z").is_err());
    }

    #[test]
    fn reject_markup_links_mentions_and_identifiers() {
        for text in [
            "",
            "line\nbreak",
            "@user",
            "site.example",
            "<img>",
            "`code`",
            "#12",
            "x/y",
            "0195f1b2-5000-7000-8000-000000000001",
            "a\u{202e}b",
            &"b".repeat(40),
        ] {
            assert!(!plain(text));
        }
    }
}
