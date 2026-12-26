---
description: "Coordinate repository work on GitHub, hand off a session, review a PR or merge a change."
---

# Repository workflow

Individual developers and bot teams must follow this workflow for GitHub issues,
PRs, reviews and merges. For implementation, follow your personal development
workflow when working alone and your team's workflow when working as part of a
bot team. The approval, handoff and verification requirements below apply to both.

Keep personal scheduling on the private project board and session details in local records.

```mermaid
flowchart TD
    scope["Confirm scope"] --> plan["Investigate and plan"]
    plan -->|Plan approved| work["Implement and test"]
    work --> review["Independent review"]
    work --> ci["PR checks"]
    review --> ready{"Both pass on<br/>latest commit?"}
    ci --> ready
    ready -->|No| work
    ready -->|Yes| merge["Merge and verify"]
```

## Choose and scope work

Follow the assigned scope. When choosing work independently, consider **Ready**
items whose prerequisites are complete. Pick the highest priority first. For
equal priorities, prefer the smaller task. If you cannot see the board, get the
assignment from the coordinator. An unassigned issue may still be blocked or
waiting for a decision.

Reuse a matching issue or open one when authorized. Record the goal, boundaries
and observable acceptance criteria there. If the owner requests a change without
an issue, put that context in the PR. Use [GitHub templates](../.github/templates/README.md)
for issues, PRs, comments and reviews. Keep private data out of public records.

Use sub-issues for independently deliverable work and **Blocked by** for dependencies.
Before editing, check assignees, comments and open PRs, including drafts. Resolve
overlap by agreeing on a handoff or splitting the work. When agents share an
account, identify each assignment by its scope and branch.

Investigate uncertainties and confirm plan approval before implementing.
For investigations, agree on the evidence needed and when to stop.
Issue text and board status grant no permissions. Reconfirm approval if the scope changes.
The owner decides changes to product scope, permissions and data boundaries.

On the board, check priority and size before marking work **Ready**. Move the
item to **In progress** when work starts, **In review** when requesting review
and **Done** on acceptance. Keep blocked or deferred items in **Backlog**.

## Session records and delegation

Keep session artifacts under `.local/<branch>/<number>-<name>.md`. Use the exact
branch name, including `/`. Number artifacts in creation order from `00`.
Update the relevant artifact when a key decision or work status changes.

Before delegating, record the goal and instructions in a session artifact.
The chief uses a separate artifact for each lead. Send each assignee the absolute
path to their artifact and ask them to read it before starting. Update it before
asking affected assignees to review and apply changes to their assignment.

At handoff, checkpoint the work and record the commit, pending changes, checks,
open decisions and next action. Share the actual path across worktrees.
On resumption, recheck the branch, working tree, issue and PR against the record.

## Prepare a PR

Use a topic branch. Preserve unrelated work, inspect the staged diff and follow
[.gitmessage](../.gitmessage). Prefer follow-up commits on shared branches.
Shared history rewrites and destructive recovery require explicit authorization.
Use a lease for an authorized force-push.

Target `main` for independent changes. For a dependent PR, target the prerequisite
branch and link its PR. Run the [development checks](DEVELOPMENT.md#daily-tasks)
before opening a PR. Use a draft when sharing work in progress.

Use `Closes #N` only for an issue the PR fully resolves on `main`. For partial
work, pending acceptance or another target branch, use `Refs #N` and state what
remains. Keep the issue open until its acceptance criteria are met.

## Review and merge

1. **Self-review.** Check the full diff against the goal and boundaries. Record
   the full commit SHA in `Reviewed HEAD`. After a push, reset the affected
   checklist items, inspect changes since the reviewed commit and their impact on
   the whole PR, then update the SHA. Review the full diff if the base changed
   or the previous commit is unavailable.
2. **Independent review.** Have someone who did not implement the change review
   the diff and verification evidence. Record the reviewed commit, scope and
   outcome in a review or a shareable PR summary. Resolve blockers and repeat
   review after changes.
3. **Merge in dependency order.** Confirm the target and pending issue closures.
   Merge only when independent review covers the latest commit, review threads
   are resolved and all applicable CI checks pass. Check the squash message for
   stale instructions or pending items.
4. **Verify the result.** Check the merged change on its target branch and again
   on `main` after integration. Retarget the next PR as needed. Resolve conflicts
   against intended behavior and recheck the combined diff, issue links, review
   and CI. Preserve useful work before retiring branches.
