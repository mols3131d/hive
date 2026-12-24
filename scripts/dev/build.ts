import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import {
  createReadStream,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempDisposableSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
} from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";
import {
  binary,
  checkout,
  digest,
  type Environment,
  target,
} from "./environment.ts";
import { checkBinary } from "./runtime.ts";

function fingerprint(paths: string[], base = checkout) {
  const hash = createHash("sha256");
  function add(name: string) {
    const path = join(base, name);
    if (lstatSync(path).isDirectory()) {
      for (const entry of readdirSync(path).sort()) add(join(name, entry));
    } else {
      hash
        .update(name)
        .update("\0")
        .update(digest(readFileSync(path)));
    }
  }
  for (const path of paths) add(path);
  return hash.digest("hex");
}

export function sources() {
  return fingerprint([
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo",
    "packages/hive/Cargo.toml",
    "packages/hive/src",
    "packages/hive/assets",
    "package.json",
    "package-lock.json",
    "packages/hive-web/package.json",
    "packages/hive-web/index.html",
    "packages/hive-web/tsconfig.json",
    "packages/hive-web/src",
    "packages/hive-web/server",
    "scripts/dev",
  ]);
}

export function createBundle() {
  mkdirSync(target, { recursive: true, mode: 0o700 });
  if (realpathSync(target) !== target)
    throw new Error("Refusing a redirected development target.");
  return mkdtempDisposableSync(join(target, "web-"));
}

export async function artifacts(bundle: string) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(binary)) hash.update(chunk);
  return {
    cli: hash.digest("hex"),
    web: fingerprint(["."], bundle),
  };
}

async function compile(command: string, args: string[]) {
  console.error(`Building with ${command} ${args.join(" ")}`);
  try {
    const { stdout } = await promisify(execFile)(command, args, {
      cwd: checkout,
      maxBuffer: 16 * 1024 * 1024,
    });
    return stdout;
  } catch (error) {
    const { stdout, stderr } = error as { stdout?: string; stderr?: string };
    throw new Error(
      `${command} build failed. Check mise run setup.\n${(stderr || stdout || String(error)).slice(-8192)}`,
    );
  }
}

function reportedHive(messages: string) {
  for (const line of messages.split("\n").filter(Boolean)) {
    const { reason, target: artifact, executable } = JSON.parse(line);
    if (
      reason === "compiler-artifact" &&
      artifact?.name === "hive" &&
      artifact.kind?.includes("bin") &&
      typeof executable === "string" &&
      executable.startsWith(`${target}/`) &&
      realpathSync(executable) === executable
    ) {
      return executable;
    }
  }
  throw new Error(
    "Cargo did not report a Hive executable under the development target.",
  );
}

export async function build(
  context: Environment,
  bundle: string,
  signal: AbortSignal,
) {
  const source = sources();
  const messages = await compile("cargo", [
    "build",
    "--locked",
    "-p",
    "hive",
    "--bin",
    "hive",
    "--jobs",
    "2",
    "--target-dir",
    target,
    "--message-format=json-render-diagnostics",
  ]);
  signal.throwIfAborted();
  // A target triple can move the executable. Pin the actual Cargo output,
  // including across a subsequent rebuild or interrupted dev launch.
  using stage = mkdtempDisposableSync(join(target, "cli-"));
  const candidate = join(stage.path, "hive");
  linkSync(reportedHive(messages), candidate);
  await checkBinary(context, candidate);
  await compile("npm", [
    "run",
    "build",
    "-w",
    "hive-web",
    "--",
    "--outDir",
    bundle,
  ]);
  signal.throwIfAborted();
  if (source !== sources())
    throw new Error("Source changed while building. Run mise run dev again.");
  renameSync(candidate, binary);
  return { source, ...(await artifacts(bundle)) };
}
