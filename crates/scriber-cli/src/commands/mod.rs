pub mod activity;
pub mod budget;
pub mod cost;
pub mod dashboard;
pub mod export;
pub mod files;
pub mod mcp;
pub mod models;
pub mod projects;
pub mod prs;
pub mod search;
pub mod session;
pub mod sessions;
pub mod stats;
pub mod summary;
pub mod sync;
pub mod timeline;
pub mod tools;
pub mod turns;
pub mod update;
pub mod watch;

use crate::ui;
use scriber::index::IndexStore;
use scriber::providers::Provider;

/// Open the SQLite index, showing a TTY-only stderr spinner when a one-time
/// schema upgrade/compression migration is about to run so large databases
/// never appear hung.
pub fn open_index_with_progress() -> anyhow::Result<IndexStore> {
    let db_path = scriber::scriber_dir()?.join("index.db");
    let spinner = if IndexStore::needs_upgrade_at(&db_path) {
        Some(ui::Spinner::start(
            "Upgrading session index (one-time compression & worktree normalization)...",
        ))
    } else {
        None
    };
    let res = IndexStore::open();
    if let Some(s) = spinner {
        s.finish();
    }
    res
}

/// Open the SQLite index and refresh any stale providers, displaying a
/// TTY-only stderr spinner only when an upgrade or sync is actually needed
/// so warm queries stay silent and `--json` stdout is never polluted.
pub fn open_fresh_index(providers: &[Provider]) -> anyhow::Result<IndexStore> {
    let mut idx = open_index_with_progress()?;
    if idx.is_any_stale(providers) {
        let spinner = ui::Spinner::start("Syncing session index...");
        let res = idx.ensure_fresh(providers);
        spinner.finish();
        res?;
    }
    Ok(idx)
}
