---
description: "Read before changing Hive code, tests, development tools, agent assets or documentation."
---

# Development

Keep executable contracts in code, tests and configuration, and authoring conventions in templates. This document provides the shared context needed to develop Hive.

## Packages

Run commands from the repository root. The [Cargo workspace](../Cargo.toml)
builds [`hive`](../packages/hive/Cargo.toml) without Node.js. The Rust source,
schema migrations, integration tests and benchmarks live in `packages/hive/`.
Cargo uses the root `Cargo.lock` and writes builds to `target/`.

```sh
cargo run --locked -p hive -- --help
cargo install --locked --path packages/hive --root /absolute/path/to/install
```

For local installs, replace the old `--path .` with `--path packages/hive`.
[Git installs](guides/install-cli.md) still select the package by name.

The [npm workspace](../package.json) registers [`hive-web`](../packages/hive-web/package.json).
Use `npm ci --ignore-scripts` at the root and `npm ls --workspace hive-web --depth=0`
to check the local link. Add web dependencies with `npm install -w hive-web PACKAGE`.
The root owns `package-lock.json`, documentation scripts, QA tools and
[shared test fixtures](../tests/fixtures/).

### Hive Web

Run these commands from the repository root after installing the locked
workspace dependencies.

```sh
npm run dev -w hive-web
npm test -w hive-web
npm run build -w hive-web
npm run preview -w hive-web -- --port 4173 --strictPort
```

Open the loopback URL printed by Vite in a browser. The demo uses synthetic
records and keeps changes in that browser's storage. It can create Areas and
Projects, add an existing Issue to a Project and open linked Markdown.

Start a registered Hive workspace as in the
[WSL2 runbook](guides/wsl2.md#start-inspect-and-stop). Build Hive from this
checkout and run the web launcher in the same local operator environment.
Give the launcher the workspace's path and the compatible Hive executable.

```sh
cargo build --locked -p hive
npm run build -w hive-web
npm run start -w hive-web -- \
  --workspace /path/to/workspace --hive-bin /absolute/path/to/hive
```

Open `http://127.0.0.1:4174` in a browser, including an IDE or ADE integrated
browser. The launcher starts in read-only mode. Add `--actor YOUR-OPERATOR-REF`
with Linux `flock` available to enable direct Area creation, Project creation, and adding an existing
Issue to a Project. Use a trusted single-user environment because local
processes can reach the loopback port. Use a disposable workspace to try
the workflow. `--port` selects another loopback port.

The launcher also accepts `HIVE_WEB_WORKSPACE`, `HIVE_WEB_BIN`, and
`HIVE_WEB_ACTOR` in the launch environment. It keeps unresolved requests
under `${XDG_STATE_HOME:-$HOME/.local/state}/hive-web/`. When using the
[development launcher](../tools/hive-dev/README.md) as `--hive-bin`, use a
matching build and web launcher. Development requests have a separate
`hive-web/development/` directory because imported copies retain their
original UUID. Resume requests with the same environment, workspace and actor. Hive
manages the workspace runtime independently. [MVP design](architecture/hive-web-mvp.md#connecting-to-hive)

### Hive Web design

For Hive Web UI work, follow the [native Impeccable workflow](https://impeccable.style/docs/).
After `npm ci --ignore-scripts`, install the skill once per checkout from the repository root.

```sh
npm run design:setup -w hive-web
```

Setup downloads the Codex skill into the checkout's ignored
`.agents/skills/impeccable/` without installing hooks. The npm lockfile pins
the CLI. The upstream installer manages the skill separately from Rulesync.
Reload Codex after setup.

Run design tasks in `packages/hive-web/` so the skill reads
[`PRODUCT.md`](../packages/hive-web/PRODUCT.md). Keep future `DESIGN.md`
beside it. In Codex, use `$impeccable` with the task and target. The skill
selects the relevant workflow. Use `$impeccable shape` for a design brief
without implementation. From the repository root, include the target path
under `packages/hive-web/` in the request.

To inspect the resolved context or scan web source files manually, run
`npm run design:context -w hive-web` or `npm run design:check -w hive-web`.
An empty scan alone does not verify a screen.

## Getting started

Use existing tools where possible; provision only missing prerequisites for the task, with authorization. Git, Rustup and mise are installed separately.

The [WSL2 runbook](guides/wsl2.md) covers Linux prerequisites and isolated CLI
installation. Run these [mise tasks](../mise.toml) from the repository.

| Command | Purpose |
| --- | --- |
| `mise run setup` | Install mise-managed tools and sync dependencies for a fresh checkout. |
| `mise run upgrade` | Update project mise tools within their configured version ranges. |
| `mise run sync` | Install the requested Rust tools, fetch locked crates and recreate `node_modules` from the npm lockfile. |
| `mise run check` | Check Rust, dependencies, scripts, documentation and hook configuration. |
| `mise run format` | Format Rust, Markdown and Biome-supported files in place. |
| `mise run test` | Run Rust, documentation and reader tests. |

Run the full Hive QA suite separately with `npm run test:hive-qa`. See the
[Hive QA runtime requirements](../tools/hive-qa/README.md).

Run sync after pulling changes to the Rust tool pins or Cargo and npm lockfiles.
Run setup when the mise tool requests change.
To enable the repository's commit template, run
`git config --local commit.template .gitmessage`. See [Agent Assets](#agent-assets)
for Rulesync operations.

## Development practices

- Keep component responsibilities, dependencies and data flow visible. Preserve independent change and verification boundaries; address root causes with the smallest sufficient change. Avoid speculative abstractions.
- Keep source and test paths predictably related without duplicating tests solely to mirror a tree.
- Prefer native commands or short tasks to custom scripts. Define automation interfaces and side effects; keep validation read-only and preserve existing consumers. See [scripts/](../scripts/README.md).
- Verify affected behavior using the relevant checks. For installed CLI verification, use reviewed Hive/Dolt binaries and disposable synthetic workspaces. See [CLI verification](guides/cli-verification.md), [WSL2](guides/wsl2.md) and the [Hive QA tool](../tools/hive-qa/README.md).
- Before editing Hive QA, read its [scoped instructions](../tools/hive-qa/AGENTS.md) and follow [Start a change](../tools/hive-qa/README.md#start-a-change) to find the contracts and checks for the affected paths.

### Git and collaboration

- Use dedicated topic branches for changes to the default branch. Preserve unrelated work; inspect staged changes before committing.
- Use [.gitmessage](../.gitmessage) for commits and the applicable [GitHub template](../.github/templates/README.md) when authoring issues, PRs or reviews.
- Prefer follow-up commits for shared work; checkpoint at meaningful handoffs and recheck state on resumption. Resolve conflicts against intended behavior and verify the combined diff. Shared history rewrites and destructive recovery require explicit authorization; use a lease for authorized force-pushes. Retire branches only after preserving their useful work.

## Tooling

### Rust checks

The [rustup toolchain file](../rust-toolchain.toml) pins Rust, rustfmt and Clippy.
The setup and sync tasks install the same nextest and cargo-deny versions as
[Rust CI](../.github/workflows/rust.yml). To install only the Cargo extensions,
use the aliases in [Cargo config](../.cargo/config.toml). Keep Cargo's bin
directory on your PATH.

```sh
cargo install-nextest
cargo install-deny
```

Run the same checks as CI before submitting a Rust change.

```sh
cargo nextest run --locked --all-targets
cargo deny --locked check
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
```

Nextest skips tests marked ignored by default. To opt into the Dolt integration
tests, follow [CLI verification](guides/cli-verification.md) and the
[WSL2 runbook](guides/wsl2.md) for the required binaries and runtime.

Cargo-deny checks RustSec advisories, duplicate versions, dependency sources
and the license allowlist in [deny.toml](../deny.toml). Advisory checks use
the current RustSec database, so results can change without a lockfile change.

### CLI benchmarks

On Linux or Ubuntu WSL2, use the [pinned Dolt setup](guides/wsl2.md#prepare-the-linux-tools)
and a local filesystem with loopback and pidfd support. From the repository root:

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt HIVE_BENCH_SAMPLES=5 \
  cargo bench --locked --bench cli > samples.jsonl
```

Each sample starts a fresh synthetic workspace. With Dolt running, the harness
times three separate Hive processes in order: workspace status, a new
`project add-issue`, and replay of the same request. It checks the status,
membership, outcomes and original commit before emitting one JSON row. Values
are elapsed microseconds from process launch through output collection. Fixture
setup, server startup, JSON assertions and cleanup are outside the intervals.

For a before/after comparison, run this same harness with `HIVE_BENCH_BIN`
set to the absolute path of each revision's release binary. Record both SHAs,
Rust and Dolt versions, filesystem and host conditions beside the raw samples.
Alternate the builds and compare each command's median and spread with repeated
runs of the same build. The default is five samples per command.

### Tool versions

Major-prefix requests can drift. Review release changes and generated or lint diffs on Rulesync, rumdl and Biome upgrades; check compatibility for Node.js and Lefthook. Use a reviewed `mise.lock` when exact tool reproducibility matters.

### Agent Assets

Development sources belong to `.rulesync/` and [rulesync.jsonc](../rulesync.jsonc).
Git tracks standard `AGENTS.md` instructions. General development skills come
from the agent's global configuration. Hive ships no workflow Skill. See
[retirement guidance](../agents-configs/README.md) for older projections.
Edit upstream-owned sources upstream
and regenerate projections after reviewing the source and target compatibility.

Use the Rulesync version requested by mise for its hand-written rule preservation.
Keep the root rule in `.rulesync/rules/development.md`. Rulesync folds Codex
rules into the shared `AGENTS.md`, so the Codex target follows the Antigravity
targets in the configuration. Before generating into another hand-written
instruction file, add
`<!-- Generated by Rulesync -->` and `<!-- End of Rulesync -->` on separate lines
where the generated block belongs. From the repository root, validate the
configuration, install sources, and preview the writes and deletions.

```sh
mise exec -- rulesync doctor --strict &&
  mise exec -- rulesync install &&
  mise exec -- rulesync generate --dry-run --json
```

Use `install --frozen` with a reviewed `rulesync.lock` to restore the locked
sources. Use `install --update` to explicitly re-resolve source revisions.
If installation fails, retry the same install command before relying on the
lockfile.

Codex, Antigravity IDE and CLI, and GitHub Copilot receive rules, subagents
and skills. Antigravity and GitHub Copilot receive command projections.
Leave hooks to their installers. With no hook source, Rulesync 43.18.0 can
delete hook files during cleanup even with `preserveUnownedHooks` enabled.

After reviewing the plan, generate the files and update vendor-specific Git
excludes. Standard and vendor-specific skill projections share
`.agents/skills/`.

```sh
mise exec -- rulesync generate &&
  mise exec -- rulesync gitignore --targets antigravity-ide,antigravity-cli,codexcli,copilot --features rules,commands,subagents,skills,hooks
```

CI validates the configuration with `mise exec -- rulesync doctor --strict`.

Generation removes stale managed outputs. `preserveUnownedSkills` keeps
skills without a current source, including Impeccable and previously
generated skills whose sources were removed. If an earlier checkout
generated `prj-ui-workflow`, verify its contents before moving its stale
copies out of `.agents/skills/` and `.github/skills/`.

When disabling a target or feature, supply explicit
comma-separated target and feature lists to `generate --retire-targets <targets> --features <features> --dry-run --json`.
Review the deletion plan, rerun the command without the preview flags when
removal is approved, and run `gitignore` with the active target and feature
filters. The install command uses the current source selection and cannot infer
previously configured targets.

- Scope instructions to actual responsibilities. Use supported path-matched rules and task-selected Skills where appropriate.
- When evaluating the harness or changing instruction loading, distinguish configured, reachable and observed applied. Verify actual instruction/Skill loading and representative behavior, including permission boundaries. Record runtime, ref, loaded sources, outcome and limitations.

#### One-time skill cleanup for existing clones

Rulesync refuses to install while the managed `.rulesync/skills/.curated/`
tree contains a symlink. After updating a clone that used Hive's previous
Rulesync skill source, move any symlinks in that tree outside the checkout
before installing. Move the link itself without following it or changing its
target. Record a relative link's original location before moving it. Save any
locally edited cached files outside the checkout as well.

Then run `mise exec -- rulesync install` from the repository root to clear
curated copies recorded in the old lockfile. Git removes the tracked
`mols-test-design` files. `preserveUnownedSkills` leaves their projections in place.

Inspect the directories for `mols-coding-context`, `mols-test-design`, and
`review-changes` under the following project-relative roots.

| Root | Contents |
| --- | --- |
| `.agents/skills/` | Shared projections for Agent Skills, Antigravity IDE and CLI, and Codex CLI |
| `.github/skills/` | GitHub Copilot projections |
| `.rulesync/skills/.curated/` | Cached source copies that can remain when the old lockfile is missing |

Move only confirmed stale copies outside the checkout. Leave edited, custom,
or symlinked generated copies in place, along with other skills, local Rulesync
overlays, and user-wide skills. Run `mise exec -- rulesync generate --dry-run --json`
and check for writes for the three retired IDs. Any such writes should come
from local sources you chose to keep.

## Documentation

- Keep a single canonical owner: [GOAL.md](GOAL.md) for product outcomes and scope, [architecture/](architecture/README.md) for technical decisions and workspace contracts, and [guides/](guides/README.md) for detailed procedures.
- Add or split documents for distinct reader needs. Link directly to known owners; use [INDEX.tsv](INDEX.tsv) for unknown topics. Avoid redundant entrypoints, generic explanations and duplication of code, configuration or templates.
- Preserve meaningful facts, constraints, exceptions and evidence; distinguish implemented behavior, proposals and verification. Minimize total reading, reasoning, navigation and maintenance cost.

### Frontmatter and indexing

Use a concise YAML `description` on ordinary documents under `docs/`, describing when to select the document or directory. Add optional metadata only for an actual consumer. Other surfaces follow their own contracts.

Derive indexes from canonical metadata; do not edit generated indexes directly. Review affected links, metadata and index drift. The [generator](../scripts/generate-docs-index.ts), [npm scripts](../package.json) and [documentation CI](../.github/workflows/docs-index.yml) own generation and validation.
