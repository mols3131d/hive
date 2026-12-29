import { spawn } from "node:child_process";
import fs from "node:fs";
import { constants } from "node:os";
import { dirname, join, relative } from "node:path";
import { shareableErrorCodes } from "../platform/diagnostics.ts";
import {
  digest,
  encode,
  hash,
  identifier,
  info,
  key,
  names,
  now,
  privateDir,
  readJson,
  syncDir,
  within,
} from "../platform/files.ts";
import { io, message, QAError } from "../platform/linux.ts";
import type { Capture, CommandResult } from "../platform/runtime.ts";
import { runDir } from "./read-run.ts";
import type { Evidence, Store } from "./store.ts";

const outputs = ["stdout", "stderr"] as const;

function outputEvidence(
  root: string,
  path: string,
  published: number,
  retention: number,
): Evidence {
  const length = fs.lstatSync(path).size;
  const sha256 = digest(path);
  return {
    id: key(),
    path: relative(root, path),
    grade: "private_raw",
    producer: "subprocess",
    length,
    sha256,
    published,
    expires: published + retention,
  };
}

export class Recorder {
  readonly store: Store;
  readonly run: string;
  readonly root: string;
  readonly steps: string;
  readonly essential: boolean;
  readonly timeout: number;
  count: number;

  constructor(
    store: Store,
    run: string,
    owner: string,
    essential = false,
    timeout = 90,
  ) {
    this.store = store;
    this.run = run;
    this.root = join(store.runs, run);
    this.steps = privateDir(join(owner, "steps"), true);
    this.essential = essential;
    this.timeout = timeout;
    this.count = names(this.steps).length;
  }

  registerInterruptedOutput(attempt: string, retention: number): void {
    const steps = join(attempt, "steps");
    for (const name of names(steps)) {
      const step = join(steps, name);
      const metadata = join(step, "evidence.json");
      if (info(metadata)) continue;
      const published = now();
      const items = outputs
        .map((output) => join(step, output))
        .filter((path) => info(path)?.isFile())
        .map(
          (path): Evidence => ({
            ...outputEvidence(this.root, path, published, retention),
            complete: false,
            missing_reason: "completion not observed",
          }),
        );
      if (items.length) this.store.put(metadata, items, this.run, true);
    }
  }

  readonly capture: Capture = async (name, argv, cwd, env, credentials) => {
    identifier(name);
    const step = join(
      this.steps,
      `${String(++this.count).padStart(3, "0")}-${name}`,
    );
    fs.mkdirSync(step, { mode: 0o700 });
    syncDir(this.steps);
    this.store.beginRecord(
      join(step, "invocation.json"),
      {
        argv,
        cwd,
        environment: env,
        credentials: credentials ? "runtime-private" : "none",
        started: now(),
        timeout_seconds: this.timeout,
      },
      this.run,
      this.essential,
    );
    const captured = { stdout: [] as Buffer[], stderr: [] as Buffer[] };
    let collection: string | null = null;
    let code: number | null = null;
    const descriptors: number[] = [];
    try {
      const stdout = fs.openSync(join(step, "stdout"), "wx", 0o600);
      descriptors.push(stdout);
      const stderr = fs.openSync(join(step, "stderr"), "wx", 0o600);
      descriptors.push(stderr);
      const child = spawn(argv[0], argv.slice(1), {
        cwd,
        env: { ...env, ...credentials },
        stdio: ["ignore", "pipe", "pipe"],
      });
      const timer = setTimeout(() => {
        collection ??= "command deadline exceeded";
        child.kill("SIGKILL");
        child.stdout.destroy();
        child.stderr.destroy();
      }, this.timeout * 1000);
      try {
        child.on("error", (error) => {
          collection ??= `spawn or evidence I/O: ${message(error)}`;
        });
        for (const [stream, fd, name] of [
          [child.stdout, stdout, "stdout"],
          [child.stderr, stderr, "stderr"],
        ] as const) {
          stream.on("error", (error) => {
            collection ??= `spawn or evidence I/O: ${message(error)}`;
          });
          stream.on("data", (chunk: Buffer) => {
            if (collection !== null) return;
            try {
              this.store.append(fd, chunk, this.run, this.essential);
              captured[name].push(chunk);
            } catch (error) {
              // Observe the child outcome even when no more evidence can fit.
              collection = message(error);
            }
          });
        }
        code = await new Promise<number | null>((resolve) =>
          child.once("close", (exit, signal) => {
            resolve(exit ?? (signal ? -constants.signals[signal] : null));
          }),
        );
      } finally {
        clearTimeout(timer);
      }
      io.sync(stdout);
      io.sync(stderr);
      syncDir(step);
    } catch (error) {
      collection ??= `spawn or evidence I/O: ${message(error)}`;
    } finally {
      for (const fd of descriptors) fs.closeSync(fd);
    }
    const bytes = {
      stdout: Buffer.concat(captured.stdout),
      stderr: Buffer.concat(captured.stderr),
    };
    const finished = now();
    const retention = readJson(join(this.root, "manifest.json")).policy
      .private_raw_seconds;
    const items: Evidence[] = [];
    for (const output of outputs) {
      const path = join(step, output);
      if (!info(path)?.isFile()) {
        collection ??= `${output} evidence is missing`;
        continue;
      }
      try {
        const item = outputEvidence(this.root, path, finished, retention);
        if (
          item.length !== bytes[output].length ||
          item.sha256 !== hash(bytes[output])
        ) {
          collection ??= `${output} evidence differs from the bytes captured from the process`;
        }
        items.push(item);
      } catch (error) {
        collection ??= `${output} evidence verification: ${message(error)}`;
      }
    }
    // JSON escaping can expand one character to six bytes. Bound diagnostic
    // text so exit and evidence fit the reservation made before spawn.
    collection = collection?.slice(0, 512) ?? null;
    this.store.put(
      join(step, "exit.json"),
      {
        process_exit: code ?? "unobserved",
        collection_error: collection,
        finished,
      },
      this.run,
      true,
    );
    this.store.put(
      join(step, "evidence.json"),
      items.map((item) => ({
        ...item,
        complete: collection === null,
        missing_reason: collection,
      })),
      this.run,
      true,
    );
    if (collection !== null)
      throw new QAError(`${relative(this.root, step)}: ${collection}`);
    if (code === null) throw new QAError("Child exit could not be observed.");
    return [code, bytes.stdout, bytes.stderr] satisfies CommandResult;
  };
}

// Only fixed Hive envelope values can cross into the shareable summary.
const shareableCommands = new Set([
  "artifact create",
  "artifact list",
  "artifact show",
  "config setup",
  "config show",
  "issue create",
  "issue show",
  "operation show",
  "task create",
  "task show",
  "workspace doctor",
  "workspace init",
  "workspace recover",
  "workspace start",
  "workspace status",
  "workspace stop",
]);
export function share(store: Store, run: string, evidenceId: string) {
  const [folder, manifest] = runDir(store, run);
  return store.publishBatch<{ path: string; already_published: boolean }>(
    () => {
      if (store.protectReason(run))
        throw new QAError(
          "Active or unresolved source evidence cannot be shared.",
        );
      const directory = privateDir(join(folder, "shared"), true);
      const selected = join(directory, identifier(evidenceId));
      const summary = join(selected, "summary.json");
      if (info(summary) && info(join(selected, "evidence.json"))?.isFile())
        return {
          value: { path: summary, already_published: true },
          writes: [],
        };
      if (info(selected))
        throw new QAError("An incomplete share is preserved for inspection.");
      const item = Array.from(store.pruneCandidates([run])).find(
        (item) => item.id === evidenceId && item.complete,
      );
      if (item?.grade !== "private_raw")
        throw new QAError("Requested raw evidence is unavailable.");
      const original = within(folder, item.path);
      if (digest(original) !== item.sha256)
        throw new QAError("Raw evidence digest changed.");
      let payload: { command?: unknown; error?: { code?: unknown } } | null;
      try {
        payload = JSON.parse(fs.readFileSync(original, "utf8"));
      } catch {
        payload = {};
      }
      const { process_exit: exit } = readJson<{ process_exit?: unknown }>(
        join(dirname(original), "exit.json"),
      );
      const command = payload?.command;
      const errorCode = payload?.error?.code;
      const observedExit =
        typeof exit === "number" &&
        Number.isInteger(exit) &&
        ((exit >= 0 && exit <= 255) ||
          Object.values(constants.signals).includes(-exit));
      const bytes = encode({
        command:
          typeof command === "string" && shareableCommands.has(command)
            ? command
            : null,
        error_code:
          typeof errorCode === "string" && shareableErrorCodes.has(errorCode)
            ? errorCode
            : null,
        process_exit: observedExit ? exit : "unobserved",
        source_evidence: evidenceId,
        redactions: [
          "raw arguments, paths, body, credentials and diagnostic text omitted",
        ],
      });
      const timestamp = now();
      const meta: Evidence[] = [
        {
          id: key(),
          path: relative(folder, summary),
          grade: "shareable_copy",
          producer: "redacted summary",
          length: bytes.length,
          sha256: hash(bytes),
          complete: true,
          published: timestamp,
          expires: timestamp + manifest.policy.shareable_copy_seconds,
        },
      ];
      return {
        value: { path: summary, already_published: false },
        writes: [
          { path: summary, bytes },
          { path: join(selected, "evidence.json"), bytes: encode(meta) },
        ],
      };
    },
  );
}
