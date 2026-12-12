# Commands Overview

Running bare `scriber` opens an instant 7-day executive dashboard (headline totals, top canonical projects with worktree counts, and recent sessions).

## Core Commands

| Command                                         | Purpose                                                                                                   | `--json` | `--no-index`    |
| ----------------------------------------------- | --------------------------------------------------------------------------------------------------------- | -------- | --------------- |
| [`scriber projects`](/commands/projects)        | Canonical project rollup across worktrees & providers (`--worktrees`)                                     | Yes      | No              |
| [`scriber sessions`](/commands/sessions)        | Browse and filter coding sessions                                                                         | Yes      | Claude only     |
| [`scriber show <selector>`](/commands/show)     | Full drill-down for one session (`--messages`, `--provider`)                                              | Yes      | Claude only     |
| [`scriber search <query>`](/commands/search)    | FTS5 full-text & `--case-sensitive` search with `--context` & facets                                      | Yes      | Claude only     |
| [`scriber cost`](/commands/cost)                | Spend analytics (`--by project\|model\|provider\|session\|day\|week`, `--budget`, `--plan`)               | Yes      | Project/session |
| [`scriber stats`](/commands/stats)              | Summary & telemetry (`--tools`, `--canonical`, `--files`, `--prs`, `--turns`, `--timeline`, `--activity`) | Yes      | Summary/tools   |
| [`scriber export <selector>`](/commands/export) | Export live or retained transcripts as Markdown or JSON (`--json`)                                        | Yes      | Fallback        |
| [`scriber sync`](/commands/sync)                | Incremental sync, `--status` / `--deep`, `--merge <db>`, `--prune`, `--vacuum`, `--rebuild`               | Yes      | —               |

## System Commands

| Command                                                | Purpose                                                                            |
| ------------------------------------------------------ | ---------------------------------------------------------------------------------- |
| [`scriber mcp`](/commands/mcp)                         | Read-only stdio MCP server exposing scriber tools to coding agents                 |
| [`scriber watch`](/commands/watch)                     | Tail Claude Code's debug log and evaluate monthly budget alert hooks               |
| [`scriber skills`](/commands/skills)                   | Generate or install the scriber agent skill across harnesses                       |
| [`scriber completions <shell>`](/commands/completions) | Generate dynamic shell completions (`bash`, `zsh`, `fish`, `elvish`, `powershell`) |
| [`scriber update`](/commands/update)                   | Self-update scriber (`--check --json`) or print channel upgrade recipe             |
