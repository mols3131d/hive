---
description: "Use when implementing the Dolt v2 Area hierarchy, purpose-based Projects, Task work graph and workspace storage."
---

# Dolt v2 MVP Architecture

Dolt v2 is the adopted MVP development baseline in the [#22 decision](https://github.com/mols3131d/hive-system/issues/22#issuecomment-7198810176), with work continuity decisions in [#34](https://github.com/mols3131d/hive-system/issues/34) updated by [#183](https://github.com/mols3131d/hive/issues/183). Implement against the [MVP contract](dolt-mvp-contract.md) and [relational schema](dolt-schema.md), preserving the pinned initial migration, stable IDs, and domain guards. A workspace authority switch requires separate explicit operator approval.

## Product boundary

Hive is an agent-native, user-owned personal work management system for one individual working across projects, organizations, collaboration services, and execution environments. Keep user-owned data, local-first operation, vendor/runtime independence, optional synchronization, and non-interference with external projects. External team workspaces (such as Notion, Jira, or GitHub) retain their own canonical owners; Hive may reference external work without mirroring lifecycles, duplicating organizational data, or requiring synchronization. Use each host's native orchestration rather than building a competing orchestration engine. Hive is not a multi-user project management service, live messaging service, scheduler, IAM/sandbox, or generalized execution-log archive.

## Domain direction

| Concept   | Responsibility                                                                            |
| --------- | ----------------------------------------------------------------------------------------- |
| Workspace | Ownership and operating boundary; one database initially                                  |
| Area      | Arbitrary logical management and context scope                                            |
| Project   | Purpose-based collection of tasks                                                         |
| Task      | Independent unit of work or resolution                                                    |
| Resource  | Reference to a repository, directory, document, dataset or other asset                    |
| Claim     | Current exclusive execution assignment at execution/work scope, not a permission grant    |
| Directive | Applicable direction (including natural-language external activity policy) and provenance |
| Artifact  | Intentional deliverable, evidence, decision or handoff                                    |

Area and Sub-area are the same entity. A nullable parent reference forms a hierarchy; a stable ID survives renaming and moving. No required Area type, repository association or project lifecycle. A Project is not an Area, repository or parent Task. It may contain tasks from multiple Areas; membership does not duplicate the task or its execution state. Closing or removing a Project must not close or delete its tasks.

| Relationship              | Cardinality                    |
| ------------------------- | ------------------------------ |
| Area to child Area        | 1:N                            |
| Area to owned Task        | 1:N (one owning Area per Task) |
| Project to Task           | N:M                            |
| Area to Resource          | N:M                            |
| Task to Resource          | N:M when necessary             |
| Task to child Task        | 1:N                            |
| Task to prerequisite Task | N:M                            |
| Task to active Claim      | 0:1                            |

Use explicit domain tables and foreign keys, not a generic entity/attribute/value store. Resolve stable IDs separately from names, paths and external addresses. Define uniqueness, root sibling slug collisions, deletion restrictions, cross-area references and cycle rejection. Area ancestry and task parentage do not imply execution dependencies or automatic context/authority inheritance. Validate the combined completion graph (prerequisite and parent-completion obligations) to prevent otherwise acyclic graphs from deadlocking acceptance.

## Work graph

The Task types are epic, feature, task and bug. Use labels for research, documentation and other classification. The lifecycle uses backlog, todo, in-progress, review, done and cancelled. Preserve acceptance, verified execution stop and safe claim recovery semantics. Keep project planning fields separate from global Task state. The [MVP contract](dolt-mvp-contract.md) defines lifecycle, ID allocation, priority, dependency outcome and parent completion semantics.

Readiness is derived: selected work, accepted prerequisites, no incompatible constraint and no active claim. Readiness is not execution authorization. A claim operation must re-evaluate authoritative state, prerequisite acceptance, assignment authority and expected revision. A stale read or duplicate request cannot establish ownership. Require evidence of former execution stop before recovery; no automatic lease reassignment in initial scope.

## Storage and runtime

Dolt owns Area, Project, Task, relationship, label and Claim records, as well as Directive and Artifact Markdown bodies. Keep Git assets in the dedicated workspace repository. Reference large or binary assets at their existing owners. Follow the [MVP contract](dolt-mvp-contract.md) for ownership and cross-store recovery and the [schema](dolt-schema.md) for compatibility with the pinned initial migration. Never make the database and a Markdown file competing originals of the same record.

Use the documented XDG configuration and data locations and require explicit initialization. Keep Dolt internal files out of ordinary Git tracking. Native Git may remain for file assets and software development. Remote sync is optional and explicit; validate ordinary Git remotes for Dolt on disposable data, not an existing workspace.

Use one shared authoritative local DB per workspace for coordination. An independent clone cannot guarantee exclusive claims across replicas. Distinguish SQL transactions, version commits and remote publishing. Test contention, constraint enforcement, graph races, version-commit failure/retry, ambiguous outcomes, merge validation and recovery. Specify what a successful mutation receipt guarantees; do not infer global ownership from local commits. No unreviewed automatic conflict resolution. DB and filesystem writes need a recoverable cross-store protocol if both are involved.

Use the Rust CLI with a local Dolt SQL Server. The [MVP contract](dolt-mvp-contract.md#local-runtime-and-authority) describes the runtime boundary and conditions for revisiting alternatives. Keep DB access local by default and avoid credentials in logs or tracked configuration.

## Context and continuity

The host manages delegation, communication and sessions. Hive distinguishes
[operator and agent calls](dolt-mvp-contract.md#callers-and-routine-work).
It checks the actor, requested operation, scope, revisions and applicable
evidence. A host assignment does not alter those checks.

- **Work continuity.** A Claim binds to one execution. A replacement reads
  [scoped Context](dolt-mvp-contract.md#context-resolution), Tasks, progress, decisions, Artifacts, evidence and handoffs. It needs
  verified release or recovery before acquiring a fresh Claim.
  A host can resume a native session separately. Hive does not require
  session archives or restoration of internal model state.
- **External publication.** Keep proposals and drafts in Hive. Each external
  action requires the user's authority and applicable natural-language
  Directives. Permission to edit, test or commit locally does not authorize
  publication. Use host, tool and account permissions and credential
  separation where supported. Document which limits the host enforces
  and which rely on procedure.

Optional management README/AGENTS must not enter runtime Context; verify host auto-discovery behavior or refuse that activation path. Make deterministic operations hook-callable: optional host lifecycle hooks invoke the same local CLI/domain contract as Skill and manual use, with read-only defaults and no generalized execution-log capture, implicit mutation, required host adapter, or automatic host configuration. Scope selection does not confer access or instruction authority. Agent/provider/harness authentication, permission enforcement, sandboxing, and process isolation remain outside Hive. Hive validates collaboration-domain scope, ownership, workflow delegation and review evidence, transitions, revisions, and storage integrity; these checks do not authenticate a caller or provide a security sandbox. See the detailed [execution defaults and decision gates](dolt-mvp-contract.md#execution-defaults-and-decision-gates). No raw session logs or private user data in public source or test fixtures.

## CLI direction

Keep machine-readable JSON, stable errors, explicit scope selection and safe mutation receipts. Candidate domains: area, project, task, resource, artifact, directive, context, validate, workspace, backup and explicit sequential handoff. Include filtered task lists, ready/blocked, dependency traversal, guarded claim/release and context resolution. Prefer bounded, read-only SQL queries where useful; domain writes must enforce lifecycle and ownership invariants. See the [v2 command and compatibility contract](dolt-mvp-contract.md).

## Review and transition gates

The adoption decision follows independent design review and pinned Dolt/Rust experiments on Linux. The recovery fixture covers writer death before commit and after Dolt acknowledges SQL COMMIT, before the caller receives the outcome. Recovery and supported host operation remain acceptance work. [Design review (#23)](https://github.com/mols3131d/hive-system/pull/23#issuecomment-7198009441) · [Synthetic evidence (#24)](https://github.com/mols3131d/hive-system/pull/24)

1. Implement and verify the reviewed baseline in the delivery order in [#15](https://github.com/mols3131d/hive-system/issues/15). Coordinate the Dolt workspace semantics, schema, CLI, templates, tests and distributable assets with their implementation. Preserve the current Dolt workspace paths and data guarantees.
2. Obtain separate explicit approval for policy-pin changes and an authority switch. Confirm old execution has stopped or been safely handed off before switching authority.

See the [relational schema](dolt-schema.md) for candidate DDL, ready queries and concurrency invariants.
