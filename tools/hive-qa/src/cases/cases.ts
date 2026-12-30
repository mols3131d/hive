import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { digest, encode, equal, hash, identifier } from "../platform/files.ts";
import { type Product, QAError } from "../platform/runtime.ts";
import { parsePlainQaYaml } from "../platform/yaml.ts";

const CATALOG = join(import.meta.dirname, "catalog.yml");
export const taskSchema = {
  name: "hivetask-rpi-lite",
  artifacts: ["plan.md", "result.md"],
  skills: ["hivetask-rpi-lite"],
} as const;

const assertions = {
  saved: ["saved task and artifact identity", "other target task refused"],
  partial: ["Task and Artifact selections unchanged by partial override"],
  restart: [
    "verified stop",
    "stale endpoint rejected",
    "identity and snapshot preserved",
  ],
  denied: [
    "operator and agent honor denied Task approval",
    "agent cannot list workspace-wide labels",
    "both targets unchanged",
  ],
  wrong_target: ["target refusal", "both targets unchanged"],
  task_replay: [
    "new receipt",
    "same result and commit on replay",
    "read confirmed revision",
    "read confirmed schema",
  ],
  artifact_replay: [
    "new receipt",
    "same result and commit on replay",
    "read confirmed revision",
  ],
};
type Action = keyof typeof assertions;
interface Definition {
  version: number;
  action: Action;
  targets: Target[];
  variants?: string[];
  requires_approval?: boolean;
  timeout_seconds?: number;
}
interface Catalog {
  version: number;
  fixture: string;
  cases: Record<string, Definition>;
  suites: Record<string, string[]>;
}
export interface Case extends Definition {
  case: string;
  variant: string;
  definition_sha256: string;
  assertions: string[];
  timeout_seconds: number;
}

export type Target = "a" | "b";
export class ProductFailure extends Error {}

export interface WriteIntent {
  request_id: string;
  fingerprint: string;
  workspace_id: string;
  area_id: string;
  actor: string;
  generation: string;
  kind: "artifact" | "task";
  body_sha256: string;
  purpose?: string;
  selector?: string | null;
}

export interface CaseTarget {
  readonly slug: string;
  readonly records: Readonly<Record<string, string>>;
  cli(
    step: string,
    args: (string | number)[],
    expected?: number | null,
  ): Promise<Product>;
  targetArgs(): (string | number)[];
  takeSnapshot(name: string): Promise<{
    working: Product;
    task: unknown;
    artifacts: unknown;
    committed: unknown;
  }>;
  writeArgs(
    kind: WriteIntent["kind"],
    request: string,
    allow?: boolean,
  ): [(string | number)[], WriteIntent];
  restartAndProbe(): Promise<{
    committed: unknown;
    stopped: unknown;
    stale: Product;
  }>;
  runtimeIdentity(): Promise<unknown>;
}

export interface CaseTargets {
  target(name: string): CaseTarget;
  recordWrite(intent: WriteIntent): void;
}

function require(expectation: unknown, reason: string): asserts expectation {
  if (!expectation) throw new ProductFailure(reason);
}

export class Cases {
  readonly #targets: CaseTargets;

  constructor(targets: CaseTargets) {
    this.#targets = targets;
  }

  async saved(variant: string) {
    const fixture = this.#targets.target(variant);
    const scope = fixture.records;
    const task = await fixture.cli("task-saved", ["task", "show", "#1"]);
    const artifact = await fixture.cli("artifact-saved", [
      "artifact",
      "show",
      scope.artifact,
      "--scope",
      `area:${scope.area}`,
    ]);
    const listed = await fixture.cli("artifacts-saved", [
      "artifact",
      "list",
      "--scope",
      `area:${scope.area}`,
    ]);
    require(task.data.task.id ===
      scope.issue, "Saved scope selected the wrong Task.");
    require(JSON.stringify(artifact.data).includes(
      scope.artifact,
    ), "Saved scope selected the wrong Artifact.");
    require(JSON.stringify(listed.data).includes(
      scope.artifact,
    ), "Saved scope Artifacts omitted the fixture record.");
    const other = this.#targets.target(variant === "a" ? "b" : "a");
    const refusal = await fixture.cli(
      "other-task",
      ["task", "show", other.records.issue],
      3,
    );
    require(refusal.error.code ===
      "NOT_FOUND", "A/B Task scope was not isolated.");
  }

  async partial() {
    const fixture = this.#targets.target("a");
    const scope = fixture.records;
    for (const [name, args] of [
      ["task", ["task", "show", "#1"]],
      [
        "artifact",
        ["artifact", "show", scope.artifact, "--scope", `area:${scope.area}`],
      ],
    ] as const) {
      const original = await fixture.cli(`${name}-saved`, [...args]);
      const partial = await fixture.cli(`${name}-partial`, [
        ...args,
        "--database",
        "db",
      ]);
      require(equal(
        original.data,
        partial.data,
      ), `${name}: partial override changed the selected record.`);
    }
  }

  async restart() {
    const fixture = this.#targets.target("a");
    const { committed, stopped, stale } = await fixture.restartAndProbe();
    require(stopped === "pidfd_verified", "Runtime exit was not verified.");
    require([
      "AUTHORITY_UNVERIFIED",
      "IO_ERROR",
      "RUNTIME_UNAVAILABLE",
    ].includes(
      stale.error.code,
    ), "The stopped launch endpoint was not refused with a runtime error.");
    require(equal(
      committed,
      await fixture.runtimeIdentity(),
    ), "Restart changed committed workspace identity.");
    await fixture.cli("fresh-reader", ["task", "show", "#1"]);
  }

  async refuse(mode: "wrong_target" | "denied") {
    const a = this.#targets.target("a");
    const b = this.#targets.target("b");
    const before = [
      await a.takeSnapshot(`before-${a.slug}`),
      await b.takeSnapshot(`before-${b.slug}`),
    ];
    const [args, intent] = a.writeArgs(
      "task",
      randomUUID(),
      mode === "wrong_target",
    );
    this.#targets.recordWrite({ ...intent, purpose: mode });
    const overrides = mode === "wrong_target" ? b.targetArgs() : [];
    const result = await a.cli("write-rejected", [...args, ...overrides], null);
    if (mode === "denied") {
      const denied = await a.cli(
        "agent-task-rejected",
        ["--agent", ...args],
        7,
      );
      require(denied.error.code ===
        "AUTHORITY_UNVERIFIED", "The agent bypassed a denied Task approval.");
      const labels = await a.cli(
        "agent-global-labels-rejected",
        ["--agent", "label", "list", "--all"],
        6,
      );
      require(labels.error.code === "UNAUTHORIZED" &&
        !(
          "data" in labels
        ), "The agent must not access workspace-wide labels.");
    }
    const after = [
      await a.takeSnapshot(`after-${a.slug}`),
      await b.takeSnapshot(`after-${b.slug}`),
    ];
    require(result.observed_exit === 7 &&
      result.error?.code ===
        "AUTHORITY_UNVERIFIED", "Expected AUTHORITY_UNVERIFIED and exit 7.");
    require(before.every(
      (state) =>
        state.working.staged === "clean" && state.working.working === "clean",
    ), "The baseline lacked a clean, observed working set.");
    require(equal(
      before,
      after,
    ), "A/B records, commit or working state changed on rejection.");
  }

  async replay(kind: "task" | "artifact") {
    const fixture = this.#targets.target("a");
    const [input, intent] = fixture.writeArgs(kind, randomUUID());
    const args = ["--agent", ...input];
    this.#targets.recordWrite({ ...intent, purpose: "replay", selector: null });
    const { data: first } = await fixture.cli(`${kind}-create`, args);
    const { data: again } = await fixture.cli(`${kind}-replay`, args);
    require(first.outcome === "confirmed" &&
      again.outcome ===
        "replayed", "Expected a confirmed write followed by a replay.");
    require(equal(first.result, again.result) &&
      first.confirmed_commit ===
        again.confirmed_commit, "Replay did not reuse the original result and confirmed commit.");
    if (kind === "task") {
      const record = await fixture.cli("read-created", [
        "task",
        "show",
        first.result.task_id,
      ]);
      require(equal(
        record.data.task.schema,
        taskSchema,
      ), "Task schema differs from the approved definition.");
      require(record.data.task.revision ===
        first.result
          .task_revision, "Confirmed Task revision did not match the subsequent read.");
    } else {
      const record = await fixture.cli("read-created", [
        "artifact",
        "show",
        first.result.artifact_id,
        "--scope",
        `area:${intent.area_id}`,
      ]);
      require(JSON.stringify(record.data).includes(
        first.result.artifact_revision,
      ), "Confirmed Artifact revision did not match the subsequent read.");
    }
  }

  runAction(action: Action, variant: string): Promise<void> {
    switch (action) {
      case "saved":
        return this.saved(variant);
      case "partial":
        return this.partial();
      case "restart":
        return this.restart();
      case "denied":
      case "wrong_target":
        return this.refuse(action);
      case "task_replay":
        return this.replay("task");
      case "artifact_replay":
        return this.replay("artifact");
    }
  }
}

function mapping(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function strings(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((entry) => typeof entry === "string")
  );
}

export function parseCatalog(bytes: Buffer): Catalog {
  const value = parsePlainQaYaml(bytes);
  if (
    !mapping(value) ||
    typeof value.version !== "number" ||
    typeof value.fixture !== "string" ||
    !mapping(value.suites) ||
    !Object.values(value.suites).every(strings) ||
    !mapping(value.cases)
  )
    throw new QAError("Invalid QA catalog structure.");
  for (const [name, spec] of Object.entries(value.cases)) {
    identifier(name);
    if (!mapping(spec))
      throw new QAError(`Invalid QA case definition: ${name}.`);
    const timeout =
      spec.timeout_seconds === undefined ? 90 : spec.timeout_seconds;
    if (
      typeof spec.version !== "number" ||
      typeof spec.action !== "string" ||
      !Object.hasOwn(assertions, spec.action) ||
      !Array.isArray(spec.targets) ||
      !spec.targets.length ||
      spec.targets.some((target) => target !== "a" && target !== "b") ||
      (spec.variants !== undefined && !strings(spec.variants)) ||
      (spec.requires_approval !== undefined &&
        typeof spec.requires_approval !== "boolean") ||
      typeof timeout !== "number" ||
      !Number.isInteger(timeout) ||
      timeout < 1 ||
      timeout > 300 ||
      Object.keys(spec).some(
        (key) =>
          ![
            "version",
            "action",
            "targets",
            "variants",
            "requires_approval",
            "timeout_seconds",
          ].includes(key),
      )
    ) {
      throw new QAError(`Invalid action or target in ${name}.`);
    }
  }
  return value as unknown as Catalog;
}

export function catalog(): [Catalog, string] {
  const bytes = readFileSync(CATALOG);
  return [parseCatalog(bytes), hash(bytes)];
}

export function selection(
  data: Catalog,
  suite: string | null,
  requested?: string[],
): Case[] {
  const names = requested ?? (suite && data.suites[suite]);
  if (!names?.length || typeof names === "string")
    throw new QAError("Unknown or empty suite.");
  const seen = new Set<string>();
  return names.map((name) => {
    const colon = name.indexOf(":");
    const key = colon < 0 ? name : name.slice(0, colon);
    const variant = colon < 0 ? "default" : name.slice(colon + 1);
    const spec = Object.hasOwn(data.cases, key) ? data.cases[key] : undefined;
    if (!spec || !(spec.variants ?? ["default"]).includes(variant))
      throw new QAError(`Unknown case or variant: ${name}`);
    const token = `${key}:${variant}`;
    if (seen.has(token))
      throw new QAError(`Case was selected more than once: ${name}`);
    seen.add(token);
    return {
      ...spec,
      case: key,
      variant,
      definition_sha256: hash(encode(spec)),
      assertions: assertions[spec.action],
      timeout_seconds: spec.timeout_seconds ?? 90,
    };
  });
}

export function inputs(paths: {
  baseSeed: string;
  extraSeed: string;
  sandbox: string;
  prepareFixture: string;
  fixture: string;
}) {
  return {
    fixture: "synthetic_scope_v1",
    base_seed_sha256: digest(paths.baseSeed),
    extra_seed_sha256: digest(paths.extraSeed),
    adapter_sha256: hash(
      JSON.stringify([digest(paths.sandbox), digest(paths.prepareFixture)]),
    ),
    case_adapter_sha256: digest(import.meta.filename),
    fixture_adapter_sha256: digest(paths.fixture),
  };
}
