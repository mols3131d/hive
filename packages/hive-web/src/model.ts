import { z } from "zod";
import type { Selection } from "./artifact-scope";

const areaSchema = z.object({
  id: z.string(),
  name: z.string(),
  slug: z.string(),
  parentId: z.string().nullable(),
});
const projectSchema = z.object({
  id: z.string(),
  name: z.string(),
  status: z.enum(["active", "completed", "archived"]).optional(),
  slug: z.string().nullable().optional(),
});
const boardSchema = z.object({
  areas: z.array(areaSchema),
  projects: z.array(projectSchema),
  memberships: z.record(z.string(), z.array(z.number())),
});

export type Board = z.infer<typeof boardSchema>;
export type Area = z.infer<typeof areaSchema>;
export type Project = z.infer<typeof projectSchema>;
type NamedRecord = {
  id: string;
  name: string;
  slug?: string | null;
  parentId?: string | null;
};

export function recordLabel(records: NamedRecord[], record: NamedRecord) {
  const duplicate = records.some(
    (entry) =>
      entry.id !== record.id &&
      entry.parentId === record.parentId &&
      entry.name === record.name,
  );
  return duplicate
    ? `${record.name} · ${record.slug ?? record.id}`
    : record.name;
}
export const statuses = {
  backlog: "대기",
  todo: "할 일",
  "in-progress": "진행 중",
  review: "검토 중",
  done: "완료",
  cancelled: "취소",
};
export type Status = keyof typeof statuses;
export type Task = {
  id: number;
  title: string;
  areaId: string;
  status: Status;
  body?: string;
  recordId?: string;
  type?: string;
  priority?: number | null;
};
export type Artifact = {
  id: string;
  scope: Selection;
  title: string;
  body: string;
};

export const tasks: Task[] = [
  {
    id: 42,
    title: "월별 집계 검증",
    areaId: "quality",
    status: "in-progress",
    body: "## 검증 범위\n\n월별 원본 건수와 집계 결과를 비교합니다. 합성 데이터의 시작일과 종료일을 각각 확인합니다.\n\n- 월 경계의 중복 레코드 확인\n- 차이가 있다면 관련 보고서에 근거 기록",
  },
  {
    id: 37,
    title: "Markdown 표시 점검",
    areaId: "docs",
    status: "review",
    body: "저장된 Markdown에서 **강조**와 \x60인라인 코드\x60가 올바르게 보이는지 확인합니다.",
  },
  {
    id: 28,
    title: "ワークスペースの確認",
    areaId: "web",
    status: "done",
    body: "選択したワークスペースと、読み込んだ作業の範囲を確認しました。",
  },
  {
    id: 51,
    title: "일별 누락 건수 확인",
    areaId: "quality",
    status: "in-progress",
    body: "원본의 일별 집계와 비교합니다.",
  },
  {
    id: 56,
    title: "좁은 패널 탐색 검증",
    areaId: "web",
    status: "in-progress",
    body: "목록과 상세 화면을 오가는 경로를 확인합니다.",
  },
  {
    id: 61,
    title: "结果文档检查",
    areaId: "docs",
    status: "review",
    body: "检查报告中的标题、表格和术语。",
  },
  {
    id: 19,
    title: "跨区域项目检查",
    areaId: "reporting",
    status: "todo",
    body: "把现有 Task 加入项目，并确认所属 Area 未变。",
  },
];

export const artifacts: Artifact[] = [
  {
    id: "quality-rules",
    scope: { kind: "area", id: "quality" },
    title: "데이터 품질 기준",
    body: "## 품질 검사 순서\n\n1. 집계 기간을 확인합니다.\n2. 원본의 일별 건수와 대조합니다.\n3. 누락된 날짜를 기록합니다.",
  },
  {
    id: "quarter-scope",
    scope: { kind: "project", id: "quarter" },
    title: "분기별 개선 범위",
    body: "## 이번 분기 목표\n\n월별 집계를 검증하고, 여러 언어로 작성한 보고서를 검토합니다.",
  },
  {
    id: "monthly-plan",
    scope: { kind: "task", id: "42" },
    title: "월별 검증 계획",
    body: "## 비교 기준\n\n같은 시간대를 기준으로 **원본과 집계 건수**를 비교합니다.\n\n- 누락 날짜 확인\n- 일별 중복 확인",
  },
  {
    id: "workspace-check",
    scope: { kind: "task", id: "28" },
    title: "ワークスペースの確認結果",
    body: "## 検証結果\n\n正しいワークスペースで作業を再開できました。",
  },
  {
    id: "monthly-report",
    scope: { kind: "task", id: "42" },
    title: "집계 검증 보고서",
    body: [
      "## 월별 비교 결과",
      "",
      "3월 경계 레코드를 **“완료”**로 변경했습니다. 검토는 1~3일, 5~7일 단위로 구분합니다.",
      "",
      "| 기간 | 원본 | 집계 |",
      "| --- | ---: | ---: |",
      "| 3월 | 1,280 | 1,280 |",
      "| 4월 | 1,317 | 1,317 |",
      "",
      "### 언어별 확인",
      "",
      "- 日本語では、この作業は**「完了」**です。",
      "- 这是**「示例」**。",
      "- ~~재집계 요청~~은 보류했습니다.",
      "",
      "```text",
      "group: month",
      "counts_match: true",
      "```",
    ].join("\n"),
  },
  {
    id: "markdown-check",
    scope: { kind: "task", id: "37" },
    title: "Markdown 표시 검증 노트",
    body: "## 표시 확인\n\n한국어, 日本語, 中文이 같은 문서에 포함됩니다.\n\n- **“완료”**로 바뀐 상태\n- 영문 1~3일 범위와 ~~취소~~",
  },
  {
    id: "rendering-examples",
    scope: { kind: "task", id: "37" },
    title: "코드·흐름도·수식 예시",
    body: [
      "## 코드 강조",
      "",
      "합성 집계 데이터를 기준으로 검증률을 계산합니다.",
      "",
      "```typescript",
      "const verified = 96;",
      "const total = 120;",
      "const coverage = verified / total;",
      "```",
      "",
      "## 검증 흐름",
      "",
      "```mermaid",
      "flowchart TD",
      '  Source["원본 읽기"] --> Compare["集計を比較"]',
      '  Compare --> Record["保存结果"]',
      "```",
      "",
      "## 검증률",
      "",
      "$$",
      "\\mathrm{coverage} = \\frac{96}{120} \\times 100\\% = 80\\%",
      "$$",
    ].join("\n"),
  },
];

export const initialBoard: Board = {
  areas: [
    { id: "data", name: "데이터", slug: "data", parentId: null },
    { id: "quality", name: "품질", slug: "quality", parentId: "data" },
    { id: "reporting", name: "보고", slug: "reporting", parentId: "data" },
    { id: "web", name: "웹", slug: "web", parentId: null },
    { id: "docs", name: "문서", slug: "docs", parentId: "web" },
  ],
  projects: [
    { id: "quarter", name: "분기별 개선" },
    { id: "reports", name: "보고서 정리" },
  ],
  memberships: { quarter: [42, 37, 28, 51, 56, 61], reports: [19, 37] },
};

export function areaPath(board: Board, id: string) {
  const segments: string[] = [];
  const seen = new Set<string>();
  let area = board.areas.find((entry) => entry.id === id);
  while (area && !seen.has(area.id)) {
    seen.add(area.id);
    segments.unshift(recordLabel(board.areas, area));
    const parentId = area.parentId;
    area = board.areas.find((entry) => entry.id === parentId);
  }
  return segments.join(" / ") || "Area 미확인";
}

export function taskProjects(board: Board, taskId: number) {
  return board.projects.filter((project) =>
    board.memberships[project.id]?.includes(taskId),
  );
}

export function linkTask(board: Board, projectId: string, taskId: number) {
  const members = board.memberships[projectId];
  if (
    !board.projects.some((project) => project.id === projectId) ||
    !tasks.some((task) => task.id === taskId)
  ) {
    return {
      ok: false as const,
      message: "Project 또는 Task를 다시 선택해 주세요.",
    };
  }
  if (members?.includes(taskId)) {
    return {
      ok: false as const,
      message: "이미 이 Project에 포함된 Task입니다.",
    };
  }
  return {
    ok: true as const,
    board: {
      ...board,
      memberships: {
        ...board.memberships,
        [projectId]: [...(members ?? []), taskId],
      },
    },
  };
}

const storageKey = "hive-web-prototype.board.v1";

export function readBoard(): Board {
  try {
    const stored = localStorage.getItem(storageKey);
    if (stored) {
      const result = boardSchema.safeParse(JSON.parse(stored));
      if (result.success) return result.data;
    }
  } catch {
    // The prototype remains usable when the host does not expose storage.
  }
  return initialBoard;
}

export function saveBoard(board: Board) {
  try {
    localStorage.setItem(storageKey, JSON.stringify(board));
    return true;
  } catch {
    return false;
  }
}

export function readLastTask() {
  try {
    const stored = localStorage.getItem("hive-web-prototype.last-issue");
    if (stored !== null)
      return tasks.some((task) => task.id === Number(stored))
        ? Number(stored)
        : null;
  } catch {
    // Use the seeded resume example when the host does not expose storage.
  }
  return 42;
}

export function rememberTask(id: number) {
  try {
    localStorage.setItem("hive-web-prototype.last-issue", String(id));
  } catch {
    // Resume still works within the current browser session.
  }
}
