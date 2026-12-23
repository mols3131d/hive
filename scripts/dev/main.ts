import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { parseArgs } from "node:util";
import { artifacts, build, createBundle, sources } from "./build.ts";
import { lock, request, supervise } from "./control.ts";
import {
  binary,
  checkout,
  digest,
  directory,
  type Environment,
  environment,
} from "./environment.ts";
import { checkBinary, runtime } from "./runtime.ts";
import { checkPort, web } from "./web.ts";

type Action = "start" | "status" | "stop" | "cli";

function port(value?: string) {
  if (value === undefined) return;
  if (!/^\d+$/.test(value) || Number(value) < 1024 || Number(value) > 65535) {
    throw new Error("Use a port from 1024 to 65535.");
  }
  return Number(value);
}

function options(args: string[]) {
  const { values } = parseArgs({
    args,
    options: {
      actor: { type: "string" },
      port: { type: "string" },
      "dolt-port": { type: "string" },
    },
  });
  const actor = values.actor?.trim();
  if (
    actor !== undefined &&
    (!actor || /\p{Cc}/u.test(actor) || Buffer.byteLength(actor) > 255)
  ) {
    throw new Error("Supply a nonempty --actor of up to 255 UTF-8 bytes.");
  }
  const webPort = port(values.port) ?? 4174;
  const doltPort = port(values["dolt-port"]);
  if ((doltPort ?? 33308) === webPort)
    throw new Error("Web and Dolt need different ports.");
  return { actor, webPort, doltPort };
}

function cli({ workspace, env }: Environment, args: string[]) {
  if (
    args.some((arg) =>
      /^--(workspace|work-root|database|port)(=|$)/.test(arg),
    ) ||
    args.some((arg, i) => arg === "workspace" && args[i + 1] !== "status")
  ) {
    throw new Error(
      "dev:cli uses this checkout's workspace. Manage its lifecycle with dev and dev:stop.",
    );
  }
  const child = spawnSync(binary, ["--workspace", workspace, ...args], {
    env,
    stdio: "inherit",
  });
  if (child.error) throw child.error;
  process.exitCode = child.status ?? 1;
}

async function serve(
  context: Environment,
  path: string,
  config: ReturnType<typeof options>,
) {
  using bundle = createBundle();
  const cancel = new AbortController();
  const { signal } = cancel;
  const interrupt = () => cancel.abort();
  for (const event of ["SIGINT", "SIGTERM", "SIGHUP"])
    process.on(event, interrupt);
  const control = await supervise(path, cancel);
  const files = lock(checkout);
  const hive = runtime(context);
  const { actor, webPort, doltPort } = config;
  let browser: ReturnType<typeof web> | undefined;
  let joined: string | undefined;
  try {
    if (!files.acquired)
      throw new Error(
        "Another environment is already using this checkout's build.",
      );
    const dolt = context.selectDolt();
    await checkPort(webPort);
    const version = await build(context, bundle.path, signal);
    signal.throwIfAborted();
    console.error("Opening the development workspace and Dolt…");
    const db = await hive.connect(dolt, doltPort);
    if (db.owned) joined = db.hash;
    signal.throwIfAborted();
    await hive.verify(db);
    const connected = web(context, bundle.path, webPort, actor);
    browser = connected;
    await connected.ready();
    signal.throwIfAborted();

    const summary = [
      `Checkout  ${checkout}`,
      `Hive CLI  ${binary} (sha256 ${version.cli.slice(0, 16)})`,
      `Source    ${version.source.slice(0, 16)} · Web build ${version.web.slice(0, 16)}`,
      `Workspace ${context.workspace} (${db.id})`,
      `Dolt      127.0.0.1:${db.port} (${db.owned ? "owned" : "reused, left running on stop"})`,
      `Hive Web  ${connected.url} (${actor ? "operator writes" : "read only"})`,
      "CLI       mise run dev:cli -- --json area tree",
      "Stop      Ctrl+C or mise run dev:stop",
    ].join("\n");
    control.status = async () => {
      const current = await artifacts(bundle.path);
      if (current.cli !== version.cli || current.web !== version.web) {
        throw new Error(
          "Build files changed. Run mise run dev:stop and restart.",
        );
      }
      await hive.verify(db);
      await connected.verify();
      return {
        summary,
        source: version.source,
        settings: digest(JSON.stringify(config)),
      };
    };
    console.log(summary);
    await Promise.race([
      once(signal, "abort"),
      connected.closed.then(() => {
        throw new Error("Hive Web exited unexpectedly.");
      }),
    ]);
  } catch (error) {
    if (!signal.aborted) throw error;
  } finally {
    try {
      try {
        await browser?.stop();
      } finally {
        if (joined) await hive.stop(joined);
      }
      control.finish();
    } catch (error) {
      control.finish(error);
      console.error(
        `Shutdown incomplete. Preserve ${context.root} for inspection. ${error}`,
      );
      process.exitCode = 1;
    } finally {
      files.close();
    }
  }
}

async function offline(context: Environment, action: Action) {
  const hive = runtime(context);
  if (action === "cli") throw new Error("Start with mise run dev first.");
  if (action === "stop" && hive.owner()) {
    await checkBinary(context);
    await hive.stop();
    console.log("Stopped the surviving development Dolt launch.");
    return;
  }
  if (directory(context.workspace, false)) {
    await checkBinary(context);
    const state = await hive.inspect();
    if (state.running) {
      console.log(
        `Web stopped. Dolt ${hive.owner() ? "owned, run mise run dev:stop" : "not owned, left running"}.`,
      );
      return;
    }
  }
  console.log("Development services stopped.");
}

async function execute(action: Action, args: string[]) {
  const context = environment();
  if (action !== "stop") context.checkLayout();
  if (action !== "start" && action !== "cli" && args.length)
    throw new Error(`dev:${action} takes no arguments.`);
  const config = options(action === "start" ? args : []);
  if (!directory(context.root, action === "start")) {
    if (action === "cli") throw new Error("Start with mise run dev first.");
    console.log("Development services stopped.");
    return;
  }
  const guard = lock(context.root);
  try {
    if (guard.acquired) {
      if (action === "start") return await serve(context, guard.socket, config);
      return await offline(context, action);
    }
    const report = await request(
      guard.socket,
      action === "stop" ? "stop" : "status",
    );
    if (action === "cli") {
      if (!report.source) throw new Error(report.summary);
      return cli(context, args);
    }
    if (
      action === "start" &&
      report.source &&
      report.settings !== digest(JSON.stringify(config))
    ) {
      throw new Error(
        "Already running with different options. Use mise run dev:stop before changing them.",
      );
    }
    console.log(report.summary);
    if (report.source && report.source !== sources()) {
      const message =
        "Sources changed. Run mise run dev:stop and mise run dev to rebuild.";
      if (action === "start") throw new Error(message);
      console.log(message);
    }
  } finally {
    guard.close();
  }
}

export async function main(action: Action, args: string[]) {
  process.umask(0o077);
  try {
    await execute(action, args);
  } catch (error) {
    console.error(
      `Hive development failed. ${error instanceof Error ? error.message : error}`,
    );
    process.exitCode = 1;
  }
}
