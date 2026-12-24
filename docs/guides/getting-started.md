---
description: "Follow to create, resume, review or deliver a Hive work bundle and retain only useful artifacts."
---

# Get started with Hive

Choose the Hive data workspace and its reviewed policy revision independently of the project you are editing. Keep the CLI and data in explicitly authorized local destinations outside external projects.

## Install the CLI

For a disposable Ubuntu WSL2 trial, start with [First ready Issue](#first-ready-issue) below. For a user-wide Cargo install from GitHub, see [Install the CLI](install-cli.md).

People and agents can use the installed CLI directly. See [Using Hive with Codex](codex-cli.md) for a scoped agent handoff. Existing users can [retire the old `hive-workflow` skill](#retire-the-old-hive-workflow-skill).

## First ready Issue

Use synthetic data and a reviewed Hive revision. Follow the [Linux prerequisites](wsl2.md#prepare-the-linux-tools) and [isolated install](wsl2.md#install-from-a-reviewed-revision). Record the installed path, source SHA, version, digest and private ext4 `root` path. Check `"$hive" config setup --help` and `"$hive" issue ready --help`. In that Bash environment, [preflight the empty target, initialize and register once](wsl2.md#initialize-and-register-once). Run the [start and authenticated checks](wsl2.md#start-inspect-and-stop) through `as_reader validate --all`. Leave the runtime running.

Check each command's exit status and JSON `ok` before continuing. Match the workspace UUID `id` to init, verify `active_root: matched`, `runtime.endpoint: committed_identity_verified`, no pending request, a clean working set in doctor and successful validation. Start proves launch ownership. Status can still report `state: unknown` and `endpoint_ownership: unverified`. Stop on a mismatch or missing proof.

### Review one write as an operator

This trial demonstrates review for all six writes on a fresh workspace. Operators and assigned Queens can also run `project create` and `project add-issue` directly. For a direct write, replace `preview_change` with `"$hive" --json --workspace "$workspace"` (add `--agent --agent-role queen` for a Queen) and append `--actor "$actor" --request-id "$request_id"` with a fresh UUID. Save the exact arguments before sending. Omit all review flags and skip the decision step for that write.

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

Expect `data.outcome` to be `confirmed` for a new write and save `data.result` with the request. Agent invocations retain role restrictions and cannot use inline decisions. For existing decisions, keep using `--evidence-file PATH` separately from preview or inline decisions. The host owns identity and permissions. Command lines can appear in process listings and shell history.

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

In the **fresh trial only**, bind the canonical workspace path and UUID locally. Confirm `pwd -P` is the intended disposable work root. Setup saves the selection under XDG, leaving the work directory untouched. Use exact IDs here. [Readable selectors and optional slug migration](#select-a-work-root) are separate choices.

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

Match `work_root`, `workspace_root`, `workspace_id`, `area_id` and `project_id` and require `verification.scope_membership` to be `verified`. This verifies the selected records. It creates no Issues or memberships.

### Plan one task

[Review and decide](#review-one-write-as-an-operator) after **each** `preview_change`. Copy `issue_id` and `issue_revision` from `data.result` on creation. The task starts in `backlog` without a Project, even here in the configured root.

```bash
preview_change issue create --area "$area_id" --type task --title "Check sample total"
```

Supply nonblank acceptance criteria. Replace `issue_revision` with `data.result.issue_revision` after the update.

```bash
criteria="$root/criteria.md"
(set -C; printf '%s\n' 'The sample total equals 42.' > "$criteria")
preview_change issue update "$issue_id" --area "$area_id" \
  --if-match "$issue_id=$issue_revision" --acceptance-file "$criteria"
```

Check the intended active Project and copy `data.project.revision` to `project_revision`.

```bash
"$hive" --json project show "$project_id"
```

Add direct membership. This advances both revisions and leaves the Issue in `backlog`.

```bash
preview_change project add-issue "$project_id" "$issue_id" --area "$area_id" \
  --if-match "$project_id=$project_revision" --if-match "$issue_id=$issue_revision"
```

Use **`data.result.membership.issue_revision`** as `issue_revision` now. Selection moves the Issue to `todo`. It never adds membership.

```bash
preview_change issue select "$issue_id" --area "$area_id" --if-match "$issue_id=$issue_revision"
```

### Verify after a restart

Save the Issue UUID, latest revision and `data.confirmed_commit` from selection. [Stop the owned runtime](wsl2.md#start-inspect-and-stop) and require `process_exit: pidfd_verified`. Open a fresh clean Bash shell with the **same** private `root`, HOME, XDG and tool paths. Reuse the install section's `env -i` command without creating a new root. Repeat only the start and authenticated checks with fresh launch credentials. From the operator shell verify the same selection and committed snapshot.

```bash
cd "$root/work"
"$hive" --json config show --scope work-root --verify-runtime
```

Give the assigned Drone the installed path, work root, matching local environment and expected Issue UUID. Run its default read there without scope overrides or reader secrets.

```bash
"$hive" --json --agent issue ready
```

Check `context.workspace_id`, `context.db_commit` and `context.scope` against the verified selection and match the exact UUID and revision in `data.items`. Readiness grants no execution permission. [Stop the runtime](wsl2.md#start-inspect-and-stop) as operator when finished.

### If ready is empty

A failed read is different from an empty result. As operator, prefix these checks with `"$hive" --json`. Agents must keep their [role markers](#choose-the-role-for-each-call). Use only authorized reads at the same commit. For paged lists follow `next_cursor` with `--cursor` and the same query while `truncated` is true. Restart checks on a changed commit. Avoid widening scope with `--all`.

| Check                                                       | Interpretation                                                                                                                                                          |
| ----------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Operator `config show --scope work-root --verify-runtime`   | A different root, workspace, Area or Project means wrong scope. Return to the intended root. Default lists require **both** owning Area and direct Project membership.  |
| `issue list`                                                | An empty list means no visible members in that scope. It says nothing about work elsewhere.                                                                             |
| `issue show "$issue_id"` only for an authorized exact Issue | Verify `data.issue.area_id`. If the expected Project is absent from an untruncated `data.projects.items`, the Issue is unlinked. A truncated list cannot prove absence. |
| `issue list --status backlog`                               | Check `data.issue.acceptance_criteria` with an authorized exact show. Supply criteria only if missing or blank, then select with the current `data.issue.revision`.     |
| `issue blocked`                                             | For an executable `todo` task check `reasons` such as `HOLD`. Report the blocker without fetching related bodies or bypassing it.                                       |

### Resume safely

- Reuse the original root and registration. Skip completed steps, including creating the binding, work directory and criteria file. After a shell interruption [inspect the existing launch](wsl2.md#stop-after-an-interrupted-shell) before restarting. If setup succeeded or its result is uncertain, run `"$hive" --json config show --scope work-root --verify-runtime` from the original work root before new writes. If interrupted before setup, [check for the Area and Project](#create-or-reuse-the-scope) on the explicit workspace. On `ALREADY_EXISTS` inspect and reuse a matching selection. Preserve a different one and use a separate authorized root. Never overwrite existing bindings.
- Duplicate workspace aliases fail with `INVALID_CONFIG`. For `AMBIGUOUS_SCOPE`, check for conflicting selectors or a shared Project slug and a local alias naming different Projects. Confirm exact UUIDs before proceeding.
- For an uncertain direct Project write, retry the saved arguments with the same request ID and original revisions. For a reviewed write, restore the original `change` array (including its request ID), unchanged file bytes and `review_id`. Retry the same write with a current decision or matching evidence file. **Do not call `preview_change` again.** Preview refuses a pending writer. The writer reconciles before publication. `replayed` returns the original result, which can be historical. If proof is unavailable, stop and follow [workspace recovery](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery).
- Use verified IDs and `issue show "$issue_id"` and `project show "$project_id"` to resume at the first missing step. Never repeat creation just because the configured list is empty. On `STALE_REVISION`, inspect current revisions and changes before preparing a new request and any required decision. A changed file, including its line endings, needs a new review.

## Carry a review through an Issue

Set `hive` to the installed executable and `workspace` to the registered data root. For each reviewed write, repeat the [preview and explicit decision](#review-one-write-as-an-operator). Review is optional for `project create` and `project add-issue`. Use a fresh request ID for each change. Use either the same registered workspace and explicit selectors or a [saved work root](#select-a-work-root). Run configured calls inside that work root, even when passing `--work-root`. Read each input file locally before deciding. Preview identifies exact bytes with SHA-256 and omits the body. A line-ending change requires a new review. Treat content digests as private too.

| Command             | Inputs to verify                                                                                                                                                                  |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `issue create`      | Owning Area, type, title and optional file. An omitted body differs from an empty file.                                                                                           |
| `issue update`      | Exact Issue revision and edits, including `--acceptance-file` before selection.                                                                                                   |
| `issue select`      | Backlog Issue with criteria and the latest revision, including any membership change.                                                                                             |
| `project add-issue` | Project, Issue, owning Area and both `--if-match ID=REV` pairs. Keep the new Issue revision from `data.result.membership.issue_revision`.                                         |
| `artifact create`   | Kind, title and Markdown file. To share a brief or result, use the direct Area and its latest revision. Retain the returned Artifact ID, Artifact revision and new Area revision. |
| `artifact update`   | Artifact ID and revision, matching direct Area if linked, and replacement file. Links remain unchanged.                                                                           |
| `issue claim`       | Exact todo Issue revision and execution holder. Retain the returned Claim ID.                                                                                                     |
| `issue note`        | Active Claim, holder as actor, kind and file. Record progress and handoff separately, advancing the Issue revision each time.                                                     |
| `issue release`     | Stopped Claim, holder as actor, stop proof and reason. Replacement execution needs a fresh Claim.                                                                                 |
| `issue submit`      | Stopped Claim, holder as actor, stop proof, result file and distinct result evidence reference. Retain the submission transition ID.                                              |
| `issue accept`      | Submission ID, current review revision, independent outcome file and any cancelled child acknowledgements.                                                                        |

In this operator trial, review each Artifact publication separately. For delegated creation, continue to supply the saved reference via `--evidence-file` and current `--delegation-source` separately. Inline decisions cannot use a delegation source.

Use `data.result.issue_revision` after each Issue write. For example, preview a handoff after progress with the latest revision.

```bash
change=(issue note "$issue_id" --area "$area_id" --kind handoff --file "$handoff" \
  --actor "$holder" --claim "$claim_id" --if-match "$issue_id=$issue_revision" \
  --request-id "$handoff_request")
"$hive" --workspace "$workspace" "${change[@]}" --preview
```

For release or submission, provide `--stop-evidence REF --stop-source-ref REF --stopped-at TIME` on both calls. Use the actual RFC 3339 observation after acquisition of that Claim. Never infer stopped execution from a session event. For acceptance, the independent reviewer must first assess the submission. Include `--reviewer-ref REF --reviewed-at TIME --approval REF` on both calls. Use the actual RFC 3339 review time. The reviewer matches the actor and issuer and must differ from the submitter and previous holder. Use the approval reference as `--authorization`. Preserve timestamp precision. See the [workflow contract](../architecture/dolt-mvp-contract.md#1-context-and-authorization) for evidence ownership.

## Select a work root

For other work roots, select an already running, registered workspace from the intended project or linked worktree on Linux. Starting the workspace and selecting a work scope are separate steps. [WSL2 runtime procedure](wsl2.md#start-inspect-and-stop)

For readable setup, create a private `hive/scope-bindings.yml` under your absolute `XDG_CONFIG_HOME` or `~/.config`. Use the workspace UUID from `workspace status`, the canonical data root, and the shared Project slug from `project list`. A Project without a slug can be selected by its exact UUID. To enable shared slugs and assign the first one to an existing Project, follow the [WSL2 procedure](wsl2.md#assign-a-shared-project-slug). This example uses a synthetic UUID and path.

```yaml
version: 1
workspaces:
  - alias: example-work
    workspace_id: 01900000-0000-7000-8000-000000000001
    root: /home/example/hive-data/work
```

```sh
hive config setup --workspace-slug example-work --area team/dogfooding --project data-kit
hive --json config show --scope work-root --verify-runtime
hive --json issue ready
```

To use the same selection in another worktree, export it to a new private file from the configured root. Apply it explicitly from the destination worktree. The destination needs a local binding for the exported workspace UUID and a verified active runtime. Each device chooses its own Workspace alias. Use the same committed Project slug on both devices.

```sh
hive config export --destination "$scope_file"
cd "$destination_worktree"
hive config setup --from-file "$scope_file"
```

The file carries the selected UUIDs. To move data, use the separate [backup and inactive restore procedure](wsl2.md#back-up-and-restore-separately). Existing inactive restores require separate authority handling before a runtime can start.

Existing path-based setup remains available with the full endpoint. Existing settings remain usable in the original worktree.

```sh
hive config setup --work-root "$work_root" --workspace "$workspace" \
  --area "$area_id" --project "$project_id" \
  --workspace-id "$workspace_id" --database "$database" --port "$port"
hive --json config show --scope work-root --work-root "$work_root"
hive --json config show --scope work-root --work-root "$work_root" --verify-runtime
hive --json artifact list --work-root "$work_root"
hive --json issue ready --work-root "$work_root"
```

Setup prompts for missing workspace, Area and Project selections on an interactive text terminal. Use `area list` and `project list` with the current authenticated endpoint to find their exact IDs. Supply all selections explicitly for unattended runs. A subdirectory can reuse the nearest saved root, including outside Git. Each Git worktree keeps its own selection. Pass `--work-root` to select an exact root, including a separate root nested under a configured directory. The selection contains no role or credential. [Work-root settings and precedence](../architecture/dolt-workspace-contract.md#work-root-selection)

## Inspect or resume work

Begin with operator inspection. Use `hive --json workspace doctor --workspace PATH` and `hive --json workspace status --workspace PATH`. Offline status observes local state. For committed identity verification, add `--workspace-id UUID --database NAME --port PORT` with the authenticated reader environment. Review the exit status and JSON envelope before using any result. [Workspace status contract](../architecture/dolt-workspace-contract.md#workspace-status)

### Choose the role for each call

Put `--agent` before the command for agent work. It selects Drone unless the invocation also supplies `--agent-role queen` or `--agent-role overlord`. The user assigns Queen. The user or an assigned Queen explicitly assigns Overlord. A child agent without its own assignment uses `--agent` and works as a Drone. Delegation carries no automatic inheritance of the parent's role. Use only the assigned role on each call and keep the marker on agent calls. A call with neither selector uses the existing operator workflow. A role without the marker, an empty or unsupported explicit role, and repeated role options are errors.

Use `hive --agent issue --help` for Drone commands and `hive --agent --agent-role overlord issue --help` for the coordinator's commands. The same role checks apply to direct calls and [worktree drafts](worktree-drafts.md). Work-root and explicit selectors choose context. Stay within the assigned objective.

- All roles can navigate scoped records, resolve matching Context and write Artifacts. A Drone reports through Artifacts. Adding a new Issue link also requires Issue write permission.
- Queen and Overlord manage Issues, including same-Area relationships, Claims, progress, submissions and independent review. Use a distinct execution reference for each worker.
- Queen also creates Areas and Projects, manages Project membership and checks workspace health, validation and operation outcomes. Use `operation show REQUEST --planning project-create --actor ACTOR` with the explicit workspace to confirm a Project creation.

For routine work, omit decision options. Supply the assigned actor, a fresh request UUID, exact scope and applicable revisions. Save the request and result. Retry an uncertain write with the same role, actor, UUID, content and original revisions. Never generate an approval or switch roles on refusal. Ask the user when the objective or authorized scope must change. [Workflow boundaries](../architecture/dolt-mvp-contract.md#assigned-roles-and-routine-work) · [Role policy](https://github.com/mols3131d/hive-system/issues/132#issuecomment-7302008004) · [Configured command coverage](../architecture/dolt-workspace-contract.md#configured-record-commands)

### Publish a work brief and assign the Drone

Use a configured work root and its verified running workspace. Set `hive` to the installed executable, `work_root` to the configured root, and `issue_id` and `area_id` to the exact Issue and its owning Area.

The assigned Queen or Overlord reviews the authorized inputs and writes a brief covering the objective, constraints, and expected evidence. Use only material suitable for readers of the existing Area Artifact. Keep restricted bodies, approval evidence, and credentials out of the brief. The brief is a work record the Drone can read. Restricted Context disclosures retain their own checks.

The assigned Overlord sets `overlord_actor`, `brief_title`, `brief_file` and a fresh `brief_request_id`. Read the current `area_revision` with `area show`.

```sh
"$hive" --json --agent --agent-role overlord --work-root "$work_root" \
  artifact create --area "$area_id" --if-match "$area_id=$area_revision" \
  --kind report --title "$brief_title" --file "$brief_file" --actor "$overlord_actor" \
  --request-id "$brief_request_id"
```

After confirmation, the assigned Queen or Overlord designates the brief and assigns the work through the host. Give the Drone the returned `data.result.artifact_id`, exact `area:AREA_UUID` scope, Issue ID, and work instructions. The Drone uses only the designated brief and must leave brief selection and requests to its Queen or Overlord. If any required handoff detail is missing, report the gap and pause work. Follow the same rule when [resolving Context as an operator](#resolve-context-as-an-operator). Set `brief_id` to the confirmed Artifact ID and read the brief within the supplied direct Area scope.

```sh
"$hive" --json --agent --work-root "$work_root" \
  artifact show "$brief_id" --scope "area:$area_id"
```

### Record and review an Artifact

The Drone reads the assigned Issue. For planning, `issue ready` and `issue blocked` use the configured Area and Project together unless the call overrides those filters.

```sh
"$hive" --json --agent --work-root "$work_root" issue show "$issue_id"
```

The Drone records results and verification evidence in Markdown. Use the current Area revision as `area_revision`, accounting for the revision returned by the brief publication. Set `drone_actor`, `report_title`, `report_file` and a fresh `report_request_id`.

```sh
"$hive" --json --agent --work-root "$work_root" artifact create \
  --area "$area_id" --if-match "$area_id=$area_revision" \
  --kind report --title "$report_title" --file "$report_file" --actor "$drone_actor" \
  --request-id "$report_request_id"
```

After confirmation, hand `data.result.artifact_id` and the exact `area:AREA_UUID` scope to the assigned Overlord along with the Issue ID. The Overlord sets `artifact_id` to the returned ID and reads the body within that direct Area scope.

```sh
"$hive" --json --agent --agent-role overlord --work-root "$work_root" \
  artifact show "$artifact_id" --scope "area:$area_id"
```

To update an eligible Issue body after review, the Overlord first refreshes the Issue revision.

```sh
"$hive" --json --agent --agent-role overlord --work-root "$work_root" \
  issue show "$issue_id"
```

A body edit requires a backlog or todo Issue. A todo Issue also needs nonblank acceptance criteria. Set `issue_revision` to the current revision. Supply the assigned `overlord_actor`, the replacement `issue_body_file` and a fresh `update_request_id`.

```sh
"$hive" --json --agent --agent-role overlord --work-root "$work_root" \
  issue update "$issue_id" --area "$area_id" --if-match "$issue_id=$issue_revision" \
  --file "$issue_body_file" --actor "$overlord_actor" \
  --request-id "$update_request_id"
```

The Claim holder records progress with `issue note`. Before release or submission, verify that execution stopped and provide the exact Claim, holder, stop reference, source and observation time. Leave the Claim intact if uncertain. A replacement reads the scoped handoff Artifact, refreshes the Issue and takes a fresh Claim after release. Recovery still requires a reviewed decision.

For `issue accept` or `issue request-changes`, an independent Queen or Overlord supplies the current Issue revision, submission transition ID, outcome file, their review reference (`--approval`), matching actor and reviewer references, and actual review time. The submitter and execution holder cannot review their own submission. Keep external publication under user and host control. Only an authorized Queen may represent the user externally. [Workflow and decision contracts](../architecture/dolt-mvp-contract.md#cli-handoff-procedure)

### Resolve Context as an operator

The assigned Queen or Overlord directs the work. An operator may prepare Context for the handoff. Agents can also run `context resolve` with their invocation markers and a matching leaf `--role`. Only a Queen can select a registered `--bot` in agent mode. Supply the configured work root or the explicit workspace and endpoint, pinned policy checkout, reviewed asset Git commit, actor and exact scope. To [resume from the work root and Issue](cli-verification.md#resume-from-the-work-root-and-issue), discover the current candidates before requesting exact disclosure. Context resumption is read-only and preserves the runtime and Claims. Use the bounded result and authorized exact references. Keep management files and private conversation bodies out of runtime context. If a required handoff or directive cannot be resolved, report the gap and pause the affected action. [Context inputs](cli-verification.md#v2-current-context) · [Context contract](../architecture/dolt-mvp-contract.md#context-resolution)

Explicitly import only user-selected Markdown for an active Queen. Historical conversation reads and local export are separate from work resumption. Local backups omit conversations by default. To carry conversation history in a backup, explicitly include it at backup time and select it again when restoring to a separate inactive target. [Conversation operations](cli-verification.md#import-a-queen-conversation) · [Backup and restore](cli-verification.md#create-a-local-workspace-backup)

## Retire the old hive-workflow skill

CLI upgrades leave installed skills in place. Check each host separately. Keep the optional [Hive skill](../../skills/hive/SKILL.md) and unrelated skills intact.

1. Locate the old `hive-workflow` output in the installation record. For Codex, the consumer path was `.agents/skills/hive-workflow/SKILL.md`. Check for other targets or shared directories.
2. Compare the whole directory with the original release. Leave edited files, custom copies, symlinks and anything of uncertain ownership in place.
3. With the owner's approval, retire only the obsolete input in the consumer's Rulesync configuration, if present. Move the verified, unmodified directory to a private backup outside skill discovery paths. Avoid bulk cleanup or regeneration.
4. Start a fresh session. Verify that the old skill no longer loads and unrelated skills remain available. Trace any remaining copies separately. Use a clean consumer for the [Codex CLI check](codex-cli.md).
