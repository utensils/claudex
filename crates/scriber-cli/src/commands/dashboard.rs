//! Default executive dashboard rendered by bare `scriber` (no subcommand).

use anyhow::Result;
use chrono::DateTime;

use crate::commands::open_fresh_index;
use crate::ui;
use scriber::filter::{ResolvedFilter, parse_when};
use scriber::providers::enabled_default;
use scriber::stats::format_duration;
use scriber::store::short_name;

pub fn run() -> Result<()> {
    let providers = enabled_default()?;
    let idx = open_fresh_index(&providers)?;

    let all_filter = ResolvedFilter::default();
    let all_summary = idx.query_summary(&all_filter)?;

    if all_summary.total_sessions == 0 {
        println!("{}  No sessions indexed yet.", ui::section_title("scriber"));
        println!(
            "{}",
            ui::note(
                "Run 'scriber sync --status' to inspect detected providers or '--session-dir PROVIDER=PATH' to add a directory."
            )
        );
        return Ok(());
    }

    let week_filter = ResolvedFilter {
        since_ms: parse_when("7d", false).ok(),
        ..Default::default()
    };
    let top_projects = idx.query_projects(None, &week_filter, 5)?;
    let recent_sessions = idx.query_sessions(None, None, &all_filter, 5)?;

    println!(
        "{}  {} sessions ({} today · {} this week)  ·  {} total ({} this week)",
        ui::section_title("scriber"),
        ui::emphasis(&ui::fmt_count(all_summary.total_sessions as u64)),
        ui::fmt_count(all_summary.sessions_today as u64),
        ui::fmt_count(all_summary.sessions_this_week as u64),
        ui::cost(all_summary.total_cost),
        ui::cost(all_summary.week_cost),
    );

    if !top_projects.is_empty() {
        println!("\n{}", ui::section_title("Top Projects (7d)"));
        let mut table = ui::table();
        table.set_header(ui::header([
            "Project",
            "Worktrees",
            "Sessions",
            "Providers",
            "Cost (USD)",
        ]));
        ui::right_align(&mut table, &[1, 2, 4]);
        for p in &top_projects {
            let wt_str = if p.worktree_count > 0 {
                format!("{}", p.worktree_count)
            } else {
                "-".to_string()
            };
            table.add_row([
                ui::cell_project(&short_name(&p.project)),
                ui::cell_dim(&wt_str),
                ui::cell_count(p.session_count as u64),
                ui::cell_plain(p.providers.join(", ")),
                ui::cell_cost(p.cost_usd),
            ]);
        }
        println!("{table}");
    }

    if !recent_sessions.is_empty() {
        println!("\n{}", ui::section_title("Recent Sessions"));
        let show_provider =
            ui::spans_providers(recent_sessions.iter().map(|r| r.provider.as_str()));
        let mut table = ui::table();
        let mut headers = vec![
            "Project", "Session", "Date", "Messages", "Duration", "Model",
        ];
        if show_provider {
            headers.insert(0, "Provider");
        }
        table.set_header(ui::header(headers));
        ui::right_align(&mut table, if show_provider { &[4, 5] } else { &[3, 4] });
        for s in &recent_sessions {
            let sid: String = s
                .session_id
                .as_deref()
                .unwrap_or("-")
                .chars()
                .take(8)
                .collect();
            let date = s
                .first_timestamp_ms
                .and_then(DateTime::from_timestamp_millis)
                .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "-".to_string());
            let model = s
                .model
                .as_deref()
                .map(|m| m.trim_start_matches("claude-"))
                .unwrap_or("-");
            let mut cells = vec![
                ui::cell_project(&short_name(&s.project_name)),
                ui::cell_dim(&sid),
                ui::cell_dim(&date),
                ui::cell_count(s.message_count as u64),
                ui::cell_plain(format_duration(s.duration_ms as u64)),
                ui::cell_model(model),
            ];
            if show_provider {
                cells.insert(0, ui::cell_provider(&s.provider));
            }
            table.add_row(cells);
        }
        println!("{table}");
    }

    println!(
        "\n{}",
        ui::note(
            "Tip: try 'scriber projects --worktrees', 'scriber cost --by model', 'scriber search <query>', or 'scriber --help'."
        )
    );
    Ok(())
}
