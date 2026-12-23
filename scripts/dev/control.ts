import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { closeSync, constants, lstatSync, openSync, unlinkSync } from "node:fs";
import { connect, createServer, type Socket } from "node:net";

export type Report = {
  summary: string;
  source?: string;
  settings?: string;
  error?: string;
};

export function lock(path: string) {
  const fd = openSync(path, constants.O_DIRECTORY | constants.O_NOFOLLOW);
  // flock shares this open description. The kernel releases the lock on
  // exit, including an abrupt supervisor death. Never signal a stored PID.
  const result = spawnSync("flock", ["--nonblock", "3"], {
    stdio: ["ignore", "ignore", "inherit", fd],
  });
  if (result.error || (result.status !== 0 && result.status !== 1)) {
    closeSync(fd);
    throw result.error ?? new Error("Could not acquire the development lock.");
  }
  return {
    acquired: result.status === 0,
    // Keep Unix socket names short even under deeply nested XDG paths.
    socket: `/proc/self/fd/${fd}/control.sock`,
    close: () => closeSync(fd),
  };
}

export async function request(path: string, action: "status" | "stop") {
  const client = connect(path);
  client.setTimeout(120000, () =>
    client.destroy(new Error("Development supervisor did not respond.")),
  );
  client.write(action);
  let reply = "";
  for await (const data of client) reply += data;
  const result: Report = JSON.parse(reply);
  if (result.error) throw new Error(result.error);
  return result;
}

export async function supervise(path: string, cancel: AbortController) {
  const stale = lstatSync(path, { throwIfNoEntry: false });
  if (stale?.isSocket()) unlinkSync(path);
  else if (stale) throw new Error("Unexpected development control file.");

  const waiting = new Set<Socket>();
  const state = {
    status: async (): Promise<Report> => ({
      summary: "Hive development startup in progress.",
    }),
    finish(error?: unknown) {
      server.close();
      for (const socket of waiting) {
        socket.end(
          JSON.stringify(
            error
              ? { error: String(error) }
              : { summary: "Development services stopped." },
          ),
        );
      }
    },
  };
  const server = createServer((socket) => {
    socket.on("error", () => socket.destroy());
    socket.setTimeout(120000, () => socket.destroy());
    socket.once("data", async (data) => {
      if (data.toString() === "stop") {
        waiting.add(socket);
        cancel.abort();
        return;
      }
      try {
        socket.end(JSON.stringify(await state.status()));
      } catch (error) {
        socket.end(JSON.stringify({ error: String(error) }));
      }
    });
  });
  server.listen(path);
  await once(server, "listening");
  return state;
}
