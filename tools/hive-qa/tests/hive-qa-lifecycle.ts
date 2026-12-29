import assert from "node:assert/strict";
import fs from "node:fs";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { CLEANUP_TAG } from "../src/execution/cleanup.ts";
import { info, names } from "../src/platform/files.ts";
import { setTag } from "../src/platform/linux.ts";
import { json, makeHarness, read, runKey } from "./hive-qa-test-support.ts";

const { base, proof, invoke, background, folder } = makeHarness("acceptance");
const report = (label: string, run: string) =>
  JSON.parse(invoke(label, ["report", run, "--json"]));
const partial = ["run", "--case", "cli.scope.partial"];
const smoke = ["run", "--suite", "smoke"];
const regression = ["run", "--suite", "regression", "--synthetic-writes"];
const managed = join(base, "hive-qa-sandboxes");

const tty = fs.openSync("/dev/tty", "r");
let first: string;
try {
  first = runKey(invoke("regression-tty", regression, { stdin: tty }));
} finally {
  fs.closeSync(tty);
}
const second = runKey(invoke("regression-stdin-closed", regression));
const left = report("regression-tty-report", first);
const right = report("regression-closed-report", second);
assert.notEqual(first, second);
for (const run of [left, right]) {
  assert.equal(run.state, "completed");
  assert.equal(run.cases.length, 8);
  assert.ok(
    run.cases.every(({ verdict }: { verdict: string }) => verdict === "passed"),
  );
}
const comparison = JSON.parse(
  invoke("version-compare", ["report", "--compare", first, second]),
);
assert.ok(comparison.comparable && comparison.cases.length === 8);

const checkpoint = join(proof, "between-cases");
const resume = join(proof, "resume");
const owner = background(
  "first-slot-owner",
  [...smoke, "--slot", "a=managed-alpha", "--slot", "b=managed-beta"],
  `
  const execute = caseExecution.execute;
  caseExecution.execute = async (...args) => {
    if (args[4].variant === "b") {
      fs.writeFileSync(${JSON.stringify(checkpoint)}, "");
      const deadline = Date.now() + 60_000;
      while (!fs.existsSync(${JSON.stringify(resume)})) {
        if (Date.now() >= deadline) throw new Error("Timed out waiting to resume.");
        await delay(50);
      }
    }
    return execute(...args);
  };
`,
);
try {
  const deadline = Date.now() + 120_000;
  while (
    !info(checkpoint) &&
    owner.child.exitCode === null &&
    Date.now() < deadline
  )
    await delay(50);
  assert.ok(info(checkpoint));
  const ownerKey = runKey(read(owner.output));
  const contender = runKey(
    invoke(
      "same-slots-refused",
      [...smoke, "--slot", "a=managed-alpha", "--slot", "b=managed-beta"],
      { expected: 1 },
    ),
  );
  const conflict = report("same-slots-report", contender);
  assert.ok(
    conflict.reason.includes(ownerKey) && conflict.reason.includes("managed-"),
  );
  invoke("clean-shared-slot-refused", ["clean", "managed-alpha"], {
    expected: 1,
  });
  const active = JSON.parse(
    invoke("active-evidence-protected", ["evidence", "prune", "--preview"]),
  );
  assert.ok(
    active.candidates.some(
      (item: { run: string; protected: string }) =>
        item.run === ownerKey && item.protected === "active or unresolved",
    ),
  );
} finally {
  fs.writeFileSync(resume, "");
  await owner.wait();
}
invoke("clean-named-alpha", ["clean", "managed-alpha"]);
assert.ok(
  !info(join(managed, "managed-alpha")) &&
    info(join(managed, "managed-beta"))?.isDirectory(),
);
invoke("clean-named-beta", ["clean", "managed-beta"]);

const issueReplay = ["run", "--case", "cli.issue.replay", "--synthetic-writes"];
const afterIssueCommit = `
  const put = Store.prototype.put;
  Store.prototype.put = function(path, record, ...args) {
    if (basename(path) === "exit.json" && dirname(path).endsWith("-issue-create") && record.process_exit === 0) process.exit(75);
    return put.call(this, path, record, ...args);
  };
`;

const crashed = runKey(
  invoke(
    "after-commit-before-exit",
    [...issueReplay, "--slot", "a=interrupted-issue"],
    { expected: 75, hook: afterIssueCommit },
  ),
);
const interrupted = report("interrupted-report", crashed);
assert.equal(interrupted.state, "interrupted");
assert.equal(interrupted.cases[0].verdict, "error");
assert.equal(interrupted.cases[0].steps[0].exit.process_exit, "unobserved");
assert.ok(interrupted.cases[0].steps[0].partial_files.length);
invoke(
  "interrupted-slot-refused",
  [
    "run",
    "--case",
    "cli.issue.replay",
    "--slot",
    "a=interrupted-issue",
    "--synthetic-writes",
  ],
  { expected: 1 },
);
const [receipt] = JSON.parse(
  invoke("interrupted-exact-reconcile", ["reconcile", crashed]),
);
assert.equal(receipt.state, "committed");
const after = report("after-reconcile-report", crashed);
assert.ok(
  after.state === "interrupted" &&
    after.released &&
    after.cases[0].verdict === "error",
);
assert.equal(after.cases[0].steps[0].exit.process_exit, "unobserved");
const raw = after.cases[0].steps[0].evidence[0];
const future = { hook: "Date.now = () => 4102444800000;" };
const preview = JSON.parse(
  invoke("preview-expiry", ["evidence", "prune", "--preview"], future),
);
assert.ok(
  preview.candidates.some(
    (item: { id: string; protected: string | null }) =>
      item.id === raw.id && item.protected === null,
  ),
);
invoke(
  "expire-partial-original",
  ["evidence", "prune", "--apply", "--evidence", raw.id],
  future,
);
const expired = report("post-expiry-report", crashed).cases[0].steps[0];
assert.equal(expired.exit.process_exit, "unobserved");
assert.equal(expired.evidence[0].state, "expired");
const original = left.cases[0].steps[0].evidence[0];
const shared = JSON.parse(
  invoke("redacted-share", [
    "evidence",
    "share",
    first,
    "--evidence",
    original.id,
  ]),
);
const reread = JSON.parse(
  invoke("redacted-share-existing", [
    "evidence",
    "share",
    first,
    "--evidence",
    original.id,
  ]),
);
assert.equal(shared.path, reread.path);
assert.ok(!shared.already_published && reread.already_published);
assert.deepEqual(Object.keys(json(shared.path)).sort(), [
  "command",
  "error_code",
  "process_exit",
  "redactions",
  "source_evidence",
]);
const fresh = runKey(
  invoke("fresh-reproduction", [
    "run",
    "--from",
    crashed,
    "--case",
    "cli.issue.replay",
    "--synthetic-writes",
  ]),
);
const freshIntent = json(
  join(
    folder(fresh),
    "cases/cli.issue.replay/default/attempt-0001/write-intent.json",
  ),
);
for (const field of ["workspace_id", "area_id", "generation", "request_id"])
  assert.notEqual(freshIntent[field], receipt.intent[field]);
invoke("clean-reconciled-sandbox", ["clean", "interrupted-issue"]);

const freshCrash = runKey(
  invoke("fresh-issue-commit-interrupted", issueReplay, {
    expected: 75,
    hook:
      afterIssueCommit +
      `
      const begin = Store.prototype.beginRecord;
      Store.prototype.beginRecord = function(path, record, ...args) {
        if (basename(path) === "invocation.json" && dirname(path).endsWith("-issue-create")) {
          const file = record.argv[record.argv.indexOf("--evidence-file") + 1];
          const approval = JSON.parse(fs.readFileSync(file, "utf8"));
          approval.evidence.valid_from = new Date(record.started * 1000).toISOString();
          approval.evidence.expires_at = new Date(record.started * 1000 + 25_000).toISOString();
          fs.writeFileSync(file, JSON.stringify(approval));
        }
        return begin.call(this, path, record, ...args);
      };
    `,
  }),
);
const freshAttempt = join(
  folder(freshCrash),
  "cases/cli.issue.replay/default/attempt-0001",
);
const freshWrite = join(freshAttempt, "write-intent.json");
const originalWrite = read(freshWrite);
for (const key of ["fingerprint", "body_sha256"]) {
  fs.writeFileSync(
    freshWrite,
    JSON.stringify({ ...JSON.parse(originalWrite), [key]: "0".repeat(64) }),
  );
  const [rejected] = JSON.parse(
    invoke(`fresh-issue-invalid-${key}`, ["reconcile", freshCrash], {
      expected: 1,
    }),
  );
  assert.equal(rejected.state, "unresolved");
  assert.match(rejected.reason, /does not match the original request input/);
  assert.ok(!info(join(folder(freshCrash), "released.json")));
}
fs.writeFileSync(freshWrite, originalWrite);
const invocationPath = join(
  freshAttempt,
  "steps/001-issue-create/invocation.json",
);
const originalInvocation = read(invocationPath);
const freshInvocation = JSON.parse(originalInvocation);
assert.deepEqual(freshInvocation.argv.slice(1, 5), [
  "--json",
  "--agent",
  "issue",
  "create",
]);
fs.writeFileSync(
  invocationPath,
  JSON.stringify({
    ...freshInvocation,
    argv: freshInvocation.argv.filter((arg: string) => arg !== "--agent"),
  }),
);
try {
  const [changedCaller] = JSON.parse(
    invoke("fresh-issue-changed-caller", ["reconcile", freshCrash], {
      expected: 1,
    }),
  );
  assert.equal(changedCaller.state, "unresolved");
  assert.match(
    changedCaller.reason,
    /does not match the original request input/,
  );
  assert.ok(!info(join(folder(freshCrash), "released.json")));
} finally {
  fs.writeFileSync(invocationPath, originalInvocation);
}
const bodyPath =
  freshInvocation.argv[freshInvocation.argv.indexOf("--file") + 1];
const originalBody = fs.readFileSync(bodyPath);
fs.writeFileSync(bodyPath, "different synthetic body");
const [badBody] = JSON.parse(
  invoke("fresh-issue-altered-body", ["reconcile", freshCrash], {
    expected: 1,
  }),
);
assert.equal(badBody.state, "unresolved");
assert.match(badBody.reason, /original Issue body or approval/);
assert.ok(!info(join(folder(freshCrash), "released.json")));
fs.writeFileSync(bodyPath, originalBody);
const evidencePath =
  freshInvocation.argv[freshInvocation.argv.indexOf("--evidence-file") + 1];
const originalApproval = read(evidencePath);
const changedApproval = JSON.parse(originalApproval);
changedApproval.evidence.fingerprint = "0".repeat(64);
fs.writeFileSync(evidencePath, JSON.stringify(changedApproval));
const [badApproval] = JSON.parse(
  invoke("fresh-issue-altered-approval", ["reconcile", freshCrash], {
    expected: 1,
  }),
);
assert.equal(badApproval.state, "unresolved");
assert.match(badApproval.reason, /original Issue body or approval/);
assert.ok(!info(join(folder(freshCrash), "released.json")));
fs.writeFileSync(evidencePath, originalApproval);

const receivedAt = Math.round(freshInvocation.started * 1000);
const startsAfterInvocation = new Date(receivedAt + 1).toISOString();
const endsAtInvocation = new Date(receivedAt).toISOString();
for (const [field, value, reason] of [
  ["authorization_ref", "", /original Issue body or approval/],
  ["revision", "different-revision", /original Issue body or approval/],
  ["source_ref", "different-source", /original Issue body or approval/],
  ["bot_id", "different-bot", /original Issue body or approval/],
  ["unexpected", true, /original Issue body or approval/],
  ["valid_from", startsAfterInvocation, /not valid at the recorded invocation/],
  ["expires_at", endsAtInvocation, /not valid at the recorded invocation/],
  [
    "expires_at",
    "2030-02-30T00:00:00Z",
    /not valid at the recorded invocation/,
  ],
] as const) {
  const changed = JSON.parse(originalApproval);
  changed.evidence[field] = value;
  fs.writeFileSync(evidencePath, JSON.stringify(changed));
  const [rejected] = JSON.parse(
    invoke(
      `fresh-issue-approval-${field}-${String(value).length}`,
      ["reconcile", freshCrash],
      {
        expected: 1,
      },
    ),
  );
  assert.equal(rejected.state, "unresolved");
  assert.match(rejected.reason, reason);
  assert.ok(!info(join(folder(freshCrash), "released.json")));
}
fs.writeFileSync(
  evidencePath,
  originalApproval.replace('"decision":', '"decision":"deny","decision":'),
);
const [duplicate] = JSON.parse(
  invoke("fresh-issue-duplicate-approval", ["reconcile", freshCrash], {
    expected: 1,
  }),
);
assert.equal(duplicate.state, "unresolved");
assert.match(duplicate.reason, /duplicate fields/);
assert.ok(!info(join(folder(freshCrash), "released.json")));
fs.writeFileSync(evidencePath, originalApproval);

fs.writeFileSync(
  invocationPath,
  JSON.stringify({ ...freshInvocation, started: null }),
);
const [missingTime] = JSON.parse(
  invoke("fresh-issue-missing-invocation-time", ["reconcile", freshCrash], {
    expected: 1,
  }),
);
assert.equal(missingTime.state, "unresolved");
assert.match(missingTime.reason, /original Issue invocation time/);
assert.ok(!info(join(folder(freshCrash), "released.json")));
fs.writeFileSync(invocationPath, originalInvocation);

const expiresAt = Date.parse(JSON.parse(originalApproval).evidence.expires_at);
assert.equal(expiresAt, receivedAt + 25_000);
await delay(Math.max(0, expiresAt - Date.now() + 10));
assert.ok(Date.now() >= expiresAt);
invoke("fresh-issue-after-cleanup-before-release", ["reconcile", freshCrash], {
  expected: 76,
  hook: `
    const put = Store.prototype.put;
    Store.prototype.put = function(path, ...args) {
      if (basename(path) === "released.json") process.exit(76);
      return put.call(this, path, ...args);
    };
  `,
});
assert.ok(!info(bodyPath));
const reconciliations = join(folder(freshCrash), "reconciliation");
const priorReceipt = names(reconciliations)
  .map((name) => join(reconciliations, name, "result.json"))
  .find((path) => json(path).writes[0].state === "committed");
assert.ok(priorReceipt);
const originalReceipt = read(priorReceipt);
const wrongReceipt: Array<[string, (data: Record<string, unknown>) => void]> = [
  [
    "request",
    (receipt) => {
      receipt.request_id = "different-request";
    },
  ],
  [
    "target",
    (receipt) => {
      (receipt.result as Record<string, unknown>).issue_id = "different-issue";
    },
  ],
  [
    "result",
    (receipt) => {
      (receipt.result as Record<string, unknown>).number = 99;
    },
  ],
  [
    "commit",
    (receipt) => {
      receipt.confirmed_commit = "different-commit";
    },
  ],
];
for (const [field, corrupt] of wrongReceipt) {
  const altered = JSON.parse(originalReceipt);
  corrupt(altered.writes[0].receipt);
  fs.writeFileSync(priorReceipt, JSON.stringify(altered));
  const [rejected] = JSON.parse(
    invoke(`fresh-issue-invalid-prior-${field}`, ["reconcile", freshCrash], {
      expected: 1,
    }),
  );
  assert.equal(rejected.state, "unresolved");
  assert.match(rejected.reason, /prior receipt does not match/);
  assert.ok(!info(join(folder(freshCrash), "released.json")));
}
fs.writeFileSync(priorReceipt, originalReceipt);
const priorSteps = join(dirname(priorReceipt), "steps");
const priorInspection = names(priorSteps).find((step) =>
  step.endsWith("-inspect-original-receipt"),
);
assert.ok(priorInspection);
const priorOutput = join(priorSteps, priorInspection, "stdout");
const originalOutput = fs.readFileSync(priorOutput);
fs.appendFileSync(priorOutput, " ");
const [badCapture] = JSON.parse(
  invoke("fresh-issue-invalid-prior-capture", ["reconcile", freshCrash], {
    expected: 1,
  }),
);
assert.equal(badCapture.state, "unresolved");
assert.match(
  badCapture.reason,
  /Cannot verify the prior recovery command capture/,
);
assert.ok(!info(join(folder(freshCrash), "released.json")));
fs.writeFileSync(priorOutput, originalOutput);
const [freshReceipt] = JSON.parse(
  invoke("fresh-issue-commit-recovered", ["reconcile", freshCrash]),
);
assert.equal(freshReceipt.state, "committed");
assert.equal(freshReceipt.receipt.result.number, 2);
assert.equal(report("fresh-issue-recovery-report", freshCrash).released, true);

const repeatedIssue = [...issueReplay, "--slot", "a=repeated-issue"];
invoke("named-issue-first", repeatedIssue);
const repeated = runKey(
  invoke("named-issue-second-interrupted", repeatedIssue, {
    expected: 75,
    hook: afterIssueCommit,
  }),
);
const created = join(
  folder(repeated),
  "cases/cli.issue.replay/default/attempt-0001/steps/001-issue-create/stdout",
);
const recorded = json(created).data;
assert.equal(recorded.result.number, 3);
const savedCapture = join(proof, "named-issue-create.stdout");
fs.renameSync(created, savedCapture);
const [unproven] = JSON.parse(
  invoke("named-issue-target-unavailable", ["reconcile", repeated], {
    expected: 1,
  }),
);
assert.equal(unproven.state, "unresolved");
assert.match(unproven.reason, /did not identify its target/);
assert.equal(report("named-issue-unresolved-report", repeated).released, false);
invoke("named-issue-unresolved-slot-refused", repeatedIssue, { expected: 1 });
fs.renameSync(savedCapture, created);
const [repeatedReceipt] = JSON.parse(
  invoke("named-issue-second-recovered", ["reconcile", repeated]),
);
assert.equal(repeatedReceipt.state, "committed");
assert.equal(repeatedReceipt.intent.request_id, recorded.request_id);
assert.equal(
  repeatedReceipt.receipt.confirmed_commit,
  recorded.confirmed_commit,
);
assert.deepEqual(repeatedReceipt.receipt.result, recorded.result);
const repeatedReport = report("named-issue-recovery-report", repeated);
assert.equal(repeatedReport.released, true);
assert.equal(repeatedReport.cases[0].steps[0].exit.process_exit, "unobserved");
invoke("clean-named-repeated-issue", ["clean", "repeated-issue"]);

const clearCrash = runKey(
  invoke("after-A-delete-before-confirmation", smoke, {
    expected: 76,
    hook: `
  const put = Store.prototype.put;
  Store.prototype.put = function(path, record, ...args) {
    if (basename(path) === "a.json" && basename(dirname(path)) === "cleanup" && record.outcome === "cleared") {
      fs.rmdirSync(record.quarantine);
      process.exit(76);
    }
    return put.call(this, path, record, ...args);
  };
`,
  }),
);
const cleanup = join(folder(clearCrash), "cleanup");
const originalIntent = json(join(cleanup, "a.intent.json"));
assert.ok(
  originalIntent.stop_verified &&
    !info(originalIntent.root) &&
    !info(originalIntent.quarantine),
);
assert.ok(!info(join(cleanup, "a.json")));
fs.mkdirSync(originalIntent.root, { mode: 0o700 });
fs.writeFileSync(
  join(originalIntent.root, "protected"),
  "separate directory, not the original generation\n",
);
invoke("replacement-cleanup-refused", ["reconcile", clearCrash], {
  expected: 1,
});
assert.match(read(join(originalIntent.root, "protected")), /^separate/);
const protectedRoot = join(base, "preserved-replacement");
fs.renameSync(originalIntent.root, protectedRoot);
invoke("resume-A-cleanup", ["reconcile", clearCrash]);
assert.equal(json(join(cleanup, "a.json")).outcome, "already-absent");
assert.equal(json(join(cleanup, "b.json")).outcome, "cleared");
assert.ok(
  info(join(folder(clearCrash), "released.json")) &&
    info(join(protectedRoot, "protected")),
);

const moved = runKey(
  invoke("after-A-quarantine-rename", partial, {
    expected: 77,
    hook: `
  const rename = io.renameNew;
  io.renameNew = (...args) => {
    rename(...args);
    if (/^\\.cleanup-.*-a$/.test(args[1])) process.exit(77);
  };
`,
  }),
);
const movedIntent = json(join(folder(moved), "cleanup/a.intent.json"));
assert.ok(
  !info(movedIntent.root) && info(movedIntent.quarantine)?.isDirectory(),
);
invoke("resume-quarantined-A", ["reconcile", moved]);
assert.ok(
  !names(movedIntent.quarantine).length &&
    info(join(folder(moved), "released.json")),
);

const swapped = runKey(
  invoke("quarantine-replaced-after-pin", partial, {
    expected: 1,
    hook: `
  const drain = tree.drain;
  tree.drain = (fd, verify) => {
    const path = fs.readlinkSync('/proc/self/fd/' + fd);
    if (/^\\.cleanup-.*-a$/.test(basename(path))) {
      fs.renameSync(path, path + ".displaced");
      fs.mkdirSync(path, { mode: 0o700 });
      fs.writeFileSync(join(path, 'protected'), 'replacement content must survive\\n');
    }
    drain(fd, verify);
  };
`,
  }),
);
const swappedDir = folder(swapped);
const swapIntent = json(join(swappedDir, "cleanup/a.intent.json"));
const quarantine = swapIntent.quarantine;
const displaced = `${quarantine}.displaced`;
assert.equal(
  read(join(quarantine, "protected")),
  "replacement content must survive\n",
);
assert.ok(
  info(join(displaced, ".local/share/hive-qa/workspace/db"))?.isDirectory(),
);
assert.ok(info(join(swappedDir, "cleanup/a.unresolved.json")));
assert.ok(
  !info(join(swappedDir, "cleanup/a.json")) &&
    !info(join(swappedDir, "released.json")),
);
const replacement = join(base, "preserved-quarantine-replacement");
fs.renameSync(quarantine, replacement);
invoke("missing-unresolved-inode-refused", ["reconcile", swapped], {
  expected: 1,
});
assert.ok(!info(join(swappedDir, "released.json")));
fs.renameSync(displaced, quarantine);
const fd = fs.openSync(quarantine, "r");
try {
  setTag(fd, CLEANUP_TAG, "different-generation", true);
  invoke("same-inode-different-generation-refused", ["reconcile", swapped], {
    expected: 1,
  });
  assert.ok(
    !info(join(swappedDir, "cleanup/a.json")) &&
      !info(join(swappedDir, "released.json")),
  );
  assert.ok(
    info(join(quarantine, ".local/share/hive-qa/workspace/db"))?.isDirectory(),
  );
  setTag(fd, CLEANUP_TAG, swapIntent.inode_tag, true);
} finally {
  fs.closeSync(fd);
}
invoke("resume-only-original-inode", ["reconcile", swapped]);
assert.ok(!names(quarantine).length && info(join(swappedDir, "released.json")));
assert.equal(
  read(join(replacement, "protected")),
  "replacement content must survive\n",
);

const broken = runKey(
  invoke("installed-Hive-short-write", smoke, {
    expected: 1,
    hook: `
  const write = io.write;
  let first = true;
  io.write = (fd, buffer, offset, length, ...args) => {
    if (fs.readlinkSync('/proc/self/fd/' + fd).endsWith('-issue-saved/stdout')) {
      if (!first) return 0;
      first = false;
      length = Math.min(length, 100);
    }
    return write(fd, buffer, offset, length, ...args);
  };
`,
  }),
);
const bad = report("installed-Hive-partial-report", broken).cases[0];
assert.equal(bad.verdict, "error");
assert.equal(bad.steps[0].exit.process_exit, 0);
assert.equal(bad.steps[0].evidence[0].length, 100);
assert.ok(
  !bad.steps[0].evidence[0].complete &&
    bad.steps[0].evidence[0].state === "partial",
);
invoke("reconcile-partial-capture", ["reconcile", broken]);

const malformedRead = runKey(
  invoke(
    "complete-malformed-read",
    [...partial, "--case", "cli.scope.saved:a"],
    {
      expected: 1,
      hook: `
        const append = Store.prototype.append;
        Store.prototype.append = function(fd, chunk, ...args) {
          const path = fs.readlinkSync('/proc/self/fd/' + fd);
          if (path.includes('/cases/cli.scope.partial/') && path.endsWith('-issue-saved/stdout')) {
            chunk[0] = 0x21;
          }
          return append.call(this, fd, chunk, ...args);
        };
      `,
    },
  ),
);
const malformedReport = report("complete-malformed-read-report", malformedRead);
assert.equal(malformedReport.released, true);
assert.deepEqual(
  malformedReport.cases
    .map(({ verdict }: { verdict: string }) => verdict)
    .sort(),
  ["failed", "passed"],
);
const malformed = malformedReport.cases.find(
  ({ case: name }: { case: string }) => name === "cli.scope.partial",
);
assert.match(malformed.reason, /no valid JSON/);
assert.equal(malformed.steps[0].exit.process_exit, 0);
assert.equal(malformed.steps[0].exit.collection_error, null);
assert.ok(
  malformed.steps[0].evidence.every(
    ({ complete }: { complete: boolean }) => complete,
  ),
);
const malformedRetry = runKey(
  invoke("complete-malformed-read-retry", [
    "run",
    "--from",
    malformedRead,
    "--failed",
  ]),
);
const retryReport = report(
  "complete-malformed-read-retry-report",
  malformedRetry,
);
assert.deepEqual(
  retryReport.cases.map(
    ({ case: name, verdict }: { case: string; verdict: string }) => [
      name,
      verdict,
    ],
  ),
  [["cli.scope.partial", "passed"]],
);

const productFailure = `
  const action = Cases.prototype.runAction;
  async function fail(...args) {
    await action.apply(this, args);
    throw new ProductFailure("Synthetic assertion fault for report validation.");
  }
`;
const failed = runKey(
  invoke("original-product-failure", partial, {
    expected: 1,
    hook: `${productFailure}Cases.prototype.runAction = fail;`,
  }),
);
const followUp = runKey(
  invoke("reproduced-failure-passed", ["run", "--from", failed, "--failed"]),
);
const summary = invoke("follow-up-report-readable", ["report", followUp]);
const history = invoke("follow-up-history-readable", ["report", "--history"]);
assert.ok(
  [summary, history].every((text) =>
    text.split("\n").every((line) => line.length <= 80),
  ),
);
assert.ok(
  summary.includes(failed) && summary.includes("Original verdict failed"),
);
assert.ok(
  history.includes(`Follow-up [${followUp}]`) &&
    history.includes("Original failed cases 1"),
);
const recovered = report("follow-up-report-json", followUp);
assert.deepEqual(
  recovered.cases.map((row: { verdict: string }) => row.verdict),
  ["passed"],
);
assert.deepEqual(
  recovered.origin.cases.map((row: { verdict: string }) => row.verdict),
  ["failed"],
);

const twice = runKey(
  invoke("same-case-two-attempts", partial, {
    hook:
      productFailure +
      `
  const execute = caseExecution.execute;
  caseExecution.execute = async (store, run, ...args) => {
    Cases.prototype.runAction = fail;
    const [path, result] = await execute(store, run, ...args);
    store.put(join(path, "result.json"), result, run, true);
    Cases.prototype.runAction = action;
    return execute(store, run, ...args);
  };
`,
  }),
);
const aggregate = report("same-case-two-attempts-report", twice);
assert.ok(aggregate.cases.length === 1 && aggregate.cases[0].attempts === 2);
assert.deepEqual(
  aggregate.cases[0].attempt_history.map(
    (item: { verdict: string }) => item.verdict,
  ),
  ["failed", "passed"],
);
const readable = invoke("same-case-two-attempts-readable", ["report", twice]);
assert.ok(
  readable.includes("Plan 1 · Attempts 2") &&
    readable.includes("Attempt 1 · failed"),
);
assert.ok(readable.split("\n").every((line) => line.length <= 80));
assert.deepEqual(names(managed), []);
console.log("All WSL installed CLI acceptance checks passed.");
