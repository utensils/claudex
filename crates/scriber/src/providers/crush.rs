//! Charmbracelet Crush coding agent provider.
//!
//! Reads Crush's SQLite store (`~/.local/share/crush/crush.db`, or per-project
//! `.crush/crush.db` via `--session-dir crush=...`) strictly read-only with
//! per-session incremental fingerprinting.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::DateTime;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};

pub struct CrushProvider {
    base_dir: PathBuf,
    fingerprints: Mutex<HashMap<PathBuf, (i64, i64)>>,
}

impl CrushProvider {
    pub fn new() -> Result<Self> {
        let data = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| expand_home(v.trim()))
            .transpose()?
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"));
        Ok(Self::at(data.join("crush")))
    }

    pub fn at(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            fingerprints: Mutex::new(HashMap::new()),
        }
    }

    fn db_path(&self) -> PathBuf {
        if self.base_dir.extension().is_some_and(|e| e == "db") {
            self.base_dir.clone()
        } else {
            self.base_dir.join("crush.db")
        }
    }
}

impl SessionProvider for CrushProvider {
    fn id(&self) -> &'static str {
        "crush"
    }

    fn root_dir(&self) -> &Path {
        &self.base_dir
    }

    fn enabled(&self) -> bool {
        self.db_path().is_file()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        let mut fp_cache = HashMap::new();
        let db = self.db_path();
        let project_from_db = project_from_crush_db(&db);
        if let Some(conn) = open_ro(&db)
            && let Ok(mut stmt) = conn.prepare(
                "SELECT id, parent_session_id,
                        COALESCE(message_count, 0) + COALESCE(prompt_tokens, 0) + COALESCE(completion_tokens, 0),
                        COALESCE(updated_at, 0)
                 FROM sessions",
            )
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1).unwrap_or(None),
                    r.get::<_, i64>(2).unwrap_or(0),
                    r.get::<_, i64>(3).unwrap_or(0),
                ))
            })
        {
            for row in rows.flatten() {
                let (id, parent_id, sig, updated) = row;
                let vpath = db.join(&id);
                fp_cache.insert(vpath.clone(), (sig, updated));
                files.push(DiscoveredFile {
                    path: vpath,
                    project_display: project_from_db.clone(),
                    parent_session_id: parent_id.filter(|p| !p.is_empty()),
                    archived: false,
                    source_key: Some(id),
                });
            }
        }
        if let Ok(mut guard) = self.fingerprints.lock() {
            *guard = fp_cache;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        if let Ok(guard) = self.fingerprints.lock()
            && let Some(&fp) = guard.get(&file.path)
        {
            return Ok(fp);
        }
        let db = file.path.parent().context("missing Crush crush.db")?;
        let id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Crush session id")?;
        let conn = open_ro(db).context("opening Crush crush.db")?;
        let fp = conn.query_row(
            "SELECT COALESCE(message_count, 0) + COALESCE(prompt_tokens, 0) + COALESCE(completion_tokens, 0),
                    COALESCE(updated_at, 0)
             FROM sessions WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, i64>(1).unwrap_or(0),
                ))
            },
        )?;
        Ok(fp)
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let db = file.path.parent().context("missing Crush crush.db")?;
        let id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Crush session id")?;
        let conn = open_ro(db).context("opening Crush crush.db")?;

        let (title, parent_id, prompt_tok, completion_tok, cost, created_at, updated_at): (
            String,
            Option<String>,
            i64,
            i64,
            f64,
            i64,
            i64,
        ) = conn.query_row(
            "SELECT COALESCE(title, ''), parent_session_id,
                    COALESCE(prompt_tokens, 0), COALESCE(completion_tokens, 0),
                    COALESCE(cost, 0.0), COALESCE(created_at, 0), COALESCE(updated_at, 0)
             FROM sessions WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )?;

        let mut entry = ProviderRecord {
            session_id: Some(id.to_string()),
            source_key: Some(id.to_string()),
            project_display: if !file.project_display.is_empty() {
                file.project_display.clone()
            } else {
                project_from_crush_db(db)
            },
            parent_session_id: parent_id.filter(|p| !p.is_empty()),
            first_timestamp: ts_from_epoch(created_at),
            last_timestamp: ts_from_epoch(updated_at),
            ..Default::default()
        };

        if let Ok(mut stmt) = conn.prepare(
            "SELECT role, parts, model, created_at FROM messages WHERE session_id = ?1 ORDER BY created_at ASC",
        ) && let Ok(rows) = stmt.query_map(params![id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1).unwrap_or_default(),
                r.get::<_, Option<String>>(2).unwrap_or(None),
                r.get::<_, i64>(3).unwrap_or(0),
            ))
        }) {
            for row in rows.flatten() {
                let (role, parts_json, model, ts) = row;
                if entry.model.is_none()
                    && let Some(m) = model.filter(|s| !s.is_empty())
                {
                    entry.model = Some(m);
                }
                if role != "user" && role != "assistant" {
                    continue;
                }
                entry.message_count += 1;
                let mut texts = Vec::new();
                if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&parts_json) {
                    for part in arr {
                        match part["type"].as_str() {
                            Some("text") => {
                                if let Some(t) = part["data"]["text"]
                                    .as_str()
                                    .or_else(|| part["text"].as_str())
                                    .filter(|s| !s.trim().is_empty())
                                {
                                    texts.push(t.to_string());
                                }
                            }
                            Some("tool_call") => {
                                if let Some(name) = part["data"]["name"]
                                    .as_str()
                                    .or_else(|| part["name"].as_str())
                                    .filter(|s| !s.is_empty())
                                {
                                    entry.tool_names.push(name.to_string());
                                }
                            }
                            Some("reasoning") => entry.thinking_block_count += 1,
                            _ => {}
                        }
                    }
                }
                if !texts.is_empty() {
                    entry.messages.push(MessageForFts {
                        msg_type: role,
                        content: texts.join("\n"),
                        timestamp_ms: ts_from_epoch(ts).map(|d| d.timestamp_millis()),
                    });
                }
            }
        }

        let inp = prompt_tok.max(0) as u64;
        let out = completion_tok.max(0) as u64;
        let valid_cost = (cost.is_finite() && cost > 0.0).then_some(cost);
        if inp > 0 || out > 0 || valid_cost.is_some() {
            entry.usage.input_tokens = inp;
            entry.usage.output_tokens = out;
            let mkey = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
            let st = entry.model_usage.entry(mkey).or_default();
            st.usage.input_tokens = inp;
            st.usage.output_tokens = out;
            if let Some(c) = valid_cost {
                st.embedded_cost = Some(c);
                entry.embedded_cost = Some(c);
            }
        }
        if !title.is_empty() {
            entry.extras = Some(json!({ "title": title }).to_string());
        }
        if entry.duration_ms == 0
            && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
        {
            entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
        }
        Ok(entry)
    }
}

fn project_from_crush_db(db: &Path) -> String {
    if let Some(crush_dir) = db.parent()
        && crush_dir.file_name().is_some_and(|n| n == ".crush")
        && let Some(repo_dir) = crush_dir.parent()
    {
        return repo_dir.to_string_lossy().into_owned();
    }
    String::new()
}

fn ts_from_epoch(val: i64) -> Option<DateTime<chrono::Utc>> {
    if val <= 0 {
        return None;
    }
    if val > 10_000_000_000 {
        DateTime::from_timestamp_millis(val)
    } else {
        DateTime::from_timestamp(val, 0)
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
