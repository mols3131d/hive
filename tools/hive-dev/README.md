# hive-dev

Run a trusted local Hive build across projects. The launcher sets `HIVE_DEV=1` only for Hive, which uses separate `hive-dev/` directories under the same XDG bases. Keep `HIVE_DEV` unset in your shell.

## Check the launcher and build

For a fresh environment use the launcher and Hive build from this checkout
(`hive-dev/2`). A previous `hive-dev/v2/` installation requires its original
launcher and build (`hive-dev/1`). Preserve the original executable path,
including any selected Cargo build. A rebuild at that path can replace the
binary behind the selection link. Each launcher rejects the other protocol.

Installation and selection check the development XDG directories for old
state. A refusal leaves the existing selection intact. If old state appears
after a new launch, use the matching new launcher with
`hive-dev --json workspace stop --workspace /absolute/root` and follow the
[mixed layout procedure](../../docs/architecture/dolt-workspace-contract.md#existing-installations-and-mixed-layouts).

## Install or refresh for other projects

On Linux or Ubuntu WSL2, use a reviewed Hive checkout after
[development setup](../../docs/DEVELOPMENT.md#getting-started). The launcher
requires `/usr/bin/python3` 3.10+, procfs and hard links under `~/.local`.
Run the same command after changing code or switching checkouts.

```sh
mise run install:dev
```

Check the reported checkout, launcher, selection link, executable and version.
Always invoke the **launcher**. Running the selected executable directly
skips the launcher's development environment and credential cleanup.

Cargo uses the workspace lockfile and builds in `target/install-dev/`.
The task keeps a private copy of each distinct build under
`~/.local/lib/hive-dev/<sha256>/hive-dev`. Cleaning the checkout leaves that
copy available. The task leaves ordinary `hive`, PATH, shell files and
workspace records alone. Workspace creation, import and project attachment
are separate choices.

From another checkout with the same HOME and XDG environment, check the
current selection. The absolute launcher path works even when
`~/.local/bin` is missing from PATH.

```sh
config=${XDG_CONFIG_HOME:-$HOME/.config}
case $config in /*) ;; *) config="$HOME/.config" ;; esac
readlink "$config/hive-dev/selected"
"$HOME/.local/bin/hive-dev" --version
```

For the short commands below, check `command -v hive-dev`. If needed, append
`~/.local/bin` with `export PATH="$PATH:$HOME/.local/bin"` to preserve regular
Hive priority. Use the absolute path if another command wins.

### Recovery and manual selection

Retry `mise run install:dev` after an interruption. It can repair a missing
launcher or alias when its peer matches the reviewed launcher. A build or
capability failure preserves the previous selection. If a different launcher,
user file or damaged copy blocks installation, inspect the reported path
and preserve it before resolving the conflict. Follow the mixed layout
procedure above for old state. Forced termination can leave an unused
`~/.local/.install-hive-dev-*` directory.

To switch to an existing trusted executable, use `hive-dev --select PATH`.
Keep that file available. Selection and each run require `dev capability`
to return `hive-dev/2`. Retain older copies needed by active workspaces or
other selections. The installer never prunes them.

## Initialize or import a workspace

Follow the [Linux prerequisites](../../docs/guides/wsl2.md#prepare-the-linux-tools) and set `dolt` to the absolute path of the pinned executable. Doctor, init and import find Dolt and Git on absolute PATH entries. Keep development data outside checkouts.

```sh
umask 077
: "${dolt:?Set the absolute path to Dolt}"
export PATH="${dolt%/*}:$PATH"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
case $data in /*) ;; *) data="$HOME/.local/share" ;; esac
mkdir -p "$data/hive-dev"
```

Choose **one** option. Both register a fresh development workspace.
Keep the `drafts/` and `v2/` subtrees reserved.

### Start empty

```sh
workspace="$data/hive-dev/trial"
mkdir "$workspace"
hive-dev workspace doctor --target "$workspace"
hive-dev workspace init --target "$workspace" --register-runtime
```

### Import a backup

Only this command imports a [verified regular Hive backup](../../docs/guides/cli-verification.md#create-a-local-workspace-backup). Use a format-1 backup without private conversation data and choose a new target.

```sh
backup=/absolute/path/to/verified-backup
workspace="$data/hive-dev/imported"
hive-dev dev import --source "$backup" --target "$workspace"
```

## Connect projects

Verify the workspace UUID and start on a free port. Registered commands use their own credentials. The launcher removes inherited `HIVE_DOLT_USER` and `HIVE_DOLT_PASSWORD`.

```sh
hive-dev --json workspace status --workspace "$workspace"
hive-dev --json workspace start --workspace "$workspace" --dolt-bin "$dolt" --port 33308
```

Set `hive="$HOME/.local/bin/hive-dev"` and `ws="$workspace"` to [create or reuse an Area and Project](../../docs/guides/getting-started.md#create-or-reuse-the-scope). Return here before binding. For fresh records, set `area_id` and `project_id` from the confirmed `data.result.area_id` and `data.result.project_id`. New Projects have no shared slug.

Edit `hive-dev/scope-bindings.yml` beside `selected` under absolute `XDG_CONFIG_HOME` or `$HOME/.config`. Add your workspace UUID and canonical root, preserving existing entries.

```yaml
version: 1
workspaces:
  - alias: trial
    workspace_id: 01900000-0000-7000-8000-000000000001
    root: /home/example/.local/share/hive-dev/trial
```

From **each project root**, use the verified IDs. `--workspace-slug` saves the attachment outside the checkout. Verify the scope before writing.

```sh
hive-dev config setup --work-root "$PWD" --workspace-slug trial \
  --area "$area_id" --project "$project_id"
hive-dev --json config show --scope work-root --verify-runtime
hive-dev task ready
```

## Optional project alias

From the attached project root, run a command, shell or agent with `hive-dev --project-exec COMMAND [ARGS...]`.

```sh
hive-dev --project-exec hive task ready
hive-dev --project-exec bash --noprofile --norc
```

Inside the session, check that `command -v hive` points to `~/.local/lib/hive-dev/alias/hive`. The alias requires the session marker and the same attached work root, including any explicit `--work-root`. Subdirectories inherit it until a nested attachment or Git checkout. Exit the shell to return to regular Hive.

Keep the alias directory off your usual PATH. Use `hive-dev` directly if the host overrides command resolution.

## Stop the workspace

```sh
hive-dev workspace stop --workspace "$workspace"
```
