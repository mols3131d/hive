import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ReadError } from "../server/hive.mjs";
import { openJournal } from "../server/journal.mjs";
import type { PlanningInput, WriteStatus } from "../src/live-contract.ts";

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
    const hive = {
      workspaceId: randomUUID(),
      async apply() {
        executions++;
        receipt = true;
        runtime = false;
        throw new ReadError("CLI_UNAVAILABLE");
      },
      async inspect() {
        if (!runtime) throw new ReadError("RUNTIME_UNAVAILABLE");
        if (!receipt) throw new ReadError("NOT_FOUND");
        return committed;
      },
    };
    const journal = await openJournal(hive, "fixture-operator");
    const unknown = await journal.submit(id, input);
    assert.equal(unknown.state, "unknown");
    assert.equal(unknown.canRetry, false);
    const resumed = await openJournal(hive, "fixture-operator");
    assert.equal(await resumed.pending(), id);
    await assert.rejects(resumed.submit(id, { ...input, name: "Different" }), {
      code: "REQUEST_CONFLICT",
    });
    runtime = true;
    assert.deepEqual(await resumed.status(id), committed);
    assert.deepEqual(await resumed.retry(id), committed);
    assert.equal(executions, 1);
    await resumed.acknowledge(id);
    assert.equal(await resumed.pending(), null);
  } finally {
    if (previous === undefined) delete process.env.XDG_STATE_HOME;
    else process.env.XDG_STATE_HOME = previous;
    await rm(root, { recursive: true, force: true });
  }
});
