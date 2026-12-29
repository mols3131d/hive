import { ArrowRight, FileText } from "lucide-react";
import { lazy, Suspense, useLayoutEffect, useState } from "react";
import {
  artifactSelection,
  type Selection,
  scopeLabels,
} from "./artifact-scope";
import { readMessage, useLiveRead } from "./live";
import {
  type HiveSession,
  maxAdditionalScopes,
  recordId,
  reportSchema,
  reportsSchema,
} from "./live-contract";
import {
  areaPath,
  artifacts,
  type Board,
  recordLabel,
  type Task,
} from "./model";
import { Page } from "./Page";
import { link, readRoute, returnLink } from "./routes";

const Markdown = lazy(() => import("./Markdown"));

type Source = Selection & { record: string; label: string; href?: string };
type BrowserProps = {
  session: HiveSession | null;
  board: Board;
  tasks: Task[];
  current: string;
  restoreFocus: () => void;
};

function sources({ session, board, tasks }: BrowserProps): Source[] {
  const resources = session?.resources ?? [];
  return [
    ...tasks.map(
      (task): Source => ({
        kind: "task",
        id: String(task.id),
        record: task.recordId ?? String(task.id),
        label: `#${task.id} ${task.title}`,
        href: link(`tasks/${task.id}`),
      }),
    ),
    ...board.areas.map(
      ({ id }): Source => ({
        kind: "area",
        id,
        record: id,
        label: areaPath(board, id),
        href: link(`areas/${id}`),
      }),
    ),
    ...board.projects.map(
      (project): Source => ({
        kind: "project",
        id: project.id,
        record: project.id,
        label: recordLabel(board.projects, project),
        href: link(`projects/${project.id}`),
      }),
    ),
    ...resources.map(
      (resource): Source => ({
        kind: "resource",
        id: resource.id,
        record: resource.id,
        label: recordLabel(resources, resource),
      }),
    ),
  ];
}

function ScopeOptions({ choices }: { choices: Source[] }) {
  return Object.entries(scopeLabels).map(([kind, label]) => {
    const entries = choices.filter((entry) => entry.kind === kind);
    return (
      entries.length > 0 && (
        <optgroup key={kind} label={label}>
          {entries.map(({ record, label }) => (
            <option key={record} value={`${kind}:${record}`}>
              {label}
            </option>
          ))}
        </optgroup>
      )
    );
  });
}

function AdditionalScopes({
  options,
  selected,
  apply,
}: {
  options: Source[];
  selected: string[];
  apply: (values: string[]) => void;
}) {
  return (
    <form
      className="report-scopes"
      onSubmit={(event) => {
        event.preventDefault();
        const data = new FormData(event.currentTarget);
        apply(
          data
            .getAll("scope")
            .filter((value): value is string => typeof value === "string"),
        );
      }}
    >
      <label htmlFor="report-scopes">추가 조회 범위</label>
      <select
        id="report-scopes"
        multiple
        name="scope"
        size={5}
        required
        defaultValue={selected}
        onChange={(event) =>
          event.target.setCustomValidity(
            event.target.selectedOptions.length > maxAdditionalScopes
              ? `범위를 최대 ${maxAdditionalScopes}개까지 선택해 주세요.`
              : "",
          )
        }
      >
        <ScopeOptions choices={options} />
      </select>
      <button className="button secondary" type="submit">
        선택한 범위로 열기
      </button>
    </form>
  );
}

function params(source?: Selection) {
  return source ? { [source.kind]: source.id } : {};
}

export function ArtifactBrowser(props: BrowserProps) {
  const { current, session } = props;
  const { id, query } = readRoute(current);
  const choices = sources(props);
  const selected = artifactSelection(query);
  const hasSelection = Object.keys(scopeLabels).some((kind) => query.has(kind));
  const findSource = (value?: Selection) =>
    choices.find(
      (entry) => entry.kind === value?.kind && entry.id === value.id,
    );
  // The demo also supports the original unscoped bookmarks. Live reads always
  // require an exact selection from this session's catalog.
  const demo =
    !session && id ? artifacts.find((item) => item.id === id) : undefined;
  const source = findSource(hasSelection ? selected : demo?.scope);
  const [additional, setAdditional] = useState<string[]>([]);
  const reportList = useLiveRead(
    session,
    source && !id ? `reports/${source.record}` : null,
    reportsSchema,
    [],
    source?.kind,
  );
  // A live list can finish loading after the route restored its heading.
  useLayoutEffect(() => {
    if (reportList?.data) props.restoreFocus();
  });
  const parsedId = recordId.safeParse(id);
  const report = useLiveRead(
    session,
    source && parsedId.success
      ? `report/${source.record}/${parsedId.data}`
      : null,
    reportSchema,
    additional,
    source?.kind,
  );

  if (id) {
    const detail = session
      ? report?.data
      : demo && findSource(demo.scope) === source
        ? demo
        : undefined;
    const back = returnLink(
      query.get("from"),
      link("artifacts", params(source)),
    );
    return (
      <Page title={detail?.title ?? "Artifact"} back={back}>
        <section className="panel document report">
          {source && (
            <p className="report-origin">
              <FileText size={16} aria-hidden="true" />
              {scopeLabels[source.kind]}
              {source.href ? (
                <a href={source.href}>{source.label}</a>
              ) : (
                <span>{source.label}</span>
              )}
            </p>
          )}
          {source && detail ? (
            <Suspense
              fallback={
                <p className="muted" role="status">
                  문서를 불러오는 중입니다.
                </p>
              }
            >
              <Markdown body={detail.body} />
            </Suspense>
          ) : !source || !session || !parsedId.success ? (
            <p role="alert">
              문서를 열 수 없습니다. Artifacts에서 조회 범위와 문서를 다시
              선택해 주세요.
            </p>
          ) : report?.error ? (
            <>
              <p role="alert">{readMessage(report.error)}</p>
              {report.error === "UNAUTHORIZED" && (
                <AdditionalScopes
                  options={choices.filter((entry) => entry !== source)}
                  selected={additional}
                  apply={setAdditional}
                />
              )}
            </>
          ) : (
            <p className="muted" role="status">
              문서를 불러오는 중입니다.
            </p>
          )}
        </section>
      </Page>
    );
  }

  const list = session
    ? reportList?.data?.items
    : artifacts.filter(
        (item) => !hasSelection || findSource(item.scope) === source,
      );
  return (
    <Page title="Artifacts" back={returnLink(query.get("from"), "")}>
      <section className="panel list-panel">
        <div className="filters artifact-filter">
          <label>
            조회 범위
            <select
              value={source ? `${source.kind}:${source.record}` : ""}
              onChange={(event) => {
                const next = choices.find(
                  (entry) =>
                    `${entry.kind}:${entry.record}` === event.target.value,
                );
                location.hash = link("artifacts", params(next));
              }}
            >
              <option value="">
                {session ? "문서가 연결된 항목 선택" : "모든 예시 문서"}
              </option>
              <ScopeOptions choices={choices} />
            </select>
          </label>
          {source && (
            <span className="muted">
              {scopeLabels[source.kind]}에 직접 연결된 문서
            </span>
          )}
        </div>
        {hasSelection && !source ? (
          <p className="empty" role="alert">
            현재 워크스페이스에서 조회 범위를 다시 선택해 주세요.
          </p>
        ) : session && !source ? (
          <p className="empty">
            Task, Area, Project 또는 Resource를 선택해 주세요.
          </p>
        ) : reportList?.error ? (
          <p className="empty" role="alert">
            {readMessage(reportList.error)}
          </p>
        ) : !list ? (
          <p className="empty" role="status">
            연결 문서를 불러오는 중입니다.
          </p>
        ) : list.length ? (
          list.map((entry) => {
            const origin =
              source ??
              findSource(artifacts.find((item) => item.id === entry.id)?.scope);
            if (!origin) return null;
            return (
              <a
                className="item-link"
                key={entry.id}
                id={`related-${entry.id}`}
                href={link(`artifacts/${entry.id}`, {
                  from: current,
                  ...params(origin),
                })}
              >
                <FileText size={19} aria-hidden="true" />
                <div>
                  <b>{entry.title}</b>
                  <small>
                    {source
                      ? "Markdown"
                      : `${scopeLabels[origin.kind]} · ${origin.label}`}
                  </small>
                </div>
                <ArrowRight size={16} aria-hidden="true" />
              </a>
            );
          })
        ) : (
          <p className="empty">이 범위에 직접 연결된 문서가 없습니다.</p>
        )}
      </section>
    </Page>
  );
}
