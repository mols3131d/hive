---
description: "Draft and review Issue and Artifact Markdown in separate worktrees, apply selected requests and retry partial writes."
---

# Edit Issues and Artifacts in a worktree

Use a registered, running Linux workspace. The operator [connects each work root](getting-started.md#select-a-work-root), verifies it with `hive --json config show --scope work-root --verify-runtime` and gives the agent its working directory and scope. Configuration commands require operator mode. Each agent can work in a separate Git worktree of the same project. Dolt holds the authoritative records. Keep the local files, status output and decisions private. Check Git exclusions before copying data into a worktree. Hive does not change the project's ignore rules.

Run inside the connected root or a child directory. Use `--work-root PATH` for an exact enclosing root. Explicit `--workspace`, `--area` and `--project` override the corresponding defaults. When switching workspaces, supply both scope IDs. A Project is working context. Creating an Issue here does not add it to that Project.

## Start a file

The examples use operator mode unless marked with `--agent`. Agents must include `--agent` on **every draft command**, including `new`, `edit`, `status` and `apply`. For example, run `hive --agent --json draft status --actor "$actor"` with the assigned actor.

```sh
hive --json draft new issue --kind task --title "Compare totals"
hive --json draft new artifact --kind report --title "Trial report"
hive --json draft edit issue "$issue_id"
hive --json draft edit artifact "$artifact_id" --scope "issue:$issue_id"
```

Each call creates one new file and returns `data.path` relative to the work root and a fresh `data.request_id`. Issue files live in `.local/hive/issues/` and Artifact files in `.local/hive/artifacts/`. A rename within the folder keeps the request identity. Keep the `.md` extension. Removing a local file never deletes a Hive record.

Open the file in a text editor. Between the two `---` lines, edit the JSON metadata. The UTF-8 Markdown after the closing delimiter is the body, including whitespace and line endings. Keep the version, record type, request UUID, workspace, Area and entire `base` object intact. An existing record's base includes its ID, revision, original link and field digests. A new record has `"base": null`.

- For an Issue, edit `title`, the body and `acceptance_criteria` (a nonblank string, or leave the initial null). Existing criteria cannot be cleared here. Only backlog and todo Issues allow these edits. Use explicit operations for Claims, submissions, approvals and other transitions.
- For an Artifact, select the kind and title at creation. Existing Artifacts allow body changes and a standalone Artifact can gain one link. To edit a linked Artifact, supply its exact existing `--scope`. Omit that option for a standalone Artifact.
- Keep Directives and workflow fields out of these files. Unknown fields and unsupported relationship types are rejected.

## Choose a link explicitly

For a new Artifact, use one of these forms to capture a target's current revision. Both require the selected Area to match the target Area or the Issue's owner.

```sh
hive --json draft new artifact --title "Comparison" --scope "issue:$issue_id"
hive --json draft new artifact --title "Area report" --scope "area:$area_id"
```

To fill an unwritten [Task document](../architecture/tasks.md#write-a-named-document),
add the exact name, for example `--name plan.md`, to the Issue-scoped creation
command. Check `issue show` for the saved schema and current document state.
Keep the generated name and index together. If another writer fills that
position first, read the bound Artifact and edit it by ID and revision.
A matching title alone creates an ordinary link.

To link an existing standalone Artifact, replace its top-level `"link": null` with a typed link. Use the exact UUIDv7 and revision from `issue show` for an Issue. For an Area, use `area show` to obtain the current ID and revision. An Artifact-to-Issue link looks like this.

```json
{
  "type": "issue",
  "id": "01900000-0000-7000-8000-000000000006",
  "revision": "01900000-0000-7000-8000-000000000007"
}
```

An Area link uses `"type": "area"` with the Area's own ID and revision. Leave an existing link unchanged, including its null target revision. Only adding a link changes both endpoint revisions. Two additions to the same target require consecutive revisions. Link deletion, replacement, multiple direct links and Project or Resource links are unsupported. A filename, folder or configured scope never adds a link.

## Review and apply

Run `hive --json draft status --actor "$actor"`. Inspect `data.items` for each path, request UUID, changed fields and state. Compare the local content with the selected record. A pending `add` or `edit` includes a request with a binding, content digests and expected effect. `unchanged` needs no write. Resolve any `blocked` or `conflict` item first. A matching stored fingerprint shows as `recorded`. Only an authorized replay verifies the stored result, evidence and committed outcome. An unreadable receipt blocks inspection of that item. Apply checks the caller, actor, scope and any required decision first. A missing required decision or denied decision still fails that request, even if the stored receipt is damaged.

For routine work, assigned agents can apply permitted items by UUID without decision files. For example, apply an Issue and an Artifact in order.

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

Both callers can prepare local files. Hive applies the [same operation checks](../architecture/dolt-mvp-contract.md#callers-and-routine-work) to each draft and direct request. Before adding an Issue link, verify both the Artifact and the target Issue are in scope. Each item requires valid revisions. An explicit evidence path always selects the reviewed path. The host owns assignment and authentication.

## Handle conflicts and interruptions

- Each item commits separately. Read `data.items` on success. If a batch fails, check `context.items` for individual results and `error` for the overall failure. In text mode, stderr lists each request UUID and its outcome in selection order.
- A rejected item shows `failed`. Its record stays unchanged and independent requests can still succeed. If Hive cannot establish a write outcome, the affected request shows `uncertain` and the batch exits with code 8, even after an earlier refusal. Later requests show `not_attempted`. Treat the uncertain request as potentially committed. If an authorized retry cannot verify the stored result or evidence, including its version and contents, preserve the files and any pending marker. Stop and investigate the committed history before retrying. Never issue a fresh ID just to bypass uncertainty.
- Preserve the original files and IDs. Retry with the same selection, actor, caller and any required current evidence. A verified replay returns the original commit and result. If a pending write cannot be reconciled, stop and follow [workspace recovery](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery). Older launches may require an explicit stop and start with the updated binary before an Issue link can be written.
- On a stale revision, keep the local file. For an existing record, run `draft edit` again to obtain a fresh copy. For a new Artifact with a stale link target, run `draft new artifact` again with the intended `--scope` and any original `--name` after checking the document state. Compare both versions, transfer the intended changes manually and refresh the decision for a reviewed write. Never patch just the revision or reuse an accepted request ID for new content.
- Files remain after success. Move completed files to private storage outside the scanned folders once you have verified their outcomes. Scans allow 64 Markdown files, 8 MiB in total, 768 KiB per file and 4,096 entries per directory including dot entries. Symlinks, hard links and duplicate request IDs cannot select a write. Artifact bodies allow 64 KiB. Issue bodies allow 256 KiB, with a 65,535-byte criteria limit. Changed Issue text together must fit 256 KiB when editing or creating with criteria.

## Verify an installation with synthetic data

Follow the [WSL2 runbook](wsl2.md) for the Linux filesystem, Git and Dolt prerequisites. Use absolute paths to reviewed installations. The optional previous Hive binary must predate the writer grant for Issue links. Supplying it also exercises refusal on an old launch, recovery via an explicit stop and start, and replay of ordinary Issue and Artifact creates from that installation.

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt \
HIVE_RUNTIME_TEST_BIN=/absolute/path/to/hive \
HIVE_PREVIOUS_TEST_BIN=/absolute/path/to/previous/hive \
cargo nextest run --locked --test workspace_init --run-ignored only -j 1 draft_
```
