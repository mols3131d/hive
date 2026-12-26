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

The operator adopted Dolt v2 for MVP development in [#22](https://github.com/mols3131d/hive-system/issues/22#issuecomment-7198810176), and [#34](https://github.com/mols3131d/hive-system/issues/34) reconciles the v2 product identity, Queen–Overlord–Drone roles, external representation boundary, explicit user-selected Queen conversation import/read boundary, and proposed MVP deferral of Bot curated Memory operations on top of that baseline without altering the initial schema migration, stable IDs, or domain guards. Read the [Dolt architecture](dolt-redesign.md) for the Area and Issue model, role/continuity boundaries, and storage ownership, the [MVP contract](dolt-mvp-contract.md) for domain operations, open implementation questions, and acceptance, the [workspace layout and local file contract](dolt-workspace-contract.md) for the v2 descriptor, XDG configuration, local bindings, runtime state, and private Queen conversation files, and the [relational schema](dolt-schema.md) for tables, constraints and validation. Begin with [read-only schema and record validation (#10)](https://github.com/mols3131d/hive-system/issues/10) and follow the [delivery order and acceptance plan (#15)](https://github.com/mols3131d/hive-system/issues/15).
