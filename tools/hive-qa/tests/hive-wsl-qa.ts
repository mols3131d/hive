import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { config } from "../src/config/config.ts";
import { info } from "../src/platform/files.ts";
import { platform } from "../src/sandbox/sandbox.ts";

const { values } = parseArgs({
  options: {
    base: { type: "string" },
    config: { type: "string" },
    "expect-diagnostics": { type: "boolean" },
  },
});
const base = values.base ?? assert.fail("Pass --base for a fresh WSL fixture.");
const configPath =
  values.config ?? assert.fail("Pass --config for a fresh WSL fixture.");
platform(base);
process.umask(0o077);
const cli = join(import.meta.dirname, "../hive-wsl-qa.ts");
const proof = join(base, "manual-acceptance");
const sandboxes = join(base, "hive-qa-sandboxes");
fs.mkdirSync(proof, { mode: 0o700 });
const [, tools] = config(configPath, true);
assert.ok(tools.hive && tools.dolt && tools.hive_source_sha);
const install = [
  "--source-sha",
  tools.hive_source_sha,
  "--hive-bin",
  resolve(dirname(configPath), tools.hive),
  "--dolt-bin",
  resolve(dirname(configPath), tools.dolt),
];

function invoke(
  label: string,
  sandbox: string,
  args: string[],
  expected = 0,
  hook?: string,
) {
  const command = [
    "--experimental-ffi",
    "--disable-warning=ExperimentalWarning",
    ...(hook
      ? ["--import", `data:text/javascript,${encodeURIComponent(hook)}`]
      : []),
    cli,
    "--workspaces-root",
    base,
    "--sandbox",
    sandbox,
    ...args,
  ];
  const child = spawnSync(process.execPath, command, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 120_000,
  });
  fs.writeFileSync(
    join(proof, `${label}.argv.json`),
    JSON.stringify([process.execPath, ...command]),
  );
  fs.writeFileSync(join(proof, `${label}.stdout`), child.stdout ?? "");
  fs.writeFileSync(join(proof, `${label}.stderr`), child.stderr ?? "");
  fs.writeFileSync(join(proof, `${label}.exit`), `${child.status}\n`);
  if (child.error) throw child.error;
  assert.equal(child.status, expected, child.stderr);
  console.log(`${label} PASS`);
  return expected === 0 || expected === 3
    ? JSON.parse(child.stdout)
    : child.stderr;
}

const first = invoke("alpha-start", "alpha", ["run", ...install]);
let stopAlpha = true;
let stopBeta = false;
try {
  const second = invoke("beta-start", "beta", ["run", ...install]);
  stopBeta = true;
  assert.notEqual(first.workspace_id, second.workspace_id);
  assert.notEqual(first.port, second.port);
  for (const { work_root: root } of [first, second]) {
    const hive = resolve(root, "../../.config/hive");
    assert.ok(info(join(hive, "scope-bindings.yml")));
    assert.equal(fs.readdirSync(join(hive, "work-roots")).length, 1);
    assert.ok(!info(join(root, ".local/hive/hive.yml")));
  }
  assert.ok(
    first.work_root.endsWith("/alpha/workspaces/sample") &&
      second.work_root.endsWith("/beta/workspaces/sample"),
  );
  assert.equal(
    invoke("alpha-status", "alpha", ["status"]).workspace_id,
    first.workspace_id,
  );
  assert.equal(
    invoke("beta-status", "beta", ["status"]).workspace_id,
    second.workspace_id,
  );
  assert.equal(
    invoke("agent-area-read", "alpha", ["hive", "area", "show", first.area_id])
      .data.area.id,
    first.area_id,
  );
  assert.ok(
    invoke("agent-artifact-list", "alpha", ["hive", "artifact", "list"]).ok,
  );
  assert.ok(
    invoke("agent-project-read", "beta", [
      "hive",
      "project",
      "show",
      second.project_id,
    ]).ok,
  );
  for (const option of ["--role", "--agent-role"]) {
    assert.match(
      invoke(
        `obsolete${option}-rejected`,
        "alpha",
        ["hive", option, "queen", "project", "show"],
        1,
      ),
      /Expected a Hive fixture command/,
    );
  }
  for (const [label, args, exit] of [
    ["read", ["project", "show"], 0],
    ["missing-area", ["area", "show", first.project_id], 3],
  ] as const) {
    const evidence = join(sandboxes, "alpha/evidence");
    const call = (enabled: boolean) => {
      const name = `${label}-diagnostics-${enabled ? "on" : "off"}`;
      const previous = new Set(fs.readdirSync(evidence));
      const reply = invoke(
        name,
        "alpha",
        ["hive", ...(enabled ? ["--diagnostics"] : []), ...args],
        exit,
      );
      if (exit) assert.equal(reply.error.code, "NOT_FOUND");
      else assert.equal(reply.ok, true);
      const created = fs
        .readdirSync(evidence)
        .filter((dir) => !previous.has(dir));
      assert.equal(created.length, 1);
      const log = join(evidence, created[0]);
      const raw = (file: string) => fs.readFileSync(join(log, file), "utf8");
      const target = fs
        .readdirSync(log)
        .find((file) => file.endsWith("-agent-hive.stderr"));
      assert.ok(target);
      const out = raw(target.replace(/stderr$/, "stdout"));
      assert.equal(out, fs.readFileSync(join(proof, `${name}.stdout`), "utf8"));
      assert.equal(raw(target.replace(/stderr$/, "exit")), `${exit}\n`);
      const summary = "diagnostics.json";
      assert.equal(fs.existsSync(join(log, summary)), enabled);
      if (enabled) {
        const { stderr, events, ambiguous } = JSON.parse(raw(summary));
        assert.equal(stderr, target);
        assert.equal(ambiguous, false);
        if (values["expect-diagnostics"]) assert.equal(events.length, 1);
        else if (!events.length)
          console.log("No Hive diagnostics observed. Producer unverified.");
        for (const event of events) {
          const line = JSON.parse(raw(target).split("\n")[event.line - 1]);
          assert.equal(line.event, "hive.diagnostic");
          assert.equal(line.invocation_id, event.invocation_id);
          assert.equal(line.caller, "agent");
          assert.equal(event.caller, "agent");
          assert.ok(!("role" in line) && !("role" in event));
          assert.equal(event.response_written, true);
          assert.equal(event.outcome, exit ? "failure" : "success");
          assert.equal(event.error_code, exit ? "NOT_FOUND" : undefined);
        }
      } else assert.doesNotMatch(raw(target), /hive\.diagnostic/);
      return out;
    };
    assert.equal(call(false), call(true));
  }
  // Capture a synthetic uncertain exit through the real sandbox before
  // failing only the optional summary. Never induce a real uncertain write.
  const sandboxModule = new URL("../src/sandbox/sandbox.ts", import.meta.url);
  for (const fault of ["import", "write"]) {
    const hook = `
      import { registerHooks } from "node:module";
      import { mkdirSync } from "node:fs";
      import { Sandbox } from "${sandboxModule}";
      const invoke = Sandbox.prototype.invoke;
      Sandbox.prototype.invoke = async function (name, argv, ...args) {
        if (name !== "agent-hive") return invoke.call(this, name, argv, ...args);
        const child = [process.execPath, "-e",
          'console.log(JSON.stringify({ok:false,error:{code:"COMMIT_UNCERTAIN"}})); console.error("raw stderr"); process.exitCode=8'];
        const raw = await invoke.call(this, name, child, ...args);
        if ("${fault}" === "write") mkdirSync(this.log + "/diagnostics.json");
        else registerHooks({load(url, context, next) {
          if (url.endsWith("/platform/diagnostics.ts")) throw new Error("EIO");
          return next(url, context);
        }});
        return raw;
      };
    `;
    const label = `summary-${fault}-failure`;
    const stderr = invoke(
      label,
      "alpha",
      ["hive", "--diagnostics", "project", "show"],
      8,
      hook,
    );
    const log = /^Private evidence: (.+)\nraw stderr\n$/.exec(stderr)?.[1];
    assert.ok(log, stderr);
    assert.ok(!info(join(log, "failure.json")));
    assert.ok(!info(join(log, "diagnostics.json"))?.isFile());
    assert.equal(
      fs.readFileSync(join(proof, `${label}.stdout`), "utf8"),
      '{"ok":false,"error":{"code":"COMMIT_UNCERTAIN"}}\n',
    );
  }
  for (const sandbox of ["port-conflict", "invalid-env"])
    fs.mkdirSync(join(sandboxes, sandbox), { mode: 0o700 });
  fs.writeFileSync(
    join(sandboxes, "port-conflict/.env"),
    `HIVE_QA_PORT=${second.port}\n`,
  );
  assert.match(
    invoke("occupied-port-refused", "port-conflict", ["run", ...install], 1),
    /EADDRINUSE/,
  );
  fs.writeFileSync(
    join(sandboxes, "invalid-env/.env"),
    "XDG_CONFIG_HOME=/tmp/rejected\n",
  );
  assert.match(
    invoke("unsupported-env-refused", "invalid-env", ["run", ...install], 1),
    /literal/,
  );
  assert.match(
    invoke("unsafe-slug-refused", "../alpha", ["status"], 1),
    /slug/,
  );
  assert.equal(
    invoke("alpha-stop", "alpha", ["stop"]).process_exit,
    "pidfd_verified",
  );
  stopAlpha = false;
  assert.equal(invoke("alpha-clean", "alpha", ["clean"]).state, "cleaned");
  assert.ok(info(join(sandboxes, "alpha/evidence")) && !info(first.work_root));
  assert.equal(
    invoke("beta-after-alpha-clean", "beta", ["status"]).workspace_id,
    second.workspace_id,
  );
  const restarted = invoke("alpha-repeat", "alpha", ["run", ...install]);
  stopAlpha = true;
  assert.notEqual(restarted.workspace_id, first.workspace_id);
  assert.equal(
    invoke("alpha-repeat-stop", "alpha", ["stop"]).process_exit,
    "pidfd_verified",
  );
  stopAlpha = false;
} finally {
  try {
    if (stopAlpha) invoke("alpha-finally-stop", "alpha", ["stop"]);
  } finally {
    if (stopBeta) invoke("beta-stop", "beta", ["stop"]);
  }
}
console.log("Named WSL QA sandbox contracts passed.");
