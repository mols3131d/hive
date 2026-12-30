---
description: "Install a reviewed Hive CLI in Ubuntu WSL2, reuse an owned Dolt runtime, and verify a local backup and inactive restore."
---

# Install and run Hive on WSL2

Use this procedure in an existing Ubuntu WSL2 distro. In Windows, `wsl --list --verbose` should show version `2` for that distro. In Linux, check `uname -r` and `findmnt -T "$HOME"`. Hive bootstrap requires Linux 5.11 or later with procfs. The owned runtime also uses pidfds and the Dolt storage lock. Use a writable directory on Linux ext4 for the workspace, runtime state, backup and restore. Keep these under the Linux home directory, outside Git worktrees and Windows mounts. Use a fresh directory and synthetic records for a trial.

## Prepare the Linux tools

In the Ubuntu shell, verify that Git, a native C compiler and linker, and Python 3 are available.

```bash
command -v git && command -v cc && command -v ld && command -v python3
```

If a prerequisite is missing, ask the distro administrator to provision the corresponding Ubuntu packages from a trusted repository. Use `git` for Git, `build-essential` for the compiler toolchain, `binutils` for the linker, and `python3` for the JSON examples. Cargo also needs access to the locked dependencies through an approved registry or local cache.

| Tool | What to prepare                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ---- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Git  | Use a reviewed Ubuntu Git package from a trusted distro repository, or build a verified upstream source release with a user-owned `make prefix=… install` destination and the build dependencies listed in the [Git source instructions](https://git-scm.com/book/en/v2/Getting-Started-Installing-Git). Verify the Linux executable with `git --version`. Git 2.56.1 was pinned for this runbook's verification. Hive's preflight reports the Git version and accepts numeric dotted releases. |
| Dolt | Download the Linux archive for the distro architecture from [Dolt v2.7.6](https://github.com/dolthub/dolt/releases/tag/v2.7.6). For x86_64 choose `dolt-linux-amd64.tar.gz`. Compare `sha256sum` of the archive with its published release asset digest, then extract it into a user-owned tools directory. Use the archive's `bin/dolt` directly. Hive requires exactly 2.7.6 for the verified schema and owned runtime.                                                                       |

### Select the Rust toolchain

Set `rust_bin` to the absolute directory containing the reviewed toolchain's actual `cargo` and `rustc` binaries. The checkout pins Rust 1.100.0. With an existing Rustup already on PATH, locate Cargo using `rustup which --toolchain 1.100.0 cargo` and take its parent directory. [Rust toolchain pin](../../rust-toolchain.toml)

For a fresh user-local installation, download the Linux `rustup-init` for your distro architecture and verify it against the official download checksum. Set the path below to that executable. The direct Rustup invocation uses the same Cargo and Rustup homes as the installer. The resulting `rust_bin` is available in the current shell for the next section. [Rust installation](https://rust-lang.org/tools/install/) · [Rustup directories](https://rust-lang.github.io/rustup/installation/index.html#choosing-where-to-install)

```bash
rustup_init=/absolute/path/to/reviewed/rustup-init
rust_tools=$(mktemp -d "$HOME/hive-rust.XXXXXXXX")
rust_bin=$(
  set -eu
  export CARGO_HOME="$rust_tools/cargo" RUSTUP_HOME="$rust_tools/rustup"
  "$rustup_init" -y --no-modify-path --profile minimal --default-toolchain 1.100.0 >&2
  cargo_path=$("$CARGO_HOME/bin/rustup" which --toolchain 1.100.0 cargo)
  dirname "$cargo_path"
)
"$rust_bin/cargo" --version
"$rust_bin/rustc" --version
```

Run the installed Hive binary on the matching Linux architecture. The Ubuntu build uses glibc and libgcc. Use `ldd` on the executable to check that its libraries resolve. Init, backup, and restore look up Git and Dolt on absolute PATH entries. Start takes an absolute Dolt executable path. The Hive install and runtime steps use user-owned directories and an unprivileged loopback port.

## Install from a reviewed revision

Select an absolute path to a clean checkout at the approved full source SHA. Set the tool paths to the reviewed executables. Use the following in an Ubuntu Bash shell. Save the value of `root` for future sessions.

```bash
source_tree=/absolute/path/to/reviewed/hive-system
source_sha=FULL_REVIEWED_COMMIT_SHA
git_bin=/absolute/path/to/git/bin
: "${rust_bin:?Select the pinned Rust toolchain first}"
dolt=/absolute/path/to/dolt-linux-amd64/bin/dolt
root=$(mktemp -d "$HOME/hive-wsl2.XXXXXXXX")

env -i HOME="$root/home" XDG_CONFIG_HOME="$root/config" \
  XDG_DATA_HOME="$root/data" XDG_STATE_HOME="$root/state" \
  XDG_RUNTIME_DIR="$root/runtime" CARGO_HOME="$root/cargo" \
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
  PATH="$git_bin:${dolt%/*}:$rust_bin:/usr/bin:/bin" \
  source_tree="$source_tree" source_sha="$source_sha" root="$root" dolt="$dolt" \
  /bin/bash --noprofile --norc
```

In that shell, verify the source and install into the private root. Record the source SHA, executable path, version and SHA-256 together.

```bash
set -euo pipefail
umask 077
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR"
cd "$source_tree"
test "$(git rev-parse HEAD)" = "$source_sha"
test -z "$(git status --porcelain)"
git rev-parse HEAD
git --version
rustc --version
cargo --version
cargo install --locked --path packages/hive --root "$root/install"
hive="$root/install/bin/hive"
test -x "$hive"
test "$("$hive" --version)" = "hive 0.0.1-dev"
"$hive" --version
sha256sum "$hive"
```

## Upgrade a Cargo Git branch installation

Before running an upgrade, confirm the target revision supports the current XDG layout. Keep installations using `hive/v2/` with their previous executable. An older updater cannot detect this boundary. See [existing installations and mixed layouts](../architecture/dolt-workspace-contract.md#existing-installations-and-mixed-layouts).

Use the original build to reconcile pending writes and finish or cancel
any transfer before upgrading. Keep older format-2 backups and private
files intact. To carry the workspace forward, use a
[format-1 backup](cli-verification.md#create-a-local-workspace-backup)
of the stopped workspace. It includes Dolt and committed Git assets.
Earlier registry receipts remain verifiable during a transfer. The CLI
cannot manage those records or load a profile. Omit `bot_id` from new
approval and disclosure files. An old null placeholder grants no access.

The reviewed local checkout installation above is pinned by the operator. For an installation tracking an explicit branch of the official Hive GitHub repository, put that installation's `bin` directory first on PATH and run this operator command from Ubuntu WSL2.

```bash
hive upgrade --use-standard-build
```

Hive takes the absolute install root from the running executable and checks it against PATH and both Cargo tracking files. This works for the default Cargo root and custom roots on the Linux filesystem. It requires a single tracked `hive` binary with default features, the release profile, an unrestricted package version and a native Linux target. Hive rejects local installs, copies outside the tracked location, pinned tags or revisions, implicit HEAD, and shadowed PATH selections. It also rejects branch names that Cargo tracking cannot represent unambiguously, such as names containing `+`. The installed Hive must already include the upgrade command. Only operators can upgrade Hive. The CLI rejects `upgrade` with `--agent`.

The consent flag selects Cargo's `install --locked --git URL --branch BRANCH --root ROOT --profile release --target TARGET --bin hive hive` procedure. Hive uses private, fresh Cargo target and build directories and runs Cargo from a controlled working directory. The current Cargo configuration, environment and toolchain can affect the build. The check uses the tracked location and channel. It cannot verify which historical options produced the existing binary.

`updated` reports a verified change of Git commit, including upgrades where the package version stays the same. `up_to_date` reports that Cargo kept the existing installation at the same commit. Both results include the branch, root and full commit. Use `hive --json upgrade --use-standard-build` for the JSON envelope. Cargo diagnostics go to stderr.

Hive serializes its own upgrades per root. Avoid running other Cargo installs or uninstalls against that root during the upgrade. An ordinary build failure with unchanged files leaves the existing Hive usable. After an interruption, the next consented invocation checks the pending operation first. If the executable and tracking files are unchanged, it clears the marker and reports the interruption without running Cargo. If publication is uncertain, keep `ROOT/.hive-upgrade-pending.json` and check that Cargo has stopped. Inspect `ROOT/bin/hive`, `ROOT/.crates.toml` and `ROOT/.crates2.json` using the root, source, and branch in the error. If repair is needed, recover with Cargo for that same branch and root. Remove the marker only after verifying a consistent installation.

The upgrade operates on the Cargo installation. Workspace records, Hive configuration, policy, and Dolt runtime are outside its scope.

## Initialize and register once

The dry preflight checks the empty directory, filesystem, lock and the Git/Dolt versions. The init command registers the resulting canonical root for local runtime use.

```bash
cd "$root"
ws="$root/workspace"
mkdir "$ws"
"$hive" --json workspace doctor --target "$ws"
"$hive" --json workspace init --target "$ws" --register-runtime
```

## Start, inspect and stop

Run this block each time you need the runtime. In a new shell, use the same `root`, tool paths and clean-shell command from the install section. Pick a free loopback port in 1024–65535. Turn off shell tracing before reading the per-launch password file, and keep the launch response local.

```bash
set -euo pipefail
set +x
umask 077
cd "$root"
hive="$root/install/bin/hive"
ws="$root/workspace"
port=33307

field() {
  python3 -c 'import json, sys; print(json.load(sys.stdin)["data"][sys.argv[1]])' "$1"
}
status=$("$hive" --json workspace status --workspace "$ws")
id=$(field workspace_id <<< "$status")
launch=$("$hive" --json workspace start --workspace "$ws" --dolt-bin "$dolt" --port "$port")
db=$(field database <<< "$launch")
reader_user=$(field reader_user <<< "$launch")
reader_file=$(field reader_password_file <<< "$launch")

as_reader() {
  HIVE_DOLT_USER="$reader_user" HIVE_DOLT_PASSWORD="$(<"$reader_file")" \
    "$hive" --json "$@" --workspace-id "$id" --database "$db" --port "$port"
}
as_reader workspace status --workspace "$ws"
as_reader workspace doctor --workspace "$ws"
as_reader validate --all
```

Use the returned committed identity and validation results for the selected run. Status observes the recorded process and endpoint. Start verifies ownership of the store lock and loopback listener. When finished, stop the owned process and check that the response reports `process_exit: pidfd_verified`.

```bash
"$hive" --json workspace stop --workspace "$ws"
unset launch reader_user reader_file
```

For a restart, repeat the start block with the same root and registration. Check that the workspace UUID and committed revision match when no work has changed. Reader credentials belong to a single launch. If a port is occupied, select another free port. If an existing launch record or pending request blocks start, inspect the workspace status and follow the [owned runtime and recovery contract](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery).

### Recover after a reboot

If `workspace status` or `workspace doctor` reports a different boot after
a Linux reboot or WSL2 shutdown, reopen the same clean shell with the
original HOME and XDG paths. Keep clients closed. Use the original registered
workspace and the same `hive` and `ws` variables as in the start block.

```bash
"$hive" --json workspace recover --previous-boot --workspace "$ws"
```

Check for `state: stopped` and `outcome: previous_boot`. Repeat the
[start block](#start-inspect-and-stop) to verify the workspace and obtain
fresh credentials. Reopen Hive Web against the same workspace. If you lost
the recovery response, check status first. If the active root matches, the
process is unrecorded and there is no pending request, try a normal start.

If a lock, PID or port is busy, inspect the conflict and leave other
processes alone. Preserve the runtime files on any refusal. Do not delete
records or change XDG paths to retry. A pending request requires the
[verified stop proof and original Dolt binary](../architecture/dolt-workspace-contract.md#pending-request).
Without that proof, keep the workspace offline for investigation.

### Stop after an interrupted shell

If reader parsing or authentication fails after start, the shell can exit while the owned Dolt process keeps running. Reopen a clean shell with the original private root and the same HOME and XDG paths. Use the canonical workspace path selected by the original run.

```bash
root=/absolute/path/to/original/private/root
env -i HOME="$root/home" XDG_CONFIG_HOME="$root/config" \
  XDG_DATA_HOME="$root/data" XDG_STATE_HOME="$root/state" \
  XDG_RUNTIME_DIR="$root/runtime" PATH=/usr/bin:/bin root="$root" \
  /bin/bash --noprofile --norc
```

Inspect status locally without reader credentials.

```bash
hive="$root/install/bin/hive"
ws="$root/workspace"
"$hive" --json workspace status --workspace "$ws"
```

Confirm that status shows the intended canonical root and `runtime.process` is `pid_start_verified`. Then run the owned stop command and check its exit proof.

```bash
set -euo pipefail
stopped=$("$hive" --json workspace stop --workspace "$ws")
printf '%s\n' "$stopped"
python3 -c 'import json, sys; r = json.load(sys.stdin); sys.exit(0 if r["ok"] and r["data"]["process_exit"] == "pidfd_verified" else 1)' <<< "$stopped"
```

If status or stop cannot establish process identity or confirm exit, preserve the runtime records and follow the existing recovery contract. Hive verifies process, store and listener ownership before it sends a stop signal. [Owned runtime and recovery](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery)

## Assign a shared Project slug

Fresh workspaces support shared slugs. Only schema 1 needs the [Project slug migration](../architecture/dolt-workspace-contract.md#storage-upgrades) on a registered, stopped workspace. The assignment itself uses the running, verified workspace and the existing Project write approval path.

1. Run `hive --json project list --workspace "$workspace"` and identify the intended Project by its UUID. Display names can repeat.
2. Use `hive --json project show "$project_id" --workspace "$workspace"` to confirm the record, current revision and empty slug. Obtain a current request-bound approval for that UUID, revision and intended slug.
3. Assign the slug and verify the same Project UUID with `project show`. Then select that slug from any running, registered copy of the same Workspace with `config setup`.

```sh
hive --json project set-slug "$project_id" --workspace "$workspace" \
  --slug user-guide-documentation --if-match "$revision" \
  --actor "$actor" --request-id "$request_id" --evidence-file "$decision"
hive --json project show "$project_id" --workspace "$workspace"
```

The decision uses operation `project.set-slug`, with `membership` set to null and `slug_assignment` containing `project_id`, `expected_project_revision` and `slug`. The request fingerprint is the SHA-256 of the compact UTF-8 JSON array `[1,"project.set-slug",workspace_id,actor,project_id,expected_project_revision,slug]` with the exact requested values. The same approved request can be replayed. An assigned slug stays reserved to that Project.

Fixtures use different XDG state, data and work-root paths and verify that setup resolves the same Project UUID without a local Project alias. The restored copy first exercises the existing inactive checks. Only the fixture then provides an active registration after stopping the source.

## Back up and restore separately

With the registered workspace stopped, ensure Dolt main and the Git asset repository are clean, editors are quiescent, and there are no active Claims or pending requests. Use new paths outside the workspace and its local state.

```bash
backup="$root/backup"
restored="$root/restored"
"$hive" --json backup create --workspace "$ws" --destination "$backup"
"$hive" --json backup restore --source "$backup" --target "$restored"
```

Compare the restore's `workspace_id`, `db_commit` and `asset_commit` with the source backup manifest's `workspace_id`, `dolt_commit` and `asset_git_commit`. Restore reports `active_root: inactive` and preserves the original registration. Keep backups private and use the [backup and restore reference](cli-verification.md#create-a-local-workspace-backup) for integrity checks, existing targets and compatibility.

## Verify portable work scope on disposable workspaces

From a reviewed clean checkout, use the installed binary, pinned Dolt 2.7.6 and [nextest](../DEVELOPMENT.md#rust-checks). Run the synthetic fixture below. It creates two independent sets of HOME/XDG directories and Git worktrees on the local Linux filesystem.

```sh
HIVE_RUNTIME_TEST_BIN="$root/install/bin/hive" HIVE_DOLT_BIN="$dolt" \
  cargo nextest run --locked --test workspace_init --run-ignored only --no-capture portable_scope_
```

The first environment exercises readable setup, legacy reuse, ordinary nested access, a request-bound Artifact write and replay, and export/apply against an active registered root. The second restores to a different root, matches exact committed rows and Dolt and Git history, and checks that the CLI refuses apply, start and write for the inactive copy. The fixture reads committed data through Dolt's detached commit database and verifies its read-only enforcement. This procedure demonstrates scope and restore continuity. Installed runtime reads and write resumption on the destination require a separately authorized active workspace.

The setup race fixture runs `--workspace-slug` and `--from-file` concurrently against two active workspaces. Only one can attach the same work root. It also checks independent setup on an unrelated root, legacy file precedence and preservation of the attachment path when the CLI overrides the workspace and scope.

## Run a named QA sandbox

Use 64-bit Ubuntu WSL2 with an existing workspaces directory on Linux ext4.
Use the repository's Node 26 toolchain with FFI support (26.1.0 or newer) and
run `npm ci` in the Hive source checkout. Both QA entry points run TypeScript
directly. Pass `--experimental-ffi` to the Node invocation as shown below.
The QA tests pass it to their own Node subprocesses. The entry points show
`--help` before loading FFI. They call the Ubuntu C library for Linux
descriptor, locking and atomic publication operations.
[Node FFI](https://nodejs.org/api/ffi.html)

Install Hive from the reviewed source SHA and verify the pinned Dolt archive
as described above. The [QA runner](../../tools/hive-qa/hive-wsl-qa.ts) copies those
executables into the named sandbox, records their hashes and reuses them on
subsequent runs. Run from a WSL process environment that can see the owned
fixture PID and loopback listener across invocations.

```sh
qa=/absolute/path/to/hive-system/tools/hive-qa/hive-wsl-qa.ts
base="$HOME/workspaces"
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief run \
  --source-sha "$source_sha" --hive-bin "$hive" --dolt-bin "$dolt"
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief status
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief stop
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief run
```

The runner uses `<base>/hive-qa-sandboxes/<slug>/`. `HIVE_QA_WORKSPACES_ROOT` can set the default base. An optional private `.env` in that sandbox accepts only literal `HIVE_QA_WORK=sample` and `HIVE_QA_PORT=33307` entries. Blank lines and comment lines are allowed. Omit the port for an automatically selected spare loopback port. A bind conflict fails without contacting or stopping the listener. Each sandbox gets its own HOME and XDG directories, synthetic Workspace UUID, Area and Project, and `workspaces/<work>` Git root. The runner passes its environment to child commands only. This does not provide isolation from other processes running as the same UID.

Use the `hive` subcommand **from the assigned session** to run the installed binary in that work root. For an assigned brief, verify its exact direct Area link and read its body.

```sh
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief hive \
  artifact show "$artifact_id" --scope "area:$area_id"
```

The bridge supplies the fixture connection and adds `--agent` to the installed Hive command. It cannot grant authority. Follow [the Artifact brief procedure](getting-started.md#publish-a-work-brief) with the assigned actor, exact Markdown and scope. Verify the assigned agent session's PID and socket access separately. The [handoff rehearsal](../../tools/hive-qa/HANDOFF.md) distinguishes CLI evidence from observed host behavior.

`run` leaves a started fixture available. `stop` requires Hive's PID-verified exit. Each command writes private evidence under `evidence/`, with original CLI stdout, stderr and exit status and the nonsecret invocation details. Keep this directory private and inspect or redact the files before sharing them. After a verified stop, `clean` removes the selected sandbox's generated work and runtime data and retains its executables, `.env` and evidence. Incomplete initialization, boot changes with an active launch, unverifiable runtimes and pending writes preserve local state for inspection. Rerun with a new name if the previous fixture needs investigation.

## Run independent local CLI QA

Use a new private directory on WSL ext4 for the workspaces base. The [local QA
entry point](../../tools/hive-qa/hive-qa.ts) uses the Node and dependency setup
above, Git, and the verified Linux executables from the
[installation procedure](#install-from-a-reviewed-revision).
It does not start an agent or require a model. An ordinary WSL terminal and a
noninteractive WSL process run the same commands.

Create `$base/config.yml` mode 0600 with the exact approved executables and
hashes. Relative tool paths are relative to the configuration file. The
default config path is `~/.config/hive-qa/config.yml`. An explicit
`--config /absolute/path.yml` selects that one file. Use
`sha256sum "$hive" "$dolt"` to check the installed executables.

```yaml
tools:
  hive: "/path/to/installed/bin/hive"
  hive_sha256: "<64 hex digits>"
  hive_source_sha: "<40 hex digits>"
  dolt: "/path/to/dolt/bin/dolt"
  dolt_sha256: "<64 hex digits>"

qa:
  suite: "regression"

results:
  capacity_mib: 1024
  private_raw_retention_days: 7
  shareable_copy_retention_days: 30
```

Use integer MiB and days for the result limits. Omitted policy keys use the
shown defaults. The loader rejects duplicate or unknown keys and invalid
types or units before starting a run. Use a separate results root when
switching from a TOML configuration file to YAML.
If an earlier run used a TOML configuration file, use its original checkout,
configuration, result root, and installed tool paths and digests.

```sh
base=/absolute/path/to/new/qa-base
qa=/absolute/path/to/hive-system/tools/hive-qa/hive-qa.ts
node --experimental-ffi "$qa" list
node --experimental-ffi "$qa" --workspaces-root "$base" --config "$base/config.yml" \
  run --suite regression --synthetic-writes </dev/null
node --experimental-ffi "$qa" --workspaces-root "$base" --config "$base/config.yml" report --history
node --experimental-ffi "$qa" --workspaces-root "$base" --config "$base/config.yml" report "$run_id"
```

The opt-in synthetic decisions apply only to the runner's own registered
fixture. They use Hive's normal request binding and never authorize an
operator's or agent's work in a real workspace. Omit `--synthetic-writes`
to keep approval-requiring cases blocked. Use `--case ID[:VARIANT]` to
select individual [catalog cases](../../tools/hive-qa/src/cases/catalog.yml).
The catalog selects registered actions and accepts no arbitrary commands.

The runner reserves every A/B slot before starting a fixture. It records and
holds ownership through all cases and normal cleanup or reconciliation.
The runner checks capacity for the entire reservation batch before publishing
any slot. If publication is interrupted, `reconcile RUN` releases that run's
slots when the durable reservation record proves fixture execution never began.
Run admission publishes the budget, plan, and original owner together. An
interrupted admission that never publishes still counts its staging files as
used bytes and holds no active reservation. For an admitted run that stopped
before slot publication, reconciliation also verifies that the original owner
has stopped before releasing the budget.
Default slots are per-run and removed after verified stop. To retain named
fixtures, supply `--slot a=local-a --slot b=local-b` for the selected targets.
Use `clean local-a` only after the run has released its reservation. Named
fixtures stay in the state verified at the end of each run. Use fresh slots
for write cases that depend on initial record revisions. Do not run the
manual sandbox driver against managed names. The lock coordinates supported
commands on this WSL host. Processes under the same Linux UID can still
access fixture files.

Results stay private at `<base>/hive-qa-results/runs/<run-id>/`, separately
from the fixture roots. Use `status RUN` or `report RUN --case ID` for a
verdict and step paths, and `report --compare RUN1 RUN2` for a comparison.
The fixed plan and original raw files are the source of truth. View commands
do not update disk indexes. Logs exclude reader credentials from the
recorded environment. Keep raw files private. `evidence share RUN --evidence ID`
publishes a local redacted summary identified by its source evidence ID.

A crashed runner leaves the original reservations in place. Run
`reconcile RUN` from the ordinary WSL environment that can see the selected
runtime. It verifies the same generation and request. A verified receipt
does not change a previous interruption or missing exit status. If the
installed CLI cannot prove the result, preserve the fixture and evidence.

For an interrupted Task creation, QA checks whether the original approval
window covers `invocation.json`'s `started` value, a local timestamp recorded
before spawning Hive. Hive evaluates approval at its own observation times
during the write. Receipt verification confirms the exact request's committed
result and checks that the stored approval was valid when the receipt was
created. If cleanup removed the original approval file, QA can resume from
corroborated prior reconciliation evidence.

Fixture removal records the verified stop and exact directory identity
before moving the directory to a private cleanup path. A directory descriptor
pins that inode throughout recursive cleanup. A user extended attribute also
binds the generation across restarts so a reused inode number is insufficient.
Reconciliation uses the intent and original parent identities to finish cleanup
or recognize that the original directory is already absent. A replacement keeps the
reservation unresolved until the original directory can be verified.
The empty root inode is retained under `.hive-qa-cleanup` outside the sandbox
collection because Linux removes a directory name rather than a pinned inode.
Once the earlier run has released its reservations, the allocator can claim
that exact empty inode for a new generation. Serial runs reuse the holder
instead of accumulating directories. Concurrent and retained fixtures can
require more inodes. Unresolved claims and holders from earlier runner
versions stay outside automatic reuse.
An older pending cleanup first records a durable binding of the original
intent, parent identities and generation. On resumption the binding file
and its exact parent are synchronized before contents can be deleted.
A missing marker, unverifiable directory or synchronization failure preserves
the fixture and reservation.
To reproduce an original case in newly generated fixtures, use
`run --from RUN --case ID[:VARIANT]` with the same catalog and installation.
`run --from RUN --failed` selects only completed product failures.
The runner checks the original catalog bytes, fixture inputs, and installed
tool identities. The current runner can report runs made with the TOML
catalog if they used a YAML configuration. To reproduce one, invoke the QA
CLI from the original checkout with its configuration, result root, and
installed tools.

Synthetic approvals apply to one invocation. Pass `--synthetic-writes` again
when reproducing an approval-dependent case, even if the original run used it.
Without the flag, the follow-up reports that case as `blocked`.

To reproduce failed cases from the original run with synthetic approvals, use
its run ID as `run_id`.

```sh
node --experimental-ffi "$qa" --workspaces-root "$base" --config "$base/config.yml" \
  run --from "$run_id" --failed --synthetic-writes </dev/null
```

Summaries link the origin and follow-up runs and show prior attempt verdicts
without counting the same case twice.

Result capacity counts logical bytes of raw files, metadata, staging and
shared copies. Run reservations and a standing deletion reserve also reduce
admission capacity. Before spawning a command, the runner reserves space for
its exit and evidence records. Case verdicts reserve space before the case
runs. These records and step output leave the run's final verdict, release,
and cleanup budgets available. If the next command cannot reserve its records
or its output exceeds the cap, the run records the interruption and keeps its
slots until reconciliation verifies cleanup. A lower cap applies when all
commitments fit. Existing expiry dates stay fixed. `evidence prune --preview`
lists expired and protected files. To remove an eligible original or copy, use
`evidence prune --apply --evidence ID`. Each deletion requires a durable
intent, reserved confirmation space and matching file identity. Use
`evidence reconcile` to inspect an interrupted deletion. An absent file
without committed deletion evidence is unresolved. Existing manual sandbox
logs are outside this retention policy.

In a report, `present` means the capture was recorded as complete and
the original file is still present. The report displays the recorded digest.
Publishing a new shared copy or applying a prune verifies the current
original against that digest before using or removing it.

For acceptance, use separate new directories under a disposable WSL ext4
base with the same tool configuration. Run the lifecycle test from an
ordinary Ubuntu terminal to exercise both terminal and stdin-closed calls.

```sh
mkdir "$base/lifecycle" "$base/reuse" "$base/storage" "$base/manual"
node --experimental-ffi tools/hive-qa/tests/hive-qa-lifecycle.ts --base "$base/lifecycle" --config "$base/config.yml"
node --experimental-ffi tools/hive-qa/tests/hive-qa-reuse.ts --base "$base/reuse" --config "$base/config.yml"
HIVE_QA_TEST_BASE="$base/storage" node --experimental-ffi --test tools/hive-qa/tests/hive-qa-storage.ts
node --experimental-ffi tools/hive-qa/tests/hive-wsl-qa.ts --base "$base/manual" --config "$base/config.yml"
```

To verify interruption during A/B reservation publication, use a separate
fresh base and set `capacity_mib: 1` under `results` in its tool configuration.

```sh
mkdir -m 700 "$base/reservations"
node --experimental-ffi tools/hive-qa/tests/hive-qa-reservations.ts --base "$base/reservations" --config "$base/small.yml" </dev/null
```

The reuse test recreates the exact legacy cleanup record layout from commit
`f4e96807b75d418b505d826e8b53c3ea37269f9e` using synthetic installed Hive data.
Existing evidence remains in its original format. Reproducing a historical run
requires the frozen adapters recorded by that run.
