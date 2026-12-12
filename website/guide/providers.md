# Providers & filtering

scriber indexes **21 coding agents** into one database and reports across all of
them. Every reporting command spans every provider by default; a shared set of
filter flags narrows the view.

## The providers

| Provider                                    | Source                                                            | Notes                                                                                                         |
| ------------------------------------------- | ----------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| **Claude Code** (`claude`)                  | `~/.claude/projects/**.jsonl`                                     | Worktrees roll up to the canonical repo; subagent transcripts roll up to their parent session.                |
| **OpenAI Codex** (`codex`)                  | `~/.codex/sessions/**` and `archived_sessions/**`                 | Extracts `cwd`, git remote, `token_count`, tools, and PR links.                                               |
| **Antigravity** (`antigravity`)             | `~/.gemini/antigravity-cli` & `~/.gemini/antigravity`             | Reads `conversation_summaries.db` + `brain/*/transcript.jsonl`, effort/tier model suffixes priced accurately. |
| **Cursor** (`cursor`)                       | Cursor `User/globalStorage/state.vscdb`                           | Read-only `cursorDiskKV` B-tree range scans + `workspaceStorage` repo mapping.                                |
| **GitHub Copilot CLI** (`copilot`)          | `${SCRIBER_COPILOT_DIR:-~/.copilot}/session-state/*/events.jsonl` | API-equivalent USD estimate; premium request count in `extras`.                                               |
| **VS Code Copilot Chat** (`copilot-vscode`) | VS Code `User/workspaceStorage/*/chatSessions/**`                 | Chat messages, tools, models, and timing (`$0`, no token counts stored).                                      |
| **Goose** (`goose`)                         | `~/.local/share/goose/sessions/` (`sessions.db` + `*.jsonl`)      | Both SQLite and legacy JSONL sessions.                                                                        |
| **Zed** (`zed`)                             | Zed `threads/threads.db`                                          | Read-only SQLite with bounded zstd decompression.                                                             |
| **Pi** (`pi`)                               | `~/.pi/agent/sessions/**`                                         | Trusts provider-reported per-message cost (`$0` for local models).                                            |
| **OMP** (`omp`)                             | `~/.omp/agent/sessions/**`                                        | Recursive sessions/subagents and `model_usage` records.                                                       |
| **Gemini CLI** (`gemini`)                   | `~/.gemini/tmp/**/chats/session-*`                                | JSON sessions and JSONL updates with tools and token usage.                                                   |
| **OpenCode** (`opencode`)                   | `~/.local/share/opencode/opencode.db` or `storage/`               | Read-only SQLite (WAL-aware) and legacy JSON storage.                                                         |
| **Cline** (`cline`)                         | `~/.cline/data/sessions/` & editor tasks                          | SDK artifacts and VS Code/Cursor/Windsurf/Antigravity extension tasks.                                        |
| **Roo Code** (`roo`)                        | Editor `globalStorage/rooveterinaryinc.roo-cline/tasks/`          | API history, UI usage/costs, and model metadata.                                                              |
| **Kilo Code** (`kilo`)                      | Editor `kilocode.kilo-code/tasks/` & `kilo.db`                    | Both extension tasks and standalone Kilo CLI SQLite.                                                          |
| **Factory Droid** (`droid`)                 | `~/.factory/sessions/**/*.jsonl`                                  | Transcripts plus `<stem>.settings.json` usage fallback.                                                       |
| **Kiro** (`kiro`)                           | `~/.kiro/sessions/cli/**/*.jsonl` & `data.sqlite3`                | JSONL and multi-conversation `conversations_v2` SQLite.                                                       |
| **Mistral Vibe** (`vibe`)                   | `$VIBE_HOME/logs/session/*/`                                      | `messages.jsonl` + `meta.json` tokens & embedded cost.                                                        |
| **Crush** (`crush`)                         | `~/.local/share/crush/crush.db` or `.crush/crush.db`              | Read-only SQLite with project path inference from `.crush/`.                                                  |
| **OpenHands** (`openhands`)                 | `~/.openhands/conversations/`                                     | `base_state.json` metrics + `events/*.json` transcripts.                                                      |
| **OpenClaw** (`openclaw`)                   | `${OPENCLAW_STATE_DIR:-~/.openclaw}/agents/*/sessions/**`         | Classic transcripts + trajectory sidecars.                                                                    |

A provider is indexed only if its data directory exists, so you never need to
opt in — install Codex, Copilot, Pi, or OpenClaw and scriber picks them up on the next sync.

## Additional session directories

Extra roots are additive for every provider. Default discovery remains enabled.
Store persistent JSON configuration at `~/.scriber/config.json` (or
`$SCRIBER_DIR/config.json`):

```json
{
  "providers": {
    "omp": { "session_dirs": ["/path/to/sessions", "~/other/sessions"] },
    "codex": { "session_dirs": ["/path/to/rollouts"] },
    "opencode": { "session_dirs": ["/path/to/opencode-data"] }
  }
}
```

Select another file with `--config FILE` or `SCRIBER_CONFIG`. A CLI file selection
wins over the environment variable. Relative directories resolve beside the
configuration file; `~` expands to your home. Unknown providers and misspelled
configuration keys are rejected.

For one-off additions, repeat the global flag:

```bash
scriber --session-dir omp=/path/to/sessions --session-dir pi=/other/transcripts sync
scriber --config ./sources.json sessions --provider omp,opencode --json
scriber sync --status --json
```

CLI directories resolve from the current working directory and add to configured
ones. `providers --json` includes every `root_dirs` entry. Changing the list
invalidates the five-minute discovery window immediately. Overlapping directories
and symlink aliases are deduplicated by canonical file path; symlink directory
cycles are skipped. Removing a source retains its indexed history.

Extra directories contain transcripts recursively, without requiring a provider's
usual parent-directory layout. Copilot CLI discovers `events.jsonl`; VS Code
Copilot accepts `.json` and `.jsonl` sessions. OpenCode directories contain
`opencode.db` or legacy `storage/` (a direct database path is also accepted).
Gemini accepts its data root or a directory containing sessions. Cline and Roo accept
individual task directories, task trees, or their data parent; Cline also reads SDK
session artifact trees. VS Code, Insiders, and VSCodium default locations are included. Set the provider
correctly: scriber uses that provider's parser rather than guessing file formats.
Extra directories apply to indexed commands; Claude `--no-index` continues to scan
its standard transcript storage.

## The index is additive

scriber's index is **retentive, not a cache**. When you archive or delete a
session from disk, its indexed data is kept — flagged as no longer on disk, but
still counted in cost, search, and history. Schema upgrades migrate in place
(they never drop tables), so your usage history survives across versions.

The only command that discards retained data is `scriber sync --rebuild`, which
wipes and rebuilds from whatever is currently on disk.

Use `--on-disk-only` on a report to exclude retained/archived sessions and see
just what's live on disk right now.

## Filtering flags

Every reporting command (`sessions`, `cost`, `search`, `tools`, `models`,
`turns`, `prs`, `files`) accepts the same cross-cutting filters:

| Flag                                                                                                   | Effect                                                                          |
| ------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------- |
| `--provider <claude\|codex\|copilot\|copilot-vscode\|pi\|omp\|gemini\|opencode\|cline\|roo\|openclaw>` | Restrict to one or more providers. Repeatable or comma-separated. Default: all. |
| `--project <substr>`                                                                                   | Filter by project path substring.                                               |
| `--model <substr>`                                                                                     | Filter by model (e.g. `opus`, `gpt-5`).                                         |
| `--since <when>`                                                                                       | Only sessions at/after this time.                                               |
| `--until <when>`                                                                                       | Only sessions at/before this time.                                              |
| `--on-disk-only`                                                                                       | Exclude retained sessions whose file was archived or deleted.                   |
| `--json`                                                                                               | Machine-readable output; always includes a `provider` key per row.              |

### Time values

`--since` and `--until` accept three formats:

- **A date** — `2026-01-15` (start of day for `--since`, end of day for `--until`).
- **An RFC3339 timestamp** — `2026-01-15T08:30:00Z`.
- **A relative span** — `7d`, `12h`, `2w`, `30m` (interpreted as "now minus span").

So `--since 30d` means the last 30 days, and `--since 2026-01-01 --until 2026-01-31`
covers all of January.

## Examples

```bash
# How much have I spent on Codex this month?
scriber cost --provider codex --since 30d

# Compare Claude vs Codex cost, this week
scriber cost --provider claude,codex --since 7d

# What would my Copilot usage cost at API rates?
scriber cost --provider copilot --since 30d

# List recent Pi sessions
scriber sessions --provider pi --since 14d

# Search OpenClaw trajectory-backed sessions
scriber search "tool timeout" --provider openclaw --json

# GPT-5 usage across providers
scriber cost --by model --model gpt-5

# Only sessions still on disk, in one project
scriber sessions --project myrepo --on-disk-only
```

## Provider-aware output

- In tables, a **Provider** column appears only when the result set spans more
  than one provider — a Claude-only result stays narrow.
- In `--json`, every row carries a `"provider"` key so scripts are unambiguous.

```bash
scriber cost --by session --json | jq 'group_by(.provider) | map({provider: .[0].provider, cost: (map(.cost_usd) | add)})'
```

## `--no-index`

The `--no-index` fallback scans Claude Code transcripts directly (no database).
It honors `--since`/`--until`/`--model` in memory, but is Claude-only — use the
default indexed path for other providers. Additional directories apply to indexed commands.

## Other harnesses

Cursor, Amp, Windsurf, and Aider are not automatically indexed. Their exported,
cloud-backed, optional-hook, or Markdown histories need separate format adapters;
pointing their files at another provider does not make them compatible.
