use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use chrono::DateTime;
use clap::ValueEnum;

use crate::cli::ResolvedFilter;
use crate::commands::{budget, models, open_fresh_index, timeline};
use crate::ui;
use scriber::parser::SessionStats;
use scriber::parser::parse_session;
use scriber::plan::Plan;
use scriber::providers::enabled_default;
use scriber::store::{SessionStore, decode_project_name, display_project_name};
use scriber::types::{ModelPricing, TokenUsage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum CostGroupBy {
    #[default]
    Project,
    Model,
    Provider,
    Session,
    Day,
    Week,
}

pub struct CostOptions<'a> {
    pub project: Option<&'a str>,
    pub by: CostGroupBy,
    pub budget: Option<Option<f64>>,
    pub plan: Plan,
    pub limit: usize,
    pub json: bool,
    pub no_index: bool,
    pub filter: &'a ResolvedFilter,
}

pub fn run_grouped(opts: CostOptions<'_>) -> Result<()> {
    if let Some(budget_arg) = opts.budget {
        if opts.no_index {
            bail!("--budget requires the index; remove --no-index");
        }
        if opts.by != CostGroupBy::Project {
            bail!("--budget cannot be combined with --by");
        }
        let monthly = match budget_arg {
            Some(v) => v,
            None => scriber::config::source_config()?
                .monthly_budget_usd
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "--budget requires a USD amount (e.g. --budget 250) or monthly_budget_usd in config.json"
                    )
                })?,
        };
        return budget::run(monthly, opts.project, opts.json, opts.filter);
    }

    match opts.by {
        CostGroupBy::Model => {
            if opts.no_index {
                bail!("--by model requires the index; remove --no-index");
            }
            return models::run(opts.project, opts.limit, opts.json, opts.filter);
        }
        CostGroupBy::Provider => {
            if opts.no_index {
                bail!("--by provider requires the index; remove --no-index");
            }
            return run_by_provider(opts.project, opts.limit, opts.json, opts.filter);
        }
        CostGroupBy::Day => {
            if opts.no_index {
                bail!("--by day requires the index; remove --no-index");
            }
            if opts.project.is_some() {
                bail!("--project is not supported with --by day");
            }
            return timeline::run(false, opts.limit, opts.json, opts.filter);
        }
        CostGroupBy::Week => {
            if opts.no_index {
                bail!("--by week requires the index; remove --no-index");
            }
            if opts.project.is_some() {
                bail!("--project is not supported with --by week");
            }
            return timeline::run(true, opts.limit, opts.json, opts.filter);
        }
        CostGroupBy::Project | CostGroupBy::Session => {}
    }

    let per_session = opts.by == CostGroupBy::Session;
    run_with_plan(
        opts.project,
        per_session,
        opts.limit,
        opts.json,
        opts.no_index,
        opts.plan,
        opts.filter,
    )
}

fn run_with_plan(
    project: Option<&str>,
    per_session: bool,
    limit: usize,
    json: bool,
    no_index: bool,
    plan: Plan,
    filter: &ResolvedFilter,
) -> Result<()> {
    if no_index {
        return run_from_files(project, per_session, limit, json, filter);
    }
    run_indexed(project, per_session, limit, json, plan, filter)
}

fn run_by_provider(
    project: Option<&str>,
    limit: usize,
    json: bool,
    filter: &ResolvedFilter,
) -> Result<()> {
    let providers = enabled_default()?;
    let idx = open_fresh_index(&providers)?;
    let mut rows = idx.query_cost_by_provider(project, filter)?;
    rows.truncate(limit);

    if json {
        let output: Vec<_> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "provider": r.provider,
                    "session_count": r.session_count,
                    "input_tokens": r.input_tokens,
                    "output_tokens": r.output_tokens,
                    "cache_creation_tokens": r.cache_creation_tokens,
                    "cache_write_coverage": r.cache_write_coverage,
                    "cache_read_tokens": r.cache_read_tokens,
                    "models": r.models,
                    "cost_usd": r.cost_usd,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if rows.is_empty() {
        println!("No provider cost data found.");
        return Ok(());
    }

    let mut table = ui::table();
    table.set_header(ui::header([
        "Provider",
        "Sessions",
        "Input",
        "Output",
        "Cache Write",
        "Cache Read",
        "Model(s)",
        "Cost (USD)",
    ]));
    ui::right_align(&mut table, &[1, 2, 3, 4, 5, 7]);

    let mut total_sessions = 0i64;
    let mut total_in = 0i64;
    let mut total_out = 0i64;
    let mut total_cw = 0i64;
    let mut total_cr = 0i64;
    let mut total_cost = 0.0f64;

    for r in &rows {
        total_sessions += r.session_count;
        total_in += r.input_tokens;
        total_out += r.output_tokens;
        total_cw += r.cache_creation_tokens;
        total_cr += r.cache_read_tokens;
        total_cost += r.cost_usd;
        let models = if r.models.is_empty() {
            "-".to_string()
        } else {
            r.models.join("/")
        };
        table.add_row([
            ui::cell_provider(&r.provider),
            ui::cell_count(r.session_count as u64),
            ui::cell_count(r.input_tokens as u64),
            ui::cell_count(r.output_tokens as u64),
            ui::cell_count(r.cache_creation_tokens as u64),
            ui::cell_count(r.cache_read_tokens as u64),
            ui::cell_model(&models),
            ui::cell_cost(r.cost_usd),
        ]);
    }
    if rows.len() > 1 {
        table.add_row(ui::total_row([
            "TOTAL".to_string(),
            ui::fmt_count(total_sessions as u64),
            ui::fmt_count(total_in as u64),
            ui::fmt_count(total_out as u64),
            ui::fmt_count(total_cw as u64),
            ui::fmt_count(total_cr as u64),
            String::new(),
            ui::fmt_cost(total_cost),
        ]));
    }
    println!("{table}");
    Ok(())
}

/// When the displayed rows were truncated to `--limit`, print a dim caption
/// reconciling the (full) TOTAL with the (partial) rows above it. `unit` is
/// `"projects"` or `"sessions"`.
fn print_truncation_note(shown: usize, total: i64, unit: &str) {
    if total > shown as i64 {
        println!(
            "{}",
            ui::note(&format!(
                "Showing top {shown} of {total} {unit} · TOTAL is the full sum."
            ))
        );
    }
}

fn run_indexed(
    project: Option<&str>,
    per_session: bool,
    limit: usize,
    json: bool,
    plan: Plan,
    filter: &ResolvedFilter,
) -> Result<()> {
    let providers = enabled_default()?;
    let idx = open_fresh_index(&providers)?;

    if per_session {
        let rows = idx.query_cost_per_session(project, filter, limit)?;

        if json {
            let output: Vec<_> = rows
                .iter()
                .map(|r| {
                    let date = r
                        .first_timestamp_ms
                        .and_then(DateTime::from_timestamp_millis)
                        .map(|d| d.to_rfc3339());
                    let model = single_model(&r.models);
                    serde_json::json!({
                        "provider": r.provider,
                        "project": r.project,
                        "session_id": r.session_id,
                        "date": date,
                        "model": model,
                        "models": r.models,
                        "input_tokens": r.input_tokens,
                        "output_tokens": r.output_tokens,
                        "cache_creation_tokens": r.cache_creation_tokens,
                        "cache_write_coverage": r.cache_write_coverage,
                        "cache_read_tokens": r.cache_read_tokens,
                        "cost_usd": r.cost_usd,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&output)?);
            return Ok(());
        }

        let show_provider = ui::spans_providers(rows.iter().map(|r| r.provider.as_str()));
        let mut table = ui::table();
        let mut headers = vec![
            "Project",
            "Session",
            "Date",
            "Model(s)",
            "Input",
            "Output",
            "Cache Write",
            "Cache Read",
            "Cost (USD)",
        ];
        if show_provider {
            headers.insert(0, "Provider");
        }
        table.set_header(ui::header(headers));
        ui::right_align(
            &mut table,
            if show_provider {
                &[5, 6, 7, 8, 9]
            } else {
                &[4, 5, 6, 7, 8]
            },
        );
        for r in &rows {
            let sid: String = r
                .session_id
                .as_deref()
                .unwrap_or("-")
                .chars()
                .take(8)
                .collect();
            let date = r
                .first_timestamp_ms
                .and_then(DateTime::from_timestamp_millis)
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "-".to_string());
            let model = display_models(&r.models);
            let mut cells = vec![
                ui::cell_project(&ui::display_project(&r.project)),
                ui::cell_dim(&sid),
                ui::cell_dim(&date),
                ui::cell_model(&model),
                ui::cell_count(r.input_tokens as u64),
                ui::cell_count(r.output_tokens as u64),
                ui::cell_count(r.cache_creation_tokens as u64),
                ui::cell_count(r.cache_read_tokens as u64),
                ui::cell_cost(r.cost_usd),
            ];
            if show_provider {
                cells.insert(0, ui::cell_provider(&r.provider));
            }
            table.add_row(cells);
        }
        let summary = idx.query_cost_summary(project, filter)?;
        let mut total_cells = vec![
            "TOTAL".to_string(),
            String::new(),
            String::new(),
            String::new(),
            ui::fmt_count(summary.input_tokens as u64),
            ui::fmt_count(summary.output_tokens as u64),
            ui::fmt_count(summary.cache_creation_tokens as u64),
            ui::fmt_count(summary.cache_read_tokens as u64),
            ui::fmt_cost(summary.cost_usd),
        ];
        if show_provider {
            total_cells.insert(0, String::new());
        }
        table.add_row(ui::total_row(total_cells));
        println!("{table}");
        print_truncation_note(rows.len(), summary.usage_session_count, "sessions");
        return Ok(());
    }

    let rows = idx.query_cost_by_project(project, filter, limit)?;

    if json {
        let output: Vec<_> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "project": r.project,
                    "sessions": r.session_count,
                    "input_tokens": r.input_tokens,
                    "output_tokens": r.output_tokens,
                    "cache_creation_tokens": r.cache_creation_tokens,
                    "cache_write_coverage": r.cache_write_coverage,
                    "cache_read_tokens": r.cache_read_tokens,
                    "avg_cost_per_session_usd": if r.session_count == 0 {
                        0.0
                    } else {
                        r.cost_usd / r.session_count as f64
                    },
                    "cost_usd": r.cost_usd,
                    "models": r.models,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    let mut table = ui::table();
    table.set_header(ui::header([
        "Project",
        "Sessions",
        "Input",
        "Output",
        "Cache Write",
        "Cache Read",
        "Model(s)",
        "Cost (USD)",
    ]));
    ui::right_align(&mut table, &[1, 2, 3, 4, 5, 7]);

    for r in &rows {
        let model_str = if r.models.is_empty() {
            "-".to_string()
        } else {
            r.models.join("/")
        };
        table.add_row([
            ui::cell_project(&ui::display_project(&r.project)),
            ui::cell_count(r.session_count as u64),
            ui::cell_count(r.input_tokens as u64),
            ui::cell_count(r.output_tokens as u64),
            ui::cell_count(r.cache_creation_tokens as u64),
            ui::cell_count(r.cache_read_tokens as u64),
            ui::cell_model(&model_str),
            ui::cell_cost(r.cost_usd),
        ]);
    }
    // TOTAL is the grand total across *all* matching projects, independent of
    // `--limit`, so it agrees with `models` (see `query_cost_summary`).
    let summary = idx.query_cost_summary(project, filter)?;
    table.add_row(ui::total_row([
        "TOTAL".to_string(),
        ui::fmt_count(summary.session_count as u64),
        ui::fmt_count(summary.input_tokens as u64),
        ui::fmt_count(summary.output_tokens as u64),
        ui::fmt_count(summary.cache_creation_tokens as u64),
        ui::fmt_count(summary.cache_read_tokens as u64),
        String::new(),
        ui::fmt_cost(summary.cost_usd),
    ]));
    println!("{table}");
    print_truncation_note(rows.len(), summary.project_count, "projects");
    if let Plan::FlatMonthly { usd_per_month } = plan {
        let leverage = if usd_per_month > 0.0 {
            summary.cost_usd / usd_per_month
        } else {
            0.0
        };
        println!(
            "{}",
            ui::note(&format!(
                "Plan: flat-monthly ({}/mo) · API-equivalent {} ({leverage:.1}× monthly fee)",
                ui::fmt_cost(usd_per_month),
                ui::fmt_cost(summary.cost_usd),
            ))
        );
    }
    Ok(())
}

fn run_from_files(
    project: Option<&str>,
    per_session: bool,
    limit: usize,
    json: bool,
    filter: &ResolvedFilter,
) -> Result<()> {
    filter.ensure_no_index_supported()?;

    let store = SessionStore::new()?;
    let files = store.all_session_files(project)?;
    if per_session {
        run_per_session(files, limit, json, filter)
    } else {
        run_by_project(files, limit, json, filter)
    }
}

struct ProjectCost {
    project: String,
    usage: TokenUsage,
    cache_write_coverage: scriber::types::CacheWriteCoverage,
    session_count: usize,
    total_cost: f64,
    models: Vec<String>,
}

fn run_by_project(
    files: Vec<(String, PathBuf)>,
    limit: usize,
    json: bool,
    filter: &ResolvedFilter,
) -> Result<()> {
    let mut projects: HashMap<String, ProjectCost> = HashMap::new();

    for (project_raw, path) in &files {
        let stats = match parse_session(path) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if !filter.matches("claude", &stats, false) {
            continue;
        }
        let display = display_project_name(&decode_project_name(project_raw));
        let entry = projects
            .entry(project_raw.clone())
            .or_insert_with(|| ProjectCost {
                project: display,
                usage: TokenUsage::default(),
                cache_write_coverage: Default::default(),
                session_count: 0,
                total_cost: 0.0,
                models: Vec::new(),
            });
        entry.total_cost += stats.cost_usd();
        entry.usage.add(&stats.usage);
        entry.cache_write_coverage.add(stats.cache_write_coverage);
        entry.session_count += 1;
        for family in session_model_families(&stats) {
            if !entry.models.contains(&family) {
                entry.models.push(family);
            }
        }
    }

    let mut rows: Vec<ProjectCost> = projects.into_values().collect();
    rows.sort_by(|a, b| {
        b.total_cost
            .partial_cmp(&a.total_cost)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Grand totals over *all* projects, computed before truncating to `--limit`
    // so the TOTAL row reflects every project (matches the indexed path).
    let project_count = rows.len();
    let mut grand_cost = 0.0f64;
    let mut grand_usage = TokenUsage::default();
    let mut grand_sessions = 0usize;
    for r in &rows {
        grand_cost += r.total_cost;
        grand_usage.add(&r.usage);
        grand_sessions += r.session_count;
    }

    rows.truncate(limit);

    if json {
        let output: Vec<_> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "project": r.project,
                    "sessions": r.session_count,
                    "input_tokens": r.usage.input_tokens,
                    "output_tokens": r.usage.output_tokens,
                    "cache_creation_tokens": r.usage.cache_creation_tokens,
                    "cache_write_coverage": r.cache_write_coverage,
                    "cache_read_tokens": r.usage.cache_read_tokens,
                    "avg_cost_per_session_usd": if r.session_count == 0 {
                        0.0
                    } else {
                        r.total_cost / r.session_count as f64
                    },
                    "cost_usd": r.total_cost,
                    "models": r.models,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    let mut table = ui::table();
    table.set_header(ui::header([
        "Project",
        "Sessions",
        "Input",
        "Output",
        "Cache Write",
        "Cache Read",
        "Model(s)",
        "Cost (USD)",
    ]));
    ui::right_align(&mut table, &[1, 2, 3, 4, 5, 7]);

    for r in &rows {
        let model_str = if r.models.is_empty() {
            "-".to_string()
        } else {
            r.models.join("/")
        };
        table.add_row([
            ui::cell_project(&ui::display_project(&r.project)),
            ui::cell_count(r.session_count as u64),
            ui::cell_count(r.usage.input_tokens),
            ui::cell_count(r.usage.output_tokens),
            ui::cell_count(r.usage.cache_creation_tokens),
            ui::cell_count(r.usage.cache_read_tokens),
            ui::cell_model(&model_str),
            ui::cell_cost(r.total_cost),
        ]);
    }
    table.add_row(ui::total_row([
        "TOTAL".to_string(),
        ui::fmt_count(grand_sessions as u64),
        ui::fmt_count(grand_usage.input_tokens),
        ui::fmt_count(grand_usage.output_tokens),
        ui::fmt_count(grand_usage.cache_creation_tokens),
        ui::fmt_count(grand_usage.cache_read_tokens),
        String::new(),
        ui::fmt_cost(grand_cost),
    ]));

    println!("{table}");
    print_truncation_note(rows.len(), project_count as i64, "projects");
    Ok(())
}

fn run_per_session(
    files: Vec<(String, PathBuf)>,
    limit: usize,
    json: bool,
    filter: &ResolvedFilter,
) -> Result<()> {
    let mut rows = Vec::new();
    for (project_raw, path) in &files {
        let stats = match parse_session(path) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if stats.usage.total_tokens() == 0 {
            continue;
        }
        if !filter.matches("claude", &stats, false) {
            continue;
        }
        let cost = stats.cost_usd();
        rows.push((
            display_project_name(&decode_project_name(project_raw)),
            stats,
            cost,
        ));
    }
    rows.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    // Grand totals over *all* sessions, before truncating to `--limit`.
    let session_count = rows.len();
    let mut grand_cost = 0.0f64;
    let mut grand_usage = TokenUsage::default();
    for (_, stats, cost) in &rows {
        grand_cost += cost;
        grand_usage.add(&stats.usage);
    }

    rows.truncate(limit);

    if json {
        let output: Vec<_> = rows
            .iter()
            .map(|(project, stats, cost)| {
                serde_json::json!({
                    "provider": "claude",
                    "project": project,
                    "session_id": stats.session_id,
                    "date": stats.first_timestamp.map(|d| d.to_rfc3339()),
                    "model": single_model(&stats.model_names()),
                    "models": stats.model_names(),
                    "input_tokens": stats.usage.input_tokens,
                    "output_tokens": stats.usage.output_tokens,
                    "cache_creation_tokens": stats.usage.cache_creation_tokens,
                    "cache_write_coverage": stats.cache_write_coverage,
                    "cache_read_tokens": stats.usage.cache_read_tokens,
                    "cost_usd": cost,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    let mut table = ui::table();
    table.set_header(ui::header([
        "Project",
        "Session",
        "Date",
        "Model(s)",
        "Input",
        "Output",
        "Cache Write",
        "Cache Read",
        "Cost (USD)",
    ]));
    ui::right_align(&mut table, &[4, 5, 6, 7, 8]);

    for (project, stats, cost) in &rows {
        let sid: String = stats
            .session_id
            .as_deref()
            .unwrap_or("-")
            .chars()
            .take(8)
            .collect();
        let date = stats
            .first_timestamp
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "-".to_string());
        let model = display_models(&stats.model_names());
        table.add_row([
            ui::cell_project(&ui::display_project(project)),
            ui::cell_dim(&sid),
            ui::cell_dim(&date),
            ui::cell_model(&model),
            ui::cell_count(stats.usage.input_tokens),
            ui::cell_count(stats.usage.output_tokens),
            ui::cell_count(stats.usage.cache_creation_tokens),
            ui::cell_count(stats.usage.cache_read_tokens),
            ui::cell_cost(*cost),
        ]);
    }
    table.add_row(ui::total_row([
        "TOTAL".to_string(),
        String::new(),
        String::new(),
        String::new(),
        ui::fmt_count(grand_usage.input_tokens),
        ui::fmt_count(grand_usage.output_tokens),
        ui::fmt_count(grand_usage.cache_creation_tokens),
        ui::fmt_count(grand_usage.cache_read_tokens),
        ui::fmt_cost(grand_cost),
    ]));
    println!("{table}");
    print_truncation_note(rows.len(), session_count as i64, "sessions");
    Ok(())
}

fn session_model_families(stats: &SessionStats) -> Vec<String> {
    let mut families = Vec::new();
    for model in stats.model_names() {
        let family = ModelPricing::name(Some(&model)).to_string();
        if !families.contains(&family) {
            families.push(family);
        }
    }
    if families.is_empty()
        && let Some(model) = &stats.model
    {
        families.push(ModelPricing::name(Some(model)).to_string());
    }
    families
}

fn display_models(models: &[String]) -> String {
    match models {
        [] => "-".to_string(),
        [single] => ModelPricing::name(Some(single)).to_string(),
        _ => "Mixed".to_string(),
    }
}

fn single_model(models: &[String]) -> Option<String> {
    match models {
        [single] => Some(single.clone()),
        _ => None,
    }
}
