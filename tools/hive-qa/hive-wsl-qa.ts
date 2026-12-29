#!/usr/bin/env node
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { message, QAError, runCli } from "./src/platform/runtime.ts";

const help = `Usage: node tools/hive-qa/hive-wsl-qa.ts [--workspaces-root PATH] --sandbox SLUG <command>

  run [--source-sha SHA --hive-bin PATH --dolt-bin PATH]
  status
  stop
  clean
  hive [--diagnostics] <Hive fixture command>

The hive command supplies --agent and the selected fixture connection.

Requires an FFI-enabled Node.js build (26.1.0 or newer).
Run with node --experimental-ffi on 64-bit Ubuntu WSL2.`;

async function main(argv: string[]): Promise<number> {
  const { platform, readSettings, Sandbox, slug, writeJson } = await import(
    "./src/sandbox/sandbox.ts"
  );
  const { acquireLock, info, names, privateDir } = await import(
    "./src/platform/files.ts"
  );
  const commandIndex = argv.findIndex(
    (value, index) =>
      ["run", "status", "stop", "clean", "hive"].includes(value) &&
      !["--workspaces-root", "--sandbox"].includes(argv[index - 1]),
  );
  const command = argv[commandIndex];
  if (commandIndex < 0)
    throw new QAError("Select run, status, stop, clean or hive. See --help.");
  const { values } = parseArgs({
    args: argv.slice(0, commandIndex),
    options: {
      "workspaces-root": { type: "string" },
      sandbox: { type: "string" },
    },
  });
  const args = argv.slice(commandIndex + 1);
  const base =
    values["workspaces-root"] ??
    process.env.HIVE_QA_WORKSPACES_ROOT ??
    join(homedir(), "workspaces");
  const name = slug(values.sandbox);
  const install =
    command === "run"
      ? parseArgs({
          args,
          options: {
            "source-sha": { type: "string" },
            "hive-bin": { type: "string" },
            "dolt-bin": { type: "string" },
          },
        }).values
      : {};
  if (!["run", "hive"].includes(command) && args.length)
    throw new QAError(`Unexpected option for ${command}.`);
  const diagnostics = command === "hive" && args[0] === "--diagnostics";
  if (diagnostics) args.shift();
  if (command === "hive" && args[0]?.startsWith("-"))
    throw new QAError(
      "Expected a Hive fixture command after hive [--diagnostics].",
    );
  process.umask(0o077);
  platform(base);
  const parent = privateDir(join(base, "hive-qa-sandboxes"), command === "run");
  const root = privateDir(join(parent, name), command === "run");
  if (info(join(root, ".managed-qa.json"))) {
    throw new QAError(
      "This slot is managed by hive-qa.ts. Use its reservation-aware commands.",
    );
  }
  const unlock = acquireLock(join(root, ".hive-qa.lock"), true, false);
  try {
    const marker = join(root, ".hive-qa.json");
    const exists = info(marker);
    if (
      !exists &&
      (command !== "run" ||
        names(root).some((entry) => ![".hive-qa.lock", ".env"].includes(entry)))
    ) {
      throw new QAError("Refusing to adopt a nonempty or unmanaged sandbox.");
    }
    const sandbox = new Sandbox(root, name, command);
    const log = sandbox.log;
    if (!log)
      throw new QAError("The sandbox has no command evidence directory.");
    try {
      if (!exists) writeJson(marker, { ...sandbox.origin, phase: "empty" });
      let result: unknown;
      const phase = sandbox.meta.phase;
      if (command === "run") {
        const settings = readSettings(join(root, ".env"));
        const work = settings.HIVE_QA_WORK ?? "sample";
        if (phase === "empty")
          await sandbox.prepare(
            {
              sourceSha: install["source-sha"],
              hiveBin: install["hive-bin"],
              doltBin: install["dolt-bin"],
            },
            work,
          );
        else if (phase !== "stopped" || work !== sandbox.meta.work) {
          throw new QAError(
            "Run requires a stopped fixture with its original work slug. Inspect status first.",
          );
        } else if (Object.keys(install).length) {
          throw new QAError(
            "This fixture already pins its tools. Omit the initial installation arguments.",
          );
        }
        sandbox.validatePaths();
        result = await sandbox.start(settings.HIVE_QA_PORT);
      } else {
        if (["empty", "initializing", "cleaning"].includes(phase)) {
          throw new QAError(
            `Sandbox phase is ${phase}; preserving files for inspection.`,
          );
        }
        sandbox.validatePaths();
        if (command === "status") result = await sandbox.status();
        else if (command === "stop") result = await sandbox.stop();
        else if (command === "clean" && phase === "stopped")
          result = await sandbox.clean();
        else if (command === "hive" && phase === "running") {
          const { manualHive } = await import("./src/sandbox/manual-hive.ts");
          const [code, stdout, stderr] = await manualHive(
            sandbox,
            args,
            diagnostics,
          );
          if (diagnostics) {
            try {
              const { diagnosticSummary } = await import(
                "./src/platform/diagnostics.ts"
              );
              const step = String(sandbox.index).padStart(2, "0");
              writeJson(join(log, "diagnostics.json"), {
                stderr: `${step}-agent-hive.stderr`,
                ...diagnosticSummary(stderr),
              });
            } catch {
              // A missing summary must preserve both streams and the Hive exit.
            }
          }
          process.stdout.write(stdout);
          process.stderr.write(stderr);
          return code < 0 ? 128 - code : code;
        } else {
          throw new QAError("Command cannot run in the current fixture phase.");
        }
      }
      console.log(JSON.stringify(result, null, 2));
      writeJson(join(log, "result.json"), result);
      return 0;
    } catch (error) {
      writeJson(join(log, "failure.json"), {
        error: message(error),
        exit: 1,
      });
      throw error;
    }
  } finally {
    unlock();
  }
}

await runCli(help, main);
