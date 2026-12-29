import assert from "node:assert/strict";
import test from "node:test";
import { initialBoard, linkTask, taskProjects, tasks } from "../src/model.ts";
import { link, readRoute, returnLink, returnPositions } from "../src/routes.ts";

test("reloading a report keeps focus and scroll only for its Task and filtered list", () => {
  const list = link("tasks", { project: "quarter", status: "todo" });
  const task = link("tasks/42", { from: list });
  const report = link("artifacts/summary", { from: task });
  const row = { id: "row-task-42", scroll: 866 };
  const documentLink = { id: "related-summary", scroll: 350 };
  const positions = new Map([
    [link("home"), { id: "resume-task", scroll: 50 }],
    [list, row],
    [task, documentLink],
  ]);
  const restored = structuredClone(returnPositions(report, positions));
  assert.deepEqual(
    [...restored],
    [
      [task, documentLink],
      [list, row],
    ],
  );
  assert.deepEqual([...returnPositions(task, restored)], [[list, row]]);
  assert.equal(returnPositions(list, restored).size, 0);
});

test("adding an existing Task keeps its owning Area and prior membership", () => {
  const task = tasks.find((entry) => entry.id === 19);
  assert.ok(task);
  const result = linkTask(initialBoard, "quarter", task.id);
  assert.ok(result.ok);
  assert.equal(task.areaId, "reporting");
  assert.deepEqual(
    taskProjects(result.board, task.id).map(({ id }) => id),
    ["quarter", "reports"],
  );
  assert.deepEqual(
    taskProjects(initialBoard, task.id).map(({ id }) => id),
    ["reports"],
  );
});

test("duplicate and unknown member additions leave the board untouched", () => {
  assert.equal(linkTask(initialBoard, "quarter", 42).ok, false);
  assert.equal(linkTask(initialBoard, "missing-project", 19).ok, false);
  assert.equal(linkTask(initialBoard, "quarter", 0).ok, false);
  assert.deepEqual(initialBoard.memberships.quarter, [42, 37, 28, 51, 56, 61]);
});

test("Task and Artifact return links preserve the list's Project and status filters", () => {
  const list = link("tasks", { project: "quarter", status: "in-progress" });
  const task = link("tasks/42", { project: "quarter", from: list });
  const report = link("artifacts/monthly-report", { from: task });
  const taskReturn = returnLink(
    readRoute(report).query.get("from"),
    link("artifacts"),
  );
  const listReturn = returnLink(
    readRoute(taskReturn).query.get("from"),
    link("tasks"),
  );
  const { view, query } = readRoute(listReturn);
  assert.equal(view, "tasks");
  assert.equal(query.get("project"), "quarter");
  assert.equal(query.get("status"), "in-progress");
  assert.equal(returnLink("https://example.org", link("tasks")), link("tasks"));
});
