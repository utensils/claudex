# scriber

[![CI](https://github.com/utensils/scriber/actions/workflows/ci.yml/badge.svg)](https://github.com/utensils/scriber/actions/workflows/ci.yml)
[![Deploy Docs](https://github.com/utensils/scriber/actions/workflows/pages.yml/badge.svg)](https://github.com/utensils/scriber/actions/workflows/pages.yml)
[![codecov](https://codecov.io/gh/utensils/scriber/graph/badge.svg)](https://codecov.io/gh/utensils/scriber)

**Query, search, and analyze your Claude Code, OpenAI Codex, GitHub Copilot, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, and OpenClaw sessions from the command line.**

scriber reads the local transcripts of eleven coding agents — Claude Code (`~/.claude/projects/`), OpenAI Codex (`~/.codex/`), GitHub Copilot CLI (`~/.copilot/session-state/`), VS Code Copilot Chat (VS Code `workspaceStorage`), Pi (`~/.pi/agent/`), OMP (`~/.omp/agent/sessions/`), Gemini CLI (`~/.gemini/tmp/`), OpenCode (`~/.local/share/opencode/`), Cline (SDK and VS Code tasks), Roo Code (VS Code tasks), and OpenClaw (`${OPENCLAW_STATE_DIR:-~/.openclaw}`) — indexes them into a single SQLite database at `~/.scriber/index.db`, and exposes reports as subcommands. Every report spans all eleven providers by default; narrow with `--provider` and the shared `--since`/`--until`/`--model` filters. The index is **additive**: sessions you archive or delete from disk stay in your history. Every read command supports `--json` (with a `provider` key per row); Claude reports also support `--no-index`.

![demo](assets/demo.gif)

📚 **Docs:** <https://utensils.io/scriber/> — guide, per-command reference, index schema, pricing.

---

## Quickstart

```bash
scriber summary                              # dashboard: sessions, cost, top projects, model mix
scriber cost --provider codex --since 30d    # Codex spend over the last 30 days
scriber sessions --limit 10                  # recent sessions across every provider
scriber session 3f2a1b                       # drill into one session (ID prefix or project name)
scriber search "migration"                   # full-text search across all transcripts
scriber search "migration" --tool Bash --context 1
scriber cost --per-session                   # token & cost breakdown
scriber export 3f2a1b --format markdown > session.md
scriber providers                            # provider roots, sync state, retention
scriber timeline --since 30d                 # daily usage trend
scriber budget --monthly 250                 # budget burn and projection
scriber activity --since 24h                 # recent sessions, PRs, files, slow turns
scriber skills install                       # install the agent skill for Claude Code/Codex/Pi/OpenClaw
```

See the [flag support matrix](https://utensils.io/scriber/commands/) for per-command `--json` / `--no-index` coverage.

## Additional session directories

Keep standard discovery and add any number of transcript directories per provider:

```bash
scriber --session-dir omp=/path/to/extra/sessions index
scriber --config /path/to/config.json sessions --provider opencode --json
```

Persistent configuration lives in `~/.scriber/config.json` (or `$SCRIBER_DIR/config.json`); select another file with `--config` or `SCRIBER_CONFIG`. See [provider configuration](https://utensils.io/scriber/guide/providers#additional-session-directories) for the JSON format and provider layouts.

## Install

Pick one. All four paths are covered in depth in the [installation guide](https://utensils.io/scriber/guide/installation) — pinning, module inputs, verification.

### Install script — macOS + Linux

```bash
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh | sh
```

Fetches a prebuilt, stripped, SHA256-verified binary into `~/.local/bin/scriber`. Override with `SCRIBER_VERSION=v0.16.1` or `SCRIBER_INSTALL_DIR=/usr/local/bin`. <!-- x-release-plz-version -->

### Cargo

```bash
cargo install scriber-cli
```

### Library

```toml
[dependencies]
scriber = "0.16.1" # x-release-plz-version
```

```rust
use scriber::api::{Scriber, Filter};

fn main() -> anyhow::Result<()> {
    let mut scriber = Scriber::new()?;
    let summary = scriber.summary(Filter::default())?;
    println!("{} sessions", summary.total_sessions);
    Ok(())
}
```

The library returns typed report structs; terminal tables, color, completions,
and self-update live in the `scriber-cli` package.

### AUR — Arch Linux

```bash
paru -S scriber-bin      # prebuilt binary (fastest)
paru -S scriber          # build from source
paru -S scriber-git      # track main HEAD
```

Maintained in-tree at [`packaging/aur/`](./packaging/aur/) and auto-published on every release.

### Nix flake

```bash
nix run     github:utensils/scriber -- summary    # run without installing
nix profile install github:utensils/scriber       # install into user profile
nix build   github:utensils/scriber               # build locally → ./result/bin/scriber
```

As a flake input:

```nix
inputs.scriber.url = "github:utensils/scriber";
```

Source builds require Rust 1.95+. Prebuilt binaries have no runtime dependencies.

## Subcommands

| Command                                                                   | What it does                                                              |
| ------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| [`summary`](https://utensils.io/scriber/commands/summary)                 | Dashboard — sessions, cost, top projects/tools, model mix                 |
| [`sessions`](https://utensils.io/scriber/commands/sessions)               | List sessions grouped by project (all providers)                          |
| [`session <selector>`](https://utensils.io/scriber/commands/session)      | Drill into one session: cost, tools, files, PRs, turns, stop reasons      |
| [`cost`](https://utensils.io/scriber/commands/cost)                       | Token usage and approximate cost per project or per session               |
| [`search <query>`](https://utensils.io/scriber/commands/search)           | Full-text search across session messages (FTS5), with JSON hits           |
| [`tools`](https://utensils.io/scriber/commands/tools)                     | Tool usage frequency                                                      |
| [`models`](https://utensils.io/scriber/commands/models)                   | Per-model call counts, token usage, and cost                              |
| [`turns`](https://utensils.io/scriber/commands/turns)                     | Per-turn timing (avg / p50 / p95 / max)                                   |
| [`prs`](https://utensils.io/scriber/commands/prs)                         | Sessions linked to pull requests                                          |
| [`files`](https://utensils.io/scriber/commands/files)                     | Most frequently modified files across sessions                            |
| [`providers`](https://utensils.io/scriber/commands/providers)             | Provider roots, sync status, retention, and optional parse diagnostics     |
| [`timeline`](https://utensils.io/scriber/commands/timeline)               | Daily or weekly usage trend                                                |
| [`budget`](https://utensils.io/scriber/commands/budget)                   | Monthly budget burn and projection                                         |
| [`activity`](https://utensils.io/scriber/commands/activity)               | Recent sessions, PRs, hot files, and slow projects                         |
| [`export <selector>`](https://utensils.io/scriber/commands/export)        | Export a session transcript as Markdown or JSON                           |
| [`watch`](https://utensils.io/scriber/commands/watch)                     | Tail Claude Code's debug log in real time                                 |
| [`index`](https://utensils.io/scriber/commands/index-cmd)                 | Manage the session index (normally updated automatically)                 |
| [`update`](https://utensils.io/scriber/commands/update)                   | Self-update scriber, or print the right upgrade recipe for Nix/cargo/brew |
| [`completions <shell>`](https://utensils.io/scriber/commands/completions) | Generate shell completions (bash, zsh, fish, elvish, powershell)          |
| [`skills`](https://utensils.io/scriber/commands/skills)                   | Generate or install the agent skill for Claude Code, Codex, Pi, or OpenClaw |

Global flag: `--color auto|always|never` (respects `NO_COLOR`). Every report accepts the shared `--provider` / `--model` / `--since` / `--until` / `--on-disk-only` [filters](https://utensils.io/scriber/guide/providers); `--project` is a separate per-command filter.

## Documentation

- [Quickstart](https://utensils.io/scriber/guide/quickstart) — first five minutes.
- [Providers & filtering](https://utensils.io/scriber/guide/providers) — the six providers, retention, and the shared filter flags.
- [How it works](https://utensils.io/scriber/guide/architecture) — data flow, modules, key invariants.
- [The index](https://utensils.io/scriber/guide/indexing) — sync semantics, staleness window.
- [JSON output](https://utensils.io/scriber/guide/json-output) — stable shapes for pipelines.
- [Recipes](https://utensils.io/scriber/guide/recipes) — copy-paste one-liners.
- [Library API](https://utensils.io/scriber/reference/library) — embedding scriber from Rust.
- [Reference](https://utensils.io/scriber/reference/) — file layout, index schema, pricing.

## Development

```bash
git clone https://github.com/utensils/scriber
cd scriber
nix develop        # auto via direnv + use_flake
ci-local           # fmt-check → check → clippy → test → build
```

Additional commands: `coverage` runs `cargo llvm-cov` (pass `--html` for a browsable report). See [CLAUDE.md](CLAUDE.md) for the full development guide.

## License

MIT — see [LICENSE](LICENSE).
