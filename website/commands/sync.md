# `scriber sync`

Manage the SQLite index and inspect provider health.

## Usage

```bash
scriber sync [OPTIONS]
```

## Options

- _(no flags)_ — incremental sync across all enabled providers
- `--status` — **read-only** index retention totals and per-provider health table (never triggers a sync)
- `--deep` — parse every discovered transcript across providers and count parse failures
- `--prune <DAYS>` — delete retained off-disk sessions older than `<DAYS>` days
- `--vacuum` — run SQLite `VACUUM` after maintenance
- `--rebuild` — wipe and rebuild the index from scratch (discards retained off-disk history)
- `--json` — emit structured JSON
- Shared filters: `--provider`, `--model`, `--since`, `--until`, `--on-disk-only`

## Examples

```bash
scriber sync
scriber sync --status
scriber sync --status --deep --json
scriber sync --prune 180 --vacuum
scriber sync --rebuild
```
