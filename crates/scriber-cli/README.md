# scriber-cli

Command-line interface for scriber.

This package installs a binary named `scriber`:

```bash
cargo install scriber-cli
scriber summary
scriber search "migration" --context 1
```

To install a specific release:

```bash
cargo install scriber-cli --version 0.16.1 # x-release-plz-version
```

The CLI indexes Claude Code, OpenAI Codex, GitHub Copilot (CLI and VS Code), Pi, and OpenClaw transcripts into
`~/.scriber/index.db` and exposes reports as subcommands with human tables or
`--json` output. For embedding scriber in another Rust application, depend on
the `scriber` library crate instead.
