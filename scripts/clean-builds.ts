import { execFileSync } from "node:child_process";
import { lstatSync, realpathSync, unlinkSync } from "node:fs";
import { resolve } from "node:path";

const files = new Set([
  "target/debug/hive",
  "target/debug/hive.d",
  "target/release/hive",
  "target/release/hive.d",
  "packages/hive-web/dist/index.html",
]);
const webAsset =
  /^packages\/hive-web\/dist\/assets\/[^/]+-[\w-]{8}\.(css|js|ttf|woff2?)$/;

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
    lstatSync(path).isFile() &&
    realpathSync(path) === resolve(path)
  ) {
    unlinkSync(path);
  }
}
