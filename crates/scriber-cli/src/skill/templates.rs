//! Content templates for the scriber agent skill.
//!
//! One shared markdown body is wrapped in target-specific frontmatter so each
//! harness gets a header it understands:
//! - Claude Code: `SKILL.md` with `allowed-tools`, `argument-hint`, `license`
//! - Pi / OMP: `SKILL.md` with `allowed-tools` and `license`
//! - Agent Skills standard (Agents/Codex, Antigravity/Gemini, OpenCode, Copilot, Cursor, OpenClaw):
//!   minimal Agent Skills frontmatter (`name` + `description`)
//! - `AGENTS.md`: plain markdown wrapped in idempotency markers
//! - Claude Code plugin: `plugin.json` (JSON manifest, no frontmatter)
//!
//! `command_list` is derived from the live clap command tree so the skill never
//! drifts from the real CLI.

/// Markers bounding the scriber block inside a shared `AGENTS.md`, so the block
/// is replaced in place rather than duplicated on re-runs.
pub const AGENTS_START: &str = "<!-- scriber:start -->";
pub const AGENTS_END: &str = "<!-- scriber:end -->";

/// Frontmatter flavor for a generated `SKILL.md`.
#[derive(Debug, Clone, Copy)]
pub enum Flavor {
    /// Claude Code: supports `allowed-tools` + `argument-hint`.
    ClaudeCode,
    /// Shared Agent Skills standard (Codex, Antigravity, Gemini, OpenCode, Copilot, Cursor).
    AgentSkills,
    /// Pi / OMP coding agent: Agent Skills subset plus `allowed-tools`.
    Pi,
    /// OpenClaw: Agent Skills frontmatter, project/global `skills/` layout.
    OpenClaw,
}

/// Intent-rich skill description reused by every frontmatter generator.
pub fn description() -> &'static str {
    "Query, search, and analyze local coding-agent sessions across 21 harnesses \
(Claude Code, OpenAI Codex, Antigravity, Cursor, GitHub Copilot, VS Code Copilot, Goose, Zed, \
Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, Kilo Code, Factory Droid, Kiro, Mistral Vibe, \
Crush, OpenHands, and OpenClaw) using the scriber CLI. Use whenever asked about past sessions, \
token or USD spend, monthly budgets, model or provider breakdowns, worktree-rolled-up project \
activity, searching past conversations, linked GitHub PRs, frequently modified files, tool usage, \
or exporting transcripts."
}

/// A concise, always-accurate list of top-level commands, derived from the clap
/// command tree so it never drifts from the real CLI.
pub fn command_list(root: &clap::Command) -> String {
    let mut lines = Vec::new();
    for sub in root.get_subcommands() {
        if sub.is_hide_set() {
            continue;
        }
        let name = sub.get_name();
        let about = sub
            .get_about()
            .map(|about| about.to_string())
            .unwrap_or_default();
        lines.push(format!("- `scriber {name}` — {about}"));
    }
    lines.join("\n")
}

/// The shared markdown body (everything after the frontmatter).
fn body(command_list: &str) -> String {
    format!(
        r#"# scriber — Multi-Provider Coding Agent Analytics

`scriber` indexes local transcripts from **21 coding-agent harnesses** into an
additive, zstd-compressed SQLite + FTS5 index at `~/.scriber/index.db` and
normalizes git worktrees, subdirectories, and remotes into canonical projects.

## Supported Providers (21)

`claude`, `codex`, `copilot`, `copilot-vscode`, `openclaw`, `pi`, `omp`,
`gemini`, `opencode`, `cline`, `roo`, `antigravity`, `cursor`, `goose`, `zed`,
`kilo`, `droid`, `kiro`, `vibe`, `crush`, `openhands`.

Every reporting command spans all enabled providers by default. Sessions
deleted or archived on disk are **retained** in the index (`present_on_disk=0`).

## Decision Tree — Pick the Right Command

| User Question | Command |
| --- | --- |
| "Give me a quick overview of recent work" | `scriber` (bare dashboard) or `scriber stats --json` |
| "Which projects/repos am I spending time and money on?" | `scriber projects --since 30d --json` |
| "Show worktrees rolled up under a repo" | `scriber projects --project <name> --worktrees` |
| "List recent sessions (optionally by provider/file)" | `scriber sessions --since 7d --limit 20 --json` |
| "Inspect one session in detail (or read its messages)" | `scriber show <id-prefix> --messages --json` |
| "Where did we discuss `<topic>`?" | `scriber search "<query>" --context 1 --limit 15 --json` |
| "Exact case-sensitive search across all providers" | `scriber search "<ExactSymbol>" --case-sensitive --json` |
| "How much did I spend by project / model / provider / day / week?" | `scriber cost --by <project\|model\|provider\|session\|day\|week> --since 30d --json` |
| "Am I on track for my monthly budget?" | `scriber cost --budget 250 --json` (or bare `--budget` if configured) |
| "Flat-monthly subscription leverage" | `scriber stats --plan flat-monthly:250 --json` |
| "Most-used tools / hot files / PRs / turn latency / timeline" | `scriber stats --<tools\|files\|prs\|turns\|timeline\|weekly\|activity> --json` (add `--canonical` for cross-harness tool/stop-reason families) |
| "Export a session (even if deleted from disk)" | `scriber export <id-prefix> --json` or `--format markdown` |
| "Check provider health / root dirs (read-only)" | `scriber sync --status --json` (add `--deep` to count parse failures) |
| "Merge another machine's index into this one" | `scriber sync --merge <other-index.db> --json` |
| "Evaluate monthly budget alerts once (cron/CI)" | `scriber watch --check-alerts --budget 250 --json` |
| "Run scriber as an MCP server for coding agents" | `scriber mcp` (stdio JSON-RPC 2.0 server; configure in harness MCP settings) |

## Commands

{command_list}

Run `scriber <command> --help` for full flags.

## Shared Filter Flags

| Flag | Effect |
| --- | --- |
| `--provider <id[,id...]>` | Restrict to one or more of the 21 provider IDs (repeatable or comma-separated). |
| `--model <substr>` | Substring match on model ID (e.g. `opus`, `sonnet`, `gpt-6`, `gemini-4`). |
| `--since <when>` / `--until <when>` | Accepts `YYYY-MM-DD`, RFC3339, `today`, `yesterday`, `mtd`, or spans (`7d`, `12h`, `2w`, `1mo`). |
| `--project <substr>` | Substring match on project path (also matches raw CWD and git remote in `projects`; supported on `projects`, `sessions`, `show`, `search`, `cost` except `--by day\|week`, `stats` with `--tools`/`--files`/`--prs`/`--turns`, and `export`). |
| `--on-disk-only` | Exclude retained sessions whose source file was archived/deleted. |
| `--json` | Stable machine-readable JSON output for agents and scripts. |
| `--no-index` | Scan Claude Code transcripts directly (rejects non-Claude providers). |

## Configuration & Extra Sources

- Repeatable global `--session-dir PROVIDER=PATH` adds extra directories without replacing defaults.
- `~/.scriber/config.json` (or `$SCRIBER_CONFIG` / `--config FILE`) supports:
  ```json
  {{
    "providers": {{ "codex": {{ "session_dirs": ["/extra/codex"] }} }},
    "projects": {{ "/tmp/ephemeral-wt*": "/Users/me/Projects/main-repo" }},
    "monthly_budget_usd": 250.0,
    "pricing_overrides": {{ "qwen-*": {{ "input_per_mtok": 0.5, "output_per_mtok": 1.5 }} }}
  }}
  ```

## Agent Guardrails

1. **Always pass `--json`** when parsing command output programmatically; avoid scraping human tables.
2. **Never run `scriber watch` (without `--check-alerts`) or `scriber mcp`** inside an agent shell tool — both block waiting on live input.
3. **Never run `scriber sync --rebuild`** unless the user explicitly asks to wipe and rebuild the index (it discards retained off-disk history).
4. **Use `scriber sync --status --json`** for read-only health/provider diagnostics without triggering a sync.
5. **Keep queries bounded** with `--limit` and `--since` on large multi-provider indexes; prefer `scriber show <id>` before `--messages` when metadata suffices.

## Pricing Notes

Providers that emit their own cost (`pi`, `omp`, `opencode`, `kilo`, `vibe`, `crush`, `openhands`, `openclaw`) store `'provider'` costs verbatim. Other providers (`claude`, `codex`, `copilot`, `antigravity`, `cursor`, `goose`, `zed`, `droid`, `kiro`, `gemini`, `cline`, `roo`) are priced from the built-in per-model rate card (local/Ollama/`:free` models price at `$0`; Copilot USD is an API-equivalent estimate; VS Code Copilot Chat lacks token counts and reports `$0`).
"#
    )
}

/// Render a `SKILL.md` with target-specific frontmatter.
pub fn skill_md(flavor: Flavor, command_list: &str) -> String {
    let description = description();
    let frontmatter = match flavor {
        Flavor::ClaudeCode => format!(
            "---\nname: scriber\ndescription: {description}\nargument-hint: [subcommand or query]\nallowed-tools: Bash(scriber:*), Read, Glob, Grep\nlicense: MIT\n---\n"
        ),
        Flavor::AgentSkills => format!("---\nname: scriber\ndescription: {description}\n---\n"),
        Flavor::Pi => format!(
            "---\nname: scriber\ndescription: {description}\nallowed-tools: Bash(scriber:*)\nlicense: MIT\n---\n"
        ),
        Flavor::OpenClaw => format!("---\nname: scriber\ndescription: {description}\n---\n"),
    };
    format!("{frontmatter}\n{}", body(command_list))
}

/// Render the `AGENTS.md` block, wrapped in idempotency markers.
pub fn agents_block(command_list: &str) -> String {
    format!(
        r#"{AGENTS_START}
## scriber — coding agent session analytics

Use the `scriber` CLI to query and analyze local coding-agent transcripts across
21 harnesses (Claude Code, Codex, Antigravity, Cursor, Copilot, Goose, Zed, Pi,
OMP, Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe, Crush, OpenHands,
OpenClaw) with git worktree rollup, FTS5 search, cost/budget analytics, and exports.

- **Always pass `--json`** for machine-readable output; avoid `scriber watch` (blocks) and `scriber sync --rebuild` (destructive).
- **Filter** with `--provider`, `--project`, `--model`, `--since`/`--until` (`today`/`mtd`/`7d`/`2w`/dates).
- **Read-only health check:** `scriber sync --status --json`.

Commands:

{command_list}

Run `scriber --help` or `scriber <command> --help` for full flags.
{AGENTS_END}"#
    )
}

/// Render a Claude Code plugin manifest (`.claude-plugin/plugin.json`).
pub fn plugin_json() -> String {
    let manifest = serde_json::json!({
        "name": "scriber",
        "description": description(),
        "version": env!("CARGO_PKG_VERSION"),
        "author": { "name": "James Brink" },
        "homepage": "https://utensils.io/scriber/",
        "repository": "https://github.com/utensils/scriber",
        "license": "MIT",
        "keywords": ["scriber", "claude-code", "codex", "antigravity", "cursor", "copilot", "pi", "cli", "agents", "sessions"],
    });
    serde_json::to_string_pretty(&manifest).unwrap_or_default()
}
