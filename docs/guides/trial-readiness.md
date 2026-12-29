---
description: "Assess an installed candidate before setup or work, and separate local observations from the decision to start a limited trial."
---

# Assess a limited Hive trial

The developer decides whether to start. Keep the assessment read-only. Never initialize, start, repair, write, promote, call an agent or upload evidence during the checks. Use a private shell with tracing off. Keep raw output and the association between an invocation and its exact inputs private.

## Decision table

For each required row, record its expected result, observation, source and time, status and next action. Keep every failure visible. A missing row is unverified.

| Status       | Interpretation                                                                                  | Next action                                               |
| ------------ | ----------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `pass`       | Current evidence matches the intended target and expected result                                | Count only that row for this stage                        |
| `fail`       | An assertion failed, such as a wrong policy pin, dirty working set or invalid record            | Stop and compare the failure with the approved target     |
| `blocked`    | A prerequisite is missing, such as a saved scope, assignment or resolution of a pending request | Have the responsible operator address it separately       |
| `unverified` | Evidence is absent, stale, incomplete, interrupted or uncertain                                 | Obtain fresh evidence and repeat the affected observation |

| Required stage                      | Expected observation and source                                                                                                       | If incomplete                                             |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| Candidate                           | Reviewed installation record and local checks agree on the full source SHA, installed SHA-256, native tools and supported environment | Reconcile the installation record                         |
| Before setup, for a new target only | Empty target preflight passes on the intended filesystem                                                                              | Check the target privately and leave existing data intact |
| Before work                         | One fresh local observation passes every check below for the approved work                                                            | Follow the first unresolved check's next action           |
| Host and authority                  | The owner confirms the current host, actor, work assignment, allowed actions and disclosure scope                                     | Obtain current confirmation from the owner                |
| Candidate rehearsal                 | All required scenarios below have matching, complete evidence                                                                         | Request the missing or changed scenario from its verifier |

A successful empty-target check supports initialization only. A local pass covers the current observation only. Only matching passes for **every applicable required row** support a manual start decision. Optional diagnostics have no vote. Record actual use separately in [#124](https://github.com/mols3131d/hive-system/issues/124) and release acceptance in [#15](https://github.com/mols3131d/hive-system/issues/15).

## Candidate and setup

Reuse the private paths and variables from the [WSL2 runbook](wsl2.md#install-from-a-reviewed-revision). Compare the exact installation record with the locally selected binaries. Verify the approved Git and Dolt paths on PATH, Dolt 2.7.6, WSL2, Linux ext4, private HOME and XDG roots, and the required runtime facilities. A version string alone cannot bind a binary to a source revision.

```bash
set +x
"$hive" --version
sha256sum "$hive" "$dolt"
git --version
uname -r
findmnt -T "$ws" -no FSTYPE
```

For a **new, existing empty directory** only, run `"$hive" --json workspace doctor --target "$ws"`. Check exit zero and the successful target and tool observations. The preflight uses temporary space for tool checks. Skip it for an initialized workspace. Never empty a directory to satisfy it.

## Before work on an existing workspace

Use the operator shell inside the intended work root. Reuse the independently approved `ws`, `id`, `db` and `port` from the current registration and launch, and the [Context inputs](cli-verification.md#resume-from-the-work-root-and-issue). Confirm the canonical absolute paths, exact lowercase Area, Project and Issue UUIDv7s, actor, reviewed policy checkout and clean asset commit with the owner. Never derive the expected target from an unchecked default or a rehearsal fixture.

```bash
cd "$work_root" || exit 1
readiness=(
  "$hive" --json workspace readiness
  --work-root "$work_root" --workspace "$ws" --workspace-id "$id"
  --database "$db" --port "$port"
  --area "$area_id" --project "$project_id" --issue "$issue_id"
  --policy-root "$policy_root" --asset-commit "$asset_commit"
  --actor "$actor"
)
# To verify a registered Bot, enable the following line with its approved UUID.
# readiness+=(--bot "$bot_id")
# For applicable Directives, enable the following line with verified receipts.
# readiness+=(--evidence-file "$receipt_file")
"${readiness[@]}"
```

Append any required arguments to the array **before** invoking it. Database and port are optional assertions when using the registered endpoint. Bot selection is optional. Keep the actor and other selectors explicit. They cannot override the saved scope. The command uses the owned reader on Linux and rejects agent mode. It never requests body declarations. Supply only `directive_receipts` in the [versioned evidence file](cli-verification.md#v2-current-context). Any later body disclosure needs its own approved Context invocation and evidence. Reference discovery cannot authenticate a human or grant execution authority.

The report omits paths, identifiers, launch nonces, credentials, bodies and reference lists. Match it to the exact live invocation.

Inspect the v2 `workspace readiness` envelope. A successful observation is in `data`. A failed observation exits nonzero with the report in `context`. The UTC `observed_at` is the instant used for Directive applicability under the lifecycle lock. It is null when no guarded observation survives. A parse error, denial or interruption can leave no report. Without `--json`, inspect the same check rows on stdout for success or stderr for failure.

| Check         | What a pass establishes                                                                                                                                          |
| ------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `selection`   | Saved work root, workspace path, descriptor UUID and scope match the assertions                                                                                  |
| `runtime`     | Registration, process, store lock, listener and authenticated database identity belong to one owned launch                                                       |
| `pending`     | No unresolved request marker is present                                                                                                                          |
| `working_set` | The selected main HEAD matches the snapshot with clean staged and working changes                                                                                |
| `validation`  | The committed workspace validator reports no violations                                                                                                          |
| `context`     | The exact Issue belongs to the Area and Project, and reference discovery succeeds with the pinned policy, selected assets and applicable receipts                |
| `issue_ready` | The exact `todo` feature, task or bug has no ready-query blockers. The Issue and its completed prerequisites pass Claim metadata checks. Epics cannot be claimed |
| `stability`   | The selected root and scope, clean HEAD, launch and pending state survive final checks under the shared lifecycle lock                                           |

A successful `workspace status` or authenticated `workspace doctor` can still report unknown state or unverified ownership. Inspect these separately if needed. A stopped runtime and wrong port can both yield `AUTHORITY_UNVERIFIED`. Keep the cause unverified without further evidence. An independently confirmed stop is a blocker. Separate reads can match across a same-port restart, including the commit. An empty ready page or a UUID in another title proves nothing about the target.

### Automation

Use one fresh invocation. Never accept a saved report as input. This optional Python 3.11+ example runs the array above and returns zero only for a complete **local** pass. A timeout, unexpected envelope or out-of-window timestamp leaves the observation unverified. Use the check rows for diagnosis. Repeat the entire local observation after a restart or any change to the candidate, configuration, authority, pins, data or scope.

```bash
python3 -IB - "${readiness[@]}" <<'PY'
import datetime as dt
import json
import subprocess
import sys

required = {
    "selection": "matched", "runtime": "owned", "pending": "absent", "working_set": "clean",
    "validation": "valid", "context": "verified", "issue_ready": "ready", "stability": "rechecked",
}

def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError()
    return result

try:
    start = dt.datetime.now(dt.timezone.utc)
    run = subprocess.run(sys.argv[1:], stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    end = dt.datetime.now(dt.timezone.utc)
    result = json.loads(run.stdout, object_pairs_hook=unique)
    data = result["data"]
    rows = data["checks"]
    stamp = dt.datetime.fromisoformat(data["observed_at"])
    valid = (
        run.returncode == 0 and result["ok"] is True and result["schema_version"] == 2
        and set(result) == {"ok", "command", "schema_version", "data", "warnings"}
        and result["command"] == "workspace readiness" and result["warnings"] == []
        and set(data) == {"phase", "local_only", "observed_at", "status", "checks"}
        and data["phase"] == "before_work" and data["local_only"] is True
        and data["status"] == "pass" and start <= stamp <= end
        and isinstance(rows, list)
        and [(r["check"], r["observed"]) for r in rows] == list(required.items())
        and all(set(r) == {"check", "expected", "observed", "source", "status", "next_action"}
                and r["status"] == "pass"
                and all(isinstance(r[k], str) and r[k].strip()
                        for k in ("expected", "source", "next_action")) for r in rows)
    )
except (OSError, subprocess.SubprocessError, ValueError, LookupError, TypeError):
    valid = False
print("Local observation passed" if valid else "No verified local pass")
sys.exit(0 if valid else 1)
PY
```

## Separate rehearsal evidence

Review existing private QA records. Bind each result to its original invocation, candidate SHA and installed digest, tools, environment, scenario, expected and observed outcomes and completion evidence. Mark stale or differently scoped evidence unverified. Reuse matching rows and repeat only affected scenarios in a separately authorized rehearsal. Never copy a fixture's identity, credentials or authority into a work session.

| Required evidence                                                                | What to verify                                                                                                                                                                                                                 |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| [First use](https://github.com/mols3131d/hive-system/issues/169)                 | Empty start, explicit approvals, exact work selection, interruption, fresh shell and restart with the installed candidate                                                                                                      |
| [Scoped host observation](https://github.com/mols3131d/hive-system/issues/134)   | Fresh Codex session, assigned actor, limited scope, intended action and refusal outside authority                                                                                                                              |
| [D01–D05](../architecture/dolt-mvp-contract.md#minimal-dogfooding-acceptance-34) | D01 private recall and exclusion, D02 progress through verified stop, release, fresh Claim, submission and independent review, D03 independent Bots and sessions, D04 internal draft and publication boundary, D05 portability |
| Shutdown and [paired restore](wsl2.md)                                           | Verified process exit, backup integrity, matching DB and asset revisions, conversation inclusion rules, separate inactive restore and unchanged active registration                                                            |

Distinguish synthetic checks, installed CLI exercises and observed host behavior. Record any gaps and keep the trial on hold until all required evidence is current. Share only sanitized summaries.
