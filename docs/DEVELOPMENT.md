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
For Web-only work, `npm ci --ignore-scripts` at the root installs the locked
dependencies. `mise run check:repo` verifies the local workspace link.
Add web dependencies with `npm install -w hive-web PACKAGE`.
The root owns `package-lock.json`, documentation scripts, QA tools and
[shared test fixtures](../tests/fixtures/).

### Hive Web

Run these commands from the repository root after installing the locked
workspace dependencies.

```sh
npm run dev -w hive-web
mise run test:web
mise run build:web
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
mise run build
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

Start with Git, Rustup, mise and the [Linux prerequisites](guides/wsl2.md#prepare-the-linux-tools)
on Linux or Ubuntu WSL2. Use existing tools and provision missing ones with
authorization. From the repository root, run `mise tasks` to discover the
[commands and their effects](../mise.toml).

Run `mise run setup` on first checkout and when mise tool requests change.
It installs missing project tools, then runs `mise run deps` (alias `sync`).
Repeat `deps` after changes to Rust pins or dependency locks. It installs
the pinned Rust tools, fetches locked crates and recreates `node_modules`
with lifecycle scripts disabled. Missing or inconsistent `Cargo.lock` or
`package-lock.json` fails the task. Restore the matching manifests and locks
or review a deliberate dependency update before retrying.

### Run the CLI and Web together

After setup, make Dolt 2.7.6 available on `PATH` or at
`~/.local/opt/dolt/2.7.6/bin/dolt`. Set `HIVE_DOLT_BIN` to its absolute path
to select a specific executable. From the repository root, run

```sh
mise run dev
```

Open the printed loopback URL. The foreground task builds this checkout,
starts Dolt and connects Hive Web to the same records as the CLI. Web is
read-only by default. To try writes, start with
`mise run dev -- --actor trial` in a trusted single-user environment.
Web and Dolt default to ports 4174 and 33308. To change both, use
`mise run dev -- --port 47903 --dolt-port 47904`.

In a second terminal in the same checkout, inspect the running build and
list the Areas, then stop the services. Ctrl+C in the first terminal also
stops them.

```sh
mise run dev:status
mise run dev:cli -- --json area tree
mise run dev:stop
```

Stop and restart after changing sources or launch options. Each checkout
keeps its own workspace under
`${XDG_DATA_HOME:-$HOME/.local/share}/hive-dev/checkouts/` across restarts.
The development bundle stays separate from `build:web` and `clean`.
To check a rebuild, create a synthetic Area in Web and save the output of
`mise run dev:cli -- --json area tree`. Stop the session, change the source
and run `mise run dev` again. Check the printed source fingerprint and
compare the Area and revision in both clients. The task rebuilds the CLI
and Web and reconnects them without manual binary selection, workspace
registration or a separate server start.
For a browser-only demo, see [Hive Web](#hive-web).

Use `mise run dogfood` to rehearse first use, restart, planning, role
boundaries, handoff and independent review in disposable Dolt workspaces.
It builds under `target/mise-dogfood` so a previously selected debug CLI
stays intact.
To use this build from other projects, run the optional
[`mise run install:dev`](../tools/hive-dev/README.md#install-or-refresh-for-other-projects)
and invoke the installed `hive-dev` launcher. Repeat the install task to
refresh it. Local development needs no installation or binary selection.

### Daily tasks

Run `mise run ci` before a PR. It stops on the first failed step.

| Step | Scope and shortcuts |
| --- | --- |
| `mise run check` | Read-only source checks, including `fmt:check`, `lint`, dependency policy, configuration and docs. Use `mise run fmt` (alias `format`) separately for Rust, Markdown and safe Biome fixes. |
| `mise run test` | `test:cli`, `test:web`, `test:qa`, task, reader, launcher and documentation tests. [QA tool tests](../tools/hive-qa/README.md) use Node 26.1+ with experimental FFI. [Dolt integration](#rust-checks) is opt-in. |
| `mise run build` | `build:cli` produces the debug binary and `build:web` produces the production bundle. `mise run build:release` combines an optimized CLI with the Web bundle without installing or publishing. |

The [repository job](../.github/workflows/repo-checks.yml) shares
`check:repo`, `test:repo` and `build:web`. [Rust CI](../.github/workflows/rust.yml)
shares `test:cli`, `check:cli` and `build:cli`. It also verifies the source
revision, upgrade locking, migration and an isolated install.
[Documentation CI](../.github/workflows/docs-index.yml) runs the same npm
checks on relevant changes and handles index repair separately. Only its
same-repository PR repair job can commit a regenerated index.

`mise run build:web` stages the Vite bundle privately, then publishes the
assets and entry page under `packages/hive-web/dist` without emptying it.
Use real directories for `dist` and `assets`. Publication uses Linux procfs
and requires the checkout and output directories on the same filesystem.
Old hashed assets remain available until cleanup.

`mise run clean` removes ignored Web bundles and the CLI binaries and `.d`
files under `target/debug` and `target/release`. It preserves binaries
selected by [hive-dev](../tools/hive-dev/README.md) in `$HOME/.config` or
the current absolute `XDG_CONFIG_HOME`. Use the same XDG configuration
when cleaning a checkout with a custom selection. Cargo caches, custom
target directories and installed dependencies remain in place.

To enable the repository's commit template, run
`git config --local commit.template .gitmessage`. See [Agent Assets](#agent-assets)
for Rulesync operations.

## Development practices

- Keep component responsibilities, dependencies and data flow visible. Preserve independent change and verification boundaries; address root causes with the smallest sufficient change. Avoid speculative abstractions.
- Keep source and test paths predictably related without duplicating tests solely to mirror a tree.
- Automate repeatable steps with intuitive commands. Document the context, decisions and constraints the tools cannot express.
- Prefer native commands or short tasks to custom scripts. Make side effects explicit, keep validation read-only and preserve existing consumers. See [scripts/](../scripts/README.md).
- Verify affected behavior using the relevant checks. For installed CLI verification, use reviewed Hive/Dolt binaries and disposable synthetic workspaces. See [CLI verification](guides/cli-verification.md), [WSL2](guides/wsl2.md) and the [Hive QA tool](../tools/hive-qa/README.md).
- Before editing Hive QA, read its [scoped instructions](../tools/hive-qa/AGENTS.md) and follow [Start a change](../tools/hive-qa/README.md#start-a-change) to find the contracts and checks for the affected paths.

### Git and collaboration

- Use dedicated topic branches for changes to the default branch. Preserve unrelated work; inspect staged changes before committing.
- Use [.gitmessage](../.gitmessage) for commits and the applicable [GitHub template](../.github/templates/README.md) when authoring issues, PRs or reviews.
- Prefer follow-up commits for shared work; checkpoint at meaningful handoffs and recheck state on resumption. Resolve conflicts against intended behavior and verify the combined diff. Shared history rewrites and destructive recovery require explicit authorization; use a lease for authorized force-pushes. Retire branches only after preserving their useful work.

## Tooling

### Rust checks

The [rustup toolchain file](../rust-toolchain.toml) pins Rust, rustfmt and Clippy.
For Rust-only work, install the pinned extensions with `cargo install-nextest`
and `cargo install-deny` from [Cargo config](../.cargo/config.toml).
Keep Cargo's bin directory on PATH. `mise run check:cli`, `mise run test:cli`
and `mise run build:cli` work without Node.js.

Nextest skips ignored tests by default. To run them serially on disposable
fixtures, supply an absolute path to reviewed Dolt 2.7.6. Use native Git,
GnuPG, Python 3, Bash, local TCP, Linux pidfds and a local Linux filesystem.
The checkout needs the pinned policy commit for handoff tests. See
[CLI verification](guides/cli-verification.md) and the
[WSL2 runbook](guides/wsl2.md) for prerequisites and narrower runs.

```sh
HIVE_DOLT_BIN=/absolute/path/to/dolt mise run test:integration
```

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

Hive tracks Cargo and npm locks. We leave `mise.lock` untracked to allow
compatible Node.js, rumdl and Lefthook releases within the requested majors.
Fresh installations can differ. Biome and Rulesync have exact version
requests. Run `mise run upgrade` explicitly to update project tools within
their requests while retaining older installs. Review compatibility, lint
and generated diffs. For exact tool resolution, review a platform-specific
mise lock before requiring locked installation.

[Rulesync](../rulesync.jsonc) has no remote sources, so Hive does not track
`rulesync.lock`. Review source revisions and a lock before relying on frozen
installs if sources are added. Setup and checks leave agent assets and Git
hooks alone. See [Agent Assets](#agent-assets) for explicit changes.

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

`mise run check:repo` runs `rulesync doctor --strict` locally and in CI.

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
