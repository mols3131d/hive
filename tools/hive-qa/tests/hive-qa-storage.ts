import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import test, { type TestContext } from "node:test";
import { pathToFileURL } from "node:url";
import { Cases, catalog, selection } from "../src/cases/cases.ts";
import { config, toolPaths } from "../src/config/config.ts";
import { caseExecution } from "../src/execution/run.ts";
import {
  encode,
  fileBytes,
  hash,
  info,
  names,
  publish,
  readJson,
} from "../src/platform/files.ts";
import { io, owner } from "../src/platform/linux.ts";
import { MIB } from "../src/results/policy.ts";
import { Recorder, share } from "../src/results/record.ts";
import { type Evidence, Store } from "../src/results/store.ts";

process.umask(0o077);
const requested = process.env.HIVE_QA_TEST_BASE;
const library = pathToFileURL(join(import.meta.dirname, "../src/")).href;
const fail = (code: string) => {
  throw Object.assign(new Error(`injected ${code}`), { code });
};

function fixture(t: TestContext) {
  const base = fs.mkdtempSync(join(requested ?? tmpdir(), "qa-storage-"));
  if (!requested) t.after(() => fs.rmSync(base, { recursive: true }));
  const configPath = join(base, "config.yml");
  function setCapacity(capacity: number, raw = 1, shared = 2) {
    fs.writeFileSync(
      configPath,
      `results:\n  capacity_mib: ${capacity}\n  private_raw_retention_days: ${raw}\n  shareable_copy_retention_days: ${shared}\n`,
    );
  }
  setCapacity(2);
  const readPolicy = () => config(configPath, true)[0];
  const store = new Store(base, configPath, readPolicy, readPolicy());
  const start = (run: string) => store.startRun(run, (policy) => ({ policy }));
  function log(
    run: string,
    bytes: Buffer = Buffer.from("private evidence"),
    path = "stdout",
  ) {
    const folder = start(run);
    const target = join(folder, path);
    fs.mkdirSync(dirname(target), { recursive: true, mode: 0o700 });
    fs.writeFileSync(target, bytes);
    store.put(
      join(folder, "evidence.json"),
      [
        {
          id: "candidate",
          path: relative(folder, target),
          grade: "private_raw",
          complete: true,
          published: 1,
          expires: 86401,
          length: bytes.length,
          sha256: hash(bytes),
        },
      ],
      run,
    );
    store.put(join(folder, "released.json"), { timestamp: 1 }, run, true);
    store.release(run);
    return target;
  }
  const script = (body: string) => `import fs from 'node:fs';
    import { config } from '${library}config/config.ts';
    import { Store } from '${library}results/store.ts';
    import { io } from '${library}platform/linux.ts';
    const path = ${JSON.stringify(configPath)};
    const store = new Store(${JSON.stringify(base)}, path, () => config(path, true)[0]);
    ${body}`;
  const spawnArgs = (body: string) => [
    "--experimental-ffi",
    "--disable-warning=ExperimentalWarning",
    "--input-type=module",
    "--eval",
    script(body),
  ];
  return { store, setCapacity, start, log, spawnArgs };
}

test("capacity deferral and deletion restore the standing budget", (t) => {
  const { store, setCapacity, start, log } = fixture(t);
  const raw = log("qa-retention", Buffer.alloc(48_000, 0x78));
  fs.writeFileSync(
    join(store.root, "counted-metadata"),
    Buffer.alloc(MIB - fileBytes(store.root)),
  );
  const standing = store.policy().deletion_budget;
  setCapacity(1, 30, 40);
  const status = store.capacity();
  assert.ok(status.deferred);
  assert.equal(status.effective.capacity_bytes, 2 * MIB);
  assert.equal(status.retention_reserved, standing);
  assert.equal(status.minimum_capacity_mib, 2);
  assert.equal(
    store.pruneCandidates(["qa-retention"], 86402).next().value?.expires,
    86401,
  );
  assert.throws(() => start("qa-refused"), /deferred/);
  store.prune("candidate", 86402);
  assert.ok(!info(raw));
  assert.equal(store.deletionRecords("qa-retention")[0].state, "expired");
  assert.equal(store.capacity().retention_reserved, standing);
  assert.equal(store.policy().capacity_bytes, 2 * MIB);
  store.locked(() => store.gate(0));
  assert.equal(store.policy().capacity_bytes, MIB);
});

test("shared summaries only retain known command and error values", (t) => {
  const { store, log } = fixture(t);
  const examples = [
    {
      envelope: {
        command: "task show",
        error: { code: "NOT_FOUND", message: "PRIVATE" },
      },
      exit: 3,
      expected: ["task show", "NOT_FOUND", 3],
    },
    {
      envelope: { command: "PRIVATE", error: { code: "PRIVATE" } },
      exit: "unobserved",
      expected: [null, null, "unobserved"],
    },
    {
      envelope: {
        command: ["task show", "PRIVATE"],
        error: { code: { detail: "PRIVATE" } },
      },
      exit: { detail: "PRIVATE" },
      expected: [null, null, "unobserved"],
    },
  ];
  for (const [index, { envelope, exit, expected }] of examples.entries()) {
    const run = `qa-sharing-${index}`;
    const raw = log(run, encode(envelope));
    fs.writeFileSync(
      join(dirname(raw), "exit.json"),
      encode({ process_exit: exit }),
    );
    const { path } = share(store, run, "candidate");
    const text = fs.readFileSync(path, "utf8");
    assert.doesNotMatch(text, /PRIVATE/);
    const result = JSON.parse(text);
    assert.deepEqual(
      [result.command, result.error_code, result.process_exit],
      expected,
    );
    assert.equal(result.source_evidence, "candidate");
  }
});

test("ENOSPC allocating a deletion confirmation preserves the source", (t) => {
  const { store, log } = fixture(t);
  const raw = log("qa-enospc");
  t.mock.method(io, "allocate", () => fail("ENOSPC"));
  assert.throws(() => store.prune("candidate", 86402), /blocks or inodes/);
  assert.ok(info(raw) && !info(join(store.retention, "intent.json")));
  assert.deepEqual(store.deletionRecords("qa-enospc"), []);
  store.reconcileDeletion();
  assert.equal(
    store.capacity().retention_reserved,
    store.policy().deletion_budget,
  );
});

test("ENOSPC creating an inode and EIO syncing intent preserve the source", (t) => {
  const { store, log } = fixture(t);
  const raw = log("qa-intent");
  const open = fs.openSync;
  const handle = t.mock.method(
    fs,
    "openSync",
    (path: string, ...args: [string, number?]) => {
      if (path === join(store.retention, "confirmation")) fail("ENOSPC");
      return open(path, ...args);
    },
  );
  assert.throws(() => store.prune("candidate", 86402), /blocks or inodes/);
  handle.mock.restore();
  assert.ok(info(raw));
  const sync = io.sync;
  t.mock.method(io, "sync", (fd: number) => {
    if (fs.readlinkSync(`/proc/self/fd/${fd}`).includes(".intent.json."))
      fail("EIO");
    sync(fd);
  });
  assert.throws(() => store.prune("candidate", 86402), /injected EIO/);
  assert.ok(info(raw));
  assert.deepEqual(store.deletionRecords("qa-intent"), []);
});

test("unlinked evidence without confirmation stays unresolved", (t) => {
  const { store, log } = fixture(t);
  const raw = log("qa-post-unlink", undefined, "raw/stdout");
  const sync = io.sync;
  t.mock.method(io, "sync", (fd: number) => {
    if (fs.readlinkSync(`/proc/self/fd/${fd}`) === dirname(raw)) fail("EIO");
    sync(fd);
  });
  assert.throws(() => store.prune("candidate", 86402), /injected EIO/);
  assert.ok(!info(raw));
  assert.equal(store.reconcileDeletion().state, "unconfirmed");
  assert.ok(store.capacity().retention_in_progress > 0);
  assert.deepEqual(store.deletionRecords("qa-post-unlink"), []);
});

test("process exit after durable intent is reconcilable", (t) => {
  const { store, log, spawnArgs } = fixture(t);
  const raw = log("qa-intent-stop");
  const child = spawnSync(
    process.execPath,
    spawnArgs(`
    const unlink = fs.unlinkSync;
    fs.unlinkSync = (path) => {
      if (path === ${JSON.stringify(raw)}) process.exit(75);
      return unlink(path);
    };
    store.prune("candidate", 86402);
  `),
    { encoding: "utf8" },
  );
  assert.equal(child.status, 75, child.stderr);
  assert.ok(info(raw) && info(join(store.retention, "intent.json")));
  assert.equal(store.reconcileDeletion().state, "resolved");
  assert.deepEqual(store.deletionRecords("qa-intent-stop"), []);
  assert.equal(
    store.capacity().retention_reserved,
    store.policy().deletion_budget,
  );
});

test("child overflow retains actual exit and partial evidence below capacity", async (t) => {
  const { store, setCapacity, start } = fixture(t);
  setCapacity(1);
  const folder = start("qa-overflow");
  const recorder = new Recorder(store, basename(folder), folder);
  await assert.rejects(
    recorder.capture(
      "output",
      [process.execPath, "-e", "console.log('x'.repeat(1100000))"],
      folder,
      {},
    ),
    /capacity/,
  );
  const step = join(recorder.steps, "001-output");
  const observed = readJson(join(step, "exit.json"));
  const [stdout] = readJson<Evidence[]>(join(step, "evidence.json"));
  assert.equal(observed.process_exit, 0);
  assert.match(observed.collection_error, /capacity/);
  assert.ok(!stdout.complete && stdout.length > 0 && stdout.length < 1_100_000);
  assert.ok(fileBytes(store.root) <= MIB - store.policy().deletion_budget);
});

const padding = (length: number) => ({
  bytes: "x".repeat(length - encode({ bytes: "" }).length),
});

function pacedOutput(path: string, chunkBytes: number): string[] {
  return [
    process.execPath,
    "--input-type=module",
    "-e",
    `
    import { statSync, writeSync } from "node:fs";
    import { setTimeout } from "node:timers/promises";
    const chunk = Buffer.alloc(${chunkBytes}, 0x78);
    for (let size = chunk.length; size <= 96 * 1024; size += chunk.length) {
      writeSync(1, chunk);
      const deadline = Date.now() + 1500;
      // Wait for the actual Recorder to persist each chunk before sending
      // another. A rejected chunk never changes the file length.
      while (statSync(process.argv[1]).size < size) {
        if (Date.now() > deadline) process.exit(9);
        await setTimeout(1);
      }
    }
    process.exit(10);
  `,
    path,
  ];
}

async function checkFullOrdinaryBudget(t: TestContext, completedSteps: number) {
  const { store, setCapacity, start } = fixture(t);
  setCapacity(1);
  const peer = start("qa-peer");
  const run = "qa-finish";
  const [plan] = selection(catalog()[0], null, ["cli.scope.partial"]);
  const manifest = {
    schema: 1,
    run,
    suite: null,
    cases: [plan],
    slots: {},
    persistent: [],
    inputs: {},
    tools: {},
    started: 1,
    owner: owner(),
  };
  const folder = store.startRun(run, (policy) => ({ ...manifest, policy }));
  const policy = store.policy();
  const current = store.capacity();
  const slack =
    policy.capacity_bytes -
    current.used -
    current.run_reserved -
    current.retention_reserved;
  store.put(join(store.root, "ordinary-padding.json"), padding(slack - 64));
  const budget = readJson<{ bytes: number }>(join(folder, "budget.json")).bytes;
  const headroom = completedSteps ? 92 * 1024 : 24 * 1024;
  store.put(
    join(folder, "padding.json"),
    padding(budget - 64 * 1024 - headroom - fileBytes(folder)),
    run,
  );
  const peerBefore = readJson(join(peer, "budget.json"));
  t.mock.method(Cases.prototype, "runAction", async () => {
    const recorder = new Recorder(
      store,
      run,
      join(folder, "cases", plan.case, plan.variant, "attempt-0001"),
    );
    for (let index = 0; index < completedSteps; index++) {
      const [exit] = await recorder.capture(
        "normal",
        ["/bin/true"],
        folder,
        {},
      );
      assert.equal(exit, 0);
    }
    const next = String(completedSteps + 1).padStart(3, "0");
    await recorder.capture(
      "output",
      pacedOutput(join(recorder.steps, `${next}-output/stdout`), 1024),
      folder,
      {},
    );
  });
  const [attempt, outcome] = await caseExecution.execute(
    store,
    run,
    folder,
    manifest,
    plan,
    {},
  );
  const step = join(
    attempt,
    "steps",
    `${String(completedSteps + 1).padStart(3, "0")}-output`,
  );
  assert.equal(outcome.verdict, "error");
  assert.match(outcome.reason, /steps\/\d+-output: Result capacity exhausted/);
  store.put(join(attempt, "result.json"), outcome, run, true);
  assert.equal(readJson(join(attempt, "result.json")).verdict, "error");
  const exit = readJson(join(step, "exit.json"));
  const [stdout, stderr] = readJson<Evidence[]>(join(step, "evidence.json"));
  const raw = fs.readFileSync(join(step, "stdout"));
  assert.equal(exit.process_exit, 9);
  assert.match(exit.collection_error, /capacity exhausted/);
  assert.ok(raw.length > 0 && raw.length < headroom + 64);
  assert.equal(stdout.length, raw.length);
  assert.equal(stdout.sha256, hash(raw));
  assert.equal(stdout.complete, false);
  assert.equal(stderr.complete, false);
  assert.equal(stdout.missing_reason, exit.collection_error);
  assert.equal(stderr.missing_reason, exit.collection_error);
  assert.deepEqual(readJson(join(peer, "budget.json")), peerBefore);
  const after = store.capacity();
  assert.equal(after.retention_reserved, policy.deletion_budget);
  assert.ok(after.used + after.run_reserved + after.retention_reserved <= MIB);
  const afterSteps = fileBytes(folder);
  store.put(
    join(folder, "interrupted.json"),
    { state: "interrupted" },
    run,
    true,
  );
  store.put(
    join(folder, "result.json"),
    { state: "interrupted", reconciled: true },
    run,
    true,
  );
  store.put(join(folder, "released.json"), { timestamp: 1 }, run, true);
  assert.ok(fileBytes(folder) > afterSteps);
  assert.equal(
    store.capacity().run_reserved,
    peerBefore.bytes - fileBytes(peer),
  );
  assert.equal(store.capacity().retention_reserved, policy.deletion_budget);
}

for (const completedSteps of [0, 50]) {
  test(`a full ordinary budget after ${completedSteps} completed steps preserves exit 9 and the case and run records`, (t) =>
    checkFullOrdinaryBudget(t, completedSteps));
}

test("a command cannot spawn until its completion records fit", async (t) => {
  const { store, setCapacity, start } = fixture(t);
  setCapacity(1);
  const run = "qa-no-room";
  const folder = start(run);
  const { used, run_reserved, retention_reserved } = store.capacity();
  store.put(
    join(store.root, "ordinary-padding.json"),
    padding(MIB - used - run_reserved - retention_reserved),
  );
  const budget = readJson<{ bytes: number }>(join(folder, "budget.json")).bytes;
  store.put(
    join(folder, "padding.json"),
    padding(budget - 64 * 1024 - 4096 - fileBytes(folder)),
    run,
  );
  const recorder = new Recorder(store, run, folder);
  const sentinel = join(folder, "child-started");
  await assert.rejects(
    recorder.capture(
      "refused",
      [
        process.execPath,
        "-e",
        `require("node:fs").writeFileSync(${JSON.stringify(sentinel)}, "")`,
      ],
      folder,
      {},
    ),
    /capacity exhausted/,
  );
  assert.ok(!info(sentinel));
  assert.ok(!info(join(recorder.steps, "001-refused/invocation.json")));
  store.put(
    join(folder, "interrupted.json"),
    { state: "interrupted" },
    run,
    true,
  );
  assert.equal(readJson(join(folder, "interrupted.json")).state, "interrupted");
});

test("a crashed command's staged exit and pending evidence keep their space", (t) => {
  const { store, setCapacity, start, spawnArgs } = fixture(t);
  setCapacity(1);
  const run = "qa-crashed-stage";
  const folder = start(run);
  const { used, run_reserved, retention_reserved } = store.capacity();
  store.put(
    join(store.root, "ordinary-padding.json"),
    padding(MIB - used - run_reserved - retention_reserved),
  );
  const budget = readJson<{ bytes: number }>(join(folder, "budget.json")).bytes;
  store.put(
    join(folder, "padding.json"),
    padding(budget - 64 * 1024 - 16 * 1024 - fileBytes(folder)),
    run,
  );
  const child = spawnSync(
    process.execPath,
    spawnArgs(`
      const { Recorder } = await import("${library}results/record.ts");
      const rename = io.renameNew;
      io.renameNew = (...args) => {
        if (args[1].endsWith("/exit.json")) process.exit(75);
        return rename(...args);
      };
      await new Recorder(store, ${JSON.stringify(run)}, ${JSON.stringify(folder)})
        .capture("crash", [process.execPath, "-e",
          'process.stdout.write("output"); process.stderr.write("diagnostic");'
        ], ${JSON.stringify(folder)}, {});
    `),
    { encoding: "utf8" },
  );
  assert.equal(child.status, 75, child.stderr);
  const step = join(folder, "steps/001-crash");
  assert.ok(names(step).some((name) => name.startsWith(".exit.json.")));
  assert.ok(!info(join(step, "exit.json")));
  const reopened = new Store(
    dirname(store.root),
    store.configPath,
    store.readPolicy,
  );
  const before = reopened.capacity();
  assert.equal(
    before.used + before.run_reserved + before.retention_reserved,
    MIB,
  );
  assert.throws(
    () => reopened.put(join(folder, "would-steal.json"), padding(8192), run),
    /capacity exhausted/,
  );
  const recorder = new Recorder(reopened, run, folder, true);
  const retention = readJson(join(folder, "manifest.json")).policy
    .private_raw_seconds;
  recorder.registerInterruptedOutput(folder, retention);
  const metadata = join(step, "evidence.json");
  const saved = fs.readFileSync(metadata);
  const items = readJson<Evidence[]>(metadata);
  assert.equal(items.length, 2);
  for (const [i, [output, expected]] of [
    ["stdout", "output"],
    ["stderr", "diagnostic"],
  ].entries()) {
    const { id, published, ...item } = items[i];
    assert.match(id, /^[a-f0-9]{32}$/);
    assert.deepEqual(item, {
      path: `steps/001-crash/${output}`,
      grade: "private_raw",
      producer: "subprocess",
      length: Buffer.byteLength(expected),
      sha256: hash(expected),
      expires: published + retention,
      complete: false,
      missing_reason: "completion not observed",
    });
    assert.equal(fs.readFileSync(join(step, output), "utf8"), expected);
  }
  recorder.registerInterruptedOutput(folder, retention);
  assert.deepEqual(fs.readFileSync(metadata), saved);
  const after = reopened.capacity();
  assert.ok(after.used + after.run_reserved + after.retention_reserved <= MIB);
  assert.ok(!info(join(step, "exit.json")));
});

test("recovery output and unfinished staging leave the remaining verdict budget intact", async (t) => {
  const { store, setCapacity, start } = fixture(t);
  setCapacity(1);
  const run = "qa-recovery";
  const folder = start(run);
  const cleanup = join(folder, "cleanup");
  fs.mkdirSync(cleanup, { mode: 0o700 });
  const recorder = new Recorder(store, run, cleanup, true);
  const { used, run_reserved, retention_reserved } = store.capacity();
  store.put(
    join(store.root, "ordinary-padding.json"),
    padding(MIB - used - run_reserved - retention_reserved),
  );
  const budget = readJson<{ bytes: number }>(join(folder, "budget.json")).bytes;
  store.put(
    join(folder, "padding.json"),
    padding(budget - 64 * 1024 - fileBytes(folder)),
    run,
  );
  assert.throws(
    () => store.put(join(folder, "next.json"), {}, run),
    /capacity exhausted/,
  );

  const step = join(recorder.steps, "001-output");
  await assert.rejects(
    recorder.capture(
      "output",
      pacedOutput(join(step, "stdout"), 1024),
      folder,
      {},
    ),
    /steps\/001-output: Result capacity exhausted/,
  );
  const [stdout] = readJson<Evidence[]>(join(step, "evidence.json"));
  assert.equal(readJson(join(step, "exit.json")).process_exit, 9);
  assert.ok(stdout.length > 0 && stdout.length < 32 * 1024);
  assert.equal(stdout.complete, false);

  const before = store.capacity();
  const intent = join(cleanup, "a.intent.json");
  const rename = io.renameNew;
  const interruption = t.mock.method(
    io,
    "renameNew",
    (...args: Parameters<typeof rename>) => {
      if (args[1] === intent) fail("EIO");
      return rename(...args);
    },
  );
  assert.throws(
    () => store.put(intent, { state: "intent" }, run, true),
    /injected EIO/,
  );
  interruption.mock.restore();
  const [stage] = names(cleanup).filter((name) => name.endsWith(".stage"));
  assert.ok(stage && !info(intent));
  const stagedBytes = fs.lstatSync(join(cleanup, stage)).size;
  const reopened = new Store(
    dirname(store.root),
    store.configPath,
    store.readPolicy,
  );
  const after = reopened.capacity();
  assert.equal(after.used - before.used, stagedBytes);
  assert.equal(before.run_reserved - after.run_reserved, stagedBytes);
  assert.equal(after.used + after.run_reserved + after.retention_reserved, MIB);
  assert.throws(
    () => reopened.put(join(folder, "next.json"), {}, run),
    /capacity exhausted/,
  );
  reopened.put(
    join(folder, "interrupted.json"),
    { state: "interrupted" },
    run,
    true,
  );
  assert.equal(readJson(join(folder, "interrupted.json")).state, "interrupted");
});

for (const stalls of [false, true]) {
  test(
    stalls
      ? "stalled short write marks partial evidence and retains exit"
      : "short write saves all bytes",
    async (t) => {
      const { store, start } = fixture(t);
      const folder = start("qa-short");
      const recorder = new Recorder(store, basename(folder), folder);
      const write = io.write;
      let first = true;
      t.mock.method(
        io,
        "write",
        (fd: number, data: Buffer, offset: number, length: number) => {
          if (fs.readlinkSync(`/proc/self/fd/${fd}`).endsWith("/stdout")) {
            if (first) {
              first = false;
              return write(fd, data, offset, Math.min(length, 100));
            }
            if (stalls) return 0;
          }
          return write(fd, data, offset, length);
        },
      );
      const command = recorder.capture(
        "short",
        [process.execPath, "-e", "console.log('a'.repeat(200))"],
        folder,
        {},
      );
      if (stalls) await assert.rejects(command, /no valid progress/);
      else {
        const [code, bytes] = await command;
        assert.equal(code, 0);
        assert.equal(bytes.toString(), `${"a".repeat(200)}\n`);
      }
      const step = join(recorder.steps, "001-short");
      const [stdout] = readJson<Evidence[]>(join(step, "evidence.json"));
      const observed = readJson(join(step, "exit.json"));
      assert.equal(stdout.complete, !stalls);
      assert.equal(stdout.length, stalls ? 100 : 201);
      assert.equal(observed.process_exit, 0);
      assert.equal(fs.lstatSync(join(step, "stdout")).size, stdout.length);
    },
  );
}

test("atomic no-replace publication crash accounts one name", (t) => {
  const { store, setCapacity, spawnArgs } = fixture(t);
  setCapacity(1);
  store.locked(() => store.gate(0));
  const budget = store.policy().deletion_budget;
  const free = MIB - budget - fileBytes(store.root);
  const target = join(store.root, "maximum.json");
  const length = free - encode({ data: "" }).length;
  const child = spawnSync(
    process.execPath,
    spawnArgs(`
    const rename = io.renameNew;
    io.renameNew = (...args) => {
      rename(...args);
      if (args[1] === ${JSON.stringify(target)}) process.exit(75);
    };
    store.put(${JSON.stringify(target)}, { data: "a".repeat(${length}) });
  `),
    { encoding: "utf8" },
  );
  assert.equal(child.status, 75, child.stderr);
  assert.equal(fs.lstatSync(target).size, free);
  assert.ok(!names(store.root).some((name) => name.endsWith(".stage")));
  assert.equal(fileBytes(store.root) + budget, MIB);
  assert.throws(() => publish(target, Buffer.alloc(0)), { code: "EEXIST" });
  assert.equal(fs.lstatSync(target).size, free);
});

test("reservation admission counts other runs", (t) => {
  const { store, setCapacity, start } = fixture(t);
  setCapacity(1);
  const first = start("qa-first");
  start("qa-second");
  assert.throws(() => start("qa-third"), /exhausted/);
  assert.ok(!info(join(store.runs, "qa-third")));
  store.put(join(first, "released.json"), { timestamp: 1 }, "qa-first", true);
  store.release("qa-first");
  start("qa-third");
  assert.equal(
    store.capacity().retention_reserved,
    store.policy().deletion_budget,
  );
});

test("unverified release records retain the run budget and evidence protection", (t) => {
  const { store, start } = fixture(t);
  const run = "qa-release";
  const folder = start(run);
  const marker = join(folder, "released.json");
  const reference = join(folder, "valid-reference.json");
  const protectedRun = () => {
    assert.ok(store.capacity().run_reserved > 0);
    assert.equal(store.protectReason(run), "active or unresolved");
  };
  assert.equal(store.releaseStatus(run), "absent");
  protectedRun();
  for (const text of [
    "{",
    "{}",
    '{"reason":"execution-not-started"}',
    '{"timestamp":"1"}',
    '{"timestamp":1,"reason":"unknown"}',
    '{"timestamp":1,"timestamp":2}',
  ]) {
    fs.writeFileSync(marker, text);
    assert.equal(store.releaseStatus(run), "unverified", text);
    protectedRun();
  }
  fs.unlinkSync(marker);
  fs.mkdirSync(marker);
  assert.equal(store.releaseStatus(run), "unverified");
  protectedRun();
  fs.rmdirSync(marker);
  fs.writeFileSync(reference, '{"timestamp":1}');
  fs.symlinkSync(reference, marker);
  assert.equal(store.releaseStatus(run), "unverified");
  assert.equal(store.protectReason(run), "active or unresolved");
  assert.throws(
    () => store.capacity(),
    /Unexpected entry in the managed results/,
  );
  fs.unlinkSync(marker);

  fs.writeFileSync(marker, '{ "timestamp": 1.0 }\n');
  assert.equal(store.releaseStatus(run), "released");
  assert.equal(store.capacity().run_reserved, 0);
  assert.equal(store.protectReason(run), null);
  const read = fs.readSync;
  const unreadable = t.mock.method(
    fs,
    "readSync",
    (...args: Parameters<typeof read>) =>
      fs.readlinkSync(`/proc/self/fd/${args[0]}`) === marker
        ? fail("EIO")
        : read(...args),
  );
  assert.equal(store.releaseStatus(run), "unverified");
  protectedRun();
  unreadable.mock.restore();
  assert.equal(fs.readFileSync(marker, "utf8"), '{ "timestamp": 1.0 }\n');
});

test("two processes compete for one remaining reservation", async (t) => {
  const { setCapacity, start, spawnArgs } = fixture(t);
  setCapacity(1);
  start("qa-holding");
  const outcomes = await Promise.all(
    ["qa-left", "qa-right"].map(
      (run) =>
        new Promise<number | null>((resolve, reject) => {
          const child = spawn(
            process.execPath,
            spawnArgs(`
      try {
        store.startRun(${JSON.stringify(run)}, policy => ({ policy }));
      } catch (error) {
        if (!error.message.includes("capacity")) throw error;
        process.exit(21);
      }
    `),
            { stdio: "ignore" },
          );
          child.once("error", reject);
          child.once("close", resolve);
        }),
    ),
  );
  assert.deepEqual(outcomes.sort(), [0, 21]);
});

test("YAML preserves defaults, units, and relative tool paths", (t) => {
  const { store } = fixture(t);
  const missing = join(dirname(store.configPath), "missing.yml");
  assert.throws(() => config(missing, true), /configuration does not exist/);
  const [builtIn] = config(missing, false);
  fs.writeFileSync(store.configPath, "# no overrides\n");
  const [empty] = config(store.configPath, true);
  assert.equal(empty.capacity_bytes, builtIn.capacity_bytes);
  assert.equal(empty.private_raw_seconds, builtIn.private_raw_seconds);
  assert.equal(empty.shareable_copy_seconds, builtIn.shareable_copy_seconds);

  const yaml =
    "tools:\n  hive: tools/hive\n  dolt: /tools/dolt\nqa:\n  suite: smoke\nresults:\n  capacity_mib: 1\n  private_raw_retention_days: 2\n";
  fs.writeFileSync(store.configPath, yaml);
  const [policy, tools, defaults] = config(store.configPath, true);
  assert.equal(policy.config_sha256, hash(Buffer.from(yaml)));
  assert.equal(policy.capacity_bytes, MIB);
  assert.equal(policy.private_raw_seconds, 2 * 86400);
  assert.equal(policy.shareable_copy_seconds, 30 * 86400);
  assert.equal(policy.deletion_budget, builtIn.deletion_budget);
  assert.deepEqual(defaults, { suite: "smoke" });
  const paths = toolPaths(tools, store.configPath);
  assert.equal(paths.hive, join(dirname(store.configPath), "tools/hive"));
  assert.equal(paths.dolt, "/tools/dolt");
});

test("YAML rejects ambiguous keys, structures and values", (t) => {
  const { store } = fixture(t);
  const invalid: Array<[string, RegExp]> = [
    ["qa: {}\nqa: {}\n", /Invalid QA YAML.*unique/],
    ['qa:\n  suite: smoke\n  "suite": regression\n', /Invalid QA YAML.*unique/],
    ["unknown: {}\n", /root\.unknown/],
    ["tools:\n  executable: ./hive\n", /tools\.executable/],
    ["results:\n  capacity_mb: 10\n", /results\.capacity_mb/],
    ["qa:\n  true: smoke\n", /qa keys must be strings/],
    ["- qa\n", /root must be a mapping/],
    ["tools: null\n", /tools must be a mapping/],
    ["qa: [smoke]\n", /qa must be a mapping/],
    ["qa: &qa {suite: smoke}\ntools: *qa\n", /tools must be a mapping/],
    ["qa: {suite: !local smoke}\n", /Invalid QA YAML/],
    ["qa: {}\n---\nresults: {}\n", /Invalid QA YAML.*multiple documents/i],
    ["tools:\n  hive: true\n", /tools\.hive must be a string/],
    ["qa:\n  suite: null\n", /qa\.suite must be a string/],
    ['results:\n  capacity_mib: "1"\n', /results\.capacity_mib.*MiB/],
    ["results:\n  capacity_mib: 1.0\n", /results\.capacity_mib.*MiB/],
    ["results:\n  capacity_mib: 1 GiB\n", /results\.capacity_mib.*MiB/],
    [
      "results:\n  capacity_mib: 9007199254740993\n",
      /results\.capacity_mib.*MiB/,
    ],
    [
      "results:\n  private_raw_retention_days: 0\n",
      /results\.private_raw_retention_days.*days/,
    ],
    [
      "results:\n  shareable_copy_retention_days: 3651\n",
      /results\.shareable_copy_retention_days.*days/,
    ],
  ];
  for (const [yaml, diagnosis] of invalid) {
    fs.writeFileSync(store.configPath, yaml);
    assert.throws(() => config(store.configPath, true), diagnosis, yaml);
  }
});

test("YAML policy updates keep the policy path bound to the current root", (t) => {
  const { store } = fixture(t);
  fs.writeFileSync(store.configPath, "results:\n  capacity_mib: 1.0\n");
  assert.ok(store.capacity().deferred);
  assert.match(
    store.capacity().config_error ?? "",
    /Invalid result policy value/,
  );
  const otherPath = join(dirname(store.root), "other.yml");
  const other = new Store(
    dirname(store.root),
    otherPath,
    () => config(otherPath, false)[0],
  );
  assert.throws(() => other.policy(), /different configuration path/);
});
