//! Built-in stdio Model Context Protocol (MCP) server (`scriber mcp`).
//!
//! Exposes read-only structured tools over newline-delimited JSON-RPC 2.0 on
//! stdin/stdout so coding harnesses (Claude Code, Cursor, Antigravity, Codex,
//! Zed, etc.) can query local cross-harness session history directly without
//! shell escaping.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, Local, NaiveDate};
use serde_json::{Value, json};

use scriber::filter::{ProviderKind, QueryFilter, ResolvedFilter};
use scriber::index::{IndexStore, SearchFtsOptions};
use scriber::providers::{Provider, enabled_default};
use scriber::stats::{canonical_stop_reason, canonical_tool_name};
use scriber::time_utils::local_day_start_ms;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const DEFAULT_MAX_CHARS: usize = 16_000;

pub fn run() -> Result<()> {
    let providers = enabled_default()?;
    let mut idx = IndexStore::open()?;

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_rpc_line(&mut idx, &providers, trimmed) {
            writeln!(out, "{}", serde_json::to_string(&resp)?)?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Process a single JSON-RPC 2.0 request/notification line and return an
/// optional response object (`None` for notifications without an `id`).
pub fn handle_rpc_line(idx: &mut IndexStore, providers: &[Provider], line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(rpc_error(
                Value::Null,
                -32700,
                format!("parse error: {err}"),
            ));
        }
    };

    let Some(obj) = req.as_object() else {
        return Some(rpc_error(
            Value::Null,
            -32600,
            "invalid JSON-RPC request: expected JSON object".into(),
        ));
    };

    let id = obj.get("id").cloned();
    let method = match obj.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            return Some(rpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "invalid JSON-RPC request: missing method".into(),
            ));
        }
    };

    // Notifications (no `id`) must not elicit a response per JSON-RPC 2.0.
    let id = id?;

    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            Some(rpc_ok(
                id,
                json!({
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "scriber",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            ))
        }
        "ping" => Some(rpc_ok(id, json!({}))),
        "tools/list" => Some(rpc_ok(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(rpc_error(id, -32602, "missing tool name".into()));
            };
            if !is_known_tool(name) {
                return Some(rpc_error(id, -32602, format!("unknown tool: {name}")));
            }
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Some(rpc_error(
                        id,
                        -32602,
                        "'arguments' must be a JSON object".into(),
                    ));
                }
            };
            let max_chars = args
                .get("max_chars")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX).clamp(512, 200_000))
                .unwrap_or(DEFAULT_MAX_CHARS);

            match call_tool(idx, providers, name, &args) {
                Ok(payload) => {
                    let rendered = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    let text = truncate_utf8(&rendered, max_chars);
                    Some(rpc_ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "isError": false,
                        }),
                    ))
                }
                Err(err) => Some(rpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": format!("error: {err:#}") }],
                        "isError": true,
                    }),
                )),
            }
        }
        _ => Some(rpc_error(id, -32601, format!("method not found: {method}"))),
    }
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "scriber_search"
            | "scriber_show"
            | "scriber_projects"
            | "scriber_sessions"
            | "scriber_cost"
            | "scriber_stats"
    )
}

fn truncate_utf8(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let suffix = format!(
        "\n… (truncated to {max_chars} chars; narrow your query or pass a higher max_chars)"
    );
    let suffix_chars = suffix.chars().count();
    let keep = max_chars.saturating_sub(suffix_chars);
    let prefix: String = s.chars().take(keep).collect();
    format!("{prefix}{suffix}")
}

fn build_filter(args: &Value) -> Result<ResolvedFilter> {
    let mut qf = QueryFilter::default();
    if let Some(prov) = args.get("provider").and_then(Value::as_str)
        && !prov.trim().is_empty()
    {
        for part in prov.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            let kind = ProviderKind::ALL
                .iter()
                .copied()
                .find(|k| k.id().eq_ignore_ascii_case(p))
                .ok_or_else(|| anyhow::anyhow!("unknown provider {p:?}"))?;
            qf.providers.push(kind);
        }
    }
    if let Some(model) = args.get("model").and_then(Value::as_str)
        && !model.trim().is_empty()
    {
        qf.model = Some(model.to_string());
    }
    if let Some(since) = args.get("since").and_then(Value::as_str)
        && !since.trim().is_empty()
    {
        qf.since = Some(since.to_string());
    }
    if let Some(until) = args.get("until").and_then(Value::as_str)
        && !until.trim().is_empty()
    {
        qf.until = Some(until.to_string());
    }
    if args
        .get("on_disk_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        qf.on_disk_only = true;
    }
    qf.resolve()
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn arg_limit(args: &Value, default: usize, max: usize) -> usize {
    args.get("limit")
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX).clamp(1, max))
        .unwrap_or(default)
}

fn call_tool(
    idx: &mut IndexStore,
    providers: &[Provider],
    name: &str,
    args: &Value,
) -> Result<Value> {
    let _ = idx.ensure_fresh(providers);
    let filter = build_filter(args)?;

    match name {
        "scriber_search" => {
            let query = arg_str(args, "query")
                .ok_or_else(|| anyhow::anyhow!("'query' is required for scriber_search"))?;
            let project = arg_str(args, "project");
            let role = arg_str(args, "role");
            let tool = arg_str(args, "tool");
            let file = arg_str(args, "file");
            let pr = arg_str(args, "pr");
            let context = args
                .get("context")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX).min(5))
                .unwrap_or(0);
            let limit = arg_limit(args, 10, 100);
            let hits = idx.search_fts(SearchFtsOptions {
                query,
                project_filter: project,
                filter: &filter,
                role_filter: role,
                tool_filter: tool,
                file_filter: file,
                pr_filter: pr,
                context,
                limit,
            })?;
            Ok(json!({ "count": hits.len(), "hits": hits }))
        }
        "scriber_projects" => {
            let project = arg_str(args, "project");
            let include_worktrees = args
                .get("include_worktrees")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = arg_limit(args, 20, 200);
            let mut rows = idx.query_projects(project, &filter, limit)?;
            if !include_worktrees {
                for r in &mut rows {
                    r.worktrees.clear();
                }
            }
            Ok(json!({ "count": rows.len(), "projects": rows }))
        }
        "scriber_sessions" => {
            let project = arg_str(args, "project");
            let file = arg_str(args, "file");
            let limit = arg_limit(args, 20, 200);
            let rows = idx.query_sessions(project, file, &filter, limit)?;
            Ok(json!({ "count": rows.len(), "sessions": rows }))
        }
        "scriber_show" => {
            let selector = arg_str(args, "selector")
                .ok_or_else(|| anyhow::anyhow!("'selector' is required for scriber_show"))?;
            let project = arg_str(args, "project");
            let include_messages = args
                .get("include_messages")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let max_messages = args
                .get("max_messages")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX).clamp(1, 500))
                .unwrap_or(30);

            let mut matches = idx.query_session_matches(selector, project)?;
            if !filter.providers.is_empty() {
                matches.retain(|m| filter.includes_provider(&m.provider));
            }
            if filter.on_disk_only {
                matches.retain(|m| m.present_on_disk);
            }
            if let Some(model_sub) = filter.model.as_deref() {
                let needle = model_sub.to_ascii_lowercase();
                matches.retain(|m| {
                    m.model
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains(&needle))
                });
            }
            if let Some(since) = filter.since_ms {
                matches
                    .retain(|m| m.last_timestamp_ms.or(m.first_timestamp_ms).unwrap_or(0) >= since);
            }
            if let Some(until) = filter.until_ms {
                matches.retain(|m| m.first_timestamp_ms.unwrap_or(i64::MAX) <= until);
            }
            let Some(chosen) = matches.first() else {
                bail!("no session matching {selector:?}");
            };
            if matches.len() > 1 {
                let candidates: Vec<String> = matches
                    .iter()
                    .take(5)
                    .map(|m| {
                        let sid = m.session_id.as_deref().unwrap_or("-");
                        let short: String = sid.chars().take(12).collect();
                        format!("{short} ({}, {})", m.provider, m.project_name)
                    })
                    .collect();
                bail!(
                    "selector {selector:?} matched {} sessions; pass a longer prefix, 'project', or 'provider'. Top matches: {}",
                    matches.len(),
                    candidates.join(", ")
                );
            }
            let detail = idx
                .query_session_detail(&chosen.file_path)?
                .ok_or_else(|| anyhow::anyhow!("session detail unavailable"))?;
            let mut out = serde_json::to_value(&detail)?;
            if include_messages {
                let mut msgs = idx.query_session_messages(chosen.rowid)?;
                let total_msgs = msgs.len();
                msgs.truncate(max_messages);
                out["total_messages"] = json!(total_msgs);
                out["messages"] = json!(
                    msgs.into_iter()
                        .map(|m| json!({
                            "role": m.message_type,
                            "timestamp": m.timestamp_ms.and_then(DateTime::from_timestamp_millis).map(|d| d.to_rfc3339()),
                            "content": m.content,
                        }))
                        .collect::<Vec<_>>()
                );
            }
            Ok(out)
        }
        "scriber_cost" => {
            let by = arg_str(args, "by").unwrap_or("project");
            let project = arg_str(args, "project");
            let limit = arg_limit(args, 20, 200);
            match by {
                "project" => {
                    let rows = idx.query_cost_by_project(project, &filter, limit)?;
                    Ok(json!({ "by": "project", "rows": rows }))
                }
                "model" => {
                    let rows = idx.query_model_usage(project, &filter)?;
                    Ok(json!({ "by": "model", "rows": rows }))
                }
                "provider" => {
                    let rows = idx.query_cost_by_provider(project, &filter)?;
                    Ok(json!({ "by": "provider", "rows": rows }))
                }
                "session" => {
                    let rows = idx.query_cost_per_session(project, &filter, limit)?;
                    Ok(json!({ "by": "session", "rows": rows }))
                }
                "day" => {
                    let rows = idx.query_timeline(&filter, false, limit)?;
                    Ok(json!({ "by": "day", "rows": rows }))
                }
                "week" => {
                    let rows = idx.query_timeline(&filter, true, limit)?;
                    Ok(json!({ "by": "week", "rows": rows }))
                }
                "budget" => {
                    let budget_usd = args
                        .get("budget_usd")
                        .and_then(Value::as_f64)
                        .or_else(|| {
                            scriber::config::source_config()
                                .ok()
                                .and_then(|c| c.monthly_budget_usd)
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "pass 'budget_usd' or set monthly_budget_usd in config.json"
                            )
                        })?;
                    if !budget_usd.is_finite() || budget_usd <= 0.0 {
                        bail!("'budget_usd' must be a positive finite number");
                    }
                    let today = Local::now().date_naive();
                    let month_start =
                        NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
                    let next_month = if today.month() == 12 {
                        NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
                    } else {
                        NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
                    }
                    .unwrap_or(today);
                    let days_in_month = (next_month - month_start).num_days().max(1) as f64;
                    let day_of_month = today.day().max(1) as f64;
                    let month_start_ms = local_day_start_ms(month_start);
                    let mut month_filter = filter.clone();
                    month_filter.since_ms = Some(
                        month_filter
                            .since_ms
                            .map_or(month_start_ms, |s| s.max(month_start_ms)),
                    );
                    let totals = idx.query_spend_totals(project, &month_filter)?;
                    let projected = (totals.total_cost / day_of_month) * days_in_month;
                    let pct_used = (totals.total_cost / budget_usd) * 100.0;
                    Ok(json!({
                        "by": "budget",
                        "month": today.format("%Y-%m").to_string(),
                        "monthly_budget_usd": budget_usd,
                        "spent_usd": totals.total_cost,
                        "remaining_usd": budget_usd - totals.total_cost,
                        "pct_used": pct_used,
                        "projected_month_end_usd": projected,
                        "sessions": totals.total_sessions,
                    }))
                }
                other => bail!(
                    "invalid 'by' value {other:?}; expected project, model, provider, session, day, week, or budget"
                ),
            }
        }
        "scriber_stats" => {
            let view = arg_str(args, "view").unwrap_or("summary");
            let project = arg_str(args, "project");
            let canonical = args
                .get("canonical")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = arg_limit(args, 20, 200);
            match view {
                "summary" => {
                    if project.is_some() {
                        bail!(
                            "'project' is not supported with view='summary'; use view='tools', 'files', 'prs', or 'turns'"
                        );
                    }
                    let mut data = idx.query_summary(&filter)?;
                    if canonical {
                        let all_tools = idx.query_all_tools_aggregate(None, &filter)?;
                        let mut grouped: HashMap<&'static str, i64> = HashMap::new();
                        for r in all_tools {
                            *grouped
                                .entry(canonical_tool_name(&r.tool_name))
                                .or_insert(0) += r.count;
                        }
                        let mut top: Vec<(String, i64)> = grouped
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect();
                        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                        top.truncate(5);
                        data.top_tools = top;

                        let all_stops = idx.query_stop_reasons_aggregate(&filter)?;
                        let mut gstops: HashMap<&'static str, i64> = HashMap::new();
                        for (r, c) in all_stops {
                            *gstops.entry(canonical_stop_reason(&r)).or_insert(0) += c;
                        }
                        let mut stops: Vec<(String, i64)> = gstops
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect();
                        stops.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                        stops.truncate(5);
                        data.top_stop_reasons = stops;
                    }
                    Ok(serde_json::to_value(&data)?)
                }
                "tools" => {
                    if canonical {
                        let all = idx.query_all_tools_aggregate(project, &filter)?;
                        let mut grouped: HashMap<&'static str, i64> = HashMap::new();
                        for r in all {
                            *grouped
                                .entry(canonical_tool_name(&r.tool_name))
                                .or_insert(0) += r.count;
                        }
                        let mut rows: Vec<Value> = grouped
                            .into_iter()
                            .map(|(k, v)| json!({ "tool": k, "count": v }))
                            .collect();
                        rows.sort_by(|a, b| {
                            b["count"]
                                .as_i64()
                                .cmp(&a["count"].as_i64())
                                .then_with(|| a["tool"].as_str().cmp(&b["tool"].as_str()))
                        });
                        rows.truncate(limit);
                        Ok(json!({ "view": "tools", "canonical": true, "rows": rows }))
                    } else {
                        let rows = idx.query_tools_aggregate(project, &filter, limit)?;
                        Ok(json!({ "view": "tools", "canonical": false, "rows": rows }))
                    }
                }
                "files" => {
                    let path = arg_str(args, "path");
                    let rows = idx.query_file_mods(project, path, &filter, limit)?;
                    Ok(json!({ "view": "files", "rows": rows }))
                }
                "prs" => {
                    let _ = idx.ensure_pr_links_fresh(providers);
                    let rows = idx.query_pr_links(project, &filter, limit)?;
                    Ok(json!({ "view": "prs", "rows": rows }))
                }
                "turns" => {
                    let rows = idx.query_turn_stats(project, &filter, limit)?;
                    Ok(json!({ "view": "turns", "rows": rows }))
                }
                "timeline" => {
                    let weekly = args.get("weekly").and_then(Value::as_bool).unwrap_or(false);
                    let rows = idx.query_timeline(&filter, weekly, limit)?;
                    Ok(json!({ "view": "timeline", "weekly": weekly, "rows": rows }))
                }
                other => bail!(
                    "invalid 'view' value {other:?}; expected summary, tools, files, prs, turns, or timeline"
                ),
            }
        }
        _ => bail!("unknown tool: {name}"),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "scriber_search",
            "description": "Full-text search across local coding-agent session transcripts (all 21 harnesses).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Full-text search query" },
                    "project": { "type": "string", "description": "Optional project path/name substring filter" },
                    "provider": { "type": "string", "description": "Optional comma-separated provider ids (e.g. claude,codex,antigravity)" },
                    "model": { "type": "string", "description": "Optional model substring filter" },
                    "role": { "type": "string", "enum": ["user", "assistant"] },
                    "tool": { "type": "string", "description": "Filter sessions that called a matching tool" },
                    "file": { "type": "string", "description": "Filter sessions that touched a matching file" },
                    "pr": { "type": "string", "description": "Filter sessions linked to a matching PR URL/number" },
                    "since": { "type": "string", "description": "Start date (YYYY-MM-DD, RFC3339, or relative like 7d)" },
                    "until": { "type": "string", "description": "End date (YYYY-MM-DD, RFC3339, or relative like 1d)" },
                    "on_disk_only": { "type": "boolean", "description": "Exclude retained off-disk sessions" },
                    "context": { "type": "integer", "description": "Neighboring messages before/after each hit (0-5)" },
                    "limit": { "type": "integer", "description": "Max hits to return (default 10)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "scriber_show",
            "description": "Inspect a single coding session's tokens, cost, models, tools, files, PRs, and optionally its transcript messages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "Session ID prefix or project name" },
                    "project": { "type": "string", "description": "Optional project filter" },
                    "provider": { "type": "string", "description": "Optional provider id" },
                    "model": { "type": "string", "description": "Optional model substring filter" },
                    "since": { "type": "string" },
                    "until": { "type": "string" },
                    "on_disk_only": { "type": "boolean" },
                    "include_messages": { "type": "boolean", "description": "Include decompressed transcript messages" },
                    "max_messages": { "type": "integer", "description": "Max messages to include (default 30)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                },
                "required": ["selector"]
            }
        },
        {
            "name": "scriber_projects",
            "description": "List canonical coding projects rolled up across git worktrees, subdirectories, and providers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project/remote substring filter" },
                    "provider": { "type": "string", "description": "Optional comma-separated provider ids" },
                    "model": { "type": "string" },
                    "since": { "type": "string" },
                    "until": { "type": "string" },
                    "on_disk_only": { "type": "boolean" },
                    "include_worktrees": { "type": "boolean", "description": "Include per-worktree breakdown" },
                    "limit": { "type": "integer", "description": "Max projects to return (default 20)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                }
            }
        },
        {
            "name": "scriber_sessions",
            "description": "Browse and filter coding sessions across all indexed harnesses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "file": { "type": "string", "description": "Only sessions that touched a matching file" },
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "since": { "type": "string" },
                    "until": { "type": "string" },
                    "on_disk_only": { "type": "boolean" },
                    "limit": { "type": "integer", "description": "Max sessions to return (default 20)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                }
            }
        },
        {
            "name": "scriber_cost",
            "description": "Spend, token, model, provider, and monthly budget analytics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "by": { "type": "string", "enum": ["project", "model", "provider", "session", "day", "week", "budget"], "description": "Breakdown dimension (default project)" },
                    "project": { "type": "string" },
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "since": { "type": "string" },
                    "until": { "type": "string" },
                    "on_disk_only": { "type": "boolean" },
                    "budget_usd": { "type": "number", "description": "Monthly budget USD when by='budget'" },
                    "limit": { "type": "integer", "description": "Max rows (default 20)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                }
            }
        },
        {
            "name": "scriber_stats",
            "description": "Cross-harness activity summary, tools, hot files, linked PRs, turn latency percentiles, and timeline.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["summary", "tools", "files", "prs", "turns", "timeline"], "description": "Telemetry view (default summary)" },
                    "canonical": { "type": "boolean", "description": "Group tools/stop reasons into canonical cross-harness families" },
                    "weekly": { "type": "boolean", "description": "Weekly buckets when view='timeline'" },
                    "project": { "type": "string" },
                    "path": { "type": "string", "description": "File path filter when view='files'" },
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "since": { "type": "string" },
                    "until": { "type": "string" },
                    "on_disk_only": { "type": "boolean" },
                    "limit": { "type": "integer", "description": "Max rows (default 20)" },
                    "max_chars": { "type": "integer", "description": "Max response characters (default 16000)" }
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn mcp_initialize_ping_and_tools_list_follow_jsonrpc() {
        let dir = TempDir::new().unwrap();
        let mut idx = IndexStore::open_at(&dir.path().join("index.db")).unwrap();

        let init = handle_rpc_line(
            &mut idx,
            &[],
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        )
        .unwrap();
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["serverInfo"]["name"], "scriber");
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");

        // Notification has no id -> no response.
        assert!(
            handle_rpc_line(
                &mut idx,
                &[],
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );

        let list = handle_rpc_line(
            &mut idx,
            &[],
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"scriber_search"));
        assert!(names.contains(&"scriber_projects"));
        assert!(names.contains(&"scriber_cost"));
        assert!(names.contains(&"scriber_stats"));

        let bad =
            handle_rpc_line(&mut idx, &[], r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#).unwrap();
        assert_eq!(bad["error"]["code"], -32601);
    }
}
