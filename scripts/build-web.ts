import { execFileSync } from "node:child_process";
import {
  constants,
  lstatSync,
  mkdirSync,
  mkdtempDisposableSync,
  readdirSync,
  realpathSync,
  renameSync,
} from "node:fs";
import { type FileHandle, open } from "node:fs/promises";
import { join, resolve } from "node:path";

const directory =
  constants.O_RDONLY | constants.O_DIRECTORY | constants.O_NOFOLLOW;
const dist = "packages/hive-web/dist";

// Keep each directory open so a swapped parent or assets link cannot redirect
// publication between the build and the final rename.
function pinned(handle: FileHandle) {
  return `/proc/self/fd/${handle.fd}`;
}

function outputDirectory(parent: FileHandle, name: string) {
  const path = join(pinned(parent), name);
  const entry = lstatSync(path, { throwIfNoEntry: false });
  if (!entry) mkdirSync(path);
  else if (!entry.isDirectory()) {
    throw new Error(`Expected a real ${name} directory for Hive Web`);
  }
  return open(path, directory);
}

await using packages = await open("packages", directory);
await using web = await open(join(pinned(packages), "hive-web"), directory);
await using output = await outputDirectory(web, "dist");
await using assets = await outputDirectory(output, "assets");

// Vite may empty its output directory. Never give it the shared dist tree.
using stage = mkdtempDisposableSync(".hive-web.tmp.");
execFileSync(
  "npm",
  [
    "run",
    "build",
    "-w",
    "hive-web",
    "--",
    "--outDir",
    resolve(stage.path),
    "--no-emptyOutDir",
  ],
  { stdio: "inherit" },
);

if (
  realpathSync(pinned(output)) !== resolve(dist) ||
  realpathSync(pinned(assets)) !== resolve(dist, "assets")
) {
  throw new Error("Hive Web output moved during the build");
}

const tracked = new Set(
  execFileSync("git", ["ls-files", "-z", "--", dist], {
    encoding: "utf8",
  }).split("\0"),
);
const files = readdirSync(join(stage.path, "assets")).map((name) => ({
  file: join("assets", name),
  destination: join(pinned(assets), name),
}));
// Check the whole bundle before replacing any file. Publish the entry page last.
files.push({
  file: "index.html",
  destination: join(pinned(output), "index.html"),
});
for (const { file, destination } of files) {
  const previous = lstatSync(destination, { throwIfNoEntry: false });
  if (
    !lstatSync(join(stage.path, file)).isFile() ||
    tracked.has(join(dist, file)) ||
    (previous && !previous.isFile())
  ) {
    throw new Error(`Refusing to replace ${join(dist, file)}`);
  }
}
for (const { file, destination } of files) {
  renameSync(join(stage.path, file), destination);
}
