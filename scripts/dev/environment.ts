import { createHash } from "node:crypto";
import {
  accessSync,
  constants,
  lstatSync,
  mkdirSync,
  realpathSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";

export const checkout = resolve(import.meta.dirname, "../..");
export const target = join(checkout, "target/mise-dev");
export const binary = join(target, "debug/hive");

export function digest(input: string | Buffer) {
  return createHash("sha256").update(input).digest("hex");
}

export function directory(path: string, create: boolean) {
  // Check each component before descending or creating anything below it.
  let current = "/";
  for (const name of resolve(path).split("/").filter(Boolean)) {
    current = join(current, name);
    if (lstatSync(join(current, ".git"), { throwIfNoEntry: false })) {
      throw new Error("Keep development data outside Git checkouts.");
    }
    if (create) {
      try {
        mkdirSync(current, { mode: 0o700 });
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
      }
    }
    const info = lstatSync(current, { throwIfNoEntry: false });
    if (!info) return false;
    if (
      !info.isDirectory() ||
      (path === current &&
        (info.uid !== process.getuid?.() || (info.mode & 0o077) !== 0))
    ) {
      throw new Error(`Expected a private local directory at ${current}`);
    }
  }
  return true;
}

export function environment(caller: NodeJS.ProcessEnv = process.env) {
  function base(key: string, fallback: string) {
    const value = caller[key];
    return value && isAbsolute(value) ? resolve(value) : fallback;
  }
  const home = caller.HOME ?? "";
  if (process.platform !== "linux" || !home || !isAbsolute(home)) {
    throw new Error("Use Linux or WSL2 with an absolute HOME.");
  }
  const data = base("XDG_DATA_HOME", join(home, ".local/share"));
  const root = join(data, "hive-dev/checkouts", digest(checkout).slice(0, 20));
  const workspace = join(root, "data/hive-dev/workspace");
  const path = (caller.PATH ?? "").split(":").filter(isAbsolute);
  // Pass an allowlist to Hive and Web. In particular, inherited reader
  // credentials, browser actors and Git overrides have no role here.
  const env = {
    PATH: path.join(":"),
    HOME: root,
    XDG_CONFIG_HOME: join(root, "config"),
    XDG_DATA_HOME: join(root, "data"),
    XDG_STATE_HOME: join(root, "state"),
    XDG_RUNTIME_DIR: join(root, "runtime"),
    HIVE_DEV: "1",
  };

  function checkLayout() {
    for (const location of [
      data,
      base("XDG_CONFIG_HOME", join(home, ".config")),
      base("XDG_STATE_HOME", join(home, ".local/state")),
      base("XDG_RUNTIME_DIR", ""),
      env.XDG_CONFIG_HOME,
      env.XDG_DATA_HOME,
      env.XDG_STATE_HOME,
      env.XDG_RUNTIME_DIR,
    ]) {
      if (
        location &&
        lstatSync(join(location, "hive-dev/v2"), { throwIfNoEntry: false })
      ) {
        throw new Error(
          "Legacy hive-dev/v2 detected. Preserve it with its original launcher and build.",
        );
      }
    }
  }

  function selectDolt() {
    const explicit = caller.HIVE_DOLT_BIN;
    const candidates =
      explicit !== undefined
        ? [explicit]
        : [
            ...path.map((part) => join(part, "dolt")),
            join(home, ".local/opt/dolt/2.7.6/bin/dolt"),
          ];
    const executable = candidates.find(
      (candidate) =>
        isAbsolute(candidate) &&
        basename(candidate) === "dolt" &&
        lstatSync(candidate, { throwIfNoEntry: false }),
    );
    if (!executable || dirname(executable).includes(":")) {
      throw new Error(
        "Set HIVE_DOLT_BIN to the absolute path of Dolt 2.7.6 (…/bin/dolt).",
      );
    }
    accessSync(executable, constants.X_OK);
    env.PATH = [dirname(executable), ...path].join(":");
    return realpathSync(executable);
  }
  return { root, workspace, env, checkLayout, selectDolt };
}

export type Environment = ReturnType<typeof environment>;
