---
description: "Install the Hive CLI from a GitHub branch or commit into your Ubuntu WSL2 user's Cargo bin directory."
---

# Install the Hive CLI on Ubuntu WSL2

Hive is unreleased and available only for Hive developer dogfooding. Install the CLI directly from GitHub when you want `hive` on your Ubuntu user's PATH across projects. For isolated QA with a reviewed checkout, use the [WSL2 runbook](wsl2.md#install-from-a-reviewed-revision).

Use this layout only for fresh installations. If you have a previous
`hive/v2/` or `hive-dev/v2/` installation, keep its executable and
environment intact. Avoid replacing it with Cargo or `hive upgrade`.
See [existing installations and mixed layouts](../architecture/dolt-workspace-contract.md#existing-installations-and-mixed-layouts)
before installing or stopping a server during a layout conflict.

## Prepare Ubuntu

Run these steps inside your Ubuntu WSL2 shell. In Windows, `wsl --list --verbose` shows whether your Ubuntu distro is using WSL version 2. In Ubuntu, install Git, a native C compiler and linker, and TLS root certificates through your distro package manager. If you administer the distro, run:

```bash
sudo apt update
sudo apt install build-essential git ca-certificates
```

Install Linux Rustup in Ubuntu if needed, then use Hive's pinned toolchain. Cargo needs network access to GitHub and the Rust dependency registry. The toolchain for a different branch can be checked in that branch's `rust-toolchain.toml`. [Rustup installation](https://rust-lang.org/tools/install/) · [Hive toolchain pin](../../rust-toolchain.toml)

```bash
rustup toolchain install 1.100.0 --profile minimal
cargo +1.100.0 --version
```

## Install from GitHub

Run Cargo as your normal Ubuntu user. With standard Cargo settings it installs the `hive` package's executable at `$HOME/.cargo/bin/hive`. This is a per-user installation inside your WSL distro. It can be used from any directory in that user's shell and has no system-wide or Windows installation step.

Install from GitHub's default branch, currently `main`:

```bash
cargo +1.100.0 install --locked --git https://github.com/mols3131d/hive-system.git hive
```

To select a different GitHub branch, replace `BRANCH_NAME` with its exact name:

```bash
cargo +1.100.0 install --locked --git https://github.com/mols3131d/hive-system.git --branch BRANCH_NAME hive
```

Both commands target the same `hive` executable. `--locked` uses the selected commit's `Cargo.lock` for dependency resolution. A branch tip can advance independently of the dependency lockfile.

## Record the install root and verify the executable

Cargo reports the absolute executable path when it installs Hive. Save that path and its install root, the directory above `bin`, for future verification or removal. For example, if Cargo reports `/home/alex/.cargo/bin/hive`, save `/home/alex/.cargo` as the root. Cargo selects the first configured root in this order: `--root`, `CARGO_INSTALL_ROOT`, `install.root` in Cargo config, `CARGO_HOME`, then `$HOME/.cargo`. Use the path from the installation output even if your current Cargo settings differ. [Cargo install](https://doc.rust-lang.org/cargo/commands/cargo-install.html)

Replace the example below with the absolute root you recorded:

```bash
install_root=/absolute/path/to/hive-install
export PATH="$install_root/bin:$PATH"
command -v hive
hive --version
cargo +1.100.0 install --list --root "$install_root"
```

Confirm that `command -v hive` prints `$install_root/bin/hive`. Save the PATH line in your shell's startup file if needed. On `main`, the current version is `hive 0.0.1-dev`. Multiple commits can report that version.

Cargo's install output and package listing identify the Git source with a short commit ID. To record the full SHA, read the `hive` entry in the selected root's install metadata:

```bash
grep -F '"hive ' "$install_root/.crates.toml"
```

Compare the SHA to the GitHub commit you intended to install. To select an exact reviewed commit available from GitHub, use its full SHA with `--rev` in place of branch selection:

```bash
cargo +1.100.0 install --locked --git https://github.com/mols3131d/hive-system.git --rev FULL_COMMIT_SHA hive
```

A later run of the branch command can replace the installed binary when Cargo resolves a new source commit, even if the package version is unchanged. Cargo can skip reinstalling when it resolves the same commit and the install settings match. Check the recorded SHA after each run. Use `--force` only if you intend to force Cargo to reinstall and overwrite the existing executable.

If the installed CLI includes the upgrade command, see [Upgrade a Cargo Git branch installation](wsl2.md#upgrade-a-cargo-git-branch-installation) for the operator procedure.

To use the CLI with an authorized workspace and its required runtime tools, follow [Get started with Hive](getting-started.md).

## Remove a Cargo-managed installation

Set `install_root` to the absolute path you recorded, whether you installed to Cargo's default or a custom root. Run this as the Ubuntu user who installed Hive:

```bash
install_root=/absolute/path/to/hive-install
hive="$install_root/bin/hive"
cargo +1.100.0 install --list --root "$install_root"
test -x "$hive" && "$hive" --version
```

Continue only if the listing shows the intended `hive` package and Git source, lists the `hive` executable, and the absolute binary path runs successfully. Explicitly selecting the root avoids selecting a different installation through current environment or project-local Cargo settings.

### Stop a running owned runtime

Use the same Unix user, `HOME`, and XDG environment as the original start, including `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, and `XDG_RUNTIME_DIR`. If the original shell closed, recreate its environment from the launch settings before running these commands. Restore variables to their original values and leave originally unset variables unset. The [interrupted-shell runbook](wsl2.md#stop-after-an-interrupted-shell) shows how to reopen a shell for an isolated run. Use your original paths and the verified `hive` binary from above.

Replace the workspace example with the real absolute path used to start the runtime. First check the workspace and its process identity:

```bash
workspace=/absolute/path/to/hive-workspace
"$hive" --json workspace status --workspace "$workspace"
```

For a running runtime, confirm the intended workspace and `runtime.process: pid_start_verified`, then stop it:

```bash
"$hive" --json workspace stop --workspace "$workspace"
```

Require a successful stop with `data.process_exit: pidfd_verified` before uninstalling. Repeat for each owned runtime you have running. If you cannot identify or stop a runtime, keep the CLI available and follow the [runtime recovery procedure](../architecture/dolt-workspace-contract.md#workspace-start-stop-and-recovery).

### Remove the verified executable

From the same shell with `install_root` set, remove the package from that exact root:

```bash
cargo +1.100.0 uninstall --root "$install_root" hive
test ! -e "$install_root/bin/hive"
cargo +1.100.0 install --list --root "$install_root"
```

The executable should be absent and the selected root should no longer list Hive. If `command -v hive` still prints a path, your shell may be finding another installation. Cargo removes the managed executable and its install entry. Hive workspaces, local settings, and backups have their own lifecycles and remain on disk.
