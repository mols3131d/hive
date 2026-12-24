---
description: project-owned scripts
---

# Scripts

This directory contains project-owned executable helpers only when a native CLI or short [mise task](../mise.toml) is insufficient.

| Need                                                             | Read or run                                                                                                         |
| ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Generate or check a local documentation index                    | [Index generator](generate-docs-index.ts); `npm run docs:index` or `npm run docs:index:check`                       |
| Find document metadata and index ownership                       | [Document indexing](../docs/DEVELOPMENT.md#frontmatter-and-indexing)                                                |
| Modify a script or introduce new automation                      | [Script maintenance](../docs/DEVELOPMENT.md#development-practices)                                                  |
| Verify the index generator's behavior                            | [Generator tests](../tests/scripts/generate-docs-index.test.ts); `npm run test:docs`                                |
| Run a named WSL2 QA fixture with installed Hive                  | [QA runner](../tools/hive-qa/hive-wsl-qa.ts) and [WSL2 commands](../docs/guides/wsl2.md#run-a-named-qa-sandbox)     |
| Run independent installed CLI regression and view local evidence | [Hive QA tool](../tools/hive-qa/README.md) and [WSL2 QA guide](../docs/guides/wsl2.md#run-independent-local-cli-qa) |

The TypeScript documentation index generator is an optional template example ([adapt or retire it for the new project](../docs/guides/project-setup.md)).
