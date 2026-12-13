//! Cursor AI editor provider.
//!
//! Reads Cursor's global SQLite store (`Cursor/User/globalStorage/state.vscdb`,
//! table `cursorDiskKV`: `composerData:<id>` + `bubbleId:<composerId>:<bubbleId>`)
//! strictly read-only with per-composer incremental fingerprinting so editing
//! one chat never invalidates the other composers. Also discovers workspace
//! mappings from `workspaceStorage/*/workspace.json` + `state.vscdb`.
//!
//! Override the Cursor `User` directory with `SCRIBER_CURSOR_DIR`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use super::pr::{append_github_pr_links, looks_like_final_pr_text};
use super::{DiscoveredFile, MessageForFts, ProviderRecord, SessionProvider, expand_home};

pub struct CursorProvider {
    user_dirs: Vec<PathBuf>,
    /// Per-composer `(value_len, last_updated_ms)` cached during `enumerate()`
    /// so `source_fingerprint()` is O(1) and avoids whole-DB invalidation.
    fingerprints: Mutex<HashMap<PathBuf, (i64, i64)>>,
}

impl CursorProvider {
    pub fn new() -> Result<Self> {
        let user_dirs = if let Ok(v) = std::env::var("SCRIBER_CURSOR_DIR")
            && !v.trim().is_empty()
        {
            vec![expand_home(v.trim())?]
        } else {
            let config = dirs::config_dir().context("could not find config directory")?;
            vec![config.join("Cursor").join("User")]
        };
        Ok(Self {
            user_dirs,
            fingerprints: Mutex::new(HashMap::new()),
        })
    }

    pub fn at(user_dir: PathBuf) -> Self {
        Self {
            user_dirs: vec![user_dir],
            fingerprints: Mutex::new(HashMap::new()),
        }
    }
}

impl SessionProvider for CursorProvider {
    fn id(&self) -> &'static str {
        "cursor"
    }

    fn root_dir(&self) -> &Path {
        self.user_dirs
            .iter()
            .find(|d| d.join("globalStorage/state.vscdb").is_file() || d.is_file())
            .or_else(|| self.user_dirs.first())
            .map(PathBuf::as_path)
            .unwrap_or_else(|| Path::new(""))
    }

    fn enabled(&self) -> bool {
        self.user_dirs.iter().any(|d| state_db_path(d).is_file())
    }

    fn root_dirs(&self) -> Vec<PathBuf> {
        self.user_dirs.clone()
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        let mut fp_cache = HashMap::new();

        for user_dir in &self.user_dirs {
            let db_path = state_db_path(user_dir);
            if !db_path.is_file() {
                continue;
            }
            let workspace_map = load_composer_workspaces(user_dir);
            let Some(conn) = open_ro(&db_path) else {
                continue;
            };
            // Precompute per-composer bubble count + summed payload length in a single
            // B-tree range scan so bubble-only updates invalidate fingerprints cleanly.
            let mut bubble_stats: HashMap<String, (i64, i64)> = HashMap::new();
            if let Ok(mut bstmt) = conn.prepare(
                "SELECT substr(key, 10, instr(substr(key, 10), ':') - 1) AS cid,
                        COUNT(*),
                        COALESCE(SUM(LENGTH(value)), 0)
                 FROM cursorDiskKV
                 WHERE key >= 'bubbleId:' AND key < 'bubbleId;' AND value IS NOT NULL
                 GROUP BY cid",
            ) && let Ok(brows) = bstmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0).unwrap_or_default(),
                    r.get::<_, i64>(1).unwrap_or(0),
                    r.get::<_, i64>(2).unwrap_or(0),
                ))
            }) {
                for (cid, cnt, sum_len) in brows.flatten() {
                    if !cid.is_empty() {
                        bubble_stats.insert(cid, (cnt, sum_len));
                    }
                }
            }

            let Ok(mut stmt) = conn.prepare(
                "SELECT key, LENGTH(value),
                        CASE WHEN json_valid(CAST(value AS TEXT))
                             THEN COALESCE(json_extract(CAST(value AS TEXT), '$.lastUpdatedAt'),
                                           json_extract(CAST(value AS TEXT), '$.createdAt'), 0)
                             ELSE 0 END
                 FROM cursorDiskKV
                 WHERE key >= 'composerData:' AND key < 'composerData;' AND value IS NOT NULL",
            ) else {
                continue;
            };
            let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1).unwrap_or(0),
                    r.get::<_, i64>(2).unwrap_or(0),
                ))
            }) else {
                continue;
            };
            for row in rows.flatten() {
                let (key, len, updated_ms) = row;
                let Some(composer_id) = key.strip_prefix("composerData:") else {
                    continue;
                };
                if composer_id.is_empty() {
                    continue;
                }
                let (bcount, blen) = bubble_stats.get(composer_id).copied().unwrap_or((0, 0));
                let virtual_path = db_path.join(composer_id);
                fp_cache.insert(
                    virtual_path.clone(),
                    combine_cursor_fp(len, updated_ms, bcount, blen),
                );
                let project_display = workspace_map.get(composer_id).cloned().unwrap_or_default();
                files.push(DiscoveredFile {
                    path: virtual_path,
                    project_display,
                    parent_session_id: None,
                    archived: false,
                    source_key: Some(composer_id.to_string()),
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
        let db_path = file.path.parent().context("missing Cursor state.vscdb")?;
        let composer_id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Cursor composer id")?;
        let conn = open_ro(db_path).context("opening Cursor state.vscdb")?;
        let key = format!("composerData:{composer_id}");
        let (len, updated_ms): (i64, i64) = conn.query_row(
            "SELECT LENGTH(value),
                    CASE WHEN json_valid(CAST(value AS TEXT))
                         THEN COALESCE(json_extract(CAST(value AS TEXT), '$.lastUpdatedAt'),
                                       json_extract(CAST(value AS TEXT), '$.createdAt'), 0)
                         ELSE 0 END
             FROM cursorDiskKV WHERE key = ?1",
            params![key],
            |r| {
                Ok((
                    r.get::<_, i64>(0).unwrap_or(0),
                    r.get::<_, i64>(1).unwrap_or(0),
                ))
            },
        )?;
        let low = format!("bubbleId:{composer_id}:");
        let high = format!("bubbleId:{composer_id};");
        let (bcount, blen): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(LENGTH(value)), 0)
                 FROM cursorDiskKV WHERE key >= ?1 AND key < ?2 AND value IS NOT NULL",
                params![low, high],
                |r| {
                    Ok((
                        r.get::<_, i64>(0).unwrap_or(0),
                        r.get::<_, i64>(1).unwrap_or(0),
                    ))
                },
            )
            .unwrap_or((0, 0));
        Ok(combine_cursor_fp(len, updated_ms, bcount, blen))
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        let db_path = file.path.parent().context("missing Cursor state.vscdb")?;
        let composer_id = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("missing Cursor composer id")?;
        let conn = open_ro(db_path).context("opening Cursor state.vscdb")?;
        let composer_key = format!("composerData:{composer_id}");
        let composer_raw: String = conn.query_row(
            "SELECT CAST(value AS TEXT) FROM cursorDiskKV WHERE key = ?1",
            params![composer_key],
            |r| r.get(0),
        )?;
        let composer: Value = serde_json::from_str(&composer_raw)?;

        let mut entry = ProviderRecord {
            session_id: Some(composer_id.to_string()),
            source_key: Some(composer_id.to_string()),
            project_display: file.project_display.clone(),
            ..Default::default()
        };

        if let Some(ts) = composer["createdAt"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis)
        {
            entry.first_timestamp = Some(ts);
        }
        if let Some(ts) = composer["lastUpdatedAt"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis)
        {
            entry.last_timestamp = Some(ts);
        }
        if let Some(m) = composer["modelConfig"]["modelName"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            entry.model = Some(m.to_string());
        }

        let mut seen_files = BTreeSet::new();
        if let Some(created) = composer["newlyCreatedFiles"].as_array() {
            for f in created {
                if let Some(uri) = f["uri"]["fsPath"]
                    .as_str()
                    .or_else(|| f["uri"]["path"].as_str())
                    .or_else(|| f.as_str())
                    .filter(|s| !s.is_empty())
                    && seen_files.insert(uri.to_string())
                {
                    entry.file_paths_modified.push(uri.to_string());
                }
            }
        }

        // Load all bubbles for this composer in one B-tree range scan.
        let low = format!("bubbleId:{composer_id}:");
        let high = format!("bubbleId:{composer_id};");
        let mut bubbles: HashMap<String, Value> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT key, CAST(value AS TEXT) FROM cursorDiskKV
                 WHERE key >= ?1 AND key < ?2 AND value IS NOT NULL",
            )?;
            let rows = stmt.query_map(params![low, high], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows.flatten() {
                if let Some(bid) = row.0.rsplit(':').next()
                    && let Ok(val) = serde_json::from_str::<Value>(&row.1)
                {
                    bubbles.insert(bid.to_string(), val);
                }
            }
        }

        // Order bubbles using `fullConversationHeadersOnly` when present.
        let mut ordered_bubbles: Vec<Value> = Vec::with_capacity(bubbles.len());
        if let Some(headers) = composer["fullConversationHeadersOnly"].as_array() {
            for h in headers {
                if let Some(bid) = h["bubbleId"].as_str()
                    && let Some(b) = bubbles.remove(bid)
                {
                    ordered_bubbles.push(b);
                }
            }
        }
        ordered_bubbles.extend(bubbles.into_values());

        let mut pr_links_seen = BTreeSet::new();
        for b in ordered_bubbles {
            let btype = b["type"].as_i64().unwrap_or(0);
            let role = match btype {
                1 => "user",
                2 => "assistant",
                _ => continue,
            };

            let parsed_ts = b["createdAt"]
                .as_i64()
                .and_then(|v| {
                    if v > 10_000_000_000 {
                        DateTime::from_timestamp_millis(v)
                    } else if v > 0 {
                        DateTime::from_timestamp(v, 0)
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    b["createdAt"].as_str().and_then(|s| {
                        DateTime::parse_from_rfc3339(s)
                            .ok()
                            .map(|dt| dt.with_timezone(&Utc))
                    })
                });
            let ts_owned = parsed_ts.map(|d| d.to_rfc3339());
            let ts_str = b["createdAt"].as_str().or(ts_owned.as_deref());
            let ts_ms = parsed_ts.map(|dt| dt.timestamp_millis());
            if let Some(dt) = parsed_ts {
                if entry.first_timestamp.is_none_or(|p| dt < p) {
                    entry.first_timestamp = Some(dt);
                }
                if entry.last_timestamp.is_none_or(|p| dt > p) {
                    entry.last_timestamp = Some(dt);
                }
            }

            if entry.project_display.is_empty()
                && let Some(folders) = b["context"]["folderSelections"].as_array()
                && let Some(path) = folders.iter().find_map(|f| {
                    f["relativePath"]
                        .as_str()
                        .or_else(|| f["uri"]["fsPath"].as_str())
                        .or_else(|| f["uri"]["path"].as_str())
                        .filter(|p| p.starts_with('/'))
                })
            {
                entry.project_display = path.to_string();
            }

            let bubble_model = b["modelInfo"]["modelName"]
                .as_str()
                .filter(|s| !s.is_empty());
            if entry.model.is_none()
                && let Some(m) = bubble_model
            {
                entry.model = Some(m.to_string());
            }
            let effective_model = bubble_model.or(entry.model.as_deref());

            if role == "assistant" {
                let inp = b["tokenCount"]["inputTokens"].as_u64().unwrap_or(0);
                let out = b["tokenCount"]["outputTokens"].as_u64().unwrap_or(0);
                if inp > 0 || out > 0 {
                    entry.usage.input_tokens += inp;
                    entry.usage.output_tokens += out;
                    let mkey = effective_model.unwrap_or("unknown").to_string();
                    let st = entry.model_usage.entry(mkey).or_default();
                    st.usage.input_tokens += inp;
                    st.usage.output_tokens += out;
                    st.assistant_message_count += 1;
                }
                if b["thinking"]["text"]
                    .as_str()
                    .is_some_and(|t| !t.trim().is_empty())
                {
                    entry.thinking_block_count += 1;
                }
                let mut is_write_tool = false;
                if let Some(tool_name) = b["toolFormerData"]["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    entry.tool_names.push(tool_name.to_string());
                    is_write_tool = matches!(
                        tool_name,
                        "edit_file"
                            | "write_file"
                            | "search_replace"
                            | "apply_patch"
                            | "create_file"
                            | "delete_file"
                            | "reapply"
                            | "edit_notebook"
                            | "str_replace"
                            | "write"
                            | "edit"
                    );
                } else if let Some(tool_id) = b["toolFormerData"]["tool"].as_i64()
                    && tool_id > 0
                {
                    entry.tool_names.push(format!("cursor_tool_{tool_id}"));
                }
                if is_write_tool && let Some(params_val) = b["toolFormerData"].get("params") {
                    let parsed_owned;
                    let params_obj = if let Some(s) = params_val.as_str() {
                        parsed_owned = serde_json::from_str::<Value>(s).ok();
                        parsed_owned.as_ref()
                    } else if params_val.is_object() {
                        Some(params_val)
                    } else {
                        None
                    };
                    if let Some(obj) = params_obj
                        && let Some(fp) = obj["target_file"]
                            .as_str()
                            .or_else(|| obj["relative_workspace_path"].as_str())
                            .or_else(|| obj["file_path"].as_str())
                            .or_else(|| obj["path"].as_str())
                            .filter(|s| !s.is_empty())
                        && seen_files.insert(fp.to_string())
                    {
                        entry.file_paths_modified.push(fp.to_string());
                    }
                }
                if let Some(dur_ms) = extract_turn_duration_ms(&b["timingInfo"]) {
                    entry
                        .turn_durations
                        .push((dur_ms, ts_str.unwrap_or("").to_string()));
                }
            }

            if let Some(text) = b["text"].as_str().filter(|t| !t.trim().is_empty()) {
                entry.message_count += 1;
                entry.messages.push(MessageForFts {
                    msg_type: role.to_string(),
                    content: text.to_string(),
                    timestamp_ms: ts_ms,
                });
                if role == "assistant" && looks_like_final_pr_text(text) {
                    append_github_pr_links(&mut entry, &mut pr_links_seen, text, ts_str);
                }
            }
        }

        // Preserve zero-token model row when Cursor didn't persist tokenCount
        // so `--model` and `models` still see Cursor chats.
        if entry.model_usage.is_empty()
            && let Some(ref m) = entry.model
        {
            entry.model_usage.entry(m.clone()).or_default();
        }

        let mut extras = serde_json::Map::new();
        if let Some(name) = composer["name"].as_str().filter(|s| !s.is_empty()) {
            extras.insert("title".to_string(), json!(name));
        }
        if let Some(mode) = composer["unifiedMode"].as_str().filter(|s| !s.is_empty()) {
            extras.insert("mode".to_string(), json!(mode));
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
}

/// Minimum Unix epoch timestamp in milliseconds (2001-09-09T01:46:40Z).
///
/// Cursor's `timingInfo` mixes two clocks: `clientStartTime` comes from
/// `performance.now()` (DOMHighResTimeStamp in milliseconds since renderer
/// start), whereas `clientRpcSendTime`, `clientSettleTime`, and
/// `clientEndTime` come from `Date.now()` (Unix epoch milliseconds).
/// Subtracting `clientStartTime` from `clientEndTime` yields ~55-year durations.
const EPOCH_MS_THRESHOLD: f64 = 1_000_000_000_000.0;

/// Extract a turn duration in milliseconds from a Cursor bubble's `timingInfo`
/// object, refusing to subtract timestamps from mismatched clock domains or
/// emit out-of-range durations.
fn extract_turn_duration_ms(timing: &Value) -> Option<u64> {
    let valid_end = |key: &str| timing[key].as_f64().filter(|v| v.is_finite() && *v > 0.0);
    let end = valid_end("clientEndTime").or_else(|| valid_end("clientSettleTime"))?;
    let end_is_epoch = end >= EPOCH_MS_THRESHOLD;

    // Prefer `clientRpcSendTime` (same `Date.now()` clock domain as
    // `clientEndTime` / `clientSettleTime`), falling back to `clientStartTime`
    // only when both endpoints share the same clock domain.
    for key in ["clientRpcSendTime", "clientStartTime"] {
        let Some(start) = timing[key].as_f64().filter(|v| v.is_finite() && *v >= 0.0) else {
            continue;
        };
        let start_is_epoch = start >= EPOCH_MS_THRESHOLD;
        if start_is_epoch == end_is_epoch && end >= start {
            let diff = (end - start).round();
            if diff.is_finite() && (0.0..EPOCH_MS_THRESHOLD).contains(&diff) {
                return Some(diff as u64);
            }
        }
    }
    None
}

fn combine_cursor_fp(len: i64, updated_ms: i64, bcount: i64, blen: i64) -> (i64, i64) {
    (
        len.wrapping_add(blen),
        updated_ms ^ bcount.wrapping_mul(1_000_003),
    )
}

fn state_db_path(user_dir: &Path) -> PathBuf {
    if user_dir.extension().is_some_and(|e| e == "vscdb") {
        user_dir.to_path_buf()
    } else {
        user_dir.join("globalStorage/state.vscdb")
    }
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

/// Scan `workspaceStorage/*/workspace.json` + `state.vscdb` (`composer.composerData`)
/// to map Cursor `composerId` -> workspace folder path.
fn load_composer_workspaces(user_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let ws_root = user_dir.join("workspaceStorage");
    let Ok(entries) = std::fs::read_dir(&ws_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let ws_json = dir.join("workspace.json");
        let Ok(raw_ws) = std::fs::read_to_string(&ws_json) else {
            continue;
        };
        let Ok(ws_val) = serde_json::from_str::<Value>(&raw_ws) else {
            continue;
        };
        let Some(folder) = ws_val["folder"].as_str() else {
            continue;
        };
        let folder_path = crate::project::clean_path_str(folder);
        if folder_path.is_empty() {
            continue;
        }
        let Some(conn) = open_ro(&dir.join("state.vscdb")) else {
            continue;
        };
        let Ok(raw_comp) = conn.query_row(
            "SELECT CAST(value AS TEXT) FROM ItemTable WHERE key = 'composer.composerData'",
            [],
            |r| r.get::<_, String>(0),
        ) else {
            continue;
        };
        if let Ok(comp_val) = serde_json::from_str::<Value>(&raw_comp)
            && let Some(all) = comp_val["allComposers"].as_array()
        {
            for item in all {
                if let Some(cid) = item["composerId"].as_str() {
                    map.entry(cid.to_string())
                        .or_insert_with(|| folder_path.clone());
                }
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::extract_turn_duration_ms;
    use serde_json::json;

    #[test]
    fn extract_turn_duration_uses_rpc_send_time_when_client_start_is_monotonic() {
        let timing = json!({
            "clientStartTime": 60164771.80000001,
            "clientRpcSendTime": 1767199310411i64,
            "clientSettleTime": 1767199444186i64,
            "clientEndTime": 1767199444186i64
        });
        assert_eq!(extract_turn_duration_ms(&timing), Some(133_775));
    }

    #[test]
    fn extract_turn_duration_rejects_mismatched_clock_domains() {
        let timing = json!({
            "clientStartTime": 60164771.8,
            "clientEndTime": 1767199444186i64
        });
        assert_eq!(extract_turn_duration_ms(&timing), None);
    }

    #[test]
    fn extract_turn_duration_supports_settle_time_and_matching_domains() {
        let settle_only = json!({
            "clientStartTime": 1200.5,
            "clientRpcSendTime": 1767199310000i64,
            "clientSettleTime": 1767199325250i64
        });
        assert_eq!(extract_turn_duration_ms(&settle_only), Some(15_250));

        let both_epoch = json!({
            "clientStartTime": 1767199310000i64,
            "clientEndTime": 1767199319500i64
        });
        assert_eq!(extract_turn_duration_ms(&both_epoch), Some(9_500));

        let both_monotonic = json!({
            "clientStartTime": 1000.2,
            "clientEndTime": 5400.7
        });
        assert_eq!(extract_turn_duration_ms(&both_monotonic), Some(4_401));

        let incomplete = json!({
            "clientStartTime": 198527649.7,
            "clientRpcSendTime": 1768881085245i64
        });
        assert_eq!(extract_turn_duration_ms(&incomplete), None);
    }

    #[test]
    fn extract_turn_duration_handles_sentinels_skew_and_extreme_values() {
        // Negative or zero clientEndTime falls back to valid clientSettleTime.
        let neg_end = json!({
            "clientRpcSendTime": 1767199310000i64,
            "clientEndTime": -1,
            "clientSettleTime": 1767199322000i64
        });
        assert_eq!(extract_turn_duration_ms(&neg_end), Some(12_000));

        let zero_end = json!({
            "clientRpcSendTime": 1767199310000i64,
            "clientEndTime": 0,
            "clientSettleTime": 1767199322500i64
        });
        assert_eq!(extract_turn_duration_ms(&zero_end), Some(12_500));

        // Clock skew (end < start) is ignored.
        let skewed = json!({
            "clientStartTime": 5000.0,
            "clientRpcSendTime": 1767199444186i64,
            "clientEndTime": 1767199310411i64
        });
        assert_eq!(extract_turn_duration_ms(&skewed), None);

        // Negative start time, null/non-numeric timingInfo are ignored.
        let neg_start = json!({
            "clientStartTime": -50.0,
            "clientEndTime": 100.0
        });
        assert_eq!(extract_turn_duration_ms(&neg_start), None);
        assert_eq!(extract_turn_duration_ms(&json!(null)), None);
        assert_eq!(extract_turn_duration_ms(&json!("not-an-object")), None);

        // Extreme / mismatched-unit epoch values (e.g. microseconds vs ms or
        // 1e30 overflow) are rejected rather than emitting multi-decade or
        // i64-wrapped negative durations.
        let micro_vs_ms = json!({
            "clientRpcSendTime": 1_767_199_310_411.0,
            "clientEndTime": 1_767_199_444_186_000.0
        });
        assert_eq!(extract_turn_duration_ms(&micro_vs_ms), None);

        let overflowing = json!({
            "clientRpcSendTime": 1_767_199_310_411.0,
            "clientEndTime": 1e30
        });
        assert_eq!(extract_turn_duration_ms(&overflowing), None);
    }
}
