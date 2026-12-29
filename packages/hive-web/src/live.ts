import { useEffect, useState } from "react";
import type { ZodType } from "zod";
import type { ScopeKind } from "./artifact-scope";
import type { HiveSession } from "./live-contract";

export function readMessage(error: string) {
  switch (error) {
    case "NOT_FOUND":
      return "현재 범위에서 이 항목을 찾을 수 없습니다.";
    case "UNAUTHORIZED":
      return "선택한 범위로는 이 문서를 열 수 없습니다.";
    case "SNAPSHOT_CHANGED":
    case "STALE_CURSOR":
      return "Hive 데이터가 바뀌었습니다. 페이지를 새로고침해 주세요.";
    case "WORKSPACE_CHANGED":
      return "워크스페이스가 교체되었습니다. Hive Web을 다시 시작해 주세요.";
    case "BUSY":
      return "Hive가 다른 조회를 처리하고 있습니다. 잠시 후 다시 시도해 주세요.";
    case "PAGE_LIMIT":
      return "현재 프로토타입의 조회 한도에 도달했습니다.";
    default:
      return "Hive에서 데이터를 읽지 못했습니다. 워크스페이스가 실행 중인지 확인하고 다시 시도해 주세요.";
  }
}

export async function fetchData(
  path: string,
  token: string,
  signal?: AbortSignal,
  action?: { method: "POST"; input?: unknown },
) {
  return fetch(path, {
    method: action?.method ?? "GET",
    headers: {
      "X-Hive-Web-Session": token,
      ...(action?.input ? { "Content-Type": "application/json" } : {}),
    },
    body: action?.input ? JSON.stringify(action.input) : undefined,
    cache: "no-store",
    redirect: "error",
    signal,
  });
}

export async function readJson<T>(response: Response, schema: ZodType<T>) {
  const value: unknown = await response.json();
  if (!response.ok) {
    const code =
      value && typeof value === "object" && "error" in value
        ? value.error
        : null;
    throw new Error(typeof code === "string" ? code : "CLI_UNAVAILABLE");
  }
  return schema.parse(value);
}

export type Result<T> =
  | { data: T; error?: never }
  | { data?: never; error: string };

export function errorCode(error: unknown) {
  return error instanceof Error ? error.message : "CLI_UNAVAILABLE";
}

export function useLiveRead<T>(
  session: HiveSession | null,
  path: string | null,
  schema: ZodType<T>,
  scopes: string[] = [],
  kind?: ScopeKind,
) {
  const [result, setResult] = useState<{
    url: string;
    token: string;
    result: Result<T>;
  }>();
  const query = new URLSearchParams({ commit: session?.commit ?? "" });
  if (kind && kind !== "task") query.set("kind", kind);
  for (const scope of scopes) query.append("scope", scope);
  const url = session && path ? `/api/${path}?${query}` : null;
  const token = session?.token;
  if (result && (result.url !== url || result.token !== token))
    setResult(undefined);
  useEffect(() => {
    if (!url || !token) return;
    const request = new AbortController();
    fetchData(url, token, request.signal)
      .then((response) => readJson(response, schema))
      .then(
        (data) => {
          if (!request.signal.aborted)
            setResult({ url, token, result: { data } });
        },
        (error: unknown) => {
          if (!request.signal.aborted)
            setResult({ url, token, result: { error: errorCode(error) } });
        },
      );
    return () => request.abort();
  }, [url, token, schema]);

  return result?.url === url && result?.token === token
    ? result?.result
    : undefined;
}
