import { spawn } from "node:child_process";
import { once } from "node:events";
import type { Environment } from "./environment.ts";
import { runtime } from "./runtime.ts";

type Change =
  | { action: "connect"; dolt: string; port?: number }
  | { action: "stop"; expected?: string };

type Launch = Awaited<ReturnType<ReturnType<typeof runtime>["connect"]>>;

// Keep both the Hive operation and receipt publication in one process that
// outlives the supervisor. Inheriting the lock descriptions excludes retries
// and checkout rebuilds until this process finishes, even after SIGKILL.
export function lifecycle(context: Environment, locks: number[]) {
  async function change<T>(operation: Change): Promise<T> {
    const child = spawn(
      process.execPath,
      [
        import.meta.filename,
        JSON.stringify(context),
        JSON.stringify(operation),
      ],
      {
        cwd: context.root,
        env: context.env,
        detached: true,
        stdio: ["ignore", "pipe", "pipe", ...locks],
      },
    );
    let output = "";
    let error = "";
    child.stdout?.setEncoding("utf8").on("data", (part) => {
      output += part;
    });
    child.stderr?.setEncoding("utf8").on("data", (part) => {
      error += part;
    });
    const [code] = await once(child, "close");
    if (code !== 0)
      throw new Error(
        error.trim() ||
          "Development workspace operation interrupted. Check mise run dev:status.",
      );
    return JSON.parse(output);
  }

  return {
    connect: (dolt: string, port?: number) =>
      change<Launch>({ action: "connect", dolt, port }),
    stop: (expected?: string) => change<boolean>({ action: "stop", expected }),
  };
}

if (import.meta.main) {
  // The supervisor can disappear while Hive is still publishing. Complete
  // the transaction before attempting any reply over the optional pipe.
  const hive = runtime(JSON.parse(process.argv[2]));
  const operation: Change = JSON.parse(process.argv[3]);
  try {
    const result =
      operation.action === "connect"
        ? await hive.connect(operation.dolt, operation.port)
        : await hive.stop(operation.expected);
    process.stdout.on("error", () => {});
    process.stdout.write(JSON.stringify(result));
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
