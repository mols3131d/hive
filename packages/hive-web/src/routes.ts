export type View = "home" | "areas" | "projects" | "issues" | "artifacts";

export function link(
  path: View | `${View}/${string}`,
  params: Record<string, string | undefined> = {},
) {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value) query.set(key, value);
  }
  return `#/${path}${query.size ? `?${query}` : ""}`;
}

export function readRoute(hash: string) {
  const [path, query] = hash.slice(1).split("?", 2);
  const [, screen, id, extra] = path.split("/");
  const view: View =
    screen === "areas" ||
    screen === "projects" ||
    screen === "issues" ||
    screen === "artifacts"
      ? screen
      : "home";
  return {
    view,
    id: extra ? undefined : id,
    query: new URLSearchParams(query),
  };
}

export function returnLink(candidate: string | null, fallback: string) {
  return candidate &&
    /^#\/(?:home|areas|projects|issues|artifacts)(?:[/?]|$)/.test(candidate)
    ? candidate
    : fallback;
}

export type Position = { scroll: number; id: string };

// Keep only the return path (Artifact → Issue → list) in this history entry.
export function returnPositions(
  hash: string,
  positions: Map<string, Position>,
) {
  const saved = new Map<string, Position>();
  for (let depth = 0; depth < 2; depth++) {
    const from = returnLink(readRoute(hash).query.get("from"), "");
    if (!from) break;
    const position = positions.get(from);
    if (position?.id) saved.set(from, position);
    hash = from;
  }
  return saved;
}
