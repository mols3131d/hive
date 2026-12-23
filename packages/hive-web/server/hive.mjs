import { execFile } from "node:child_process";
import { z } from "zod";
import {
  commitId,
  fingerprint,
  issueNumber,
  issueStatus,
  issueTypes,
  projectStatuses,
  recordId,
  revision,
} from "../src/live-contract.ts";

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
const issueItem = z.object({
  id: recordId,
  number: issueNumber,
  area_id: recordId,
  title: z.string(),
  status: issueStatus,
  type: issueTypes,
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
      ["--json", "--workspace", workspace, ...args],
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

export async function connectHive(binary, workspace, actor) {
  const status = await invoke(binary, workspace, ["workspace", "status"]);
  const { workspace_id: workspaceId, development } = z
    .object({ workspace_id: z.uuid(), development: z.boolean().default(false) })
    .parse(status.data);

  async function read(args, dataSchema, expectedCommit) {
    const result = output.parse(
      await invoke(binary, workspace, [...args, "--workspace-id", workspaceId]),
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

  function listReports(issue, commit) {
    return list(
      ["artifact", "list", "--scope", `issue:${issue}`],
      reportItem,
      commit,
    );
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
                "project-add-issue",
                "--target-project",
                input.project,
                "--area",
                input.area,
                "--issue",
                input.issue,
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
      "add-issue",
      input.project,
      input.issue,
      "--area",
      input.area,
      "--if-match",
      `${input.project}=${input.projectRevision}`,
      "--if-match",
      `${input.issue}=${input.issueRevision}`,
      ...request,
    ];
  }

  function planningKind(input) {
    return {
      area: "area.create",
      project: "project.create",
      membership: "project.add-issue",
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
          context.scope?.issue_id !== input.issue ||
          context.scope?.area_id !== input.area))
    ) {
      throw new ReadError("SCOPE_MISMATCH");
    }
    return {
      id,
      kind: input.kind,
      state: "confirmed",
      record,
      issue: input.kind === "membership" ? input.issue : undefined,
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
      const [projects, issues, resources, labels] = await Promise.all([
        list(["project", "list"], project, commit, "all"),
        list(["issue", "list", "--all"], issueItem, commit, "all"),
        list(["resource", "list", "--all"], named, commit, "all"),
        listLabels(commit),
      ]);
      return {
        commit,
        areas: flattenAreas(data.roots),
        projects,
        resources,
        labels,
        issues: issues.map(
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
    async labeledIssues(id, commit) {
      const { name } =
        (await listLabels(commit)).find((item) => item.id === id) ?? {};
      if (name === undefined) throw new ReadError("NOT_FOUND");
      const items = await list(
        ["issue", "list", "--all", `--label=${name}`],
        issueItem,
        commit,
        "all",
      );
      return { issues: items.map((item) => item.id), truncated: false };
    },
    async members(id, commit) {
      const items = await list(
        ["issue", "list", "--project", id, "--project-only"],
        issueItem,
        commit,
        "project",
        id,
      );
      return { issues: items.map((item) => item.id), truncated: false };
    },
    async issue(id, commit) {
      const { data, context } = await read(
        ["issue", "show", id],
        z.object({
          issue: issueItem.extend({
            body: z.string().nullable().optional(),
            acceptance_criteria: z.string().nullable().optional(),
          }),
          projects: links,
        }),
        commit,
      );
      if (context.scope !== "issue" || data.issue.id !== id)
        throw new ReadError("SCOPE_MISMATCH");
      return {
        body: data.issue.body ?? null,
        acceptanceCriteria: data.issue.acceptance_criteria ?? null,
        projects: data.projects.items,
        projectsTruncated: data.projects.truncated,
      };
    },
    async reports(issue, commit) {
      return { items: await listReports(issue, commit) };
    },
    async report(issue, id, commit, scopes) {
      const items = await listReports(issue, commit);
      if (!items.some((item) => item.id === id))
        throw new ReadError("NOT_FOUND");
      const { data } = await read(
        [
          "artifact",
          "show",
          id,
          "--scope",
          `issue:${issue}`,
          ...[...new Set(scopes)].flatMap((scope) => ["--scope", scope]),
        ],
        z.object({
          artifact: reportItem.extend({ body: z.string() }),
          observed_revision: commitId,
        }),
        commit,
      );
      if (data.artifact.id !== id) throw new ReadError("SCOPE_MISMATCH");
      if (data.observed_revision !== commit)
        throw new ReadError("SNAPSHOT_CHANGED");
      return data.artifact;
    },
  };
}
