//! Mistral Vibe CLI provider.
//!
//! Indexes per-session directories under `$VIBE_HOME/logs/session/` (default
//! `~/.vibe/logs/session/`) containing `meta.json` and `messages.jsonl`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};
use crate::parser::stream_records;

pub struct VibeProvider {
    sessions_dir: PathBuf,
}

impl VibeProvider {
    pub fn new() -> Result<Self> {
        let base = if let Ok(v) = std::env::var("VIBE_HOME")
            && !v.trim().is_empty()
        {
            expand_home(v.trim())?
        } else {
            dirs::home_dir()
                .context("could not find home directory")?
                .join(".vibe")
        };
        Ok(Self::at(base.join("logs/session")))
    }

    pub fn at(sessions_dir: PathBuf) -> Self {
        Self { sessions_dir }
    }
}

impl SessionProvider for VibeProvider {
    fn id(&self) -> &'static str {
        "vibe"
    }

    fn root_dir(&self) -> &Path {
        &self.sessions_dir
    }

    fn enabled(&self) -> bool {
        self.sessions_dir.is_dir()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        if !self.sessions_dir.is_dir() {
            return Ok(files);
        }
        for entry in std::fs::read_dir(&self.sessions_dir)?.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let messages = dir.join("messages.jsonl");
            if messages.is_file() {
                let id = entry.file_name().to_string_lossy().into_owned();
                files.push(DiscoveredFile {
                    path: messages,
                    project_display: String::new(),
                    parent_session_id: None,
                    archived: false,
                    source_key: Some(id),
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        let mut size = 0i64;
        let mut fp = 0i64;
        let mut paths = vec![file.path.clone()];
        if let Some(dir) = file.path.parent() {
            paths.push(dir.join("meta.json"));
        }
        for path in paths {
            if let Ok(meta) = std::fs::metadata(&path) {
                size = size.wrapping_add(meta.len() as i64);
                let nanos = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i64)
                    .unwrap_or(0);
                fp = fp.wrapping_mul(31).wrapping_add(nanos);
            }
        }
        Ok((size, fp))
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let mut entry = ProviderRecord {
            session_id: file.source_key.clone(),
            source_key: file.source_key.clone(),
            project_display: file.project_display.clone(),
            ..Default::default()
        };

        if let Some(dir) = file.path.parent()
            && let Ok(raw_meta) = std::fs::read_to_string(dir.join("meta.json"))
            && let Ok(meta) = serde_json::from_str::<Value>(&raw_meta)
        {
            if let Some(id) = meta["session_id"].as_str().filter(|s| !s.is_empty()) {
                entry.session_id = Some(id.to_string());
                entry.source_key = Some(id.to_string());
            }
            if let Some(cwd) = meta["environment"]["working_directory"]
                .as_str()
                .or_else(|| meta["cwd"].as_str())
                .filter(|s| !s.is_empty())
            {
                entry.project_display = cwd.to_string();
            }
            if let Some(m) = meta["config"]["active_model"]
                .as_str()
                .or_else(|| meta["model"].as_str())
                .filter(|s| !s.is_empty())
            {
                entry.model = Some(m.to_string());
            }
            if let Some(start) = meta["start_time"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            {
                entry.first_timestamp = Some(start.with_timezone(&Utc));
            }
            if let Some(end) = meta["end_time"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            {
                entry.last_timestamp = Some(end.with_timezone(&Utc));
            }
            let stats = &meta["stats"];
            if stats.is_object() {
                let inp = stats["session_prompt_tokens"]
                    .as_u64()
                    .or_else(|| stats["input_tokens"].as_u64())
                    .unwrap_or(0);
                let out = stats["session_completion_tokens"]
                    .as_u64()
                    .or_else(|| stats["output_tokens"].as_u64())
                    .unwrap_or(0);
                if inp > 0 || out > 0 {
                    entry.usage.input_tokens = inp;
                    entry.usage.output_tokens = out;
                    let mkey = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
                    let st = entry.model_usage.entry(mkey).or_default();
                    st.usage.input_tokens = inp;
                    st.usage.output_tokens = out;
                }
                if let Some(cost) = stats["session_cost"]
                    .as_f64()
                    .filter(|c| c.is_finite() && *c > 0.0)
                {
                    entry.embedded_cost = Some(cost);
                    let mkey = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
                    entry.model_usage.entry(mkey).or_default().embedded_cost = Some(cost);
                }
            }
        }

        stream_records(&file.path, |record| {
            let role = record["role"].as_str().unwrap_or("");
            if role != "user" && role != "assistant" {
                return true;
            }
            let parsed_ts = record["timestamp"]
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
            entry.message_count += 1;
            if let Some(content) = record["content"].as_str().filter(|s| !s.trim().is_empty()) {
                entry.messages.push(MessageForFts {
                    msg_type: role.to_string(),
                    content: content.to_string(),
                    timestamp_ms: ts_ms,
                });
            }
            if let Some(calls) = record["tool_calls"].as_array() {
                for c in calls {
                    if let Some(name) = c["function"]["name"]
                        .as_str()
                        .or_else(|| c["name"].as_str())
                        .filter(|s| !s.is_empty())
                    {
                        entry.tool_names.push(name.to_string());
                    }
                }
            }
            true
        })?;

        if entry.duration_ms == 0
            && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
        {
            entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
        }
        Ok(entry)
    }
}
