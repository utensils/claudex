# `scriber mcp`

Run a read-only Model Context Protocol (MCP) server over stdio JSON-RPC 2.0 so coding agents (Claude Code, Cursor, Antigravity, Codex, Zed, etc.) can query your cross-harness session history natively without shell escaping.

## Usage

```bash
scriber mcp
```

## Harness Configuration

Add `scriber` to your agent's MCP server configuration:

```json
{
  "mcpServers": {
    "scriber": {
      "command": "scriber",
      "args": ["mcp"]
    }
  }
}
```

## Exposed Tools

| Tool               | Description                                                                                   |
| ------------------ | --------------------------------------------------------------------------------------------- |
| `scriber_search`   | Full-text FTS5 search across all 21 harnesses with role/tool/file/PR facets and `context`.    |
| `scriber_show`     | Inspect one session's tokens, cost, tools, files, PRs, and optional compressed messages.      |
| `scriber_projects` | List canonical projects rolled up across git worktrees, subdirectories, and providers.        |
| `scriber_sessions` | Browse and filter sessions by project, file, provider, model, and date range.                 |
| `scriber_cost`     | Spend & token analytics (`project`, `model`, `provider`, `session`, `day`, `week`, `budget`). |
| `scriber_stats`    | Telemetry (`summary`, `tools`, `files`, `prs`, `turns`, `timeline`) with `canonical`.         |

All tool responses are token-budgeted (`max_chars`, default `16000`) and strictly read-only.
