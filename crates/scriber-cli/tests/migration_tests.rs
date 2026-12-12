//! End-to-end tests for seamless migration from legacy `claudex` installations
//! to `scriber`: state dir migration (`~/.claudex` -> `~/.scriber`), legacy
//! `CLAUDEX_*` env fallbacks, self-migrating `claudex` binary invocation, and
//! `AGENTS.md` legacy marker replacement.

use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_scriber");

fn clean_cmd(bin: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(bin);
    for key in [
        "SCRIBER_DIR",
        "SCRIBER_CONFIG",
        "SCRIBER_COPILOT_DIR",
        "SCRIBER_VSCODE_USER_DIR",
        "CLAUDEX_DIR",
        "CLAUDEX_CONFIG",
        "CLAUDEX_COPILOT_DIR",
        "CLAUDEX_VSCODE_USER_DIR",
        "OPENCLAW_STATE_DIR",
        "OPENCLAW_TRAJECTORY_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PI_CODING_AGENT_DIR",
        "PI_CONFIG_DIR",
        "OMP_PROFILE",
        "PI_PROFILE",
        "SCRIBER_ANTIGRAVITY_DIR",
        "SCRIBER_CURSOR_DIR",
        "GOOSE_PATH_ROOT",
        "SCRIBER_ZED_DIR",
        "SCRIBER_DROID_DIR",
        "SCRIBER_KIRO_DIR",
        "VIBE_HOME",
        "SCRIBER_OPENHANDS_DIR",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("HOME", home).env("NO_COLOR", "1");
    cmd
}

#[test]
fn migrates_legacy_state_dir_atomically_and_leaves_symlink() {
    let home = TempDir::new().unwrap();
    let legacy = home.path().join(".claudex");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("sentinel.txt"), "retained-history").unwrap();

    let out = clean_cmd(Path::new(BIN), home.path())
        .args(["index", "--status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let target = home.path().join(".scriber");
    assert!(target.is_dir(), "~/.scriber should exist after migration");
    assert_eq!(
        fs::read_to_string(target.join("sentinel.txt")).unwrap(),
        "retained-history",
        "existing files in ~/.claudex must be preserved"
    );
    assert!(
        target.join("index.db").exists(),
        "index.db should live inside ~/.scriber"
    );

    #[cfg(unix)]
    {
        let meta = fs::symlink_metadata(&legacy).unwrap();
        assert!(
            meta.file_type().is_symlink(),
            "~/.claudex should become a symlink to .scriber"
        );
        assert_eq!(fs::read_link(&legacy).unwrap(), Path::new(".scriber"));
    }
}

#[test]
fn legacy_claudex_dir_env_fallback_and_scriber_dir_precedence() {
    let home = TempDir::new().unwrap();
    let legacy_state = TempDir::new().unwrap();
    let scriber_state = TempDir::new().unwrap();

    // Legacy CLAUDEX_DIR works when SCRIBER_DIR is unset.
    let out = clean_cmd(Path::new(BIN), home.path())
        .env("CLAUDEX_DIR", legacy_state.path())
        .args(["index", "--status"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(legacy_state.path().join("index.db").exists());

    // SCRIBER_DIR takes precedence over CLAUDEX_DIR when both are set.
    let out = clean_cmd(Path::new(BIN), home.path())
        .env("CLAUDEX_DIR", legacy_state.path())
        .env("SCRIBER_DIR", scriber_state.path())
        .args(["index", "--status"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(scriber_state.path().join("index.db").exists());
}

#[cfg(unix)]
#[test]
fn invoking_standalone_claudex_binary_installs_scriber_and_symlinks_claudex() {
    use std::os::unix::fs::PermissionsExt;

    let home = TempDir::new().unwrap();
    let bin_dir = TempDir::new().unwrap();
    let legacy_bin = bin_dir.path().join("claudex");

    fs::copy(BIN, &legacy_bin).unwrap();
    fs::set_permissions(&legacy_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let out = clean_cmd(&legacy_bin, home.path())
        .arg("--version")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("scriber"),
        "expected version output to identify scriber, got: {stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("claudex has been renamed to scriber"),
        "expected migration notice on stderr, got: {stderr}"
    );

    let new_bin = bin_dir.path().join("scriber");
    assert!(
        new_bin.is_file(),
        "sibling scriber binary must be installed"
    );
    let legacy_meta = fs::symlink_metadata(&legacy_bin).unwrap();
    assert!(
        legacy_meta.file_type().is_symlink(),
        "legacy claudex binary must become a symlink"
    );
    assert_eq!(fs::read_link(&legacy_bin).unwrap(), Path::new("scriber"));

    // Subsequent invocations via the symlink stay quiet (no repeated migration).
    let second = clean_cmd(&legacy_bin, home.path())
        .arg("--version")
        .output()
        .unwrap();
    assert!(second.status.success());
    assert!(
        !String::from_utf8_lossy(&second.stderr).contains("renamed"),
        "symlinked claudex should not re-trigger migration"
    );
}

#[test]
fn skills_install_agents_md_replaces_legacy_claudex_block() {
    let home = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let agents_md = project.path().join("AGENTS.md");
    fs::write(
        &agents_md,
        "# Repo Notes\n\n<!-- claudex:start -->\nold claudex block\n<!-- claudex:end -->\n\n# Footer\n",
    )
    .unwrap();

    let out = clean_cmd(Path::new(BIN), home.path())
        .args([
            "skills",
            "install",
            "--target",
            "agents-md",
            "--dir",
            project.path().to_str().unwrap(),
            "--force",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let content = fs::read_to_string(&agents_md).unwrap();
    assert!(content.contains("# Repo Notes"));
    assert!(content.contains("# Footer"));
    assert!(content.contains("<!-- scriber:start -->"));
    assert!(!content.contains("<!-- claudex:start -->"));
    assert!(!content.contains("old claudex block"));
}

#[cfg(unix)]
#[test]
fn symlinked_legacy_state_dir_is_preserved_not_abandoned() {
    let home = TempDir::new().unwrap();
    let external = TempDir::new().unwrap();
    fs::write(external.path().join("sentinel.txt"), "external-state").unwrap();
    std::os::unix::fs::symlink(external.path(), home.path().join(".claudex")).unwrap();

    let out = clean_cmd(Path::new(BIN), home.path())
        .args(["index", "--status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let target = home.path().join(".scriber");
    let meta = fs::symlink_metadata(&target).unwrap();
    assert!(
        meta.file_type().is_symlink(),
        "~/.scriber should mirror the user's symlink target"
    );
    assert_eq!(fs::read_link(&target).unwrap(), external.path());
    assert!(external.path().join("index.db").exists());
    assert_eq!(
        fs::read_to_string(target.join("sentinel.txt")).unwrap(),
        "external-state"
    );
}

#[cfg(unix)]
#[test]
fn migrate_legacy_binary_breaks_existing_scriber_to_claudex_symlink_safely() {
    use std::os::unix::fs::PermissionsExt;

    let bin_dir = TempDir::new().unwrap();
    let legacy_bin = bin_dir.path().join("claudex");
    let scriber_bin = bin_dir.path().join("scriber");

    fs::write(&legacy_bin, b"fake-binary-bytes").unwrap();
    fs::set_permissions(&legacy_bin, fs::Permissions::from_mode(0o755)).unwrap();
    // Simulate a user who manually symlinked scriber -> claudex beforehand.
    std::os::unix::fs::symlink("claudex", &scriber_bin).unwrap();

    let migrated = scriber_cli::commands::update::migrate_legacy_binary_at(&legacy_bin).unwrap();
    assert_eq!(migrated.as_deref(), Some(scriber_bin.as_path()));

    let scriber_meta = fs::symlink_metadata(&scriber_bin).unwrap();
    assert!(
        scriber_meta.file_type().is_file(),
        "scriber must now be a real file, not a symlink cycle"
    );
    assert_eq!(fs::read(&scriber_bin).unwrap(), b"fake-binary-bytes");

    let legacy_meta = fs::symlink_metadata(&legacy_bin).unwrap();
    assert!(legacy_meta.file_type().is_symlink());
    assert_eq!(fs::read_link(&legacy_bin).unwrap(), Path::new("scriber"));
}

#[test]
fn legacy_claudex_config_env_fallback_is_honored() {
    let home = TempDir::new().unwrap();
    let extra = TempDir::new().unwrap();
    let cfg = home.path().join("legacy-config.json");
    fs::write(
        &cfg,
        serde_json::json!({
            "providers": {
                "claude": { "session_dirs": [extra.path()] }
            }
        })
        .to_string(),
    )
    .unwrap();

    let out = clean_cmd(Path::new(BIN), home.path())
        .env("CLAUDEX_CONFIG", &cfg)
        .args(["index", "--status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
