//! Canonical project and git-worktree normalization.
//!
//! Coding agents scatter sessions across worktrees (`.claude/worktrees/`,
//! `.codex/worktrees/<id>/<repo>`, `.omp/wt/<prefix>-<branch>`, external
//! `/worktrees/<repo>/<wt>` checkouts), scratchpads (`/private/tmp/claude-*`),
//! and repo subdirectories. This module resolves any raw CWD into a stable
//! canonical project identity using four ordered layers:
//!
//! 1. **User config overrides** (`config.json` `projects` prefix/glob rules).
//! 2. **Git ground truth on disk** (pure filesystem `.git` file/dir walk —
//!    no subprocesses — reading `gitdir`, `commondir`, and `remote.origin.url`).
//! 3. **Transcript-embedded repo metadata** (`repo_remote` / `pr_repository`).
//! 4. **Multi-provider deleted-worktree path heuristics** matched against known
//!    canonical repo roots in the index.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::store::decode_project_name;

/// Canonical resolution of a session's working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProject {
    /// Original raw path reported by the provider.
    pub raw_cwd: String,
    /// Canonical project path used as the primary grouping key (`sessions.project_name`).
    pub project_root: String,
    /// Worktree label when the session ran inside a git worktree (e.g. `feat-auth`).
    pub worktree_name: Option<String>,
    /// Normalized git remote slug (e.g. `github.com/utensils/scriber`) when known.
    pub repo_remote: Option<String>,
}

/// Normalize a git remote URL into a canonical host/owner/repo slug.
///
/// Examples:
/// - `git@github.com:utensils/scriber.git` → `github.com/utensils/scriber`
/// - `https://github.com/utensils/scriber.git` → `github.com/utensils/scriber`
/// - `ssh://git@github.com/utensils/scriber` → `github.com/utensils/scriber`
/// - `utensils/scriber` → `github.com/utensils/scriber`
pub fn normalize_repo_remote(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let without_git = trimmed.strip_suffix(".git").unwrap_or(trimmed);

    // SCP-like syntax: git@github.com:owner/repo
    if let Some(rest) = without_git.strip_prefix("git@")
        && let Some((host, path)) = rest.split_once(':')
    {
        let host = host.trim().to_ascii_lowercase();
        let path = path.trim_start_matches('/').to_ascii_lowercase();
        if !host.is_empty() && path.contains('/') {
            return Some(format!("{host}/{path}"));
        }
    }

    // Scheme URL: https://..., ssh://git@..., git://...
    if let Some((_, after_scheme)) = without_git.split_once("://") {
        let after_auth = after_scheme
            .split_once('@')
            .map_or(after_scheme, |(_, rhs)| rhs);
        let (host, path) = after_auth.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        let path = path.trim_matches('/').to_ascii_lowercase();
        if !host.is_empty() && path.contains('/') {
            return Some(format!("{host}/{path}"));
        }
    }

    // Bare `owner/repo` shorthand (e.g. from GitHub PR metadata or workspace.yaml)
    let parts: Vec<&str> = without_git.split('/').collect();
    if parts.len() == 2
        && !parts[0].is_empty()
        && !parts[1].is_empty()
        && !without_git.starts_with('/')
        && !without_git.contains(' ')
    {
        return Some(format!(
            "github.com/{}/{}",
            parts[0].to_ascii_lowercase(),
            parts[1].to_ascii_lowercase()
        ));
    }

    None
}

/// Clean up platform path quirks (`file://`, `/private/var`, trailing `/`).
pub fn clean_path_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = if let Some(rest) = trimmed
        .strip_prefix("file://localhost")
        .or_else(|| trimmed.strip_prefix("file://"))
    {
        rest.replace("%20", " ")
    } else {
        trimmed.to_string()
    };
    let normalized = if let Some(rest) = stripped.strip_prefix("/private/var/") {
        format!("/var/{rest}")
    } else if let Some(rest) = stripped.strip_prefix("/private/tmp/") {
        format!("/tmp/{rest}")
    } else {
        stripped
    };
    if normalized.len() > 1 {
        normalized.trim_end_matches('/').to_string()
    } else {
        normalized
    }
}

/// Short human-friendly project label derived from a canonical `project_root`
/// (e.g. `/Users/alice/Projects/utensils/scriber` → `utensils/scriber` or `scriber`).
pub fn short_project_label(project_root: &str, repo_remote: Option<&str>) -> String {
    if let Some(remote) = repo_remote {
        // Drop host prefix (`github.com/owner/repo` -> `owner/repo`) when standard.
        let mut parts = remote.splitn(2, '/');
        let host = parts.next().unwrap_or("");
        if host.contains('.')
            && let Some(owner_repo) = parts.next()
            && !owner_repo.is_empty()
        {
            return owner_repo.to_string();
        }
        return remote.to_string();
    }
    let trimmed = project_root.trim_end_matches('/');
    if trimmed.is_empty() {
        return "(unknown)".to_string();
    }
    let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        [.., parent, leaf]
            if !matches!(
                *parent,
                "Users" | "home" | "Projects" | "projects" | "repos" | "src" | "work" | "Volumes"
            ) =>
        {
            format!("{parent}/{leaf}")
        }
        [.., leaf] => (*leaf).to_string(),
        [] => trimmed.to_string(),
    }
}

/// Memoized resolver used across a sync or backfill pass.
#[derive(Default)]
pub struct ProjectResolver {
    /// Optional user overrides from `config.json` (`pattern` → `canonical_root`).
    overrides: Vec<(String, String)>,
    /// Known canonical project roots indexed by lowercase basename (`"mold"` → `["/Users/.../mold"]`).
    known_by_basename: HashMap<String, Vec<String>>,
    /// Known canonical project roots indexed by normalized `repo_remote`.
    known_by_remote: HashMap<String, String>,
    /// Cache of `(raw_cwd, repo_hint)` → `ResolvedProject`.
    cache: HashMap<(String, Option<String>), ResolvedProject>,
    /// Cache of on-disk `.git` inspection per directory path.
    git_cache: HashMap<PathBuf, Option<GitInspection>>,
}

#[derive(Debug, Clone)]
struct GitInspection {
    repo_root: String,
    worktree_name: Option<String>,
    repo_remote: Option<String>,
}

impl ProjectResolver {
    pub fn new(overrides: &BTreeMap<String, String>) -> Self {
        let mut sorted: Vec<(String, String)> = overrides
            .iter()
            .map(|(k, v)| (clean_path_str(k), clean_path_str(v)))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .collect();
        // Match longest / most specific override prefixes first.
        sorted.sort_by_key(|b| std::cmp::Reverse(b.0.len()));
        Self {
            overrides: sorted,
            ..Self::default()
        }
    }

    /// Seed the resolver with known non-worktree canonical project roots and
    /// remotes so deleted worktrees (`.codex/worktrees/<id>/<repo>`,
    /// `/Volumes/.../worktrees/<repo>/<wt>`, `.omp/wt/<prefix>-<branch>`) can
    /// link back to their real base project even after the worktree is gone.
    ///
    /// Ignores non-absolute sentinels (`"unknown"`, `"(empty window)"`) and
    /// ephemeral worktree paths so they can never poison remote/basename maps.
    pub fn register_known_root(&mut self, root: &str, remote: Option<&str>) {
        let root = clean_path_str(root);
        if root.is_empty()
            || !Path::new(&root).is_absolute()
            || looks_like_ephemeral_worktree_path(&root)
        {
            return;
        }
        // If this path exists on disk inside a git repo, register its true repo
        // root rather than a subdirectory (e.g. `scriber/crates/scriber`).
        let (canonical_root, canonical_remote) = if Path::new(&root).exists()
            && let Some(git) = self.inspect_git_root(Path::new(&root))
            && git.worktree_name.is_none()
        {
            (
                git.repo_root,
                git.repo_remote
                    .or_else(|| remote.and_then(normalize_repo_remote)),
            )
        } else {
            (root, remote.and_then(normalize_repo_remote))
        };

        if let Some(base) = Path::new(&canonical_root)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.strip_suffix(".git").unwrap_or(s).to_ascii_lowercase())
            && !base.is_empty()
        {
            let list = self.known_by_basename.entry(base).or_default();
            if !list.contains(&canonical_root) {
                list.push(canonical_root.clone());
            }
        }
        if let Some(rem) = canonical_remote {
            self.known_by_remote
                .entry(rem)
                .or_insert_with(|| canonical_root.clone());
        }
    }

    /// Resolve a raw CWD and optional transcript-level repo hint.
    pub fn resolve(&mut self, raw_cwd: &str, repo_hint: Option<&str>) -> ResolvedProject {
        let cleaned = clean_path_str(raw_cwd);
        let normalized_hint = repo_hint.and_then(normalize_repo_remote);
        let cache_key = (cleaned.clone(), normalized_hint.clone());
        if let Some(hit) = self.cache.get(&cache_key) {
            return hit.clone();
        }

        let resolved = self.resolve_uncached(&cleaned, normalized_hint);
        // Learn canonical roots discovered via live `.git` inspection so later
        // deleted worktrees in the same sync/backfill pass can match them.
        if resolved.worktree_name.is_none() {
            self.register_known_root(&resolved.project_root, resolved.repo_remote.as_deref());
        }
        self.cache.insert(cache_key, resolved.clone());
        resolved
    }

    fn resolve_uncached(
        &mut self,
        cleaned: &str,
        normalized_hint: Option<String>,
    ) -> ResolvedProject {
        if cleaned.is_empty() {
            let root = normalized_hint
                .as_deref()
                .and_then(|r| self.known_by_remote.get(r).cloned())
                .unwrap_or_default();
            return ResolvedProject {
                raw_cwd: String::new(),
                project_root: root,
                worktree_name: None,
                repo_remote: normalized_hint,
            };
        }

        // Layer 0: Explicit user overrides in config.json (supports trailing `*` glob).
        for (pattern, target) in &self.overrides {
            if matches_override(cleaned, pattern) {
                return ResolvedProject {
                    raw_cwd: cleaned.to_string(),
                    project_root: target.clone(),
                    worktree_name: extract_worktree_label(cleaned),
                    repo_remote: normalized_hint,
                };
            }
        }

        // Layer 1: Live Git ground truth on disk (ONLY when the path actually
        // exists — walking upward from deleted paths can lose worktree labels
        // or get hijacked by a dotfiles `$HOME/.git` repo!).
        let path_exists = Path::new(cleaned).exists();
        if path_exists && let Some(git) = self.inspect_git_root(Path::new(cleaned)) {
            let remote = git.repo_remote.or(normalized_hint);
            // Prefer an already-known absolute root for the same remote if this
            // is a secondary clone on an external volume, otherwise use git.repo_root.
            let root = remote
                .as_deref()
                .and_then(|r| self.known_by_remote.get(r).cloned())
                .unwrap_or(git.repo_root);
            return ResolvedProject {
                raw_cwd: cleaned.to_string(),
                project_root: root,
                worktree_name: git.worktree_name,
                repo_remote: remote,
            };
        }

        // Layer 2: Transcript-embedded remote matches a known canonical project.
        if let Some(ref remote) = normalized_hint
            && let Some(known_root) = self.known_by_remote.get(remote).cloned()
        {
            return ResolvedProject {
                raw_cwd: cleaned.to_string(),
                project_root: known_root,
                worktree_name: extract_worktree_label(cleaned),
                repo_remote: Some(remote.clone()),
            };
        }

        // Layer 3: Multi-provider deleted-worktree & scratchpad path rules.
        if let Some((base, wt)) = resolve_deleted_worktree_pattern(cleaned, &self.known_by_basename)
        {
            let base_git = Path::new(&base)
                .exists()
                .then(|| self.inspect_git_root(Path::new(&base)))
                .flatten();
            let (project_root, repo_remote) = match base_git {
                Some(g) => (g.repo_root, g.repo_remote.or(normalized_hint)),
                None => (base, normalized_hint),
            };
            return ResolvedProject {
                raw_cwd: cleaned.to_string(),
                project_root,
                worktree_name: wt,
                repo_remote,
            };
        }

        ResolvedProject {
            raw_cwd: cleaned.to_string(),
            project_root: cleaned.to_string(),
            worktree_name: None,
            repo_remote: normalized_hint,
        }
    }

    fn inspect_git_root(&mut self, path: &Path) -> Option<GitInspection> {
        if !path.is_absolute() {
            return None;
        }
        // Walk upward to find the nearest existing ancestor, then look for `.git`.
        let mut cur = path.to_path_buf();
        while !cur.exists() {
            if !cur.pop() {
                return None;
            }
        }
        if cur.is_file() {
            cur.pop();
        }
        let start = cur.clone();
        if let Some(cached) = self.git_cache.get(&start) {
            return cached.clone();
        }

        let mut visited = Vec::new();
        let mut found = None;
        let mut probe = start.clone();
        loop {
            if let Some(cached) = self.git_cache.get(&probe) {
                found = cached.clone();
                break;
            }
            visited.push(probe.clone());
            let dot_git = probe.join(".git");
            if dot_git.exists() {
                found = inspect_dot_git(&probe, &dot_git);
                break;
            }
            if !probe.pop() {
                break;
            }
        }

        for dir in visited {
            self.git_cache.insert(dir, found.clone());
        }
        found
    }
}

fn inspect_dot_git(work_dir: &Path, dot_git: &Path) -> Option<GitInspection> {
    let meta = std::fs::metadata(dot_git).ok()?;
    if meta.is_dir() {
        let canonical_root = std::fs::canonicalize(work_dir).unwrap_or_else(|_| work_dir.into());
        let repo_root = clean_path_str(&canonical_root.to_string_lossy());
        let repo_remote = read_git_origin_remote(dot_git);
        return Some(GitInspection {
            repo_root,
            worktree_name: None,
            repo_remote,
        });
    }

    // `.git` is a file (git worktree or submodule): parse `gitdir: <path>`.
    let text = std::fs::read_to_string(dot_git).ok()?;
    let gitdir_raw = text.lines().find_map(|line| {
        line.trim()
            .strip_prefix("gitdir:")
            .map(|rest| rest.trim().to_string())
    })?;
    let gitdir = if Path::new(&gitdir_raw).is_absolute() {
        PathBuf::from(gitdir_raw)
    } else {
        work_dir.join(gitdir_raw)
    };
    let gitdir = std::fs::canonicalize(&gitdir).unwrap_or(gitdir);

    // Worktrees have `<gitdir>/commondir` (or live under `<main>/.git/worktrees/<name>`).
    // Git submodules have a `.git` file pointing into `.git/modules/<sub_path>` with NO
    // `commondir` and NO `worktrees` parent — treat submodules as standalone repo roots.
    let commondir_file = gitdir.join("commondir");
    let is_worktrees_parent =
        gitdir.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new("worktrees"));
    if !commondir_file.exists() && !is_worktrees_parent {
        let canonical_sub = std::fs::canonicalize(work_dir).unwrap_or_else(|_| work_dir.into());
        return Some(GitInspection {
            repo_root: clean_path_str(&canonical_sub.to_string_lossy()),
            worktree_name: None,
            repo_remote: read_git_origin_remote(&gitdir),
        });
    }

    let common_git_dir = if let Ok(rel) = std::fs::read_to_string(&commondir_file) {
        let rel = rel.trim();
        let resolved = if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            gitdir.join(rel)
        };
        std::fs::canonicalize(&resolved).unwrap_or(resolved)
    } else {
        gitdir.parent()?.parent()?.to_path_buf()
    };

    let main_repo = if common_git_dir.file_name() == Some(std::ffi::OsStr::new(".git")) {
        common_git_dir.parent()?.to_path_buf()
    } else {
        // Bare repo worktree (`<repo>.git/worktrees/<name>`): use the bare repo dir.
        common_git_dir.clone()
    };

    let worktree_name = gitdir
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .or_else(|| {
            work_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(String::from)
        });
    let repo_remote = read_git_origin_remote(&common_git_dir);

    Some(GitInspection {
        repo_root: clean_path_str(&main_repo.to_string_lossy()),
        worktree_name,
        repo_remote,
    })
}

/// Extract `[remote "origin"]` URL from `<git_dir>/config` without spawning git.
fn read_git_origin_remote(git_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(git_dir.join("config")).ok()?;
    let mut in_origin = false;
    let mut first_remote_url: Option<String> = None;
    let mut in_any_remote = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = &line[1..line.len() - 1];
            in_origin = header.eq_ignore_ascii_case("remote \"origin\"");
            in_any_remote = header
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("remote "));
            continue;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
        {
            let url = v.trim();
            if in_origin {
                return normalize_repo_remote(url);
            }
            if in_any_remote && first_remote_url.is_none() {
                first_remote_url = normalize_repo_remote(url);
            }
        }
    }
    first_remote_url
}

fn matches_override(path: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        path.starts_with(prefix)
    } else {
        path == pattern || path.starts_with(&format!("{pattern}/"))
    }
}

pub fn looks_like_ephemeral_worktree_path(path: &str) -> bool {
    path.contains("/.claude/worktrees/")
        || path.contains("/.codex/worktrees/")
        || path.contains("/.omp/wt/")
        || path.contains("/worktrees/")
        || path.starts_with("/private/tmp/claude-")
        || path.starts_with("/tmp/claude-")
}

fn extract_worktree_label(path: &str) -> Option<String> {
    if let Some((_, rest)) = path.split_once("/.claude/worktrees/") {
        return rest
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some((_, rest)) = path.split_once("/.codex/worktrees/") {
        return rest
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some((_, rest)) = path.split_once("/.omp/wt/") {
        return rest
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some((_, rest)) = path.split_once("/worktrees/") {
        // `/.../worktrees/<repo>/<wt>` or `/.../worktrees/<repo>/wt/<wt>`
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        return match parts.as_slice() {
            [_, "wt", wt, ..] => Some((*wt).to_string()),
            [_, wt, ..] => Some((*wt).to_string()),
            [wt] => Some((*wt).to_string()),
            _ => None,
        };
    }
    None
}

fn resolve_deleted_worktree_pattern(
    path: &str,
    known_by_basename: &HashMap<String, Vec<String>>,
) -> Option<(String, Option<String>)> {
    // 1. Claude worktree: `<base>/.claude/worktrees/<branch>[/...]`
    if let Some((base, rest)) = path.split_once("/.claude/worktrees/")
        && !base.is_empty()
    {
        let wt = rest
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(String::from);
        return Some((base.to_string(), wt));
    }

    // 2. Claude scratchpad: `/private/tmp/claude-<uid>/<encoded-project>/<uuid>/...`
    let scratch_rest = path
        .strip_prefix("/private/tmp/claude-")
        .or_else(|| path.strip_prefix("/tmp/claude-"));
    if let Some(rest) = scratch_rest {
        let mut parts = rest.splitn(3, '/');
        let _uid = parts.next();
        if let Some(encoded_proj) = parts.next()
            && encoded_proj.starts_with('-')
        {
            let decoded = decode_project_name(encoded_proj);
            let wt = Some("scratchpad".to_string());
            return Some((decoded, wt));
        }
    }

    // 3. Codex worktree: `<home>/.codex/worktrees/<id>/<repo>[/...]`
    if let Some((_, rest)) = path.split_once("/.codex/worktrees/") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let wt_id = parts.next().map(String::from);
        if let Some(repo) = parts.next()
            && let Some(root) = lookup_unique_known_root(repo, known_by_basename)
        {
            return Some((root, wt_id));
        }
    }

    // 4. Generic external worktree dir: `<prefix>/worktrees/<repo>/<wt>` or
    //    `<prefix>/worktrees/<repo>/wt/<wt>`
    if let Some((_, rest)) = path.split_once("/worktrees/") {
        let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if let Some(repo) = parts.first()
            && let Some(root) = lookup_unique_known_root(repo, known_by_basename)
        {
            let wt = match parts.as_slice() {
                [_, "wt", wt, ..] => Some((*wt).to_string()),
                [_, wt, ..] => Some((*wt).to_string()),
                _ => None,
            };
            return Some((root, wt));
        }
    }

    // 5. OMP worktree dir: `<home>/.omp/wt/<repo-or-prefix>-<branch>`
    if let Some((_, rest)) = path.split_once("/.omp/wt/")
        && let Some(seg) = rest.split('/').next().filter(|s| !s.is_empty())
    {
        let seg_lower = seg.to_ascii_lowercase();
        // Match the longest known repo basename prefix followed by `-` first
        // (handles hyphenated repos like `my-app-feat` cleanly), then fall back
        // to the first hyphen segment for suffix matches (`factory-_main` -> `omp-factory`).
        let mut best_match: Option<(usize, String)> = None;
        for (base, roots) in known_by_basename {
            if roots.len() == 1
                && seg_lower.starts_with(base)
                && seg_lower.as_bytes().get(base.len()) == Some(&b'-')
                && best_match.as_ref().is_none_or(|(len, _)| base.len() > *len)
            {
                best_match = Some((base.len(), roots[0].clone()));
            }
        }
        if let Some((_, root)) = best_match {
            return Some((root, Some(seg.to_string())));
        }
        if let Some((prefix, _)) = seg.split_once('-')
            && prefix.len() >= 4
            && let Some(root) = lookup_unique_known_root(prefix, known_by_basename)
        {
            return Some((root, Some(seg.to_string())));
        }
    }

    None
}

fn lookup_unique_known_root(
    name: &str,
    known_by_basename: &HashMap<String, Vec<String>>,
) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if let Some(matches) = known_by_basename.get(&lower)
        && matches.len() == 1
    {
        return Some(matches[0].clone());
    }
    // Suffix match (e.g. `factory` matches `omp-factory` when unambiguous).
    let suffix = format!("-{lower}");
    let mut suffix_matches: Vec<&str> = Vec::new();
    for (base, roots) in known_by_basename {
        if base.ends_with(&suffix) {
            for r in roots {
                suffix_matches.push(r.as_str());
            }
        }
    }
    if suffix_matches.len() == 1 {
        return Some(suffix_matches[0].to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn normalizes_git_remote_urls() {
        assert_eq!(
            normalize_repo_remote("git@github.com:utensils/scriber.git").as_deref(),
            Some("github.com/utensils/scriber")
        );
        assert_eq!(
            normalize_repo_remote("https://github.com/Utensils/Scriber.git").as_deref(),
            Some("github.com/utensils/scriber")
        );
        assert_eq!(
            normalize_repo_remote("ssh://git@github.com:22/utensils/scriber").as_deref(),
            Some("github.com/utensils/scriber")
        );
        assert_eq!(
            normalize_repo_remote("utensils/scriber").as_deref(),
            Some("github.com/utensils/scriber")
        );
        assert_eq!(normalize_repo_remote(""), None);
    }

    #[test]
    fn resolves_real_git_worktree_and_subdirectory_without_git_subprocess() {
        let tmp = TempDir::new().unwrap();
        let main_repo = tmp.path().join("Projects/utensils/mold");
        let main_git = main_repo.join(".git");
        let wt_gitdir = main_git.join("worktrees/feat-fast");
        fs::create_dir_all(&wt_gitdir).unwrap();
        fs::write(
            main_git.join("config"),
            "[remote \"origin\"]\n\turl = git@github.com:utensils/mold.git\n",
        )
        .unwrap();
        fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();

        let wt_dir = tmp.path().join("external/wt/feat-fast");
        let wt_sub = wt_dir.join("crates/core");
        fs::create_dir_all(&wt_sub).unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", wt_gitdir.display()),
        )
        .unwrap();

        let main_sub = main_repo.join("crates/cli");
        fs::create_dir_all(&main_sub).unwrap();

        let canonical_main =
            clean_path_str(&fs::canonicalize(&main_repo).unwrap().to_string_lossy());

        let mut resolver = ProjectResolver::default();
        let from_wt = resolver.resolve(&wt_sub.to_string_lossy(), None);
        assert_eq!(from_wt.project_root, canonical_main);
        assert_eq!(from_wt.worktree_name.as_deref(), Some("feat-fast"));
        assert_eq!(
            from_wt.repo_remote.as_deref(),
            Some("github.com/utensils/mold")
        );

        let from_sub = resolver.resolve(&main_sub.to_string_lossy(), None);
        assert_eq!(from_sub.project_root, canonical_main);
        assert_eq!(from_sub.worktree_name, None);
    }

    #[test]
    fn resolves_deleted_codex_omp_external_and_scratchpad_worktrees() {
        let mut resolver = ProjectResolver::default();
        resolver.register_known_root(
            "/Users/alice/Projects/utensils/mold",
            Some("github.com/utensils/mold"),
        );
        resolver.register_known_root("/Users/alice/Projects/acme/omp-factory", None);

        // Deleted Codex worktree links to mold via known root basename.
        let codex = resolver.resolve("/Users/alice/.codex/worktrees/a8e60e6f/mold", None);
        assert_eq!(codex.project_root, "/Users/alice/Projects/utensils/mold");
        assert_eq!(codex.worktree_name.as_deref(), Some("a8e60e6f"));

        // Deleted external worktree links via `/worktrees/<repo>/wt/<wt>`.
        let ext = resolver.resolve(
            "/Volumes/External/worktrees/omp-factory/wt/factory-issue-42",
            None,
        );
        assert_eq!(ext.project_root, "/Users/alice/Projects/acme/omp-factory");
        assert_eq!(ext.worktree_name.as_deref(), Some("factory-issue-42"));

        // Deleted OMP worktree links via unambiguous suffix match (`factory` -> `omp-factory`).
        let omp = resolver.resolve("/Users/alice/.omp/wt/factory-_main", None);
        assert_eq!(omp.project_root, "/Users/alice/Projects/acme/omp-factory");
        assert_eq!(omp.worktree_name.as_deref(), Some("factory-_main"));

        // Deleted Claude scratchpad decodes embedded project path.
        let scratch = resolver.resolve(
            "/private/tmp/claude-501/-Users-alice-Projects-utensils-mold/uuid-1/scratchpad/main-ro",
            None,
        );
        assert_eq!(scratch.project_root, "/Users/alice/Projects/utensils/mold");
        assert_eq!(scratch.worktree_name.as_deref(), Some("scratchpad"));
    }

    #[test]
    fn user_override_prefix_wins_over_heuristics() {
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "/Users/alice/.omp/wt/custom-*".to_string(),
            "/Users/alice/Projects/acme/custom-app".to_string(),
        );
        let mut resolver = ProjectResolver::new(&overrides);
        let res = resolver.resolve("/Users/alice/.omp/wt/custom-feature", None);
        assert_eq!(res.project_root, "/Users/alice/Projects/acme/custom-app");
        assert_eq!(res.worktree_name.as_deref(), Some("custom-feature"));
    }
}
