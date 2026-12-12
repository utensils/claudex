//! Shared CLI usage examples and parse-error hints.

pub const FILTER_FORMATS: &str = "\
Accepted filter formats:
  --since/--until: YYYY-MM-DD, RFC3339, today/yesterday/mtd, or a span like 7d, 12h, 2w, 1mo
  --provider: claude, codex, copilot, copilot-vscode, openclaw, pi, omp, gemini, opencode,
              cline, roo, antigravity, cursor, goose, zed, kilo, droid, kiro, vibe, crush,
              openhands (repeatable or comma-separated)
  --model: substring match, for example opus, sonnet, gpt-6, or gemini-4";

pub const ROOT_EXAMPLES: &str = "\
Examples:
  scriber                              # Instant 7-day executive dashboard
  scriber projects --worktrees         # Canonical repos with rolled-up worktrees
  scriber cost --by model --since 30d  # Spend & tokens by model
  scriber cost --budget 250            # Monthly budget pacing
  scriber search \"migration\" -l 10     # Full-text search across all 21 providers
  scriber stats --prs --since 30d      # Sessions linked to GitHub PRs
  scriber sync --status                # Read-only provider & index health";

pub const PROJECTS_EXAMPLES: &str = "\
Examples:
  scriber projects
  scriber projects --worktrees --since 30d
  scriber projects --project scriber --worktrees
  scriber projects --provider claude,codex,antigravity --json";

pub const SESSIONS_EXAMPLES: &str = "\
Examples:
  scriber sessions --since 7d
  scriber sessions --provider claude,codex,antigravity --limit 10
  scriber sessions --project scriber --file src/main.rs";

pub const SHOW_EXAMPLES: &str = "\
Examples:
  scriber show abc12345
  scriber show abc12345 --messages
  scriber show scriber --project utensils --provider antigravity
  scriber show abc12345 --json";

pub const SEARCH_EXAMPLES: &str = "\
Examples:
  scriber search \"panic\" --since 7d
  scriber search \"release please\" --provider claude --case-sensitive
  scriber search \"migration\" --role assistant --tool Bash --context 1
  scriber search \"todo\" --project scriber --file src/ --json";

pub const COST_EXAMPLES: &str = "\
Accepted --by values:
  project (default), model, provider, session, day, week

Examples:
  scriber cost --since 30d
  scriber cost --by model --since 30d
  scriber cost --by provider --json
  scriber cost --by session --provider codex --model gpt-5
  scriber cost --by week --limit 12
  scriber cost --budget 250
  scriber cost --plan flat-monthly:250";

pub const STATS_EXAMPLES: &str = "\
Views (default: overall summary):
  --tools       Tool call frequencies (combine with --per-session)
  --files       Most frequently modified files (filter with --path)
  --prs         Sessions linked to GitHub pull requests
  --turns       Per-turn duration percentiles (avg, p50, p95, max)
  --timeline    Daily usage trend (add --weekly for weekly buckets)
  --activity    Recent sessions, PRs, hot files, and slowest projects

Examples:
  scriber stats
  scriber stats --canonical
  scriber stats --plan flat-monthly:250
  scriber stats --tools --canonical --since 2w
  scriber stats --files --path src/ --project scriber
  scriber stats --prs --since 30d --json
  scriber stats --timeline --weekly --limit 12
  scriber stats --activity --since 24h";

pub const EXPORT_EXAMPLES: &str = "\
Accepted formats:
  --format markdown (default)
  --format json (or --json)

Examples:
  scriber export abc12345
  scriber export scriber --json --output session.json
  scriber export abc12345 --project utensils";

pub const SYNC_EXAMPLES: &str = "\
Examples:
  scriber sync
  scriber sync --status
  scriber sync --status --deep --json
  scriber sync --merge /path/to/other-machine/index.db
  scriber sync --prune 180 --vacuum
  scriber sync --rebuild";

pub const MCP_HELP: &str = "\
Starts a read-only Model Context Protocol (MCP) server over stdio JSON-RPC 2.0.
Exposes structured tools (`scriber_search`, `scriber_show`, `scriber_projects`,
`scriber_sessions`, `scriber_cost`, `scriber_stats`) so coding harnesses can
query local cross-agent session history directly.

Example Claude Code / Cursor MCP config:
  {
    \"mcpServers\": {
      \"scriber\": { \"command\": \"scriber\", \"args\": [\"mcp\"] }
    }
  }";

pub const WATCH_HELP: &str = "\
By default watches ~/.scriber/debug/latest.log. Claude Code does not
write to that path on its own. Point Claude Code there per invocation:

  claude --debug-file ~/.scriber/debug/latest.log

Each new `claude` invocation truncates the file; watch detects this
and prints a new-session separator. Optional budget alerting checks
current-month spend against thresholds (default 75%, 90%, 100%) and
fires each threshold at most once per calendar month.

Examples:
  scriber watch
  scriber watch --follow /tmp/my-claude.log
  scriber watch --budget 250 --notify
  scriber watch --check-alerts --budget 250 --alert-cmd 'echo \"$SCRIBER_ALERT_USED_PCT%\"'
  scriber watch --check-alerts --json";

pub const UPDATE_HELP: &str = "\
Upgrade scriber in place when installed by install.sh. For other install
sources the command prints the right upgrade recipe and exits:

  Nix:          nix profile upgrade scriber   (or flake update)
  cargo:        cargo install scriber-cli --version X.Y.Z --force
  Homebrew:     brew upgrade scriber
  pacman (AUR): paru -Syu scriber-bin         (or yay / vanilla pacman)

The latest tag is resolved by following the /releases/latest redirect, so
this command does not hit api.github.com and cannot be rate-limited.

Examples:
  scriber update --check
  scriber update --check --json
  scriber update
  scriber update --version v0.17.0 --force";

pub const COMPLETIONS_HELP: &str = "\
Accepted shells:
  bash, zsh, fish, elvish, powershell

Examples:
  source <(scriber completions zsh)
  scriber completions fish | source
  scriber completions bash";

pub const SKILLS_EXAMPLES: &str = "\
Examples:
  scriber skills generate
  scriber skills install --global --target agents
  scriber skills generate --target claude-code,antigravity,cursor --force";

pub const SKILLS_GENERATE_EXAMPLES: &str = "\
Accepted targets:
  claude-code, agents (alias: codex), antigravity, gemini, opencode,
  copilot, cursor, omp, pi, openclaw, agents-md, plugin, all

Examples:
  scriber skills generate
  scriber skills generate --target agents --dir .
  scriber skills generate --target claude-code,antigravity,agents-md --force";

pub const SKILLS_INSTALL_EXAMPLES: &str = "\
Accepted targets:
  claude-code, agents (alias: codex), antigravity, gemini, opencode,
  copilot, cursor, omp, pi, openclaw, agents-md, plugin, all

Examples:
  scriber skills install
  scriber skills install --global --target antigravity
  scriber skills install --target claude-code --force";

pub fn examples_for_bin(bin: &str) -> Option<&'static str> {
    match bin.strip_prefix("scriber ").unwrap_or(bin) {
        "projects" => Some(PROJECTS_EXAMPLES),
        "sessions" => Some(SESSIONS_EXAMPLES),
        "show" => Some(SHOW_EXAMPLES),
        "search" => Some(SEARCH_EXAMPLES),
        "cost" => Some(COST_EXAMPLES),
        "stats" => Some(STATS_EXAMPLES),
        "export" => Some(EXPORT_EXAMPLES),
        "sync" => Some(SYNC_EXAMPLES),
        "mcp" => Some(MCP_HELP),
        "watch" => Some(WATCH_HELP),
        "update" => Some(UPDATE_HELP),
        "completions" => Some(COMPLETIONS_HELP),
        "skills" => Some(SKILLS_EXAMPLES),
        "skills generate" => Some(SKILLS_GENERATE_EXAMPLES),
        "skills install" => Some(SKILLS_INSTALL_EXAMPLES),
        _ => None,
    }
}

pub fn uses_shared_filters(bin: &str) -> bool {
    matches!(
        bin.strip_prefix("scriber ").unwrap_or(bin),
        "projects" | "sessions" | "search" | "cost" | "stats" | "sync"
    )
}

pub fn error_help_for(bin: &str) -> String {
    let mut out = String::new();
    if uses_shared_filters(bin) {
        out.push_str("\n\n");
        out.push_str(FILTER_FORMATS);
    }
    if let Some(examples) = examples_for_bin(bin) {
        out.push_str("\n\n");
        out.push_str(examples);
    }
    out
}
