use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use chrono::{Datelike, Duration, Local};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::Serialize;

use crate::filter::ResolvedFilter;
use crate::parser::ModelSessionStats;
use crate::project::{ProjectResolver, short_project_label};
use crate::providers::Provider;
use crate::providers::pr::{
    extract_github_pr_links, looks_like_final_pr_text, looks_like_gh_pr_command,
};
use crate::stats::percentile_sorted;
use crate::store::{canonical_project_path, decode_project_name};
use crate::time_utils::local_day_start_ms;
use crate::types::{CacheWriteCoverage, ModelPricing};

/// Convert an optional substring filter into a SQL `LIKE` value, NULL if absent.
fn opt_like(filter: Option<&str>) -> SqlValue {
    match filter {
        Some(f) => SqlValue::Text(format!("%{f}%")),
        None => SqlValue::Null,
    }
}

fn looks_like_session_id_prefix(selector: &str) -> bool {
    let compact = selector.replace('-', "");
    compact.len() >= 6 && compact.chars().all(|c| c.is_ascii_hexdigit())
}

const STALE_SECS: u64 = 300;
const SCHEMA_VERSION: i64 = 12;

// Count legacy usage rows only, excluding the empty side of LEFT JOINs.
const COVERAGE_SQL: &str = "SUM(t.cache_write_reported), SUM(t.cache_write_unreported),
                            COUNT(t.session_id) - COUNT(t.cache_write_reported)";

fn read_coverage(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<CacheWriteCoverage> {
    Ok(CacheWriteCoverage {
        reported: row.get::<_, Option<i64>>(start)?.unwrap_or_default(),
        unreported: row.get::<_, Option<i64>>(start + 1)?.unwrap_or_default(),
        unknown: row.get::<_, Option<i64>>(start + 2)?.unwrap_or_default(),
    })
}

/// Pricing-table revision. Bump this in any change that alters
/// `ModelPricing::for_model`; on the next open, every `cost_source = 'computed'`
/// row is repriced in place (see `maybe_reprice`). Independent of
/// `SCHEMA_VERSION`, which tracks table shape rather than cost values.
/// Review promotional rates after 2026-12-31 (Gemini 3.6–3.8 Flash, GPT-6
/// Rosalind, GPT-6 / 6.2 Astra for Law, GPT-6.2 / 6.3 Astra Healthcare); any
/// changed published rate needs another bump.
pub const PRICING_REVISION: i64 = 13;

/// Revision for canonical project/worktree normalization. Bump when the
/// 4-layer resolver rules in `crate::project` improve so retained rows are
/// re-normalized in place without losing history.
const PROJECT_NORMALIZATION_REVISION: i64 = 1;

/// Revision for provider-derived PR links. Bump when Codex/Pi PR extraction
/// changes; `scriber prs` then performs a targeted, line-prefiltered backfill
/// that only repairs the `pr_links` table.
const PR_LINK_DERIVATION_REVISION: i64 = 4;

/// Revision for Codex fork metadata and wrapper model inheritance. Bump when
/// the backfill logic changes; older indexes are repaired in place on open.
const CODEX_FORK_MODEL_REVISION: i64 = 1;

/// Revision for Codex token derivation. A bump reparses every Codex transcript
/// in place so retained indexes pick up changes to cumulative/delta handling.
const CODEX_TOKEN_USAGE_REVISION: i64 = 2;

/// Revision for Claude project-path derivation. Claude's encoded storage keys
/// are lossy (`-` can mean a slash or a literal hyphen), so current parsing
/// prefers the authoritative `cwd` embedded in each transcript.
const CLAUDE_PROJECT_PATH_REVISION: i64 = 6;

/// Revision for Cursor turn-duration derivation. Earlier builds subtracted
/// `performance.now()` (`clientStartTime`) from epoch milliseconds
/// (`clientEndTime`), producing ~55-year turn durations. A bump reparses
/// on-disk Cursor sessions in place and removes epoch-corrupted turn durations
/// from retained-only Cursor sessions.
const CURSOR_TURN_DURATION_REVISION: i64 = 1;

/// Minimum Unix epoch timestamp in milliseconds (2001-09-09T01:46:40Z).
/// Any `turn_durations.duration_ms` at or above this value (~31.7 years) is an
/// epoch-minus-monotonic corruption artifact.
const CORRUPT_EPOCH_DURATION_THRESHOLD_MS: i64 = 1_000_000_000_000;

/// One-time open-time cleanup revision that strips epoch-corrupted Cursor turn
/// durations even on machines where Cursor is no longer installed (and so its
/// provider sync never runs). Kept separate from `CURSOR_TURN_DURATION_REVISION`
/// so machines *with* Cursor still reparse on-disk composers and recover accurate
/// durations.
const CURSOR_CORRUPT_TURN_CLEANUP_REVISION: i64 = 1;

/// Rank copies of the same Codex rollout, never its independently billed forks.
/// Parent IDs express ancestry, not billing identity.
const LOGICAL_USAGE_CTE: &str = r#"
WITH ranked_usage_sessions AS (
    SELECT s.*,
           CASE WHEN s.provider = 'codex' THEN
               ROW_NUMBER() OVER (
                   PARTITION BY s.provider, s.project_name,
                                COALESCE(s.source_key, s.session_id, s.file_path)
                   ORDER BY COALESCE((
                                SELECT SUM(tu.input_tokens + tu.output_tokens
                                           + tu.cache_creation_tokens + tu.cache_read_tokens)
                                FROM token_usage tu WHERE tu.session_id = s.id
                            ), 0) DESC,
                            COALESCE(s.last_timestamp, s.first_timestamp, 0) DESC,
                            s.id DESC
               )
           ELSE 1 END AS usage_rank
    FROM sessions s WHERE s.superseded_by IS NULL
)
"#;

const CODEX_INHERIT_WRAPPER_MODEL_SQL: &str = r#"
UPDATE sessions
SET model = (
    SELECT MIN(c.model)
    FROM sessions c
    WHERE c.provider = 'codex' AND c.superseded_by IS NULL
      AND c.parent_session_id = sessions.session_id
      AND c.model IS NOT NULL
)
WHERE provider = 'codex'
  AND model IS NULL
  AND session_id IS NOT NULL
  AND (
      SELECT COUNT(DISTINCT c.model)
      FROM sessions c
      WHERE c.provider = 'codex' AND c.superseded_by IS NULL
        AND c.parent_session_id = sessions.session_id
        AND c.model IS NOT NULL
  ) = 1
"#;

/// Child tables whose rows hang off a single `sessions` row, paired with the
/// column that references `sessions(id)`. `messages` + `messages_fts` are
/// cleaned up explicitly via indexed rowid lookup before deleting `messages`.
const DERIVED_TABLES: &[(&str, &str)] = &[
    ("token_usage", "session_id"),
    ("tool_calls", "session_id"),
    ("turn_durations", "session_rowid"),
    ("pr_links", "session_rowid"),
    ("file_modifications", "session_rowid"),
    ("thinking_usage", "session_rowid"),
    ("stop_reasons", "session_rowid"),
    ("attachments", "session_rowid"),
    ("permission_changes", "session_rowid"),
];

const MSG_TYPE_USER: i64 = 0;
const MSG_TYPE_ASSISTANT: i64 = 1;

fn encode_msg_type(role: &str) -> i64 {
    if role.eq_ignore_ascii_case("user") {
        MSG_TYPE_USER
    } else {
        MSG_TYPE_ASSISTANT
    }
}

fn decode_msg_type(code: i64) -> &'static str {
    if code == MSG_TYPE_USER {
        "user"
    } else {
        "assistant"
    }
}

fn compress_message(text: &str) -> Result<Vec<u8>> {
    Ok(zstd::bulk::compress(text.as_bytes(), 3)?)
}

fn decompress_message(blob: &[u8]) -> String {
    match zstd::stream::decode_all(blob) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => String::from_utf8_lossy(blob).into_owned(),
    }
}

/// Delete every derived row for a session id across all child tables. Uses
/// prepared cached statements and O(log N) rowid deletes on contentless
/// `messages_fts` instead of full-table FTS scans.
fn delete_session_derived(tx: &rusqlite::Transaction, session_id: i64) -> Result<()> {
    // 1. Delete FTS postings for this session's messages by exact rowid (O(log N)).
    let msg_ids: Vec<i64> = {
        let mut stmt = tx.prepare_cached("SELECT id FROM messages WHERE session_id = ?")?;
        stmt.query_map(params![session_id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    if !msg_ids.is_empty() {
        let mut del_fts = tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?")?;
        for mid in msg_ids {
            del_fts.execute(params![mid])?;
        }
        let mut del_msgs = tx.prepare_cached("DELETE FROM messages WHERE session_id = ?")?;
        del_msgs.execute(params![session_id])?;
    }

    // 2. Delete structured child rows using cached statements.
    for (table, col) in DERIVED_TABLES {
        let sql = match (*table, *col) {
            ("token_usage", _) => "DELETE FROM token_usage WHERE session_id = ?",
            ("tool_calls", _) => "DELETE FROM tool_calls WHERE session_id = ?",
            ("turn_durations", _) => "DELETE FROM turn_durations WHERE session_rowid = ?",
            ("pr_links", _) => "DELETE FROM pr_links WHERE session_rowid = ?",
            ("file_modifications", _) => "DELETE FROM file_modifications WHERE session_rowid = ?",
            ("thinking_usage", _) => "DELETE FROM thinking_usage WHERE session_rowid = ?",
            ("stop_reasons", _) => "DELETE FROM stop_reasons WHERE session_rowid = ?",
            ("attachments", _) => "DELETE FROM attachments WHERE session_rowid = ?",
            ("permission_changes", _) => "DELETE FROM permission_changes WHERE session_rowid = ?",
            _ => continue,
        };
        let mut stmt = tx.prepare_cached(sql)?;
        stmt.execute(params![session_id])?;
    }
    Ok(())
}

/// Keep every physical snapshot and its derived history. Only the most complete
/// copy of each rollout contributes to reports; aliases remain recoverable.
fn reconcile_codex_copies(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch("WITH copies AS (
        SELECT s.id, FIRST_VALUE(s.id) OVER (
            PARTITION BY s.session_id
            ORDER BY COALESCE((SELECT SUM(input_tokens + output_tokens + cache_creation_tokens + cache_read_tokens)
                FROM token_usage WHERE session_id = s.id), 0) DESC,
                s.present_on_disk DESC, s.last_timestamp DESC, s.id ASC
        ) AS canonical_id
        FROM sessions s WHERE s.provider = 'codex' AND s.session_id IS NOT NULL
    )
    UPDATE sessions SET superseded_by = (
        SELECT CASE WHEN copies.id != copies.canonical_id THEN copies.canonical_id END
        FROM copies WHERE copies.id = sessions.id
    ) WHERE provider = 'codex';")?;
    Ok(())
}

fn inherit_codex_exec_wrapper_models_tx(tx: &rusqlite::Transaction<'_>) -> Result<usize> {
    Ok(tx.execute(CODEX_INHERIT_WRAPPER_MODEL_SQL, [])?)
}

fn codex_forked_from_id_from_file(path: &Path) -> Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    let reader = crate::parser::transcript_reader(path)?;

    for line in reader.lines() {
        let line = line?;
        if !line.contains("session_meta") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if record["type"].as_str() != Some("session_meta") {
            continue;
        }
        return Ok(record["payload"]["forked_from_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned));
    }

    Ok(None)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn backfill_codex_pr_links(path: &Path) -> Result<Vec<(i64, String, String, String)>> {
    let reader = crate::parser::transcript_reader(path)?;
    let mut gh_pr_call_ids = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut links = Vec::new();

    for line in reader.lines() {
        let line = line?;
        if !is_pr_candidate_line(&line) {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let timestamp = record["timestamp"].as_str().unwrap_or_default();
        let payload = match record["type"].as_str() {
            Some("response_item") | Some("event_msg") => &record["payload"],
            Some("message") => &record,
            _ => continue,
        };

        match payload["type"].as_str() {
            Some("function_call") | Some("custom_tool_call") => {
                if payload_has_gh_pr_command(payload)
                    && let Some(call_id) = payload["call_id"]
                        .as_str()
                        .or_else(|| payload["id"].as_str())
                {
                    gh_pr_call_ids.insert(call_id.to_string());
                }
            }
            Some("exec_command_end") if payload_has_gh_pr_command(payload) => {
                append_links_from_value_fields(
                    &mut links,
                    &mut seen,
                    payload,
                    timestamp,
                    &["stdout", "stderr", "aggregated_output", "output"],
                );
            }
            Some("function_call_output") | Some("custom_tool_call_output") => {
                let call_id = payload["call_id"]
                    .as_str()
                    .or_else(|| payload["id"].as_str());
                let trusted = call_id.is_some_and(|id| gh_pr_call_ids.contains(id));
                if trusted {
                    append_links_from_value_fields(
                        &mut links,
                        &mut seen,
                        payload,
                        timestamp,
                        &["output", "stdout", "stderr", "aggregated_output"],
                    );
                }
            }
            Some("agent_message") => {
                if let Some(text) = payload["message"].as_str()
                    && looks_like_final_pr_text(text)
                {
                    append_links_from_text(&mut links, &mut seen, text, timestamp);
                }
            }
            Some("message") if payload["role"].as_str() == Some("assistant") => {
                if let Some(text) = codex_message_text(payload)
                    && looks_like_final_pr_text(&text)
                {
                    append_links_from_text(&mut links, &mut seen, &text, timestamp);
                }
            }
            _ => {}
        }
    }

    Ok(links)
}

fn backfill_pi_pr_links(path: &Path) -> Result<Vec<(i64, String, String, String)>> {
    let file = std::fs::File::open(path)?;
    let reader = std::io::BufReader::new(file);
    let mut gh_pr_tool_call_ids = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut links = Vec::new();

    for line in reader.lines() {
        let line = line?;
        if !is_pr_candidate_line(&line) {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if record["type"].as_str() != Some("message") {
            continue;
        }
        let timestamp = record["timestamp"].as_str().unwrap_or_default();
        let msg = &record["message"];
        match msg["role"].as_str() {
            Some("assistant") => {
                if let Some(content) = msg["content"].as_array() {
                    for block in content {
                        match block["type"].as_str() {
                            Some("toolCall") => {
                                if block["name"].as_str().is_some_and(is_shell_tool)
                                    && value_has_gh_pr_command(&block["arguments"])
                                    && let Some(id) = block["id"].as_str()
                                {
                                    gh_pr_tool_call_ids.insert(id.to_string());
                                }
                            }
                            Some("text") => {
                                if let Some(text) = block["text"].as_str()
                                    && looks_like_final_pr_text(text)
                                {
                                    append_links_from_text(&mut links, &mut seen, text, timestamp);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some("toolResult") => {
                let matched_call = ["toolCallId", "tool_call_id", "callId", "id"]
                    .iter()
                    .filter_map(|field| msg[*field].as_str())
                    .any(|id| gh_pr_tool_call_ids.contains(id));
                if msg["toolName"].as_str().is_some_and(is_shell_tool) && matched_call {
                    append_links_from_text(
                        &mut links,
                        &mut seen,
                        &content_text_any(&msg["content"]),
                        timestamp,
                    );
                }
            }
            Some("bashExecution") if payload_has_gh_pr_command(msg) => {
                append_links_from_value_fields(
                    &mut links,
                    &mut seen,
                    msg,
                    timestamp,
                    &["output", "stdout", "stderr", "text"],
                );
            }
            _ => {}
        }
    }

    Ok(links)
}

fn is_pr_candidate_line(line: &str) -> bool {
    line.contains("github.com/") || line.to_ascii_lowercase().contains("gh pr")
}

fn append_links_from_value_fields(
    links: &mut Vec<(i64, String, String, String)>,
    seen: &mut BTreeSet<String>,
    value: &serde_json::Value,
    timestamp: &str,
    fields: &[&str],
) {
    for field in fields {
        if let Some(text) = value[*field].as_str() {
            append_links_from_text(links, seen, text, timestamp);
        }
    }
}

fn append_links_from_text(
    links: &mut Vec<(i64, String, String, String)>,
    seen: &mut BTreeSet<String>,
    text: &str,
    timestamp: &str,
) {
    for link in extract_github_pr_links(text, timestamp) {
        if seen.insert(link.1.clone()) {
            links.push(link);
        }
    }
}

fn payload_has_gh_pr_command(payload: &serde_json::Value) -> bool {
    ["command", "cmd", "parsed_cmd", "arguments", "args", "input"]
        .iter()
        .any(|field| value_has_gh_pr_command(&payload[*field]))
}

fn value_has_gh_pr_command(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(s) => looks_like_gh_pr_command(s),
        serde_json::Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            looks_like_gh_pr_command(&joined) || items.iter().any(value_has_gh_pr_command)
        }
        serde_json::Value::Object(map) => map.values().any(value_has_gh_pr_command),
        _ => false,
    }
}

fn codex_message_text(payload: &serde_json::Value) -> Option<String> {
    if let Some(s) = payload["message"].as_str() {
        return Some(s.to_string());
    }
    let content = payload["content"].as_array()?;
    let parts: Vec<&str> = content
        .iter()
        .filter_map(|b| b["text"].as_str().filter(|t| !t.is_empty()))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn content_text_any(content: &serde_json::Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"].as_str() == Some("text"))
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_shell_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "bash" | "shell" | "exec"
    )
}

pub struct IndexStore {
    conn: Connection,
    db_path: PathBuf,
}

/// Exclusive advisory file lock guard for mutating index operations
/// (schema initialization/migration, sync, rebuild, prune, merge, vacuum).
/// Prevents concurrent `scriber` processes from reading stale `sessions`
/// snapshots and colliding on `UNIQUE(file_path)` or duplicating parse work.
struct IndexLockGuard {
    file: std::fs::File,
}

impl Drop for IndexLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

// --- Public result types ---

#[derive(Debug, Clone, Serialize)]
pub struct IndexedSession {
    pub rowid: i64,
    pub provider: String,
    pub project_name: String,
    pub session_id: Option<String>,
    pub file_path: String,
    pub first_timestamp_ms: Option<i64>,
    pub last_timestamp_ms: Option<i64>,
    pub message_count: i64,
    pub duration_ms: i64,
    pub model: Option<String>,
    pub extras: Option<String>,
    pub present_on_disk: bool,
    pub archived_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectCostRow {
    pub project: String,
    pub session_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderCostRow {
    pub provider: String,
    pub session_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub models: Vec<String>,
}

/// Worktree-level breakdown within a canonical project.
#[derive(Debug, Clone, Serialize)]
pub struct WorktreeSummaryRow {
    pub worktree: String,
    pub raw_cwd: String,
    pub session_count: i64,
    pub cost_usd: f64,
    pub last_timestamp_ms: Option<i64>,
}

/// Canonical project view rolling up all worktrees, subdirectories, and
/// providers belonging to the same repository.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectSummaryRow {
    pub project: String,
    pub label: String,
    pub repo_remote: Option<String>,
    pub session_count: i64,
    pub worktree_count: usize,
    pub worktrees: Vec<WorktreeSummaryRow>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub last_timestamp_ms: Option<i64>,
}

/// Lightweight spend & session count aggregate (used by `budget` instead of
/// running the 13-query `query_summary` report).
#[derive(Debug, Clone, Serialize)]
pub struct SpendTotals {
    pub total_sessions: i64,
    pub total_cost: f64,
}

/// Decompressed message stored in `messages` (enables exporting retained
/// off-disk sessions and fast context retrieval).
#[derive(Debug, Clone, Serialize)]
pub struct StoredMessage {
    pub message_type: String,
    pub content: String,
    pub timestamp_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionCostRow {
    pub provider: String,
    pub project: String,
    pub session_id: Option<String>,
    pub first_timestamp_ms: Option<i64>,
    pub models: Vec<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
}

/// Unlimited grand-total aggregate for the `cost` views, computed independently
/// of `--limit` so the `TOTAL` row reflects every matching project/session, not
/// just the top-N that are displayed. Matches the model totals reported by
/// [`IndexStore::query_model_usage`] (same `SUM(token_usage.cost_usd)`).
///
/// The two cost views display *different* populations, so two session counts are
/// exposed: `session_count` (every session, matching the `LEFT JOIN` in
/// [`IndexStore::query_cost_by_project`]) drives the by-project `TOTAL`/caption,
/// while `usage_session_count` (token-bearing sessions only, matching
/// [`IndexStore::query_cost_per_session`]) drives the per-session caption.
#[derive(Debug, Clone, Serialize)]
pub struct CostSummary {
    pub session_count: i64,
    pub usage_session_count: i64,
    pub project_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolRow {
    pub tool_name: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionToolRow {
    pub project: String,
    pub session_id: Option<String>,
    pub first_timestamp_ms: Option<i64>,
    pub tools: HashMap<String, i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub session_rowid: i64,
    pub message_rowid: i64,
    pub provider: String,
    pub project_name: String,
    pub session_id: Option<String>,
    pub message_timestamp_ms: Option<i64>,
    pub message_type: String,
    pub snippet: String,
    pub rank: f64,
    pub context_before: Vec<SearchContextMessage>,
    pub context_after: Vec<SearchContextMessage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchContextMessage {
    pub message_type: String,
    pub content: String,
    pub timestamp_ms: Option<i64>,
}

pub struct SearchFtsOptions<'a> {
    pub query: &'a str,
    pub project_filter: Option<&'a str>,
    pub filter: &'a ResolvedFilter,
    pub role_filter: Option<&'a str>,
    pub tool_filter: Option<&'a str>,
    pub file_filter: Option<&'a str>,
    pub pr_filter: Option<&'a str>,
    pub context: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MergeReport {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
    pub messages_merged: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryData {
    pub total_sessions: i64,
    pub sessions_today: i64,
    pub sessions_this_week: i64,
    pub total_cost: f64,
    pub week_cost: f64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cache_creation: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub total_cache_read: i64,
    pub top_projects: Vec<(String, i64)>,
    pub top_tools: Vec<(String, i64)>,
    pub top_stop_reasons: Vec<(String, i64)>,
    pub most_recent: Option<MostRecentSession>,
    // Extended metric summary
    pub thinking_block_count: i64,
    pub avg_turn_duration_ms: Option<f64>,
    pub median_turn_duration_ms: Option<f64>,
    pub pr_count: i64,
    pub files_modified_count: i64,
    pub model_distribution: Vec<(String, i64, f64)>, // (model_family, sessions, cost)
}

#[derive(Debug, Clone, Serialize)]
pub struct MostRecentSession {
    pub project: String,
    pub session_id: String,
    pub first_timestamp_ms: i64,
    pub model: Option<String>,
    pub message_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurnStatsRow {
    pub project: String,
    pub turn_count: i64,
    pub avg_duration_ms: f64,
    pub p50_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub max_duration_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrLinkRow {
    pub provider: String,
    pub project: String,
    pub session_id: Option<String>,
    pub pr_number: i64,
    pub pr_url: String,
    pub pr_repository: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileModRow {
    pub file_path: String,
    pub modification_count: i64,
    pub distinct_session_count: i64,
    pub last_touched_timestamp_ms: Option<i64>,
    pub top_project: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUsageRow {
    pub model: String,
    pub session_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub avg_cost_per_session_usd: f64,
    pub avg_tokens_per_session: f64,
    pub service_tiers: Vec<String>,
    pub inference_geos: Vec<String>,
    pub avg_speed: Option<f64>,
    pub total_iterations: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionModelUsageRow {
    pub model: String,
    pub assistant_message_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub inference_geos: Vec<String>,
    pub service_tiers: Vec<String>,
    pub avg_speed: Option<f64>,
    pub iterations: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopReasonRow {
    pub stop_reason: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentRow {
    pub filename: String,
    pub mime_type: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PermissionChangeRow {
    pub mode: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionDetail {
    pub provider: String,
    pub project: String,
    pub file_path: String,
    pub session_id: Option<String>,
    pub first_timestamp_ms: Option<i64>,
    pub last_timestamp_ms: Option<i64>,
    pub duration_ms: i64,
    pub message_count: i64,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub cost_usd: f64,
    pub thinking_block_count: i64,
    pub files_modified: Vec<String>,
    pub tools: Vec<ToolRow>,
    pub pr_links: Vec<PrLinkRow>,
    pub turn_stats: Option<TurnStatsRow>,
    pub stop_reasons: Vec<StopReasonRow>,
    pub attachments: Vec<AttachmentRow>,
    pub permission_changes: Vec<PermissionChangeRow>,
    pub model_usage: Vec<SessionModelUsageRow>,
    pub subagent_files: Vec<String>,
    pub extras: Option<String>,
    pub present_on_disk: bool,
    pub archived_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatusRow {
    pub provider: String,
    pub root_dir: String,
    pub enabled: bool,
    pub discovered_files: usize,
    pub parse_failures: Option<usize>,
    pub indexed_sessions: i64,
    pub live_sessions: i64,
    pub retained_sessions: i64,
    pub archived_sessions: i64,
    pub last_sync: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RetentionStats {
    pub total_sessions: i64,
    pub live_sessions: i64,
    pub retained_sessions: i64,
    pub archived_sessions: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimelineRow {
    pub bucket: String,
    pub session_count: i64,
    pub cost_usd: f64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_write_coverage: CacheWriteCoverage,
    pub cache_read_tokens: i64,
    pub tool_calls: i64,
    pub pr_count: i64,
    pub avg_turn_duration_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActivityData {
    pub summary: SummaryData,
    pub recent_sessions: Vec<IndexedSession>,
    pub recent_prs: Vec<PrLinkRow>,
    pub hot_files: Vec<FileModRow>,
    pub slow_projects: Vec<TurnStatsRow>,
}

type SessionRow = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
    Option<String>,
    Option<String>,
    i64,
    Option<i64>,
);

#[derive(Default)]
struct ModelUsageAccumulator {
    session_ids: HashSet<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_creation_tokens: i64,
    cache_write_coverage: CacheWriteCoverage,
    cache_read_tokens: i64,
    cost_usd: f64,
    service_tiers: BTreeSet<String>,
    inference_geos: BTreeSet<String>,
    speed_sum: f64,
    speed_samples: u64,
    total_iterations: i64,
}

/// Repair only unknown rows on an unchanged source. Matching the other
/// counters prevents a partial parse from replacing richer retained data.
/// A recovered write may already be included in gross prompt input (Codex).
fn backfill_cache_writes(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    provider: &str,
    entry: &crate::providers::ProviderRecord,
) -> Result<bool> {
    use crate::types::TokenUsage;
    let mut stmt = tx.prepare_cached(
        "UPDATE token_usage
         SET cache_write_reported = ?1, cache_write_unreported = ?2,
             input_tokens = ?3, cache_creation_tokens = ?4,
             cost_usd = CASE WHEN cost_source = 'computed' AND cache_creation_tokens != ?4
                             THEN ?5 ELSE cost_usd END,
             fast_usage = CASE WHEN cache_creation_tokens != ?4 THEN ?6 ELSE fast_usage END
         WHERE session_id = ?7 AND model IS ?8 AND cache_write_reported IS NULL
           AND output_tokens = ?9 AND cache_read_tokens = ?10
           AND (cache_creation_tokens = ?4 OR cache_creation_tokens = 0)
           AND (input_tokens = ?3 OR (?11 AND cache_creation_tokens = 0 AND input_tokens = ?3 + ?4))",
    )?;
    let mut update = |model: Option<&str>,
                      usage: &TokenUsage,
                      fast: &TokenUsage,
                      coverage: CacheWriteCoverage|
     -> Result<usize> {
        let coverage = coverage.for_usage(usage);
        let fast_json = (fast.total_tokens() > 0)
            .then(|| serde_json::to_string(fast))
            .transpose()?;
        Ok(stmt.execute(params![
            coverage.reported,
            coverage.unreported,
            usage.input_tokens as i64,
            usage.cache_creation_tokens as i64,
            usage.cost_with_fast_usage(model, fast),
            fast_json,
            id,
            model,
            usage.output_tokens as i64,
            usage.cache_read_tokens as i64,
            matches!(provider, "codex" | "copilot"),
        ])?)
    };
    let mut updated = 0;
    if entry.model_usage.is_empty() {
        updated += update(
            entry.model.as_deref(),
            &entry.usage,
            &TokenUsage::default(),
            entry.cache_write_coverage,
        )?;
    } else {
        for (model, stats) in &entry.model_usage {
            updated += update(
                (!model.is_empty()).then_some(model.as_str()),
                &stats.usage,
                &stats.fast_usage,
                stats.cache_write_coverage,
            )?;
        }
    }
    Ok(updated > 0)
}

// --- Internal sync types ---

/// A `sessions` row's identity and on-disk fingerprint, loaded at the start of
/// a sync so changed/unchanged/missing files can be reconciled in one pass.
#[derive(Clone)]
struct KnownFile {
    id: i64,
    size: i64,
    mtime: i64,
    present: i64,
    needs_coverage: bool,
    /// `size:mtime` fingerprint of the last cache-write backfill attempt.
    backfill_fp: Option<String>,
    file_path: String,
}

impl IndexStore {
    pub fn open() -> Result<Self> {
        let dir = crate::scriber_dir()?;
        Self::open_at(&dir.join("index.db"))
    }

    /// Open (or create) an index at an explicit path. Used by integration
    /// tests so they don't have to mutate `$HOME`.
    pub fn open_at(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        // If the DB file doesn't exist yet (or is empty), serialize cold-start
        // initialization BEFORE opening SQLite so concurrent processes don't
        // deadlock upgrading SHARED → EXCLUSIVE during `PRAGMA journal_mode=WAL`.
        let needs_init_lock = db_path != Path::new(":memory:")
            && !db_path.as_os_str().is_empty()
            && std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0) == 0;
        let init_lock = if needs_init_lock {
            Self::acquire_write_lock_at(db_path)?
        } else {
            None
        };

        let conn = Connection::open(db_path)?;
        // Apply connection-local pragmas first (with busy_timeout=30000) so no
        // write lock is taken during warm opens.
        conn.execute_batch(
            "PRAGMA busy_timeout=30000;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-32000;
             PRAGMA mmap_size=268435456;
             PRAGMA journal_size_limit=67108864;",
        )?;
        let store = Self {
            conn,
            db_path: db_path.to_path_buf(),
        };
        store.ensure_wal_and_schema(init_lock)?;
        Ok(store)
    }

    fn acquire_write_lock_at(db_path: &Path) -> Result<Option<IndexLockGuard>> {
        if db_path == Path::new(":memory:") || db_path.as_os_str().is_empty() {
            return Ok(None);
        }
        let mut lock_os = db_path.as_os_str().to_os_string();
        lock_os.push(".lock");
        let lock_path = PathBuf::from(lock_os);
        if let Some(parent) = lock_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .with_context(|| format!("opening index lock {}", lock_path.display()))?;
        file.lock()
            .with_context(|| format!("locking index lock {}", lock_path.display()))?;
        Ok(Some(IndexLockGuard { file }))
    }

    fn acquire_write_lock(&self) -> Result<Option<IndexLockGuard>> {
        Self::acquire_write_lock_at(&self.db_path)
    }

    fn is_wal_mode(&self) -> bool {
        self.conn
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .map(|mode| mode.eq_ignore_ascii_case("wal"))
            .unwrap_or(false)
    }

    fn schema_is_current(&self) -> bool {
        let stored_version: Option<i64> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse().ok());

        stored_version == Some(SCHEMA_VERSION)
            && self
                .meta_get("pricing_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                >= PRICING_REVISION
            && self.meta_get("pricing_overrides_fp").unwrap_or_default()
                == crate::types::active_pricing_overrides_fingerprint()
            && self.meta_get("codex_identity_revision").as_deref() == Some("1")
            && !self.codex_fork_model_revision_is_stale()
            && self
                .meta_get("project_normalization_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                >= PROJECT_NORMALIZATION_REVISION
            && self.meta_get("claudex_path_migration").as_deref() == Some("1")
            && self
                .meta_get("cursor_corrupt_turn_cleanup_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                >= CURSOR_CORRUPT_TURN_CLEANUP_REVISION
    }

    fn ensure_wal_and_schema(&self, held_lock: Option<IndexLockGuard>) -> Result<()> {
        // Fast read-only check: if the DB is already in WAL mode and at the
        // latest schema, pricing, codex identity/fork, and project normalization
        // revisions, return immediately with ZERO write locks and ZERO DDL.
        if self.is_wal_mode() && self.schema_is_current() {
            return Ok(());
        }

        // Serialize WAL transition, schema creation, and one-time migrations
        // across concurrent processes, reusing `held_lock` if cold-start open
        // already acquired it.
        let _lock = match held_lock {
            Some(guard) => Some(guard),
            None => self.acquire_write_lock()?,
        };
        // Detect pre-existing databases even if `meta('schema_version')` was deleted.
        let has_existing_sessions_table: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sessions')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        // Fresh DB: enable incremental auto-vacuum before switching journal_mode
        // or creating tables (SQLite only applies auto_vacuum before page 1 is written).
        if !has_existing_sessions_table {
            let _ = self.conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;");
        }
        if !self.is_wal_mode() {
            self.conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        }
        if self.schema_is_current() {
            return Ok(());
        }

        let stored_version: Option<i64> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse().ok());

        // The index is retentive: archived or deleted sessions cannot be
        // rebuilt from source, so schema bumps always migrate non-destructively.
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sessions (
                id              INTEGER PRIMARY KEY,
                project_name    TEXT    NOT NULL,
                file_path       TEXT    NOT NULL UNIQUE,
                file_size       INTEGER NOT NULL,
                file_mtime      INTEGER NOT NULL,
                session_id      TEXT,
                parent_session_id TEXT,
                first_timestamp INTEGER,
                last_timestamp  INTEGER,
                duration_ms     INTEGER NOT NULL DEFAULT 0,
                message_count   INTEGER NOT NULL DEFAULT 0,
                model           TEXT,
                indexed_at      INTEGER NOT NULL,
                provider        TEXT    NOT NULL DEFAULT 'claude',
                present_on_disk INTEGER NOT NULL DEFAULT 1,
                archived_at     INTEGER,
                last_seen       INTEGER,
                extras          TEXT,
                superseded_by   INTEGER,
                source_key      TEXT,
                raw_cwd         TEXT,
                worktree_name   TEXT,
                repo_remote     TEXT,
                cache_write_backfill_fp TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_sessions_project   ON sessions(project_name);
            CREATE INDEX IF NOT EXISTS idx_sessions_timestamp ON sessions(first_timestamp DESC);
            CREATE INDEX IF NOT EXISTS idx_sessions_parent    ON sessions(parent_session_id);
            CREATE INDEX IF NOT EXISTS idx_sessions_session_id ON sessions(session_id);
            CREATE TABLE IF NOT EXISTS token_usage (
                session_id            INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                model                 TEXT,
                assistant_message_count INTEGER NOT NULL DEFAULT 0,
                input_tokens          INTEGER NOT NULL DEFAULT 0,
                output_tokens         INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens     INTEGER NOT NULL DEFAULT 0,
                cost_usd              REAL    NOT NULL DEFAULT 0.0,
                inference_geo         TEXT,
                speed                 REAL,
                service_tier          TEXT,
                iterations            INTEGER NOT NULL DEFAULT 0,
                cost_source           TEXT    NOT NULL DEFAULT 'computed',
                fast_usage            TEXT,
                cache_write_reported  INTEGER,
                cache_write_unreported INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_token_usage_session ON token_usage(session_id);
            CREATE INDEX IF NOT EXISTS idx_token_usage_session_model ON token_usage(session_id, model);
            CREATE TABLE IF NOT EXISTS tool_calls (
                session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                tool_name  TEXT    NOT NULL,
                count      INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_tool_calls_session ON tool_calls(session_id);
            CREATE INDEX IF NOT EXISTS idx_tool_calls_session_name ON tool_calls(session_id, tool_name);
            CREATE TABLE IF NOT EXISTS turn_durations (
                session_rowid INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                turn_number   INTEGER NOT NULL,
                duration_ms   INTEGER NOT NULL,
                timestamp     TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_turn_durations_session ON turn_durations(session_rowid);
            CREATE TABLE IF NOT EXISTS pr_links (
                session_rowid  INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                pr_number      INTEGER NOT NULL DEFAULT 0,
                pr_url         TEXT    NOT NULL DEFAULT '',
                pr_repository  TEXT    NOT NULL DEFAULT '',
                timestamp      TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_pr_links_session ON pr_links(session_rowid);
            CREATE INDEX IF NOT EXISTS idx_pr_links_url     ON pr_links(pr_url);
            CREATE TABLE IF NOT EXISTS file_modifications (
                session_rowid      INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                file_path          TEXT    NOT NULL,
                is_snapshot_update INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS idx_file_mods_session ON file_modifications(session_rowid);
            CREATE INDEX IF NOT EXISTS idx_file_mods_path    ON file_modifications(file_path);
            CREATE TABLE IF NOT EXISTS thinking_usage (
                session_rowid   INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                thinking_blocks INTEGER NOT NULL DEFAULT 0,
                thinking_tokens INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_thinking_session ON thinking_usage(session_rowid);
            CREATE TABLE IF NOT EXISTS stop_reasons (
                session_rowid INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                stop_reason   TEXT    NOT NULL,
                count         INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_stop_reasons_session ON stop_reasons(session_rowid);
            CREATE TABLE IF NOT EXISTS attachments (
                session_rowid INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                filename      TEXT    NOT NULL,
                mime_type     TEXT    NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_attachments_session ON attachments(session_rowid);
            CREATE TABLE IF NOT EXISTS permission_changes (
                session_rowid INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                mode          TEXT    NOT NULL,
                timestamp     TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_permission_session ON permission_changes(session_rowid);
            CREATE TABLE IF NOT EXISTS messages (
                id           INTEGER PRIMARY KEY,
                session_id   INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                message_type INTEGER NOT NULL,
                timestamp    INTEGER,
                content_zstd BLOB    NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
            "#,
        )?;

        // Apply forward-only migrations for DBs created before the current schema.
        let migrated_v9 = if stored_version.is_some() || has_existing_sessions_table {
            self.migrate_schema(stored_version)?
        } else {
            // Brand-new DB: create the v9 contentless FTS5 table + all secondary indexes directly.
            self.conn.execute_batch(
                r#"
                CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                    content,
                    content = '',
                    contentless_delete = 1,
                    tokenize = 'porter unicode61'
                );
                CREATE INDEX IF NOT EXISTS idx_sessions_provider ON sessions(provider);
                CREATE INDEX IF NOT EXISTS idx_sessions_present  ON sessions(present_on_disk);
                CREATE INDEX IF NOT EXISTS idx_sessions_source   ON sessions(provider, source_key);
                CREATE INDEX IF NOT EXISTS idx_sessions_active_provider_ts
                    ON sessions(superseded_by, provider, first_timestamp DESC);
                CREATE INDEX IF NOT EXISTS idx_sessions_activity_ts
                    ON sessions(COALESCE(last_timestamp, first_timestamp));
                CREATE INDEX IF NOT EXISTS idx_sessions_active_activity
                    ON sessions(superseded_by, COALESCE(last_timestamp, first_timestamp));
                CREATE INDEX IF NOT EXISTS idx_token_usage_cost_source ON token_usage(cost_source);
                CREATE INDEX IF NOT EXISTS idx_token_usage_model_session
                    ON token_usage(model, session_id);
                CREATE INDEX IF NOT EXISTS idx_turn_durations_duration
                    ON turn_durations(duration_ms, session_rowid);
                "#,
            )?;
            false
        };

        // Ensure FTS stays in sync even if `ON DELETE CASCADE` removes `messages`.
        self.conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS trg_messages_ad AFTER DELETE ON messages BEGIN
                 DELETE FROM messages_fts WHERE rowid = old.id;
             END;",
        )?;

        if stored_version != Some(SCHEMA_VERSION) {
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?)",
                params![SCHEMA_VERSION.to_string()],
            )?;
        }

        // Reprice retained rows in place if the pricing table advanced.
        self.maybe_reprice()?;
        self.reconcile_codex_identities()?;
        self.ensure_codex_fork_models_fresh()?;
        self.maybe_normalize_projects()?;
        self.migrate_legacy_claudex_paths()?;
        self.maybe_cleanup_corrupt_cursor_turns()?;

        // After migrating legacy v8 FTS content into compressed `messages`,
        // reclaim the ~1 GB of freed pages once so the DB shrinks immediately.
        if migrated_v9 {
            let _ = self
                .conn
                .execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;");
        }

        Ok(())
    }

    fn maybe_cleanup_corrupt_cursor_turns(&self) -> Result<()> {
        let stored = self
            .meta_get("cursor_corrupt_turn_cleanup_revision")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        if stored >= CURSOR_CORRUPT_TURN_CLEANUP_REVISION {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM turn_durations
             WHERE (duration_ms >= ? OR duration_ms < 0)
               AND session_rowid IN (SELECT id FROM sessions WHERE provider = 'cursor')",
            params![CORRUPT_EPOCH_DURATION_THRESHOLD_MS],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('cursor_corrupt_turn_cleanup_revision', ?)",
            params![CURSOR_CORRUPT_TURN_CLEANUP_REVISION.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Lightweight read-only check for whether opening `db_path` will run a
    /// one-time schema/compression/normalization upgrade (used by the CLI to
    /// display a progress spinner before `IndexStore::open()` blocks).
    pub fn needs_upgrade_at(db_path: &Path) -> bool {
        if !std::fs::metadata(db_path)
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false)
        {
            return false;
        }
        let Ok(conn) = Connection::open_with_flags(
            db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return false;
        };
        let get = |k: &str| -> Option<String> {
            conn.query_row("SELECT value FROM meta WHERE key = ?1", params![k], |r| {
                r.get(0)
            })
            .ok()
        };
        let schema_ok =
            get("schema_version").and_then(|s| s.parse::<i64>().ok()) == Some(SCHEMA_VERSION);
        let pricing_ok = get("pricing_revision")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
            >= PRICING_REVISION
            && get("pricing_overrides_fp").unwrap_or_default()
                == crate::types::active_pricing_overrides_fingerprint();
        let norm_ok = get("project_normalization_revision")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
            >= PROJECT_NORMALIZATION_REVISION;
        let path_ok = get("claudex_path_migration").as_deref() == Some("1");
        !(schema_ok && pricing_ok && norm_ok && path_ok)
    }

    /// Read a key from the index `meta` table.
    pub fn meta_get_value(&self, key: &str) -> Option<String> {
        self.meta_get(key)
    }

    /// Persist a key/value pair into the index `meta` table.
    pub fn meta_set_value(&self, key: &str, value: &str) -> Result<()> {
        let _lock = self.acquire_write_lock()?;
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)",
            params![key, value],
        )?;
        Ok(())
    }

    /// Returns true if any enabled provider is due for an incremental sync.
    pub fn is_any_stale(&self, providers: &[Provider]) -> bool {
        providers.iter().any(|p| self.provider_is_stale(p))
    }

    /// Rewrite stored `<home>/.claudex/...` paths in `sessions.file_path` and
    /// `meta` (`sessions_root:*`) to `<home>/.scriber/...` so users upgrading
    /// from legacy `claudex` with extra `sources/` directories inside
    /// `~/.claudex` never trigger a needless full re-parse of tens of thousands
    /// of already-indexed files.
    fn migrate_legacy_claudex_paths(&self) -> Result<()> {
        if self.meta_get("claudex_path_migration").as_deref() == Some("1") {
            return Ok(());
        }
        if let Some(home) = dirs::home_dir() {
            let legacy_prefix = format!("{}/.claudex/", home.display());
            let new_prefix = format!("{}/.scriber/", home.display());
            let legacy_like = format!("{legacy_prefix}%");
            let tx = self.conn.unchecked_transaction()?;
            // Update sessions.file_path only when the rewritten target does not
            // already exist in `sessions` (avoids UNIQUE constraint conflicts).
            tx.execute(
                "UPDATE sessions
                 SET file_path = ?2 || substr(file_path, length(?1) + 1)
                 WHERE file_path LIKE ?3
                   AND NOT EXISTS (
                       SELECT 1 FROM sessions s2
                       WHERE s2.file_path = ?2 || substr(sessions.file_path, length(?1) + 1)
                   )",
                params![legacy_prefix, new_prefix, legacy_like],
            )?;
            // Rewrite sessions_root:* stamps so extra dirs under ~/.claudex/
            // immediately match the canonicalized ~/.scriber/ stamp.
            tx.execute(
                "UPDATE meta
                 SET value = replace(value, ?1, ?2)
                 WHERE key LIKE 'sessions_root:%' AND instr(value, ?1) > 0",
                params![legacy_prefix, new_prefix],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('claudex_path_migration', '1')",
                [],
            )?;
            tx.commit()?;
        } else {
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('claudex_path_migration', '1')",
                [],
            )?;
        }
        Ok(())
    }

    fn reconcile_codex_identities(&self) -> Result<()> {
        if self.meta_get("codex_identity_revision").as_deref() == Some("1") {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(i64, String, Option<String>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, file_path, session_id FROM sessions WHERE provider = 'codex'",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        for (id, path, session_id) in rows {
            let identity = crate::providers::codex::rollout_uuid(Path::new(&path)).or(session_id);
            tx.execute(
                "UPDATE sessions SET session_id = ?, source_key = ? WHERE id = ?",
                params![identity, identity, id],
            )?;
        }
        reconcile_codex_copies(&tx)?;
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('codex_identity_revision', '1')",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Returns true if `table` has a column named `col`. Table/column names are
    /// hardcoded literals at every call site, so the formatted PRAGMA is safe.
    fn column_exists(&self, table: &str, col: &str) -> Result<bool> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let found = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .any(|name| name == col);
        Ok(found)
    }

    /// `ALTER TABLE ADD COLUMN` is not idempotent in SQLite (there is no
    /// `IF NOT EXISTS`), so guard it with a `PRAGMA table_info` check.
    fn add_column_if_missing(&self, table: &str, col: &str, decl: &str) -> Result<()> {
        if !self.column_exists(table, col)? {
            self.conn
                .execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl};"))?;
        }
        Ok(())
    }

    /// Forward-only migration ladder keyed on the stored `schema_version`. Each
    /// step is additive and idempotent so retained data is never lost. Returns
    /// `true` when the heavy v8 → v9 FTS compression migration ran (signaling
    /// `create_schema` to reclaim freed pages once via `VACUUM`).
    fn migrate_schema(&self, from: Option<i64>) -> Result<bool> {
        let from_ver = from.unwrap_or(0);
        // v4 → v5: provider awareness + additive retention metadata.
        if from_ver < 5 {
            self.add_column_if_missing("sessions", "provider", "TEXT NOT NULL DEFAULT 'claude'")?;
            self.add_column_if_missing(
                "sessions",
                "present_on_disk",
                "INTEGER NOT NULL DEFAULT 1",
            )?;
            self.add_column_if_missing("sessions", "archived_at", "INTEGER")?;
            self.add_column_if_missing("sessions", "last_seen", "INTEGER")?;
            self.add_column_if_missing("sessions", "extras", "TEXT")?;
            self.conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_provider ON sessions(provider);
                 CREATE INDEX IF NOT EXISTS idx_sessions_present  ON sessions(present_on_disk);",
            )?;
        }
        // v5 → v6: record where each cost came from so automatic repricing never
        // overwrites provider-supplied costs.
        if from_ver < 6 {
            self.add_column_if_missing(
                "token_usage",
                "cost_source",
                "TEXT NOT NULL DEFAULT 'computed'",
            )?;
            self.conn.execute(
                "UPDATE token_usage SET cost_source = 'provider'
                 WHERE session_id IN (SELECT id FROM sessions WHERE provider = 'pi')",
                [],
            )?;
        }
        // v6 → v7: provider-scoped logical source keys.
        if from_ver < 7 {
            self.add_column_if_missing("sessions", "source_key", "TEXT")?;
            self.conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_source ON sessions(provider, source_key);",
            )?;
        }
        if from_ver < 8 {
            self.add_column_if_missing("token_usage", "fast_usage", "TEXT")?;
            self.add_column_if_missing("sessions", "superseded_by", "INTEGER")?;
        }
        // v8 → v9: canonical project/worktree columns, missing indexes, and
        // zstd-compressed `messages` table + contentless `messages_fts`.
        let mut migrated_fts = false;
        if from_ver < 9 {
            self.add_column_if_missing("sessions", "raw_cwd", "TEXT")?;
            self.add_column_if_missing("sessions", "worktree_name", "TEXT")?;
            self.add_column_if_missing("sessions", "repo_remote", "TEXT")?;
            self.conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_provider ON sessions(provider);
                 CREATE INDEX IF NOT EXISTS idx_sessions_present  ON sessions(present_on_disk);
                 CREATE INDEX IF NOT EXISTS idx_sessions_source   ON sessions(provider, source_key);
                 CREATE INDEX IF NOT EXISTS idx_sessions_active_provider_ts
                     ON sessions(superseded_by, provider, first_timestamp DESC);
                 CREATE INDEX IF NOT EXISTS idx_sessions_activity_ts
                     ON sessions(COALESCE(last_timestamp, first_timestamp));
                 CREATE INDEX IF NOT EXISTS idx_token_usage_cost_source
                     ON token_usage(cost_source);",
            )?;
            migrated_fts = self.migrate_messages_fts_v9()?;
        }
        // v9 → v10: targeted covering indexes for fast summary, model, and
        // median turn-duration queries.
        if from_ver < 10 {
            self.conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_sessions_active_activity
                     ON sessions(superseded_by, COALESCE(last_timestamp, first_timestamp));
                 CREATE INDEX IF NOT EXISTS idx_token_usage_model_session
                     ON token_usage(model, session_id);
                 CREATE INDEX IF NOT EXISTS idx_turn_durations_duration
                     ON turn_durations(duration_ms, session_rowid);",
            )?;
        }
        // v10 → v11: NULL preserves unknown coverage for retained usage.
        if from_ver < 11 {
            self.add_column_if_missing("token_usage", "cache_write_reported", "INTEGER")?;
            self.add_column_if_missing("token_usage", "cache_write_unreported", "INTEGER")?;
        }
        // v11 → v12: remember the (size, mtime) of the last cache-write backfill
        // attempt so legacy rows that can never match are not re-parsed forever.
        if from_ver < 12 {
            self.add_column_if_missing("sessions", "cache_write_backfill_fp", "TEXT")?;
        }
        Ok(migrated_fts)
    }

    /// Migrate legacy v1–v8 `messages_fts(session_id, message_type, content, timestamp)`
    /// into zstd-compressed `messages` + contentless `messages_fts(content)` in
    /// bounded chunks so even multi-GB databases migrate cleanly with low RAM.
    fn migrate_messages_fts_v9(&self) -> Result<bool> {
        let fts_sql: Option<String> = self
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'messages_fts'",
                [],
                |r| r.get(0),
            )
            .ok();

        match fts_sql.as_deref() {
            None => {
                self.conn.execute_batch(
                    "CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                         content,
                         content = '',
                         contentless_delete = 1,
                         tokenize = 'porter unicode61'
                     );",
                )?;
                return Ok(false);
            }
            Some(sql) if !sql.contains("session_id") => {
                // Already migrated to v9 contentless FTS5.
                return Ok(false);
            }
            Some(_) => {}
        }

        // Migrate legacy rows in chunks inside a single transaction.
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS trg_messages_ad;
             DELETE FROM messages;
             DROP TABLE IF EXISTS messages_fts_v9;
             CREATE VIRTUAL TABLE messages_fts_v9 USING fts5(
                 content,
                 content = '',
                 contentless_delete = 1,
                 tokenize = 'porter unicode61'
             );",
        )?;

        const CHUNK: i64 = 25_000;
        let mut last_rowid: i64 = 0;
        loop {
            let batch: Vec<(i64, i64, String, String, Option<i64>)> = {
                let mut sel = tx.prepare_cached(
                    "SELECT f.rowid, CAST(f.session_id AS INTEGER),
                            COALESCE(f.message_type, 'assistant'),
                            COALESCE(f.content, ''),
                            CASE WHEN typeof(f.timestamp) = 'integer' THEN f.timestamp
                                 WHEN typeof(f.timestamp) = 'text' AND f.timestamp GLOB '[0-9]*'
                                      THEN CAST(f.timestamp AS INTEGER)
                                 ELSE NULL END
                     FROM messages_fts f
                     WHERE f.rowid > ?
                       AND EXISTS (SELECT 1 FROM sessions s WHERE s.id = CAST(f.session_id AS INTEGER))
                     ORDER BY f.rowid ASC
                     LIMIT ?",
                )?;
                sel.query_map(params![last_rowid, CHUNK], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if batch.is_empty() {
                break;
            }
            last_rowid = batch.last().map(|r| r.0).unwrap_or(last_rowid);

            let mut ins_msg = tx.prepare_cached(
                "INSERT INTO messages (session_id, message_type, timestamp, content_zstd)
                 VALUES (?, ?, ?, ?)",
            )?;
            let mut ins_fts =
                tx.prepare_cached("INSERT INTO messages_fts_v9 (rowid, content) VALUES (?, ?)")?;
            for (_, sid, msg_type, content, ts) in batch {
                let blob = compress_message(&content)?;
                ins_msg.execute(params![sid, encode_msg_type(&msg_type), ts, blob])?;
                let new_id = tx.last_insert_rowid();
                ins_fts.execute(params![new_id, content])?;
            }
        }

        tx.execute_batch(
            "DROP TABLE messages_fts;
             ALTER TABLE messages_fts_v9 RENAME TO messages_fts;
             INSERT INTO messages_fts(messages_fts) VALUES('optimize');",
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Normalize existing `sessions` rows through the 4-layer Git-first project
    /// & worktree resolver in place, preserving `raw_cwd` and rolling worktrees
    /// into their canonical repository root.
    fn maybe_normalize_projects(&self) -> Result<()> {
        let stored: i64 = self
            .meta_get("project_normalization_revision")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if stored >= PROJECT_NORMALIZATION_REVISION {
            return Ok(());
        }

        let overrides = crate::config::source_config()
            .map(|c| c.projects)
            .unwrap_or_default();
        let mut resolver = ProjectResolver::new(&overrides);

        type ProjectNormRow = (i64, String, Option<String>, Option<String>, Option<String>);
        let rows: Vec<ProjectNormRow> = {
            let mut stmt = self.conn.prepare(
                "SELECT s.id,
                        COALESCE(s.raw_cwd, s.project_name),
                        s.project_name,
                        s.repo_remote,
                        (SELECT p.pr_repository FROM pr_links p
                         WHERE p.session_rowid = s.id AND p.pr_repository != ''
                         LIMIT 1)
                 FROM sessions s",
            )?;
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        // Pass 1: seed known canonical roots deterministically (prefer primary
        // roots with highest session count and shortest paths so secondary
        // clones or subdirectories never hijack `known_by_remote`).
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for (_, raw_cwd, _, _, _) in &rows {
            *counts.entry(raw_cwd.as_str()).or_insert(0) += 1;
        }
        let mut seed_order: Vec<usize> = (0..rows.len()).collect();
        seed_order.sort_by(|&a, &b| {
            let ca = counts.get(rows[a].1.as_str()).copied().unwrap_or(0);
            let cb = counts.get(rows[b].1.as_str()).copied().unwrap_or(0);
            cb.cmp(&ca)
                .then_with(|| rows[a].1.len().cmp(&rows[b].1.len()))
                .then_with(|| rows[a].1.cmp(&rows[b].1))
        });
        for idx in seed_order {
            let (_, raw_cwd, _, repo_remote, pr_repo) = &rows[idx];
            let hint = repo_remote.as_deref().or(pr_repo.as_deref());
            resolver.register_known_root(raw_cwd, hint);
        }

        // Pass 2: resolve every row and update in one transaction.
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut upd = tx.prepare_cached(
                "UPDATE sessions
                 SET raw_cwd = ?, project_name = ?, worktree_name = ?, repo_remote = ?
                 WHERE id = ?",
            )?;
            for (id, raw_cwd, current_project, repo_remote, pr_repo) in rows {
                let hint = repo_remote.as_deref().or(pr_repo.as_deref());
                let resolved = resolver.resolve(&raw_cwd, hint);
                let new_project = if resolved.project_root.is_empty() {
                    current_project.unwrap_or_default()
                } else {
                    resolved.project_root
                };
                upd.execute(params![
                    resolved.raw_cwd,
                    new_project,
                    resolved.worktree_name,
                    resolved.repo_remote,
                    id,
                ])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('project_normalization_revision', ?)",
            params![PROJECT_NORMALIZATION_REVISION.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Sync any provider whose index is stale. Each provider has its own
    /// staleness window and data-root stamp, so they sync independently.
    pub fn ensure_fresh(&mut self, providers: &[Provider]) -> Result<()> {
        if !providers.iter().any(|p| self.provider_is_stale(p)) {
            return Ok(());
        }

        // Serialize concurrent syncs across processes and re-check staleness
        // once the lock is held so parallel `scriber` invocations wait cleanly
        // for the first sync to finish instead of colliding on writes.
        let _lock = self.acquire_write_lock()?;
        let stale: Vec<&Provider> = providers
            .iter()
            .filter(|p| self.provider_is_stale(p))
            .collect();
        if stale.is_empty() {
            return Ok(());
        }

        let mut result = Ok(());
        for provider in stale {
            if let Err(e) = self.sync_provider_locked(provider) {
                result = Err(e);
                break;
            }
        }
        result
    }

    /// A provider is stale when it has never synced, its staleness window has
    /// elapsed, or its data root changed since the last sync — the last guards a
    /// `SCRIBER_DIR` shared across different `$HOME` values from serving rows
    /// indexed under a previous home.
    fn provider_is_stale(&self, provider: &Provider) -> bool {
        let id = provider.id();
        let last_sync: Option<u64> = self
            .meta_get(&format!("last_sync:{id}"))
            .and_then(|s| s.parse().ok());
        let root = provider.source_stamp();
        let root_changed =
            self.meta_get(&format!("sessions_root:{id}")).as_deref() != Some(root.as_str());
        let derivation_changed = match id {
            "codex" => {
                self.meta_get("codex_token_usage_revision")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0)
                    < CODEX_TOKEN_USAGE_REVISION
            }
            "claude" => {
                self.meta_get("claude_project_path_revision")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0)
                    < CLAUDE_PROJECT_PATH_REVISION
            }
            "cursor" => {
                self.meta_get("cursor_turn_duration_revision")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0)
                    < CURSOR_TURN_DURATION_REVISION
            }
            _ => false,
        };
        match last_sync {
            Some(ls) => {
                now_unix_secs().saturating_sub(ls) >= STALE_SECS
                    || root_changed
                    || derivation_changed
            }
            None => true,
        }
    }

    fn meta_get(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?", params![key], |r| {
                r.get::<_, String>(0)
            })
            .ok()
    }

    fn pr_link_revision_key(provider_id: &str) -> String {
        format!("pr_link_derivation_revision:{provider_id}")
    }

    fn pr_link_derivation_is_stale(&self, provider_id: &str) -> bool {
        self.meta_get(&Self::pr_link_revision_key(provider_id))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
            < PR_LINK_DERIVATION_REVISION
    }

    fn stamp_pr_link_derivation(&self, provider_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)",
            params![
                Self::pr_link_revision_key(provider_id),
                PR_LINK_DERIVATION_REVISION.to_string()
            ],
        )?;
        Ok(())
    }

    fn codex_fork_model_revision_is_stale(&self) -> bool {
        self.meta_get("codex_fork_model_revision")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
            < CODEX_FORK_MODEL_REVISION
    }

    fn stamp_codex_fork_model_revision(&self) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('codex_fork_model_revision', ?)",
            params![CODEX_FORK_MODEL_REVISION.to_string()],
        )?;
        Ok(())
    }

    fn ensure_codex_fork_models_fresh(&self) -> Result<usize> {
        if !self.codex_fork_model_revision_is_stale() {
            return Ok(0);
        }
        let mut updated = 0usize;
        updated += self.backfill_codex_fork_parent_ids()?;
        updated += self.inherit_codex_exec_wrapper_models()?;
        self.stamp_codex_fork_model_revision()?;
        Ok(updated)
    }

    fn backfill_codex_fork_parent_ids(&self) -> Result<usize> {
        let rows = {
            let mut stmt = self.conn.prepare(
                "SELECT id, file_path FROM sessions
                 WHERE provider = 'codex' AND parent_session_id IS NULL",
            )?;
            stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.unchecked_transaction()?;
        let mut updated = 0usize;
        {
            let mut upd =
                tx.prepare_cached("UPDATE sessions SET parent_session_id = ? WHERE id = ?")?;
            for (id, file_path) in rows {
                let Some(parent_id) = codex_forked_from_id_from_file(Path::new(&file_path))? else {
                    continue;
                };
                updated += upd.execute(params![parent_id, id])?;
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    fn inherit_codex_exec_wrapper_models(&self) -> Result<usize> {
        Ok(self.conn.execute(CODEX_INHERIT_WRAPPER_MODEL_SQL, [])?)
    }

    /// Backfill provider-derived PR links without reparsing full sessions. This
    /// scans only lines containing PR URL candidates or `gh pr` markers, repairs
    /// just the `pr_links` child table, and is revisioned per provider so large
    /// histories pay the cost once.
    pub fn ensure_pr_links_fresh(&mut self, providers: &[Provider]) -> Result<usize> {
        let needs_backfill = providers.iter().any(|provider| {
            let id = provider.id();
            matches!(id, "codex" | "pi") && self.pr_link_derivation_is_stale(id)
        });
        if !needs_backfill {
            return Ok(0);
        }
        let _lock = self.acquire_write_lock()?;
        let mut total = 0usize;
        for provider in providers {
            let provider_id = provider.id();
            // Only Codex and Pi have targeted PR-link backfill scanners; every
            // other provider derives PR links at parse time, so allowlisting
            // guarantees we never wipe another provider's parsed PR links.
            if !matches!(provider_id, "codex" | "pi")
                || !self.pr_link_derivation_is_stale(provider_id)
            {
                continue;
            }
            total += self.backfill_provider_pr_links(provider_id)?;
            self.stamp_pr_link_derivation(provider_id)?;
        }
        Ok(total)
    }

    fn backfill_provider_pr_links(&mut self, provider_id: &str) -> Result<usize> {
        let sessions = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, file_path FROM sessions WHERE provider = ?")?;
            stmt.query_map(params![provider_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM pr_links WHERE session_rowid IN (SELECT id FROM sessions WHERE provider = ?)",
            params![provider_id],
        )?;
        let mut inserted = 0usize;
        {
            let mut insert = tx.prepare(
                "INSERT INTO pr_links (session_rowid, pr_number, pr_url, pr_repository, timestamp) VALUES (?, ?, ?, ?, ?)",
            )?;
            for (session_rowid, file_path) in sessions {
                let path = Path::new(&file_path);
                if !path.exists() {
                    continue;
                }
                let links = match provider_id {
                    "codex" => backfill_codex_pr_links(path)?,
                    "pi" => backfill_pi_pr_links(path)?,
                    _ => Vec::new(),
                };
                for (number, url, repo, timestamp) in links {
                    insert.execute(params![session_rowid, number, url, repo, timestamp])?;
                    inserted += 1;
                }
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// One-off, idempotent reprice keyed on `pricing_revision`. When the binary's
    /// pricing table has advanced past what this DB was last priced at, recompute
    /// every `cost_source = 'computed'` row, then stamp the new revision so it
    /// runs at most once per bump. Cheap no-op on every subsequent open.
    fn maybe_reprice(&self) -> Result<()> {
        let stored: i64 = self
            .meta_get("pricing_revision")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let active_fp = crate::types::active_pricing_overrides_fingerprint();
        let stored_fp = self.meta_get("pricing_overrides_fp").unwrap_or_default();
        if stored >= PRICING_REVISION && stored_fp == active_fp {
            return Ok(());
        }
        self.reprice_computed_costs()?;
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('pricing_revision', ?)",
            params![PRICING_REVISION.to_string()],
        )?;
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('pricing_overrides_fp', ?)",
            params![active_fp],
        )?;
        Ok(())
    }

    /// Recompute `cost_usd` in place for every `cost_source = 'computed'` row
    /// using the current `ModelPricing` tiers, in a single transaction. Provider-
    /// supplied costs (`'provider'`) are left untouched. This is the
    /// non-destructive counterpart to `force_rebuild`: it reprices retained and
    /// archived rows too, without re-reading source transcripts (which may be
    /// gone). Returns the number of rows updated.
    fn reprice_computed_costs(&self) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        type RepriceRow = (i64, Option<String>, i64, i64, i64, i64, f64, Option<String>);
        let rows: Vec<RepriceRow> = {
            let mut stmt = tx.prepare(
                "SELECT rowid, model, input_tokens, output_tokens,
                        cache_creation_tokens, cache_read_tokens, cost_usd, fast_usage
                 FROM token_usage WHERE cost_source = 'computed'",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?;
            mapped.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut updated = 0usize;
        {
            let mut upd =
                tx.prepare_cached("UPDATE token_usage SET cost_usd = ? WHERE rowid = ?")?;
            for (rowid, model, input, output, cache_w, cache_r, old_cost, fast_json) in &rows {
                let usage = crate::types::TokenUsage {
                    input_tokens: *input as u64,
                    output_tokens: *output as u64,
                    cache_creation_tokens: *cache_w as u64,
                    cache_read_tokens: *cache_r as u64,
                };
                let fast = match fast_json.as_deref() {
                    Some(s)
                        if !s.is_empty()
                            && s != "{\"input_tokens\":0,\"output_tokens\":0,\"cache_creation_tokens\":0,\"cache_read_tokens\":0}" =>
                    {
                        serde_json::from_str::<crate::types::TokenUsage>(s)?
                    }
                    _ => crate::types::TokenUsage::default(),
                };
                let cost = usage.cost_with_fast_usage(model.as_deref(), &fast);
                if !old_cost.is_finite() || (cost - *old_cost).abs() > 1e-12 {
                    upd.execute(params![cost, rowid])?;
                    updated += 1;
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    /// Force a full rebuild of every provider. This is the ONE destructive path
    /// — it discards retained/archived data — and only `scriber index --force`
    /// calls it.
    pub fn force_rebuild(&mut self, providers: &[Provider]) -> Result<usize> {
        let _lock = self.acquire_write_lock()?;
        self.conn.execute_batch(
            "DELETE FROM messages_fts; DELETE FROM messages; DELETE FROM sessions;",
        )?;
        self.conn.execute(
            "DELETE FROM meta
             WHERE key LIKE 'last_sync:%'
                OR key LIKE 'sessions_root:%'
                OR key LIKE 'pr_link_derivation_revision:%'
                OR key = 'project_normalization_revision'",
            [],
        )?;
        let count = self.sync_locked(providers)?;
        self.maybe_normalize_projects()?;
        let _ = self
            .conn
            .execute_batch("INSERT INTO messages_fts(messages_fts) VALUES('optimize');");
        Ok(count)
    }

    /// Run an incremental sync of every provider now (bypass staleness check).
    pub fn sync_now(&mut self, providers: &[Provider]) -> Result<usize> {
        let _lock = self.acquire_write_lock()?;
        self.sync_locked(providers)
    }

    fn sync_locked(&mut self, providers: &[Provider]) -> Result<usize> {
        let mut total = 0;
        for provider in providers {
            total += self.sync_provider_locked(provider)?;
        }
        Ok(total)
    }

    /// Incrementally sync one provider's transcripts. Every reconciliation query
    /// is scoped to `provider.id()` so a provider's sync never archives another
    /// provider's rows just because they aren't in this provider's enumeration.
    /// Callers must hold `acquire_write_lock()`.
    fn sync_provider_locked(&mut self, provider: &Provider) -> Result<usize> {
        let provider_id = provider.id();
        let rederive_codex_tokens = provider_id == "codex"
            && self
                .meta_get("codex_token_usage_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                < CODEX_TOKEN_USAGE_REVISION;
        let rederive_claude_project_paths = provider_id == "claude"
            && self
                .meta_get("claude_project_path_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                < CLAUDE_PROJECT_PATH_REVISION;
        let rederive_cursor_turn_durations = provider_id == "cursor"
            && self
                .meta_get("cursor_turn_duration_revision")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0)
                < CURSOR_TURN_DURATION_REVISION;
        let rederive_provider_data = rederive_codex_tokens
            || rederive_claude_project_paths
            || rederive_cursor_turn_durations;

        // Load known file states for THIS provider only. `id`/`present_on_disk`
        // let us re-index in place and un-archive a file that reappears.
        let mut known: HashMap<String, KnownFile> = HashMap::new();
        let mut known_by_source: HashMap<String, KnownFile> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT file_path, id, file_size, file_mtime, present_on_disk, source_key,
                        EXISTS (SELECT 1 FROM token_usage t WHERE t.session_id = sessions.id
                                AND t.cache_write_reported IS NULL),
                        cache_write_backfill_fp
                 FROM sessions WHERE provider = ? ORDER BY superseded_by IS NULL",
            )?;
            let rows = stmt.query_map(params![provider_id], |row| {
                let file_path = row.get::<_, String>(0)?;
                Ok((
                    file_path.clone(),
                    KnownFile {
                        id: row.get::<_, i64>(1)?,
                        size: row.get::<_, i64>(2)?,
                        mtime: row.get::<_, i64>(3)?,
                        present: row.get::<_, i64>(4)?,
                        needs_coverage: row.get(6)?,
                        backfill_fp: row.get(7)?,
                        file_path,
                    },
                    row.get::<_, Option<String>>(5)?,
                ))
            })?;
            for row in rows {
                let (p, k, source_key) = row?;
                if let Some(source_key) = source_key {
                    known_by_source.insert(source_key, k.clone());
                }
                known.insert(p, k);
            }
        }

        let files = provider.enumerate()?;
        let discovered_paths: HashSet<String> = files
            .iter()
            .map(|f| f.path.to_string_lossy().into_owned())
            .collect();
        let mut seen: HashSet<String> = HashSet::with_capacity(files.len());
        let now_secs = now_unix_secs() as i64;
        let mut indexed_count = 0usize;
        let mut reused_source_rows = HashSet::new();

        // Phase A (no DB write lock held): fingerprint every discovered file,
        // separating unchanged files that only need un-archiving from changed /
        // new files that must be parsed.
        struct ParseTask<'a> {
            discovered: &'a crate::providers::DiscoveredFile,
            path_str: String,
            backfill_id: Option<i64>,
            backfill_fp: Option<String>,
            size: i64,
            mtime: i64,
        }
        let mut unarchive_ids: Vec<i64> = Vec::new();
        let mut parse_tasks: Vec<ParseTask<'_>> = Vec::new();

        for discovered in &files {
            let path_str = discovered.path.to_string_lossy().into_owned();
            seen.insert(path_str.clone());
            let (size, mtime) = match provider.source_fingerprint(discovered) {
                Ok(fingerprint) => fingerprint,
                Err(_) => continue,
            };
            let mut backfill_id = None;
            let mut backfill_fp = None;
            if let Some(k) = known.get(&path_str)
                && k.size == size
                && k.mtime == mtime
                && !rederive_provider_data
            {
                if k.present == 0 {
                    unarchive_ids.push(k.id);
                }
                // Attempt each (size, mtime) at most once: legacy rows whose
                // retained counters can never match a fresh parse stay NULL
                // (unknown coverage) but must not be re-parsed on every sync.
                let fp = format!("{size}:{mtime}");
                if !k.needs_coverage || k.backfill_fp.as_deref() == Some(fp.as_str()) {
                    continue;
                }
                backfill_id = Some(k.id);
                backfill_fp = Some(fp);
            }
            parse_tasks.push(ParseTask {
                backfill_id,
                backfill_fp,
                discovered,
                path_str,
                size,
                mtime,
            });
        }

        // Phase B (parallel, bounded waves): parse changed/new files in waves of
        // 256 using `std::thread::scope`, moving message strings (`std::mem::take`)
        // instead of cloning so peak RAM stays small even on full rebuilds.
        // Worker panics propagate as errors.
        type ParsedMsg = (i64, Option<i64>, String, Vec<u8>);
        type ParsedBatchItem = (
            usize,
            Result<(crate::providers::ProviderRecord, Vec<ParsedMsg>)>,
        );
        let parse_one =
            |task: &ParseTask| -> Result<(crate::providers::ProviderRecord, Vec<ParsedMsg>)> {
                let mut entry = provider.parse(task.discovered)?;
                if task.backfill_id.is_some() {
                    entry.messages.clear();
                    return Ok((entry, Vec::new()));
                }
                let raw_msgs = std::mem::take(&mut entry.messages);
                let mut msgs = Vec::with_capacity(raw_msgs.len());
                for m in raw_msgs {
                    let blob = compress_message(&m.content)?;
                    msgs.push((
                        encode_msg_type(&m.msg_type),
                        m.timestamp_ms,
                        m.content,
                        blob,
                    ));
                }
                Ok((entry, msgs))
            };

        // Seed canonical project/worktree resolver with known non-worktree roots
        // and user config overrides before writing.
        let overrides = crate::config::source_config()
            .map(|c| c.projects)
            .unwrap_or_default();
        let mut resolver = ProjectResolver::new(&overrides);
        {
            let mut stmt = self.conn.prepare(
                "SELECT project_name, repo_remote
                 FROM sessions
                 WHERE worktree_name IS NULL
                 GROUP BY project_name
                 ORDER BY COUNT(*) DESC, LENGTH(project_name) ASC, project_name ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            for row in rows.flatten() {
                resolver.register_known_root(&row.0, row.1.as_deref());
            }
        }

        const WAVE_SIZE: usize = 256;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        if !unarchive_ids.is_empty() {
            let mut stmt = tx.prepare_cached(
                "UPDATE sessions
                 SET present_on_disk = 1, archived_at = NULL, last_seen = ?
                 WHERE id = ?",
            )?;
            for id in unarchive_ids {
                stmt.execute(params![now_secs, id])?;
            }
        }

        for (wave_offset, wave) in parse_tasks.chunks(WAVE_SIZE).enumerate() {
            let base_idx = wave_offset * WAVE_SIZE;
            let parsed_results: Vec<ParsedBatchItem> = if wave.len() <= 2 {
                wave.iter()
                    .enumerate()
                    .map(|(i, task)| (base_idx + i, parse_one(task)))
                    .collect()
            } else {
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .min(8)
                    .min(wave.len());
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let mut all_out: Vec<ParsedBatchItem> = Vec::with_capacity(wave.len());
                let mut worker_panicked = false;
                std::thread::scope(|s| {
                    let mut handles = Vec::with_capacity(workers);
                    for _ in 0..workers {
                        handles.push(s.spawn(|| {
                            let mut local = Vec::new();
                            loop {
                                let i = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                if i >= wave.len() {
                                    break;
                                }
                                local.push((base_idx + i, parse_one(&wave[i])));
                            }
                            local
                        }));
                    }
                    for h in handles {
                        match h.join() {
                            Ok(part) => all_out.extend(part),
                            Err(_) => worker_panicked = true,
                        }
                    }
                });
                if worker_panicked {
                    anyhow::bail!("parallel transcript parser worker panicked during sync");
                }
                all_out.sort_by_key(|(i, _)| *i);
                all_out
            };

            // Pre-seed resolver with non-worktree entries from this wave so
            // worktrees discovered in the same batch link immediately.
            for (task_idx, parsed) in &parsed_results {
                if let Ok((entry, _)) = parsed {
                    let raw = if entry.project_display.is_empty() {
                        &parse_tasks[*task_idx].discovered.project_display
                    } else {
                        &entry.project_display
                    };
                    resolver.register_known_root(raw, entry.repo_remote.as_deref());
                }
            }

            for (task_idx, parsed) in parsed_results {
                let task = &parse_tasks[task_idx];
                let discovered = task.discovered;
                let file_path = &discovered.path;
                let path_str = &task.path_str;
                let size = task.size;
                let mtime = task.mtime;

                let Ok((mut entry, precompressed_msgs)) = parsed else {
                    continue;
                };

                if let Some(id) = task.backfill_id {
                    if backfill_cache_writes(&tx, id, provider_id, &entry)? {
                        indexed_count += 1;
                    }
                    tx.prepare_cached(
                        "UPDATE sessions SET cache_write_backfill_fp = ?1 WHERE id = ?2",
                    )?
                    .execute(params![task.backfill_fp, id])?;
                    continue;
                }

                let discovered_source_key = discovered.source_key.clone();
                let prior = known.get(path_str);
                // Defensive lookup inside the write transaction in case a row
                // for `file_path` was inserted outside our pre-scan (or
                // duplicated in enumeration), preventing UNIQUE(file_path)
                // constraint violations.
                let existing_by_path: Option<i64> = if prior.is_some() {
                    None
                } else {
                    tx.prepare_cached("SELECT id FROM sessions WHERE file_path = ?")?
                        .query_row(params![path_str], |r| r.get(0))
                        .optional()?
                };
                let matched_by_path = prior.is_some() || existing_by_path.is_some();
                let mut reuse_id = match prior {
                    Some(k) => Some(k.id),
                    None => existing_by_path.or_else(|| {
                        discovered_source_key
                            .as_ref()
                            .and_then(|key| known_by_source.get(key))
                            .filter(|k| {
                                !discovered_paths.contains(&k.file_path)
                                    && !reused_source_rows.contains(&k.id)
                            })
                            .map(|k| k.id)
                    }),
                };

                let discovered_parent_session_id = discovered.parent_session_id.clone();

                if provider_id == "codex"
                    && !matched_by_path
                    && let Some(row_id) = reuse_id
                {
                    let retained_tokens: i64 = tx.query_row(
                    "SELECT COALESCE(SUM(input_tokens + output_tokens + cache_creation_tokens + cache_read_tokens), 0)
                     FROM token_usage WHERE session_id = ?", [row_id], |r| r.get(0))?;
                    let parsed_tokens = if entry.model_usage.is_empty() {
                        entry.usage.total_tokens()
                    } else {
                        entry
                            .model_usage
                            .values()
                            .map(|m| m.usage.total_tokens())
                            .sum()
                    };
                    if parsed_tokens < retained_tokens as u64 {
                        reuse_id = None;
                    }
                }

                if let Some(row_id) = reuse_id {
                    if !matched_by_path
                        && let Some(k) = discovered_source_key
                            .as_ref()
                            .and_then(|key| known_by_source.get(key))
                    {
                        seen.insert(k.file_path.clone());
                    }
                    reused_source_rows.insert(row_id);
                    delete_session_derived(&tx, row_id)?;
                }

                let embedded_project_is_stale = provider_id == "claude"
                    && !entry.project_display.is_empty()
                    && !Path::new(&entry.project_display).exists()
                    && Path::new(&discovered.project_display).exists();
                let raw_project = if entry.project_display.is_empty() || embedded_project_is_stale {
                    discovered.project_display.clone()
                } else {
                    entry.project_display.clone()
                };
                let pr_repo_hint = entry
                    .pr_links
                    .iter()
                    .find(|(_, _, repo, _)| !repo.is_empty())
                    .map(|(_, _, repo, _)| repo.as_str());
                let repo_hint = entry.repo_remote.as_deref().or(pr_repo_hint);
                let resolved_proj = resolver.resolve(&raw_project, repo_hint);
                let project_display = if resolved_proj.project_root.is_empty() {
                    raw_project.clone()
                } else {
                    resolved_proj.project_root
                };

                if entry.session_id.is_none() {
                    entry.session_id = file_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned());
                }
                let source_key = entry.source_key.or(discovered_source_key);
                let parent_session_id = entry.parent_session_id.or(discovered_parent_session_id);

                let archived_at: Option<i64> = if discovered.archived {
                    Some(now_secs)
                } else {
                    None
                };

                let first_ts = entry.first_timestamp.map(|d| d.timestamp_millis());
                let last_ts = entry.last_timestamp.map(|d| d.timestamp_millis());
                let session_model = session_model_label(entry.model.as_deref(), &entry.model_usage);

                let row_id = if let Some(old_id) = reuse_id {
                    let mut stmt = tx.prepare_cached(
                    r#"UPDATE sessions SET
                           project_name = ?, file_size = ?, file_mtime = ?, session_id = ?,
                           parent_session_id = ?, first_timestamp = ?, last_timestamp = ?,
                           duration_ms = ?, message_count = ?, model = ?, indexed_at = ?,
                           provider = ?, present_on_disk = 1, archived_at = ?, last_seen = ?, extras = ?,
                           source_key = ?, file_path = ?, raw_cwd = ?, worktree_name = ?, repo_remote = ?,
                           cache_write_backfill_fp = NULL
                       WHERE id = ?"#,
                )?;
                    stmt.execute(params![
                        project_display,
                        size,
                        mtime,
                        entry.session_id,
                        parent_session_id,
                        first_ts,
                        last_ts,
                        entry.duration_ms as i64,
                        entry.message_count as i64,
                        session_model,
                        now_secs,
                        provider_id,
                        archived_at,
                        now_secs,
                        entry.extras,
                        source_key,
                        path_str,
                        resolved_proj.raw_cwd,
                        resolved_proj.worktree_name,
                        resolved_proj.repo_remote,
                        old_id,
                    ])?;
                    old_id
                } else {
                    let mut stmt = tx.prepare_cached(
                    r#"INSERT INTO sessions
                       (project_name, file_path, file_size, file_mtime, session_id, parent_session_id,
                        first_timestamp, last_timestamp, duration_ms, message_count, model, indexed_at,
                        provider, present_on_disk, archived_at, last_seen, extras, source_key,
                        raw_cwd, worktree_name, repo_remote)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?)"#,
                )?;
                    stmt.execute(params![
                        project_display,
                        path_str,
                        size,
                        mtime,
                        entry.session_id,
                        parent_session_id,
                        first_ts,
                        last_ts,
                        entry.duration_ms as i64,
                        entry.message_count as i64,
                        session_model,
                        now_secs,
                        provider_id,
                        archived_at,
                        now_secs,
                        entry.extras,
                        source_key,
                        resolved_proj.raw_cwd,
                        resolved_proj.worktree_name,
                        resolved_proj.repo_remote,
                    ])?;
                    tx.last_insert_rowid()
                };

                if entry.model_usage.is_empty()
                    && (entry.usage.total_tokens() > 0 || entry.cache_write_coverage.reported > 0)
                {
                    let coverage = entry.cache_write_coverage.for_usage(&entry.usage);
                    let (cost, cost_source) = match entry.embedded_cost {
                        Some(c) => (c, "provider"),
                        None => (
                            entry.usage.cost_for_model(entry.model.as_deref()),
                            "computed",
                        ),
                    };
                    let mut stmt = tx.prepare_cached(
                        r#"INSERT INTO token_usage
                       (session_id, model, assistant_message_count, input_tokens, output_tokens,
                        cache_creation_tokens, cache_read_tokens, cost_usd,
                        inference_geo, speed, service_tier, iterations, cost_source, cache_write_reported, cache_write_unreported)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
                    )?;
                    stmt.execute(params![
                        row_id,
                        entry.model,
                        0i64,
                        entry.usage.input_tokens as i64,
                        entry.usage.output_tokens as i64,
                        entry.usage.cache_creation_tokens as i64,
                        entry.usage.cache_read_tokens as i64,
                        cost,
                        entry.inference_geo,
                        entry.speed,
                        entry.service_tier,
                        entry.iterations as i64,
                        cost_source,
                        coverage.reported,
                        coverage.unreported,
                    ])?;
                } else if !entry.model_usage.is_empty() {
                    let session_total_tokens: u64 = entry.usage.total_tokens()
                        + entry
                            .model_usage
                            .values()
                            .map(|u| u.usage.total_tokens())
                            .sum::<u64>();
                    let mut stmt = tx.prepare_cached(
                        r#"INSERT INTO token_usage
                       (session_id, model, assistant_message_count, input_tokens, output_tokens,
                        cache_creation_tokens, cache_read_tokens, cost_usd,
                        inference_geo, speed, service_tier, iterations, cost_source, fast_usage, cache_write_reported, cache_write_unreported)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
                    )?;
                    for (model, usage) in &entry.model_usage {
                        let coverage = usage.cache_write_coverage.for_usage(&usage.usage);
                        if usage.usage.total_tokens() == 0
                            && (session_total_tokens > 0 || model.is_empty())
                        {
                            continue;
                        }
                        let model_opt = if model.is_empty() {
                            None
                        } else {
                            Some(model.as_str())
                        };
                        let (cost, cost_source) = match usage.embedded_cost {
                            Some(c) => (c, "provider"),
                            None => (
                                usage
                                    .usage
                                    .cost_with_fast_usage(model_opt, &usage.fast_usage),
                                "computed",
                            ),
                        };
                        let fast_json = if usage.fast_usage.total_tokens() == 0 {
                            None
                        } else {
                            Some(serde_json::to_string(&usage.fast_usage)?)
                        };
                        stmt.execute(params![
                            row_id,
                            model_opt,
                            usage.assistant_message_count as i64,
                            usage.usage.input_tokens as i64,
                            usage.usage.output_tokens as i64,
                            usage.usage.cache_creation_tokens as i64,
                            usage.usage.cache_read_tokens as i64,
                            cost,
                            join_strings(&usage.inference_geos),
                            usage.avg_speed(),
                            join_strings(&usage.service_tiers),
                            usage.iterations as i64,
                            cost_source,
                            fast_json,
                            coverage.reported,
                            coverage.unreported,
                        ])?;
                    }
                }

                if !entry.tool_names.is_empty() {
                    let mut tool_counts: HashMap<&str, i64> = HashMap::new();
                    for name in &entry.tool_names {
                        *tool_counts.entry(name.as_str()).or_insert(0) += 1;
                    }
                    let mut stmt = tx.prepare_cached(
                        "INSERT INTO tool_calls (session_id, tool_name, count) VALUES (?, ?, ?)",
                    )?;
                    for (tool_name, count) in tool_counts {
                        stmt.execute(params![row_id, tool_name, count])?;
                    }
                }

                if !entry.turn_durations.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?, ?, ?, ?)",
                )?;
                    for (i, (dur, ts)) in entry.turn_durations.iter().enumerate() {
                        stmt.execute(params![row_id, (i + 1) as i64, *dur as i64, ts])?;
                    }
                }

                if !entry.pr_links.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO pr_links (session_rowid, pr_number, pr_url, pr_repository, timestamp) VALUES (?, ?, ?, ?, ?)",
                )?;
                    for (pr_num, url, repo, ts) in &entry.pr_links {
                        stmt.execute(params![row_id, pr_num, url, repo, ts])?;
                    }
                }

                if !entry.file_paths_modified.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO file_modifications (session_rowid, file_path, is_snapshot_update) VALUES (?, ?, 1)",
                )?;
                    for fp in &entry.file_paths_modified {
                        stmt.execute(params![row_id, fp])?;
                    }
                }

                if entry.thinking_block_count > 0 || entry.thinking_tokens.is_some() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO thinking_usage (session_rowid, thinking_blocks, thinking_tokens) VALUES (?, ?, ?)",
                )?;
                    stmt.execute(params![
                        row_id,
                        entry.thinking_block_count as i64,
                        entry.thinking_tokens.map(|t| t as i64),
                    ])?;
                }

                if !entry.stop_reason_counts.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO stop_reasons (session_rowid, stop_reason, count) VALUES (?, ?, ?)",
                )?;
                    for (reason, count) in &entry.stop_reason_counts {
                        stmt.execute(params![row_id, reason, *count as i64])?;
                    }
                }

                if !entry.attachments.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO attachments (session_rowid, filename, mime_type) VALUES (?, ?, ?)",
                )?;
                    for (filename, mime) in &entry.attachments {
                        stmt.execute(params![row_id, filename, mime])?;
                    }
                }

                if !entry.permission_modes.is_empty() {
                    let mut stmt = tx.prepare_cached(
                    "INSERT INTO permission_changes (session_rowid, mode, timestamp) VALUES (?, ?, ?)",
                )?;
                    for (mode, ts) in &entry.permission_modes {
                        stmt.execute(params![row_id, mode, ts])?;
                    }
                }

                if !precompressed_msgs.is_empty() {
                    let mut ins_msg = tx.prepare_cached(
                        "INSERT INTO messages (session_id, message_type, timestamp, content_zstd)
                     VALUES (?, ?, ?, ?)",
                    )?;
                    let mut ins_fts = tx.prepare_cached(
                        "INSERT INTO messages_fts (rowid, content) VALUES (?, ?)",
                    )?;
                    for (msg_type, ts, content, blob) in precompressed_msgs {
                        ins_msg.execute(params![row_id, msg_type, ts, blob])?;
                        let msg_id = tx.last_insert_rowid();
                        ins_fts.execute(params![msg_id, content])?;
                    }
                }

                indexed_count += 1;
            }
        }

        // Soft-delete entries whose source file is gone.
        {
            let mut upd_proj =
                tx.prepare_cached("UPDATE sessions SET project_name = ? WHERE id = ?")?;
            let mut upd_soft = tx.prepare_cached(
                "UPDATE sessions
                 SET present_on_disk = 0, archived_at = COALESCE(archived_at, ?)
                 WHERE id = ?",
            )?;
            for (path, k) in &known {
                if rederive_claude_project_paths
                    && !seen.contains(path)
                    && let Some(project) =
                        claude_project_from_stored_path(provider.root_dir(), path)
                {
                    upd_proj.execute(params![project, k.id])?;
                }
                if !seen.contains(path) && k.present == 1 {
                    upd_soft.execute(params![now_secs, k.id])?;
                }
            }
        }

        if provider_id == "codex" {
            reconcile_codex_copies(&tx)?;
            inherit_codex_exec_wrapper_models_tx(&tx)?;
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('codex_token_usage_revision', ?)",
                params![CODEX_TOKEN_USAGE_REVISION.to_string()],
            )?;
        } else if provider_id == "claude" {
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('claude_project_path_revision', ?)",
                params![CLAUDE_PROJECT_PATH_REVISION.to_string()],
            )?;
        } else if provider_id == "cursor" {
            if rederive_cursor_turn_durations {
                // Clean any remaining epoch-corrupted turns on retained-only or
                // unparseable Cursor sessions before stamping the revision.
                tx.execute(
                    "DELETE FROM turn_durations
                     WHERE (duration_ms >= ? OR duration_ms < 0)
                       AND session_rowid IN (SELECT id FROM sessions WHERE provider = 'cursor')",
                    params![CORRUPT_EPOCH_DURATION_THRESHOLD_MS],
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('cursor_turn_duration_revision', ?)",
                params![CURSOR_TURN_DURATION_REVISION.to_string()],
            )?;
        }

        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)",
            params![
                format!("last_sync:{provider_id}"),
                now_unix_secs().to_string()
            ],
        )?;
        // Stamp the provider's data root so `provider_is_stale` can invalidate
        // the staleness shortcut when the root changes (e.g. a different $HOME
        // sharing one `SCRIBER_DIR`).
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)",
            params![
                format!("sessions_root:{provider_id}"),
                provider.source_stamp()
            ],
        )?;
        tx.commit()?;

        Ok(indexed_count)
    }

    // --- Query methods ---

    pub fn query_sessions(
        &self,
        project_filter: Option<&str>,
        file_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<IndexedSession>> {
        let project = opt_like(project_filter);
        let file = opt_like(file_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"SELECT s.id, s.provider, s.project_name, s.session_id, s.file_path,
                      s.first_timestamp, s.last_timestamp, s.message_count, s.duration_ms,
                      s.model, s.extras, s.present_on_disk, s.archived_at
               FROM sessions s
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?)
                 AND (? IS NULL OR EXISTS (
                       SELECT 1
                       FROM file_modifications fm
                       WHERE fm.session_rowid = s.id
                         AND fm.file_path LIKE ?
                 )){pred}
               ORDER BY s.first_timestamp DESC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![
            project.clone(),
            project.clone(),
            project,
            file.clone(),
            file,
        ];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(IndexedSession {
                rowid: row.get(0)?,
                provider: row.get(1)?,
                project_name: row.get(2)?,
                session_id: row.get(3)?,
                file_path: row.get(4)?,
                first_timestamp_ms: row.get(5)?,
                last_timestamp_ms: row.get(6)?,
                message_count: row.get(7)?,
                duration_ms: row.get(8)?,
                model: row.get(9)?,
                extras: row.get(10)?,
                present_on_disk: row.get::<_, i64>(11)? != 0,
                archived_at: row.get(12)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn query_session_matches(
        &self,
        selector: &str,
        project_filter: Option<&str>,
    ) -> Result<Vec<IndexedSession>> {
        let mut stmt = self.conn.prepare(
            r#"SELECT id, provider, project_name, session_id, file_path, first_timestamp,
                      last_timestamp, message_count, duration_ms, model, extras,
                      present_on_disk, archived_at
               FROM sessions WHERE superseded_by IS NULL
               ORDER BY first_timestamp DESC, file_path ASC"#,
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(IndexedSession {
                    rowid: row.get(0)?,
                    provider: row.get(1)?,
                    project_name: row.get(2)?,
                    session_id: row.get(3)?,
                    file_path: row.get(4)?,
                    first_timestamp_ms: row.get(5)?,
                    last_timestamp_ms: row.get(6)?,
                    message_count: row.get(7)?,
                    duration_ms: row.get(8)?,
                    model: row.get(9)?,
                    extras: row.get(10)?,
                    present_on_disk: row.get::<_, i64>(11)? != 0,
                    archived_at: row.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let selector = selector.to_lowercase();
        let project_filter = project_filter.map(str::to_lowercase);
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|row| {
                project_filter
                    .as_deref()
                    .is_none_or(|p| row.project_name.to_lowercase().contains(p))
            })
            .collect();

        let id_matches: Vec<_> = rows
            .iter()
            .filter(|row| {
                row.session_id
                    .as_deref()
                    .is_some_and(|id| id.to_lowercase().starts_with(&selector))
                    || Path::new(&row.file_path)
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_lowercase().starts_with(&selector))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();

        if !id_matches.is_empty() || looks_like_session_id_prefix(&selector) {
            return Ok(id_matches);
        }

        Ok(rows
            .into_iter()
            .filter(|row| row.project_name.to_lowercase().contains(&selector))
            .collect())
    }

    pub fn query_cost_by_project(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<ProjectCostRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"{LOGICAL_USAGE_CTE}
               SELECT s.project_name,
                      COUNT(DISTINCT s.provider || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)),
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      COALESCE(SUM(t.cost_usd), 0),
                      GROUP_CONCAT(DISTINCT t.model),
                      {COVERAGE_SQL}
               FROM ranked_usage_sessions s
               LEFT JOIN token_usage t ON t.session_id = s.id
               WHERE s.usage_rank = 1
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY s.project_name
               ORDER BY COALESCE(SUM(t.cost_usd), 0) DESC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            let models_raw: Option<String> = row.get(7)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, f64>(6)?,
                models_raw,
                read_coverage(row, 8)?,
            ))
        })?;

        let mut result = Vec::new();
        for row in rows {
            let (
                project,
                session_count,
                inp,
                out,
                cache_c,
                cache_r,
                cost,
                models_raw,
                cache_write_coverage,
            ) = row?;
            let models = model_families_from_concat(models_raw.as_deref());
            result.push(ProjectCostRow {
                project,
                session_count,
                input_tokens: inp,
                output_tokens: out,
                cache_creation_tokens: cache_c,
                cache_write_coverage,
                cache_read_tokens: cache_r,
                cost_usd: cost,
                models,
            });
        }
        Ok(result)
    }

    pub fn query_cost_by_provider(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
    ) -> Result<Vec<ProviderCostRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"{LOGICAL_USAGE_CTE}
               SELECT s.provider,
                      COUNT(DISTINCT COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)) AS session_count,
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      COALESCE(SUM(t.cost_usd), 0),
                      GROUP_CONCAT(DISTINCT t.model),
                      {COVERAGE_SQL}
               FROM ranked_usage_sessions s
               LEFT JOIN token_usage t ON t.session_id = s.id
               WHERE s.usage_rank = 1
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY s.provider
               ORDER BY COALESCE(SUM(t.cost_usd), 0) DESC, session_count DESC, s.provider ASC"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            let models_raw: Option<String> = row.get(7)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, f64>(6)?,
                models_raw,
                read_coverage(row, 8)?,
            ))
        })?;

        let mut result = Vec::new();
        for row in rows {
            let (
                provider,
                session_count,
                inp,
                out,
                cache_c,
                cache_r,
                cost,
                models_raw,
                cache_write_coverage,
            ) = row?;
            result.push(ProviderCostRow {
                provider,
                session_count,
                input_tokens: inp,
                output_tokens: out,
                cache_creation_tokens: cache_c,
                cache_write_coverage,
                cache_read_tokens: cache_r,
                cost_usd: cost,
                models: model_families_from_concat(models_raw.as_deref()),
            });
        }
        Ok(result)
    }

    pub fn query_cost_per_session(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<SessionCostRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"{LOGICAL_USAGE_CTE}
               SELECT s.provider, s.project_name,
                      COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS display_session_id,
                      MIN(s.first_timestamp),
                      GROUP_CONCAT(DISTINCT t.model),
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      COALESCE(SUM(t.cost_usd), 0),
                      {COVERAGE_SQL}
               FROM ranked_usage_sessions s
               JOIN token_usage t ON t.session_id = s.id
               WHERE (t.input_tokens + t.output_tokens + t.cache_creation_tokens + t.cache_read_tokens) > 0
                 AND s.usage_rank = 1
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY s.project_name, s.provider || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)
               ORDER BY SUM(t.cost_usd) DESC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(SessionCostRow {
                provider: row.get(0)?,
                project: row.get(1)?,
                session_id: row.get(2)?,
                first_timestamp_ms: row.get(3)?,
                models: split_joined_values(row.get::<_, Option<String>>(4)?.as_deref()),
                input_tokens: row.get(5)?,
                output_tokens: row.get(6)?,
                cache_creation_tokens: row.get(7)?,
                cache_write_coverage: read_coverage(row, 10)?,
                cache_read_tokens: row.get(8)?,
                cost_usd: row.get(9)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Unlimited grand totals for the `cost` views. Uses the same `LEFT JOIN`
    /// population as [`Self::query_cost_by_project`] (no `GROUP BY`/`LIMIT`) so
    /// the by-project `TOTAL`/caption counts line up with the displayed rows,
    /// even for zero-usage projects. `usage_session_count` re-counts only
    /// token-bearing sessions to match [`Self::query_cost_per_session`]. The
    /// summed cost is population-independent (zero rows contribute nothing), so
    /// it still equals what `models` reports.
    pub fn query_cost_summary(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
    ) -> Result<CostSummary> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let session_key = "s.provider || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)";
        let sql = format!(
            r#"{LOGICAL_USAGE_CTE}
               SELECT COUNT(DISTINCT {session_key}),
                      COUNT(DISTINCT CASE WHEN (COALESCE(t.input_tokens, 0) + COALESCE(t.output_tokens, 0) + COALESCE(t.cache_creation_tokens, 0) + COALESCE(t.cache_read_tokens, 0)) > 0 THEN {session_key} END),
                      COUNT(DISTINCT s.project_name),
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      COALESCE(SUM(t.cost_usd), 0),
                      {COVERAGE_SQL}
               FROM ranked_usage_sessions s
               LEFT JOIN token_usage t ON t.session_id = s.id
               WHERE s.usage_rank = 1
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;
        let summary = stmt.query_row(params_from_iter(binds), |row| {
            Ok(CostSummary {
                session_count: row.get(0)?,
                usage_session_count: row.get(1)?,
                project_count: row.get(2)?,
                input_tokens: row.get(3)?,
                output_tokens: row.get(4)?,
                cache_creation_tokens: row.get(5)?,
                cache_write_coverage: read_coverage(row, 8)?,
                cache_read_tokens: row.get(6)?,
                cost_usd: row.get(7)?,
            })
        })?;
        Ok(summary)
    }

    pub fn query_tools_aggregate(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<ToolRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"SELECT tc.tool_name, SUM(tc.count) AS total
               FROM tool_calls tc
               JOIN sessions s ON s.id = tc.session_id
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY tc.tool_name
               ORDER BY total DESC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(ToolRow {
                tool_name: row.get(0)?,
                count: row.get(1)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Return all aggregated tool counts without a SQL LIMIT (used for exact
    /// cross-harness `--canonical` grouping before applying the caller's limit).
    pub fn query_all_tools_aggregate(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
    ) -> Result<Vec<ToolRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"SELECT tc.tool_name, SUM(tc.count) AS total
               FROM tool_calls tc
               JOIN sessions s ON s.id = tc.session_id
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY tc.tool_name
               ORDER BY total DESC"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(ToolRow {
                tool_name: row.get(0)?,
                count: row.get(1)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Return all aggregated stop-reason counts without a SQL LIMIT (used for
    /// exact cross-harness `--canonical` grouping before taking top rows).
    pub fn query_stop_reasons_aggregate(
        &self,
        filter: &ResolvedFilter,
    ) -> Result<Vec<(String, i64)>> {
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"SELECT sr.stop_reason, SUM(sr.count) AS total
               FROM stop_reasons sr
               JOIN sessions s ON s.id = sr.session_rowid
               WHERE 1 = 1 {pred}
               GROUP BY sr.stop_reason
               ORDER BY total DESC"#
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(pred_params), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn query_tools_per_session(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<SessionToolRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"SELECT s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS group_key,
                      s.project_name,
                      COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS display_session_id,
                      MIN(s.first_timestamp),
                      tc.tool_name,
                      SUM(tc.count)
               FROM sessions s
               JOIN tool_calls tc ON tc.session_id = s.id
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY group_key, s.project_name, display_session_id, tc.tool_name
               ORDER BY MIN(s.first_timestamp) DESC"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;

        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<String, SessionToolRow> = HashMap::new();

        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;

        for row in rows {
            let (group_key, project, session_id, first_ts, tool_name, count) = row?;
            let slot = map.entry(group_key.clone()).or_insert_with(|| {
                order.push(group_key);
                SessionToolRow {
                    project,
                    session_id,
                    first_timestamp_ms: first_ts,
                    tools: HashMap::new(),
                }
            });
            *slot.tools.entry(tool_name).or_insert(0) += count;
        }

        let mut result: Vec<SessionToolRow> = order
            .into_iter()
            .filter_map(|id| map.remove(&id))
            .filter(|r| !r.tools.is_empty())
            .collect();
        result.truncate(limit);
        Ok(result)
    }

    pub fn search_fts(&self, opts: SearchFtsOptions<'_>) -> Result<Vec<SearchHit>> {
        self.search_fts_inner(opts, false)
    }

    /// Full-text search with optional case-sensitive post-filtering across ALL
    /// indexed providers (using the decompressed `messages` table directly).
    pub fn search_fts_case_sensitive(&self, opts: SearchFtsOptions<'_>) -> Result<Vec<SearchHit>> {
        self.search_fts_inner(opts, true)
    }

    fn search_fts_inner(
        &self,
        opts: SearchFtsOptions<'_>,
        case_sensitive: bool,
    ) -> Result<Vec<SearchHit>> {
        let fts_query = fts_escape(opts.query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let fp = opt_like(opts.project_filter);
        let role_code: SqlValue = match opts.role_filter.map(|r| r.trim().to_ascii_lowercase()) {
            Some(ref r) if r == "user" => SqlValue::Integer(MSG_TYPE_USER),
            Some(ref r) if r == "assistant" => SqlValue::Integer(MSG_TYPE_ASSISTANT),
            Some(_) => SqlValue::Integer(-1),
            None => SqlValue::Null,
        };
        let tool = opt_like(opts.tool_filter);
        let file = opt_like(opts.file_filter);
        let pr = opt_like(opts.pr_filter);
        let (pred, pred_params) = opts.filter.sql_predicates("s");
        // For case-sensitive search, stream BM25-ranked candidates without a
        // small SQL LIMIT so common words (e.g. `Error` vs `error`) never miss
        // exact matches; the Rust loop breaks immediately once `opts.limit` hits
        // are collected.
        let limit_clause = if case_sensitive { "" } else { " LIMIT ?" };
        let sql = format!(
            r#"SELECT s.id, m.id, s.provider, s.project_name, s.session_id, m.timestamp,
                      m.message_type, m.content_zstd, bm25(messages_fts)
               FROM messages_fts
               JOIN messages m ON m.id = messages_fts.rowid
               JOIN sessions s ON s.id = m.session_id
               WHERE messages_fts MATCH ?
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ? OR COALESCE(s.raw_cwd, '') LIKE ?)
                 AND (? IS NULL OR m.message_type = ?)
                 AND (? IS NULL OR EXISTS (
                       SELECT 1 FROM tool_calls tc
                       WHERE tc.session_id = s.id AND tc.tool_name LIKE ?
                 ))
                 AND (? IS NULL OR EXISTS (
                       SELECT 1 FROM file_modifications fm
                       WHERE fm.session_rowid = s.id AND fm.file_path LIKE ?
                 ))
                 AND (? IS NULL OR EXISTS (
                       SELECT 1 FROM pr_links pl
                       WHERE pl.session_rowid = s.id
                         AND (pl.pr_url LIKE ? OR pl.pr_repository LIKE ? OR CAST(pl.pr_number AS TEXT) LIKE ?)
                 )){pred}
               ORDER BY bm25(messages_fts){limit_clause}"#
        );
        let mut binds: Vec<SqlValue> = vec![
            SqlValue::Text(fts_query),
            fp.clone(),
            fp.clone(),
            fp.clone(),
            fp,
            role_code.clone(),
            role_code,
            tool.clone(),
            tool,
            file.clone(),
            file,
            pr.clone(),
            pr.clone(),
            pr.clone(),
            pr,
        ];
        binds.extend(pred_params);
        if !case_sensitive {
            binds.push(SqlValue::Integer(opts.limit as i64));
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            let msg_type_code: i64 = row.get(6)?;
            let blob: Vec<u8> = row.get(7)?;
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                decode_msg_type(msg_type_code).to_string(),
                blob,
                row.get::<_, f64>(8)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (
                session_rowid,
                message_rowid,
                provider,
                project_name,
                session_id,
                message_timestamp_ms,
                message_type,
                blob,
                rank,
            ) = row?;
            let content = decompress_message(&blob);
            if case_sensitive && !content.contains(opts.query) {
                continue;
            }
            let snippet = build_snippet(&content, opts.query, 20, case_sensitive);
            hits.push(SearchHit {
                session_rowid,
                message_rowid,
                provider,
                project_name,
                session_id,
                message_timestamp_ms,
                message_type,
                snippet,
                rank,
                context_before: Vec::new(),
                context_after: Vec::new(),
            });
            if hits.len() >= opts.limit {
                break;
            }
        }
        if opts.context > 0 {
            for hit in &mut hits {
                hit.context_before =
                    self.search_context(hit.session_rowid, hit.message_rowid, opts.context, true)?;
                hit.context_after =
                    self.search_context(hit.session_rowid, hit.message_rowid, opts.context, false)?;
            }
        }
        Ok(hits)
    }

    fn search_context(
        &self,
        session_rowid: i64,
        message_rowid: i64,
        limit: usize,
        before: bool,
    ) -> Result<Vec<SearchContextMessage>> {
        let sql = if before {
            "SELECT message_type, content_zstd, timestamp
             FROM messages
             WHERE session_id = ? AND id < ?
             ORDER BY id DESC
             LIMIT ?"
        } else {
            "SELECT message_type, content_zstd, timestamp
             FROM messages
             WHERE session_id = ? AND id > ?
             ORDER BY id ASC
             LIMIT ?"
        };
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map(params![session_rowid, message_rowid, limit as i64], |row| {
            let code: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok(SearchContextMessage {
                message_type: decode_msg_type(code).to_string(),
                content: decompress_message(&blob),
                timestamp_ms: row.get(2)?,
            })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if before {
            out.reverse();
        }
        Ok(out)
    }

    /// Retrieve all stored messages for a session (enables exporting retained
    /// off-disk sessions whose original transcript file is gone).
    pub fn query_session_messages(&self, session_rowid: i64) -> Result<Vec<StoredMessage>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT message_type, content_zstd, timestamp
             FROM messages
             WHERE session_id = ?
             ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![session_rowid], |row| {
            let code: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok(StoredMessage {
                message_type: decode_msg_type(code).to_string(),
                content: decompress_message(&blob),
                timestamp_ms: row.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    /// Fast 1-query spend & session-count aggregate (avoids running the 13-query
    /// `query_summary` when only totals are needed, e.g. `budget`). Pushes date
    /// and provider predicates BEFORE the deduplication window so SQLite uses
    /// `idx_sessions_timestamp` instead of ranking the entire sessions table.
    pub fn query_spend_totals(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
    ) -> Result<SpendTotals> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"WITH scoped AS (
                   SELECT s.id,
                          s.provider,
                          s.project_name,
                          s.parent_session_id,
                          s.session_id,
                          s.file_path,
                          s.present_on_disk,
                          s.last_timestamp,
                          s.provider || char(31) || s.project_name || char(31)
                          || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS logical_key,
                          CASE
                              WHEN s.provider = 'claude'
                               OR (s.provider = 'codex' AND s.parent_session_id IS NULL)
                               OR s.session_id IS NULL
                               OR s.session_id = ''
                              THEN 1
                              ELSE ROW_NUMBER() OVER (
                                  PARTITION BY s.provider, s.session_id
                                  ORDER BY s.present_on_disk DESC, COALESCE(s.last_timestamp, 0) DESC, s.id ASC
                              )
                          END AS usage_rank
                   FROM sessions s
                   WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               )
               SELECT COUNT(DISTINCT f.logical_key),
                      COALESCE(SUM(CASE WHEN f.usage_rank = 1 THEN t.cost_usd ELSE 0 END), 0.0)
               FROM scoped f
               LEFT JOIN token_usage t ON t.session_id = f.id"#
        );
        let mut binds = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        self.conn
            .query_row(&sql, params_from_iter(binds), |r| {
                Ok(SpendTotals {
                    total_sessions: r.get(0)?,
                    total_cost: r.get(1)?,
                })
            })
            .map_err(Into::into)
    }

    /// Canonical projects overview rolling up all worktrees, subdirectories,
    /// and providers belonging to each base repository.
    pub fn query_projects(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<ProjectSummaryRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"{LOGICAL_USAGE_CTE},
               filtered AS (
                   SELECT s.id,
                          s.provider,
                          s.project_name,
                          COALESCE(NULLIF(s.raw_cwd, ''), s.project_name) AS raw_cwd,
                          s.worktree_name,
                          s.repo_remote,
                          COALESCE(s.last_timestamp, s.first_timestamp) AS activity_ts,
                          s.usage_rank,
                          s.provider || char(31) || s.project_name || char(31)
                          || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS logical_key
                   FROM ranked_usage_sessions s
                   WHERE (? IS NULL OR s.project_name LIKE ? OR COALESCE(s.raw_cwd, '') LIKE ? OR COALESCE(s.repo_remote, '') LIKE ?){pred}
               ),
               usage_by_session AS (
                   SELECT session_id,
                          SUM(input_tokens) AS input_tokens,
                          SUM(output_tokens) AS output_tokens,
                          SUM(cache_creation_tokens) AS cache_creation_tokens,
                          SUM(cache_read_tokens) AS cache_read_tokens,
                          SUM(cost_usd) AS cost_usd,
                          GROUP_CONCAT(DISTINCT model) AS models,
                          SUM(cache_write_reported) AS reported, SUM(cache_write_unreported) AS unreported,
                          COUNT(*) - COUNT(cache_write_reported) AS unknown_rows
                   FROM token_usage
                   WHERE session_id IN (SELECT id FROM filtered WHERE usage_rank = 1)
                   GROUP BY session_id
               )
               SELECT f.project_name,
                      f.raw_cwd,
                      f.worktree_name,
                      f.repo_remote,
                      f.provider,
                      f.logical_key,
                      f.activity_ts,
                      COALESCE(u.input_tokens, 0),
                      COALESCE(u.output_tokens, 0),
                      COALESCE(u.cache_creation_tokens, 0),
                      COALESCE(u.cache_read_tokens, 0),
                      COALESCE(u.cost_usd, 0.0),
                      u.models, u.reported, u.unreported, u.unknown_rows
               FROM filtered f
               LEFT JOIN usage_by_session u ON u.session_id = f.id AND f.usage_rank = 1"#
        );
        let mut binds = vec![fp.clone(), fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);

        struct WtAcc {
            raw_cwd: String,
            keys: HashSet<String>,
            cost_usd: f64,
            last_ts: Option<i64>,
        }
        struct ProjAcc {
            repo_remote: Option<String>,
            keys: HashSet<String>,
            providers: BTreeSet<String>,
            models: BTreeSet<String>,
            worktrees: BTreeMap<String, WtAcc>,
            input_tokens: i64,
            output_tokens: i64,
            cache_creation_tokens: i64,
            cache_write_coverage: CacheWriteCoverage,
            cache_read_tokens: i64,
            cost_usd: f64,
            last_ts: Option<i64>,
        }

        let mut by_project: HashMap<String, ProjAcc> = HashMap::new();
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, f64>(11)?,
                r.get::<_, Option<String>>(12)?,
                read_coverage(r, 13)?,
            ))
        })?;
        for row in rows {
            let (
                project,
                raw_cwd,
                wt_name,
                repo_remote,
                provider,
                logical_key,
                activity_ts,
                inp,
                out,
                cw,
                cr,
                cost,
                models_raw,
                coverage,
            ) = row?;
            let acc = by_project.entry(project).or_insert_with(|| ProjAcc {
                repo_remote: None,
                keys: HashSet::new(),
                providers: BTreeSet::new(),
                models: BTreeSet::new(),
                worktrees: BTreeMap::new(),
                input_tokens: 0,
                output_tokens: 0,
                cache_creation_tokens: 0,
                cache_write_coverage: CacheWriteCoverage::default(),
                cache_read_tokens: 0,
                cost_usd: 0.0,
                last_ts: None,
            });
            if acc.repo_remote.is_none() && repo_remote.is_some() {
                acc.repo_remote = repo_remote;
            }
            acc.keys.insert(logical_key.clone());
            acc.providers.insert(provider);
            for m in model_families_from_concat(models_raw.as_deref()) {
                acc.models.insert(m);
            }
            acc.input_tokens += inp;
            acc.output_tokens += out;
            acc.cache_creation_tokens += cw;
            acc.cache_write_coverage.add(coverage);
            acc.cache_read_tokens += cr;
            acc.cost_usd += cost;
            if let Some(ts) = activity_ts {
                acc.last_ts = Some(acc.last_ts.map_or(ts, |prev| prev.max(ts)));
            }
            if let Some(wt) = wt_name.filter(|s| !s.is_empty()) {
                let w = acc.worktrees.entry(wt).or_insert_with(|| WtAcc {
                    raw_cwd: raw_cwd.clone(),
                    keys: HashSet::new(),
                    cost_usd: 0.0,
                    last_ts: None,
                });
                w.keys.insert(logical_key);
                w.cost_usd += cost;
                if let Some(ts) = activity_ts {
                    w.last_ts = Some(w.last_ts.map_or(ts, |prev| prev.max(ts)));
                }
            }
        }

        let mut results: Vec<ProjectSummaryRow> = by_project
            .into_iter()
            .map(|(project, acc)| {
                let label = short_project_label(&project, acc.repo_remote.as_deref());
                let mut worktrees: Vec<WorktreeSummaryRow> = acc
                    .worktrees
                    .into_iter()
                    .map(|(wt, w)| WorktreeSummaryRow {
                        worktree: wt,
                        raw_cwd: w.raw_cwd,
                        session_count: w.keys.len() as i64,
                        cost_usd: w.cost_usd,
                        last_timestamp_ms: w.last_ts,
                    })
                    .collect();
                worktrees.sort_by(|a, b| {
                    b.cost_usd
                        .partial_cmp(&a.cost_usd)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.session_count.cmp(&a.session_count))
                });
                let worktree_count = worktrees.len();
                ProjectSummaryRow {
                    project,
                    label,
                    repo_remote: acc.repo_remote,
                    session_count: acc.keys.len() as i64,
                    worktree_count,
                    worktrees,
                    providers: acc.providers.into_iter().collect(),
                    models: acc.models.into_iter().collect(),
                    input_tokens: acc.input_tokens,
                    output_tokens: acc.output_tokens,
                    cache_creation_tokens: acc.cache_creation_tokens,
                    cache_write_coverage: acc.cache_write_coverage,
                    cache_read_tokens: acc.cache_read_tokens,
                    cost_usd: acc.cost_usd,
                    last_timestamp_ms: acc.last_ts,
                }
            })
            .collect();

        results.sort_by(|a, b| {
            b.cost_usd
                .partial_cmp(&a.cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.session_count.cmp(&a.session_count))
                .then_with(|| a.project.cmp(&b.project))
        });
        if limit > 0 {
            results.truncate(limit);
        }
        Ok(results)
    }

    pub fn query_turn_stats(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<TurnStatsRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");

        // Fetch all (project, duration_ms) pairs already sorted by duration for percentile math
        let sql = format!(
            r#"SELECT s.project_name, td.duration_ms
               FROM turn_durations td
               JOIN sessions s ON s.id = td.session_rowid
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               ORDER BY s.project_name, td.duration_ms"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;

        let mut by_project: HashMap<String, Vec<i64>> = HashMap::new();

        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;

        for row in rows {
            let (project, dur) = row?;
            by_project.entry(project).or_default().push(dur);
        }

        let mut result: Vec<TurnStatsRow> = by_project
            .into_iter()
            .map(|(project, durations)| {
                let n = durations.len() as i64;
                let avg = durations.iter().sum::<i64>() as f64 / n as f64;
                let p50 = percentile_sorted(&durations, 50);
                let p95 = percentile_sorted(&durations, 95);
                let max = *durations.last().unwrap_or(&0);
                TurnStatsRow {
                    project,
                    turn_count: n,
                    avg_duration_ms: avg,
                    p50_duration_ms: p50,
                    p95_duration_ms: p95,
                    max_duration_ms: max,
                }
            })
            .collect();

        result.sort_by(|a, b| {
            b.avg_duration_ms
                .partial_cmp(&a.avg_duration_ms)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        result.truncate(limit);
        Ok(result)
    }

    pub fn query_pr_links(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<PrLinkRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        // One row per unique PR URL. A single PR is often referenced from many
        // sessions, which would otherwise produce a wall of duplicates. We
        // surface the most recent mention (MAX(timestamp)) and the session
        // that produced it — SQLite's bare-columns rule pairs the bare
        // columns with the MAX() row.
        let sql = format!(
            r#"SELECT s.provider, s.project_name, s.session_id,
                      p.pr_number, p.pr_url, p.pr_repository,
                      MAX(p.timestamp) AS latest_ts
               FROM pr_links p
               JOIN sessions s ON s.id = p.session_rowid
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}
               GROUP BY p.pr_url
               ORDER BY latest_ts DESC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(PrLinkRow {
                provider: row.get(0)?,
                project: row.get(1)?,
                session_id: row.get(2)?,
                pr_number: row.get(3)?,
                pr_url: row.get(4)?,
                pr_repository: row.get(5)?,
                timestamp: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn query_file_mods(
        &self,
        project_filter: Option<&str>,
        path_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: usize,
    ) -> Result<Vec<FileModRow>> {
        let fp = opt_like(project_filter);
        let path_pat = opt_like(path_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"WITH filtered AS (
                   SELECT fm.file_path, fm.session_rowid, s.project_name, s.last_timestamp
                   FROM file_modifications fm
                   JOIN sessions s ON s.id = fm.session_rowid
                   WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?)
                     AND (? IS NULL OR fm.file_path LIKE ?){pred}
               ),
               ranked_projects AS (
                   SELECT file_path, project_name, COUNT(*) AS project_events,
                          ROW_NUMBER() OVER (
                              PARTITION BY file_path
                              ORDER BY COUNT(*) DESC, project_name ASC
                          ) AS rn
                   FROM filtered
                   GROUP BY file_path, project_name
               )
               SELECT f.file_path,
                      COUNT(*) AS cnt,
                      COUNT(DISTINCT f.session_rowid) AS distinct_sessions,
                      MAX(f.last_timestamp) AS last_touched,
                      rp.project_name
               FROM filtered f
               LEFT JOIN ranked_projects rp
                 ON rp.file_path = f.file_path AND rp.rn = 1
               GROUP BY f.file_path
               ORDER BY cnt DESC, f.file_path ASC
               LIMIT ?"#
        );
        let mut binds: Vec<SqlValue> = vec![fp.clone(), fp.clone(), fp, path_pat.clone(), path_pat];
        binds.extend(pred_params);
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(FileModRow {
                file_path: row.get(0)?,
                modification_count: row.get(1)?,
                distinct_session_count: row.get(2)?,
                last_touched_timestamp_ms: row.get(3)?,
                top_project: row.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn query_model_usage(
        &self,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
    ) -> Result<Vec<ModelUsageRow>> {
        let fp = opt_like(project_filter);
        let (pred, pred_params) = filter.sql_predicates("s");
        // Only push the partition-key `provider` predicate inside the Codex
        // dedup CTE so ranking stays 100% identical to `LOGICAL_USAGE_CTE`
        // while letting non-Codex filtered queries skip scanning Codex rows.
        let (cte_prov_sql, cte_prov_binds): (String, Vec<SqlValue>) = if filter.providers.is_empty()
        {
            (String::new(), Vec::new())
        } else {
            let placeholders = vec!["?"; filter.providers.len()].join(", ");
            (
                format!(" AND s.provider IN ({placeholders})"),
                filter
                    .providers
                    .iter()
                    .map(|p| SqlValue::Text(p.clone()))
                    .collect(),
            )
        };
        let sql = format!(
            r#"WITH ranked_usage_sessions AS (
                   SELECT s.*,
                          CASE WHEN s.provider = 'codex' THEN
                              ROW_NUMBER() OVER (
                                  PARTITION BY s.provider, s.project_name,
                                               COALESCE(s.source_key, s.session_id, s.file_path)
                                  ORDER BY COALESCE((
                                               SELECT SUM(tu.input_tokens + tu.output_tokens
                                                          + tu.cache_creation_tokens + tu.cache_read_tokens)
                                               FROM token_usage tu WHERE tu.session_id = s.id
                                           ), 0) DESC,
                                           COALESCE(s.last_timestamp, s.first_timestamp, 0) DESC,
                                           s.id DESC
                              )
                          ELSE 1 END AS usage_rank
                   FROM sessions s
                   WHERE s.superseded_by IS NULL{cte_prov_sql}
               )
               SELECT t.model,
                      s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path),
                      COALESCE(t.input_tokens, 0),
                      COALESCE(t.output_tokens, 0),
                      COALESCE(t.cache_creation_tokens, 0),
                      COALESCE(t.cache_read_tokens, 0),
                      COALESCE(t.cost_usd, 0),
                      t.service_tier,
                      t.inference_geo,
                      t.speed,
                      COALESCE(t.iterations, 0),
                      t.cache_write_reported, t.cache_write_unreported, t.cache_write_reported IS NULL
               FROM token_usage t
               JOIN ranked_usage_sessions s ON s.id = t.session_id
               WHERE s.usage_rank = 1
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?){pred}"#
        );
        let mut binds: Vec<SqlValue> = cte_prov_binds;
        binds.extend([fp.clone(), fp.clone(), fp]);
        binds.extend(pred_params);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok((
                row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, f64>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<f64>>(9)?,
                row.get::<_, i64>(10)?,
                read_coverage(row, 11)?,
            ))
        })?;

        let mut aggregated: BTreeMap<String, ModelUsageAccumulator> = BTreeMap::new();
        for row in rows {
            let (
                model,
                session_id,
                input_tokens,
                output_tokens,
                cache_creation_tokens,
                cache_read_tokens,
                cost_usd,
                service_tiers,
                inference_geos,
                speed,
                iterations,
                coverage,
            ) = row?;
            let entry = aggregated.entry(model).or_default();
            entry.session_ids.insert(session_id);
            entry.input_tokens += input_tokens;
            entry.output_tokens += output_tokens;
            entry.cache_creation_tokens += cache_creation_tokens;
            entry.cache_write_coverage.add(coverage);
            entry.cache_read_tokens += cache_read_tokens;
            entry.cost_usd += cost_usd;
            entry.total_iterations += iterations;
            for tier in split_joined_values(service_tiers.as_deref()) {
                entry.service_tiers.insert(tier);
            }
            for geo in split_joined_values(inference_geos.as_deref()) {
                entry.inference_geos.insert(geo);
            }
            if let Some(speed) = speed {
                entry.speed_sum += speed;
                entry.speed_samples += 1;
            }
        }

        let mut result = aggregated
            .into_iter()
            .map(|(model, acc)| {
                let session_count = acc.session_ids.len() as i64;
                let total_tokens = acc.input_tokens
                    + acc.output_tokens
                    + acc.cache_creation_tokens
                    + acc.cache_read_tokens;
                ModelUsageRow {
                    model,
                    session_count,
                    input_tokens: acc.input_tokens,
                    output_tokens: acc.output_tokens,
                    cache_creation_tokens: acc.cache_creation_tokens,
                    cache_write_coverage: acc.cache_write_coverage,
                    cache_read_tokens: acc.cache_read_tokens,
                    cost_usd: acc.cost_usd,
                    avg_cost_per_session_usd: if session_count == 0 {
                        0.0
                    } else {
                        acc.cost_usd / session_count as f64
                    },
                    avg_tokens_per_session: if session_count == 0 {
                        0.0
                    } else {
                        total_tokens as f64 / session_count as f64
                    },
                    service_tiers: acc.service_tiers.into_iter().collect(),
                    inference_geos: acc.inference_geos.into_iter().collect(),
                    avg_speed: if acc.speed_samples == 0 {
                        None
                    } else {
                        Some(acc.speed_sum / acc.speed_samples as f64)
                    },
                    total_iterations: acc.total_iterations,
                }
            })
            .collect::<Vec<_>>();

        result.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| a.model.cmp(&b.model))
        });
        Ok(result)
    }

    pub fn query_session_detail(&self, file_path: &str) -> Result<Option<SessionDetail>> {
        let session_row: Option<SessionRow> = self
            .conn
            .query_row(
                r#"SELECT id, provider, project_name, file_path, session_id, parent_session_id,
                          first_timestamp, last_timestamp, duration_ms, message_count, model,
                          extras, present_on_disk, archived_at
                   FROM sessions
                   WHERE file_path = ?"#,
                params![file_path],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                        row.get(11)?,
                        row.get(12)?,
                        row.get(13)?,
                    ))
                },
            )
            .ok();

        let Some((
            session_rowid,
            provider,
            project,
            file_path,
            session_id,
            parent_session_id,
            _first_timestamp_ms,
            _last_timestamp_ms,
            _duration_ms,
            _message_count,
            model,
            extras,
            present_on_disk,
            archived_at,
        )) = session_row
        else {
            return Ok(None);
        };

        let mut row_ids = vec![session_rowid];
        let mut subagent_files = Vec::new();
        if parent_session_id.is_none()
            && let Some(parent) = session_id.as_deref()
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, file_path FROM sessions WHERE parent_session_id = ? AND superseded_by IS NULL ORDER BY first_timestamp, file_path",
            )?;
            let child_rows = stmt
                .query_map(params![parent], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, path) in child_rows {
                row_ids.push(id);
                subagent_files.push(path);
            }
        }
        let token_filter = id_filter(&row_ids, "session_id");
        let row_filter = id_filter(&row_ids, "session_rowid");

        let (first_timestamp_ms, last_timestamp_ms, duration_ms, message_count): (
            Option<i64>,
            Option<i64>,
            i64,
            i64,
        ) = self.conn.query_row(
            &format!(
                r#"SELECT MIN(first_timestamp), MAX(last_timestamp),
                          COALESCE(SUM(duration_ms), 0), COALESCE(SUM(message_count), 0)
                   FROM sessions
                   WHERE {}"#,
                id_filter(&row_ids, "id")
            ),
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;

        let (
            input_tokens,
            output_tokens,
            cache_creation_tokens,
            cache_read_tokens,
            cost_usd,
            cache_write_coverage,
        ): (i64, i64, i64, i64, f64, CacheWriteCoverage) = self.conn.query_row(
            &format!(
                r#"SELECT COALESCE(SUM(input_tokens), 0),
                          COALESCE(SUM(output_tokens), 0),
                          COALESCE(SUM(cache_creation_tokens), 0),
                          COALESCE(SUM(cache_read_tokens), 0),
                          COALESCE(SUM(cost_usd), 0),
                          {COVERAGE_SQL}
                   FROM token_usage t
                   WHERE {token_filter}"#,
            ),
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    read_coverage(row, 5)?,
                ))
            },
        )?;

        let thinking_block_count: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COALESCE(SUM(thinking_blocks), 0) FROM thinking_usage WHERE {row_filter}"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        let tools = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT tool_name, SUM(count) AS total
                   FROM tool_calls
                   WHERE {token_filter}
                   GROUP BY tool_name
                   ORDER BY total DESC, tool_name ASC"#
            ))?;
            stmt.query_map([], |row| {
                Ok(ToolRow {
                    tool_name: row.get(0)?,
                    count: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let pr_links = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT ?, ?, pr_number, pr_url, pr_repository, COALESCE(timestamp, '')
                   FROM pr_links
                   WHERE {row_filter}
                   ORDER BY timestamp DESC, pr_url ASC"#
            ))?;
            stmt.query_map(params![project.clone(), session_id.clone()], |row| {
                Ok(PrLinkRow {
                    // Session-detail PRs are not rendered with a provider column.
                    provider: String::new(),
                    project: row.get(0)?,
                    session_id: row.get(1)?,
                    pr_number: row.get(2)?,
                    pr_url: row.get(3)?,
                    pr_repository: row.get(4)?,
                    timestamp: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let files_modified = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT DISTINCT file_path
                   FROM file_modifications
                   WHERE {row_filter}
                   ORDER BY file_path ASC"#
            ))?;
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let turn_stats = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT duration_ms
                   FROM turn_durations
                   WHERE {row_filter}
                   ORDER BY duration_ms ASC"#
            ))?;
            let durations = stmt
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if durations.is_empty() {
                None
            } else {
                let turn_count = durations.len() as i64;
                let avg_duration_ms = durations.iter().sum::<i64>() as f64 / turn_count as f64;
                Some(TurnStatsRow {
                    project: project.clone(),
                    turn_count,
                    avg_duration_ms,
                    p50_duration_ms: percentile_sorted(&durations, 50),
                    p95_duration_ms: percentile_sorted(&durations, 95),
                    max_duration_ms: *durations.last().unwrap_or(&0),
                })
            }
        };

        let stop_reasons = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT stop_reason, SUM(count) AS total
                   FROM stop_reasons
                   WHERE {row_filter}
                   GROUP BY stop_reason
                   ORDER BY total DESC, stop_reason ASC"#
            ))?;
            stmt.query_map([], |row| {
                Ok(StopReasonRow {
                    stop_reason: row.get(0)?,
                    count: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let attachments = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT filename, mime_type
                   FROM attachments
                   WHERE {row_filter}
                   ORDER BY filename ASC, mime_type ASC"#
            ))?;
            stmt.query_map([], |row| {
                Ok(AttachmentRow {
                    filename: row.get(0)?,
                    mime_type: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let permission_changes = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT mode, COALESCE(timestamp, '')
                   FROM permission_changes
                   WHERE {row_filter}
                   ORDER BY timestamp ASC, mode ASC"#
            ))?;
            stmt.query_map([], |row| {
                Ok(PermissionChangeRow {
                    mode: row.get(0)?,
                    timestamp: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let model_usage = {
            let mut stmt = self.conn.prepare(&format!(
                r#"SELECT model,
                          SUM(assistant_message_count),
                          SUM(input_tokens),
                          SUM(output_tokens),
                          SUM(cache_creation_tokens),
                          SUM(cache_read_tokens),
                          SUM(cost_usd),
                          GROUP_CONCAT(DISTINCT inference_geo),
                          GROUP_CONCAT(DISTINCT service_tier),
                          AVG(speed),
                          SUM(iterations),
                          {COVERAGE_SQL}
                   FROM token_usage t
                   WHERE {token_filter}
                   GROUP BY model
                   ORDER BY SUM(cost_usd) DESC, model ASC"#
            ))?;
            stmt.query_map([], |row| {
                Ok(SessionModelUsageRow {
                    model: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    assistant_message_count: row.get(1)?,
                    input_tokens: row.get(2)?,
                    output_tokens: row.get(3)?,
                    cache_creation_tokens: row.get(4)?,
                    cache_write_coverage: read_coverage(row, 11)?,
                    cache_read_tokens: row.get(5)?,
                    cost_usd: row.get(6)?,
                    inference_geos: split_joined_values(
                        row.get::<_, Option<String>>(7)?.as_deref(),
                    ),
                    service_tiers: split_joined_values(row.get::<_, Option<String>>(8)?.as_deref()),
                    avg_speed: row.get(9)?,
                    iterations: row.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        Ok(Some(SessionDetail {
            provider,
            project,
            file_path,
            session_id,
            first_timestamp_ms,
            last_timestamp_ms,
            duration_ms,
            message_count,
            model,
            input_tokens,
            output_tokens,
            cache_creation_tokens,
            cache_write_coverage,
            cache_read_tokens,
            cost_usd,
            thinking_block_count,
            files_modified,
            tools,
            pr_links,
            turn_stats,
            stop_reasons,
            attachments,
            permission_changes,
            model_usage,
            subagent_files,
            extras,
            present_on_disk: present_on_disk != 0,
            archived_at,
        }))
    }

    pub fn query_summary(&self, filter: &ResolvedFilter) -> Result<SummaryData> {
        let today = Local::now().date_naive();
        let days_since_monday = today.weekday().num_days_from_monday() as i64;
        let week_start = today - Duration::days(days_since_monday);

        let today_start_ms = local_day_start_ms(today);
        let week_start_ms = local_day_start_ms(week_start);
        let (pred, pred_params) = filter.sql_predicates("s");

        // Pass 1: single scan over `sessions` for total, today, and this-week counts.
        let mut sess_binds = vec![
            SqlValue::Integer(today_start_ms),
            SqlValue::Integer(week_start_ms),
        ];
        sess_binds.extend(pred_params.clone());
        let (total_sessions, sessions_today, sessions_this_week): (i64, i64, i64) =
            self.conn.query_row(
                &format!(
                    r#"SELECT
                           COUNT(DISTINCT s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)),
                           COUNT(DISTINCT CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= ? THEN s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) END),
                           COUNT(DISTINCT CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= ? THEN s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) END)
                       FROM sessions s
                       WHERE 1 = 1 {pred}"#
                ),
                params_from_iter(sess_binds),
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;

        // Pass 2: single scan over `token_usage` for all-time & this-week cost + tokens.
        let mut usage_binds = vec![SqlValue::Integer(week_start_ms)];
        usage_binds.extend(pred_params.clone());
        let (total_cost, week_cost, total_in, total_out, total_cc, total_cr, cache_write_coverage): (
            f64,
            f64,
            i64,
            i64,
            i64,
            i64,
            CacheWriteCoverage,
        ) = self.conn.query_row(
            &format!(
                r#"SELECT COALESCE(SUM(t.cost_usd), 0),
                      COALESCE(SUM(CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= ? THEN t.cost_usd ELSE 0 END), 0),
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      {COVERAGE_SQL}
               FROM token_usage t
               JOIN sessions s ON s.id = t.session_id
               WHERE 1 = 1 {pred}"#
            ),
            params_from_iter(usage_binds),
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    read_coverage(row, 6)?,
                ))
            },
        )?;

        let mut top_stmt = self.conn.prepare(
            &format!(r#"SELECT s.project_name, COUNT(DISTINCT s.provider || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path)) AS cnt
               FROM sessions s
               WHERE 1 = 1 {pred}
               GROUP BY s.project_name
               ORDER BY cnt DESC
               LIMIT 5"#),
        )?;
        let top_projects: Vec<(String, i64)> = top_stmt
            .query_map(params_from_iter(pred_params.clone()), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut tools_stmt = self.conn.prepare(&format!(
            r#"SELECT tc.tool_name, SUM(tc.count) AS total
               FROM tool_calls tc
               JOIN sessions s ON s.id = tc.session_id
               WHERE 1 = 1 {pred}
               GROUP BY tc.tool_name
               ORDER BY total DESC
               LIMIT 5"#
        ))?;
        let top_tools: Vec<(String, i64)> = tools_stmt
            .query_map(params_from_iter(pred_params.clone()), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut stop_stmt = self.conn.prepare(&format!(
            r#"SELECT sr.stop_reason, SUM(sr.count) AS total
               FROM stop_reasons sr
               JOIN sessions s ON s.id = sr.session_rowid
               WHERE 1 = 1 {pred}
               GROUP BY sr.stop_reason
               ORDER BY total DESC
               LIMIT 5"#
        ))?;
        let top_stop_reasons: Vec<(String, i64)> = stop_stmt
            .query_map(params_from_iter(pred_params.clone()), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let most_recent: Option<MostRecentSession> = self
            .conn
            .query_row(
                &format!(r#"SELECT s.project_name, s.session_id, COALESCE(s.last_timestamp, s.first_timestamp), s.model, s.message_count
                   FROM sessions s
                   WHERE s.first_timestamp IS NOT NULL{pred}
                   ORDER BY COALESCE(last_timestamp, first_timestamp) DESC
                   LIMIT 1"#),
                params_from_iter(pred_params.clone()),
                |row| {
                    Ok(MostRecentSession {
                        project: row.get(0)?,
                        session_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        first_timestamp_ms: row.get(2)?,
                        model: row.get(3)?,
                        message_count: row.get(4)?,
                    })
                },
            )
            .ok();

        // Extended metrics
        let thinking_block_count: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COALESCE(SUM(tu.thinking_blocks), 0) FROM thinking_usage tu JOIN sessions s ON s.id = tu.session_rowid WHERE 1 = 1 {pred}"
                ),
                params_from_iter(pred_params.clone()),
                |row| row.get(0),
            )
            .unwrap_or(0);

        let (turn_count, avg_turn_duration_ms): (i64, Option<f64>) = self
            .conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), AVG(CAST(td.duration_ms AS REAL)) FROM turn_durations td JOIN sessions s ON s.id = td.session_rowid WHERE 1 = 1 {pred}"
                ),
                params_from_iter(pred_params.clone()),
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or((0, None));

        let median_turn_duration_ms: Option<f64> = if turn_count > 0 {
            let offset = (turn_count - 1) / 2;
            let take = if turn_count % 2 == 0 { 2 } else { 1 };
            let mut med_binds = pred_params.clone();
            med_binds.push(SqlValue::Integer(take));
            med_binds.push(SqlValue::Integer(offset));
            let mut stmt = self.conn.prepare(&format!(
                "SELECT CAST(td.duration_ms AS REAL)
                 FROM turn_durations td
                 JOIN sessions s ON s.id = td.session_rowid
                 WHERE 1 = 1 {pred}
                 ORDER BY td.duration_ms ASC
                 LIMIT ? OFFSET ?"
            ))?;
            let vals: Vec<f64> = stmt
                .query_map(params_from_iter(med_binds), |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if vals.is_empty() {
                None
            } else {
                Some(vals.iter().sum::<f64>() / vals.len() as f64)
            }
        } else {
            None
        };

        let pr_count: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COUNT(DISTINCT pl.pr_url) FROM pr_links pl JOIN sessions s ON s.id = pl.session_rowid WHERE 1 = 1 {pred}"
                ),
                params_from_iter(pred_params.clone()),
                |row| row.get(0),
            )
            .unwrap_or(0);

        let files_modified_count: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COUNT(DISTINCT fm.file_path) FROM file_modifications fm JOIN sessions s ON s.id = fm.session_rowid WHERE 1 = 1 {pred}"
                ),
                params_from_iter(pred_params.clone()),
                |row| row.get(0),
            )
            .unwrap_or(0);

        let mut mdist_stmt = self.conn.prepare(
            &format!(r#"SELECT s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path), t.model, COALESCE(t.cost_usd, 0)
               FROM token_usage t
               JOIN sessions s ON s.id = t.session_id
               WHERE 1 = 1 {pred}"#),
        )?;
        let raw_model_rows = mdist_stmt
            .query_map(params_from_iter(pred_params), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, f64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut family_map: HashMap<String, (std::collections::HashSet<String>, f64)> =
            HashMap::new();
        for (session_id, model, cost) in raw_model_rows {
            let family = model
                .as_deref()
                .map(|m| ModelPricing::name(Some(m)).to_string())
                .unwrap_or_else(|| "Unknown".to_string());
            let entry = family_map
                .entry(family)
                .or_insert_with(|| (std::collections::HashSet::new(), 0.0));
            entry.0.insert(session_id);
            entry.1 += cost;
        }
        let mut model_distribution: Vec<(String, i64, f64)> = family_map
            .into_iter()
            .map(|(family, (sessions, cost))| (family, sessions.len() as i64, cost))
            .collect();
        model_distribution
            .sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        model_distribution.truncate(5);

        Ok(SummaryData {
            total_sessions,
            sessions_today,
            sessions_this_week,
            total_cost,
            week_cost,
            total_input_tokens: total_in,
            total_output_tokens: total_out,
            total_cache_creation: total_cc,
            cache_write_coverage,
            total_cache_read: total_cr,
            top_projects,
            top_tools,
            top_stop_reasons,
            most_recent,
            thinking_block_count,
            avg_turn_duration_ms,
            median_turn_duration_ms,
            pr_count,
            files_modified_count,
            model_distribution,
        })
    }

    pub fn provider_status(
        &self,
        providers: &[Provider],
        deep: bool,
        filter: &ResolvedFilter,
    ) -> Result<Vec<ProviderStatusRow>> {
        let mut rows = Vec::new();
        for provider in providers {
            let id = provider.id();
            let discovered = provider.enumerate()?;
            let parse_failures = if deep {
                let mut failures = 0usize;
                for file in &discovered {
                    if provider.parse(file).is_err() {
                        failures += 1;
                    }
                }
                Some(failures)
            } else {
                None
            };
            let (pred, pred_params) = filter.sql_predicates("s");
            let mut params = vec![SqlValue::Text(id.to_string())];
            params.extend(pred_params);
            let (indexed, live, retained, archived): (i64, i64, i64, i64) =
                self.conn.query_row(
                    &format!(
                        r#"SELECT COUNT(*),
                                  SUM(CASE WHEN s.present_on_disk = 1 AND s.archived_at IS NULL THEN 1 ELSE 0 END),
                                  SUM(CASE WHEN s.present_on_disk = 0 THEN 1 ELSE 0 END),
                                  SUM(CASE WHEN s.archived_at IS NOT NULL THEN 1 ELSE 0 END)
                           FROM sessions s WHERE s.provider = ?{pred}"#
                    ),
                    params_from_iter(params),
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                            row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                            row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        ))
                    },
                )?;
            rows.push(ProviderStatusRow {
                provider: id.to_string(),
                root_dir: provider.root_dir().to_string_lossy().into_owned(),
                enabled: provider.enabled(),
                discovered_files: discovered.len(),
                parse_failures,
                indexed_sessions: indexed,
                live_sessions: live,
                retained_sessions: retained,
                archived_sessions: archived,
                last_sync: self
                    .meta_get(&format!("last_sync:{id}"))
                    .and_then(|s| s.parse::<i64>().ok()),
            });
        }
        Ok(rows)
    }

    pub fn retention_stats(&self, filter: &ResolvedFilter) -> Result<RetentionStats> {
        let (pred, pred_params) = filter.sql_predicates("s");
        self.conn
            .query_row(
                &format!(
                    r#"SELECT COUNT(*),
                              SUM(CASE WHEN s.present_on_disk = 1 AND s.archived_at IS NULL THEN 1 ELSE 0 END),
                              SUM(CASE WHEN s.present_on_disk = 0 THEN 1 ELSE 0 END),
                              SUM(CASE WHEN s.archived_at IS NOT NULL THEN 1 ELSE 0 END)
                       FROM sessions s WHERE 1 = 1 {pred}"#
                ),
                params_from_iter(pred_params),
                |row| {
                    Ok(RetentionStats {
                        total_sessions: row.get(0)?,
                        live_sessions: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                        retained_sessions: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        archived_sessions: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    })
                },
            )
            .map_err(Into::into)
    }

    pub fn prune_retained(
        &mut self,
        older_than_secs: i64,
        filter: &ResolvedFilter,
    ) -> Result<usize> {
        let _lock = self.acquire_write_lock()?;
        let cutoff = now_unix_secs() as i64 - older_than_secs;
        let (pred, pred_params) = filter.sql_predicates("s");
        // Pruning is explicitly destructive and must include retained physical
        // aliases, otherwise pruning a canonical copy would resurrect an old one.
        let pred = pred.replace(" AND s.superseded_by IS NULL", "");
        let sql = format!(
            r#"SELECT s.id FROM sessions s
               WHERE s.present_on_disk = 0
                 AND COALESCE(s.archived_at, 0) > 0
                 AND s.archived_at < ?{pred}"#
        );
        let mut binds = vec![SqlValue::Integer(cutoff)];
        binds.extend(pred_params);
        let ids = {
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map(params_from_iter(binds), |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for id in &ids {
            delete_session_derived(&tx, *id)?;
            tx.execute("DELETE FROM sessions WHERE id = ?", params![id])?;
        }
        tx.execute("UPDATE sessions SET superseded_by = NULL WHERE superseded_by NOT IN (SELECT id FROM sessions)", [])?;
        reconcile_codex_copies(&tx)?;
        tx.commit()?;
        Ok(ids.len())
    }

    pub fn vacuum(&self) -> Result<()> {
        let _lock = self.acquire_write_lock()?;
        self.conn.execute_batch("VACUUM")?;
        Ok(())
    }

    pub fn query_timeline(
        &self,
        filter: &ResolvedFilter,
        weekly: bool,
        limit: usize,
    ) -> Result<Vec<TimelineRow>> {
        let bucket_expr = if weekly {
            "strftime('%Y-W%W', datetime(COALESCE(s.last_timestamp, s.first_timestamp) / 1000, 'unixepoch'))"
        } else {
            "date(COALESCE(s.last_timestamp, s.first_timestamp) / 1000, 'unixepoch')"
        };
        let (pred, pred_params) = filter.sql_predicates("s");
        let sql = format!(
            r#"WITH filtered_sessions AS (
                   SELECT s.id,
                          {bucket_expr} AS bucket,
                          s.provider || char(31) || s.project_name || char(31) || COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END, s.session_id, s.file_path) AS logical_key
                   FROM sessions s
                   WHERE COALESCE(s.last_timestamp, s.first_timestamp) IS NOT NULL{pred}
               ),
               token_by_session AS (
                   SELECT session_id,
                          SUM(cost_usd) AS cost_usd,
                          SUM(input_tokens) AS input_tokens,
                          SUM(output_tokens) AS output_tokens,
                          SUM(cache_creation_tokens) AS cache_creation_tokens,
                          SUM(cache_read_tokens) AS cache_read_tokens,
                          SUM(cache_write_reported) AS reported, SUM(cache_write_unreported) AS unreported,
                          COUNT(*) - COUNT(cache_write_reported) AS unknown_rows
                   FROM token_usage
                   WHERE session_id IN (SELECT id FROM filtered_sessions)
                   GROUP BY session_id
               ),
               tools_by_session AS (
                   SELECT session_id, SUM(count) AS tool_calls
                   FROM tool_calls
                   WHERE session_id IN (SELECT id FROM filtered_sessions)
                   GROUP BY session_id
               ),
               prs_by_session AS (
                   SELECT session_rowid, COUNT(DISTINCT pr_url) AS pr_count
                   FROM pr_links
                   WHERE session_rowid IN (SELECT id FROM filtered_sessions)
                   GROUP BY session_rowid
               ),
               turns_by_session AS (
                   SELECT session_rowid,
                          SUM(CAST(duration_ms AS REAL)) AS total_turn_duration_ms,
                          COUNT(*) AS turn_count
                   FROM turn_durations
                   WHERE session_rowid IN (SELECT id FROM filtered_sessions)
                   GROUP BY session_rowid
               )
               SELECT s.bucket,
                      COUNT(DISTINCT s.logical_key) AS sessions,
                      COALESCE(SUM(t.cost_usd), 0),
                      COALESCE(SUM(t.input_tokens), 0),
                      COALESCE(SUM(t.output_tokens), 0),
                      COALESCE(SUM(t.cache_creation_tokens), 0),
                      COALESCE(SUM(t.cache_read_tokens), 0),
                      COALESCE(SUM(tb.tool_calls), 0),
                      COALESCE(SUM(pb.pr_count), 0),
                      CASE WHEN COALESCE(SUM(ts.turn_count), 0) > 0
                           THEN SUM(ts.total_turn_duration_ms) / SUM(ts.turn_count)
                           ELSE NULL
                      END,
                      SUM(t.reported), SUM(t.unreported), SUM(t.unknown_rows)
               FROM filtered_sessions s
               LEFT JOIN token_by_session t ON t.session_id = s.id
               LEFT JOIN tools_by_session tb ON tb.session_id = s.id
               LEFT JOIN prs_by_session pb ON pb.session_rowid = s.id
               LEFT JOIN turns_by_session ts ON ts.session_rowid = s.id
               GROUP BY s.bucket
               ORDER BY s.bucket DESC
               LIMIT ?"#
        );
        let mut binds = pred_params;
        binds.push(SqlValue::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(TimelineRow {
                bucket: row
                    .get::<_, Option<String>>(0)?
                    .unwrap_or_else(|| "-".to_string()),
                session_count: row.get(1)?,
                cost_usd: row.get(2)?,
                input_tokens: row.get(3)?,
                output_tokens: row.get(4)?,
                cache_creation_tokens: row.get(5)?,
                cache_read_tokens: row.get(6)?,
                tool_calls: row.get::<_, Option<i64>>(7)?.unwrap_or(0),
                pr_count: row.get(8)?,
                avg_turn_duration_ms: row.get(9)?,
                cache_write_coverage: read_coverage(row, 10)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn query_activity(&self, filter: &ResolvedFilter, limit: usize) -> Result<ActivityData> {
        Ok(ActivityData {
            summary: self.query_summary(filter)?,
            recent_sessions: self.query_sessions(None, None, filter, limit)?,
            recent_prs: self.query_pr_links(None, filter, limit)?,
            hot_files: self.query_file_mods(None, None, filter, limit)?,
            slow_projects: self.query_turn_stats(None, filter, limit)?,
        })
    }

    /// Stream sessions lazily in bounded keyset-paginated batches (`O(batch_size)`
    /// memory) instead of materializing every matching session into a `Vec`.
    pub fn query_sessions_iter<'a>(
        &'a self,
        project_filter: Option<&str>,
        file_filter: Option<&str>,
        filter: &ResolvedFilter,
        limit: Option<usize>,
    ) -> SessionIter<'a> {
        let (pred, pred_params) = filter.sql_predicates("s");
        SessionIter {
            store: self,
            project_filter: project_filter.map(ToOwned::to_owned),
            file_filter: file_filter.map(ToOwned::to_owned),
            pred,
            pred_params,
            batch_size: 256,
            cursor: None,
            remaining: limit,
            buffer: std::collections::VecDeque::new(),
            done: false,
        }
    }

    /// Stream full-text search hits lazily in bounded pages (`O(batch_size)`
    /// memory). Ideal for library callers scanning large result sets.
    pub fn search_fts_iter<'a>(
        &'a self,
        query: &str,
        project_filter: Option<&str>,
        filter: &ResolvedFilter,
        role_filter: Option<&str>,
        context: usize,
        limit: Option<usize>,
    ) -> SearchIter<'a> {
        let fts_query = fts_escape(query);
        let (pred, pred_params) = filter.sql_predicates("s");
        SearchIter {
            store: self,
            raw_query: query.to_string(),
            fts_query,
            project_filter: project_filter.map(ToOwned::to_owned),
            role_filter: role_filter.map(ToOwned::to_owned),
            pred,
            pred_params,
            context,
            batch_size: 100,
            offset: 0,
            remaining: limit,
            buffer: std::collections::VecDeque::new(),
            done: false,
        }
    }

    /// Merge sessions, derived analytics, compressed messages, and FTS5 postings
    /// from another scriber/claudex SQLite index (opened strictly read-only).
    ///
    /// Deduplicates by `(provider, session_id)` (falling back to `(provider, file_path)`
    /// when `session_id` is absent). Existing sessions are updated only when the
    /// source copy is strictly more complete (higher token total, more messages,
    /// or newer timestamp). Supports both Schema v9+ (`messages.content_zstd`)
    /// and legacy v5–v8 (`messages_fts` plaintext) source databases.
    pub fn merge_from(&mut self, source_db: &Path) -> Result<MergeReport> {
        let _lock = self.acquire_write_lock()?;
        if !source_db.is_file() {
            anyhow::bail!("merge source database not found: {}", source_db.display());
        }
        if let (Some(dst_path), Ok(src_canon)) = (
            self.conn.path().and_then(|p| std::fs::canonicalize(p).ok()),
            std::fs::canonicalize(source_db),
        ) && dst_path == src_canon
        {
            anyhow::bail!("cannot merge an index database into itself");
        }

        let src = Connection::open_with_flags(
            source_db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let src_has_sessions: bool = src
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'sessions')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !src_has_sessions {
            anyhow::bail!(
                "source database {} does not contain a scriber/claudex sessions table",
                source_db.display()
            );
        }

        let src_sess_cols = table_columns(&src, "sessions")?;
        let src_tu_cols = table_columns(&src, "token_usage")?;
        let src_fts_sql: Option<String> = src
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'messages_fts'",
                [],
                |r| r.get(0),
            )
            .ok();
        let src_has_legacy_fts = src_fts_sql
            .as_deref()
            .is_some_and(|sql| sql.contains("session_id"));
        let src_has_messages = !src_has_legacy_fts && table_exists(&src, "messages");
        let col_or_null = |name: &str| {
            if src_sess_cols.contains(name) {
                name.to_string()
            } else {
                "NULL".to_string()
            }
        };
        let provider_expr = if src_sess_cols.contains("provider") {
            "provider"
        } else {
            "'claude'"
        };
        let superseded_where = if src_sess_cols.contains("superseded_by") {
            "WHERE superseded_by IS NULL"
        } else {
            ""
        };
        let src_tag = source_db
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("merged");
        let now = now_unix_secs() as i64;

        let src_select = format!(
            "SELECT id, project_name, file_path, file_size, file_mtime,
                    session_id, {}, first_timestamp, last_timestamp,
                    duration_ms, message_count, model, indexed_at,
                    {provider_expr}, {}, {}, {}, {}, {}, {}
             FROM sessions {superseded_where}
             ORDER BY id ASC",
            col_or_null("parent_session_id"),
            col_or_null("archived_at"),
            col_or_null("last_seen"),
            col_or_null("extras"),
            col_or_null("source_key"),
            col_or_null("raw_cwd"),
            col_or_null("worktree_name"),
        );
        let src_has_remote = src_sess_cols.contains("repo_remote");
        let src_remotes: HashMap<i64, Option<String>> = if src_has_remote {
            let mut st = src.prepare("SELECT id, repo_remote FROM sessions")?;
            let mapped = st.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            mapped.collect::<rusqlite::Result<HashMap<_, _>>>()?
        } else {
            HashMap::new()
        };

        let src_has_token_usage = table_exists(&src, "token_usage");
        let src_token_totals: HashMap<i64, i64> = if src_has_token_usage {
            let mut st = src.prepare(
                "SELECT session_id, COALESCE(SUM(input_tokens + output_tokens + cache_creation_tokens + cache_read_tokens), 0)
                 FROM token_usage GROUP BY session_id",
            )?;
            let mapped = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
            mapped.collect::<rusqlite::Result<HashMap<_, _>>>()?
        } else {
            HashMap::new()
        };

        #[allow(clippy::type_complexity)]
        struct SrcSession {
            id: i64,
            project_name: String,
            file_path: String,
            file_size: i64,
            file_mtime: i64,
            session_id: Option<String>,
            parent_session_id: Option<String>,
            first_timestamp: Option<i64>,
            last_timestamp: Option<i64>,
            duration_ms: i64,
            message_count: i64,
            model: Option<String>,
            indexed_at: i64,
            provider: String,
            archived_at: Option<i64>,
            last_seen: Option<i64>,
            extras: Option<String>,
            source_key: Option<String>,
            raw_cwd: Option<String>,
            worktree_name: Option<String>,
            repo_remote: Option<String>,
        }

        let src_sessions: Vec<SrcSession> = {
            let mut st = src.prepare(&src_select)?;
            let mapped = st.query_map([], |r| {
                let id: i64 = r.get(0)?;
                Ok(SrcSession {
                    id,
                    project_name: r.get(1)?,
                    file_path: r.get(2)?,
                    file_size: r.get(3)?,
                    file_mtime: r.get(4)?,
                    session_id: r.get(5)?,
                    parent_session_id: r.get(6)?,
                    first_timestamp: r.get(7)?,
                    last_timestamp: r.get(8)?,
                    duration_ms: r.get(9)?,
                    message_count: r.get(10)?,
                    model: r.get(11)?,
                    indexed_at: r.get(12)?,
                    provider: r.get(13)?,
                    archived_at: r.get(14)?,
                    last_seen: r.get(15)?,
                    extras: r.get(16)?,
                    source_key: r.get(17)?,
                    raw_cwd: r.get(18)?,
                    worktree_name: r.get(19)?,
                    repo_remote: src_remotes.get(&id).cloned().flatten(),
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut existing: HashMap<(String, String), (i64, i64, i64, i64)> = HashMap::new();
        // Load ALL file_paths (including superseded rows) so UNIQUE(file_path)
        // collision detection never misses a superseded destination copy.
        let mut used_paths: HashSet<String> = {
            let mut st = self.conn.prepare("SELECT file_path FROM sessions")?;
            let mapped = st.query_map([], |r| r.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<HashSet<_>>>()?
        };
        {
            let mut st = self.conn.prepare(
                "SELECT s.id, s.provider, s.session_id, s.parent_session_id, s.source_key,
                        s.file_path, s.message_count,
                        COALESCE(s.last_timestamp, s.first_timestamp, 0),
                        COALESCE((SELECT SUM(input_tokens + output_tokens + cache_creation_tokens + cache_read_tokens)
                                  FROM token_usage tu WHERE tu.session_id = s.id), 0)
                 FROM sessions s
                 WHERE s.superseded_by IS NULL",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })?;
            for row in rows {
                let (id, prov, sid, parent_sid, source_key, fpath, msgs, ts, toks) = row?;
                let key = merge_dedup_key(
                    &prov,
                    sid.as_deref(),
                    parent_sid.as_deref(),
                    source_key.as_deref(),
                    &fpath,
                );
                existing
                    .entry(key)
                    .and_modify(|e| {
                        if (toks, msgs, ts) > (e.3, e.1, e.2) {
                            *e = (id, msgs, ts, toks);
                        }
                    })
                    .or_insert((id, msgs, ts, toks));
            }
        }

        let src_has_cost_source = src_tu_cols.contains("cost_source");
        let tu_cost_source_expr = if src_has_cost_source {
            "cost_source"
        } else {
            "'computed'"
        };
        let tu_fast_expr = if src_tu_cols.contains("fast_usage") {
            "fast_usage"
        } else {
            "NULL"
        };
        let coverage_expr = if src_tu_cols.contains("cache_write_reported")
            && src_tu_cols.contains("cache_write_unreported")
        {
            "cache_write_reported, cache_write_unreported"
        } else {
            "NULL, NULL"
        };
        let src_tu_sql = format!(
            "SELECT model, assistant_message_count, input_tokens, output_tokens,
                    cache_creation_tokens, cache_read_tokens, cost_usd,
                    inference_geo, speed, service_tier, iterations,
                    {tu_cost_source_expr}, {tu_fast_expr}, {coverage_expr}
             FROM token_usage WHERE session_id = ?"
        );
        let has_tool_calls = table_exists(&src, "tool_calls");
        let has_turn_durations = table_exists(&src, "turn_durations");
        let has_pr_links = table_exists(&src, "pr_links");
        let has_file_mods = table_exists(&src, "file_modifications");
        let has_thinking = table_exists(&src, "thinking_usage");
        let has_stop_reasons = table_exists(&src, "stop_reasons");
        let has_attachments = table_exists(&src, "attachments");
        let has_perms = table_exists(&src, "permission_changes");

        let known_roots: Vec<(String, Option<String>)> = {
            let mut st = self.conn.prepare(
                "SELECT project_name, repo_remote FROM sessions
                 WHERE worktree_name IS NULL AND project_name != ''
                 GROUP BY project_name
                 ORDER BY COUNT(*) DESC, LENGTH(project_name) ASC, project_name ASC",
            )?;
            let mapped = st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut report = MergeReport::default();
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let project_overrides = crate::config::source_config()
            .map(|c| c.projects)
            .unwrap_or_default();
        let mut resolver = ProjectResolver::new(&project_overrides);
        for (root, remote) in &known_roots {
            resolver.register_known_root(root, remote.as_deref());
        }

        let mut merged_dst_rowids: Vec<i64> = Vec::new();
        let mut legacy_src_to_dst: HashMap<i64, i64> = HashMap::new();

        for s in &src_sessions {
            let dedup_key = merge_dedup_key(
                &s.provider,
                s.session_id.as_deref(),
                s.parent_session_id.as_deref(),
                s.source_key.as_deref(),
                &s.file_path,
            );
            let src_tokens = *src_token_totals.get(&s.id).unwrap_or(&0);
            let src_ts = s.last_timestamp.or(s.first_timestamp).unwrap_or(0);

            let (dst_rowid, is_update) = if let Some(&(dst_id, dst_msgs, dst_ts, dst_tokens)) =
                existing.get(&dedup_key)
            {
                // Lexicographic richness ordering prevents a partial/truncated
                // copy with minor clock skew from wiping a complete session.
                let richer = (src_tokens, s.message_count, src_ts) > (dst_tokens, dst_msgs, dst_ts);
                if !richer {
                    report.skipped += 1;
                    continue;
                }
                delete_session_derived(&tx, dst_id)?;
                tx.execute(
                    "UPDATE sessions
                     SET first_timestamp = CASE
                             WHEN first_timestamp IS NULL THEN ?1
                             WHEN ?1 IS NULL THEN first_timestamp
                             ELSE MIN(first_timestamp, ?1)
                         END,
                         last_timestamp  = CASE
                             WHEN last_timestamp IS NULL THEN ?2
                             WHEN ?2 IS NULL THEN last_timestamp
                             ELSE MAX(last_timestamp, ?2)
                         END,
                         duration_ms     = MAX(duration_ms, ?3),
                         message_count   = ?4,
                         model           = COALESCE(?5, model),
                         extras          = COALESCE(?6, extras),
                         raw_cwd         = COALESCE(?7, raw_cwd),
                         worktree_name   = COALESCE(?8, worktree_name),
                         repo_remote     = COALESCE(?9, repo_remote)
                     WHERE id = ?10",
                    params![
                        s.first_timestamp,
                        s.last_timestamp,
                        s.duration_ms,
                        s.message_count,
                        s.model,
                        s.extras,
                        s.raw_cwd,
                        s.worktree_name,
                        s.repo_remote,
                        dst_id,
                    ],
                )?;
                existing.insert(dedup_key, (dst_id, s.message_count, src_ts, src_tokens));
                (dst_id, true)
            } else {
                let mut fpath = s.file_path.clone();
                let mut collision = false;
                if used_paths.contains(&fpath) {
                    collision = true;
                    fpath = format!("merged::{src_tag}::{}::{}", s.id, s.file_path);
                    let mut suffix = 1usize;
                    while used_paths.contains(&fpath) {
                        fpath = format!("merged::{src_tag}::{}::{suffix}::{}", s.id, s.file_path);
                        suffix += 1;
                    }
                }
                used_paths.insert(fpath.clone());

                let on_disk = !collision && Path::new(&fpath).exists();
                let archived_at = if on_disk {
                    None
                } else {
                    Some(s.archived_at.unwrap_or(now))
                };

                let (project_name, worktree_name, repo_remote) =
                    if s.repo_remote.is_some() || s.worktree_name.is_some() {
                        (
                            s.project_name.clone(),
                            s.worktree_name.clone(),
                            s.repo_remote.clone(),
                        )
                    } else {
                        let raw = s.raw_cwd.as_deref().unwrap_or(&s.project_name);
                        let norm = resolver.resolve(raw, s.repo_remote.as_deref());
                        (norm.project_root, norm.worktree_name, norm.repo_remote)
                    };

                tx.execute(
                    "INSERT INTO sessions (
                        project_name, file_path, file_size, file_mtime,
                        session_id, parent_session_id, first_timestamp, last_timestamp,
                        duration_ms, message_count, model, indexed_at,
                        provider, present_on_disk, archived_at, last_seen,
                        extras, superseded_by, source_key, raw_cwd, worktree_name, repo_remote
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?)",
                    params![
                        project_name,
                        fpath,
                        s.file_size,
                        s.file_mtime,
                        s.session_id,
                        s.parent_session_id,
                        s.first_timestamp,
                        s.last_timestamp,
                        s.duration_ms,
                        s.message_count,
                        s.model,
                        s.indexed_at,
                        s.provider,
                        i64::from(on_disk),
                        archived_at,
                        s.last_seen.unwrap_or(now),
                        s.extras,
                        s.source_key,
                        s.raw_cwd.as_deref().unwrap_or(&s.project_name),
                        worktree_name,
                        repo_remote,
                    ],
                )?;
                let new_id = tx.last_insert_rowid();
                existing.insert(dedup_key, (new_id, s.message_count, src_ts, src_tokens));
                (new_id, false)
            };

            // Copy token_usage (preserving provider costs for legacy v5 `pi` sessions).
            if src_has_token_usage {
                let mut src_st = src.prepare_cached(&src_tu_sql)?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO token_usage (
                        session_id, model, assistant_message_count, input_tokens, output_tokens,
                        cache_creation_tokens, cache_read_tokens, cost_usd,
                        inference_geo, speed, service_tier, iterations, cost_source, fast_usage, cache_write_reported, cache_write_unreported
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    let cost_source: String = if !src_has_cost_source && s.provider == "pi" {
                        "provider".to_string()
                    } else {
                        r.get::<_, String>(11)?
                    };
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, f64>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<f64>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, i64>(10)?,
                        cost_source,
                        r.get::<_, Option<String>>(12)?,
                        r.get::<_, Option<i64>>(13)?,
                        r.get::<_, Option<i64>>(14)?,
                    ])?;
                }
            }

            if has_tool_calls {
                let mut src_st = src.prepare_cached(
                    "SELECT tool_name, count FROM tool_calls WHERE session_id = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO tool_calls (session_id, tool_name, count) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                    ])?;
                }
            }

            if has_turn_durations {
                let mut src_st = src.prepare_cached(
                    "SELECT turn_number, duration_ms, timestamp FROM turn_durations WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?, ?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    let duration_ms: i64 = r.get(1)?;
                    if s.provider == "cursor"
                        && !(0..CORRUPT_EPOCH_DURATION_THRESHOLD_MS).contains(&duration_ms)
                    {
                        continue;
                    }
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, i64>(0)?,
                        duration_ms,
                        r.get::<_, Option<String>>(2)?,
                    ])?;
                }
            }

            if has_pr_links {
                let mut src_st = src.prepare_cached(
                    "SELECT pr_number, pr_url, pr_repository, timestamp FROM pr_links WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO pr_links (session_rowid, pr_number, pr_url, pr_repository, timestamp) VALUES (?, ?, ?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ])?;
                }
            }

            if has_file_mods {
                let mut src_st = src.prepare_cached(
                    "SELECT file_path, is_snapshot_update FROM file_modifications WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO file_modifications (session_rowid, file_path, is_snapshot_update) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                    ])?;
                }
            }

            if has_thinking {
                let mut src_st = src.prepare_cached(
                    "SELECT thinking_blocks, thinking_tokens FROM thinking_usage WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO thinking_usage (session_rowid, thinking_blocks, thinking_tokens) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                    ])?;
                }
            }

            if has_stop_reasons {
                let mut src_st = src.prepare_cached(
                    "SELECT stop_reason, count FROM stop_reasons WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO stop_reasons (session_rowid, stop_reason, count) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                    ])?;
                }
            }

            if has_attachments {
                let mut src_st = src.prepare_cached(
                    "SELECT filename, mime_type FROM attachments WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO attachments (session_rowid, filename, mime_type) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                    ])?;
                }
            }

            if has_perms {
                let mut src_st = src.prepare_cached(
                    "SELECT mode, timestamp FROM permission_changes WHERE session_rowid = ?",
                )?;
                let mut dst_st = tx.prepare_cached(
                    "INSERT INTO permission_changes (session_rowid, mode, timestamp) VALUES (?, ?, ?)",
                )?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    dst_st.execute(params![
                        dst_rowid,
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ])?;
                }
            }

            // Copy messages + FTS5 postings (v9+ zstd or legacy v5-v8 plaintext).
            if src_has_messages {
                let mut src_st = src.prepare_cached(
                    "SELECT message_type, timestamp, content_zstd FROM messages WHERE session_id = ? ORDER BY id ASC",
                )?;
                let mut ins_msg = tx.prepare_cached(
                    "INSERT INTO messages (session_id, message_type, timestamp, content_zstd) VALUES (?, ?, ?, ?)",
                )?;
                let mut ins_fts =
                    tx.prepare_cached("INSERT INTO messages_fts (rowid, content) VALUES (?, ?)")?;
                let mut rows = src_st.query(params![s.id])?;
                while let Some(r) = rows.next()? {
                    let msg_type: i64 = r.get(0)?;
                    let ts: Option<i64> = r.get(1)?;
                    let blob: Vec<u8> = r.get(2)?;
                    ins_msg.execute(params![dst_rowid, msg_type, ts, &blob])?;
                    let msg_id = tx.last_insert_rowid();
                    let text = decompress_message(&blob);
                    ins_fts.execute(params![msg_id, text])?;
                    report.messages_merged += 1;
                }
            } else if src_has_legacy_fts {
                legacy_src_to_dst.insert(s.id, dst_rowid);
            }

            merged_dst_rowids.push(dst_rowid);
            if is_update {
                report.updated += 1;
            } else {
                report.inserted += 1;
            }
        }

        // Single O(M) sequential pass over legacy v5-v8 `messages_fts` instead
        // of an O(N*M) per-session unindexed scan; handles both INTEGER and TEXT
        // `timestamp` and `session_id` affinities safely.
        if src_has_legacy_fts && !legacy_src_to_dst.is_empty() {
            let mut src_st = src.prepare(
                "SELECT CAST(session_id AS INTEGER),
                        message_type,
                        CASE
                            WHEN typeof(timestamp) = 'integer' THEN timestamp
                            WHEN typeof(timestamp) = 'text' AND timestamp GLOB '[0-9]*' THEN CAST(timestamp AS INTEGER)
                            ELSE NULL
                        END,
                        content
                 FROM messages_fts
                 ORDER BY rowid ASC",
            )?;
            let mut ins_msg = tx.prepare_cached(
                "INSERT INTO messages (session_id, message_type, timestamp, content_zstd) VALUES (?, ?, ?, ?)",
            )?;
            let mut ins_fts =
                tx.prepare_cached("INSERT INTO messages_fts (rowid, content) VALUES (?, ?)")?;
            let mut rows = src_st.query([])?;
            while let Some(r) = rows.next()? {
                let Ok(src_sid) = r.get::<_, i64>(0) else {
                    continue;
                };
                let Some(&dst_rowid) = legacy_src_to_dst.get(&src_sid) else {
                    continue;
                };
                let role: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
                let ts: Option<i64> = r.get(2)?;
                let text: String = r.get::<_, Option<String>>(3)?.unwrap_or_default();
                let blob = compress_message(&text)?;
                ins_msg.execute(params![dst_rowid, encode_msg_type(&role), ts, &blob])?;
                let msg_id = tx.last_insert_rowid();
                ins_fts.execute(params![msg_id, text])?;
                report.messages_merged += 1;
            }
        }

        if report.inserted > 0 || report.updated > 0 {
            reconcile_codex_copies(&tx)?;
            // Reprice newly merged computed rows atomically inside the same
            // transaction so active rates / pricing_overrides take effect
            // immediately with zero half-committed state.
            let mut sel = tx.prepare_cached(
                "SELECT rowid, model, input_tokens, output_tokens,
                        cache_creation_tokens, cache_read_tokens, cost_usd, fast_usage
                 FROM token_usage
                 WHERE session_id = ? AND cost_source = 'computed'",
            )?;
            let mut upd =
                tx.prepare_cached("UPDATE token_usage SET cost_usd = ? WHERE rowid = ?")?;
            type RepriceRow = (i64, Option<String>, i64, i64, i64, i64, f64, Option<String>);
            for dst_id in &merged_dst_rowids {
                let to_reprice: Vec<RepriceRow> = sel
                    .query_map(params![dst_id], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for (rowid, model, input, output, cache_w, cache_r, old_cost, fast_json) in
                    to_reprice
                {
                    let usage = crate::types::TokenUsage {
                        input_tokens: input as u64,
                        output_tokens: output as u64,
                        cache_creation_tokens: cache_w as u64,
                        cache_read_tokens: cache_r as u64,
                    };
                    let fast = match fast_json.as_deref() {
                        Some(s)
                            if !s.is_empty()
                                && s != "{\"input_tokens\":0,\"output_tokens\":0,\"cache_creation_tokens\":0,\"cache_read_tokens\":0}" =>
                        {
                            serde_json::from_str::<crate::types::TokenUsage>(s).unwrap_or_default()
                        }
                        _ => crate::types::TokenUsage::default(),
                    };
                    let cost = usage.cost_with_fast_usage(model.as_deref(), &fast);
                    if !old_cost.is_finite() || (cost - old_cost).abs() > 1e-12 {
                        upd.execute(params![cost, rowid])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(report)
    }
}

/// Build a deduplication key for [`IndexStore::merge_from`] that treats empty
/// `session_id` as absent and keeps Claude subagent transcripts distinct from
/// their parent session (which shares the parent's `sessionId`).
fn merge_dedup_key(
    provider: &str,
    session_id: Option<&str>,
    parent_session_id: Option<&str>,
    source_key: Option<&str>,
    file_path: &str,
) -> (String, String) {
    let sid = session_id.map(str::trim).filter(|s| !s.is_empty());
    let parent = parent_session_id.map(str::trim).filter(|s| !s.is_empty());
    let skey = source_key.map(str::trim).filter(|s| !s.is_empty());

    // Claude subagents carry their parent's sessionId + parent_session_id; use
    // a stable discriminator (source_key or subagent filename) so they neither
    // overwrite the parent nor collapse into one another.
    if provider != "codex" && parent.is_some() {
        let leaf = skey.unwrap_or_else(|| {
            Path::new(file_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(file_path)
        });
        let parent_id = parent.unwrap_or_default();
        return (provider.to_string(), format!("{parent_id}::sub::{leaf}"));
    }

    let primary = sid.or(skey).unwrap_or(file_path);
    (provider.to_string(), primary.to_string())
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?)",
        params![table],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    Ok(cols)
}

/// Keyset-paginated lazy iterator over [`IndexedSession`] rows.
pub struct SessionIter<'a> {
    store: &'a IndexStore,
    project_filter: Option<String>,
    file_filter: Option<String>,
    pred: String,
    pred_params: Vec<SqlValue>,
    batch_size: usize,
    /// Keyset cursor: `(first_timestamp, id)` of the last yielded row.
    cursor: Option<(Option<i64>, i64)>,
    remaining: Option<usize>,
    buffer: std::collections::VecDeque<IndexedSession>,
    done: bool,
}

impl SessionIter<'_> {
    fn fetch_next_batch(&mut self) -> Result<()> {
        let take = match self.remaining {
            Some(0) => {
                self.done = true;
                return Ok(());
            }
            Some(rem) => rem.min(self.batch_size),
            None => self.batch_size,
        };
        let project = opt_like(self.project_filter.as_deref());
        let file = opt_like(self.file_filter.as_deref());
        // Direct `ORDER BY s.first_timestamp DESC, s.id DESC` preserves SQLite
        // index usage on `idx_sessions_timestamp` (NULLs sort last in DESC).
        let cursor_clause = match self.cursor {
            None => "",
            Some((Some(_), _)) => {
                " AND (s.first_timestamp < ? OR (s.first_timestamp = ? AND s.id < ?) OR s.first_timestamp IS NULL)"
            }
            Some((None, _)) => " AND (s.first_timestamp IS NULL AND s.id < ?)",
        };
        let sql = format!(
            r#"SELECT s.id, s.provider, s.project_name, s.session_id, s.file_path,
                      s.first_timestamp, s.last_timestamp, s.message_count, s.duration_ms,
                      s.model, s.extras, s.present_on_disk, s.archived_at
               FROM sessions s
               WHERE (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ?)
                 AND (? IS NULL OR EXISTS (
                       SELECT 1 FROM file_modifications fm
                       WHERE fm.session_rowid = s.id AND fm.file_path LIKE ?
                 )){}{cursor_clause}
               ORDER BY s.first_timestamp DESC, s.id DESC
               LIMIT ?"#,
            self.pred
        );
        let mut binds: Vec<SqlValue> = vec![
            project.clone(),
            project.clone(),
            project,
            file.clone(),
            file,
        ];
        binds.extend(self.pred_params.clone());
        match self.cursor {
            Some((Some(ts), id)) => {
                binds.push(SqlValue::Integer(ts));
                binds.push(SqlValue::Integer(ts));
                binds.push(SqlValue::Integer(id));
            }
            Some((None, id)) => {
                binds.push(SqlValue::Integer(id));
            }
            None => {}
        }
        binds.push(SqlValue::Integer(take as i64));

        let mut stmt = self.store.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok(IndexedSession {
                rowid: row.get(0)?,
                provider: row.get(1)?,
                project_name: row.get(2)?,
                session_id: row.get(3)?,
                file_path: row.get(4)?,
                first_timestamp_ms: row.get(5)?,
                last_timestamp_ms: row.get(6)?,
                message_count: row.get(7)?,
                duration_ms: row.get(8)?,
                model: row.get(9)?,
                extras: row.get(10)?,
                present_on_disk: row.get::<_, i64>(11)? != 0,
                archived_at: row.get(12)?,
            })
        })?;
        let mut count = 0usize;
        for row in rows {
            let item = row?;
            self.cursor = Some((item.first_timestamp_ms, item.rowid));
            self.buffer.push_back(item);
            count += 1;
        }
        if count < take {
            self.done = true;
        }
        Ok(())
    }
}

impl Iterator for SessionIter<'_> {
    type Item = Result<IndexedSession>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buffer.is_empty()
            && !self.done
            && let Err(err) = self.fetch_next_batch()
        {
            self.done = true;
            return Some(Err(err));
        }
        let item = self.buffer.pop_front()?;
        if let Some(rem) = &mut self.remaining {
            *rem = rem.saturating_sub(1);
            if *rem == 0 {
                self.done = true;
            }
        }
        Some(Ok(item))
    }
}

/// Paginated lazy iterator over full-text [`SearchHit`] rows.
pub struct SearchIter<'a> {
    store: &'a IndexStore,
    raw_query: String,
    fts_query: String,
    project_filter: Option<String>,
    role_filter: Option<String>,
    pred: String,
    pred_params: Vec<SqlValue>,
    context: usize,
    batch_size: usize,
    offset: usize,
    remaining: Option<usize>,
    buffer: std::collections::VecDeque<SearchHit>,
    done: bool,
}

impl SearchIter<'_> {
    fn fetch_next_batch(&mut self) -> Result<()> {
        if self.fts_query.is_empty() {
            self.done = true;
            return Ok(());
        }
        let take = match self.remaining {
            Some(0) => {
                self.done = true;
                return Ok(());
            }
            Some(rem) => rem.min(self.batch_size),
            None => self.batch_size,
        };
        let fp = opt_like(self.project_filter.as_deref());
        let role_code: SqlValue = match self
            .role_filter
            .as_deref()
            .map(|r| r.trim().to_ascii_lowercase())
        {
            Some(ref r) if r == "user" => SqlValue::Integer(MSG_TYPE_USER),
            Some(ref r) if r == "assistant" => SqlValue::Integer(MSG_TYPE_ASSISTANT),
            Some(_) => SqlValue::Integer(-1),
            None => SqlValue::Null,
        };
        let sql = format!(
            r#"SELECT s.id, m.id, s.provider, s.project_name, s.session_id, m.timestamp,
                      m.message_type, m.content_zstd, bm25(messages_fts)
               FROM messages_fts
               JOIN messages m ON m.id = messages_fts.rowid
               JOIN sessions s ON s.id = m.session_id
               WHERE messages_fts MATCH ?
                 AND (? IS NULL OR s.project_name LIKE ? OR s.file_path LIKE ? OR COALESCE(s.raw_cwd, '') LIKE ?)
                 AND (? IS NULL OR m.message_type = ?){}
               ORDER BY bm25(messages_fts), m.id ASC
               LIMIT ? OFFSET ?"#,
            self.pred
        );
        let mut binds: Vec<SqlValue> = vec![
            SqlValue::Text(self.fts_query.clone()),
            fp.clone(),
            fp.clone(),
            fp.clone(),
            fp,
            role_code.clone(),
            role_code,
        ];
        binds.extend(self.pred_params.clone());
        binds.push(SqlValue::Integer(take as i64));
        binds.push(SqlValue::Integer(self.offset as i64));

        let mut stmt = self.store.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(binds), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Vec<u8>>(7)?,
                row.get::<_, f64>(8)?,
            ))
        })?;
        let mut count = 0usize;
        for row in rows {
            let (
                session_rowid,
                msg_id,
                provider,
                project_name,
                session_id,
                ts,
                role_code,
                blob,
                rank,
            ) = row?;
            let content = decompress_message(&blob);
            let snippet = build_snippet(&content, &self.raw_query, 20, false);
            let (context_before, context_after) = if self.context > 0 {
                (
                    self.store
                        .search_context(session_rowid, msg_id, self.context, true)?,
                    self.store
                        .search_context(session_rowid, msg_id, self.context, false)?,
                )
            } else {
                (Vec::new(), Vec::new())
            };
            self.buffer.push_back(SearchHit {
                session_rowid,
                message_rowid: msg_id,
                provider,
                project_name,
                session_id,
                message_timestamp_ms: ts,
                message_type: decode_msg_type(role_code).to_string(),
                snippet,
                rank,
                context_before,
                context_after,
            });
            count += 1;
        }
        self.offset += count;
        if count < take {
            self.done = true;
        }
        Ok(())
    }
}

impl Iterator for SearchIter<'_> {
    type Item = Result<SearchHit>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buffer.is_empty()
            && !self.done
            && let Err(err) = self.fetch_next_batch()
        {
            self.done = true;
            return Some(Err(err));
        }
        let item = self.buffer.pop_front()?;
        if let Some(rem) = &mut self.remaining {
            *rem = rem.saturating_sub(1);
            if *rem == 0 {
                self.done = true;
            }
        }
        Some(Ok(item))
    }
}

fn claude_project_from_stored_path(projects_root: &Path, file_path: &str) -> Option<String> {
    let relative = Path::new(file_path).strip_prefix(projects_root).ok()?;
    let encoded = relative.components().next()?.as_os_str().to_str()?;
    let decoded = decode_project_name(encoded);
    let canonical = canonical_project_path(&decoded);
    Path::new(canonical).exists().then(|| canonical.to_string())
}

fn id_filter(row_ids: &[i64], column: &str) -> String {
    let ids = row_ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!("{column} IN ({ids})")
}

/// Escape a user search string into a safe FTS5 MATCH expression.
/// Always wraps in double quotes when the query contains whitespace or FTS5
/// syntax characters (`:`, `/`, `-`, `*`, `+`, `^`, `(`, `)`, `"`, `.`) or
/// boolean keywords (`AND`, `OR`, `NOT`, `NEAR`) so queries like `src/main.rs`
/// or `foo-bar` never trigger FTS5 parse errors.
fn fts_escape(query: &str) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let escaped = trimmed.replace('"', "\"\"");
    let needs_quotes = trimmed.split_whitespace().count() > 1
        || trimmed.chars().any(|c| !c.is_alphanumeric() && c != '_')
        || matches!(
            trimmed.to_ascii_uppercase().as_str(),
            "AND" | "OR" | "NOT" | "NEAR"
        );
    if needs_quotes {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}

/// Build an FTS5-style snippet (`[[match]]`, `...` ellipsis, ~`max_words` window)
/// directly in Rust from decompressed message content. Unicode-safe, honors
/// `case_sensitive`, and bounds giant whitespace-free tokens (base64/JSON).
fn build_snippet(content: &str, query: &str, max_words: usize, case_sensitive: bool) -> String {
    const MAX_WORD_CHARS: usize = 120;
    let normalized = content.split_whitespace().collect::<Vec<_>>();
    if normalized.is_empty() {
        return String::new();
    }
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if case_sensitive {
                s.to_string()
            } else {
                s.to_lowercase()
            }
        })
        .collect();

    let word_matches = |w: &str| -> bool {
        if terms.is_empty() {
            return false;
        }
        if case_sensitive {
            terms.iter().any(|t| w.contains(t.as_str()))
        } else {
            let lw = w.to_lowercase();
            terms.iter().any(|t| lw.contains(t.as_str()))
        }
    };

    let first_hit = normalized.iter().position(|w| word_matches(w)).unwrap_or(0);

    let half = max_words / 2;
    let start = first_hit.saturating_sub(half);
    let end = (start + max_words).min(normalized.len());
    let start = end.saturating_sub(max_words);

    let mut parts = Vec::with_capacity(end - start);
    for word in &normalized[start..end] {
        let display: String = if word.chars().count() > MAX_WORD_CHARS {
            let mut s: String = word.chars().take(MAX_WORD_CHARS).collect();
            s.push('…');
            s
        } else {
            (*word).to_string()
        };
        if word_matches(word) {
            parts.push(format!("[[{display}]]"));
        } else {
            parts.push(display);
        }
    }
    let mut out = parts.join(" ");
    if start > 0 {
        out = format!("...{out}");
    }
    if end < normalized.len() {
        out.push_str("...");
    }
    out
}

const MULTI_VALUE_SEPARATOR: &str = "\u{1f}";

fn split_joined_values(raw: Option<&str>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    raw.unwrap_or("")
        .split(['\u{1f}', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| seen.insert((*s).to_string()))
        .map(str::to_string)
        .collect()
}

fn join_strings(values: &std::collections::BTreeSet<String>) -> Option<String> {
    if values.is_empty() {
        None
    } else {
        Some(
            values
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(MULTI_VALUE_SEPARATOR),
        )
    }
}

fn session_model_label(
    primary_model: Option<&str>,
    model_usage: &BTreeMap<String, ModelSessionStats>,
) -> Option<String> {
    let models = model_usage
        .keys()
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    match models.len() {
        0 => primary_model.map(ToOwned::to_owned),
        1 => Some(models[0].to_string()),
        _ => Some("mixed".to_string()),
    }
}

fn model_families_from_concat(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    raw.split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| ModelPricing::name(Some(m)).to_string())
        .filter(|f| !f.is_empty() && seen.insert(f.clone()))
        .collect()
}
