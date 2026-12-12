<p align="center">
  <img src="assets/logo.jpg" alt="scriber logo" width="220" />
</p>

<h1 align="center">scriber</h1>

<p align="center">
  <a href="https://github.com/utensils/scriber/actions/workflows/ci.yml"><img src="https://github.com/utensils/scriber/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/utensils/scriber/actions/workflows/pages.yml"><img src="https://github.com/utensils/scriber/actions/workflows/pages.yml/badge.svg" alt="Deploy Docs" /></a>
  <a href="https://codecov.io/gh/utensils/scriber"><img src="https://codecov.io/gh/utensils/scriber/graph/badge.svg" alt="codecov" /></a>
</p>

**Query, search, and analyze coding agent sessions across 21 harnesses from one fast CLI.**

`scriber` indexes local transcripts from **21 coding-agent harnesses** — Claude Code, OpenAI Codex, Antigravity, Cursor, GitHub Copilot CLI, VS Code Copilot Chat, Goose, Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, and OpenClaw — into a single zstd-compressed SQLite + FTS5 database at `~/.scriber/index.db`.

- **Git-first worktree normalization**: Automatically rolls up linked git worktrees, subdirectories, and deleted worktree paths into their canonical base repository (`scriber projects --worktrees`).
- **Additive & retentive**: Sessions archived or deleted from disk stay indexed and exportable (`present_on_disk=0`).
- **Fast & compact**: Parallel wave ingestion, zstd-compressed message storage, contentless FTS5, and millisecond warm queries.
- **Scriptable**: Every reporting command supports `--json`, `--provider`, `--model`, `--since`/`--until` (`today`, `yesterday`, `mtd`, `7d`, `2w`, `1mo`, or dates), and `--on-disk-only`.

📚 **Docs:** <https://utensils.io/scriber/> — guide, per-command reference, index schema, pricing.

---

## Quickstart

```bash
scriber                                      # instant 7-day executive dashboard
scriber projects --worktrees                 # canonical repos with rolled-up worktrees
scriber cost --by model --since 30d          # spend & tokens grouped by model
scriber cost --by provider --since 30d       # compare spend across all 21 harnesses
scriber cost --budget 250                    # monthly budget burn and projection
scriber sessions --provider claude,codex,antigravity -l 10
scriber show 3f2a1b --messages               # inspect one session in full (with transcript)
scriber search "migration" --context 1       # full-text search across all providers
scriber stats --prs --since 30d              # sessions linked to GitHub PRs
scriber stats --tools --since 2w             # tool call frequencies
scriber stats --timeline --weekly --limit 12 # weekly usage trend
scriber export 3f2a1b --json > session.json  # export live or retained sessions
scriber sync --status                        # read-only provider & index health
scriber skills install --global --target agents
```

## Additional session directories & config

Keep standard discovery and add any number of transcript directories per provider, worktree overrides, or a default monthly budget:

```bash
scriber --session-dir omp=/path/to/extra/sessions sync
scriber --config /path/to/config.json sessions --provider opencode --json
```

Persistent configuration lives in `~/.scriber/config.json` (or `$SCRIBER_DIR/config.json`; override with `--config` or `SCRIBER_CONFIG`):

```json
{
  "providers": {
    "omp": { "session_dirs": ["/path/to/extra/sessions"] }
  },
  "projects": {
    "/tmp/my-worktree-*": "/Users/me/Projects/main-repo"
  },
  "monthly_budget_usd": 250.0,
  "pricing_overrides": {
    "qwen-*": { "input_per_mtok": 0.5, "output_per_mtok": 1.5 }
  },
  "watch_alerts": {
    "thresholds_pct": [75, 90, 100],
    "notify": true
  }
}
```

## Install

Pick one. All paths are covered in depth in the [installation guide](https://utensils.io/scriber/guide/installation).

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
    let projects = scriber.projects(None, Filter::default(), 10)?;
    println!("{} canonical projects", projects.len());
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
nix run     github:utensils/scriber               # run dashboard without installing
nix profile install github:utensils/scriber       # install into user profile
nix build   github:utensils/scriber               # build locally → ./result/bin/scriber
```

As a flake input:

```nix
inputs.scriber.url = "github:utensils/scriber";
```

Source builds require Rust 1.95+. Prebuilt binaries have no runtime dependencies.

## Subcommands

| Command                                                                   | What it does                                                                              |
| ------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `scriber`                                                                 | Instant 7-day executive dashboard (totals, top canonical projects, recent sessions)       |
| [`projects`](https://utensils.io/scriber/commands/projects)               | Canonical project rollup across worktrees, subdirectories, and providers (`--worktrees`)  |
| [`sessions`](https://utensils.io/scriber/commands/sessions)               | Browse and filter coding sessions across all 21 providers                                 |
| [`show <selector>`](https://utensils.io/scriber/commands/show)            | Inspect one session in full: cost, models, tools, files, PRs, turns, `--messages`         |
| [`search <query>`](https://utensils.io/scriber/commands/search)           | Full-text search (FTS5) + cross-provider `--case-sensitive`, facets, and `--context`      |
| [`cost`](https://utensils.io/scriber/commands/cost)                       | Unified spend analytics: `--by project\|model\|provider\|session\|day\|week`, `--budget`  |
| [`stats`](https://utensils.io/scriber/commands/stats)                     | Summary and telemetry: `--tools`, `--canonical`, `--files`, `--prs`, `--turns`, `--timeline`, `--activity` |
| [`export <selector>`](https://utensils.io/scriber/commands/export)        | Export live or retained transcripts as Markdown or JSON (`--json`)                                         |
| [`sync`](https://utensils.io/scriber/commands/sync)                       | Incremental sync, read-only `--status` / `--deep`, `--merge <db>`, `--prune`, `--vacuum`, `--rebuild`      |
| [`mcp`](https://utensils.io/scriber/commands/mcp)                         | Read-only stdio MCP server exposing scriber tools to coding agents                                         |
| [`watch`](https://utensils.io/scriber/commands/watch)                     | Tail Claude Code's debug log in real time and evaluate monthly budget alert hooks                          |
| [`skills`](https://utensils.io/scriber/commands/skills)                   | Generate or install the agent skill (Claude Code, Agents/Codex, Antigravity, Cursor, …)   |
| [`completions <shell>`](https://utensils.io/scriber/commands/completions) | Generate shell completions (bash, zsh, fish, elvish, powershell)                          |
| [`update`](https://utensils.io/scriber/commands/update)                   | Self-update scriber (`--check --json`), or print the upgrade recipe for Nix/cargo/brew    |

Global flags: `--color auto|always|never` (respects `NO_COLOR`), `--config FILE`, `--session-dir PROVIDER=PATH`.

## Development

```bash
git clone https://github.com/utensils/scriber
cd scriber
nix develop        # auto via direnv + use_flake
ci-local           # fmt-check → check → clippy → test → build → release contract
```

Additional commands: `coverage` runs `cargo llvm-cov` (pass `--html` for a browsable report). See [CLAUDE.md](CLAUDE.md) for the full development guide.

## License

MIT — see [LICENSE](LICENSE).
