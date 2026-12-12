//! Additive transcript discovery shared by the CLI and library.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Extra transcript directories (grouped by provider) and optional project
/// path normalization overrides (`pattern` → `canonical_project_root`).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderPaths>,
    /// Optional worktree/path normalization overrides (`prefix` or `prefix*` → canonical project root).
    #[serde(default)]
    pub projects: BTreeMap<String, String>,
    /// Optional default monthly budget in USD used by `scriber cost --budget`.
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    /// Optional custom per-million-token model pricing overrides keyed by
    /// exact model id or wildcard pattern (e.g. `"qwen-*"`, `"my-bedrock/*"`).
    #[serde(default)]
    pub pricing_overrides: BTreeMap<String, crate::types::ModelPricing>,
    /// Optional budget alert configuration for `scriber watch`.
    #[serde(default)]
    pub watch_alerts: Option<WatchAlertConfig>,
}

/// Optional budget threshold alerting settings for `scriber watch`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WatchAlertConfig {
    /// Monthly budget percentage thresholds that fire once per calendar month
    /// (default: `[75.0, 90.0, 100.0]`).
    #[serde(default)]
    pub thresholds_pct: Vec<f64>,
    /// Shell command executed when a threshold is crossed (`SCRIBER_ALERT_*` env vars set).
    #[serde(default)]
    pub command: Option<String>,
    /// Send a best-effort desktop notification (macOS / Linux) on threshold crossing.
    #[serde(default)]
    pub notify: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPaths {
    #[serde(default)]
    pub session_dirs: Vec<PathBuf>,
}

static CLI_CONFIG: OnceLock<SourceConfig> = OnceLock::new();

impl SourceConfig {
    /// Read JSON configuration. Relative directories resolve beside this file.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading configuration {}", path.display()))?;
        let mut config: Self = serde_json::from_str(&text)
            .with_context(|| format!("parsing configuration {}", path.display()))?;
        let absolute = std::fs::canonicalize(path)?;
        config.resolve(absolute.parent().unwrap_or(Path::new(".")))?;
        Ok(config)
    }

    pub(crate) fn resolve(&mut self, base: &Path) -> Result<()> {
        for (id, paths) in &mut self.providers {
            if !crate::filter::ProviderKind::ALL
                .iter()
                .any(|kind| kind.id() == id)
            {
                bail!("unknown session provider {id:?}");
            }
            for path in &mut paths.session_dirs {
                if path.as_os_str().is_empty() {
                    bail!("empty session directory for {id}");
                }
                *path = crate::providers::expand_home(&path.to_string_lossy())?;
                if path.is_relative() {
                    *path = base.join(&*path);
                }
            }
            paths.session_dirs.sort();
            paths.session_dirs.dedup();
        }
        if let Some(budget) = self.monthly_budget_usd
            && (!budget.is_finite() || budget <= 0.0)
        {
            bail!("monthly_budget_usd must be a positive finite number");
        }
        for (pattern, pricing) in &self.pricing_overrides {
            if pattern.trim().is_empty() {
                bail!("pricing_overrides pattern must not be empty");
            }
            for (field, val) in [
                ("input_per_mtok", pricing.input_per_mtok),
                ("output_per_mtok", pricing.output_per_mtok),
                ("cache_write_per_mtok", pricing.cache_write_per_mtok),
                ("cache_read_per_mtok", pricing.cache_read_per_mtok),
            ] {
                if !val.is_finite() || val < 0.0 {
                    bail!(
                        "pricing_overrides[{pattern:?}].{field} must be a non-negative finite number"
                    );
                }
            }
        }
        if let Some(alerts) = &self.watch_alerts {
            for &pct in &alerts.thresholds_pct {
                if !pct.is_finite() || pct <= 0.0 {
                    bail!("watch_alerts.thresholds_pct values must be positive finite numbers");
                }
            }
        }
        Ok(())
    }

    /// Add a CLI-style `PROVIDER=PATH` directory; does not replace defaults.
    pub fn add_directory(&mut self, value: &str) -> Result<()> {
        let (id, path) = value
            .split_once('=')
            .context("expected PROVIDER=PATH for --session-dir")?;
        self.providers
            .entry(id.to_string())
            .or_default()
            .session_dirs
            .push(PathBuf::from(path));
        self.resolve(&std::env::current_dir()?)
    }
}

/// Default configuration is `$SCRIBER_CONFIG` or `<state directory>/config.json`.
/// An absent default file is fine; an explicitly selected missing file is an error.
pub fn source_config() -> Result<SourceConfig> {
    if let Some(config) = CLI_CONFIG.get() {
        return Ok(config.clone());
    }
    load_selected(None)
}

fn load_selected(path: Option<&Path>) -> Result<SourceConfig> {
    if let Some(path) = path {
        return SourceConfig::load(path);
    }
    if let Some(path) = std::env::var_os("SCRIBER_CONFIG")
        && !path.is_empty()
    {
        return SourceConfig::load(Path::new(&path));
    }
    if let Some(path) = std::env::var_os("CLAUDEX_CONFIG")
        && !path.is_empty()
    {
        return SourceConfig::load(Path::new(&path));
    }
    let path = crate::scriber_dir()?.join("config.json");
    if path.exists() {
        SourceConfig::load(&path)
    } else {
        Ok(SourceConfig::default())
    }
}

/// Initialize immutable CLI overrides before running a command.
pub fn configure_cli(path: Option<&Path>, directories: &[String]) -> Result<()> {
    let mut config = load_selected(path)?;
    for directory in directories {
        config.add_directory(directory)?;
    }
    crate::types::set_pricing_overrides(&config.pricing_overrides);
    CLI_CONFIG
        .set(config)
        .map_err(|_| anyhow::anyhow!("CLI sources already configured"))
}
