---
name: scriber
description: Query, search, and analyze Claude Code, OpenAI Codex, GitHub Copilot, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, and OpenClaw sessions using the scriber CLI. Use when asked about session history, token costs, tool usage, search past conversations, export sessions, or inspect agent activity across providers and projects.
argument-hint: [subcommand or query]
allowed-tools: Bash(scriber:*), Read, Glob, Grep
license: MIT
---

# scriber — multi-provider agent session analytics

scriber indexes the local session transcripts of eleven coding agents into a
SQLite database at `~/.scriber/index.db` and reports across all of them:

- **Claude Code** — `~/.claude/projects/**.jsonl`
- **OpenAI Codex** — `~/.codex/sessions/**` and `~/.codex/archived_sessions/`
- **GitHub Copilot CLI** — `~/.copilot/session-state/*/events.jsonl`
- **VS Code Copilot Chat** — VS Code `workspaceStorage/*/chatSessions/` (stable + Insiders)
- **Pi** — `~/.pi/agent/sessions/**`
- **OMP** — `~/.omp/agent/sessions/**` (including nested subagents and model-usage records)
- **Gemini CLI** — `~/.gemini/tmp/**/chats/session-*`
- **OpenCode** — `~/.local/share/opencode/opencode.db` or legacy `storage/`
- **Cline** — `~/.cline/data/sessions/` and VS Code extension tasks
- **Roo Code** — VS Code extension tasks (`roo`)
- **OpenClaw** — `${OPENCLAW_STATE_DIR:-~/.openclaw}/agents/*/sessions/`

Every reporting command spans all eleven providers by default. The index is
**additive**: sessions archived or deleted from disk are retained, so historical
usage never disappears.

## Commands

- `scriber sessions` — List sessions grouped by project
- `scriber cost` — Token usage and approximate cost report
- `scriber search` — Full-text search across session messages
- `scriber tools` — Tool usage frequency report
- `scriber watch` — Tail Claude Code's debug log in real time with formatted output
- `scriber summary` — Dashboard overview of sessions, cost, and tool usage
- `scriber session` — Detailed report for a single session
- `scriber export` — Export session transcripts to markdown or JSON
- `scriber index` — Manage the session index (normally updated automatically)
- `scriber providers` — Provider health, roots, sync status, and parse diagnostics
- `scriber timeline` — Daily or weekly usage trend
- `scriber budget` — Budget view for monthly usage
- `scriber activity` — Recent sessions, PRs, files, and slow projects in one report
- `scriber turns` — Per-turn timing analysis (avg, p50, p95, max duration)
- `scriber prs` — PR linkage report — sessions linked to pull requests
- `scriber files` — Most frequently modified files across sessions
- `scriber models` — Model usage breakdown — call counts, token usage, cost per model
- `scriber update` — Self-update to the latest scriber release (or a specific tag)
- `scriber completions` — Generate shell completions
- `scriber skills` — Generate or install the scriber agent skill for Claude Code, Codex, Pi, or OpenClaw

Run `scriber <command> --help` for full flags.

## Filtering

| Flag | Effect |
| --- | --- |
| `--provider <claude\|codex\|copilot\|copilot-vscode\|pi\|omp\|gemini\|opencode\|cline\|roo\|openclaw>` | Restrict indexed reports to provider(s); repeatable or comma-separated. Default: all. |
| `--model <substr>` | Filter indexed reports by model (e.g. `opus`, `gpt-5`). |
| `--since <when>` / `--until <when>` | Date range. Accepts `YYYY-MM-DD`, RFC3339, or a relative span (`7d`, `12h`, `2w`). |
| `--on-disk-only` | Exclude retained sessions whose file was archived/deleted. |
| `--project <substr>` | Filter by project path substring on commands that expose project scoping. |
| `--json` | Machine-readable output. Row-oriented reports include a `provider` key per row. |
| `--no-index` | Scan Claude transcripts directly; this rejects non-Claude providers. |

Provider/date/model filters work on indexed reporting commands including
`summary`, `sessions`, `cost`, `tools`, `models`, `search`, `turns`, `prs`, and
`files`. Session drill-down resolves every provider through indexed
records. Use `--no-index` only for Claude transcript recovery/debugging.

## Additional session directories

Defaults remain enabled. Add directories with repeatable global
`--session-dir PROVIDER=PATH`, for example `scriber --session-dir omp=/path/to/sessions index`.
Or use `~/.scriber/config.json` (`$SCRIBER_DIR/config.json` when overridden),
`SCRIBER_CONFIG`, or global `--config FILE`. The JSON format is
`{"providers":{"omp":{"session_dirs":["/path/to/sessions"]}}}`.
Relative config paths resolve beside the config file; CLI paths resolve from
cwd; `~` expands. All providers accept extra roots. OpenCode roots contain
`opencode.db` or legacy `storage/`; Cline/Roo roots contain task or session trees; other roots contain transcripts recursively.
`scriber providers --json` reports `root_dirs`; `scriber index` syncs immediately.
Extra directories affect indexed commands; `--no-index` scans only default Claude storage.

## When to use

- "How much have I spent on Codex this month?" → `scriber cost --provider codex --since 30d`
- "What would my Copilot usage cost at API rates?" → `scriber cost --provider copilot --since 30d`
- "List my recent Pi sessions" → `scriber sessions --provider pi`
- "Search OpenClaw trajectory-backed sessions" → `scriber search "tool timeout" --provider openclaw --json`
- "Find where I discussed schema migrations" → `scriber search "schema migration"`
- "What did session e1a2f4 do?" → `scriber session e1a2f4`
- "Overall dashboard" → `scriber summary`
- "Model cost breakdown across providers" → `scriber models`

## Output for agents

Add `--json` to reporting commands for stable, scriptable output. For exports,
use `scriber export SESSION --format json` instead. Each row
carries a `"provider"` key so results are unambiguous across providers. Cost is
in USD; Pi/OMP/OpenCode/OpenClaw sessions report the provider's own per-message cost when
available (local models are $0), Claude/Codex/Copilot are priced from a built-in
per-model table (Copilot is subscription-billed, so its USD figure is an
API-equivalent estimate; VS Code Copilot Chat stores no token counts and
reports $0).

## Notes

- The index refreshes automatically (staleness window 5 min); `scriber index`
  forces a sync, `scriber index --force` wipes and rebuilds (the only path that
  discards retained data).
- Worktree sessions roll up to their parent project; Claude subagent transcripts
  roll up to their parent session.
