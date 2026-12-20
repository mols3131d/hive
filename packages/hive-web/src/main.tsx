import "@fontsource-variable/noto-sans-kr";
import "@fontsource-variable/noto-sans-jp";
import "@fontsource-variable/noto-sans-sc";
import { StrictMode, useCallback, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import type { z } from "zod";
import { App } from "./App";
import {
  errorCode,
  fetchData,
  type Result,
  readJson,
  readMessage,
} from "./live";
import {
  type HiveSessionInfo,
  sessionInfoSchema,
  snapshotSchema,
} from "./live-contract";
import { PlanningNotice, usePlanning } from "./Planning";
import "./styles.css";

function HiveWeb() {
  const [info, setInfo] = useState<Result<HiveSessionInfo>>();
  const [snapshot, setSnapshot] =
    useState<Result<z.infer<typeof snapshotSchema>>>();
  const token = info?.data?.token;
  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      if (!token) return false;
      try {
        const data = await readJson(
          await fetchData("/api/snapshot", token, signal),
          snapshotSchema,
        );
        if (!signal?.aborted) setSnapshot({ data });
        return true;
      } catch (error) {
        if (!signal?.aborted) setSnapshot({ error: errorCode(error) });
        return false;
      }
    },
    [token],
  );
  const planning = usePlanning(info?.data, refresh);

  useEffect(() => {
    const request = new AbortController();
    fetchData("/api/session", "connect", request.signal)
      .then((response) => readJson(response, sessionInfoSchema))
      .then(
        (data) => {
          if (!request.signal.aborted) setInfo({ data });
        },
        (error: unknown) => {
          if (!request.signal.aborted) setInfo({ error: errorCode(error) });
        },
      );
    return () => request.abort();
  }, []);

  useEffect(() => {
    const request = new AbortController();
    void refresh(request.signal);
    return () => request.abort();
  }, [refresh]);

  const issueId =
    planning.status?.state === "confirmed" ? planning.status.issue : undefined;
  const issueNumber = snapshot?.data?.issues.find(
    (entry) => entry.recordId === issueId,
  )?.id;
  const recovery = (
    <PlanningNotice controller={planning} issueNumber={issueNumber} />
  );
  if (info?.data && snapshot?.data) {
    return (
      <App
        session={{ ...info.data, ...snapshot.data }}
        write={planning.submit}
        writeBlocked={
          planning.busy || Boolean(planning.status || planning.error)
        }
        recovery={recovery}
      />
    );
  }
  const error = info?.error ?? snapshot?.error;
  return (
    <main className="startup">
      <section className="panel document">
        <h1>Hive Web</h1>
        {error ? (
          <>
            <p role="alert">{readMessage(error)}</p>
            <button
              className="button secondary"
              type="button"
              onClick={() => (token ? void refresh() : location.reload())}
            >
              다시 시도
            </button>
          </>
        ) : (
          <p role="status">워크스페이스를 불러오는 중입니다.</p>
        )}
      </section>
      {recovery}
    </main>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("Missing application root");
const connected =
  document
    .querySelector('meta[name="hive-web-mode"]')
    ?.getAttribute("content") === "connected";

createRoot(root).render(
  <StrictMode>{connected ? <HiveWeb /> : <App session={null} />}</StrictMode>,
);
