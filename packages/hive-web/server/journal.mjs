import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { constants } from "node:fs";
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
import { dirname, isAbsolute, join } from "node:path";
import { z } from "zod";
import {
  fingerprint,
  planningInput,
  requestId,
  writeStatus,
} from "../src/live-contract.ts";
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
// Only the private journal accepts membership requests saved before the Task rename.
const savedInput = z.preprocess((value) => {
  if (
    value?.kind === "membership" &&
    "issue" in value &&
    "issueRevision" in value &&
    !("task" in value || "taskRevision" in value)
  ) {
    const { issue, issueRevision, ...input } = value;
    return { ...input, task: issue, taskRevision: issueRevision };
  }
  return value;
}, planningInput);
const intentSchema = z.union([
  z.strictObject({ input: savedInput, fingerprint }),
  savedInput.transform((input) => ({ input, fingerprint: undefined })),
]);

async function syncDirectory(directory) {
  const handle = await open(directory, "r");
  try {
    await handle.sync();
  } finally {
    await handle.close();
  }
}

async function lockJournal(directory) {
  const handle = await open(
    join(directory, "launcher.lock"),
    constants.O_CREAT | constants.O_RDWR | constants.O_NOFOLLOW,
    0o600,
  );
  try {
    // flock attaches to the inherited open description, which this launcher retains.
    const exit = await new Promise((resolve, reject) => {
      const child = spawn("flock", ["--exclusive", "--nonblock", "3"], {
        stdio: ["ignore", "ignore", "ignore", handle.fd],
      });
      child.once("error", reject);
      child.once("exit", resolve);
    });
    if (exit !== 0) throw new ReadError("JOURNAL_LOCKED");
    return handle;
  } catch (error) {
    await handle.close();
    throw error;
  }
}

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
  // Imports preserve the original UUID. Never resume a write in the other runtime.
  const base = hive.development ? "hive-web/development" : "hive-web";
  const directory = join(root, base, hive.workspaceId, account);
  const created = await mkdir(directory, { recursive: true, mode: 0o700 });
  const stat = await lstat(directory);
  if (!stat.isDirectory() || stat.uid !== process.getuid() || stat.mode & 0o077)
    throw new Error(
      "Hive Web's request directory must be private to the operator.",
    );

  if (created) {
    for (let parent = dirname(directory); ; parent = dirname(parent)) {
      await syncDirectory(parent);
      if (parent === dirname(created)) break;
    }
  }
  const lock = await lockJournal(directory);

  const requestPath = (id) => join(directory, `${id}.request.json`);
  const resultPath = (id) => join(directory, `${id}.result.json`);
  let active = false;

  async function pending() {
    for (const name of await readdir(directory)) {
      if (!name.endsWith(".request.json")) continue;
      const id = name.slice(0, -".request.json".length);
      if (requestId.safeParse(id).success) return id;
    }
    return null;
  }

  async function load(id) {
    const intent = await readJson(requestPath(id), intentSchema);
    if (!intent) throw new ReadError("NOT_FOUND");
    return intent;
  }

  async function inspect(id, intent) {
    const { input } = intent;
    const saved = await readJson(resultPath(id), writeStatus);
    if (saved?.state === "refused") return saved;
    let expected = intent.fingerprint;
    let checked;
    try {
      expected ??= await hive.fingerprint(id, input);
      checked = await hive.inspect(id, input, expected);
    } catch (error) {
      const code = error instanceof ReadError ? error.code : "OUTCOME_UNKNOWN";
      if (saved?.state === "confirmed") {
        return { id, kind: input.kind, state: "historical", code };
      }
      return {
        id,
        kind: input.kind,
        state: "unknown",
        canRetry: Boolean(expected) && code === "NOT_FOUND",
        code,
      };
    }
    return save(checked);
  }

  async function save(result) {
    await createJson(resultPath(result.id), result);
    await syncDirectory(directory);
    return result;
  }

  async function apply(id, intent) {
    const { input } = intent;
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
      return inspect(id, intent);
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
    close: () => lock.close(),
    pending,
    async submit(id, input) {
      return exclusively(async () => {
        const waiting = await pending();
        if (waiting && waiting !== id) throw new ReadError("PENDING_REQUEST");
        if (waiting === id) {
          const original = await load(id);
          if (JSON.stringify(original.input) !== JSON.stringify(input))
            throw new ReadError("REQUEST_CONFLICT");
          return inspect(id, original);
        }
        let fingerprint;
        try {
          fingerprint = await hive.fingerprint(id, input);
        } catch (error) {
          // Preview never dispatches a write, so a failure here is definitive.
          const code =
            error instanceof ReadError ? error.code : "CLI_UNAVAILABLE";
          return { id, kind: input.kind, state: "refused", code };
        }
        const intent = { input, fingerprint };
        if (!(await createJson(requestPath(id), intent)))
          throw new ReadError("PENDING_REQUEST");
        await syncDirectory(directory);
        return apply(id, intent);
      });
    },
    async status(id) {
      return exclusively(async () => inspect(id, await load(id)));
    },
    async retry(id) {
      return exclusively(async () => {
        const original = await load(id);
        const result = await inspect(id, original);
        // Only the exact absence result permits explicitly retrying this request.
        return result.state === "unknown" && result.canRetry
          ? apply(id, original)
          : result;
      });
    },
    async acknowledge(id) {
      return exclusively(async () => {
        const intent = await readJson(requestPath(id), intentSchema);
        if (!intent) return { acknowledged: true };
        const result = await inspect(id, intent);
        if (result.state === "unknown") throw new ReadError("OUTCOME_UNKNOWN");
        await unlink(requestPath(id));
        await unlink(resultPath(id)).catch((error) => {
          if (error.code !== "ENOENT") throw error;
        });
        await syncDirectory(directory);
        return { acknowledged: true };
      });
    },
  };
}
