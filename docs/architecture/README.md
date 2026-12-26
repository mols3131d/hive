---
description: "Use when locating component boundaries, design decisions, dependencies or technical tradeoffs."
---

# Architecture

[Goals](../GOAL.md) owns product outcomes and acceptance criteria. This area owns Hive's technical decisions and implementation guidance.

## Tasks and Artifacts

Use the [Task contract](tasks.md) for the transition from Issue, schema
selection, named Markdown documents and Task-level Skills. The Dolt documents
below describe the current implementation baseline.

## Hive Web

Use the [MVP design](hive-web-mvp.md) for user tasks, navigation and the
contracts needed to connect to Hive. The [planned web stack](hive-web-stack.md)
covers browser support, frontend dependencies and CJK Markdown.

## Dolt v2 development baseline

The operator adopted Dolt v2 in [#22](https://github.com/mols3131d/hive-system/issues/22#issuecomment-7198810176).
[#34](https://github.com/mols3131d/hive-system/issues/34) established the identity,
conversation and continuity boundaries. [#183](https://github.com/mols3131d/hive/issues/183)
removes agent roles while preserving the initial migration, stable IDs and domain guards.

- [Dolt architecture](dolt-redesign.md) covers Areas, Issues, continuity and storage ownership.
- [MVP contract](dolt-mvp-contract.md) covers callers, domain operations, open questions and acceptance.
- [Workspace contract](dolt-workspace-contract.md) covers the descriptor, XDG configuration, local bindings, runtime state and private conversations.
- [Relational schema](dolt-schema.md) covers tables, constraints and validation.

Begin with [read-only schema and record validation (#10)](https://github.com/mols3131d/hive-system/issues/10)
and follow the [delivery order and acceptance plan (#15)](https://github.com/mols3131d/hive-system/issues/15).
