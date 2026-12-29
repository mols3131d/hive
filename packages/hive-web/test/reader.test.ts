import assert from "node:assert/strict";
import test from "node:test";
import {
  artifactSelection,
  documentExtras,
  taskByNumber,
} from "../src/artifact-scope.ts";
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

test("open a workspace Task by its exact number, without partial matches", () => {
  const tasks = [{ id: 42 }, { id: 420 }];
  for (const query of ["#42", "42", " 42 "])
    assert.equal(taskByNumber(tasks, query), tasks[0]);
  for (const query of ["", "#", "#4", "42e0", "42.0", "#42abc", "042", "-42"])
    assert.equal(taskByNumber(tasks, query), undefined);
});
