//! Block Goose coding agent provider.
//!
//! Supports both modern SQLite (`~/.local/share/goose/sessions/sessions.db`)
//! and legacy JSONL (`~/.local/share/goose/sessions/*.jsonl`) transcripts.
//! Honors `$GOOSE_PATH_ROOT` when set.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};
use crate::parser::stream_records;

pub struct GooseProvider {
    sessions_dir: PathBuf,
    db_fingerprints: Mutex<HashMap<PathBuf, (i64, i64)>>,
}

impl GooseProvider {
    pub fn new() -> Result<Self> {
        let base = if let Ok(root) = std::env::var("GOOSE_PATH_ROOT")
            && !root.trim().is_empty()
        {
            expand_home(root.trim())?
        } else {
            let data = std::env::var("XDG_DATA_HOME")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| expand_home(v.trim()))
                .transpose()?
                .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share"));
            data.join("goose")
        };
        Ok(Self::at(base.join("sessions")))
    }

    pub fn at(sessions_dir: PathBuf) -> Self {
        Self {
            sessions_dir,
            db_fingerprints: Mutex::new(HashMap::new()),
        }
    }

    fn db_path(&self) -> PathBuf {
        if self.sessions_dir.extension().is_some_and(|e| e == "db") {
            self.sessions_dir.clone()
        } else {
            self.sessions_dir.join("sessions.db")
        }
    }
}

impl SessionProvider for GooseProvider {
    fn id(&self) -> &'static str {
        "goose"
    }

    fn root_dir(&self) -> &Path {
        &self.sessions_dir
    }

    fn enabled(&self) -> bool {
        self.sessions_dir.is_dir() || self.db_path().is_file()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        let mut fp_cache = HashMap::new();

        // 1. Modern SQLite store (`sessions.db`)
        let db = self.db_path();
        if db.is_file()
            && let Some(conn) = open_ro(&db)
        {
            let cols = table_columns(&conn, "sessions");
            let msg_counts = load_message_counts(&conn);
            let cwd_expr = if cols.contains("working_dir") {
                "COALESCE(working_dir, '')"
            } else {
                "''"
            };
            let upd_expr = if cols.contains("updated_at") && cols.contains("created_at") {
                "CAST(COALESCE(updated_at, created_at, '') AS TEXT)"
            } else if cols.contains("updated_at") {
                "CAST(COALESCE(updated_at, '') AS TEXT)"
            } else if cols.contains("created_at") {
                "CAST(COALESCE(created_at, '') AS TEXT)"
            } else {
                "''"
            };
            let tok_expr = if cols.contains("total_tokens") {
                "COALESCE(total_tokens, 0)"
            } else {
                "0"
            };
            let sql = format!("SELECT id, {cwd_expr}, {upd_expr}, {tok_expr} FROM sessions");
            if let Ok(mut stmt) = conn.prepare(&sql)
                && let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1).unwrap_or_default(),
                        r.get::<_, String>(2).unwrap_or_default(),
                        r.get::<_, i64>(3).unwrap_or(0),
                    ))
                })
            {
                for row in rows.flatten() {
                    let (id, cwd, updated, tokens) = row;
                    let mcount = msg_counts.get(&id).copied().unwrap_or(0);
                    let vpath = db.join(&id);
                    let ts_ms = parse_ts(&updated)
                        .map(|d| d.timestamp_millis())
                        .unwrap_or(0);
                    fp_cache.insert(vpath.clone(), (tokens.wrapping_add(mcount), ts_ms ^ mcount));
                    files.push(DiscoveredFile {
                        path: vpath,
                        project_display: cwd,
                        parent_session_id: None,
                        archived: false,
                        source_key: Some(id),
                    });
                }
            }
        }

        // 2. Legacy JSONL files (`*.jsonl`)
        if self.sessions_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&self.sessions_dir)
        {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().is_some_and(|e| e == "jsonl") {
                    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned());
                    files.push(DiscoveredFile {
                        path: p,
                        project_display: String::new(),
                        parent_session_id: None,
                        archived: false,
                        source_key: stem,
                    });
                }
            }
        }

        if let Ok(mut guard) = self.db_fingerprints.lock() {
            *guard = fp_cache;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        if file
            .path
            .parent()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "db"))
        {
            if let Ok(guard) = self.db_fingerprints.lock()
                && let Some(&fp) = guard.get(&file.path)
            {
                return Ok(fp);
            }
            let db = file.path.parent().context("missing Goose sessions.db")?;
            let id = file
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .context("missing Goose session id")?;
            let conn = open_ro(db).context("opening Goose sessions.db")?;
            let (tokens, updated): (i64, String) = conn.query_row(
                "SELECT COALESCE(total_tokens, 0), CAST(COALESCE(updated_at, created_at, '') AS TEXT)
                 FROM sessions WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0).unwrap_or(0),
                        r.get::<_, String>(1).unwrap_or_default(),
                    ))
                },
            )?;
            let mcount: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let ts_ms = parse_ts(&updated)
                .map(|d| d.timestamp_millis())
                .unwrap_or(0);
            return Ok((tokens.wrapping_add(mcount), ts_ms ^ mcount));
        }
        let meta = std::fs::metadata(&file.path)?;
        let mtime = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        Ok((meta.len() as i64, mtime))
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        if file
            .path
            .parent()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "db"))
        {
            parse_sqlite(file)
        } else {
            parse_jsonl(file)
        }
    }
}

fn parse_jsonl(file: &DiscoveredFile) -> Result<ProviderRecord> {
    let mut entry = ProviderRecord {
        session_id: file
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned()),
        source_key: file.source_key.clone(),
        project_display: file.project_display.clone(),
        ..Default::default()
    };

    let mut description = String::new();
    let mut header_input_tokens: u64 = 0;
    let mut header_output_tokens: u64 = 0;
    let mut header_total_tokens: u64 = 0;

    stream_records(&file.path, |record| {
        if record["role"].is_null()
            && (record["working_dir"].is_string()
                || record["description"].is_string()
                || record["total_tokens"].is_u64()
                || record["input_tokens"].is_u64()
                || record["output_tokens"].is_u64()
                || record["model_config"].is_object())
        {
            if let Some(cwd) = record["working_dir"].as_str().filter(|s| !s.is_empty()) {
                entry.project_display = cwd.to_string();
            }
            if let Some(desc) = record["description"].as_str().filter(|s| !s.is_empty()) {
                description = desc.to_string();
            }
            if let Some(tok) = record["input_tokens"].as_u64() {
                header_input_tokens = tok;
            }
            if let Some(tok) = record["output_tokens"].as_u64() {
                header_output_tokens = tok;
            }
            if let Some(tok) = record["total_tokens"].as_u64() {
                header_total_tokens = tok;
            }
            if let Some(m) = record["model_config"]["model_name"]
                .as_str()
                .or_else(|| record["model"].as_str())
                .filter(|s| !s.is_empty())
            {
                entry.model = Some(m.to_string());
            }
            return true;
        }

        let role = record["role"].as_str().unwrap_or("");
        if role != "user" && role != "assistant" {
            return true;
        }
        let dt = record["created"].as_i64().and_then(|secs| {
            if secs > 10_000_000_000 {
                DateTime::from_timestamp_millis(secs)
            } else {
                DateTime::from_timestamp(secs, 0)
            }
        });
        let ts_ms = dt.map(|d| d.timestamp_millis());
        if let Some(ts) = dt {
            if entry.first_timestamp.is_none_or(|p| ts < p) {
                entry.first_timestamp = Some(ts);
            }
            if entry.last_timestamp.is_none_or(|p| ts > p) {
                entry.last_timestamp = Some(ts);
            }
        }

        let text = extract_goose_content(&record["content"], &mut entry.tool_names);
        entry.message_count += 1;
        if !text.is_empty() {
            entry.messages.push(MessageForFts {
                msg_type: role.to_string(),
                content: text,
                timestamp_ms: ts_ms,
            });
        }
        true
    })?;

    if (header_input_tokens > 0 || header_output_tokens > 0 || header_total_tokens > 0)
        && entry.usage.total_tokens() == 0
    {
        if header_input_tokens > 0 || header_output_tokens > 0 {
            entry.usage.input_tokens = header_input_tokens;
            entry.usage.output_tokens = header_output_tokens;
        } else {
            entry.usage.input_tokens = header_total_tokens;
        }
        let model_key = entry.model.clone().unwrap_or_else(|| "unknown".to_string());
        let st = entry.model_usage.entry(model_key).or_default();
        st.usage.input_tokens += entry.usage.input_tokens;
        st.usage.output_tokens += entry.usage.output_tokens;
    }
    if !description.is_empty() {
        entry.extras = Some(json!({ "description": description }).to_string());
    }
    if entry.duration_ms == 0
        && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
    {
        entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
    }
    Ok(entry)
}

fn parse_sqlite(file: &DiscoveredFile) -> Result<ProviderRecord> {
    let db = file.path.parent().context("missing Goose sessions.db")?;
    let id = file
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .context("missing Goose session id")?;
    let conn = open_ro(db).context("opening Goose sessions.db")?;

    let cols = table_columns(&conn, "sessions");
    let col_or = |name: &str, default: &str| -> String {
        if cols.contains(name) {
            format!("COALESCE({name}, {default})")
        } else {
            default.to_string()
        }
    };
    let input_col = if cols.contains("input_tokens") {
        "COALESCE(input_tokens, 0)"
    } else if cols.contains("accumulated_input_tokens") {
        "COALESCE(accumulated_input_tokens, 0)"
    } else {
        "0"
    };
    let output_col = if cols.contains("output_tokens") {
        "COALESCE(output_tokens, 0)"
    } else if cols.contains("accumulated_output_tokens") {
        "COALESCE(accumulated_output_tokens, 0)"
    } else {
        "0"
    };
    let total_col = if cols.contains("total_tokens") {
        "COALESCE(total_tokens, 0)"
    } else if cols.contains("accumulated_total_tokens") {
        "COALESCE(accumulated_total_tokens, 0)"
    } else {
        "0"
    };
    let model_col = if cols.contains("model_config_json") {
        "model_config_json"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT {}, {}, CAST({} AS TEXT), CAST({} AS TEXT), {input_col}, {output_col}, {total_col}, {model_col}
         FROM sessions WHERE id = ?1",
        col_or("working_dir", "''"),
        col_or("description", "''"),
        col_or("created_at", "''"),
        col_or("updated_at", "''"),
    );
    let (cwd, desc, created, updated, input_tok, output_tok, total_tok, model): (
        String,
        String,
        String,
        String,
        i64,
        i64,
        i64,
        Option<String>,
    ) = conn.query_row(&sql, params![id], |r| {
        Ok((
            r.get(0).unwrap_or_default(),
            r.get(1).unwrap_or_default(),
            r.get(2).unwrap_or_default(),
            r.get(3).unwrap_or_default(),
            r.get(4).unwrap_or(0),
            r.get(5).unwrap_or(0),
            r.get(6).unwrap_or(0),
            r.get(7).ok().flatten(),
        ))
    })?;

    let parsed_model = model.and_then(|m| {
        serde_json::from_str::<Value>(&m)
            .ok()
            .and_then(|v| v["model_name"].as_str().map(String::from))
            .or(Some(m))
    });

    let mut entry = ProviderRecord {
        session_id: Some(id.to_string()),
        source_key: Some(id.to_string()),
        project_display: cwd,
        first_timestamp: parse_ts(&created),
        last_timestamp: parse_ts(&updated),
        model: parsed_model.clone(),
        ..Default::default()
    };

    let inp = if input_tok > 0 {
        input_tok as u64
    } else if output_tok == 0 && total_tok > 0 {
        total_tok as u64
    } else {
        0
    };
    let out = output_tok.max(0) as u64;
    if inp > 0 || out > 0 {
        entry.usage.input_tokens = inp;
        entry.usage.output_tokens = out;
        let mkey = parsed_model.unwrap_or_else(|| "unknown".to_string());
        let st = entry.model_usage.entry(mkey).or_default();
        st.usage.input_tokens = inp;
        st.usage.output_tokens = out;
    }

    if let Ok(mut stmt) = conn.prepare(
        "SELECT role, content_json, created_timestamp
         FROM messages WHERE session_id = ?1 ORDER BY id ASC",
    ) && let Ok(rows) = stmt.query_map(params![id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1).unwrap_or_default(),
            r.get::<_, i64>(2).ok(),
        ))
    }) {
        for row in rows.flatten() {
            let (role, content_json, ts) = row;
            let ts_ms = ts.map(|v| if v > 10_000_000_000 { v } else { v * 1000 });
            let content_val: Value =
                serde_json::from_str(&content_json).unwrap_or(Value::String(content_json));
            let text = extract_goose_content(&content_val, &mut entry.tool_names);
            if role == "user" || role == "assistant" {
                entry.message_count += 1;
                if !text.is_empty() {
                    entry.messages.push(MessageForFts {
                        msg_type: role,
                        content: text,
                        timestamp_ms: ts_ms,
                    });
                }
            }
        }
    }

    if !desc.is_empty() {
        entry.extras = Some(json!({ "description": desc }).to_string());
    }
    if entry.duration_ms == 0
        && let (Some(first), Some(last)) = (entry.first_timestamp, entry.last_timestamp)
    {
        entry.duration_ms = last.signed_duration_since(first).num_milliseconds().max(0) as u64;
    }
    Ok(entry)
}

fn extract_goose_content(val: &Value, tool_names: &mut Vec<String>) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    let Some(arr) = val.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        match item["type"].as_str() {
            Some("text") => {
                if let Some(t) = item["text"].as_str()
                    && !t.trim().is_empty()
                {
                    parts.push(t.to_string());
                }
            }
            Some("toolRequest") => {
                if let Some(name) = item["toolCall"]["value"]["name"]
                    .as_str()
                    .or_else(|| item["name"].as_str())
                    .filter(|s| !s.is_empty())
                {
                    tool_names.push(name.to_string());
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}

fn parse_ts(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(epoch) = trimmed.parse::<i64>() {
        if epoch > 10_000_000_000 {
            return DateTime::from_timestamp_millis(epoch);
        } else if epoch > 0 {
            return DateTime::from_timestamp(epoch, 0);
        }
    }
    let cleaned = trimmed.strip_suffix(" UTC").unwrap_or(trimmed);
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(cleaned, fmt) {
            return Some(naive.and_utc());
        }
    }
    None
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

fn load_message_counts(conn: &Connection) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT session_id, COUNT(*) FROM messages GROUP BY session_id")
        && let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
    {
        for (sid, cnt) in rows.flatten() {
            map.insert(sid, cnt);
        }
    }
    map
}

fn open_ro(db: &Path) -> Option<Connection> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Some(conn)
}
