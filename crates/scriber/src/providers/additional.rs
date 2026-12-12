//! Combines all roots before provider-scoped index reconciliation.
use super::{DiscoveredFile, Provider, ProviderRecord, SessionProvider};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct AdditionalProvider {
    pub base: Provider,
    pub directories: Vec<PathBuf>,
    pub sub_providers: Vec<(PathBuf, Provider)>,
}

impl AdditionalProvider {
    pub fn new(base: Provider, directories: Vec<PathBuf>) -> Self {
        let id = base.id();
        let sub_providers = directories
            .iter()
            .filter_map(|dir| sub_provider(id, dir.clone()).map(|p| (dir.clone(), p)))
            .collect();
        Self {
            base,
            directories,
            sub_providers,
        }
    }

    fn matching_sub(&self, file_path: &Path) -> Option<&Provider> {
        let canon = canonical_key(file_path);
        self.sub_providers
            .iter()
            .find(|(dir, _)| file_path.starts_with(dir) || canon.starts_with(dir))
            .map(|(_, p)| p)
    }
}

fn canonical_key(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(cp) = std::fs::canonicalize(parent)
    {
        return cp.join(name);
    }
    path.to_path_buf()
}

fn sub_provider(id: &str, dir: PathBuf) -> Option<Provider> {
    match id {
        "opencode" => Some(Provider::OpenCode(super::opencode::OpenCodeProvider::at(
            dir,
        ))),
        "cline" => Some(Provider::Cline(super::cline::ClineProvider::at(dir))),
        "roo" => Some(Provider::Roo(super::cline::RooProvider::at(dir))),
        "gemini" => Some(Provider::Gemini(super::gemini::GeminiProvider::at(dir))),
        "antigravity" => Some(Provider::Antigravity(
            super::antigravity::AntigravityProvider::at(dir),
        )),
        "cursor" => Some(Provider::Cursor(super::cursor::CursorProvider::at(dir))),
        "goose" => Some(Provider::Goose(super::goose::GooseProvider::at(dir))),
        "zed" => Some(Provider::Zed(super::zed::ZedProvider::at(dir))),
        "kilo" => Some(Provider::Kilo(super::kilo::KiloProvider::at(dir))),
        "droid" => Some(Provider::Droid(super::droid::DroidProvider::at(dir))),
        "kiro" => Some(Provider::Kiro(super::kiro::KiroProvider::at(dir))),
        "vibe" => Some(Provider::Vibe(super::vibe::VibeProvider::at(dir))),
        "crush" => Some(Provider::Crush(super::crush::CrushProvider::at(dir))),
        "openhands" => Some(Provider::OpenHands(
            super::openhands::OpenHandsProvider::at(dir),
        )),
        _ => None,
    }
}

impl SessionProvider for AdditionalProvider {
    fn id(&self) -> &'static str {
        self.base.id()
    }
    fn root_dir(&self) -> &Path {
        self.base.root_dir()
    }
    fn enabled(&self) -> bool {
        self.base.enabled() || !self.directories.is_empty()
    }
    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        if let Some(sub) = self.matching_sub(&file.path) {
            return sub.source_fingerprint(file);
        }
        self.base.source_fingerprint(file)
    }
    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = self.base.enumerate()?;
        let mut visited = BTreeSet::new();
        if !self.sub_providers.is_empty() {
            for (_, sub) in &self.sub_providers {
                files.extend(sub.enumerate()?);
            }
        } else {
            for dir in &self.directories {
                collect(dir, self.id(), &mut visited, &mut files)?;
            }
        }
        let mut seen = BTreeSet::new();
        files.retain(|file| seen.insert(canonical_key(&file.path)));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }
    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        if let Some(sub) = self.matching_sub(&file.path) {
            return sub.parse(file);
        }
        let mut record = self.base.parse(file)?;
        if self.id() == "openclaw" && file.source_key.is_some() {
            record.source_key = file.source_key.clone();
        }
        Ok(record)
    }
}

fn collect(
    dir: &Path,
    id: &str,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<DiscoveredFile>,
) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let canonical =
        std::fs::canonicalize(dir).with_context(|| format!("resolving {}", dir.display()))?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, id, visited, out)?;
        } else if path.is_file() && id == "openclaw" {
            if let Some(file) = super::openclaw::additional_file(path) {
                out.push(file);
            }
        } else if path.is_file()
            && (path.extension().is_some_and(|ext| ext == "jsonl")
                || (id == "codex" && path.to_string_lossy().ends_with(".jsonl.zst"))
                || (id == "copilot-vscode" && path.extension().is_some_and(|ext| ext == "json")))
        {
            if id == "copilot" && path.file_name().is_none_or(|name| name != "events.jsonl") {
                continue;
            }
            if id == "copilot-vscode"
                && path
                    .file_name()
                    .is_some_and(|name| name == "workspace.json")
            {
                continue;
            }
            let parent_session_id = if id == "claude" {
                let in_subagents = path
                    .ancestors()
                    .skip(1)
                    .any(|a| a.file_name().is_some_and(|name| name == "subagents"));
                if in_subagents {
                    let is_agent = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("agent-"));
                    if !is_agent {
                        continue;
                    }
                    path.ancestors()
                        .skip(1)
                        .find(|a| a.file_name().is_some_and(|name| name == "subagents"))
                        .and_then(Path::parent)
                        .and_then(Path::file_name)
                        .map(|s| s.to_string_lossy().into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            let archived = id == "codex"
                && path
                    .ancestors()
                    .any(|a| a.file_name().is_some_and(|n| n == "archived_sessions"));
            out.push(DiscoveredFile {
                path: path.clone(),
                project_display: String::new(),
                parent_session_id,
                archived,
                source_key: if id == "codex" {
                    super::codex::rollout_uuid(&path)
                } else {
                    None
                },
            });
        }
    }
    Ok(())
}
