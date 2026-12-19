//! Integration tests for `IndexStore` query methods.
//!
//! Each test builds a tiny project tree in a TempDir, syncs the index, then
//! asserts against one or more query methods. Uses `SessionStore::at` and
//! `IndexStore::open_at` so tests don't race on `$HOME`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Duration, Local};
use rusqlite::{Connection, params};
use scriber::filter::ResolvedFilter;
use scriber::index::{IndexStore, SearchFtsOptions};
use scriber::providers::{
    ClaudeProvider, CodexProvider, CopilotProvider, CopilotVscodeProvider, OpenClawProvider,
    PiProvider, Provider,
};
use scriber::store::SessionStore;
use tempfile::TempDir;

/// The unfiltered (all-providers, no date/model) filter used by query tests.
fn all() -> ResolvedFilter {
    ResolvedFilter::default()
}

/// Wrap a `projects` directory in the single-Claude-provider set the index sync
/// methods now expect.
fn claude_providers(projects: PathBuf) -> Vec<Provider> {
    vec![Provider::Claude(ClaudeProvider::at(SessionStore::at(
        projects,
    )))]
}

fn codex_providers(codex: PathBuf) -> Vec<Provider> {
    vec![Provider::Codex(CodexProvider::at(codex))]
}

fn pi_providers(agent: PathBuf) -> Vec<Provider> {
    vec![Provider::Pi(PiProvider::at(agent))]
}

fn openclaw_providers(state: PathBuf) -> Vec<Provider> {
    vec![Provider::OpenClaw(OpenClawProvider::at(state))]
}

fn copilot_providers(base: PathBuf) -> Vec<Provider> {
    vec![Provider::Copilot(CopilotProvider::at(base))]
}

fn copilot_vscode_providers(user_dir: PathBuf) -> Vec<Provider> {
    vec![Provider::CopilotVscode(CopilotVscodeProvider::at(user_dir))]
}

/// Write a JSONL session file under `<projects>/<encoded_project>/<session>.jsonl`.
fn write_session(projects: &Path, encoded_project: &str, session: &str, lines: &[&str]) -> PathBuf {
    let dir = projects.join(encoded_project);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{session}.jsonl"));
    write_jsonl(&path, lines)
}

fn write_jsonl(path: &Path, lines: &[&str]) -> PathBuf {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut f = fs::File::create(path).unwrap();
    for line in lines {
        writeln!(f, "{line}").unwrap();
    }
    f.flush().unwrap();
    path.to_path_buf()
}

/// Build a fixture with three projects and two sessions each, exercising
/// usage/thinking/turn-duration/tool-use/pr-link/file-history records.
fn build_fixture() -> (TempDir, Vec<Provider>, IndexStore) {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");

    // Project A — two sessions with Bash + Edit tools on Opus
    write_session(
        &projects,
        "-Users-test-Projects-alpha",
        "sess-a1",
        &[
            r#"{"type":"user","sessionId":"sess-a1","timestamp":"2026-04-10T10:00:00Z","message":{"content":"hello alpha"}}"#,
            r#"{"type":"assistant","sessionId":"sess-a1","timestamp":"2026-04-10T10:01:00Z","message":{"model":"claude-opus-4-6","stop_reason":"end_turn","usage":{"input_tokens":1000,"output_tokens":500,"cache_creation_input_tokens":200,"cache_read_input_tokens":5000},"content":[{"type":"tool_use","name":"Bash","id":"t1","input":{}},{"type":"text","text":"ok"}]}}"#,
            r#"{"type":"assistant","sessionId":"sess-a1","timestamp":"2026-04-10T10:02:00Z","message":{"model":"claude-opus-4-6","stop_reason":"end_turn","usage":{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":10,"cache_read_input_tokens":1000},"content":[{"type":"tool_use","name":"Edit","id":"t2","input":{}},{"type":"thinking","text":"..."}]}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":5000,"timestamp":"2026-04-10T10:01:30Z","sessionId":"sess-a1"}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":10000,"timestamp":"2026-04-10T10:02:30Z","sessionId":"sess-a1"}"#,
            r#"{"type":"file-history-snapshot","snapshot":{"messageId":"m1","trackedFileBackups":{"src/a.rs":{"backupFileName":"x","version":1}},"timestamp":"2026-04-10T10:02:00Z"}}"#,
            r#"{"type":"pr-link","prNumber":7,"prUrl":"https://github.com/org/alpha/pull/7","prRepository":"org/alpha","timestamp":"2026-04-10T10:03:00Z","sessionId":"sess-a1"}"#,
        ],
    );
    write_session(
        &projects,
        "-Users-test-Projects-alpha",
        "sess-a2",
        &[
            r#"{"type":"user","sessionId":"sess-a2","timestamp":"2026-04-11T09:00:00Z","message":{"content":"search for foo"}}"#,
            r#"{"type":"assistant","sessionId":"sess-a2","timestamp":"2026-04-11T09:00:05Z","message":{"model":"claude-opus-4-6","stop_reason":"end_turn","usage":{"input_tokens":50,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":500},"content":[{"type":"tool_use","name":"Grep","id":"t3","input":{}},{"type":"text","text":"foo result"}]}}"#,
        ],
    );

    // Project B — Sonnet session with a different tool mix
    write_session(
        &projects,
        "-Users-test-Projects-beta",
        "sess-b1",
        &[
            r#"{"type":"user","sessionId":"sess-b1","timestamp":"2026-04-12T12:00:00Z","message":{"content":"refactor"}}"#,
            r#"{"type":"assistant","sessionId":"sess-b1","timestamp":"2026-04-12T12:00:10Z","message":{"model":"claude-sonnet-4-6","stop_reason":"end_turn","usage":{"input_tokens":200,"output_tokens":80,"cache_creation_input_tokens":0,"cache_read_input_tokens":100},"content":[{"type":"tool_use","name":"Read","id":"t4","input":{}},{"type":"tool_use","name":"Edit","id":"t5","input":{}},{"type":"text","text":"done"}]}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":20000,"timestamp":"2026-04-12T12:00:20Z","sessionId":"sess-b1"}"#,
        ],
    );

    // Project C — empty-ish session to exercise edge cases
    write_session(
        &projects,
        "-Users-test-Projects-gamma",
        "sess-c1",
        &[
            r#"{"type":"user","sessionId":"sess-c1","timestamp":"2026-04-13T00:00:00Z","message":{"content":"ping"}}"#,
        ],
    );

    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    (tmp, providers, idx)
}

#[test]
fn sync_now_indexes_every_session() {
    let (_tmp, _store, idx) = build_fixture();
    // 2 sessions in alpha + 1 in beta + 1 in gamma = 4
    let rows = idx.query_sessions(None, None, &all(), 100).unwrap();
    assert_eq!(rows.len(), 4);
}

#[test]
fn sync_indexes_subagent_transcripts_and_rolls_up_parent_reports() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    let encoded = "-Users-test-Projects-agents";

    let parent_path = write_session(
        &projects,
        encoded,
        "parent-1",
        &[
            r#"{"type":"user","sessionId":"parent-1","timestamp":"2026-04-10T10:00:00Z","message":{"content":"delegate work"}}"#,
            r#"{"type":"assistant","sessionId":"parent-1","timestamp":"2026-04-10T10:01:00Z","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":100,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"content":[{"type":"tool_use","name":"Task","id":"t1","input":{}},{"type":"text","text":"started subagent"}]}}"#,
        ],
    );
    write_jsonl(
        &projects
            .join(encoded)
            .join("parent-1/subagents/workflows/run-1/agent-child.jsonl"),
        &[
            r#"{"type":"user","isSidechain":true,"sessionId":"child-1","timestamp":"2026-04-10T10:02:00Z","message":{"content":"subagent prompt"}}"#,
            r#"{"type":"assistant","isSidechain":true,"sessionId":"child-1","timestamp":"2026-04-10T10:03:00Z","message":{"model":"claude-opus-4-6","usage":{"input_tokens":900,"output_tokens":80,"cache_creation_input_tokens":10,"cache_read_input_tokens":50},"content":[{"type":"tool_use","name":"Edit","id":"t2","input":{}},{"type":"text","text":"Authenticated the dev app from a subagent"}]}}"#,
            r#"{"type":"file-history-snapshot","isSidechain":true,"snapshot":{"trackedFileBackups":{"src/subagent.rs":{"backupFileName":"x"}}},"timestamp":"2026-04-10T10:03:10Z"}"#,
        ],
    );
    write_jsonl(
        &projects
            .join(encoded)
            .join("parent-1/subagents/workflows/run-1/journal.jsonl"),
        &[r#"{"type":"started","agentId":"agent-child"}"#],
    );

    let store = SessionStore::at(projects);
    let files = store.all_session_files(None).unwrap();
    assert_eq!(files.len(), 2, "journal.jsonl must not be discovered");

    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    let providers = vec![Provider::Claude(ClaudeProvider::at(store))];
    idx.sync_now(&providers).unwrap();

    let indexed_sessions = idx.query_sessions(None, None, &all(), 10).unwrap();
    assert_eq!(indexed_sessions.len(), 2);

    let filter = all();
    let hits = idx
        .search_fts(SearchFtsOptions {
            query: "Authenticated the dev app",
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
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id.as_deref(), Some("child-1"));

    let cost_rows = idx.query_cost_per_session(None, &all(), 10).unwrap();
    assert_eq!(cost_rows.len(), 1);
    assert_eq!(cost_rows[0].session_id.as_deref(), Some("parent-1"));
    assert_eq!(cost_rows[0].input_tokens, 1000);
    assert_eq!(cost_rows[0].output_tokens, 100);

    let tools = idx.query_tools_per_session(None, &all(), 10).unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].session_id.as_deref(), Some("parent-1"));
    assert_eq!(tools[0].tools.get("Task"), Some(&1));
    assert_eq!(tools[0].tools.get("Edit"), Some(&1));

    let detail = idx
        .query_session_detail(&parent_path.to_string_lossy())
        .unwrap()
        .expect("parent detail");
    assert_eq!(detail.message_count, 4);
    assert_eq!(detail.input_tokens, 1000);
    assert_eq!(detail.output_tokens, 100);
    assert!(
        detail
            .files_modified
            .contains(&"src/subagent.rs".to_string())
    );
    assert_eq!(detail.subagent_files.len(), 1);
    assert!(detail.subagent_files[0].ends_with("agent-child.jsonl"));
}

#[test]
fn query_sessions_filters_by_project() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx
        .query_sessions(Some("alpha"), None, &all(), 100)
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.project_name.contains("alpha")));
}

#[test]
fn query_sessions_respects_limit() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_sessions(None, None, &all(), 2).unwrap();
    assert_eq!(rows.len(), 2);
}

#[test]
fn query_cost_by_project_aggregates_token_usage() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_cost_by_project(None, &all(), 100).unwrap();
    assert_eq!(rows.len(), 3); // alpha, beta, gamma

    let alpha = rows.iter().find(|r| r.project.contains("alpha")).unwrap();
    // alpha: sess-a1 (1000+100) + sess-a2 (50) = 1150 input
    assert_eq!(alpha.input_tokens, 1150);
    assert_eq!(alpha.output_tokens, 570); // 500 + 50 + 20
    assert_eq!(alpha.session_count, 2);
    assert!(alpha.models.iter().any(|m| m == "Opus"));
    assert!(alpha.cost_usd > 0.0);
}

#[test]
fn query_cost_per_session_returns_rows_for_sessions_with_usage() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_cost_per_session(None, &all(), 100).unwrap();
    // gamma has no assistant message (no token usage) so it's filtered out;
    // the three sessions with tokens should all show up.
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.session_id.is_some()));
    // Sorted by cost descending.
    for w in rows.windows(2) {
        assert!(w[0].cost_usd >= w[1].cost_usd);
    }
}

#[test]
fn query_cost_summary_matches_model_totals_regardless_of_limit() {
    let (_tmp, _store, idx) = build_fixture();

    // The grand total is the single source of truth for `cost`'s TOTAL row.
    // It must equal what `models` sums (raw SUM(token_usage.cost_usd)) and be
    // independent of any per-project display limit.
    let summary = idx.query_cost_summary(None, &all()).unwrap();
    let model_total: f64 = idx
        .query_model_usage(None, &all())
        .unwrap()
        .iter()
        .map(|r| r.cost_usd)
        .sum();
    assert!((summary.cost_usd - model_total).abs() < 1e-9);

    // Population alignment (the zero-usage gamma project is the trap): the
    // by-project caption/TOTAL counts must match the rows actually displayed by
    // `query_cost_by_project` (LEFT JOIN — gamma's $0 row is shown), while
    // `usage_session_count` matches the token-bearing rows of
    // `query_cost_per_session` (gamma excluded).
    let rows = idx.query_cost_by_project(None, &all(), 100).unwrap();
    let per_session = idx.query_cost_per_session(None, &all(), 100).unwrap();
    let row_sessions: i64 = rows.iter().map(|r| r.session_count).sum();
    assert_eq!(summary.project_count as usize, rows.len()); // 3: alpha, beta, gamma
    assert_eq!(summary.session_count, row_sessions); // 4: TOTAL Sessions == sum of rows
    assert_eq!(summary.usage_session_count as usize, per_session.len()); // 3 token-bearing
    assert_eq!(summary.session_count, 4);
    assert_eq!(summary.project_count, 3);
    assert_eq!(summary.usage_session_count, 3);

    // Token columns aggregate every session, matching the unlimited by-project
    // sums (limit=100 returns all rows here).
    let row_input: i64 = rows.iter().map(|r| r.input_tokens).sum();
    let row_cost: f64 = rows.iter().map(|r| r.cost_usd).sum();
    assert_eq!(summary.input_tokens, row_input);
    assert!((summary.cost_usd - row_cost).abs() < 1e-9);

    // Limit-invariance: a limit of 1 truncates the displayed rows but the
    // summary is unchanged.
    let limited = idx.query_cost_by_project(None, &all(), 1).unwrap();
    assert_eq!(limited.len(), 1);
    assert!(
        (idx.query_cost_summary(None, &all()).unwrap().cost_usd - summary.cost_usd).abs() < 1e-9
    );
}

#[test]
fn query_tools_aggregate_counts_tool_invocations() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_tools_aggregate(None, &all(), 100).unwrap();
    let counts: std::collections::HashMap<_, _> = rows
        .iter()
        .map(|r| (r.tool_name.clone(), r.count))
        .collect();
    assert_eq!(counts.get("Bash"), Some(&1));
    assert_eq!(counts.get("Edit"), Some(&2)); // alpha + beta
    assert_eq!(counts.get("Grep"), Some(&1));
    assert_eq!(counts.get("Read"), Some(&1));
}

#[test]
fn query_tools_per_session_breaks_down_by_session() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_tools_per_session(None, &all(), 100).unwrap();
    // Only sessions with tools — gamma has none.
    assert_eq!(rows.len(), 3);
    let sess_a1 = rows
        .iter()
        .find(|r| r.session_id.as_deref() == Some("sess-a1"))
        .unwrap();
    assert_eq!(sess_a1.tools.get("Bash"), Some(&1));
    assert_eq!(sess_a1.tools.get("Edit"), Some(&1));
}

#[test]
fn search_fts_finds_terms_in_user_messages() {
    let (_tmp, _store, idx) = build_fixture();
    let filter = all();
    let hits = idx
        .search_fts(SearchFtsOptions {
            query: "foo",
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
    assert!(
        hits.iter().any(|h| h.snippet.contains("foo")),
        "got: {hits:?}",
        hits = hits.iter().map(|h| h.snippet.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn search_fts_filters_by_project() {
    let (_tmp, _store, idx) = build_fixture();
    let filter = all();
    let hits = idx
        .search_fts(SearchFtsOptions {
            query: "foo",
            project_filter: Some("alpha"),
            filter: &filter,
            role_filter: None,
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 0,
            limit: 10,
        })
        .unwrap();
    assert!(!hits.is_empty(), "expected hits for 'foo' in alpha");
    assert!(hits.iter().all(|h| h.project_name.contains("alpha")));

    let empty = idx
        .search_fts(SearchFtsOptions {
            query: "foo",
            project_filter: Some("beta"),
            filter: &filter,
            role_filter: None,
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 0,
            limit: 10,
        })
        .unwrap();
    assert!(empty.is_empty(), "beta has no 'foo' messages");
}

#[test]
fn search_fts_respects_limit() {
    let (_tmp, _store, idx) = build_fixture();
    let filter = all();
    // sess-a2 has TWO messages containing "foo" ("search for foo" and "foo result")
    let all_hits = idx
        .search_fts(SearchFtsOptions {
            query: "foo",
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
    assert_eq!(all_hits.len(), 2, "fixture should produce 2 'foo' hits");

    let limited = idx
        .search_fts(SearchFtsOptions {
            query: "foo",
            project_filter: None,
            filter: &filter,
            role_filter: None,
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 0,
            limit: 1,
        })
        .unwrap();
    assert_eq!(limited.len(), 1, "limit=1 must cap 2 hits to exactly 1");
}

#[test]
fn query_turn_stats_returns_percentiles() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_turn_stats(None, &all(), 100).unwrap();
    let alpha = rows.iter().find(|r| r.project.contains("alpha")).unwrap();
    // alpha has turn_durations [5000, 10000]
    assert_eq!(alpha.turn_count, 2);
    assert!(alpha.max_duration_ms >= 10000);
    assert!(alpha.avg_duration_ms > 0.0);
    assert!(alpha.p50_duration_ms > 0.0);
}

#[test]
fn query_timeline_turn_average_is_weighted_by_turn_count() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    write_session(
        &projects,
        "-Users-test-Projects-weighted",
        "sess-one-turn",
        &[
            r#"{"type":"user","sessionId":"sess-one-turn","timestamp":"2026-05-01T10:00:00Z","message":{"content":"one"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":1000,"timestamp":"2026-05-01T10:01:00Z","sessionId":"sess-one-turn"}"#,
        ],
    );
    write_session(
        &projects,
        "-Users-test-Projects-weighted",
        "sess-three-turns",
        &[
            r#"{"type":"user","sessionId":"sess-three-turns","timestamp":"2026-05-01T11:00:00Z","message":{"content":"three"}}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":9000,"timestamp":"2026-05-01T11:01:00Z","sessionId":"sess-three-turns"}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":9000,"timestamp":"2026-05-01T11:02:00Z","sessionId":"sess-three-turns"}"#,
            r#"{"type":"system","subtype":"turn_duration","durationMs":9000,"timestamp":"2026-05-01T11:03:00Z","sessionId":"sess-three-turns"}"#,
        ],
    );
    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();

    let rows = idx.query_timeline(&all(), false, 10).unwrap();
    let row = rows.iter().find(|r| r.bucket == "2026-05-01").unwrap();
    let avg = row.avg_turn_duration_ms.unwrap();
    assert!(
        (avg - 7000.0).abs() < 0.001,
        "expected weighted turn average, got {avg}"
    );
}

#[test]
fn query_pr_links_returns_unique_links() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_pr_links(None, &all(), 100).unwrap();
    // Only alpha has a pr-link.
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].pr_number, 7);
    assert_eq!(rows[0].pr_repository, "org/alpha");
}

#[test]
fn codex_exec_wrapper_inherits_model_from_single_forked_child() {
    let tmp = TempDir::new().unwrap();
    let codex = tmp.path().join(".codex");
    write_jsonl(
        &codex.join("sessions/2026/05/30/rollout-2026-05-30T00-00-00-parent.jsonl"),
        &[
            r#"{"timestamp":"2026-05-30T00:00:00Z","type":"session_meta","payload":{"id":"parent","cwd":"/repo","originator":"codex_exec","source":"exec","model_provider":"openai"}}"#,
            r#"{"timestamp":"2026-05-30T00:00:05Z","type":"event_msg","payload":{"type":"entered_review_mode"}}"#,
            r#"{"timestamp":"2026-05-30T00:00:10Z","type":"event_msg","payload":{"type":"task_started"}}"#,
        ],
    );
    write_jsonl(
        &codex.join("sessions/2026/05/30/rollout-2026-05-30T00-01-00-child.jsonl"),
        &[
            r#"{"timestamp":"2026-05-30T00:01:00Z","type":"session_meta","payload":{"id":"child","forked_from_id":"parent","cwd":"/repo","originator":"codex_exec","source":{"subagent":"review"},"model_provider":"openai"}}"#,
            r#"{"timestamp":"2026-05-30T00:01:30Z","type":"turn_context","payload":{"model":"gpt-5.5"}}"#,
            r#"{"timestamp":"2026-05-30T00:02:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":2,"output_tokens":5}}}}"#,
        ],
    );

    let providers = codex_providers(codex);
    let db_path = tmp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.sync_now(&providers).unwrap();

    let rows = idx.query_sessions(None, None, &all(), 10).unwrap();
    let parent = rows
        .iter()
        .find(|row| row.session_id.as_deref() == Some("parent"))
        .unwrap();
    assert_eq!(parent.model.as_deref(), Some("gpt-5.5"));
    let child = rows
        .iter()
        .find(|row| row.session_id.as_deref() == Some("child"))
        .unwrap();
    assert_eq!(child.model.as_deref(), Some("gpt-5.5"));
    drop(idx);

    // Simulate an older index that had already seen both files but had not
    // persisted `forked_from_id`; opening the DB repairs it without a rebuild.
    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "UPDATE sessions SET model = NULL WHERE provider = 'codex' AND session_id = 'parent'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET parent_session_id = NULL WHERE provider = 'codex' AND session_id = 'child'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('codex_fork_model_revision', '0')",
        [],
    )
    .unwrap();
    drop(conn);

    let idx = IndexStore::open_at(&db_path).unwrap();
    let rows = idx.query_sessions(None, None, &all(), 10).unwrap();
    let parent = rows
        .iter()
        .find(|row| row.session_id.as_deref() == Some("parent"))
        .unwrap();
    assert_eq!(parent.model.as_deref(), Some("gpt-5.5"));
}

#[test]
fn codex_token_revision_reindexes_unchanged_cumulative_transcripts() {
    let tmp = TempDir::new().unwrap();
    let codex = tmp.path().join(".codex");
    write_jsonl(
        &codex.join("sessions/2026/08/11/rollout-2026-08-11T00-00-00-resumed.jsonl"),
        &[
            r#"{"timestamp":"2026-08-11T00:00:00Z","type":"session_meta","payload":{"id":"resumed","cwd":"/repo"}}"#,
            r#"{"timestamp":"2026-08-11T00:00:01Z","type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
            r#"{"timestamp":"2026-08-11T00:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000000,"cached_input_tokens":900000,"output_tokens":50000},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50}}}}"#,
            r#"{"timestamp":"2026-08-11T00:02:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1002000,"cached_input_tokens":901500,"output_tokens":50100},"last_token_usage":{"input_tokens":2000,"cached_input_tokens":1500,"output_tokens":100}}}}"#,
        ],
    );

    let db_path = tmp.path().join("index.db");
    let providers = codex_providers(codex.clone());
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);
    let row = idx
        .query_cost_by_project(None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(row.input_tokens, 700);
    assert_eq!(row.output_tokens, 150);
    assert_eq!(row.cache_read_tokens, 2300);
    drop(idx);

    // Simulate an index produced by the old cumulative-total derivation. The
    // revision bump must repair it even though the transcript file is unchanged.
    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "UPDATE token_usage SET input_tokens = 100500, output_tokens = 50100, cache_read_tokens = 901500",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('codex_token_usage_revision', '0')",
        [],
    )
    .unwrap();
    drop(conn);

    let mut idx = IndexStore::open_at(&db_path).unwrap();
    assert_eq!(idx.sync_now(&codex_providers(codex)).unwrap(), 1);
    let row = idx
        .query_cost_by_project(None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(row.input_tokens, 700);
    assert_eq!(row.output_tokens, 150);
    assert_eq!(row.cache_read_tokens, 2300);
}

#[test]
fn codex_cost_queries_sum_independent_forks() {
    let tmp = TempDir::new().unwrap();
    let codex = tmp.path().join(".codex");
    for (name, id, parent, input, cached, output) in [
        ("root", "root", None, 1_000, 800, 50),
        ("resume", "resume", Some("root"), 2_000, 1_500, 100),
    ] {
        let parent_field = parent
            .map(|p| format!(r#", "forked_from_id":"{p}""#))
            .unwrap_or_default();
        let meta = format!(
            r#"{{"timestamp":"2026-08-11T00:00:00Z","type":"session_meta","payload":{{"id":"{id}","cwd":"/repo"{parent_field}}}}}"#
        );
        let usage = format!(
            r#"{{"timestamp":"2026-08-11T00:01:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}}}}}}}}"#
        );
        write_jsonl(
            &codex.join(format!(
                "sessions/2026/08/11/rollout-2026-08-11T00-00-00-{name}.jsonl"
            )),
            &[
                &meta,
                r#"{"timestamp":"2026-08-11T00:00:01Z","type":"turn_context","payload":{"model":"gpt-5.6-sol"}}"#,
                &usage,
            ],
        );
    }

    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&codex_providers(codex)).unwrap();

    let project = idx
        .query_cost_by_project(None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(project.session_count, 2);
    assert_eq!(project.input_tokens, 700);
    assert_eq!(project.output_tokens, 150);
    assert_eq!(project.cache_read_tokens, 2300);

    let summary = idx.query_cost_summary(None, &all()).unwrap();
    assert_eq!(summary.input_tokens, 700);
    assert_eq!(summary.output_tokens, 150);
    assert_eq!(summary.cache_read_tokens, 2300);
    let model_cost: f64 = idx
        .query_model_usage(None, &all())
        .unwrap()
        .iter()
        .map(|row| row.cost_usd)
        .sum();
    assert!((summary.cost_usd - model_cost).abs() < 1e-9);
}

#[test]
fn claude_project_revision_repairs_lossy_encoded_paths() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    write_session(
        &projects,
        "-Users-test-Projects-nyc-real-estate",
        "session-1",
        &[
            r#"{"type":"user","sessionId":"session-1","cwd":"/Users/test/Projects/nyc-real-estate","timestamp":"2026-08-11T00:00:00Z","message":{"content":"hi"}}"#,
            r#"{"type":"assistant","sessionId":"session-1","cwd":"/Users/test/Projects/nyc-real-estate","timestamp":"2026-08-11T00:00:01Z","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":5},"content":[]}}"#,
        ],
    );

    let db_path = tmp.path().join("index.db");
    let providers = claude_providers(projects.clone());
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);
    drop(idx);

    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "UPDATE sessions SET project_name = '/Users/test/Projects/nyc/real/estate'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('claude_project_path_revision', '0')",
        [],
    )
    .unwrap();
    drop(conn);

    let mut idx = IndexStore::open_at(&db_path).unwrap();
    assert_eq!(idx.sync_now(&claude_providers(projects)).unwrap(), 1);
    let row = idx
        .query_cost_by_project(None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(row.project, "/Users/test/Projects/nyc-real-estate");
}

#[test]
fn claude_sync_prefers_resolved_existing_repo_over_stale_cwd() {
    let tmp = TempDir::new().unwrap();
    let real_project = tmp.path().join("nyc-real-estate");
    fs::create_dir(&real_project).unwrap();
    let encoded = real_project
        .to_string_lossy()
        .replace("/.", "--")
        .replace('/', "-");
    let projects = tmp.path().join("claude-projects");
    let stale_cwd = real_project.to_string_lossy().replace('-', "/");
    let user = format!(
        r#"{{"type":"user","sessionId":"session-1","cwd":"{stale_cwd}","timestamp":"2026-08-11T00:00:00Z","message":{{"content":"hi"}}}}"#
    );
    let assistant = format!(
        r#"{{"type":"assistant","sessionId":"session-1","cwd":"{stale_cwd}","timestamp":"2026-08-11T00:00:01Z","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":10,"output_tokens":5}},"content":[]}}}}"#
    );
    write_session(&projects, &encoded, "session-1", &[&user, &assistant]);

    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&claude_providers(projects)).unwrap();
    let row = idx
        .query_cost_by_project(None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(row.project, real_project.to_string_lossy());
}

#[test]
fn claude_project_revision_repairs_retained_off_disk_rows() {
    let tmp = TempDir::new().unwrap();
    let real_project = tmp.path().join("nyc-real-estate");
    fs::create_dir(&real_project).unwrap();
    let encoded = real_project
        .to_string_lossy()
        .replace("/.", "--")
        .replace('/', "-");
    let projects = tmp.path().join("claude-projects");
    let transcript = write_session(
        &projects,
        &encoded,
        "session-1",
        &[
            r#"{"type":"user","sessionId":"session-1","timestamp":"2026-08-11T00:00:00Z","message":{"content":"hi"}}"#,
        ],
    );
    let db_path = tmp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.sync_now(&claude_providers(projects.clone())).unwrap();
    fs::remove_file(transcript).unwrap();
    idx.sync_now(&claude_providers(projects.clone())).unwrap();
    drop(idx);

    let conn = Connection::open(&db_path).unwrap();
    conn.execute("UPDATE sessions SET project_name = '/wrong/path'", [])
        .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('claude_project_path_revision', '0')",
        [],
    )
    .unwrap();
    drop(conn);

    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.sync_now(&claude_providers(projects)).unwrap();
    let row = idx
        .query_sessions(None, None, &all(), 10)
        .unwrap()
        .remove(0);
    assert_eq!(row.project_name, real_project.to_string_lossy());
    assert!(!row.present_on_disk);
}

#[test]
fn pr_link_backfill_repairs_provider_rows_without_full_rebuild() {
    let tmp = TempDir::new().unwrap();
    let codex = tmp.path().join(".codex");
    write_jsonl(
        &codex.join("sessions/2026/05/30/rollout-2026-05-30T00-00-00-codex-pr.jsonl"),
        &[
            r#"{"timestamp":"2026-05-30T00:00:00Z","type":"session_meta","payload":{"id":"codex-pr","cwd":"/repo"}}"#,
            r#"{"timestamp":"2026-05-30T00:01:00Z","type":"event_msg","payload":{"type":"exec_command_end","command":"gh pr create --fill","stdout":"https://github.com/utensils/scriber/pull/38\n"}}"#,
            r#"{"timestamp":"2026-05-30T00:02:00Z","type":"event_msg","payload":{"type":"exec_command_end","command":["sed","-n","1,20p","SKILL.md"],"stdout":"example: gh pr view https://github.com/org/repo/pull/123\n"}}"#,
            r#"{"timestamp":"2026-05-30T00:03:00Z","type":"response_item","payload":{"type":"function_call_output","call_id":"search","output":"src/providers/pr.rs: text contains ::git-create-pr https://github.com/utensils/scriber/pull/1"}}"#,
            r#"{"timestamp":"2026-05-30T00:04:00Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"c1","arguments":"{\"cmd\":\"gh pr view\"}"}}"#,
            r#"{"timestamp":"2026-05-30T00:05:00Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"https://github.com/utensils/aethon/pull/167"}}"#,
            r#"{"timestamp":"2026-05-30T00:06:00Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Opened https://github.com/utensils/ptywright/pull/14"}]}}"#,
        ],
    );
    let providers = codex_providers(codex);
    let db_path = tmp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.sync_now(&providers).unwrap();
    assert_eq!(idx.query_pr_links(None, &all(), 100).unwrap().len(), 3);
    drop(idx);

    let conn = Connection::open(&db_path).unwrap();
    conn.execute("DELETE FROM pr_links", []).unwrap();
    conn.execute(
        "INSERT INTO pr_links (session_rowid, pr_number, pr_url, pr_repository, timestamp)
         SELECT id, 123, 'https://github.com/org/repo/pull/123', 'org/repo', 'bad'
         FROM sessions WHERE provider = 'codex'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('pr_link_derivation_revision:codex', ?)",
        params!["0"],
    )
    .unwrap();
    drop(conn);

    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.ensure_pr_links_fresh(&providers).unwrap();
    let rows = idx.query_pr_links(None, &all(), 100).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter().find(|row| row.pr_number == 38).unwrap().pr_url,
        "https://github.com/utensils/scriber/pull/38"
    );
    assert!(
        rows.iter()
            .any(|row| row.pr_url == "https://github.com/utensils/aethon/pull/167")
    );
    assert!(
        rows.iter()
            .any(|row| row.pr_url == "https://github.com/utensils/ptywright/pull/14")
    );
}

#[test]
fn pi_pr_link_backfill_ignores_bash_execution_output_without_command() {
    let tmp = TempDir::new().unwrap();
    let agent = tmp.path().join(".pi/agent");
    write_jsonl(
        &agent.join("sessions/--repo--/2026-05-30T00-00-00Z_sess-pi-pr.jsonl"),
        &[
            r#"{"type":"session","version":3,"id":"sess-pi-pr","timestamp":"2026-05-30T00:00:00Z","cwd":"/repo"}"#,
            r#"{"type":"message","id":"a1","timestamp":"2026-05-30T00:01:00Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"gh pr create --fill"}}],"provider":"anthropic","model":"claude-3-opus","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}},"stopReason":"toolUse"}}"#,
            r#"{"type":"message","id":"t1","timestamp":"2026-05-30T00:02:00Z","message":{"role":"toolResult","toolCallId":"c1","toolName":"bash","content":[{"type":"text","text":"https://github.com/utensils/scriber/pull/39"}],"isError":false}}"#,
            r#"{"type":"message","id":"b1","timestamp":"2026-05-30T00:03:00Z","message":{"role":"bashExecution","output":"docs mention gh pr view https://github.com/utensils/scriber/pull/1"}}"#,
            r#"{"type":"message","id":"b2","timestamp":"2026-05-30T00:04:00Z","message":{"role":"bashExecution","command":"gh pr view","output":"https://github.com/utensils/ptywright/pull/14"}}"#,
            r#"{"type":"message","id":"a2","timestamp":"2026-05-30T00:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"Opened https://github.com/utensils/aethon/pull/168"}],"provider":"anthropic","model":"claude-3-opus","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}},"stopReason":"stop"}}"#,
        ],
    );
    let providers = pi_providers(agent);
    let db_path = tmp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.sync_now(&providers).unwrap();
    drop(idx);

    let conn = Connection::open(&db_path).unwrap();
    conn.execute("DELETE FROM pr_links", []).unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('pr_link_derivation_revision:pi', ?)",
        params!["0"],
    )
    .unwrap();
    drop(conn);

    let mut idx = IndexStore::open_at(&db_path).unwrap();
    idx.ensure_pr_links_fresh(&providers).unwrap();
    let rows = idx.query_pr_links(None, &all(), 100).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter().find(|row| row.pr_number == 39).unwrap().pr_url,
        "https://github.com/utensils/scriber/pull/39"
    );
    assert!(
        rows.iter()
            .any(|row| row.pr_url == "https://github.com/utensils/ptywright/pull/14")
    );
    assert!(
        rows.iter()
            .any(|row| row.pr_url == "https://github.com/utensils/aethon/pull/168")
    );
}

#[test]
fn query_file_mods_returns_file_counts() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_file_mods(None, None, &all(), 100).unwrap();
    assert!(rows.iter().any(|r| r.file_path == "src/a.rs"));
    let src_a = rows.iter().find(|r| r.file_path == "src/a.rs").unwrap();
    assert_eq!(src_a.distinct_session_count, 1);
    assert!(src_a.top_project.as_deref().unwrap_or("").contains("alpha"));
}

#[test]
fn query_model_usage_groups_by_model_family() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx.query_model_usage(None, &all()).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| !r.model.is_empty()));
    let models: Vec<_> = rows.iter().map(|r| r.model.as_str()).collect();
    assert!(models.iter().any(|m| m.contains("opus")));
    assert!(models.iter().any(|m| m.contains("sonnet")));
}

#[test]
fn query_summary_reports_totals() {
    let (_tmp, _store, idx) = build_fixture();
    let data = idx.query_summary(&all()).unwrap();
    assert_eq!(data.total_sessions, 4);
    assert!(data.total_cost > 0.0);
    assert_eq!(data.pr_count, 1);
    // file-modified-count is distinct files
    assert!(data.files_modified_count >= 1);
    // top projects should include alpha
    assert!(data.top_projects.iter().any(|(p, _)| p.contains("alpha")));
    // top tools should include Edit (count 2)
    assert!(data.top_tools.iter().any(|(t, _)| t == "Edit"));
}

#[test]
fn query_summary_counts_sessions_active_today_by_last_timestamp() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    let now = Local::now();
    let yesterday = now - Duration::days(1);
    write_session(
        &projects,
        "-Users-test-Projects-active",
        "sess-active-today",
        &[
            &format!(
                r#"{{"type":"user","sessionId":"sess-active-today","timestamp":"{}","message":{{"content":"started yesterday"}}}}"#,
                yesterday.to_rfc3339()
            ),
            &format!(
                r#"{{"type":"assistant","sessionId":"sess-active-today","timestamp":"{}","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}},"content":[{{"type":"text","text":"active today"}}]}}}}"#,
                now.to_rfc3339()
            ),
        ],
    );

    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    let data = idx.query_summary(&all()).unwrap();
    assert_eq!(data.total_sessions, 1);
    assert_eq!(data.sessions_today, 1);
}

#[test]
fn query_summary_counts_sessions_active_this_week_by_last_timestamp() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    let now = Local::now();
    let days_since_monday = now.weekday().num_days_from_monday() as i64;
    let before_week = now - Duration::days(days_since_monday + 1);
    write_session(
        &projects,
        "-Users-test-Projects-active-week",
        "sess-active-week",
        &[
            &format!(
                r#"{{"type":"user","sessionId":"sess-active-week","timestamp":"{}","message":{{"content":"started before week"}}}}"#,
                before_week.to_rfc3339()
            ),
            &format!(
                r#"{{"type":"assistant","sessionId":"sess-active-week","timestamp":"{}","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}},"content":[{{"type":"text","text":"active this week"}}]}}}}"#,
                now.to_rfc3339()
            ),
        ],
    );

    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    let data = idx.query_summary(&all()).unwrap();
    assert_eq!(data.total_sessions, 1);
    assert_eq!(data.sessions_this_week, 1);
    assert!(data.week_cost > 0.0);
}

#[test]
fn ensure_fresh_is_noop_within_staleness_window() {
    let (tmp, providers, mut idx) = build_fixture();
    let before = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    // Write a brand-new session on disk after the fresh sync.
    write_session(
        &tmp.path().join("projects"),
        "-Users-test-Projects-alpha",
        "sess-after-sync",
        &[
            r#"{"type":"user","sessionId":"sess-after-sync","timestamp":"2026-04-15T00:00:00Z","message":{"content":"unindexed yet"}}"#,
        ],
    );
    // Because the index synced < 300s ago, ensure_fresh must be a genuine no-op.
    idx.ensure_fresh(&providers).unwrap();
    let after = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    assert_eq!(
        before, after,
        "ensure_fresh must skip disk scan within staleness window"
    );
    // Explicit sync_now picks up the new session immediately.
    idx.sync_now(&providers).unwrap();
    assert_eq!(
        idx.query_sessions(None, None, &all(), 100).unwrap().len(),
        before + 1
    );
}

#[test]
fn force_rebuild_wipes_and_reindexes() {
    let (tmp, providers, mut idx) = build_fixture();
    let before = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    // Delete one session file and sync so it becomes a retained off-disk row.
    fs::remove_file(
        tmp.path()
            .join("projects/-Users-test-Projects-gamma/sess-c1.jsonl"),
    )
    .unwrap();
    idx.sync_now(&providers).unwrap();
    assert_eq!(
        idx.query_sessions(None, None, &all(), 100).unwrap().len(),
        before,
        "sync_now must retain deleted session"
    );

    // force_rebuild is the only destructive path and must drop the retained row.
    let indexed = idx.force_rebuild(&providers).unwrap();
    let after = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    assert_eq!(after, before - 1);
    assert_eq!(indexed, after);
}

#[test]
fn sync_now_is_idempotent() {
    let (_tmp, providers, mut idx) = build_fixture();
    let before = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    idx.sync_now(&providers).unwrap();
    idx.sync_now(&providers).unwrap();
    let after = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    assert_eq!(before, after);
}

#[test]
fn sync_picks_up_new_sessions() {
    let (tmp, providers, mut idx) = build_fixture();
    let before = idx.query_sessions(None, None, &all(), 100).unwrap().len();

    // Add a fresh session to an existing project.
    write_session(
        &tmp.path().join("projects"),
        "-Users-test-Projects-alpha",
        "sess-a3",
        &[
            r#"{"type":"user","sessionId":"sess-a3","timestamp":"2026-04-14T00:00:00Z","message":{"content":"new thing"}}"#,
        ],
    );

    idx.sync_now(&providers).unwrap();
    let after = idx.query_sessions(None, None, &all(), 100).unwrap().len();
    assert_eq!(after, before + 1);
}

#[test]
fn openclaw_source_key_reuses_trajectory_row_when_transcript_appears() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("index.db");
    let state = tmp.path().join(".openclaw");
    let sessions = state.join("agents/main/sessions");
    write_jsonl(
        &sessions.join("sess-open.trajectory.jsonl"),
        &[
            r#"{"traceSchema":"openclaw-trajectory","schemaVersion":1,"traceId":"sess-open","source":"runtime","type":"model.completed","ts":"2026-05-30T00:00:00Z","seq":1,"sessionId":"sess-open","workspaceDir":"/repo/traj","provider":"openai","modelId":"gpt-5.2","data":{"assistantText":"trajectory","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.01}}}}"#,
        ],
    );
    let providers = openclaw_providers(state.clone());
    let mut idx = IndexStore::open_at(&db).unwrap();
    idx.sync_now(&providers).unwrap();

    let first_row: i64 = {
        let conn = Connection::open(&db).unwrap();
        conn.query_row(
            "SELECT id FROM sessions WHERE provider = 'openclaw' AND source_key = 'agent:main:session:sess-open'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };

    write_jsonl(
        &sessions.join("sess-open.jsonl"),
        &[
            r#"{"type":"session","version":3,"id":"sess-open","timestamp":"2026-05-30T00:00:00Z","cwd":"/repo/classic"}"#,
        ],
    );
    idx.sync_now(&providers).unwrap();

    let conn = Connection::open(&db).unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE provider = 'openclaw' AND source_key = 'agent:main:session:sess-open'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let row_id: i64 = conn
        .query_row(
            "SELECT id FROM sessions WHERE provider = 'openclaw' AND source_key = 'agent:main:session:sess-open'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let path: String = conn
        .query_row(
            "SELECT file_path FROM sessions WHERE id = ?",
            params![row_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(row_id, first_row);
    assert!(path.ends_with("sess-open.jsonl"), "{path}");
    let cost: f64 = conn
        .query_row(
            "SELECT COALESCE(SUM(cost_usd), 0) FROM token_usage WHERE session_id = ?",
            params![row_id],
            |row| row.get(0),
        )
        .unwrap();
    let fts_hits: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages_fts f JOIN messages m ON m.id = f.rowid
             WHERE m.session_id = ? AND messages_fts MATCH 'trajectory'",
            params![row_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cost, 0.01);
    assert_eq!(fts_hits, 1);
}

#[test]
fn query_sessions_filters_by_touched_file() {
    let (_tmp, _store, idx) = build_fixture();
    let rows = idx
        .query_sessions(None, Some("src/a.rs"), &all(), 100)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id.as_deref(), Some("sess-a1"));
}

#[test]
fn query_session_detail_returns_rich_metrics() {
    let (_tmp, _store, idx) = build_fixture();
    let session = idx.query_sessions(Some("alpha"), None, &all(), 10).unwrap();
    let file_path = session
        .iter()
        .find(|row| row.session_id.as_deref() == Some("sess-a1"))
        .map(|row| row.file_path.clone())
        .unwrap();
    let detail = idx
        .query_session_detail(&file_path)
        .unwrap()
        .expect("session detail");
    assert_eq!(detail.project, "/Users/test/Projects/alpha");
    assert_eq!(detail.message_count, 3);
    assert!(detail.cost_usd > 0.0);
    assert_eq!(detail.thinking_block_count, 1);
    assert_eq!(detail.files_modified, vec!["src/a.rs"]);
    assert!(!detail.tools.is_empty());
    assert!(!detail.pr_links.is_empty());
    assert!(!detail.stop_reasons.is_empty());
}

#[test]
fn mixed_model_sessions_are_split_in_token_usage_and_aggregated_per_session() {
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    write_session(
        &projects,
        "-Users-test-Projects-mixed",
        "sess-mixed",
        &[
            r#"{"type":"user","sessionId":"sess-mixed","timestamp":"2026-04-10T10:00:00Z","message":{"content":"do it"}}"#,
            r#"{"type":"assistant","sessionId":"sess-mixed","timestamp":"2026-04-10T10:01:00Z","message":{"model":"claude-opus-4-6","usage":{"input_tokens":100,"output_tokens":20,"cache_creation_input_tokens":10,"cache_read_input_tokens":50},"content":[{"type":"text","text":"opus"}]}}"#,
            r#"{"type":"assistant","sessionId":"sess-mixed","timestamp":"2026-04-10T10:02:00Z","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":200,"output_tokens":40,"cache_creation_input_tokens":5,"cache_read_input_tokens":25},"content":[{"type":"text","text":"sonnet"}]}}"#,
        ],
    );

    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();

    let rows = idx.query_cost_per_session(None, &all(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].input_tokens, 300);
    assert_eq!(rows[0].output_tokens, 60);
    assert_eq!(rows[0].cache_creation_tokens, 15);
    assert_eq!(rows[0].cache_read_tokens, 75);
    assert_eq!(rows[0].models.len(), 2);

    let models = idx.query_model_usage(None, &all()).unwrap();
    assert_eq!(models.len(), 2);
    assert!(models.iter().any(|m| m.model.contains("opus")));
    assert!(models.iter().any(|m| m.model.contains("sonnet")));
}

#[test]
fn zero_token_model_rows_are_skipped() {
    // Mixed-model session where one model records only zero-token assistant
    // messages. The real model should still show up; the zero-token model
    // must not pollute per-model aggregates.
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    write_session(
        &projects,
        "-Users-test-Projects-zero",
        "sess-zero",
        &[
            r#"{"type":"user","sessionId":"sess-zero","timestamp":"2026-04-10T10:00:00Z","message":{"content":"hi"}}"#,
            r#"{"type":"assistant","sessionId":"sess-zero","timestamp":"2026-04-10T10:01:00Z","message":{"model":"claude-opus-4-6","usage":{"input_tokens":100,"output_tokens":20,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"content":[{"type":"text","text":"real"}]}}"#,
            r#"{"type":"assistant","sessionId":"sess-zero","timestamp":"2026-04-10T10:02:00Z","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"content":[{"type":"text","text":"empty"}]}}"#,
        ],
    );

    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();

    let models = idx.query_model_usage(None, &all()).unwrap();
    assert_eq!(models.len(), 1);
    assert!(models[0].model.contains("opus"));
}

#[test]
fn copilot_sync_prices_tokens_from_rate_card() {
    let tmp = TempDir::new().unwrap();
    let copilot = tmp.path().join(".copilot");
    write_jsonl(
        &copilot.join("session-state/aaaaaaaa-1111-0000-0000-000000000001/events.jsonl"),
        &[
            r#"{"type":"session.start","data":{"sessionId":"cop-1","selectedModel":"claude-sonnet-4.6","context":{"cwd":"/repo"}},"timestamp":"2026-06-11T10:00:00Z"}"#,
            r#"{"type":"user.message","data":{"content":"hello copilot"},"timestamp":"2026-06-11T10:00:01Z"}"#,
            r#"{"type":"assistant.message","data":{"model":"claude-sonnet-4.6","content":"done"},"timestamp":"2026-06-11T10:00:05Z"}"#,
            r#"{"type":"session.shutdown","data":{"totalPremiumRequests":1,"modelMetrics":{"claude-sonnet-4.6":{"requests":{"count":1},"usage":{"inputTokens":1000000,"outputTokens":100000,"cacheReadTokens":0,"cacheWriteTokens":0}}}},"timestamp":"2026-06-11T10:01:00Z"}"#,
        ],
    );

    let providers = copilot_providers(copilot);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();

    let rows = idx.query_cost_per_session(None, &all(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].provider, "copilot");
    assert_eq!(rows[0].input_tokens, 1_000_000);
    // Sonnet tier: $3/M input + $15/M output → 1M in + 100k out = $4.50.
    assert!(
        (rows[0].cost_usd - 4.5).abs() < 1e-6,
        "expected rate-card pricing, got {}",
        rows[0].cost_usd
    );
}

#[test]
fn copilot_vscode_token_less_sessions_keep_model_rows() {
    let tmp = TempDir::new().unwrap();
    let user_dir = tmp.path().join("Code/User");
    let dir = user_dir.join("workspaceStorage/hash1/chatSessions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        user_dir.join("workspaceStorage/hash1/workspace.json"),
        r#"{"folder":"file:///Users/me/proj"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("vsc-1.json"),
        r#"{"version":3,"sessionId":"vsc-1","creationDate":1769763926111,"lastMessageDate":1769763999999,"requests":[{"message":{"text":"hi"},"modelId":"copilot/claude-sonnet-4.5","timestamp":1769763934260,"response":[{"value":"hello"}]}]}"#,
    )
    .unwrap();

    let providers = copilot_vscode_providers(user_dir);
    let mut idx = IndexStore::open_at(&tmp.path().join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();

    // Token-less sessions still materialize their model rows ($0, computed) so
    // `scriber models` and `--model` filtering can see them.
    let models = idx.query_model_usage(None, &all()).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model, "claude-sonnet-4.5");
    assert_eq!(models[0].input_tokens + models[0].output_tokens, 0);
    assert_eq!(models[0].cost_usd, 0.0);

    let filter = ResolvedFilter {
        model: Some("sonnet".into()),
        ..ResolvedFilter::default()
    };
    let sessions = idx.query_sessions(None, None, &filter, 10).unwrap();
    assert_eq!(sessions.len(), 1, "--model must match token-less sessions");
    assert_eq!(sessions[0].provider, "copilot-vscode");
    assert_eq!(sessions[0].project_name, "/Users/me/proj");
}

#[test]
fn concurrent_ensure_fresh_and_sync_now_never_hit_unique_constraint() {
    use std::sync::{Arc, Barrier};

    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    for i in 0..20 {
        let sid = format!("sess-race-{i:02}");
        let u = format!(
            r#"{{"type":"user","sessionId":"{sid}","timestamp":"2026-04-10T10:{i:02}:00Z","message":{{"content":"hello {i}"}}}}"#
        );
        let a = format!(
            r#"{{"type":"assistant","sessionId":"{sid}","timestamp":"2026-04-10T10:{i:02}:05Z","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":100,"output_tokens":20}},"content":[{{"type":"text","text":"reply {i}"}}]}}}}"#
        );
        write_session(&projects, "-Users-test-Projects-race", &sid, &[&u, &a]);
    }

    let db_path = tmp.path().join("index.db");
    let workers = 8;
    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::with_capacity(workers);

    for _ in 0..workers {
        let db = db_path.clone();
        let proj = projects.clone();
        let bar = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let providers = claude_providers(proj);
            bar.wait();
            let mut idx = IndexStore::open_at(&db)?;
            idx.ensure_fresh(&providers)?;
            let sessions = idx.query_sessions(None, None, &all(), 100)?;
            Ok::<usize, anyhow::Error>(sessions.len())
        }));
    }

    for h in handles {
        let count = h
            .join()
            .expect("worker panicked")
            .expect("ensure_fresh failed");
        assert_eq!(count, 20);
    }

    // Add 10 new sessions and run concurrent forced `sync_now` calls so all
    // threads attempt to write the exact same new `file_path` rows at once.
    for i in 20..30 {
        let sid = format!("sess-race-{i:02}");
        let u = format!(
            r#"{{"type":"user","sessionId":"{sid}","timestamp":"2026-04-11T10:{i:02}:00Z","message":{{"content":"hello {i}"}}}}"#
        );
        let a = format!(
            r#"{{"type":"assistant","sessionId":"{sid}","timestamp":"2026-04-11T10:{i:02}:05Z","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":100,"output_tokens":20}},"content":[{{"type":"text","text":"reply {i}"}}]}}}}"#
        );
        write_session(&projects, "-Users-test-Projects-race", &sid, &[&u, &a]);
    }

    let barrier2 = Arc::new(Barrier::new(workers));
    let mut handles2 = Vec::with_capacity(workers);
    for _ in 0..workers {
        let db = db_path.clone();
        let proj = projects.clone();
        let bar = Arc::clone(&barrier2);
        handles2.push(std::thread::spawn(move || {
            let providers = claude_providers(proj);
            let mut idx = IndexStore::open_at(&db)?;
            bar.wait();
            idx.sync_now(&providers)?;
            let sessions = idx.query_sessions(None, None, &all(), 100)?;
            Ok::<usize, anyhow::Error>(sessions.len())
        }));
    }

    for h in handles2 {
        let count = h.join().expect("worker panicked").expect("sync_now failed");
        assert_eq!(count, 30);
    }
}

#[test]
fn concurrent_open_at_upgrades_delete_mode_db_to_wal_without_busy() {
    use std::sync::{Arc, Barrier};

    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("legacy-delete.db");
    // Create a pre-existing non-WAL (DELETE journal_mode) database to exercise
    // the lock-guarded WAL transition path under heavy contention.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('schema_version', '4');",
        )
        .unwrap();
    }

    let workers = 8;
    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::with_capacity(workers);
    for _ in 0..workers {
        let db = db_path.clone();
        let bar = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            bar.wait();
            let idx = IndexStore::open_at(&db)?;
            idx.meta_set_value("concurrent_key", "ok")?;
            let val = idx.meta_get_value("concurrent_key");
            assert_eq!(val.as_deref(), Some("ok"));
            Ok::<(), anyhow::Error>(())
        }));
    }

    for h in handles {
        h.join()
            .expect("worker panicked")
            .expect("concurrent open_at on DELETE-mode DB failed");
    }

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
}

#[test]
fn cache_write_backfill_repairs_matching_usage_once_and_retains_unknowns() {
    use scriber::types::CacheWriteCoverage;
    let tmp = TempDir::new().unwrap();
    let projects = tmp.path().join("projects");
    let db = tmp.path().join("index.db");
    let providers = claude_providers(projects.clone());
    let mut idx = IndexStore::open_at(&db).unwrap();
    for (name, writes) in [
        ("positive", ",\"cache_creation_input_tokens\":10"),
        ("zero", ",\"cache_creation_input_tokens\":0"),
        ("absent", ""),
        ("offdisk", ""),
        ("richer", ""),
        ("provider", ",\"cache_creation_input_tokens\":10"),
    ] {
        write_session(
            &projects,
            "-tmp-demo",
            name,
            &[&format!(
                r#"{{"type":"assistant","sessionId":"{name}","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":100,"speed":"fast"{writes}}},"content":[{{"type":"text","text":"sample"}}]}}}}"#
            )],
        );
    }
    assert_eq!(idx.sync_now(&providers).unwrap(), 6);
    let original = idx.query_cost_summary(None, &all()).unwrap();
    drop(idx);
    fs::remove_file(projects.join("-tmp-demo/offdisk.jsonl")).unwrap();
    let conn = Connection::open(&db).unwrap();
    // Recreate v10, including a lost write counter and a richer retained copy.
    conn.execute_batch("ALTER TABLE token_usage DROP COLUMN cache_write_reported;
        ALTER TABLE token_usage DROP COLUMN cache_write_unreported;
        UPDATE meta SET value='10' WHERE key='schema_version';
        UPDATE token_usage SET cost_source='provider',cost_usd=42 WHERE session_id IN (SELECT id FROM sessions WHERE session_id='provider');
        UPDATE token_usage SET cache_creation_tokens=0, fast_usage=NULL, cost_usd=CASE WHEN cost_source='provider' THEN cost_usd ELSE 0 END WHERE cache_creation_tokens>0;
        UPDATE token_usage SET input_tokens=500 WHERE session_id IN (SELECT id FROM sessions WHERE session_id='richer');
        CREATE TRIGGER protect_messages BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'unexpected message rewrite'); END;").unwrap();
    let mut dest = IndexStore::open_at(&tmp.path().join("legacy-merge.db")).unwrap();
    dest.merge_from(&db).unwrap();
    assert_eq!(
        dest.query_cost_summary(None, &all())
            .unwrap()
            .cache_write_coverage
            .unknown,
        6
    );
    let mut idx = IndexStore::open_at(&db).unwrap();
    assert_eq!(
        idx.query_cost_summary(None, &all())
            .unwrap()
            .cache_write_coverage
            .unknown,
        6
    );
    assert_eq!(idx.sync_now(&providers).unwrap(), 4);
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
    let cost = idx.query_cost_summary(None, &all()).unwrap();
    assert_eq!(
        cost.cache_write_coverage,
        CacheWriteCoverage {
            reported: 3,
            unreported: 1,
            unknown: 2
        }
    );
    assert_eq!(cost.input_tokens, 1000);
    assert_eq!(cost.cache_creation_tokens, 20);
    assert_eq!(cost.session_count, 6);
    let provider_cost: f64 = conn
        .query_row(
            "SELECT cost_usd FROM token_usage WHERE cost_source='provider'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(provider_cost, 42.0);
    let recovered: f64 = conn.query_row("SELECT cost_usd FROM token_usage WHERE cache_creation_tokens=10 AND fast_usage IS NOT NULL AND cost_source='computed'",[],|r|r.get(0)).unwrap();
    assert!(recovered > 0.0);
    assert!((cost.cost_usd - (original.cost_usd - recovered + provider_cost)).abs() < 1e-9);
}

const LEGACY_BACKFILL_LINE: &str = r#"{"type":"assistant","sessionId":"legacy","message":{"model":"claude-sonnet-4-6","usage":{"input_tokens":100,"cache_creation_input_tokens":10},"content":[{"type":"text","text":"sample"}]}}"#;

fn meta_value(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .ok()
}

fn backfill_state(conn: &Connection) -> (Option<String>, Option<i64>, String) {
    conn.query_row(
        "SELECT s.cache_write_backfill_fp, t.cache_write_reported,
                s.file_size || ':' || s.file_mtime
         FROM sessions s JOIN token_usage t ON t.session_id = s.id
         WHERE s.session_id = 'legacy'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

/// Build a Claude index, then rewind it to a v11 database holding a legacy
/// row whose retained counters (inflated input) can never match a fresh parse.
fn legacy_v11_unmatchable_index(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let projects = tmp.path().join("projects");
    let db = tmp.path().join("index.db");
    let transcript = write_session(&projects, "-tmp-demo", "legacy", &[LEGACY_BACKFILL_LINE]);
    let mut idx = IndexStore::open_at(&db).unwrap();
    assert_eq!(
        idx.sync_now(&claude_providers(projects.clone())).unwrap(),
        1
    );
    drop(idx);
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "ALTER TABLE sessions DROP COLUMN cache_write_backfill_fp;
         UPDATE meta SET value='11' WHERE key='schema_version';
         UPDATE token_usage SET cache_write_reported=NULL, cache_write_unreported=NULL,
                                input_tokens=500;
         CREATE TRIGGER protect_messages BEFORE DELETE ON messages
             BEGIN SELECT RAISE(ABORT, 'unexpected message rewrite'); END;",
    )
    .unwrap();
    (projects, db, transcript)
}

#[test]
fn v11_database_migrates_in_place_to_v12_without_rebuild() {
    let tmp = TempDir::new().unwrap();
    let (_projects, db, _transcript) = legacy_v11_unmatchable_index(&tmp);
    let conn = Connection::open(&db).unwrap();
    let indexed_at: i64 = conn
        .query_row("SELECT indexed_at FROM sessions", [], |r| r.get(0))
        .unwrap();
    let messages_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert!(messages_before > 0);
    assert!(IndexStore::needs_upgrade_at(&db));

    // The protect_messages trigger aborts if migration rewrites any message.
    drop(IndexStore::open_at(&db).unwrap());

    assert_eq!(meta_value(&conn, "schema_version").as_deref(), Some("12"));
    let (fp, reported, _) = backfill_state(&conn);
    assert_eq!(fp, None, "migrated rows start with no backfill attempt");
    assert_eq!(reported, None, "unknown coverage must stay NULL");
    let (indexed_at_after, messages_after): (i64, i64) = conn
        .query_row(
            "SELECT (SELECT indexed_at FROM sessions), (SELECT COUNT(*) FROM messages)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(indexed_at_after, indexed_at, "no reparse during migration");
    assert_eq!(messages_after, messages_before);
    assert!(!IndexStore::needs_upgrade_at(&db));
}

#[test]
fn unmatchable_legacy_backfill_is_attempted_once_per_file_fingerprint() {
    let tmp = TempDir::new().unwrap();
    let (projects, db, _transcript) = legacy_v11_unmatchable_index(&tmp);
    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&db).unwrap();
    let conn = Connection::open(&db).unwrap();

    // First sync attempts the backfill once. Nothing matches, so coverage
    // stays unknown but the attempt is stamped with the file fingerprint.
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
    let (fp, reported, file_fp) = backfill_state(&conn);
    assert_eq!(reported, None);
    assert_eq!(fp.as_deref(), Some(file_fp.as_str()));

    // Make the retained row matchable. A re-parse would repair it, so staying
    // NULL across sync_now and a stale ensure_fresh proves the file was skipped.
    conn.execute("UPDATE token_usage SET input_tokens = 100", [])
        .unwrap();
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
    idx.meta_set_value("last_sync:claude", "0").unwrap();
    idx.ensure_fresh(&providers).unwrap();
    let (fp_after, reported, _) = backfill_state(&conn);
    assert_eq!(
        reported, None,
        "unchanged fingerprint must not be re-parsed"
    );
    assert_eq!(fp_after, fp);

    // A different recorded fingerprint means this (size, mtime) was not yet
    // attempted, so the backfill runs again and repairs the matchable row.
    conn.execute("UPDATE sessions SET cache_write_backfill_fp = 'stale'", [])
        .unwrap();
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);
    let (fp_repaired, reported, file_fp) = backfill_state(&conn);
    assert_eq!(reported, Some(1));
    assert_eq!(fp_repaired.as_deref(), Some(file_fp.as_str()));
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
}

#[test]
fn changed_legacy_transcript_is_reindexed_and_clears_backfill_stamp() {
    let tmp = TempDir::new().unwrap();
    let (projects, db, transcript) = legacy_v11_unmatchable_index(&tmp);
    let providers = claude_providers(projects);
    let mut idx = IndexStore::open_at(&db).unwrap();
    let conn = Connection::open(&db).unwrap();
    conn.execute("DROP TRIGGER protect_messages", []).unwrap();

    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
    let (fp, reported, _) = backfill_state(&conn);
    assert!(fp.is_some());
    assert_eq!(reported, None);

    // Growing the transcript changes size/mtime: normal re-indexing resumes,
    // replaces the legacy usage with reported coverage and resets the stamp.
    write_jsonl(&transcript, &[LEGACY_BACKFILL_LINE, LEGACY_BACKFILL_LINE]);
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);
    let (fp, reported, file_fp) = backfill_state(&conn);
    assert_eq!(fp, None);
    assert_eq!(reported, Some(2));
    assert!(file_fp.starts_with(&format!("{}:", fs::metadata(&transcript).unwrap().len())));
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
}
