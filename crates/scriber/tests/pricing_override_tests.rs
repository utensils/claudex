//! Isolated integration test for custom `pricing_overrides` (kept in its own
//! test binary so process-wide override mutations cannot race with other tests).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use scriber::filter::ResolvedFilter;
use scriber::index::IndexStore;
use scriber::providers::{Provider, claude::ClaudeProvider};
use scriber::store::SessionStore;
use scriber::types::{ModelPricing, set_pricing_overrides};

fn write_claude_session(root: &Path, project_dir: &str, session_id: &str, text: &str, model: &str) {
    let dir = root.join(project_dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{session_id}.jsonl"));
    let lines = [
        format!(
            r#"{{"type":"user","sessionId":"{session_id}","cwd":"/tmp/demo-repo","timestamp":"2026-12-01T10:00:00Z","message":{{"content":"{text}"}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","sessionId":"{session_id}","timestamp":"2026-12-01T10:00:05Z","message":{{"model":"{model}","stop_reason":"end_turn","content":[{{"type":"text","text":"Handled {text}"}}],"usage":{{"input_tokens":10000,"output_tokens":2000,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}}}}"#
        ),
    ];
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn custom_pricing_overrides_reprice_computed_rows_automatically() {
    let claude_root = TempDir::new().unwrap();
    let db_dir = TempDir::new().unwrap();
    write_claude_session(
        claude_root.path(),
        "-tmp-qwen-proj",
        "sess-qwen-1",
        "self-hosted qwen run",
        "qwen-3-coder-72b",
    );

    let db_path = db_dir.path().join("index.db");
    set_pricing_overrides(&BTreeMap::new());
    {
        let mut idx = IndexStore::open_at(&db_path).unwrap();
        idx.sync_now(&[Provider::Claude(ClaudeProvider::at(SessionStore::at(
            claude_root.path().to_path_buf(),
        )))])
        .unwrap();
        let before = idx.query_summary(&ResolvedFilter::default()).unwrap();
        assert_eq!(
            before.total_cost, 0.0,
            "qwen defaults to $0 without override"
        );
    }

    // Apply wildcard pricing override ($10/MTok in, $50/MTok out) and re-open DB.
    let mut overrides = BTreeMap::new();
    overrides.insert(
        "Qwen-*".to_string(),
        ModelPricing {
            input_per_mtok: 10.0,
            output_per_mtok: 50.0,
            cache_write_per_mtok: 0.0,
            cache_read_per_mtok: 0.0,
        },
    );
    set_pricing_overrides(&overrides);
    {
        let idx = IndexStore::open_at(&db_path).unwrap();
        let after = idx.query_summary(&ResolvedFilter::default()).unwrap();
        // 10_000 input @ $10/M = $0.10 + 2_000 output @ $50/M = $0.10 => $0.20
        assert!(
            (after.total_cost - 0.20).abs() < 1e-6,
            "expected $0.20 after override reprice, got {}",
            after.total_cost
        );
    }

    // Clear overrides and confirm DB reprices back to $0.
    set_pricing_overrides(&BTreeMap::new());
    let idx = IndexStore::open_at(&db_path).unwrap();
    let reset = idx.query_summary(&ResolvedFilter::default()).unwrap();
    assert_eq!(
        reset.total_cost, 0.0,
        "clearing override reprices back to $0"
    );
}
