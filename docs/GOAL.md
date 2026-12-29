---
description: "Use when defining project outcomes, requirements, scope, non-goals and acceptance criteria."
---

# Goals

Hive is a user-owned system for managing personal work with AI agents.
One person can plan, delegate, review and resume work across projects,
organizations and tools. The user controls priorities, decisions and what
agents may publish on their behalf.

## Tasks and Artifacts

A **Task** is the unit of work in Hive. Each Task belongs to one Area in a
hierarchy and can participate in several Projects across Areas. Its number
is unique across the entire Hive workspace. Changing Project membership or
handing the workspace to another device preserves that number.

A Task can reference work in GitHub, Jira or another team workspace.
For example, investigating a bug and testing a fix can be separate Tasks
for one GitHub issue. Completing either Task leaves the external issue
unchanged. The team keeps its own records and decides when to close them.

An **Artifact** is a Markdown document that people and agents can both read.
For example, a person can understand a review finding and its evidence
without opening a chat or loading a Skill. A report or handoff can be an
Artifact. An Artifact can also stand alone.

### Task schemas and Skills

A Task follows a user-defined or built-in schema. The schema names the
Artifacts for that Task and lists one or more Skills for the whole Task.
The same names in another Task identify independent documents with their
own revisions.

For example, one `hivetask-rpi` Task groups `research.md`, `plan.md`,
`implementation.md` and `review.md`. The `hivetask-rpi` Skill tells the agent
how to write, revisit and hand off those documents. A user can add a
specialist Skill without changing the document list. Hive tracks the
records and protects their integrity. The Skills own the work procedure,
so users can change it without changing Hive.

Ship `hivetask-rpi` and `hivetask-rpi-lite` as two schema and Skill pairs,
both enabled by default. Users can disable either or both and keep using
custom schemas. Disabling a pair leaves existing records readable and
prevents automatic use of the disabled Skill. Show missing or disabled
Skills explicitly when work resumes. See the [Task contract](architecture/tasks.md)
for the Lite document set, settings and migration rules.

## Collaboration through records

Users delegate work through their chosen tools without selecting a Hive role.
Hive records the actor responsible for each action. An exclusive Claim
identifies the execution currently responsible for a Task. A replacement can
resume from progress notes, decisions, Artifacts, verification evidence and
handoffs without the original session or access to its chat history.

**Current implementation.** The CLI and Web use Task. Storage retains the original Issue identity.
The CLI can [preview Task schemas](architecture/tasks.md#choose-a-schema).
It includes the [two workflow Skills](architecture/tasks.md#read-the-bundled-skills)
and [returns saved definitions](architecture/tasks.md#inspect-a-handoff).
New Tasks require an explicit schema. [Create a Task](guides/getting-started.md#plan-one-task) or [prepare a draft](guides/worktree-drafts.md).
The CLI distinguishes [operator and agent calls](architecture/dolt-mvp-contract.md#callers-and-routine-work).
Agents keep `--agent` on every call. An assignment grants no additional
access to private records or authority to publish externally.
[#183](https://github.com/mols3131d/hive/issues/183) updates the earlier
identity and reporting decisions in [#34](https://github.com/mols3131d/hive-system/issues/34)
and [#132](https://github.com/mols3131d/hive-system/issues/132).

## Outcomes

### Independent tools

- Provide a standalone Rust CLI for people and agents. Keep Hive usable across
  IDEs, agent development environments (ADEs), model providers, Git hosts and
  collaboration services.
- Make [Hive Web](architecture/hive-web-mvp.md) usable directly in a browser.
  An optional Paseo plugin can show that same app in the right-hand Explorer
  panel. Navigation and data access stay in Hive Web, and the panel respects
  the running app's permissions. The CLI and Web must build and run without
  Paseo.
- Keep agent scheduling, delegation and direct communication in the user's
  chosen host. Allow multiple agents per workspace and concurrent sessions
  for one agent without tying an agent to a single Project.
- Keep local implementation, internal drafts and external publication separate.
  Publishing requires the user's authorization. Permission to edit, test or
  commit locally does not authorize publication. Use natural-language
  Directives for policy without adding a policy language or approval engine.

### Personal data and continuity

- Keep one authoritative local Dolt database per workspace for structured
  records and revision history. Allocate Task numbers and confirm exclusive
  Claims there. Support concurrent sessions in one active development
  environment per project and sequential handoff between devices. Only
  one installation may write to a workspace at a time.
- Keep portable agent identities in Git-tracked `SOUL.md` files. Let users
  explicitly import and read selected conversations as UTF-8 Markdown in
  private local storage outside Git worktrees and identity files. Exclude
  conversations from context resolution and ordinary backups by default.
  Allow explicit export or backup inclusion for portability.
- Keep setup and operation lightweight with explicit configuration, optional
  local bindings, explicit synchronization and user-controlled backup and
  restore. Reuse existing Git credentials and repository-specific identities.
- Keep personal records and harness assets outside external projects by
  default. A project can remain unaware of Hive. Keep user data separate from
  reusable software and policies. Use synthetic fixtures in the public system.

## Non-goals

- Hive does not replace team project management, own external project
  specifications or configure the user's editor, agent harness or development
  environment. It does not require teams to mirror or synchronize their data.
- Hive does not orchestrate agents, route models, control sessions, deliver
  messages or schedule notifications. It does not provide identity management,
  sandboxing or credential brokering.
- Hive does not capture sessions implicitly, read raw host session databases,
  archive every execution or learn agent personalities autonomously.
- The MVP uses a local Dolt SQL Server. It excludes simultaneous writes from
  multiple installations, automatic synchronization, distributed locks,
  automatic leases and automatic retention cleanup. It defers MCP, a separate
  Hive service, continuous remote synchronization, curated Bot Memory
  operations and a wholesale Dolt redesign. Preserve the pinned Memory table.

## Acceptance

Use synthetic records and executable tests for the
[v2 acceptance matrix](architecture/dolt-mvp-contract.md#acceptance-matrix-and-evidence).
Verify that one person can coordinate, review and resume work locally without
selecting a Hive role or depending on a hosted service. Test optional
integrations separately.

- Create Tasks in different Areas and verify workspace-wide number uniqueness.
  Reference the same external issue from two Tasks and confirm that completing
  one leaves the other Task's status and the external issue unchanged.
- Create two Tasks from the same schema. Revise one plan and check that
  the other stays intact. Have a person read the finding and an agent
  resume with the Task's Skills and the latest authorized revisions.
- Verify both built-in pairs on a fresh setup. Disable each independently
  and then both. Confirm that the choices persist, existing work remains
  readable and a custom schema with an additional Skill still works.
- Run concurrent sessions for the same agent. Under contention, confirm at
  most one Claim for a Task and bind it to the winning execution. Resume work
  from records in another session after the prior execution stops and its
  Claim is released or recovered.
- Build and run the CLI and Hive Web without Paseo. Test the optional
  plugin separately by checking that the Explorer shows the same workspace
  and respects the same access settings as the standalone browser.
- Verify scoped reads, guarded writes, deterministic state transitions,
  machine-readable failures and recovery from stale or uncertain writes.
  Reject invalid workspace and credential selections.
- Prepare changes internally and verify that external publication requires
  authorization. Distinguish host-enforced checks from procedure and verify
  native host behavior separately.
- Verify that ordinary setup and record operations leave an external project's
  tracked and untracked files, Git configuration and hooks untouched. Test
  explicitly enabled local bindings and repository-specific Git identities.
- Start with a fresh workspace and verify paired Dolt and Soul Git backup and
  restore on disposable copies. Read an explicitly imported conversation and
  verify its default exclusion from backups. Hand off the workspace without
  losing Task identities, numbers or history. A workspace authority switch
  requires separate explicit operator approval.

See [Architecture](architecture/README.md) for the Dolt design and workspace
contract and [Development](DEVELOPMENT.md) for verification procedures.
