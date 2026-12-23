import assert from "node:assert/strict";
import test from "node:test";
import {
  initialBoard,
  issueProjects,
  issues,
  linkIssue,
} from "../src/model.ts";
import { link, readRoute, returnLink, returnPositions } from "../src/routes.ts";

test("reloading a report keeps focus and scroll only for its Issue and filtered list", () => {
  const list = link("issues", { project: "quarter", status: "todo" });
  const issue = link("issues/42", { from: list });
  const report = link("artifacts/summary", { from: issue });
  const row = { id: "row-issue-42", scroll: 866 };
  const documentLink = { id: "related-summary", scroll: 350 };
  const positions = new Map([
    [link("home"), { id: "resume-issue", scroll: 50 }],
    [list, row],
    [issue, documentLink],
  ]);
  const restored = structuredClone(returnPositions(report, positions));
  assert.deepEqual(
    [...restored],
    [
      [issue, documentLink],
      [list, row],
    ],
  );
  assert.deepEqual([...returnPositions(issue, restored)], [[list, row]]);
  assert.equal(returnPositions(list, restored).size, 0);
});

test("adding an existing Issue keeps its owning Area and prior membership", () => {
  const issue = issues.find((entry) => entry.id === 19);
  assert.ok(issue);
  const result = linkIssue(initialBoard, "quarter", issue.id);
  assert.ok(result.ok);
  assert.equal(issue.areaId, "reporting");
  assert.deepEqual(
    issueProjects(result.board, issue.id).map(({ id }) => id),
    ["quarter", "reports"],
  );
  assert.deepEqual(
    issueProjects(initialBoard, issue.id).map(({ id }) => id),
    ["reports"],
  );
});

test("duplicate and unknown member additions leave the board untouched", () => {
  assert.equal(linkIssue(initialBoard, "quarter", 42).ok, false);
  assert.equal(linkIssue(initialBoard, "missing-project", 19).ok, false);
  assert.equal(linkIssue(initialBoard, "quarter", 0).ok, false);
  assert.deepEqual(initialBoard.memberships.quarter, [42, 37, 28, 51, 56, 61]);
});

test("Issue and Artifact return links preserve the list's Project and status filters", () => {
  const list = link("issues", { project: "quarter", status: "in-progress" });
  const issue = link("issues/42", { project: "quarter", from: list });
  const report = link("artifacts/monthly-report", { from: issue });
  const issueReturn = returnLink(
    readRoute(report).query.get("from"),
    link("artifacts"),
  );
  const listReturn = returnLink(
    readRoute(issueReturn).query.get("from"),
    link("issues"),
  );
  const { view, query } = readRoute(listReturn);
  assert.equal(view, "issues");
  assert.equal(query.get("project"), "quarter");
  assert.equal(query.get("status"), "in-progress");
  assert.equal(
    returnLink("https://example.org", link("issues")),
    link("issues"),
  );
});
