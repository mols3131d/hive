# Hive Web

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

An individual developer manages work across projects and AI agent sessions.
They return after a break, read what changed and decide whether to act on an
agent's proposal. Agents continue to use the Hive CLI.

## Product Purpose

Help the developer understand the state of their work and make decisions
without assembling several CLI responses or copying identifiers between commands.
Measure the first flow against the CLI by counting steps, repeated inputs and
command lookups.

## Operating Context

The [web prototype proposal](https://github.com/mols3131d/hive-system/issues/181)
starts with a local browser and one Issue. The developer needs to read its
Markdown, authorized reports and handoffs alongside the current Claim,
latest progress and next action. They can then review one proposed change,
approve or decline it and check the outcome.

## Capabilities and Constraints

The prototype is planned. The frontend stack, navigation and visual system
remain open. Preserve Hive's behavior across a standalone browser and possible
future VS Code and Paseo integrations. Host placement remains open.

## Product Principles

- Keep the selected workspace, Area, Project and Issue clear as the reader moves
  between a document and a decision.
- Show the exact target, revision, before-and-after content and expected effect
  before approval. A stale proposal needs fresh review.
- Distinguish a proposed action from a confirmed change. Show the resulting
  revision and receipt. Decline, stale proposals and scope mismatches cause no writes.

## Evidence on Hand

Use the [Hive goals](../../docs/GOAL.md) and [CLI workflow](../../docs/guides/getting-started.md)
for terminology and behavior. Use synthetic records for examples and previews.
