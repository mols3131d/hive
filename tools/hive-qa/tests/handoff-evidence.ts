import assert from "node:assert/strict";
import fs from "node:fs";
import { join } from "node:path";
import {
  canonical,
  equal,
  hash,
  names,
  readJson,
} from "../src/platform/files.ts";
import type { Product } from "../src/platform/runtime.ts";

// The named sandbox serializes calls under its lock. Directory names have
// random suffixes within one second. Require strict order on the original
// ext4 evidence instead of inferring it from those suffixes.
export const written = (path: string) =>
  fs.statSync(canonical(path), { bigint: true }).mtimeNs;

export function requireOrder(...times: bigint[]) {
  for (let i = 1; i < times.length; i++)
    assert.ok(
      times[i - 1] < times[i],
      "Unverified or incorrect handoff call order.",
    );
}

// Bind every completed operator call and its inputs to the phase that
// checked them. Include setup, Git and repeated doctor calls as well.
export function phaseEvidence(dir: string, phase: string, count: number) {
  const files = names(dir).filter((name) => name !== "result.json");
  const commands = files.filter((name) => name.endsWith(".command.json"));
  assert.ok(
    count > 0 && commands.length === count && !files.includes("failure.json"),
  );
  const denials = new Map([
    ["record:inline-denied", 6],
    ["resume:missing-declaration", 7],
  ]);
  const exits = commands.map((name, index) => {
    const prefix = name.slice(0, -"command.json".length);
    const ordinal = `${String(index + 1).padStart(2, "0")}-`;
    assert.ok(prefix.startsWith(ordinal));
    const step = prefix.slice(ordinal.length, -1);
    const exit = canonical(join(dir, `${prefix}exit`));
    assert.ok(
      files.includes(`${prefix}stdout`) && files.includes(`${prefix}stderr`),
    );
    // Sandbox.start can retry one unavailable automatic port.
    const retried =
      phase === "start" &&
      step === "start" &&
      commands
        .slice(index + 1)
        .some((entry) => entry.endsWith("-start.command.json"));
    if (!retried)
      assert.equal(
        fs.readFileSync(exit, "utf8"),
        `${denials.get(`${phase}:${step}`) ?? 0}\n`,
      );
    return written(exit);
  });
  for (let i = 1; i < exits.length; i++) assert.ok(exits[i - 1] <= exits[i]);
  const inputs = files.map((name) => [
    name,
    hash(fs.readFileSync(canonical(join(dir, name)))),
  ]);
  return {
    first: exits[0],
    last: exits[exits.length - 1],
    proof: { phase, count, sha256: hash(JSON.stringify([phase, inputs])) },
  };
}

export function readPhase(dir: string, phase: string) {
  const file = join(dir, "result.json");
  const result = readJson(file);
  const { first, last, proof } = phaseEvidence(dir, phase, result.proof.count);
  const end = written(file);
  assert.ok(last <= end && equal(result.proof, proof));
  assert.equal(result.host, "unverified");
  return { dir, result, first, end };
}

export function checkIssue(out: Product, brief: Product) {
  assert.ok(
    out.context.workspace_id === brief.workspace_id &&
      out.context.db_commit === brief.db_commit &&
      out.context.scope === "issue" &&
      out.data.issue.id === brief.issue_id &&
      out.data.issue.area_id === brief.area_id &&
      out.data.issue.revision === brief.revision &&
      out.data.issue.status === "todo" &&
      out.data.claim_id === undefined &&
      equal(out.data.projects, { items: [brief.project_id], truncated: false }),
    "Issue scope, revision or state differs from the assignment.",
  );
}

export function checkedOutput(dir: string, step: string, hidden: string[]) {
  const suffix = `-${step}.command.json`;
  const files = names(dir).filter((name) => name.endsWith(suffix));
  assert.equal(files.length, 1, `Expected one ${step} capture.`);
  const command = join(dir, files[0]);
  const prefix = command.slice(0, -"command.json".length);
  const raw = (name: string) =>
    fs.readFileSync(canonical(`${prefix}${name}`), "utf8");
  const stdout = raw("stdout");
  const stderr = raw("stderr");
  const out = JSON.parse(stdout);
  const decoded = JSON.stringify(out);
  for (const token of hidden)
    assert.ok(
      !stdout.includes(token) &&
        !decoded.includes(token) &&
        !stderr.includes(token),
      `Unexpected body disclosure in ${step} output.`,
    );
  return {
    command: readJson(command),
    written: written(`${prefix}exit`),
    exit: raw("exit"),
    out,
  };
}
