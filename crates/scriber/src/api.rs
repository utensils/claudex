//! Preferred high-level API for embedding scriber.
//!
//! The lower-level [`crate::index::IndexStore`] remains available for callers
//! that need direct control over SQL-backed queries. This module keeps common
//! library usage small: configure providers, keep the index fresh, and ask for
//! typed reports.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::filter::{ProviderKind, QueryFilter, ResolvedFilter};
use crate::index::{
    ActivityData, CostSummary, FileModRow, IndexStore, IndexedSession, MergeReport, ModelUsageRow,
    PrLinkRow, ProjectSummaryRow, ProviderCostRow, ProviderStatusRow, RetentionStats,
    SearchFtsOptions, SearchHit, SearchIter, SessionCostRow, SessionDetail, SessionIter,
    SessionToolRow, SummaryData, TimelineRow, ToolRow, TurnStatsRow,
};
use crate::providers::Provider as ProviderImpl;
use crate::types::ModelPricing;

pub use crate::filter::{ProviderKind as Provider, QueryFilter as Filter};

const NO_PROVIDER_MATCH: &str = "__scriber_no_provider_match__";

/// Configuration for [`Scriber`].
#[derive(Debug, Clone, Default)]
pub struct ScriberConfig {
    /// Directory containing `index.db`. Defaults to `SCRIBER_DIR` or
    /// `~/.scriber`.
    pub state_dir: Option<PathBuf>,
    /// Providers to consider. Empty means every provider with an existing data
    /// root, matching CLI behavior.
    pub providers: Vec<ProviderKind>,
    /// Optional custom per-million-token model rate overrides keyed by exact
    /// model id or wildcard pattern (e.g. `"qwen-*"`, `"my-bedrock/*"`).
    pub pricing_overrides: BTreeMap<String, ModelPricing>,
}

/// Reusable scriber client.
pub struct Scriber {
    index: IndexStore,
    providers: Vec<ProviderImpl>,
    provider_scope: Vec<String>,
}

impl Scriber {
    pub fn new() -> Result<Self> {
        Self::with_config(ScriberConfig::default())
    }

    pub fn with_config(config: ScriberConfig) -> Result<Self> {
        let mut merged_overrides = crate::config::source_config()
            .map(|c| c.pricing_overrides)
            .unwrap_or_default();
        merged_overrides.extend(config.pricing_overrides.clone());
        crate::types::validate_pricing_overrides(&merged_overrides)?;
        crate::types::set_pricing_overrides(&merged_overrides);
        let index = match config.state_dir {
            Some(dir) => IndexStore::open_at(&dir.join("index.db"))?,
            None => IndexStore::open()?,
        };
        let providers = providers_for(&config.providers)?;
        let provider_scope = provider_scope(&providers);
        Ok(Self {
            index,
            providers,
            provider_scope,
        })
    }

    /// Construct with explicit additive sources instead of the on-disk source config.
    pub fn with_sources(
        config: ScriberConfig,
        sources: &crate::config::SourceConfig,
    ) -> Result<Self> {
        let mut merged_overrides = sources.pricing_overrides.clone();
        merged_overrides.extend(config.pricing_overrides.clone());
        crate::types::validate_pricing_overrides(&merged_overrides)?;
        crate::types::set_pricing_overrides(&merged_overrides);
        let index = match config.state_dir {
            Some(dir) => IndexStore::open_at(&dir.join("index.db"))?,
            None => IndexStore::open()?,
        };
        let mut providers = if config.providers.is_empty() {
            crate::providers::configured(sources)?
        } else {
            crate::providers::all_configured(sources)?
        };
        if !config.providers.is_empty() {
            providers.retain(|provider| {
                config
                    .providers
                    .iter()
                    .any(|kind| kind.id() == provider.id())
            });
        }
        let provider_scope = provider_scope(&providers);
        Ok(Self {
            index,
            providers,
            provider_scope,
        })
    }

    pub fn index(&self) -> &IndexStore {
        &self.index
    }

    pub fn index_mut(&mut self) -> &mut IndexStore {
        &mut self.index
    }

    pub fn ensure_fresh(&mut self) -> Result<()> {
        self.index.ensure_fresh(&self.providers)
    }

    pub fn sync_now(&mut self) -> Result<usize> {
        self.index.sync_now(&self.providers)
    }

    pub fn force_rebuild(&mut self) -> Result<usize> {
        self.index.force_rebuild(&self.providers)
    }

    /// Merge sessions and compressed messages from another scriber/claudex
    /// SQLite index (opened read-only) into this index.
    pub fn merge_index(&mut self, source_db: &Path) -> Result<MergeReport> {
        self.index.merge_from(source_db)
    }

    /// Lazily stream sessions in keyset-paginated batches (`O(batch_size)` memory).
    pub fn sessions_iter(
        &mut self,
        project: Option<&str>,
        file: Option<&str>,
        filter: QueryFilter,
        limit: Option<usize>,
    ) -> Result<SessionIter<'_>> {
        let filter = self.prepare(filter)?;
        Ok(self
            .index
            .query_sessions_iter(project, file, &filter, limit))
    }

    /// Lazily stream full-text search hits in paginated batches (`O(batch_size)` memory).
    pub fn search_iter(
        &mut self,
        query: &str,
        project: Option<&str>,
        filter: QueryFilter,
        role: Option<&str>,
        context: usize,
        limit: Option<usize>,
    ) -> Result<SearchIter<'_>> {
        let filter = self.prepare(filter)?;
        Ok(self
            .index
            .search_fts_iter(query, project, &filter, role, context, limit))
    }

    pub fn summary(&mut self, filter: QueryFilter) -> Result<SummaryData> {
        let filter = self.prepare(filter)?;
        self.index.query_summary(&filter)
    }

    pub fn sessions(
        &mut self,
        project: Option<&str>,
        file: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<IndexedSession>> {
        let filter = self.prepare(filter)?;
        self.index.query_sessions(project, file, &filter, limit)
    }

    pub fn search(
        &mut self,
        query: &str,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let filter = self.prepare(filter)?;
        self.index.search_fts(SearchFtsOptions {
            query,
            project_filter: None,
            filter: &filter,
            role_filter: None,
            tool_filter: None,
            file_filter: None,
            pr_filter: None,
            context: 0,
            limit,
        })
    }

    pub fn projects(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<ProjectSummaryRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_projects(project, &filter, limit)
    }

    pub fn costs_by_provider(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
    ) -> Result<Vec<ProviderCostRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_cost_by_provider(project, &filter)
    }

    pub fn costs_by_project(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<crate::index::ProjectCostRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_cost_by_project(project, &filter, limit)
    }

    pub fn costs_per_session(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<SessionCostRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_cost_per_session(project, &filter, limit)
    }

    pub fn cost_summary(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
    ) -> Result<CostSummary> {
        let filter = self.prepare(filter)?;
        self.index.query_cost_summary(project, &filter)
    }

    pub fn tools(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<ToolRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_tools_aggregate(project, &filter, limit)
    }

    pub fn tools_per_session(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<SessionToolRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_tools_per_session(project, &filter, limit)
    }

    pub fn models(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
    ) -> Result<Vec<ModelUsageRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_model_usage(project, &filter)
    }

    pub fn timeline(
        &mut self,
        filter: QueryFilter,
        weekly: bool,
        limit: usize,
    ) -> Result<Vec<TimelineRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_timeline(&filter, weekly, limit)
    }

    pub fn activity(&mut self, filter: QueryFilter, limit: usize) -> Result<ActivityData> {
        let filter = self.prepare(filter)?;
        self.index.query_activity(&filter, limit)
    }

    pub fn provider_status(
        &mut self,
        filter: QueryFilter,
        deep: bool,
    ) -> Result<Vec<ProviderStatusRow>> {
        let filter = self.prepare(filter)?;
        self.index.provider_status(&self.providers, deep, &filter)
    }

    pub fn retention_stats(&mut self, filter: QueryFilter) -> Result<RetentionStats> {
        let filter = self.prepare(filter)?;
        self.index.retention_stats(&filter)
    }

    pub fn session_detail(&mut self, file_path: &str) -> Result<Option<SessionDetail>> {
        self.ensure_fresh()?;
        let detail = self.index.query_session_detail(file_path)?;
        Ok(detail.filter(|row| self.provider_in_scope(&row.provider)))
    }

    pub fn session_matches(
        &mut self,
        selector: &str,
        project_filter: Option<&str>,
    ) -> Result<Vec<IndexedSession>> {
        self.ensure_fresh()?;
        let matches = self.index.query_session_matches(selector, project_filter)?;
        Ok(matches
            .into_iter()
            .filter(|row| self.provider_in_scope(&row.provider))
            .collect())
    }

    pub fn prs(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<PrLinkRow>> {
        let filter = self.prepare(filter)?;
        self.index.ensure_pr_links_fresh(&self.providers)?;
        self.index.query_pr_links(project, &filter, limit)
    }

    pub fn files(
        &mut self,
        project: Option<&str>,
        path: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<FileModRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_file_mods(project, path, &filter, limit)
    }

    pub fn turns(
        &mut self,
        project: Option<&str>,
        filter: QueryFilter,
        limit: usize,
    ) -> Result<Vec<TurnStatsRow>> {
        let filter = self.prepare(filter)?;
        self.index.query_turn_stats(project, &filter, limit)
    }

    fn prepare(&mut self, filter: QueryFilter) -> Result<ResolvedFilter> {
        self.ensure_fresh()?;
        let mut filter = filter.resolve()?;
        self.apply_provider_scope(&mut filter);
        Ok(filter)
    }

    fn apply_provider_scope(&self, filter: &mut ResolvedFilter) {
        if self.provider_scope.is_empty() {
            return;
        }

        if filter.providers.is_empty() {
            filter.providers = self.provider_scope.clone();
            return;
        }

        filter
            .providers
            .retain(|provider| self.provider_scope.iter().any(|id| id == provider));
        if filter.providers.is_empty() {
            filter.providers.push(NO_PROVIDER_MATCH.to_string());
        }
    }

    fn provider_in_scope(&self, provider: &str) -> bool {
        self.provider_scope.is_empty() || self.provider_scope.iter().any(|id| id == provider)
    }
}

fn provider_scope(providers: &[ProviderImpl]) -> Vec<String> {
    let mut scope: Vec<String> = providers
        .iter()
        .map(|provider| provider.id().to_string())
        .collect();
    scope.sort();
    scope.dedup();
    scope
}

fn providers_for(kinds: &[ProviderKind]) -> Result<Vec<ProviderImpl>> {
    let sources = crate::config::source_config()?;
    let mut providers = if kinds.is_empty() {
        crate::providers::configured(&sources)?
    } else {
        crate::providers::all_configured(&sources)?
    };
    if !kinds.is_empty() {
        providers.retain(|provider| kinds.iter().any(|kind| kind.id() == provider.id()));
    }
    Ok(providers)
}
