#!/usr/bin/env node
//MISE description="Rehearse first use, restart, planning and handoff with synthetic Dolt workspaces"
import { spawnSync } from "node:child_process";
import {
  accessSync,
  constants,
  mkdirSync,
  realpathSync,
  statSync,
} from "node:fs";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";

const dolt =
  process.env.HIVE_DOLT_BIN ||
  spawnSync("sh", ["-c", "command -v dolt"], {
    encoding: "utf8",
  }).stdout?.trim() ||
  join(homedir(), ".local/opt/dolt/2.7.6/bin/dolt");
try {
  if (!isAbsolute(dolt) || !statSync(dolt).isFile()) {
    throw new Error("Invalid Dolt path");
  }
  accessSync(dolt, constants.X_OK);
} catch {
  console.error(
    "Put Dolt 2.7.6 on PATH or set HIVE_DOLT_BIN to its absolute executable path.",
  );
  process.exit(1);
}

// Nextest also builds the CLI. Leave any selected target/debug/hive intact.
const parent = join(process.cwd(), "target");
const target = join(parent, "mise-dogfood");
for (const path of [parent, target]) {
  mkdirSync(path, { recursive: true });
  if (realpathSync(path) !== path) {
    throw new Error("Refusing a redirected dogfood target.");
  }
}
const env: NodeJS.ProcessEnv = {
  ...process.env,
  HIVE_DOLT_BIN: dolt,
  CARGO_TARGET_DIR: target,
};
delete env.HIVE_RUNTIME_TEST_BIN;
delete env.HIVE_TEST_POLICY_ROOT;
delete env.HIVE_DEV;
delete env.HIVE_DEV_STOP_NONCE;
delete env.HIVE_AGENT_ROLE;
delete env.HIVE_DOLT_USER;
delete env.HIVE_DOLT_PASSWORD;

const scenarios = [
  "first_ready_issue_survives_interruption_and_restart",
  "routine_queen_plans_twenty_one_writes_without_decisions",
  "routine_coordination_handoff_and_independent_review",
  "installed_agent_roles_preserve_ordinary_workflow",
  "record_handoff_from_work_root_and_issue",
];

// Fail if any required scenario disappears or stops matching its filter.
for (const name of scenarios) {
  console.log(`Rehearsing ${name}`);
  const result = spawnSync(
    "cargo",
    [
      "nextest",
      "run",
      "--locked",
      "--run-ignored",
      "only",
      "--no-tests",
      "fail",
      "-E",
      `test(${name})`,
    ],
    { env, stdio: "inherit" },
  );
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
console.log(`Passed all ${scenarios.length} synthetic Dolt scenarios.`);
