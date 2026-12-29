import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempDisposableSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { lock } from "./control.ts";
import { digest, environment } from "./environment.ts";
import { checkCliArgs } from "./main.ts";

const id = "01900000-0000-7000-8000-000000000001";
const nonce = "01900000-0000-7000-8000-000000000002";
const replacement = "01900000-0000-7000-8000-000000000003";

// Pause the CLI on either side of publishing a launch, so SIGKILL and
// a competing restart can be exercised without depending on scheduler timing.
const cli = `#!/usr/bin/env node
import { existsSync, readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
const root = process.argv[process.argv.indexOf("--workspace")+1];
const state = join(process.env.XDG_STATE_HOME, "hive-dev/workspaces", "${id}");
const server = join(state, "server.json");
const data = {workspace_id:"${id}", workspace_root:root};
const save = nonce => writeFileSync(server, JSON.stringify({...data,nonce,endpoint:{port:33308}}));
const stopNonce = process.env.HIVE_DEV_STOP_NONCE;
if (!process.argv.includes("stop") && stopNonce) throw Error("stop nonce leaked");
async function pause(stage) {
  if (!existsSync("pause")) return;
  writeFileSync(stage, "");
  for (let i = 0; i < 500 && existsSync("pause"); i++) await delay(10);
  if (existsSync("pause")) throw Error("test timeout");
}
if (process.argv.includes("status")) {
  Object.assign(data,{active_root:"matched",development:true,runtime:{endpoint:existsSync(server)?"recorded":"unrecorded"}});
} else if (process.argv.includes("start")) {
  await pause("starting");
  save(existsSync("swap")?"${replacement}":"${nonce}");
  Object.assign(data,{state:"running",port:33308,verification:{endpoint:"owned_loopback_listener_verified"},
    reader_password_file:join(state,"run-${nonce}","reader-password")});
} else if (process.argv.includes("stop")) {
  if (existsSync("swap")) save("${replacement}");
  writeFileSync("stop-nonce",String(stopNonce));
  if (JSON.parse(readFileSync(server,"utf8")).nonce!==stopNonce) process.exit(1);
  unlinkSync(server);
  await pause("stopping");
  Object.assign(data,{state:"stopped",process_exit:"pidfd_verified"});
} else process.exit(2);
console.log(JSON.stringify({ok:true,data}));
`;

function fixture(base: string) {
  const checkout = join(base, "checkout");
  const context = environment({
    HOME: base,
    PATH: [dirname(process.execPath), "/usr/bin"].join(":"),
    HIVE_DEV_STOP_NONCE: replacement,
  });
  const { root, workspace } = context;
  const state = join(context.env.XDG_STATE_HOME, "hive-dev/workspaces", id);
  const server = join(state, "server.json");
  const receipt = join(root, "owned.json");
  mkdirSync(state, { recursive: true, mode: 0o700 });
  mkdirSync(workspace, { recursive: true, mode: 0o700 });
  writeFileSync(join(workspace, "marker"), "fixture");
  cpSync(import.meta.dirname, join(checkout, "scripts/dev"), {
    recursive: true,
  });
  const binary = join(checkout, "target/mise-dev/hive");
  mkdirSync(dirname(binary), { recursive: true });
  writeFileSync(binary, cli, { mode: 0o700 });

  function start(action: "connect" | "stop") {
    const child = spawn(
      process.execPath,
      [
        "--input-type=module",
        "--eval",
        `
      import {lock} from "./scripts/dev/control.ts";
      import {lifecycle} from "./scripts/dev/lifecycle.ts";
      const context=JSON.parse(process.argv[1]);
      const locks=[context.root,process.cwd()].map(lock);
      if (locks.some(l=>!l.acquired)) throw Error("busy");
      const changes=lifecycle(context,locks.map(l=>l.fd));
      const result=await ${action === "connect" ? 'changes.connect("/fixture/dolt")' : "changes.stop()"};
      console.log(JSON.stringify(result));
    `,
        JSON.stringify(context),
      ],
      { cwd: checkout, env: context.env },
    );
    let output = "";
    for (const stream of [child.stdout, child.stderr])
      stream.on("data", (part) => {
        output += part;
      });
    const closed = once(child, "exit");
    return { child, closed, output: () => output };
  }
  async function run(action: "connect" | "stop", success = true) {
    const job = start(action);
    const [code] = await job.closed;
    assert.equal(code, success ? 0 : 1, job.output());
    return job.output();
  }
  function busy(path: string) {
    const guard = lock(path);
    guard.close();
    return !guard.acquired;
  }
  async function interrupt(action: "connect" | "stop") {
    const pause = join(root, "pause");
    writeFileSync(pause, "");
    const job = start(action);
    try {
      const marker = join(root, action === "connect" ? "starting" : "stopping");
      await until(() => existsSync(marker));
      job.child.kill("SIGKILL");
      assert.equal((await job.closed)[1], "SIGKILL");
      assert.ok(busy(root));
      assert.ok(busy(checkout));
    } finally {
      unlinkSync(pause);
    }
    await until(() => !busy(root) && !busy(checkout));
  }
  return { server, receipt, root, run, interrupt };
}

async function until(done: () => boolean) {
  for (let i = 0; i < 300; i++) {
    if (done()) return;
    await delay(10);
  }
  assert.fail("lifecycle operation did not reach expected state");
}

test("supervisor death during start and stop preserves receipt and lock ordering", async () => {
  using base = mkdtempDisposableSync(join(tmpdir(), "dev-interrupt-"));
  const { server, receipt, root, run, interrupt } = fixture(base.path);
  await interrupt("connect");
  assert.equal(
    JSON.parse(readFileSync(receipt, "utf8")).hash,
    digest(readFileSync(server)),
  );
  assert.match(await run("connect"), /"owned":true/);
  await interrupt("stop");
  assert.equal(readFileSync(join(root, "stop-nonce"), "utf8"), nonce);
  assert.ok(!existsSync(server) && !existsSync(receipt));
  await run("connect");
  const previous = readFileSync(receipt);
  await run("stop");
  assert.ok(!existsSync(server) && !existsSync(receipt));
  for (const action of ["stop", "connect"] as const) {
    writeFileSync(receipt, previous);
    await run(action);
    if (action === "connect") await run("stop");
    assert.ok(!existsSync(server) && !existsSync(receipt));
  }
});

test("never claim a replacement or send it an unguarded stop", async () => {
  using base = mkdtempDisposableSync(join(tmpdir(), "dev-swap-"));
  const { server, receipt, root, run } = fixture(base.path);
  const swap = join(root, "swap");
  writeFileSync(swap, "");
  assert.match(await run("connect", false), /Could not verify/);
  assert.ok(!existsSync(receipt));
  assert.match(await run("connect"), /"owned":false/);
  await run("stop");
  assert.ok(existsSync(server));
  assert.ok(!existsSync(join(root, "stop-nonce")));
  unlinkSync(swap);
  unlinkSync(server);
  await run("connect");
  writeFileSync(swap, "");
  await run("stop", false);
  assert.equal(readFileSync(join(root, "stop-nonce"), "utf8"), nonce);
  assert.equal(JSON.parse(readFileSync(server, "utf8")).nonce, replacement);
  assert.ok(existsSync(receipt));
  assert.match(await run("stop", false), /Dolt launch changed/);
});

test("dev:cli accepts workspace as a value without allowing lifecycle or target overrides", () => {
  checkCliArgs(["--json", "area", "create", "--name", "workspace"]);
  checkCliArgs(["--project", "workspace", "issue", "list"]);
  checkCliArgs(["--format", "json", "workspace", "status"]);
  checkCliArgs(["--agent", "workspace", "status"]);
  for (const args of [
    ["--agent", "workspace", "stop"],
    ["--project", "workspace", "workspace", "start"],
    ["workspace", "--json", "stop"],
    ["area", "tree", "--workspace=/other"],
    ["--work-root", "workspace", "issue", "list"],
  ]) {
    assert.throws(() => checkCliArgs(args), /Manage its lifecycle/);
  }
});
