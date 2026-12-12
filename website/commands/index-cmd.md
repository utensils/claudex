# `index`

Manage the SQLite index at `~/.scriber/index.db`. Normally you don't run this
— read commands keep the index fresh automatically — but it's here when you
want to.

## Usage

```bash
scriber index [--force] [--status] [--prune-retained-days N] [--vacuum]
```

## Flags

| Flag                        | Description                                                                         |
| --------------------------- | ----------------------------------------------------------------------------------- |
| `--force`                   | Wipe the database and rebuild from scratch. Otherwise performs an incremental sync. |
| `--status`                  | Print live/retained/archive counts after maintenance.                               |
| `--prune-retained-days <n>` | Delete retained off-disk sessions older than `n` days.                              |
| `--vacuum`                  | Run SQLite `VACUUM` after maintenance or pruning.                                   |

## Example

```bash
# Force a sync right now
scriber index

# Full rebuild (same as deleting ~/.scriber/index.db and running any command)
scriber index --force

# Inspect retention counts
scriber index --status

# Prune retained sessions older than six months and compact the DB
scriber index --prune-retained-days 180 --vacuum
```

## When to use it

- **Before a report when you expect fresh data.** Read commands sync on a
  5-minute staleness window; `scriber index` forces a sync outside that
  window.
- **After moving `~/.claude/projects/` around.** Stale `file_path`s will get
  pruned on the next sync, but `--force` is faster.
- **Suspected corruption** (disk full, interrupted write). `--force`
  rebuilds cleanly.
- **Schema-version bumps.** An automatic rebuild happens on version mismatch,
  so you rarely need `--force` for this — but running it explicitly is
  harmless.

## What incremental sync does

Each session file is keyed on `(file_path, file_size, file_mtime)`. Files
whose tuple hasn't changed are skipped. New files are ingested. Files that
vanished from disk are retained and marked off-disk; only `--force` or
`--prune-retained-days` removes historical rows.

This is why sync is fast: a typical run touches only a handful of sessions
even across hundreds of project histories.

## Output

Human output shows a spinner on **stderr** while syncing. When finished, it
prints a one-line summary (sessions indexed, rows updated). There's no
`--json` output for this command.

## Notes

- **Concurrency.** Scriber assumes it's the only writer to `~/.scriber/index.db`.
  Running two `scriber index` commands simultaneously is not supported — one
  will block on the SQLite lock.
- **Location.** Override with `SCRIBER_DIR=/path/to/dir`.
- **Bundled SQLite.** No system SQLite is required; rusqlite ships its own.
