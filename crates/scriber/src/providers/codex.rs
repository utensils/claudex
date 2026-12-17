//! OpenAI Codex CLI provider: indexes the JSONL rollout transcripts under
//! `~/.codex/sessions/` and `~/.codex/archived_sessions/`. Codex stores its
//! project (`cwd`), model, and cumulative token counts inside the transcript,
//! so [`CodexProvider::parse`] reads them from the file rather than the path.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use super::pr::{append_github_pr_links, looks_like_final_pr_text, looks_like_gh_pr_command};
use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider};
use crate::parser::stream_records;

pub struct CodexProvider {
    base_dir: PathBuf,
}

impl CodexProvider {
    /// Provider rooted at the user's `~/.codex`.
    pub fn new() -> Result<Self> {
        let home = dirs::home_dir().context("could not find home directory")?;
        Ok(Self {
            base_dir: home.join(".codex"),
        })
    }

    /// Provider rooted at an explicit `.codex` directory (tests).
    pub fn at(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }
}

impl SessionProvider for CodexProvider {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn root_dir(&self) -> &Path {
        &self.base_dir
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        collect_jsonl(&self.base_dir.join("sessions"), false, &mut files)?;
        collect_jsonl(&self.base_dir.join("archived_sessions"), true, &mut files)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        parse_codex_session(&file.path)
    }
}

fn collect_jsonl(dir: &Path, archived: bool, out: &mut Vec<DiscoveredFile>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl(&path, archived, out)?;
        } else if path.to_string_lossy().ends_with(".jsonl")
            || path.to_string_lossy().ends_with(".jsonl.zst")
        {
            out.push(DiscoveredFile {
                path: path.clone(),
                // Codex records its cwd inside the transcript; `parse` fills the
                // real project, this is only a fallback for malformed files.
                project_display: String::new(),
                parent_session_id: None,
                archived,
                source_key: rollout_uuid(&path),
            });
        }
    }
    Ok(())
}

/// Recover the session UUID from a `rollout-<ts>-<uuid>.jsonl` filename.
pub fn session_id_from_path(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".zst").unwrap_or(name);
    let stem = stem.strip_suffix(".jsonl").unwrap_or(stem);
    if stem.starts_with("rollout-") && stem.len() >= 36 {
        return stem.get(stem.len() - 36..).map(str::to_string);
    }
    stem.rsplit_once('-').map(|(_, id)| id.to_string())
}

/// Only standard rollout UUIDs are authoritative over copied session metadata.
/// Older forks can contain their parent's session_meta later in the file.
pub(crate) fn rollout_uuid(path: &Path) -> Option<String> {
    let id = session_id_from_path(path)?;
    (id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        }))
    .then_some(id)
}

fn parse_ts(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts)
        .map(|dt| dt.with_timezone(&Utc))
        .ok()
}

/// Token usage normalized into scriber's fresh/cache-write/cache-read buckets.
#[derive(Default, Clone, Copy)]
struct CodexTokens {
    input: u64,
    cached_input: u64,
    cache_write_input: u64,
    coverage: crate::types::CacheWriteCoverage,
    output: u64,
}

impl CodexTokens {
    // Rate-limit replays can differ in field presence alone.
    fn counts(self) -> (u64, u64, u64, u64) {
        (
            self.input,
            self.cached_input,
            self.cache_write_input,
            self.output,
        )
    }

    fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cached_input += other.cached_input;
        self.cache_write_input += other.cache_write_input;
        self.output += other.output;
        self.coverage.add(other.coverage);
    }
}

#[derive(Default)]
struct CodexTokenTracker {
    cumulative: Option<CodexTokens>,
    delta: Option<CodexTokens>,
    last_cumulative: Option<CodexTokens>,
    last_delta: Option<CodexTokens>,
    had_cumulative_only_before_delta: bool,
    /// Separate fallback from `token_usage_record` events, used only when no
    /// `event_msg`/`token_count` event is present in the rollout. Never merged
    /// with `delta`/`cumulative` because Codex emits both events per turn.
    record_fallback: Option<CodexTokens>,
}

impl CodexTokenTracker {
    fn observe(&mut self, info: &Value) {
        let cur_cum = codex_tokens(&info["total_token_usage"]);
        let cur_delta = codex_tokens(&info["last_token_usage"]);

        // Codex frequently re-emits identical `token_count` events (e.g. on
        // rate-limit updates) with the exact same cumulative & last usage.
        if cur_cum.is_some()
            && cur_cum.map(CodexTokens::counts) == self.last_cumulative.map(CodexTokens::counts)
            && cur_delta.map(CodexTokens::counts) == self.last_delta.map(CodexTokens::counts)
        {
            // A repeat may fill in an omitted zero for the same usage sample.
            if let (Some(delta), Some(last), Some(acc)) =
                (cur_delta, &mut self.last_delta, &mut self.delta)
                && delta.coverage.reported > last.coverage.reported
            {
                acc.coverage.unreported -= 1;
                acc.coverage.reported += 1;
                *last = delta;
            }
            if let (Some(cum), Some(last)) = (cur_cum, &mut self.cumulative)
                && cum.coverage.reported > last.coverage.reported
            {
                *last = cum;
            }
            return;
        }
        if cur_cum.is_some() {
            self.last_cumulative = cur_cum;
        }
        if cur_delta.is_some() {
            self.last_delta = cur_delta;
        }

        let prev_cum = self.cumulative;
        if let Some(tokens) = cur_cum {
            if self.delta.is_none() && cur_delta.is_none() {
                self.had_cumulative_only_before_delta = true;
            }
            self.cumulative = Some(tokens);
        }
        if let Some(tokens) = cur_delta {
            if let Some(acc) = &mut self.delta {
                acc.add(&tokens);
            } else if self.had_cumulative_only_before_delta
                && let Some(mut base) = prev_cum
            {
                base.add(&tokens);
                self.delta = Some(base);
                self.had_cumulative_only_before_delta = false;
            } else {
                self.delta = Some(tokens);
            }
        }
    }

    fn observe_usage_record(&mut self, payload: &Value) {
        if let Some(tokens) = codex_tokens(&payload["usage"]) {
            if let Some(acc) = &mut self.record_fallback {
                acc.add(&tokens);
            } else {
                self.record_fallback = Some(tokens);
            }
        }
    }

    fn into_usage(self) -> Option<CodexTokens> {
        self.delta.or(self.cumulative).or(self.record_fallback)
    }
}

fn parse_codex_session(path: &Path) -> Result<ProviderRecord> {
    let mut entry = ProviderRecord::default();
    let mut cwd: Option<String> = None;
    let mut cli_version: Option<String> = None;
    let mut originator: Option<String> = None;
    let mut source: Option<Value> = None;
    let mut model_provider: Option<String> = None;
    let mut forked_from_id: Option<String> = None;
    let mut subagent_parent_id: Option<String> = None;
    let mut git_branch: Option<String> = None;
    let mut tokens = CodexTokenTracker::default();
    let mut pr_links_seen = BTreeSet::new();
    let mut gh_pr_call_ids = BTreeSet::new();
    let mut seen_files = BTreeSet::new();
    let mut last_msg: Option<(String, String)> = None;

    stream_records(path, |record| {
        let timestamp = record["timestamp"].as_str();
        let parsed_ts = timestamp.and_then(parse_ts);
        let timestamp_ms = parsed_ts.map(|dt| dt.timestamp_millis());
        if let Some(ts) = parsed_ts {
            if entry.first_timestamp.is_none_or(|p| ts < p) {
                entry.first_timestamp = Some(ts);
            }
            if entry.last_timestamp.is_none_or(|p| ts > p) {
                entry.last_timestamp = Some(ts);
            }
        }

        match record["type"].as_str() {
            Some("session_meta") => {
                let p = &record["payload"];
                if let Some(id) = p["id"].as_str() {
                    entry.session_id = Some(id.to_string());
                }
                set_if_present(&mut cwd, p["cwd"].as_str());
                set_if_present(&mut cli_version, p["cli_version"].as_str());
                set_if_present(&mut originator, p["originator"].as_str());
                set_json_if_present(&mut source, &p["source"]);
                set_if_present(&mut model_provider, p["model_provider"].as_str());
                set_if_present(&mut forked_from_id, p["forked_from_id"].as_str());
                set_if_present(
                    &mut subagent_parent_id,
                    p["source"]["subagent"]["thread_spawn"]["parent_thread_id"].as_str(),
                );
                set_if_present(&mut git_branch, p["git"]["branch"].as_str());
                if entry.repo_remote.is_none()
                    && let Some(url) = p["git"]["repository_url"].as_str()
                    && !url.is_empty()
                {
                    entry.repo_remote = Some(url.to_string());
                }
            }
            Some("turn_context") => {
                if entry.model.is_none()
                    && let Some(m) = record["payload"]["model"].as_str()
                    && !m.is_empty()
                {
                    entry.model = Some(m.to_string());
                }
                set_if_present(&mut cwd, record["payload"]["cwd"].as_str());
            }
            Some("token_usage_record") => {
                if entry.model.is_none()
                    && let Some(m) = record["payload"]["model"].as_str()
                    && !m.is_empty()
                {
                    entry.model = Some(m.to_string());
                }
                // Codex v0.177+ emits `token_usage_record` right before the
                // legacy `event_msg`/`token_count` for the same turn. Record it
                // in a separate fallback slot so we never double-count when
                // `token_count` is present, while still recovering usage if a
                // rollout lacks `token_count`.
                tokens.observe_usage_record(&record["payload"]);
            }
            Some("response_item") | Some("event_msg") => {
                handle_payload(
                    &mut entry,
                    &mut tokens,
                    &mut pr_links_seen,
                    &mut gh_pr_call_ids,
                    &mut seen_files,
                    &mut last_msg,
                    &record["payload"],
                    timestamp,
                    timestamp_ms,
                );
            }
            Some("message") => {
                handle_payload(
                    &mut entry,
                    &mut tokens,
                    &mut pr_links_seen,
                    &mut gh_pr_call_ids,
                    &mut seen_files,
                    &mut last_msg,
                    record,
                    timestamp,
                    timestamp_ms,
                );
            }
            Some("compacted") => {
                *entry
                    .stop_reason_counts
                    .entry("context_compacted".to_string())
                    .or_insert(0) += 1;
            }
            Some("reasoning") => entry.thinking_block_count += 1,
            _ => {}
        }
        true
    })?;

    if let Some(id) = rollout_uuid(path) {
        entry.session_id = Some(id);
    } else if entry.session_id.is_none() {
        entry.session_id = session_id_from_path(path);
    }
    entry.project_display = cwd.clone().unwrap_or_else(|| "unknown".to_string());
    entry.parent_session_id = forked_from_id.clone().or(subagent_parent_id);
    entry.source_key = entry.session_id.clone();

    // Modern Codex transcripts expose `last_token_usage`, the per-turn delta.
    // Summing those values keeps resumed/forked rollout files additive. Falling
    // back to the last cumulative total preserves support for older transcripts.
    if let Some(t) = tokens.into_usage() {
        entry.usage.input_tokens = t
            .input
            .saturating_sub(t.cached_input)
            .saturating_sub(t.cache_write_input);
        entry.usage.cache_read_tokens = t.cached_input;
        entry.usage.cache_creation_tokens = t.cache_write_input;
        entry.cache_write_coverage = t.coverage;
        entry.usage.output_tokens = t.output;
    }

    // Stash provider-specific metadata for `sessions.extras`.
    let mut extras = serde_json::Map::new();
    for (k, v) in [
        ("cli_version", cli_version),
        ("originator", originator),
        ("model_provider", model_provider),
        ("forked_from_id", forked_from_id),
        ("git_branch", git_branch),
    ] {
        if let Some(v) = v {
            extras.insert(k.to_string(), json!(v));
        }
    }
    if let Some(v) = source {
        extras.insert("source".to_string(), v);
    }
    if !extras.is_empty() {
        entry.extras = Some(Value::Object(extras).to_string());
    }

    if entry.duration_ms == 0
        && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
    {
        entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
    }

    Ok(entry)
}

#[allow(clippy::too_many_arguments)]
fn handle_payload(
    entry: &mut ProviderRecord,
    tokens: &mut CodexTokenTracker,
    pr_links_seen: &mut BTreeSet<String>,
    gh_pr_call_ids: &mut BTreeSet<String>,
    seen_files: &mut BTreeSet<String>,
    last_msg: &mut Option<(String, String)>,
    payload: &Value,
    timestamp: Option<&str>,
    timestamp_ms: Option<i64>,
) {
    match payload["type"].as_str() {
        Some("token_count") => {
            tokens.observe(&payload["info"]);
        }
        Some("message") => {
            let role = payload["role"].as_str().unwrap_or("");
            if role == "user" || role == "assistant" {
                let text = message_text(payload).unwrap_or_default();
                if !text.is_empty()
                    && last_msg
                        .as_ref()
                        .is_some_and(|(r, t)| r == role && t == &text)
                {
                    return;
                }
                entry.message_count += 1;
                if !text.is_empty() {
                    *last_msg = Some((role.to_string(), text.clone()));
                    entry.messages.push(MessageForFts {
                        msg_type: role.to_string(),
                        content: text.clone(),
                        timestamp_ms,
                    });
                    if role == "assistant" && looks_like_final_pr_text(&text) {
                        append_github_pr_links(entry, pr_links_seen, &text, timestamp);
                    }
                }
            }
        }
        Some("user_message") => {
            let text = payload["message"].as_str().unwrap_or("");
            if !text.is_empty()
                && last_msg
                    .as_ref()
                    .is_some_and(|(r, t)| r == "user" && t == text)
            {
                return;
            }
            entry.message_count += 1;
            if !text.is_empty() {
                *last_msg = Some(("user".to_string(), text.to_string()));
                entry.messages.push(MessageForFts {
                    msg_type: "user".to_string(),
                    content: text.to_string(),
                    timestamp_ms,
                });
            }
        }
        Some("agent_message") => {
            let text = payload["message"].as_str().unwrap_or("");
            if !text.is_empty()
                && last_msg
                    .as_ref()
                    .is_some_and(|(r, t)| r == "assistant" && t == text)
            {
                return;
            }
            entry.message_count += 1;
            if !text.is_empty() {
                *last_msg = Some(("assistant".to_string(), text.to_string()));
                entry.messages.push(MessageForFts {
                    msg_type: "assistant".to_string(),
                    content: text.to_string(),
                    timestamp_ms,
                });
                if looks_like_final_pr_text(text) {
                    append_github_pr_links(entry, pr_links_seen, text, timestamp);
                }
            }
        }
        Some("reasoning") | Some("agent_reasoning") => entry.thinking_block_count += 1,
        Some("function_call") | Some("custom_tool_call") => {
            *last_msg = None;
            push_tool(entry, payload["name"].as_str().unwrap_or("tool"));
            if payload_command_mentions_gh_pr(payload)
                && let Some(call_id) = payload["call_id"]
                    .as_str()
                    .or_else(|| payload["id"].as_str())
            {
                gh_pr_call_ids.insert(call_id.to_string());
            }
        }
        Some("web_search_call") => push_tool(entry, "web_search"),
        Some("exec_command_end") => {
            push_tool(entry, "exec");
            if payload_command_mentions_gh_pr(payload) {
                append_prs_from_fields(entry, pr_links_seen, payload, timestamp);
            }
        }
        Some("function_call_output") | Some("custom_tool_call_output") => {
            let call_id = payload["call_id"]
                .as_str()
                .or_else(|| payload["id"].as_str());
            let output = output_text(payload);
            let trusted = call_id.is_some_and(|id| gh_pr_call_ids.contains(id));
            if trusted && let Some(text) = output {
                append_github_pr_links(entry, pr_links_seen, &text, timestamp);
            }
        }
        Some("patch_apply_end") => {
            push_tool(entry, "apply_patch");
            if let Some(changes) = payload["changes"].as_object() {
                for file_path in changes.keys() {
                    if !file_path.is_empty() && seen_files.insert(file_path.clone()) {
                        entry.file_paths_modified.push(file_path.clone());
                    }
                }
            }
        }
        Some("turn_aborted") => {
            *entry
                .stop_reason_counts
                .entry("turn_aborted".to_string())
                .or_insert(0) += 1;
        }
        Some("context_compacted") => {
            *entry
                .stop_reason_counts
                .entry("context_compacted".to_string())
                .or_insert(0) += 1;
        }
        Some("entered_review_mode") | Some("exited_review_mode") => {
            *entry
                .stop_reason_counts
                .entry("review".to_string())
                .or_insert(0) += 1;
        }
        _ => {}
    }
}

fn codex_tokens(usage: &Value) -> Option<CodexTokens> {
    if !usage.is_object() {
        return None;
    }
    let writes = usage["cache_write_input_tokens"].as_u64();
    let mut coverage = crate::types::CacheWriteCoverage::default();
    coverage.observe(writes);
    Some(CodexTokens {
        coverage,
        input: usage["input_tokens"].as_u64().unwrap_or(0),
        cached_input: usage["cached_input_tokens"].as_u64().unwrap_or(0),
        cache_write_input: writes.unwrap_or(0),
        output: usage["output_tokens"].as_u64().unwrap_or(0),
    })
}

fn push_tool(entry: &mut ProviderRecord, name: &str) {
    if !name.is_empty() {
        entry.tool_names.push(name.to_string());
    }
}

/// Concatenate the text of a Codex `message` payload's content blocks.
fn message_text(payload: &Value) -> Option<String> {
    if let Some(s) = payload["message"].as_str() {
        return Some(s.to_string());
    }
    let content = payload["content"].as_array()?;
    let parts: Vec<&str> = content
        .iter()
        .filter_map(|b| b["text"].as_str().filter(|t| !t.is_empty()))
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn set_if_present(slot: &mut Option<String>, value: Option<&str>) {
    if let Some(v) = value
        && !v.is_empty()
    {
        *slot = Some(v.to_string());
    }
}

fn set_json_if_present(slot: &mut Option<Value>, value: &Value) {
    match value {
        Value::Null => {}
        Value::String(s) if s.is_empty() => {}
        _ => *slot = Some(value.clone()),
    }
}

fn append_prs_from_fields(
    entry: &mut ProviderRecord,
    pr_links_seen: &mut BTreeSet<String>,
    payload: &Value,
    timestamp: Option<&str>,
) {
    for field in ["stdout", "stderr", "aggregated_output", "output"] {
        if let Some(text) = payload[field].as_str() {
            append_github_pr_links(entry, pr_links_seen, text, timestamp);
        }
    }
}

fn output_text(payload: &Value) -> Option<String> {
    for field in ["output", "stdout", "stderr", "aggregated_output"] {
        if let Some(text) = payload[field].as_str()
            && !text.is_empty()
        {
            return Some(text.to_string());
        }
    }
    None
}

fn payload_command_mentions_gh_pr(payload: &Value) -> bool {
    ["command", "cmd", "parsed_cmd", "arguments", "args", "input"]
        .iter()
        .any(|field| value_mentions_gh_pr(&payload[*field]))
}

fn value_mentions_gh_pr(value: &Value) -> bool {
    match value {
        Value::String(s) => text_mentions_gh_pr(s),
        Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            text_mentions_gh_pr(&joined) || items.iter().any(value_mentions_gh_pr)
        }
        Value::Object(map) => map.values().any(value_mentions_gh_pr),
        _ => false,
    }
}

fn text_mentions_gh_pr(text: &str) -> bool {
    looks_like_gh_pr_command(text)
}
