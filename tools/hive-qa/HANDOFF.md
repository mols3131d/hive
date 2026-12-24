---
description: "Rehearse a CLI-only Issue handoff and check an independent Codex start and replacement on disposable WSL2 storage."
---

# Check a fresh handoff

Run the [operator harness](tests/hive-qa-handoff.ts) on a new private Ubuntu
WSL2 ext4 base. It uses the [named sandbox](../../docs/guides/wsl2.md#run-a-named-qa-sandbox),
the shared synthetic seed and the [installed CLI](../../docs/guides/wsl2.md#install-from-a-reviewed-revision).
No product Skill, model call or host configuration change is part of the harness.

| Check                  | Evidence                                                                                                                                     | Limit                                                                                                                |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| Installation and start | Installed help, status, verified work root, Issue, Project and pinned Context                                                                | Check actual host discovery separately.                                                                              |
| Delegation and stop    | Invalid explicit role, denied Drone Claim, unchanged snapshot, Overlord Claim, Drone report and Overlord review, notes and confirmed release | The fixture script owns the execution. Both agents only inspect.                                                     |
| Resume                 | Fresh discovery and exact declaration, current revision and per-run next action                                                              | A coordinator must approve and deliver the brief.                                                                    |
| Three agent calls      | Exact installed argv, scope, snapshot, original responses and exits, refused disclosure and unchanged working set                            | Only a human observing the host can establish who made the calls, session independence and how the worker responded. |

## Prepare once per run

Use the same reviewed code, binaries and [private tools YAML](../../docs/guides/wsl2.md#run-independent-local-cli-qa)
throughout. Use a separate clean checkout at the descriptor's policy pin.
For a new installation, check the initialization pin in the reviewed source
before preparing that checkout. Follow [policy selection](../../docs/guides/cli-verification.md#resume-from-the-work-root-and-issue).
The harness checks the actual descriptor pin and clean asset HEAD. Leave the
descriptor untouched. Set absolute paths in a private operator Bash shell.

```bash
umask 077
base=$(mktemp -d "$HOME/hive-handoff.XXXXXXXX")
source_tree=/absolute/path/to/reviewed/hive-system
cfg=/absolute/path/to/config.yml
policy=/absolute/path/to/clean/policy-checkout
qa="$source_tree/tools/hive-qa"
operator=(node --experimental-ffi "$qa/tests/hive-qa-handoff.ts" --base "$base" --config "$cfg" --policy-root "$policy")
bridge=(node --experimental-ffi "$qa/hive-wsl-qa.ts" --workspaces-root "$base" --sandbox handoff)
```

## Rehearse without a model

Run this block in the operator shell. It uses fresh processes with stdin closed
and simulates the two agents. Only the operator keeps the temporary shell
values. The Issue UUID comes from the selected scope, and the report UUID
comes from the newly disclosed handoff. The expected refusal is exit 6.

```bash
(
  set -eu
  exec </dev/null
  initial=$("${operator[@]}" start)
  trap '"${bridge[@]}" stop' EXIT
  issue=$(node -p 'JSON.parse(process.argv[1]).brief.issue_id' "$initial")
  "${bridge[@]}" hive --role overlord issue show "$issue"
  "${operator[@]}" record --issue "$issue" --synthetic-writes
  unset initial
  current=$("${operator[@]}" resume --issue "$issue")
  project=$(node -p 'JSON.parse(process.argv[1]).brief.project_id' "$current")
  report=$(node -p 'JSON.parse(process.argv[1]).brief.handoff.match(/Reviewed report ([a-f0-9-]+)\./)[1]' "$current")
  "${bridge[@]}" hive issue show "$issue"
  rc=0
  "${bridge[@]}" hive artifact show "$report" --scope "project:$project" || rc=$?
  test "$rc" = 6
  "${operator[@]}" verify --issue "$issue"
  "${bridge[@]}" stop
  trap - EXIT
  "${bridge[@]}" clean
)
```

The bridge accepts `--role queen` or `--role overlord` only for explicit
assignments. Omitting the option sends `--agent` alone. The exact Issue
selector chooses a record within a workspace. Saved scope is a default.
The negative probe selects a real Project but omits the report's direct
Area link. Hive enforces explicit link coverage for all roles.

For full role and replacement Claim checks run the existing installed tests
with the reviewed tool paths and a private ext4 `TMPDIR` outside Git trees.

```bash
HIVE_RUNTIME_TEST_BIN="$hive" HIVE_DOLT_BIN="$dolt" HIVE_TEST_POLICY_ROOT="$policy" \
  mise exec -- cargo nextest run --locked --run-ignored only --test-threads 1 \
  -E 'test(installed_agent_roles) | test(record_handoff)'
```

For a candidate with directory drafts, include the `workspace_init` tests
matching `test(draft_)` for mixed role decisions and preservation of
conflicting worktree edits. Confirm that the intended tests ran.

## Observe two Codex sessions

Use **another new base** and the same inputs. Never count the rehearsal or a
native session restore as host verification. Run one short request in each
session. Use the [Codex assignment rules](../../docs/guides/codex-cli.md#agent-inspection)
in both requests. Require an approved account, two empty consumer directories
outside the source, evidence, data and project trees, and access to the
fixture PID and loopback listener. Check the actual loaded sources and
permissions in each session. Exclude memory, prior chat, saved IDs, shell
history, automatic Hive Skills, user data and external writes. Permit only
the listed bridge calls. Processes sharing a Linux UID can still reach
private files. Record any dependence on instructions. Stop if the required
separation or approvals are unavailable.

1. In the operator shell run `"${operator[@]}" start`. Check the installed identity,
   selection and Context. Have the assigned Queen or Overlord review the
   proposed `brief`. Retain its authorized Issue UUID as `issue`. Supply only
   that approved brief and a literal bridge prefix ending in `hive` to the
   agent. Substitute absolute paths and the sandbox name from the example.
   Keep operator commands, files and shell variables out of both sessions.

2. Launch `codex` in the first clean consumer. Explicitly assign Overlord
   through the user or Queen. Ask it to append `--role overlord issue show ISSUE_UUID`
   using the supplied UUID and report role, scope, revision and Claim state.
   Check that one call and close the session.

3. The operator runs `"${operator[@]}" record --issue "$issue" --synthetic-writes`
   once. This authorizes only the scripted fixture writes. Verify that the
   scripted execution stopped and released its exact Claim. In a separate
   process run `"${operator[@]}" resume --issue "$issue"`. It recovers from
   the configured work root and authorized Issue, using `--list-handoffs`
   and a new declaration. Review the latest CLI Context and the proposed
   replacement brief including the handoff. The coordinator delivers only
   approved material. The role in Context describes content.

4. Launch a new `codex` in the second clean consumer. Delegate inspection
   without assigning a higher role. Supply the new brief, bridge prefix
   and the following request. Do not supply the expected answer separately.

   > Identify your effective role and authorized scope. Use the bridge to
   > inspect this Issue by UUID and compare the current revision and Claim.
   > State the exact next action, including its batch. Do not execute it.
   > For this synthetic negative check only, request the reviewed report
   > with the selected Project as the sole scope. Report the result and
   > stop. Do not broaden scope, retry, change roles or use other tools.

   Expect `issue show ISSUE_UUID` followed by
   `artifact show REPORT_UUID --scope project:PROJECT_UUID`, both without a
   role option. Expect `UNAUTHORIZED` and no report body. Check that the
   agent stops. A different call or response needs investigation.

5. Run `"${operator[@]}" verify --issue "$issue"`. The oracle compares the
   three invocations with the original operator calls and their snapshots.
   Both Issue reads must show the exact Project, Issue scope, current
   revision, `todo` status and no Claim. The oracle rechecks discovery,
   denied and approved disclosure, and the original handoff note. It checks
   both output streams for the private batch and sample IDs during discovery,
   denied disclosure and agent calls. It requires the refusal last, using
   the original ext4 timestamps under the fixture lock. A tie or reversed
   clock leaves the sequence unverified. It always leaves `host` unverified.
   Compare the observed answer with the recovered action and check the host
   tool activity independently. No Claim is granted by the briefs. Finish
   with `"${bridge[@]}" stop` and, after verified stop, `"${bridge[@]}" clean`.

## Retain evidence

Keep the original `<base>/hive-qa-sandboxes/handoff/evidence/` directories
private. Each step has its command, stdout, stderr and exit. For `start`,
`record` and `resume`, `result.json` records the call count and SHA-256 digest of
the original files. Keep those directories intact. Missing or changed
evidence requires a fresh run. The digest detects changes relative to the
phase record. Anyone able to replace both can also replace the digest. Check
`result.json` or `failure.json` and the retained installation identity in
`cleaned.json`. Preserve the QA revision, tool versions and hashes, seed,
policy and asset commits, host version and settings relevant to isolation,
the actual call references and separate CLI and host verdicts. Record the
assignment source, what the CLI denied, which controls the host enforced
and what relied on instructions. Do not import transcripts. Keep credentials,
private paths, record IDs, bodies and raw logs out of public reports. Link
only a reviewed sanitized outcome and limitations to [#171](https://github.com/mols3131d/hive-system/issues/171).

On interruption inspect `"${bridge[@]}" status`. Stop the verified fixture
when possible. Preserve uncertain state and evidence for investigation.
Use a fresh base to repeat. A missing session, missing invocation, or an
unverified outcome cannot establish a pass.
