# Use a development Hive build

On Linux or Ubuntu WSL2, install the launcher once and select a trusted local
Hive executable. You'll need `/usr/bin/python3` (3.10 or later), procfs and
a Linux filesystem supporting hard links under `~/.local`. Start at the root
of a reviewed Hive checkout.

```sh
cargo build --locked -p hive
"$PWD/tools/hive-dev/hive-dev" --install
"$HOME/.local/bin/hive-dev" --select "$PWD/target/debug/hive"
"$HOME/.local/bin/hive-dev" --version
```

The installer places `hive-dev` in `~/.local/bin` and a private `hive` command
in `~/.local/lib/hive-dev/alias`. It refuses to overwrite either file. Keep
the private directory off your usual PATH. The installer leaves shell
startup files and existing Hive commands untouched.

The examples below use `hive-dev` for brevity. If `~/.local/bin` is missing
from PATH, you can append it for this shell and its children to preserve
the current priority of your regular `hive`.

```sh
export PATH="$PATH:$HOME/.local/bin"
command -v hive-dev
```

If the command resolves to another launcher, use `"$HOME/.local/bin/hive-dev"`
throughout.

Selection runs the executable. Use an explicit path to a build you trust
and keep that build available. Run `hive-dev --select PATH` again to switch
builds. The resolved path is saved as the `hive-dev/selected` symlink under
absolute `XDG_CONFIG_HOME` or `$HOME/.config` for an unset, empty or relative
value. Rebuilding at that path works across projects. Each selection and
each workflow checks that `dev capability` exits successfully with the single
line `hive-dev/1`. A missing or incompatible build stops the command.

## Prepare a separate workspace

Use the same commands and flags as Hive. The launcher sets `HIVE_DEV=1`
for the selected executable, leaving XDG base paths intact. Hive uses
`hive-dev/` alongside `hive/` for settings, data, state and runtime paths,
even when both commands use the same executable. Leave `HIVE_DEV` unset in
your shell. Inherited `HIVE_DOLT_USER` and `HIVE_DOLT_PASSWORD` are removed.
Use registered commands that resolve their own launch credentials.

Keep development data outside all checkouts. Choose a fresh workspace
under `$data/hive-dev/v2/` and an unused loopback port. Follow
the [Linux prerequisites](../../docs/guides/wsl2.md#prepare-the-linux-tools)
and set `dolt` to the absolute path of the pinned Dolt executable.

```sh
umask 077
data="${XDG_DATA_HOME:-$HOME/.local/share}"
case $data in /*) ;; *) data="$HOME/.local/share" ;; esac
mkdir -p "$data/hive-dev/v2"
```

Choose **one** of the following procedures.

### Initialize an empty workspace

```sh
workspace="$data/hive-dev/v2/trial"
mkdir "$workspace"
hive-dev workspace doctor --target "$workspace"
hive-dev workspace init --target "$workspace" --register-runtime
```

### Optional import from regular Hive

Installation, build selection and project setup never import data. To start
from an existing [verified regular Hive backup](../../docs/guides/cli-verification.md#create-a-local-workspace-backup),
skip initialization above. Select the backup directory and a **new** development
target with an existing parent. Keep both private and separate from the source.

```sh
backup=/absolute/path/to/verified-backup
workspace="$data/hive-dev/v2/imported"
hive-dev dev import --source "$backup" --target "$workspace"
```

## Start and connect projects

Check the workspace identity, then start the development runtime. Use the
reported UUID and canonical root for the binding below.

```sh
hive-dev --json workspace status --workspace "$workspace"
hive-dev --json workspace start --workspace "$workspace" --dolt-bin "$dolt" --port 33308
```

[Create or reuse an Area and Project](../../docs/guides/getting-started.md#create-or-reuse-the-scope)
in this workspace using `hive-dev`. In the private `hive-dev/scope-bindings.yml`
beside `selected`, add a local workspace alias. Replace the synthetic values
and preserve any existing entries.

```yaml
version: 1
workspaces:
  - alias: trial
    workspace_id: 01900000-0000-7000-8000-000000000001
    root: /home/example/.local/share/hive-dev/v2/trial
```

From each project root select its own Area and Project by slug or exact ID.
Use `--workspace-slug` to keep the attachment in the development XDG config
directory and leave the checkout untouched. Verify the IDs and scope before
writing records.

```sh
hive-dev config setup --work-root "$PWD" --workspace-slug trial \
  --area team/dogfooding --project data-kit
hive-dev --json config show --scope work-root --verify-runtime
hive-dev issue ready
```

## Opt into the hive name for one project session

From the intended project root, start a command, shell or agent that
inherits PATH and the session environment.

```sh
hive-dev --project-exec hive issue ready
hive-dev --project-exec bash --noprofile --norc
```

In that shell, confirm the private command resolves first. Exit the shell
when you finish the session.

```sh
command -v hive
hive config show --scope work-root
exit
```

The child sees the private `hive` first on PATH. The shim refuses calls
outside the original directory tree, inside a nested Git checkout or
without the session marker. The parent shell keeps its normal `hive`.
A host that resets PATH or uses an absolute Hive path can bypass the shim.
Check command resolution in the host or use `hive-dev` directly. Explicit
paths still matter. Keep all workspace and output arguments pointed at
development locations.

When finished, run `hive-dev workspace stop --workspace "$workspace"`.
To replace the launcher, close the sessions, verify the two installed
command paths above and remove only those files before reinstalling.
Build selection, settings and workspace data persist.

## Launcher tests

Run `/usr/bin/python3 -I tools/hive-dev/test_launcher.py` from the repository
root. The suite uses synthetic homes, script fixtures and a native fixture
compiled with `/usr/bin/cc`. It needs no running Hive or Dolt workspace.
