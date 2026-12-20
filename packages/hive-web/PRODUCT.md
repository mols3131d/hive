# Hive Web

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

An individual developer manages work across projects and AI agent sessions.
They can use the browser or the CLI for the same authorized tasks and switch
between them as they work.

## Product Purpose

Prioritize functional parity with the Hive CLI. Plan web coverage by the tasks
the CLI supports. Leave the division of work between people and agents to the
user. A developer should be able to finish a supported task in the browser
without copying identifiers between commands or opening a terminal.

## Operating Context

In the [first workflow](https://github.com/mols3131d/hive-system/issues/181),
a developer checks the current workspace, creates or selects an Area and a
Project, and adds an existing Issue to the Project. They can read the Issue
and its directly linked Markdown Artifacts, then return to the same list.
The Issue keeps its owning Area even when it belongs to several Projects.

The MVP excludes a dedicated screen for reviewing and approving changes
prepared by agents. Hive still checks each operation the developer requests.

## Capabilities and Constraints

Web support is planned. Use the current CLI commands as the coverage baseline.
Track missing operations separately from requests to extend Hive itself.
For each supported operation, verify that the browser and CLI agree on the
selected scope, permissions, required approvals, resulting state and failures.
Measure usability by counting steps, repeated inputs and command lookups.

Design the same web app for standalone browsers and browsers embedded in
IDEs and ADEs. Both are primary targets. Keep tasks usable in narrow panels
and support Chinese, Japanese and Korean input and Markdown throughout.
Native plugins are optional future integrations. See the
[Hive Web technology stack](../../docs/architecture/hive-web-stack.md).
The [MVP design](../../docs/architecture/hive-web-mvp.md) gives Home a compact
work status overview and entry points for everyday actions. A developer can
create an Area or Project, add an existing Issue to a Project, find work and
resume it from Home. Creating new Issues in the browser is deferred.

## Product Principles

- Organize screens around tasks. Combine related CLI operations when useful.
  Keep the selected workspace, Area, Project and Issue visible where relevant.
- Show the target and effect before a write. If Hive requires a decision,
  show the revision and changes. Recheck stale targets with the developer.
- Show the resulting revision and receipt for a confirmed change. Distinguish
  rejection from an unknown outcome. Check the original request before retrying.

## Evidence on Hand

Use the [Hive goals](../../docs/GOAL.md) and [CLI workflow](../../docs/guides/getting-started.md)
for terminology and behavior. Use synthetic records for examples and previews.
