import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { type TestContext, test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const task = join(root, "mise-tasks/install/dev.ts");
const source = join(root, "tools/hive-dev/hive-dev");

// Substitute only the compiler and its output. The task, installed launcher,
// hard links, selection and project session all use their real entry points.
const cargo = `#!/usr/bin/env node
if (!process.argv.includes("--locked") || process.argv[2] !== "build" ||
    !process.argv.includes("--target-dir") || process.env.FAIL_CARGO) process.exit(2);
if (!process.env.NO_ARTIFACT) console.log(JSON.stringify({
  reason:"compiler-artifact", target:{name:"hive",kind:["bin"]}, executable:process.env.BUILD
}));
console.log(JSON.stringify({reason:"build-finished",success:true}));
`;

function build(version: string) {
  return `#!/usr/bin/env node
const args = process.argv.slice(2);
if (process.env.HIVE_DEV !== "1" || process.env.HIVE_DOLT_USER || process.env.HIVE_DOLT_PASSWORD)
  process.exit(3);
if (args.join(" ") === "dev capability") {
  console.log(process.env.PROTOCOL || "hive-dev/2");
} else if (args[0] === "--version") {
  console.log(${JSON.stringify(version)});
} else if (args.join(" ") === "--json config show --scope work-root") {
  console.log(JSON.stringify({ok:true, data:{work_root:process.cwd()}}));
} else {
  console.log(JSON.stringify({args, cwd:process.cwd()}));
}
`;
}

function fixture(t: TestContext) {
  const dir = mkdtempSync(join(tmpdir(), "install hive-dev "));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const home = join(dir, "home");
  const project = join(dir, "client");
  const bin = join(home, ".local/bin");
  const command = join(bin, "hive-dev");
  const alias = join(home, ".local/lib/hive-dev/alias/hive");
  const config = join(dir, "config");
  const selection = join(config, "hive-dev/selected");
  const candidate = join(dir, "new build");
  mkdirSync(bin, { recursive: true });
  mkdirSync(join(project, ".git"), { recursive: true });
  writeFileSync(join(bin, "cargo"), cargo, { mode: 0o700 });
  writeFileSync(
    join(bin, "hive"),
    "#!/usr/bin/env node\nconsole.log('regular');\n",
    { mode: 0o700 },
  );
  writeFileSync(candidate, build("first"), { mode: 0o700 });
  const env = {
    HOME: home,
    PATH: [bin, dirname(process.execPath), "/usr/bin", "/bin"].join(":"),
    HIVE_DOLT_USER: "fixture",
    HIVE_DOLT_PASSWORD: "synthetic",
    BUILD: candidate,
    XDG_CONFIG_HOME: config,
  };
  function run(file: string, args: string[] = [], overrides = {}, status = 0) {
    const result = spawnSync(file, args, {
      env: { ...env, ...overrides },
      cwd: project,
      encoding: "utf8",
      timeout: 15000,
    });
    assert.equal(result.status, status, result.error?.message ?? result.stderr);
    return status ? result.stderr : result.stdout.trim();
  }
  const install = (overrides = {}, status = 0) =>
    run(task, [], overrides, status);
  return { home, project, candidate, command, alias, selection, run, install };
}

test("install and refresh a snapshot without changing ordinary hive or caller scope", (t) => {
  const { project, command, candidate, selection, run, install } = fixture(t);
  const output = install();
  const first = readlinkSync(selection);
  assert.equal(basename(first), "hive-dev");
  for (const value of [root, command, selection, first, "first"])
    assert.ok(output.includes(value));
  const args = ["issue", "ready", "a * b"];
  assert.equal(run("hive"), "regular");
  assert.deepEqual(JSON.parse(run("hive-dev", args)), { args, cwd: project });
  assert.deepEqual(
    JSON.parse(run(command, ["--project-exec", "hive", ...args])),
    { args, cwd: project },
  );
  assert.equal(run("hive"), "regular");
  const inode = lstatSync(first).ino;
  install();
  assert.equal(lstatSync(readlinkSync(selection)).ino, inode);
  writeFileSync(candidate, build("second"));
  assert.equal(run(command, ["--version"]), "first");
  install();
  assert.notEqual(readlinkSync(selection), first);
  assert.equal(readFileSync(first, "utf8"), build("first"));
  assert.equal(run(command, ["--version"]), "second");
});

test("recover a removed build or interrupted hard-link publication", (t) => {
  const { command, alias, candidate, selection, run, install } = fixture(t);
  run(source, ["--install"]);
  run(command, ["--select", candidate]);
  unlinkSync(candidate);
  unlinkSync(command);
  install({}, 1);
  assert.equal(readlinkSync(selection), candidate);
  writeFileSync(candidate, build("fresh"), { mode: 0o700 });
  install();
  assert.equal(lstatSync(command).ino, lstatSync(alias).ino);
  unlinkSync(alias);
  unlinkSync(selection);
  install();
  assert.equal(run(command, ["--project-exec", "hive", "--version"]), "fresh");
});

test("refuse a failed or incompatible refresh, including legacy XDG layouts", (t) => {
  const { home, selection, candidate, command, install, run } = fixture(t);
  install();
  const before = lstatSync(selection).ino;
  writeFileSync(candidate, build("changed"));
  install({ FAIL_CARGO: "1" }, 1);
  assert.match(install({ NO_ARTIFACT: "1" }, 1), /did not report/);
  assert.match(
    install({ PROTOCOL: "hive-dev/1" }, 1),
    /unsupported Hive build/,
  );
  for (const path of [".config", ".local/share", ".local/state", "run"]) {
    const base = join(home, path);
    mkdirSync(join(base, "hive-dev"), { recursive: true });
    const old = join(base, "hive-dev/v2");
    symlinkSync("missing", old);
    const overrides =
      path === ".config"
        ? { XDG_CONFIG_HOME: "relative" }
        : { XDG_RUNTIME_DIR: join(home, "run") };
    assert.match(install(overrides, 1), /legacy hive-dev/);
    unlinkSync(old);
  }
  assert.equal(lstatSync(selection).ino, before);
  assert.equal(run(command, ["--version"]), "first");
});

test("never replace unknown commands, configuration or damaged snapshots", (t) => {
  const { command, alias, selection, install } = fixture(t);
  for (const path of [command, alias, selection]) {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, "mine", { mode: 0o700 });
    assert.match(install({}, 1), /Preserving/);
    assert.equal(readFileSync(path, "utf8"), "mine");
    unlinkSync(path);
  }
  symlinkSync("missing", command);
  assert.match(install({}, 1), /Preserving/);
  assert.equal(readlinkSync(command), "missing");
  unlinkSync(command);
  install();
  const snapshot = readlinkSync(selection);
  chmodSync(snapshot, 0o700);
  writeFileSync(snapshot, "unexpected");
  chmodSync(snapshot, 0o500);
  assert.match(install({}, 1), /Preserving/);
  assert.equal(readFileSync(snapshot, "utf8"), "unexpected");
  assert.equal(readlinkSync(selection), snapshot);
  unlinkSync(alias);
  rmSync(dirname(alias), { recursive: true });
  symlinkSync(dirname(command), dirname(alias));
  assert.match(install({}, 1), /real directory/);
  assert.equal(existsSync(command), true);
});
