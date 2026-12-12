//! Shared CLI usage examples and parse-error hints.

pub const FILTER_FORMATS: &str = "\
Accepted filter formats:
  --since/--until: YYYY-MM-DD, RFC3339, or a relative span like 7d, 12h, 2w, 30m
  --provider: claude, codex, copilot, copilot-vscode, pi, openclaw (repeat the flag or comma-separate values)
  --model: substring match, for example opus or gpt-5";

pub const SESSIONS_EXAMPLES: &str = "\
Examples:
  scriber sessions --since 7d
  scriber sessions --provider claude,codex --limit 10
  scriber sessions --project scriber --file src/main.rs";

pub const COST_EXAMPLES: &str = "\
Examples:
  scriber cost --since 30d
  scriber cost --per-session --provider codex --model gpt-5
  scriber cost --provider copilot --since 30d
  scriber cost --project scriber --json";

pub const SEARCH_EXAMPLES: &str = "\
Examples:
  scriber search \"panic\" --since 7d
  scriber search \"release please\" --provider claude --case-sensitive
  scriber search \"migration\" --role assistant --tool Bash --context 1
  scriber search \"todo\" --project scriber --file src/ --json";

pub const TOOLS_EXAMPLES: &str = "\
Examples:
  scriber tools --since 2w
  scriber tools --per-session --provider claude
  scriber tools --model opus --limit 15";

pub const WATCH_HELP: &str = "\
By default watches ~/.scriber/debug/latest.log. Claude Code does not
write to that path on its own. Point Claude Code there per invocation:

  claude --debug-file ~/.scriber/debug/latest.log

Each new `claude` invocation truncates the file; watch detects this
and prints a new-session separator. The directory is created on first
run, so you can start `scriber watch` before launching claude.

Examples:
  scriber watch
  scriber watch --follow /tmp/my-claude.log
  scriber watch --raw";

pub const SUMMARY_EXAMPLES: &str = "\
Accepted values:
  --plan api
  --plan flat-monthly:USD, for example flat-monthly:250

Examples:
  scriber summary
  scriber summary --provider openclaw --json
  scriber summary --plan flat-monthly:250
  scriber summary --json";

pub const SESSION_EXAMPLES: &str = "\
Examples:
  scriber session abc12345
  scriber session scriber --project utensils
  scriber session abc12345 --json";

pub const EXPORT_EXAMPLES: &str = "\
Accepted values:
  --format markdown
  --format json

Examples:
  scriber export abc12345
  scriber export scriber --format json --output session.json
  scriber export abc12345 --project utensils";

pub const INDEX_EXAMPLES: &str = "\
Examples:
  scriber index
  scriber index --status
  scriber index --prune-retained-days 180 --vacuum
  scriber index --force";

pub const PROVIDERS_EXAMPLES: &str = "\
Examples:
  scriber providers
  scriber providers --json
  scriber providers --deep
  scriber providers --provider codex,openclaw";

pub const TIMELINE_EXAMPLES: &str = "\
Examples:
  scriber timeline --since 30d
  scriber timeline --weekly --limit 12
  scriber timeline --provider codex --json";

pub const BUDGET_EXAMPLES: &str = "\
Examples:
  scriber budget --monthly 250
  scriber budget --monthly 50 --provider codex --json
  scriber budget --monthly 250 --since 30d";

pub const ACTIVITY_EXAMPLES: &str = "\
Examples:
  scriber activity --since 24h
  scriber activity --limit 10
  scriber activity --provider claude,codex --json";

pub const TURNS_EXAMPLES: &str = "\
Examples:
  scriber turns --since 7d
  scriber turns --provider claude --limit 10
  scriber turns --project scriber --json";

pub const PRS_EXAMPLES: &str = "\
Examples:
  scriber prs --since 30d
  scriber prs --project scriber
  scriber prs --provider claude --json";

pub const FILES_EXAMPLES: &str = "\
Examples:
  scriber files --since 14d
  scriber files --path src/ --project scriber
  scriber files --provider claude,codex --json";

pub const MODELS_EXAMPLES: &str = "\
Examples:
  scriber models --since 7d
  scriber models --provider claude,codex
  scriber models --model opus --json";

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
  scriber update
  scriber update --version v0.2.0 --force";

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
  scriber skills install --global --target codex
  scriber skills generate --target claude-code,agents-md --force";

pub const SKILLS_GENERATE_EXAMPLES: &str = "\
Accepted targets:
  claude-code, codex, pi, openclaw, agents-md, plugin, all

Examples:
  scriber skills generate
  scriber skills generate --target codex --dir .
  scriber skills generate --target claude-code,agents-md --force";

pub const SKILLS_INSTALL_EXAMPLES: &str = "\
Accepted targets:
  claude-code, codex, pi, openclaw, agents-md, plugin, all

Examples:
  scriber skills install
  scriber skills install --global --target codex
  scriber skills install --target claude-code --force";

pub fn examples_for_bin(bin: &str) -> Option<&'static str> {
    match bin.strip_prefix("scriber ").unwrap_or(bin) {
        "sessions" => Some(SESSIONS_EXAMPLES),
        "cost" => Some(COST_EXAMPLES),
        "search" => Some(SEARCH_EXAMPLES),
        "tools" => Some(TOOLS_EXAMPLES),
        "watch" => Some(WATCH_HELP),
        "summary" => Some(SUMMARY_EXAMPLES),
        "session" => Some(SESSION_EXAMPLES),
        "export" => Some(EXPORT_EXAMPLES),
        "index" => Some(INDEX_EXAMPLES),
        "providers" => Some(PROVIDERS_EXAMPLES),
        "timeline" => Some(TIMELINE_EXAMPLES),
        "budget" => Some(BUDGET_EXAMPLES),
        "activity" => Some(ACTIVITY_EXAMPLES),
        "turns" => Some(TURNS_EXAMPLES),
        "prs" => Some(PRS_EXAMPLES),
        "files" => Some(FILES_EXAMPLES),
        "models" => Some(MODELS_EXAMPLES),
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
        "sessions"
            | "cost"
            | "search"
            | "tools"
            | "turns"
            | "prs"
            | "files"
            | "models"
            | "providers"
            | "timeline"
            | "budget"
            | "activity"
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
