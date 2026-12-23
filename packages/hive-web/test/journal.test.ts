import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ReadError } from "../server/hive.mjs";
import { openJournal } from "../server/journal.mjs";
import type { PlanningInput, WriteStatus } from "../src/live-contract.ts";

test("a development copy cannot resume requests from the original workspace", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "hive-web-copy-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = root;
  try {
    const actor = "fixture-operator";
    const id = randomUUID();
    const hive = {
      workspaceId: randomUUID(),
      async fingerprint() {
        return "a".repeat(64);
      },
      async apply() {
        throw new ReadError("CLI_UNAVAILABLE");
      },
      async inspect() {
        throw new ReadError("NOT_FOUND");
      },
    };
    const original = await openJournal(hive, actor);
    t.after(() => original.close());
    const result = await original.submit(id, {
      kind: "project",
      name: "Example",
    });
    assert.equal(result.state, "unknown");
    const copy = await openJournal({ ...hive, development: true }, actor);
    t.after(() => copy.close());
    assert.equal(await copy.pending(), null);
    await assert.rejects(copy.retry(id), { code: "NOT_FOUND" });
    await copy.acknowledge(id);
    assert.equal(await original.pending(), id);
  } finally {
    if (previous === undefined) delete process.env.XDG_STATE_HOME;
    else process.env.XDG_STATE_HOME = previous;
    await rm(root, { recursive: true, force: true });
  }
});

test("a lost planning response survives reopening the launcher and reads the original result", async () => {
  const root = await mkdtemp(join(tmpdir(), "hive-web-journal-"));
  const previous = process.env.XDG_STATE_HOME;
  process.env.XDG_STATE_HOME = root;
  try {
    const id = randomUUID();
    const record = "01950000-0000-7000-8000-000000000001";
    const input: PlanningInput = { kind: "project", name: "Synthetic project" };
    const committed: WriteStatus = {
      id,
      kind: "project",
      state: "confirmed",
      record,
      runtimePending: false,
    };
    let executions = 0;
    let receipt = false;
    let runtime = true;
    let previewRefused = false;
    let holdInspection: Promise<void> | undefined;
    const fingerprint = "a".repeat(64);
    const hive = {
      workspaceId: randomUUID(),
      async fingerprint() {
        if (previewRefused) throw new ReadError("INVALID_ARGUMENT");
        return fingerprint;
      },
      async apply() {
        executions++;
        receipt = true;
        runtime = false;
        throw new ReadError("CLI_UNAVAILABLE");
      },
      async inspect(_id: string, _input: PlanningInput, expected: string) {
        assert.equal(expected, fingerprint);
        await holdInspection;
        if (!runtime) throw new ReadError("RUNTIME_UNAVAILABLE");
        if (!receipt) throw new ReadError("NOT_FOUND");
        return committed;
      },
    };
    const journal = await openJournal(hive, "fixture-operator");
    previewRefused = true;
    const refused = await journal.submit(id, input);
    assert.deepEqual(refused, {
      id,
      kind: "project",
      state: "refused",
      code: "INVALID_ARGUMENT",
    });
    assert.equal(await journal.pending(), null);
    assert.equal(executions, 0);
    previewRefused = false;
    const unknown = await journal.submit(id, input);
    assert.equal(unknown.state, "unknown");
    assert.equal(unknown.canRetry, false);
    await assert.rejects(openJournal(hive, "fixture-operator"), {
      code: "JOURNAL_LOCKED",
    });
    await journal.close();
    const resumed = await openJournal(hive, "fixture-operator");
    assert.equal(await resumed.pending(), id);
    await assert.rejects(resumed.submit(id, { ...input, name: "Different" }), {
      code: "REQUEST_CONFLICT",
    });
    runtime = true;
    const inspection = Promise.withResolvers<void>();
    holdInspection = inspection.promise;
    const status = resumed.status(id);
    await assert.rejects(resumed.acknowledge(id), { code: "BUSY" });
    inspection.resolve();
    holdInspection = undefined;
    assert.deepEqual(await status, committed);
    assert.deepEqual(await resumed.retry(id), committed);
    assert.equal(executions, 1);
    await resumed.close();
    runtime = false;
    const unavailable = await openJournal(hive, "fixture-operator");
    assert.deepEqual(await unavailable.status(id), {
      id,
      kind: "project",
      state: "historical",
      code: "RUNTIME_UNAVAILABLE",
    });
    assert.equal(executions, 1);
    await unavailable.acknowledge(id);
    assert.equal(await unavailable.pending(), null);
    await unavailable.close();
  } finally {
    if (previous === undefined) delete process.env.XDG_STATE_HOME;
    else process.env.XDG_STATE_HOME = previous;
    await rm(root, { recursive: true, force: true });
  }
});
