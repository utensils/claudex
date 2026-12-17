use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, Local, Utc};

use crate::cli::ResolvedFilter;
use crate::commands::open_fresh_index;
use crate::ui;
use scriber::parser::parse_session;
use scriber::plan::Plan;
use scriber::providers::enabled_default;
use scriber::stats::{canonical_stop_reason, canonical_tool_name};
use scriber::store::{SessionStore, decode_project_name, display_project_name};
use scriber::time_utils::local_day_start_ms;
use scriber::types::{ModelPricing, TokenUsage};

pub fn run(
    json: bool,
    no_index: bool,
    canonical: bool,
    plan: Plan,
    filter: &ResolvedFilter,
) -> Result<()> {
    if no_index {
        return run_from_files(json, canonical, plan, filter);
    }
    run_indexed(json, canonical, plan, filter)
}

fn run_indexed(json: bool, canonical: bool, plan: Plan, filter: &ResolvedFilter) -> Result<()> {
    let providers = enabled_default()?;
    let idx = open_fresh_index(&providers)?;
    let mut data = idx.query_summary(filter)?;
    if canonical {
        let all_tools = idx.query_all_tools_aggregate(None, filter)?;
        let mut grouped: HashMap<&'static str, i64> = HashMap::new();
        for row in all_tools {
            *grouped
                .entry(canonical_tool_name(&row.tool_name))
                .or_insert(0) += row.count;
        }
        let mut top_tools: Vec<(String, i64)> = grouped
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        top_tools.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_tools.truncate(5);
        data.top_tools = top_tools;

        let all_stops = idx.query_stop_reasons_aggregate(filter)?;
        let mut grouped_stops: HashMap<&'static str, i64> = HashMap::new();
        for (reason, count) in all_stops {
            *grouped_stops
                .entry(canonical_stop_reason(&reason))
                .or_insert(0) += count;
        }
        let mut top_stops: Vec<(String, i64)> = grouped_stops
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        top_stops.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_stops.truncate(5);
        data.top_stop_reasons = top_stops;
    }

    if json {
        let mut out = serde_json::json!({
            "total_sessions": data.total_sessions,
            "sessions_today": data.sessions_today,
            "sessions_this_week": data.sessions_this_week,
            "total_input_tokens": data.total_input_tokens,
            "total_output_tokens": data.total_output_tokens,
            "total_cache_creation_tokens": data.total_cache_creation,
            "cache_write_coverage": data.cache_write_coverage,
            "total_cache_read_tokens": data.total_cache_read,
            "total_tokens": data.total_input_tokens + data.total_output_tokens
                            + data.total_cache_creation + data.total_cache_read,
            "thinking_block_count": data.thinking_block_count,
            "avg_turn_duration_ms": data.avg_turn_duration_ms,
            "median_turn_duration_ms": data.median_turn_duration_ms,
            "pr_count": data.pr_count,
            "files_modified_count": data.files_modified_count,
            "top_projects": data.top_projects.iter()
                .map(|(p, c)| serde_json::json!({"project": p, "sessions": c}))
                .collect::<Vec<_>>(),
            "top_tools": data.top_tools.iter()
                .map(|(t, c)| serde_json::json!({"tool": t, "calls": c}))
                .collect::<Vec<_>>(),
            "top_stop_reasons": data.top_stop_reasons.iter()
                .map(|(reason, count)| serde_json::json!({"stop_reason": reason, "count": count}))
                .collect::<Vec<_>>(),
            "model_distribution": data.model_distribution.iter()
                .map(|(m, s, c)| serde_json::json!({"model": m, "sessions": s, "cost_usd": c}))
                .collect::<Vec<_>>(),
            "most_recent": data.most_recent.as_ref().map(|r| {
                let date = DateTime::from_timestamp_millis(r.first_timestamp_ms)
                    .map(|d| d.to_rfc3339());
                serde_json::json!({
                    "project": r.project,
                    "session_id": r.session_id,
                    "date": date,
                    "model": r.model,
                    "message_count": r.message_count,
                })
            }),
        });
        out.as_object_mut()
            .expect("json! macro produces a JSON object")
            .extend(plan.cost_fields(data.total_cost, data.week_cost));
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    section("Sessions");
    println!(
        "  Total:      {}",
        ui::emphasis(&ui::fmt_count(data.total_sessions as u64))
    );
    println!(
        "  Today:      {}",
        ui::fmt_count(data.sessions_today as u64)
    );
    println!(
        "  This week:  {}",
        ui::fmt_count(data.sessions_this_week as u64)
    );

    print_cost_section(plan, data.total_cost, data.week_cost);

    section("Tokens");
    println!(
        "  Input:       {}",
        ui::count(data.total_input_tokens as u64)
    );
    println!(
        "  Output:      {}",
        ui::count(data.total_output_tokens as u64)
    );
    println!(
        "  Cache write: {}",
        ui::count(data.total_cache_creation as u64)
    );
    println!("  Cache read:  {}", ui::count(data.total_cache_read as u64));
    println!(
        "  Total:       {}",
        ui::emphasis(&ui::count(
            (data.total_input_tokens
                + data.total_output_tokens
                + data.total_cache_creation
                + data.total_cache_read) as u64,
        ))
    );

    section("Top Projects");
    if data.top_projects.is_empty() {
        println!("  (none)");
    } else {
        for (i, (proj, count)) in data.top_projects.iter().enumerate() {
            println!(
                "  {}. {}  {} sessions",
                i + 1,
                ui::project(proj),
                ui::fmt_count(*count as u64)
            );
        }
    }

    section("Top Tools");
    if data.top_tools.is_empty() {
        println!("  (none)");
    } else {
        for (i, (tool, count)) in data.top_tools.iter().enumerate() {
            println!(
                "  {}. {}  {} calls",
                i + 1,
                ui::tool_name(tool),
                ui::fmt_count(*count as u64)
            );
        }
    }

    section("Top Stop Reasons");
    if data.top_stop_reasons.is_empty() {
        println!("  (none)");
    } else {
        for (i, (reason, count)) in data.top_stop_reasons.iter().enumerate() {
            println!(
                "  {}. {}  {}",
                i + 1,
                ui::role(reason),
                ui::fmt_count(*count as u64)
            );
        }
    }

    section("Model Distribution");
    if data.model_distribution.is_empty() {
        println!("  (none)");
    } else {
        for (model, sessions, c) in &data.model_distribution {
            println!(
                "  {}  {} sessions  {}",
                ui::model_name(model),
                ui::fmt_count(*sessions as u64),
                ui::cost(*c)
            );
        }
    }

    section("Metrics");
    if data.thinking_block_count > 0 {
        println!(
            "  Thinking blocks:    {}",
            ui::fmt_count(data.thinking_block_count as u64)
        );
    }
    if let Some(med) = data.median_turn_duration_ms.or(data.avg_turn_duration_ms) {
        let secs = med / 1000.0;
        if secs < 60.0 {
            println!("  Median turn (p50):  {secs:.1}s");
        } else {
            println!("  Median turn (p50):  {:.1}m", secs / 60.0);
        }
    }
    if data.pr_count > 0 {
        println!(
            "  PRs linked:         {}",
            ui::fmt_count(data.pr_count as u64)
        );
    }
    if data.files_modified_count > 0 {
        println!(
            "  Files modified:     {}",
            ui::fmt_count(data.files_modified_count as u64)
        );
    }

    if let Some(r) = &data.most_recent {
        section("Most Recent Session");
        println!("  Project:   {}", ui::project(&r.project));
        if let Some(dt) = DateTime::from_timestamp_millis(r.first_timestamp_ms) {
            println!("  Date:      {}", dt.format("%Y-%m-%d %H:%M UTC"));
        }
        let sid: String = r.session_id.chars().take(8).collect();
        println!("  Session:   {}", ui::session_id(&sid));
        let model = r
            .model
            .as_deref()
            .map(|m| m.trim_start_matches("claude-").to_string())
            .unwrap_or_else(|| "-".to_string());
        println!("  Model:     {}", model);
        println!("  Messages:  {}", ui::fmt_count(r.message_count as u64));
    }

    println!();
    Ok(())
}

fn run_from_files(json: bool, canonical: bool, plan: Plan, filter: &ResolvedFilter) -> Result<()> {
    filter.ensure_no_index_supported()?;

    let store = SessionStore::new()?;
    let files = store.all_session_files(None)?;

    let today = Local::now().date_naive();
    let days_since_monday = today.weekday().num_days_from_monday() as i64;
    let week_start = today - Duration::days(days_since_monday);
    let today_start_ms = local_day_start_ms(today);
    let week_start_ms = local_day_start_ms(week_start);

    let mut total_sessions = 0usize;
    let mut sessions_today = 0usize;
    let mut sessions_this_week = 0usize;
    let mut total_cost = 0.0f64;
    let mut week_cost = 0.0f64;
    let mut total_usage = TokenUsage::default();
    let mut cache_write_coverage = scriber::types::CacheWriteCoverage::default();
    let mut project_counts: HashMap<String, usize> = HashMap::new();
    let mut tool_counts: HashMap<String, u64> = HashMap::new();
    let mut stop_reason_counts: HashMap<String, u64> = HashMap::new();
    let mut thinking_block_count = 0u64;
    let mut total_turn_duration_ms = 0u64;
    let mut total_turn_count = 0u64;
    let mut all_turn_durations: Vec<i64> = Vec::new();
    let mut pr_urls = std::collections::BTreeSet::new();
    let mut files_modified = std::collections::BTreeSet::new();
    let mut model_distribution: HashMap<String, (u64, f64)> = HashMap::new();

    struct RecentSession {
        date: DateTime<Utc>,
        project: String,
        session_id: String,
        model: Option<String>,
        message_count: usize,
    }
    let mut most_recent: Option<RecentSession> = None;

    for (project_raw, path) in &files {
        let stats = match parse_session(path) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if !filter.matches("claude", &stats, false) {
            continue;
        }

        total_sessions += 1;
        let session_cost = stats.cost_usd();
        total_cost += session_cost;
        total_usage.add(&stats.usage);
        cache_write_coverage.add(stats.cache_write_coverage);
        thinking_block_count += stats.thinking_block_count;
        total_turn_duration_ms += stats
            .turn_durations
            .iter()
            .map(|(dur, _)| *dur)
            .sum::<u64>();
        total_turn_count += stats.turn_durations.len() as u64;
        all_turn_durations.extend(stats.turn_durations.iter().map(|(dur, _)| *dur as i64));

        if let Some(dt) = stats.first_timestamp {
            let active_dt = stats.last_timestamp.unwrap_or(dt);
            let active_ms = active_dt.timestamp_millis();
            if active_ms >= today_start_ms {
                sessions_today += 1;
            }
            if active_ms >= week_start_ms {
                sessions_this_week += 1;
                week_cost += session_cost;
            }

            let is_newer = most_recent
                .as_ref()
                .map(|r| active_dt > r.date)
                .unwrap_or(true);
            if is_newer {
                most_recent = Some(RecentSession {
                    date: active_dt,
                    project: display_project_name(&decode_project_name(project_raw)),
                    session_id: stats.session_id.unwrap_or_default(),
                    model: stats.model.clone(),
                    message_count: stats.message_count,
                });
            }
        }

        let proj = display_project_name(&decode_project_name(project_raw));
        *project_counts.entry(proj).or_insert(0) += 1;

        for name in &stats.tool_names {
            let key = if canonical {
                canonical_tool_name(name).to_string()
            } else {
                name.clone()
            };
            *tool_counts.entry(key).or_insert(0) += 1;
        }
        for (reason, count) in &stats.stop_reason_counts {
            let key = if canonical {
                canonical_stop_reason(reason).to_string()
            } else {
                reason.clone()
            };
            *stop_reason_counts.entry(key).or_insert(0) += *count;
        }
        for (_, url, _, _) in &stats.pr_links {
            if !url.is_empty() {
                pr_urls.insert(url.clone());
            }
        }
        for file in &stats.file_paths_modified {
            files_modified.insert(file.clone());
        }
        let mut session_families = std::collections::BTreeSet::new();
        for (model, usage) in &stats.model_usage {
            let family = ModelPricing::name(Some(model)).to_string();
            session_families.insert(family.clone());
            let entry = model_distribution.entry(family).or_insert((0, 0.0));
            entry.1 += usage
                .usage
                .cost_with_fast_usage(Some(model), &usage.fast_usage);
        }
        if session_families.is_empty()
            && let Some(model) = &stats.model
        {
            let family = ModelPricing::name(Some(model)).to_string();
            session_families.insert(family.clone());
            let entry = model_distribution.entry(family).or_insert((0, 0.0));
            entry.1 += session_cost;
        }
        for family in session_families {
            let entry = model_distribution.entry(family).or_insert((0, 0.0));
            entry.0 += 1;
        }
    }

    let mut top_projects: Vec<(String, usize)> = project_counts.into_iter().collect();
    top_projects.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
    top_projects.truncate(5);

    let mut top_tools: Vec<(String, u64)> = tool_counts.into_iter().collect();
    top_tools.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
    top_tools.truncate(5);

    let mut top_stop_reasons: Vec<(String, u64)> = stop_reason_counts.into_iter().collect();
    top_stop_reasons.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
    top_stop_reasons.truncate(5);

    let mut model_distribution: Vec<(String, u64, f64)> = model_distribution
        .into_iter()
        .map(|(model, (sessions, cost))| (model, sessions, cost))
        .collect();
    model_distribution.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    model_distribution.truncate(5);
    let avg_turn_duration_ms = if total_turn_count == 0 {
        None
    } else {
        Some(total_turn_duration_ms as f64 / total_turn_count as f64)
    };
    let median_turn_duration_ms = if all_turn_durations.is_empty() {
        None
    } else {
        all_turn_durations.sort_unstable();
        let n = all_turn_durations.len();
        if n.is_multiple_of(2) {
            Some((all_turn_durations[n / 2 - 1] as f64 + all_turn_durations[n / 2] as f64) / 2.0)
        } else {
            Some(all_turn_durations[n / 2] as f64)
        }
    };

    if json {
        let mut out = serde_json::json!({
            "total_sessions": total_sessions,
            "sessions_today": sessions_today,
            "sessions_this_week": sessions_this_week,
            "total_input_tokens": total_usage.input_tokens,
            "total_output_tokens": total_usage.output_tokens,
            "total_cache_creation_tokens": total_usage.cache_creation_tokens,
            "cache_write_coverage": cache_write_coverage,
            "total_cache_read_tokens": total_usage.cache_read_tokens,
            "total_tokens": total_usage.total_tokens(),
            "thinking_block_count": thinking_block_count,
            "avg_turn_duration_ms": avg_turn_duration_ms,
            "median_turn_duration_ms": median_turn_duration_ms,
            "pr_count": pr_urls.len(),
            "files_modified_count": files_modified.len(),
            "top_projects": top_projects.iter().map(|(p, c)| serde_json::json!({"project": p, "sessions": c})).collect::<Vec<_>>(),
            "top_tools": top_tools.iter().map(|(t, c)| serde_json::json!({"tool": t, "calls": c})).collect::<Vec<_>>(),
            "top_stop_reasons": top_stop_reasons.iter().map(|(reason, count)| serde_json::json!({"stop_reason": reason, "count": count})).collect::<Vec<_>>(),
            "model_distribution": model_distribution.iter().map(|(m, s, c)| serde_json::json!({"model": m, "sessions": s, "cost_usd": c})).collect::<Vec<_>>(),
            "most_recent": most_recent.as_ref().map(|r| serde_json::json!({
                "project": r.project,
                "session_id": r.session_id,
                "date": r.date.to_rfc3339(),
                "model": r.model,
                "message_count": r.message_count,
            })),
        });
        out.as_object_mut()
            .expect("json! macro produces a JSON object")
            .extend(plan.cost_fields(total_cost, week_cost));
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    section("Sessions");
    println!(
        "  Total:      {}",
        ui::emphasis(&ui::fmt_count(total_sessions as u64))
    );
    println!("  Today:      {}", ui::fmt_count(sessions_today as u64));
    println!("  This week:  {}", ui::fmt_count(sessions_this_week as u64));

    print_cost_section(plan, total_cost, week_cost);

    section("Tokens");
    println!("  Input:       {}", ui::count(total_usage.input_tokens));
    println!("  Output:      {}", ui::count(total_usage.output_tokens));
    println!(
        "  Cache write: {}",
        ui::count(total_usage.cache_creation_tokens)
    );
    println!(
        "  Cache read:  {}",
        ui::count(total_usage.cache_read_tokens)
    );
    println!(
        "  Total:       {}",
        ui::emphasis(&ui::count(total_usage.total_tokens()))
    );

    section("Top Projects");
    if top_projects.is_empty() {
        println!("  (none)");
    } else {
        for (i, (proj, count)) in top_projects.iter().enumerate() {
            println!(
                "  {}. {}  {} sessions",
                i + 1,
                ui::project(proj),
                ui::fmt_count(*count as u64)
            );
        }
    }

    section("Top Tools");
    if top_tools.is_empty() {
        println!("  (none)");
    } else {
        for (i, (tool, count)) in top_tools.iter().enumerate() {
            println!(
                "  {}. {}  {} calls",
                i + 1,
                ui::tool_name(tool),
                ui::fmt_count(*count)
            );
        }
    }

    section("Top Stop Reasons");
    if top_stop_reasons.is_empty() {
        println!("  (none)");
    } else {
        for (i, (reason, count)) in top_stop_reasons.iter().enumerate() {
            println!(
                "  {}. {}  {}",
                i + 1,
                ui::role(reason),
                ui::fmt_count(*count)
            );
        }
    }

    section("Model Distribution");
    if model_distribution.is_empty() {
        println!("  (none)");
    } else {
        for (model, sessions, c) in &model_distribution {
            println!(
                "  {}  {} sessions  {}",
                ui::model_name(model),
                ui::fmt_count(*sessions),
                ui::cost(*c)
            );
        }
    }

    section("Metrics");
    if thinking_block_count > 0 {
        println!(
            "  Thinking blocks:    {}",
            ui::fmt_count(thinking_block_count)
        );
    }
    if let Some(med) = median_turn_duration_ms.or(avg_turn_duration_ms) {
        let secs = med / 1000.0;
        if secs < 60.0 {
            println!("  Median turn (p50):  {secs:.1}s");
        } else {
            println!("  Median turn (p50):  {:.1}m", secs / 60.0);
        }
    }
    if !pr_urls.is_empty() {
        println!(
            "  PRs linked:         {}",
            ui::fmt_count(pr_urls.len() as u64)
        );
    }
    if !files_modified.is_empty() {
        println!(
            "  Files modified:     {}",
            ui::fmt_count(files_modified.len() as u64)
        );
    }

    if let Some(r) = &most_recent {
        section("Most Recent Session");
        println!("  Project:   {}", ui::project(&r.project));
        println!("  Date:      {}", r.date.format("%Y-%m-%d %H:%M UTC"));
        let sid: String = r.session_id.chars().take(8).collect();
        println!("  Session:   {}", ui::session_id(&sid));
        let model = r
            .model
            .as_deref()
            .map(|m| m.trim_start_matches("claude-").to_string())
            .unwrap_or_else(|| "-".to_string());
        println!("  Model:     {}", model);
        println!("  Messages:  {}", ui::fmt_count(r.message_count as u64));
    }

    println!();
    Ok(())
}

fn section(title: &str) {
    println!("\n{}", ui::section_title(title));
    println!("{}", "─".repeat(title.len()));
}

/// Render the human-readable cost section, plan-aware. Under `Plan::Api`
/// this is the historical "All time / This week" pair. Under
/// `Plan::FlatMonthly` it adds the user's flat rate, the API-equivalent
/// figures, and the calendar-week leverage multiple. Leverage math is
/// delegated to `Plan::leverage_this_week` so the JSON output and this
/// text output share a single source of truth.
fn print_cost_section(plan: Plan, total_api: f64, week_api: f64) {
    section("Cost (estimated)");
    match plan {
        Plan::Api => {
            println!("  All time:   {}", ui::cost(total_api));
            println!("  This week:  {}", ui::cost(week_api));
        }
        Plan::FlatMonthly { usd_per_month } => {
            println!(
                "  Plan:                 flat-monthly  {}/mo",
                ui::cost(usd_per_month)
            );
            println!("  API equivalent (all): {}", ui::cost(total_api));
            println!("  API equivalent (wk):  {}", ui::cost(week_api));
            match plan.leverage_this_week(week_api) {
                Some(lev) => println!("  Leverage this week:   {lev:.1}x"),
                None => println!("  Leverage this week:   —  (no usage yet)"),
            }
        }
    }
}
