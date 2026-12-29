/// <reference lib="esnext.temporal" />

import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { join, relative } from "node:path";
import type { Case, Target, WriteIntent } from "../cases/cases.ts";
import {
  canonical,
  digest,
  encode,
  equal,
  info,
  names,
  privateDir,
  publish,
  readJson,
} from "../platform/files.ts";
import { message, type Product, QAError } from "../platform/runtime.ts";
import type { CaseOutcome, Manifest } from "../results/read-run.ts";
import { parseRecordedJson } from "../results/store.ts";
import { uuid } from "../sandbox/sandbox.ts";
import {
  ACTOR,
  type Fixture,
  type Fixtures,
  syntheticCreateInput,
} from "./fixture.ts";
import type { Reservation } from "./reservations.ts";

interface ObservedWrite {
  state: string;
  reason?: string;
  receipt?: Product;
  recovery?: Product | null;
}
type ReconciledWrite = ObservedWrite & { intent: WriteIntent };
type PriorWrite = { attempt: string; write: ReconciledWrite };

function recoveryRecord<T = Product>(path: string): T {
  const file = info(path);
  if (!file?.isFile() || file.size > 64 * 1024)
    throw new QAError("Cannot read the original recovery record.");
  return readJson<T>(path);
}

function approvalInstant(value: unknown): Temporal.Instant | undefined {
  if (
    typeof value !== "string" ||
    value.length > 35 ||
    !/^\d{4}-\d{2}-\d{2}t\d{2}:\d{2}:[0-5]\d(?:\.\d{1,9})?(?:z|[+-]\d{2}:\d{2})$/i.test(
      value,
    )
  )
    return;
  try {
    return Temporal.Instant.from(value);
  } catch {
    return;
  }
}

function readIssueInput(path: string, limit: number): Product {
  const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = fs.constants;
  const fd = fs.openSync(canonical(path), O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
  try {
    const file = fs.fstatSync(fd);
    if (file.isFile() && file.size <= limit) {
      const bytes = Buffer.alloc(file.size + 1);
      const count = fs.readSync(fd, bytes);
      if (count === file.size)
        return parseRecordedJson(bytes.subarray(0, count)) as Product;
    }
    throw new QAError("Cannot read the original Issue input record.");
  } finally {
    fs.closeSync(fd);
  }
}

function verifyIssueApproval(
  approval: Product,
  expected: ReturnType<typeof syntheticCreateInput>["approval"],
  started: Temporal.Instant,
): void {
  const { decision, evidence, ...extra } = approval;
  const { valid_from, expires_at, bot_id, ...binding } = evidence ?? {};
  if (
    decision !== "allow" ||
    Object.keys(extra).length ||
    (bot_id !== undefined && bot_id !== null) ||
    !equal(binding, expected)
  )
    throw new QAError(
      "The original Issue body or approval does not match the request.",
    );
  const from = approvalInstant(valid_from);
  const until = approvalInstant(expires_at);
  if (
    !from ||
    !until ||
    Temporal.Instant.compare(from, started) > 0 ||
    Temporal.Instant.compare(started, until) >= 0
  )
    throw new QAError(
      "The original Issue approval was not valid at the recorded invocation time.",
    );
}

function verifyIssueIntent(
  root: string,
  binding: Reservation | undefined,
  fixture: Fixture | undefined,
  intent: WriteIntent,
  attempt: string,
): string {
  const scope = binding?.scope;
  if (
    intent.kind !== "issue" ||
    intent.purpose !== "replay" ||
    intent.actor !== ACTOR ||
    uuid(intent.request_id) !== intent.request_id ||
    binding?.phase !== "bound" ||
    binding.generation !== intent.generation ||
    !scope ||
    scope.workspace_id !== intent.workspace_id ||
    scope.records.area !== intent.area_id ||
    scope.workspace_root !== join(root, ".local/share/hive-qa/workspace")
  )
    throw new QAError(
      "The Issue write intent does not match its original bound slot.",
    );
  const input = syntheticCreateInput(
    root,
    "issue",
    intent.request_id,
    intent.workspace_id,
    intent.area_id,
  );
  const steps = join(attempt, "steps");
  const creates = names(steps).filter((name) =>
    /^\d+-issue-create$/.test(name),
  );
  if (creates.length !== 1)
    throw new QAError(
      "Cannot identify the original Issue creation invocation.",
    );
  const step = join(steps, creates[0]);
  const { argv, started } = readIssueInput(
    join(step, "invocation.json"),
    64 * 1024,
  );
  if (
    intent.fingerprint !== input.fingerprint ||
    intent.body_sha256 !== input.bodyHash ||
    !equal(argv, [join(root, "bin/hive"), "--json", "--agent", ...input.args])
  )
    throw new QAError(
      "The Issue write intent does not match the original request input.",
    );
  const milliseconds = typeof started === "number" ? started * 1000 : NaN;
  if (
    !Number.isFinite(milliseconds) ||
    milliseconds < 0 ||
    milliseconds > 8.64e15
  )
    throw new QAError("Cannot verify the original Issue invocation time.");
  // Once cleanup has removed the fixture, only independently verified prior
  // recovery can proceed. Its Hive receipt checked original approval at
  // creation, but the removed approval window cannot be read again.
  if (fixture) {
    const body = info(input.bodyPath);
    if (
      !body?.isFile() ||
      body.size > 64 * 1024 ||
      digest(input.bodyPath) !== input.bodyHash
    )
      throw new QAError(
        "The original Issue body or approval does not match the request.",
      );
    verifyIssueApproval(
      readIssueInput(input.evidencePath, 16 * 1024), // Hive MAX_DECLARATION_BYTES.
      input.approval,
      Temporal.Instant.fromEpochMilliseconds(Math.round(milliseconds)),
    );
  }
  return step;
}

function originalIssueCandidate(intent: WriteIntent, step: string) {
  const stdout = join(step, "stdout");
  if (!info(stdout)) return;
  let recorded: Product;
  try {
    recorded = recoveryRecord(stdout);
  } catch (error) {
    if (error instanceof SyntaxError) return;
    throw error;
  }
  const { data, context } = recorded;
  if (
    recorded.ok !== true ||
    recorded.command !== "issue create" ||
    data?.kind !== "issue.create" ||
    data.outcome !== "confirmed" ||
    data.request_id !== intent.request_id ||
    data.result?.area_id !== intent.area_id ||
    context?.workspace_id !== intent.workspace_id ||
    context.scope?.area_id !== intent.area_id ||
    context.scope.issue_id !== data.result.issue_id ||
    typeof data.confirmed_commit !== "string" ||
    context.db_commit !== data.confirmed_commit
  )
    return;
  return {
    issue: uuid(data.result.issue_id),
    commit: data.confirmed_commit,
    result: data.result,
  };
}

type IssueCandidate = NonNullable<ReturnType<typeof originalIssueCandidate>>;

function matchesIssueReceipt(
  receipt: Product | undefined,
  intent: WriteIntent,
  candidate: IssueCandidate,
): boolean {
  return (
    receipt?.outcome === "confirmed" &&
    receipt.kind === "issue.create" &&
    receipt.request_id === intent.request_id &&
    receipt.confirmed_commit === candidate.commit &&
    equal(receipt.result, candidate.result)
  );
}

function matchesIssueContext(
  context: Product | undefined,
  intent: WriteIntent,
  candidate: IssueCandidate,
): boolean {
  return (
    context?.workspace_id === intent.workspace_id &&
    context.scope?.area_id === intent.area_id &&
    context.scope.issue_id === candidate.issue
  );
}

function recordedRecoveryOutput(
  folder: string,
  attempt: string,
  name: string,
  argvPrefix: string[],
): Product | undefined {
  const steps = join(attempt, "steps");
  const recorded = names(steps).filter((step) => step.endsWith(`-${name}`));
  // A later result can carry forward a receipt from an earlier attempt.
  if (!recorded.length) return;
  if (recorded.length !== 1)
    throw new QAError("The prior recovery command is ambiguous.");
  const step = join(steps, recorded[0]);
  const stdout = join(step, "stdout");
  const { argv } = recoveryRecord(join(step, "invocation.json"));
  const exit = recoveryRecord(join(step, "exit.json"));
  const evidence = recoveryRecord(join(step, "evidence.json"));
  const capture = info(stdout);
  if (
    !Array.isArray(argv) ||
    !equal(argv.slice(0, argvPrefix.length), argvPrefix) ||
    exit.process_exit !== 0 ||
    exit.collection_error !== null ||
    !capture?.isFile() ||
    capture.size > 64 * 1024 ||
    !Array.isArray(evidence) ||
    !evidence.some(
      (item) =>
        item?.path === relative(folder, stdout) &&
        item.grade === "private_raw" &&
        item.complete === true &&
        item.length === capture.size &&
        item.sha256 === digest(stdout),
    )
  )
    throw new QAError("Cannot verify the prior recovery command capture.");
  return recoveryRecord(stdout);
}

function verifiedPriorIssue(
  folder: string,
  root: string,
  intent: WriteIntent,
  issueStep: string,
  prior: PriorWrite[],
): ObservedWrite {
  const candidate = originalIssueCandidate(intent, issueStep);
  const hive = join(root, "bin/hive");
  const workspace = join(root, ".local/share/hive-qa/workspace");
  let verified: ObservedWrite | undefined;
  const state = prior[0].write.state;
  for (const { attempt, write } of prior) {
    if (!equal(write.intent, intent) || write.state !== state)
      throw new QAError(
        "The prior reconciliation differs from the original Issue request.",
      );
    if (
      state === "committed" &&
      candidate &&
      matchesIssueReceipt(write.receipt, intent, candidate)
    ) {
      const output = recordedRecoveryOutput(
        folder,
        attempt,
        "inspect-original-receipt",
        [
          hive,
          "--json",
          "operation",
          "show",
          intent.request_id,
          "--area",
          intent.area_id,
          "--issue",
          candidate.issue,
          "--actor",
          intent.actor,
        ],
      );
      if (output) {
        if (
          output.ok !== true ||
          output.command !== "operation show" ||
          !matchesIssueContext(output.context, intent, candidate) ||
          !equal(output.data, write.receipt)
        )
          throw new QAError(
            "The prior receipt differs from the captured Issue inspection.",
          );
        verified = write;
      }
    } else if (state === "not_committed" && !candidate) {
      const recovery = write.recovery;
      if (
        recovery?.outcome !== "rolled_back" ||
        recovery.workspace_id !== intent.workspace_id ||
        recovery.workspace_root !== workspace ||
        recovery.state !== "stopped" ||
        recovery.process_exit !== "pidfd_verified" ||
        recovery.pending_request !== "unrecorded"
      )
        throw new QAError(
          "The prior rollback differs from the original Workspace recovery.",
        );
      const output = recordedRecoveryOutput(folder, attempt, "recover", [
        hive,
        "--json",
        "--workspace",
        workspace,
        "workspace",
        "recover",
        "--dolt-bin",
        join(root, "bin/dolt"),
      ]);
      if (output) {
        if (
          output.ok !== true ||
          output.command !== "workspace recover" ||
          !equal(output.data, recovery)
        )
          throw new QAError(
            "The prior rollback differs from the captured Workspace recovery.",
          );
        verified = write;
      }
    } else {
      throw new QAError(
        "The prior receipt does not match the original Issue request, result and commit.",
      );
    }
  }
  if (!verified)
    throw new QAError(
      "The original capture for the prior Issue recovery is unavailable.",
    );
  return verified;
}

async function observeReceipt(
  fixture: Fixture,
  intent: WriteIntent,
  issueStep?: string,
): Promise<ObservedWrite> {
  const qa = fixture.qa;
  const pending = join(qa.workspaceState(), "pending-request.json");
  let recovery = null;
  if (info(pending)) {
    const marker = readJson(pending);
    if (
      marker.request_id !== intent.request_id ||
      marker.fingerprint !== intent.fingerprint ||
      marker.kind !== `${intent.kind}.create` ||
      marker.workspace_id !== intent.workspace_id ||
      marker.area_id !== intent.area_id
    ) {
      return {
        state: "unresolved",
        reason: "Pending record does not match the original exact request.",
      };
    }
    const unlock = fixture.commandLock();
    try {
      if (qa.meta.phase !== "stopped") await qa.stop();
      recovery = await qa.lifecycle("recover", ["--dolt-bin", qa.dolt]);
      if (recovery.outcome === "rolled_back")
        return { state: "not_committed", recovery };
    } finally {
      unlock();
    }
  }
  if (!issueStep) {
    return {
      state: "unresolved",
      recovery,
      reason: "No supported exact online receipt lookup for this write kind.",
    };
  }
  // Captured stdout only locates the target. Hive must verify the exact
  // request and its committed effect before this attempt can release anything.
  const candidate = originalIssueCandidate(intent, issueStep);
  if (!candidate)
    return {
      state: "unresolved",
      recovery,
      reason: "The original Issue creation output did not identify its target.",
    };
  if (qa.meta.phase === "stopped") {
    const unlock = fixture.commandLock();
    try {
      await fixture.start();
    } finally {
      unlock();
    }
  }
  const live = await qa.status();
  if (live.hive.pending_request !== "unrecorded") {
    return {
      state: "unresolved",
      reason: "A pending request needs verified-stop recovery.",
    };
  }
  const commit = live.hive.committed_identity.dolt_commit;
  const invocation = randomUUID();
  const stamp = Date.now();
  const proof = {
    version: 1,
    workspace_id: intent.workspace_id,
    bot_id: null,
    evidence_id: invocation,
    revision: "qa-v1",
    source_ref: "hive-qa-fixture",
    issuer_ref: ACTOR,
    actor_ref: intent.actor,
    area_id: intent.area_id,
    issue_id: candidate.issue,
    operations: ["inspect_operation_receipt"],
    record: {
      kind: "operation_receipt",
      id: intent.request_id,
      revision: commit,
    },
    invocation_id: invocation,
    db_commit: commit,
    valid_from: new Date(stamp - 60_000).toISOString(),
    expires_at: new Date(stamp + 3_600_000).toISOString(),
    withdrawn: false,
  };
  const evidence = join(
    privateDir(join(fixture.root, "tmp/qa-inputs"), true),
    `inspect-${invocation}.json`,
  );
  publish(evidence, encode(proof));
  const { data, context } = await fixture.cli(
    "inspect-original-receipt",
    [
      "operation",
      "show",
      intent.request_id,
      "--area",
      intent.area_id,
      "--issue",
      candidate.issue,
      "--actor",
      intent.actor,
      "--invocation-id",
      invocation,
      "--evidence-file",
      evidence,
    ],
    { explicit: true },
  );
  const verified =
    matchesIssueContext(context, intent, candidate) &&
    context.db_commit === commit &&
    matchesIssueReceipt(data, intent, candidate);
  return {
    state: verified ? "committed" : "unresolved",
    ...(verified
      ? {}
      : { reason: "Hive did not confirm the original Issue creation result." }),
    receipt: data,
  };
}

export async function recoverWrites({
  base,
  folder,
  directory,
  manifest,
  fixtures,
  bindings,
  paths,
}: {
  base: string;
  folder: string;
  directory: string;
  manifest: Manifest;
  fixtures: Fixtures;
  bindings: Partial<Record<Target, Reservation>>;
  paths: Array<{ path: string; plan: Case }>;
}): Promise<ReconciledWrite[]> {
  const prior = names(directory)
    .map((name) => join(directory, name))
    .filter((attempt) => info(join(attempt, "result.json")));
  const results: ReconciledWrite[] = [];
  for (const { path, plan } of paths) {
    const written = join(path, "write-intent.json");
    if (
      !info(written) ||
      ["passed", "failed"].includes(
        readJson<CaseOutcome>(join(path, "result.json")).verdict,
      )
    )
      continue;
    const intent = recoveryRecord<WriteIntent>(written);
    let observation: ObservedWrite;
    try {
      const previous = prior.flatMap((attempt) => {
        const { writes } = recoveryRecord<{ writes: ReconciledWrite[] }>(
          join(attempt, "result.json"),
        );
        if (!Array.isArray(writes))
          throw new QAError("Cannot read the prior reconciliation results.");
        return writes
          .filter(
            (write) =>
              ["committed", "not_committed"].includes(write?.state) &&
              write.intent?.request_id === intent.request_id,
          )
          .map((write) => ({ attempt, write }));
      });
      if (plan.action === "issue_replay") {
        const slot = manifest.slots.a;
        if (!slot || manifest.synthetic_writes !== true)
          throw new QAError(
            "The original plan does not bind an approved Issue replay slot.",
          );
        const root = join(base, "hive-qa-sandboxes", slot);
        const step = verifyIssueIntent(
          root,
          bindings.a,
          fixtures.a,
          intent,
          path,
        );
        if (previous.length)
          observation = verifiedPriorIssue(
            folder,
            root,
            intent,
            step,
            previous,
          );
        else if (fixtures.a)
          observation = await observeReceipt(fixtures.a, intent, step);
        else throw new QAError("Original generation or Workspace unavailable.");
      } else {
        const completed = previous.find(
          ({ write }) =>
            write.state === "not_committed" && equal(write.intent, intent),
        );
        const original = Object.values(fixtures).find(
          (fixture) =>
            fixture.generation === intent.generation &&
            fixture.qa.meta.workspace_id === intent.workspace_id,
        );
        if (completed) observation = completed.write;
        else if (original) observation = await observeReceipt(original, intent);
        else throw new QAError("Original generation or Workspace unavailable.");
      }
    } catch (error) {
      observation = {
        state: "unresolved",
        reason: message(error).slice(0, 1800),
      };
    }
    results.push({ intent, ...observation });
  }
  return results;
}
