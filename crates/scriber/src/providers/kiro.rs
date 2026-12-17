//! AWS Kiro CLI & IDE provider.
//!
//! Reads Kiro CLI JSONL session files (`~/.kiro/sessions/cli/**/*.jsonl`) and
//! Kiro CLI SQLite (`~/Library/Application Support/kiro-cli/data.sqlite3` on
//! macOS, `~/.local/share/kiro-cli/data.sqlite3` on Linux). Override via
//! `SCRIBER_KIRO_DIR`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;

use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};
use crate::parser::stream_records;

pub struct KiroProvider {
    roots: Vec<PathBuf>,
    fingerprints: Mutex<HashMap<PathBuf, (i64, i64)>>,
}

impl KiroProvider {
    pub fn new() -> Result<Self> {
        if let Ok(v) = std::env::var("SCRIBER_KIRO_DIR")
            && !v.trim().is_empty()
        {
            return Ok(Self::at(expand_home(v.trim())?));
        }
        let home = dirs::home_dir().context("could not find home directory")?;
        let mut roots = vec![home.join(".kiro/sessions/cli")];
        if cfg!(target_os = "macos") {
            roots.push(home.join("Library/Application Support/kiro-cli"));
        } else {
            let data = std::env::var("XDG_DATA_HOME")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| expand_home(v.trim()))
                .transpose()?
                .unwrap_or_else(|| home.join(".local/share"));
            roots.push(data.join("kiro-cli"));
        }
        Ok(Self {
            roots,
            fingerprints: Mutex::new(HashMap::new()),
        })
    }

    pub fn at(root: PathBuf) -> Self {
        Self {
            roots: vec![root],
            fingerprints: Mutex::new(HashMap::new()),
        }
    }
}

impl SessionProvider for KiroProvider {
    fn id(&self) -> &'static str {
        "kiro"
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
        self.roots.iter().any(|r| {
            r.is_dir() && (has_jsonl(r) || r.join("data.sqlite3").is_file())
                || r.extension().is_some_and(|e| e == "sqlite3") && r.is_file()
        })
    }

    fn root_dirs(&self) -> Vec<PathBuf> {
        self.roots.clone()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        let mut fp_cache = HashMap::new();
        let mut visited = BTreeSet::new();

        for root in &self.roots {
            if root.is_dir() {
                collect_jsonl(root, &mut visited, &mut files)?;
            }
            let db = if root.extension().is_some_and(|e| e == "sqlite3") {
                root.clone()
            } else {
                root.join("data.sqlite3")
            };
            if db.is_file()
                && let Some(conn) = open_ro(&db)
            {
                let cols = table_columns(&conn, "conversations_v2");
                let conv_id_expr = if cols.contains("conversation_id") {
                    "COALESCE(conversation_id, '')"
                } else {
                    "''"
                };
                let ts_expr = if cols.contains("updated_at") && cols.contains("created_at") {
                    "COALESCE(updated_at, created_at, 0)"
                } else if cols.contains("updated_at") {
                    "COALESCE(updated_at, 0)"
                } else if cols.contains("created_at") {
                    "COALESCE(created_at, 0)"
                } else {
                    "0"
                };
                let sql = format!(
                    "SELECT rowid, COALESCE(key, ''), {conv_id_expr}, COALESCE(LENGTH(value), 0), {ts_expr}
                     FROM conversations_v2 WHERE value IS NOT NULL"
                );
                if let Ok(mut stmt) = conn.prepare(&sql)
                    && let Ok(rows) = stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1).unwrap_or_default(),
                            r.get::<_, String>(2).unwrap_or_default(),
                            r.get::<_, i64>(3).unwrap_or(0),
                            r.get::<_, i64>(4).unwrap_or(0),
                        ))
                    })
                {
                    for row in rows.flatten() {
                        let (rowid, key, conv_id, len, updated) = row;
                        let vpath = db.join(format!("row-{rowid}"));
                        fp_cache.insert(vpath.clone(), (len, updated));
                        let source_key = if !conv_id.is_empty() {
                            conv_id
                        } else {
                            format!("{key}#row-{rowid}")
                        };
                        files.push(DiscoveredFile {
                            path: vpath,
                            project_display: key,
                            parent_session_id: None,
                            archived: false,
                            source_key: Some(source_key),
                        });
                    }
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
        if file
            .path
            .parent()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "sqlite3"))
        {
            if let Ok(guard) = self.fingerprints.lock()
                && let Some(&fp) = guard.get(&file.path)
            {
                return Ok(fp);
            }
            let db = file.path.parent().context("missing Kiro data.sqlite3")?;
            let rowid = parse_kiro_rowid(&file.path).context("missing Kiro rowid")?;
            let conn = open_ro(db).context("opening Kiro data.sqlite3")?;
            let cols = table_columns(&conn, "conversations_v2");
            let ts_expr = if cols.contains("updated_at") && cols.contains("created_at") {
                "COALESCE(updated_at, created_at, 0)"
            } else if cols.contains("updated_at") {
                "COALESCE(updated_at, 0)"
            } else if cols.contains("created_at") {
                "COALESCE(created_at, 0)"
            } else {
                "0"
            };
            let sql = format!(
                "SELECT COALESCE(LENGTH(value), 0), {ts_expr} FROM conversations_v2 WHERE rowid = ?1"
            );
            let fp: (i64, i64) = conn.query_row(&sql, params![rowid], |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, i64>(1).unwrap_or(0),
                ))
            })?;
            return Ok(fp);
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
            .is_some_and(|p| p.extension().is_some_and(|e| e == "sqlite3"))
        {
            parse_sqlite(file)
        } else {
            parse_jsonl(file)
        }
    }
}

fn parse_sqlite(file: &DiscoveredFile) -> Result<ProviderRecord> {
    let db = file.path.parent().context("missing Kiro data.sqlite3")?;
    let rowid = parse_kiro_rowid(&file.path).context("missing Kiro rowid")?;
    let conn = open_ro(db).context("opening Kiro data.sqlite3")?;
    let cols = table_columns(&conn, "conversations_v2");
    let conv_id_expr = if cols.contains("conversation_id") {
        "conversation_id"
    } else {
        "NULL"
    };
    let created_expr = if cols.contains("created_at") {
        "created_at"
    } else {
        "NULL"
    };
    let updated_expr = if cols.contains("updated_at") {
        "updated_at"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT COALESCE(key, ''), {conv_id_expr}, CAST(value AS TEXT), {created_expr}, {updated_expr}
         FROM conversations_v2 WHERE rowid = ?1"
    );
    let (key, col_conv_id, raw, created_at, updated_at): (
        String,
        Option<String>,
        String,
        Option<i64>,
        Option<i64>,
    ) = conn.query_row(&sql, params![rowid], |r| {
        Ok((
            r.get(0).unwrap_or_default(),
            r.get(1).unwrap_or(None),
            r.get(2).unwrap_or_default(),
            r.get(3).unwrap_or(None),
            r.get(4).unwrap_or(None),
        ))
    })?;
    let val: Value = serde_json::from_str(&raw)?;
    let conv_id = val["conversation_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| col_conv_id.filter(|s| !s.is_empty()))
        .or_else(|| file.source_key.clone())
        .or_else(|| Some(format!("{key}#row-{rowid}")));
    let first_ts = created_at.and_then(ts_from_epoch);
    let last_ts = updated_at.and_then(ts_from_epoch).or(first_ts);
    let duration_ms = match (first_ts, last_ts) {
        (Some(f), Some(l)) => l.signed_duration_since(f).num_milliseconds().max(0) as u64,
        _ => 0,
    };
    let mut entry = ProviderRecord {
        session_id: conv_id.clone(),
        source_key: conv_id,
        project_display: if !key.is_empty() {
            key
        } else {
            file.project_display.clone()
        },
        first_timestamp: first_ts,
        last_timestamp: last_ts,
        duration_ms,
        model: val["model_info"]["model_id"]
            .as_str()
            .or_else(|| val["model"].as_str())
            .filter(|s| !s.is_empty())
            .map(String::from),
        ..Default::default()
    };

    if let Some(history) = val["history"].as_array() {
        for turn in history {
            if let Some(u_text) = turn["user"]["content"]["Prompt"]["prompt"]
                .as_str()
                .or_else(|| turn["user"]["content"].as_str())
                .filter(|s| !s.trim().is_empty())
            {
                entry.message_count += 1;
                entry.messages.push(MessageForFts {
                    msg_type: "user".to_string(),
                    content: u_text.to_string(),
                    timestamp_ms: first_ts.map(|d| d.timestamp_millis()),
                });
            }
            if let Some(a_text) = turn["assistant"]["Response"]["content"]
                .as_str()
                .or_else(|| turn["assistant"]["ToolUse"]["content"].as_str())
                .filter(|s| !s.trim().is_empty())
            {
                entry.message_count += 1;
                entry.messages.push(MessageForFts {
                    msg_type: "assistant".to_string(),
                    content: a_text.to_string(),
                    timestamp_ms: last_ts.map(|d| d.timestamp_millis()),
                });
            }
            if let Some(tools) = turn["assistant"]["ToolUse"]["tool_uses"].as_array() {
                for t in tools {
                    if let Some(name) = t["name"].as_str().filter(|s| !s.is_empty()) {
                        entry.tool_names.push(name.to_string());
                    }
                }
            }
        }
    }
    if entry.model_usage.is_empty()
        && let Some(ref m) = entry.model
    {
        entry.model_usage.entry(m.clone()).or_default();
    }
    Ok(entry)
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
    stream_records(&file.path, |record| {
        if let Some(sid) = record["session_id"].as_str().filter(|s| !s.is_empty()) {
            entry.session_id = Some(sid.to_string());
            entry.source_key = Some(sid.to_string());
        }
        if entry.project_display.is_empty()
            && let Some(cwd) = record["cwd"]
                .as_str()
                .or_else(|| record["directory"].as_str())
                .filter(|s| !s.is_empty())
        {
            entry.project_display = cwd.to_string();
        }
        if entry.model.is_none()
            && let Some(m) = record["model"].as_str().filter(|s| !s.is_empty())
        {
            entry.model = Some(m.to_string());
        }
        let parsed_ts = record["timestamp"].as_str().and_then(|s| {
            DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.with_timezone(&Utc))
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
        let role = record["role"].as_str().unwrap_or("");
        if (role == "user" || role == "assistant")
            && let Some(content) = record["content"].as_str().filter(|s| !s.trim().is_empty())
        {
            entry.message_count += 1;
            entry.messages.push(MessageForFts {
                msg_type: role.to_string(),
                content: content.to_string(),
                timestamp_ms: ts_ms,
            });
        }
        if let Some(usage) = record.get("usage") {
            let inp = usage["input_tokens"].as_u64().unwrap_or(0);
            let out = usage["output_tokens"].as_u64().unwrap_or(0);
            let writes = usage["cache_creation_input_tokens"]
                .as_u64()
                .or_else(|| usage["cache_write_tokens"].as_u64());
            let cw = writes.unwrap_or(0);
            let cr = usage["cache_read_input_tokens"]
                .as_u64()
                .or_else(|| usage["cache_read_tokens"].as_u64())
                .unwrap_or(0);
            if inp > 0 || out > 0 || writes.is_some() || cr > 0 {
                entry.usage.input_tokens += inp;
                entry.usage.output_tokens += out;
                entry.usage.cache_creation_tokens += cw;
                entry.usage.cache_read_tokens += cr;
                let mkey = record["model"]
                    .as_str()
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
        if let Some(tools) = record["tool_uses"].as_array() {
            for t in tools {
                if let Some(name) = t["name"].as_str().filter(|s| !s.is_empty()) {
                    entry.tool_names.push(name.to_string());
                    if matches!(
                        name,
                        "fs_write" | "write_file" | "edit_file" | "str_replace" | "apply_patch"
                    ) && let Some(p) = t["input"]["path"]
                        .as_str()
                        .or_else(|| t["input"]["file_path"].as_str())
                        .filter(|s| !s.is_empty())
                        && !entry.file_paths_modified.iter().any(|f| f == p)
                    {
                        entry.file_paths_modified.push(p.to_string());
                    }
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

fn has_jsonl(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            p.extension().is_some_and(|ext| ext == "jsonl") || p.is_dir()
        })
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

fn parse_kiro_rowid(path: &Path) -> Option<i64> {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|s| s.strip_prefix("row-"))
        .and_then(|s| s.parse::<i64>().ok())
}

fn ts_from_epoch(val: i64) -> Option<DateTime<Utc>> {
    if val <= 0 {
        return None;
    }
    if val > 10_000_000_000 {
        DateTime::from_timestamp_millis(val)
    } else {
        DateTime::from_timestamp(val, 0)
    }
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
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    Some(conn)
}
