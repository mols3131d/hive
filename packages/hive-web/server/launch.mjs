import { randomUUID } from "node:crypto";
import { createReadStream } from "node:fs";
import { readdir, readFile, realpath } from "node:fs/promises";
import { createServer } from "node:http";
import { basename, isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { z } from "zod";
import {
  additionalScope,
  commitId,
  maxAdditionalScopes,
  planningInput,
  recordId,
  reportKind,
  requestId,
} from "../src/live-contract.ts";
import { connectHive, ReadError } from "./hive.mjs";
import { openJournal } from "./journal.mjs";

const bind = "127.0.0.1";
const mime = {
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".svg": "image/svg+xml",
};
const additionalScopes = z.array(additionalScope).max(maxAdditionalScopes);
const contentPolicy = [
  "default-src 'self'",
  "font-src 'self' data:",
  "img-src 'self' data:",
  "style-src 'self' 'unsafe-inline'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

function json(response, status, data) {
  response.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store",
  });
  response.end(JSON.stringify(data));
}

async function requestBody(request) {
  if (request.headers["content-type"] !== "application/json")
    throw new ReadError("INVALID_REQUEST");
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > 8192) throw new ReadError("INVALID_REQUEST");
    chunks.push(chunk);
  }
  try {
    return planningInput.parse(
      JSON.parse(Buffer.concat(chunks).toString("utf8")),
    );
  } catch {
    throw new ReadError("INVALID_REQUEST");
  }
}

async function handleWrite(journal, request, id, command) {
  if (!command && request.method === "GET") return journal.status(id);
  if (request.method === "POST") {
    if (command === "retry") return journal.retry(id);
    if (command === "ack") return journal.acknowledge(id);
    if (!command) return journal.submit(id, await requestBody(request));
  }
  throw new ReadError("INVALID_REQUEST");
}

async function main() {
  const { values } = parseArgs({
    options: {
      workspace: { type: "string" },
      "hive-bin": { type: "string" },
      "dev-bundle": { type: "string" },
      actor: { type: "string" },
      "host-skill": { type: "string", multiple: true },
      port: { type: "string", default: "4174" },
    },
  });
  const workspaceInput = values.workspace ?? process.env.HIVE_WEB_WORKSPACE;
  const hiveInput = values["hive-bin"] ?? process.env.HIVE_WEB_BIN;
  const actor = values.actor ?? process.env.HIVE_WEB_ACTOR;
  const port = Number(values.port);
  if (
    !workspaceInput ||
    !hiveInput ||
    !isAbsolute(workspaceInput) ||
    !isAbsolute(hiveInput) ||
    !Number.isInteger(port) ||
    port < 1024 ||
    port > 65535
  ) {
    throw new Error(
      "Set absolute --workspace and --hive-bin paths, and use a port from 1024 to 65535.",
    );
  }
  if (
    actor !== undefined &&
    (!/^[^\p{Cc}]+$/u.test(actor.trim()) ||
      Buffer.byteLength(actor.trim(), "utf8") > 255)
  )
    throw new Error(
      "Set a nonempty operator reference of up to 255 UTF-8 bytes with --actor.",
    );
  // A dev launch may select its own Vite output, never a caller-supplied
  // filesystem path. Ordinary connected launches still use the package build.
  const bundle = values["dev-bundle"];
  if (bundle !== undefined && !/^web-[a-zA-Z0-9]{6}$/.test(bundle)) {
    throw new Error("Invalid development bundle.");
  }
  const dist = new URL(
    bundle ? `../../../target/mise-dev/${bundle}/` : "../dist/",
    import.meta.url,
  );
  if (bundle) {
    for (const entry of ["index.html", "assets"]) {
      const path = fileURLToPath(new URL(entry, dist));
      if ((await realpath(path)) !== path) {
        throw new Error("Refusing a redirected development bundle.");
      }
    }
  }
  const html = (await readFile(new URL("index.html", dist), "utf8")).replace(
    "</head>",
    '<meta name="hive-web-mode" content="connected"></head>',
  );
  const [workspace, binary] = await Promise.all([
    realpath(workspaceInput),
    realpath(hiveInput),
  ]);
  const hive = await connectHive(
    binary,
    workspace,
    actor?.trim(),
    values["host-skill"],
  );
  if (bundle && !hive.development) {
    throw new Error("Development bundles require a development workspace.");
  }
  const journal = actor ? await openJournal(hive, actor.trim()) : null;
  const token = randomUUID();
  const host = `${bind}:${port}`;
  const origin = `http://${host}`;
  const assets = new Map();
  for (const entry of await readdir(new URL("assets/", dist), {
    withFileTypes: true,
  })) {
    if (!entry.isFile()) continue;
    const type = mime[entry.name.slice(entry.name.lastIndexOf("."))];
    if (type)
      assets.set(`/assets/${entry.name}`, {
        path: join(fileURLToPath(dist), "assets", entry.name),
        type,
      });
  }

  let active = 0;
  const server = createServer(async (request, response) => {
    response.setHeader("X-Content-Type-Options", "nosniff");
    response.setHeader("Referrer-Policy", "no-referrer");
    const url = request.url ?? "";
    if (
      request.headers.host !== host ||
      (request.headers.origin && request.headers.origin !== origin)
    ) {
      json(response, 403, { error: "LOCAL_ORIGIN_REQUIRED" });
      return;
    }
    const post = request.method === "POST";
    if (
      request.method !== "GET" &&
      (!post || !url.startsWith("/api/write/") || !journal)
    ) {
      json(response, 405, { error: "METHOD_NOT_ALLOWED" });
      return;
    }
    if (post && request.headers.origin !== origin) {
      json(response, 403, { error: "LOCAL_ORIGIN_REQUIRED" });
      return;
    }
    if (!url.startsWith("/api/")) {
      const path = url.split("?", 1)[0];
      if (path === "/") {
        response.writeHead(200, {
          "Content-Type": "text/html; charset=utf-8",
          "Cache-Control": "no-store",
          "Content-Security-Policy": contentPolicy,
        });
        response.end(html);
        return;
      }
      const file = assets.get(path);
      if (!file) {
        json(response, 404, { error: "NOT_FOUND" });
        return;
      }
      const stream = createReadStream(file.path);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      response.writeHead(200, {
        "Content-Type": file.type,
        "Cache-Control": "no-cache",
      });
      stream.pipe(response);
      return;
    }

    if (
      request.headers["sec-fetch-site"] &&
      request.headers["sec-fetch-site"] !== "same-origin"
    ) {
      json(response, 403, { error: "LOCAL_ORIGIN_REQUIRED" });
      return;
    }
    const supplied = request.headers["x-hive-web-session"];
    if (url === "/api/session" ? supplied !== "connect" : supplied !== token) {
      json(response, 403, { error: "SESSION_REQUIRED" });
      return;
    }
    if (active >= 4) {
      json(response, 429, { error: "BUSY" });
      return;
    }
    active++;
    try {
      if (url === "/api/session") {
        json(response, 200, {
          token,
          workspaceName: basename(workspace),
          writable: journal !== null,
        });
        return;
      }
      if (url === "/api/snapshot") {
        json(response, 200, await hive.snapshot());
        return;
      }
      if (url === "/api/pending" && journal) {
        json(response, 200, { id: await journal.pending() });
        return;
      }
      if (url.startsWith("/api/write/") && journal) {
        const match = /^\/api\/write\/([^/]+)(?:\/(retry|ack))?$/.exec(url);
        const id = requestId.safeParse(match?.[1]);
        if (!id.success) throw new ReadError("INVALID_REQUEST");
        json(
          response,
          200,
          await handleWrite(journal, request, id.data, match?.[2]),
        );
        return;
      }
      const [path, query] = url.split("?");
      const parameters = new URLSearchParams(query);
      const commit = commitId.safeParse(parameters.get("commit"));
      const [, api, action, first, second, ...extra] = path.split("/");
      const record = recordId.safeParse(first);
      const artifact = recordId.safeParse(second);
      if (api !== "api" || !commit.success || !record.success || extra.length) {
        json(response, 400, { error: "INVALID_REQUEST" });
        return;
      }
      const kinds = parameters.getAll("kind");
      const kind = reportKind.safeParse(kinds[0] ?? "task");
      if (!kind.success || kinds.length > 1)
        throw new ReadError("INVALID_REQUEST");
      let result;
      if (action === "project" && !second)
        result = await hive.members(record.data, commit.data);
      else if (action === "task" && !second)
        result = await hive.task(record.data, commit.data);
      else if (action === "reports" && !second)
        result = await hive.reports(record.data, commit.data, kind.data);
      else if (action === "label" && !second)
        result = await hive.labeledTasks(record.data, commit.data);
      else if (action === "report" && artifact.success) {
        const scopes = additionalScopes.safeParse(parameters.getAll("scope"));
        if (!scopes.success) {
          json(response, 400, { error: "INVALID_REQUEST" });
          return;
        }
        result = await hive.report(
          record.data,
          artifact.data,
          commit.data,
          scopes.data,
          kind.data,
        );
      } else {
        json(response, 404, { error: "NOT_FOUND" });
        return;
      }
      json(response, 200, result);
    } catch (error) {
      const code = error instanceof ReadError ? error.code : "INVALID_RESPONSE";
      const status =
        {
          INVALID_REQUEST: 400,
          UNAUTHORIZED: 403,
          NOT_FOUND: 404,
          BUSY: 409,
          PENDING_REQUEST: 409,
          REQUEST_CONFLICT: 409,
        }[code] ?? 503;
      json(response, status, { error: code });
    } finally {
      active--;
    }
  });
  server.on("error", (error) => {
    console.error(
      `Could not start the Hive Web listener (${error.code ?? "unknown"}).`,
    );
    process.exitCode = 1;
    void journal?.close();
  });
  server.listen(port, bind, () =>
    console.log(
      `Hive Web · ${journal ? "operator writes" : "read only"} · ${origin}`,
    ),
  );
}

main().catch((error) => {
  const detail =
    error instanceof ReadError ? error.code : (error.code ?? error.message);
  console.error(`Could not open Hive Web. ${detail}`);
  process.exitCode = 1;
});
