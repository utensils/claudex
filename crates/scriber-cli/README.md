# scriber-cli

Command-line interface for scriber.

This package installs a binary named `scriber`:

```bash
cargo install scriber-cli
scriber
scriber projects --worktrees
scriber cost --by model --since 30d
scriber search "migration" --context 1
```

To install a specific release:

```bash
cargo install scriber-cli --version 0.18.0 # x-release-plz-version
```

The CLI indexes transcripts across 21 coding-agent harnesses into a zstd-compressed SQLite + FTS5 database at `~/.scriber/index.db` and exposes fast human tables or `--json` output. For embedding scriber in another Rust application, depend on the `scriber` library crate instead.
