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

const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;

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

  async function invoke(child: Environment, ...args: string[]) {
    const result = JSON.parse(await run(child, ["--json", ...args]));
    if (result.ok !== true) throw new Error("Unexpected Hive response.");
    return result;
  }
  const hive = (...args: string[]) => invoke(context, ...args);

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
      !uuid.test(data.workspace_id) ||
      !["recorded", "unrecorded"].includes(data.runtime?.endpoint)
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

  const stateDir = (id: string) =>
    join(env.XDG_STATE_HOME, "hive-dev/workspaces", id);
  const entry = (path: string) => lstatSync(path, { throwIfNoEntry: false });
  const hasReceipt = () => Boolean(entry(receipt));

  function launch(id: string) {
    const record = readFileSync(join(stateDir(id), "server.json"));
    const server = JSON.parse(record.toString());
    if (server.workspace_id !== id || server.workspace_root !== workspace) {
      throw new Error("Unexpected server registration.");
    }
    return {
      id,
      hash: digest(record),
      port: server.endpoint.port as number,
      nonce: server.nonce as string,
    };
  }

  function readReceipt() {
    if (!entry(receipt)?.isFile())
      throw new Error("Missing or invalid Dolt launch receipt.");
    const { id, hash } = JSON.parse(readFileSync(receipt, "utf8"));
    if (!uuid.test(id) || !/^[a-f0-9]{64}$/.test(hash))
      throw new Error("Invalid Dolt launch receipt.");
    return { id: id as string, hash: hash as string };
  }

  function owner(current: ReturnType<typeof launch>) {
    if (!hasReceipt()) return false;
    const saved = readReceipt();
    if (saved.id !== current.id || saved.hash !== current.hash) {
      throw new Error(
        "Dolt launch changed. Leaving the current runtime untouched.",
      );
    }
    return true;
  }

  function clearReceipt(id: string, hash: string) {
    const saved = readReceipt();
    if (saved.id !== id || saved.hash !== hash)
      throw new Error("Dolt receipt changed during cleanup.");
    unlinkSync(receipt);
  }

  // Older supervisors could die between Hive removing server.json and
  // removing owned.json. Never infer ownership from an absent record.
  function reconcileStopped(state: Awaited<ReturnType<typeof inspect>>) {
    const { id, hash } = readReceipt();
    if (
      state.id !== id ||
      state.running ||
      entry(join(stateDir(id), "starting")) ||
      entry(join(stateDir(id), "server.json"))
    )
      throw new Error(
        "Dolt state changed. Preserve the receipt for inspection.",
      );
    clearReceipt(id, hash);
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
    const state = await inspect();
    const { id, running } = state;
    let current: ReturnType<typeof launch>;
    if (!running) {
      if (hasReceipt()) reconcileStopped(state);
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
      current = launch(id);
      if (
        data.state !== "running" ||
        data.workspace_id !== id ||
        data.workspace_root !== workspace ||
        !uuid.test(current.nonce) ||
        data.reader_password_file !==
          join(stateDir(id), `run-${current.nonce}`, "reader-password") ||
        data.port !== current.port ||
        data.verification?.endpoint !== "owned_loopback_listener_verified"
      ) {
        throw new Error("Could not verify the new Dolt launch.");
      }
      const temp = join(root, `owned-${randomUUID()}.tmp`);
      writeFileSync(temp, JSON.stringify(current), { flag: "wx", mode: 0o600 });
      renameSync(temp, receipt);
    } else current = launch(id);
    if (port !== undefined && port !== current.port) {
      throw new Error(
        `Dolt already uses port ${current.port}. Leave --dolt-port unset to reuse it.`,
      );
    }
    return { ...current, owned: owner(current) };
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
    if (!expected && !hasReceipt()) return false;
    const { id, hash } = readReceipt();
    if (expected && hash !== expected)
      throw new Error(
        "Dolt launch changed. Leaving the current runtime untouched.",
      );
    const serverPath = join(stateDir(id), "server.json");
    if (!entry(serverPath)) {
      reconcileStopped(await inspect());
      return false;
    }
    // Use the nonce from the exact bytes matched against the receipt. Hive
    // checks it under its own lifecycle lock, closing the stop/restart race.
    const current = launch(id);
    if (current.hash !== hash || !uuid.test(current.nonce))
      throw new Error(
        "Dolt launch changed. Leaving the current runtime untouched.",
      );
    const stopEnv = { ...env, HIVE_DEV_STOP_NONCE: current.nonce };
    const { data } = await invoke(
      { ...context, env: stopEnv },
      "--workspace",
      workspace,
      "workspace",
      "stop",
    );
    if (
      data.workspace_id !== id ||
      data.workspace_root !== workspace ||
      data.state !== "stopped" ||
      data.process_exit !== "pidfd_verified" ||
      entry(serverPath)
    ) {
      throw new Error(
        "Could not verify Dolt shutdown. Inspect the development workspace.",
      );
    }
    clearReceipt(id, hash);
    return true;
  }

  return {
    inspect,
    hasReceipt,
    owns: (id: string) => owner(launch(id)),
    connect,
    verify,
    stop,
  };
}
