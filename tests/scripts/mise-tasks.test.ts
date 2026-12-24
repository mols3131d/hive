import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test, { type TestContext } from "node:test";

function checkout(t: TestContext) {
  const root = mkdtempSync(join(tmpdir(), "hive-mise-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const cwd = join(root, "checkout");
  mkdirSync(cwd);
  copyFileSync("mise.toml", join(cwd, "mise.toml"));
  const env = {
    PATH: `${dirname(process.execPath)}:${process.env.PATH}`,
    HOME: root,
    MISE_OFFLINE: "1",
    MISE_TRUSTED_CONFIG_PATHS: cwd,
    CARGO_TARGET_DIR: join(root, "external"),
  };
  function write(relative: string, content = "keep") {
    const file = join(cwd, relative);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, content);
    return file;
  }
  function run(task: string) {
    const result = spawnSync("mise", ["run", task], {
      cwd,
      env,
      encoding: "utf8",
    });
    if (result.error) throw result.error;
    return result;
  }
  return { cwd, env, write, run };
}

test("deps and sync reject missing lockfiles before installation", (t) => {
  const { run, write } = checkout(t);
  const missingCargo = run("deps");
  assert.notEqual(missingCargo.status, 0);
  assert.match(missingCargo.stderr, /Missing or empty Cargo\.lock/);
  write("Cargo.lock", "# fixture");
  const missingNpm = run("sync");
  assert.notEqual(missingNpm.status, 0);
  assert.match(missingNpm.stderr, /Missing or empty package-lock\.json/);
});

test("a QA failure stops both test and ci before the build", (t) => {
  const { run, write, cwd } = checkout(t);
  write(
    "mise.local.toml",
    `[tasks.check]
run = "true"
[tasks."test:cli"]
run = "true"
[tasks."test:web"]
run = "true"
[tasks."test:qa"]
run = "echo qa-failure >&2 && exit 42"
[tasks.build]
run = "touch unexpected-build"
`,
  );
  for (const task of ["test", "ci"]) {
    const result = run(task);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /^qa-failure$/m);
    assert.equal(existsSync(join(cwd, "unexpected-build")), false);
  }
});

test("integration requires an explicit Dolt executable", (t) => {
  const result = checkout(t).run("test:integration");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Set HIVE_DOLT_BIN/);
});

test("dogfood checks Dolt before Cargo and stops on the first failure", (t) => {
  const { cwd, env, write } = checkout(t);
  const cargo = write(
    "cargo",
    `#!/usr/bin/env node
if (process.env.HIVE_DOLT_PASSWORD || process.env.HIVE_AGENT_ROLE ||
    process.env.HIVE_RUNTIME_TEST_BIN || process.env.HIVE_DEV_STOP_NONCE ||
    process.env.CARGO_TARGET_DIR !== process.cwd() + "/target/mise-dogfood") process.exit(2);
console.error("scenario failed");
process.exit(42);
`,
  );
  chmodSync(cargo, 0o700);
  const task = join(import.meta.dirname, "../../mise-tasks/dogfood.ts");
  function rehearse(dolt: string) {
    return spawnSync(process.execPath, [task], {
      cwd,
      env: {
        ...env,
        PATH: `${cwd}:${env.PATH}`,
        HIVE_DOLT_BIN: dolt,
        HIVE_DOLT_PASSWORD: "fixture",
        HIVE_AGENT_ROLE: "fixture",
        HIVE_RUNTIME_TEST_BIN: "fixture",
        HIVE_DEV_STOP_NONCE: "fixture",
      },
      encoding: "utf8",
    });
  }
  const file = write("dolt");
  for (const invalid of ["dolt", cwd, file]) {
    const result = rehearse(invalid);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /HIVE_DOLT_BIN/);
  }
  chmodSync(file, 0o700);
  symlinkSync(env.CARGO_TARGET_DIR, join(cwd, "target"));
  mkdirSync(env.CARGO_TARGET_DIR);
  const redirected = rehearse(file);
  assert.equal(redirected.status, 1);
  assert.match(redirected.stderr, /redirected dogfood target/);
  assert.equal(existsSync(join(env.CARGO_TARGET_DIR, "mise-dogfood")), false);
  rmSync(join(cwd, "target"));
  const failure = rehearse(file);
  assert.equal(failure.status, 42);
  assert.equal(failure.stderr.trim(), "scenario failed");
});

test("clean only removes ignored build outputs inside the checkout", (t) => {
  const { cwd, env, write, run } = checkout(t);
  execFileSync("git", ["init", "--quiet"], { cwd, env });
  copyFileSync(".gitignore", join(cwd, ".gitignore"));
  copyFileSync("scripts/clean-builds.ts", write("scripts/clean-builds.ts"));
  const dist = "packages/hive-web/dist";
  const tracked = write("target/debug/hive.d");
  execFileSync("git", ["add", "--force", tracked], { cwd, env });
  writeFileSync(tracked, "edited");
  const external = write("../external/hive");
  symlinkSync(env.CARGO_TARGET_DIR, join(cwd, "target/release"));
  const outputs = [
    write("target/debug/hive"),
    write(`${dist}/index.html`),
    write(`${dist}/assets/index-abCD1234.js`),
  ];
  const preserved = [
    external,
    write(".env"),
    write("workspace/hive-workspace.yml"),
    write("target/debug/notes"),
    write(`${dist}/assets/draft.js`),
  ];
  for (let repeat = 0; repeat < 2; repeat++) {
    const result = run("clean");
    assert.equal(result.status, 0, result.stderr);
    for (const path of outputs) assert.equal(existsSync(path), false);
    for (const path of preserved)
      assert.equal(readFileSync(path, "utf8"), "keep");
    assert.equal(readFileSync(tracked, "utf8"), "edited");
    assert.ok(existsSync(join(cwd, "target/release/hive")));
  }
});
