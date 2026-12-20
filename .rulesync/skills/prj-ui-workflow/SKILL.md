---
name: prj-ui-workflow
description: "Use when planning, implementing or reviewing a Hive Web user flow in packages/hive-web with Impeccable. Skip CLI-only work and changes that do not affect the UI."
---

# Hive Web UI workflow

Work in `packages/hive-web/`. Read `PRODUCT.md` and any existing `DESIGN.md`.
Use the native `impeccable` skill. For setup or context resolution, follow
`docs/DEVELOPMENT.md` under “Hive Web design” from the repository root.

## Shape

Identify the user's task, starting state and observable outcome. For a new
or unsettled flow, use `impeccable shape` and stop for confirmation. Reuse
an agreed plan for implementation. Skip planning for a scoped refinement.

## Build

Implement the smallest working flow with Impeccable. Use Operate for task
controls and Read for documents. Keep the selected scope visible across
both. Use synthetic records for previews and tests.

## Verify

- After UI edits, run `npm run design:check -w hive-web` from the repository
  root. An empty scan alone does not verify a screen.
- Exercise the changed flow in a browser, including keyboard navigation and
  a relevant failure state. For proposal decisions, verify the target and
  revision before approval and the receipt afterward. Check that decline,
  stale proposals and scope mismatches leave data unchanged.
- Fix findings within scope and repeat affected checks. Report what ran,
  what passed and any unverified behavior.

For review-only requests, report findings without editing. On a working
screen, use `impeccable critique` for UX or `impeccable audit` for technical
review. If no screen runs yet, limit conclusions to the plan or source.
