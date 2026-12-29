---
description: "Draft and review Task and Artifact Markdown in separate worktrees, apply selected requests and retry partial writes."
---

# Edit Tasks and Artifacts in a worktree

Use a registered, running Linux workspace. The operator [connects each work root](getting-started.md#select-a-work-root), verifies it with `hive --json config show --scope work-root --verify-runtime` and gives the agent its working directory and scope. Configuration commands require operator mode. Each agent can work in a separate Git worktree of the same project. Dolt holds the authoritative records. Keep the local files, status output and decisions private. Check Git exclusions before copying data into a worktree. Hive does not change the project's ignore rules.

Run inside the connected root or a child directory. Use `--work-root PATH` for an exact enclosing root. Explicit `--workspace`, `--area` and `--project` override the corresponding defaults. When switching workspaces, supply both scope IDs. A Project is working context. Creating a Task here does not add it to that Project.

## Start a file

The examples use operator mode unless marked with `--agent`. Agents must include `--agent` on **every draft command**, including `new`, `edit`, `status` and `apply`. For example, run `hive --agent --json draft status --actor "$actor"` with the assigned actor.

```sh
hive --json draft new task --kind task --title "Compare totals" --builtin hivetask-rpi-lite
hive --json draft new artifact --kind report --title "Trial report"
hive --json draft edit task "$task_id"
hive --json draft edit artifact "$artifact_id" --scope "task:$task_id"
```

For a new Task, select exactly one [schema](../architecture/tasks.md#choose-a-schema).
Use `--builtin hivetask-rpi` for full RPI or `--schema-file PATH` for a custom
definition. Repeat `--skill NAME` for extra Skills. Verify the saved selection
in `request.content.schema` at status and retain it unchanged for retries.

Each call returns a fresh `data.request_id` and a work-root-relative
`data.path`. Task drafts still live in `.local/hive/issues/` and Artifact
drafts in `.local/hive/artifacts/`. Keep the directory and `.md` extension.
Renaming a file within its folder preserves the request identity.
Removing a file never deletes a Hive record.

### Read the version 2 header

Between the two `---` lines, keep one strict JSON object. Unknown or
duplicate keys and mixed versions are rejected. The UTF-8 Markdown after
the closing delimiter is the body, including whitespace and line endings.

- Keep `version` at `2` and preserve `request_id`, `workspace_id`, `area_id`
  and `kind`. The `record` is `task` or `artifact`. A Task has an owning
  Area and a null `link`. An Artifact has null `area_id` and
  `acceptance_criteria`. Keep explicit nulls as generated.
- Only a new Task carries `schema`. Keep its `name`, `artifacts` and ordered
  `skills`, including extra Skills. The source path and local availability
  stay outside the draft. Omit the key entirely on edits and Artifacts.
- Keep `base` null for a new record. Preserve the entire edit base,
  including `id`, `revision`, `kind`, `link`, `title_sha256`, `body_sha256`
  and `acceptance_sha256`. A Task target uses `"type": "task"` in both
  `link` and any existing `base.link`. Use `--scope task:UUID` on the CLI.
- For a Task, edit `title`, the body and `acceptance_criteria` (a nonblank string, or leave the initial null). Existing criteria cannot be cleared here. Only backlog and todo Tasks allow these edits. Use explicit operations for Claims, submissions, approvals and other transitions.
- For an Artifact, select the kind and title at creation. Existing Artifacts allow body changes and a standalone Artifact can gain one link. To edit a linked Artifact, supply its exact existing `--scope`. Omit that option for a standalone Artifact.
- Keep Directives and workflow fields out of these files. Unknown fields and unsupported relationship types are rejected.

### Resume a version 1 draft

Keep the original file, including `issue` in the record or Task link type.
Version 1 has no `schema` key. Existing edits still use their original base
and revision checks. For a recorded creation, retry the unchanged file
and request ID with current authority. Hive verifies the historical
receipt and returns the original result without selecting a schema.

If the outcome is uncertain, reconcile it first. Once you establish that
the legacy Task creation was never recorded, keep the old file and run
`draft new task` with an explicit schema. Copy the intended title, subtype,
body and acceptance criteria, choosing the subtype with `--kind` at creation.
Keep the new request ID and generated metadata. Review the new request
before applying it. Changing the old header in place cannot authorize a
new creation.

## Choose a link explicitly

For a new Artifact, use one of these forms to capture a target's current revision. Both require the selected Area to match the target Area or the Task's owner.

```sh
hive --json draft new artifact --title "Comparison" --scope "task:$task_id"
hive --json draft new artifact --title "Area report" --scope "area:$area_id"
```

To fill an unwritten [Task document](../architecture/tasks.md#write-a-named-document),
add the exact name, for example `--name plan.md`, to the Task-scoped creation
command. Check `task show` for the saved schema and current document state.
Keep the generated `link.name` and `link.document_index` together. If another writer fills that
position first, read the bound Artifact and edit it by ID and revision.
A matching title alone creates an ordinary link.

To link an existing standalone Artifact, replace its top-level `"link": null` with a typed link. Use the exact UUIDv7 and revision from `task show` for a Task. For an Area, use `area show` to obtain the current ID and revision. An Artifact-to-Task link looks like this.

```json
{
  "type": "task",
  "id": "01900000-0000-7000-8000-000000000006",
  "revision": "01900000-0000-7000-8000-000000000007"
}
```

An Area link uses `"type": "area"` with the Area's own ID and revision. Leave an existing link unchanged, including its null target revision. Only adding a link changes both endpoint revisions. Two additions to the same target require consecutive revisions. Link deletion, replacement, multiple direct links and Project or Resource links are unsupported. A filename, folder or configured scope never adds a link.

## Review and apply

Run `hive --json draft status --actor "$actor"`. Inspect `data.items` for each path, request UUID, changed fields and state. Compare the local content with the selected record. A pending `add` or `edit` includes a request with a binding, content digests and expected effect. `unchanged` needs no write. Resolve any `blocked` or `conflict` item first. A matching stored fingerprint shows as `recorded`. Only an authorized replay verifies the stored result, evidence and committed outcome. An unreadable receipt blocks inspection of that item. Apply checks the caller, actor, scope and any required decision first. A missing required decision or denied decision still fails that request, even if the stored receipt is damaged.

For routine work, assigned agents can apply permitted items by UUID without decision files. For example, apply a Task and an Artifact in order.

```sh
hive --agent --json draft apply --actor "$actor" \
  --item "$first_request" --item "$second_request"
```

For operator mode or explicit reviewed writes, an operator or trusted host reviews each exact request separately. For each approved item, supply a private JSON decision file containing `decision` set to `allow` and an `evidence` object. Include every field of that item's `request.binding` in the evidence, plus the real `authorization_ref`, `evidence_id`, `revision`, `source_ref`, `issuer_ref`, RFC 3339 `valid_from` and `expires_at`, and `withdrawn` set to false. Keep the evidence outside the draft directories. A preview, assignment or saved draft grants no approval. Agents must never create their own decision files. [Evidence and fingerprints](../architecture/dolt-mvp-contract.md#worktree-draft-writes)

Select requests by UUID in the order to execute. Each `--item` pairs one UUID with its own evidence file.

```sh
hive --json draft apply --actor "$actor" \
  --item "$first_request=$first_evidence" \
  --item "$second_request=$second_evidence"
```

Both callers can prepare local files. Hive applies the [same operation checks](../architecture/dolt-mvp-contract.md#callers-and-routine-work) to each draft and direct request. Before adding a Task link, verify both the Artifact and the target Task are in scope. Each item requires valid revisions. An explicit evidence path always selects the reviewed path. The host owns assignment and authentication.

## Handle conflicts and interruptions

- Each item commits separately. Read `data.items` on success. If a batch fails, check `context.items` for individual results and `error` for the overall failure. In text mode, stderr lists each request UUID and its outcome in selection order.
- A rejected item shows `failed`. Its record stays unchanged and independent requests can still succeed. If Hive cannot establish a write outcome, the affected request shows `uncertain` and the batch exits with code 8, even after an earlier refusal. Later requests show `not_attempted`. Treat the uncertain request as potentially committed. If an authorized retry cannot verify the stored result or evidence, including its version and contents, preserve the files and any pending marker. Stop and investigate the committed history before retrying. Never issue a fresh ID just to bypass uncertainty.
- Preserve the original files and IDs. Retry with the same selection, actor, caller and any required current evidence. A verified replay returns the original commit and result. If a pending write cannot be reconciled, stop and follow [workspace recovery](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery). Older launches may require an explicit stop and start with the updated binary before a Task link can be written.
- On a stale revision, keep the local file. For an existing record, run `draft edit` again to obtain a fresh copy. For a new Artifact with a stale link target, run `draft new artifact` again with the intended `--scope` and any original `--name` after checking the document state. Compare both versions, transfer the intended changes manually and refresh the decision for a reviewed write. Never patch just the revision or reuse an accepted request ID for new content.
- Files remain after success. Move completed files to private storage outside the scanned folders once you have verified their outcomes. Scans allow 64 Markdown files, 8 MiB in total, 768 KiB per file and 4,096 entries per directory including dot entries. Symlinks, hard links and duplicate request IDs cannot select a write. Artifact bodies allow 64 KiB. Task bodies allow 256 KiB, with a 65,535-byte criteria limit. Changed Task text together must fit 256 KiB when editing or creating with criteria.

## Verify an installation with synthetic data

Follow the [WSL2 runbook](wsl2.md) for the Linux filesystem, Git and Dolt prerequisites. Use absolute paths to reviewed installations.

For the optional `HIVE_PREVIOUS_TEST_BIN`, use a reviewed build such as
`e71fd53`. It must support storage schema 4, `issue create`, `artifact create`,
`draft new issue` and `draft status`. It must predate the writer’s `INSERT`
grant on `task_schemas`.

The tests use the previous CLI to prepare a version 1 draft and obtain its
original approval binding. They check that the old launch refuses Task
creation without the grant, then stop and restart with the updated CLI
to verify creation and replay of the original Task and Artifact receipts.

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt \
HIVE_RUNTIME_TEST_BIN=/absolute/path/to/hive \
HIVE_PREVIOUS_TEST_BIN=/absolute/path/to/previous/hive \
cargo nextest run --locked --test workspace_init --run-ignored only -j 1 draft_
```
