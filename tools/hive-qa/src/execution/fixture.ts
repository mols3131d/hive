import { randomBytes } from "node:crypto";
import fs from "node:fs";
import { join } from "node:path";
import {
  type CaseTarget,
  ProductFailure,
  type Target,
  taskSchema,
  type WriteIntent,
} from "../cases/cases.ts";
import {
  acquireLock,
  canonical,
  digest,
  encode,
  equal,
  hash,
  identity,
  info,
  key,
  privateDir,
  publish,
  readJson,
} from "../platform/files.ts";
import { type Capture, type Product, QAError } from "../platform/runtime.ts";
import type { Tools } from "../results/store.ts";
import { readSettings, Sandbox, SHA, seed, slug } from "../sandbox/sandbox.ts";
import type { Reservation, Reservations } from "./reservations.ts";
import { createManagedSlot } from "./reuse.ts";

export const EXTRA = join(import.meta.dirname, "./qa-synthetic-scope.sql");
export const ACTOR = "synthetic-hive-qa";
export type Fixtures = Partial<Record<Target, Fixture>>;

const writeBody = Buffer.from("# Synthetic QA\n\nFixture-only request.\n");
const writeBodyHash = hash(writeBody);

export function syntheticCreateInput(
  root: string,
  kind: WriteIntent["kind"],
  request: string,
  workspace: string,
  area: string,
  revision?: string,
) {
  const artifact = kind === "artifact";
  const title = `Synthetic QA created ${kind}`;
  const directory = join(root, "tmp/qa-inputs");
  const bodyPath = join(directory, `${request}.md`);
  const evidencePath = join(directory, `${request}.json`);
  const signature = artifact
    ? [
        1,
        "artifact.create",
        workspace,
        area,
        ACTOR,
        revision,
        "report",
        title,
        writeBodyHash,
      ]
    : [
        3,
        "issue.create", // Persisted operation, also used in the pending marker.
        workspace,
        area,
        ACTOR,
        "task",
        title,
        writeBodyHash,
        null,
        [taskSchema.name, taskSchema.artifacts, taskSchema.skills],
      ];
  const fingerprint = hash(JSON.stringify(signature));
  const args = [
    kind,
    "create",
    "--area",
    area,
    "--actor",
    ACTOR,
    "--title",
    title,
    "--file",
    bodyPath,
    "--evidence-file",
    evidencePath,
    "--request-id",
    request,
    ...(artifact
      ? ["--kind", "report", "--if-match", `${area}=${revision}`]
      : ["--type", "task", "--builtin", taskSchema.name]),
  ];
  return {
    directory,
    bodyPath,
    evidencePath,
    fingerprint,
    args,
    bodyHash: writeBodyHash,
    approval: {
      version: 1,
      operation: `${kind}.create`,
      workspace_id: workspace,
      request_id: request,
      fingerprint,
      actor_ref: ACTOR,
      area_id: area,
      authorization_ref: "synthetic-fixture-approval",
      evidence_id: request,
      revision: "qa-v1",
      source_ref: "hive-qa-fixture",
      issuer_ref: ACTOR,
      withdrawn: false,
    },
  };
}

export function uuid7(): string {
  const value = randomBytes(16);
  value.writeUIntBE(Date.now(), 0, 6);
  value[6] = (value[6] & 0x0f) | 0x70;
  value[8] = (value[8] & 0x3f) | 0x80;
  const text = value.toString("hex");
  return `${text.slice(0, 8)}-${text.slice(8, 12)}-${text.slice(12, 16)}-${text.slice(16, 20)}-${text.slice(20)}`;
}

function fixtureIds(): Record<string, string> {
  return Object.fromEntries(
    [
      "area",
      "project",
      "revision",
      "other_area",
      "other_revision",
      "issue",
      "issue_revision",
      "artifact",
      "artifact_revision",
    ].map((name) => [name, uuid7()]),
  );
}

export class Fixture {
  readonly slug: string;
  readonly reservation: Reservations;
  readonly root: string;
  readonly generation: string;
  readonly qa: Sandbox;
  recorder: Capture;

  constructor(
    base: string,
    name: string,
    recorder: Capture,
    reservation: Reservations,
    existing = false,
  ) {
    this.slug = slug(name);
    this.reservation = reservation;
    const parent = privateDir(join(base, "hive-qa-sandboxes"), !existing);
    this.root = join(parent, this.slug);
    if (!info(this.root) && !existing)
      createManagedSlot(base, this.root, key(), reservation);
    privateDir(this.root);
    const marker = readJson(join(this.root, ".managed-qa.json"));
    if (
      marker.base !== base ||
      marker.slug !== name ||
      !equal(marker.directory_identity, identity(this.root))
    ) {
      throw new QAError("Managed fixture identity or canonical slot changed.");
    }
    this.generation = marker.generation;
    this.qa = new Sandbox(this.root, name, "managed", recorder, fixtureIds());
    this.recorder = recorder;
  }

  commandLock(): () => void {
    return acquireLock(join(this.root, ".hive-qa.lock"), true, false);
  }

  async prepare(tools: Tools): Promise<void> {
    const unlock = this.commandLock();
    try {
      if (this.qa.meta.phase === "empty") {
        this.bind();
        await this.qa.prepare(
          {
            sourceSha: tools.hive_source_sha,
            hiveBin: tools.hive,
            doltBin: tools.dolt,
          },
          readSettings(join(this.root, ".env")).HIVE_QA_WORK ?? "sample",
          seed(fs.readFileSync(EXTRA, "utf8"), this.qa.fixture),
        );
      }
      if (this.qa.meta.phase !== "stopped")
        throw new QAError(
          `Fixture ${this.slug} needs verified stop or recovery.`,
        );
      this.verify(tools);
      this.bind();
      await this.start();
    } finally {
      unlock();
    }
  }

  bind(): void {
    this.reservation.bind(
      this.slug,
      {
        workspace_id: this.qa.meta.workspace_id ?? null,
        workspace_root: this.qa.workspace,
        records: this.qa.fixture,
      },
      this.generation,
      identity(this.root),
    );
  }

  verify(tools: Partial<Tools>): void {
    this.qa.validatePaths();
    if (
      !equal(this.qa.meta.binary_sha256, {
        hive: tools.hive_sha256,
        dolt: tools.dolt_sha256,
      }) ||
      this.qa.meta.source_sha !== tools.hive_source_sha
    )
      throw new QAError("Installed fixture tools differ from the frozen plan.");
  }

  reconcileBinding(original: Reservation): void {
    if (
      original.generation !== this.generation ||
      !equal(original.directory_identity, identity(this.root)) ||
      original.scope?.workspace_id !== this.qa.meta.workspace_id ||
      !equal(original.scope?.records, this.qa.fixture)
    ) {
      throw new QAError(
        "The original fixture generation, records or workspace UUID changed.",
      );
    }
  }

  async start(): Promise<void> {
    const port = readSettings(join(this.root, ".env")).HIVE_QA_PORT;
    await this.qa.start(port, { retryAutomaticPort: true });
  }

  async cli(
    step: string,
    args: (string | number)[],
    {
      credentials,
      explicit = false,
      expected = 0,
      caseRead = false,
    }: {
      credentials?: NodeJS.ProcessEnv;
      explicit?: boolean;
      expected?: number | null;
      caseRead?: boolean;
    } = {},
  ): Promise<Product> {
    const target = explicit
      ? ["--workspace", this.qa.workspace, ...this.qa.target()]
      : [];
    const [code, stdout] = await this.recorder(
      step,
      [this.qa.hive, "--json", ...args, ...target].map(String),
      this.qa.work,
      this.qa.env,
      credentials ?? this.qa.reader(),
    );
    let result: Product;
    try {
      result = JSON.parse(stdout.toString("utf8"));
    } catch (error) {
      const reason = `${step}: installed Hive returned no valid JSON (exit ${code}).`;
      // The recorder rejects failed capture and unobserved exits before here.
      if (caseRead && code >= 0)
        throw new ProductFailure(reason, { cause: error });
      throw new QAError(reason, { cause: error });
    }
    if (
      expected !== null &&
      (code !== expected || result.ok !== (expected === 0))
    ) {
      throw new ProductFailure(
        `${step}: expected exit ${expected}, observed ${code} (${result.error?.code ?? code}).`,
      );
    }
    if (expected === null) result.observed_exit = code;
    return result;
  }

  forCase(record: Capture): CaseTarget {
    this.recorder = record;
    this.qa.record = record;
    return {
      slug: this.slug,
      records: { ...this.qa.fixture },
      cli: (step, args, expected) =>
        this.cli(step, args, {
          expected,
          caseRead: ["task show", "artifact show", "artifact list"].includes(
            args.slice(0, 2).join(" "),
          ),
        }),
      targetArgs: () => this.qa.target(),
      takeSnapshot: (name) => this.takeSnapshot(name),
      writeArgs: (kind, request, allow) => this.writeArgs(kind, request, allow),
      restartAndProbe: () => this.restartAndProbe(),
      runtimeIdentity: async () =>
        (await this.qa.status()).hive.committed_identity,
    };
  }

  private async restartAndProbe() {
    const first = await this.qa.status();
    const reader = this.qa.reader();
    const unlock = this.commandLock();
    try {
      const stopped = await this.qa.stop();
      const stale = await this.cli("stale-runtime", ["workspace", "status"], {
        credentials: reader,
        explicit: true,
        expected: 7,
      });
      await this.start();
      return {
        committed: first.hive.committed_identity,
        stopped: stopped.process_exit,
        stale,
      };
    } finally {
      unlock();
    }
  }

  private async takeSnapshot(name: string) {
    const show = await this.cli(`${name}-task`, [
      "task",
      "show",
      this.qa.fixture.issue,
    ]);
    const artifacts = await this.cli(`${name}-artifacts`, [
      "artifact",
      "list",
      "--scope",
      `area:${this.qa.fixture.area}`,
    ]);
    const doctor = await this.cli(`${name}-doctor`, ["workspace", "doctor"], {
      explicit: true,
    });
    return {
      task: show.data,
      artifacts: artifacts.data,
      committed: doctor.data.committed_identity,
      working: doctor.data.working_set,
    };
  }

  private writeArgs(
    kind: WriteIntent["kind"],
    request: string,
    allow = true,
  ): [(string | number)[], WriteIntent] {
    const scope = this.qa.fixture;
    const area = scope.area;
    const workspace = this.qa.meta.workspace_id;
    if (!workspace) throw new QAError("The fixture has no bound Workspace.");
    const input = syntheticCreateInput(
      this.root,
      kind,
      request,
      workspace,
      area,
      scope.revision,
    );
    privateDir(input.directory, true);
    publish(input.bodyPath, writeBody);
    const artifact = kind === "artifact";
    const stamp = Date.now();
    const evidence = {
      ...input.approval,
      valid_from: new Date(stamp - 60_000).toISOString(),
      expires_at: new Date(stamp + 3_600_000).toISOString(),
      ...(artifact ? { expected_area_revision: scope.revision } : {}),
    };
    publish(
      input.evidencePath,
      encode({ decision: allow ? "allow" : "deny", evidence }),
    );
    return [
      input.args,
      {
        request_id: request,
        fingerprint: input.fingerprint,
        workspace_id: workspace,
        area_id: area,
        actor: ACTOR,
        generation: this.generation,
        kind,
        body_sha256: input.bodyHash,
      },
    ];
  }
}

export function verifyTools(tools: Partial<Tools>): Tools {
  if (
    ["hive", "hive_source_sha", "hive_sha256", "dolt", "dolt_sha256"].some(
      (name) => !tools[name as keyof Tools],
    )
  ) {
    throw new QAError(
      "Supply all five [tools] fields in the selected configuration.",
    );
  }
  const checked = { ...tools } as Tools;
  for (const name of ["hive", "dolt"] as const) {
    const path = canonical(checked[name]);
    if (!info(path)?.isFile() || digest(path) !== tools[`${name}_sha256`]) {
      throw new QAError(
        `Approved ${name} installation or SHA-256 did not match.`,
      );
    }
    fs.accessSync(path, fs.constants.X_OK);
  }
  if (!SHA.test(checked.hive_source_sha))
    throw new QAError("The installed Hive source must be a full commit SHA.");
  return checked;
}
