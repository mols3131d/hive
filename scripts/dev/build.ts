import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import {
  createReadStream,
  lstatSync,
  mkdirSync,
  mkdtempDisposableSync,
  readdirSync,
  readFileSync,
  realpathSync,
} from "node:fs";
import { join } from "node:path";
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
  const child = spawn(command, args, {
    cwd: checkout,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let diagnostics = "";
  for (const stream of [child.stdout, child.stderr]) {
    stream.setEncoding("utf8").on("data", (chunk) => {
      diagnostics = (diagnostics + chunk).slice(-8192);
    });
  }
  const [exit] = await once(child, "close");
  if (exit !== 0) {
    throw new Error(
      `${command} build failed. Check mise run setup.\n${diagnostics}`,
    );
  }
}

export async function build(
  context: Environment,
  bundle: string,
  signal: AbortSignal,
) {
  const source = sources();
  await compile("cargo", [
    "build",
    "--locked",
    "-p",
    "hive",
    "--jobs",
    "2",
    "--target-dir",
    target,
  ]);
  signal.throwIfAborted();
  await checkBinary(context);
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
  return { source, ...(await artifacts(bundle)) };
}
