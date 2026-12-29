import type { TaskWorkflow } from "./live-contract";

export const scopeLabels = {
  task: "Task",
  area: "Area",
  project: "Project",
  resource: "Resource",
};

export type ScopeKind = keyof typeof scopeLabels;
export type Selection = { kind: ScopeKind; id: string };

// A link identifies a single starting scope. Extra permissions are never
// inferred from a URL or carried across document reads.
export function artifactSelection(
  query: URLSearchParams,
): Selection | undefined {
  let result: Selection | undefined;
  for (const [kind, id] of query) {
    if (!isScopeKind(kind)) continue;
    if (result || !id) return;
    result = { kind, id };
  }
  return result;
}

function isScopeKind(value: string): value is ScopeKind {
  return Object.hasOwn(scopeLabels, value);
}

export function documentExtras<T extends { id: string }>(
  items: T[] | undefined,
  documents: TaskWorkflow["documents"] | undefined,
) {
  if (!items || documents === undefined) return;
  const bound = new Set(
    documents?.flatMap((doc) =>
      doc.state === "bound" && doc.artifactId ? [doc.artifactId] : [],
    ),
  );
  return items.filter((item) => !bound.has(item.id));
}

export function taskByNumber<T extends { id: number }>(
  tasks: T[],
  query: string,
) {
  const number = /^#?0*([1-9][0-9]*)$/.exec(query.trim())?.[1];
  return tasks.find((task) => String(task.id) === number);
}
