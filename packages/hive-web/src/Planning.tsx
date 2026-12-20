import { useCallback, useEffect, useRef, useState } from "react";
import { z } from "zod";
import { errorCode, fetchData, readJson, readMessage } from "./live";
import {
  type HiveSessionInfo,
  type PlanningInput,
  requestId,
  type WriteStatus,
  writeStatus,
} from "./live-contract";
import { link, readRoute } from "./routes";

export function writeMessage(code: string) {
  switch (code) {
    case "ALREADY_EXISTS":
      return "이미 같은 Area 슬러그 또는 Issue 소속이 있습니다.";
    case "STALE_REVISION":
      return "대상이 변경되었습니다. 조회를 갱신한 뒤 다시 선택해 주세요.";
    case "INVALID_TRANSITION":
      return "현재 상태에서 이 작업을 수행할 수 없습니다.";
    case "INVALID_ARGUMENT":
    case "INVALID_REQUEST":
      return "작업 입력을 다시 확인해 주세요.";
    case "AUTHORITY_UNVERIFIED":
      return "Hive가 이 작업의 권한을 확인하지 못했습니다.";
    case "PENDING_REQUEST":
      return "아직 확인할 요청이 있습니다.";
    case "REQUEST_CONFLICT":
      return "같은 요청 ID에 다른 작업이 기록되어 있습니다.";
    default:
      return readMessage(code);
  }
}

export function planningLink(
  result: Extract<WriteStatus, { state: "confirmed" }>,
  current = "",
) {
  const route = readRoute(current);
  if (
    result.kind === "membership" &&
    route.view === "projects" &&
    route.id === result.record
  )
    return current;
  return result.kind === "area"
    ? link(`areas/${result.record}`)
    : link(`projects/${result.record}`);
}

export function planningMessage(
  result: Extract<WriteStatus, { state: "confirmed" }>,
) {
  if (result.kind === "area") return "Area를 만들었습니다.";
  if (result.kind === "project") return "Project를 만들었습니다.";
  return "기존 Issue를 Project에 추가했습니다. 소유 Area는 유지됩니다.";
}

const pendingSchema = z.object({ id: requestId.nullable() });
const ackSchema = z.object({ acknowledged: z.literal(true) });

export function usePlanning(
  info: HiveSessionInfo | undefined,
  refresh: () => Promise<boolean>,
) {
  const [status, setStatus] = useState<WriteStatus>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const lock = useRef(false);
  const original = useRef<{ id: string; input: PlanningInput } | undefined>(
    undefined,
  );
  const token = info?.writable ? info.token : undefined;

  async function call(
    path: string,
    signal?: AbortSignal,
    post = false,
    input?: PlanningInput,
  ) {
    if (!token) throw new Error("AUTHORITY_UNVERIFIED");
    return fetchData(
      path,
      token,
      signal,
      post ? { method: "POST", input } : undefined,
    );
  }

  const probePending = useCallback(
    async (signal?: AbortSignal) => {
      if (!token) return;
      setBusy(true);
      setError("");
      try {
        const pending = await readJson(
          await fetchData("/api/pending", token, signal),
          pendingSchema,
        );
        if (!pending.id || signal?.aborted) return;
        const response = await fetchData(
          `/api/write/${pending.id}`,
          token,
          signal,
        );
        if (response.status === 404) return;
        const current = await readJson(response, writeStatus);
        if (!signal?.aborted) setStatus(current);
      } catch (failure) {
        if (!signal?.aborted) setError(writeMessage(errorCode(failure)));
      } finally {
        if (!signal?.aborted) setBusy(false);
      }
    },
    [token],
  );

  useEffect(() => {
    const controller = new AbortController();
    void probePending(controller.signal);
    return () => controller.abort();
  }, [probePending]);

  async function run<T>(task: () => Promise<T>) {
    if (lock.current) throw new Error("BUSY");
    lock.current = true;
    setBusy(true);
    setError("");
    try {
      return await task();
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  async function acknowledge(result: WriteStatus) {
    await readJson(
      await call(`/api/write/${result.id}/ack`, undefined, true),
      ackSchema,
    );
    setStatus(undefined);
    original.current = undefined;
  }

  async function submit(input: PlanningInput) {
    return run(async () => {
      const id = crypto.randomUUID();
      original.current = { id, input };
      let result: WriteStatus;
      try {
        result = await readJson(
          await call(`/api/write/${id}`, undefined, true, input),
          writeStatus,
        );
      } catch (failure) {
        const code = errorCode(failure);
        if (
          [
            "BUSY",
            "INVALID_REQUEST",
            "PENDING_REQUEST",
            "REQUEST_CONFLICT",
          ].includes(code)
        )
          throw failure;
        result = { id, kind: input.kind, state: "unknown", canRetry: false };
      }
      setStatus(result);
      if (result.state === "unknown" || result.state === "historical")
        return result;
      if (
        result.state === "refused" &&
        ["STALE_REVISION", "ALREADY_EXISTS"].includes(result.code)
      ) {
        await refresh();
      }
      const ready =
        result.state === "refused" ||
        (!result.runtimePending && (await refresh()));
      if (ready) {
        try {
          await acknowledge(result);
        } catch (failure) {
          setError(writeMessage(errorCode(failure)));
        }
      }
      return result;
    });
  }

  async function check(retry: boolean) {
    if (!status) return;
    try {
      await run(async () => {
        const replayInput =
          retry &&
          status.state === "unknown" &&
          status.code === "JOURNAL_MISSING" &&
          original.current?.id === status.id
            ? original.current.input
            : undefined;
        const path = `/api/write/${status.id}${retry && !replayInput ? "/retry" : ""}`;
        const result = await readJson(
          await call(path, undefined, retry, replayInput),
          writeStatus,
        );
        setStatus(result);
        if (result.state === "confirmed" && !result.runtimePending)
          await refresh();
      });
    } catch (failure) {
      if (
        !retry &&
        errorCode(failure) === "NOT_FOUND" &&
        original.current?.id === status.id
      ) {
        setStatus({
          id: status.id,
          kind: status.kind,
          state: "unknown",
          canRetry: true,
          code: "JOURNAL_MISSING",
        });
        return;
      }
      if (!retry && errorCode(failure) === "NOT_FOUND") {
        setStatus(undefined);
        await refresh();
        return;
      }
      setError(writeMessage(errorCode(failure)));
    }
  }

  async function dismiss() {
    if (!status) return;
    const originalRoute = location.hash;
    try {
      await run(async () => {
        if (status.state === "confirmed" && !status.runtimePending)
          await refresh();
        await acknowledge(status);
      });
      if (
        status.state === "confirmed" &&
        !status.runtimePending &&
        location.hash === originalRoute
      ) {
        const route = readRoute(originalRoute);
        const viewingAddedIssue =
          status.kind === "membership" &&
          route.view === "issues" &&
          route.id &&
          route.query.get("project") === status.record;
        const destination = viewingAddedIssue
          ? originalRoute
          : planningLink(status, originalRoute);
        if (destination !== originalRoute) location.hash = destination;
      }
    } catch (failure) {
      setError(writeMessage(errorCode(failure)));
    }
  }

  function recheckPending() {
    void probePending();
  }

  return { status, busy, error, submit, check, dismiss, recheckPending };
}

export function PlanningNotice({
  controller,
  issueNumber,
}: {
  controller: ReturnType<typeof usePlanning>;
  issueNumber?: number;
}) {
  const { status, busy, error, check, dismiss, recheckPending } = controller;
  if (!status && !error) return null;
  return (
    <section className="panel document planning-notice" aria-label="요청 결과">
      {status && (
        <>
          <p role="status">
            {status.state === "unknown"
              ? status.code === "JOURNAL_MISSING"
                ? "실행기가 원래 요청을 기록하기 전에 연결이 끊겼습니다. 같은 요청으로 다시 제출할 수 있습니다."
                : "Hive가 작업을 완료했는지 아직 확인할 수 없습니다."
              : status.state === "refused"
                ? writeMessage(status.code)
                : status.state === "historical"
                  ? "이 요청의 이전 확정 결과는 기록되어 있습니다. 현재 Hive에서 결과를 다시 검증할 수 없습니다."
                  : status.runtimePending
                    ? `${planningMessage(status)} 현재 워크스페이스 조회는 복구 후 가능합니다.`
                    : planningMessage(status)}
          </p>
          <p className="muted">요청 ID {status.id}</p>
          <div className="planning-actions">
            {status.state === "confirmed" &&
              !status.runtimePending &&
              issueNumber && (
                <a
                  className="button secondary"
                  href={link(`issues/${issueNumber}`, {
                    project: status.record,
                    from: planningLink(status, location.hash),
                  })}
                >
                  추가된 Issue 열기
                </a>
              )}
            {status.state === "unknown" ? (
              <>
                <button
                  className="button secondary"
                  type="button"
                  disabled={busy}
                  onClick={() => void check(false)}
                >
                  결과 확인
                </button>
                {status.canRetry && (
                  <button
                    className="button secondary"
                    type="button"
                    disabled={busy}
                    onClick={() => void check(true)}
                  >
                    같은 요청 재시도
                  </button>
                )}
              </>
            ) : (
              <>
                {status.state === "historical" && (
                  <button
                    className="button secondary"
                    type="button"
                    disabled={busy}
                    onClick={() => void check(false)}
                  >
                    결과 다시 확인
                  </button>
                )}
                <button
                  className="button secondary"
                  type="button"
                  disabled={busy}
                  onClick={() => void dismiss()}
                >
                  확인
                </button>
              </>
            )}
          </div>
        </>
      )}
      {error && <p role="alert">{error}</p>}
      {!status && error && (
        <button
          className="button secondary"
          type="button"
          disabled={busy}
          onClick={recheckPending}
        >
          요청 다시 확인
        </button>
      )}
    </section>
  );
}
