use std::str::FromStr;

use clap::builder::ValueHint;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};

use scriber::filter::ProviderKind;
use scriber::plan::Plan;
use scriber_cli::cli::{FilterArgs, ProviderArg, SkillCommand};
use scriber_cli::cli_help;
use scriber_cli::commands;
use scriber_cli::commands::cost::CostGroupBy;
use scriber_cli::skill;
use scriber_cli::ui::{self, ColorChoice};

#[derive(Parser)]
#[command(
    name = "scriber",
    about = "Query, search, and analyze coding agent sessions across 21 harnesses",
    version,
    after_long_help = cli_help::ROOT_EXAMPLES
)]
struct Cli {
    /// Control terminal color output
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto, global = true)]
    color: ColorChoice,

    /// Read source directories and project overrides from a JSON configuration file
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<std::path::PathBuf>,

    /// Add a transcript directory (repeatable, PROVIDER=PATH)
    #[arg(long, global = true, value_name = "PROVIDER=PATH")]
    session_dir: Vec<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Canonical project rollup across worktrees, subdirectories, and providers
    #[command(after_long_help = cli_help::PROJECTS_EXAMPLES)]
    Projects {
        /// Filter by project name, path, or git remote (substring match)
        #[arg(short, long)]
        project: Option<String>,
        /// Expand each canonical project to show individual worktrees and paths
        #[arg(long)]
        worktrees: bool,
        /// Maximum number of projects to show
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Browse and filter coding sessions
    #[command(after_long_help = cli_help::SESSIONS_EXAMPLES)]
    Sessions {
        /// Filter by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
        /// Only show sessions that touched a matching file path
        #[arg(long)]
        file: Option<String>,
        /// Maximum number of results to show
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Skip index, scan Claude files directly
        #[arg(long)]
        no_index: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Inspect one session in full detail (tokens, models, tools, files, PRs, messages)
    #[command(after_long_help = cli_help::SHOW_EXAMPLES)]
    Show {
        /// Session ID prefix or project name to inspect
        selector: String,
        /// Filter candidate sessions by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
        /// Restrict candidate sessions to a specific provider
        #[arg(long, value_enum)]
        provider: Option<ProviderArg>,
        /// Include full conversation messages from the compressed index
        #[arg(long)]
        messages: bool,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Skip index, scan Claude files directly
        #[arg(long)]
        no_index: bool,
    },
    /// Full-text search across all indexed session messages
    #[command(after_long_help = cli_help::SEARCH_EXAMPLES)]
    Search {
        /// Text to search for
        query: String,
        /// Filter by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
        /// Maximum number of matching messages to show
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Case-sensitive matching across all providers
        #[arg(long)]
        case_sensitive: bool,
        /// Only match user or assistant messages
        #[arg(long, value_parser = ["user", "assistant"])]
        role: Option<String>,
        /// Only sessions that used a matching tool name
        #[arg(long)]
        tool: Option<String>,
        /// Only sessions that touched a matching file path
        #[arg(long)]
        file: Option<String>,
        /// Only sessions linked to a matching PR URL, repository, or number
        #[arg(long)]
        pr: Option<String>,
        /// Include N neighboring messages before and after each indexed hit
        #[arg(long, default_value = "0")]
        context: usize,
        /// Skip index, scan Claude files directly
        #[arg(long)]
        no_index: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Spend, token, model, and monthly budget analytics
    #[command(after_long_help = cli_help::COST_EXAMPLES)]
    Cost {
        /// Filter by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
        /// Breakdown dimension: project, model, provider, session, day, or week
        #[arg(long, value_enum, default_value_t = CostGroupBy::Project)]
        by: CostGroupBy,
        /// Monthly budget pacing in USD (omit value to use monthly_budget_usd in config.json)
        #[arg(
            long,
            value_name = "USD",
            num_args = 0..=1,
            default_missing_value = "__config_budget__"
        )]
        budget: Option<String>,
        /// Subscription plan (`api` or `flat-monthly:USD`, e.g. `flat-monthly:250`)
        #[arg(long, value_parser = Plan::from_str, default_value = "api")]
        plan: Plan,
        /// Maximum number of results to show
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Skip index, scan Claude files directly
        #[arg(long)]
        no_index: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Activity summary and telemetry (tools, files, PRs, turns, timeline, activity)
    #[command(after_long_help = cli_help::STATS_EXAMPLES)]
    Stats {
        /// Filter by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
        /// Show tool call frequency breakdown
        #[arg(long)]
        tools: bool,
        /// Show most frequently modified files
        #[arg(long)]
        files: bool,
        /// Show sessions linked to GitHub pull requests
        #[arg(long)]
        prs: bool,
        /// Show per-turn duration percentiles (avg, p50, p95, max)
        #[arg(long)]
        turns: bool,
        /// Show daily usage trend (combine with --weekly for weekly buckets)
        #[arg(long)]
        timeline: bool,
        /// Group timeline buckets by week instead of day
        #[arg(long)]
        weekly: bool,
        /// Show recent sessions, PRs, hot files, and slowest projects
        #[arg(long)]
        activity: bool,
        /// Break down --tools per session instead of aggregating
        #[arg(long)]
        per_session: bool,
        /// Normalize harness-specific tool names and stop reasons into canonical families
        #[arg(long)]
        canonical: bool,
        /// Substring filter on modified file paths (used with --files)
        #[arg(long)]
        path: Option<String>,
        /// Subscription plan for summary view (`api` or `flat-monthly:USD`)
        #[arg(long, value_parser = Plan::from_str, default_value = "api")]
        plan: Plan,
        /// Maximum number of results to show
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Skip index, scan Claude files directly
        #[arg(long)]
        no_index: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Export session transcripts to Markdown or JSON (including retained sessions)
    #[command(after_long_help = cli_help::EXPORT_EXAMPLES)]
    Export {
        /// Session ID prefix or project name to export
        selector: String,
        /// Output format: markdown or json
        #[arg(long, value_enum, default_value_t = ExportFormat::Markdown)]
        format: ExportFormat,
        /// Shorthand for `--format json`
        #[arg(long)]
        json: bool,
        /// Write output to a file instead of stdout
        #[arg(short, long, value_hint = ValueHint::FilePath)]
        output: Option<String>,
        /// Filter by project name (substring match on path)
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Sync the session index, inspect provider health, or prune/vacuum the database
    #[command(after_long_help = cli_help::SYNC_EXAMPLES)]
    Sync {
        /// Wipe and rebuild the index from scratch (drops retained off-disk history)
        #[arg(long)]
        rebuild: bool,
        /// Read-only index retention summary and per-provider health table
        #[arg(long)]
        status: bool,
        /// Parse every discovered transcript across providers and count parse failures
        #[arg(long)]
        deep: bool,
        /// Delete retained off-disk sessions older than this many days
        #[arg(long, value_name = "DAYS")]
        prune: Option<u64>,
        /// Merge sessions and compressed messages from another scriber/claudex index.db (read-only)
        #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
        merge: Option<std::path::PathBuf>,
        /// Run SQLite VACUUM after index maintenance
        #[arg(long)]
        vacuum: bool,
        /// Output as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Run a read-only stdio MCP server exposing scriber tools to coding agents
    #[command(after_long_help = cli_help::MCP_HELP)]
    Mcp,
    /// Tail Claude Code's debug log in real time and optionally watch monthly budget alerts
    #[command(after_long_help = cli_help::WATCH_HELP)]
    Watch {
        /// Disable formatting, show raw output
        #[arg(long)]
        raw: bool,
        /// Tail this file instead of ~/.scriber/debug/latest.log
        #[arg(long, value_hint = ValueHint::FilePath)]
        follow: Option<String>,
        /// Monthly budget in USD for spend threshold alerts (defaults to config.json monthly_budget_usd)
        #[arg(long, value_name = "USD")]
        budget: Option<f64>,
        /// Budget percentage threshold(s) to alert on (repeatable or comma-separated, e.g. 75,90,100)
        #[arg(long = "alert-threshold", value_delimiter = ',', value_name = "PCT")]
        alert_thresholds: Vec<f64>,
        /// Shell command to run when a budget threshold is crossed (SCRIBER_ALERT_* env vars set)
        #[arg(long, value_name = "CMD")]
        alert_cmd: Option<String>,
        /// Send native desktop notifications when a budget threshold is crossed
        #[arg(long)]
        notify: bool,
        /// Evaluate monthly budget alerts once and exit (ideal for cron/CI)
        #[arg(long)]
        check_alerts: bool,
        /// Seconds between background budget checks while tailing (default: 300)
        #[arg(long, default_value = "300", value_name = "SECS")]
        alert_interval: u64,
        /// Emit --check-alerts output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Generate or install the scriber agent skill for coding harnesses
    #[command(after_long_help = cli_help::SKILLS_EXAMPLES)]
    Skills {
        #[command(subcommand)]
        command: SkillCommand,
    },
    /// Generate shell completions
    #[command(after_long_help = cli_help::COMPLETIONS_HELP)]
    Completions {
        /// Shell to generate completions for (bash, zsh, fish, elvish, powershell)
        #[arg(value_enum)]
        shell: CompletionShell,
    },
    /// Self-update to the latest scriber release (or a specific tag)
    #[command(after_long_help = cli_help::UPDATE_HELP)]
    Update {
        /// Report whether an update is available without writing to disk
        #[arg(long)]
        check: bool,
        /// Reinstall or downgrade even when the target matches the current version
        #[arg(long)]
        force: bool,
        /// Install a specific tag (e.g. v0.17.0) instead of the latest release
        #[arg(long)]
        version: Option<String>,
        /// Output check/status information as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Debug, ValueEnum)]
enum ExportFormat {
    Markdown,
    Json,
}

impl ExportFormat {
    fn as_str(&self) -> &'static str {
        match self {
            ExportFormat::Markdown => "markdown",
            ExportFormat::Json => "json",
        }
    }
}

impl std::fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Elvish,
    Powershell,
}

impl CompletionShell {
    fn as_str(&self) -> &'static str {
        match self {
            CompletionShell::Bash => "bash",
            CompletionShell::Zsh => "zsh",
            CompletionShell::Fish => "fish",
            CompletionShell::Elvish => "elvish",
            CompletionShell::Powershell => "powershell",
        }
    }
}

/// Restore the default SIGPIPE disposition so `scriber … | head` exits quietly
/// like other Unix tools.
#[cfg(unix)]
fn restore_default_sigpipe() {
    // SAFETY: called first thing in `main`, before any threads exist, with a
    // valid signal number and disposition.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
fn restore_default_sigpipe() {}

fn parse_budget_arg(raw: Option<String>) -> anyhow::Result<Option<Option<f64>>> {
    match raw {
        None => Ok(None),
        Some(s) if s == "__config_budget__" => Ok(Some(None)),
        Some(s) => {
            let val: f64 = s.trim().parse().map_err(|_| {
                anyhow::anyhow!("invalid --budget value {s:?}; expected a positive number")
            })?;
            Ok(Some(Some(val)))
        }
    }
}

fn main() {
    restore_default_sigpipe();
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    let migrated_exe = commands::update::maybe_migrate_legacy_invocation();
    let choice = preparse_color_choice();
    ui::apply_color_choice(choice);
    let cli = Cli::command()
        .color(clap_color_choice(choice))
        .try_get_matches()
        .and_then(|m| <Cli as clap::FromArgMatches>::from_arg_matches(&m));
    let cli = match cli {
        Ok(cli) => cli,
        Err(e) => render_cli_error(e, choice),
    };
    if let Err(error) = scriber::config::configure_cli(cli.config.as_deref(), &cli.session_dir) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
    let result = match cli.command {
        None => commands::dashboard::run(),
        Some(Commands::Projects {
            project,
            worktrees,
            limit,
            json,
            filter,
        }) => filter
            .resolve()
            .and_then(|f| commands::projects::run(project.as_deref(), worktrees, limit, json, &f)),
        Some(Commands::Sessions {
            project,
            file,
            limit,
            json,
            no_index,
            filter,
        }) => filter.resolve().and_then(|f| {
            commands::sessions::run(
                project.as_deref(),
                file.as_deref(),
                limit,
                json,
                no_index,
                &f,
            )
        }),
        Some(Commands::Show {
            selector,
            project,
            provider,
            messages,
            json,
            no_index,
        }) => commands::session::run_show(commands::session::ShowOptions {
            selector: &selector,
            project_filter: project.as_deref(),
            provider_filter: provider.map(|p| ProviderKind::from(p).id()),
            messages,
            json,
            no_index,
        }),
        Some(Commands::Search {
            query,
            project,
            limit,
            json,
            case_sensitive,
            role,
            tool,
            file,
            pr,
            context,
            no_index,
            filter,
        }) => filter.resolve().and_then(|f| {
            commands::search::run(commands::search::SearchCommand {
                query: &query,
                project: project.as_deref(),
                limit,
                json,
                case_sensitive,
                role: role.as_deref(),
                tool: tool.as_deref(),
                file: file.as_deref(),
                pr: pr.as_deref(),
                context,
                no_index,
                filter: &f,
            })
        }),
        Some(Commands::Cost {
            project,
            by,
            budget,
            plan,
            limit,
            json,
            no_index,
            filter,
        }) => parse_budget_arg(budget).and_then(|b| {
            filter.resolve().and_then(|f| {
                commands::cost::run_grouped(commands::cost::CostOptions {
                    project: project.as_deref(),
                    by,
                    budget: b,
                    plan,
                    limit,
                    json,
                    no_index,
                    filter: &f,
                })
            })
        }),
        Some(Commands::Stats {
            project,
            tools,
            files,
            prs,
            turns,
            timeline,
            weekly,
            activity,
            per_session,
            canonical,
            path,
            plan,
            limit,
            json,
            no_index,
            filter,
        }) => filter.resolve().and_then(|f| {
            commands::stats::run(commands::stats::StatsOptions {
                project: project.as_deref(),
                tools,
                files,
                prs,
                turns,
                timeline,
                weekly,
                activity,
                per_session,
                canonical,
                path: path.as_deref(),
                plan,
                limit,
                json,
                no_index,
                filter: &f,
            })
        }),
        Some(Commands::Export {
            selector,
            format,
            json,
            output,
            project,
        }) => {
            let fmt = if json { "json" } else { format.as_str() };
            commands::export::run(&selector, fmt, output.as_deref(), project.as_deref())
        }
        Some(Commands::Sync {
            rebuild,
            status,
            deep,
            prune,
            merge,
            vacuum,
            json,
            filter,
        }) => filter.resolve().and_then(|f| {
            commands::sync::run(commands::sync::SyncOptions {
                rebuild,
                status,
                deep,
                prune_days: prune,
                merge: merge.as_deref(),
                vacuum,
                json,
                filter: &f,
            })
        }),
        Some(Commands::Mcp) => commands::mcp::run(),
        Some(Commands::Watch {
            raw,
            follow,
            budget,
            alert_thresholds,
            alert_cmd,
            notify,
            check_alerts,
            alert_interval,
            json,
        }) => commands::watch::run(commands::watch::WatchOptions {
            raw,
            follow: follow.as_deref(),
            budget,
            alert_thresholds,
            alert_cmd: alert_cmd.as_deref(),
            notify,
            check_alerts,
            alert_interval_secs: alert_interval,
            json,
        }),
        Some(Commands::Skills { command }) => skill::execute(command, &Cli::command()),
        Some(Commands::Completions { shell }) => generate_completions(shell.as_str()),
        Some(Commands::Update {
            check,
            force,
            version,
            json,
        }) => commands::update::run(check, force, version, json, migrated_exe),
    };
    if let Err(e) = result {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn preparse_color_choice() -> ColorChoice {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--color=") {
            return parse_color(val).unwrap_or(ColorChoice::Auto);
        }
        if arg == "--color"
            && let Some(val) = args.next()
        {
            return parse_color(&val).unwrap_or(ColorChoice::Auto);
        }
    }
    ColorChoice::Auto
}

fn parse_color(s: &str) -> Option<ColorChoice> {
    match s {
        "always" => Some(ColorChoice::Always),
        "never" => Some(ColorChoice::Never),
        "auto" => Some(ColorChoice::Auto),
        _ => None,
    }
}

fn clap_color_choice(c: ColorChoice) -> clap::ColorChoice {
    match c {
        ColorChoice::Always => clap::ColorChoice::Always,
        ColorChoice::Never => clap::ColorChoice::Never,
        ColorChoice::Auto => clap::ColorChoice::Auto,
    }
}

fn render_cli_error(err: clap::Error, choice: ColorChoice) -> ! {
    use clap::error::ErrorKind;

    if matches!(
        err.kind(),
        ErrorKind::DisplayHelp
            | ErrorKind::DisplayVersion
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        err.exit();
    }

    let code = err.exit_code();
    let mut cmd = Cli::command().color(clap_color_choice(choice));
    cmd.build();
    let mut scoped = resolve_invoked_command(&cmd).clone();
    let bin = scoped
        .get_bin_name()
        .unwrap_or_else(|| scoped.get_name())
        .to_string();
    let usage = scoped.render_usage().to_string();

    let mut out = strip_help_footer(&err.render().to_string());
    if !out.contains("Usage:") {
        out.push_str("\n\n");
        out.push_str(usage.trim_end());
    }
    out.push_str(&cli_help::error_help_for(&bin));
    out.push_str(&format!("\n\nFor more information, try '{bin} --help'."));

    eprintln!("{out}");
    std::process::exit(code);
}

/// Walk argv to find the deepest subcommand the user actually invoked, skipping
/// global flags and their value arguments (`--color`, `--config`, `--session-dir`).
fn resolve_invoked_command(cmd: &clap::Command) -> &clap::Command {
    let mut current = cmd;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--color" | "--config" | "--session-dir") {
            let _ = args.next();
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        match current.find_subcommand(&arg) {
            Some(sub) => current = sub,
            None => break,
        }
    }
    current
}

fn strip_help_footer(rendered: &str) -> String {
    match rendered.find("For more information") {
        Some(pos) => rendered[..pos].trim_end().to_string(),
        None => rendered.trim_end().to_string(),
    }
}

fn generate_completions(shell: &str) -> anyhow::Result<()> {
    if shell == "zsh" {
        let bin = std::env::args()
            .next()
            .unwrap_or_else(|| "scriber".to_string());
        print!(
            r##"#compdef scriber
function _clap_dynamic_completer_scriber() {{
    local _CLAP_COMPLETE_INDEX=$(expr $CURRENT - 1)
    local _CLAP_IFS=$'\n'

    # File-path flags: fall back to zsh native _files for tilde expansion,
    # directory traversal, and proper path completion.
    local prev_word="${{words[$(( CURRENT - 1 ))]}}"
    case "$prev_word" in
        --output|-o|--follow|--config)
            _files
            return
            ;;
    esac

    local completions=("${{(@f)$( \
        _CLAP_IFS="$_CLAP_IFS" \
        _CLAP_COMPLETE_INDEX="$_CLAP_COMPLETE_INDEX" \
        COMPLETE="zsh" \
        {bin} -- "${{words[@]}}" 2>/dev/null \
    )}}")

    if [[ -n $completions ]]; then
        local -a flags=()
        local -a values=()
        local completion
        for completion in $completions; do
            local value="${{completion%%:*}}"
            if [[ "$value" == -* ]]; then
                flags+=("$completion")
            elif [[ "$value" == */ ]]; then
                local dir_no_slash="${{value%/}}"
                if [[ "$completion" == *:* ]]; then
                    local desc="${{completion#*:}}"
                    values+=("$dir_no_slash:$desc")
                else
                    values+=("$dir_no_slash")
                fi
            else
                values+=("$completion")
            fi
        done

        if [[ "${{words[$CURRENT]}}" == -* ]]; then
            [[ -n $flags ]] && _describe 'options' flags
        else
            [[ -n $values ]] && _describe 'values' values
        fi
    fi
}}

compdef _clap_dynamic_completer_scriber scriber
"##,
            bin = bin,
        );
        return Ok(());
    }

    let shells = clap_complete::env::Shells::builtins();
    let completer = match shells.completer(shell) {
        Some(c) => c,
        None => {
            let names: Vec<_> = shells.names().collect();
            anyhow::bail!(
                "unknown shell '{}', expected one of: {}",
                shell,
                names.join(", ")
            );
        }
    };
    let bin = std::env::args()
        .next()
        .unwrap_or_else(|| "scriber".to_string());
    let mut out = std::io::stdout();
    completer.write_registration("COMPLETE", "scriber", "scriber", &bin, &mut out)?;
    Ok(())
}
