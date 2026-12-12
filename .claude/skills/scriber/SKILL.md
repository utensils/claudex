---
name: scriber
description: Query, search, and analyze local coding-agent sessions across 21 harnesses (Claude Code, OpenAI Codex, Antigravity, Cursor, GitHub Copilot, VS Code Copilot, Goose, Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, and OpenClaw) using the scriber CLI. Use whenever asked about past sessions, token or USD spend, monthly budgets, model or provider breakdowns, worktree-rolled-up project activity, searching past conversations, linked GitHub PRs, frequently modified files, tool usage, or exporting transcripts.
argument-hint: [subcommand or query]
allowed-tools: Bash(scriber:*), Read, Glob, Grep
license: MIT
---

# scriber — Multi-Provider Coding Agent Analytics

`scriber` indexes local transcripts from **21 coding-agent harnesses** into an
additive, zstd-compressed SQLite + FTS5 index at `~/.scriber/index.db` and
normalizes git worktrees, subdirectories, and remotes into canonical projects.

## Supported Providers (21)

`claude`, `codex`, `copilot`, `copilot-vscode`, `openclaw`, `pi`, `omp`,
`gemini`, `opencode`, `cline`, `roo`, `antigravity`, `cursor`, `goose`, `zed`,
`kilo`, `droid`, `kiro`, `vibe`, `crush`, `openhands`.

Every reporting command spans all enabled providers by default. Sessions
deleted or archived on disk are **retained** in the index (`present_on_disk=0`).

## Decision Tree — Pick the Right Command

| User Question | Command |
| --- | --- |
| "Give me a quick overview of recent work" | `scriber` (bare dashboard) or `scriber stats --json` |
| "Which projects/repos am I spending time and money on?" | `scriber projects --since 30d --json` |
| "Show worktrees rolled up under a repo" | `scriber projects --project <name> --worktrees` |
| "List recent sessions (optionally by provider/file)" | `scriber sessions --since 7d --limit 20 --json` |
| "Inspect one session in detail (or read its messages)" | `scriber show <id-prefix> --messages --json` |
| "Where did we discuss `<topic>`?" | `scriber search "<query>" --context 1 --limit 15 --json` |
| "Exact case-sensitive search across all providers" | `scriber search "<ExactSymbol>" --case-sensitive --json` |
| "How much did I spend by project / model / provider / day / week?" | `scriber cost --by <project\|model\|provider\|session\|day\|week> --since 30d --json` |
| "Am I on track for my monthly budget?" | `scriber cost --budget 250 --json` (or bare `--budget` if configured) |
| "Flat-monthly subscription leverage" | `scriber stats --plan flat-monthly:250 --json` |
| "Most-used tools / hot files / PRs / turn latency / timeline" | `scriber stats --<tools\|files\|prs\|turns\|timeline\|weekly\|activity> --json` (add `--canonical` for cross-harness tool/stop-reason families) |
| "Export a session (even if deleted from disk)" | `scriber export <id-prefix> --json` or `--format markdown` |
| "Check provider health / root dirs (read-only)" | `scriber sync --status --json` (add `--deep` to count parse failures) |
| "Merge another machine's index into this one" | `scriber sync --merge <other-index.db> --json` |
| "Evaluate monthly budget alerts once (cron/CI)" | `scriber watch --check-alerts --budget 250 --json` |
| "Run scriber as an MCP server for coding agents" | `scriber mcp` (stdio JSON-RPC 2.0 server; configure in harness MCP settings) |

## Commands

- `scriber projects` — Canonical project rollup across worktrees, subdirectories, and providers
- `scriber sessions` — Browse and filter coding sessions
- `scriber show` — Inspect one session in full detail (tokens, models, tools, files, PRs, messages)
- `scriber search` — Full-text search across all indexed session messages
- `scriber cost` — Spend, token, model, and monthly budget analytics
- `scriber stats` — Activity summary and telemetry (tools, files, PRs, turns, timeline, activity)
- `scriber export` — Export session transcripts to Markdown or JSON (including retained sessions)
- `scriber sync` — Sync the session index, inspect provider health, or prune/vacuum the database
- `scriber mcp` — Run a read-only stdio MCP server exposing scriber tools to coding agents
- `scriber watch` — Tail Claude Code's debug log in real time and optionally watch monthly budget alerts
- `scriber skills` — Generate or install the scriber agent skill for coding harnesses
- `scriber completions` — Generate shell completions
- `scriber update` — Self-update to the latest scriber release (or a specific tag)

Run `scriber <command> --help` for full flags.

## Shared Filter Flags

| Flag | Effect |
| --- | --- |
| `--provider <id[,id...]>` | Restrict to one or more of the 21 provider IDs (repeatable or comma-separated). |
| `--model <substr>` | Substring match on model ID (e.g. `opus`, `sonnet`, `gpt-6`, `gemini-4`). |
| `--since <when>` / `--until <when>` | Accepts `YYYY-MM-DD`, RFC3339, `today`, `yesterday`, `mtd`, or spans (`7d`, `12h`, `2w`, `1mo`). |
| `--project <substr>` | Substring match on project path (also matches raw CWD and git remote in `projects`; supported on `projects`, `sessions`, `show`, `search`, `cost` except `--by day\|week`, `stats` with `--tools`/`--files`/`--prs`/`--turns`, and `export`). |
| `--on-disk-only` | Exclude retained sessions whose source file was archived/deleted. |
| `--json` | Stable machine-readable JSON output for agents and scripts. |
| `--no-index` | Scan Claude Code transcripts directly (rejects non-Claude providers). |

## Configuration & Extra Sources

- Repeatable global `--session-dir PROVIDER=PATH` adds extra directories without replacing defaults.
- `~/.scriber/config.json` (or `$SCRIBER_CONFIG` / `--config FILE`) supports:
  ```json
  {
    "providers": { "codex": { "session_dirs": ["/extra/codex"] } },
    "projects": { "/tmp/ephemeral-wt*": "/Users/me/Projects/main-repo" },
    "monthly_budget_usd": 250.0,
    "pricing_overrides": { "qwen-*": { "input_per_mtok": 0.5, "output_per_mtok": 1.5 } }
  }
  ```

## Agent Guardrails

1. **Always pass `--json`** when parsing command output programmatically; avoid scraping human tables.
2. **Never run `scriber watch` (without `--check-alerts`) or `scriber mcp`** inside an agent shell tool — both block waiting on live input.
3. **Never run `scriber sync --rebuild`** unless the user explicitly asks to wipe and rebuild the index (it discards retained off-disk history).
4. **Use `scriber sync --status --json`** for read-only health/provider diagnostics without triggering a sync.
5. **Keep queries bounded** with `--limit` and `--since` on large multi-provider indexes; prefer `scriber show <id>` before `--messages` when metadata suffices.

## Pricing Notes

Providers that emit their own cost (`pi`, `omp`, `opencode`, `kilo`, `vibe`, `crush`, `openhands`, `openclaw`) store `'provider'` costs verbatim. Other providers (`claude`, `codex`, `copilot`, `antigravity`, `cursor`, `goose`, `zed`, `droid`, `kiro`, `gemini`, `cline`, `roo`) are priced from the built-in per-model rate card (local/Ollama/`:free` models price at `$0`; Copilot USD is an API-equivalent estimate; VS Code Copilot Chat lacks token counts and reports `$0`).
