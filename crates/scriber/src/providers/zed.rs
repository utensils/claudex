//! Zed Editor AI Agent threads provider.
//!
//! Reads Zed's `threads/threads.db` SQLite database (`id, summary, updated_at,
//! data_type, data [zstd/json], parent_id, folder_paths, created_at`) strictly
//! read-only with per-thread fingerprinting. Override root via `SCRIBER_ZED_DIR`.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};

/// Upper bound on a single decompressed Zed thread payload (64 MiB) to protect
/// against corrupted or malicious zstd blobs exhausting memory across workers.
const MAX_ZED_THREAD_BYTES: u64 = 64 * 1024 * 1024;

pub struct ZedProvider {
    threads_dir: PathBuf,
    fingerprints: Mutex<HashMap<PathBuf, (i64, i64)>>,
}

impl ZedProvider {
    pub fn new() -> Result<Self> {
        let dir = if let Ok(v) = std::env::var("SCRIBER_ZED_DIR")
            && !v.trim().is_empty()
        {
            expand_home(v.trim())?
        } else if cfg!(target_os = "macos") {
            dirs::home_dir()
                .context("could not find home directory")?
                .join("Library/Application Support/Zed/threads")
        } else {
            dirs::data_local_dir()
                .context("could not find local data directory")?
                .join("zed/threads")
        };
        Ok(Self::at(dir))
    }

    pub fn at(threads_dir: PathBuf) -> Self {
        Self {
            threads_dir,
            fingerprints: Mutex::new(HashMap::new()),
        }
    }

    fn db_path(&self) -> PathBuf {
        if self.threads_dir.extension().is_some_and(|e| e == "db") {
            self.threads_dir.clone()
        } else {
            self.threads_dir.join("threads.db")
        }
    }
}

impl SessionProvider for ZedProvider {
    fn id(&self) -> &'static str {
        "zed"
    }

    fn root_dir(&self) -> &Path {
        &self.threads_dir
    }

    fn enabled(&self) -> bool {
        self.db_path().is_file()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        let mut fp_cache = HashMap::new();
        let db = self.db_path();
        if let Some(conn) = open_ro(&db) {
            let cols = table_columns(&conn, "threads");
            let parent_expr = if cols.contains("parent_id") {
                "parent_id"
            } else {
                "NULL"
            };
            let folder_expr = if cols.contains("folder_paths") {
                "folder_paths"
            } else {
                "NULL"
            };
            let sql = format!(
                "SELECT id, COALESCE(LENGTH(data), 0), COALESCE(updated_at, ''), {parent_expr}, {folder_expr} FROM threads"
            );
            if let Ok(mut stmt) = conn.prepare(&sql)
                && let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1).unwrap_or(0),
                        r.get::<_, String>(2).unwrap_or_default(),
                        r.get::<_, Option<String>>(3).unwrap_or(None),
                        r.get::<_, Option<String>>(4).unwrap_or(None),
                    ))
                })
            {
                for row in rows.flatten() {
                    let (id, len, updated, parent_id, folder_paths) = row;
                    let vpath = db.join(&id);
                    let ts_ms = DateTime::parse_from_rfc3339(&updated)
                        .ok()
                        .map(|d| d.timestamp_millis())
                        .unwrap_or(0);
                    fp_cache.insert(vpath.clone(), (len, ts_ms));
                    let project_display = first_folder_path(folder_paths.as_deref());
                    files.push(DiscoveredFile {
                        path: vpath,
                        project_display,
                        parent_session_id: parent_id.filter(|p| !p.is_empty()),
                        archived: false,
                        source_key: Some(id),
                    });
                }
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
        let db = file.path.parent().context("missing Zed threads.db")?;
        let id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Zed thread id")?;
        let conn = open_ro(db).context("opening Zed threads.db")?;
        let (len, updated): (i64, String) = conn.query_row(
            "SELECT COALESCE(LENGTH(data), 0), COALESCE(updated_at, '') FROM threads WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, String>(1).unwrap_or_default(),
                ))
            },
        )?;
        let ts_ms = DateTime::parse_from_rfc3339(&updated)
            .ok()
            .map(|d| d.timestamp_millis())
            .unwrap_or(0);
        Ok((len, ts_ms))
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let db = file.path.parent().context("missing Zed threads.db")?;
        let id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Zed thread id")?;
        let conn = open_ro(db).context("opening Zed threads.db")?;
        let cols = table_columns(&conn, "threads");
        let parent_expr = if cols.contains("parent_id") {
            "parent_id"
        } else {
            "NULL"
        };
        let folder_expr = if cols.contains("folder_paths") {
            "folder_paths"
        } else {
            "NULL"
        };
        let created_expr = if cols.contains("created_at") {
            "created_at"
        } else {
            "NULL"
        };
        struct ZedThreadRow {
            summary: String,
            updated_at: String,
            data_type: String,
            data: Vec<u8>,
            parent_id: Option<String>,
            folder_paths: Option<String>,
            created_at: Option<String>,
        }
        let sql = format!(
            "SELECT COALESCE(summary, ''), COALESCE(updated_at, ''), COALESCE(data_type, 'json'),
                    CAST(data AS BLOB), {parent_expr}, {folder_expr}, {created_expr}
             FROM threads WHERE id = ?1"
        );
        let ZedThreadRow {
            summary,
            updated_at,
            data_type,
            data,
            parent_id,
            folder_paths,
            created_at,
        } = conn.query_row(&sql, params![id], |r| {
            Ok(ZedThreadRow {
                summary: r.get(0).unwrap_or_default(),
                updated_at: r.get(1).unwrap_or_default(),
                data_type: r.get(2).unwrap_or_default(),
                data: r.get(3).unwrap_or_default(),
                parent_id: r.get(4).unwrap_or(None),
                folder_paths: r.get(5).unwrap_or(None),
                created_at: r.get(6).unwrap_or(None),
            })
        })?;

        let json_bytes = if data_type.eq_ignore_ascii_case("zstd") {
            let decoder = zstd::stream::read::Decoder::new(data.as_slice())?;
            let mut out = Vec::new();
            decoder
                .take(MAX_ZED_THREAD_BYTES + 1)
                .read_to_end(&mut out)?;
            if out.len() as u64 > MAX_ZED_THREAD_BYTES {
                bail!(
                    "Zed thread {id} exceeds maximum decompressed size ({MAX_ZED_THREAD_BYTES} bytes)"
                );
            }
            out
        } else {
            if data.len() as u64 > MAX_ZED_THREAD_BYTES {
                bail!(
                    "Zed thread {id} exceeds maximum payload size ({MAX_ZED_THREAD_BYTES} bytes)"
                );
            }
            data
        };
        let payload: Value = serde_json::from_slice(&json_bytes)?;

        let mut entry = ProviderRecord {
            session_id: Some(id.to_string()),
            source_key: Some(id.to_string()),
            parent_session_id: parent_id.filter(|p| !p.is_empty()),
            project_display: first_folder_path(folder_paths.as_deref()),
            first_timestamp: created_at
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc)),
            last_timestamp: DateTime::parse_from_rfc3339(&updated_at)
                .ok()
                .map(|d| d.with_timezone(&Utc)),
            ..Default::default()
        };

        if let Some(m) = payload["model"]["model"]
            .as_str()
            .or_else(|| payload["model"].as_str())
            .filter(|s| !s.is_empty())
        {
            entry.model = Some(m.to_string());
        }

        // Accumulate cumulative_token_usage or per-request token_usage if present.
        let usage_obj = &payload["cumulative_token_usage"];
        if usage_obj.is_object() {
            let inp = usage_obj["input_tokens"].as_u64().unwrap_or(0);
            let out = usage_obj["output_tokens"].as_u64().unwrap_or(0);
            let cr = usage_obj["cache_read_input_tokens"].as_u64().unwrap_or(0);
            let writes = usage_obj["cache_creation_input_tokens"].as_u64();
            let cw = writes.unwrap_or(0);
            entry.usage.input_tokens += inp;
            entry.usage.output_tokens += out;
            entry.usage.cache_read_tokens += cr;
            entry.usage.cache_creation_tokens += cw;
            let mkey = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
            let st = entry.model_usage.entry(mkey).or_default();
            entry.cache_write_coverage.observe(writes);
            st.cache_write_coverage.observe(writes);
            st.usage.add(&entry.usage);
        }

        if let Some(messages) = payload["messages"].as_array() {
            let fallback_ts = entry.last_timestamp.map(|d| d.timestamp_millis());
            for msg in messages {
                let (role, body) = if let Some(u) = msg.get("User") {
                    ("user", u)
                } else if let Some(a) = msg.get("Agent") {
                    ("assistant", a)
                } else if let Some(r) = msg["role"].as_str() {
                    (if r == "user" { "user" } else { "assistant" }, msg)
                } else {
                    continue;
                };
                entry.message_count += 1;
                let mut texts = Vec::new();
                if let Some(arr) = body["content"].as_array() {
                    for item in arr {
                        if let Some(t) = item["Text"].as_str().or_else(|| item["text"].as_str())
                            && !t.trim().is_empty()
                        {
                            texts.push(t.to_string());
                        } else if let Some(tu) = item.get("ToolUse") {
                            if let Some(name) = tu["name"].as_str().filter(|s| !s.is_empty()) {
                                entry.tool_names.push(name.to_string());
                            }
                        } else if item.get("Thinking").is_some() {
                            entry.thinking_block_count += 1;
                        }
                    }
                } else if let Some(t) = body["content"].as_str().filter(|s| !s.trim().is_empty()) {
                    texts.push(t.to_string());
                }
                if !texts.is_empty() {
                    entry.messages.push(MessageForFts {
                        msg_type: role.to_string(),
                        content: texts.join("\n"),
                        timestamp_ms: fallback_ts,
                    });
                }
            }
        }

        if !summary.is_empty() {
            entry.extras = Some(json!({ "title": summary }).to_string());
        }
        if entry.duration_ms == 0
            && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
        {
            entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
        }
        Ok(entry)
    }
}

fn first_folder_path(raw: Option<&str>) -> String {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return String::new();
    };
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) {
        for v in arr {
            if let Some(s) = v.as_str() {
                let c = crate::project::clean_path_str(s);
                if !c.is_empty() {
                    return c;
                }
            }
        }
    }
    raw.lines()
        .map(crate::project::clean_path_str)
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn table_columns(conn: &Connection, table: &str) -> HashSet<String> {
    let mut cols = HashSet::new();
    if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})"))
        && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1))
    {
        for col in rows.flatten() {
            cols.insert(col);
        }
    }
    cols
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
