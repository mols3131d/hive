import { fork } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";
import { binary, checkout, type Environment } from "./environment.ts";

const host = "127.0.0.1";

export async function checkPort(port: number) {
  const listener = createServer();
  try {
    listener.listen(port, host);
    await once(listener, "listening");
  } catch (error) {
    throw new Error(
      `Cannot use Hive Web port ${port}. Choose another --port. ${error}`,
    );
  } finally {
    listener.close();
  }
}

export function web(
  { workspace, env }: Environment,
  bundle: string,
  port: number,
  actor?: string,
) {
  const url = `http://${host}:${port}`;
  const child = fork(
    join(checkout, "packages/hive-web/server/launch.mjs"),
    [
      "--workspace",
      workspace,
      "--hive-bin",
      binary,
      "--dev-bundle",
      basename(bundle),
      "--port",
      String(port),
      ...(actor ? [`--actor=${actor}`] : []),
    ],
    {
      env,
      cwd: workspace,
      detached: true,
      stdio: ["ignore", "pipe", "inherit", "ipc"],
      execArgv: ["--import", new URL("./web-parent.ts", import.meta.url).href],
    },
  );
  if (!child.stdout) throw new Error("Missing Hive Web output pipe.");
  const lines = createInterface({ input: child.stdout });
  const closed = once(child, "close");
  let token: string | undefined;

  async function request(path: string, session: string) {
    const response = await fetch(url + path, {
      headers: { "x-hive-web-session": session },
      signal: AbortSignal.timeout(15000),
      redirect: "error",
    });
    if (!response.ok)
      throw new Error(`Hive Web ${path} returned ${response.status}.`);
    return response.json();
  }

  async function verify() {
    const session = (await request("/api/session", "connect")) as {
      token: string;
      writable: boolean;
      workspaceName: string;
    };
    if (
      !session.token ||
      (token && token !== session.token) ||
      session.workspaceName !== basename(workspace) ||
      session.writable !== Boolean(actor)
    ) {
      throw new Error("Hive Web session changed.");
    }
    token = session.token;
    await request("/api/snapshot", token);
  }

  async function ready() {
    // The launcher reports its URL only after its own listen succeeds. Never
    // probe a different service just because it answers on the chosen port.
    const started = await Promise.race([
      once(lines, "line", { signal: AbortSignal.timeout(15000) }),
      closed.then(() => []),
    ]);
    if (!started[0]?.endsWith(` · ${url}`))
      throw new Error("Connected Hive Web failed to start.");
    await verify();
  }

  async function stop() {
    if (child.exitCode === null && child.signalCode === null)
      child.kill("SIGTERM");
    await closed;
  }
  return { url, ready, verify, closed, stop };
}
