# `scriber stats`

Activity summary and engineering telemetry — consolidating overall summary, tool call frequencies, hot modified files, linked GitHub PRs, per-turn timing percentiles, usage timelines, and recent activity into one command.

## Usage

```bash
scriber stats [OPTIONS]
```

## Views (choose at most one; default is overall summary)

- `--tools` — tool call frequency breakdown (combine with `--per-session`)
- `--files` — most frequently modified files across sessions (filter with `--path <SUBSTR>`)
- `--prs` — sessions linked to GitHub pull requests
- `--turns` — per-turn timing percentiles (`avg`, `p50`, `p95`, `max`)
- `--timeline` — daily usage trend (combine with `--weekly` for weekly buckets)
- `--weekly` — weekly usage trend
- `--activity` — recent sessions, PRs, hot files, and slowest projects

## Options

- `-p, --project <SUBSTR>` — filter by project
- `--per-session` — per-session breakdown for `--tools`
- `--canonical` — normalize harness-specific tool names (`Bash`/`exec`/`run_command` → `shell`, `Read`/`read_file` → `read`, etc.) and stop reasons (`toolUse`/`tool_use`, `stop_sequence`/`end_turn`) into canonical cross-harness families (works with summary and `--tools`)
- `--path <SUBSTR>` — file path substring filter for `--files`
- `--plan <SPEC>` — subscription plan for default summary (`api` or `flat-monthly:USD`)
- `-l, --limit <N>` — maximum rows to show (default: `20`)
- `--json` — emit machine-readable JSON
- `--no-index` — scan Claude files directly (summary and `--tools`)
- Shared filters: `--provider`, `--model`, `--since`, `--until`, `--on-disk-only`

## Examples

```bash
scriber stats
scriber stats --canonical
scriber stats --plan flat-monthly:250
scriber stats --tools --canonical --since 2w
scriber stats --files --path src/ --project scriber
scriber stats --prs --since 30d --json
scriber stats --timeline --weekly --limit 12
scriber stats --activity --since 24h
```
