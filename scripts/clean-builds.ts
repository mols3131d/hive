import { execFileSync } from "node:child_process";
import { lstatSync, readlinkSync, realpathSync, unlinkSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";

const files = new Set([
  "target/debug/hive",
  "target/debug/hive.d",
  "target/release/hive",
  "target/release/hive.d",
  "packages/hive-web/dist/index.html",
]);
const webAsset =
  /^packages\/hive-web\/dist\/assets\/[^/]+-[\w-]{8}\.(css|js|ttf|woff2?)$/;

// hive-dev --select links to the canonical executable. Also protect the
// default selection when this invocation uses an XDG override.
const { HOME, XDG_CONFIG_HOME } = process.env;
if (!HOME || !isAbsolute(HOME))
  throw new Error("Set HOME to an absolute path.");
const configs = new Set([join(HOME, ".config")]);
if (XDG_CONFIG_HOME && isAbsolute(XDG_CONFIG_HOME))
  configs.add(XDG_CONFIG_HOME);
const selected = new Set<string>();
for (const base of configs) {
  const link = join(base, "hive-dev", "selected");
  if (lstatSync(link, { throwIfNoEntry: false })?.isSymbolicLink()) {
    selected.add(readlinkSync(link));
  }
}

// Ask Git for ignored, untracked files only. Never clean a redirected Cargo
// target or recursively delete a directory that could contain other work.
const ignored = execFileSync(
  "git",
  [
    "ls-files",
    "--others",
    "--ignored",
    "--exclude-standard",
    "-z",
    "--",
    ...files,
    "packages/hive-web/dist/assets",
  ],
  { encoding: "utf8" },
);

for (const path of ignored.split("\0")) {
  if (
    (files.has(path) || webAsset.test(path)) &&
    !selected.has(resolve(path)) &&
    lstatSync(path).isFile() &&
    realpathSync(path) === resolve(path)
  ) {
    unlinkSync(path);
  }
}
