# `scriber projects`

Canonical project rollup across git worktrees, subdirectories, deleted ephemeral worktrees, and all 21 providers.

## Usage

```bash
scriber projects [OPTIONS]
```

## Options

- `-p, --project <SUBSTR>` — filter by canonical project path, raw CWD, or git remote
- `--worktrees` — expand each canonical project to list individual child worktrees/paths
- `-l, --limit <N>` — maximum number of projects to show (default: `20`)
- `--json` — emit structured JSON array
- Shared filters: `--provider`, `--model`, `--since`, `--until`, `--on-disk-only`

## Examples

```bash
scriber projects
scriber projects --worktrees --since 30d
scriber projects --project scriber --worktrees
scriber projects --provider claude,codex,antigravity --json
```
