---
description: "Review Hive Web task coverage, navigation options, proposed Hive integration and acceptance tests."
---

# Hive Web MVP design

A developer adds an existing Issue to a Project, reads a linked report and
returns to the same list. They should be able to finish in a standalone
browser or an embedded IDE or ADE browser without copying identifiers or
opening a terminal. See the [product brief](../../packages/hive-web/PRODUCT.md)
and [#181](https://github.com/mols3131d/hive-system/issues/181).

**Design proposal.** Start with synthetic records. The first MVP excludes a
dedicated screen for reviewing and approving agent proposals. Two product
choices remain open. The owner can decide whether to include Issue creation
and whether to combine Home and Dashboard independently of this workflow.

## Tasks and current CLI coverage

| Developer task | CLI baseline | What the browser must preserve |
| --- | --- | --- |
| Check the workspace and explore Areas | [Configured selection](dolt-workspace-contract.md#configured-record-commands), `area list/tree/show` | Show the resolved workspace and Area path. Distinguish an unavailable runtime from an empty list. |
| Create a root or child Area | `area create` | Supply a name and slug. Only a child requires the parent and its expected revision. Refresh the parent after creation. |
| Choose or create a Project | `project list/show/create` | Create by name. Distinguish equally named Projects and bind the selection to the exact record. |
| Find an Issue | `issue list/show` | Filter by status, type, priority or label. Open an exact number within the workspace. |
| Add an existing Issue | `project add-issue` | Select an active Project and an Issue with its owning Area. Check both record revisions. Preserve the owner and other memberships. |
| Read a report | `artifact list/show` | List metadata for one direct scope. Request the body only when opened and cover every direct link required by Hive. |

The [CLI workflow](../guides/getting-started.md) also supports Issue lifecycle
actions and Artifact authoring. Defer these and Project slug assignment.
Removing a membership or moving an Issue between Areas would require new
Hive operations. Keep workspace setup and runtime administration separate.

### Open choice 1 — Create Issues in the first release?

**Recommend starting with existing Issues.** A developer can organize work
already in Hive. The picker must look outside the target Project to find
candidates. In a newly created, empty Area, offer to browse another Area.
Creating the Area does not move existing Issues into it.

**Include creation if starting from an empty workspace is essential.** Let the
developer choose an owning Area, type, title and optional Markdown body.
`issue create` creates a backlog Issue without a Project. Use its returned
identity and revision for a separate membership request. If only creation
succeeds, offer **Open Issue** and **Add to Project**. If creation is uncertain,
resolve that request before continuing. Test input preservation, IME composition
and recovery between the two writes.

## Navigation

Use the Area tree and Project list as independent ways into the same Issue
detail. Show the owning Area separately from Project memberships. An Area
lists its direct Issues. A Project spans Areas. Apply their intersection only
when the developer selects both filters.

1. Open a Project and choose **Add existing Issue**. Browse an Area, select
   an Issue and check its owner and destination before adding it.
2. After confirmation, refresh the Project's Issue list. Keep filters intact
   and offer **Open Issue** even when the new member falls outside the filter.
3. Read the Issue body and acceptance criteria. Open a directly linked
   Artifact from its metadata. Keep Area documents distinct from Issue links.
4. Back returns to the Issue at the document link. Back again returns to the
   originating list with its filters, selected row, scroll and keyboard focus.

### Reading a report with multiple links

An Issue can list a report that also links to a Resource. The
[Artifact reader](../../packages/hive/src/dolt/artifact.rs) checks every
direct link before returning the body. Neither the list nor a denial
identifies missing scopes. Start with the selected Issue. If Hive denies the body,
keep only permitted metadata and let the developer explicitly select
additional Areas, Projects, Issues or Resources from records they can
independently browse. For example, let them choose a Resource from
`resource list` in an explicitly selected Area. Retry the read only on
their request. Never infer links or automatically add scopes.
If the required selections are unavailable
or Hive still denies access, keep the body hidden and preserve Back.

### Layout and return path

On wide screens, keep the list beside the detail and show the document
alongside the Issue when space permits. In a narrow panel, give each step
the full width and keep Back and the current scope visible. No step requires
a pop-up. Keep navigable selections and shareable filters in the URL and
transient focus and scroll positions in navigation state. On reload, recheck
access and refetch. If a row disappeared, explain the change and focus the
list. Never restore a body from an earlier access context.

### Open choice 2 — Combine Home and Dashboard?

| Visit | Combined Home | Separate Dashboard |
| --- | --- | --- |
| First visit | Show the workspace, Area and Project choices and creation actions. | Home guides setup. Dashboard needs a useful empty state. |
| Return visit | Resume a still-authorized selection and show scoped Issue links. | Keep Home for resuming work and open Dashboard for cross-Project comparisons. |
| Narrow panel | Put the primary action first and collapse secondary summaries. | Add a navigation destination and preserve the return path between views. |

**Recommend a combined Home** while the main task is resuming work. Split
the views if cross-Project analysis becomes a separate recurring task with
reliable aggregates. Never infer totals from a page of results.

## Connecting to Hive

Use a synthetic adapter first. For the first integration experiment, prefer
a user-started local launcher that serves the app and maps named operations
to fixed CLI arguments and validated JSON responses. This reuses the
independent Rust CLI and its checks. Sharing Rust logic could reduce process
startup costs but would require a supported library boundary. Measure the
CLI path before choosing that alternative.

Restrict the launcher to loopback, validate the host, origin and session,
and reject arbitrary commands and filesystem paths. Hive resolves workspace
and authority. Bind requests to that context on the launcher. A browser
selection grants no permissions. Stop accepting requests when the launcher
exits and leave the Hive runtime under its own lifecycle controls.

### Contracts needed before integration

- **Capabilities and authority.** Coordinate with [#183](https://github.com/mols3131d/hive-system/issues/183)
  on how Hive reports available actions, rejected operations and exceptional
  decisions for a person acting directly. Hive must recheck every write.
  Honor current review requirements without fabricating a decision or
  impersonating an agent.
- **Independent scopes.** A separate core change must let the configured
  reader page through a Project without inheriting a saved Area. Today a
  [configured Issue list](dolt-workspace-contract.md#configured-record-commands)
  can intersect both selections. Also verify that the candidate picker
  can list an Area without silently filtering by the destination Project.
  If Hive cannot provide the requested scope, report that limitation and
  never widen the read automatically. [Project details](../../packages/hive/src/dolt/project.rs)
  and [Issue relations](../../packages/hive/src/dolt/issue.rs) cap references
  at 25. A truncated list cannot prove absence. Require the effective scope,
  snapshot and next cursor. Restart a stale page without mixing snapshots.
- **Original request lookup.** Agree with core on a read-only way to check
  `area create`, `project create` and `project add-issue` by original request.
  Current [operation show](../../packages/hive/src/dolt/operation.rs) checks
  supported Issue operations and requires exact Area and Issue inputs.
  It cannot verify these three writes. If Issue creation is included, also
  handle a lost response before the new Issue ID is known.

The CLI option names, lookup response format and retention period for
unresolved requests remain open.

### Synthetic examples

The table uses pseudocode for proposed adapter messages in one synthetic
session. Letters stand for fictional record IDs, snapshots and revisions.
The adapter resolves Issue number 42 to its exact ID before the write.

| Task | Request | Example result |
| --- | --- | --- |
| Browse candidates | `issue.list {area: A, status: backlog}` | Scope A, snapshot S1, Issue 42 at I3, no next page |
| Check destination | `project.show {project: P}` | Active Project P at P7 |
| Recheck selection | `issue.show {issue: 42}` | Owner A, revision I3, linked report D |
| Add membership | `project.add-issue {request: R, project: P, issue: 42, owner: A, expected: [P7, I3]}` | Confirmed R at S2, Project P8, Issue I4, owner A |
| Check R after a lost response | `lookup {request: R}` | Original confirmation at S2 with P8 and I4, or an unresolved outcome |
| Refresh members | `issue.list {project: P}` | Scope P, snapshot S2, Issues from A and B, next cursor C |
| Read a report linked only to Issue 42 | `artifact.show {artifact: D, scopes: [issue:42]}` | Revision D2 and saved Markdown |

Before dispatch, privately retain the request ID, operation, exact inputs,
expected revisions, actor and workspace so the launcher can reconcile the
request after a reconnect. Recheck access before showing any result.
Keep secrets and document text out of URLs. Invalidate affected lists and
details after confirmation. A replay returns the original receipt and
revisions. Fetch current state separately.

| Result | Browser action |
| --- | --- |
| P changed from P7 to P8 before submission (`STALE_REVISION`) | Refresh both records. If the Issue still needs adding, show the changed target and let the developer submit a new request. |
| Already a member (`ALREADY_EXISTS`) | Refresh and show existing membership. Do not attribute it to this request. |
| Reused request ID with different inputs (`REQUEST_CONFLICT`) | Stop and check the original request. Never overwrite it with the new inputs. |
| Denied or mismatched scope | Show the reason and leave records unchanged. |
| Reply lost or `COMMIT_UNCERTAIN` | Show **Outcome unknown** and offer **Check result** for R. Block automatic resubmission. |
| Lookup confirms R at S2 | Show the authorized receipt. Refresh current state separately when ordinary reads are available. |
| Lookup unavailable, pending or `NOT_FOUND` | Keep R unresolved. A missing receipt in one snapshot cannot establish rollback. Offer an exact retry only when Hive establishes it is safe. |

A confirmed write and a blocked workspace can coexist. If the writer stops
after commit but before removing its pending marker, Hive can still
[inspect supported receipts](dolt-workspace-contract.md#configured-record-commands)
while [ordinary reads](../../packages/hive/src/workspace_runtime.rs) remain
blocked. The proposed lookup must also leave the marker intact. Keep the
write confirmed and show that current data is unavailable. If Hive reports
that recovery is required, wait for authorized Hive recovery and recheck
access before refreshing. Never resubmit a confirmed write to refresh a view.

## Verification plan

1. **Synthetic design.** Seed two Areas, a Project with members from both
   Areas, and a separate Issue 42 in A with a directly linked CJK report.
   Exercise the example above. Test independent root and child Area creation,
   a new Project, an empty Area and a Project with over 25 members. Compare
   both Home options and exercise partial success if creation is selected.
2. **Browser checks.** Follow the [host and CJK checks](hive-web-stack.md#what-to-verify)
   with the same fixtures. Verify Back twice, reload, keyboard focus and
   access changes. Link a second report to both Issue 42 and a Resource.
   With only the Issue selected, verify that the denial reveals neither
   the body nor the missing Resource ID. Explicitly select the independently
   accessible Resource and confirm that Hive returns the same report's body
   with both scopes. Repeat without Resource access and verify metadata only.
   Count actions, repeated inputs and command lookups against the CLI flow.
3. **Integration after the contracts land.** Use equivalent disposable
   workspaces for CLI and browser runs. Compare scope, authority, both
   revisions, receipts and ownership. With A saved, page through P and
   confirm members from B remain visible. With P saved, find Issue 42 before
   adding it. Change each revision independently between selection and
   submission. Verify stale, duplicate and denied attempts add no record or
   receipt. For each of the three required writes, drop a response after
   commit and recover the original result without a second mutation.
   Repeat with the writer interrupted before marker removal. Verify that
   lookup confirms the receipt without clearing the marker, ordinary reads
   stay blocked and the view refreshes after authorized recovery.

## Next design step

Once task scope and navigation are settled, use the
[native Impeccable workflow](../DEVELOPMENT.md#hive-web-design) in
`packages/hive-web/`. Confirm the product context and establish the visual
direction with the user. Run `$impeccable shape` with synthetic scenarios for
wide and narrow layouts, keyboard paths, loading, empty and error states.
This design step can proceed while core contracts are pending. Derive
typography, spacing, focus, themes and CJK wrapping rules from the chosen
direction in a future `DESIGN.md`.
