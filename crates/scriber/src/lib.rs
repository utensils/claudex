use std::path::PathBuf;

use anyhow::{Context, Result};

pub mod api;
pub mod config;
pub mod filter;
pub mod index;
pub mod parser;
pub mod plan;
pub mod project;
pub mod providers;
pub mod stats;
pub mod store;
pub mod time_utils;
pub mod types;

/// Returns the scriber state directory, creating it if missing.
///
/// Defaults to `~/.scriber`. Override with `SCRIBER_DIR` (or the legacy
/// `CLAUDEX_DIR` fallback) — useful for sandboxed CI, read-only `$HOME`, or
/// parallel databases during development.
///
/// If neither override is set, `~/.scriber` does not exist yet, and a legacy
/// `~/.claudex` directory exists, `scriber_dir` atomically renames
/// `~/.claudex` → `~/.scriber` and leaves a `~/.claudex -> .scriber` symlink
/// so retained session history and `config.json` migrate with zero data loss.
pub fn scriber_dir() -> Result<PathBuf> {
    let dir = if let Some(val) = std::env::var_os("SCRIBER_DIR")
        && !val.is_empty()
    {
        PathBuf::from(val)
    } else if let Some(val) = std::env::var_os("CLAUDEX_DIR")
        && !val.is_empty()
    {
        PathBuf::from(val)
    } else {
        let home = dirs::home_dir().context("could not find home directory")?;
        migrate_legacy_state_dir(&home)
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn migrate_legacy_state_dir(home: &std::path::Path) -> PathBuf {
    let target = home.join(".scriber");
    if target.exists() {
        return target;
    }
    let legacy = home.join(".claudex");
    let Ok(meta) = std::fs::symlink_metadata(&legacy) else {
        return target;
    };
    if meta.file_type().is_symlink() {
        // Skip dangling post-migration `.claudex -> .scriber` links, but preserve
        // user-managed symlinks (e.g. dotfiles/external volume) by pointing
        // `~/.scriber` at the same destination.
        if let Ok(dest) = std::fs::read_link(&legacy)
            && dest != std::path::Path::new(".scriber")
            && legacy.is_dir()
        {
            #[cfg(unix)]
            {
                if std::os::unix::fs::symlink(&dest, &target).is_ok() {
                    return target;
                }
            }
            return legacy;
        }
        return target;
    }
    if !meta.is_dir() {
        return target;
    }
    match std::fs::rename(&legacy, &target) {
        Ok(()) => {
            #[cfg(unix)]
            {
                let _ = std::os::unix::fs::symlink(".scriber", &legacy);
            }
            target
        }
        Err(_) => {
            // Another concurrent scriber process may have completed the rename.
            if target.exists() { target } else { legacy }
        }
    }
}

// Env-var override tests live in tests/cli_tests.rs — they spawn a subprocess
// with `SCRIBER_DIR` set, which avoids racing with other lib-level tests that
// call `scriber_dir()` in the same process.
