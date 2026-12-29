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

function readTaskInput(path: string, limit: number): Product {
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
    throw new QAError("Cannot read the original Task input record.");
  } finally {
    fs.closeSync(fd);
  }
}

function verifyTaskApproval(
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
      "The original Task body or approval does not match the request.",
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
      "The original Task approval was not valid at the recorded invocation time.",
    );
}

function verifyTaskIntent(
  root: string,
  binding: Reservation | undefined,
  fixture: Fixture | undefined,
  intent: WriteIntent,
  attempt: string,
): string {
  const scope = binding?.scope;
  if (
    intent.kind !== "task" ||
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
      "The Task write intent does not match its original bound slot.",
    );
  const input = syntheticCreateInput(
    root,
    "task",
    intent.request_id,
    intent.workspace_id,
    intent.area_id,
  );
  const steps = join(attempt, "steps");
  const creates = names(steps).filter((name) => /^\d+-task-create$/.test(name));
  if (creates.length !== 1)
    throw new QAError("Cannot identify the original Task creation invocation.");
  const step = join(steps, creates[0]);
  const { argv, started } = readTaskInput(
    join(step, "invocation.json"),
    64 * 1024,
  );
  if (
    intent.fingerprint !== input.fingerprint ||
    intent.body_sha256 !== input.bodyHash ||
    !equal(argv, [join(root, "bin/hive"), "--json", "--agent", ...input.args])
  )
    throw new QAError(
      "The Task write intent does not match the original request input.",
    );
  const milliseconds = typeof started === "number" ? started * 1000 : NaN;
  if (
    !Number.isFinite(milliseconds) ||
    milliseconds < 0 ||
    milliseconds > 8.64e15
  )
    throw new QAError("Cannot verify the original Task invocation time.");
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
        "The original Task body or approval does not match the request.",
      );
    verifyTaskApproval(
      readTaskInput(input.evidencePath, 16 * 1024), // Hive MAX_DECLARATION_BYTES.
      input.approval,
      Temporal.Instant.fromEpochMilliseconds(Math.round(milliseconds)),
    );
  }
  return step;
}

function originalTaskCandidate(intent: WriteIntent, step: string) {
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
    recorded.command !== "task create" ||
    data?.kind !== "task.create" ||
    data.outcome !== "confirmed" ||
    data.request_id !== intent.request_id ||
    data.result?.area_id !== intent.area_id ||
    context?.workspace_id !== intent.workspace_id ||
    context.scope?.area_id !== intent.area_id ||
    context.scope.task_id !== data.result.task_id ||
    typeof data.confirmed_commit !== "string" ||
    context.db_commit !== data.confirmed_commit
  )
    return;
  return {
    task: uuid(data.result.task_id),
    commit: data.confirmed_commit,
    result: data.result,
  };
}

type TaskCandidate = NonNullable<ReturnType<typeof originalTaskCandidate>>;

function matchesTaskReceipt(
  receipt: Product | undefined,
  intent: WriteIntent,
  candidate: TaskCandidate,
): boolean {
  return (
    receipt?.outcome === "confirmed" &&
    receipt.kind === "task.create" &&
    receipt.request_id === intent.request_id &&
    receipt.confirmed_commit === candidate.commit &&
    equal(receipt.result, candidate.result)
  );
}

function matchesTaskContext(
  context: Product | undefined,
  intent: WriteIntent,
  candidate: TaskCandidate,
): boolean {
  return (
    context?.workspace_id === intent.workspace_id &&
    context.scope?.area_id === intent.area_id &&
    context.scope.task_id === candidate.task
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

function verifiedPriorTask(
  folder: string,
  root: string,
  intent: WriteIntent,
  taskStep: string,
  prior: PriorWrite[],
): ObservedWrite {
  const candidate = originalTaskCandidate(intent, taskStep);
  const hive = join(root, "bin/hive");
  const workspace = join(root, ".local/share/hive-qa/workspace");
  let verified: ObservedWrite | undefined;
  const state = prior[0].write.state;
  for (const { attempt, write } of prior) {
    if (!equal(write.intent, intent) || write.state !== state)
      throw new QAError(
        "The prior reconciliation differs from the original Task request.",
      );
    if (
      state === "committed" &&
      candidate &&
      matchesTaskReceipt(write.receipt, intent, candidate)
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
          "--task",
          candidate.task,
          "--actor",
          intent.actor,
        ],
      );
      if (output) {
        if (
          output.ok !== true ||
          output.command !== "operation show" ||
          !matchesTaskContext(output.context, intent, candidate) ||
          !equal(output.data, write.receipt)
        )
          throw new QAError(
            "The prior receipt differs from the captured Task inspection.",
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
        "The prior receipt does not match the original Task request, result and commit.",
      );
    }
  }
  if (!verified)
    throw new QAError(
      "The original capture for the prior Task recovery is unavailable.",
    );
  return verified;
}

async function observeReceipt(
  fixture: Fixture,
  intent: WriteIntent,
  taskStep?: string,
): Promise<ObservedWrite> {
  const qa = fixture.qa;
  const pending = join(qa.workspaceState(), "pending-request.json");
  let recovery = null;
  if (info(pending)) {
    const marker = readJson(pending);
    if (
      marker.request_id !== intent.request_id ||
      marker.fingerprint !== intent.fingerprint ||
      marker.kind !==
        (intent.kind === "task" ? "issue.create" : "artifact.create") ||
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
  if (!taskStep) {
    return {
      state: "unresolved",
      recovery,
      reason: "No supported exact online receipt lookup for this write kind.",
    };
  }
  // Captured stdout only locates the target. Hive must verify the exact
  // request and its committed effect before this attempt can release anything.
  const candidate = originalTaskCandidate(intent, taskStep);
  if (!candidate)
    return {
      state: "unresolved",
      recovery,
      reason: "The original Task creation output did not identify its target.",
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
    task_id: candidate.task,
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
      "--task",
      candidate.task,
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
    matchesTaskContext(context, intent, candidate) &&
    context.db_commit === commit &&
    matchesTaskReceipt(data, intent, candidate);
  return {
    state: verified ? "committed" : "unresolved",
    ...(verified
      ? {}
      : { reason: "Hive did not confirm the original Task creation result." }),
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
      if (intent.kind !== "task" && intent.kind !== "artifact")
        throw new QAError(
          "Use the original checkout to reconcile this unsupported write kind.",
        );
      if (plan.action === "task_replay") {
        const slot = manifest.slots.a;
        if (!slot || manifest.synthetic_writes !== true)
          throw new QAError(
            "The original plan does not bind an approved Task replay slot.",
          );
        const root = join(base, "hive-qa-sandboxes", slot);
        const step = verifyTaskIntent(
          root,
          bindings.a,
          fixtures.a,
          intent,
          path,
        );
        if (previous.length)
          observation = verifiedPriorTask(folder, root, intent, step, previous);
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
