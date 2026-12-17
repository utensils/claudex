//! OpenHands coding agent provider.
//!
//! Indexes per-conversation directories under `~/.openhands/conversations/`
//! (and `~/.openhands/agent-canvas/dev_conversations/`), reading `base_state.json`
//! and numbered event JSON files (`events/*.json`). Override root via
//! `SCRIBER_OPENHANDS_DIR`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};

pub struct OpenHandsProvider {
    roots: Vec<PathBuf>,
}

impl OpenHandsProvider {
    pub fn new() -> Result<Self> {
        if let Ok(v) = std::env::var("SCRIBER_OPENHANDS_DIR")
            && !v.trim().is_empty()
        {
            return Ok(Self::at(expand_home(v.trim())?));
        }
        let home = dirs::home_dir().context("could not find home directory")?;
        let base = home.join(".openhands");
        Ok(Self {
            roots: vec![
                base.join("conversations"),
                base.join("agent-canvas/dev_conversations"),
            ],
        })
    }

    pub fn at(root: PathBuf) -> Self {
        Self { roots: vec![root] }
    }
}

impl SessionProvider for OpenHandsProvider {
    fn id(&self) -> &'static str {
        "openhands"
    }

    fn root_dir(&self) -> &Path {
        self.roots
            .iter()
            .find(|r| r.is_dir())
            .or_else(|| self.roots.first())
            .map(PathBuf::as_path)
            .unwrap_or_else(|| Path::new(""))
    }

    fn enabled(&self) -> bool {
        self.roots.iter().any(|r| r.is_dir())
    }

    fn root_dirs(&self) -> Vec<PathBuf> {
        self.roots.clone()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        for root in &self.roots {
            if !root.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(root)?.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let state = dir.join("base_state.json");
                let events_dir = dir.join("events");
                if state.is_file() || events_dir.is_dir() {
                    let id = entry.file_name().to_string_lossy().into_owned();
                    files.push(DiscoveredFile {
                        path: if state.is_file() { state } else { events_dir },
                        project_display: String::new(),
                        parent_session_id: None,
                        archived: false,
                        source_key: Some(id),
                    });
                }
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        let conv_dir = file.path.parent().unwrap_or(&file.path);
        let mut paths = vec![conv_dir.join("base_state.json")];
        let events_dir = conv_dir.join("events");
        if let Ok(entries) = std::fs::read_dir(&events_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() && p.extension().is_some_and(|ext| ext == "json") {
                    paths.push(p);
                }
            }
        }
        paths.sort();
        let mut total_size = paths.len() as i64;
        let mut fp = 0i64;
        for target in paths {
            if let Ok(meta) = std::fs::metadata(&target) {
                total_size = total_size.wrapping_add(meta.len() as i64);
                let nanos = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i64)
                    .unwrap_or(0);
                fp = fp.wrapping_mul(31).wrapping_add(nanos);
            }
        }
        Ok((total_size, fp))
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let conv_dir = file.path.parent().unwrap_or(&file.path);
        let mut entry = ProviderRecord {
            session_id: file.source_key.clone(),
            source_key: file.source_key.clone(),
            project_display: file.project_display.clone(),
            ..Default::default()
        };

        // Parse base_state.json for workspace, model, and accumulated LLM metrics.
        let state_path = conv_dir.join("base_state.json");
        if let Ok(raw) = std::fs::read_to_string(&state_path)
            && let Ok(state) = serde_json::from_str::<Value>(&raw)
        {
            if let Some(id) = state["id"].as_str().filter(|s| !s.is_empty()) {
                entry.session_id = Some(id.to_string());
                entry.source_key = Some(id.to_string());
            }
            if let Some(cwd) = state["workspace"]["working_dir"]
                .as_str()
                .or_else(|| state["working_dir"].as_str())
                .filter(|s| !s.is_empty())
            {
                entry.project_display = cwd.to_string();
            }
            if let Some(m) = state["agent"]["llm"]["model"]
                .as_str()
                .or_else(|| state["stats"]["usage_to_metrics"]["agent"]["model_name"].as_str())
                .or_else(|| state["model"].as_str())
                .filter(|s| !s.is_empty())
            {
                entry.model = Some(m.to_string());
            }
            if let Some(metrics_map) = state["stats"]["usage_to_metrics"].as_object() {
                let mut total_cost = 0.0f64;
                let mut any_cost = false;
                for metrics in metrics_map.values() {
                    let usage = &metrics["accumulated_token_usage"];
                    let bucket_model = metrics["model_name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .or_else(|| entry.model.clone())
                        .unwrap_or_else(|| "unknown".to_string());
                    if entry.model.is_none() && bucket_model != "unknown" {
                        entry.model = Some(bucket_model.clone());
                    }
                    if usage.is_object() {
                        let inp = usage["prompt_tokens"].as_u64().unwrap_or(0);
                        let out = usage["completion_tokens"].as_u64().unwrap_or(0);
                        let cr = usage["cache_read_tokens"].as_u64().unwrap_or(0);
                        let writes = usage["cache_write_tokens"].as_u64();
                        let cw = writes.unwrap_or(0);
                        let net_in = if inp >= cr { inp - cr } else { inp };
                        entry.usage.input_tokens += net_in;
                        entry.usage.output_tokens += out;
                        entry.usage.cache_read_tokens += cr;
                        entry.usage.cache_creation_tokens += cw;
                        let st = entry.model_usage.entry(bucket_model.clone()).or_default();
                        st.usage.input_tokens += net_in;
                        st.usage.output_tokens += out;
                        st.usage.cache_read_tokens += cr;
                        entry.cache_write_coverage.observe(writes);
                        st.cache_write_coverage.observe(writes);
                        st.usage.cache_creation_tokens += cw;
                    }
                    if let Some(cost) = metrics["accumulated_cost"]
                        .as_f64()
                        .filter(|c| c.is_finite() && *c > 0.0)
                    {
                        total_cost += cost;
                        any_cost = true;
                        let st = entry.model_usage.entry(bucket_model).or_default();
                        *st.embedded_cost.get_or_insert(0.0) += cost;
                    }
                }
                if any_cost {
                    entry.embedded_cost = Some(total_cost);
                }
            }
        }

        // Parse numbered event JSONs (`events/*.json`).
        let events_dir = conv_dir.join("events");
        if events_dir.is_dir() {
            let mut event_files: Vec<PathBuf> = std::fs::read_dir(&events_dir)?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "json"))
                .collect();
            event_files.sort_by(|a, b| {
                let num = |p: &Path| -> Option<u64> {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| s.rsplit('-').next())
                        .and_then(|s| s.parse::<u64>().ok())
                };
                match (num(a), num(b)) {
                    (Some(na), Some(nb)) => na.cmp(&nb).then_with(|| a.cmp(b)),
                    _ => a.cmp(b),
                }
            });
            let mut seen_files = BTreeSet::new();

            for ep in event_files {
                let Ok(raw) = std::fs::read_to_string(&ep) else {
                    continue;
                };
                let Ok(ev) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                let parsed_ts = ev["timestamp"]
                    .as_str()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc));
                let ts_ms = parsed_ts.map(|d| d.timestamp_millis());
                if let Some(dt) = parsed_ts {
                    if entry.first_timestamp.is_none_or(|p| dt < p) {
                        entry.first_timestamp = Some(dt);
                    }
                    if entry.last_timestamp.is_none_or(|p| dt > p) {
                        entry.last_timestamp = Some(dt);
                    }
                }
                if let Some(tool_name) = ev["tool_name"]
                    .as_str()
                    .or_else(|| ev["action"].as_str())
                    .filter(|s| !s.is_empty() && *s != "message")
                {
                    entry.tool_names.push(tool_name.to_string());
                    if matches!(
                        tool_name,
                        "write" | "edit" | "str_replace_editor" | "file_editor"
                    ) && let Some(fp) = ev["action"]["path"]
                        .as_str()
                        .or_else(|| ev["args"]["path"].as_str())
                        .filter(|s| !s.is_empty())
                        && seen_files.insert(fp.to_string())
                    {
                        entry.file_paths_modified.push(fp.to_string());
                    }
                }
                if ev["thought"].as_array().is_some_and(|arr| !arr.is_empty()) {
                    entry.thinking_block_count += 1;
                }
                let source = ev["source"].as_str().unwrap_or("");
                let role = match source {
                    "user" => Some("user"),
                    "agent" => Some("assistant"),
                    _ => None,
                };
                if let Some(role) = role {
                    let msg_text = ev["message"]
                        .as_str()
                        .or_else(|| ev["args"]["content"].as_str())
                        .map(String::from)
                        .or_else(|| {
                            let content = &ev["llm_message"]["content"];
                            if let Some(s) = content.as_str() {
                                Some(s.to_string())
                            } else {
                                content.as_array().map(|arr| {
                                    arr.iter()
                                        .filter_map(|p| p["text"].as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                            }
                        });
                    if let Some(msg) = msg_text
                        && !msg.trim().is_empty()
                    {
                        entry.message_count += 1;
                        entry.messages.push(MessageForFts {
                            msg_type: role.to_string(),
                            content: msg,
                            timestamp_ms: ts_ms,
                        });
                    }
                }
            }
        }

        if entry.duration_ms == 0
            && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
        {
            entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
        }
        Ok(entry)
    }
}
