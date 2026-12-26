---
description: "Choose GitHub issue, pull request, comment and review authoring templates."
---

# GitHub authoring templates

Follow the [repository workflow](../../docs/WORKFLOW.md) for scope, handoffs and review.
Use the same templates in the web UI and when writing through a CLI, API or plugin.

| GitHub surface | Template |
| --- | --- |
| Defect, proposal or investigation | [Bug](../ISSUE_TEMPLATE/bug_report.yml), [Feature](../ISSUE_TEMPLATE/feature_request.yml) or [Investigation](../ISSUE_TEMPLATE/investigation.yml) |
| Other task or question | [General issue](../ISSUE_TEMPLATE/issue.md) |
| Pull request | [PR](../pull_request_template.md) |
| Issue or PR conversation | [Comment](comment.md) |
| PR review | [Review](pull-request-review.md) or [inline comment](pull-request-inline-comment.md) |

For programmatic submissions, read the matching template, supply its required
content and apply its metadata explicitly. Verify the saved type and labels.
Use the native issue type instead of a title prefix. For general work, choose
Task, Refactor, Chore or Docs as appropriate. Use existing area labels when useful.

Remove italic instructions, examples and empty sections before posting.
The comment and review templates use illustrative placeholders and conditionals.
Replace them with the relevant content and leave review decisions to GitHub.

Check only completed items. Explain any gaps and replace inapplicable checks
with a plain bullet giving the reason. Keep private data out of examples and logs.
