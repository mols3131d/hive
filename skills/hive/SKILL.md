---
name: hive
description: >-
  Use when managing the user's work in their personal Hive workspace.
  Skip tasks that use only shared team collaboration tools.
---

## CLI synopsis

```text
hive --agent --json <command> [<args>...]
```

Run from the configured work root. Keep `--agent` on every call, including help
and drafts. Use the actor and scope assigned through the host. On refusal, stop
and report the missing authority. Leave operator commands to the operator.

## Daily commands

| Command                           | When                         |
| --------------------------------- | ---------------------------- |
| `issue show <issue>`              | Look up `'#42'` or a UUID    |
| `issue list --status in-progress` | Find work in progress        |
| `issue ready`                     | Find work ready to claim     |
| `issue blocked`                   | Identify blockers            |
| `issue claim <uuid>`              | Start assigned work          |
| `issue note <uuid>`               | Log progress as Claim holder |
| `artifact create --kind report`   | Record results and evidence  |
| `issue submit <uuid>`             | Request independent review   |

- Write with the assigned actor, current revisions and a fresh request ID. Reconcile uncertain outcomes before retrying the unchanged request with the same ID.
- Omit decision flags for routine writes. Use a current `--evidence-file` for `issue recover`, `project set-slug` and cross-Area relationship edits. Never invent evidence.
- Verify Claim ownership before resuming. Confirm execution stopped before release or submission. A replacement needs a fresh Claim after verified release or recovery.
- Return the Issue ID, report ID and exact link scope. Review only another execution's submission. Check the submission ID and current Issue revision. The reviewer must differ from both submitter and holder.
- Leave Bot access and private conversations to the operator. External publication needs separate user authorization.

To open Hive Web read-only, an operator with workspace-wide access runs `npm run start -w hive-web` from the Hive repo root with a built app, `HIVE_WEB_WORKSPACE` and `HIVE_WEB_BIN` set to absolute paths and `HIVE_WEB_ACTOR` unset.

## Quick lookup

| Command                                   | When                                |
| ----------------------------------------- | ----------------------------------- |
| `[<command>] --help`                      | Check commands and required flags   |
| `area show`                               | Get the current Area revision       |
| `project show`                            | Check direct Issue membership       |
| `issue list`                              | Filter by status, label or priority |
| `artifact list --scope issue:<uuid>`      | Scan linked metadata                |
| `artifact show <id> --scope issue:<uuid>` | Read the selected body              |

- By default, Issue lists require both the selected Area and direct Project membership.
- For `artifact show`, repeat `--scope` for each direct link.
