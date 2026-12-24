---
description: "Diagnose an installed Hive invocation, interpret the optional stderr event and reproduce failures on synthetic data."
---

# Diagnose a Hive invocation

Set `HIVE_DIAGNOSTICS=1` for one Hive process. Other values and an unset variable leave diagnostics off. The installed binary and development builds use the same switch. Hive adds one compact JSON line to stderr on completion, with no diagnostic files, background collector or upload. With `--json`, stdout still carries the v2 response. Keep both streams separate and check the original exit status.

## Locate the failure

1. Keep the original response and exit status private. Record the installed version, source revision if known, OS, filesystem, command name and assigned role. Reproduce a read with the same selection. For a mutation, inspect state first. Never repeat a write just to obtain a diagnostic.
2. Read `stage`, `error_code` and `next_step`. An agent denied at `authorization` should refer the operation to the authorized operator. Keep the original role restrictions in place.
3. As the operator, check the selection and local runtime evidence. Set `workspace` to the intended root and run only the checks you need.

```sh
HIVE_DIAGNOSTICS=1 hive --json config show --scope workspace --workspace "$workspace"
HIVE_DIAGNOSTICS=1 hive --json workspace status --workspace "$workspace"
HIVE_DIAGNOSTICS=1 hive --json workspace doctor --workspace "$workspace"
```

For a configured invocation, run `hive --json config show --scope work-root` inside its work root with the original overrides. Use `--verify-runtime` to check the registered endpoint. Offline status can report a pending request even when status itself succeeds. See [CLI verification](cli-verification.md#dolt-workspace-initialization) for authenticated checks and their limits.

**Exit 8 requires reconciliation.** For `COMMIT_UNCERTAIN`, preserve the request, receipt evidence and markers. Check [operation show](cli-verification.md#verify-execution-ownership) where supported and follow the [verified recovery procedure](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery). A missing receipt alone cannot establish rollback. For `UNKNOWN_WRITE_OUTCOME`, inspect the affected publication destination and the command's recovery instructions before considering a retry. In a multi-item command, check each result even on a nonzero exit.

## Read the event

A QA consumer should preserve the raw stdout, stderr and exit status for each run in its private evidence store. Find a complete UTF-8 stderr line with `event` equal to `hive.diagnostic` and `version` equal to `1`. Reference that line and its `invocation_id` in a short failure summary alongside the stage, outcome, code and elapsed time. Keep the original evidence if the event is missing, ambiguous or unsupported. A crash, interrupted process or unavailable stderr can prevent delivery.

| Field                                | Meaning                                                                                                                                                                                                                                            |
| ------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `invocation_id`                      | Fresh 16-digit lowercase hexadecimal correlation token. Use only to link the event to that process's evidence. It has no authority and cannot be used as a request ID or workflow `--invocation-id`.                                               |
| `command`, `role`                    | Registered command and effective CLI mode when known. Roles are `operator`, `queen`, `overlord` and `drone`.                                                                                                                                       |
| `stage`, `elapsed_us`, `stages`      | Last instrumented stage, total monotonic microseconds from parsing through response output, and ordered intervals with `stage` and `elapsed_us`. Each interval runs until the next stage or completion. Stages can recur and do not imply success. |
| `outcome`, `error_code`, `next_step` | Command result of `success`, `failure` or `uncertain`. Errors include the existing typed code and a suggested diagnostic step. A failed command can have durable effects.                                                                          |
| `response_written`                   | Whether Hive wrote the original response. If false, the process exits 1 even if a write succeeded. Verify the result before acting.                                                                                                                |
| `pending_observed`                   | When true, Hive saw a pending marker during a check. The marker may since have changed. Omission gives no evidence of absence.                                                                                                                     |
| `receipts`, `recoveries`             | Optional counts of verified current receipts (`confirmed`, `replayed`) and completed pending-request resolutions (`confirmed`, `rolled_back`). A prior request can roll back while the current request replays successfully.                       |

Stage names are `parse`, `authorization`, `operation`, `configuration`, `target`, `runtime`, `tools`, `connect`, `snapshot`, `database`, `validation`, `workflow`, `receipt`, `write`, `commit`, `confirmation` and `recovery`. The event is bounded to 4096 bytes including the newline. If more than 32 intervals occur, `truncated: true` retains the first 31 and the last, plus total time.

Only the event uses this restricted field set. Existing text errors, Cargo messages and command responses may contain private paths, references or content. Never forward entire streams, evidence files, credentials, raw arguments or environment dumps to an agent or public issue.

## Reproduce on disposable data

Follow the [WSL2 installation runbook](wsl2.md#install-from-a-reviewed-revision). From the matching source checkout, use the absolute paths to the reviewed binaries and a private Linux ext4 `TMPDIR` outside Git trees. The first suite compares enabled and disabled invocations. The second creates a synthetic Artifact, holds a pending session open, then checks recovery and replay against the original commit.

```sh
HIVE_RUNTIME_TEST_BIN="$hive" cargo nextest run --locked --test diagnostics
HIVE_RUNTIME_TEST_BIN="$hive" HIVE_DOLT_BIN="$dolt" \
  cargo nextest run --locked --test dolt_validation --run-ignored only -E 'test(installed_diagnostics)'
```
