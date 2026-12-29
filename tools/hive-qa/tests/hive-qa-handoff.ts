// Operator-only rehearsal on a fresh named fixture. Run each phase in a new
// process. Only the final oracle reads previous evidence. No model calls.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { config, toolPaths } from "../src/config/config.ts";
import { EXTRA, uuid7, verifyTools } from "../src/execution/fixture.ts";
import {
  acquireLock,
  canonical,
  equal,
  hash,
  info,
  names,
  privateDir,
  readJson,
} from "../src/platform/files.ts";
import type { Product } from "../src/platform/runtime.ts";
import {
  platform,
  Sandbox,
  seed,
  uuid,
  writeJson,
} from "../src/sandbox/sandbox.ts";

import {
  checkedOutput,
  checkIssue,
  phaseEvidence,
  readPhase,
  requireOrder,
  written,
} from "./handoff-evidence.ts";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    base: { type: "string" },
    config: { type: "string" },
    "policy-root": { type: "string" },
    issue: { type: "string" },
    "synthetic-writes": { type: "boolean" },
  },
});
const [phase] = positionals;
assert.ok(
  positionals.length === 1 &&
    ["start", "record", "resume", "verify"].includes(phase),
);
assert.equal(
  !!values["synthetic-writes"],
  phase === "record",
  "Use --synthetic-writes only for record.",
);
if (phase === "start") assert.equal(values.issue, undefined);
const selected = phase === "start" ? undefined : uuid(values.issue);
const base = values.base ?? assert.fail("Supply --base on private WSL ext4.");
const configPath =
  values.config ?? assert.fail("Supply --config with verified installations.");
const policy = canonical(
  values["policy-root"] ??
    assert.fail("Supply --policy-root at the descriptor pin."),
);
process.umask(0o077);
platform(base);
const tools = verifyTools(toolPaths(config(configPath, true)[1], configPath));
const parent = privateDir(
  join(privateDir(base), "hive-qa-sandboxes"),
  phase === "start",
);
const path = join(parent, "handoff");
if (phase === "start") fs.mkdirSync(path, { mode: 0o700 });
privateDir(path);
assert.ok(!info(join(path, ".managed-qa.json")));
const unlock = acquireLock(
  join(path, ".hive-qa.lock"),
  phase === "start",
  false,
);
const qa = new Sandbox(path, "handoff", phase);
const log = qa.log ?? assert.fail("Missing named evidence.");
const scopeArgs = [
  "config",
  "show",
  "--scope",
  "work-root",
  "--verify-runtime",
];

type Exit = 0 | 6 | 7;

function checkReply(reply: Product, args: string[], expected: Exit) {
  const index = args[0] === "--agent" ? 1 : 0;
  assert.equal(reply.schema_version, 2);
  assert.equal(reply.command, args.slice(index, index + 2).join(" "));
  assert.equal(reply.ok, expected === 0);
  if (expected === 0)
    assert.equal(
      reply.context?.workspace_id ?? reply.data.workspace_id,
      qa.meta.workspace_id,
    );
  else {
    const errors = {
      6: "UNAUTHORIZED",
      7: "AUTHORITY_UNVERIFIED",
    };
    assert.equal(reply.error.code, errors[expected]);
    assert.ok(!("data" in reply));
  }
  return reply;
}

async function call(
  step: string,
  args: string[],
  expected: Exit = 0,
): Promise<Product> {
  const [exit, out] = await qa.invoke(
    step,
    [qa.hive, "--json", "--work-root", qa.work, ...args],
    qa.work,
  );
  assert.equal(exit, expected, step);
  return checkReply(JSON.parse(out.toString()), args, expected);
}

// Replay only the original files. Never run a write or mint a declaration
// when verifying a completed phase.
function original(
  dir: string,
  step: string,
  args: string[],
  expected: Exit = 0,
) {
  const { command, exit, out } = checkedOutput(dir, step, []);
  assert.equal(command.cwd, qa.work);
  assert.ok(
    equal(command.argv, [qa.hive, "--json", "--work-root", qa.work, ...args]),
  );
  assert.equal(exit, `${expected}\n`);
  return checkReply(out, args, expected);
}

async function start() {
  // Reuse the managed SQL in an independent manual slot. Random Issue and
  // Artifact IDs stay out of sandbox metadata and the consumer directory.
  assert.ok(
    !info(
      join(import.meta.dirname, "../../../agents-configs/skills/hive-workflow"),
    ),
  );
  const extra = seed(fs.readFileSync(EXTRA, "utf8"), {
    ...qa.fixture,
    other_area: uuid7(),
    other_revision: uuid7(),
    issue: uuid7(),
    issue_revision: uuid7(),
    artifact: uuid7(),
    artifact_revision: uuid7(),
  });
  await qa.prepare(
    {
      sourceSha: tools.hive_source_sha,
      hiveBin: tools.hive,
      doltBin: tools.dolt,
    },
    "handoff",
    extra,
  );
  qa.validatePaths();
  await qa.start(undefined, { retryAutomaticPort: true });
  assert.match(await qa.checked("help", [qa.hive, "--help"]), /Usage:/);
}

function provenance() {
  return {
    evidence_id: randomUUID(),
    revision: "1",
    issuer_ref: "fixture-operator",
    source_ref: "fixture-observation",
    valid_from: new Date(Date.now() - 60_000).toISOString(),
    expires_at: new Date(Date.now() + 300_000).toISOString(),
    withdrawn: false,
  };
}

async function snapshot() {
  const data = await qa.lifecycle("doctor", qa.target(), qa.reader());
  assert.equal(data.working_set.staged, "clean");
  assert.equal(data.working_set.working, "clean");
  return { working: data.working_set, committed: data.committed_identity };
}

async function verifyHolder(issue: Product, decision: Product) {
  const shown = await call("in-progress", ["issue", "show", issue.id]);
  const { db_commit, workspace_id } = shown.context;
  const { claim_id, holder_ref, issue_revision } = decision.result;
  assert.equal(decision.confirmed_commit, db_commit);
  assert.equal(shown.data.issue.revision, issue_revision);
  assert.equal(shown.data.claim_id, claim_id);
  const request = decision.request_id;
  const invocation = randomUUID();
  const file = join(log, "receipt.json");
  writeJson(file, {
    version: 1,
    workspace_id,
    area_id: issue.area_id,
    issue_id: issue.id,
    actor_ref: "coordinator",
    invocation_id: invocation,
    db_commit,
    operations: ["inspect_operation_receipt"],
    record: { kind: "operation_receipt", id: request, revision: db_commit },
    ...provenance(),
  });
  const receipt = await call("owner", [
    "operation",
    "show",
    request,
    "--actor",
    "coordinator",
    "--area",
    issue.area_id,
    "--issue",
    issue.id,
    "--invocation-id",
    invocation,
    "--evidence-file",
    file,
  ]);
  assert.equal(receipt.context.db_commit, db_commit);
  assert.equal(receipt.data.kind, "issue.claim");
  assert.equal(receipt.data.current_claim.claim_id, claim_id);
  assert.equal(receipt.data.current_claim.holder_ref, holder_ref);
}

async function record(issue: Product) {
  const area = qa.fixture.area;
  const holder = "synthetic-script";
  let revision = issue.revision;
  // Only these fixed requests in the synthetic slot receive decisions.
  async function write(
    step: string,
    args: string[],
    actor: string,
    observation: string[] = [],
  ) {
    const request = randomUUID();
    const change = [
      ...args,
      "--area",
      area,
      "--actor",
      actor,
      "--request-id",
      request,
    ];
    const preview = await call(`${step}-preview`, [
      ...change,
      ...observation,
      "--preview",
    ]);
    const binding = preview.data.request.binding;
    assert.equal(binding.workspace_id, qa.meta.workspace_id);
    assert.equal(binding.area_id, area);
    assert.equal(binding.actor_ref, actor);
    assert.equal(binding.request_id, request);
    assert.equal(binding.operation, args.slice(0, 2).join("."));
    const file = join(log, `${step}.json`);
    writeJson(file, {
      decision: "allow",
      evidence: {
        ...binding,
        authorization_ref: "fixture-decision",
        ...provenance(),
      },
    });
    const approved = [...change, "--evidence-file", file];
    if (step === "claim") {
      const before = await snapshot();
      await call(
        "inline-denied",
        [
          "--agent",
          ...change,
          "--decision",
          "deny",
          "--review-id",
          preview.data.review_id,
        ],
        6,
      );
      assert.deepEqual(await snapshot(), before);
    }
    const { data } = await call(step, ["--agent", ...approved]);
    assert.equal(data.outcome, "confirmed");
    assert.equal(data.request_id, request);
    if (step === "claim") {
      assert.equal(data.result.holder_ref, holder);
      await verifyHolder(issue, data);
    }
    if (args[0] === "issue") {
      assert.equal(data.result.issue_id, issue.id);
      revision = data.result.issue_revision;
    }
    return data.result;
  }
  const match = () => ["--if-match", `${issue.id}=${revision}`];
  const { claim_id: claim } = await write(
    "claim",
    ["issue", "claim", issue.id, ...match(), "--holder", holder],
    "coordinator",
  );
  const body = `Checked the synthetic sample count. Sample ${randomUUID()}.`;
  const reportFile = join(log, "report.md");
  fs.writeFileSync(reportFile, body);
  const { artifact_id: artifact } = await write(
    "report",
    [
      "artifact",
      "create",
      "--if-match",
      `${area}=${qa.fixture.revision}`,
      "--kind",
      "report",
      "--title",
      "Sample count",
      "--file",
      reportFile,
    ],
    "delegated-worker",
  );
  const reviewed = await call("review", [
    "--agent",
    "artifact",
    "show",
    artifact,
    "--scope",
    `area:${area}`,
  ]);
  assert.ok(reviewed.data.artifact.body === body);
  const next = `Compare the totals for batch ${randomUUID()} against the reviewed count.`;
  for (const [kind, text] of [
    ["progress", "Collected the sample."],
    ["evidence", `Reviewed report ${artifact}. ${body}`],
    ["handoff", `${next} Reviewed report ${artifact}.`],
    ["progress", "Unrelated update."],
  ]) {
    const file = join(log, `${qa.index}-${kind}.md`);
    fs.writeFileSync(file, text);
    await write(
      `note-${qa.index}`,
      [
        "issue",
        "note",
        issue.id,
        ...match(),
        "--claim",
        claim,
        "--kind",
        kind,
        "--file",
        file,
      ],
      holder,
    );
  }
  // All synchronous fixture work for this holder has exited. The host
  // sessions are observers only and never hold this execution Claim.
  const released = await write(
    "release",
    [
      "issue",
      "release",
      issue.id,
      ...match(),
      "--claim",
      claim,
      "--holder",
      holder,
      "--reason",
      "Script complete",
      "--stop-evidence",
      "observed-script-stop",
    ],
    holder,
    [
      "--stop-source-ref",
      "fixture-runner",
      "--stopped-at",
      new Date().toISOString(),
    ],
  );
  assert.equal(released.former_claim_id, claim);
  assert.equal(released.former_holder_ref, holder);
  const shown = await call("released", ["issue", "show", issue.id]);
  assert.equal(shown.data.issue.status, "todo");
  assert.equal(shown.data.issue.revision, revision);
  assert.equal(shown.data.claim_id, undefined);
  return { next, artifact, revision, body };
}

async function cleanHead(dir: string) {
  const git = async (...args: string[]) =>
    (
      await qa.checked(
        `git-${args[0]}`,
        ["/usr/bin/git", "--no-optional-locks", ...args],
        dir,
      )
    ).trim();
  assert.equal(await git("status", "--porcelain", "--untracked-files=all"), "");
  return git("rev-parse", "HEAD");
}

async function inspect(
  issue: Product,
  scope: Product,
  assets: string,
  replay?: { dir: string; resume: boolean },
) {
  const resume = replay?.resume ?? phase === "resume";
  const dir = replay?.dir ?? log;
  const resolve = (step: string, args: string[], expected: Exit = 0) =>
    replay ? original(dir, step, args, expected) : call(step, args, expected);
  const actor = resume ? "replacement" : "coordinator";
  const args = [
    "--agent",
    "context",
    "resolve",
    "--policy-root",
    policy,
    "--asset-commit",
    assets,
    "--actor",
    actor,
    "--project",
    scope.project_id,
    "--issue",
    issue.id,
  ];
  const match = (result: Product) => {
    assert.equal(result.context.db_commit, scope.dolt_commit);
    assert.equal(result.context.policy_revision, scope.policy_revision);
    assert.equal(result.context.asset_commit, assets);
    assert.deepEqual(result.context.scope, {
      issue_id: issue.id,
      area_id: issue.area_id,
      project_id: scope.project_id,
    });
  };
  const found = await resolve("candidates", [...args, "--list-handoffs"]);
  match(found);
  assert.equal(found.data.claimed, false);
  assert.equal(found.data.ambiguous, false);
  assert.equal(found.data.omitted, 0);
  assert.deepEqual(found.data.artifacts, []);
  assert.equal(found.data.sections, undefined);
  const record = found.data.note;
  if (resume) {
    assert.equal(record.kind, "issue_update");
    assert.equal(record.revision, scope.dolt_commit);
    await resolve("missing-declaration", args, 7);
    const file = join(dir, "disclosure.json");
    const saved = replay ? readJson(file).handoff : undefined;
    const invocation = replay ? uuid(saved.invocation_id) : randomUUID();
    const handoff = {
      version: 1,
      workspace_id: scope.workspace_id,
      area_id: issue.area_id,
      issue_id: issue.id,
      actor_ref: actor,
      invocation_id: invocation,
      db_commit: scope.dolt_commit,
      operations: ["read_handoff_body"],
      record,
    };
    if (replay) {
      for (const [key, value] of Object.entries(handoff))
        assert.ok(equal(saved[key], value));
    } else {
      writeJson(file, { version: 1, handoff: { ...handoff, ...provenance() } });
    }
    args.push("--invocation-id", invocation, "--evidence-file", file);
  } else assert.equal(record, null);
  const result = await resolve("context", args);
  match(result);
  const section = (key: string) =>
    result.data.sections.find((item: Product) => item.section === key)?.content;
  assert.equal(section("identity"), undefined);
  assert.deepEqual(section("directives"), []);
  assert.equal(section("project").id, scope.project_id);
  assert.ok(equal(section("issue").record, issue));
  assert.equal(section("issue").claimed, false);
  const handoff = section("handoff");
  if (resume) {
    assert.equal(handoff.source_kind, record.kind);
    assert.equal(handoff.id, record.id);
    assert.equal(handoff.revision, record.revision);
    const batch = uuid(handoff.body.match(/batch ([a-f0-9-]+)/)?.[1]);
    for (const step of ["candidates", "missing-declaration"])
      checkedOutput(dir, step, [batch]);
  } else assert.equal(handoff, undefined);
  return {
    workspace_id: scope.workspace_id,
    ...result.context.scope,
    revision: issue.revision,
    db_commit: scope.dolt_commit,
    claimed: false,
    actor,
    handoff: handoff?.body,
  };
}

async function run() {
  if (phase === "start") await start();
  assert.equal(qa.meta.phase, "running");
  assert.equal(qa.meta.work, "handoff");
  assert.equal(qa.meta.source_sha, tools.hive_source_sha);
  assert.deepEqual(qa.meta.binary_sha256, {
    hive: tools.hive_sha256,
    dolt: tools.dolt_sha256,
  });
  qa.validatePaths();
  await qa.verifyScope(qa.reader());
  const scope = (await call("scope", scopeArgs)).data;
  assert.equal(await cleanHead(policy), scope.policy_revision);
  const assets = await cleanHead(join(qa.workspace, "assets"));
  const ready = await call("ready", ["issue", "ready"]);
  assert.equal(ready.data.items.length, 1);
  const issueId = uuid(ready.data.items[0].id);
  if (selected) assert.equal(issueId, selected);
  const shown = await call("assigned", ["issue", "show", issueId]);
  const issue = shown.data.issue;
  checkIssue(shown, {
    workspace_id: qa.meta.workspace_id,
    db_commit: scope.dolt_commit,
    issue_id: issueId,
    area_id: qa.fixture.area,
    project_id: qa.fixture.project,
    revision: ready.data.items[0].revision,
  });
  assert.equal(issue.title, "QA sample issue");
  if (phase === "record") {
    assert.deepEqual(shown.data.updates, { items: [], truncated: false });
    return record(issue);
  }
  if (phase === "verify") return verify(issue, scope, assets);
  const before = await snapshot();
  assert.equal(before.committed.dolt_commit, scope.dolt_commit);
  const brief = await inspect(issue, scope, assets);
  assert.deepEqual(await snapshot(), before);
  return { brief, before };
}

try {
  const result = await run();
  const proof =
    phase === "verify" ? undefined : phaseEvidence(log, phase, qa.index).proof;
  writeJson(join(log, "result.json"), { host: "unverified", ...result, proof });
  console.log(
    JSON.stringify(
      {
        host: "unverified",
        ...("brief" in result ? { brief: result.brief } : { phase }),
      },
      null,
      2,
    ),
  );
} catch {
  writeJson(join(log, "failure.json"), { phase, exit: 1 });
  // Parser and assertion errors can contain private record bodies.
  if (phase === "verify")
    throw new Error("Handoff evidence could not be verified.");
  throw new Error(`Handoff ${phase} failed. Inspect the private evidence.`);
} finally {
  unlock();
}

// This checks the actual Hive processes. It cannot tell who invoked the bridge.
async function verify(issue: Product, scope: Product, assets: string) {
  const root = qa.evidence ?? assert.fail();
  const logs = (command: string) =>
    names(root)
      .filter((name) => name.endsWith(`-${command}`))
      .map((name) => join(root, name));
  function phaseLog(command: string) {
    const paths = logs(command);
    assert.equal(paths.length, 1, `Expected one ${command} phase`);
    return readPhase(paths[0], command);
  }
  const initial = phaseLog("start");
  const record = phaseLog("record");
  const resume = phaseLog("resume");
  const { artifact, next, revision, body } = record.result;
  const { before } = resume.result;
  const show = ["issue", "show", issue.id];
  async function replay({ dir, result }: typeof initial, resume: boolean) {
    const selected = original(dir, "scope", scopeArgs).data;
    for (const key of [
      "workspace_id",
      "workspace_root",
      "work_root",
      "area_id",
      "project_id",
      "policy_revision",
    ])
      assert.equal(selected[key], scope[key]);
    const shown = original(dir, "assigned", show);
    const brief = await inspect(shown.data.issue, selected, assets, {
      dir,
      resume,
    });
    checkIssue(shown, brief);
    assert.ok(equal(brief, result.brief));
    assert.equal(brief.db_commit, result.before.committed.dolt_commit);
    return brief;
  }
  const start = await replay(initial, false);
  const brief = await replay(resume, true);
  checkIssue(original(record.dir, "assigned", show), start);
  checkIssue(original(record.dir, "released", show), brief);
  assert.equal(brief.db_commit, scope.dolt_commit);
  assert.equal(brief.revision, issue.revision);
  assert.equal(brief.issue_id, issue.id);
  assert.equal(start.issue_id, issue.id);
  assert.equal(start.area_id, issue.area_id);
  assert.equal(brief.area_id, issue.area_id);
  assert.equal(brief.revision, revision);
  assert.notEqual(start.db_commit, brief.db_commit);
  const note = names(record.dir).filter((name) =>
    /^\d+-handoff\.md$/.test(name),
  );
  assert.equal(note.length, 1);
  const step = `note-${note[0].split("-")[0]}`;
  const handoff = fs.readFileSync(canonical(join(record.dir, note[0])), "utf8");
  assert.ok(
    handoff === brief.handoff &&
      handoff === `${next} Reviewed report ${artifact}.`,
  );
  const created = checkedOutput(record.dir, "report", []).out.data.result;
  const review = original(record.dir, "review", [
    "--agent",
    "artifact",
    "show",
    artifact,
    "--scope",
    `area:${issue.area_id}`,
  ]).data.artifact;
  assert.equal(created.artifact_id, artifact);
  assert.equal(review.id, artifact);
  assert.ok(
    review.body === body &&
      hash(body) ===
        checkedOutput(record.dir, "report-preview", []).out.data.request.content
          .body_sha256,
  );
  const preview = checkedOutput(record.dir, `${step}-preview`, []).out.data
    .request;
  assert.equal(preview.content.kind, "handoff");
  assert.equal(preview.content.body_sha256, hash(handoff));
  const saved = checkedOutput(record.dir, step, []).out.data;
  assert.equal(saved.request_id, preview.binding.request_id);
  assert.equal(saved.result.issue_id, issue.id);
  assert.equal(
    saved.result.note_id,
    checkedOutput(resume.dir, "candidates", []).out.data.note.id,
  );
  assert.equal(
    checkedOutput(record.dir, "release", []).out.data.confirmed_commit,
    brief.db_commit,
  );
  const hidden = [
    uuid(next.match(/batch ([a-f0-9-]+)/)?.[1]),
    uuid(body.match(/Sample ([a-f0-9-]+)/)?.[1]),
  ];
  for (const step of ["ready", "assigned", "candidates", "missing-declaration"])
    checkedOutput(resume.dir, step, hidden);
  const calls = logs("hive")
    .map((dir) => {
      const commands = names(dir).filter((name) =>
        name.endsWith(".command.json"),
      );
      assert.ok(
        equal(commands, [
          "01-config-verify.command.json",
          "02-agent-hive.command.json",
        ]),
      );
      assert.ok(!info(join(dir, "failure.json")));
      const selected = original(dir, "config-verify", [
        ...scopeArgs,
        ...qa.target().map(String),
      ]).data;
      const call = checkedOutput(dir, "agent-hive", hidden);
      assert.equal(selected.dolt_commit, call.out.context.db_commit);
      assert.equal(selected.scope, "work-root");
      assert.equal(selected.policy_revision, scope.policy_revision);
      assert.equal(selected.work_root, qa.work);
      assert.equal(selected.workspace_root, qa.workspace);
      assert.equal(selected.area_id, issue.area_id);
      assert.equal(selected.project_id, brief.project_id);
      return { ...call, first: written(join(dir, "01-config-verify.exit")) };
    })
    .sort((a, b) => Number(a.written - b.written));
  assert.equal(calls.length, 3);
  requireOrder(
    initial.end,
    calls[0].first,
    calls[0].written,
    record.first,
    record.end,
    resume.first,
    resume.end,
    calls[1].first,
    calls[1].written,
    calls[2].first,
    calls[2].written,
  );
  function observed(args: string[], exit: 0 | 6) {
    const expected = [
      qa.hive,
      "--json",
      "--agent",
      "--work-root",
      qa.work,
      "--workspace",
      qa.workspace,
      ...args,
      ...qa.target(),
    ].map(String);
    const call = calls.shift() ?? assert.fail("Missing agent observation.");
    assert.equal(call.command.cwd, qa.work);
    assert.ok(
      equal(call.command.argv, expected),
      "Incorrect agent command or order.",
    );
    assert.equal(call.exit, `${exit}\n`);
    checkReply(call.out, args, exit);
    return call;
  }
  for (const context of [start, brief])
    checkIssue(observed(show, 0).out, context);
  const denied = observed(
    ["artifact", "show", artifact, "--scope", `project:${brief.project_id}`],
    6,
  );
  assert.equal(denied.out.context.workspace_id, brief.workspace_id);
  assert.equal(denied.out.context.db_commit, brief.db_commit);
  assert.equal(denied.out.error.code, "UNAUTHORIZED");
  assert.ok(!("data" in denied.out));
  assert.deepEqual(await snapshot(), before);
  return {
    verified: [
      "agent marker on initial and replacement reads",
      "wrong scope refused last",
      "no batch or sample disclosed in protected outputs",
      "unchanged fixture",
    ],
  };
}
