import { X } from "lucide-react";
import {
  type FormEvent,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { readMessage, useLiveRead } from "./live";
import { type HiveSession, membersSchema } from "./live-contract";
import { areaPath, type Board, type Issue, projectLabel } from "./model";

export type DialogKind = "area" | "project" | "add-issue";

type SubmitResult = string | undefined | Promise<string | undefined>;

type DialogProps = {
  kind: DialogKind;
  board: Board;
  session: HiveSession | null;
  issues: Issue[];
  selectedProject: string;
  selectedArea?: string;
  onClose: () => void;
  onArea: (name: string, slug: string, parentId: string | null) => SubmitResult;
  onProject: (name: string) => SubmitResult;
  onAdd: (projectId: string, issueId: number) => SubmitResult;
};

function Modal({
  heading,
  children,
  onClose,
}: {
  heading: string;
  children: ReactNode;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const labelledBy = useId();
  useEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-labelledby={labelledBy}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      <div className="dialog-heading">
        <h2 id={labelledBy}>{heading}</h2>
        <button
          className="icon-button"
          type="button"
          aria-label="닫기"
          onClick={onClose}
        >
          <X size={20} />
        </button>
      </div>
      {children}
    </dialog>
  );
}

export function TaskDialog({
  kind,
  board,
  session,
  issues,
  selectedProject,
  selectedArea,
  onClose,
  onArea,
  onProject,
  onAdd,
}: DialogProps) {
  const [error, setError] = useState("");
  const projects = board.projects.filter(
    (entry) => !entry.status || entry.status === "active",
  );
  const [project, setProject] = useState(() =>
    projects.some((entry) => entry.id === selectedProject)
      ? selectedProject
      : "",
  );
  const [area, setArea] = useState("");
  const [candidate, setCandidate] = useState("");
  const [filter, setFilter] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const submitLock = useRef(false);
  const projectId = projects.find((entry) => entry.id === project)?.id;
  const membership = useLiveRead(
    session,
    kind === "add-issue" && projectId ? `project/${projectId}` : null,
    membersSchema,
  );
  const members = board.memberships[project] ?? [];
  const searching = filter.trim().toLocaleLowerCase();
  const options = issues.filter(
    (issue) =>
      (session
        ? membership?.data &&
          issue.recordId &&
          !membership.data.issues.includes(issue.recordId)
        : !members.includes(issue.id)) &&
      (!area || issue.areaId === area) &&
      (!searching ||
        `#${issue.id} ${issue.title}`.toLocaleLowerCase().includes(searching)),
  );
  const selected = options.find((issue) => String(issue.id) === candidate);
  const heading =
    kind === "area"
      ? "Area 만들기"
      : kind === "project"
        ? "Project 만들기"
        : "기존 Issue 추가";

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submitLock.current) return;
    submitLock.current = true;
    setSubmitting(true);
    setError("");
    const data = new FormData(event.currentTarget);
    const name = String(data.get("name") ?? "").trim();
    try {
      const failure = await (kind === "area"
        ? onArea(
            name,
            String(data.get("slug") ?? "").trim(),
            String(data.get("parent") ?? "") || null,
          )
        : kind === "project"
          ? onProject(name)
          : project && selected
            ? onAdd(project, selected.id)
            : "대상 Project와 Issue를 선택해 주세요.");
      if (failure) setError(failure);
    } finally {
      submitLock.current = false;
      setSubmitting(false);
    }
  }

  return (
    <Modal heading={heading} onClose={onClose}>
      <form
        onSubmit={submit}
        onKeyDown={(event) => {
          if (event.key === "Enter" && event.nativeEvent.isComposing)
            event.preventDefault();
        }}
      >
        {kind === "add-issue" ? (
          <>
            <label>
              대상 Project
              <select
                value={project}
                required
                onChange={(event) => {
                  setProject(event.target.value);
                  setCandidate("");
                }}
              >
                <option value="">Project 선택</option>
                {projects.map((entry) => (
                  <option key={entry.id} value={entry.id}>
                    {projectLabel(board.projects, entry)}
                  </option>
                ))}
              </select>
            </label>
            {project && (
              <>
                <label>
                  소유 Area
                  <select
                    value={area}
                    onChange={(event) => {
                      setArea(event.target.value);
                      setCandidate("");
                    }}
                  >
                    <option value="">모든 Area</option>
                    {board.areas.map((entry) => (
                      <option key={entry.id} value={entry.id}>
                        {areaPath(board, entry.id)}
                      </option>
                    ))}
                  </select>
                </label>
                <label>
                  기존 Issue 찾기
                  <input
                    type="search"
                    placeholder="예: #19 또는 집계"
                    value={filter}
                    onChange={(event) => {
                      setFilter(event.target.value);
                      setCandidate("");
                    }}
                  />
                </label>
                <fieldset className="picker">
                  <legend>Issue 선택</legend>
                  {session && !membership?.data ? (
                    <p
                      className="empty"
                      role={membership?.error ? "alert" : "status"}
                    >
                      {membership?.error
                        ? readMessage(membership.error)
                        : "소속 Issue를 불러오는 중입니다."}
                    </p>
                  ) : options.length ? (
                    options.map((issue) => (
                      <label className="pick-row" key={issue.id}>
                        <input
                          type="radio"
                          name="issue"
                          value={issue.id}
                          checked={String(issue.id) === candidate}
                          onChange={(event) => setCandidate(event.target.value)}
                        />
                        <span>
                          <b>
                            #{issue.id} {issue.title}
                          </b>
                          <small>
                            소유 Area · {areaPath(board, issue.areaId)}
                          </small>
                        </span>
                      </label>
                    ))
                  ) : (
                    <p className="muted">
                      이 조건에서 추가할 수 있는 Issue가 없습니다.
                    </p>
                  )}
                </fieldset>
                {selected && (
                  <p className="muted">
                    추가 후에도 소유 Area는 {areaPath(board, selected.areaId)}로
                    유지됩니다.
                  </p>
                )}
              </>
            )}
          </>
        ) : (
          <>
            <label>
              이름
              <input
                name="name"
                required
                maxLength={100}
                placeholder={
                  kind === "area" ? "예: 품질 검증" : "예: 분기별 개선"
                }
              />
            </label>
            {kind === "area" && (
              <>
                <label>
                  슬러그
                  <input
                    name="slug"
                    required
                    maxLength={64}
                    pattern="[a-z0-9]+(?:-[a-z0-9]+)*"
                    placeholder="예: quality-review"
                  />
                </label>
                <label>
                  상위 Area
                  <select name="parent" defaultValue={selectedArea ?? ""}>
                    <option value="">최상위 Area</option>
                    {board.areas.map((entry) => (
                      <option key={entry.id} value={entry.id}>
                        {areaPath(board, entry.id)}
                      </option>
                    ))}
                  </select>
                </label>
              </>
            )}
          </>
        )}
        {error && (
          <p role="alert" className="form-error">
            {error}
          </p>
        )}
        <div className="dialog-actions">
          <button type="button" className="button secondary" onClick={onClose}>
            취소
          </button>
          <button
            type="submit"
            disabled={
              submitting || (kind === "add-issue" && (!project || !selected))
            }
            className="button primary"
          >
            {submitting
              ? "저장 중"
              : kind === "add-issue"
                ? "Project에 추가"
                : "만들기"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
