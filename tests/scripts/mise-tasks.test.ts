import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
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
  function run(task: string, overrides: NodeJS.ProcessEnv = {}) {
    const result = spawnSync("mise", ["run", task], {
      cwd,
      env: { ...env, ...overrides },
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
if (process.env.HIVE_DOLT_PASSWORD ||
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

test("dogfood selects all five CLI scenarios and rejects empty filters", (t) => {
  const { cwd, env, write } = checkout(t);
  const cargo = write(
    "cargo",
    `#!/usr/bin/env node
const args = process.argv.slice(2);
if (args[args.indexOf("--no-tests") + 1] !== "fail") process.exit(2);
console.error(args[args.indexOf("-E") + 1]);
`,
  );
  chmodSync(cargo, 0o700);
  const result = spawnSync(
    process.execPath,
    [join(import.meta.dirname, "../../mise-tasks/dogfood.ts")],
    {
      cwd,
      env: {
        ...env,
        PATH: `${cwd}:${env.PATH}`,
        HIVE_DOLT_BIN: process.execPath,
      },
      encoding: "utf8",
    },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stderr.trim().split("\n"), [
    "test(first_ready_issue_survives_interruption_and_restart)",
    "test(routine_agent_plans_twenty_one_writes_without_decisions)",
    "test(routine_coordination_handoff_and_independent_review)",
    "test(installed_agent_preserves_ordinary_workflow)",
    "test(record_handoff_from_work_root_and_issue)",
  ]);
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

test("clean preserves hive-dev selections in both HOME and XDG config", (t) => {
  const { cwd, env, write, run } = checkout(t);
  execFileSync("git", ["init", "--quiet"], { cwd, env });
  copyFileSync(".gitignore", join(cwd, ".gitignore"));
  copyFileSync("scripts/clean-builds.ts", write("scripts/clean-builds.ts"));
  const launcher = join(import.meta.dirname, "../../tools/hive-dev/hive-dev");
  const config = join(env.HOME, "config");
  for (const [profile, base] of [
    ["debug", "relative"],
    ["release", config],
  ]) {
    const binary = write(
      `target/${profile}/hive`,
      '#!/usr/bin/env node\nconsole.log("hive-dev/2");\n',
    );
    chmodSync(binary, 0o700);
    const options = { cwd, env: { ...env, XDG_CONFIG_HOME: base } };
    execFileSync(launcher, ["--select", binary], options);
    const result = run("clean", { XDG_CONFIG_HOME: base });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      execFileSync(launcher, ["--version"], options).toString(),
      "hive-dev/2\n",
    );
  }
  assert.equal(
    realpathSync(join(env.HOME, ".config/hive-dev/selected")),
    join(cwd, "target/debug/hive"),
  );
  assert.equal(
    realpathSync(join(config, "hive-dev/selected")),
    join(cwd, "target/release/hive"),
  );
});

const web = "packages/hive-web";

function webCheckout(t: TestContext, build = "vite build") {
  const fixture = checkout(t);
  const { cwd, env, write } = fixture;
  execFileSync("git", ["init", "--quiet"], { cwd, env });
  copyFileSync("scripts/build-web.ts", write("scripts/build-web.ts"));
  write("package.json", JSON.stringify({ private: true, workspaces: [web] }));
  write(
    `${web}/package.json`,
    JSON.stringify({ name: "hive-web", type: "module", scripts: { build } }),
  );
  write(`${web}/index.html`, '<script type="module" src="/main.js"></script>');
  write(`${web}/main.js`, 'console.log("fixture");');
  env.PATH = `${join(import.meta.dirname, "../../node_modules/.bin")}:${env.PATH}`;
  return fixture;
}

test("build:web refuses redirected dist and assets directories", (t) => {
  const { cwd, run, write } = webCheckout(t);
  const keep = write("../external/keep");
  for (const name of ["dist", "dist/assets"]) {
    const path = join(cwd, web, name);
    mkdirSync(dirname(path), { recursive: true });
    symlinkSync(dirname(keep), path);
    const result = run("build:web");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /Expected a real (dist|assets) directory/);
    assert.equal(readFileSync(keep, "utf8"), "keep");
    assert.deepEqual(readdirSync(dirname(keep)), ["keep"]);
    rmSync(path);
  }
});

test("build:web refuses a dist swap during the package build", (t) => {
  const { cwd, run, write } = webCheckout(t, "node swap.ts && vite build");
  const keep = write("../external/keep");
  write(
    `${web}/swap.ts`,
    `import { renameSync, symlinkSync } from "node:fs";
renameSync("dist", "original");
symlinkSync("../../../external", "dist");
`,
  );
  const result = run("build:web");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /output moved/);
  assert.deepEqual(readdirSync(dirname(keep)), ["keep"]);
  assert.equal(existsSync(join(cwd, web, "original/index.html")), false);
  assert.ok(
    !readdirSync(cwd).some((name) => name.startsWith(".hive-web.tmp.")),
  );
});

test("repeated Web builds keep unrelated files and refuse tracked outputs", (t) => {
  const { cwd, env, write, run } = webCheckout(t);
  const keep = write(`${web}/dist/keep`);
  const notes = write(`${web}/dist/assets/notes`);
  const index = join(cwd, web, "dist/index.html");
  for (let repeat = 0; repeat < 2; repeat++) {
    const result = run("build:web");
    assert.equal(result.status, 0, result.stderr);
    assert.match(readFileSync(index, "utf8"), /\/assets\/index-/);
    assert.equal(readFileSync(keep, "utf8"), "keep");
    assert.equal(readFileSync(notes, "utf8"), "keep");
  }
  execFileSync("git", ["add", "--force", index], { cwd, env });
  writeFileSync(index, "edited");
  const result = run("build:web");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Refusing to replace/);
  assert.equal(readFileSync(index, "utf8"), "edited");
});
