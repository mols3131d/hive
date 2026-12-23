import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempDisposableSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { lock, request, supervise } from "./control.ts";
import { checkout, digest, directory, environment } from "./environment.ts";
import { runtime } from "./runtime.ts";
import { checkPort } from "./web.ts";

function task(home: string, ...args: string[]) {
  return spawnSync(
    process.execPath,
    [join(checkout, "mise-tasks/dev/_default"), ...args],
    {
      env: { HOME: home, PATH: process.env.PATH },
      encoding: "utf8",
      timeout: 5000,
    },
  );
}

test("legacy state and redirected data paths fail before the build", () => {
  using folder = mkdtempDisposableSync(join(tmpdir(), "dev-layout-"));
  const home = folder.path;
  const config = join(home, ".config/hive-dev");
  mkdirSync(config, { recursive: true });
  const saved = join(config, "selected");
  writeFileSync(saved, "keep");
  symlinkSync("missing", join(config, "v2"));
  const result = task(home);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Legacy hive-dev/);
  assert.equal(readFileSync(saved, "utf8"), "keep");
  assert.equal(existsSync(join(home, ".local")), false);

  const location = join(home, "link");
  symlinkSync(config, location);
  assert.throws(
    () => directory(join(location, "workspace"), true),
    /private local directory/,
  );
  assert.equal(existsSync(join(config, "workspace")), false);
});

test("dev refuses ambiguous actors and ports", () => {
  using folder = mkdtempDisposableSync(join(tmpdir(), "dev-args-"));
  for (const args of [
    ["--port", "80"],
    ["--actor", "  "],
    ["--port", "8244", "--dolt-port", "8244"],
  ]) {
    const result = task(folder.path, ...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /actor|port/);
    assert.equal(existsSync(join(folder.path, ".local")), false);
  }
});

test("an occupied port is never probed as Hive Web", async () => {
  const listener = createServer(() => assert.fail("unexpected connection"));
  listener.listen(0, "127.0.0.1");
  await once(listener, "listening");
  try {
    const address = listener.address();
    assert.ok(address && typeof address !== "string");
    await assert.rejects(checkPort(address.port), /EADDRINUSE/);
    assert.ok(listener.listening);
  } finally {
    listener.close();
  }
});

test("only one supervisor owns startup and stop waits for cleanup", async () => {
  using folder = mkdtempDisposableSync(join(tmpdir(), "dev-control-"));
  const first = lock(folder.path);
  const other = lock(folder.path);
  assert.ok(first.acquired);
  assert.equal(other.acquired, false);
  const cancel = new AbortController();
  const active = await supervise(first.socket, cancel);
  try {
    assert.match((await request(other.socket, "status")).summary, /startup/);
    const stopping = request(other.socket, "stop");
    await once(cancel.signal, "abort");
    active.finish();
    assert.match((await stopping).summary, /stopped/);
  } finally {
    first.close();
    other.close();
  }
  const next = lock(folder.path);
  assert.ok(next.acquired);
  next.close();
});

test("a changed server or missing receipt never authorizes shutdown", async () => {
  using folder = mkdtempDisposableSync(join(tmpdir(), "dev-owner-"));
  const context = environment({
    HOME: folder.path,
    XDG_DATA_HOME: join(folder.path, "data"),
    HIVE_WEB_ACTOR: "inherited",
    HIVE_DOLT_USER: "test",
    HIVE_DOLT_PASSWORD: "test",
  });
  const { env, root, workspace } = context;
  assert.equal(env.HIVE_DEV, "1");
  for (const variable of [
    "HIVE_WEB_ACTOR",
    "HIVE_DOLT_USER",
    "HIVE_DOLT_PASSWORD",
  ]) {
    assert.equal(variable in env, false);
  }
  const hive = runtime(context);
  const id = "01900000-0000-7000-8000-000000000001";
  const path = join(
    env.XDG_STATE_HOME,
    "hive-dev/workspaces",
    id,
    "server.json",
  );
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const record = JSON.stringify({
    workspace_id: id,
    workspace_root: workspace,
    endpoint: { port: 44001 },
  });
  writeFileSync(path, record);
  assert.equal(await hive.stop(), false);
  writeFileSync(
    join(root, "owned.json"),
    JSON.stringify({ id, hash: digest("different launch") }),
  );
  await assert.rejects(hive.stop(), /Dolt launch changed/);
  assert.equal(readFileSync(path, "utf8"), record);
});

test("the Web launcher rejects paths as development bundle names", () => {
  using directory = mkdtempDisposableSync(join(tmpdir(), "dev-selector-"));
  for (const name of ["../dist", directory.path, "web-test00/.."]) {
    const result = spawnSync(
      process.execPath,
      [
        join(checkout, "packages/hive-web/server/launch.mjs"),
        "--workspace",
        directory.path,
        "--hive-bin",
        process.execPath,
        "--dev-bundle",
        name,
      ],
      { env: { HOME: directory.path }, encoding: "utf8", timeout: 5000 },
    );
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Invalid development bundle/);
  }
});

test("cleaning or rebuilding dist cannot change development assets", async () => {
  using folder = mkdtempDisposableSync(join(tmpdir(), "dev-web-"));
  const root = folder.path;
  const web = join(root, "packages/hive-web");
  cpSync(join(checkout, "packages/hive-web/server"), join(web, "server"), {
    recursive: true,
  });
  cpSync(
    join(checkout, "packages/hive-web/src/live-contract.ts"),
    join(web, "src/live-contract.ts"),
  );
  symlinkSync(join(checkout, "node_modules"), join(root, "node_modules"));
  const cli = join(root, "hive");
  writeFileSync(
    cli,
    `#!/usr/bin/env node
console.log(JSON.stringify({ok:true,data:{development:true,workspace_id:"01900000-0000-7000-8000-000000000001"}}));
`,
    { mode: 0o700 },
  );
  const common = join(web, "dist");
  const bundle = join(root, "target/mise-dev/web-Ab12cD");
  for (const [path, label] of [
    [common, "common"],
    [bundle, "development"],
  ]) {
    mkdirSync(join(path, "assets"), { recursive: true });
    writeFileSync(join(path, "index.html"), `<head></head>${label}`);
    writeFileSync(join(path, "assets/app.js"), label);
  }

  for (const dev of [false, true]) {
    const reserve = createServer();
    reserve.listen(0, "127.0.0.1");
    await once(reserve, "listening");
    const address = reserve.address();
    assert.ok(address && typeof address !== "string");
    reserve.close();
    const origin = `http://127.0.0.1:${address.port}`;
    const launcher = spawn(
      process.execPath,
      [
        join(web, "server/launch.mjs"),
        "--workspace",
        root,
        "--hive-bin",
        cli,
        "--port",
        String(address.port),
        ...(dev ? ["--dev-bundle", "web-Ab12cD"] : []),
      ],
      {
        env: { HOME: root, PATH: process.env.PATH },
        stdio: ["ignore", "pipe", "inherit"],
      },
    );
    const closed = once(launcher, "close");
    const lines = createInterface({ input: launcher.stdout });
    try {
      const [line] = await Promise.race([
        once(lines, "line", { signal: AbortSignal.timeout(5000) }),
        closed,
      ]);
      assert.match(line, /Hive Web/);
      const expected = dev ? "development" : "common";
      assert.ok((await (await fetch(origin)).text()).endsWith(expected));
      const asset = async () => (await fetch(`${origin}/assets/app.js`)).text();
      assert.equal(await asset(), expected);
      if (dev) {
        writeFileSync(join(common, "assets/app.js"), "replacement");
        assert.equal(await asset(), expected);
        rmSync(common, { recursive: true });
        assert.equal(await asset(), expected);
      }
    } finally {
      launcher.kill();
      await closed;
    }
  }
});

test("a target-specific Cargo build never runs a leftover compatible default binary", () => {
  using fixture = mkdtempDisposableSync(join(tmpdir(), "dev-cargo-"));
  const root = fixture.path;
  for (const file of [
    ".cargo",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "package.json",
    "package-lock.json",
    "scripts/dev",
    "packages/hive",
    "packages/hive-web",
  ]) {
    cpSync(join(checkout, file), join(root, file), {
      recursive: true,
      filter: (name) =>
        !name.endsWith("/node_modules") && !name.endsWith("/dist"),
    });
  }
  const target = join(root, "target/mise-dev");
  const stale = join(target, "debug/hive");
  const current = join(target, "synthetic-host/debug/hive");
  const marker = join(root, "stale-ran");
  const command = (file: string, body: string) => {
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, `#!/usr/bin/env node\n${body}\n`, { mode: 0o700 });
  };
  command(
    stale,
    `import {writeFileSync} from "node:fs"; writeFileSync(${JSON.stringify(marker)}, "bad"); console.log("hive-dev/2");`,
  );
  command(
    join(root, "bin/cargo"),
    `
    if (!process.argv.includes("--locked") || !process.argv.includes("--message-format=json-render-diagnostics")) process.exit(1);
    if (process.env.ARTIFACT) console.log(JSON.stringify({reason:"compiler-artifact", target:{name:"hive",kind:["bin"]},executable:process.env.ARTIFACT}));
    console.log(JSON.stringify({reason:"build-finished",success:true}));
  `,
  );
  command(join(root, "bin/npm"), "process.exit(0);");
  function run(artifact?: string) {
    return spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "--eval",
        `
      import { build, createBundle } from "./scripts/dev/build.ts";
      import { directory, environment } from "./scripts/dev/environment.ts";
      const context = environment();
      directory(context.root, true);
      using bundle=createBundle();
      await build(context,bundle.path,new AbortController().signal);
    `,
      ],
      {
        cwd: root,
        env: {
          HOME: root,
          PATH: [join(root, "bin"), dirname(process.execPath), "/usr/bin"].join(
            ":",
          ),
          ARTIFACT: artifact,
        },
        encoding: "utf8",
        timeout: 10000,
      },
    );
  }
  command(current, 'console.log("hive-dev/1");');
  assert.match(run(current).stderr, /Unsupported Hive build/);
  assert.match(run().stderr, /did not report/);
  command(current, 'console.log("hive-dev/2");');
  const result = run(current);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    readFileSync(join(target, "hive"), "utf8"),
    readFileSync(current, "utf8"),
  );
  assert.equal(existsSync(marker), false);
});
