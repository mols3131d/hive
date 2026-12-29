---
description: "Follow to create, resume, review or deliver a Hive work bundle and retain only useful artifacts."
---

# Get started with Hive

Choose the Hive data workspace and its reviewed policy revision independently of the project you are editing. Keep the CLI and data in explicitly authorized local destinations outside external projects.

## Install the CLI

For a disposable Ubuntu WSL2 trial, start with [First ready Task](#first-ready-task) below. For a user-wide Cargo install from GitHub, see [Install the CLI](install-cli.md).

People and agents can use the installed CLI directly. See [Using Hive with Codex](codex-cli.md) for a scoped agent handoff. Existing users can [retire the old `hive-workflow` skill](#retire-the-old-hive-workflow-skill).

## First ready Task

Use synthetic data and a reviewed Hive revision. Follow the [Linux prerequisites](wsl2.md#prepare-the-linux-tools) and [isolated install](wsl2.md#install-from-a-reviewed-revision). Record the installed path, source SHA, version, digest and private ext4 `root` path. Check `"$hive" config setup --help` and `"$hive" task ready --help`. In that Bash environment, [preflight the empty target, initialize and register once](wsl2.md#initialize-and-register-once). Run the [start and authenticated checks](wsl2.md#start-inspect-and-stop) through `as_reader validate --all`. Leave the runtime running.

Check each command's exit status and JSON `ok` before continuing. Match the workspace UUID `id` to init, verify `active_root: matched`, `runtime.endpoint: committed_identity_verified`, no pending request, a clean working set in doctor and successful validation. Start proves launch ownership. Status can still report `state: unknown` and `endpoint_ownership: unverified`. Stop on a mismatch or missing proof.

### Review one write as an operator

This trial demonstrates review for all six writes on a fresh workspace. Operators and assigned agents can also run `project create` and `project add-task` directly. For a direct write, replace `preview_change` with `"$hive" --json --workspace "$workspace"` (include `--agent` for an agent) and append `--actor "$actor" --request-id "$request_id"` with a fresh UUID. Save the exact arguments before sending. Omit all review flags and skip the decision step for that write.

Set `actor` to the actual workflow actor (for example, `actor=trial-planner`). Define this Bash helper once. Each call prepares a **new** request and previews it without writing. Run one example at a time and finish its review before preparing another.

```bash
workspace="$ws"
preview_change() {
  request_id=$(</proc/sys/kernel/random/uuid)
  change=("$@" --actor "$actor" --request-id "$request_id")
  "$hive" --json --workspace "$workspace" "${change[@]}" --preview
}
```

Start at [Create or reuse the scope](#create-or-reuse-the-scope). Return here after each preview and check the workspace UUID, operation, actor, request ID, scope, expected revisions, content and effect. Read any file locally and compare its `sha256sum` with the preview. Preview verifies the runtime and normalizes inputs. It grants nothing and cannot predict success. Copy `data.review_id` to `review_id`. Keep the original arguments, file bytes, request ID and review ID private and recoverable before proceeding. For example, inspect `declare -p change review_id` locally and keep a private copy. The receipt fingerprint alone excludes the request ID.

Only an authorized operator or trusted host can declare a current decision. On refusal or withdrawal, stop or supply `--review-id "$review_id" --decision deny` or `--decision withdrawn` with that ID in place of `--preview`. Both return `AUTHORITY_UNVERIFIED` and leave no decision record. Hive does not manage revocation.

Only if approving this exact request, set these nonsecret values from your decision. For example, an operator making their own synthetic trial decisions could use the following labels.

- Set `issuer=trial-operator`, `source=trial-review` and `revision=r1` for the issuer, source and evidence revision.
- Choose authorization and evidence references for each decision, such as `authorization=trial-area` and `evidence_id=trial-1` for the first.
- Set `valid_from` and `expires_at` to your actual RFC 3339 validity interval (inclusive start, exclusive end). Use `date -u +%FT%TZ` to see the current UTC time.

Never invent another party's approval. The following command **executes the write**.

```bash
"$hive" --json --workspace "$workspace" "${change[@]}" \
  --review-id "$review_id" --decision allow \
  --authorization "$authorization" --evidence-id "$evidence_id" \
  --evidence-revision "$revision" --source-ref "$source" --issuer-ref "$issuer" \
  --valid-from "$valid_from" --expires-at "$expires_at"
```

Expect `data.outcome` to be `confirmed` for a new write and save `data.result` with the request. Only the operator can use inline decisions. For existing decisions, keep using `--evidence-file PATH` separately from preview or inline decisions. The host owns identity and permissions. Command lines can appear in process listings and shell history.

### Create or reuse the scope

Before creating records, check for a saved selection if resuming. [Reuse it safely](#resume-safely) if it matches. Otherwise look for an active root Area and active Project. Project names can repeat. Inspect authorized candidates with `area show ID` and `project show ID` on the same workspace. Set `area_id` and `project_id` from verified IDs and skip the corresponding creates. Stop if the choice is unclear.

```bash
"$hive" --json --workspace "$workspace" area list
"$hive" --json --workspace "$workspace" project list
```

Only for a missing Area, preview and [decide](#review-one-write-as-an-operator). Check that parent and expected parent revision are null. Save `data.result.area_id` as `area_id`.

```bash
preview_change area create --slug trial --name Trial
```

Only for a missing Project, do the same and save `data.result.project_id` as `project_id`. Creation assigns no shared slug.

```bash
preview_change project create --name Trial
```

In the **fresh trial only**, bind the canonical workspace path and UUID locally. Confirm `pwd -P` is the intended disposable work root. Setup saves the selection under XDG, leaving the work directory untouched. Use exact IDs here. [Readable selectors and shared Project slugs](#select-a-work-root) are separate choices.

```bash
umask 077
mkdir -p "$XDG_CONFIG_HOME/hive"
(set -C; cat > "$XDG_CONFIG_HOME/hive/scope-bindings.yml" <<EOF
version: 1
workspaces:
  - alias: trial
    workspace_id: $id
    root: "$workspace"
EOF
)
mkdir "$root/work"
cd "$root/work"
pwd -P
```

```bash
"$hive" --json config setup --work-root "$PWD" --workspace-slug trial \
  --area "$area_id" --project "$project_id"
"$hive" --json config show --scope work-root --verify-runtime
```

Match `work_root`, `workspace_root`, `workspace_id`, `area_id` and `project_id` and require `verification.scope_membership` to be `verified`. This verifies the selected records. It creates no Tasks or memberships.

### Plan one task

[Review and decide](#review-one-write-as-an-operator) after **each** `preview_change`. Copy `task_id` and `task_revision` from `data.result` on creation. The task starts in `backlog` without a Project, even here in the configured root.

```bash
preview_change task create --area "$area_id" --type task --title "Check sample total" \
  --builtin hivetask-rpi-lite
```

Check the effective `data.request.content.schema` in the preview before approving.
Lite reserves `plan.md` and `result.md`. For a larger change use
`--builtin hivetask-rpi`. For a [custom definition](../architecture/tasks.md#choose-a-schema)
use `--schema-file investigation.yml` instead. Choose exactly one source.
Repeat `--skill NAME` to append specialists in order. The subtype
`--type task` selects no workflow. Use `--file` for the Markdown body.
For local editing, [start a draft](worktree-drafts.md#start-a-file).

Supply nonblank acceptance criteria. Replace `task_revision` with `data.result.task_revision` after the update.

```bash
criteria="$root/criteria.md"
(set -C; printf '%s\n' 'The sample total equals 42.' > "$criteria")
preview_change task update "$task_id" --area "$area_id" \
  --if-match "$task_id=$task_revision" --acceptance-file "$criteria"
```

Check the intended active Project and copy `data.project.revision` to `project_revision`.

```bash
"$hive" --json project show "$project_id"
```

Add direct membership. This advances both revisions and leaves the Task in `backlog`.

```bash
preview_change project add-task "$project_id" "$task_id" --area "$area_id" \
  --if-match "$project_id=$project_revision" --if-match "$task_id=$task_revision"
```

Use **`data.result.membership.task_revision`** as `task_revision` now. Selection moves the Task to `todo`. It never adds membership.

```bash
preview_change task select "$task_id" --area "$area_id" --if-match "$task_id=$task_revision"
```

### Verify after a restart

Save the Task UUID, latest revision and `data.confirmed_commit` from selection. [Stop the owned runtime](wsl2.md#start-inspect-and-stop) and require `process_exit: pidfd_verified`. Open a fresh clean Bash shell with the **same** private `root`, HOME, XDG and tool paths. Reuse the install section's `env -i` command without creating a new root. Repeat only the start and authenticated checks with fresh launch credentials. From the operator shell verify the same selection and committed snapshot.

```bash
cd "$root/work"
"$hive" --json config show --scope work-root --verify-runtime
```

Give the assigned agent the installed path, work root, matching local environment and expected Task UUID. Run its default read there without scope overrides or reader secrets.

```bash
"$hive" --json --agent task ready
```

Check `context.workspace_id`, `context.db_commit` and `context.scope` against the verified selection and match the exact UUID and revision in `data.items`. Readiness grants no execution permission. [Stop the runtime](wsl2.md#start-inspect-and-stop) as operator when finished.

### If ready is empty

A failed read is different from an empty result. As operator, prefix these checks with `"$hive" --json`. Agents must keep the [`--agent` marker](#make-an-agent-call). Use only authorized reads at the same commit. For paged lists follow `next_cursor` with `--cursor` and the same query while `truncated` is true. Restart checks on a changed commit. Avoid widening scope with `--all`.

| Check                                                     | Interpretation                                                                                                                                                         |
| --------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Operator `config show --scope work-root --verify-runtime` | A different root, workspace, Area or Project means wrong scope. Return to the intended root. Default lists require **both** owning Area and direct Project membership. |
| `task list`                                               | An empty list means no visible members in that scope. It says nothing about work elsewhere.                                                                            |
| `task show "$task_id"` only for an authorized exact Task  | Verify `data.task.area_id`. If the expected Project is absent from an untruncated `data.projects.items`, the Task is unlinked. A truncated list cannot prove absence.  |
| `task list --status backlog`                              | Check `data.task.acceptance_criteria` with an authorized exact show. Supply criteria only if missing or blank, then select with the current `data.task.revision`.      |
| `task blocked`                                            | For an executable `todo` task check `reasons` such as `HOLD`. Report the blocker without fetching related bodies or bypassing it.                                      |

### Resume safely

- Inspect `task show '#42'` or use the exact UUID. Match the Area, Task revision and active Claim to the assignment. A missing `data.task.schema` on older work leaves ordinary notes and linked Artifacts available. Never infer a schema from the subtype. [Upgrade storage](../architecture/dolt-workspace-contract.md#storage-upgrades) explicitly before using newer storage features.
- Check the [saved Skills and local availability](../architecture/tasks.md#inspect-a-handoff) with the operator. Report disabled, missing, conflicting or mismatched Skills by name. Pause affected steps while keeping authorized records readable. Never silently substitute another Skill.
- Check `data.task.documents` against the saved names. Use a [named draft](worktree-drafts.md#choose-a-link-explicitly) only for an unwritten slot. For a bound document verify its ID and revision, then read with all required scopes. Stop on restricted access. Refresh the Task revision after adding a link.
- For an uncertain creation, preserve the original schema file, ordered Skills, body, request ID and review inputs. Reconcile the original outcome before changing anything. A changed definition under the same request ID conflicts. Never create a second Task to resolve uncertainty.
- Reuse the original root and registration. Skip completed steps, including creating the binding, work directory and criteria file. After a shell interruption [inspect the existing launch](wsl2.md#stop-after-an-interrupted-shell) before restarting. If setup succeeded or its result is uncertain, run `"$hive" --json config show --scope work-root --verify-runtime` from the original work root before new writes. If interrupted before setup, [check for the Area and Project](#create-or-reuse-the-scope) on the explicit workspace. On `ALREADY_EXISTS` inspect and reuse a matching selection. Preserve a different one and use a separate authorized root. Never overwrite existing bindings.
- Duplicate workspace aliases fail with `INVALID_CONFIG`. For `AMBIGUOUS_SCOPE`, check for conflicting selectors or a shared Project slug and a local alias naming different Projects. Confirm exact UUIDs before proceeding.
- For an uncertain direct Project write, retry the saved arguments with the same request ID and original revisions. For a reviewed write, restore the original `change` array (including its request ID), unchanged file bytes and `review_id`. Retry the same write with a current decision or matching evidence file. **Do not call `preview_change` again.** Preview refuses a pending writer. The writer reconciles before publication. `replayed` returns the original result, which can be historical. If proof is unavailable, stop and follow [workspace recovery](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery).
- Use verified IDs and `task show "$task_id"` and `project show "$project_id"` to resume at the first missing step. Never repeat creation just because the configured list is empty. On `STALE_REVISION`, inspect current revisions and changes before preparing a new request and any required decision. A changed file, including its line endings, needs a new review.

## Carry a review through a Task

Set `hive` to the installed executable and `workspace` to the registered data root. For each reviewed write, repeat the [preview and explicit decision](#review-one-write-as-an-operator). Review is optional for `project create` and `project add-task`. Use a fresh request ID for each change. Use either the same registered workspace and explicit selectors or a [saved work root](#select-a-work-root). Run configured calls inside that work root, even when passing `--work-root`. Read each input file locally before deciding. Preview identifies exact bytes with SHA-256 and omits the body. A line-ending change requires a new review. Treat content digests as private too.

| Command            | Inputs to verify                                                                                                                                                                  |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `task create`      | Owning Area, type, title, effective schema, ordered Skills and optional body. An omitted body differs from an empty file.                                                         |
| `task update`      | Exact Task revision and edits, including `--acceptance-file` before selection.                                                                                                    |
| `task select`      | Backlog Task with criteria and the latest revision, including any membership change.                                                                                              |
| `project add-task` | Project, Task, owning Area and both `--if-match ID=REV` pairs. Keep the new Task revision from `data.result.membership.task_revision`.                                            |
| `artifact create`  | Kind, title and Markdown file. To share a brief or result, use the direct Area and its latest revision. Retain the returned Artifact ID, Artifact revision and new Area revision. |
| `artifact update`  | Artifact ID and revision, matching direct Area if linked, and replacement file. Links remain unchanged.                                                                           |
| `task claim`       | Exact todo Task revision and execution holder. Retain the returned Claim ID.                                                                                                      |
| `task note`        | Active Claim, holder as actor, kind and file. Record progress and handoff separately, advancing the Task revision each time.                                                      |
| `task release`     | Stopped Claim, holder as actor, stop proof and reason. Replacement execution needs a fresh Claim.                                                                                 |
| `task submit`      | Stopped Claim, holder as actor, stop proof, result file and distinct result evidence reference. Retain the submission transition ID.                                              |
| `task accept`      | Submission ID, current review revision, independent outcome file and any cancelled child acknowledgements.                                                                        |

In this operator trial, review each Artifact publication separately. For delegated creation, continue to supply the saved reference via `--evidence-file` and current `--delegation-source` separately. Inline decisions cannot use a delegation source.

Use `data.result.task_revision` after each Task write. For example, preview a handoff after progress with the latest revision.

```bash
change=(task note "$task_id" --area "$area_id" --kind handoff --file "$handoff" \
  --actor "$holder" --claim "$claim_id" --if-match "$task_id=$task_revision" \
  --request-id "$handoff_request")
"$hive" --workspace "$workspace" "${change[@]}" --preview
```

For release or submission, provide `--stop-evidence REF --stop-source-ref REF --stopped-at TIME` on both calls. Use the actual RFC 3339 observation after acquisition of that Claim. Never infer stopped execution from a session event. For acceptance, the independent reviewer must first assess the submission. Include `--reviewer-ref REF --reviewed-at TIME --approval REF` on both calls. Use the actual RFC 3339 review time. The reviewer matches the actor and issuer and must differ from the submitter and previous holder. Use the approval reference as `--authorization`. Preserve timestamp precision. See the [workflow contract](../architecture/dolt-mvp-contract.md#1-context-and-authorization) for evidence ownership.

## Select a work root

As the operator, run setup inside the intended project or linked worktree on Linux. Use a [running, registered workspace](wsl2.md#start-inspect-and-stop) in a separate directory. Setup saves new selections under XDG. Supply `--workspace-slug` with `--area` and `--project`, or use `--from-file`. Setup does not prompt.

After the usual CLI and configuration checks, setup rejects `--workspace PATH` or a missing selector with `INVALID_ARGUMENT` (exit 2). Even with a complete endpoint, it stops before resolving a workspace or writing settings.

For either form, add the workspace to the private `hive/scope-bindings.yml` under your absolute `XDG_CONFIG_HOME` or `~/.config`. Preserve existing entries. Replace the example UUID with the one from `workspace status` and the path with the canonical data root.

```yaml
version: 1
workspaces:
  - alias: example-work
    workspace_id: 01900000-0000-7000-8000-000000000001
    root: /home/example/hive-data/work
```

Use the local alias, an Area path from the root and a shared Project slug. You can also use the exact UUIDs from `area list` and `project list`, including for a Project without a [shared slug](wsl2.md#assign-a-shared-project-slug). Optional `--workspace-id`, `--database` and `--port` values must match the running workspace.

```sh
hive config setup --workspace-slug example-work --area team/dogfooding --project data-kit
hive --json config show --scope work-root --verify-runtime
hive --json task ready
```

To reuse a selection, set `scope_file` to a new absolute path in a private directory and `destination_worktree` to the unconfigured worktree. Export from the configured root, then apply from the destination. The destination binding must match the exported workspace UUID. Its alias can differ.

```sh
hive config export --destination "$scope_file" &&
  cd "$destination_worktree" &&
  hive config setup --from-file "$scope_file" &&
  hive --json config show --scope work-root --verify-runtime
```

Check the workspace, Area and Project UUIDs against the source. The file carries only the format version and those IDs. For the data itself, use [backup and restore](wsl2.md#back-up-and-restore-separately) for an inactive copy or [workspace handoff](workspace-handoff.md) for an authorized move between paired installations. Setup cannot activate a restored copy.

Regular Hive still reads and exports existing `.local/hive/hive.yml` selections in their original work roots. This file takes precedence over an XDG attachment at the same root and blocks setup there. Hive does not migrate it automatically. To check which file is in use, inspect `work_root_config` and `sources.work_root_config` in the verification output. [Development workspaces](../architecture/dolt-workspace-contract.md#development-workspaces-on-linux) ignore legacy settings.

A subdirectory can reuse the nearest saved root, including outside Git. Each Git worktree keeps its own selection. Pass `--work-root` to select an exact enclosing root, including a separate root nested under a configured directory. The selection stores no caller, actor or credential. [Work-root settings and precedence](../architecture/dolt-workspace-contract.md#work-root-selection)

## Inspect or resume work

Begin with operator inspection. Use `hive --json workspace doctor --workspace PATH` and `hive --json workspace status --workspace PATH`. Offline status observes local state. For committed identity verification, add `--workspace-id UUID --database NAME --port PORT` with the authenticated reader environment. Review the exit status and JSON envelope before using any result. [Workspace status contract](../architecture/dolt-workspace-contract.md#workspace-status)

### Make an agent call

Use `hive --agent --json` from the assigned work root. Keep `--agent` before
the command, including for help, [drafts](worktree-drafts.md) and retries.
For example, run `hive --agent task --help` to see available Task operations.
Calls without the marker use the operator workflow. Older role selectors
are rejected. Never drop the marker to bypass a refusal.

The host supplies the objective, actor and permitted scope. Select only
the assigned records. Agents can inspect workspace status and health,
validate records, check scoped operation outcomes and resolve Context.
An operator handles setup, runtime changes, Bot access, conversations,
inline decisions and workspace-wide Resource or Label lists.

Within the assignment, agents can create Areas and Projects, add Project
members, write Artifacts and manage Tasks. Use a distinct holder reference
for each execution. For routine writes, omit decision options. Supply the
actor, a fresh request UUID, exact scope and applicable revisions. Save the
request and result. Reconcile uncertain writes and retry with the same
caller, actor, UUID, content and original revisions. To confirm a Project
creation, use `operation show REQUEST --planning project-create --actor ACTOR`
with the explicit workspace.

Use a current `--evidence-file` for `task recover`, `project set-slug` and
cross-Area dependency or parent edits. Cover every endpoint of a relationship.
Never invent approval. Refer missing authority or a change in scope to the user.
[Workflow boundaries](../architecture/dolt-mvp-contract.md#callers-and-routine-work) · [Configured command coverage](../architecture/dolt-workspace-contract.md#configured-record-commands)

### Claim ready work and report progress

From the assigned work root, match the UUID in `task ready` to the
authorized Task. Read its current revision with `task show` and confirm
the owning Area and absence of a Claim. For routine agent work, use the
assigned actor and a unique execution holder. Save each fresh request
UUID with its arguments before sending.

```bash
"$hive" --agent --json task claim "$task_id" --area "$area_id" \
  --actor "$actor" --holder "$holder" --if-match "$task_id=$task_revision" \
  --request-id "$claim_request"
```

On `CLAIM_CONFLICT`, leave the current holder in place and
[verify ownership](cli-verification.md#verify-execution-ownership).
On success, save `data.result.claim_id` and `data.result.task_revision`.
Only the holder can send this progress note.

```bash
"$hive" --agent --json task note "$task_id" --area "$area_id" \
  --actor "$holder" --claim "$claim_id" --if-match "$task_id=$task_revision" \
  --kind progress --file "$progress" --request-id "$progress_request"
```

For handoff, use the resulting revision, a new request UUID and
`--kind handoff` with the next action and evidence. Follow the
[stop and review checks](#carry-a-review-through-a-task) before
releasing the Claim or submitting for review.

### Publish a work brief

Use a configured work root and its verified running workspace. Set `hive` to the installed executable, `work_root` to the configured root, and `task_id` and `area_id` to the exact Task and its owning Area.

The agent preparing the brief reviews the authorized inputs and writes a brief covering the objective, constraints, and expected evidence. Use only material suitable for readers of the existing Area Artifact. Keep restricted bodies, approval evidence, and credentials out of the brief. Restricted Context disclosures retain their own checks.

The author sets `author_actor`, `brief_title`, `brief_file` and a fresh `brief_request_id`. Read the current `area_revision` with `area show`.

```sh
"$hive" --json --agent --work-root "$work_root" \
  artifact create --area "$area_id" --if-match "$area_id=$area_revision" \
  --kind report --title "$brief_title" --file "$brief_file" --actor "$author_actor" \
  --request-id "$brief_request_id"
```

After confirmation, assign the work through the host. Supply the returned
`data.result.artifact_id`, exact `area:AREA_UUID` scope, Task ID and instructions.
Use only the designated brief. If handoff details are missing, pause and
request them before reading the brief or [resolving Context](#resolve-context).
Set `brief_id` to the confirmed Artifact ID and read the brief within the supplied direct Area scope.

```sh
"$hive" --json --agent --work-root "$work_root" \
  artifact show "$brief_id" --scope "area:$area_id"
```

### Record and review an Artifact

The agent receiving the brief reads the assigned Task. For planning, `task ready` and `task blocked` use the configured Area and Project together unless the call overrides those filters.

```sh
"$hive" --json --agent --work-root "$work_root" task show "$task_id"
```

Record results and verification evidence in Markdown. Use the current Area revision as `area_revision`, accounting for the revision returned by the brief publication. Set `worker_actor`, `report_title`, `report_file` and a fresh `report_request_id`.

```sh
"$hive" --json --agent --work-root "$work_root" artifact create \
  --area "$area_id" --if-match "$area_id=$area_revision" \
  --kind report --title "$report_title" --file "$report_file" --actor "$worker_actor" \
  --request-id "$report_request_id"
```

After confirmation, hand `data.result.artifact_id` and the exact `area:AREA_UUID` scope to the designated reviewer along with the Task ID. The reviewer sets `artifact_id` to the returned ID and reads the body within that direct Area scope.

```sh
"$hive" --json --agent --work-root "$work_root" \
  artifact show "$artifact_id" --scope "area:$area_id"
```

To update an eligible Task body after review, the author first refreshes the Task revision.

```sh
"$hive" --json --agent --work-root "$work_root" \
  task show "$task_id"
```

A body edit requires a backlog or todo Task. A todo Task also needs nonblank acceptance criteria. Set `task_revision` to the current revision. Supply the assigned `author_actor`, the replacement `task_body_file` and a fresh `update_request_id`.

```sh
"$hive" --json --agent --work-root "$work_root" \
  task update "$task_id" --area "$area_id" --if-match "$task_id=$task_revision" \
  --file "$task_body_file" --actor "$author_actor" \
  --request-id "$update_request_id"
```

The Claim holder records progress with `task note`. Before release or submission, verify that execution stopped and provide the exact Claim, holder, stop reference, source and observation time. Leave the Claim intact if uncertain. A replacement reads the scoped handoff Artifact, refreshes the Task and takes a fresh Claim after release. Claim recovery requires a current reviewed decision file.

For `task accept` or `task request-changes`, an independent reviewer supplies the current Task revision, submission transition ID, outcome file, their review reference (`--approval`), matching actor and reviewer references, and actual review time. The submitter and execution holder cannot review their own submission. A finding can return work to `todo` with `task request-changes`. A new execution must claim it again. Acceptance moves the Task to `done` and leaves any linked external issue unchanged. Prepare proposed external updates internally. Obtain separate user authorization before publishing and follow applicable Directives and host controls. [Workflow and decision contracts](../architecture/dolt-mvp-contract.md#cli-handoff-procedure)

### Resolve Context

Use `hive --agent --json context resolve` for an assigned agent or
`hive --json context resolve` for the operator. Supply the configured work
root or the explicit workspace and endpoint, pinned policy checkout,
reviewed asset Git commit, actor and exact scope. The operator alone can
add `--bot UUID` to include a verified Soul. The default output omits identity.
To [resume from the work root and Task](cli-verification.md#resume-from-the-work-root-and-task), discover the current candidates before requesting exact disclosure. Context resumption is read-only and preserves the runtime and Claims. Use the bounded result and authorized exact references. Keep management files and private conversation bodies out of runtime context. If a required handoff or directive cannot be resolved, report the gap and pause the affected action. [Context inputs](cli-verification.md#v2-current-context) · [Context contract](../architecture/dolt-mvp-contract.md#context-resolution)

Only an operator can import user-selected Markdown for an active Bot. Historical conversation reads and local export are separate from work resumption. Local backups omit conversations by default. To carry conversation history in a backup, explicitly include it at backup time and select it again when restoring to a separate inactive target. [Conversation operations](cli-verification.md#import-a-bot-conversation) · [Backup and restore](cli-verification.md#create-a-local-workspace-backup)

## Retire the old hive-workflow skill

CLI upgrades leave installed skills in place. Check each host separately. Keep the optional [Hive skill](../../skills/hive/SKILL.md) and unrelated skills intact.

1. Locate the old `hive-workflow` output in the installation record. For Codex, the consumer path was `.agents/skills/hive-workflow/SKILL.md`. Check for other targets or shared directories.
2. Compare the whole directory with the original release. Leave edited files, custom copies, symlinks and anything of uncertain ownership in place.
3. With the owner's approval, retire only the obsolete input in the consumer's Rulesync configuration, if present. Move the verified, unmodified directory to a private backup outside skill discovery paths. Avoid bulk cleanup or regeneration.
4. Start a fresh session. Verify that the old skill no longer loads and unrelated skills remain available. Trace any remaining copies separately. Use a clean consumer for the [Codex CLI check](codex-cli.md).
