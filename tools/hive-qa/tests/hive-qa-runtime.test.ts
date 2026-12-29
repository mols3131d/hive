import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const tool = join(import.meta.dirname, "..");
const env = { ...process.env };
delete env.NODE_OPTIONS;

const inspect = (code: string) => [
  "--import",
  `data:text/javascript,${encodeURIComponent(code)}`,
];

for (const cli of ["hive-qa.ts", "hive-wsl-qa.ts"]) {
  test(`${cli} describes setup before loading the backend`, (t) => {
    const base = fs.mkdtempSync(join(tmpdir(), "hive-qa-runtime-"));
    t.after(() => fs.rmSync(base, { recursive: true }));
    fs.mkdirSync(join(base, "src/platform"), { recursive: true });
    fs.copyFileSync(join(tool, cli), join(base, cli));
    fs.copyFileSync(
      join(tool, "src/platform/runtime.ts"),
      join(base, "src/platform/runtime.ts"),
    );
    const result = spawnSync(
      process.execPath,
      ["--no-experimental-ffi", join(base, cli), "--help"],
      { encoding: "utf8", env },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, "");
    assert.match(result.stdout, /Usage: node/);
    assert.match(result.stdout, /26\.1\.0/);
    assert.match(result.stdout, /--experimental-ffi/);
    assert.match(result.stdout, /Ubuntu WSL2/);
    if (cli === "hive-wsl-qa.ts") {
      assert.match(result.stdout, /supplies --agent/);
      assert.doesNotMatch(result.stdout, /--(?:agent-)?role/);
    }
  });

  const diagnostics = [
    {
      label: "FFI disabled",
      args: ["--no-experimental-ffi"],
      match: /node:ffi is disabled.*--experimental-ffi.*--no-experimental-ffi/,
    },
    {
      label: "old Node version",
      args: inspect(
        "Object.defineProperty(process.versions,'node',{value:'26.0.0'})",
      ),
      match: /Use Node\.js 26\.1\.0 or newer \(found v26\.0\.0\)/,
    },
    {
      label: "unsupported architecture",
      args: inspect("Object.defineProperty(process,'arch',{value:'ia32'})"),
      match: /Use 64-bit Ubuntu WSL2/,
    },
    {
      label: "Node built without FFI",
      args: inspect(
        "Object.defineProperty(process,'config',{value:{variables:{node_use_ffi:false}}})",
      ),
      match: /Use a Node\.js build with node:ffi support.*--experimental-ffi/,
    },
  ];
  if (process.versions.node === "26.1.0") {
    diagnostics.push({
      label: "minimum Node without the FFI flag",
      args: [],
      match: /node:ffi is disabled.*--experimental-ffi/,
    });
  }
  for (const { label, args, match } of diagnostics) {
    test(`${cli} reports ${label} before touching the workspaces root`, (t) => {
      const base = fs.mkdtempSync(join(tmpdir(), "hive-qa-diagnostic-"));
      t.after(() => fs.rmSync(base, { recursive: true }));
      const command =
        cli === "hive-qa.ts" ? ["run"] : ["--sandbox", "probe", "run"];
      const result = spawnSync(
        process.execPath,
        [...args, join(tool, cli), "--workspaces-root", base, ...command],
        {
          encoding: "utf8",
          env,
        },
      );
      assert.equal(result.status, 1, result.stderr);
      assert.equal(result.stdout, "");
      assert.match(result.stderr, match);
      assert.equal(result.stderr.trim().split("\n").length, 1);
      assert.deepEqual(fs.readdirSync(base), []);
    });
  }
}

test("sandbox state uses the registered UUID and rejects legacy state before launch", async (t) => {
  const { Sandbox } = await import("../src/sandbox/sandbox.ts");
  const root = fs.mkdtempSync(join(tmpdir(), "hive-qa-state-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const qa = new Sandbox(root, "sample", "managed", async () =>
    assert.fail("Unexpected fixture invocation"),
  );
  const id = "01900000-0000-7000-8000-000000000001";
  qa.meta.workspace_id = id;
  const state = join(root, ".local/state/hive");
  const current = join(state, "workspaces", id);
  fs.mkdirSync(current, { recursive: true });
  assert.equal(qa.workspaceState(), current);
  assert.equal(fs.existsSync(join(state, "v2")), false);
  fs.mkdirSync(join(state, "v2"));
  assert.throws(() => qa.workspaceState(), /Legacy Hive state/);
});

test("named diagnostics retain only bounded event fields and original stderr line numbers", async () => {
  const { diagnosticSummary } = await import("../src/platform/diagnostics.ts");
  const base = {
    version: 1,
    event: "hive.diagnostic",
    invocation_id: "0123456789abcdef",
    caller: "agent",
    stage: "operation",
    outcome: "success",
    elapsed_us: 0,
    response_written: true,
  };
  const entry = (fields: object) => JSON.stringify({ ...base, ...fields });
  const stderr = Buffer.from(
    [
      "ordinary canary",
      entry({ detail: "canary" }),
      entry({ stage: "canary" }),
      entry({ version: 2 }),
      entry({ caller: "canary" }),
      entry({ caller: undefined, role: "operator" }),
      entry({ stage: "parse" }),
      entry({ invocation_id: "canary" }),
      entry({ elapsed_us: -1 }),
      entry({ response_written: "true" }),
      entry({ outcome: "failure", error_code: "canary" }),
      entry({ outcome: "failure", error_code: "UNKNOWN_WRITE_OUTCOME" }),
      entry({ outcome: "uncertain", error_code: "UNAUTHORIZED" }),
      entry({ error_code: "INVALID_CONFIG" }),
      entry({ padding: "a".repeat(4096) }),
      "{",
    ].join("\n"),
  );
  const original = Buffer.from(stderr);
  const summary = diagnosticSummary(stderr);
  assert.deepEqual(stderr, original);
  assert.equal(summary.events.length, 1);
  assert.equal(summary.events[0].line, 2);
  assert.equal(summary.events[0].caller, "agent");
  assert.ok(!("role" in summary.events[0]));
  assert.doesNotMatch(JSON.stringify(summary), /canary/);
  for (const fields of [
    {
      stage: "parse",
      caller: undefined,
      outcome: "failure",
      error_code: "INVALID_ARGUMENT",
    },
    {
      stage: "commit",
      caller: "operator",
      outcome: "uncertain",
      error_code: "COMMIT_UNCERTAIN",
      response_written: false,
    },
  ]) {
    const event = diagnosticSummary(Buffer.from(`${entry(fields)}\n`))
      .events[0];
    assert.equal(event.caller, fields.caller);
    assert.equal(event.outcome, fields.outcome);
    assert.equal(event.error_code, fields.error_code);
    assert.equal(event.response_written, fields.response_written ?? true);
  }
  const line = entry({});
  const count = (s: string) => diagnosticSummary(Buffer.from(s)).events.length;
  assert.equal(count(line), 0);
  assert.equal(count(`${line.padEnd(4095)}\n`), 1);
  assert.equal(count(`${line.padEnd(4096)}\n`), 0);
  assert.deepEqual(diagnosticSummary(Buffer.from(`${line}\n`.repeat(2))), {
    events: [],
    ambiguous: true,
  });
});

test("only the opted-in manual Hive process receives diagnostics", async () => {
  const { manualHive } = await import("../src/sandbox/manual-hive.ts");
  const envs: (NodeJS.ProcessEnv | undefined)[] = [];
  const reader = { HIVE_DOLT_USER: "fixture" };
  const raw: [number, Buffer, Buffer] = [
    6,
    Buffer.from("{}"),
    Buffer.from("ordinary stderr"),
  ];
  const fixture: Parameters<typeof manualHive>[0] = {
    root: "/qa",
    work: "/qa/work",
    workspace: "/qa/ws",
    hive: "/qa/bin/hive",
    reader: () => reader,
    target: () => [],
    verifyScope: async (env) => {
      assert.deepEqual(env, { HIVE_DOLT_USER: "fixture" });
    },
    invoke: async (_name, args, _cwd, env) => {
      assert.deepEqual(args, [
        "/qa/bin/hive",
        "--json",
        "--agent",
        "--work-root",
        "/qa/work",
        "--workspace",
        "/qa/ws",
        "artifact",
        "list",
      ]);
      envs.push(env);
      return raw;
    },
  };
  for (const mode of [false, true, false])
    assert.equal(await manualHive(fixture, ["artifact", "list"], mode), raw);
  for (const option of ["--role", "--agent-role"])
    await assert.rejects(
      manualHive(fixture, ["artifact", "list", option, "queen"]),
      /not allowed/,
    );
  assert.deepEqual(envs, [
    reader,
    { ...reader, HIVE_DIAGNOSTICS: "1" },
    reader,
  ]);
});

test("handoff proof rejects body fragments in both streams and ambiguous order", async (t) => {
  const { checkedOutput, requireOrder } = await import("./handoff-evidence.ts");
  const dir = fs.mkdtempSync(join(tmpdir(), "handoff-evidence-"));
  t.after(() => fs.rmSync(dir, { recursive: true }));
  const write = (suffix: string, body: string) =>
    fs.writeFileSync(join(dir, `01-probe.${suffix}`), body);
  const check = () =>
    checkedOutput(dir, "probe", ["batch-canary", "sample-canary"]);
  write("command.json", "{}");
  write("exit", "6\n");
  write("stderr", "");
  write(
    "stdout",
    JSON.stringify({ error: { code: "UNAUTHORIZED", message: "denied" } }),
  );
  assert.equal(check().exit, "6\n");
  write("stderr", "sample-canary");
  assert.throws(check, /Unexpected body disclosure/);
  write("stderr", "");
  write(
    "stdout",
    JSON.stringify({
      error: { code: "UNAUTHORIZED", message: "denied batch-canary" },
    }),
  );
  assert.throws(check, /Unexpected body disclosure/);
  requireOrder(1n, 2n, 3n);
  assert.throws(() => requireOrder(1n, 3n, 2n), /order/);
  assert.throws(() => requireOrder(1n, 2n, 2n), /order/);
});

test("handoff summaries require the complete original phase and exits", async (t) => {
  const { phaseEvidence, readPhase } = await import("./handoff-evidence.ts");
  const root = fs.mkdtempSync(join(tmpdir(), "handoff-phases-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  for (const [phase, step] of [
    ["start", "assigned"],
    ["record", "claim"],
    ["resume", "context"],
  ]) {
    const dir = join(root, phase);
    fs.mkdirSync(dir);
    const write = (file: string, value: string) =>
      fs.writeFileSync(join(dir, file), value);
    const steps = phase === "resume" ? ["missing-declaration", step] : [step];
    for (const [index, name] of steps.entries()) {
      const prefix = `0${index + 1}-${name}.`;
      write(`${prefix}command.json`, '{"argv":["hive"]}');
      write(`${prefix}stdout`, "{}");
      write(`${prefix}stderr`, "");
      write(`${prefix}exit`, name === "missing-declaration" ? "7\n" : "0\n");
    }
    const { proof } = phaseEvidence(dir, phase, steps.length);
    write("result.json", JSON.stringify({ host: "unverified", proof }));
    const check = () => readPhase(dir, phase);
    assert.equal(check().result.proof.phase, phase);
    assert.throws(() => readPhase(dir, "other"));
    if (phase === "resume") {
      write("01-missing-declaration.exit", "0\n");
      assert.throws(check);
      write("01-missing-declaration.exit", "7\n");
      fs.unlinkSync(join(dir, "02-context.stdout"));
    } else {
      write(`01-${step}.command.json`, '{"argv":["other"]}');
      assert.throws(check);
      for (const file of fs.readdirSync(dir))
        if (file !== "result.json") fs.unlinkSync(join(dir, file));
    }
    assert.throws(check);
  }
});

test("Task approval uses the public operation and a schema-bound v3 fingerprint", async () => {
  const { syntheticCreateInput } = await import("../src/execution/fixture.ts");
  const input = syntheticCreateInput(
    "/synthetic",
    "task",
    "request",
    "workspace",
    "area",
  );
  assert.deepEqual(input.args.slice(0, 2), ["task", "create"]);
  assert.deepEqual(input.args.slice(-4), [
    "--type",
    "task",
    "--builtin",
    "hivetask-rpi-lite",
  ]);
  assert.equal(input.approval.operation, "task.create");
  // Independent compact JSON vector with the stored issue.create operation,
  // absent acceptance and the ordered Lite documents and Skill.
  assert.equal(
    input.fingerprint,
    "112082503d0b6d3cfb90b459568e5432cb381ef09aca05b4580d3057d2d0af77",
  );
  assert.equal(input.approval.fingerprint, input.fingerprint);
});

test("handoff Task reads require exact membership, scope and current state", async () => {
  const { checkTask } = await import("./handoff-evidence.ts");
  const brief = {
    workspace_id: "workspace",
    db_commit: "current",
    area_id: "area",
    project_id: "project",
    task_id: "task",
    revision: "revision",
  };
  const context = {
    workspace_id: "workspace",
    db_commit: "current",
    scope: "task",
  };
  const task = {
    id: "task",
    area_id: "area",
    revision: "revision",
    status: "todo",
  };
  const projects = { items: ["project"], truncated: false };
  const data = { task, projects };
  checkTask({ context, data }, brief);
  for (const change of [
    { projects: { ...projects, items: ["other"] } },
    { projects: { ...projects, items: ["project", "other"] } },
    { projects: { ...projects, truncated: true } },
    { task: { ...task, status: "closed" } },
    { task: { ...task, revision: "stale" } },
    { claim_id: "occupied" },
  ])
    assert.throws(() =>
      checkTask({ context, data: { ...data, ...change } }, brief),
    );
  assert.throws(() =>
    checkTask({ context: { ...context, scope: "project" }, data }, brief),
  );
});
