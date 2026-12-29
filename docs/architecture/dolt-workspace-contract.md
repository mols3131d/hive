---
description: "Use when implementing or verifying Dolt workspace layout, descriptor, XDG configuration, local bindings, runtime state, or private Bot conversation storage."
---

# Dolt Workspace Layout and Local File Contract

This document specifies the Dolt local filesystem layout, workspace descriptor, XDG configuration, local Area/resource bindings, canonical asset root, runtime state, and private Bot conversation storage for `#22`, `#18`, and `#20` against approved baseline `c66b3c50150e18426485d134de92c6b311dac125`. A workspace authority switch requires separate explicit operator approval.

The Rust CLI supports [descriptor inspection](../guides/cli-verification.md#dolt-workspace-descriptor-inspection), [inactive workspace initialization](../guides/cli-verification.md#dolt-workspace-initialization), and [offline workspace status](#workspace-status).

Read this with the [Dolt v2 architecture](dolt-redesign.md), [MVP contract](dolt-mvp-contract.md), and [relational schema](dolt-schema.md).

## Contract selection and XDG layout

Use this layout for fresh installations. Each environment has one directory
under each XDG base, `hive/` for regular use and `hive-dev/` for development.

Hive uses these Unix XDG and environment rules:

- Honor `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, and `XDG_RUNTIME_DIR` **only when absolute**.
- Treat unset, empty, or relative values for `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, and `XDG_STATE_HOME` as absent and fall back to `$HOME/.config`, `$HOME/.local/share`, and `$HOME/.local/state`.
- Never guess `HOME`. If a fallback or `~/` expansion requires `HOME` and `HOME` is unset, empty, or relative, fail closed with `INVALID_CONFIG`.
- Never fabricate a fallback directory (such as `/tmp`) for `XDG_RUNTIME_DIR`. If `XDG_RUNTIME_DIR` is unset, empty, or relative, omit the Unix socket path and use an authenticated loopback endpoint (`127.0.0.1`).
- Keep `XDG_CACHE_HOME/hive/` reserved for future disposable caches; do not create or require it in MVP.

| Surface                     | Path                                 | Default fallback                    | Permissions              | Shared / tracked |
| --------------------------- | ------------------------------------ | ----------------------------------- | ------------------------ | ---------------- |
| Global defaults             | `$XDG_CONFIG_HOME/hive/config.yml`   | `$HOME/.config/hive/config.yml`     | `0700` dir / `0600` file | Never            |
| User-local bindings         | `$XDG_CONFIG_HOME/hive/bindings.yml` | `$HOME/.config/hive/bindings.yml`   | `0700` dir / `0600` file | Never            |
| Default workspace candidate | `$XDG_DATA_HOME/hive/userdata/`      | `$HOME/.local/share/hive/userdata/` | `0700` dir               | Workspace-owned  |
| Local state and locks       | `$XDG_STATE_HOME/hive/`              | `$HOME/.local/state/hive/`          | `0700` dir / `0600` file | Never            |
| Local runtime socket        | `$XDG_RUNTIME_DIR/hive/`             | None (use loopback)                 | `0700` dir / `0600` sock | Never            |

### Existing installations and mixed layouts

Keep the previous CLI, launcher, workspace and original environment together
if you already use the `v2/` layout. Do not upgrade in place. Hive checks for
an entry named `v2` under the selected namespace in the effective config,
data, state and runtime directories. Even an empty directory, file or
dangling link blocks operations with `INVALID_CONFIG`. Unsafe or unreadable
paths also stop the check. This applies even with explicit selectors.
The other environment's entries do not block this one.

Hive never imports old defaults, moves data or recreates a missing lifecycle
lock. Preserve the entire previous installation, including any interrupted
registration, pending requests and transfer journal. Moving just the bindings
can change the meaning of relative paths or a missing workspace field.
Moving or recreating a registration can grant a second writer access.

Use one build generation and the same HOME and XDG paths for every process
that accesses an installation. Older binaries cannot observe the new lock
and can create old state after a check. Hive rechecks before publishing
authority and while verifying a launch, but cannot exclude an uncooperative
writer. Never run both generations on the same workspace or change XDG
paths to bypass a refusal.

If old state appears while a new server is running, suspend all clients.
With the exact new executable, original environment and canonical root from
the launch, run `hive --json workspace stop --workspace /absolute/root`.
For development use the matching `hive-dev` launcher. An explicit output
format and workspace allow **only shutdown** through this conflict.
Hive uses the new registration and existing lock, verifies the process,
store and listener and requires `data.process_exit: pidfd_verified`.
The old state remains untouched. Use the original build for any old server.
If ownership or exit cannot be verified, preserve both installations and
stop further operations. Keep both layouts offline until authority and
pending requests have been reconciled.

The path change leaves these independent compatibility rules in place.

- Regular Hive keeps legacy work-root settings and local Project aliases
  with their existing precedence and ambiguity checks. A workspace-root
  `hive.yml` still blocks selection.
- Fresh databases start on storage schema 4. Existing schemas 1 through 3
  remain readable and support [explicit upgrades](#storage-upgrades).
  Registration versions 2 and 3 retain their separate authority checks.
- Retain verified flag-based Dolt launches for recovery and shutdown,
  and explicit reader endpoints for diagnostics and QA. Development
  checks explicit reads against its own registered launch.

### Development workspaces on Linux

The launcher sets `HIVE_DEV=1` for each child. A compatible build answers
`hive dev capability` with the single line `hive-dev/2` without loading a
workspace or configuration. In development, substitute `hive-dev/` for
`hive/` under each XDG base in this contract, including defaults, bindings,
work-root attachments, registrations, locks and launch credentials. Use
distinct loopback ports when both environments are running.

Development workspace roots must be below `$XDG_DATA_HOME/hive-dev/`,
outside the reserved `drafts/` and `v2/` subtrees. This includes explicit
selections, initialization and restore targets.
Regular Hive refuses those roots. Development commands verify database
selectors against the registered development launch and ignore inherited
reader credentials. Installation upgrades and `sync` are disabled.

Use `config setup --workspace-slug` or `config setup --from-file` for
development attachments. Development ignores legacy worktree settings and
keeps drafts under `$XDG_DATA_HOME/hive-dev/drafts/<work-root-hash>/` using
the same canonical path hash as the attachment. Draft commands return
absolute paths there and leave the external checkout unchanged.

Only an operator can run `hive-dev dev import --source BACKUP --target ROOT`.
Supply a completed `backup create` directory and a new or empty target with
an existing parent. Import verifies the paired Dolt and asset Git snapshot,
omits conversations and preserves the workspace UUID. It never contacts or
stops the source runtime. Development `workspace status` reports
`data.development: true` so clients can separate local state even when the
workspace UUID is shared. The copy has independent local writer authority
only in development. Existing development state for that UUID blocks import.
Hive publishes the verified workspace before its fresh registration. After
an interruption, inspect `workspace status` before retrying. An unregistered
copy remains inactive. Start a registered copy explicitly.

### Canonical workspace directory layout

A Dolt workspace root (`<workspace-root>/`) separates the nonsecret descriptor, authoritative Dolt store, Git-tracked Soul asset repository, and private local Bot conversations:

```text
<workspace-root>/
├── hive-workspace.yml          # Versioned nonsecret workspace descriptor
├── db/                         # Authoritative local Dolt database (never tracked in ordinary Git)
├── assets/                     # Canonical Git repository for Bot Soul files
│   └── bots/
│       └── <slug>/
│           ├── SOUL.md         # Required committed Bot identity
│           ├── README.md       # Optional management-only entrypoint (never runtime context)
│           └── AGENTS.md       # Optional management-only instructions (never runtime context)
└── conversations/              # Private local Bot conversation Markdown (0700/0600, outside Git/Dolt)
    └── bots/
        └── <bot_id>/
            └── <conversation_id>.md
```

- `db/` and `conversations/` must never be tracked in ordinary Git worktrees or placed inside `assets/`.
- Credentials, local endpoints, PIDs, runtime locks, runtime recovery markers, and machine-local bindings must never be stored inside `<workspace-root>/` or any shared/tracked file.

## Shared YAML and filesystem validation

Configuration, binding, and descriptor files use strict parsing and safe-open guarantees:

- **File format:** UTF-8 YAML (`.yml`), maximum size `64 KiB`, single YAML document.
- **Parser bounds:** `max_depth: 8`, `max_nodes: 128`, `max_anchors: 0`, `max_aliases: 0`, duplicate keys rejected, merge keys (`<<`) rejected, strict booleans and indentation, no custom or unsupported tags, no tagged field names, and `deny_unknown_fields`. Present optional fields must have their declared type rather than `null`.
- **Redacted diagnostics:** Error messages identify the file role and failure category without echoing raw input values, unknown field names, or secrets.
- **Safe opens:** Open user-level files with `O_NOFOLLOW | O_NONBLOCK` and verify a regular file. Open workspace-scoped and resource-scoped files component-by-component with descriptor-relative `openat(..., O_NOFOLLOW | O_CLOEXEC)` so symlink replacement cannot escape the root.
- **Path values:** Reject empty strings, URI schemes (`://`), and control characters. Expand `~/` only against verified absolute `HOME`. Resolve relative paths against the containing YAML file's parent directory (or invocation `cwd` for CLI `--workspace`).

## Workspace descriptor (`hive-workspace.yml`)

`<workspace-root>/hive-workspace.yml` is the required nonsecret marker for a Dolt workspace.

```yaml
version: 2
workspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b
schema_version: 4
policy_revision: c66b3c50150e18426485d134de92c6b311dac125
```

| Field              | Type    | Requirement                                                                                                                                                   |
| ------------------ | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `version`          | integer | Required; must equal `2`. Any other integer fails with `SCHEMA_INCOMPATIBLE`; non-integer fails with `INVALID_CONFIG`.                                        |
| `workspace_id`     | string  | Required immutable canonical lowercase UUID. Match the exact committed `workspace_meta.workspace_id` in `db/`.                                                |
| `schema_version`   | integer | Required. Use `1` (initial), `2` (Project slugs), `3` (Task snapshots) or `4` (named documents). Match the committed ledger and schema in `db/`.              |
| `policy_revision`  | string  | Required; 40-character lowercase hexadecimal `hive-system` commit SHA pinning the reviewed policy revision.                                                   |
| `bootstrap_layout` | string  | Optional. New installations write `dolt-native-v1`. A missing field preserves descriptor-only inspection behavior. Other values return `SCHEMA_INCOMPATIBLE`. |

- Reject `hive-workspace.yml` if it contains credentials, machine-local paths, endpoints, bindings, or unknown fields.
- Workspace initialization creates a private, nonsecret `.hive-init-publication-incomplete` sentinel before publishing workspace entries. Workspace readers refuse any entry with this name in the root, including a symlink. Init clears the sentinel before final verification and installs the descriptor only after the checks and payload syncs pass. The descriptor move is the readiness event. For a descriptor with `bootstrap_layout`, readers take a nonblocking shared lock on the same directory, re-read the descriptor, and verify the layout. An active initializer at this point returns `CONCURRENT_CHANGE`.
- The native layout check requires real directories and nonempty regular files at `db/.dolt/repo_state.json`, `db/.dolt/noms/manifest`, and `assets/.git/HEAD`, plus real Git `objects/` and `refs/` directories. A missing or unsafe layout returns `INVALID_CONFIG`. The check confirms the storage layout. Committed database identity and committed asset contents require separate verification.
- `workspace init --target EMPTY_DIR --register-runtime` opts the fresh workspace UUID into machine-local runtime registration. Init verifies the moved database UUID and exact initial commit, then installs the bounded `active-root.json` under the stable workspace-ID lock before publishing the descriptor. Init without the flag leaves local runtime state untouched. An existing UUID state directory is refused, including an incomplete one. If init is interrupted after reserving the UUID but before publishing the descriptor, the local state is preserved and the root remains unselectable.
- The descriptor is required for workspace selection. Selection rejects a legacy `hive.yml` marker, and initialization refuses targets under an existing workspace marker.
- A mismatch between `hive-workspace.yml` `workspace_id` and `workspace_meta.workspace_id` in `db/` returns `AUTHORITY_UNVERIFIED` and leaves all targets untouched.

### Storage upgrades

New workspaces start at schema 4. Opening, backing up or restoring a
workspace preserves its storage version. Check `data.storage_schema_version`
with `hive --json workspace status --workspace "$workspace"` on the registered
root. Keep the same installation, HOME and XDG paths throughout.

Storage schema 3 supports direct and draft Task creation. At startup the
updated CLI grants the writer `INSERT` on `task_schemas` from version 3
and on `task_artifacts` from version 4 for named document bindings.
If the storage version already suffices but the runtime lacks the grant,
resolve pending requests, verify stop and start with the updated CLI.
Restarting alone cannot add missing tables.

Before upgrading, finish pending writes and release Claims with verified stop
evidence. An active Claim blocks maintenance and remains in place. Stop the
owned runtime, make a [verified backup](../guides/cli-verification.md#create-a-local-workspace-backup)
and keep all other binaries and external Dolt writers stopped. Use the updated
CLI with Dolt 2.7.6 on `PATH`.

1. For schema 1, run `hive workspace migrate-project-slugs --workspace "$workspace"`.
   This adds nullable Project slugs (0002). Check for schema 2 before continuing.
2. For schema 2, run `hive workspace migrate-task-schemas --workspace "$workspace"`.
   This adds the empty [Task snapshot table](dolt-schema.md#task-schema-snapshots)
   (0003). Existing Tasks have no schema selection.
3. For schema 3, run `hive workspace migrate-task-artifacts --workspace "$workspace"`.
   This adds the empty [document binding table](dolt-schema.md#named-task-documents)
   (0004). Existing links retain their original meaning.
4. Confirm schema 4 and the expected workspace UUID before restarting. Use
   binaries that support the resulting version on every device.

Each command takes the existing lifecycle lock, verifies the active root and
clean Dolt state, and writes a private intent before changing Dolt. It checks
the exact DDL, ledger addition and single parent commit before publishing
the descriptor. A completed step returns `already-current` on retry.

If interrupted, rerun **the same command on the same stopped root**. All
steps use the original `project-slug-migration.json` marker so older clients
also observe the barrier. The SQL digest identifies the step. Start, normal
registered writes and backup remain blocked until the recorded change and
descriptor are verified. If the intent, changes or descriptor differ, preserve
them for inspection. To verify an independent backup, restore to a separate
empty location and keep the restored copy inactive. Restoring never grants
a second writer or switches authority.

## User configuration and local Area/resource bindings

### User configuration (`config.yml`)

Use `$XDG_CONFIG_HOME/hive/config.yml` with `version: 1`. Hive opens the file and its parent directories without following symlinks. A relative workspace path resolves from the file’s directory. A Resource binding that omits its workspace uses this default. If a binding supplies its own workspace and the CLI specifies the output format, Hive can skip reading the defaults.

```yaml
version: 1
workspace: ~/work/hive-userdata
output:
  format: json
```

| Field           | Type    | Requirement                                             |
| --------------- | ------- | ------------------------------------------------------- |
| `version`       | integer | Required. Use `1` in `hive/config.yml`.                 |
| `workspace`     | string  | Optional local path to the default Dolt workspace root. |
| `output.format` | string  | Optional; `text` or `json`.                             |

The optional `disabled_task_schemas` list controls [Task schema selection](tasks.md#choose-a-schema).
For example, add `disabled_task_schemas: [hivetask-rpi-lite]` to the same
file to keep only full RPI enabled. Omit the list or use `[]` to enable both.
Older clients that reject unknown settings must be upgraded before adding this key.

### Work-root selection

On Linux, operators use `hive config setup` to attach a work root to a running, registered workspace through a local XDG binding. The data workspace is a separate directory with its own `hive-workspace.yml` descriptor. Choose one form.

- `--workspace-slug ALIAS --area AREA --project PROJECT` selects a local workspace alias and both scope records.
- `--from-file PATH` selects all three UUIDs from an export. Do not supply scope overrides.

Setup never prompts or uses the global workspace default. After the usual CLI and configuration checks, setup rejects `--workspace PATH` or a missing selector with `INVALID_ARGUMENT` (exit 2). It suggests both supported forms without resolving a workspace or writing settings.

Optional `--workspace-id`, `--database` and `--port` assertions must match the registered launch. Setup verifies ownership and both scope IDs at the same committed snapshot before saving. One Project can span Areas through its Tasks.

#### Legacy path-based settings

Regular Hive reads existing `<work-root>/.local/hive/hive.yml` files and can export their verified selections. At the same work root this file takes precedence over an XDG attachment and blocks new setup. Invalid legacy settings stop lookup. Development ignores the file.

| Local field             | Meaning                                                      |
| ----------------------- | ------------------------------------------------------------ |
| `version`               | Settings layout version `1`.                                 |
| `work_root`             | Canonical absolute work root used to detect copied settings. |
| `workspace`             | Canonical absolute path to the data workspace.               |
| `workspace_id`          | Descriptor UUID checked when reusing the selection.          |
| `area_id`, `project_id` | Exact lowercase UUIDv7 selections.                           |

Keep this file out of version control. Setup never creates, replaces or migrates it. Work-root attachments leave [draft storage](../guides/worktree-drafts.md#start-a-file) unchanged.

#### Local bindings and portable selections

Both setup forms read `$XDG_CONFIG_HOME/hive/scope-bindings.yml` (default `$HOME/.config/hive/scope-bindings.yml`). The operator defines local aliases and absolute canonical data roots in this file. Each workspace UUID, alias and root must be unique in the file. Workspace aliases use lowercase kebab-case and cannot be UUIDs.

For `--workspace-slug`, select an Area by UUIDv7 or its full slug path from a root Area. For example, `team/dogfooding` identifies a child of `team`. A single segment selects a root Area. A duplicate slug under the same parent is ambiguous. Select a Project by exact UUIDv7 or committed workspace-wide slug. The slug resolves at the same verified snapshot as the Area and Project UUIDs. Display names do not participate in selection.

A local binding can include a legacy `projects` map. On schema 1 its aliases resolve to exact Project UUIDs. On supported schemas 2 and later, including schema 4, setup uses the alias when no committed slug matches. If a slug and alias both match, setup accepts the same UUID and rejects different UUIDs with `AMBIGUOUS_SCOPE` before saving. Use the intended UUID or remove the conflicting local entry. Assign shared slugs explicitly to existing Projects before removing aliases you still use.

Setup writes one private attachment per canonical work root under `$XDG_CONFIG_HOME/hive/work-roots/` without replacing existing files or changing the workspace or Git configuration. Its filename is derived from the canonical root path. The local file also records the directory's device and inode, plus its creation time where available. Hive checks this identity when loading the file. A moved work root does not carry the attachment to its new path, and a replacement directory at the old path gets a stale-attachment error. Move the stale local file aside before setting up the replacement. On filesystems without creation times, device and inode identify the directory, subject to inode reuse after deletion.

An exported selection carries only an integer `version: 1`, `workspace_id`, `area_id`, and `project_id`. Directory identity, local bindings, credentials, runtime state, workflow evidence and aliases stay outside the export.

Setup verifies the candidate using the existing shared initialization lock when applicable, then takes the workspace lifecycle lock. While holding the lifecycle lock, setup takes an exclusive advisory lock on the canonical work-root directory inode. It waits at most ten seconds for that lock, then reports `LOCK_BUSY` if it remains unavailable. Under the directory lock setup rechecks the directory identity, the current XDG attachment and, in regular Hive, the legacy file before publishing. Distinct work roots use distinct directory locks, and publication leaves no lock file in the worktree. The directory lock is released before the lifecycle lock, including on error.

An external rename can occur even while Hive holds the directory lock. XDG setup checks the locked identity immediately before publication and again after the XDG directory is synced. A change found before publication leaves no new file. A change found after publication returns a failure and leaves the path untouched because another invocation may have published a valid replacement there. A sync failure reports an unknown write outcome.

After the failed invocation exits and while no setup process is changing that root, run `hive config show --scope work-root` from the current root. If lookup reports a stale attachment, move only the named XDG file aside and retry setup. Leave a valid attachment in place. Directory identity keeps a stale entry from being adopted by a replacement directory. Identity-free local attachments from preview builds must be recreated through setup or explicit apply.

`hive config export --destination PATH` exports the saved selection after verifying it through the current registered launch. `hive config setup --from-file PATH` uses only the workspace UUID to select the destination's local binding and verifies that binding, its active registered root and both scope IDs before attaching. The destination Workspace alias can differ. Project slugs travel with committed data through backup and restore. Both commands refuse to overwrite their destinations. Ordinary work-root commands continue to accept exact canonical override inputs. Product setup and apply require an existing active registration and a running verified launch. A restored inactive workspace cannot be attached or promoted through these commands.

With `--work-root`, Hive uses the specified directory if it contains the invocation directory. Without it, Hive looks for the nearest saved selection above or at the invocation directory. Discovery skips directories without a selection and checks the selected settings path without following symlinks. Git searches stay within the nearest worktree, including linked worktrees. If no selection exists, Git uses that worktree root for setup guidance. Outside Git, the default for initial setup is the current directory. Use `--work-root` to establish a separate nested work root when an ancestor already has a selection.

For commands that accept overrides, an explicit workspace takes precedence over the saved selection. Area and Project come from explicit selectors or the saved selection for the same workspace. Supply the required scope selectors explicitly for a different workspace. CLI output selection takes precedence over the chosen global file and then the built-in default. A missing selection guides the operator to setup. Malformed settings, symlinks, cross-root copies, and descriptor mismatches fail without picking another root.

`config show --scope work-root` reports the stored path in `work_root_config` and its source in `sources.work_root_config` (`xdg-attachment` or `legacy-work-root`). Full overrides keep that path in the report and identify the effective inputs as CLI selections. When the effective target uses a scope binding, the report also shows the local workspace alias and the Project alias when present. An offline report verifies the effective descriptor and leaves committed scope membership unverified.

Use `--verify-runtime` for an owned snapshot check that reports the current workspace UUID, database and loopback port, and the committed Area slug path for an effective scope binding. On supported storage schemas 2 and later, including schema 4, it also reports the selected Project's committed `project_name` and `project_slug` (null if unassigned). Supplied endpoint fields act as assertions. The previous complete explicit endpoint also remains available for verification.

The files carry selection and presentation preferences. Callers, actors, credentials, endpoints and grants are excluded. The current Codex reader helper supplies process-scoped connection input. Verified host assignment enforcement belongs to [#132](https://github.com/mols3131d/hive-system/issues/132). A future verified host binding must constrain both saved and effective selections. Shared runtime argument resolution is tracked in [#131](https://github.com/mols3131d/hive-system/issues/131).

#### Configured record commands

On Linux, the commands below use registered resolution when explicitly given `--work-root`, when a required selector is omitted, or when a read selects a workspace explicitly. Without those conditions the complete legacy invocation retains its endpoint and scoped reader behavior. A configured call uses the current launch under the workspace lifecycle lock. A supplied UUID, database or port must match that launch. For diagnostics, inspect the selection with `config show --scope work-root` and add `--verify-runtime` to verify the endpoint. A stopped, unverified or mismatched run returns an error. Start a runtime only through the explicit lifecycle workflow.

The [caller and operation](dolt-mvp-contract.md#callers-and-routine-work)
determine which commands and decision inputs are available. Only the
operator can run Bot and conversation commands, select a Bot for Context
or list all Resources or Labels. Agents use `--agent` for scoped work and
can create Areas directly. Operators may use `area create --direct` without
review evidence. Both paths verify revisions, parent ancestry, sibling slug
uniqueness, replay and recovery.

Configured calls select the output format from the CLI, the user settings, or the default before validating endpoint values. When a Task Area or Project fails committed scope verification, the error identifies that input and its source. The diagnostic records the selected workspace and its source. The suggested work-root inspection uses the exact root and preserves explicit overrides. When the workspace was selected from saved settings, the command reads that selection from the same work root. Registered resolution returns `NOT_IMPLEMENTED` on other platforms.

| Command                                                                                                                | Configured selection                                                                                                     | Explicit operation inputs                                                                                                                                                                                                                                                                                                 |
| ---------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `artifact list`                                                                                                        | Workspace and the saved Project unless `--scope` supplies a direct scope.                                                | Optional page and cursor.                                                                                                                                                                                                                                                                                                 |
| `artifact show`                                                                                                        | Workspace.                                                                                                               | Artifact ID and existing explicit scope coverage for each direct link.                                                                                                                                                                                                                                                    |
| `artifact create`                                                                                                      | Workspace and the Area selected by `--area` or the saved Area when `--if-match AREA=REV` indicates a link.               | Kind, title, file, actor, request ID and any applicable evidence. For a linked create, supply the Area revision. Omitting the link selectors creates a standalone Artifact.                                                                                                                                               |
| `artifact update`                                                                                                      | Workspace.                                                                                                               | Artifact ID, selected Area for a linked record, revision, file, actor, request ID and any applicable evidence.                                                                                                                                                                                                            |
| `task list`, `ready`, `blocked`                                                                                        | Workspace and the intersection of Area and Project. A supplied Area or Project replaces its matching field for the call. | Optional filters, page and cursor. Explicit `--all` selects the workspace without Area or Project flags. `--project-only --project ID` selects a Project without applying a saved Area.                                                                                                                                   |
| `task show`                                                                                                            | Workspace.                                                                                                               | Exact Task ID or number.                                                                                                                                                                                                                                                                                                  |
| `task create`, `update`, `note`                                                                                        | Workspace and selected Area.                                                                                             | Contents, actor, request ID, applicable evidence and each command's record, revision and Claim requirements.                                                                                                                                                                                                              |
| `task select`, `claim`, `cancel`, `reopen`, `release`, `recover`, `submit`, `submit-epic`, `request-changes`, `accept` | Workspace and its saved Area, with a per-call `--area` override. A different workspace requires its own `--area`.        | Exact Task ID and the [transition's actor, revision, request, and decision inputs](dolt-mvp-contract.md#3-cli-skill-and-hooks).                                                                                                                                                                                           |
| `project list`, `show`                                                                                                 | Workspace. `show` uses the saved Project when the positional ID is omitted.                                              | Optional list filters and cursor. A positional ID overrides the saved Project. The list covers all Projects in the workspace.                                                                                                                                                                                             |
| `area list`, `tree`, `show`                                                                                            | Workspace. `show` uses the saved Area when the positional ID is omitted.                                                 | Optional `--parent` for children or `--root` for a subtree. Omitting those options preserves the root list or full tree. A positional ID overrides the saved Area.                                                                                                                                                        |
| `resource list`, `show`                                                                                                | Workspace. An unscoped list uses the saved direct Area.                                                                  | Select one of `--area`, `--task` or operator-only `--all`. The show requires the Resource UUIDv7.                                                                                                                                                                                                                         |
| `label list`                                                                                                           | Workspace. An unscoped list uses the saved Project.                                                                      | Select one of `--area`, `--project`, `--task` or operator-only `--all`.                                                                                                                                                                                                                                                   |
| `directive list`, `show`                                                                                               | Workspace.                                                                                                               | One explicit policy scope. The show requires an exact Directive UUIDv7.                                                                                                                                                                                                                                                   |
| `bot list`, `show` (metadata)                                                                                          | Workspace.                                                                                                               | The show requires an exact Bot UUIDv7.                                                                                                                                                                                                                                                                                    |
| `bot show` (Soul)                                                                                                      | Workspace and its registered runtime.                                                                                    | Exact Bot UUIDv7 and full Git commit ID via `--asset-commit`.                                                                                                                                                                                                                                                             |
| `bot register`, `retire`                                                                                               | Workspace and its registered runtime.                                                                                    | Registration requires slug, name and the clean asset HEAD via `--asset-revision`. Retirement requires the Bot UUIDv7 and expected revision. Both require actor, request ID and current review evidence.                                                                                                                   |
| `conversation list`                                                                                                    | Workspace and its registered runtime.                                                                                    | Bot UUIDv7, with optional limit and cursor.                                                                                                                                                                                                                                                                               |
| `conversation show`, `export`                                                                                          | Workspace and its registered runtime.                                                                                    | Bot and conversation UUIDv7s. Export requires a new `--destination`.                                                                                                                                                                                                                                                      |
| `conversation import`                                                                                                  | Workspace and its registered runtime.                                                                                    | Active Bot UUIDv7 and exactly one of `--file` or `--stdin`.                                                                                                                                                                                                                                                               |
| `context resolve`                                                                                                      | Workspace and its registered runtime.                                                                                    | Policy root, asset commit, actor and Area, Project or Task scope. A Bot is optional for the operator. Body selection, invocation and evidence remain explicit where required.                                                                                                                                             |
| `operation show`                                                                                                       | Workspace and its registered runtime.                                                                                    | Task receipts require exact request, Area and Task IDs, actor, invocation and evidence. Planning receipts require `--planning`, an explicit workspace, request and original actor. A child Area requires the original parent as `--area`. Membership requires the original Area, Task and destination `--target-project`. |
| `validate --all`                                                                                                       | Workspace.                                                                                                               | `--all` confirms whole-workspace validation.                                                                                                                                                                                                                                                                              |
| `project create`, `add-task`                                                                                           | Workspace.                                                                                                               | Project name for creation. For membership, exact Project and Task IDs, the Task's owning Area and each record's expected revision. Actor and request ID remain explicit. Operators and agents can omit review inputs.                                                                                                     |
| `project set-slug`                                                                                                     | Workspace.                                                                                                               | Exact Project ID, slug, expected revision, actor, request ID and a current `--evidence-file`.                                                                                                                                                                                                                             |
| `area create`                                                                                                          | Workspace.                                                                                                               | Slug, name, actor, request ID and any applicable evidence. Operators may use `--direct`. With neither parent nor revision selector, create a root. For a child, supply `--parent` and the matching parent revision.                                                                                                       |
| `task add-dependency`, `remove-dependency`, `set-parent`                                                               | Workspace.                                                                                                               | Explicit Task IDs, owning Areas and expected revisions for every affected endpoint. Parent edits identify the current and proposed endpoints as applicable. Supply the actor and request ID. Cross-Area edits require `--evidence-file` covering every endpoint.                                                          |

For Project, Area, Resource, Label, Directive, Bot metadata and validation, a complete endpoint without a workspace or work-root override uses the existing explicit path and its required selectors. Configured Label cursors use the verified launch endpoint, so a cursor issued before a port change must be restarted.

Bot, Project, Area and Task relationship writes reuse the registered connection only. Their saved Area and Project do not enter the write. The complete explicit write form includes `--workspace` and all three endpoint fields. A request binds the chosen workspace and explicit operation inputs in either mode, so a retry through either mode can verify the same receipt.

Soul inspection, Context and Operation use the existing explicit path with `--workspace` and all three endpoint fields when `--work-root` is omitted. Configured calls use only the workspace selection. They keep the command's explicit scope and evidence. A configured Soul read uses the registered runtime's committed Bot registry and the Git objects in the same workspace. The full explicit Soul form retains copy inspection with the descriptor and portable workspace UUID checks. A failed registered-runtime check ends the configured call.

Conversation calls use only the workspace selection from settings. The registered path pairs the committed Bot registry and the opened private conversation root of the same workspace under the lifecycle lock. List cursors bind to the actual runtime endpoint and commit, so a port or commit change requires a fresh page. Import and export publish after the runtime recheck. With `--workspace` and all three endpoint flags and without `--work-root`, list, show and export retain portable UUID validation for explicit copies. Explicit import still requires the owned runtime. See the [private conversation file contract](#private-bot-conversation-file-contract) for file and visibility rules.

Operation inspection holds the shared lifecycle lock and can verify a committed receipt while a pending request exists. If the receipt is absent, a pending marker yields `COMMIT_UNCERTAIN`; a verified snapshot without a pending marker yields `NOT_FOUND`.

For a different explicit workspace, supply the scope that the command needs. The saved Area and Project apply only to their matching workspace. Settings do not create links, alter revisions, or authorize operations. Configured readers and writers use the existing private per-launch credentials in the Hive process. Legacy explicit reads continue to use the operator's scoped reader environment. Other commands retain their existing explicit selectors. [Further command coverage](https://github.com/mols3131d/hive-system/issues/131)

### Local Area and resource bindings

Hive reads local Area and Resource bindings from the optional machine-local `$XDG_CONFIG_HOME/hive/bindings.yml`. A binding maps a canonical resource directory to a registered Resource and optional scope. This also supports non-Git directories and keeps the binding file outside external projects.

Example `$XDG_CONFIG_HOME/hive/bindings.yml`:

```yaml
version: 2
bindings:
  - path: /example/non-git-docs
    workspace: /example/hive-userdata
    workspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b
    resource_id: 0195f1b2-4000-7000-8000-000000000010
    area_id: 0195f1b2-4000-7000-8000-000000000001
    project_id: 0195f1b2-4000-7000-8000-000000000020
```

| Field          | Type    | Requirement                                                                                                                     |
| -------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `version`      | integer | Required; must equal `2`.                                                                                                       |
| `path`         | string  | Required canonical local directory path. Reject duplicate paths after normalization with `INVALID_CONFIG`.                      |
| `workspace`    | string  | Optional local path to the Dolt workspace root; if omitted, resolves through `config.yml` `workspace` or fails if none applies. |
| `workspace_id` | string  | Optional canonical lowercase workspace UUID. When supplied, match the resolved workspace ID exactly.                            |
| `resource_id`  | string  | Required lowercase UUIDv7 matching a registered row in `resources`.                                                             |
| `area_id`      | string  | Optional lowercase UUIDv7 matching an Area linked to `resource_id` in `area_resources`.                                         |
| `project_id`   | string  | Optional lowercase UUIDv7 matching an existing row in `projects`.                                                               |

- Resolve a supplied resource root by exact canonical path. Otherwise choose the longest registered directory path containing the canonical invocation directory. Compare path components and refuse an ambiguous match. Obtain bindings only from the machine-local file.
- Exact Resource lookups use a valid configured output format for both successful reports and selection errors. An explicit output format takes precedence.
- A Resource may be linked to multiple Areas in `area_resources`. If neither CLI `--area` nor the binding specifies `area_id` and `resource_id` maps to more than one Area, return `AMBIGUOUS_SCOPE` with the bounded candidate Area IDs and slugs — **never silently choose**.
- Local bindings are convenience data, never an authority grant or harness installation.

### Lookup precedence, refusal rules, and provenance

Resolve workspace and scope in strict order:

1. Explicit CLI flags (`--workspace`, `--area`, `--project`, `--resource`).
2. Applicable verified local binding in `bindings.yml`.
3. Global workspace default in `config.yml`.
4. Validated XDG default candidate (`$XDG_DATA_HOME/hive/userdata/`).

Refusal rules (fail closed):

- **No fallback on explicit error:** An invalid or incompatible explicit CLI target fails immediately without consulting bindings, user defaults, or the XDG candidate.
- **Verify the binding when used:** Reject an invalid selected binding or an incompatible bound workspace. Report the selected input source and a typed failure.
- **Explicit workspace and scope:** A valid `--workspace` selects that workspace even when the invocation directory has a binding elsewhere. Ignore scope IDs from bindings for a different workspace. Explicit Area and Project IDs take precedence over matching-workspace defaults and must validate in the selected workspace. If the command still requires a scope and has no applicable selection, return a typed scope error.
- **XDG candidate is read-only discovery:** Presence of `$XDG_DATA_HOME/hive/userdata/` requires a valid `hive-workspace.yml` and compatible `db/`; it never authorizes initialization or policy adoption.
- **Hook invocation boundary:** Optional `hook dispatch` requires an explicit or prebound target and must not fall back to the user default or XDG candidate.

Every config, context, and doctor report records explicit source provenance and omits unavailable fields rather than inventing values:

| Provenance field        | Allowed values                                         |
| ----------------------- | ------------------------------------------------------ |
| `sources.workspace`     | `cli`, `binding`, `work-root`, `global`, `xdg-default` |
| `sources.area`          | `cli`, `binding`, `work-root`, `task`                  |
| `sources.project`       | `cli`, `binding`, `work-root`                          |
| `sources.output_format` | `cli`, `global`, `default`                             |

Reports also include `workspace_id`, canonical `workspace_root`, `policy_revision`, and the nonsecret source file paths that contributed to resolution (`user_config`, `binding`, `descriptor`).

## Canonical asset root and reserved runtime/state layout

### Canonical asset root (`<workspace-root>/assets/`)

`<workspace-root>/assets/` is a dedicated native Git repository owned by the user and separate from `db/` and `conversations/`.

- **Required Bot Soul:** `assets/bots/<slug>/SOUL.md`, where `<slug>` is a workspace-wide unique immutable lowercase kebab-case identifier matching `bots.slug` in Dolt. Never reuse retired slugs.
- **Committed snapshot only:** Activation and `context resolve` read `SOUL.md` from an explicit clean committed Git tree (`asset_commit`). Dirty, staged-only, or untracked files are never activation inputs.
- **Management-file exclusion:** Optional `assets/bots/<slug>/README.md` and `assets/bots/<slug>/AGENTS.md` are management-only files. They are never required for registration or validation, malformed optional files must not enter identity context, and `context resolve` strictly excludes them. Never use `assets/bots/<slug>/` as a host working directory when the host auto-discovers `AGENTS.md`.
- **Content and path guards:** Require valid UTF-8, strip management frontmatter before injecting the Soul body into runtime context, reject path traversal and symlinks/reparse points escaping `assets/`, and require any identity fields explicitly present in `SOUL.md` to match the `bots` registry row.
- **Deferred curated memory:** Logical `memories/LATEST.md`, `memories/core/`, and `memories/references/` views over `bot_memories` are proposed deferred for MVP and have no required physical files in `assets/`.

### Reserved state and runtime layout

All machine-local operational state lives under `$XDG_STATE_HOME/hive/` and `$XDG_RUNTIME_DIR/hive/`, keyed by stable lowercase `workspace_id` so two workspaces cannot collide and a copied workspace at another path cannot silently acquire active writer authority.

```text
$XDG_STATE_HOME/hive/
├── workspaces/
│   └── <workspace_id>/
│       ├── lock                  # OS-held exclusive advisory lock (stable inode; never unlink/steal)
│       ├── active-root.json      # Local write authority and, after enrollment, the transfer journal
│       ├── pending-request.json  # Durable pending-commit marker (no payload body or credentials)
│       ├── stopped-request.json  # Verified exit evidence bound to a pending marker
│       └── server.json           # Owned Dolt SQL Server PID, start identity, nonce, endpoint ref
└── diagnostics/                  # Optional redacted local diagnostics only

$XDG_RUNTIME_DIR/hive/         # Used only when XDG_RUNTIME_DIR is absolute and private
└── workspaces/
    └── <workspace_id>/
        └── dolt.sock             # Mode 0600 private Unix socket (when supported by pinned Dolt)
```

- **Active-root verification:** Under the `workspace_id`-keyed lock, writers verify that the target canonical `workspace_root` matches `active-root.json` and `db/` `workspace_meta.workspace_id`. A restored copy at a different path remains inactive until explicitly promoted after verifying the old authority stopped and preserving final history.
- **Pending-request marker:** Records the format version, exact workspace, request, base commit, bounded launch and session identity, payload fingerprint and receipt digest. Version 1 denotes a Task note and records `area_id` and `issue_id`. Version 2 also records a kind for Task create, update, dependency add or remove, or parent changes. Version 3 uses `artifact_id` for Artifact creation, updates and link additions. Linked operations include `area_id` for a direct Area link or the owner of the linked Task. The fingerprint and receipt bind the exact target. Version 4 records `area_id` and the optional `parent_id` for Area creation, or `project_id` and the member Task's `area_id` when applicable for Project planning, or `bot_id` for Bot registration or retirement. Version 4 also carries exact Area and Task IDs for Task select, claim, release, recover, submit, submit-epic, request-changes, accept, cancel and reopen. Reconcile before any replay or new write.
- Keep runtime state and local config outside `db/`, `assets/` and backup manifests. Obtain credentials through the explicitly selected machine-local runtime mechanism. Preserve the existing environment-based reader credentials for validation.

#### Workspace status

`hive --json workspace status [--workspace PATH]` uses the descriptor selector with explicit workspace, applicable local binding, user configuration, and XDG candidate precedence. It opens the Hive state directory and selected UUID directory without following symlinks. Missing state is valid. Status reports the descriptor UUID, canonical root, selection source, policy pin, and storage schema version. It makes no network connection by default.

Status and the lifecycle commands consume strict UTF-8 JSON records, each bounded to 64 KiB, with no extra or duplicate fields. The following version 2 records apply to ordinary local installations. Linux [transfer enrollment](#enrolled-workspace-authority) replaces only the registration with version 3.

| Record             | Required fields in addition to `version`                                                                                                                                                                                                                                                             |
| ------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `active-root.json` | `workspace_id` (canonical lowercase UUID used for both descriptor and committed DB identity), `workspace_root` (exact canonical absolute path string)                                                                                                                                                |
| `server.json`      | The same `workspace_id` and `workspace_root`, positive integer `pid`, Linux boot UUID `boot_id`, positive integer `start_ticks` (field 22 of `/proc/<pid>/stat`), per-launch canonical lowercase UUID `nonce`, and `endpoint` with an integer TCP `port` (1–65535) and explicit Dolt `database` name |

The server record requires a matching registration. Its endpoint denotes TCP on `127.0.0.1`. Registration matching establishes agreement with local configuration. On Linux, `pid_start_verified` establishes matching boot, PID and process start ticks for a live process in the caller's procfs view. Without readable process evidence the process remains `recorded`. A different root or UUID, stale boot or process start, or a dead or missing recorded PID fails closed. The nonce is a launch record identifier.

Supply all of `--workspace-id UUID --database NAME --port PORT` to inspect committed identity using the existing SELECT-only reader and `HIVE_DOLT_USER` and `HIVE_DOLT_PASSWORD`. The expected UUID must match the descriptor, and the target must match the recorded endpoint when one exists. A successful read verifies the selected database, Dolt version, committed main snapshot, supported schema, and workspace UUID. With a server record it upgrades the endpoint observation to `committed_identity_verified`. This verifies the SQL identity returned through the endpoint. Binding that endpoint to the recorded process and on-disk root requires further evidence. Status reports endpoint ownership as `unverified` and operational state as `unknown`.

A safely readable `pending-request.json` is enough to report `recovery_required`, even if its contents are incomplete. Status does not interpret its payload. Status observes files without taking the writer lock, so lifecycle commands must reverify under that lock. These observations grant no mutation authority and provide no evidence about worker execution, claims or stop.

#### Enrolled workspace authority

Enrollment keeps the same workspace UUID, state directory layout and lifecycle lock. The stopped source replaces its existing registration. The receiver reserves a fresh UUID directory containing the lock and blocked registration together. Existing or incomplete receiver state prevents enrollment. Older clients reject the new registration even when the enrolled installation is active. Do not copy, edit, downgrade or delete runtime state to regain access.

The private `active-root.json` record contains integer `version: 3`, `workspace_id`, `access`, the serialized `journal` and a SHA-256 `checksum` over the UUID, access and journal. The checksum detects accidental changes. The protocol separately authenticates remote decisions. The journal binds the pair, installation, trusted control history, local root and phase, including the generation and transaction ID during a move. A registered copy records its canonical root, directory inode, policy revision, Dolt and asset Git commits, Project IDs and slugs, and an optional conversation manifest digest.

| Local access | Permitted behavior                                                                                                                                                                                  |
| ------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `reserved`   | The receiver has no local root yet. It can receive a verified offer.                                                                                                                                |
| `active`     | Only the matching root can start, recover or write. Local work can proceed offline. The recorded commits anchor history for the next move.                                                          |
| `frozen`     | The source is blocked before the internal verified backup. Only explicit cancellation with proof that publication was impossible or that abort or cancellation won can reopen the unchanged source. |
| `incoming`   | The restored target stays inactive through approval and acceptance. Only the verified winning acceptance can activate that exact copy.                                                              |

Before freezing a source or publishing a restored directory, check that the full version 3 registration can fit in 65,536 bytes through the remaining local phases, including recovery. Reuse the registration serializer and include the escaped journal string. Preserve the previous registration on failure. A restored directory must retain its identity through registration even when another directory contains identical revisions.

Each transition compares the complete expected journal under the exclusive workspace lock. Hive syncs a private replacement file, renames it over the registration and syncs the directory. The access change and journal become visible together. The lock covers the stopped-store checks and frozen backup. Hive releases it before network requests, records possible publication or acceptance before sending, and rechecks local state under lock before applying a response. Uncertain outcomes keep writes blocked.

For remote sync status, compare the local registration and the identities of the state directory and lock file again under the UUID lock after verifying the remote history. Discard inconsistent observations. Report the recorded snapshot only for a received or accepting transfer. Actual activation still requires verification of the copy on disk.

Before enrollment, transfer or activation, Hive checks that retained history preserves issued Task numbers and confirmed receipts. When receipts exist, a temporary read-only Dolt server on loopback inspects a private copy of the stopped store. Hive checks each supported operation’s evidence and original effects at the commit that introduced the receipt. Unknown operations, missing proof or an unconfirmed server shutdown block the move. Historical approval grants no current permissions.

`backup restore` creates an inactive copy. Every move, including a return, uses a fresh target and preserves previous roots. Hive checks the previous local copy against its recorded revisions and requires both histories to continue from those commits. It rechecks the target's clean revisions and opted-in conversation digest before activation. A former root stays blocked even when its data matches the new root. Start the new root explicitly after activation and update local bindings separately.

`workspace status` reports `unregistered` when no registration exists. A blocked registration or a different registered root returns `AUTHORITY_UNVERIFIED`. Use `hive sync status --workspace-id UUID` for the local phase and recovery action. Neither an inactive copy nor a stopped or unavailable peer grants write authority.

#### Workspace start, stop and recovery

```sh
hive --json --workspace PATH workspace start --dolt-bin PATH --port PORT
hive --json --workspace PATH workspace stop
hive --json --workspace PATH workspace recover --previous-boot
hive --json --workspace PATH workspace recover --dolt-bin PATH
```

Use an existing bootstrapped workspace and an already registered canonical root. The Linux lifecycle requires a workspace state directory owned by the caller with mode `0700`, Dolt 2.7.6, procfs, pidfds, and a local filesystem exposing the Dolt storage lock. All three commands acquire the stable workspace-ID lock. Start requires a free loopback port from 1024 through 65535. A pending request blocks start and is preserved by stop.

Start provisions launch-specific credentials in a private directory beneath the workspace state directory. The reader receives database SELECT. The initial writer receives database SELECT and UPDATE on `workspace_counters` for the scoped transaction verification. The running response identifies the reader account and private password file for use with the existing reader environment variables.

Start writes and syncs `run-<nonce>/server-config.yaml` (mode `0600`) beneath the private workspace state directory. Dolt receives the same bytes through an inherited sealed Linux file descriptor with `--config /proc/self/fd/<fd>` and `--skip-root-user-initialization`. The config contains the loopback listener and local paths for the selected database and private Dolt state. Credentials stay in the existing private files. Hive leaves any prior `db/config.yaml` in place.

Start and stop verify the boot and process start identity, the launched executable and arguments, the process's exclusive kernel lock on the selected `db/.dolt/noms/LOCK` inode, and its exact loopback listener. The launch-specific reader then verifies the committed workspace UUID and schema, bracketed by process, store, and listener checks. Stop sends SIGTERM through the verified pidfd and waits for process exit before removing the local server record. Start always refuses an existing server record.

For launches using `--config`, ownership verification checks the process's inherited descriptor against the synced private `config-id` record and verifies its seals and exact bytes for the selected database, launch directory and endpoint. A running legacy launch remains eligible for verified stop when its arguments exactly match the launcher that supplied all settings as command-line flags and all existing ownership checks pass.

New Task creation requires INSERT on `task_schemas`. Updated launches grant the writer INSERT and DELETE on `issue_claims`. Claim requires INSERT. Release, recover and submit require DELETE. New launches also grant the writer INSERT on `artifact_issues` for explicit Artifact-to-Task links. A missing grant blocks insertion before the write. Older launches can run operations covered by their existing grants. Use explicit stop and start with the updated Hive binary to provision a missing grant. If a marker is present, follow the recovery flow below before starting.

##### Previous boot

After a [Linux or WSL2 restart](../guides/wsl2.md#recover-after-a-reboot),
`workspace recover --previous-boot` accepts only a private server record for
the active root with a different valid Linux boot UUID and an absent PID.
The saved launch configuration must match the canonical database, nonce
directory and loopback port. A legacy launch without this file, an interrupted
launch or migration, a pending request or a retained stop proof blocks cleanup.
Hive also refuses unknown entries in the state or launch directory, including
unexpected files inside Dolt's private `.dolt` and `.doltcfg` directories.

Hive holds the lifecycle lock, the exclusive lock on `db/.dolt/noms/LOCK`
and the recorded loopback port while rechecking ownership and removing
`server.json` and its private `run-<nonce>` directory. If Dolt left
`db/.dolt/sql-server.info`, its PID and port must agree with the launch.
Hive leaves that file for Dolt to refresh on start. Recovery signals no
process, produces no exit proof and reports `state: stopped` and
`outcome: previous_boot`. Hive refuses a repeat attempt with no record or a
current-boot record and leaves the state unchanged. Start explicitly to verify
committed identity and obtain fresh credentials.

##### Pending request

If an owned launch has a safely readable pending marker, `workspace stop` durably records the pidfd-verified exit before removing the launch directory and server record. The proof binds the registered workspace lock and state directory, exact launch, canonical store, executable identity and digest, and exact marker identity and digest. Recovery can finish interrupted launch cleanup when the surviving records match that proof.

`workspace recover --dolt-bin PATH` supports v1 Task note, v2 Task create, update, and dependency and parent edits, v3 Artifact create, update and direct Area or Task link additions, and v4 Area create, Project create, Project membership, Bot registration and retirement, and Task select, claim, release, recover, submit, submit-epic, request-changes, accept, cancel and reopen markers. It requires the absolute path to the same Dolt executable used by that launch. It holds the registered workspace and canonical Dolt storage locks while a temporary loopback server reads a private copy of the store and working set with a fresh SELECT-only account. It stops the temporary server before clearing the exact marker. Recovery uses the same marker decoder and outcome checks as live reconciliation.

Recovery reports `confirmed` for a matching receipt introduced at clean HEAD. It verifies active Area ancestry at the recorded base for both Task creation and updates. For creation it checks the Task ID, revision, number and counter change. For updates it verifies the exact edit. For Artifacts it verifies the row and direct links, including the exact target and both endpoint revisions for link additions. A Task link identifies the owning Area without adding a direct Area link. A body edit preserves existing links. For Bot registration it verifies the historical Bot row and receipt, including the reviewed asset revision, from Dolt history. For Bot retirement it verifies the active Bot's expected revision and zero Claims at the recorded base, then verifies the exact registry update and receipt at the introducing commit. For parent edits it verifies the exact relationship and incident Task revisions. For Task lifecycle changes it verifies the typed transition and the exact associated Task and Claim insertion or removal, including stored stop evidence and exact closure fields where applicable. Recovery reports `rolled_back` for a verified clean HEAD at the recorded base with no receipt in retained history. The selected workspace stays stopped. Unavailable proof, an unsupported marker, or inconclusive history keeps the marker and returns `COMMIT_UNCERTAIN`. An interruption can leave a private `.recovery-*` directory under the workspace state directory for local inspection and cleanup.

## Private Bot conversation file contract

Only the operator can import, list, read or export private Bot conversations for human recall outside Dolt and Git. `0001_initial.sql` adds no session table, and Hive maintains **no database table and no global index file** for conversations.

### Naming and layout

Store each imported conversation snapshot as one immutable UTF-8 Markdown file under `<workspace-root>/conversations/`:

```text
<workspace-root>/conversations/bots/<bot_id>/<conversation_id>.md
```

- `<bot_id>`: canonical lowercase UUIDv7 matching `bots.id` in Dolt.
- `<conversation_id>`: fresh application-generated lowercase UUIDv7 allocated per import.
- Directory mode `0700` and file mode `0600` where supported.
- Repeated imports with the same `--session-ref` allocate a new `<conversation_id>` and create a new file, preserving all earlier files and bytes unchanged.

### Minimal metadata and body format

Each file begins with a delimited YAML frontmatter block (`---` ... `---`) followed by the user-selected UTF-8 Markdown body verbatim:

```markdown
---
version: 1
workspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b
bot_id: 0195f1b2-5000-7000-8000-000000000001
bot_slug: trial-bot
conversation_id: 0195f1b2-6000-7000-8000-000000000001
imported_at: "2026-11-27T09:00:00Z"
title: "Release readiness discussion"
provenance:
  source: file
  session_ref: "synthetic-host-session-01"
  body_sha256: "c13dcf456b4c68087bad7c2a2cfac88ec18cbc08a551cd0d6c3523e307bfa9f2"
---

# Release readiness discussion

Synthetic Bot conversation body preserved verbatim for human recall.
```

| Field                    | Type    | Requirement                                                                                                                |
| ------------------------ | ------- | -------------------------------------------------------------------------------------------------------------------------- |
| `version`                | integer | Required; must equal `1`.                                                                                                  |
| `workspace_id`           | string  | Required canonical lowercase UUID matching `hive-workspace.yml` and the committed `workspace_meta.workspace_id`.           |
| `bot_id`                 | string  | Required; lowercase UUIDv7 matching directory `<bot_id>` and `bots.id`.                                                    |
| `bot_slug`               | string  | Required; lowercase kebab-case slug matching `bots.slug` for `bot_id`.                                                     |
| `conversation_id`        | string  | Required; lowercase UUIDv7 matching `<conversation_id>.md` filename stem.                                                  |
| `imported_at`            | string  | Required; RFC 3339 UTC timestamp.                                                                                          |
| `title`                  | string  | Optional; nonempty single-line string, max `255` chars, no control characters.                                             |
| `provenance.source`      | string  | Required; `file` or `stdin`.                                                                                               |
| `provenance.session_ref` | string  | Optional; opaque host session reference, max `255` chars, no control characters; may recur across imports.                 |
| `provenance.body_sha256` | string  | Required; 64-character lowercase SHA-256 hex digest of the exact UTF-8 body bytes after the closing frontmatter delimiter. |

Frontmatter uses the same strict YAML parser rules (`deny_unknown_fields`, `<= 64 KiB`, no anchors/aliases/tags/duplicate keys). Candidate body size limit is `4 MiB` UTF-8 bytes; reject oversize inputs, invalid UTF-8, or NUL bytes with a typed error and no silent truncation.

### Validation, atomic publication, and reads without an index

- **Import (`conversation import`):**
  1. Acquire the workspace's OS-held exclusive lock (`$XDG_STATE_HOME/hive/workspaces/<workspace_id>/lock`).
  2. Validate workspace identity (`hive-workspace.yml`, `active-root.json`, and `db/` `workspace_meta.workspace_id`) and verify the target Bot is registered and **active** (`bots.retired_at IS NULL`). Reject retired Bots on new imports.
  3. Validate the explicit `--file` (regular file, `O_NOFOLLOW`, no traversal/symlink escape) or `--stdin` input as UTF-8 within size bounds, compute `body_sha256`, and allocate a fresh UUIDv7 `conversation_id`.
  4. Ensure `conversations/bots/<bot_id>/` exists (`0700`, no symlink escape), write the complete frontmatter and verbatim body to a sibling temporary file (`.tmp-<conversation_id>-<nonce>`, mode `0600`), and `fsync` the temporary file.
  5. Publish atomically with no-clobber semantics (such as `link` + `unlink` or non-replacing atomic rename) to `<conversation_id>.md` so an existing file can never be overwritten, then `fsync` the parent directory before releasing the lock. Remove the temporary file on any failure.
  6. Do **not** create a Dolt transaction, Dolt mutation receipt, Task revision update, or global index file.
- **Historical list, show, and export (`conversation list`, `show`, `export`):**
  - Permitted for **both active and retired** registered Bots in the selected workspace (`bots` row must exist; `retired_at` may be set).
  - `conversation list` reads bounded metadata from regular published files in the selected Bot directory. Exclude unpublished staging files and refuse unsafe paths. Validate the workspace, Bot and filename identity. Sort by conversation ID descending and page at 25 by default or up to 100. Bind cursors to the selected workspace, Bot, query, sort and a digest of the observed published metadata. A changed scope or published set returns `STALE_CURSOR`. Return `CONTEXT_LIMIT` if the scan cannot complete within the implementation's bounded metadata budget. Read conversation bodies through explicit show, export or backup.
  - `conversation show` opens `<conversation_id>.md` via descriptor-relative `O_NOFOLLOW`, validates all frontmatter fields and `body_sha256`, and returns metadata plus body without modifying state or runtime context.
  - `conversation export` validates the stored file identically and writes a standalone UTF-8 Markdown copy to a new safe destination (no-clobber, no symlink escape).
- **Context and backup/restore boundaries:**
  - `context resolve` strictly excludes `conversations/` by default.
  - Ordinary `backup create` backs up paired Dolt and `assets/` Git revisions and excludes `conversations/` by default, recording in the manifest that conversations were omitted.
  - `backup create --include-conversations` (under the exclusive workspace lock) includes a `conversations` section in the backup manifest **even when its file list is empty**, binding each entry to `workspace_id`, `bot_id`, `bot_slug`, `conversation_id`, safe relative path, and SHA-256 digest.
  - `backup restore` without `--include-conversations` validates and restores only the paired Dolt/Soul snapshot into a separate empty inactive target and omits any bundled conversation files.
  - `backup restore --include-conversations` requires the manifest's `conversations` section before writing the target (returning a typed error if absent), validates digests, paths, `workspace_id`, registered Bot (active or retired), `conversation_id`, and UTF-8 bodies, and restores the files into the inactive target's `conversations/` root outside Git worktrees.

## Synthetic inputs and verification boundaries (`#18` and `#20`)

All verification must run on isolated disposable directories using synthetic UUIDs, synthetic `SOUL.md`, and synthetic UTF-8 Markdown conversations. Never read or write live workspaces, real user data, or credentials. Native host activation and `AGENTS.md` auto-discovery verification remain owned by `#14`/`#20`.

| Boundary                              | Owning issue                | Synthetic inputs                                                                                                                                                            | Required verification                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ------------------------------------- | --------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| XDG discovery                         | `#18` (`A01`)               | A synthetic Dolt workspace and its XDG config, with unset, empty, and relative XDG variables                                                                                | Unset, empty, and relative XDG config and data variables fall back correctly; relative or unset `XDG_RUNTIME_DIR` uses loopback; missing `HOME` fails closed                                                                                                                                                                                                                                                                                                                                             |
| Precedence, bindings & provenance     | `#18` (`A01`, `A11`)        | Synthetic CLI flags, machine-local `bindings.yml` with Git and non-Git directories, `config.yml`, and XDG candidate                                                         | Order `cli > binding > user > xdg-default` with exact `sources.*` provenance; invalid CLI target refuses without fallback; a valid explicit workspace wins over a different directory binding without borrowing that binding’s scope; explicit Area and Project win over same-workspace defaults. Ambiguous scope returns `AMBIGUOUS_SCOPE`. Duplicate canonical binding paths return `INVALID_CONFIG`. A multi-Area Resource returns candidates. External project files and Git config remain untouched |
| Strict YAML, paths & runtime state    | `#18` (`A11`, `A14`)        | Malformed YAML (unknown/duplicate keys, anchors, tags, `> 64 KiB`, non-UTF-8), symlinks escaping root, descriptor/DB `workspace_id` mismatch, and an inactive restored copy | Typed errors with redacted diagnostics; symlink traversal refused; `workspace_id` mismatch fails closed; `workspace_id`-keyed lock and `active-root.json` block writes to an inactive copy; no secrets or machine-local bindings in `hive-workspace.yml`, `db/`, `assets/`, or backup manifests                                                                                                                                                                                                          |
| Committed Soul & management exclusion | `#20` (`A06`, `A20`, `D03`) | Synthetic `assets/bots/<slug>/` with committed `SOUL.md`, dirty/untracked `SOUL.md`, optional `README.md`/`AGENTS.md`, and symlink escape                                   | Dirty/untracked Soul and symlink escapes fail; management frontmatter stripped from Soul payload; optional `README.md`/`AGENTS.md` never required and strictly excluded from `context resolve`                                                                                                                                                                                                                                                                                                           |
| Private Bot conversations             | `#20` (`A06`, `A11`, `D01`) | Synthetic active and retired Bots, two UTF-8 Markdown imports sharing one `--session-ref`, corrupt `body_sha256`, mismatched IDs, oversize/non-UTF-8/symlink input          | Atomic lock-held import creates distinct `conversation_id` files preserving earlier bytes; retired Bot rejects new imports while permitting `list`/`show`/`export`; invalid inputs and corrupt files fail closed; `context resolve` excludes conversation bodies                                                                                                                                                                                                                                         |
| Conversation backup & restore         | `#20` (`A13`, `D05`)        | Synthetic paired Dolt/Soul backups with and without `--include-conversations` (including empty list and retired Bot history)                                                | Default backup omits conversations; opt-in backup writes manifest section and digests; default restore omits bundled conversations; opt-in restore fails before writing when section is absent and restores verified active/retired history into an inactive target when present                                                                                                                                                                                                                         |
