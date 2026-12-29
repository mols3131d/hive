import { z } from "zod";

export const recordId = z.uuidv7();
export const requestId = z.uuidv4();
export const fingerprint = z.string().regex(/^[0-9a-f]{64}$/);
export const revision = z
  .string()
  .min(1)
  .max(36)
  .regex(/^[^\p{Cc}]+$/u);
export const taskNumber = z
  .number()
  .int()
  .positive()
  .max(Number.MAX_SAFE_INTEGER);
export const commitId = z.string().regex(/^[0-9a-v]{32}$/);
export const reportKind = z.enum(["area", "project", "task", "resource"]);
export const additionalScope = z.templateLiteral([reportKind, ":", recordId]);
export const maxAdditionalScopes = 99;
export const taskStatus = z.enum([
  "backlog",
  "todo",
  "in-progress",
  "review",
  "done",
  "cancelled",
]);

const area = z.object({
  id: recordId,
  name: z.string(),
  slug: z.string(),
  parentId: recordId.nullable(),
  revision,
});
export const projectStatuses = z.enum(["active", "completed", "archived"]);
export const taskTypes = z.enum(["epic", "feature", "task", "bug"]);
const named = z.object({ id: recordId, name: z.string() });
const project = named.extend({
  revision,
  status: projectStatuses,
  slug: z.string().nullable().optional(),
});
const task = z.object({
  id: taskNumber,
  recordId,
  areaId: recordId,
  title: z.string(),
  status: taskStatus,
  type: taskTypes,
  priority: z.number().int().min(0).max(3).nullable(),
  revision,
});
const report = z.object({ id: recordId, title: z.string() });

export const sessionInfoSchema = z.object({
  token: z.string(),
  workspaceName: z.string().min(1),
  writable: z.boolean(),
});
export const snapshotSchema = z.object({
  commit: commitId,
  areas: z.array(area),
  projects: z.array(project),
  tasks: z.array(task),
  resources: z.array(named),
  labels: z.array(named),
});
export const sessionSchema = sessionInfoSchema.extend(snapshotSchema.shape);
export const membersSchema = z.object({
  tasks: z.array(recordId),
  truncated: z.boolean(),
});
export const taskDefinition = z.strictObject({
  name: z.string().min(1),
  artifacts: z.array(z.string().endsWith(".md")).min(1),
  skills: z.array(z.string().min(1)).min(1),
});
export const hostStatus = z.enum([
  "loaded",
  "missing",
  "conflict",
  "version-mismatch",
]);
const documentState = z.discriminatedUnion("state", [
  z.strictObject({
    name: z.string(),
    state: z.literal("bound"),
    artifactId: recordId,
    revision,
  }),
  z.strictObject({
    name: z.string(),
    state: z.enum(["unwritten", "restricted"]),
  }),
]);
const taskWorkflow = z.object({
  schema: taskDefinition,
  documents: z.array(documentState).nullable(),
  disabledSkills: z.array(z.string()),
  hostSkills: z.array(z.object({ name: z.string(), status: hostStatus })),
});
export type TaskWorkflow = z.infer<typeof taskWorkflow>;

export const taskDetailSchema = z.object({
  workflow: taskWorkflow.nullable(),
  body: z.string().nullable(),
  acceptanceCriteria: z.string().nullable(),
  projects: z.array(recordId),
  projectsTruncated: z.boolean(),
});
export const reportsSchema = z.object({ items: z.array(report) });
export const reportSchema = report.extend({ body: z.string() });

export type HiveSession = z.infer<typeof sessionSchema>;
export type HiveSessionInfo = z.infer<typeof sessionInfoSchema>;

const title = z
  .string()
  .trim()
  .min(1)
  .max(255)
  .regex(/^[^\p{Cc}]+$/u);
export const planningInput = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("area"),
    name: title,
    slug: z
      .string()
      .max(100)
      .regex(/^[a-z0-9]+(?:-[a-z0-9]+)*$/),
    parent: z.object({ id: recordId, revision }).nullable(),
  }),
  z.strictObject({ kind: z.literal("project"), name: title }),
  z.strictObject({
    kind: z.literal("membership"),
    project: recordId,
    projectRevision: revision,
    task: recordId,
    taskRevision: revision,
    area: recordId,
  }),
]);
export type PlanningInput = z.infer<typeof planningInput>;

const submission = z.object({
  id: requestId,
  kind: z.enum(["area", "project", "membership"]),
});
export const writeStatus = z.discriminatedUnion("state", [
  submission.extend({
    state: z.literal("unknown"),
    canRetry: z.boolean(),
    code: z.string().optional(),
  }),
  submission.extend({ state: z.literal("refused"), code: z.string() }),
  submission.extend({ state: z.literal("historical"), code: z.string() }),
  submission.extend({
    state: z.literal("confirmed"),
    record: recordId,
    task: recordId.optional(),
    runtimePending: z.boolean(),
  }),
]);
export type WriteStatus = z.infer<typeof writeStatus>;
