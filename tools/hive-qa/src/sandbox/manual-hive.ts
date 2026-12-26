import { isAbsolute, join } from "node:path";
import { type CommandResult, QAError } from "../platform/runtime.ts";
import { regular } from "./prepare-fixture.ts";
import type { Sandbox } from "./sandbox.ts";

type ManualFixture = Pick<
  Sandbox,
  | "root"
  | "work"
  | "workspace"
  | "hive"
  | "reader"
  | "verifyScope"
  | "invoke"
  | "target"
>;

export async function manualHive(
  sandbox: ManualFixture,
  argv: string[],
  diagnostics = false,
): Promise<CommandResult> {
  const flags: Record<string, string[]> = {
    "area show": [],
    "project show": [],
    "issue show": [],
    "artifact list": [],
    "artifact show": ["--scope"],
    "artifact create": [
      "--area",
      "--if-match",
      "--kind",
      "--title",
      "--file",
      "--actor",
      "--request-id",
      "--evidence-file",
    ],
  };
  const pair = argv.slice(0, 2);
  const allowed = flags[pair.join(" ")];
  if (!allowed)
    throw new QAError(
      "This QA entry point supports Area/Project/Issue show and Artifact list/show/create.",
    );
  const forwarded = [];
  for (let index = 2; index < argv.length; index++) {
    const arg = argv[index];
    if (!arg.startsWith("-")) {
      forwarded.push(arg);
      continue;
    }
    if (!allowed.includes(arg))
      throw new QAError(
        `Option ${arg} is not allowed for this fixture command.`,
      );
    let value = argv[++index];
    if (!value || value.startsWith("-"))
      throw new QAError(`Missing value for ${arg}.`);
    if (arg === "--file" || arg === "--evidence-file") {
      if (!isAbsolute(value)) {
        if (value.split("/").includes(".."))
          throw new QAError(`Invalid path for ${arg}.`);
        value = join(sandbox.work, value);
      }
      if (!regular(value).startsWith(`${sandbox.root}/`)) {
        throw new QAError(
          `${arg} must reference a file inside the selected sandbox.`,
        );
      }
    }
    forwarded.push(arg, value);
  }
  const credentials = sandbox.reader();
  await sandbox.verifyScope(credentials);
  return sandbox.invoke(
    "agent-hive",
    [
      sandbox.hive,
      "--json",
      "--agent",
      "--work-root",
      sandbox.work,
      "--workspace",
      sandbox.workspace,
      ...pair,
      ...forwarded,
      ...sandbox.target(),
    ],
    sandbox.work,
    diagnostics ? { ...credentials, HIVE_DIAGNOSTICS: "1" } : credentials,
  );
}
