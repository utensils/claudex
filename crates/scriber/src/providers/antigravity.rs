//! Google Antigravity CLI & IDE provider.
//!
//! Indexes both `~/.gemini/antigravity-cli/` (CLI) and `~/.gemini/antigravity/`
//! (IDE), combining `conversation_summaries.db` metadata (titles, workspace
//! URIs, parent conversation IDs, timestamps) with the per-conversation
//! `brain/<conversation_id>/.system_generated/logs/transcript.jsonl` logs
//! (exact input/cache-read/output tokens, model names, thinking blocks, tool
//! calls, modified files, and message text).
//!
//! Override the root directory with `SCRIBER_ANTIGRAVITY_DIR`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use super::pr::{append_github_pr_links, looks_like_final_pr_text};
use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};
use crate::parser::stream_records;

#[derive(Debug, Clone, Default)]
struct SummaryMeta {
    title: String,
    workspace_path: String,
    parent_id: Option<String>,
    agent_name: String,
    last_modified: Option<DateTime<Utc>>,
}

pub struct AntigravityProvider {
    roots: Vec<PathBuf>,
}

impl AntigravityProvider {
    /// Default roots: `~/.gemini/antigravity-cli` and `~/.gemini/antigravity`
    /// (override via `SCRIBER_ANTIGRAVITY_DIR`).
    pub fn new() -> Result<Self> {
        if let Ok(val) = std::env::var("SCRIBER_ANTIGRAVITY_DIR")
            && !val.trim().is_empty()
        {
            return Ok(Self {
                roots: vec![expand_home(val.trim())?],
            });
        }
        let home = dirs::home_dir().context("could not find home directory")?;
        let gemini = home.join(".gemini");
        Ok(Self {
            roots: vec![gemini.join("antigravity-cli"), gemini.join("antigravity")],
        })
    }

    pub fn at(root: PathBuf) -> Self {
        Self { roots: vec![root] }
    }
}

impl SessionProvider for AntigravityProvider {
    fn id(&self) -> &'static str {
        "antigravity"
    }

    fn root_dir(&self) -> &Path {
        self.roots
            .iter()
            .find(|r| r.exists())
            .or_else(|| self.roots.first())
            .map(PathBuf::as_path)
            .unwrap_or_else(|| Path::new(""))
    }

    fn enabled(&self) -> bool {
        self.roots
            .iter()
            .any(|r| r.join("brain").is_dir() || r.join("conversation_summaries.db").is_file())
    }

    fn root_dirs(&self) -> Vec<PathBuf> {
        self.roots.clone()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        for root in &self.roots {
            let brain = root.join("brain");
            if !brain.is_dir() {
                continue;
            }
            let summaries = load_summaries(&root.join("conversation_summaries.db"));
            let Ok(entries) = std::fs::read_dir(&brain) else {
                continue;
            };
            for entry in entries.flatten() {
                let conv_dir = entry.path();
                if !conv_dir.is_dir() {
                    continue;
                }
                let conv_id = entry.file_name().to_string_lossy().into_owned();
                let transcript = conv_dir.join(".system_generated/logs/transcript.jsonl");
                if !transcript.is_file() {
                    continue;
                }
                let meta = summaries.get(&conv_id);
                let project_display = meta
                    .map(|m| m.workspace_path.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default();
                let parent_session_id = meta.and_then(|m| m.parent_id.clone());
                files.push(DiscoveredFile {
                    path: transcript,
                    project_display,
                    parent_session_id,
                    archived: false,
                    source_key: Some(conv_id),
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let mut entry = ProviderRecord::default();
        let conv_id = file.source_key.clone().or_else(|| {
            file.path
                .ancestors()
                .nth(3)
                .and_then(Path::file_name)
                .map(|s| s.to_string_lossy().into_owned())
        });
        entry.session_id = conv_id.clone();
        entry.source_key = conv_id.clone();
        entry.project_display = file.project_display.clone();
        entry.parent_session_id = file.parent_session_id.clone();

        // Enrich from sibling `conversation_summaries.db` if available (e.g. when
        // invoked via `--session-dir` without enumerate's summary map).
        let mut summary_last_modified = None;
        if let Some(root) = file.path.ancestors().nth(5)
            && let Some(ref cid) = conv_id
        {
            let db_path = root.join("conversation_summaries.db");
            if let Some(meta) = load_one_summary(&db_path, cid) {
                if entry.project_display.is_empty() && !meta.workspace_path.is_empty() {
                    entry.project_display = meta.workspace_path;
                }
                if entry.parent_session_id.is_none() {
                    entry.parent_session_id = meta.parent_id;
                }
                summary_last_modified = meta.last_modified;
                let mut extras = serde_json::Map::new();
                if !meta.title.is_empty() {
                    extras.insert("title".to_string(), json!(meta.title));
                }
                if !meta.agent_name.is_empty() {
                    extras.insert("agent_name".to_string(), json!(meta.agent_name));
                }
                if !extras.is_empty() {
                    entry.extras = Some(Value::Object(extras).to_string());
                }
            }
        }

        let mut seen_files = BTreeSet::new();
        let mut pr_links_seen = BTreeSet::new();

        stream_records(&file.path, |record| {
            let ts_str = record["created_at"].as_str();
            let parsed_ts = ts_str.and_then(|s| {
                DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc))
            });
            let timestamp_ms = parsed_ts.map(|dt| dt.timestamp_millis());
            if let Some(dt) = parsed_ts {
                if entry.first_timestamp.is_none_or(|p| dt < p) {
                    entry.first_timestamp = Some(dt);
                }
                if entry.last_timestamp.is_none_or(|p| dt > p) {
                    entry.last_timestamp = Some(dt);
                }
            }

            let source = record["source"].as_str().unwrap_or("");
            let step_type = record["type"].as_str().unwrap_or("");

            match (source, step_type) {
                ("USER_EXPLICIT", _) | (_, "USER_INPUT") => {
                    entry.message_count += 1;
                    if let Some(content) = record["content"].as_str()
                        && !content.trim().is_empty()
                    {
                        entry.messages.push(MessageForFts {
                            msg_type: "user".to_string(),
                            content: content.to_string(),
                            timestamp_ms,
                        });
                    }
                }
                ("MODEL", _) => {
                    let model = record["model"].as_str().filter(|s| !s.is_empty());
                    if entry.model.is_none()
                        && let Some(m) = model
                    {
                        entry.model = Some(m.to_string());
                    }

                    let input = record["input_tokens"].as_u64().unwrap_or(0);
                    let cache_read = record["cache_read_tokens"].as_u64().unwrap_or(0);
                    let writes = record["cache_creation_tokens"].as_u64();
                    let cache_write = writes.unwrap_or(0);
                    let output = record["output_tokens"].as_u64().unwrap_or(0);
                    // Antigravity reports total prompt input inclusive of cache_read when
                    // input >= cache_read; preserve exclusive input when input < cache_read.
                    let net_input = if input >= cache_read {
                        input - cache_read
                    } else {
                        input
                    };

                    if input > 0 || output > 0 || cache_read > 0 || writes.is_some() {
                        entry.usage.input_tokens += net_input;
                        entry.usage.output_tokens += output;
                        entry.usage.cache_read_tokens += cache_read;
                        entry.usage.cache_creation_tokens += cache_write;

                        let model_key = model.unwrap_or("unknown").to_string();
                        let stats = entry.model_usage.entry(model_key).or_default();
                        stats.usage.input_tokens += net_input;
                        stats.usage.output_tokens += output;
                        stats.usage.cache_read_tokens += cache_read;
                        entry.cache_write_coverage.observe(writes);
                        stats.cache_write_coverage.observe(writes);
                        stats.usage.cache_creation_tokens += cache_write;
                        stats.assistant_message_count += 1;
                    }

                    if record["thinking"]
                        .as_str()
                        .is_some_and(|t| !t.trim().is_empty())
                    {
                        entry.thinking_block_count += 1;
                    }

                    if let Some(calls) = record["tool_calls"].as_array() {
                        for call in calls {
                            if let Some(name) = call["name"].as_str().filter(|n| !n.is_empty()) {
                                entry.tool_names.push(name.to_string());
                                if matches!(
                                    name,
                                    "write_file"
                                        | "edit_file"
                                        | "write_to_file"
                                        | "replace_file_content"
                                        | "multi_replace_file_content"
                                ) && let Some(fp) = call["args"]["Path"]
                                    .as_str()
                                    .or_else(|| call["args"]["TargetFile"].as_str())
                                    .or_else(|| call["args"]["path"].as_str())
                                    .filter(|p| !p.is_empty())
                                    && seen_files.insert(fp.to_string())
                                {
                                    entry.file_paths_modified.push(fp.to_string());
                                }
                            }
                        }
                    }

                    if let Some(content) = record["content"].as_str()
                        && !content.trim().is_empty()
                    {
                        entry.message_count += 1;
                        entry.messages.push(MessageForFts {
                            msg_type: "assistant".to_string(),
                            content: content.to_string(),
                            timestamp_ms,
                        });
                        if looks_like_final_pr_text(content) {
                            append_github_pr_links(&mut entry, &mut pr_links_seen, content, ts_str);
                        }
                    }
                }
                _ => {}
            }
            true
        })?;

        if entry.last_timestamp.is_none() {
            entry.last_timestamp = summary_last_modified;
        }
        if entry.duration_ms == 0
            && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
        {
            entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
        }

        Ok(entry)
    }
}

fn open_ro(db: &Path) -> Option<Connection> {
    if !db.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Some(conn)
}

fn first_workspace_path(workspace_uris_json: &str) -> String {
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(workspace_uris_json) {
        for item in arr {
            if let Some(uri) = item.as_str() {
                let cleaned = crate::project::clean_path_str(uri);
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
    }
    crate::project::clean_path_str(workspace_uris_json)
}

fn load_summaries(db_path: &Path) -> HashMap<String, SummaryMeta> {
    let mut map = HashMap::new();
    let Some(conn) = open_ro(db_path) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT conversation_id, title, workspace_uris, parent_conversation_id,
                agent_name, last_modified_time
         FROM conversation_summaries",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1).unwrap_or_default(),
            r.get::<_, String>(2).unwrap_or_default(),
            r.get::<_, String>(3).unwrap_or_default(),
            r.get::<_, String>(4).unwrap_or_default(),
            r.get::<_, String>(5).unwrap_or_default(),
        ))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (id, title, uris, parent, agent, modified) = row;
        map.insert(
            id,
            SummaryMeta {
                title,
                workspace_path: first_workspace_path(&uris),
                parent_id: (!parent.is_empty()).then_some(parent),
                agent_name: agent,
                last_modified: DateTime::parse_from_rfc3339(&modified)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc)),
            },
        );
    }
    map
}

fn load_one_summary(db_path: &Path, conv_id: &str) -> Option<SummaryMeta> {
    let conn = open_ro(db_path)?;
    conn.query_row(
        "SELECT title, workspace_uris, parent_conversation_id, agent_name, last_modified_time
         FROM conversation_summaries WHERE conversation_id = ?1",
        [conv_id],
        |r| {
            let title: String = r.get(0).unwrap_or_default();
            let uris: String = r.get(1).unwrap_or_default();
            let parent: String = r.get(2).unwrap_or_default();
            let agent: String = r.get(3).unwrap_or_default();
            let modified: String = r.get(4).unwrap_or_default();
            Ok(SummaryMeta {
                title,
                workspace_path: first_workspace_path(&uris),
                parent_id: (!parent.is_empty()).then_some(parent),
                agent_name: agent,
                last_modified: DateTime::parse_from_rfc3339(&modified)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc)),
            })
        },
    )
    .ok()
}
