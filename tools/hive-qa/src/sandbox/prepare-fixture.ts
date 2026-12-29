import fs from "node:fs";
import { dirname, join } from "node:path";
import {
  canonical,
  digest,
  identity,
  info,
  privateDir,
  publish,
} from "../platform/files.ts";
import { QAError } from "../platform/runtime.ts";

export const SEED = join(
  import.meta.dirname,
  "../../../../tests/fixtures/workspace-scope.sql",
);
export const SHA = /^[0-9a-f]{40}$/;
export function uuid(value: unknown): string {
  if (
    typeof value !== "string" ||
    !/^[a-f\d]{8}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{4}-[a-f\d]{12}$/i.test(value)
  ) {
    throw new QAError("Invalid fixture UUID.");
  }
  return value.toLowerCase();
}

export function regular(path: string): string {
  canonical(path);
  if (!info(path)?.isFile())
    throw new QAError(`Expected a regular file: ${path}`);
  return path;
}

export const seed = (sql: string, records: Record<string, string>) =>
  sql.replace(/\{([a-z_]+)\}/g, (_match, name: string) => uuid(records[name]));

export const mutableEnv = [
  "HOME",
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_STATE_HOME",
  "XDG_CACHE_HOME",
  "XDG_RUNTIME_DIR",
  "TMPDIR",
] as const;

export interface Installation {
  sourceSha?: string;
  hiveBin?: string;
  doltBin?: string;
}

export function verifyInstallation(
  args: Installation,
): asserts args is Required<Installation> {
  if (
    !args.sourceSha ||
    !SHA.test(args.sourceSha) ||
    !args.hiveBin ||
    !args.doltBin
  ) {
    throw new QAError(
      "A new sandbox needs --source-sha, --hive-bin and --dolt-bin from a verified installation.",
    );
  }
  for (const path of [args.hiveBin, args.doltBin])
    fs.accessSync(regular(path), fs.constants.X_OK);
}

interface FixtureBuild {
  readonly root: string;
  readonly work: string;
  readonly workspace: string;
  readonly bin: string;
  readonly hive: string;
  readonly dolt: string;
  readonly env: Readonly<Record<string, string>>;
  readonly fixture: Record<string, string>;
  checked(
    name: string,
    argv: (string | number)[],
    cwd?: string,
  ): Promise<string>;
}

export const workspaceAlias = "qa-workspace";

export async function prepareFixture(
  sandbox: FixtureBuild,
  args: Required<Installation>,
  extra: string,
) {
  privateDir(join(sandbox.root, ".local"), true);
  for (const name of mutableEnv) privateDir(sandbox.env[name], true);
  privateDir(sandbox.bin, true);
  for (const path of [sandbox.work, sandbox.workspace]) {
    privateDir(dirname(path), true);
    fs.mkdirSync(path, { mode: 0o700 });
  }
  const pinned = { hive: "", dolt: "" };
  for (const [name, source] of [
    ["hive", args.hiveBin],
    ["dolt", args.doltBin],
  ] as const) {
    const target = sandbox[name];
    if (info(target)) {
      if (digest(source) !== digest(regular(target)))
        throw new QAError(
          `Existing sandbox tool differs from the verified input: ${target}`,
        );
    } else {
      fs.copyFileSync(source, target, fs.constants.COPYFILE_EXCL);
      fs.chmodSync(target, 0o500);
    }
    pinned[name] = digest(target);
  }
  const versions: Record<string, string> = {};
  for (const [name, cmd] of [
    ["hive", [sandbox.hive, "--version"]],
    ["dolt", [sandbox.dolt, "version"]],
    ["git", ["/usr/bin/git", "--version"]],
  ] as const) {
    versions[name] = (
      await sandbox.checked(`${name}-version`, [...cmd])
    ).trim();
  }
  if (versions.dolt !== "dolt version 2.7.6")
    throw new QAError("This Hive runtime requires Dolt 2.7.6.");
  await sandbox.checked(
    "git-init",
    ["/usr/bin/git", "init", "-q", "--initial-branch=main"],
    sandbox.work,
  );
  await sandbox.checked(
    "git-seed",
    [
      "/usr/bin/git",
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "-qm",
      "Synthetic work root",
      "--allow-empty",
    ],
    sandbox.work,
  );
  const { data } = JSON.parse(
    await sandbox.checked("workspace-init", [
      sandbox.hive,
      "--json",
      "workspace",
      "init",
      "--target",
      sandbox.workspace,
      "--register-runtime",
    ]),
  );
  const workspaceId = uuid(data.workspace_id);
  const configRoot = privateDir(
    join(sandbox.env.XDG_CONFIG_HOME, "hive"),
    true,
  );
  const binding = {
    alias: workspaceAlias,
    workspace_id: workspaceId,
    root: sandbox.workspace,
  };
  publish(
    join(configRoot, "scope-bindings.yml"),
    Buffer.from(JSON.stringify({ version: 1, workspaces: [binding] })),
  );
  await sandbox.checked(
    "seed",
    [
      sandbox.dolt,
      "sql",
      "-q",
      seed(fs.readFileSync(SEED, "utf8"), sandbox.fixture) + extra,
    ],
    join(sandbox.workspace, "db"),
  );
  return {
    workspace_id: workspaceId,
    workspace_identity: identity(sandbox.workspace),
    work_identity: identity(sandbox.work),
    binary_sha256: pinned,
    tool_versions: versions,
  };
}
