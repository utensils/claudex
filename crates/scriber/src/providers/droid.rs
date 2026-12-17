//! Factory Droid CLI provider.
//!
//! Indexes per-project JSONL transcripts under `~/.factory/sessions/**/*.jsonl`
//! (override via `SCRIBER_DROID_DIR`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::pr::{append_github_pr_links, looks_like_final_pr_text};
use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};
use crate::parser::stream_records;

pub struct DroidProvider {
    sessions_dir: PathBuf,
}

impl DroidProvider {
    pub fn new() -> Result<Self> {
        let dir = if let Ok(v) = std::env::var("SCRIBER_DROID_DIR")
            && !v.trim().is_empty()
        {
            expand_home(v.trim())?
        } else {
            dirs::home_dir()
                .context("could not find home directory")?
                .join(".factory/sessions")
        };
        Ok(Self::at(dir))
    }

    pub fn at(sessions_dir: PathBuf) -> Self {
        Self { sessions_dir }
    }
}

impl SessionProvider for DroidProvider {
    fn id(&self) -> &'static str {
        "droid"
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
        let mut visited = BTreeSet::new();
        collect_jsonl(&self.sessions_dir, &mut visited, &mut files)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let mut entry = ProviderRecord {
            session_id: file
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned()),
            source_key: file.source_key.clone(),
            project_display: file.project_display.clone(),
            ..Default::default()
        };
        let mut seen_files = BTreeSet::new();
        let mut pr_links_seen = BTreeSet::new();

        stream_records(&file.path, |record| {
            let ts_str = record["timestamp"]
                .as_str()
                .or_else(|| record["createdAt"].as_str());
            let parsed_ts = ts_str.and_then(|s| {
                DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc))
            });
            let ts_ms = parsed_ts.map(|d| d.timestamp_millis());
            if let Some(dt) = parsed_ts {
                if entry.first_timestamp.is_none_or(|p| dt < p) {
                    entry.first_timestamp = Some(dt);
                }
                if entry.last_timestamp.is_none_or(|p| dt > p) {
                    entry.last_timestamp = Some(dt);
                }
            }

            if let Some(sid) = record["sessionId"]
                .as_str()
                .or_else(|| record["id"].as_str())
                .filter(|s| !s.is_empty())
                && record["type"].as_str() == Some("session_start")
            {
                entry.session_id = Some(sid.to_string());
                entry.source_key = Some(sid.to_string());
            }
            if entry.project_display.is_empty()
                && let Some(cwd) = record["cwd"]
                    .as_str()
                    .or_else(|| record["workingDirectory"].as_str())
                    .filter(|s| !s.is_empty())
            {
                entry.project_display = cwd.to_string();
            }

            let msg = if record["message"].is_object() {
                &record["message"]
            } else {
                record
            };
            let role = msg["role"]
                .as_str()
                .or_else(|| record["type"].as_str())
                .unwrap_or("");

            if let Some(m) = msg["model"]
                .as_str()
                .or_else(|| record["model"].as_str())
                .filter(|s| !s.is_empty())
                && entry.model.is_none()
            {
                entry.model = Some(m.to_string());
            }

            let usage = if msg["usage"].is_object() {
                &msg["usage"]
            } else {
                &record["usage"]
            };
            if usage.is_object() {
                let inp = usage["input_tokens"]
                    .as_u64()
                    .or_else(|| usage["inputTokens"].as_u64())
                    .unwrap_or(0);
                let out = usage["output_tokens"]
                    .as_u64()
                    .or_else(|| usage["outputTokens"].as_u64())
                    .unwrap_or(0);
                let writes = usage["cache_creation_input_tokens"]
                    .as_u64()
                    .or_else(|| usage["cacheWriteTokens"].as_u64());
                let cw = writes.unwrap_or(0);
                let cr = usage["cache_read_input_tokens"]
                    .as_u64()
                    .or_else(|| usage["cacheReadTokens"].as_u64())
                    .unwrap_or(0);
                if inp > 0 || out > 0 || writes.is_some() || cr > 0 {
                    entry.usage.input_tokens += inp;
                    entry.usage.output_tokens += out;
                    entry.usage.cache_creation_tokens += cw;
                    entry.usage.cache_read_tokens += cr;
                    let mkey = msg["model"]
                        .as_str()
                        .or_else(|| record["model"].as_str())
                        .or(entry.model.as_deref())
                        .unwrap_or("unknown")
                        .to_string();
                    let st = entry.model_usage.entry(mkey).or_default();
                    st.usage.input_tokens += inp;
                    st.usage.output_tokens += out;
                    entry.cache_write_coverage.observe(writes);
                    st.cache_write_coverage.observe(writes);
                    st.usage.cache_creation_tokens += cw;
                    st.usage.cache_read_tokens += cr;
                    st.assistant_message_count += 1;
                }
            }

            if role == "user" || role == "assistant" {
                entry.message_count += 1;
                let text = extract_text_and_tools(
                    &msg["content"],
                    &mut entry.tool_names,
                    &mut entry.file_paths_modified,
                    &mut seen_files,
                    &mut entry.thinking_block_count,
                );
                if !text.is_empty() {
                    if role == "assistant" && looks_like_final_pr_text(&text) {
                        append_github_pr_links(&mut entry, &mut pr_links_seen, &text, ts_str);
                    }
                    entry.messages.push(MessageForFts {
                        msg_type: role.to_string(),
                        content: text,
                        timestamp_ms: ts_ms,
                    });
                }
            }
            true
        })?;

        // Fallback to sibling `<stem>.settings.json` when per-message usage wasn't in the JSONL.
        if entry.usage.total_tokens() == 0
            && let Some(stem) = file.path.file_stem().and_then(|s| s.to_str())
            && let Some(dir) = file.path.parent()
            && let Ok(raw) = std::fs::read_to_string(dir.join(format!("{stem}.settings.json")))
            && let Ok(settings) = serde_json::from_str::<Value>(&raw)
        {
            if entry.model.is_none()
                && let Some(m) = settings["model"].as_str().filter(|s| !s.is_empty())
            {
                entry.model = Some(m.to_string());
            }
            let tu = &settings["tokenUsage"];
            let inp = tu["inputTokens"].as_u64().unwrap_or(0);
            let out = tu["outputTokens"].as_u64().unwrap_or(0);
            let cr = tu["cacheReadTokens"].as_u64().unwrap_or(0);
            let writes = tu["cacheCreationTokens"].as_u64();
            let cw = writes.unwrap_or(0);
            if inp > 0 || out > 0 || cr > 0 || writes.is_some() {
                // Only the selected settings totals contribute coverage.
                entry.cache_write_coverage = Default::default();
                for stats in entry.model_usage.values_mut() {
                    stats.cache_write_coverage = Default::default();
                }
                entry.usage.input_tokens = inp;
                entry.usage.output_tokens = out;
                entry.usage.cache_read_tokens = cr;
                entry.usage.cache_creation_tokens = cw;
                let mkey = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
                let st = entry.model_usage.entry(mkey).or_default();
                entry.cache_write_coverage.observe(writes);
                st.cache_write_coverage.observe(writes);
                st.usage.add(&entry.usage);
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

fn collect_jsonl(
    dir: &Path,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<DiscoveredFile>,
) -> Result<()> {
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !visited.insert(canon) {
        return Ok(());
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jsonl(&p, visited, out)?;
        } else if p.is_file() && p.extension().is_some_and(|e| e == "jsonl") {
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned());
            out.push(DiscoveredFile {
                path: p,
                project_display: String::new(),
                parent_session_id: None,
                archived: false,
                source_key: stem,
            });
        }
    }
    Ok(())
}

fn extract_text_and_tools(
    content: &Value,
    tools: &mut Vec<String>,
    files: &mut Vec<String>,
    seen_files: &mut BTreeSet<String>,
    thinking: &mut u64,
) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    let Some(arr) = content.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in arr {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(t) = block["text"].as_str()
                    && !t.trim().is_empty()
                {
                    parts.push(t.to_string());
                }
            }
            Some("thinking") => *thinking += 1,
            Some("tool_use") => {
                if let Some(name) = block["name"].as_str().filter(|s| !s.is_empty()) {
                    tools.push(name.to_string());
                    if matches!(
                        name,
                        "Edit" | "Write" | "Create" | "MultiEdit" | "edit" | "write"
                    ) && let Some(fp) = block["input"]["file_path"]
                        .as_str()
                        .or_else(|| block["input"]["path"].as_str())
                        .filter(|s| !s.is_empty())
                        && seen_files.insert(fp.to_string())
                    {
                        files.push(fp.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}
