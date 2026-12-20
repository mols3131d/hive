# Hive System

Hive is in unreleased development (`0.0.1-dev`) toward its first MVP release (`0.0.1`). See [MVP acceptance](https://github.com/mols3131d/hive-system/issues/15). Development revisions are identified by Git commit SHA.

A personal collaboration system for an individual developer managing multiple AI agent sessions across multiple projects. Hive uses a local Dolt workspace with Git-tracked Queen Soul assets.

> [!WARNING]
> Hive is still under active development and is not ready for real-world use. Do not use it for actual workflows. Dogfooding by Hive developers is the only exception.

Hive supports long-running development work, preserves useful context across sessions, and helps developers and agents exchange reports, briefings and discussion records. The Dolt design covers Areas, Issues, Directives, Artifacts, registered Queens and private conversation history. Curated Bot Memory operations are deferred for MVP.

Hive is independent of IDEs, coding-agent runtimes and vendors, model providers, and Git hosting providers. It does not require changes to external projects. It is not a real-time inter-session messaging system or a multi-user collaboration platform.

This repository owns the system and reusable assets. Actual records belong in a separate, user-controlled workspace.

**Status** The Rust CLI provides configuration and context inspection, scoped reads, guarded Issue workflows, private Queen conversation operations and local backup and restore. Operators and agents use the installed CLI directly. Verification in a live Codex session is tracked in [#134](https://github.com/mols3131d/hive-system/issues/134). See [development setup](docs/DEVELOPMENT.md#getting-started) to build and test the CLI.

## Packages

- [`hive`](packages/hive/) contains the Rust core, CLI and embedded Dolt schema. The executable is `hive`.
- [`hive-web`](packages/hive-web/) reserves the npm workspace for the [proposed local web app](https://github.com/mols3131d/hive-system/issues/181). It has no runnable UI yet.

See [development setup](docs/DEVELOPMENT.md#packages) for workspace commands and local installation.

## Developer dogfooding

Use an authorized workspace and a reviewed system policy revision. Follow the [workspace contracts](docs/architecture/dolt-workspace-contract.md) and [getting-started guide](docs/guides/getting-started.md).

## Documentation

- [Install the CLI on Ubuntu WSL2](docs/guides/install-cli.md)
- [Goals and scope](docs/GOAL.md)
- [Architecture](docs/architecture/README.md)
- [Use the CLI with Codex](docs/guides/codex-cli.md)
- [Remove a previously installed Hive workflow Skill](agents-configs/README.md)
- [Development](docs/DEVELOPMENT.md)

## License

See [LICENSE](LICENSE).
