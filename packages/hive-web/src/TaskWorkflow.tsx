import { ArrowRight, File, FileLock2, FileText } from "lucide-react";
import type { TaskWorkflow } from "./live-contract";
import "./TaskWorkflow.css";

type DocumentEntry =
  | NonNullable<TaskWorkflow["documents"]>[number]
  | { name: string; state: "unavailable" };
type DocumentLink = (id: string) => string;

const hostLabels = {
  loaded: "호스트에서 불러옴",
  missing: "호스트에 없음",
  conflict: "지침 충돌",
  "version-mismatch": "버전 불일치",
};

function DocumentRow({
  entry,
  onDocument,
}: {
  entry: DocumentEntry;
  onDocument: DocumentLink;
}) {
  if (entry.state === "bound") {
    return (
      <a
        className="workflow-row"
        id={`document-${entry.artifactId}`}
        href={onDocument(entry.artifactId)}
        title={`리비전 ${entry.revision}`}
      >
        <FileText size={16} aria-hidden="true" />
        <bdi>{entry.name}</bdi>
        <ArrowRight size={16} aria-hidden="true" />
      </a>
    );
  }

  const restricted = entry.state === "restricted";
  const Icon = restricted ? FileLock2 : File;
  return (
    <div className="workflow-row">
      <Icon size={16} aria-hidden="true" />
      <bdi>{entry.name}</bdi>
      {entry.state !== "unavailable" && (
        <small>{restricted ? "접근 제한" : "미작성"}</small>
      )}
    </div>
  );
}

export function WorkflowPanel({
  workflow,
  onDocument,
}: {
  workflow: TaskWorkflow | null;
  onDocument: DocumentLink;
}) {
  if (!workflow) {
    return <p className="task-workflow muted">Task 스키마 미지정</p>;
  }

  const { schema, documents, disabledSkills, hostSkills } = workflow;
  const entries: DocumentEntry[] =
    documents ??
    schema.artifacts.map((name) => ({ name, state: "unavailable" }));
  const disabled = new Set(disabledSkills);
  const host = new Map(hostSkills.map(({ name, status }) => [name, status]));
  const schemaDisabled = disabled.has(schema.name);
  return (
    <section className="task-workflow">
      <header>
        <h2>Task 스키마</h2>
        <bdi>{schema.name}</bdi>
        <small data-warning={schemaDisabled}>
          {schemaDisabled ? "로컬에서 비활성화" : "로컬에서 활성화"}
        </small>
      </header>
      <div className="workflow-groups">
        <div>
          <h3>Markdown 문서</h3>
          {!documents && (
            <p className="muted">
              저장소 스키마 3에서는 문서 연결을 지원하지 않습니다.
            </p>
          )}
          <ul>
            {entries.map((entry) => (
              <li key={entry.name}>
                <DocumentRow entry={entry} onDocument={onDocument} />
              </li>
            ))}
          </ul>
        </div>
        <div>
          <h3>Task Skills</h3>
          <ol>
            {schema.skills.map((name) => {
              const status = host.get(name);
              return (
                <li key={name}>
                  <div className="workflow-row">
                    <bdi>{name}</bdi>
                    <div className="workflow-status">
                      {disabled.has(name) && (
                        <small data-warning="true">로컬에서 비활성화</small>
                      )}
                      <small data-warning={status && status !== "loaded"}>
                        {status ? hostLabels[status] : "호스트 보고 없음"}
                      </small>
                    </div>
                  </div>
                </li>
              );
            })}
          </ol>
        </div>
      </div>
    </section>
  );
}
