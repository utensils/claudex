use rusqlite::Connection;
use scriber::filter::ResolvedFilter;
use scriber::index::IndexStore;
use scriber::providers::{Provider, codex::CodexProvider};
use std::fs;

const ROOT: &str = "019e6c47-f2f4-7dc0-a22f-c053a99c0777";
const CHILD: &str = "019e6c6c-47bd-7d60-b5d4-34de398f1437";

fn transcript(id: &str, parent: Option<&str>, input: u64) -> String {
    let mut meta = serde_json::json!({"id":id,"cwd":"/repo"});
    if let Some(parent) = parent {
        meta["forked_from_id"] = parent.into();
    }
    [
        serde_json::json!({"type":"session_meta","payload":meta}),
        serde_json::json!({"type":"turn_context","payload":{"model":"gpt-5.6-sol"}}),
        serde_json::json!({"type":"event_msg","payload":{"type":"token_count","info":{
            "total_token_usage":{"input_tokens":9_000_000,"output_tokens":400_000},
            "last_token_usage":{"input_tokens":input,"cached_input_tokens":100,"output_tokens":50}
        }}}),
    ]
    .iter()
    .map(|r| format!("{r}\n"))
    .collect()
}

#[test]
fn archive_and_compression_moves_keep_row_identity_and_forks_additive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::create_dir_all(root.join("archived_sessions")).unwrap();
    let path = root.join(format!("sessions/rollout-2026-05-27T00-00-00-{ROOT}.jsonl"));
    fs::write(&path, transcript(ROOT, None, 1000)).unwrap();
    let child_path = root.join(format!(
        "sessions/rollout-2026-05-27T00-01-00-{CHILD}.jsonl"
    ));
    // Some historical children contain a parent's metadata ID. The rollout
    // filename is the authoritative child identity, even with inherited totals.
    fs::write(&child_path, transcript(ROOT, Some(ROOT), 2000)).unwrap();
    let providers = [Provider::Codex(CodexProvider::at(root.to_path_buf()))];
    let db = root.join("index.db");
    let mut idx = IndexStore::open_at(&db).unwrap();
    idx.sync_now(&providers).unwrap();
    let conn = Connection::open(&db).unwrap();
    let rowid: i64 = conn
        .query_row(
            "SELECT id FROM sessions WHERE session_id = ?",
            [ROOT],
            |r| r.get(0),
        )
        .unwrap();
    let archived = root
        .join("archived_sessions")
        .join(path.file_name().unwrap());
    fs::rename(&path, &archived).unwrap();
    idx.sync_now(&providers).unwrap();
    let compressed = archived.with_extension("jsonl.zst");
    fs::write(
        &compressed,
        zstd::stream::encode_all(fs::read(&archived).unwrap().as_slice(), 1).unwrap(),
    )
    .unwrap();
    fs::remove_file(&archived).unwrap();
    idx.sync_now(&providers).unwrap();
    idx.ensure_pr_links_fresh(&providers).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sessions WHERE superseded_by IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        conn.query_row(
            "SELECT id FROM sessions WHERE session_id = ?",
            [ROOT],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        rowid
    );
    let cost = idx
        .query_cost_summary(None, &ResolvedFilter::default())
        .unwrap();
    assert_eq!(cost.input_tokens, 2800);
    assert_eq!(cost.cache_read_tokens, 200);
    assert_eq!(cost.output_tokens, 100);
    // A fresh index reads compressed archives without any retained plaintext.
    let mut fresh = IndexStore::open_at(&root.join("fresh.db")).unwrap();
    fresh.sync_now(&providers).unwrap();
    assert_eq!(
        fresh
            .query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        2800
    );
}

#[test]
fn retained_legacy_copies_reconcile_by_filename_without_collapsing_children() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("sessions")).unwrap();
    for (id, input) in [(ROOT, 1000), (CHILD, 2000)] {
        fs::write(
            root.join(format!("sessions/rollout-2026-05-27T00-00-00-{id}.jsonl")),
            transcript(id, None, input),
        )
        .unwrap();
    }
    let db = root.join("index.db");
    let mut idx = IndexStore::open_at(&db).unwrap();
    idx.sync_now(&[Provider::Codex(CodexProvider::at(root.to_path_buf()))])
        .unwrap();
    drop(idx);
    let conn = Connection::open(&db).unwrap();
    // Create a legacy archive copy and a child misidentified by copied metadata.
    conn.execute("INSERT INTO sessions (file_path,project_name,session_id,provider,indexed_at,present_on_disk,file_size,file_mtime) SELECT file_path || '.zst',project_name,session_id,provider,indexed_at,0,0,0 FROM sessions WHERE session_id = ?", [ROOT]).unwrap();
    conn.execute(
        "UPDATE sessions SET session_id = ?, source_key = NULL, present_on_disk = 0",
        [ROOT],
    )
    .unwrap();
    conn.execute("DELETE FROM meta WHERE key = 'codex_identity_revision'", [])
        .unwrap();
    let zst_id: i64 = conn
        .query_row(
            "SELECT id FROM sessions WHERE file_path LIKE '%.zst'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let marker = "unique retained copy marker";
    let blob = zstd::bulk::compress(marker.as_bytes(), 3).unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, message_type, timestamp, content_zstd) VALUES (?, 1, 0, ?)",
        rusqlite::params![zst_id, blob],
    )
    .unwrap();
    let msg_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO messages_fts (rowid, content) VALUES (?, ?)",
        rusqlite::params![msg_id, marker],
    )
    .unwrap();
    fs::remove_dir_all(root.join("sessions")).unwrap();
    let idx = IndexStore::open_at(&db).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM messages_fts WHERE content MATCH '\"unique retained copy marker\"'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );

    assert_eq!(
        conn.query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sessions WHERE superseded_by IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        2800
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sessions WHERE session_id = ?",
            [CHILD],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn claude_mixed_speed_prices_only_tagged_tokens_and_survives_repricing() {
    use scriber::providers::claude::ClaudeProvider;
    use scriber::store::SessionStore;
    let temp = tempfile::tempdir().unwrap();
    let projects = temp.path().join("projects");
    fs::create_dir_all(projects.join("-repo")).unwrap();
    let path = projects.join("-repo/session.jsonl");
    let mut text = String::new();
    for speed in ["standard", "fast"] {
        text.push_str(&format!("{}\n", serde_json::json!({"type":"assistant","sessionId":"s","message":{
            "model":"claude-opus-5-5","usage":{"input_tokens":1_000_000,"output_tokens":1_000_000,"speed":speed},"content":[]
        }})));
    }
    fs::write(&path, text).unwrap();
    let db = temp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db).unwrap();
    idx.sync_now(&[Provider::Claude(ClaudeProvider::at(SessionStore::at(
        projects,
    )))])
    .unwrap();
    let cost = idx
        .query_cost_summary(None, &ResolvedFilter::default())
        .unwrap()
        .cost_usd;
    assert!((cost - 72.0).abs() < 1e-9); // $24 standard + $48 fast
    let direct = scriber::parser::parse_session(&path).unwrap();
    assert!((direct.cost_usd() - cost).abs() < 1e-9);
    drop(idx);
    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE token_usage SET cost_usd = 999", [])
        .unwrap();
    conn.execute(
        "UPDATE meta SET value = '0' WHERE key = 'pricing_revision'",
        [],
    )
    .unwrap();
    fs::remove_file(path).unwrap();
    let idx = IndexStore::open_at(&db).unwrap();
    assert!(
        (idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .cost_usd
            - cost)
            .abs()
            < 1e-9
    );
}

#[test]
fn corrupt_or_stale_compressed_copy_cannot_hide_complete_plaintext() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::create_dir_all(root.join("archived_sessions")).unwrap();
    let filename = format!("rollout-2026-05-27T00-00-00-{ROOT}.jsonl");
    fs::write(
        root.join("sessions").join(&filename),
        transcript(ROOT, None, 2000),
    )
    .unwrap();
    let archive = root
        .join("archived_sessions")
        .join(&filename)
        .with_extension("jsonl.zst");
    fs::write(&archive, b"not a zstd stream").unwrap();
    let providers = [Provider::Codex(CodexProvider::at(root.to_path_buf()))];
    let mut idx = IndexStore::open_at(&root.join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    assert_eq!(
        idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        1900
    );
    fs::write(
        &archive,
        zstd::stream::encode_all(transcript(ROOT, None, 1000).as_bytes(), 1).unwrap(),
    )
    .unwrap();
    idx.sync_now(&providers).unwrap();
    idx.sync_now(&providers).unwrap();
    assert_eq!(
        idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        1900
    );
    assert_eq!(
        idx.query_sessions(None, None, &ResolvedFilter::default(), 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(idx.query_session_matches(ROOT, None).unwrap().len(), 1);
    let conn = Connection::open(root.join("index.db")).unwrap();
    assert_eq!(
        conn.query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn simultaneous_archive_copies_cannot_overwrite_one_another() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::create_dir_all(root.join("archived_sessions")).unwrap();
    let filename = format!("rollout-2026-05-27T00-00-00-{ROOT}.jsonl");
    let live = root.join("sessions").join(&filename);
    fs::write(&live, transcript(ROOT, None, 2000)).unwrap();
    let providers = [Provider::Codex(CodexProvider::at(root.to_path_buf()))];
    let mut idx = IndexStore::open_at(&root.join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    let archive = root.join("archived_sessions").join(&filename);
    fs::rename(&live, &archive).unwrap();
    fs::write(
        archive.with_extension("jsonl.zst"),
        zstd::stream::encode_all(transcript(ROOT, None, 1000).as_bytes(), 1).unwrap(),
    )
    .unwrap();
    idx.sync_now(&providers).unwrap();
    assert_eq!(
        idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        1900
    );
}

#[test]
fn stale_archive_import_keeps_larger_retained_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("sessions")).unwrap();
    fs::create_dir_all(root.join("archived_sessions")).unwrap();
    let filename = format!("rollout-2026-05-27T00-00-00-{ROOT}.jsonl");
    let live = root.join("sessions").join(&filename);
    fs::write(&live, transcript(ROOT, None, 2000)).unwrap();
    let providers = [Provider::Codex(CodexProvider::at(root.to_path_buf()))];
    let mut idx = IndexStore::open_at(&root.join("index.db")).unwrap();
    idx.sync_now(&providers).unwrap();
    fs::remove_file(&live).unwrap();
    fs::write(
        root.join("archived_sessions").join(filename),
        transcript(ROOT, None, 1000),
    )
    .unwrap();
    idx.sync_now(&providers).unwrap();
    let on_disk = ResolvedFilter {
        on_disk_only: true,
        ..Default::default()
    };
    assert_eq!(
        idx.query_sessions(None, None, &on_disk, 10).unwrap().len(),
        0
    );
    assert_eq!(
        idx.query_cost_summary(None, &ResolvedFilter::default())
            .unwrap()
            .input_tokens,
        1900
    );
}

#[test]
fn cache_write_coverage_follows_selected_usage_and_numeric_replay_identity() {
    use scriber::types::CacheWriteCoverage;
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("sessions");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-05-27T00-00-00-{ROOT}.jsonl"));
    let event = |n: i64, last: serde_json::Value| {
        json!({
            "type":"event_msg","timestamp":"2026-05-27T00:00:01Z",
            "payload":{"type":"token_count","info":{
                "total_token_usage":{"input_tokens":n,"cache_write_input_tokens":90},
                "last_token_usage":last
            }}
        })
    };
    let rows = [
        json!({"type":"session_meta","payload":{"id":ROOT,"cwd":"/repo"}}),
        json!({"type":"token_usage_record","payload":{"model":"gpt-6.3-astra","usage":{"input_tokens":999,"cache_write_input_tokens":888}}}),
        event(100, json!({"input_tokens":100,"cached_input_tokens":30})),
        event(
            100,
            json!({"input_tokens":100,"cached_input_tokens":30,"cache_write_input_tokens":0}),
        ),
        event(100, json!({"input_tokens":100,"cached_input_tokens":30})),
        event(
            200,
            json!({"input_tokens":100,"input_tokens_details":{"cache_write_tokens":50}}),
        ),
        event(
            300,
            json!({"input_tokens":100,"cache_write_input_tokens":null}),
        ),
        event(
            400,
            json!({"input_tokens":100,"cache_write_input_tokens":"0"}),
        ),
        event(
            500,
            json!({"input_tokens":100,"cache_write_input_tokens":20}),
        ),
    ];
    fs::write(
        &path,
        rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )
    .unwrap();
    let db = tmp.path().join("index.db");
    let mut idx = IndexStore::open_at(&db).unwrap();
    idx.sync_now(&[Provider::Codex(CodexProvider::at(tmp.path().to_owned()))])
        .unwrap();
    drop(idx);

    let idx = IndexStore::open_at(&db).unwrap();
    let f = ResolvedFilter::default();
    let cost = idx.query_cost_summary(None, &f).unwrap();
    let coverage = CacheWriteCoverage {
        reported: 2,
        unreported: 3,
        unknown: 0,
    };
    assert_eq!(cost.cache_write_coverage, coverage);
    assert_eq!(
        (
            cost.input_tokens,
            cost.cache_read_tokens,
            cost.cache_creation_tokens
        ),
        (450, 30, 20)
    );
    assert_eq!(
        idx.query_summary(&f).unwrap().cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_cost_by_provider(None, &f).unwrap()[0].cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_cost_by_project(None, &f, 10).unwrap()[0].cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_cost_per_session(None, &f, 10).unwrap()[0].cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_projects(None, &f, 10).unwrap()[0].cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_model_usage(None, &f).unwrap()[0].cache_write_coverage,
        coverage
    );
    assert_eq!(
        idx.query_timeline(&f, false, 10).unwrap()[0].cache_write_coverage,
        coverage
    );
    let detail = idx
        .query_session_detail(&path.to_string_lossy())
        .unwrap()
        .unwrap();
    assert_eq!(detail.cache_write_coverage, coverage);
    assert_eq!(detail.model_usage[0].cache_write_coverage, coverage);

    let mut dest = IndexStore::open_at(&tmp.path().join("dest.db")).unwrap();
    dest.merge_from(&db).unwrap();
    assert_eq!(
        dest.query_cost_summary(None, &f)
            .unwrap()
            .cache_write_coverage,
        coverage
    );

    // In a legacy rollout the write tokens may still be in gross input.
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "UPDATE token_usage SET cache_write_reported=NULL,
        cache_write_unreported=NULL, input_tokens=470, cache_creation_tokens=0, cost_usd=0;",
    )
    .unwrap();
    let mut idx = idx;
    let providers = [Provider::Codex(CodexProvider::at(tmp.path().to_owned()))];
    assert_eq!(idx.sync_now(&providers).unwrap(), 1);
    assert_eq!(idx.sync_now(&providers).unwrap(), 0);
    let repaired = idx.query_cost_summary(None, &f).unwrap();
    assert_eq!(repaired.cache_write_coverage, coverage);
    assert_eq!(repaired.input_tokens, 450);
    assert_eq!(repaired.cache_creation_tokens, 20);
    assert_eq!(repaired.cost_usd, cost.cost_usd);
}
