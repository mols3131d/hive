import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempDisposableSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type TestContext, test } from "node:test";
import { fileURLToPath } from "node:url";
import { inspectWorkflow, parseHostSkills } from "../server/workflow.ts";
import { taskDetailSchema } from "../src/live-contract.ts";

const workspace = "01950000-0000-7000-8000-000000000001";
const record = "01950000-0000-7000-8000-000000000002";
const artifact = "01950000-0000-7000-8000-000000000003";
const other = "01950000-0000-7000-8000-000000000004";
const commit = "a".repeat(32);
const context = { workspace_id: workspace, db_commit: commit };
const schema = {
  name: "검토",
  artifacts: ["계획.md", "結果.md", "结论.md"],
  skills: ["hivetask-rpi", "review", "extra"],
};

function step(args: string[], data: unknown, metadata: object = context) {
  return {
    args: [...args, "--workspace-id", workspace],
    response: { ok: true, data, context: metadata },
  };
}

// Give the real launcher a private bundle and a scripted CLI. Each request
// must consume exactly its expected calls, with no implicit additional scopes.
async function start(t: TestContext) {
  const folder = mkdtempDisposableSync(join(tmpdir(), "hive-web-adapter-"));
  t.after(() => folder.remove());
  const root = folder.path;
  const cli = join(root, "hive.ts");
  const queue = join(root, "queue.json");
  cpSync(new URL("../server", import.meta.url), join(root, "server"), {
    recursive: true,
  });
  cpSync(
    new URL("../src/live-contract.ts", import.meta.url),
    join(root, "src/live-contract.ts"),
  );
  symlinkSync(
    fileURLToPath(new URL("../../../node_modules/", import.meta.url)),
    join(root, "node_modules"),
  );
  mkdirSync(join(root, "dist/assets"), { recursive: true });
  writeFileSync(join(root, "dist/index.html"), "<head></head>");
  writeFileSync(
    cli,
    `#!/usr/bin/env node
import * as fs from "node:fs";
import assert from "node:assert/strict";
const [next, ...rest] = JSON.parse(fs.readFileSync("queue.json", "utf8"));
const args = process.argv.slice(2);
if (args[1] === "config") {
  const path = args[4];
  assert.equal(fs.statSync(path).mode & 0o777, 0o600);
  fs.writeFileSync("snapshot-path", path);
  args[4] = JSON.parse(fs.readFileSync(path, "utf8"));
  assert.deepEqual(args, ["--json", ...next.args]);
} else {
  assert.deepEqual(args, ["--json", "--workspace", process.cwd(), ...next.args]);
}
fs.writeFileSync("queue.json", JSON.stringify(rest));
console.log(JSON.stringify(next.response));
`,
    { mode: 0o700 },
  );
  writeFileSync(
    queue,
    JSON.stringify([
      {
        args: ["workspace", "status"],
        response: {
          ok: true,
          data: { workspace_id: workspace, storage_schema_version: 4 },
        },
      },
    ]),
  );
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  const address = listener.address();
  assert.ok(address && typeof address !== "string");
  listener.close();
  const server = spawn(
    process.execPath,
    [
      join(root, "server/launch.mjs"),
      "--workspace",
      root,
      "--hive-bin",
      cli,
      "--port",
      String(address.port),
      "--host-skill",
      "missing:review",
      "--host-skill",
      "loaded:hivetask-rpi",
      "--host-skill",
      "conflict:unrelated",
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  const closed = once(server, "close");
  t.after(async () => {
    server.kill();
    await closed;
  });
  const [line] = await Promise.race([
    once(server.stdout, "data", { signal: AbortSignal.timeout(5000) }),
    closed,
  ]);
  assert.match(String(line), /Hive Web/);
  const get = (path: string, token: string) =>
    fetch(`http://127.0.0.1:${address.port}/api/${path}`, {
      headers: { "X-Hive-Web-Session": token },
    });
  const { token } = await (await get("session", "connect")).json();
  return async (path: string, steps: unknown[], status = 200) => {
    writeFileSync(queue, JSON.stringify(steps));
    const response = await get(path, token);
    const result = await response.json();
    assert.deepEqual(JSON.parse(readFileSync(queue, "utf8")), []);
    assert.equal(response.status, status, JSON.stringify(result));
    const pathFile = join(root, "snapshot-path");
    if (existsSync(pathFile))
      assert.equal(existsSync(readFileSync(pathFile, "utf8")), false);
    return result;
  };
}

test("Task detail preserves the saved definition, authorized bindings and local observations", async (t) => {
  const read = await start(t);
  const task = {
    id: record,
    number: 42,
    area_id: other,
    type: "task",
    status: "todo",
    title: "Example",
    body: "Task body",
    revision: "t1",
  };
  const args = ["task", "show", record];
  const path = `task/${record}?commit=${commit}`;
  const metadata = { ...context, scope: "task" };
  const projects = { items: [other], truncated: false };
  const documents = [
    { name: "계획.md", state: "bound", artifact_id: artifact, revision: "a1" },
    { name: "結果.md", state: "unwritten" },
    {
      name: "结论.md",
      state: "restricted",
      artifact_id: other,
      revision: "hidden",
      body: "private",
    },
  ];
  const details = { task: { ...task, schema, documents }, projects };
  const result = await read(path, [
    step(args, details, metadata),
    {
      args: [
        "config",
        "task-schema",
        "--snapshot",
        schema,
        "--host-skill",
        "loaded:hivetask-rpi",
        "--host-skill",
        "missing:review",
      ],
      response: {
        ok: true,
        command: "config task-schema",
        data: {
          schema,
          disabled_skills: ["hivetask-rpi"],
          host_skills: { review: "missing", "hivetask-rpi": "loaded" },
        },
      },
    },
  ]);
  assert.deepEqual(taskDetailSchema.parse(result), result);
  assert.deepEqual(result, {
    body: task.body,
    acceptanceCriteria: null,
    projects: [other],
    projectsTruncated: false,
    workflow: {
      schema,
      documents: [
        {
          name: "계획.md",
          state: "bound",
          artifactId: artifact,
          revision: "a1",
        },
        { name: "結果.md", state: "unwritten" },
        { name: "结论.md", state: "restricted" },
      ],
      disabledSkills: ["hivetask-rpi"],
      hostSkills: [
        { name: "hivetask-rpi", status: "loaded" },
        { name: "review", status: "missing" },
      ],
    },
  });
  result.workflow.documents[2].artifactId = other;
  assert.equal(taskDetailSchema.safeParse(result).success, false);
  const legacy = await read(path, [step(args, { task, projects }, metadata)]);
  assert.equal(legacy.workflow, null);
  assert.deepEqual(
    await read(
      path,
      [step(args, details, { ...metadata, scope: "area" })],
      503,
    ),
    { error: "SCOPE_MISMATCH" },
  );
  assert.deepEqual(
    await read(
      path,
      [step(args, details, { ...metadata, workspace_id: other })],
      503,
    ),
    { error: "WORKSPACE_CHANGED" },
  );
  documents.reverse();
  assert.deepEqual(await read(path, [step(args, details, metadata)], 503), {
    error: "INVALID_RESPONSE",
  });
});

test("host reports must be explicit and unique and schema 3 cannot supply bindings", async () => {
  for (const bad of [
    ["unknown:review"],
    ["loaded:../review"],
    ["loaded:"],
    ["loaded:review", "missing:review"],
  ])
    assert.throws(() => parseHostSkills(bad), /--host-skill/);
  const observed = parseHostSkills([]);
  const run = async () => ({
    command: "config task-schema",
    data: { schema, host_skills: {}, disabled_skills: [] },
  });
  const data = await inspectWorkflow({ schema }, 3, observed, run);
  assert.deepEqual(data, {
    schema,
    documents: null,
    hostSkills: [],
    disabledSkills: [],
  });
  const documents = schema.artifacts.map((name) => ({
    name,
    state: "unwritten" as const,
  }));
  await assert.rejects(
    inspectWorkflow({ schema, documents }, 3, observed, run),
    /storage version/,
  );
  await assert.rejects(
    inspectWorkflow({ schema }, 4, observed, run),
    /storage version/,
  );
  await assert.rejects(
    inspectWorkflow({ documents }, 4, observed, run),
    /Unexpected Task documents/,
  );
  for (const mismatch of [
    { schema: { ...schema, name: "replaced" } },
    { host_skills: { review: "missing" } },
    { disabled_skills: ["absent"] },
  ]) {
    await assert.rejects(
      inspectWorkflow({ schema }, 3, observed, async () => {
        const response = await run();
        return { ...response, data: { ...response.data, ...mismatch } };
      }),
    );
  }
});

test("report reads verify the scoped listing on every page and reveal only authorized bodies", async (t) => {
  const read = await start(t);
  const reports = `reports/${record}?commit=${commit}`;
  const report = `report/${record}/${artifact}?commit=${commit}`;
  const item = { id: artifact, title: "Report" };
  const page = {
    items: [item],
    next_cursor: null,
    truncated: false,
    observed_revision: commit,
  };
  const list = (kind: string) => [
    "artifact",
    "list",
    "--scope",
    `${kind}:${record}`,
    "--limit",
    "100",
  ];
  for (const kind of ["task", "area", "project", "resource"]) {
    const query = kind === "task" ? "" : `&kind=${kind}`;
    assert.deepEqual(await read(reports + query, [step(list(kind), page)]), {
      items: [item],
    });
  }
  for (const query of ["kind=issue", "kind=task&kind=area", "scope=task:42"]) {
    assert.deepEqual(await read(`${report}&${query}`, [], 400), {
      error: "INVALID_REQUEST",
    });
  }

  const primary = `area:${record}`;
  const additional = `resource:${other}`;
  const path = `${report}&kind=area`;
  const first = step(list("area"), {
    ...page,
    items: [],
    next_cursor: "next",
    truncated: true,
  });
  const next = [...list("area"), "--cursor", "next"];
  const show = ["artifact", "show", artifact, "--scope", primary];
  const body = { ...item, body: "Readable Markdown" };
  const shown = { artifact: body, observed_revision: commit };
  assert.deepEqual(
    await read(
      path,
      [
        first,
        step(next, page),
        {
          args: [...show, "--workspace-id", workspace],
          response: {
            ok: false,
            error: { code: "UNAUTHORIZED", message: additional },
          },
        },
      ],
      403,
    ),
    { error: "UNAUTHORIZED" },
  );
  assert.deepEqual(
    await read(
      `${path}&scope=${additional}&scope=${additional}&scope=${primary}`,
      [first, step(next, page), step([...show, "--scope", additional], shown)],
    ),
    body,
  );
  assert.deepEqual(
    await read(path, [step(list("area"), { ...page, items: [] })], 404),
    { error: "NOT_FOUND" },
  );
  assert.deepEqual(
    await read(
      path,
      [first, step(next, { ...page, observed_revision: "b".repeat(32) })],
      503,
    ),
    { error: "SNAPSHOT_CHANGED" },
  );
  assert.deepEqual(
    await read(
      path,
      [
        step(list("area"), page),
        step(show, shown, { ...context, scope: "task" }),
      ],
      503,
    ),
    { error: "SCOPE_MISMATCH" },
  );
  assert.deepEqual(
    await read(
      path,
      [
        step(list("area"), page),
        step(show, shown, { ...context, db_commit: "b".repeat(32) }),
      ],
      503,
    ),
    { error: "SNAPSHOT_CHANGED" },
  );
});
