import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  createReadStream,
  linkSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  rmSync,
} from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";

const checkout = resolve(import.meta.dirname, "../..");
const source = join(checkout, "tools/hive-dev/hive-dev");
const contents = readFileSync(source);
const launcher = ".local/bin/hive-dev";
const alias = ".local/lib/hive-dev/alias/hive";

function stat(path: string) {
  return lstatSync(path, { throwIfNoEntry: false });
}

// The existing --install publishes two hard links. Only complete a missing
// link when its peer is the private launcher from this checkout.
function checkCommands(home: string) {
  for (const name of [
    ".local",
    ".local/bin",
    ".local/lib",
    ".local/lib/hive-dev",
    dirname(alias),
  ]) {
    const path = join(home, name);
    const info = stat(path);
    if (info && !info.isDirectory()) {
      throw new Error(`Expected a real directory at ${path}`);
    }
  }
  let inode: { dev: number; ino: number } | undefined;
  for (const name of [launcher, alias]) {
    const path = join(home, name);
    const info = stat(path);
    if (!info) continue;
    if (
      !info.isFile() ||
      info.uid !== process.getuid?.() ||
      (info.mode & 0o7777) !== 0o700 ||
      (inode && (info.dev !== inode.dev || info.ino !== inode.ino)) ||
      info.size !== contents.length ||
      !readFileSync(path).equals(contents)
    ) {
      throw new Error(`Preserving an unknown or different launcher at ${path}`);
    }
    inode = info;
  }
}

function stageLauncher(home: string, stage: string) {
  // Give --install a private destination while keeping the actual layout
  // checks, including HOME fallbacks for relative or unset XDG bases.
  function base(path: string | undefined, fallback: string) {
    return path && isAbsolute(path) ? path : join(home, fallback);
  }
  const config = base(process.env.XDG_CONFIG_HOME, ".config");
  execFileSync(source, ["--install"], {
    env: {
      ...process.env,
      HOME: stage,
      XDG_CONFIG_HOME: config,
      XDG_DATA_HOME: base(process.env.XDG_DATA_HOME, ".local/share"),
      XDG_STATE_HOME: base(process.env.XDG_STATE_HOME, ".local/state"),
    },
    stdio: ["ignore", "ignore", "inherit"],
  });
  const selection = join(config, "hive-dev/selected");
  const info = stat(selection);
  if (
    info &&
    (!info.isSymbolicLink() || !isAbsolute(readlinkSync(selection)))
  ) {
    throw new Error(`Preserving an unexpected selection at ${selection}`);
  }
  return selection;
}

async function digest(path: string) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

function build() {
  // Keep Cargo away from ordinary installs and previously selected debug builds.
  const messages = execFileSync(
    "cargo",
    [
      "build",
      "--locked",
      "-p",
      "hive",
      "--bin",
      "hive",
      "--target-dir",
      "target/install-dev",
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: checkout,
      stdio: ["ignore", "pipe", "inherit"],
      encoding: "utf8",
      env: { CARGO_PROFILE_DEV_DEBUG: "0", ...process.env },
    },
  );
  // A configured target triple changes the output path. Never fall back to
  // a stale executable from an earlier build at the default path.
  for (const line of messages.trim().split("\n")) {
    const artifact = JSON.parse(line);
    if (
      artifact.reason === "compiler-artifact" &&
      artifact.target.name === "hive" &&
      artifact.target.kind.includes("bin") &&
      typeof artifact.executable === "string" &&
      isAbsolute(artifact.executable)
    )
      return artifact.executable;
  }
  throw new Error("Cargo did not report a Hive executable");
}

async function stageBuild(stage: string, library: string) {
  const candidate = join(stage, "hive");
  copyFileSync(build(), candidate);
  chmodSync(candidate, 0o500);

  // Smoke-test selection in the staging area before publishing any command.
  const env = { ...process.env, XDG_CONFIG_HOME: stage };
  const stagedLauncher = join(stage, launcher);
  execFileSync(stagedLauncher, ["--select", candidate], {
    env,
    stdio: ["ignore", "ignore", "inherit"],
  });
  const version = execFileSync(stagedLauncher, ["--version"], {
    env,
    encoding: "utf8",
    timeout: 15000,
  }).trim();
  const hash = await digest(candidate);
  // Hive derives its usage examples from argv[0]. Keep the digest out of it.
  const directory = join(library, hash);
  const snapshot = join(directory, "hive-dev");
  const existing = stat(directory);
  if (existing && !existing.isDirectory()) {
    throw new Error(`Expected a real directory at ${directory}`);
  }
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const info = stat(snapshot);
  if (!info) {
    linkSync(candidate, snapshot);
  } else if (
    !info.isFile() ||
    info.uid !== process.getuid?.() ||
    (info.mode & 0o7777) !== 0o500 ||
    (await digest(snapshot)) !== hash
  ) {
    throw new Error(`Preserving an unexpected file at ${snapshot}`);
  }
  return { snapshot, version };
}

export async function install() {
  const home = process.env.HOME;
  if (
    !home ||
    !isAbsolute(home) ||
    home.includes(":") ||
    home.split("/").includes("..")
  ) {
    throw new Error(
      "Set HOME to an absolute directory without a PATH separator",
    );
  }
  if (process.argv.length !== 2) throw new Error("Usage: mise run install:dev");
  const local = join(home, ".local");
  const library = join(local, "lib/hive-dev");
  const command = join(home, launcher);
  const shim = join(home, alias);
  checkCommands(home);
  mkdirSync(local, { recursive: true, mode: 0o700 });
  const stage = mkdtempSync(join(local, ".install-hive-dev-"));
  try {
    const selection = stageLauncher(home, stage);
    const { snapshot, version } = await stageBuild(stage, library);
    checkCommands(home);
    mkdirSync(dirname(command), { recursive: true, mode: 0o700 });
    mkdirSync(dirname(shim), { recursive: true, mode: 0o700 });
    if (!stat(command))
      linkSync(stat(shim) ? shim : join(stage, launcher), command);
    if (!stat(shim)) linkSync(command, shim);
    // --select rechecks capability and layout and publishes the symlink atomically.
    execFileSync(source, ["--select", snapshot], {
      stdio: ["ignore", "ignore", "inherit"],
    });
    console.log(
      `Checkout: ${checkout}\nLauncher: ${command}\nSelection: ${selection}\nSelected: ${snapshot}\nVersion: ${version}`,
    );
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}
