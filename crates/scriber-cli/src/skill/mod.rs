//! `scriber skills` — generate or install an agent skill describing scriber.
//!
//! `generate` writes files into a directory for review; `install` writes them
//! into live harness configuration locations (project by default, or the
//! user-level config with `--global`). One shared skill body is wrapped in
//! target-appropriate frontmatter (see [`templates`]).

pub mod templates;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::cli::{SkillArgs, SkillCommand, SkillTarget};
use templates::Flavor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Generate,
    Install,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Generate => "generate",
            Mode::Install => "install",
        }
    }
}

/// A single file to write.
struct Artifact {
    path: PathBuf,
    content: Content,
}

/// A legacy `claudex` skill or plugin path to clean up on `install`.
enum LegacyCleanup {
    /// Legacy `<base>/skills/claudex` directory containing `SKILL.md`.
    SkillDir(PathBuf),
    /// Legacy `<bundle_base>/claudex` Claude Code plugin directory.
    PluginDir(PathBuf),
}

enum Content {
    /// A text file written verbatim (honors `--force` for overwrites).
    Text(String),
    /// A markdown block spliced idempotently into a shared `AGENTS.md`.
    AgentsBlock(String),
}

/// Entry point dispatched from `main`. `root` is the live clap command tree,
/// used to derive the always-accurate command list.
pub fn execute(command: SkillCommand, root: &clap::Command) -> Result<()> {
    let (mode, args) = match command {
        SkillCommand::Generate(args) => (Mode::Generate, args),
        SkillCommand::Install(args) => (Mode::Install, args),
    };

    let targets = expand_targets(&args.target);
    let command_list = templates::command_list(root);

    let mut artifacts = Vec::new();
    let mut legacy_cleanups = Vec::new();
    for target in &targets {
        artifacts.extend(plan_target(*target, mode, &args, &command_list)?);
        if mode == Mode::Install {
            legacy_cleanups.extend(plan_legacy_cleanup(*target, &args)?);
        }
    }

    let mut written = Vec::new();
    for artifact in &artifacts {
        write_artifact(artifact, args.force)?;
        written.push(artifact.path.display().to_string());
    }

    let mut removed = Vec::new();
    for cleanup in &legacy_cleanups {
        if let Some(path) = apply_legacy_cleanup(cleanup)? {
            let rendered = path.display().to_string();
            if !removed.contains(&rendered) {
                removed.push(rendered);
            }
        }
    }

    render_summary(args.json, mode, &written, &removed);
    Ok(())
}

/// Expand `all` and de-duplicate while preserving order.
fn expand_targets(requested: &[SkillTarget]) -> Vec<SkillTarget> {
    let mut targets = Vec::new();
    let push = |target: SkillTarget, targets: &mut Vec<SkillTarget>| {
        if !targets.contains(&target) {
            targets.push(target);
        }
    };

    for &target in requested {
        match target {
            SkillTarget::All => {
                push(SkillTarget::ClaudeCode, &mut targets);
                push(SkillTarget::Agents, &mut targets);
                push(SkillTarget::Antigravity, &mut targets);
                push(SkillTarget::Pi, &mut targets);
                push(SkillTarget::OpenClaw, &mut targets);
                push(SkillTarget::AgentsMd, &mut targets);
            }
            other => push(other, &mut targets),
        }
    }
    targets
}

/// Build the artifacts for one target.
fn plan_target(
    target: SkillTarget,
    mode: Mode,
    args: &SkillArgs,
    command_list: &str,
) -> Result<Vec<Artifact>> {
    match target {
        SkillTarget::ClaudeCode => {
            let base = base_dir(mode, args, ".claude", ".claude")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::ClaudeCode, command_list)),
            }])
        }
        SkillTarget::Agents => {
            let base = base_dir(mode, args, ".agents", ".agents")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::AgentSkills, command_list)),
            }])
        }
        SkillTarget::Antigravity => {
            let base = base_dir(mode, args, ".gemini", ".gemini")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::AgentSkills, command_list)),
            }])
        }
        SkillTarget::OpenCode => {
            let base = base_dir(mode, args, ".opencode", ".config/opencode")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::AgentSkills, command_list)),
            }])
        }
        SkillTarget::Copilot => {
            let base = base_dir(mode, args, ".github", ".copilot")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::AgentSkills, command_list)),
            }])
        }
        SkillTarget::Cursor => {
            let base = base_dir(mode, args, ".cursor", ".cursor")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::AgentSkills, command_list)),
            }])
        }
        SkillTarget::Omp => {
            let base = base_dir(mode, args, ".omp/agent", ".omp/agent")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::Pi, command_list)),
            }])
        }
        SkillTarget::Pi => {
            let base = base_dir(mode, args, ".pi", ".pi/agent")?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::Pi, command_list)),
            }])
        }
        SkillTarget::OpenClaw => {
            let base = openclaw_base_dir(mode, args)?;
            Ok(vec![Artifact {
                path: base.join("skills").join("scriber").join("SKILL.md"),
                content: Content::Text(templates::skill_md(Flavor::OpenClaw, command_list)),
            }])
        }
        SkillTarget::AgentsMd => {
            let base = base_dir(mode, args, "", ".codex")?;
            Ok(vec![Artifact {
                path: base.join("AGENTS.md"),
                content: Content::AgentsBlock(templates::agents_block(command_list)),
            }])
        }
        SkillTarget::Plugin => {
            // The plugin is a project artifact; `--global` does not relocate it.
            let base = bundle_base(mode, args).join("scriber");
            Ok(vec![
                Artifact {
                    path: base.join(".claude-plugin").join("plugin.json"),
                    content: Content::Text(templates::plugin_json()),
                },
                Artifact {
                    path: base.join("skills").join("scriber").join("SKILL.md"),
                    content: Content::Text(templates::skill_md(Flavor::ClaudeCode, command_list)),
                },
            ])
        }
        SkillTarget::All => unreachable!("expand_targets removes All"),
    }
}

/// Plan legacy `claudex` skill/plugin paths to remove after installing `scriber`.
fn plan_legacy_cleanup(target: SkillTarget, args: &SkillArgs) -> Result<Vec<LegacyCleanup>> {
    match target {
        SkillTarget::ClaudeCode => {
            let base = base_dir(Mode::Install, args, ".claude", ".claude")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Agents => {
            let base = base_dir(Mode::Install, args, ".agents", ".agents")?;
            let mut dirs = vec![LegacyCleanup::SkillDir(base.join("skills").join("claudex"))];
            if args.global {
                let codex = base_dir(Mode::Install, args, ".codex", ".codex")?;
                dirs.push(LegacyCleanup::SkillDir(
                    codex.join("skills").join("claudex"),
                ));
            }
            Ok(dirs)
        }
        SkillTarget::Antigravity => {
            let base = base_dir(Mode::Install, args, ".gemini", ".gemini")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::OpenCode => {
            let base = base_dir(Mode::Install, args, ".opencode", ".config/opencode")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Copilot => {
            let base = base_dir(Mode::Install, args, ".github", ".copilot")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Cursor => {
            let base = base_dir(Mode::Install, args, ".cursor", ".cursor")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Omp => {
            let base = base_dir(Mode::Install, args, ".omp/agent", ".omp/agent")?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Pi => {
            let base = base_dir(Mode::Install, args, ".pi", ".pi/agent")?;
            let mut dirs = vec![LegacyCleanup::SkillDir(base.join("skills").join("claudex"))];
            // Early `claudex skills install --global --target pi` wrote to `~/.pi/skills/claudex`.
            if args.global {
                let legacy_pi = base_dir(Mode::Install, args, ".pi", ".pi")?;
                dirs.push(LegacyCleanup::SkillDir(
                    legacy_pi.join("skills").join("claudex"),
                ));
            }
            Ok(dirs)
        }
        SkillTarget::OpenClaw => {
            let base = openclaw_base_dir(Mode::Install, args)?;
            Ok(vec![LegacyCleanup::SkillDir(
                base.join("skills").join("claudex"),
            )])
        }
        SkillTarget::Plugin => {
            let base = bundle_base(Mode::Install, args).join("claudex");
            Ok(vec![LegacyCleanup::PluginDir(base)])
        }
        // `splice_agents` already replaces legacy `<!-- claudex:start -->` blocks in place.
        SkillTarget::AgentsMd => Ok(Vec::new()),
        SkillTarget::All => unreachable!("expand_targets removes All"),
    }
}

/// Remove a legacy `claudex` skill or plugin installation if present, without
/// deleting unrelated user files.
fn apply_legacy_cleanup(cleanup: &LegacyCleanup) -> Result<Option<PathBuf>> {
    match cleanup {
        LegacyCleanup::SkillDir(dir) => cleanup_legacy_skill_dir(dir),
        LegacyCleanup::PluginDir(dir) => cleanup_legacy_plugin_dir(dir),
    }
}

fn cleanup_legacy_skill_dir(dir: &Path) -> Result<Option<PathBuf>> {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() {
        fs::remove_file(dir)
            .with_context(|| format!("could not remove legacy skill symlink {}", dir.display()))?;
        return Ok(Some(dir.to_path_buf()));
    }
    if !meta.is_dir() {
        return Ok(None);
    }

    let skill_md = dir.join("SKILL.md");
    if fs::symlink_metadata(&skill_md).is_err() {
        return Ok(None);
    }

    fs::remove_file(&skill_md)
        .with_context(|| format!("could not remove legacy skill {}", skill_md.display()))?;
    if fs::remove_dir(dir).is_ok() {
        Ok(Some(dir.to_path_buf()))
    } else {
        Ok(Some(skill_md))
    }
}

fn cleanup_legacy_plugin_dir(dir: &Path) -> Result<Option<PathBuf>> {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return Ok(None);
    };
    if !meta.is_dir() {
        return Ok(None);
    }

    let manifest = dir.join(".claude-plugin").join("plugin.json");
    let skill_md = dir.join("skills").join("claudex").join("SKILL.md");
    let mut last_removed = None;

    for file in [&manifest, &skill_md] {
        if fs::symlink_metadata(file).is_ok() {
            fs::remove_file(file).with_context(|| {
                format!("could not remove legacy plugin file {}", file.display())
            })?;
            last_removed = Some(file.to_path_buf());
        }
    }
    let Some(fallback_path) = last_removed else {
        return Ok(None);
    };

    for sub in [
        dir.join("skills").join("claudex"),
        dir.join("skills"),
        dir.join(".claude-plugin"),
    ] {
        let _ = fs::remove_dir(sub);
    }
    if fs::remove_dir(dir).is_ok() {
        Ok(Some(dir.to_path_buf()))
    } else {
        Ok(Some(fallback_path))
    }
}

/// Directory that contains a target's `skills/` (or holds `AGENTS.md`).
fn base_dir(
    mode: Mode,
    args: &SkillArgs,
    project_prefix: &str,
    global_prefix: &str,
) -> Result<PathBuf> {
    match mode {
        Mode::Generate => {
            let root = args
                .dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("scriber-skills"));
            Ok(join_prefix(root, project_prefix))
        }
        Mode::Install if args.global => {
            let root = match &args.dir {
                Some(dir) => dir.clone(),
                None => home_dir()?,
            };
            Ok(join_prefix(root, global_prefix))
        }
        Mode::Install => {
            let root = args.dir.clone().unwrap_or_else(|| PathBuf::from("."));
            Ok(join_prefix(root, project_prefix))
        }
    }
}

/// Root for the project-shaped plugin bundle that `--global` does not move.
fn bundle_base(mode: Mode, args: &SkillArgs) -> PathBuf {
    let default = match mode {
        Mode::Generate => PathBuf::from("scriber-skills"),
        Mode::Install => PathBuf::from("."),
    };
    args.dir.clone().unwrap_or(default)
}

fn openclaw_base_dir(mode: Mode, args: &SkillArgs) -> Result<PathBuf> {
    match mode {
        Mode::Generate => Ok(args
            .dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("scriber-skills"))),
        Mode::Install if args.global => {
            if let Some(dir) = &args.dir {
                return Ok(dir.clone());
            }
            if let Ok(state_dir) = std::env::var("OPENCLAW_STATE_DIR")
                && !state_dir.trim().is_empty()
            {
                return expand_home(state_dir.trim());
            }
            Ok(home_dir()?.join(".openclaw"))
        }
        Mode::Install => Ok(args.dir.clone().unwrap_or_else(|| PathBuf::from("."))),
    }
}

fn join_prefix(root: PathBuf, prefix: &str) -> PathBuf {
    if prefix.is_empty() {
        root
    } else {
        root.join(prefix)
    }
}

fn home_dir() -> Result<PathBuf> {
    dirs::home_dir().context("could not determine your home directory for --global install")
}

fn expand_home(value: &str) -> Result<PathBuf> {
    if let Some(rest) = value.strip_prefix("~/") {
        Ok(home_dir()?.join(rest))
    } else if value == "~" {
        home_dir()
    } else {
        Ok(PathBuf::from(value))
    }
}

fn write_artifact(artifact: &Artifact, force: bool) -> Result<()> {
    if let Some(parent) = artifact.path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }

    match &artifact.content {
        Content::Text(text) => write_new_file(&artifact.path, text.as_bytes(), force),
        Content::AgentsBlock(block) => splice_agents(&artifact.path, block),
    }
}

/// Write a file, refusing to clobber an existing one unless `force` is set.
fn write_new_file(path: &Path, bytes: &[u8], force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists (use --force to overwrite)",
            path.display()
        );
    }
    fs::write(path, bytes).with_context(|| format!("could not write {}", path.display()))
}

const LEGACY_AGENTS_START: &str = "<!-- claudex:start -->";
const LEGACY_AGENTS_END: &str = "<!-- claudex:end -->";

/// Splice the scriber block into `AGENTS.md`, replacing an existing marked block
/// (including any legacy `claudex` block) in place so re-running never duplicates it.
fn splice_agents(path: &Path, block: &str) -> Result<()> {
    let existing = fs::read_to_string(path).unwrap_or_default();

    let scriber_span = find_marked_span(&existing, templates::AGENTS_START, templates::AGENTS_END);
    let legacy_span = find_marked_span(&existing, LEGACY_AGENTS_START, LEGACY_AGENTS_END);

    let updated = match (scriber_span, legacy_span) {
        (Some((start, end)), None) | (None, Some((start, end))) => {
            format!("{}{}{}", &existing[..start], block, &existing[end..])
        }
        (Some((s_start, s_end)), Some((l_start, l_end))) => {
            // Replace the scriber block and strip any leftover legacy claudex block.
            let mut text = if s_start > l_start {
                let without_scriber =
                    format!("{}{}{}", &existing[..s_start], block, &existing[s_end..]);
                strip_span(&without_scriber, l_start, l_end)
            } else {
                let without_legacy = strip_span(&existing, l_start, l_end);
                let (ns, ne) = find_marked_span(
                    &without_legacy,
                    templates::AGENTS_START,
                    templates::AGENTS_END,
                )
                .unwrap_or((s_start, s_end));
                format!(
                    "{}{}{}",
                    &without_legacy[..ns],
                    block,
                    &without_legacy[ne..]
                )
            };
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text
        }
        (None, None) if existing.trim().is_empty() => format!("{block}\n"),
        (None, None) => format!("{}\n\n{block}\n", existing.trim_end()),
    };

    fs::write(path, updated).with_context(|| format!("could not write {}", path.display()))
}

fn find_marked_span(text: &str, start_marker: &str, end_marker: &str) -> Option<(usize, usize)> {
    let start = text.find(start_marker)?;
    let end = text[start..].find(end_marker)? + start;
    (end > start).then_some((start, end + end_marker.len()))
}

fn strip_span(text: &str, start: usize, end: usize) -> String {
    let before = text[..start].trim_end();
    let after = text[end..].trim_start();
    match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => after.to_string(),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{after}"),
    }
}

fn render_summary(json: bool, mode: Mode, written: &[String], removed: &[String]) {
    // `generate` writes a review copy; nudge the user toward activating it.
    let hint = (mode == Mode::Generate).then(install_hint);

    if json {
        let mut payload = json!({ "mode": mode.label(), "written": written });
        if !removed.is_empty() {
            payload["removed"] = json!(removed);
        }
        if let Some(hint) = &hint {
            payload["hint"] = Value::String(hint.clone());
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return;
    }

    println!("Wrote {} file(s) ({}):", written.len(), mode.label());
    for path in written {
        println!("  {path}");
    }
    if !removed.is_empty() {
        println!();
        println!("Removed {} legacy claudex skill path(s):", removed.len());
        for path in removed {
            println!("  {path}");
        }
    }
    if let Some(hint) = &hint {
        println!();
        println!("{hint}");
    }
}

/// Guidance shown after `generate`: how to turn the review copy into a live
/// skill, with a manual-copy escape hatch for non-standard layouts.
fn install_hint() -> String {
    "These files are for review. Activate the skill with `scriber skills install` \
     (add --global for user-level, or --target to choose a harness), or copy them \
     into your harness configuration directories manually."
        .to_string()
}
