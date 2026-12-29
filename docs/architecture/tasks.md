---
description: "Design target for Task identity, schema selection, Markdown Artifacts and agent handoff."
---

# Tasks and Markdown Artifacts

This is the implementation contract for [#204](https://github.com/mols3131d/hive/issues/204).
The [CLI and lifecycle](dolt-mvp-contract.md) use Task across all subtypes.
Keep one work record through the transition. A schema describes the documents
and Skills for one Task. Hive enforces record integrity. The agent's Skills
decide what to write, in which order and when to revisit it.

## Choose a schema

Both built-in pairs start enabled. The full workflow uses this definition.

```yaml
name: hivetask-rpi
artifacts: [research.md, plan.md, implementation.md, review.md]
skills: [hivetask-rpi]
```

For a small change, `hivetask-rpi-lite` uses `plan.md` and `result.md` with
the single Skill `hivetask-rpi-lite`. Put the intended change and checks in
the plan. Record the outcome, evidence and remaining risks in the result.
Those instructions belong in the Skill. Hive applies the same validation
to either pair and to user definitions.

A user can select a local YAML file explicitly. For example, a support
investigation can use two documents and a specialist Skill.

```yaml
name: investigation
artifacts: [questions.md, findings.md]
skills: [investigate, accessibility-review]
```

On Unix, preview either selection without starting Dolt. For the second
command, save the example above as `investigation.yml`.

```sh
hive --json config task-schema --builtin hivetask-rpi
hive --json config task-schema --file investigation.yml --skill copy-review
```

The preview returns the effective `data.schema` and any locally disabled
references in `data.disabled_skills`. Repeat `--skill` for additional
references. This operator command does not create Tasks, install Skills or
inspect the host. It can also [check a saved definition](#inspect-a-handoff).
[Storage schema 3](dolt-schema.md#task-schema-snapshots) adds an optional
binding to a work record. [Create a Task](../guides/getting-started.md#plan-one-task) with an explicit selection.

Accept exactly these three fields. Require a nonempty name and two nonempty
lists. Each name is a single trimmed, case-sensitive identifier. Reject
duplicates within a list, path separators, control characters and empty
identifiers. Document names must have a nonempty stem and end in `.md`.
They are logical names within a Task. Never resolve them as filesystem paths.
Reserve the two built-in schema names. No repository scanning is needed.

Store disabled pair names in the optional list `disabled_task_schemas` in
[local defaults](dolt-workspace-contract.md#user-configuration-and-local-arearesource-bindings). An absent list
enables both. Retain choices across restarts and upgrades on that machine.
A workspace handoff carries Task records, while the destination's local
settings govern availability. Create Tasks through the CLI. Web can add existing Tasks to Projects.
Exclude disabled pairs from new choices and prevent automatic use of their
Skills even if referenced by a custom schema.

### Read the bundled Skills

Choose [full RPI](../../packages/hive/assets/skills/hivetask-rpi/SKILL.md)
when research, implementation and independent review need separate evidence.
Choose [Lite](../../packages/hive/assets/skills/hivetask-rpi-lite/SKILL.md)
for a focused change with a clear check. Both Markdown sources ship inside
the CLI. Their instructions can change when the CLI is upgraded.

```sh
hive --json config task-schema --builtin hivetask-rpi-lite --include-skills
```

With `--include-skills`, `data.bundled_skills` maps referenced, enabled
built-in names to their complete Skill Markdown. It also works with
`--file` and `--snapshot`. A custom Skill remains a reference for its host
to resolve. Returning a source does not imply the host loaded it. Do not
replace a conflicting host Skill automatically.

Disabling either pair suppresses its source even in saved definitions.
Re-enable it in local defaults to read the source again. The snapshot
continues to carry the same names throughout.

## Create and read a Task

Direct creation and `draft new task` require storage schema 3 or later.
Schema 3 stores the definition, but only schema 4 supports named document
writes. If the saved schema is present and `documents` is absent, check
the [storage version and upgrade procedure](dolt-workspace-contract.md#storage-upgrades)
before attempting a first write. Migration leaves older Tasks unassigned.
Hive checks built-in enablement again inside the creation transaction.
A custom schema can retain a disabled Skill reference without enabling it.

1. Resolve one enabled built-in or read one selected file. Append any extra
   Skills chosen for this Task and validate the complete definition before
   writing. The first Skill guides the workflow. The others supplement it.
   A missing definition, duplicate name or invalid entry fails the whole
   request. Never fall back to another workflow.
2. Save the **effective definition** with the new Task in the same guarded
   write. This small snapshot is its schema version. Editing the source file
   affects future Tasks only. A retry uses the original request and snapshot.
   A changed definition cannot replace the original under the same request ID.
3. Use the existing immutable UUID and workspace counter. For example,
   Task 42 belongs to one Area and can appear in Projects P and Q. A Task in
   another Area receives the next workspace number. Use the UUID or quoted
   `'#42'` in Task commands. Changing Projects or handing off the authoritative
   workspace preserves both identifiers. Two independently writable copies
   cannot safely allocate from the same counter.
4. Return the Task identity, state, revision, schema snapshot, active Claim
   and authorized documents. For each declared name show whether it is
   unwritten or has an Artifact ID and revision. Scope every read, including
   links to records shared across Areas. An inaccessible document must never
   appear available for creation.

Reserve names at creation. The first write atomically creates the Markdown
Artifact and binds its name once within the Task. Concurrent first writers
cannot create two documents for one name. Subsequent edits require the
current Artifact revision. A stale edit leaves the document and history
unchanged. Another Task's `plan.md` has its own identity and revisions.

Keep ordinary links separate from named documents. An existing linked
Artifact stays linked without automatically filling a name. A standalone
installation note can remain outside any Task. A person can read a report
in `findings.md` directly, including the evidence and recommended action,
without chat history, a Skill or a separate Report record.

### Write a named document

With [storage schema 4](dolt-schema.md#named-task-documents) and a saved
definition, use the exact name in `schema.artifacts`. For example, start
a local draft and inspect it after editing the returned file.

```sh
hive --json draft new artifact --scope "task:$task_id" --name plan.md --title Plan
hive --json draft status --actor "$actor"
```

Check the name in the request content and the zero-based document index
in the link before applying the draft with the usual approval or routine
write. Omitting `--name` creates an ordinary link. For a bound document use
`draft edit artifact "$artifact_id" --scope "task:$task_id"` to start a
new edit at its current revision. Re-read the record after a conflict.

Both `task show` and the full Task context return `documents` in schema
order. Each entry has a name and a state. Only `unwritten` accepts a first
write. A `bound` entry includes `artifact_id` and `revision`. A `restricted`
entry requires additional link scopes to read the Artifact. The document
list counts against the full context budget. Records without a schema
and older storage versions omit the list.

## Inspect a handoff

On storage schema 3 or later, `task show` returns the saved definition in
`data.task.schema`. A full `context resolve` for the same authorized work
record returns it in the `task` section under `content.record.schema`.
A missing field means no selection. Discovery with `--list-handoffs`
omits the definition. The full context charges the stored JSON bytes
against its inline budget. Use `task show` to inspect a definition that
does not fit.

Read `data.task.next_steps` in `task show` or `content.record.next_steps`
in the `task` section of a full `context resolve --task UUID` response.
These strings suggest checks for the current status and storage version.
For example, for an executable `todo` Task, discover handoffs, check
readiness and refresh the revision before claiming. For work in progress,
verify the current holder before writing a note. A Task without a schema
still gets lifecycle guidance. Discovery with `--list-handoffs` omits this
full record. Suggestions grant no authority and do not prove Skill loading.

For example, an operator can inspect a saved Task that names the full RPI
Skill and an accessibility reviewer. Save only the definition as compact
JSON in a private working directory. The file must fit in 64 KiB including
the final newline. Stop if the record has no selection.

```sh
hive --json task show '#42' | jq -ce '.data.task.schema // empty' > schema.json &&
  hive --json config task-schema --snapshot schema.json \
    --host-skill loaded:hivetask-rpi --host-skill missing:accessibility-review
```

The second invocation reads the saved definition directly. It cannot append
Skills. A snapshot is inspection input and confers no access to a Task.
The example reports a missing specialist while preserving both references.

- `schema.skills` is the ordered Task list. Only the definition travels.
- `host_skills` contains only observations supplied for this invocation.
  Report each referenced name at most once as `loaded`, `missing`,
  `conflict` or `version-mismatch`. An absent entry means unknown.
- `disabled_skills` reflects this machine's settings. A host can report a
  Skill as loaded while Hive still excludes it from automatic use. A
  disabled pair remains readable through a saved snapshot.

Check the optional `data.next_steps` in the operator's `config task-schema`
response alongside `data.disabled_skills` and `data.host_skills`. More than
one instruction can apply. Report the affected names and pause those steps.

- For a disabled Skill, ask the user before re-enabling it, even if loaded.
- For `missing`, ask the user to make the Skill available. Never install or
  substitute it automatically.
- For `conflict` or `version-mismatch`, ask the user to resolve the
  instructions or version. Repeat the inspection with fresh observations.

An absent `next_steps` here does not prove all Skills loaded.
An inspection can succeed even when the host must pause work. Local state
and host reports are separate from the saved definition. The host reports which
instructions it actually loaded.

## Resume and review

Hive records the Actor on each operation. The host resolves the Task's one
Skill list. A reference alone proves neither availability nor execution.
Show missing or disabled references explicitly and keep authorized records
readable. The snapshot stores references. Installed Skill contents can change. If
the host reports a version mismatch or conflicting instructions, identify
the affected Skills and pause the affected work for a user decision.
Do not install, substitute or grant access through a Skill.

Keep the [existing state transitions](dolt-mvp-contract.md) and their
revision, scope, prerequisite and stop checks. Preserve the
[operator and agent boundaries](dolt-mvp-contract.md#callers-and-routine-work).

- Select a backlog Task into `todo`. Claiming ready work moves it to
  `in-progress` with exactly one execution Claim. A replacement session
  can read the records but must wait for verified release or recovery
  before taking a fresh Claim.
- Submit with evidence and verified stop. Remove the Claim and enter
  `review` atomically. A distinct authorized reviewer checks the submitted
  revision. For full RPI, record findings in `review.md`. To return the Task to
  `todo`, explicitly request changes with the submission ID and current
  Task revision. Re-read the revision after linking a new document.
  The next execution can revise the same plan and implementation according
  to its Skill. Preserve the finding and earlier revisions.
- Acceptance moves the reviewed revision to `done`. Document presence
  alone cannot complete work. Keep cancellation, reopening and planning-only
  epic rules. A linked GitHub issue remains unchanged.

## Transition from Issue

Reuse the [work record, links and counter](dolt-schema.md). Keep the old
`task` subtype as a classification alongside bugs and epics. Every former
Issue becomes a Task regardless of subtype. Existing records start without a
schema and remain readable and actionable. Only explicit selection can attach
a definition to such a record. Never infer a workflow or manufacture files.

First [upgrade storage](dolt-workspace-contract.md#storage-upgrades) on
disposable copies. Resolve any pending request before switching clients.
Check fresh setup, backup restore, interruption and retry. Compare IDs, next
number, owning Area, memberships, dependencies, labels, Claims, revisions,
receipts, history and external references. Keep one authoritative writer.
Preserve historical event and receipt formats for inspection and recovery.

Upgrade Web and bundled callers together with the CLI. This is a breaking
change within envelope version 2. Replace `issue` with `task`, `--issue` with
`--task`, `issue:UUID` with `task:UUID` and `project add-issue` with
`project add-task`. Use `task_id`, `task_revision`, `task_update` and
`tasks` in public JSON and evidence. Never mix old and new keys. There is
no writable CLI alias. Keep [legacy draft files](../guides/worktree-drafts.md#start-a-file)
in place. No automatic
conversion of live workspaces or support for obsolete pre-MVP stores is
part of this design. See [release scope](https://github.com/mols3131d/hive/issues/15).
