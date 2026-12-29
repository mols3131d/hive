import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { catalog, parseCatalog, selection } from "../src/cases/cases.ts";

test("catalog preserves suite order and records the exact file digest", () => {
  const [value, digest] = catalog();
  const raw = readFileSync(
    new URL("../src/cases/catalog.yml", import.meta.url),
  );
  assert.equal(digest, createHash("sha256").update(raw).digest("hex"));
  const cases = selection(value, "regression");
  assert.deepEqual(
    cases.map(({ case: id, variant }) => `${id}:${variant}`),
    [
      "cli.scope.saved:a",
      "cli.scope.saved:b",
      "cli.scope.partial:default",
      "cli.runtime.restart:default",
      "cli.scope.reject_wrong_workspace:default",
      "cli.write.denied:default",
      "cli.task.replay:default",
      "cli.artifact.replay:default",
    ],
  );
  assert.equal(cases[6].requires_approval, true);
  assert.equal(cases[6].timeout_seconds, 90);
});

test("catalog rejects ambiguous YAML and invalid case definitions", () => {
  const source = `version: 1
fixture: synthetic_scope_v1
suites:
  smoke: [cli.scope.saved:a]
cases:
  cli.scope.saved:
    version: 1
    action: saved
    targets: [a, b]
    variants: [a, b]
    timeout_seconds: 60
`;
  assert.equal(
    selection(parseCatalog(Buffer.from(source)), "smoke")[0].timeout_seconds,
    60,
  );
  for (const [sourceFragment, replacement, diagnosis] of [
    ["action: saved", "action: saved\n    action: restart", /unique/],
    ["action: saved", "action: !!str saved", /Tags are not allowed/],
    [
      "targets: [a, b]\n    variants: [a, b]",
      "targets: &pair [a, b]\n    variants: *pair",
      /Aliases are not allowed/,
    ],
    ["action: saved", 'action: saved\n    "<<": {}', /disallows merges/],
    ["action: saved", "action: arbitrary", /Invalid action or target/],
    ["targets: [a, b]", "targets: [c]", /Invalid action or target/],
    [
      "timeout_seconds: 60",
      'timeout_seconds: "60"',
      /Invalid action or target/,
    ],
    ["timeout_seconds: 60", "timeout_seconds: 301", /Invalid action or target/],
    [
      "action: saved",
      "action: saved\n    command: arbitrary",
      /Invalid action or target/,
    ],
  ] as const) {
    assert.throws(
      () =>
        parseCatalog(Buffer.from(source.replace(sourceFragment, replacement))),
      diagnosis,
      replacement,
    );
  }
  assert.throws(
    () => parseCatalog(Buffer.from(`${source}---\nother: doc\n`)),
    /multiple documents/i,
  );
});
