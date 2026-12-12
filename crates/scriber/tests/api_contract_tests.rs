//! JSON contract stability tests for public `scriber::api` report structs,
//! streaming cursor iterators (`sessions_iter`, `search_iter`), multi-machine
//! `merge_from`, and custom `pricing_overrides`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rusqlite::{Connection, params};
use serde_json::Value;
use tempfile::TempDir;

use scriber::filter::ResolvedFilter;
use scriber::index::{IndexStore, SearchFtsOptions};
use scriber::providers::{Provider, claude::ClaudeProvider};
use scriber::store::SessionStore;

fn write_claude_session(root: &Path, project_dir: &str, session_id: &str, text: &str, model: &str) {
    let dir = root.join(project_dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{session_id}.jsonl"));
    let lines = [
        format!(
            r#"{{"type":"user","sessionId":"{session_id}","cwd":"/tmp/demo-repo","timestamp":"2026-12-01T10:00:00Z","message":{{"content":"{text}"}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","sessionId":"{session_id}","timestamp":"2026-12-01T10:00:05Z","message":{{"model":"{model}","stop_reason":"tool_use","content":[{{"type":"tool_use","name":"Bash","input":{{"command":"echo ok"}}}},{{"type":"text","text":"Handled {text}"}}],"usage":{{"input_tokens":10000,"output_tokens":2000,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}}}}"#
        ),
        format!(
            r#"{{"type":"system","subtype":"turn_duration","sessionId":"{session_id}","timestamp":"2026-12-01T10:00:06Z","durationMs":4200}}"#
        ),
    ];
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

fn object_keys(v: &Value) -> BTreeSet<String> {
    v.as_object()
        .expect("expected JSON object")
        .keys()
        .cloned()
        .collect()
}

fn assert_has_keys(label: &str, v: &Value, expected: &[&str]) {
    let actual = object_keys(v);
    for key in expected {
        assert!(
            actual.contains(*key),
            "{label} JSON contract missing key {key:?}; actual keys: {actual:?}"
        );
    }
}

#[test]
fn public_api_report_structs_preserve_json_field_contracts() {
    let claude_root = TempDir::new().unwrap();
    let state_dir = TempDir::new().unwrap();
    write_claude_session(
        claude_root.path(),
        "-tmp-demo-repo",
        "sess-contract-1",
        "contract stability check",
        "claude-sonnet-4-5-20250929",
    );

    let mut idx = IndexStore::open_at(&state_dir.path().join("index.db")).unwrap();
    idx.sync_now(&[Provider::Claude(ClaudeProvider::at(SessionStore::at(
        claude_root.path().to_path_buf(),
    )))])
    .unwrap();
    let filter = ResolvedFilter::default();

    let summary = serde_json::to_value(idx.query_summary(&filter).unwrap()).unwrap();
    assert_has_keys(
        "SummaryData",
        &summary,
        &[
            "total_sessions",
            "sessions_today",
            "sessions_this_week",
            "total_cost",
            "week_cost",
            "total_input_tokens",
            "total_output_tokens",
            "total_cache_creation",
            "total_cache_read",
            "top_projects",
            "top_tools",
            "top_stop_reasons",
            "most_recent",
            "thinking_block_count",
            "avg_turn_duration_ms",
            "median_turn_duration_ms",
            "pr_count",
            "files_modified_count",
            "model_distribution",
        ],
    );
    assert_eq!(summary["median_turn_duration_ms"].as_f64(), Some(4200.0));

    let sessions = idx.query_sessions(None, None, &filter, 10).unwrap();
    assert_eq!(sessions.len(), 1);
    let sess_json = serde_json::to_value(&sessions[0]).unwrap();
    assert_has_keys(
        "IndexedSession",
        &sess_json,
        &[
            "rowid",
            "provider",
            "project_name",
            "session_id",
            "file_path",
            "first_timestamp_ms",
            "last_timestamp_ms",
            "message_count",
            "duration_ms",
            "model",
            "present_on_disk",
        ],
    );

    let projects = idx.query_projects(None, &filter, 10).unwrap();
    assert_eq!(projects.len(), 1);
    assert_has_keys(
        "ProjectSummaryRow",
        &serde_json::to_value(&projects[0]).unwrap(),
        &[
            "project",
            "label",
            "repo_remote",
            "session_count",
            "worktree_count",
            "providers",
            "models",
            "cost_usd",
            "worktrees",
        ],
    );

    let prov_costs = idx.query_cost_by_provider(None, &filter).unwrap();
    assert_eq!(prov_costs.len(), 1);
    assert_has_keys(
        "ProviderCostRow",
        &serde_json::to_value(&prov_costs[0]).unwrap(),
        &[
            "provider",
            "session_count",
            "input_tokens",
            "output_tokens",
            "cache_creation_tokens",
            "cache_read_tokens",
            "cost_usd",
            "models",
        ],
    );

    let models = idx.query_model_usage(None, &filter).unwrap();
    assert_eq!(models.len(), 1);
    assert_has_keys(
        "ModelUsageRow",
        &serde_json::to_value(&models[0]).unwrap(),
        &[
            "model",
            "session_count",
            "input_tokens",
            "output_tokens",
            "cost_usd",
            "avg_cost_per_session_usd",
        ],
    );

    let hits = idx
        .search_fts(SearchFtsOptions {
            query: "contract",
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
    assert!(!hits.is_empty());
    assert_has_keys(
        "SearchHit",
        &serde_json::to_value(&hits[0]).unwrap(),
        &[
            "session_rowid",
            "message_rowid",
            "provider",
            "project_name",
            "session_id",
            "message_type",
            "snippet",
            "rank",
            "context_before",
            "context_after",
        ],
    );
}

#[test]
fn streaming_sessions_and_search_iterators_match_eager_queries() {
    let claude_root = TempDir::new().unwrap();
    let db_dir = TempDir::new().unwrap();
    for i in 0..12 {
        write_claude_session(
            claude_root.path(),
            "-tmp-stream-proj",
            &format!("sess-stream-{i:02}"),
            &format!("streaming needle batch item {i}"),
            "claude-sonnet-4-5-20250929",
        );
    }

    let mut idx = IndexStore::open_at(&db_dir.path().join("index.db")).unwrap();
    let providers = [Provider::Claude(ClaudeProvider::at(SessionStore::at(
        claude_root.path().to_path_buf(),
    )))];
    idx.sync_now(&providers).unwrap();

    let filter = ResolvedFilter::default();
    let eager_sessions = idx.query_sessions(None, None, &filter, 100).unwrap();
    let streamed_sessions: Vec<_> = idx
        .query_sessions_iter(None, None, &filter, None)
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(streamed_sessions.len(), 12);
    assert_eq!(eager_sessions.len(), streamed_sessions.len());
    let eager_ids: BTreeSet<_> = eager_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    let streamed_ids: BTreeSet<_> = streamed_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    assert_eq!(eager_ids, streamed_ids);

    // Limit enforcement on SessionIter.
    let limited: Vec<_> = idx
        .query_sessions_iter(None, None, &filter, Some(5))
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(limited.len(), 5);

    // SearchIter matches search_fts results and respects limit.
    let eager_hits = idx
        .search_fts(SearchFtsOptions {
            query: "needle",
            project_filter: None,
            filter: &filter,
            role_filter: Some("user"),
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 1,
            limit: 100,
        })
        .unwrap();
    let streamed_hits: Vec<_> = idx
        .search_fts_iter("needle", None, &filter, Some("user"), 1, None)
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(streamed_hits.len(), 12);
    assert_eq!(eager_hits.len(), streamed_hits.len());
    assert!(streamed_hits.iter().all(|h| !h.context_after.is_empty()));

    let limited_hits: Vec<_> = idx
        .search_fts_iter("needle", None, &filter, Some("user"), 0, Some(4))
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(limited_hits.len(), 4);
}

#[test]
fn merge_from_deduplicates_updates_richer_and_merges_legacy_v8_db() {
    let dir = TempDir::new().unwrap();
    let claude_a = dir.path().join("claude-a");
    let claude_b = dir.path().join("claude-b");

    // Machine A has sess-shared (older/smaller) and sess-only-a.
    write_claude_session(
        &claude_a,
        "-tmp-proj-a",
        "sess-only-a",
        "alpha workstation message",
        "claude-sonnet-4-5-20250929",
    );
    write_claude_session(
        &claude_a,
        "-tmp-proj-shared",
        "sess-shared",
        "initial shared turn",
        "claude-sonnet-4-5-20250929",
    );

    // Machine B has sess-only-b and a richer version of sess-shared (more messages).
    write_claude_session(
        &claude_b,
        "-tmp-proj-b",
        "sess-only-b",
        "beta laptop unique payload",
        "claude-sonnet-4-5-20250929",
    );
    let shared_b_dir = claude_b.join("-tmp-proj-shared");
    fs::create_dir_all(&shared_b_dir).unwrap();
    let shared_b_path = shared_b_dir.join("sess-shared.jsonl");
    fs::write(
        &shared_b_path,
        [
            r#"{"type":"user","sessionId":"sess-shared","cwd":"/tmp/proj-shared","timestamp":"2026-12-01T10:00:00Z","message":{"content":"initial shared turn"}}"#,
            r#"{"type":"assistant","sessionId":"sess-shared","timestamp":"2026-12-01T10:00:05Z","message":{"model":"claude-sonnet-4-5-20250929","content":[{"type":"text","text":"first reply"}],"usage":{"input_tokens":10000,"output_tokens":2000}}}"#,
            r#"{"type":"user","sessionId":"sess-shared","cwd":"/tmp/proj-shared","timestamp":"2026-12-01T11:00:00Z","message":{"content":"follow-up richer beta turn"}}"#,
            r#"{"type":"assistant","sessionId":"sess-shared","timestamp":"2026-12-01T11:00:05Z","message":{"model":"claude-sonnet-4-5-20250929","content":[{"type":"text","text":"second richer reply"}],"usage":{"input_tokens":20000,"output_tokens":4000}}}"#,
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();

    let db_a_path = dir.path().join("a.db");
    let db_b_path = dir.path().join("b.db");
    let mut idx_a = IndexStore::open_at(&db_a_path).unwrap();
    idx_a
        .sync_now(&[Provider::Claude(ClaudeProvider::at(SessionStore::at(
            claude_a,
        )))])
        .unwrap();
    let mut idx_b = IndexStore::open_at(&db_b_path).unwrap();
    idx_b
        .sync_now(&[Provider::Claude(ClaudeProvider::at(SessionStore::at(
            claude_b,
        )))])
        .unwrap();

    // Self-merge must be rejected.
    assert!(idx_a.merge_from(&db_a_path).is_err());

    // First merge: inserts sess-only-b and updates sess-shared.
    let rep1 = idx_a.merge_from(&db_b_path).unwrap();
    assert_eq!(rep1.inserted, 1);
    assert_eq!(rep1.updated, 1);
    assert_eq!(rep1.skipped, 0);
    assert!(rep1.messages_merged >= 6);

    // Second merge of the exact same DB is completely idempotent.
    let rep2 = idx_a.merge_from(&db_b_path).unwrap();
    assert_eq!(rep2.inserted, 0);
    assert_eq!(rep2.updated, 0);
    assert_eq!(rep2.skipped, 2);

    // Verify FTS search finds merged messages from both sess-only-b and updated sess-shared.
    let filter = ResolvedFilter::default();
    let hits_b = idx_a
        .search_fts(SearchFtsOptions {
            query: "beta laptop unique",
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
    // Both the user message and assistant reply ("Handled beta laptop unique payload") match.
    assert_eq!(hits_b.len(), 2);
    let hits_shared = idx_a
        .search_fts(SearchFtsOptions {
            query: "follow-up richer beta",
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
    assert_eq!(hits_shared.len(), 1);

    // Also verify merging a legacy v8 SQLite DB (plaintext `messages_fts`, no `messages` table).
    let legacy_db = dir.path().join("legacy-v8.db");
    {
        let conn = Connection::open(&legacy_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('schema_version', '8');
             CREATE TABLE sessions (
                 id INTEGER PRIMARY KEY, project_name TEXT NOT NULL, file_path TEXT NOT NULL UNIQUE,
                 file_size INTEGER NOT NULL, file_mtime INTEGER NOT NULL, session_id TEXT,
                 parent_session_id TEXT, first_timestamp INTEGER, last_timestamp INTEGER,
                 duration_ms INTEGER NOT NULL DEFAULT 0, message_count INTEGER NOT NULL DEFAULT 0,
                 model TEXT, indexed_at INTEGER NOT NULL, provider TEXT NOT NULL DEFAULT 'claude',
                 present_on_disk INTEGER NOT NULL DEFAULT 1, archived_at INTEGER, last_seen INTEGER,
                 extras TEXT, superseded_by INTEGER, source_key TEXT
             );
             CREATE TABLE token_usage (
                 session_id INTEGER NOT NULL, model TEXT, assistant_message_count INTEGER NOT NULL DEFAULT 0,
                 input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
                 cache_creation_tokens INTEGER NOT NULL DEFAULT 0, cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                 cost_usd REAL NOT NULL DEFAULT 0.0, inference_geo TEXT, speed REAL, service_tier TEXT,
                 iterations INTEGER NOT NULL DEFAULT 0, cost_source TEXT NOT NULL DEFAULT 'computed', fast_usage TEXT
             );
             CREATE TABLE messages (
                 id INTEGER PRIMARY KEY, session_id INTEGER NOT NULL, message_type INTEGER NOT NULL,
                 timestamp INTEGER, content_zstd BLOB NOT NULL
             );
             CREATE VIRTUAL TABLE messages_fts USING fts5(session_id UNINDEXED, message_type UNINDEXED, content, timestamp UNINDEXED);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, project_name, file_path, file_size, file_mtime, session_id, first_timestamp, last_timestamp, duration_ms, message_count, model, indexed_at, provider)
             VALUES (1, '/tmp/legacy-proj', '/old/legacy.jsonl', 100, 1700000000, 'sess-legacy-v8', 1700000000000, 1700000010000, 10000, 1, 'claude-sonnet-4-5-20250929', 1700000000, 'claude')",
            [],
        )
        .unwrap();
        // Real legacy v4-v8 DBs stored integer epoch ms in messages_fts.timestamp.
        conn.execute(
            "INSERT INTO messages_fts (session_id, message_type, content, timestamp) VALUES (1, 'user', 'ancient legacy claudex archive', 1700000000000)",
            params![],
        )
        .unwrap();
        // Also verify Claude subagent transcripts sharing parent sessionId stay distinct during merge.
        conn.execute(
            "INSERT INTO sessions (id, project_name, file_path, file_size, file_mtime, session_id, parent_session_id, first_timestamp, last_timestamp, duration_ms, message_count, model, indexed_at, provider)
             VALUES (2, '/tmp/legacy-proj', '/old/sess-legacy-v8/subagents/agent-1.jsonl', 80, 1700000005, 'sess-legacy-v8', 'sess-legacy-v8', 1700000001000, 1700000005000, 4000, 1, 'claude-sonnet-4-5-20250929', 1700000005, 'claude')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages_fts (session_id, message_type, content, timestamp) VALUES (2, 'assistant', 'subagent unique legacy artifact', 1700000002000)",
            params![],
        )
        .unwrap();
    }
    let rep_legacy = idx_a.merge_from(&legacy_db).unwrap();
    assert_eq!(
        rep_legacy.inserted, 2,
        "both parent and subagent must merge"
    );
    assert_eq!(rep_legacy.messages_merged, 2);
    let legacy_hits = idx_a
        .search_fts(SearchFtsOptions {
            query: "ancient legacy claudex",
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
    assert_eq!(legacy_hits.len(), 1);
    let sub_hits = idx_a
        .search_fts(SearchFtsOptions {
            query: "subagent unique legacy",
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
    assert_eq!(sub_hits.len(), 1);
}
