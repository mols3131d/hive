import { mkdtempDisposable, realpath, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { z } from "zod";
import {
  hostStatus,
  recordId,
  revision,
  type TaskWorkflow,
  taskDefinition,
} from "../src/live-contract.ts";

const document = z.discriminatedUnion("state", [
  z.object({
    name: z.string(),
    state: z.literal("bound"),
    artifact_id: recordId,
    revision,
  }),
  z.object({
    name: z.string(),
    state: z.enum(["unwritten", "restricted"]),
  }),
]);

export const workflowFields = z.object({
  schema: taskDefinition.optional(),
  documents: z.array(document).optional(),
});

const inspection = z.object({
  command: z.literal("config task-schema"),
  data: z.object({
    schema: taskDefinition,
    disabled_skills: z.array(z.string()),
    host_skills: z.unknown(),
  }),
});

type HostSkills = Map<string, z.infer<typeof hostStatus>>;

export function parseHostSkills(reports: string[]): HostSkills {
  const observations: HostSkills = new Map();
  for (const report of reports) {
    const separator = report.indexOf(":");
    const status = hostStatus.safeParse(report.slice(0, separator));
    const name = report.slice(separator + 1);
    if (
      separator < 1 ||
      !status.success ||
      !name ||
      name !== name.trim() ||
      name === "." ||
      name === ".." ||
      /[\\/\p{Cc}]/u.test(name) ||
      observations.has(name)
    ) {
      throw new Error(
        "Supply --host-skill STATE:NAME once per Skill using loaded, missing, conflict or version-mismatch.",
      );
    }
    observations.set(name, status.data);
  }
  return observations;
}

export async function inspectWorkflow(
  { schema, documents }: z.infer<typeof workflowFields>,
  storageVersion: number | undefined,
  observations: HostSkills,
  run: (args: string[]) => Promise<unknown>,
): Promise<TaskWorkflow | null> {
  if (!schema) {
    if (documents) throw new Error("Unexpected Task documents.");
    return null;
  }
  if (storageVersion !== undefined) {
    const supportsBindings = storageVersion >= 4;
    if (storageVersion < 3 || supportsBindings !== Boolean(documents)) {
      throw new Error("Task workflow does not match the storage version.");
    }
  }
  if (
    documents &&
    !isDeepStrictEqual(
      documents.map((doc) => doc.name),
      schema.artifacts,
    )
  ) {
    throw new Error("Task documents do not match the saved schema.");
  }

  // This local-only CLI command accepts a private file, without any workspace
  // selectors. Send only the verified definition and relevant observations.
  await using directory = await mkdtempDisposable(
    join(await realpath(tmpdir()), "hive-web-schema-"),
  );
  const path = join(directory.path, "schema.json");
  await writeFile(path, JSON.stringify(schema), { flag: "wx", mode: 0o600 });
  const hostSkills = schema.skills.flatMap((name) => {
    const status = observations.get(name);
    return status ? [{ name, status }] : [];
  });
  const { data } = inspection.parse(
    await run([
      "config",
      "task-schema",
      "--snapshot",
      path,
      ...hostSkills.flatMap(({ name, status }) => [
        "--host-skill",
        `${status}:${name}`,
      ]),
    ]),
  );
  const disabled = new Set(data.disabled_skills);
  if (
    !isDeepStrictEqual(data.schema, schema) ||
    !isDeepStrictEqual(
      data.host_skills,
      Object.fromEntries(hostSkills.map(({ name, status }) => [name, status])),
    ) ||
    !isDeepStrictEqual(
      data.disabled_skills,
      schema.skills.filter((name) => disabled.has(name)),
    )
  ) {
    throw new Error("Skill inspection does not match the saved schema.");
  }
  return {
    schema,
    documents:
      documents?.map((doc) =>
        doc.state === "bound"
          ? {
              name: doc.name,
              state: doc.state,
              artifactId: doc.artifact_id,
              revision: doc.revision,
            }
          : { name: doc.name, state: doc.state },
      ) ?? null,
    disabledSkills: data.disabled_skills,
    hostSkills,
  };
}
