import { execFile } from "node:child_process";
import { z } from "zod";
import {
  commitId,
  fingerprint,
  projectStatuses,
  recordId,
  revision,
  taskNumber,
  taskStatus,
  taskTypes,
} from "../src/live-contract.ts";
import {
  inspectWorkflow,
  parseHostSkills,
  workflowFields,
} from "./workflow.ts";

const output = z.object({
  ok: z.literal(true),
  data: z.unknown(),
  context: z.object({
    workspace_id: z.uuid(),
    db_commit: commitId,
    scope: z.unknown().optional(),
  }),
});
const areaFields = z.object({
  id: recordId,
  name: z.string(),
  slug: z.string(),
  parent_id: recordId.nullable(),
  revision,
});
const areaTree = areaFields.extend({
  get children() {
    return z.array(areaTree);
  },
});
const named = z.object({ id: recordId, name: z.string() });
const project = named.extend({
  revision,
  status: projectStatuses,
  slug: z.string().nullable().optional(),
});
const taskItem = z.object({
  id: recordId,
  number: taskNumber,
  area_id: recordId,
  title: z.string(),
  status: taskStatus,
  type: taskTypes,
  priority: z.number().int().min(0).max(3).nullable().default(null),
  revision,
});
const links = z.object({ items: z.array(recordId), truncated: z.boolean() });
const reportItem = z.object({ id: recordId, title: z.string() });
const scope = z.object({ kind: z.string(), id: z.string().optional() });

export class ReadError extends Error {
  constructor(code) {
    super(code);
    this.code = code;
  }
}

function invoke(binary, workspace, args) {
  return new Promise((resolve, reject) => {
    execFile(
      binary,
      ["--json", ...args],
      {
        cwd: workspace,
        timeout: 10_000,
        maxBuffer: 4 * 1024 * 1024,
      },
      (error, stdout) => {
        let response;
        try {
          response = JSON.parse(stdout);
        } catch {
          reject(new ReadError("CLI_UNAVAILABLE"));
          return;
        }
        if (response?.ok === false) {
          const code = response.error?.code;
          // Never relay raw diagnostics or the child's stderr to the browser.
          reject(
            new ReadError(
              typeof code === "string" && /^[A-Z_]{1,64}$/.test(code)
                ? code
                : "CLI_UNAVAILABLE",
            ),
          );
          return;
        }
        if (error || response?.ok !== true) {
          reject(new ReadError("CLI_UNAVAILABLE"));
          return;
        }
        resolve(response);
      },
    );
  });
}

function checkScope(context, kind, id) {
  const effective = scope.parse(context.scope);
  if (effective.kind !== kind || effective.id !== id)
    throw new ReadError("SCOPE_MISMATCH");
}

function flattenAreas(nodes, parentId = null, result = []) {
  for (const node of nodes) {
    if (node.parent_id !== parentId) throw new ReadError("SCOPE_MISMATCH");
    const { id, name, slug, children, revision } = node;
    result.push({ id, name, slug, parentId, revision });
    flattenAreas(children, id, result);
  }
  return result;
}

export async function connectHive(binary, workspace, actor, hostReports = []) {
  const observations = parseHostSkills(hostReports);
  const run = (args) => invoke(binary, workspace, args);
  const inWorkspace = (args) => run(["--workspace", workspace, ...args]);
  const status = await inWorkspace(["workspace", "status"]);
  const {
    workspace_id: workspaceId,
    development,
    storage_schema_version: storageVersion,
  } = z
    .object({
      workspace_id: z.uuid(),
      development: z.boolean().default(false),
      storage_schema_version: z.number().int().positive().optional(),
    })
    .parse(status.data);

  async function read(args, dataSchema, expectedCommit) {
    const result = output.parse(
      await inWorkspace([...args, "--workspace-id", workspaceId]),
    );
    if (result.context.workspace_id !== workspaceId)
      throw new ReadError("WORKSPACE_CHANGED");
    if (expectedCommit && result.context.db_commit !== expectedCommit)
      throw new ReadError("SNAPSHOT_CHANGED");
    return { data: dataSchema.parse(result.data), context: result.context };
  }

  async function list(args, item, commit, expectedScope, id) {
    const schema = z.object({
      items: z.array(item),
      next_cursor: z.string().nullable(),
      observed_revision: commitId,
      truncated: z.boolean(),
    });
    const rows = [];
    let cursor;
    for (let page = 0; page < 10; page++) {
      const { data, context } = await read(
        [...args, "--limit", "100", ...(cursor ? ["--cursor", cursor] : [])],
        schema,
        commit,
      );
      if (expectedScope) checkScope(context, expectedScope, id);
      else if (context.scope !== undefined)
        throw new ReadError("SCOPE_MISMATCH");
      if (data.observed_revision !== commit)
        throw new ReadError("SNAPSHOT_CHANGED");
      rows.push(...data.items);
      if (!data.truncated && data.next_cursor === null) return rows;
      if (!data.truncated || !data.next_cursor || data.next_cursor === cursor)
        throw new ReadError("INVALID_RESPONSE");
      cursor = data.next_cursor;
    }
    throw new ReadError("PAGE_LIMIT");
  }

  // Artifact responses carry no scope. Verify the selected direct link via
  // this exact list at the same commit before asking Hive to check body access.
  function listReports(primary, commit) {
    return list(["artifact", "list", "--scope", primary], reportItem, commit);
  }

  function listLabels(commit) {
    return list(["label", "list", "--all"], named, commit, "all");
  }

  function planningCommand(id, input, mode, expectedFingerprint) {
    const actorArgs = ["--actor", actor];
    if (mode === "inspect") {
      const condition =
        input.kind === "area"
          ? [
              "area-create",
              ...(input.parent ? ["--area", input.parent.id] : []),
            ]
          : input.kind === "project"
            ? ["project-create"]
            : [
                "project-add-task",
                "--target-project",
                input.project,
                "--area",
                input.area,
                "--task",
                input.task,
              ];
      return [
        "operation",
        "show",
        id,
        "--planning",
        ...condition,
        "--fingerprint",
        expectedFingerprint,
        ...actorArgs,
      ];
    }
    const request = [
      ...actorArgs,
      "--request-id",
      id,
      ...(mode === "preview" ? ["--preview"] : []),
    ];
    if (input.kind === "area")
      return [
        "area",
        "create",
        ...(mode === "preview" ? [] : ["--direct"]),
        `--name=${input.name}`,
        "--slug",
        input.slug,
        ...(input.parent
          ? [
              "--parent",
              input.parent.id,
              "--if-match",
              `${input.parent.id}=${input.parent.revision}`,
            ]
          : []),
        ...request,
      ];
    if (input.kind === "project")
      return ["project", "create", `--name=${input.name}`, ...request];
    return [
      "project",
      "add-task",
      input.project,
      input.task,
      "--area",
      input.area,
      "--if-match",
      `${input.project}=${input.projectRevision}`,
      "--if-match",
      `${input.task}=${input.taskRevision}`,
      ...request,
    ];
  }

  function planningKind(input) {
    return {
      area: "area.create",
      project: "project.create",
      membership: "project.add-task",
    }[input.kind];
  }

  async function planning(id, input, mode, expectedFingerprint) {
    const { data, context } = await read(
      planningCommand(id, input, mode, expectedFingerprint),
      z.object({
        request_id: z.literal(id),
        kind: z.literal(planningKind(input)),
        outcome: z.enum(["confirmed", "replayed"]),
        confirmed_commit: commitId,
        runtime_pending: z.boolean().default(false),
        result: z.object({
          area_id: recordId.optional(),
          project_id: recordId.optional(),
        }),
      }),
    );
    const record =
      input.kind === "area" ? data.result.area_id : data.result.project_id;
    if (
      !record ||
      (input.kind === "membership" &&
        (record !== input.project ||
          context.scope?.task_id !== input.task ||
          context.scope?.area_id !== input.area))
    ) {
      throw new ReadError("SCOPE_MISMATCH");
    }
    return {
      id,
      kind: input.kind,
      state: "confirmed",
      record,
      task: input.kind === "membership" ? input.task : undefined,
      runtimePending: data.runtime_pending,
    };
  }

  return {
    workspaceId,
    development,
    apply: (id, input) => planning(id, input, "apply"),
    inspect: (id, input, expectedFingerprint) =>
      planning(id, input, "inspect", expectedFingerprint),
    async fingerprint(id, input) {
      const { data } = await read(
        planningCommand(id, input, "preview"),
        z.object({
          outcome: z.literal("preview"),
          request: z.object({
            binding: z.object({
              operation: z.literal(planningKind(input)),
              workspace_id: z.literal(workspaceId),
              actor_ref: z.literal(actor),
              request_id: z.literal(id),
              fingerprint,
            }),
          }),
        }),
      );
      return data.request.binding.fingerprint;
    },
    async snapshot() {
      const { data, context } = await read(
        ["area", "tree"],
        z.object({ roots: z.array(areaTree) }),
      );
      checkScope(context, "roots");
      const commit = context.db_commit;
      const [projects, tasks, resources, labels] = await Promise.all([
        list(["project", "list"], project, commit, "all"),
        list(["task", "list", "--all"], taskItem, commit, "all"),
        list(["resource", "list", "--all"], named, commit, "all"),
        listLabels(commit),
      ]);
      return {
        commit,
        areas: flattenAreas(data.roots),
        projects,
        resources,
        labels,
        tasks: tasks.map(
          ({
            number,
            id,
            area_id,
            title,
            status,
            type,
            priority,
            revision,
          }) => ({
            id: number,
            recordId: id,
            areaId: area_id,
            title,
            status,
            type,
            priority,
            revision,
          }),
        ),
      };
    },
    async labeledTasks(id, commit) {
      const { name } =
        (await listLabels(commit)).find((item) => item.id === id) ?? {};
      if (name === undefined) throw new ReadError("NOT_FOUND");
      const items = await list(
        ["task", "list", "--all", `--label=${name}`],
        taskItem,
        commit,
        "all",
      );
      return { tasks: items.map((item) => item.id), truncated: false };
    },
    async members(id, commit) {
      const items = await list(
        ["task", "list", "--project", id, "--project-only"],
        taskItem,
        commit,
        "project",
        id,
      );
      return { tasks: items.map((item) => item.id), truncated: false };
    },
    async task(id, commit) {
      const { data, context } = await read(
        ["task", "show", id],
        z.object({
          task: taskItem.extend({
            ...workflowFields.shape,
            body: z.string().nullable().optional(),
            acceptance_criteria: z.string().nullable().optional(),
          }),
          projects: links,
        }),
        commit,
      );
      if (context.scope !== "task" || data.task.id !== id)
        throw new ReadError("SCOPE_MISMATCH");
      return {
        workflow: await inspectWorkflow(
          data.task,
          storageVersion,
          observations,
          run,
        ),
        body: data.task.body ?? null,
        acceptanceCriteria: data.task.acceptance_criteria ?? null,
        projects: data.projects.items,
        projectsTruncated: data.projects.truncated,
      };
    },
    async reports(record, commit, kind = "task") {
      return { items: await listReports(`${kind}:${record}`, commit) };
    },
    async report(record, id, commit, scopes, kind = "task") {
      const primary = `${kind}:${record}`;
      const items = await listReports(primary, commit);
      if (!items.some((item) => item.id === id))
        throw new ReadError("NOT_FOUND");
      const { data, context } = await read(
        [
          "artifact",
          "show",
          id,
          ...[...new Set([primary, ...scopes])].flatMap((scope) => [
            "--scope",
            scope,
          ]),
        ],
        z.object({
          artifact: reportItem.extend({ body: z.string() }),
          observed_revision: commitId,
        }),
        commit,
      );
      if (context.scope !== undefined || data.artifact.id !== id)
        throw new ReadError("SCOPE_MISMATCH");
      if (data.observed_revision !== commit)
        throw new ReadError("SNAPSHOT_CHANGED");
      return data.artifact;
    },
  };
}
