---
description: "Use when running or maintaining the installed Hive CLI's named WSL2 fixtures and local QA suites."
---

# Hive QA

Use [`hive-wsl-qa.ts`](hive-wsl-qa.ts) for a named WSL2 fixture and
[`hive-qa.ts`](hive-qa.ts) for catalog-driven regression, reports, and
reconciliation. The [WSL2 guide](../../docs/guides/wsl2.md#run-independent-local-cli-qa)
covers verified tools, private fixture directories, and the installed CLI tests.
The managed CLI reads `~/.config/hive-qa/config.yml` by default or the YAML
file supplied with `--config`. Suites and cases are defined in
[`catalog.yml`](src/cases/catalog.yml). If a run used the former TOML catalog,
use its original checkout, configuration, and installed tools to reproduce it.
Use the original checkout to read runs made with a TOML configuration file.

The sandbox uses regular Hive with its own XDG directories. Its runtime
records live in `$XDG_STATE_HOME/hive/workspaces/<workspace_id>/`. For a
sandbox created with the older `hive/v2/` layout, use the original QA
checkout and its pinned tools to stop or reconcile it. If both layouts are
present, preserve the sandbox and follow the
[workspace recovery contract](../../docs/architecture/dolt-workspace-contract.md#existing-installations-and-mixed-layouts).
Start a fresh sandbox for the new layout.

Both entry points use the repository's root npm dependencies and Node.js
26.1.0 or later with `--experimental-ffi`. Run the help commands from the
repository root:

```sh
npm ci --ignore-scripts
node --experimental-ffi tools/hive-qa/hive-qa.ts --help
node --experimental-ffi tools/hive-qa/hive-wsl-qa.ts --help
npm run test:hive-qa
```

Follow the [handoff rehearsal](HANDOFF.md) for a CLI-only exercise and the
separate Codex observations.

## Start a change

Read the [WSL2 QA contract](../../docs/guides/wsl2.md#run-independent-local-cli-qa)
and the rows that match the planned source and test paths before editing.
Apply the common repository instructions as well. Resolve shared contracts in
their owning component. Use explicit links in the work brief when the
development environment does not load scoped instructions.

For tool configuration, follow `--config` in the [managed CLI](hive-qa.ts)
to `config` and `toolPaths` in the [configuration module](src/config/config.ts).
They validate the YAML sections and resolve tool paths relative to the selected
file. The CLI passes the validated policy and a policy reader to the result
store. Follow `verifyTools` in the [execution fixture](src/execution/fixture.ts)
for the executable and digest checks before a run.

| Change                                           | Read before editing                                                                                                                                                                                                                                                                                                                                                  | Verify                                                                                                                                              |
| ------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| Case in `src/cases/`                             | [Catalog](src/cases/catalog.yml) and [target calls and assertions](src/cases/cases.ts). An existing target call keeps the change in cases. Use synthetic inputs.                                                                                                                                                                                                     | `list --suite smoke` and `run --case ID[:VARIANT]` with stdin closed and verified Hive.                                                             |
| Report in `src/reporting/`                       | [Read model](src/results/read-run.ts) and [presentation](src/reporting/report.ts). The report consumes a snapshot supplied by the CLI.                                                                                                                                                                                                                               | [Report observations](src/reporting/report.test.ts).                                                                                                |
| Run selection or reproduction                    | [Plan](src/execution/plan.ts) selects cases, slots, and frozen inputs before [execution](src/execution/run.ts) publishes the manifest and reserves slots.                                                                                                                                                                                                            | Run a read-only case and reproduce it with `run --from RUN --case ID`. Check that invalid plans leave no run or reservation.                        |
| Reservation or recovery in `src/execution/`      | [Execution order](src/execution/run.ts), [whole-slot publication](src/execution/reservations.ts), [write recovery](src/execution/recover-writes.ts), and the [write boundary](#write-boundary). Read [cleanup](src/execution/cleanup.ts) and [reuse](src/execution/reuse.ts) when same-generation handling changes.                                                  | [Reservation races](tests/hive-qa-reservations.ts), [lifecycle](tests/hive-qa-lifecycle.ts), and [reuse](tests/hive-qa-reuse.ts).                   |
| Environment in `src/sandbox/` or `src/platform/` | [Owned sandbox](src/sandbox/sandbox.ts), [fixture construction](src/sandbox/prepare-fixture.ts), [runtime bootstrap](src/platform/runtime.ts), and [descriptor operations](src/platform/directory.ts). Preserve help before FFI loading.                                                                                                                             | [Runtime tests](tests/hive-qa-runtime.test.ts), [named sandbox harness](tests/hive-wsl-qa.ts), and a managed `run --suite smoke` with stdin closed. |
| Manual Hive calls                                | [Manual CLI](hive-wsl-qa.ts) and its [Hive adapter](src/sandbox/manual-hive.ts). The sandbox still supplies the scoped child environment and records the command.                                                                                                                                                                                                    | [Import boundaries](tests/hive-qa-boundaries.test.ts) and the [named sandbox harness](tests/hive-wsl-qa.ts) with stdin closed.                      |
| Results or evidence in `src/results/`            | [Capacity and retention](src/results/store.ts), [raw and shareable records](src/results/record.ts), [read model](src/results/read-run.ts), and the [write boundary](#write-boundary).                                                                                                                                                                                | [Storage harness](tests/hive-qa-storage.ts) and [lifecycle](tests/hive-qa-lifecycle.ts).                                                            |
| Shared seed or either consumer                   | [Workspace scope SQL](../../tests/fixtures/workspace-scope.sql), [fixture construction](src/sandbox/prepare-fixture.ts), and [Rust portable scope](../../packages/hive/tests/workspace_init/portable_scope.rs). Keep the common placeholders and fixture hash aligned. The [managed SQL](src/execution/qa-synthetic-scope.sql) supplies the extra synthetic records. | Installed CLI lifecycle and [Rust portable-scope checks](../../docs/guides/wsl2.md#verify-portable-work-scope-on-disposable-workspaces).            |

Sandbox owns preparation phase changes and the checked port retry selected by
the managed fixture. New managed runs hash the sandbox and fixture construction
modules in that order for the adapter fingerprint. Task recovery requires the
exact original agent invocation. The `cli.task.replay` case creates a Task with
`hivetask-rpi-lite` and checks its saved schema. Use the original checkout, configuration and
installed tools to reproduce or reconcile runs with an earlier fingerprint or
command format.

The [boundary test](tests/hive-qa-boundaries.test.ts) defines allowed imports and
checks value cycles. Run it or the report test directly with `node --test`,
or use `npm run test:hive-qa` for both and the runtime and storage tests.
Take new fixture roots for separate WSL runs and keep the original evidence.
For changes in `tests/`, apply the row for the tested component as well as any
shared write requirements. A standalone Rust change needs the QA seed context
only when it changes the common seed or its consumer contract.

## Write boundary

When editing [run](src/execution/run.ts),
[write recovery](src/execution/recover-writes.ts),
[reservations](src/execution/reservations.ts), [cleanup](src/execution/cleanup.ts),
[reuse](src/execution/reuse.ts), [store](src/results/store.ts), or
[record](src/results/record.ts), apply this section together with the matching
row above. Use both storage and the affected WSL harness when changing their
shared contract.

The whole run is admitted before fixture writes. Acquire sorted slot locks
before the result-store lock, publish the complete reservation batch against
the held budget, and make the execution phase durable before starting a
fixture. Stage and account for bytes before publication. Keep exit, recovery,
and standing deletion capacity available. Release reservations after confirmed
cleanup or proven non-execution. Preserve the original evidence and reservation
when the owner, receipt, inode, or generation cannot be verified. The
[WSL2 QA contract](../../docs/guides/wsl2.md#run-independent-local-cli-qa)
defines the user-visible results and retention behavior.

## Inspect a named invocation

To request Hive diagnostics for one manual call, put `--diagnostics` immediately
after `hive`. The [named sandbox](../../docs/guides/wsl2.md#run-a-named-qa-sandbox)
supplies `--agent` and the fixture connection for this read.

```sh
node --experimental-ffi "$qa" --workspaces-root "$base" --sandbox first-brief \
  hive --diagnostics project show
```

Only that agent process receives `HIVE_DIAGNOSTICS=1`. Its private evidence
directory keeps the original stdout, stderr and exit status. Inspect
`diagnostics.json` for the single recognized v1 event and its one-based
stderr line number. After parsing, `caller` is `agent` for bridge calls and
`operator` for direct operator calls. Multiple matches are marked ambiguous.
The summary omits free text, unknown categories, incomplete lines and lines over 4096
bytes including the newline. An older binary or an interrupted process can
leave no recognized events. Always check the original exit and response. A response
write failure can mask the command outcome. Reconcile uncertain writes
before retrying. The managed runner and other named commands are unchanged.

Add `--expect-diagnostics` to the [named acceptance test](tests/hive-wsl-qa.ts)
when verifying a diagnostic-capable installation. It compares a successful
read and a missing Area lookup in both modes and requires recognized events
in the enabled runs. Omit the flag for compatibility testing with older binaries.
The managed `cli.write.denied` case separately checks that agents cannot
list workspace-wide labels or override a denied Task approval.
