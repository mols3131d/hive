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

## Choose or resume work

- For an assigned creation, use `task create --type task --title TITLE` or `draft new task --title TITLE`. Supply exactly one of `--builtin hivetask-rpi`, `--builtin hivetask-rpi-lite` or `--schema-file PATH`. Append assigned Skills with repeated `--skill NAME`. Keep the same definition for retries.
- Read `task show '#42'` or use the UUID. Compare `data.task.schema` and `documents` with the authorized `task` section of `context resolve --task UUID`. Legacy records can have no schema. Never infer one from the subtype.
- Verify which Skills the host loaded. Ask the operator to check local settings. Report missing, disabled, conflicting or mismatched Skills by name and pause affected steps. Keep authorized records readable.
- Use `draft new artifact --scope task:UUID --name plan.md --title Plan` for a declared unwritten name. For a bound document verify the Artifact ID and revision before editing. Never treat restricted access as absence. Check `draft status` before applying selected requests.

## Daily commands

| Command                          | When                         |
| -------------------------------- | ---------------------------- |
| `task show <task>`               | Look up `'#42'` or a UUID    |
| `task list --status in-progress` | Find work in progress        |
| `task ready`                     | Find work ready to claim     |
| `task blocked`                   | Identify blockers            |
| `task claim <uuid>`              | Start assigned work          |
| `task note <uuid>`               | Log progress as Claim holder |
| `artifact create --kind report`  | Record results and evidence  |
| `task submit <uuid>`             | Request independent review   |

- Write with the assigned actor, current revisions and a fresh request ID. Reconcile uncertain outcomes before retrying the unchanged request with the same ID.
- Omit decision flags for routine writes. Use a current `--evidence-file` for `task recover`, `project set-slug` and cross-Area relationship edits. Never invent evidence.
- Verify Claim ownership before resuming. Confirm execution stopped before release or submission. A replacement needs a fresh Claim after verified release or recovery.
- Use `task note --kind handoff` before stopping. Return the Task ID, report ID and exact link scope. Review only another execution's submission. Check the submission ID and current Task revision. The reviewer must differ from both submitter and holder.
- Request changes with `task request-changes` or accept with `task accept`. Completion leaves external issues unchanged.
- Leave Bot access and private conversations to the operator. External publication needs separate user authorization.

To open Hive Web read-only, an operator with workspace-wide access runs `npm run start -w hive-web` from the Hive repo root with a built app, `HIVE_WEB_WORKSPACE` and `HIVE_WEB_BIN` set to absolute paths and `HIVE_WEB_ACTOR` unset.

## Quick lookup

| Command                                  | When                                |
| ---------------------------------------- | ----------------------------------- |
| `[<command>] --help`                     | Check commands and required flags   |
| `area show`                              | Get the current Area revision       |
| `project show`                           | Check direct Task membership        |
| `task list`                              | Filter by status, label or priority |
| `artifact list --scope task:<uuid>`      | Scan linked metadata                |
| `artifact show <id> --scope task:<uuid>` | Read the selected body              |

- By default, Task lists require both the selected Area and direct Project membership.
- For `artifact show`, repeat `--scope` for each direct link.
