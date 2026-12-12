# `timeline`

Daily or weekly usage trend.

```bash
scriber timeline [--weekly] [--limit N] [--json] [filters]
```

Each bucket includes sessions, cost, token totals, tool calls, PR count, and
average turn duration.

Examples:

```bash
scriber timeline --since 30d
scriber timeline --weekly --limit 12
scriber timeline --provider codex --json
```
