import assert from "node:assert/strict";
import test from "node:test";
import {
  artifactSelection,
  documentExtras,
  taskByNumber,
} from "../src/artifact-scope.ts";
import { areaPath, recordLabel } from "../src/model.ts";
import { link, readRoute } from "../src/routes.ts";

test("a scoped Artifact link returns to its original selection, including non-Task records", () => {
  for (const kind of ["area", "project", "resource", "task"]) {
    const from = link("artifacts", { [kind]: "42" });
    const { query } = readRoute(
      link("artifacts/readme", { from, [kind]: "42" }),
    );
    assert.deepEqual(artifactSelection(query), { kind, id: "42" });
    assert.equal(query.get("from"), from);
  }
});

test("ambiguous or empty selections never fall through to a different scope", () => {
  for (const query of [
    "task=42&area=data",
    "project=a&project=b",
    "area=&resource=r",
    "task=",
    "from=foo",
  ]) {
    assert.equal(artifactSelection(new URLSearchParams(query)), undefined);
  }
});

test("only a bound document removes its own ID from the list of other links", () => {
  const reports = [
    { id: "a", title: "plan.md" },
    { id: "b", title: "plan.md" },
  ];
  assert.deepEqual(
    documentExtras(reports, [
      { state: "bound", name: "plan.md", artifactId: "a", revision: "r1" },
      { state: "restricted", name: "other.md" },
    ]),
    [reports[1]],
  );
  assert.deepEqual(documentExtras(reports, null), reports);
});

test("a fast report list waits for Task bindings before exposing document links", () => {
  const list = [{ id: "linked" }, { id: "extra" }];
  const bound = [
    {
      state: "bound" as const,
      artifactId: "linked",
      name: "plan.md",
      revision: "r1",
    },
  ];
  assert.equal(documentExtras(list, undefined), undefined);
  assert.equal(documentExtras(undefined, bound), undefined);
  assert.deepEqual(documentExtras(list, bound), [list[1]]);
  assert.deepEqual(documentExtras(list, null), list);
});

test("equal names keep distinct paths and scope labels", () => {
  const board = {
    projects: [],
    memberships: {},
    areas: [
      { id: "1", parentId: null, name: "Review", slug: "one" },
      { id: "2", parentId: null, name: "Review", slug: "two" },
      { id: "3", parentId: "1", name: "Reports", slug: "reports" },
      { id: "4", parentId: "2", name: "Reports", slug: "reports" },
    ],
  };
  assert.equal(areaPath(board, "3"), "Review · one / Reports");
  assert.equal(areaPath(board, "4"), "Review · two / Reports");
  const resources = [
    { id: "a", name: "Same" },
    { id: "b", name: "Same" },
  ];
  assert.equal(recordLabel(resources, resources[0]), "Same · a");
  assert.equal(recordLabel(resources, resources[1]), "Same · b");
});

test("open a workspace Task by its exact number, without partial matches", () => {
  const tasks = [{ id: 42 }, { id: 420 }];
  for (const query of ["#42", "42", " 42 ", "#042", "0042"])
    assert.equal(taskByNumber(tasks, query), tasks[0]);
  for (const query of [
    "",
    "#",
    "#4",
    "42e0",
    "42.0",
    "#42abc",
    "#0",
    "00",
    "-42",
  ])
    assert.equal(taskByNumber(tasks, query), undefined);
});
