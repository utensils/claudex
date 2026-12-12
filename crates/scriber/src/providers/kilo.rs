//! Kilo Code provider.
//!
//! Indexes Kilo Code VS Code / fork extension task directories
//! (`globalStorage/kilocode.kilo-code/tasks/`) by delegating to the shared
//! Cline/Roo task parser, plus standalone Kilo CLI SQLite (`~/.local/share/kilo/kilo.db`)
//! via the OpenCode-compatible SQLite reader when present.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::cline::ClineProvider;
use super::opencode::OpenCodeProvider;
use super::{DiscoveredFile, ProviderRecord, SessionProvider};

pub struct KiloProvider {
    extension: ClineProvider,
    cli_db: Option<OpenCodeProvider>,
}

impl KiloProvider {
    pub fn new() -> Result<Self> {
        let home = dirs::home_dir().context("could not find home directory")?;
        let extension = ClineProvider::for_extension(&home, "kilocode.kilo-code");
        let data = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| super::expand_home(v.trim()))
            .transpose()?
            .unwrap_or_else(|| home.join(".local/share"));
        let kilo_db = data.join("kilo/kilo.db");
        let cli_db = Some(OpenCodeProvider::at(kilo_db));
        Ok(Self { extension, cli_db })
    }

    pub fn at(root: PathBuf) -> Self {
        if root.extension().is_some_and(|e| e == "db") {
            Self {
                extension: ClineProvider::at(PathBuf::new()),
                cli_db: Some(OpenCodeProvider::at(root)),
            }
        } else {
            let db = root.join("kilo.db");
            Self {
                extension: ClineProvider::at(root),
                cli_db: db.is_file().then(|| OpenCodeProvider::at(db)),
            }
        }
    }
}

impl SessionProvider for KiloProvider {
    fn id(&self) -> &'static str {
        "kilo"
    }

    fn root_dir(&self) -> &Path {
        if self.extension.enabled() {
            self.extension.root_dir()
        } else if let Some(ref db) = self.cli_db {
            db.root_dir()
        } else {
            self.extension.root_dir()
        }
    }

    fn root_dirs(&self) -> Vec<PathBuf> {
        let mut roots = self.extension.root_dirs();
        if let Some(ref db) = self.cli_db {
            roots.extend(db.root_dirs());
        }
        roots.sort();
        roots.dedup();
        roots
    }

    fn enabled(&self) -> bool {
        self.extension.enabled() || self.cli_db.as_ref().is_some_and(SessionProvider::enabled)
    }

    fn enumerate(&self) -> Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();
        if self.extension.enabled() {
            files.extend(self.extension.enumerate()?);
        }
        if let Some(ref db) = self.cli_db
            && db.enabled()
        {
            files.extend(db.enumerate()?);
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn source_fingerprint(&self, file: &DiscoveredFile) -> Result<(i64, i64)> {
        if let Some(db_path) = file
            .path
            .parent()
            .filter(|p| p.extension().is_some_and(|e| e == "db"))
        {
            return OpenCodeProvider::at(db_path.to_path_buf()).source_fingerprint(file);
        }
        self.extension.source_fingerprint(file)
    }

    fn parse(&self, file: &DiscoveredFile) -> Result<ProviderRecord> {
        if let Some(db_path) = file
            .path
            .parent()
            .filter(|p| p.extension().is_some_and(|e| e == "db"))
        {
            return OpenCodeProvider::at(db_path.to_path_buf()).parse(file);
        }
        self.extension.parse(file)
    }
}
