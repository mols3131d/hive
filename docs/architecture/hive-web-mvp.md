---
description: "Review Hive Web task coverage, navigation options, local Hive integration and acceptance tests."
---

# Hive Web MVP design

A developer adds an existing Task to a Project, reads a linked report and
returns to the same list. They should be able to finish in a standalone
browser or an embedded IDE or ADE browser without copying identifiers or
opening a terminal. See the [product brief](../../packages/hive-web/PRODUCT.md)
and [#181](https://github.com/mols3131d/hive/issues/181).

Start with synthetic records. The first MVP uses Home for work status and
resuming work. Developers can add existing Tasks to Projects and read
linked records. A dedicated agent proposal review screen and new Task
creation are outside the first release.

## Tasks and current CLI coverage

| Developer task                        | CLI baseline                                                                                         | What the browser must preserve                                                                                                   |
| ------------------------------------- | ---------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| Check the workspace and explore Areas | [Configured selection](dolt-workspace-contract.md#configured-record-commands), `area list/tree/show` | Show the resolved workspace and Area path. Distinguish an unavailable runtime from an empty list.                                |
| Create a root or child Area           | `area create`                                                                                        | Supply a name and slug. Only a child requires the parent and its expected revision. Refresh the parent after creation.           |
| Choose or create a Project            | `project list/show/create`                                                                           | Create by name. Distinguish equally named Projects and bind the selection to the exact record.                                   |
| Find a Task                           | `task list/show`                                                                                     | Filter by status, type, priority or label. Open an exact number within the workspace.                                            |
| Add an existing Task                  | `project add-task`                                                                                   | Select an active Project and a Task with its owning Area. Check both record revisions. Preserve the owner and other memberships. |
| Read a report                         | `artifact list/show`                                                                                 | List metadata for one direct scope. Request the body only when opened and cover every direct link required by Hive.              |

The [CLI workflow](../guides/getting-started.md) also supports Task lifecycle
actions and Artifact authoring. Defer these and Project slug assignment.
Removing a membership or moving a Task between Areas would require new
Hive operations. Keep workspace setup and runtime administration separate.

### Find an existing Task

The picker must look outside the target Project to find candidates. In a
newly created, empty Area, offer to browse another Area. Creating the Area
leaves existing Tasks in their owning Areas. If the entire workspace is
empty, explain that the first Task can be created through the CLI.

## Navigation

Use the Area tree and Project list as independent ways into the same Task
detail. Show the owning Area separately from Project memberships. An Area
lists its direct Tasks. A Project spans Areas. Apply their intersection only
when the developer selects both filters.

1. Open a Project and choose **Add existing Task**. Browse an Area, select
   a Task and check its owner and destination before adding it.
2. After confirmation, refresh the Project's Task list. Keep filters intact
   and offer **Open Task** even when the new member falls outside the filter.
3. Read the Task body and acceptance criteria. Open a directly linked
   Artifact from its metadata. Keep Area documents distinct from Task links.
4. Back returns to the Task at the document link. Back again returns to the
   originating list with its filters, selected row, scroll and keyboard focus.

### Reading a Task

Enter a workspace number such as `42` or `#42` on **Tasks**. The lookup
uses the workspace list even when filters hide the Task. Back restores the
filters and focus. Open a named Markdown document from the saved schema.
Unwritten and restricted entries have no link. Storage schema 3 can show
the expected names without reporting bindings. A Task without a saved
schema still shows its body and directly linked Artifacts.

The launcher passes the saved definition from `task show` to
`config task-schema --snapshot` in a private temporary file. It checks
the echoed definition and displays the ordered Skill list once per Task.
Local RPI and Lite settings and optional host observations are independent.
An unreported Skill has unknown availability. A missing or disabled Skill
leaves authorized documents readable. See [Task schemas](tasks.md).

### Reading a report with multiple links

A Task can list a report that also links to a Resource. The
[Artifact reader](../../packages/hive/src/dolt/artifact.rs) checks every
direct link before returning the body. Neither the list nor a denial
identifies missing scopes. Start with the selected direct scope. If Hive denies the body,
keep only permitted metadata and let the developer explicitly select
additional Areas, Projects, Tasks or Resources from records they can
independently browse. For example, let them choose a Resource from
`resource list` in an explicitly selected Area. Retry the read only on
their request. Never infer links or automatically add scopes.
If the required selections are unavailable
or Hive still denies access, keep the body hidden and preserve Back.

### Layout and return path

On wide screens, keep the list beside the detail and show the document
alongside the Task when space permits. In a narrow panel, give each step
the full width and keep Back and the current scope visible. No step requires
a pop-up. Keep navigable selections and shareable filters in the URL and
transient focus and scroll positions in navigation state. On reload, recheck
access and refetch. If a row disappeared, explain the change and focus the
list. Never restore a body from an earlier access context.

### Home

Home answers two questions in the first viewport. What is happening in the
selected scope, and where can the developer start a task?

- **Work status.** Show the current workspace and selected scope above
  a compact Task status summary. Link each displayed status to the
  correspondingly filtered Task list. Count only a complete result for
  that scope from one snapshot. With a partial result, show a labelled list
  of visible Tasks and a link to continue browsing. Keep loading, empty
  and unavailable states distinct.
- **Everyday actions.** Provide direct entry points for creating an Area,
  creating a Project, and adding an existing Task to a Project. When there
  is no selected Project, choose the destination before choosing the Task.
  Keep Task and Artifact browsing available from the main navigation.
- **Resume work.** Show a still-authorized previous selection when it is
  available. When there is no previous selection, offer Task browsing.
- **Narrow panels.** Keep the scope and essential status visible near the
  top, followed by the everyday actions. Stack sections and let action
  labels wrap. Leave detailed lists further down the page.

## Connecting to Hive

The local web launcher serves the built app and maps named operations to fixed
Hive CLI arguments. It binds to loopback, checks the HTTP host, origin and
session, and verifies CLI responses against the registered workspace identity.
Hive manages the runtime and checks the selected workspace, revisions, records
and durable writes. See [Hive Web launch instructions](../DEVELOPMENT.md#hive-web).

### Reading and writing

Home and the lists use a committed snapshot. Detail requests and subsequent
pages must match it. Reload after an external change. The launcher accepts up to
ten pages of 100 records per list and reports when that limit is reached.

- Project views page through `task list --project PROJECT --project-only`.
  The launcher verifies the effective Project scope on every page. The Task
  picker filters the operator's workspace Task list by owning Area and omits
  members of the selected Project. Changing a Project never moves a Task.
- Task bodies and directly linked Artifact metadata load on demand.
  **Artifacts** accepts one Task, Area, Project or Resource as its starting
  scope. An Area or Project can have documents independent of any Task.
  Before opening the body, the launcher checks that the selected scope
  lists the Artifact at the same commit. A denial reveals neither the
  missing scopes nor the document body. Additional selections apply only
  to that read and are absent from the URL.
- Setting an operator reference at launch enables three guarded writes. Hive
  executes `area create --direct`, `project create`, or `project add-task`.
  The launcher sends the original parent revision or both membership revisions
  when applicable. The synthetic demo preserves local writes for UI testing.
- The launcher stores the exact request and Hive's preview fingerprint in private local state before dispatch.
  It inspects the original receipt with `operation show REQUEST --planning KIND`
  and the original actor, scope and fingerprint. The inspection reads committed history
  without clearing a pending marker. The UI offers explicit replay of the same
  inputs only after Hive verifies absence in the current snapshot and finds no
  pending operation or earlier receipt. The launcher removes the local record
  after confirmation or definitive refusal is acknowledged.

### Synthetic examples

The table uses pseudocode for adapter messages in one synthetic
session. Letters stand for fictional record IDs, snapshots and revisions.
The adapter resolves Task number 42 to its exact ID before the write.

| Task                                 | Request                                                                             | Example result                                                       |
| ------------------------------------ | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| Browse candidates                    | `task.list {area: A, status: backlog}`                                              | Scope A, snapshot S1, Task 42 at I3, no next page                    |
| Check destination                    | `project.show {project: P}`                                                         | Active Project P at P7                                               |
| Recheck selection                    | `task.show {task: 42}`                                                              | Owner A, revision I3, linked report D                                |
| Add membership                       | `project.add-task {request: R, project: P, task: 42, owner: A, expected: [P7, I3]}` | Confirmed R at S2, Project P8, Task I4, owner A                      |
| Check R after a lost response        | `lookup {request: R}`                                                               | Original confirmation at S2 with P8 and I4, or an unresolved outcome |
| Refresh members                      | `task.list {project: P}`                                                            | Scope P, snapshot S2, Tasks from A and B, next cursor C              |
| Read a report linked only to Task 42 | `artifact.show {artifact: D, scopes: [task:42]}`                                    | Revision D2 and saved Markdown                                       |

Before dispatch, privately retain the request ID, operation, exact inputs,
expected revisions, actor and workspace so the launcher can reconcile the
request after a reconnect. Recheck access before showing any result.
Keep secrets and document text out of URLs. Invalidate affected lists and
details after confirmation. A replay returns the original receipt and
revisions. Fetch current state separately.

| Result                                                       | Browser action                                                                                                                              |
| ------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------- |
| P changed from P7 to P8 before submission (`STALE_REVISION`) | Refresh both records. If the Task still needs adding, show the changed target and let the developer submit a new request.                   |
| Already a member (`ALREADY_EXISTS`)                          | Refresh and show existing membership. Do not attribute it to this request.                                                                  |
| Reused request ID with different inputs (`REQUEST_CONFLICT`) | Stop and check the original request. Never overwrite it with the new inputs.                                                                |
| Denied or mismatched scope                                   | Show the reason and leave records unchanged.                                                                                                |
| Reply lost or `COMMIT_UNCERTAIN`                             | Show **Outcome unknown** and offer **Check result** for R. Block automatic resubmission.                                                    |
| Lookup confirms R at S2                                      | Show the authorized receipt. Refresh current state separately when ordinary reads are available.                                            |
| Lookup unavailable, pending or `NOT_FOUND`                   | Keep R unresolved. A missing receipt in one snapshot cannot establish rollback. Offer an exact retry only when Hive establishes it is safe. |

A confirmed write and a blocked workspace can coexist. If the writer stops
after commit but before removing its pending marker, Hive can still
[inspect supported receipts](dolt-workspace-contract.md#configured-record-commands)
while [ordinary reads](../../packages/hive/src/workspace/runtime/access.rs) remain
blocked. Planning receipt lookup leaves the marker intact. Keep the
write confirmed and show that current data is unavailable. If Hive reports
that recovery is required, wait for authorized Hive recovery and recheck
access before refreshing. Never resubmit a confirmed write to refresh a view.

## Verification plan

1. **Synthetic design.** Seed two Areas, a Project with members from both
   Areas, and a separate Task 42 in A with a directly linked CJK report.
   Exercise the example above. Test independent root and child Area creation,
   a new Project, an empty Area and a Project with over 25 members. Check
   Home on first visit and when returning to a still-accessible selection.
   Verify that a status opens the right scoped list, the Task picker asks
   for a destination if needed, and a partial result never shows a total.
2. **Browser checks.** Follow the [host and CJK checks](hive-web-stack.md#what-to-verify)
   with the same fixtures. Verify Back twice, reload, keyboard focus and
   access changes. Link a second report to both Task 42 and a Resource.
   With only the Task selected, verify that the denial reveals neither
   the body nor the missing Resource ID. Explicitly select the independently
   accessible Resource and confirm that Hive returns the same report's body
   with both scopes. Repeat without Resource access and verify metadata only.
   Count actions, repeated inputs and command lookups against the CLI flow.
3. **Integration after the contracts land.** Use equivalent disposable
   workspaces for CLI and browser runs. Compare scope, authority, both
   revisions, receipts and ownership. With A saved, page through P and
   confirm members from B remain visible. With P saved, find Task 42 before
   adding it. Change each revision independently between selection and
   submission. Verify stale, duplicate and denied attempts add no record or
   receipt. For each of the three required writes, drop a response after
   commit and recover the original result without a second mutation.
   Repeat with the writer interrupted before marker removal. Verify that
   lookup confirms the receipt without clearing the marker, ordinary reads
   stay blocked and the view refreshes after authorized recovery.
