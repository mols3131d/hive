import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  lstatSync,
  readdirSync,
  readFileSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { binary, digest, directory, type Environment } from "./environment.ts";

// Let init/start/stop finish under Hive's lifecycle lock even if the terminal
// interrupts the supervisor. In particular never kill a publishing init.
function run({ env, root }: Environment, args: string[], executable = binary) {
  return new Promise<string>((resolve, reject) => {
    const child = spawn(executable, args, {
      cwd: root,
      env,
      detached: true,
      stdio: ["ignore", "pipe", "inherit"],
    });
    let output = "";
    child.stdout.setEncoding("utf8").on("data", (part) => {
      output += part;
    });
    child.once("error", reject);
    child.once("close", (code) => {
      if (code === 0) return resolve(output);
      let detail = `exit ${code}`;
      try {
        const error = JSON.parse(output).error;
        detail = `${error.code} ${error.message}`;
      } catch {
        // Do not echo unrecognized output or launch credentials.
      }
      reject(new Error(`Hive ${args.join(" ")} failed (${detail})`));
    });
  });
}

export async function checkBinary(context: Environment, executable = binary) {
  if (
    !lstatSync(executable).isFile() ||
    (await run(context, ["dev", "capability"], executable)) !== "hive-dev/2\n"
  ) {
    throw new Error("Unsupported Hive build. Expected hive-dev/2.");
  }
}

export function runtime(context: Environment) {
  const { env, root, workspace } = context;
  const receipt = join(root, "owned.json");

  async function hive(...args: string[]) {
    const result = JSON.parse(await run(context, ["--json", ...args]));
    if (result.ok !== true) throw new Error("Unexpected Hive response.");
    return result;
  }

  async function inspect() {
    const { data } = await hive(
      "--workspace",
      workspace,
      "workspace",
      "status",
    );
    if (
      data.development !== true ||
      data.active_root !== "matched" ||
      data.workspace_root !== workspace ||
      !/^[a-f0-9-]{36}$/.test(data.workspace_id)
    ) {
      throw new Error(
        "Expected a registered development workspace. Preserve the existing state for inspection.",
      );
    }
    return {
      id: data.workspace_id as string,
      running: data.runtime.endpoint === "recorded",
    };
  }

  function launch(id: string) {
    const path = join(
      env.XDG_STATE_HOME,
      "hive-dev/workspaces",
      id,
      "server.json",
    );
    const record = readFileSync(path);
    const server = JSON.parse(record.toString());
    if (server.workspace_id !== id || server.workspace_root !== workspace) {
      throw new Error("Unexpected server registration.");
    }
    return { id, hash: digest(record), port: server.endpoint.port as number };
  }

  function owner(expected?: string) {
    if (!lstatSync(receipt, { throwIfNoEntry: false })) return;
    const { id, hash } = JSON.parse(readFileSync(receipt, "utf8"));
    if (
      !/^[a-f0-9-]{36}$/.test(id) ||
      (expected && expected !== hash) ||
      launch(id).hash !== hash
    ) {
      throw new Error(
        "Dolt launch changed. Leaving the current runtime untouched.",
      );
    }
    return id as string;
  }

  async function connect(dolt: string, port?: number) {
    directory(workspace, true);
    if (readdirSync(workspace).length === 0) {
      await hive(
        "workspace",
        "init",
        "--target",
        workspace,
        "--register-runtime",
      );
    }
    const { id, running } = await inspect();
    const previous = owner();
    if (!running) {
      const { data } = await hive(
        "--workspace",
        workspace,
        "workspace",
        "start",
        "--dolt-bin",
        dolt,
        "--port",
        String(port ?? 33308),
      );
      const current = launch(id);
      if (
        data.state !== "running" ||
        data.workspace_id !== id ||
        data.port !== current.port ||
        data.verification?.endpoint !== "owned_loopback_listener_verified"
      ) {
        throw new Error("Could not verify the new Dolt launch.");
      }
      const temp = join(root, `owned-${randomUUID()}.tmp`);
      writeFileSync(temp, JSON.stringify(current), { flag: "wx", mode: 0o600 });
      renameSync(temp, receipt);
    }
    const current = launch(id);
    if (port !== undefined && port !== current.port) {
      throw new Error(
        `Dolt already uses port ${current.port}. Leave --dolt-port unset to reuse it.`,
      );
    }
    return { ...current, owned: !running || previous === id };
  }

  async function verify(expected: Awaited<ReturnType<typeof connect>>) {
    // An offline status can only confirm the process start time. This read
    // uses Hive's registered route to verify the store, endpoint and DB.
    const { context: observed } = await hive(
      "--workspace",
      workspace,
      "area",
      "tree",
    );
    if (
      observed.workspace_id !== expected.id ||
      launch(expected.id).hash !== expected.hash
    ) {
      throw new Error(
        "The active development workspace or Dolt launch changed.",
      );
    }
  }

  async function stop(expected?: string) {
    const id = owner(expected);
    if (expected && !id) throw new Error("Dolt launch receipt missing.");
    if (!id) return false;
    const { data } = await hive("--workspace", workspace, "workspace", "stop");
    if (data.workspace_id !== id || data.process_exit !== "pidfd_verified") {
      throw new Error(
        "Could not verify Dolt shutdown. Inspect the development workspace.",
      );
    }
    unlinkSync(receipt);
    return true;
  }

  return { inspect, owner, connect, verify, stop };
}
