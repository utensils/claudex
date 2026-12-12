# `activity`

One report for recent agent work.

```bash
scriber activity [--limit N] [--json] [filters]
```

Combines a summary with recent sessions, recent PRs, hot files, and slow
projects. It is meant for quick check-ins like "what happened today?"

Examples:

```bash
scriber activity --since 24h
scriber activity --limit 10
scriber activity --provider claude,codex --json
```
