import { createHash, randomUUID } from "node:crypto";
import {
  link,
  lstat,
  mkdir,
  open,
  readdir,
  readFile,
  unlink,
} from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import { planningInput, requestId, writeStatus } from "../src/live-contract.ts";
import { ReadError } from "./hive.mjs";

const refusals = new Set([
  "ALREADY_EXISTS",
  "AUTHORITY_UNVERIFIED",
  "INVALID_ARGUMENT",
  "INVALID_TRANSITION",
  "NOT_FOUND",
  "REQUEST_CONFLICT",
  "STALE_REVISION",
]);

async function readJson(path, schema) {
  try {
    return schema.parse(JSON.parse(await readFile(path, "utf8")));
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

async function createJson(path, value) {
  const temp = `${path}.${randomUUID()}.tmp`;
  const file = await open(temp, "wx", 0o600);
  try {
    try {
      await file.writeFile(JSON.stringify(value));
      await file.sync();
    } finally {
      await file.close();
    }
    try {
      await link(temp, path);
      return true;
    } catch (error) {
      if (error.code === "EEXIST") return false;
      throw error;
    }
  } finally {
    await unlink(temp);
  }
}

export async function openJournal(hive, actor) {
  const root = process.env.XDG_STATE_HOME || join(homedir(), ".local", "state");
  if (!isAbsolute(root)) throw new Error("XDG_STATE_HOME must be absolute.");
  const account = createHash("sha256").update(actor).digest("hex");
  const directory = join(root, "hive-web", hive.workspaceId, account);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const stat = await lstat(directory);
  if (!stat.isDirectory() || stat.uid !== process.getuid() || stat.mode & 0o077)
    throw new Error(
      "Hive Web's request directory must be private to the operator.",
    );

  const requestPath = (id) => join(directory, `${id}.request.json`);
  const resultPath = (id) => join(directory, `${id}.result.json`);
  let active = false;
  const syncDirectory = async () => {
    const handle = await open(directory, "r");
    try {
      await handle.sync();
    } finally {
      await handle.close();
    }
  };

  async function pending() {
    for (const name of await readdir(directory)) {
      if (!name.endsWith(".request.json")) continue;
      const id = name.slice(0, -".request.json".length);
      if (requestId.safeParse(id).success) return id;
    }
    return null;
  }

  async function load(id) {
    const input = await readJson(requestPath(id), planningInput);
    if (!input) throw new ReadError("NOT_FOUND");
    return input;
  }

  async function inspect(id, input) {
    const saved = await readJson(resultPath(id), writeStatus);
    if (saved?.state === "refused") return saved;
    try {
      return await hive.inspect(id, input);
    } catch (error) {
      if (saved?.state === "confirmed") {
        // A stopped runtime cannot undo the already verified response.
        return { ...saved, runtimePending: true };
      }
      return {
        id,
        kind: input.kind,
        state: "unknown",
        canRetry:
          !active && error instanceof ReadError && error.code === "NOT_FOUND",
        code: error instanceof ReadError ? error.code : "OUTCOME_UNKNOWN",
      };
    }
  }

  async function save(result) {
    await createJson(resultPath(result.id), result);
    await syncDirectory();
    return result;
  }

  async function apply(id, input) {
    let result;
    try {
      result = await hive.apply(id, input);
    } catch (error) {
      if (error instanceof ReadError && refusals.has(error.code)) {
        return save({
          id,
          kind: input.kind,
          state: "refused",
          code: error.code,
        });
      }
      return inspect(id, input);
    }
    return save(result);
  }

  async function exclusively(action) {
    if (active) throw new ReadError("BUSY");
    active = true;
    try {
      return await action();
    } finally {
      active = false;
    }
  }

  return {
    pending,
    async submit(id, input) {
      return exclusively(async () => {
        const waiting = await pending();
        if (waiting && waiting !== id) throw new ReadError("PENDING_REQUEST");
        if (!(await createJson(requestPath(id), input))) {
          const original = await load(id);
          if (JSON.stringify(original) !== JSON.stringify(input))
            throw new ReadError("REQUEST_CONFLICT");
          return inspect(id, original);
        }
        await syncDirectory();
        return apply(id, input);
      });
    },
    async status(id) {
      return inspect(id, await load(id));
    },
    async retry(id) {
      return exclusively(async () => {
        const original = await load(id);
        const result = await inspect(id, original);
        // Only the exact absence result permits explicitly retrying this request.
        return result.state === "unknown" && result.code === "NOT_FOUND"
          ? apply(id, original)
          : result;
      });
    },
    async acknowledge(id) {
      return exclusively(async () => {
        const input = await readJson(requestPath(id), planningInput);
        if (!input) return { acknowledged: true };
        const result = await inspect(id, input);
        if (result.state === "unknown") throw new ReadError("OUTCOME_UNKNOWN");
        await unlink(requestPath(id));
        await unlink(resultPath(id)).catch((error) => {
          if (error.code !== "ENOENT") throw error;
        });
        await syncDirectory();
        return { acknowledged: true };
      });
    },
  };
}
