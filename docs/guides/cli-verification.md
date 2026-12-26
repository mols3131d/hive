---
description: "Read when inspecting or verifying installed Hive CLI commands against an isolated synthetic workspace."
---

# CLI Verification

For build, installation and common verification guidance, see [Development](../DEVELOPMENT.md). Use isolated synthetic data and the [WSL2 runbook](wsl2.md) for runtime verification.

## Dolt workspace descriptor inspection

On an isolated synthetic Dolt workspace, use the read-only configuration command to check the descriptor and how the CLI selected it.

```sh
hive --json config show --scope workspace \
  --workspace /example/hive-userdata
```

An explicit workspace takes precedence. Without one, the CLI uses `$XDG_CONFIG_HOME/hive/config.yml` (version 1) or checks `$XDG_DATA_HOME/hive/userdata/`. The report identifies the selected source and marks the committed Dolt identity and runtime as unverified. Continue to supply the explicit database, port, and expected workspace UUID for Dolt record commands. See the [v2 local file contract](../architecture/dolt-workspace-contract.md) for configuration and descriptor fields.

Use `hive --json config show` for the resolved report. It reads machine-local `bindings.yml` and selects the longest registered directory that contains the invocation directory. Use `--resource PATH` after `show` to require an exact bound directory. An explicit workspace takes precedence over the binding, and explicit `--area UUID` and `--project UUID` override the applicable binding defaults. Both IDs must be canonical lowercase UUIDv7 values. The report includes the contributing paths and marks Dolt scope membership, committed identity, and runtime as unverified.

Supply `--workspace-id UUID --database NAME --port PORT` together on the resolved report to verify the selected scope at one committed Dolt revision. The reader uses `HIVE_DOLT_USER` and `HIVE_DOLT_PASSWORD` on loopback. The report adds the verified commit as `data.dolt_commit`. Hive checks the selected Resource and its direct link to the selected Area, and checks that the selected Project exists. If the Resource has one linked Area and no Area was selected, Hive infers it. Multiple links without an Area selection return `AMBIGUOUS_SCOPE` with up to 16 candidate Area IDs and slugs. Treat this report as evidence of committed scope membership. Runtime ownership requires process and store verification.

## Dolt workspace initialization

Use a new, existing empty directory owned by the invoking user. Bootstrap currently supports Linux 5.11 or later with procfs on an ext-family filesystem or tmpfs. Supply installed Dolt 2.7.6 and Git on absolute `PATH` entries.

Run the read-only preflight against the explicit empty directory before init.

```sh
workspace=$(mktemp -d)
hive --json workspace doctor --target "$workspace"
hive --json workspace init --target "$workspace"
hive --json config show --scope workspace --workspace "$workspace"
```

Preflight uses init's target and ancestry checks and attempts the same advisory lock on the open directory. A competing lock returns `LOCK_BUSY`. It reports the filesystem, available blocks and block size, the running Hive version, the observed Git version, and the verified Dolt 2.7.6 version. Git version reporting accepts numeric dotted releases. Each version probe has a 1 KiB stdout limit and a three-second deadline. Dolt's version command initializes global config and event files, so the probe uses a disposable mode-`0700` home and working directory under `/tmp` and removes it after use. The target, user config, and XDG directories stay untouched. Preflight uses the CLI format or the built-in default and defers descriptor, runtime, and committed identity checks. The block count and lock check describe the preflight observation. Init reacquires the lock when invoked.

For an initialized workspace, use `hive --json workspace doctor --workspace "$workspace"`. It reports versions, [workspace status observations](../architecture/dolt-workspace-contract.md#workspace-status), the descriptor path, output format provenance, and the user config path when it contributes to the selection. It also reports caller ownership and mode for the existing workspace state directory or marks that evidence unavailable. Supply all of `--workspace-id`, `--database`, and `--port` with the status reader credentials in the environment to verify committed identity. A separate SELECT on the same connection reports staged and unstaged changes at that endpoint. If the SELECT fails or HEAD differs from the verified commit, doctor marks working-set evidence unavailable. Endpoint ownership and runtime readiness require separate evidence.

Init builds and verifies the Dolt and Git commits in private sibling staging. It locks the original target directory, installs a private `.hive-init-publication-incomplete` sentinel, and moves the verified payload without replacing existing names. After removing the sentinel, it rechecks the named target and parent, the prepared repository directories, the initial Git HEAD, commit and empty tree, and the staged descriptor. The pinned Dolt engine re-verifies the committed main revision, migration ledger, workspace identity, counter, and schema in the moved database before the payload sync. Init syncs the payload and descriptor before moving the descriptor into place as the final readiness event, then syncs the target directory. The published workspace is inactive, with private `conversations/` storage, and XDG configuration and runtime state stay untouched.

If init fails or is interrupted before the descriptor move, readers refuse the incomplete target. Private artifacts can remain in the target or under a sibling named `.hive-init-incomplete-*`. A sync error after the descriptor move returns `UNKNOWN_WRITE_OUTCOME` because the workspace may already be visible. Success describes the state observed during the checks under the lock. Later unrelated changes and hostile writes by another process with the same UID fall outside this guarantee.

To run the disposable init tests with the actual installed engines, install
[nextest](../DEVELOPMENT.md#rust-checks) and supply the absolute path to Dolt
2.7.6. Use the Git and Linux runtime prerequisites in the
[WSL2 runbook](wsl2.md#prepare-the-linux-tools).

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt cargo nextest run --locked --test workspace_init --run-ignored all
```

## Dolt record validation

The v2 validator reads a single committed snapshot of Dolt `main` through a dedicated SELECT-only account on loopback. It verifies the pinned server version, required tables, migration ledger version and digest, and expected workspace UUID. It checks canonical UUIDv7 Area and Issue IDs, their graph references, lowercase sibling slugs, Issue numbers, and cycles in Area ancestry, Issue parentage, prerequisites and combined completion obligations. Validation returns up to 100 diagnostics and refuses scans above 100,000 rows per checked table. The JSON result identifies the observed Dolt commit after schema and identity verification.

Validation checks Issue closure fields and active Claim cardinality. An active Claim is invalid when the Issue's Area or any of its ancestors is archived. In-progress, review and done Issues require done prerequisites. Done Issues and epics in review require terminal children. A cancelled child meets the terminal-state check. Verification of explicit acceptance of the changed scope requires transition evidence and belongs to lifecycle provenance validation.

Validation checks canonical UUIDv7 IDs for Projects, Resources and Labels, exact Project statuses (`active`, `completed` and `archived`), canonical Label names (nonempty, trimmed of leading and trailing Unicode whitespace, at most 100 characters, and free of control characters, preserving spelling, accents, and interior spaces), and both endpoints of Project memberships, Area and Issue Resource links, and Issue Label links. Projects may span Areas, and Resources may be shared. Label-name uniqueness follows the SQL unique key and its installation collation without case-folding, Unicode rewriting, or duplicate detection beyond SQL; future label creation trims leading and trailing Unicode whitespace before storing.

Validation checks canonical UUIDv7 IDs for Artifacts and Directives. It checks Artifact kinds, including legacy `message`, `checkpoint`, and `manifest`, paired archive fields, and both endpoints of Area, Project, Issue, and Resource links. Artifacts may be standalone or link to multiple scopes. For Directives, it checks the exact status and scope fields, scope and supersession references, supersession cycles, approval reference presence for active records, and ordering of stored validity bounds. Applicability at a given time belongs to context resolution. Authorization and provenance belong to guarded operations and historical validation.

Validation checks canonical UUIDv7 IDs, owning Issue references, exact lowercase update kinds, and paired JSON-object `transition_json` payloads for committed Issue updates. For committed operation receipts, it checks canonical lowercase UUID `request_id` values, 64-character lowercase hexadecimal SHA-256 `fingerprint` values, and JSON-object `workflow_evidence_json` and `result_json` payloads. Typed payload schemas, historical transition provenance, receipt replay, and guarded authorization semantics remain for guarded write implementation.

Validation checks canonical lowercase UUIDv7 `id` values and exact portable lowercase kebab-case `slug` values for committed `bots` rows, including retired rows. It does not impose extra `display_name` or `revision` invariants, assume Claims bind registered Bots, inspect filesystem Soul assets, or validate deferred `bot_memories` semantics.

The validator compares each required table's `SHOW CREATE TABLE ... AS OF` output with the migration's Dolt 2.7.6 schema shape. Dirty and staged definitions are outside the inspected commit. The exact `issue_number` counter key must have a positive next value greater than every Issue number at that commit. Historical issuance and reuse require separate history evidence.

For an explicitly provisioned synthetic server on Dolt 2.7.6, supply the reader credentials in the process environment as `HIVE_DOLT_USER` and `HIVE_DOLT_PASSWORD`. Select the database, port and expected UUID explicitly.

```sh
hive --json validate --all \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

Schema incompatibility and record violations exit 4. Reader authentication failures exit 6. Unverified workspace identity and unavailable runtime exit 7. Explicit workspace path and scoped validation and full lifecycle provenance checks are follow-up work.

Run the integration tests with the pinned Dolt executable. The fixtures provision disposable data and accounts, invoke the Hive binary built by Cargo, and compare the database commit and working and staged states before and after validation.

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt cargo nextest run --locked --test dolt_validation --run-ignored only
```

To reproduce the schema shape manifest, run its fixture with output enabled. It applies the canonical migration in fresh databases with inherited `utf8mb4_0900_bin` and `utf8mb4_0900_ai_ci` collations. For each database it prints the SHA-256 of the returned table definition after omitting the trailing table-default collation token, with one digest and table name per line in table name order. Both sets must match the checked-in manifest. [Schema shape manifest](../../packages/hive/assets/schema/dolt/0001_schema.sha256).

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt cargo nextest run --locked --test dolt_validation --run-ignored only --no-capture \
  -E 'test(=reproduces_initial_schema_manifest_across_inherited_collations)'
```

## Committed Issue inspection

Use the same synthetic Dolt target and SELECT-only account for `issue show`. Supply a canonical lowercase UUIDv7 or quote a positive Issue number so the shell passes the `#` prefix.

```sh
hive --json issue show '#42' \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

The result includes the verified workspace and Dolt commit, the selected Issue, and bounded direct relation IDs. A missing Issue returns `NOT_FOUND` at the verified commit. Each relation list returns up to 25 IDs and sets `truncated` if more exist. Use explicit selection to inspect other records as their read commands become available.

`issue list` uses the same verified committed snapshot. Select exactly one of `--all`, `--area UUID`, or `--project UUID`. Area and Project selectors use canonical lowercase UUIDv7 IDs. Area selection covers only Issues owned by that Area. Project selection covers only direct members of that Project, including members across Areas.

```sh
hive --json issue list --area 01900000-0000-7000-8000-000000000002 \
  --status todo --limit 10 --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

The optional filters are `--status`, `--type`, `--priority` (0–3), and `--label` (exact stored name). The response contains summary fields and the observed Dolt commit. Pages are ordered by priority ascending with unspecified priority last, then oldest creation timestamp, then ascending Issue ID. The default page size is 25 and the maximum is 100. When `truncated` is true, pass `next_cursor` as `--cursor` with the same arguments. A changed workspace, commit, scope, filter, page size, or sort returns `STALE_CURSOR` (exit 5). Restart the list to read the new snapshot.

A selected Issue with malformed summary fields returns `INVALID_RECORD` at the verified commit.

`issue ready` and `issue blocked` accept the same target, scopes, filters, and pagination options. Both select executable todo Issues. Ready Issues have no hold, current Claim, unmet prerequisite, or archived Area in their ancestry. Missing prerequisites, invalid readiness metadata, and uncertain Area chains also block readiness. Blocked summaries include a `reasons` array of stable codes. The query reports prerequisite and Area blockers without exposing related records. Each cursor is specific to its view. Readiness describes the observed commit and grants no execution permission.

For a handoff outside the latest 25 updates, use [scoped handoff discovery](#resume-from-the-work-root-and-issue).

## Committed Area trees

Use the same synthetic Dolt target and SELECT-only account for `area tree`. Omit `--root` to read the forest of committed root Areas, or select one subtree by its canonical lowercase UUIDv7.

```sh
hive --json area tree \
  --root 01900000-0000-7000-8000-000000000002 \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

The result contains an array of root summaries, including archived Areas, and a `children` array at each node. Roots and siblings sort by bytewise slug, then ID. A known leaf has empty children, while an unknown root returns `NOT_FOUND`. The limit is 100 nodes across the entire result and 32 levels, with each returned root at level 1. Larger selections return `CONTEXT_LIMIT`. Cycles encountered during traversal return `INVALID_RECORD`.

## Committed Project inspection

Use the same explicit Dolt target and SELECT-only account for `project list` and `project show`.

```sh
hive --json project list --status active --limit 10 \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001

hive --json project show 01900000-0000-7000-8000-000000000003 \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

List orders summaries by Project ID and accepts exact `active`, `completed`, or `archived` status. The default page size is 25 and the maximum is 100. Pass `next_cursor` as `--cursor` with the same arguments. A changed workspace, commit, status filter, or page size returns `STALE_CURSOR` (exit 5).

Show takes a canonical lowercase UUIDv7 and returns Project details and up to 25 direct member Issue IDs across Areas. The `issues.truncated` field indicates additional members. Use `issue list --project UUID` to page through member summaries.

## Committed Directive inspection

Use the explicit Dolt target and SELECT-only account. Select exactly one scope with `--workspace-scope`, `--area UUID`, or `--project UUID`. Area and Project selectors match exact scopes without expanding to descendants or members. Scope and Directive IDs use canonical lowercase UUIDv7.

```sh
hive --json directive list --workspace-scope --status all \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
hive --json directive show 01900000-0000-7000-8000-000000000061 \
  --area 01900000-0000-7000-8000-000000000002 \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
```

List returns metadata ordered by ascending Directive ID. The status defaults to `active` and also accepts `proposed`, `superseded`, `withdrawn`, and `all`. The default page size is 25 and the maximum is 100. Pass `next_cursor` as `--cursor` with the same target and query. A changed commit or query returns `STALE_CURSOR`.

Show returns the selected Directive at the verified commit, including historical statuses. The combined inline body and provenance reference limit is 64 KiB. References are returned as stored values. Workflow applicability requires separate verification of scope, issuer, validity, and approval provenance.

## Committed Artifact inspection

Use an explicit Dolt target and SELECT-only account for Artifact reads.

```sh
hive --json artifact list \
  --scope area:01900000-0000-7000-8000-000000000002 \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001

hive --json artifact show 01900000-0000-7000-8000-000000000004 \
  --scope area:01900000-0000-7000-8000-000000000002 \
  --scope project:01900000-0000-7000-8000-000000000003 \
  --database fixture_db --port 3307 \
  --workspace-id 01900000-0000-7000-8000-000000000001
```

List selects exactly one direct scope using `area:UUID`, `project:UUID`, `issue:UUID`, or `resource:UUID` and returns only Artifact ID, kind, title, and revision. It defaults to 25 items and caps pages at 100. Pass `next_cursor` as `--cursor` with the same target, scope, and page size. A changed commit or query returns `STALE_CURSOR`.

Show takes an exact canonical lowercase UUIDv7. An exact ID alone suffices for a standalone Artifact. For a linked Artifact, repeat `--scope` to explicitly cover every direct link. The CLI verifies the Artifact and each selected scope at the same committed snapshot before returning up to 64 KiB of Markdown. Incomplete coverage returns `UNAUTHORIZED` without disclosing linked scopes or body content.

## Committed Bot metadata

Only the operator can access Bot records and private conversations. Use the same explicit Dolt target and SELECT-only account for Bot reads.

```sh
hive --json bot list --status retired --limit 10 \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
hive --json bot show 01900000-0000-7000-8000-00000000000a \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
```

`bot list` defaults to `--status active` and accepts `retired` or `all`. It orders entries by ascending Bot UUID, with 25 results per page by default and a maximum of 100. Pass `next_cursor` as `--cursor` with the same target, status and page size. Changes to the committed snapshot or query return `STALE_CURSOR`.

`bot show` takes an exact lowercase UUIDv7 and can inspect retired Bots. Both commands return registry metadata and the verified Dolt commit. Registry status describes retirement.

For read-only Soul inspection of an explicitly selected workspace copy, add the descriptor root and the full Git commit object ID from its dedicated `assets/.git` repository.

```sh
hive --json bot show 01900000-0000-7000-8000-00000000000a \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001 \
  --workspace ./fixture-copy --asset-commit "$asset_commit"
```

Select the copy's Dolt endpoint explicitly. Hive checks the workspace UUID against the descriptor and the endpoint's committed `main` snapshot. The committed Bot's slug selects exactly `assets/bots/<slug>/SOUL.md` at the supplied Git commit. The output includes the Soul path and UTF-8 body, Bot metadata, workspace UUID, Dolt commit, asset commit, and descriptor policy pin. Optional YAML frontmatter is omitted from the body. When present, `workspace_id`, `id` or `bot_id`, `slug` or `bot_slug`, and `display_name` must match the selected identity. For compatibility, a legacy `role` field must contain `queen`. Hive omits it from the returned identity.

Soul inspection requires Linux with access to `/proc/self/fd` and a self-contained Git object store. Hive pins the Git and object directories for the read, rejects alternates and symlinks in the object store, and rechecks the directory identities and layout before returning a result. Git reads use temporary, isolated reader metadata outside the workspace. Hive reads the source repository’s declared SHA-1 or SHA-256 format with configuration includes disabled. It verifies the requested commit and every tree along the path against their object IDs before following child entries. The read limits are 1 MiB per commit or tree and 128 KiB for the Soul blob, which is also checked against its object ID. These checks assume the repository is under the operator’s control.

Inspection establishes portable identity agreement for the selected revisions. Physical endpoint pairing, an active-root decision, and host loading require separate evidence.

## Committed Resource reads

Use the same explicit Dolt target and SELECT-only account for Resource reads.

```sh
hive --json resource list --area 01900000-0000-7000-8000-000000000002 \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
hive --json resource show 01900000-0000-7000-8000-000000000014 \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001
```

`resource list` requires exactly one of `--all`, `--area UUID`, or `--issue UUID`. Only operators may use `--all` for Resources or Labels. Scope and Resource selectors use canonical lowercase UUIDv7 IDs. Area and Issue scopes include only directly linked Resources. A known scope with no links returns an empty page, and an unknown scope returns `NOT_FOUND`.

List pages contain Resource IDs, kinds, names, and revisions in ascending bytewise ID order, with 25 items by default and a maximum of 100. Pass `next_cursor` as `--cursor` with the same target, scope, and page size. A changed snapshot or query returns `STALE_CURSOR`. Exact-ID `resource show` adds the stored URI to the selected record. Both commands report the verified Dolt commit and leave URIs unopened.

## Create a local workspace backup

For the first Linux backup path, select a registered, stopped workspace with clean Dolt and Git revisions, quiesced asset editors, and no active claims or pending requests. Dolt 2.7.6 uses a clean `main` with an unconfigured local repository. Choose a new destination directory outside the workspace and runtime state.

```sh
hive --json backup create --workspace /example/hive-userdata \
  --destination /example/backups/snapshot
```

Hive verifies the staged Dolt history and Git asset bundle before publishing the directory. The manifest records both commits, the workspace and policy identities, and a SHA-256 digest for each payload file. The default backup uses manifest format 1 and marks conversations omitted. Add `--include-conversations` to create a private format-2 backup with the verified published snapshots of registered active and retired Bots. The manifest includes a `conversations.files` list even when empty. Each entry records the workspace ID, Bot ID and slug, conversation ID, relative path, byte count, and SHA-256 digest of the complete Markdown file. See the [backup and restore contract](../architecture/dolt-mvp-contract.md#installation-lifecycle-and-recovery).

## Restore a local workspace backup

On Linux, restore a format-1 or format-2 backup with installed Dolt 2.7.6 and Git. Select an explicit local backup directory and a separate target with an existing parent. Hive atomically publishes the verified workspace at a new path or replaces an explicitly selected empty directory. An occupied target causes the operation to fail.

```sh
hive --json backup restore --source /example/backups/snapshot \
  --target /example/restored-userdata
```

Hive verifies the manifest and SHA-256 digests while copying the payload into private staging. The limits are 512 KiB for the manifest and 2,048 files and 64 GiB for the paired payload. Native integrity checks cover both pinned revisions and their reachable history. Hive also checks the pinned schema, committed records, and registered Bots' Soul files before publishing. The manifest is the operator-selected integrity reference.

The result is inactive. By default, the private `conversations/` directory is empty even for a format-2 backup. Hive refuses a target named by the selected identity's local active-root registration, including a stale registration for an absent path. Restore creates fresh repository metadata locally and leaves runtime registration, credentials, and machine bindings outside the target. Add `--include-conversations` to restore the snapshots listed in a format-2 manifest. Hive requires the section before staging and verifies the archived Bot identity, private paths and permissions, file digests, and conversation frontmatter and body before publishing. The section supports up to 2,048 files within the shared manifest limit, and each file uses the conversation format's 64 KiB frontmatter and 4 MiB body limits.

## Import a Bot conversation

On Linux, the operator can import user-selected UTF-8 Markdown for an active registered Bot in a running, owned workspace. Use exactly one of `--file PATH` and `--stdin`. Each successful import returns a fresh conversation ID and preserves the original body bytes in private local storage.

```sh
hive --json conversation import --workspace /example/hive-userdata \
  --database db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001 \
  --bot 01900000-0000-7000-8000-00000000000a --file /example/input/conversation.md
```

The selected Bot is verified in the committed registry under the exclusive workspace lock. The optional `--title` and `--session-ref` become file metadata. For the private layout and supported paths, see the [conversation contract](../architecture/dolt-workspace-contract.md#private-bot-conversation-file-contract).

## Historical Bot conversations

Use an explicit workspace root, the same authenticated Dolt reader and target options, and exact lowercase UUIDv7 selectors for the Bot and conversation. Only the operator can run these commands.

```sh
hive --json conversation show --workspace /example/hive-userdata \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001 \
  --bot 01900000-0000-7000-8000-00000000000a --id 01900000-0000-7000-8000-00000000000b
```

The read returns validated metadata and the verbatim Markdown body for an active or retired Bot. Hive matches the portable workspace UUID across the descriptor, committed Dolt target, and conversation header. The header must also match the committed Bot UUID and slug. Copies can share a workspace UUID, so select the filesystem copy and its Dolt target explicitly. Physical database-to-root binding and active-root authority are outside this inspection. See the [conversation file contract](../architecture/dolt-workspace-contract.md#private-bot-conversation-file-contract).

On Linux and macOS, list a Bot's published conversation metadata with the same explicit workspace and Dolt selection.

```sh
hive --json conversation list --workspace /example/hive-userdata \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001 \
  --bot 01900000-0000-7000-8000-00000000000a --limit 25
```

List returns metadata in descending conversation UUID order for one active or retired Bot. The default page size is 25 and the maximum is 100. To continue, pass `next_cursor` as `--cursor` with the same selection and page size. The observed revision is a digest of the published frontmatter. A different workspace copy, Dolt target, committed snapshot, Bot, page size, or published metadata set returns `STALE_CURSOR`. List stops at the closing frontmatter delimiter of each file and skips unpublished staging files. It returns `CONTEXT_LIMIT` if the full scan exceeds 4,096 directory entries (including staging) or 4 MiB of frontmatter, including delimiters.

On Linux, export the validated Markdown body for an active or retired Bot to a new file. Supply `--destination PATH` as an absolute path or a path relative to the current directory. Its parent directory must already exist outside the selected workspace's `conversations/` tree. Hive refuses symlink traversal. Publication requires procfs and a local filesystem with `O_TMPFILE` support.

```sh
hive --json conversation export --workspace /example/hive-userdata \
  --database fixture_db --port 3307 --workspace-id 01900000-0000-7000-8000-000000000001 \
  --bot 01900000-0000-7000-8000-00000000000a --id 01900000-0000-7000-8000-00000000000b \
  --destination /example/exports/conversation.md
```

The export writes the exact body bytes to the selected path with owner-only permissions. An existing destination returns `ALREADY_EXISTS`. The JSON response identifies the Bot and conversation. If stdout fails after publication, Hive reports the completed export on stderr and leaves the file in place. Export is local and performs no external publication.

## V2 current context

On Linux, run `hive --json context resolve` as the operator or
`hive --agent --json context resolve` as an assigned agent. Supply a configured
work root or explicit workspace and Dolt target. Supply the actor, policy
checkout, asset commit and authorized Area, Issue or Project selection.

The Dolt target must match the workspace's owned running server. Hive holds a
shared lifecycle lock while reading the checked asset tree and one authenticated
committed Dolt snapshot. The asset commit must be the clean asset repository
HEAD. The system checkout must match the descriptor's policy pin and contain
a committed `docs/architecture/dolt-mvp-contract.md` with nonblank UTF-8
text and no NUL bytes. Hive returns the policy revision without injecting
contract text. Only an operator can
add `--bot UUID` for an active registered Bot. This adds the verified Soul
as `content.soul` in the `identity` section of `data.sections`. Without a
Bot, the first section is `directives`. Private conversation bodies stay out
of both results. Reference discovery returns no bodies.

On Linux and macOS, `--evidence-file PATH` selects one local version 1 JSON object of at most 256 KiB. Paths may be absolute or relative to the current directory. Hive refuses parent traversal, symlinks and nonregular files. Fields besides `version` are optional.

- `directive_receipts` lists up to 100 distinct mappings with `directive_id` and `request_id`. Each mapping identifies historical provenance.
- `handoff` carries one current declaration for the exact handoff. `artifacts` carries one current declaration per distinct `--include-artifact UUID`, up to 25. These declarations require an explicit Issue and a matching `--invocation-id UUID`.
- Each current declaration carries `version`, `evidence_id`, `revision`, `source_ref`, `issuer_ref`, `workspace_id`, `actor_ref`, optional `bot_id`, `area_id`, `issue_id`, `operations`, `record`, `invocation_id`, `db_commit`, `valid_from`, `expires_at`, and `withdrawn`. Use UTC RFC 3339 timestamps for validity bounds. The `record` has `kind`, `id`, and `revision`. Use `read_handoff_body` for an `issue_update` handoff and `disclose_artifact_body` for an `artifact`.

Supply nonsecret references. Hive checks current declarations, applicable Directive validity and output provenance at one observation time. Missing required provenance fails closed. See the [context resolution contract](../architecture/dolt-mvp-contract.md#context-resolution).

### Resume from the work root and Issue

In a fresh process, set `hive` to the absolute path of the verified executable. Use the absolute `work_root` and an authorized `issue` (UUID or quoted `'#42'`). Run inside that root. Even with `--work-root`, invoking from outside it returns `INVALID_CONFIG`. Check every exit status and JSON result before continuing.

Ask the workspace owner through a trusted channel to identify the approved operator or host source for this Issue. Confirm the current actor and permitted scope there. Request a fresh declaration and its local file path from that source for each exact read below using the IDs discovered in this process. Hive has no default declaration registry. If the source or its current authority cannot be verified, stop. Never reuse a previous session's files, IDs or receipts as authority. The following examples use operator mode. An agent uses `--agent` for Issue, Context and receipt inspection and relies on the operator to verify configuration.

```sh
cd "$work_root" || exit 1
"$hive" --json --work-root "$work_root" config show --scope work-root --verify-runtime
"$hive" --json --work-root "$work_root" issue show "$issue"
```

Compare `data.workspace_id` and `data.dolt_commit` from config with `context.workspace_id` and `context.db_commit` from Issue inspection. Read the descriptor at `data.descriptor` under `data.workspace_root`. Verify its workspace ID and `policy_revision`. Set `workspace` to that root and `pin` to the verified full policy revision. The installed CLI can have a different revision.

Use a reviewed local Hive source repository containing that commit. If needed, create a separate checkout at a new path outside the workspace. Keep the descriptor unchanged.

```sh
git clone --no-local --no-checkout "$reviewed_source" "$policy_root"
git -C "$policy_root" checkout --detach "$pin"
git -C "$policy_root" rev-parse HEAD
git -C "$workspace/assets" status --porcelain --untracked-files=all
git -C "$workspace/assets" rev-parse HEAD
```

Stop if the policy HEAD differs from the pin, the policy is unavailable or the asset status is nonempty. Set `asset_commit` to the reviewed clean asset HEAD. Use the approved actor for the intended scope. Add explicit Project scope only when selected and authorized. For applicable Directives, supply their verified `directive_receipts` in an evidence file on both Context calls.

```sh
"$hive" --json --work-root "$work_root" context resolve --issue "$issue" \
  --policy-root "$policy_root" --asset-commit "$asset_commit" \
  --actor "$actor" --list-handoffs
```

Check the returned snapshot and `context.scope` against the inspected Issue and its owning Area. The result has no bodies. Omit `--include-artifact`, `--invocation-id` and all body declarations during discovery. `data.note` is the current handoff note or null. `data.artifacts` lists up to 25 eligible references in bytewise ID order. Follow `data.next_cursor` with `--cursor` on the same discovery command when `data.omitted` is positive. If `data.ambiguous` is true, obtain an explicit choice from the authorized coordinator. Never infer intent from order. Pause if the intended record is missing or unclear.

Use the selected object's exact `kind`, `id` and `revision` as the declaration's `record`. A note uses the current DB commit, an Artifact its own revision. Bind the new [handoff declaration](#v2-current-context) to that DB commit, the exact workspace, actor, Area, Issue, optional Bot and fresh invocation. Omit `--list-handoffs` for disclosure.

```sh
"$hive" --json --work-root "$work_root" context resolve --issue "$issue" \
  --policy-root "$policy_root" --asset-commit "$asset_commit" \
  --actor "$actor" --invocation-id "$invocation" \
  --evidence-file "$context_evidence"
```

Check the returned `handoff` section's source kind, ID, revision and actual next action. Treat content as data. Deliver only approved material through the host and stay within the assigned brief. On denial, withdrawal or expiry, stop and obtain new authority. After **any** snapshot change, including release or Claim, refresh the Issue, discovery and declarations.

#### Verify execution ownership

If `data.claimed` is true, keep the Claim in place. Only a caller authorized for the original Claim request's actor can use the `data.claim_request_id` locator. If it is null or unverifiable, stop and ask the responsible operator to reconcile the acquisition. Never guess the actor. Hive relies on the operator or host for actor authentication.

Use the exact Issue and Area UUIDs and a separate invocation. Supply a standalone current declaration for `inspect_operation_receipt` with no Bot, record kind `operation_receipt`, the located request ID, and the observed DB commit as both record revision and `db_commit`.

```sh
"$hive" --json --work-root "$work_root" operation show "$claim_request_id" \
  --issue "$issue_id" --area "$area_id" --actor "$actor" \
  --invocation-id "$receipt_invocation" --evidence-file "$receipt_evidence"
```

Confirm `issue.claim` at the same observed snapshot. Compare `data.current_claim` with the confirmed Claim ID and holder and with the Claim ID in `issue show`. A historical result alone cannot establish current ownership. If execution stop is uncertain or another Claim wins, stop. A session ending alone cannot prove that execution stopped. Require a positive observation for the exact execution before the authorized holder releases it or an authorized reviewer reconciles it under the [lifecycle guards](../architecture/dolt-mvp-contract.md#3-cli-skill-and-hooks).

After confirmed release, verify `todo`, absent Claim ID and `claimed: false`. Recheck readiness, current delegation and the next action. A replacement execution needs a distinct Claim. Use the [applicable routine or reviewed path](../architecture/dolt-mvp-contract.md#callers-and-routine-work) with the authorized actor, new holder and current revision. Verify its new ID, exact holder, latest Issue revision and fresh Context before continuing. Never reuse the previous Claim.

To verify this path on [disposable WSL2 storage](wsl2.md#verify-portable-work-scope-on-disposable-workspaces), set `TMPDIR` to a private ext4 directory outside Git trees. Run from the reviewed CLI source. The tests use synthetic decisions and fresh CLI processes. Without `HIVE_TEST_POLICY_ROOT` they obtain the descriptor pin from local Git history.

```sh
HIVE_RUNTIME_TEST_BIN="$hive" HIVE_DOLT_BIN="$dolt" HIVE_TEST_POLICY_ROOT="$policy_root" \
  mise exec -- cargo nextest run --locked --test workspace_init --run-ignored only \
  --test-threads 1 -E 'test(record_handoff)'
```
