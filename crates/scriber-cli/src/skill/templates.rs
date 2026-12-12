//! Content templates for the scriber agent skill.
//!
//! One shared markdown body is wrapped in target-specific frontmatter so each
//! harness gets a header it understands:
//! - Claude Code / Codex / Pi / OpenClaw: `SKILL.md` (YAML frontmatter + markdown)
//! - AGENTS.md: plain markdown wrapped in idempotency markers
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
    /// OpenAI Codex CLI: minimal Agent Skills subset.
    Codex,
    /// Pi coding agent: Agent Skills subset plus `allowed-tools`.
    Pi,
    /// OpenClaw: Agent Skills frontmatter, project/global `skills/` layout.
    OpenClaw,
}

/// One-line skill description, reused by every frontmatter generator.
pub fn description() -> &'static str {
    "Query, search, and analyze Claude Code, OpenAI Codex, GitHub Copilot, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, and OpenClaw sessions using the scriber CLI. \
Use when asked about session history, token costs, tool usage, search past conversations, export \
sessions, or inspect agent activity across providers and projects."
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
        r#"# scriber — multi-provider agent session analytics

scriber indexes the local session transcripts of eleven coding agents into a
SQLite database at `~/.scriber/index.db` and reports across all of them:

- **Claude Code** — `~/.claude/projects/**.jsonl`
- **OpenAI Codex** — `~/.codex/sessions/**` and `~/.codex/archived_sessions/`
- **GitHub Copilot CLI** — `~/.copilot/session-state/*/events.jsonl`
- **VS Code Copilot Chat** — VS Code `workspaceStorage/*/chatSessions/` (stable + Insiders)
- **Pi** — `~/.pi/agent/sessions/**`
- **OMP** — `~/.omp/agent/sessions/**` (including nested subagents and model-usage records)
- **Gemini CLI** — `~/.gemini/tmp/**/chats/session-*`
- **OpenCode** — `~/.local/share/opencode/opencode.db` or legacy `storage/`
- **Cline** — `~/.cline/data/sessions/` and VS Code extension tasks
- **Roo Code** — VS Code extension tasks (`roo`)
- **OpenClaw** — `${{OPENCLAW_STATE_DIR:-~/.openclaw}}/agents/*/sessions/`

Every reporting command spans all eleven providers by default. The index is
**additive**: sessions archived or deleted from disk are retained, so historical
usage never disappears.

## Commands

{command_list}

Run `scriber <command> --help` for full flags.

## Filtering

| Flag | Effect |
| --- | --- |
| `--provider <claude\|codex\|copilot\|copilot-vscode\|pi\|omp\|gemini\|opencode\|cline\|roo\|openclaw>` | Restrict indexed reports to provider(s); repeatable or comma-separated. Default: all. |
| `--model <substr>` | Filter indexed reports by model (e.g. `opus`, `gpt-5`). |
| `--since <when>` / `--until <when>` | Date range. Accepts `YYYY-MM-DD`, RFC3339, or a relative span (`7d`, `12h`, `2w`). |
| `--on-disk-only` | Exclude retained sessions whose file was archived/deleted. |
| `--project <substr>` | Filter by project path substring on commands that expose project scoping. |
| `--json` | Machine-readable output. Row-oriented reports include a `provider` key per row. |
| `--no-index` | Scan Claude transcripts directly; this rejects non-Claude providers. |

Provider/date/model filters work on indexed reporting commands including
`summary`, `sessions`, `cost`, `tools`, `models`, `search`, `turns`, `prs`, and
`files`. Session drill-down resolves every provider through indexed
records. Use `--no-index` only for Claude transcript recovery/debugging.

## Additional session directories

Defaults remain enabled. Add directories with repeatable global
`--session-dir PROVIDER=PATH`, for example `scriber --session-dir omp=/path/to/sessions index`.
Or use `~/.scriber/config.json` (`$SCRIBER_DIR/config.json` when overridden),
`SCRIBER_CONFIG`, or global `--config FILE`. The JSON format is
`{{"providers":{{"omp":{{"session_dirs":["/path/to/sessions"]}}}}}}`.
Relative config paths resolve beside the config file; CLI paths resolve from
cwd; `~` expands. All providers accept extra roots. OpenCode roots contain
`opencode.db` or legacy `storage/`; Cline/Roo roots contain task or session trees; other roots contain transcripts recursively.
`scriber providers --json` reports `root_dirs`; `scriber index` syncs immediately.
Extra directories affect indexed commands; `--no-index` scans only default Claude storage.

## When to use

- "How much have I spent on Codex this month?" → `scriber cost --provider codex --since 30d`
- "What would my Copilot usage cost at API rates?" → `scriber cost --provider copilot --since 30d`
- "List my recent Pi sessions" → `scriber sessions --provider pi`
- "Search OpenClaw trajectory-backed sessions" → `scriber search "tool timeout" --provider openclaw --json`
- "Find where I discussed schema migrations" → `scriber search "schema migration"`
- "What did session e1a2f4 do?" → `scriber session e1a2f4`
- "Overall dashboard" → `scriber summary`
- "Model cost breakdown across providers" → `scriber models`

## Output for agents

Add `--json` to reporting commands for stable, scriptable output. For exports,
use `scriber export SESSION --format json` instead. Each row
carries a `"provider"` key so results are unambiguous across providers. Cost is
in USD; Pi/OMP/OpenCode/OpenClaw sessions report the provider's own per-message cost when
available (local models are $0), Claude/Codex/Copilot are priced from a built-in
per-model table (Copilot is subscription-billed, so its USD figure is an
API-equivalent estimate; VS Code Copilot Chat stores no token counts and
reports $0).

## Notes

- The index refreshes automatically (staleness window 5 min); `scriber index`
  forces a sync, `scriber index --force` wipes and rebuilds (the only path that
  discards retained data).
- Worktree sessions roll up to their parent project; Claude subagent transcripts
  roll up to their parent session.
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
        Flavor::Codex => format!("---\nname: scriber\ndescription: {description}\n---\n"),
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
## scriber — agent session analytics

Use the `scriber` CLI to query and analyze local Claude Code, OpenAI Codex,
GitHub Copilot (CLI + VS Code), Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, and OpenClaw session transcripts: token
cost, tool usage, full-text search, per-session drill-down, and exports —
across all eleven providers from one index.

- **Spans providers by default;** narrow with `--provider claude|codex|copilot|copilot-vscode|pi|omp|gemini|opencode|cline|roo|openclaw`.
- **Filter** with `--project`, `--model`, `--since`/`--until` (`7d`/`2w`/dates).
- **JSON for agents:** add `--json`; every row carries a `provider` key.
- The index is additive — archived/deleted sessions are retained.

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
        "keywords": ["claude-code", "codex", "copilot", "pi", "openclaw", "cli", "agents", "sessions"],
    });
    serde_json::to_string_pretty(&manifest).unwrap_or_default()
}
