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

## Install once and select a build

On Linux or Ubuntu WSL2, the launcher requires `/usr/bin/python3` 3.10+, procfs and hard links under `~/.local`. Run from a reviewed Hive checkout.

```sh
cargo build --locked -p hive
"$PWD/tools/hive-dev/hive-dev" --install
"$HOME/.local/bin/hive-dev" --select "$PWD/target/debug/hive"
"$HOME/.local/bin/hive-dev" --version
```

If needed, append `~/.local/bin` with `export PATH="$PATH:$HOME/.local/bin"` to preserve regular Hive priority. Check `command -v hive-dev` or use the absolute path above.

Repeat `hive-dev --select PATH` to switch builds. Selection and each run execute `dev capability` and require a successful `hive-dev/2` response. Keep the selected executable available.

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

Only this command imports a [verified regular Hive backup](../../docs/guides/cli-verification.md#create-a-local-workspace-backup). Choose a new target. Conversations are omitted.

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
hive-dev issue ready
```

## Optional project alias

From the attached project root, run a command, shell or agent with `hive-dev --project-exec COMMAND [ARGS...]`.

```sh
hive-dev --project-exec hive issue ready
hive-dev --project-exec bash --noprofile --norc
```

Inside the session, check that `command -v hive` points to `~/.local/lib/hive-dev/alias/hive`. The alias requires the session marker and the same attached work root, including any explicit `--work-root`. Subdirectories inherit it until a nested attachment or Git checkout. Exit the shell to return to regular Hive.

Keep the alias directory off your usual PATH. Use `hive-dev` directly if the host overrides command resolution.

## Stop the workspace

```sh
hive-dev workspace stop --workspace "$workspace"
```
