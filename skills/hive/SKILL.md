---
name: hive
description: >-
  Use when managing the user's work in their personal Hive workspace.
  Skip tasks that use only shared team collaboration tools.
---

## CLI synopsis

```text
hive --agent --json [--agent-role {queen|overlord}] <command> [<args>...]
```

Run from the configured work root. Default to Drone. Only the user can assign Queen. The user or a Queen can assign Overlord.

## Daily commands

| Command                           | When                         | Queen | Overlord | Drone |
| --------------------------------- | ---------------------------- | :---: | :------: | :---: |
| `npm run start -w hive-web`       | Open Hive Web read-only      |  N/A  |   N/A    |  N/A  |
| `issue show <issue>`              | Look up `'#42'` or a UUID    |   ✓   |    ✓     |   ✓   |
| `issue list --status in-progress` | Find work in progress        |   ✓   |    ✓     |   ✓   |
| `issue ready`                     | Find work ready to claim     |   ✓   |    ✓     |   ✓   |
| `issue blocked`                   | Identify blockers            |   ✓   |    ✓     |   ✓   |
| `issue claim <uuid>`              | Start assigned work          |   ✓   |    ✓     |   —   |
| `issue note <uuid>`               | Log progress as Claim holder |   ✓   |    ✓     |   —   |
| `artifact create --kind report`   | Record results and evidence  |   ✓   |    ✓     |   ✓   |
| `issue submit <uuid>`             | Request independent review   |   ✓   |    ✓     |   —   |

- Web requires a built app and workspace-wide operator access. Run from the Hive repo root with `HIVE_WEB_WORKSPACE` and `HIVE_WEB_BIN` set to absolute paths and `HIVE_WEB_ACTOR` unset.
- Verify Claim ownership before resuming. A replacement needs a new Claim. Stop execution before submitting.
- Write with the assigned actor, current revision and a new request ID. Retry uncertain writes unchanged, including the ID.
- Drones link reports to the Area. Return the Issue ID, report ID and Area scope.

## Quick lookup

| Command                                   | When                                 |
| ----------------------------------------- | ------------------------------------ |
| `[<command>] --help`                      | Check role access and required flags |
| `area show`                               | Get the current Area revision        |
| `project show`                            | Check direct Issue membership        |
| `issue list`                              | Filter by status, label or priority  |
| `artifact list --scope issue:<uuid>`      | Scan linked metadata                 |
| `artifact show <id> --scope issue:<uuid>` | Read the selected body               |

- By default, Issue lists require both the selected Area and direct Project membership.
- For `artifact show`, repeat `--scope` for each direct link.
