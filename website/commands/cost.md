# `scriber cost`

Unified spend, token, model, provider, timeline, and monthly budget analytics.

## Usage

```bash
scriber cost [OPTIONS]
```

## Options

- `-p, --project <SUBSTR>` — filter by project
- `--by <DIMENSION>` — breakdown dimension: `project` (default), `model`, `provider`, `session`, `day`, `week`
- `--budget [<USD>]` — monthly budget pacing & projection (omit value to use `monthly_budget_usd` from `config.json`)
- `--plan <SPEC>` — subscription plan (`api` or `flat-monthly:USD`, e.g. `flat-monthly:250`)
- `-l, --limit <N>` — maximum rows to display (default: `20`)
- `--json` — emit machine-readable JSON
- `--no-index` — scan Claude files directly (`--by project` and `--by session`)
- Shared filters: `--provider`, `--model`, `--since`, `--until`, `--on-disk-only`

## Examples

```bash
scriber cost --since 30d
scriber cost --by model --since 30d
scriber cost --by provider --json
scriber cost --by session --provider codex --model gpt-6
scriber cost --by week --limit 12
scriber cost --budget 250
scriber cost --plan flat-monthly:250
```
