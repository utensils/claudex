//! Integration tests for all 10 Tier-A providers added in Phase 3:
//! Antigravity, Cursor, Goose, Zed, Kilo Code, Factory Droid, Kiro,
//! Mistral Vibe, Crush, and OpenHands.

use std::fs;

use rusqlite::Connection;
use tempfile::TempDir;

use scriber::filter::ResolvedFilter;
use scriber::index::{IndexStore, SearchFtsOptions};
use scriber::providers::{
    AntigravityProvider, CrushProvider, CursorProvider, DroidProvider, GooseProvider, KiloProvider,
    KiroProvider, OpenHandsProvider, Provider, SessionProvider, VibeProvider, ZedProvider,
};

fn sync_and_assert(
    provider: Provider,
    expected_id: &str,
    expected_needle: &str,
) -> (TempDir, IndexStore) {
    let db_dir = TempDir::new().unwrap();
    let db_path = db_dir.path().join("index.db");
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    let providers = vec![provider];
    let n = idx.sync_now(&providers).unwrap();
    assert!(
        n >= 1,
        "{expected_id}: expected >=1 indexed session, got {n}"
    );

    // Second sync must be incremental no-op (fingerprint stability).
    let n2 = idx.sync_now(&providers).unwrap();
    assert_eq!(
        n2, 0,
        "{expected_id}: second sync should be incremental no-op"
    );

    let filter = ResolvedFilter {
        providers: vec![expected_id.to_string()],
        ..Default::default()
    };
    let sessions = idx.query_sessions(None, None, &filter, 20).unwrap();
    assert!(
        !sessions.is_empty(),
        "{expected_id}: query_sessions returned empty"
    );
    assert_eq!(sessions[0].provider, expected_id);

    let hits = idx
        .search_fts(SearchFtsOptions {
            query: expected_needle,
            project_filter: None,
            filter: &filter,
            role_filter: None,
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 0,
            limit: 10,
        })
        .unwrap();
    assert!(
        !hits.is_empty(),
        "{expected_id}: expected FTS hit for {expected_needle:?}"
    );
    (db_dir, idx)
}

#[test]
fn antigravity_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Create conversation_summaries.db matching real Antigravity schema
    let conn = Connection::open(root.join("conversation_summaries.db")).unwrap();
    conn.execute(
        "CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            title TEXT,
            workspace_uris TEXT,
            parent_conversation_id TEXT,
            agent_name TEXT,
            last_modified_time TEXT
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_summaries VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            "ag-conv-1",
            "Refactor parser",
            r#"["file:///Users/dev/scriber"]"#,
            "",
            "antigravity",
            "2026-11-10T10:01:00Z"
        ],
    )
    .unwrap();
    drop(conn);

    // Create transcript.jsonl matching real Antigravity transcript schema
    let log_dir = root.join("brain/ag-conv-1/.system_generated/logs");
    fs::create_dir_all(&log_dir).unwrap();
    let transcript = [
        r#"{"source":"USER_EXPLICIT","created_at":"2026-11-10T10:00:00Z","content":"Investigate antigravity photon beam"}"#,
        r#"{"source":"MODEL","created_at":"2026-11-10T10:00:10Z","model":"gemini-4-neon-high","content":"Checking the file now.","thinking":"analyzing","tool_calls":[{"name":"edit_file","args":{"Path":"/Users/dev/scriber/src/main.rs"}}],"input_tokens":150000,"output_tokens":20000,"cache_read_tokens":50000}"#,
    ]
    .join("\n");
    fs::write(log_dir.join("transcript.jsonl"), transcript).unwrap();

    let p = AntigravityProvider::at(root.to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.session_id.as_deref(), Some("ag-conv-1"));
    assert_eq!(rec.project_display, "/Users/dev/scriber");
    assert_eq!(rec.model.as_deref(), Some("gemini-4-neon-high"));
    assert_eq!(rec.usage.input_tokens, 100_000);
    assert_eq!(rec.usage.output_tokens, 20_000);
    assert_eq!(rec.thinking_block_count, 1);
    assert!(rec.tool_names.contains(&"edit_file".to_string()));
    assert!(
        rec.file_paths_modified
            .contains(&"/Users/dev/scriber/src/main.rs".to_string())
    );

    let (_db_dir, idx) = sync_and_assert(Provider::Antigravity(p), "antigravity", "photon");
    let cost = idx
        .query_cost_summary(
            None,
            &ResolvedFilter {
                providers: vec!["antigravity".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(cost.cache_write_coverage.reported, 0);
    assert_eq!(cost.cache_write_coverage.unreported, 1);
    assert_eq!(cost.cache_creation_tokens, 0);
    // gemini-4-neon-high should price via effort-suffix stripping ($3/MTok in, $15/MTok out, $0.15/MTok cache read)
    assert!(
        cost.cost_usd > 0.5,
        "expected priced antigravity session, got {}",
        cost.cost_usd
    );
}

#[test]
fn cursor_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let user_dir = dir.path();
    let gs = user_dir.join("globalStorage");
    fs::create_dir_all(&gs).unwrap();
    let ws = user_dir.join("workspaceStorage/ws1");
    fs::create_dir_all(&ws).unwrap();
    fs::write(
        ws.join("workspace.json"),
        r#"{"folder":"file:///Users/dev/cursor-app"}"#,
    )
    .unwrap();
    let ws_db = Connection::open(ws.join("state.vscdb")).unwrap();
    ws_db
        .execute(
            "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
    ws_db
        .execute(
            "INSERT INTO ItemTable VALUES ('composer.composerData', ?1)",
            [r#"{"allComposers":[{"composerId":"comp-1"}]}"#],
        )
        .unwrap();
    drop(ws_db);

    let db = Connection::open(gs.join("state.vscdb")).unwrap();
    db.execute(
        "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value BLOB)",
        [],
    )
    .unwrap();
    let comp_val = serde_json::json!({
        "composerId": "comp-1",
        "name": "Fix auth",
        "createdAt": 1770000000000i64,
        "lastUpdatedAt": 1770000120000i64,
        "modelConfig": {"modelName": "claude-sonnet-5-5"},
        "fullConversationHeadersOnly": [
            {"bubbleId": "b1", "type": 1},
            {"bubbleId": "b2", "type": 2}
        ]
    });
    let b1 = serde_json::json!({
        "type": 1,
        "text": "Repair cursor quantum router",
        "createdAt": 1770000001000i64
    });
    let b2 = serde_json::json!({
        "type": 2,
        "text": "Updated the router logic.",
        "createdAt": 1770000060000i64,
        "modelInfo": {"modelName": "claude-sonnet-5-5"},
        "tokenCount": {"inputTokens": 5000, "outputTokens": 1200},
        "thinking": {"text": "let me think"},
        "toolFormerData": {"name": "edit_file", "params": r#"{"target_file":"/Users/dev/cursor-app/router.ts"}"#}
    });
    db.execute(
        "INSERT INTO cursorDiskKV VALUES (?1, ?2)",
        rusqlite::params!["composerData:comp-1", comp_val.to_string().into_bytes()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO cursorDiskKV VALUES (?1, ?2)",
        rusqlite::params!["bubbleId:comp-1:b1", b1.to_string().into_bytes()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO cursorDiskKV VALUES (?1, ?2)",
        rusqlite::params!["bubbleId:comp-1:b2", b2.to_string().into_bytes()],
    )
    .unwrap();
    drop(db);

    let p = CursorProvider::at(user_dir.to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/cursor-app");
    assert_eq!(rec.usage.input_tokens, 5000);
    assert_eq!(rec.usage.output_tokens, 1200);
    assert_eq!(rec.thinking_block_count, 1);
    assert!(rec.tool_names.contains(&"edit_file".to_string()));
    assert!(
        rec.file_paths_modified
            .contains(&"/Users/dev/cursor-app/router.ts".to_string())
    );

    let _ = sync_and_assert(Provider::Cursor(p), "cursor", "quantum");
}

#[test]
fn goose_provider_discovers_sqlite_and_legacy_jsonl() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // SQLite sessions.db
    let conn = Connection::open(root.join("sessions.db")).unwrap();
    conn.execute(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            description TEXT,
            working_dir TEXT,
            created_at TEXT,
            updated_at TEXT,
            total_tokens INTEGER,
            input_tokens INTEGER,
            output_tokens INTEGER,
            model_config_json TEXT
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE messages (
            id INTEGER PRIMARY KEY,
            session_id TEXT,
            role TEXT,
            content_json TEXT,
            created_timestamp INTEGER
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES ('g1', 'Goose SQLite', '/Users/dev/goose-proj', '2026-11-10T10:00:00Z', '2026-11-10T10:05:00Z', 3000, 2000, 1000, '{\"model_name\":\"claude-sonnet-5-5\"}')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages VALUES (1, 'g1', 'user', '[{\"type\":\"text\",\"text\":\"Deploy goose feather cluster\"}]', 1770000000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages VALUES (2, 'g1', 'assistant', '[{\"type\":\"text\",\"text\":\"Done\"},{\"type\":\"toolRequest\",\"toolCall\":{\"value\":{\"name\":\"developer__shell\"}}}]', 1770000010)",
        [],
    )
    .unwrap();
    drop(conn);

    // Legacy jsonl
    let jsonl = [
        r#"{"working_dir":"/Users/dev/goose-legacy","description":"Legacy","total_tokens":500,"input_tokens":300,"output_tokens":200}"#,
        r#"{"role":"user","created":1770000100,"content":[{"type":"text","text":"Legacy goose prompt"}]}"#,
    ]
    .join("\n");
    fs::write(root.join("legacy-1.jsonl"), jsonl).unwrap();

    let p = GooseProvider::at(root.to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 2);

    let _ = sync_and_assert(Provider::Goose(p), "goose", "feather");
}

#[test]
fn zed_provider_discovers_zstd_threads() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    let conn = Connection::open(root.join("threads.db")).unwrap();
    conn.execute(
        "CREATE TABLE threads (
            id TEXT PRIMARY KEY,
            summary TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            data_type TEXT NOT NULL,
            data BLOB NOT NULL,
            parent_id TEXT,
            folder_paths TEXT,
            folder_paths_order TEXT,
            created_at TEXT
        )",
        [],
    )
    .unwrap();
    let payload = serde_json::json!({
        "model": {"provider": "anthropic", "model": "claude-sonnet-5-5"},
        "messages": [
            {"User": {"content": [{"Text": "Inspect zed nebula rendering"}]}},
            {"Agent": {"content": [
                {"Text": "Fixed shader."},
                {"Thinking": {"text": "checking wgsl"}},
                {"ToolUse": {"name": "edit_file", "input": {"path": "/Users/dev/zed-proj/shader.wgsl"}}}
            ]}}
        ],
        "cumulative_token_usage": {"input_tokens": 4000, "output_tokens": 900, "cache_read_input_tokens": 1000}
    });
    let compressed = zstd::bulk::compress(payload.to_string().as_bytes(), 3).unwrap();
    conn.execute(
        "INSERT INTO threads VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, NULL, ?7)",
        rusqlite::params![
            "zed-t1",
            "Nebula fix",
            "2026-11-10T10:05:00Z",
            "zstd",
            compressed,
            "/Users/dev/zed-proj",
            "2026-11-10T10:00:00Z"
        ],
    )
    .unwrap();
    drop(conn);

    let p = ZedProvider::at(root.to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/zed-proj");
    assert_eq!(rec.usage.input_tokens, 4000);
    assert_eq!(rec.thinking_block_count, 1);
    assert!(rec.tool_names.contains(&"edit_file".to_string()));

    let _ = sync_and_assert(Provider::Zed(p), "zed", "nebula");
}

#[test]
fn kilo_provider_discovers_sqlite_db() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let conn = Connection::open(root.join("kilo.db")).unwrap();
    conn.execute(
        "CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, parent_id TEXT, time_created INTEGER, time_updated INTEGER, time_archived INTEGER)",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT, time_created INTEGER)",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, data TEXT, time_created INTEGER)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('k1', '/Users/dev/kilo-repo', NULL, 1770000000000, 1770000050000, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('m1', 'k1', '{\"role\":\"user\"}', 1770000001000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('m2', 'k1', '{\"role\":\"assistant\",\"modelID\":\"claude-sonnet-5-5\",\"cost\":0.05,\"tokens\":{\"input\":1000,\"output\":500}}', 1770000005000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO part VALUES ('p1', 'm1', 'k1', '{\"type\":\"text\",\"text\":\"Optimize kilo megawatt turbine\"}', 1770000001000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO part VALUES ('p2', 'm2', 'k1', '{\"type\":\"text\",\"text\":\"Optimized.\"}', 1770000005000)",
        [],
    )
    .unwrap();
    drop(conn);

    let p = KiloProvider::at(root.to_path_buf());
    assert!(p.enabled());
    let _ = sync_and_assert(Provider::Kilo(p), "kilo", "megawatt");
}

#[test]
fn droid_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let sess_dir = dir.path().join("proj-a");
    fs::create_dir_all(&sess_dir).unwrap();
    let jsonl = [
        r#"{"type":"session_start","id":"droid-1","cwd":"/Users/dev/droid-repo","timestamp":"2026-11-10T10:00:00Z"}"#,
        r#"{"type":"message","timestamp":"2026-11-10T10:00:02Z","message":{"role":"user","content":[{"type":"text","text":"Build droid hyperdrive module"}]}}"#,
        r#"{"type":"message","timestamp":"2026-11-10T10:00:10Z","message":{"role":"assistant","model":"claude-sonnet-5-5","content":[{"type":"text","text":"Built."},{"type":"tool_use","name":"Edit","input":{"file_path":"/Users/dev/droid-repo/drive.rs"}}],"usage":{"input_tokens":2000,"output_tokens":400}}}"#,
    ]
    .join("\n");
    fs::write(sess_dir.join("droid-1.jsonl"), jsonl).unwrap();
    fs::write(
        sess_dir.join("droid-1.settings.json"),
        r#"{"model":"claude-sonnet-5-5","tokenUsage":{"inputTokens":2000,"outputTokens":400}}"#,
    )
    .unwrap();

    let p = DroidProvider::at(dir.path().to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/droid-repo");
    assert_eq!(rec.usage.input_tokens, 2000);
    assert!(rec.tool_names.contains(&"Edit".to_string()));

    let placeholders = fs::read_to_string(sess_dir.join("droid-1.jsonl"))
        .unwrap()
        .replace(
            r#""input_tokens":2000,"output_tokens":400"#,
            r#""cache_creation_input_tokens":0"#,
        );
    fs::write(sess_dir.join("droid-1.jsonl"), placeholders).unwrap();
    let fallback = p.parse(&files[0]).unwrap();
    assert_eq!(fallback.usage.input_tokens, 2000);
    assert_eq!(fallback.cache_write_coverage.reported, 0);
    assert_eq!(fallback.cache_write_coverage.unreported, 1);
    let _ = sync_and_assert(Provider::Droid(p), "droid", "hyperdrive");
}

#[test]
fn kiro_provider_discovers_jsonl_and_sqlite() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    let jsonl = [
        r#"{"session_id":"kiro-1","cwd":"/Users/dev/kiro-app","timestamp":"2026-11-10T10:00:00Z","role":"user","content":"Audit kiro starlight pipeline"}"#,
        r#"{"session_id":"kiro-1","timestamp":"2026-11-10T10:00:05Z","role":"assistant","model":"claude-sonnet-5-5","content":"Audited.","usage":{"input_tokens":1500,"output_tokens":300},"tool_uses":[{"name":"fs_write","input":{"path":"/Users/dev/kiro-app/pipe.rs"}}]}"#,
    ]
    .join("\n");
    fs::write(root.join("kiro-1.jsonl"), jsonl).unwrap();

    let p = KiroProvider::at(root.to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/kiro-app");
    assert_eq!(rec.usage.input_tokens, 1500);
    assert!(rec.tool_names.contains(&"fs_write".to_string()));

    let _ = sync_and_assert(Provider::Kiro(p), "kiro", "starlight");
}

#[test]
fn vibe_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let sess = dir.path().join("session_20261110_abc123");
    fs::create_dir_all(&sess).unwrap();
    fs::write(
        sess.join("meta.json"),
        serde_json::json!({
            "session_id": "vibe-abc123",
            "start_time": "2026-11-10T10:00:00Z",
            "end_time": "2026-11-10T10:02:00Z",
            "environment": {"working_directory": "/Users/dev/vibe-app"},
            "config": {"active_model": "devstral-medium"},
            "stats": {
                "session_prompt_tokens": 3000,
                "session_completion_tokens": 800,
                "session_cost": 0.012
            }
        })
        .to_string(),
    )
    .unwrap();
    let msgs = [
        r#"{"role":"user","content":"Tune vibe synthesizer presets"}"#,
        r#"{"role":"assistant","content":"Tuned.","tool_calls":[{"function":{"name":"write_file","arguments":"{\"path\":\"/Users/dev/vibe-app/synth.py\"}"}}]}"#,
    ]
    .join("\n");
    fs::write(sess.join("messages.jsonl"), msgs).unwrap();

    let p = VibeProvider::at(dir.path().to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/vibe-app");
    assert_eq!(rec.usage.input_tokens, 3000);
    assert_eq!(rec.embedded_cost, Some(0.012));
    assert!(rec.tool_names.contains(&"write_file".to_string()));

    let _ = sync_and_assert(Provider::Vibe(p), "vibe", "synthesizer");
}

#[test]
fn crush_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let conn = Connection::open(dir.path().join("crush.db")).unwrap();
    conn.execute(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            parent_session_id TEXT,
            title TEXT,
            message_count INTEGER,
            prompt_tokens INTEGER,
            completion_tokens INTEGER,
            cost REAL,
            created_at INTEGER,
            updated_at INTEGER
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE messages (
            id TEXT PRIMARY KEY,
            session_id TEXT,
            role TEXT,
            parts TEXT,
            model TEXT,
            created_at INTEGER
        )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES ('c1', NULL, 'Crush session', 2, 4500, 1200, 0.04, 1770000000, 1770000060)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages VALUES ('m1', 'c1', 'user', '[{\"type\":\"text\",\"data\":{\"text\":\"Build crush diamond parser\"}}]', NULL, 1770000001)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages VALUES ('m2', 'c1', 'assistant', '[{\"type\":\"text\",\"data\":{\"text\":\"Done\"}},{\"type\":\"tool_call\",\"data\":{\"name\":\"edit\",\"input\":\"{\\\"file_path\\\":\\\"/Users/dev/crush/p.go\\\"}\"}}]', 'claude-sonnet-5-5', 1770000010)",
        [],
    )
    .unwrap();
    drop(conn);

    let p = CrushProvider::at(dir.path().to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.usage.input_tokens, 4500);
    assert_eq!(rec.embedded_cost, Some(0.04));
    assert!(rec.tool_names.contains(&"edit".to_string()));

    let _ = sync_and_assert(Provider::Crush(p), "crush", "diamond");
}

#[test]
fn openhands_provider_discovers_and_indexes() {
    let dir = TempDir::new().unwrap();
    let conv = dir.path().join("oh-conv-1");
    let ev_dir = conv.join("events");
    fs::create_dir_all(&ev_dir).unwrap();
    fs::write(
        conv.join("base_state.json"),
        serde_json::json!({
            "id": "oh-conv-1",
            "workspace": {"working_dir": "/Users/dev/openhands-proj"},
            "stats": {
                "usage_to_metrics": {
                    "agent": {
                        "model_name": "claude-sonnet-5-5",
                        "accumulated_cost": 0.075,
                        "accumulated_token_usage": {
                            "prompt_tokens": 6000,
                            "completion_tokens": 1500,
                            "cache_read_tokens": 2000,
                            "cache_write_tokens": 500
                        }
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        ev_dir.join("event-00001.json"),
        serde_json::json!({
            "kind": "MessageEvent",
            "source": "user",
            "timestamp": "2026-11-10T10:00:00Z",
            "llm_message": {"role": "user", "content": [{"type": "text", "text": "Fix openhands titanium gantry"}]}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        ev_dir.join("event-00002.json"),
        serde_json::json!({
            "kind": "ActionEvent",
            "source": "agent",
            "timestamp": "2026-11-10T10:00:15Z",
            "tool_name": "file_editor",
            "action": {"path": "/Users/dev/openhands-proj/gantry.py"},
            "thought": [{"text": "editing gantry"}]
        })
        .to_string(),
    )
    .unwrap();

    let p = OpenHandsProvider::at(dir.path().to_path_buf());
    assert!(p.enabled());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.project_display, "/Users/dev/openhands-proj");
    // OpenHands prompt_tokens (6000) includes cache_read_tokens (2000),
    // so uncached input_tokens is normalized to 4000.
    assert_eq!(rec.usage.input_tokens, 4000);
    assert_eq!(rec.usage.cache_read_tokens, 2000);
    assert_eq!(rec.embedded_cost, Some(0.075));
    assert!(rec.tool_names.contains(&"file_editor".to_string()));
    assert!(
        rec.file_paths_modified
            .contains(&"/Users/dev/openhands-proj/gantry.py".to_string())
    );

    let _ = sync_and_assert(Provider::OpenHands(p), "openhands", "titanium");
}

#[test]
fn kiro_sqlite_multi_conversation_same_directory_is_distinct() {
    let dir = TempDir::new().unwrap();
    let conn = Connection::open(dir.path().join("data.sqlite3")).unwrap();
    conn.execute(
        "CREATE TABLE conversations_v2 (
            key TEXT NOT NULL,
            conversation_id TEXT NOT NULL,
            value TEXT NOT NULL,
            created_at INTEGER,
            updated_at INTEGER,
            PRIMARY KEY (key, conversation_id)
        )",
        [],
    )
    .unwrap();
    let c1 = serde_json::json!({
        "conversation_id": "conv-a",
        "model": "claude-sonnet-5-5",
        "history": [{"user": {"content": "First kiro alpha task"}, "assistant": {"Response": {"content": "Done A"}}}]
    });
    let c2 = serde_json::json!({
        "conversation_id": "conv-b",
        "model": "claude-sonnet-5-5",
        "history": [{"user": {"content": "Second kiro beta task"}, "assistant": {"Response": {"content": "Done B"}}}]
    });
    conn.execute(
        "INSERT INTO conversations_v2 VALUES ('/Users/dev/shared-repo', 'conv-a', ?1, 1770000000, 1770000060)",
        [c1.to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversations_v2 VALUES ('/Users/dev/shared-repo', 'conv-b', ?1, 1770001000, 1770001120)",
        [c2.to_string()],
    )
    .unwrap();
    drop(conn);

    let p = KiroProvider::at(dir.path().to_path_buf());
    let files = p.enumerate().unwrap();
    assert_eq!(
        files.len(),
        2,
        "both conversations sharing key must be discovered"
    );
    let r1 = p.parse(&files[0]).unwrap();
    let r2 = p.parse(&files[1]).unwrap();
    assert_ne!(r1.session_id, r2.session_id);
    assert!(r1.duration_ms > 0);
    assert!(r2.duration_ms > 0);
}

#[test]
fn zed_older_schema_and_text_json_payload_supported() {
    let dir = TempDir::new().unwrap();
    let conn = Connection::open(dir.path().join("threads.db")).unwrap();
    conn.execute(
        "CREATE TABLE threads (
            id TEXT PRIMARY KEY,
            summary TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            data_type TEXT NOT NULL,
            data TEXT NOT NULL
        )",
        [],
    )
    .unwrap();
    let payload = serde_json::json!({
        "model": {"model": "claude-sonnet-5-5"},
        "messages": [{"User": {"content": [{"Text": "Older zed schema works"}]}}]
    });
    conn.execute(
        "INSERT INTO threads VALUES ('legacy-z1', 'Old schema', '2026-11-10T10:00:00Z', 'json', ?1)",
        [payload.to_string()],
    )
    .unwrap();
    drop(conn);

    let p = ZedProvider::at(dir.path().to_path_buf());
    let files = p.enumerate().unwrap();
    assert_eq!(files.len(), 1);
    let rec = p.parse(&files[0]).unwrap();
    assert_eq!(rec.message_count, 1);
}

#[test]
fn mutation_updates_invalidate_fingerprints_for_cursor_vibe_and_openhands() {
    // 1. Cursor bubble-only addition triggers re-index even without composerData change.
    let cdir = TempDir::new().unwrap();
    let gs = cdir.path().join("globalStorage");
    fs::create_dir_all(&gs).unwrap();
    let db_path = gs.join("state.vscdb");
    {
        let db = Connection::open(&db_path).unwrap();
        db.execute(
            "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('composerData:c1', ?1)",
            [r#"{"composerId":"c1","createdAt":1770000000000}"#],
        )
        .unwrap();
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('bubbleId:c1:b1', ?1)",
            [r#"{"type":1,"text":"initial cursor prompt","createdAt":1770000001000}"#],
        )
        .unwrap();
    }
    let idx_dir = TempDir::new().unwrap();
    let mut idx = IndexStore::open_at(&idx_dir.path().join("index.db")).unwrap();
    let p = vec![Provider::Cursor(CursorProvider::at(
        cdir.path().to_path_buf(),
    ))];
    assert_eq!(idx.sync_now(&p).unwrap(), 1);
    assert_eq!(idx.sync_now(&p).unwrap(), 0);
    // Insert a second bubble without touching composerData:c1
    {
        let db = Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('bubbleId:c1:b2', ?1)",
            [r#"{"type":2,"text":"streamed cursor reply","createdAt":1770000005000}"#],
        )
        .unwrap();
    }
    assert_eq!(
        idx.sync_now(&p).unwrap(),
        1,
        "bubble-only insert must trigger Cursor re-index"
    );

    // 2. Vibe meta.json-only update triggers re-index.
    let vdir = TempDir::new().unwrap();
    let sess = vdir.path().join("s1");
    fs::create_dir_all(&sess).unwrap();
    fs::write(
        sess.join("messages.jsonl"),
        r#"{"role":"user","content":"hi"}"#,
    )
    .unwrap();
    fs::write(
        sess.join("meta.json"),
        r#"{"session_id":"s1","stats":{"session_prompt_tokens":100,"session_completion_tokens":50}}"#,
    )
    .unwrap();
    let vp = vec![Provider::Vibe(VibeProvider::at(vdir.path().to_path_buf()))];
    assert_eq!(idx.sync_now(&vp).unwrap(), 1);
    assert_eq!(idx.sync_now(&vp).unwrap(), 0);
    fs::write(
        sess.join("meta.json"),
        r#"{"session_id":"s1","stats":{"session_prompt_tokens":999,"session_completion_tokens":500,"session_cost":0.15}}"#,
    )
    .unwrap();
    assert_eq!(
        idx.sync_now(&vp).unwrap(),
        1,
        "meta.json-only edit must trigger Vibe re-index"
    );

    // 3. AdditionalProvider with DB-backed provider works cleanly and deduplicates.
    let extra = Provider::Cursor(CursorProvider::at(cdir.path().to_path_buf()))
        .with_session_dirs(vec![cdir.path().to_path_buf()]);
    let files = extra.enumerate().unwrap();
    assert_eq!(files.len(), 1, "virtual DB paths must deduplicate cleanly");
    let _ = extra.source_fingerprint(&files[0]).unwrap();
}

#[test]
fn cursor_turn_duration_revision_repairs_corrupt_index_rows() {
    let cdir = TempDir::new().unwrap();
    let gs = cdir.path().join("globalStorage");
    fs::create_dir_all(&gs).unwrap();
    let db_path = gs.join("state.vscdb");
    {
        let db = Connection::open(&db_path).unwrap();
        db.execute(
            "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('composerData:c-timing', ?1)",
            [r#"{"composerId":"c-timing","createdAt":1767199310000,"lastUpdatedAt":1767199445000}"#],
        )
        .unwrap();
        // Matches real Cursor data: clientStartTime is performance.now() while
        // clientRpcSendTime / clientEndTime are Unix epoch milliseconds.
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('bubbleId:c-timing:b1', ?1)",
            [r#"{"type":2,"text":"done","createdAt":"2025-12-31T16:41:50.411Z","timingInfo":{"clientStartTime":60164771.80000001,"clientRpcSendTime":1767199310411,"clientSettleTime":1767199444186,"clientEndTime":1767199444186}}"#],
        )
        .unwrap();
    }

    let idx_dir = TempDir::new().unwrap();
    let idx_db = idx_dir.path().join("index.db");
    let mut idx = IndexStore::open_at(&idx_db).unwrap();
    let providers = vec![Provider::Cursor(CursorProvider::at(
        cdir.path().to_path_buf(),
    ))];
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);

    let turns = idx
        .query_turn_stats(None, &ResolvedFilter::default(), 10)
        .unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].max_duration_ms, 133_775);

    // Simulate an older index that had epoch-corrupted turn durations on both
    // the on-disk Cursor session and a retained-only Cursor session, with a
    // fresh `last_sync:cursor` stamp but missing `cursor_turn_duration_revision`.
    {
        let raw = Connection::open(&idx_db).unwrap();
        raw.execute(
            "DELETE FROM meta WHERE key = 'cursor_turn_duration_revision'",
            [],
        )
        .unwrap();
        raw.execute("UPDATE turn_durations SET duration_ms = 1767139279414", [])
            .unwrap();
        raw.execute(
            "INSERT INTO sessions (project_name, file_path, file_size, file_mtime, session_id, duration_ms, message_count, indexed_at, provider, present_on_disk, archived_at)
             VALUES ('/archived/cursor-proj', '/archived/state.vscdb/old-comp', 10, 10, 'old-comp', 5000, 1, 1767199444, 'cursor', 0, 1767199444)",
            [],
        )
        .unwrap();
        let archived_id = raw.last_insert_rowid();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 1, 1765986230780, '2025-12-17T15:43:52.891Z')",
            [archived_id],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 2, 4200, '2025-12-17T15:44:00.000Z')",
            [archived_id],
        )
        .unwrap();
    }

    assert!(
        idx.is_any_stale(&providers),
        "missing cursor_turn_duration_revision must trigger automatic refresh"
    );
    idx.ensure_fresh(&providers).unwrap();

    // On-disk session is repaired from source, archived session's corrupt turn
    // is removed while its valid turn is preserved.
    let turns = idx
        .query_turn_stats(None, &ResolvedFilter::default(), 10)
        .unwrap();
    assert!(
        turns.iter().all(|t| t.max_duration_ms < 1_000_000),
        "no multi-decade turn durations may remain: {turns:?}"
    );
    assert!(
        turns.iter().any(|t| t.max_duration_ms == 133_775),
        "on-disk Cursor session must be repaired to 133775ms: {turns:?}"
    );
    assert!(
        turns
            .iter()
            .any(|t| t.project == "/archived/cursor-proj" && t.max_duration_ms == 4_200),
        "retained-only Cursor session must keep valid turn durations: {turns:?}"
    );
}

#[test]
fn corrupt_cursor_turns_are_cleaned_on_open_merge_and_failed_reparse() {
    // 1. Open-time cleanup removes corrupt Cursor turns even when Cursor is NOT
    //    installed / never synced on this machine.
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("index.db");
    {
        let idx = IndexStore::open_at(&db_path).unwrap();
        drop(idx);
        let raw = Connection::open(&db_path).unwrap();
        raw.execute(
            "DELETE FROM meta WHERE key = 'cursor_corrupt_turn_cleanup_revision'",
            [],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO sessions (project_name, file_path, file_size, file_mtime, session_id, duration_ms, message_count, indexed_at, provider, present_on_disk)
             VALUES ('/retained/proj', '/retained/state.vscdb/c-old', 10, 10, 'c-old', 5000, 1, 1767199444, 'cursor', 0)",
            [],
        )
        .unwrap();
        let sid = raw.last_insert_rowid();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 1, 1767139279414, '2025-12-31T16:41:50.411Z')",
            [sid],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 2, 8500, '2025-12-31T16:42:00.000Z')",
            [sid],
        )
        .unwrap();
    }
    let idx = IndexStore::open_at(&db_path).unwrap();
    let turns = idx
        .query_turn_stats(None, &ResolvedFilter::default(), 10)
        .unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].turn_count, 1);
    assert_eq!(turns[0].max_duration_ms, 8_500);

    // 2. merge_from filters epoch-corrupted Cursor turns from legacy source DBs
    //    while keeping valid turn durations intact.
    let src_dir = TempDir::new().unwrap();
    let src_db = src_dir.path().join("legacy-remote.db");
    {
        let _ = IndexStore::open_at(&src_db).unwrap();
        let raw = Connection::open(&src_db).unwrap();
        raw.execute(
            "INSERT INTO sessions (project_name, file_path, file_size, file_mtime, session_id, duration_ms, message_count, indexed_at, provider, present_on_disk)
             VALUES ('/remote/cursor-proj', '/remote/state.vscdb/c-remote', 10, 10, 'c-remote', 9000, 1, 1767199444, 'cursor', 1)",
            [],
        )
        .unwrap();
        let sid = raw.last_insert_rowid();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 1, 1765986230780, '2025-12-17T15:43:52.891Z')",
            [sid],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 2, 12345, '2025-12-17T15:44:10.000Z')",
            [sid],
        )
        .unwrap();
    }
    let mut dst = IndexStore::open_at(&dir.path().join("dst.db")).unwrap();
    let report = dst.merge_from(&src_db).unwrap();
    assert_eq!(report.inserted, 1);
    let merged_turns = dst
        .query_turn_stats(None, &ResolvedFilter::default(), 10)
        .unwrap();
    assert_eq!(merged_turns.len(), 1);
    assert_eq!(merged_turns[0].turn_count, 1);
    assert_eq!(merged_turns[0].max_duration_ms, 12_345);

    // 3. Even if an on-disk Cursor composer fails to parse during the
    //    CURSOR_TURN_DURATION_REVISION pass, its corrupt turn row is cleaned.
    let cdir = TempDir::new().unwrap();
    let gs = cdir.path().join("globalStorage");
    fs::create_dir_all(&gs).unwrap();
    let vscdb = gs.join("state.vscdb");
    {
        let db = Connection::open(&vscdb).unwrap();
        db.execute(
            "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO cursorDiskKV VALUES ('composerData:bad-json', '{not-valid-json')",
            [],
        )
        .unwrap();
    }
    let fail_db = dir.path().join("fail-reparse.db");
    {
        let _ = IndexStore::open_at(&fail_db).unwrap();
        let raw = Connection::open(&fail_db).unwrap();
        let vpath = vscdb.join("bad-json").to_string_lossy().into_owned();
        raw.execute(
            "INSERT INTO sessions (project_name, file_path, file_size, file_mtime, session_id, duration_ms, message_count, indexed_at, provider, present_on_disk)
             VALUES ('/broken/proj', ?1, 10, 10, 'bad-json', 1000, 1, 1767199444, 'cursor', 1)",
            [&vpath],
        )
        .unwrap();
        let sid = raw.last_insert_rowid();
        raw.execute(
            "INSERT INTO turn_durations (session_rowid, turn_number, duration_ms, timestamp) VALUES (?1, 1, 1767139279414, '2025-12-31T16:41:50.411Z')",
            [sid],
        )
        .unwrap();
    }
    let mut fail_idx = IndexStore::open_at(&fail_db).unwrap();
    let providers = vec![Provider::Cursor(CursorProvider::at(
        cdir.path().to_path_buf(),
    ))];
    fail_idx.ensure_fresh(&providers).unwrap();
    let remaining = fail_idx
        .query_turn_stats(None, &ResolvedFilter::default(), 10)
        .unwrap();
    assert!(
        remaining.is_empty(),
        "corrupt turn on unparseable Cursor composer must still be removed: {remaining:?}"
    );
}
