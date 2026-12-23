import {
  ArrowLeft,
  ArrowRight,
  ArrowUpRight,
  Check,
  CircleDot,
  ClipboardList,
  FileText,
  Folder,
  FolderTree,
  Hexagon,
  Home as HomeIcon,
  Layers3,
  Plus,
} from "lucide-react";
import {
  lazy,
  type ReactNode,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { type DialogKind, TaskDialog } from "./Dialogs";
import { readMessage, useLiveRead } from "./live";
import {
  type HiveSession,
  issueDetailSchema,
  issueTypes,
  maxAdditionalScopes,
  membersSchema,
  type PlanningInput,
  recordId,
  reportSchema,
  reportsSchema,
  type WriteStatus,
} from "./live-contract";
import {
  type Area,
  areaPath,
  type Board,
  artifacts as demoArtifacts,
  issues as demoIssues,
  type Issue,
  issueProjects,
  linkIssue,
  type Project,
  projectLabel,
  readBoard,
  readLastIssue,
  rememberIssue,
  type Status,
  saveBoard,
  statuses,
} from "./model";
import { planningLink, planningMessage, writeMessage } from "./Planning";
import {
  link,
  type Position,
  readRoute,
  returnLink,
  returnPositions,
  type View,
} from "./routes";

const Markdown = lazy(() => import("./Markdown"));
const nav = [
  { view: "home", label: "Home", icon: HomeIcon },
  { view: "areas", label: "Areas", icon: FolderTree },
  { view: "projects", label: "Projects", icon: Layers3 },
  { view: "issues", label: "Issues", icon: ClipboardList },
  { view: "artifacts", label: "Artifacts", icon: FileText },
] as const;

function listen(onChange: () => void) {
  window.addEventListener("hashchange", onChange);
  return () => window.removeEventListener("hashchange", onChange);
}

function Page({
  title,
  children,
  actions,
  back,
}: {
  title: string;
  children: ReactNode;
  actions?: ReactNode;
  back?: string;
}) {
  return (
    <>
      {back && (
        <a className="back" href={back}>
          <ArrowLeft size={16} /> 돌아가기
        </a>
      )}
      <header className="page-heading">
        <h1 tabIndex={-1} id="page-title">
          {title}
        </h1>
        {actions && <div className="heading-actions">{actions}</div>}
      </header>
      {children}
    </>
  );
}

function StatusBadge({ status }: { status: Status }) {
  return (
    <span className="status-badge" data-status={status}>
      <span />
      {statuses[status]}
    </span>
  );
}

function IssueList({
  board,
  entries,
  current,
  from,
  projectId,
}: {
  board: Board;
  entries: Issue[];
  current: number | null;
  from: string;
  projectId?: string;
}) {
  if (!entries.length)
    return <p className="empty">이 범위에 표시할 Issue가 없습니다.</p>;
  return (
    <div className="table-frame">
      <table>
        <thead>
          <tr>
            <th>Issue</th>
            <th className="owner-col">소유 Area</th>
            <th>상태</th>
          </tr>
        </thead>
        <tbody>
          {entries.map((issue) => (
            <tr
              key={issue.id}
              className={current === issue.id ? "last-issue" : undefined}
            >
              <td>
                <a
                  id={`row-issue-${issue.id}`}
                  href={link(`issues/${issue.id}`, {
                    from,
                    project: projectId,
                  })}
                >
                  <span className="issue-number">#{issue.id}</span>{" "}
                  {issue.title}
                </a>
              </td>
              <td className="owner-col">{areaPath(board, issue.areaId)}</td>
              <td>
                <StatusBadge status={issue.status} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function AreaTree({
  board,
  parentId = null,
}: {
  board: Board;
  parentId?: string | null;
}) {
  const children = board.areas.filter((area) => area.parentId === parentId);
  if (!children.length) return null;
  return (
    <ul className="area-tree">
      {children.map((area) => (
        <li key={area.id}>
          <a href={link(`areas/${area.id}`)}>
            <Folder size={17} /> {area.name}
            <span>{area.slug}</span>
          </a>
          <AreaTree board={board} parentId={area.id} />
        </li>
      ))}
    </ul>
  );
}

export function App({
  session,
  write,
  writeBlocked,
  recovery,
}: {
  session: HiveSession | null;
  write?: (input: PlanningInput) => Promise<WriteStatus>;
  writeBlocked?: boolean;
  recovery?: ReactNode;
}) {
  const canWrite = !session || session.writable;
  const hash = useSyncExternalStore(listen, () => window.location.hash);
  const route = readRoute(hash);
  const current = hash || link("home");
  const [demoBoard, setBoard] = useState(() => (session ? null : readBoard()));
  const [lastIssue, setLastIssue] = useState(() =>
    session ? null : readLastIssue(),
  );
  const [dialog, setDialog] = useState<DialogKind | null>(null);
  const [notice, setNotice] = useState("");
  const [noticeLink, setNoticeLink] = useState<string>();
  const [reportScopes, setReportScopes] = useState<{
    route: string;
    values: string[];
  }>();
  const positions = useRef(new Map<string, Position>());
  const priorRoute = useRef(current);
  const pendingPosition = useRef<Position | undefined>(undefined);

  const issues: Issue[] = session?.issues ?? demoIssues;
  const projects = session?.projects ?? demoBoard?.projects ?? [];
  const project = projects.find((entry) => entry.id === route.id);
  const issue = issues.find((entry) => String(entry.id) === route.id);
  const artifact = session
    ? undefined
    : demoArtifacts.find((entry) => entry.id === route.id);
  const projectFilter = route.query.get("project") ?? "";
  const areaFilter = route.query.get("area") ?? "";
  const statusFilter = route.query.get("status") ?? "";
  const typeFilter = route.query.get("type") ?? "";
  const priorityFilter = route.query.get("priority") ?? "";
  const labelFilter = route.query.get("label") ?? "";
  const activeLabel = session?.labels.find((entry) => entry.id === labelFilter);
  const labeledIssues = useLiveRead(
    session,
    route.view === "issues" && !route.id && activeLabel
      ? `label/${activeLabel.id}`
      : null,
    membersSchema,
  );
  const selectedProject =
    projectFilter ||
    (route.view === "home" && !session && !route.query.has("project")
      ? "quarter"
      : "");
  const activeProject = projects.find(
    (entry) =>
      entry.id === (route.view === "projects" ? project?.id : selectedProject),
  );
  const membership = useLiveRead(
    session,
    activeProject ? `project/${activeProject.id}` : null,
    membersSchema,
  );
  const viewedIssue = route.view === "issues" ? issue : undefined;
  const reportIssue =
    route.view === "artifacts"
      ? issues.find((entry) => String(entry.id) === route.query.get("issue"))
      : viewedIssue;
  const issueDetail = useLiveRead(
    session,
    viewedIssue?.recordId ? `issue/${viewedIssue.recordId}` : null,
    issueDetailSchema,
  );
  const reportList = useLiveRead(
    session,
    reportIssue?.recordId && !(route.view === "artifacts" && route.id)
      ? `reports/${reportIssue.recordId}`
      : null,
    reportsSchema,
  );
  const reportId = recordId.safeParse(route.id);
  if (reportScopes && reportScopes.route !== current)
    setReportScopes(undefined);
  const report = useLiveRead(
    session,
    route.view === "artifacts" && reportIssue?.recordId && reportId.success
      ? `report/${reportIssue.recordId}/${reportId.data}`
      : null,
    reportSchema,
    reportScopes?.route === current ? reportScopes.values : undefined,
  );
  const board: Board = demoBoard ?? {
    areas: session?.areas ?? [],
    projects,
    memberships:
      activeProject && membership?.data
        ? {
            [activeProject.id]: issues
              .filter(
                (entry) =>
                  entry.recordId &&
                  membership.data.issues.includes(entry.recordId),
              )
              .map((entry) => entry.id),
          }
        : {},
  };
  const area = board.areas.find((entry) => entry.id === route.id);
  const resume = issues.find((entry) => entry.id === lastIssue);

  function membershipState() {
    if (!session || !activeProject) return null;
    if (membership?.error)
      return (
        <p className="empty" role="alert">
          {readMessage(membership.error)}
        </p>
      );
    if (!membership?.data)
      return (
        <p className="empty" role="status">
          소속 Issue를 불러오는 중입니다.
        </p>
      );
    if (membership.data.truncated)
      return (
        <p className="empty">
          Hive에서 반환한 처음 25개 소속 Issue를 표시합니다.
        </p>
      );
    return null;
  }

  useLayoutEffect(() => {
    const saved = history.state?.hiveReturn;
    if (saved instanceof Map) positions.current = new Map(saved);
    const old = history.scrollRestoration;
    history.scrollRestoration = "manual";
    return () => {
      history.scrollRestoration = old;
    };
  }, []);

  useLayoutEffect(() => {
    const heading = document.getElementById("page-title");
    if (current !== priorRoute.current) {
      priorRoute.current = current;
      pendingPosition.current = positions.current.get(current);
      const hiveReturn = returnPositions(current, positions.current);
      if (hiveReturn.size) {
        try {
          history.replaceState({ ...history.state, hiveReturn }, "");
        } catch {
          // Hosts can restrict history writes. In-memory Back still works.
        }
      }
      window.scrollTo({
        top: pendingPosition.current?.scroll ?? 0,
        behavior: "instant",
      });
      heading?.focus({ preventScroll: true });
    }

    const before = pendingPosition.current;
    if (!before?.id || document.activeElement !== heading) {
      pendingPosition.current = undefined;
      return;
    }
    const restored = document.getElementById(before.id);
    if (restored) {
      restored.focus({ preventScroll: true });
      window.scrollTo({ top: before.scroll, behavior: "instant" });
      pendingPosition.current = undefined;
    }
  });

  useEffect(() => {
    function rememberPosition(event: MouseEvent) {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
        return;
      if (!(event.target instanceof Element)) return;
      const anchor = event.target.closest('a[href^="#/"]');
      if (anchor) {
        positions.current.set(current, {
          scroll: window.scrollY,
          id: anchor.id,
        });
      }
    }
    document.addEventListener("click", rememberPosition);
    return () => document.removeEventListener("click", rememberPosition);
  }, [current]);

  function update(next: Board, message: string, destination: string) {
    if (session) return;
    const saved = saveBoard(next);
    setBoard(next);
    setDialog(null);
    setNoticeLink(undefined);
    setNotice(
      saved
        ? message
        : `${message} 브라우저 저장소를 사용할 수 없어 현재 화면에서만 유지됩니다.`,
    );
    location.hash = destination;
  }

  async function runPlanning(input: PlanningInput) {
    if (!write || writeBlocked) return "진행 중인 요청부터 확인해 주세요.";
    const originalRoute = location.hash;
    let result: WriteStatus;
    try {
      result = await write(input);
    } catch (error) {
      return writeMessage(
        error instanceof Error ? error.message : "CLI_UNAVAILABLE",
      );
    }
    if (result.state === "refused") return writeMessage(result.code);
    setDialog(null);
    if (result.state === "confirmed" && !result.runtimePending) {
      const issueNumber = session?.issues.find(
        (entry) => entry.recordId === result.issue,
      )?.id;
      const target =
        result.kind === "membership" &&
        project?.id === result.record &&
        route.view === "projects"
          ? current
          : planningLink(result);
      setNotice(planningMessage(result));
      setNoticeLink(
        issueNumber
          ? link(`issues/${issueNumber}`, {
              from: target,
              project: result.record,
            })
          : undefined,
      );
      if (location.hash === originalRoute && target !== originalRoute)
        location.hash = target;
    }
  }

  function addArea(name: string, slug: string, parentId: string | null) {
    if (!name) return "Area 이름을 입력해 주세요.";
    if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(slug))
      return "슬러그에는 영문 소문자, 숫자와 하이픈을 사용해 주세요.";
    if (
      board.areas.some(
        (entry) => entry.slug === slug && entry.parentId === parentId,
      )
    ) {
      return "같은 상위 Area에 이 슬러그가 이미 있습니다.";
    }
    if (session) {
      const parent = session.areas.find((entry) => entry.id === parentId);
      if (parentId && !parent) return "상위 Area를 다시 선택해 주세요.";
      return runPlanning({
        kind: "area",
        name,
        slug,
        parent: parent ? { id: parent.id, revision: parent.revision } : null,
      });
    }
    const entry: Area = { id: crypto.randomUUID(), name, slug, parentId };
    update(
      { ...board, areas: [...board.areas, entry] },
      `${name} Area를 만들었습니다.`,
      link(`areas/${entry.id}`),
    );
  }

  function addProject(name: string) {
    if (!name) return "Project 이름을 입력해 주세요.";
    if (session) return runPlanning({ kind: "project", name });
    const entry: Project = { id: crypto.randomUUID(), name };
    update(
      {
        ...board,
        projects: [...board.projects, entry],
        memberships: { ...board.memberships, [entry.id]: [] },
      },
      `${name} Project를 만들었습니다.`,
      link(`projects/${entry.id}`),
    );
  }

  function addExisting(projectId: string, issueId: number) {
    if (session) {
      const project = session.projects.find((entry) => entry.id === projectId);
      const issue = session.issues.find((entry) => entry.id === issueId);
      if (!project || !issue) return "Project 또는 Issue를 다시 선택해 주세요.";
      return runPlanning({
        kind: "membership",
        project: project.id,
        projectRevision: project.revision,
        issue: issue.recordId,
        issueRevision: issue.revision,
        area: issue.areaId,
      });
    }
    const result = linkIssue(board, projectId, issueId);
    if (!result.ok) return result.message;
    const name = result.board.projects.find(
      (entry) => entry.id === projectId,
    )?.name;
    update(
      result.board,
      `#${issueId} Issue를 ${name}에 추가했습니다. 소유 Area는 유지됩니다.`,
      link(`projects/${projectId}`),
    );
  }

  useEffect(() => {
    if (viewedIssue) {
      setLastIssue(viewedIssue.id);
      if (!session) rememberIssue(viewedIssue.id);
    }
  }, [viewedIssue, session]);

  function home() {
    if (
      session &&
      selectedProject &&
      selectedProject !== "all" &&
      !activeProject
    ) {
      return (
        <Page title="Home">
          <section className="panel document">
            <p role="status">
              선택한 Project를 현재 워크스페이스에서 찾을 수 없습니다.
            </p>
            <a className="text-link" href={link("home")}>
              워크스페이스 전체 보기
            </a>
          </section>
        </Page>
      );
    }
    const entries = activeProject
      ? issues.filter((entry) =>
          board.memberships[activeProject.id]?.includes(entry.id),
        )
      : issues;
    const fullCount =
      !session || !activeProject || membership?.data?.truncated === false;
    const mainStatuses = (["in-progress", "review", "done"] as const).map(
      (status) => ({
        status,
        count: entries.filter((entry) => entry.status === status).length,
      }),
    );
    return (
      <Page
        title="Home"
        actions={
          <label className="scope-picker">
            <span>범위</span>
            <select
              value={activeProject?.id ?? ""}
              onChange={(event) => {
                location.hash = link("home", {
                  project: event.target.value || "all",
                });
              }}
            >
              <option value="">워크스페이스 전체</option>
              {board.projects.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {entry.name}
                </option>
              ))}
            </select>
          </label>
        }
      >
        <div className="home-grid">
          <section className="panel overview" aria-labelledby="overview-title">
            <div className="panel-header">
              <h2 id="overview-title">작업 현황</h2>
              <span className="muted">
                {activeProject?.name ?? "워크스페이스"}
                {fullCount && ` · Issue ${entries.length}건`}
              </span>
            </div>
            <div className="metrics">
              {mainStatuses.map(({ status, count }) => (
                <a
                  key={status}
                  data-status={status}
                  className="metric"
                  href={link("issues", { project: activeProject?.id, status })}
                >
                  <span>{statuses[status]}</span>
                  {fullCount && <strong>{count}</strong>}
                  <ArrowUpRight size={15} aria-hidden="true" />
                </a>
              ))}
            </div>
          </section>
          <section className="panel" aria-labelledby="actions-title">
            <div className="panel-header">
              <h2 id="actions-title">
                {canWrite ? "작업 시작" : "워크스페이스 탐색"}
              </h2>
            </div>
            <div className="quick-actions">
              {!canWrite ? (
                <>
                  <a className="button secondary" href={link("areas")}>
                    Areas <ArrowRight size={17} />
                  </a>
                  <a className="button secondary" href={link("projects")}>
                    Projects <ArrowRight size={17} />
                  </a>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    className="button primary wide"
                    disabled={writeBlocked}
                    onClick={() => setDialog("add-issue")}
                  >
                    <span>기존 Issue 추가</span>
                    <ArrowUpRight size={18} />
                  </button>
                  <button
                    type="button"
                    className="button secondary"
                    disabled={writeBlocked}
                    onClick={() => setDialog("area")}
                  >
                    <span>Area 만들기</span>
                    <Plus size={17} />
                  </button>
                  <button
                    type="button"
                    className="button secondary"
                    disabled={writeBlocked}
                    onClick={() => setDialog("project")}
                  >
                    <span>Project 만들기</span>
                    <Plus size={17} />
                  </button>
                </>
              )}
            </div>
          </section>
        </div>
        <section className="panel resume">
          <div>
            <h2>이어서 작업</h2>
            {resume ? (
              <>
                <p className="resume-title">
                  #{resume.id} {resume.title}
                </p>
                <p className="muted">
                  소유 Area · {areaPath(board, resume.areaId)}
                  {!session &&
                    `　Project · ${
                      issueProjects(board, resume.id)
                        .map((entry) => entry.name)
                        .join(", ") || "미소속"
                    }`}
                </p>
              </>
            ) : (
              <p className="muted">아직 열어본 Issue가 없습니다.</p>
            )}
          </div>
          <a
            className="text-link"
            id="resume-issue"
            href={
              resume
                ? link(`issues/${resume.id}`, { from: current })
                : link("issues")
            }
          >
            {resume ? "Issue 열기" : "Issue 찾기"} <ArrowRight size={16} />
          </a>
        </section>
        <section className="panel">
          <div className="panel-header">
            <h2>현재 범위의 Issue</h2>
            <a
              className="text-link"
              href={link("issues", { project: activeProject?.id })}
            >
              목록 보기 <ArrowRight size={16} />
            </a>
          </div>
          {membershipState()}
          {(!session ||
            !activeProject ||
            (membership?.data &&
              (entries.length > 0 || !membership.data.truncated))) && (
            <IssueList
              board={board}
              entries={entries.slice(0, 5)}
              current={lastIssue}
              from={current}
              projectId={activeProject?.id}
            />
          )}
        </section>
      </Page>
    );
  }

  function areaView() {
    if (area) {
      return (
        <Page
          title={areaPath(board, area.id)}
          back={link("areas")}
          actions={
            canWrite && (
              <button
                type="button"
                className="button secondary"
                disabled={writeBlocked}
                onClick={() => setDialog("area")}
              >
                <Plus size={17} /> 하위 Area 만들기
              </button>
            )
          }
        >
          <section className="panel">
            <div className="panel-header">
              <h2>소유 Issue</h2>
            </div>
            <IssueList
              board={board}
              entries={issues.filter((entry) => entry.areaId === area.id)}
              current={lastIssue}
              from={current}
            />
          </section>
          {board.areas.some((entry) => entry.parentId === area.id) && (
            <section className="panel">
              <div className="panel-header">
                <h2>하위 Area</h2>
              </div>
              <AreaTree board={board} parentId={area.id} />
            </section>
          )}
        </Page>
      );
    }
    return (
      <Page
        title="Areas"
        actions={
          canWrite && (
            <button
              type="button"
              className="button primary"
              disabled={writeBlocked}
              onClick={() => setDialog("area")}
            >
              <Plus size={17} /> Area 만들기
            </button>
          )
        }
      >
        <section className="panel">
          <div className="panel-header">
            <h2>Area 계층</h2>
          </div>
          <AreaTree board={board} />
          {!board.areas.length && (
            <p className="empty">등록된 Area가 없습니다.</p>
          )}
        </section>
      </Page>
    );
  }

  function projectView() {
    if (project) {
      const members = issues.filter((entry) =>
        board.memberships[project.id]?.includes(entry.id),
      );
      return (
        <Page
          title={projectLabel(board.projects, project)}
          back={link("projects")}
          actions={
            canWrite &&
            (!project.status || project.status === "active") && (
              <button
                type="button"
                className="button primary"
                disabled={writeBlocked}
                onClick={() => setDialog("add-issue")}
              >
                <Plus size={17} /> 기존 Issue 추가
              </button>
            )
          }
        >
          <section className="panel">
            <div className="panel-header">
              <h2>소속 Issue</h2>
              {(!session || membership?.data?.truncated === false) && (
                <span className="muted">{members.length}건</span>
              )}
            </div>
            {membershipState()}
            {(!session ||
              (membership?.data &&
                (members.length > 0 || !membership.data.truncated))) && (
              <IssueList
                board={board}
                entries={members}
                current={lastIssue}
                from={current}
                projectId={project.id}
              />
            )}
          </section>
        </Page>
      );
    }
    return (
      <Page
        title="Projects"
        actions={
          canWrite && (
            <button
              type="button"
              className="button primary"
              disabled={writeBlocked}
              onClick={() => setDialog("project")}
            >
              <Plus size={17} /> Project 만들기
            </button>
          )
        }
      >
        <section className="panel list-panel">
          {board.projects.map((entry) => (
            <a
              className="item-link"
              key={entry.id}
              href={link(`projects/${entry.id}`)}
            >
              <Layers3 size={19} />
              <div>
                <b>{projectLabel(board.projects, entry)}</b>
                {!session && (
                  <small>
                    소속 Issue {board.memberships[entry.id]?.length ?? 0}건
                  </small>
                )}
              </div>
              <ArrowRight size={16} />
            </a>
          ))}
          {!board.projects.length && (
            <p className="empty">등록된 Project가 없습니다.</p>
          )}
        </section>
      </Page>
    );
  }

  function issueView() {
    if (route.id && !issue) {
      return (
        <Page title="Issue를 찾을 수 없습니다" back={link("issues")}>
          <p className="empty">
            현재 워크스페이스에서 이 Issue를 조회할 수 없습니다.
          </p>
        </Page>
      );
    }
    if (!issue) {
      function changeFilter(name: string, value: string) {
        const query = new URLSearchParams(route.query);
        if (value) query.set(name, value);
        else query.delete(name);
        location.hash = link("issues", Object.fromEntries(query));
      }

      const entries = issues.filter(
        (entry) =>
          (!projectFilter ||
            board.memberships[projectFilter]?.includes(entry.id)) &&
          (!areaFilter || entry.areaId === areaFilter) &&
          (!statusFilter || entry.status === statusFilter) &&
          (!typeFilter || entry.type === typeFilter) &&
          (!priorityFilter ||
            (entry.priority !== null &&
              String(entry.priority) === priorityFilter)) &&
          (!session ||
            !labelFilter ||
            (entry.recordId &&
              labeledIssues?.data?.issues.includes(entry.recordId))),
      );
      return (
        <Page title="Issues">
          <section className="panel">
            <div className="filters">
              <label>
                Project{" "}
                <select
                  value={projectFilter}
                  onChange={(event) => {
                    changeFilter("project", event.target.value);
                  }}
                >
                  <option value="">전체</option>
                  {board.projects.map((entry) => (
                    <option key={entry.id} value={entry.id}>
                      {projectLabel(board.projects, entry)}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Area{" "}
                <select
                  value={areaFilter}
                  onChange={(event) => {
                    changeFilter("area", event.target.value);
                  }}
                >
                  <option value="">전체</option>
                  {board.areas.map((entry) => (
                    <option key={entry.id} value={entry.id}>
                      {areaPath(board, entry.id)}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                상태{" "}
                <select
                  value={statusFilter}
                  onChange={(event) => {
                    changeFilter("status", event.target.value);
                  }}
                >
                  <option value="">전체</option>
                  {Object.entries(statuses).map(([key, title]) => (
                    <option key={key} value={key}>
                      {title}
                    </option>
                  ))}
                </select>
              </label>
              {session && (
                <>
                  <label>
                    유형{" "}
                    <select
                      value={typeFilter}
                      onChange={(event) =>
                        changeFilter("type", event.target.value)
                      }
                    >
                      <option value="">전체</option>
                      {issueTypes.options.map((type) => (
                        <option key={type} value={type}>
                          {type}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    우선순위{" "}
                    <select
                      value={priorityFilter}
                      onChange={(event) =>
                        changeFilter("priority", event.target.value)
                      }
                    >
                      <option value="">전체</option>
                      {[0, 1, 2, 3].map((priority) => (
                        <option key={priority} value={priority}>
                          P{priority}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    레이블{" "}
                    <select
                      value={labelFilter}
                      onChange={(event) =>
                        changeFilter("label", event.target.value)
                      }
                    >
                      <option value="">전체</option>
                      {session.labels.map((entry) => (
                        <option key={entry.id} value={entry.id}>
                          {entry.name}
                        </option>
                      ))}
                    </select>
                  </label>
                </>
              )}
            </div>
            {membershipState()}
            {session && labelFilter && !labeledIssues?.data && (
              <p
                className="empty"
                role={!activeLabel || labeledIssues?.error ? "alert" : "status"}
              >
                {!activeLabel
                  ? "선택한 레이블을 찾을 수 없습니다."
                  : labeledIssues?.error
                    ? readMessage(labeledIssues.error)
                    : "레이블에 연결된 Issue를 불러오는 중입니다."}
              </p>
            )}
            {(!session || !labelFilter || labeledIssues?.data) &&
              (!session ||
                !activeProject ||
                (membership?.data &&
                  (entries.length > 0 || !membership.data.truncated))) && (
                <IssueList
                  board={board}
                  entries={entries}
                  current={lastIssue}
                  from={current}
                  projectId={projectFilter}
                />
              )}
          </section>
        </Page>
      );
    }
    const related = session
      ? reportList?.data?.items
      : demoArtifacts.filter((entry) => entry.issueId === issue.id);
    const relatedProjects = session
      ? projects.filter(
          (entry) =>
            issueDetail?.data?.projects.includes(entry.id) ||
            (entry.id === projectFilter &&
              board.memberships[entry.id]?.includes(issue.id)),
        )
      : issueProjects(board, issue.id);
    const issueBody = session ? issueDetail?.data?.body : issue.body;
    const contextIssues = projectFilter
      ? issues.filter((entry) =>
          board.memberships[projectFilter]?.includes(entry.id),
        )
      : [];
    return (
      <Page
        title={`#${issue.id} ${issue.title}`}
        back={returnLink(route.query.get("from"), link("issues"))}
        actions={<StatusBadge status={issue.status} />}
      >
        <div className={contextIssues.length ? "detail-grid" : undefined}>
          {!!contextIssues.length && (
            <aside className="panel detail-list">
              <div className="panel-header">
                <h2>Project의 Issue</h2>
              </div>
              {contextIssues.map((entry) => (
                <a
                  className={entry.id === issue.id ? "current" : undefined}
                  key={entry.id}
                  href={link(`issues/${entry.id}`, {
                    project: projectFilter,
                    from:
                      route.query.get("from") ??
                      link("issues", { project: projectFilter }),
                  })}
                >
                  <span className="issue-number">#{entry.id}</span>{" "}
                  {entry.title}
                </a>
              ))}
            </aside>
          )}
          <div>
            <section className="panel document">
              <dl className="record-context">
                <div>
                  <dt>소유 Area</dt>
                  <dd>
                    <a href={link(`areas/${issue.areaId}`)}>
                      {areaPath(board, issue.areaId)}
                    </a>
                  </dd>
                </div>
                <div>
                  <dt>소속 Projects</dt>
                  <dd>
                    {session && !issueDetail?.data && (
                      <span>
                        {issueDetail?.error ? "조회 불가" : "조회 중"}
                      </span>
                    )}
                    {relatedProjects.map((entry) => (
                      <a key={entry.id} href={link(`projects/${entry.id}`)}>
                        {entry.name}
                      </a>
                    ))}
                    {(!session || issueDetail?.data) &&
                      !relatedProjects.length &&
                      "미소속"}
                    {issueDetail?.data?.projectsTruncated && (
                      <span>일부 소속만 표시</span>
                    )}
                  </dd>
                </div>
              </dl>
              {session && !issueDetail?.data ? (
                issueDetail?.error ? (
                  <p role="alert">{readMessage(issueDetail.error)}</p>
                ) : (
                  <p className="muted" role="status">
                    Issue 본문을 불러오는 중입니다.
                  </p>
                )
              ) : issueBody ? (
                <Suspense
                  fallback={<p className="muted">문서를 불러오는 중입니다.</p>}
                >
                  <Markdown body={issueBody} />
                </Suspense>
              ) : (
                <p className="muted">저장된 본문이 없습니다.</p>
              )}
              {issueDetail?.data?.acceptanceCriteria && (
                <>
                  <h2>완료 기준</h2>
                  <Suspense
                    fallback={
                      <p className="muted">완료 기준을 불러오는 중입니다.</p>
                    }
                  >
                    <Markdown body={issueDetail.data.acceptanceCriteria} />
                  </Suspense>
                </>
              )}
            </section>
            <section className="panel list-panel">
              <div className="panel-header">
                <h2>연결된 Artifacts</h2>
              </div>
              {!related ? (
                reportList?.error ? (
                  <p className="empty" role="alert">
                    {readMessage(reportList.error)}
                  </p>
                ) : (
                  <p className="empty" role="status">
                    연결 문서를 불러오는 중입니다.
                  </p>
                )
              ) : related.length ? (
                related.map((entry) => (
                  <a
                    className="item-link"
                    key={entry.id}
                    id={`related-${entry.id}`}
                    href={link(`artifacts/${entry.id}`, {
                      from: current,
                      issue: session ? String(issue.id) : undefined,
                    })}
                  >
                    <FileText size={19} />
                    <div>
                      <b>{entry.title}</b>
                      <small>Markdown</small>
                    </div>
                    <ArrowRight size={16} />
                  </a>
                ))
              ) : (
                <p className="empty">직접 연결된 Artifact가 없습니다.</p>
              )}
            </section>
          </div>
        </div>
      </Page>
    );
  }

  function artifactView() {
    const list = session ? reportList?.data?.items : demoArtifacts;
    const detail = session ? report?.data : artifact;
    const owner = session ? reportIssue?.id : artifact?.issueId;
    if (route.id) {
      const missingScope = session && (!reportIssue || !reportId.success);
      const summary = report?.error ? readMessage(report.error) : null;
      return (
        <Page
          title={detail?.title ?? "Artifact"}
          back={returnLink(
            route.query.get("from"),
            link("artifacts", { issue: owner ? String(owner) : undefined }),
          )}
        >
          <section className="panel document report">
            {detail && owner ? (
              <>
                <p className="report-origin">
                  <FileText size={16} /> Markdown <span>·</span>{" "}
                  <a href={link(`issues/${owner}`)}>Issue #{owner}</a>
                </p>
                <Suspense
                  fallback={<p className="muted">문서를 불러오는 중입니다.</p>}
                >
                  <Markdown body={detail.body} />
                </Suspense>
              </>
            ) : missingScope || !session ? (
              <p role="alert">
                문서를 열 수 없습니다. 연결된 Issue에서 다시 선택해 주세요.
              </p>
            ) : summary ? (
              <>
                <p role="alert">{summary}</p>
                {report?.error === "UNAUTHORIZED" && (
                  <form
                    className="report-scopes"
                    onSubmit={(event) => {
                      event.preventDefault();
                      const form = new FormData(event.currentTarget);
                      const values = form
                        .getAll("scope")
                        .filter(
                          (value): value is string => typeof value === "string",
                        );
                      setReportScopes({ route: current, values });
                    }}
                  >
                    <label htmlFor="report-scopes">추가 조회 범위</label>
                    <select
                      id="report-scopes"
                      name="scope"
                      multiple
                      size={5}
                      required
                      defaultValue={reportScopes?.values}
                      onChange={(event) => {
                        event.target.setCustomValidity(
                          event.target.selectedOptions.length >
                            maxAdditionalScopes
                            ? `범위를 최대 ${maxAdditionalScopes}개까지 선택해 주세요.`
                            : "",
                        );
                      }}
                    >
                      <optgroup label="Areas">
                        {board.areas.map((entry) => (
                          <option key={entry.id} value={`area:${entry.id}`}>
                            {areaPath(board, entry.id)}
                          </option>
                        ))}
                      </optgroup>
                      <optgroup label="Projects">
                        {board.projects.map((entry) => (
                          <option key={entry.id} value={`project:${entry.id}`}>
                            {entry.name}
                          </option>
                        ))}
                      </optgroup>
                      <optgroup label="Issues">
                        {session?.issues
                          .filter(
                            (entry) => entry.recordId !== reportIssue?.recordId,
                          )
                          .map((entry) => (
                            <option
                              key={entry.recordId}
                              value={`issue:${entry.recordId}`}
                            >
                              #{entry.id} {entry.title}
                            </option>
                          ))}
                      </optgroup>
                      {session?.resources.length ? (
                        <optgroup label="Resources">
                          {session.resources.map((entry) => (
                            <option
                              key={entry.id}
                              value={`resource:${entry.id}`}
                            >
                              {entry.name}
                            </option>
                          ))}
                        </optgroup>
                      ) : null}
                    </select>
                    <button className="button secondary" type="submit">
                      선택한 범위로 열기
                    </button>
                  </form>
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
    return (
      <Page
        title="Artifacts"
        actions={
          session && (
            <label className="scope-picker">
              <span>연결된 Issue</span>
              <select
                value={reportIssue?.id ?? ""}
                onChange={(event) => {
                  location.hash = link("artifacts", {
                    issue: event.target.value,
                  });
                }}
              >
                <option value="">Issue 선택</option>
                {issues.map((entry) => (
                  <option key={entry.id} value={entry.id}>
                    #{entry.id} {entry.title}
                  </option>
                ))}
              </select>
            </label>
          )
        }
      >
        <section className="panel list-panel">
          {session && !reportIssue ? (
            <p className="empty">
              Issue를 선택하면 직접 연결된 문서를 볼 수 있습니다.
            </p>
          ) : !list ? (
            reportList?.error ? (
              <p className="empty" role="alert">
                {readMessage(reportList.error)}
              </p>
            ) : (
              <p className="empty" role="status">
                연결 문서를 불러오는 중입니다.
              </p>
            )
          ) : list.length ? (
            list.map((entry) => (
              <a
                className="item-link"
                key={entry.id}
                id={`related-${entry.id}`}
                href={link(`artifacts/${entry.id}`, {
                  from: current,
                  issue: reportIssue ? String(reportIssue.id) : undefined,
                })}
              >
                <FileText size={19} />
                <div>
                  <b>{entry.title}</b>
                  <small>Markdown</small>
                </div>
                <ArrowRight size={16} />
              </a>
            ))
          ) : (
            <p className="empty">선택한 Issue에 직접 연결된 문서가 없습니다.</p>
          )}
        </section>
      </Page>
    );
  }

  const views: Record<View, () => ReactNode> = {
    home,
    areas: areaView,
    projects: projectView,
    issues: issueView,
    artifacts: artifactView,
  };

  return (
    <div className="shell">
      <button
        type="button"
        className="skip"
        onClick={() => {
          document.getElementById("page-title")?.focus();
        }}
      >
        본문으로 바로 가기
      </button>
      <aside className="rail">
        <a className="brand" href={link("home")}>
          <Hexagon size={23} strokeWidth={2.3} />{" "}
          <span>
            Hive <em>Web</em>
          </span>
        </a>
        <nav aria-label="주 탐색">
          {nav.map(({ view, label, icon: Icon }) => (
            <a
              key={view}
              href={link(view)}
              aria-current={route.view === view ? "page" : undefined}
            >
              <Icon size={17} />
              {label}
            </a>
          ))}
        </nav>
      </aside>
      <div className="workspace">
        <header className="topbar">
          <span className="workspace-name">
            <Folder size={16} />{" "}
            <span title={session?.workspaceName}>
              {session?.workspaceName ?? "개발 워크스페이스"}
            </span>
          </span>
          <span className="demo-label">
            <CircleDot size={14} />{" "}
            {session
              ? session.writable
                ? "CLI 연결"
                : "CLI 연결 · 읽기 전용"
              : "합성 데이터"}
          </span>
        </header>
        <main id="main">
          {recovery}
          {notice && (
            <div className="notice" role="status">
              <Check size={16} />
              <span>{notice}</span>
              {noticeLink && (
                <a className="text-link" href={noticeLink}>
                  추가된 Issue 열기
                </a>
              )}
              <button
                type="button"
                onClick={() => setNotice("")}
                aria-label="알림 닫기"
              >
                닫기
              </button>
            </div>
          )}
          {views[route.view]()}
        </main>
      </div>
      {canWrite && dialog && (
        <TaskDialog
          kind={dialog}
          board={board}
          session={session}
          issues={issues}
          selectedProject={
            route.view === "projects"
              ? (project?.id ?? "")
              : (activeProject?.id ?? "")
          }
          selectedArea={route.view === "areas" ? area?.id : undefined}
          onClose={() => setDialog(null)}
          onArea={addArea}
          onProject={addProject}
          onAdd={addExisting}
        />
      )}
    </div>
  );
}
