use std::io::{self, Write};
use std::process::ExitCode;

use serde::Serialize;
use serde_json::Value;

use crate::cli::Format;

const SCHEMA_VERSION: u8 = 2;
use crate::error::HiveError;

#[derive(Serialize)]
struct Envelope<'a> {
    schema_version: u8,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<&'a Value>,
    #[serde(flatten)]
    outcome: Outcome<'a>,
    warnings: &'a [&'a str],
}

#[derive(Serialize)]
#[serde(untagged)]
enum Outcome<'a> {
    Success { data: &'a Value },
    Failure { error: &'a HiveError },
}

pub(crate) fn success(
    format: Format,
    command: &str,
    context: Option<&Value>,
    data: &Value,
) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let written = match format {
        Format::Text => {
            let scope = context.map(serde_json::to_string_pretty).transpose();
            let text = serde_json::to_string_pretty(data);
            match (scope, text) {
                (Ok(Some(scope)), Ok(text)) => {
                    writeln!(stdout, "{command}\n\nContext\n{scope}\n\nResult\n{text}").is_ok()
                }
                (Ok(None), Ok(text)) => writeln!(stdout, "{command}\n{text}").is_ok(),
                _ => false,
            }
        }
        Format::Json => write_json(
            &mut stdout,
            &Envelope {
                schema_version: SCHEMA_VERSION,
                ok: true,
                command: Some(command),
                context,
                outcome: Outcome::Success { data },
                warnings: &[],
            },
        ),
    };
    let written = written && stdout.flush().is_ok();
    drop(stdout);
    crate::diagnostics::finish(Some(command), None, written);
    if written {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn write_json(output: &mut impl Write, envelope: &Envelope<'_>) -> bool {
    serde_json::to_writer(&mut *output, envelope).is_ok() && writeln!(output).is_ok()
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn context_json_bytes(context: &Value, data: &Value) -> Result<usize, HiveError> {
    let envelope = Envelope {
        schema_version: SCHEMA_VERSION,
        ok: true,
        command: Some("context resolve"),
        context: Some(context),
        outcome: Outcome::Success { data },
        warnings: &[],
    };
    serde_json::to_vec(&envelope)
        .map(|bytes| bytes.len() + 1)
        .map_err(|_| {
            HiveError::new(
                crate::error::ErrorCode::InternalError,
                "Could not encode the context envelope.",
            )
        })
}

// A v1 draft still decodes to its original record type. Only the public
// discriminator changes. Paths and request content remain opaque.
#[cfg(target_os = "linux")]
pub(crate) fn draft_records(data: &mut Value) {
    fn project(record: &mut Value) {
        if record["record"] == "issue" {
            record["record"] = Value::from("task");
        }
    }
    project(data);
    if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
        items.iter_mut().for_each(project);
    }
}

#[cfg(target_os = "linux")]
fn recovery(command: Option<&str>, mut error: HiveError) -> HiveError {
    use crate::error::ErrorCode::*;
    let Some(command) = command else { return error };
    let task = command.starts_with("task ");
    let draft = command == "draft apply";
    if !(task || draft || command == "project add-task" || command == "operation show") {
        return error;
    }
    let hint = match error.code {
        StaleRevision if draft => {
            "Run hive draft status and compare the draft with the current record before preparing a fresh edit."
        }
        StaleRevision | ConcurrentChange if task => {
            "Run hive task show and review the latest state and revision before preparing another write."
        }
        StaleRevision if command == "project add-task" => {
            "Read both Project and Task again and review both revisions."
        }
        Blocked => "Inspect dependencies, children and holds with hive task show before retrying.",
        RequestConflict => {
            "Compare the original request and inputs. Use a fresh request ID for changed work."
        }
        CommitUncertain | UnknownWriteOutcome => {
            "Preserve the original request ID and inputs. Verify the outcome before retrying the identical request. Use hive operation show where supported."
        }
        AuthorityUnverified if task => {
            "Check current scope, actor and evidence with the authorized operator before retrying."
        }
        _ => return error,
    };
    error.add_hint(hint);
    error
}

pub(crate) fn failure(
    format: Format,
    command: Option<&str>,
    context: Option<&Value>,
    error: HiveError,
) -> ExitCode {
    #[cfg(target_os = "linux")]
    let error = recovery(command, error);
    let written = match format {
        Format::Text => write_failure(io::stderr().lock(), &error).is_ok(),
        Format::Json => {
            let envelope = Envelope {
                schema_version: SCHEMA_VERSION,
                ok: false,
                command,
                context,
                outcome: Outcome::Failure { error: &error },
                warnings: &[],
            };
            let mut stdout = io::stdout().lock();
            write_json(&mut stdout, &envelope) && stdout.flush().is_ok()
        }
    };
    crate::diagnostics::finish(command, Some(error.code), written);
    if written {
        ExitCode::from(error.code.exit_status())
    } else {
        ExitCode::FAILURE
    }
}

fn write_failure(mut output: impl Write, error: &HiveError) -> io::Result<()> {
    writeln!(output, "error: {error}")?;
    #[cfg(unix)]
    if let Some(input) = &error.input {
        writeln!(output, "Selected input {} ({})", input.kind, input.source)?;
    }
    #[cfg(unix)]
    if let Some((candidates, truncated)) = error.area_candidates() {
        for area in candidates {
            writeln!(output, "{} ({})", area.id, area.slug)?;
        }
        if truncated {
            writeln!(output, "More linked Areas were found.")?;
        }
    }
    let Some((diagnostics, truncated)) = error.record_diagnostics() else {
        return Ok(());
    };
    for diagnostic in diagnostics {
        write!(output, "{} ({})", diagnostic.code, diagnostic.table)?;
        for id in &diagnostic.record_ids {
            write!(output, " {id}")?;
        }
        writeln!(output, " — {}", diagnostic.message)?;
    }
    if truncated {
        writeln!(output, "More record violations were found.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Envelope, Outcome, SCHEMA_VERSION};

    #[test]
    fn success_preserves_the_scope_data_and_warning_fields() {
        let context = json!({"project_id": "example-project", "view": "working-tree"});
        let data = json!({"items": [], "truncated": false});
        let envelope = Envelope {
            schema_version: SCHEMA_VERSION,
            ok: true,
            command: Some("task list"),
            context: Some(&context),
            outcome: Outcome::Success { data: &data },
            warnings: &[],
        };

        assert_eq!(
            serde_json::to_value(envelope).unwrap(),
            json!({"schema_version": 2, "ok": true, "command": "task list", "context": context, "data": data, "warnings": []}),
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_draft_paths_and_user_data_are_opaque() {
        let mut draft = json!({"record":"issue","path":".local/hive/issues/issue.md",
            "request":{"content":{"name":"issue.md","title":"issue","schema":{"skills":["issue"]}}}});
        let mut status = json!({"items":[draft, {"record":"artifact"}]});
        let original = draft.clone();
        super::draft_records(&mut draft);
        super::draft_records(&mut status);
        assert_eq!(draft["record"], "task");
        assert_eq!(draft["path"], original["path"]);
        assert_eq!(draft["request"], original["request"]);
        assert_eq!(status["items"][0], draft);
        assert_eq!(status["items"][1]["record"], "artifact");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn draft_recovery_keeps_each_outcome_on_its_own_line() {
        use crate::error::{ErrorCode, HiveError};
        let mut error = HiveError::new(ErrorCode::CommitUncertain, "Outcome uncertain.");
        let rows = [
            "01900000-0000-7000-8000-000000000001 failed",
            "01900000-0000-7000-8000-000000000002 uncertain",
            "01900000-0000-7000-8000-000000000003 not_attempted",
        ];
        error.add_hint(&format!("Request outcomes\n{}", rows.join("\n")));
        let error = super::recovery(Some("draft apply"), error);
        let mut text = Vec::new();
        super::write_failure(&mut text, &error).unwrap();
        let text = String::from_utf8(text).unwrap();
        let mut lines = text.lines().skip(1);
        for row in rows {
            assert_eq!(lines.next(), Some(row));
        }
        assert!(lines.next().unwrap().contains("original request ID"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_preserves_exit_status_and_human_next_step() {
        use crate::error::{ErrorCode, HiveError};
        for (code, expected) in [
            (ErrorCode::StaleRevision, "task show"),
            (ErrorCode::CommitUncertain, "original request ID"),
            (ErrorCode::Blocked, "dependencies"),
            (ErrorCode::RequestConflict, "changed work"),
            (ErrorCode::AuthorityUnverified, "operator"),
        ] {
            let error = super::recovery(Some("task submit"), HiveError::new(code, "Failed."));
            assert_eq!(error.code.exit_status(), code.exit_status());
            assert!(error.to_string().contains(expected));
        }
    }
}
