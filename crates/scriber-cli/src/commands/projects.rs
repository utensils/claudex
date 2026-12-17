//! Canonical projects overview (`scriber projects`), rolling up worktrees,
//! subdirectories, and providers belonging to each base repository.

use anyhow::Result;
use chrono::DateTime;

use crate::cli::ResolvedFilter;
use crate::commands::open_fresh_index;
use crate::ui;
use scriber::providers::enabled_default;

pub fn run(
    project: Option<&str>,
    worktrees: bool,
    limit: usize,
    json: bool,
    filter: &ResolvedFilter,
) -> Result<()> {
    let providers = enabled_default()?;
    let idx = open_fresh_index(&providers)?;
    let rows = idx.query_projects(project, filter, limit)?;

    if json {
        let output: Vec<_> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "project": r.project,
                    "label": r.label,
                    "repo_remote": r.repo_remote,
                    "session_count": r.session_count,
                    "worktree_count": r.worktree_count,
                    "providers": r.providers,
                    "models": r.models,
                    "input_tokens": r.input_tokens,
                    "output_tokens": r.output_tokens,
                    "cache_creation_tokens": r.cache_creation_tokens,
                    "cache_write_coverage": r.cache_write_coverage,
                    "cache_read_tokens": r.cache_read_tokens,
                    "cost_usd": r.cost_usd,
                    "last_activity": r.last_timestamp_ms
                        .and_then(DateTime::from_timestamp_millis)
                        .map(|d| d.to_rfc3339()),
                    "worktrees": r.worktrees.iter().map(|w| {
                        serde_json::json!({
                            "worktree": w.worktree,
                            "raw_cwd": w.raw_cwd,
                            "session_count": w.session_count,
                            "cost_usd": w.cost_usd,
                            "last_activity": w.last_timestamp_ms
                                .and_then(DateTime::from_timestamp_millis)
                                .map(|d| d.to_rfc3339()),
                        })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if rows.is_empty() {
        println!("No matching projects found.");
        return Ok(());
    }

    let mut table = ui::table();
    table.set_header(ui::header([
        "Project",
        "Worktrees",
        "Sessions",
        "Providers",
        "Models",
        "Cost (USD)",
        "Last Active",
    ]));
    ui::right_align(&mut table, &[1, 2, 5]);

    let mut total_sessions = 0i64;
    let mut total_cost = 0.0f64;

    for r in &rows {
        total_sessions += r.session_count;
        total_cost += r.cost_usd;

        let wt_label = if r.worktree_count > 0 {
            format!("{}", r.worktree_count)
        } else {
            "-".to_string()
        };
        let last = r
            .last_timestamp_ms
            .and_then(DateTime::from_timestamp_millis)
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "-".to_string());
        let models = if r.models.is_empty() {
            "-".to_string()
        } else {
            r.models.join("/")
        };

        table.add_row([
            ui::cell_project(&ui::display_project(&r.project)),
            ui::cell_dim(&wt_label),
            ui::cell_count(r.session_count as u64),
            ui::cell_plain(r.providers.join(", ")),
            ui::cell_model(&models),
            ui::cell_cost(r.cost_usd),
            ui::cell_dim(&last),
        ]);

        if worktrees && !r.worktrees.is_empty() {
            // In global view, cap to top 10 worktrees per repo so repos with
            // hundreds of ephemeral worktrees stay readable; `--project` shows all.
            let max_show = if project.is_some() {
                r.worktrees.len()
            } else {
                r.worktrees.len().min(10)
            };
            let hidden = r.worktrees.len().saturating_sub(max_show);
            for (i, wt) in r.worktrees.iter().take(max_show).enumerate() {
                let is_last = i + 1 == max_show && hidden == 0;
                let branch = if is_last { "└─" } else { "├─" };
                let wt_last = wt
                    .last_timestamp_ms
                    .and_then(DateTime::from_timestamp_millis)
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "-".to_string());
                let label = format!("  {branch} {}", ui::display_project(&wt.worktree));
                table.add_row([
                    ui::cell_dim(&label),
                    ui::cell_dim(""),
                    ui::cell_count(wt.session_count as u64),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                    ui::cell_cost(wt.cost_usd),
                    ui::cell_dim(&wt_last),
                ]);
            }
            if hidden > 0 {
                let hint = format!(
                    "  └─ … and {hidden} more worktrees (use --project {} to show all)",
                    r.label
                );
                table.add_row([
                    ui::cell_dim(&hint),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                    ui::cell_dim(""),
                ]);
            }
        }
    }

    if rows.len() > 1 {
        table.add_row(ui::total_row([
            "TOTAL".to_string(),
            String::new(),
            ui::fmt_count(total_sessions as u64),
            String::new(),
            String::new(),
            ui::fmt_cost(total_cost),
            String::new(),
        ]));
    }
    println!("{table}");
    Ok(())
}
