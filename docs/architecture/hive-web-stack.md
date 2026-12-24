---
description: "Use when choosing Hive Web dependencies or verifying browser support, CLI parity and CJK Markdown rendering."
---

# Hive Web technology stack

Build one React web app for **standalone browsers and browsers embedded in
IDEs and ADEs**. Both are primary targets. A developer should be able to
open the same app in either environment and complete the same authorized
[Hive tasks](../../packages/hive-web/PRODUCT.md) without a plugin.

**Status** — This is the planned frontend stack. The
[web package](../../packages/hive-web/package.json) currently provides
Impeccable tooling. Browser support still needs verification.

## How to choose dependencies

Prioritize the browser experience, accessibility and the ability to complete
CLI workflows. Use native plugin compatibility only to break a tie between
otherwise equivalent choices. Defer host SDKs, adapters and native plugin
surfaces until a specific integration needs them.

### Foundation

| Choice                                                                          | Responsibility in Hive Web                                                                                                                                                                 |
| ------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| React 19, TypeScript and Vite                                                   | Build the browser UI and ship one set of static assets for both targets.                                                                                                                   |
| Tailwind CSS v4 and CSS custom properties                                       | Define shared color, spacing and type tokens. Use [container queries](https://tailwindcss.com/docs/responsive-design#container-queries) to adapt to the space available inside each panel. |
| [Base UI](https://base-ui.com/react/overview/quick-start), shadcn/ui and Lucide | Start with unstyled interaction primitives. Bring in individual components and icons as needed, and style them for Hive.                                                                   |
| TanStack Router                                                                 | Keep navigable selections and shareable filters in the URL so reload and browser history work. Keep private document bodies and credentials out of URLs.                                   |
| TanStack Query and Zod                                                          | Validate Hive responses at the application boundary. Scope cached reads to the workspace and access context, then refresh affected records after writes.                                   |
| React state                                                                     | Keep transient input, focus and disclosure state close to the owning component.                                                                                                            |
| Streamdown and `@streamdown/cjk`                                                | Render saved Markdown in Issues and Artifacts with consistent CJK parsing.                                                                                                                 |
| Vitest and Playwright                                                           | Test parsing and data handling in isolation, then exercise complete workflows in the browser.                                                                                              |
| [Impeccable](../DEVELOPMENT.md#hive-web-design)                                 | Use the native workflow to design and review screens against the product brief.                                                                                                            |

### Add when a feature needs it

| Need                                                                                      | Choice                                                                          |
| ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| Complex sorting, filtering or selection in Issue lists                                    | TanStack Table                                                                  |
| Shared client state that outlives a component and belongs outside the URL and query cache | Zustand                                                                         |
| Markdown source editing with a separate preview                                           | CodeMirror 6                                                                    |
| Syntax highlighting in Markdown                                                           | Shiki via [`@streamdown/code`](https://streamdown.ai/docs/plugins/code)         |
| Diagrams in Markdown                                                                      | Mermaid via [`@streamdown/mermaid`](https://streamdown.ai/docs/plugins/mermaid) |
| Equations in Markdown                                                                     | KaTeX via [`@streamdown/math`](https://streamdown.ai/docs/plugins/math)         |
| Transitions that help users follow changes in the UI                                      | Motion, with reduced-motion support                                             |

## Where Hive operations run

Keep workspace selection, permissions, approvals and revision checks in Hive.
The browser requests named operations and displays their confirmed outcomes.
It must never connect directly to Dolt or accept arbitrary shell commands.
The [MVP design](hive-web-mvp.md#connecting-to-hive) proposes a local
launcher for the first integration experiment. The transport remains open.
Preserve the independent [Rust CLI](../DEVELOPMENT.md#packages) and the
existing [workspace contract](dolt-workspace-contract.md).

For example, adding an Issue to a Project should refresh Project membership
and leave the owning Area unchanged. A rejected or stale request must leave
the workspace unchanged. If the outcome is uncertain, check the recorded
result before offering a retry.

## Markdown and CJK

Use Streamdown in [static mode](https://streamdown.ai/docs/usage) with
`parseIncompleteMarkdown={false}` for saved records. Preserve the Markdown
source for editing and review. Streaming mode is available if a future view
receives incremental content.

The [CJK plugin](https://streamdown.ai/docs/plugins/cjk) also works with
react-markdown. Streamdown offers a common component for saved and incremental
content at a higher bundle cost. Load the viewer when a document is opened
and measure the production build before adding optional renderers.

Use the official Streamdown plugins for code highlighting, diagrams, equations
and CJK parsing. Let the code plugin load Shiki languages on demand. Load the
diagram plugin only for documents with a `mermaid` fence. Render diagrams with
`securityLevel: "strict"` and HTML labels disabled. Show the source if a diagram
fails to render. Use KaTeX styles with the math plugin and keep the default
double-dollar delimiters so amounts written with a single dollar stay literal.

- Configure `createCjkPlugin({ singleTilde: false })` so ranges such as
  `1~3일, 5~7일` remain literal and `~~취소~~` still renders as a deletion.
- Check emphasis next to punctuation and particles with `**“완료”**로 변경`,
  `**「完了」**です` and `这是**「示例」**。`. Use explicit Markdown links when a
  Korean suffix directly follows a URL. Autolinking can include the suffix.
- Choose font fallbacks and wrapping rules by language. Allow long identifiers
  to wrap, and contain horizontal scrolling within wide tables and code blocks.
- Treat documents as untrusted. Disable raw HTML interpretation, retain
  sanitization, block automatic external image requests and validate link
  destinations before opening them. Review [Streamdown's defaults](https://streamdown.ai/docs/security)
  when changing plugins.

## What to verify

Use the [synthetic workflow](hive-web-mvp.md#verification-plan) in a standalone
browser and in actual IDE and ADE browsers. Record the hosts and versions tested.
A narrow Playwright viewport covers layout only.

1. Reload and navigate back. Check selection, keyboard focus and access to
   actions at both full and narrow widths, including when pop-ups are blocked.
2. Enter Korean, Japanese and Chinese Area names. Pressing Enter to confirm
   an IME composition must leave the form open. Save each name with a distinct
   lowercase ASCII slug, then reopen the Area and compare the name with the
   original input. Check the rendered Markdown examples above.
3. Switch workspaces or change access while a read is pending. Verify that
   late responses and cached records from the old context stay hidden.
