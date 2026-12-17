use std::collections::BTreeMap;
use std::sync::{LazyLock, RwLock};

use chrono::{DateTime, Utc};

/// Coverage of the cache creation counter, independent of token volume.
/// Reported and unreported count selected usage samples (including numeric
/// zero). Legacy rows lack sample counts, so unknown counts stored rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct CacheWriteCoverage {
    pub reported: i64,
    pub unreported: i64,
    pub unknown: i64,
}

impl CacheWriteCoverage {
    pub fn add(&mut self, other: Self) {
        self.reported += other.reported;
        self.unreported += other.unreported;
        self.unknown += other.unknown;
    }

    pub(crate) fn observe(&mut self, writes: Option<u64>) {
        if writes.is_some() {
            self.reported += 1;
        } else {
            self.unreported += 1;
        }
    }

    /// Providers without a write field can still supply token totals.
    pub(crate) fn for_usage(mut self, usage: &TokenUsage) -> Self {
        if self == Self::default() && usage.total_tokens() > 0 {
            self.unreported = 1;
        }
        self
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_read_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPricing {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    #[serde(default)]
    pub cache_write_per_mtok: f64,
    #[serde(default)]
    pub cache_read_per_mtok: f64,
}

type PricingOverrideRegistry = (Vec<(String, ModelPricing)>, String);

static PRICING_OVERRIDES: LazyLock<RwLock<PricingOverrideRegistry>> =
    LazyLock::new(|| RwLock::new((Vec::new(), String::new())));

fn normalize_pricing_overrides(
    overrides: &BTreeMap<String, ModelPricing>,
) -> Vec<(String, ModelPricing)> {
    let mut deduped: BTreeMap<String, ModelPricing> = BTreeMap::new();
    for (k, v) in overrides {
        let key = k.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        if !v.input_per_mtok.is_finite()
            || v.input_per_mtok < 0.0
            || !v.output_per_mtok.is_finite()
            || v.output_per_mtok < 0.0
            || !v.cache_write_per_mtok.is_finite()
            || v.cache_write_per_mtok < 0.0
            || !v.cache_read_per_mtok.is_finite()
            || v.cache_read_per_mtok < 0.0
        {
            continue;
        }
        deduped.insert(key, v.clone());
    }
    let mut entries: Vec<(String, ModelPricing)> = deduped.into_iter().collect();
    entries.sort_by(|a, b| {
        let a_wild = a.0.contains('*');
        let b_wild = b.0.contains('*');
        a_wild
            .cmp(&b_wild)
            .then_with(|| b.0.len().cmp(&a.0.len()))
            .then_with(|| a.0.cmp(&b.0))
    });
    entries
}

fn fingerprint_normalized_entries(entries: &[(String, ModelPricing)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut sorted: Vec<&(String, ModelPricing)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    for (k, v) in sorted {
        out.push_str(&format!(
            "{k}={:.6}:{:.6}:{:.6}:{:.6};",
            v.input_per_mtok, v.output_per_mtok, v.cache_write_per_mtok, v.cache_read_per_mtok
        ));
    }
    out
}

/// Validate a custom pricing override map before applying it.
pub fn validate_pricing_overrides(
    overrides: &BTreeMap<String, ModelPricing>,
) -> anyhow::Result<()> {
    for (pattern, pricing) in overrides {
        if pattern.trim().is_empty() {
            anyhow::bail!("pricing_overrides pattern must not be empty");
        }
        for (field, val) in [
            ("input_per_mtok", pricing.input_per_mtok),
            ("output_per_mtok", pricing.output_per_mtok),
            ("cache_write_per_mtok", pricing.cache_write_per_mtok),
            ("cache_read_per_mtok", pricing.cache_read_per_mtok),
        ] {
            if !val.is_finite() || val < 0.0 {
                anyhow::bail!(
                    "pricing_overrides[{pattern:?}].{field} must be a non-negative finite number"
                );
            }
        }
    }
    Ok(())
}

/// Install process-wide custom model rate overrides (loaded from `config.json`
/// `pricing_overrides` or `ScriberConfig::pricing_overrides`). Exact patterns
/// take precedence over wildcard (`*`) patterns, and longer patterns match
/// before shorter ones.
pub fn set_pricing_overrides(overrides: &BTreeMap<String, ModelPricing>) {
    let entries = normalize_pricing_overrides(overrides);
    let fp = fingerprint_normalized_entries(&entries);
    if let Ok(mut guard) = PRICING_OVERRIDES.write() {
        *guard = (entries, fp);
    }
}

/// Deterministic fingerprint of a pricing override map (empty when no overrides
/// are configured), used by `IndexStore` to trigger automatic in-place
/// repricing whenever custom rates change.
pub fn pricing_overrides_fingerprint(overrides: &BTreeMap<String, ModelPricing>) -> String {
    let entries = normalize_pricing_overrides(overrides);
    fingerprint_normalized_entries(&entries)
}

/// Return the fingerprint of currently active pricing overrides.
pub fn active_pricing_overrides_fingerprint() -> String {
    PRICING_OVERRIDES
        .read()
        .map(|g| g.1.clone())
        .unwrap_or_default()
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut pos = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if idx == parts.len() - 1 {
            if !text[pos..].ends_with(part) {
                return false;
            }
            pos = text.len();
        } else if let Some(found) = text[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    true
}

fn lookup_pricing_override(raw_lower: &str) -> Option<ModelPricing> {
    let guard = PRICING_OVERRIDES.read().ok()?;
    for (pattern, pricing) in &guard.0 {
        if glob_matches(pattern, raw_lower) {
            return Some(pricing.clone());
        }
    }
    None
}

impl ModelPricing {
    /// Per-million-token pricing for a model id.
    ///
    /// Missing/empty model ids preserve the historical Claude Sonnet fallback
    /// for old Claude transcripts that did not record a model. Non-empty model
    /// ids are only priced when we recognize a priced family. Unknown, local,
    /// and open-weight models are treated as free unless the provider supplied
    /// an embedded cost (see `ModelSessionStats::embedded_cost`). This avoids
    /// fabricating Sonnet charges for Ollama/MLX/vLLM/OpenRouter-style models.
    pub fn for_model(model: Option<&str>) -> Self {
        let raw = model.unwrap_or("").trim().to_ascii_lowercase();
        if !raw.is_empty()
            && let Some(overridden) = lookup_pricing_override(&raw)
        {
            return overridden;
        }
        if raw.is_empty() {
            return sonnet_pricing();
        }
        // Explicitly free OpenRouter variants or local/self-hosted model namespaces.
        if raw.ends_with(":free")
            || raw.starts_with("ollama/")
            || raw.starts_with("local/")
            || raw.starts_with("lmstudio/")
            || raw.starts_with("vllm/")
            || raw.starts_with("mlx/")
        {
            return free_pricing();
        }
        // Strip OpenRouter routing suffixes (`:nitro`, `:floor`, `:online`, `:exacto`).
        let m = raw
            .rsplit_once(':')
            .and_then(|(base, tag)| {
                matches!(tag, "nitro" | "floor" | "online" | "exacto" | "thinking").then_some(base)
            })
            .unwrap_or(&raw)
            .to_string();
        let pricing = Self::for_normalized_model(&m);
        if pricing.input_per_mtok > 0.0 || pricing.output_per_mtok > 0.0 {
            return pricing;
        }
        // Fallback: peel trailing reasoning/effort/tier suffixes iteratively
        // (e.g. `gemini-4-hydrogen-tiered-high`, `gemini-4-neon-thinking-high`, `gpt-6-sol-xhigh`).
        let mut cur = m.as_str();
        for _ in 0..3 {
            let Some(stripped) = strip_effort_suffix(cur) else {
                break;
            };
            let p = Self::for_normalized_model(stripped);
            if p.input_per_mtok > 0.0 || p.output_per_mtok > 0.0 {
                return p;
            }
            cur = stripped;
        }
        pricing
    }

    fn for_normalized_model(m: &str) -> Self {
        if is_claude_fable_5_2(m) && m.contains("fast") {
            // Fable/Mythos 5.2 fast mode: $16/$80, with the 1.25x write and
            // 0.025x read multipliers stacking on the fast input rate.
            Self {
                input_per_mtok: 16.0,
                output_per_mtok: 80.0,
                cache_write_per_mtok: 20.0,
                cache_read_per_mtok: 0.40,
            }
        } else if is_claude_fable_5_2(m) {
            // Verified 2026-11-18: Fable/Mythos 5.2 cut the 5.1 card by 20%.
            Self {
                input_per_mtok: 8.0,
                output_per_mtok: 40.0,
                cache_write_per_mtok: 10.0,
                cache_read_per_mtok: 0.20,
            }
        } else if is_claude_fable_5_1(m) {
            // Fable/Mythos 5.1 keep the $10/$50 base rate, but cache reads
            // are $0.25/MTok instead of the older generation's $1/MTok.
            Self {
                input_per_mtok: 10.0,
                output_per_mtok: 50.0,
                cache_write_per_mtok: 12.50,
                cache_read_per_mtok: 0.25,
            }
        } else if is_claude_fable_tier(m) {
            Self {
                input_per_mtok: 10.0,
                output_per_mtok: 50.0,
                cache_write_per_mtok: 12.50,
                cache_read_per_mtok: 1.00,
            }
        } else if is_claude_opus_5_5(m) && m.contains("fast") {
            Self {
                input_per_mtok: 8.0,
                output_per_mtok: 40.0,
                cache_write_per_mtok: 10.0,
                cache_read_per_mtok: 0.40,
            }
        } else if is_claude_opus_5_5(m) {
            Self {
                input_per_mtok: 4.0,
                output_per_mtok: 20.0,
                cache_write_per_mtok: 5.0,
                cache_read_per_mtok: 0.20,
            }
        } else if is_claude_opus_fast(m) {
            // Fast mode (research preview) carries premium rates over standard
            // Opus 5 / 4.8: $10/$50. The cache multipliers (1.25x write /
            // 0.1x read) stack on the fast input rate.
            Self {
                input_per_mtok: 10.0,
                output_per_mtok: 50.0,
                cache_write_per_mtok: 12.50,
                cache_read_per_mtok: 1.00,
            }
        } else if is_claude_opus_latest(m) {
            Self {
                input_per_mtok: 5.0,
                output_per_mtok: 25.0,
                cache_write_per_mtok: 6.25,
                cache_read_per_mtok: 0.50,
            }
        } else if m.contains("opus") {
            Self {
                input_per_mtok: 15.0,
                output_per_mtok: 75.0,
                cache_write_per_mtok: 18.75,
                cache_read_per_mtok: 1.50,
            }
        } else if is_claude_5_5(m, "haiku") {
            // Standard <=100K prompt card. This method also prices aggregated
            // session usage, so a request threshold must not be applied here.
            Self {
                input_per_mtok: 0.10,
                output_per_mtok: 0.50,
                cache_write_per_mtok: 0.125,
                cache_read_per_mtok: 0.01,
            }
        } else if is_claude_haiku_latest(m) {
            Self {
                input_per_mtok: 1.0,
                output_per_mtok: 5.0,
                cache_write_per_mtok: 1.25,
                cache_read_per_mtok: 0.10,
            }
        } else if is_claude_haiku_3(m) {
            // Claude 3 Haiku — the cheapest legacy Haiku tier ($0.25/$1.25).
            Self {
                input_per_mtok: 0.25,
                output_per_mtok: 1.25,
                cache_write_per_mtok: 0.3125,
                cache_read_per_mtok: 0.025,
            }
        } else if m.contains("haiku") {
            // Claude 3.5 Haiku (revised Dec 2024) and any other legacy Haiku.
            Self {
                input_per_mtok: 0.80,
                output_per_mtok: 4.0,
                cache_write_per_mtok: 1.00,
                cache_read_per_mtok: 0.08,
            }
        } else if is_claude_5_5(m, "sonnet") {
            Self {
                input_per_mtok: 2.0,
                output_per_mtok: 10.0,
                cache_write_per_mtok: 2.50,
                cache_read_per_mtok: 0.10,
            }
        } else if is_claude_sonnet_5(m) {
            // Anthropic made the launch $2/$10 rate permanent in September 2026.
            Self {
                input_per_mtok: 2.0,
                output_per_mtok: 10.0,
                cache_write_per_mtok: 2.50,
                cache_read_per_mtok: 0.20,
            }
        } else if m.contains("sonnet") {
            sonnet_pricing()
        } else if matches_model_id(m, "gpt-6.3-astra")
            || matches_model_id(m, "gpt-6.3-astra-healthcare")
            || matches_model_id(m, "gpt-6.2-astra")
            || matches_model_id(m, "gpt-6.2-astra-law")
            || matches_model_id(m, "gpt-6.2-astra-healthcare")
        {
            // Verified 2026-12-12 (GPT-6.3 Astra, GPT-6.2/6.3 Astra Healthcare)
            // and 2026-11-18 (GPT-6.2 Astra / Law) against the official pricing
            // table. Like GPT-6.1 Sol, GPT-6.2/6.3 cache reads are 5% of input.
            // The Law and Healthcare variants' rates are promotional at least
            // through 2026-12-31.
            openai_6x_pricing(8.0, 40.0)
        } else if matches_model_id(m, "gpt-6.2-sol") {
            openai_6x_pricing(2.0, 10.0)
        } else if matches_model_id(m, "gpt-6.1-terra") {
            openai_6x_pricing(1.0, 5.0)
        } else if matches_model_id(m, "gpt-6-cyber") {
            openai_56_pricing(20.0, 100.0)
        } else if matches_model_id(m, "gpt-6-rosalind") {
            // Promotional at least through 2026-12-31.
            openai_56_pricing(10.0, 50.0)
        } else if matches_model_id(m, "gpt-6-astra-law") {
            // No separate cache-write fee is published; estimate any recorded
            // cache creation at the ordinary input rate.
            openai_pricing(10.0, 1.0, 50.0)
        } else if matches_model_id(m, "gpt-6-astra") {
            // Standard short-context rates, verified 2026-09-10:
            // https://developers.openai.com/api/docs/models/gpt-6-astra
            openai_56_pricing(10.0, 50.0)
        } else if matches_model_id(m, "gpt-6.1-sol") {
            // Verified 2026-10-21 against the official GPT-6.1 Sol model card:
            // cache reads are 5% of input, versus 10% for GPT-6 Sol.
            openai_6x_pricing(2.0, 10.0)
        } else if matches_model_id(m, "gpt-6-sol") {
            openai_56_pricing(2.0, 10.0)
        } else if matches_model_id(m, "gpt-6-luna") {
            openai_56_pricing(0.10, 0.50)
        } else if matches_model_id(m, "gpt-5.6-cyber") {
            openai_56_pricing(12.50, 75.0)
        } else if matches_model_id(m, "gpt-5.6-sol")
            || matches_model_id(m, "gpt-5.6")
            || matches_model_id(m, "gpt-daybreak-blue-latest")
        {
            // GPT-5.6+ bills cache writes at 1.25x uncached input and cache
            // reads at 0.1x, unlike earlier OpenAI models in this table.
            openai_56_pricing(4.0, 20.0)
        } else if matches_model_id(m, "gpt-5.6-terra") {
            openai_56_pricing(2.0, 12.0)
        } else if matches_model_id(m, "gpt-5.6-luna") {
            openai_56_pricing(0.20, 1.20)
        } else if matches_model_id(m, "gpt-rosalind-research")
            || matches_model_id(m, "gpt-rosalind-discovery")
        {
            // Rosalind has no separate cache-write fee; estimate any recorded
            // cache creation at the ordinary input rate.
            openai_pricing(5.0, 0.50, 25.0)
        } else if m.contains("gpt-5.6") {
            free_pricing()
        } else if matches_model_id(m, "gpt-5.5-cyber") {
            openai_pricing(12.50, 1.25, 75.0)
        } else if has_any(m, &["gpt-5.5-pro"]) {
            openai_pricing(30.0, 30.0, 180.0)
        } else if has_any(m, &["gpt-5.5"]) {
            openai_pricing(5.0, 0.50, 30.0)
        } else if has_any(m, &["gpt-5.4-pro"]) {
            openai_pricing(30.0, 30.0, 180.0)
        } else if has_any(m, &["gpt-5.4-mini"]) {
            openai_pricing(0.75, 0.075, 4.50)
        } else if has_any(m, &["gpt-5.4-nano"]) {
            openai_pricing(0.20, 0.02, 1.25)
        } else if has_any(m, &["gpt-5.4"]) {
            openai_pricing(2.50, 0.25, 15.0)
        } else if has_any(m, &["gpt-5.2-pro"]) {
            openai_pricing(21.0, 21.0, 168.0)
        } else if has_any(m, &["gpt-5.3-codex", "gpt-5.2-codex", "gpt-5.2"]) {
            openai_pricing(1.75, 0.175, 14.0)
        } else if has_any(m, &["gpt-5-pro"]) {
            openai_pricing(15.0, 15.0, 120.0)
        } else if has_any(m, &["gpt-5.1-codex-mini", "gpt-5-codex-mini", "gpt-5-mini"]) {
            openai_pricing(0.25, 0.025, 2.0)
        } else if has_any(m, &["gpt-5-nano"]) {
            openai_pricing(0.05, 0.005, 0.40)
        } else if is_gpt5(m) {
            Self {
                input_per_mtok: 1.25,
                output_per_mtok: 10.0,
                cache_write_per_mtok: 1.25,
                cache_read_per_mtok: 0.125,
            }
        } else if has_any(m, &["gpt-4.1-mini"]) {
            openai_pricing(0.40, 0.10, 1.60)
        } else if has_any(m, &["gpt-4.1-nano"]) {
            openai_pricing(0.10, 0.025, 0.40)
        } else if has_any(m, &["gpt-4.1"]) {
            openai_pricing(2.0, 0.50, 8.0)
        } else if has_any(m, &["gpt-4.5"]) {
            // GPT-4.5 preview ("Orion") — premium research-preview pricing.
            openai_pricing(75.0, 37.50, 150.0)
        } else if has_any(m, &["gpt-4o-mini"]) {
            openai_pricing(0.15, 0.075, 0.60)
        } else if has_any(m, &["gpt-4o-2024-05-13"]) {
            openai_pricing(5.0, 5.0, 15.0)
        } else if has_any(m, &["gpt-4-turbo", "gpt-4-1106", "gpt-4-0125"]) {
            // GPT-4 Turbo — predates prompt caching, so cache rates = input.
            openai_pricing(10.0, 10.0, 30.0)
        } else if has_any(m, &["gpt-4-32k"]) {
            openai_pricing(60.0, 60.0, 120.0)
        } else if is_gpt4_classic(m) {
            // Original GPT-4 (8k) — far pricier than GPT-4o / GPT-4.1.
            openai_pricing(30.0, 30.0, 60.0)
        } else if is_gpt4(m) {
            // GPT-4o (base) and anything else in the gpt-4 family.
            openai_pricing(2.50, 1.25, 10.0)
        } else if matches_model_or_snapshot(m, "o1-pro") {
            openai_pricing(150.0, 150.0, 600.0)
        } else if matches_model_or_snapshot(m, "o1-mini") {
            openai_pricing(1.10, 0.55, 4.40)
        } else if matches_model_or_snapshot(m, "o1-preview") || matches_model_or_snapshot(m, "o1") {
            openai_pricing(15.0, 7.50, 60.0)
        } else if matches_model_or_snapshot(m, "o3-pro") {
            openai_pricing(20.0, 20.0, 80.0)
        } else if matches_model_or_snapshot(m, "o3-mini") {
            openai_pricing(1.10, 0.55, 4.40)
        } else if matches_model_or_snapshot(m, "o3") {
            openai_pricing(2.0, 0.50, 8.0)
        } else if matches_model_or_snapshot(m, "o4-mini") {
            openai_pricing(1.10, 0.275, 4.40)
        } else if matches_model_or_snapshot(m, "codex-mini-latest") {
            openai_pricing(1.50, 0.375, 6.0)
        } else if matches_model_or_snapshot(m, "gpt-3.5-turbo")
            || matches_model_id(m, "gpt-3.5-turbo-0125")
        {
            openai_pricing(0.50, 0.50, 1.50)
        } else if ["gemini-3.8-flash", "gemini-3.7-flash", "gemini-3.6-flash"]
            .iter()
            .any(|id| matches_model_or_snapshot(m, id))
        {
            // Google paid-tier Standard promotional text-token rates through
            // 2026-12-31. Cache creation is estimated at input price because
            // transcript usage lacks Google's cache storage duration.
            openai_pricing(0.75, 0.075, 3.75)
        } else if matches_model_or_snapshot(m, "gemini-4-carbon")
            || matches_model_or_snapshot(m, "gemini-4-argon")
        {
            // Permanent rate card effective 2026-12-01 ($4/$20, $0.20 cache reads).
            openai_pricing(4.0, 0.20, 20.0)
        } else if matches_model_or_snapshot(m, "gemini-4-neon") {
            openai_pricing(3.0, 0.15, 15.0)
        } else if matches_model_or_snapshot(m, "gemini-4-hydrogen") {
            openai_pricing(1.50, 0.075, 7.50)
        } else if matches_model_or_snapshot(m, "gemini-3.5-flash-lite") {
            openai_pricing(0.30, 0.03, 2.50)
        } else if matches_model_or_snapshot(m, "gemini-3.5-flash") {
            // No longer on Google's rate card; kept for retained sessions.
            openai_pricing(1.50, 0.15, 9.0)
        } else if matches_model_or_snapshot(m, "gemini-3.1-pro")
            || matches_model_or_snapshot(m, "gemini-3.1-pro-preview")
            || matches_model_or_snapshot(m, "gemini-3.1-pro-preview-customtools")
            || matches_model_or_snapshot(m, "gemini-3-pro")
            || matches_model_or_snapshot(m, "gemini-3-pro-preview")
        {
            // <=200K prompt card; the >200K band is not inferred.
            openai_pricing(2.0, 0.20, 12.0)
        } else if matches_model_or_snapshot(m, "gemini-3.1-flash-lite") {
            openai_pricing(0.25, 0.025, 1.50)
        } else if matches_model_or_snapshot(m, "gemini-3-flash")
            || matches_model_or_snapshot(m, "gemini-3-flash-preview")
        {
            openai_pricing(0.50, 0.05, 3.0)
        } else if matches_model_or_snapshot(m, "gemini-2.5-pro") {
            // <=200K prompt card. Requests route to Gemini 3.8 Flash from
            // 2026-12-01, but historical 2.5 Pro sessions keep this card.
            openai_pricing(1.25, 0.125, 10.0)
        } else if matches_model_or_snapshot(m, "gemini-2.5-flash-lite") {
            openai_pricing(0.10, 0.01, 0.40)
        } else if matches_model_or_snapshot(m, "gemini-2.5-flash") {
            openai_pricing(0.30, 0.03, 2.50)
        } else if matches_model_or_snapshot(m, "gemini-2.0-flash-lite") {
            openai_pricing(0.075, 0.01875, 0.30)
        } else if matches_model_or_snapshot(m, "gemini-2.0-flash") {
            openai_pricing(0.10, 0.025, 0.40)
        } else if matches_model_or_snapshot(m, "gemini-1.5-pro") {
            openai_pricing(1.25, 0.3125, 5.0)
        } else if matches_model_or_snapshot(m, "gemini-1.5-flash") {
            openai_pricing(0.075, 0.01875, 0.30)
        } else if matches_model_or_snapshot(m, "grok-4.7")
            || matches_model_or_snapshot(m, "grok-4.6")
        {
            // xAI Standard global rates below the 200K prompt threshold.
            openai_pricing(2.0, 0.50, 6.0)
        } else if matches_model_or_snapshot(m, "grok-4.5") {
            openai_pricing(2.0, 0.30, 6.0)
        } else if [
            "grok-4.3",
            "grok-4.20-0309-reasoning",
            "grok-4.20-0309-non-reasoning",
            "grok-4.20-multi-agent-0309",
        ]
        .iter()
        .any(|id| matches_model_or_snapshot(m, id))
        {
            openai_pricing(1.25, 0.20, 2.50)
        } else if matches_model_or_snapshot(m, "grok-4-fast")
            || matches_model_or_snapshot(m, "grok-code-fast-1")
        {
            openai_pricing(0.20, 0.05, 0.50)
        } else if matches_model_or_snapshot(m, "grok-4")
            || matches_model_id(m, "grok-4-0709")
            || matches_model_or_snapshot(m, "grok-3")
        {
            openai_pricing(3.0, 0.75, 15.0)
        } else if matches_model_or_snapshot(m, "grok-3-mini") {
            openai_pricing(0.30, 0.075, 0.50)
        } else if matches_model_or_snapshot(m, "grok-build-0.1") {
            openai_pricing(1.0, 0.20, 2.0)
        } else if matches_model_or_snapshot(m, "deepseek-reasoner")
            || matches_model_or_snapshot(m, "deepseek-r1")
        {
            openai_pricing(0.55, 0.14, 2.19)
        } else if matches_model_or_snapshot(m, "deepseek-chat")
            || matches_model_or_snapshot(m, "deepseek-v3")
        {
            openai_pricing(0.27, 0.07, 1.10)
        } else if matches_model_or_snapshot(m, "codestral")
            || matches_model_or_snapshot(m, "devstral-medium")
        {
            openai_pricing(0.30, 0.30, 0.90)
        } else if matches_model_or_snapshot(m, "mistral-large") {
            openai_pricing(2.0, 2.0, 6.0)
        } else {
            free_pricing()
        }
    }

    /// Short display label for a model's family.
    pub fn name(model: Option<&str>) -> &'static str {
        let raw = model.unwrap_or("").trim().to_ascii_lowercase();
        let m = raw
            .rsplit_once(':')
            .and_then(|(base, tag)| {
                matches!(tag, "nitro" | "floor" | "online" | "exacto" | "thinking").then_some(base)
            })
            .unwrap_or(&raw);
        let label = Self::name_normalized(m);
        if label != "Other" {
            return label;
        }
        let mut cur = m;
        for _ in 0..3 {
            let Some(stripped) = strip_effort_suffix(cur) else {
                break;
            };
            let next = Self::name_normalized(stripped);
            if next != "Other" {
                return next;
            }
            cur = stripped;
        }
        label
    }

    fn name_normalized(m: &str) -> &'static str {
        if m.trim().is_empty() {
            "Sonnet"
        } else if m.contains("fable") {
            "Fable"
        } else if m.contains("mythos") {
            "Mythos"
        } else if m.contains("opus") {
            "Opus"
        } else if m.contains("haiku") {
            "Haiku"
        } else if m.contains("sonnet") {
            "Sonnet"
        } else if [
            "gpt-6-astra",
            "gpt-6.2-astra",
            "gpt-6.3-astra",
            "gpt-6-astra-law",
            "gpt-6.2-astra-law",
            "gpt-6.2-astra-healthcare",
            "gpt-6.3-astra-healthcare",
        ]
        .iter()
        .any(|id| matches_model_id(m, id))
        {
            "Astra"
        } else if ["gpt-6-sol", "gpt-6.1-sol", "gpt-6.2-sol"]
            .iter()
            .any(|id| matches_model_id(m, id))
        {
            "Sol"
        } else if matches_model_id(m, "gpt-6.1-terra") {
            "Terra"
        } else if matches_model_id(m, "gpt-6-cyber") {
            "Cyber"
        } else if matches_model_id(m, "gpt-6-rosalind") {
            "Rosalind"
        } else if matches_model_id(m, "gpt-6-luna") {
            "Luna"
        } else if matches_model_id(m, "gpt-5.6-cyber") || matches_model_id(m, "gpt-5.5-cyber") {
            "Cyber"
        } else if matches_model_id(m, "gpt-5.6-sol")
            || matches_model_id(m, "gpt-5.6")
            || matches_model_id(m, "gpt-daybreak-blue-latest")
        {
            "Sol"
        } else if matches_model_id(m, "gpt-5.6-terra") {
            "Terra"
        } else if matches_model_id(m, "gpt-5.6-luna") {
            "Luna"
        } else if matches_model_id(m, "gpt-rosalind-research")
            || matches_model_id(m, "gpt-rosalind-discovery")
        {
            "Rosalind"
        } else if has_any(m, &["gpt-oss", "gpt_oss", "gptoss"]) {
            "GPT-OSS"
        } else if is_gpt5(m) {
            "GPT-5"
        } else if is_gpt4(m) {
            "GPT-4"
        } else if matches_model_or_snapshot(m, "o1")
            || matches_model_or_snapshot(m, "o1-pro")
            || matches_model_or_snapshot(m, "o1-mini")
            || matches_model_or_snapshot(m, "o1-preview")
        {
            "o1"
        } else if matches_model_or_snapshot(m, "o3")
            || matches_model_or_snapshot(m, "o3-mini")
            || matches_model_or_snapshot(m, "o3-pro")
        {
            "o3"
        } else if matches_model_or_snapshot(m, "o4-mini") {
            "o4"
        } else if m.contains("gpt-3.5") {
            "GPT-3.5"
        } else if has_any(m, &["qwen", "qwq"]) {
            "Qwen"
        } else if has_any(m, &["deepseek"]) {
            "DeepSeek"
        } else if has_any(m, &["gemma"]) {
            "Gemma"
        } else if has_any(m, &["llama", "codellama"]) {
            "Llama"
        } else if has_any(
            m,
            &[
                "mistral",
                "mixtral",
                "codestral",
                "devstral",
                "ministral",
                "magistral",
            ],
        ) {
            "Mistral"
        } else if has_any(m, &["phi-", "phi_", "phi3", "phi4"]) {
            "Phi"
        } else if has_any(m, &["chatglm", "glm-"]) {
            "GLM"
        } else if has_any(m, &["granite"]) {
            "Granite"
        } else if has_any(m, &["falcon"]) {
            "Falcon"
        } else if has_any(m, &["olmo"]) {
            "OLMo"
        } else if has_any(m, &["bloom"]) {
            "BLOOM"
        } else if has_any(m, &["starcoder"]) {
            "StarCoder"
        } else if has_any(m, &["gemini"]) {
            "Gemini"
        } else if has_any(m, &["grok"]) {
            "Grok"
        } else if has_any(m, &["command-r", "command_r", "command r", "cohere"]) {
            "Command R"
        } else if has_any(m, &["nemotron"]) {
            "Nemotron"
        } else if has_any(m, &["kimi", "moonshot"]) {
            "Kimi"
        } else if has_any(m, &["ernie"]) {
            "ERNIE"
        } else if has_any(m, &["hunyuan"]) {
            "Hunyuan"
        } else if has_any(m, &["internlm"]) {
            "InternLM"
        } else if has_any(m, &["baichuan"]) {
            "Baichuan"
        } else if has_any(m, &["minimax"]) {
            "MiniMax"
        } else if has_any(m, &["doubao", "seed"]) {
            "Seed"
        } else if has_any(m, &["yi-"]) || m == "yi" {
            "Yi"
        } else if has_any(m, &["nova"]) {
            "Nova"
        } else if has_any(m, &["titan"]) {
            "Titan"
        } else if has_any(m, &["sonar", "perplexity"]) {
            "Sonar"
        } else if has_any(m, &["solar"]) {
            "SOLAR"
        } else if has_any(m, &["dbrx"]) {
            "DBRX"
        } else if has_any(m, &["jamba"]) {
            "Jamba"
        } else if has_any(m, &["llava"]) {
            "LLaVA"
        } else {
            "Other"
        }
    }
}

fn is_gpt5(m: &str) -> bool {
    m.contains("gpt-5") || m.contains("gpt5")
}

/// GPT-6.1+ card: cache writes at 1.25x uncached input, reads at 0.05x.
fn openai_6x_pricing(input_per_mtok: f64, output_per_mtok: f64) -> ModelPricing {
    ModelPricing {
        input_per_mtok,
        output_per_mtok,
        cache_write_per_mtok: input_per_mtok * 1.25,
        cache_read_per_mtok: input_per_mtok * 0.05,
    }
}

fn openai_56_pricing(input_per_mtok: f64, output_per_mtok: f64) -> ModelPricing {
    ModelPricing {
        input_per_mtok,
        output_per_mtok,
        cache_write_per_mtok: input_per_mtok * 1.25,
        cache_read_per_mtok: input_per_mtok * 0.10,
    }
}

fn is_gpt4(m: &str) -> bool {
    m.contains("gpt-4") || m.contains("gpt4")
}

fn is_claude_opus_fast(m: &str) -> bool {
    // Fast mode is supported on Opus 5, Opus 5.5, and Opus 4.8. Recognize the
    // explicit `-fast` variants used by pricing callers.
    has_any(m, &["opus-5", "opus-4-8", "opus-4.8"]) && m.contains("fast")
}

fn is_claude_opus_5_5(m: &str) -> bool {
    has_any(m, &["opus-5-5", "opus-5.5"])
}

fn is_claude_5_5(m: &str, family: &str) -> bool {
    m.contains(&format!("{family}-5-5")) || m.contains(&format!("{family}-5.5"))
}

fn is_claude_fable_5_2(m: &str) -> bool {
    has_any(m, &["fable-5-2", "fable-5.2", "mythos-5-2", "mythos-5.2"])
}

fn is_claude_fable_5_1(m: &str) -> bool {
    has_any(m, &["fable-5-1", "fable-5.1", "mythos-5-1", "mythos-5.1"])
}

fn is_claude_fable_tier(m: &str) -> bool {
    // Claude Fable 5 (`claude-fable-5`) and the limited-availability Claude
    // Mythos 5 / Mythos Preview share the same published $10/$50 rate card.
    has_any(m, &["fable", "mythos"])
}

fn is_claude_opus_latest(m: &str) -> bool {
    has_any(
        m,
        &[
            "opus-4-5", "opus-4.5", "opus-4-6", "opus-4.6", "opus-4-7", "opus-4.7", "opus-4-8",
            "opus-4.8", "opus-5",
        ],
    )
}

fn is_claude_sonnet_5(m: &str) -> bool {
    has_any(m, &["sonnet-5", "sonnet-5.0"])
}

fn is_claude_haiku_latest(m: &str) -> bool {
    has_any(m, &["haiku-4-5", "haiku-4.5"])
}

fn is_claude_haiku_3(m: &str) -> bool {
    // Claude 3 Haiku ids look like `claude-3-haiku-20240307` or `claude-3.0-haiku`.
    // Exclude 3.5 Haiku (`claude-3-5-haiku-*`), which keeps the legacy $0.80/$4 rate.
    (m.contains("3-haiku") || m.contains("3.0-haiku")) && !m.contains("3-5-haiku")
}

fn is_gpt4_classic(m: &str) -> bool {
    // Original GPT-4 family (gpt-4, gpt-4-0613, gpt-4-8k) — but NOT the far
    // cheaper gpt-4o, the gpt-4.1 family, or the premium gpt-4.5 preview, each
    // of which carries its own tier.
    (m.contains("gpt-4") || m.contains("gpt4"))
        && !m.contains("gpt-4o")
        && !m.contains("gpt4o")
        && !m.contains("gpt-4.1")
        && !m.contains("gpt4.1")
        && !m.contains("gpt-4.5")
        && !m.contains("gpt4.5")
}

fn strip_effort_suffix(m: &str) -> Option<&str> {
    for suffix in [
        "-xhigh",
        "-high",
        "-medium",
        "-low",
        "-minimal",
        "-thinking",
        "-tiered",
    ] {
        if let Some(base) = m.strip_suffix(suffix)
            && !base.is_empty()
        {
            return Some(base);
        }
    }
    None
}

fn has_any(m: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| m.contains(needle))
}

fn matches_model_id(model: &str, id: &str) -> bool {
    model.rsplit('/').next() == Some(id)
}

fn matches_model_or_snapshot(model: &str, id: &str) -> bool {
    let model = model.rsplit('/').next().unwrap_or(model);
    if model == id {
        return true;
    }
    let Some(suffix) = model.strip_prefix(id) else {
        return false;
    };
    if suffix == "-latest" || suffix == "-preview" {
        return true;
    }
    // `-YYYY-MM-DD`, `-001`, `-1106`, `-preview-05-06`, etc.
    if let Some(rest) = suffix.strip_prefix('-') {
        if rest.len() == 10 && chrono::NaiveDate::parse_from_str(rest, "%Y-%m-%d").is_ok() {
            return true;
        }
        if (rest.len() == 3 || rest.len() == 4) && rest.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
        if let Some(prev) = rest.strip_prefix("preview-")
            && prev.len() == 5
            && prev.as_bytes()[2] == b'-'
            && prev.as_bytes()[..2].iter().all(|b| b.is_ascii_digit())
            && prev.as_bytes()[3..].iter().all(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn sonnet_pricing() -> ModelPricing {
    ModelPricing {
        input_per_mtok: 3.0,
        output_per_mtok: 15.0,
        cache_write_per_mtok: 3.75,
        cache_read_per_mtok: 0.30,
    }
}

fn free_pricing() -> ModelPricing {
    ModelPricing {
        input_per_mtok: 0.0,
        output_per_mtok: 0.0,
        cache_write_per_mtok: 0.0,
        cache_read_per_mtok: 0.0,
    }
}

fn openai_pricing(input: f64, cached_input: f64, output: f64) -> ModelPricing {
    ModelPricing {
        input_per_mtok: input,
        output_per_mtok: output,
        cache_write_per_mtok: input,
        cache_read_per_mtok: cached_input,
    }
}

impl TokenUsage {
    pub fn add(&mut self, other: &TokenUsage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_creation_tokens += other.cache_creation_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
    }

    /// Model-aware Standard short-context estimate in USD.
    ///
    /// Usage may be aggregated across requests. Request-level context bands,
    /// service tiers, cache TTLs, and regional surcharges are not inferred.
    pub fn cost_for_model(&self, model: Option<&str>) -> f64 {
        let p = ModelPricing::for_model(model);
        (self.input_tokens as f64 * p.input_per_mtok
            + self.cache_creation_tokens as f64 * p.cache_write_per_mtok
            + self.output_tokens as f64 * p.output_per_mtok
            + self.cache_read_tokens as f64 * p.cache_read_per_mtok)
            / 1_000_000.0
    }

    /// Apply verified Claude fast rates only to the explicitly tagged subset.
    /// Unknown/unsupported fast models keep their standard estimate.
    pub fn cost_with_fast_usage(&self, model: Option<&str>, fast: &TokenUsage) -> f64 {
        let standard = self.cost_for_model(model);
        if fast.total_tokens() == 0 || standard == 0.0 {
            return standard;
        }
        let Some(model) = model else {
            return standard;
        };
        let lower = model.trim().to_ascii_lowercase();
        if lower.contains("fast")
            || lower.ends_with(":free")
            || !(is_claude_fable_5_2(&lower)
                || is_claude_opus_5_5(&lower)
                || has_any(&lower, &["opus-5", "opus-4-8", "opus-4.8"]))
        {
            return standard;
        }
        standard + fast.cost_for_model(Some(&format!("{model}-fast")))
            - fast.cost_for_model(Some(model))
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens + self.cache_creation_tokens + self.cache_read_tokens
    }
}

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub project: String,
    pub session_id: String,
    pub file_path: Option<String>,
    pub date: Option<DateTime<Utc>>,
    pub message_count: usize,
    pub duration_ms: u64,
    pub model: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Zero / default ---

    #[test]
    fn cost_zero_usage() {
        let u = TokenUsage::default();
        assert_eq!(u.cost_for_model(None), 0.0);
        assert_eq!(u.cost_for_model(Some("claude-opus-4-6")), 0.0);
        assert_eq!(u.cost_for_model(Some("claude-haiku-4-5")), 0.0);
        assert_eq!(u.total_tokens(), 0);
    }

    // --- Sonnet pricing (default fallback / standard card) ---

    #[test]
    fn sonnet_input_1m() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            ..Default::default()
        };
        // $3/MTok
        assert!((u.cost_for_model(None) - 3.0).abs() < 0.0001);
    }

    #[test]
    fn sonnet_output_1m() {
        let u = TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // $15/MTok
        assert!((u.cost_for_model(None) - 15.0).abs() < 0.0001);
    }

    #[test]
    fn sonnet_cache_write_1m() {
        let u = TokenUsage {
            cache_creation_tokens: 1_000_000,
            ..Default::default()
        };
        // $3.75/MTok
        assert!((u.cost_for_model(None) - 3.75).abs() < 0.0001);
    }

    #[test]
    fn sonnet_cache_read_1m() {
        let u = TokenUsage {
            cache_read_tokens: 1_000_000,
            ..Default::default()
        };
        // $0.30/MTok
        assert!((u.cost_for_model(None) - 0.30).abs() < 0.0001);
    }

    #[test]
    fn sonnet_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $3 + $15 + $3.75 + $0.30 = $22.05
        assert!((u.cost_for_model(Some("claude-sonnet-4-6")) - 22.05).abs() < 0.0001);
    }

    #[test]
    fn sonnet_5_permanent_pricing_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // Anthropic made the original launch card permanent:
        // $2 + $10 + $2.50 + $0.20 = $14.70
        assert!((u.cost_for_model(Some("claude-sonnet-5")) - 14.70).abs() < 0.0001);
    }

    // --- Opus pricing ---

    #[test]
    fn opus_input_1m() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            ..Default::default()
        };
        // $5/MTok
        assert!((u.cost_for_model(Some("claude-opus-4-6")) - 5.0).abs() < 0.0001);
    }

    #[test]
    fn opus_output_1m() {
        let u = TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // $25/MTok
        assert!((u.cost_for_model(Some("claude-opus-4-6")) - 25.0).abs() < 0.0001);
    }

    #[test]
    fn opus_cache_write_1m() {
        let u = TokenUsage {
            cache_creation_tokens: 1_000_000,
            ..Default::default()
        };
        // $6.25/MTok
        assert!((u.cost_for_model(Some("claude-opus-4-6")) - 6.25).abs() < 0.0001);
    }

    #[test]
    fn opus_cache_read_1m() {
        let u = TokenUsage {
            cache_read_tokens: 1_000_000,
            ..Default::default()
        };
        // $0.50/MTok
        assert!((u.cost_for_model(Some("claude-opus-4-6")) - 0.50).abs() < 0.0001);
    }

    #[test]
    fn opus_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $5 + $25 + $6.25 + $0.50 = $36.75
        assert!((u.cost_for_model(Some("claude-opus-4-7")) - 36.75).abs() < 0.0001);
        assert!((u.cost_for_model(Some("claude-opus-5")) - 36.75).abs() < 0.0001);
    }

    // --- Haiku pricing ---

    #[test]
    fn haiku_input_1m() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            ..Default::default()
        };
        // $1/MTok
        assert!((u.cost_for_model(Some("claude-haiku-4-5-20251001")) - 1.0).abs() < 0.0001);
    }

    #[test]
    fn haiku_output_1m() {
        let u = TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // $5/MTok
        assert!((u.cost_for_model(Some("claude-haiku-4-5-20251001")) - 5.0).abs() < 0.0001);
    }

    #[test]
    fn haiku_cache_write_1m() {
        let u = TokenUsage {
            cache_creation_tokens: 1_000_000,
            ..Default::default()
        };
        // $1.25/MTok
        assert!((u.cost_for_model(Some("claude-haiku-4-5")) - 1.25).abs() < 0.0001);
    }

    #[test]
    fn haiku_cache_read_1m() {
        let u = TokenUsage {
            cache_read_tokens: 1_000_000,
            ..Default::default()
        };
        // $0.10/MTok
        assert!((u.cost_for_model(Some("claude-haiku-4-5")) - 0.10).abs() < 0.0001);
    }

    #[test]
    fn haiku_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $1.00 + $5.00 + $1.25 + $0.10 = $7.35
        assert!((u.cost_for_model(Some("claude-haiku-4-5")) - 7.35).abs() < 0.0001);
    }

    // --- Fable pricing (frontier tier) ---

    #[test]
    fn fable_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $10 + $50 + $12.50 + $1.00 = $73.50
        assert!((u.cost_for_model(Some("claude-fable-5")) - 73.50).abs() < 0.0001);
    }

    #[test]
    fn mythos_priced_as_fable_tier() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            ..Default::default()
        };
        // Claude Mythos 5 / Mythos Preview share Fable's $10/MTok input rate.
        assert!((u.cost_for_model(Some("claude-mythos-5")) - 10.0).abs() < 0.0001);
        assert!((u.cost_for_model(Some("claude-mythos-preview")) - 10.0).abs() < 0.0001);
    }

    #[test]
    fn fable_and_mythos_5_1_have_lower_cache_reads() {
        for model in [
            "claude-fable-5-1",
            "claude-fable-5.1",
            "anthropic/claude-mythos-5-1",
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, 10.0);
            assert_eq!(p.output_per_mtok, 50.0);
            assert_eq!(p.cache_write_per_mtok, 12.5);
            assert_eq!(p.cache_read_per_mtok, 0.25);
        }
        assert_eq!(
            ModelPricing::for_model(Some("claude-fable-5")).cache_read_per_mtok,
            1.0
        );
    }

    #[test]
    fn fable_is_not_free_or_sonnet() {
        let u = TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        };
        let fable = u.cost_for_model(Some("claude-fable-5"));
        assert!((fable - 50.0).abs() < 0.0001, "fable output is $50/MTok");
        assert!(
            fable > u.cost_for_model(Some("claude-sonnet-4-6")),
            "fable must not fall through to the Sonnet or free tier"
        );
    }

    // --- Opus fast mode (premium rates) ---

    #[test]
    fn opus_fast_mode_is_premium() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // Supported Opus 5 / 4.8 fast: $10 + $50 = $60.
        assert!((u.cost_for_model(Some("claude-opus-5-fast")) - 60.0).abs() < 0.0001);
        assert!((u.cost_for_model(Some("claude-opus-4-8-fast")) - 60.0).abs() < 0.0001);
        // Standard Opus ids must stay on the $5/$25 card.
        assert!((u.cost_for_model(Some("claude-opus-5")) - 30.0).abs() < 0.0001);
        assert!((u.cost_for_model(Some("claude-opus-4-8")) - 30.0).abs() < 0.0001);
        // Fast ids still display as the Opus family.
        assert_eq!(ModelPricing::name(Some("claude-opus-5-fast")), "Opus");
    }

    #[test]
    fn opus_fast_cache_rates_stack_on_fast_input() {
        for model in ["claude-opus-5-fast", "claude-opus-4-8-fast"] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.cache_write_per_mtok, 12.50);
            assert_eq!(p.cache_read_per_mtok, 1.00);
        }
    }

    #[test]
    fn opus_5_5_standard_and_fast_rates() {
        for model in ["claude-opus-5-5", "claude-opus-5.5"] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, 4.0);
            assert_eq!(p.output_per_mtok, 20.0);
            assert_eq!(p.cache_write_per_mtok, 5.0);
            assert_eq!(p.cache_read_per_mtok, 0.20);
            assert_eq!(ModelPricing::name(Some(model)), "Opus");
        }
        let fast = ModelPricing::for_model(Some("claude-opus-5-5-fast"));
        assert_eq!(fast.input_per_mtok, 8.0);
        assert_eq!(fast.output_per_mtok, 40.0);
        assert_eq!(fast.cache_write_per_mtok, 10.0);
        assert_eq!(fast.cache_read_per_mtok, 0.40);
    }

    #[test]
    fn current_claude_55_short_context_rates() {
        for (family, input, output, write, read) in [
            ("sonnet", 2.0, 10.0, 2.50, 0.10),
            ("haiku", 0.10, 0.50, 0.125, 0.01),
        ] {
            for model in [
                format!("claude-{family}-5-5"),
                format!("anthropic/claude-{family}-5.5"),
            ] {
                let p = ModelPricing::for_model(Some(&model));
                assert_eq!(p.input_per_mtok, input);
                assert_eq!(p.output_per_mtok, output);
                assert_eq!(p.cache_write_per_mtok, write);
                assert_eq!(p.cache_read_per_mtok, read);
            }
        }
    }

    #[test]
    fn current_openai_rates_and_namespace_labels() {
        for (model, input, output, write, read, label) in [
            ("gpt-6.1-sol", 2.0, 10.0, 2.50, 0.10, "Sol"),
            ("gpt-daybreak-blue-latest", 4.0, 20.0, 5.0, 0.40, "Sol"),
            ("gpt-rosalind-research", 5.0, 25.0, 5.0, 0.50, "Rosalind"),
            ("gpt-rosalind-discovery", 5.0, 25.0, 5.0, 0.50, "Rosalind"),
        ] {
            for id in [
                model.to_string(),
                format!("openai/{model}"),
                model.to_uppercase(),
            ] {
                let p = ModelPricing::for_model(Some(&id));
                assert_eq!(p.input_per_mtok, input);
                assert_eq!(p.output_per_mtok, output);
                assert_eq!(p.cache_write_per_mtok, write);
                assert_eq!(p.cache_read_per_mtok, read);
                assert_eq!(ModelPricing::name(Some(&id)), label);
            }
        }
    }

    #[test]
    fn additional_openai_standard_text_tiers() {
        for (model, input, output, read) in [
            ("gpt-5-mini", 0.25, 2.0, 0.025),
            ("gpt-5-nano", 0.05, 0.40, 0.005),
            ("gpt-5.2-pro", 21.0, 168.0, 21.0),
            ("gpt-5.5-cyber", 12.50, 75.0, 1.25),
            ("o1", 15.0, 60.0, 7.50),
            ("o1-pro", 150.0, 600.0, 150.0),
            ("o3", 2.0, 8.0, 0.50),
            ("o3-pro", 20.0, 80.0, 20.0),
            ("o3-mini", 1.10, 4.40, 0.55),
            ("o4-mini", 1.10, 4.40, 0.275),
            ("gpt-3.5-turbo", 0.50, 1.50, 0.50),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, input, "{model}");
            assert_eq!(p.output_per_mtok, output, "{model}");
            assert_eq!(p.cache_read_per_mtok, read, "{model}");
            assert_eq!(p.cache_write_per_mtok, input, "{model}");
        }
        assert_eq!(
            ModelPricing::for_model(Some("openai/o3-2025-04-16")).input_per_mtok,
            2.0
        );
        assert_eq!(ModelPricing::name(Some("openai/o3-2025-04-16")), "o3");
        assert_eq!(
            ModelPricing::for_model(Some("o3-unverified")).input_per_mtok,
            0.0
        );
    }

    #[test]
    fn aggregate_usage_never_selects_request_context_band() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        assert!((usage.cost_for_model(Some("claude-haiku-5-5")) - 0.735).abs() < 1e-9);
        assert!((usage.cost_for_model(Some("gpt-6.1-sol")) - 14.60).abs() < 1e-9);
    }

    // --- OpenAI GPT pricing (Codex) ---

    #[test]
    fn gpt5_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $1.25 + $10.00 + $1.25 + $0.125 = $12.625
        assert!((u.cost_for_model(Some("gpt-5")) - 12.625).abs() < 0.0001);
        assert!((u.cost_for_model(Some("gpt-5-codex")) - 12.625).abs() < 0.0001);
        assert!((u.cost_for_model(Some("gpt-5.5")) - 40.5).abs() < 0.0001);
    }

    #[test]
    fn astra_rates_and_labels() {
        for model in ["gpt-6-astra", "openai/gpt-6-astra", "GPT-6-ASTRA"] {
            let rates = ModelPricing::for_model(Some(model));
            assert_eq!(rates.input_per_mtok, 10.0);
            assert_eq!(rates.output_per_mtok, 50.0);
            assert_eq!(rates.cache_write_per_mtok, 12.5);
            assert_eq!(rates.cache_read_per_mtok, 1.0);
            assert_eq!(ModelPricing::name(Some(model)), "Astra");
            let usage = TokenUsage {
                input_tokens: 100_000,
                output_tokens: 10_000,
                cache_creation_tokens: 20_000,
                cache_read_tokens: 50_000,
            };
            assert!((usage.cost_for_model(Some(model)) - 1.8).abs() < 1e-9);
        }
        assert_eq!(ModelPricing::name(Some("gpt-6-unknown")), "Other");
        assert_eq!(
            ModelPricing::for_model(Some("gpt-6-unknown")).input_per_mtok,
            0.0
        );
    }

    #[test]
    fn gpt6_sol_and_luna_rates_and_labels() {
        for (model, input, output, write, read, label) in [
            ("gpt-6-sol", 2.0, 10.0, 2.5, 0.20, "Sol"),
            ("openai/gpt-6-luna", 0.10, 0.50, 0.125, 0.01, "Luna"),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, input);
            assert_eq!(p.output_per_mtok, output);
            assert_eq!(p.cache_write_per_mtok, write);
            assert!((p.cache_read_per_mtok - read).abs() < 1e-9);
            assert_eq!(ModelPricing::name(Some(model)), label);
        }
    }

    #[test]
    fn gpt56_tiers_price_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // Input + output + 1.25x cache write + 0.1x cache read.
        assert!((u.cost_for_model(Some("gpt-5.6-sol")) - 29.4).abs() < 0.0001);
        assert!((u.cost_for_model(Some("gpt-5.6")) - 29.4).abs() < 0.0001);
        assert_eq!(ModelPricing::name(Some("openai/gpt-5.6")), "Sol");
        assert!((u.cost_for_model(Some("gpt-5.6-terra")) - 16.7).abs() < 0.0001);
        assert!((u.cost_for_model(Some("gpt-5.6-luna")) - 1.67).abs() < 0.0001);
        assert!((u.cost_for_model(Some("gpt-5.6-cyber")) - 104.375).abs() < 0.0001);
        assert_eq!(ModelPricing::name(Some("gpt-5.6-cyber")), "Cyber");
    }

    #[test]
    fn gpt4_all_token_types() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
        };
        // $2.50 + $10.00 + $2.50 + $1.25 = $16.25
        assert!((u.cost_for_model(Some("gpt-4o")) - 16.25).abs() < 0.0001);
    }

    #[test]
    fn gemini_flash_paid_standard_text_rates() {
        for (model, input, output, read) in [
            ("gemini-3.8-flash", 0.75, 3.75, 0.075),
            ("gemini-3.7-flash", 0.75, 3.75, 0.075),
            ("gemini-3.6-flash", 0.75, 3.75, 0.075),
            ("github-copilot/gemini-3.5-flash", 1.50, 9.0, 0.15),
            ("gemini-3.5-flash-lite", 0.30, 2.50, 0.03),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, input);
            assert_eq!(p.output_per_mtok, output);
            assert_eq!(p.cache_write_per_mtok, input);
            assert_eq!(p.cache_read_per_mtok, read);
            assert_eq!(ModelPricing::name(Some(model)), "Gemini");
        }
    }

    #[test]
    fn grok_4_7_short_context_rates() {
        let p = ModelPricing::for_model(Some("xai/grok-4.7"));
        assert_eq!(p.input_per_mtok, 2.0);
        assert_eq!(p.output_per_mtok, 6.0);
        assert_eq!(p.cache_write_per_mtok, 2.0);
        assert_eq!(p.cache_read_per_mtok, 0.50);
        assert_eq!(ModelPricing::name(Some("xai/grok-4.7")), "Grok");
    }

    #[test]
    fn fable_and_mythos_5_2_standard_and_fast_rates() {
        for model in [
            "claude-fable-5-2",
            "claude-fable-5.2",
            "claude-mythos-5-2",
            "claude-mythos-5.2",
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, 8.0, "{model}");
            assert_eq!(p.output_per_mtok, 40.0, "{model}");
            assert_eq!(p.cache_write_per_mtok, 10.0, "{model}");
            assert_eq!(p.cache_read_per_mtok, 0.20, "{model}");
        }
        assert_eq!(ModelPricing::name(Some("claude-fable-5-2")), "Fable");
        assert_eq!(ModelPricing::name(Some("claude-mythos-5-2")), "Mythos");
        let fast = ModelPricing::for_model(Some("claude-fable-5-2-fast"));
        assert_eq!(fast.input_per_mtok, 16.0);
        assert_eq!(fast.output_per_mtok, 80.0);
        assert_eq!(fast.cache_write_per_mtok, 20.0);
        assert_eq!(fast.cache_read_per_mtok, 0.40);
        // 5.1 keeps its own card.
        assert_eq!(
            ModelPricing::for_model(Some("claude-fable-5-1")).input_per_mtok,
            10.0
        );
    }

    #[test]
    fn fable_5_2_fast_usage_is_priced_at_fast_rates() {
        let all = TokenUsage {
            input_tokens: 2_000_000,
            output_tokens: 2_000_000,
            ..Default::default()
        };
        let fast = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // Standard half: $8 + $40; fast half: $16 + $80.
        let cost = all.cost_with_fast_usage(Some("claude-fable-5-2"), &fast);
        assert!((cost - 144.0).abs() < 1e-9, "{cost}");
        // Fable 5.1 has no fast tier, so tagged tokens stay standard.
        let cost = all.cost_with_fast_usage(Some("claude-fable-5-1"), &fast);
        assert!((cost - 120.0).abs() < 1e-9, "{cost}");
    }

    #[test]
    fn gpt6_x_rates_and_labels() {
        for (model, input, output, write, read, family) in [
            ("gpt-6.3-astra", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("openai/gpt-6.3-astra", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("GPT-6.3-ASTRA", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("gpt-6.3-astra-high", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("gpt-6.3-astra-healthcare", 8.0, 40.0, 10.0, 0.40, "Astra"),
            (
                "gpt-6.3-astra-healthcare-high",
                8.0,
                40.0,
                10.0,
                0.40,
                "Astra",
            ),
            ("gpt-6.2-astra", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("openai/gpt-6.2-astra", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("gpt-6.2-astra-law", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("gpt-6.2-astra-healthcare", 8.0, 40.0, 10.0, 0.40, "Astra"),
            ("gpt-6-astra-law", 10.0, 50.0, 10.0, 1.0, "Astra"),
            ("gpt-6.2-sol", 2.0, 10.0, 2.50, 0.10, "Sol"),
            ("gpt-6.1-terra", 1.0, 5.0, 1.25, 0.05, "Terra"),
            ("gpt-6-cyber", 20.0, 100.0, 25.0, 2.0, "Cyber"),
            ("gpt-6-rosalind", 10.0, 50.0, 12.50, 1.0, "Rosalind"),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert!((p.input_per_mtok - input).abs() < 1e-9, "{model}");
            assert!((p.output_per_mtok - output).abs() < 1e-9, "{model}");
            assert!((p.cache_write_per_mtok - write).abs() < 1e-9, "{model}");
            assert!((p.cache_read_per_mtok - read).abs() < 1e-9, "{model}");
            assert_eq!(ModelPricing::name(Some(model)), family, "{model}");
        }
    }

    #[test]
    fn gemini_4_and_legacy_gemini_rates() {
        for (model, input, output, read) in [
            ("gemini-4-carbon", 4.0, 20.0, 0.20),
            ("gemini-4-argon", 4.0, 20.0, 0.20),
            ("gemini-4-neon", 3.0, 15.0, 0.15),
            ("google/gemini-4-hydrogen", 1.50, 7.50, 0.075),
            ("gemini-3.1-pro", 2.0, 12.0, 0.20),
            ("gemini-3.1-pro-preview", 2.0, 12.0, 0.20),
            ("gemini-3.1-pro-preview-customtools", 2.0, 12.0, 0.20),
            ("gemini-3.1-flash-lite", 0.25, 1.50, 0.025),
            ("gemini-3-flash-preview", 0.50, 3.0, 0.05),
            ("gemini-2.5-pro", 1.25, 10.0, 0.125),
            ("gemini-2.5-flash", 0.30, 2.50, 0.03),
            ("gemini-2.5-flash-lite", 0.10, 0.40, 0.01),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, input, "{model}");
            assert_eq!(p.output_per_mtok, output, "{model}");
            assert_eq!(p.cache_write_per_mtok, input, "{model}");
            assert_eq!(p.cache_read_per_mtok, read, "{model}");
            assert_eq!(ModelPricing::name(Some(model)), "Gemini");
        }
    }

    #[test]
    fn grok_4_x_short_context_rates() {
        for (model, input, read, output) in [
            ("grok-4.6", 2.0, 0.50, 6.0),
            ("grok-4.5", 2.0, 0.30, 6.0),
            ("xai/grok-4.3", 1.25, 0.20, 2.50),
            ("grok-4.20-0309-reasoning", 1.25, 0.20, 2.50),
            ("grok-4.20-0309-non-reasoning", 1.25, 0.20, 2.50),
            ("grok-4.20-multi-agent-0309", 1.25, 0.20, 2.50),
            ("grok-build-0.1", 1.0, 0.20, 2.0),
        ] {
            let p = ModelPricing::for_model(Some(model));
            assert_eq!(p.input_per_mtok, input, "{model}");
            assert_eq!(p.output_per_mtok, output, "{model}");
            assert_eq!(p.cache_write_per_mtok, input, "{model}");
            assert_eq!(p.cache_read_per_mtok, read, "{model}");
            assert_eq!(ModelPricing::name(Some(model)), "Grok");
        }
    }

    #[test]
    fn unknown_suffixed_models_do_not_inherit_new_rates() {
        for model in [
            "gemini-3.8-flash-lite",
            "gemini-3.5-flash-image",
            "grok-4.7-fast",
            "grok-4.7-mini",
            "gpt-5.6-codex",
            "gpt-6-sol-mini",
            "gpt-6.1-sol-mini",
            "gpt-6-astra-mini",
            "gpt-6.2-sol-mini",
            "gpt-6.2-astra-mini",
            "gpt-6.3-astra-mini",
            "gpt-6.3-astra-law",
            "gpt-6.2-luna",
            "gemini-4-hydrogen-lite",
            "grok-4.6-fast",
            "gpt-rosalind-research-mini",
        ] {
            assert_eq!(
                ModelPricing::for_model(Some(model)).input_per_mtok,
                0.0,
                "{model} requires a verified rate"
            );
        }
    }

    #[test]
    fn gpt_models_are_not_priced_as_sonnet() {
        let u = TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        };
        // Sonnet output is $15/MTok; GPT-5 is $10/MTok — they must differ.
        let gpt = u.cost_for_model(Some("gpt-5-codex"));
        let sonnet = u.cost_for_model(Some("claude-sonnet-4-6"));
        assert!(
            (gpt - 10.0).abs() < 0.0001,
            "gpt-5 output should be $10/MTok"
        );
        assert!(
            gpt < sonnet,
            "gpt-5 ({gpt}) must not be priced as sonnet ({sonnet})"
        );
    }

    #[test]
    fn gpt_name_labels() {
        assert_eq!(ModelPricing::name(Some("gpt-5.6-sol")), "Sol");
        assert_eq!(ModelPricing::name(Some("gpt-5.6-terra")), "Terra");
        assert_eq!(ModelPricing::name(Some("gpt-5.6-luna")), "Luna");
        assert_eq!(ModelPricing::name(Some("gpt-5.5")), "GPT-5");
        assert_eq!(ModelPricing::name(Some("gpt-5-codex")), "GPT-5");
        assert_eq!(ModelPricing::name(Some("gpt-4o")), "GPT-4");
    }

    // --- Cross-model ordering ---

    #[test]
    fn cost_ordering_all_token_types() {
        let u = TokenUsage {
            input_tokens: 500_000,
            output_tokens: 500_000,
            cache_creation_tokens: 500_000,
            cache_read_tokens: 500_000,
        };
        let fable = u.cost_for_model(Some("claude-fable-5"));
        let opus = u.cost_for_model(Some("claude-opus-4-6"));
        let sonnet = u.cost_for_model(Some("claude-sonnet-4-6"));
        let haiku = u.cost_for_model(Some("claude-haiku-4-5"));
        assert!(fable > opus, "fable ({fable}) should > opus ({opus})");
        assert!(opus > sonnet, "opus ({opus}) should > sonnet ({sonnet})");
        assert!(sonnet > haiku, "sonnet ({sonnet}) should > haiku ({haiku})");
    }

    // --- Realistic scenario: cache-heavy Opus session ---

    #[test]
    fn realistic_opus_session_cost() {
        let u = TokenUsage {
            input_tokens: 5_000,
            output_tokens: 100_000,
            cache_creation_tokens: 50_000,
            cache_read_tokens: 500_000_000, // 500M cache reads
        };
        let cost = u.cost_for_model(Some("claude-opus-4-6"));
        // input:  5K * 5 / 1M = $0.025
        // output: 100K * 25 / 1M = $2.50
        // cache_w: 50K * 6.25 / 1M = $0.3125
        // cache_r: 500M * 0.50 / 1M = $250.00
        // total: $252.8375
        assert!((cost - 252.8375).abs() < 0.001, "got {cost}");
    }

    // --- add() ---

    #[test]
    fn add_all_fields() {
        let mut a = TokenUsage {
            input_tokens: 100,
            output_tokens: 200,
            cache_creation_tokens: 300,
            cache_read_tokens: 400,
        };
        let b = TokenUsage {
            input_tokens: 10,
            output_tokens: 20,
            cache_creation_tokens: 30,
            cache_read_tokens: 40,
        };
        a.add(&b);
        assert_eq!(a.input_tokens, 110);
        assert_eq!(a.output_tokens, 220);
        assert_eq!(a.cache_creation_tokens, 330);
        assert_eq!(a.cache_read_tokens, 440);
    }

    #[test]
    fn add_preserves_cost_linearity() {
        let a = TokenUsage {
            output_tokens: 500_000,
            ..Default::default()
        };
        let b = TokenUsage {
            output_tokens: 500_000,
            ..Default::default()
        };
        let mut combined = a.clone();
        combined.add(&b);
        let separate = a.cost_for_model(None) + b.cost_for_model(None);
        assert!((combined.cost_for_model(None) - separate).abs() < 0.0001);
    }

    // --- total_tokens() ---

    #[test]
    fn total_tokens_sums_all() {
        let u = TokenUsage {
            input_tokens: 1,
            output_tokens: 2,
            cache_creation_tokens: 3,
            cache_read_tokens: 4,
        };
        assert_eq!(u.total_tokens(), 10);
    }

    // --- Model name detection ---

    #[test]
    fn model_pricing_name() {
        assert_eq!(ModelPricing::name(Some("claude-fable-5")), "Fable");
        assert_eq!(ModelPricing::name(Some("claude-mythos-5")), "Mythos");
        assert_eq!(ModelPricing::name(Some("claude-opus-5")), "Opus");
        assert_eq!(ModelPricing::name(Some("claude-opus-4-7")), "Opus");
        assert_eq!(ModelPricing::name(Some("claude-opus-4-6")), "Opus");
        assert_eq!(ModelPricing::name(Some("claude-haiku-4-5")), "Haiku");
        assert_eq!(
            ModelPricing::name(Some("claude-haiku-4-5-20251001")),
            "Haiku"
        );
        assert_eq!(ModelPricing::name(Some("claude-sonnet-5")), "Sonnet");
        assert_eq!(ModelPricing::name(Some("claude-sonnet-4-6")), "Sonnet");
        assert_eq!(ModelPricing::name(None), "Sonnet");
        assert_eq!(ModelPricing::name(Some("")), "Sonnet");
        assert_eq!(ModelPricing::name(Some("<synthetic>")), "Other");
        assert_eq!(ModelPricing::name(Some("unknown-model")), "Other");
    }

    #[test]
    fn local_and_open_weight_models_are_not_sonnet() {
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            ..Default::default()
        };

        for (model, family) in [
            ("qwen3.6-35b-a3b-ud-mlx", "Qwen"),
            ("ollama/qwen3.6:35b", "Qwen"),
            ("ollama/gemma4:31b", "Gemma"),
            ("llama3.3:70b", "Llama"),
            ("deepseek-r1:70b", "DeepSeek"),
            ("mistral-small:24b", "Mistral"),
            ("mixtral:8x22b", "Mistral"),
            ("phi4:14b", "Phi"),
            ("glm-5.1", "GLM"),
            ("granite-code:34b", "Granite"),
            ("falcon3:10b", "Falcon"),
            ("olmo-2:13b", "OLMo"),
            ("bloom:176b", "BLOOM"),
            ("starcoder2:15b", "StarCoder"),
            ("ollama/opus-7b", "Opus"),
            ("anthropic/claude-sonnet-4-6:free", "Sonnet"),
            ("grok-4.1", "Grok"),
            ("command-r-plus", "Command R"),
            ("nemotron-3-super", "Nemotron"),
            ("kimi-k2.5-thinking", "Kimi"),
            ("ernie-4.5", "ERNIE"),
            ("hunyuan-large", "Hunyuan"),
            ("internlm2.5:20b", "InternLM"),
            ("baichuan2:13b", "Baichuan"),
            ("minimax-m2.5", "MiniMax"),
            ("doubao-seed-2.0", "Seed"),
            ("yi-34b", "Yi"),
            ("nova-pro", "Nova"),
            ("titan-text", "Titan"),
            ("sonar-pro", "Sonar"),
            ("solar-10.7b", "SOLAR"),
            ("dbrx-instruct", "DBRX"),
            ("jamba-large", "Jamba"),
            ("llava-1.6", "LLaVA"),
            ("gpt-oss-120b", "GPT-OSS"),
            ("unknown-local-model", "Other"),
        ] {
            assert_eq!(ModelPricing::name(Some(model)), family, "{model}");
            assert_eq!(
                u.cost_for_model(Some(model)),
                0.0,
                "{model} should not be charged at Sonnet fallback rates"
            );
        }
    }

    // --- Pricing constants verification ---

    #[test]
    fn pricing_constants_fable() {
        let p = ModelPricing::for_model(Some("claude-fable-5"));
        assert_eq!(p.input_per_mtok, 10.0);
        assert_eq!(p.output_per_mtok, 50.0);
        assert_eq!(p.cache_write_per_mtok, 12.50);
        assert_eq!(p.cache_read_per_mtok, 1.00);
    }

    #[test]
    fn pricing_constants_opus() {
        let p = ModelPricing::for_model(Some("claude-opus-5"));
        assert_eq!(p.input_per_mtok, 5.0);
        assert_eq!(p.output_per_mtok, 25.0);
        assert_eq!(p.cache_write_per_mtok, 6.25);
        assert_eq!(p.cache_read_per_mtok, 0.50);
    }

    #[test]
    fn pricing_constants_sonnet() {
        let p = ModelPricing::for_model(Some("claude-sonnet-4-6"));
        assert_eq!(p.input_per_mtok, 3.0);
        assert_eq!(p.output_per_mtok, 15.0);
        assert_eq!(p.cache_write_per_mtok, 3.75);
        assert_eq!(p.cache_read_per_mtok, 0.30);
    }

    #[test]
    fn pricing_constants_sonnet_5_permanent() {
        let p = ModelPricing::for_model(Some("claude-sonnet-5"));
        assert_eq!(p.input_per_mtok, 2.0);
        assert_eq!(p.output_per_mtok, 10.0);
        assert_eq!(p.cache_write_per_mtok, 2.50);
        assert_eq!(p.cache_read_per_mtok, 0.20);
    }

    #[test]
    fn pricing_constants_haiku() {
        let p = ModelPricing::for_model(Some("claude-haiku-4-5"));
        assert_eq!(p.input_per_mtok, 1.0);
        assert_eq!(p.output_per_mtok, 5.0);
        assert_eq!(p.cache_write_per_mtok, 1.25);
        assert_eq!(p.cache_read_per_mtok, 0.10);
    }

    #[test]
    fn pricing_fallback_is_sonnet() {
        let default = ModelPricing::for_model(None);
        let sonnet = ModelPricing::for_model(Some("claude-sonnet-4-6"));
        assert_eq!(default.input_per_mtok, sonnet.input_per_mtok);
        assert_eq!(default.output_per_mtok, sonnet.output_per_mtok);
        assert_eq!(default.cache_write_per_mtok, sonnet.cache_write_per_mtok);
        assert_eq!(default.cache_read_per_mtok, sonnet.cache_read_per_mtok);
    }

    // --- Opus:Sonnet ratio verification ---

    #[test]
    fn opus_is_5x_sonnet_input() {
        let p_opus = ModelPricing::for_model(Some("opus"));
        let p_sonnet = ModelPricing::for_model(Some("sonnet"));
        assert!((p_opus.input_per_mtok / p_sonnet.input_per_mtok - 5.0).abs() < 0.001);
    }

    #[test]
    fn opus_is_5x_sonnet_output() {
        let p_opus = ModelPricing::for_model(Some("opus"));
        let p_sonnet = ModelPricing::for_model(Some("sonnet"));
        assert!((p_opus.output_per_mtok / p_sonnet.output_per_mtok - 5.0).abs() < 0.001);
    }

    #[test]
    fn opus_is_5x_sonnet_cache_read() {
        let p_opus = ModelPricing::for_model(Some("opus"));
        let p_sonnet = ModelPricing::for_model(Some("sonnet"));
        assert!((p_opus.cache_read_per_mtok / p_sonnet.cache_read_per_mtok - 5.0).abs() < 0.001);
    }

    // --- Historical / legacy tiers ---

    fn input_1m(model: &str) -> f64 {
        TokenUsage {
            input_tokens: 1_000_000,
            ..Default::default()
        }
        .cost_for_model(Some(model))
    }

    fn output_1m(model: &str) -> f64 {
        TokenUsage {
            output_tokens: 1_000_000,
            ..Default::default()
        }
        .cost_for_model(Some(model))
    }

    #[test]
    fn legacy_opus_3_is_full_price() {
        // Claude 3 / Opus 4 / 4.1 predate the 4.5+ price cut.
        let p = ModelPricing::for_model(Some("claude-3-opus-20240229"));
        assert_eq!(p.input_per_mtok, 15.0);
        assert_eq!(p.output_per_mtok, 75.0);
        assert_eq!(p.cache_write_per_mtok, 18.75);
        assert_eq!(p.cache_read_per_mtok, 1.50);
        assert_eq!(
            ModelPricing::for_model(Some("claude-opus-4-1")).input_per_mtok,
            15.0
        );
    }

    #[test]
    fn claude_3_haiku_is_cheapest_tier() {
        let p = ModelPricing::for_model(Some("claude-3-haiku-20240307"));
        assert_eq!(p.input_per_mtok, 0.25);
        assert_eq!(p.output_per_mtok, 1.25);
        assert_eq!(p.cache_write_per_mtok, 0.3125);
        assert_eq!(p.cache_read_per_mtok, 0.025);
        assert!((input_1m("claude-3-haiku-20240307") - 0.25).abs() < 0.0001);
    }

    #[test]
    fn claude_3_5_haiku_stays_legacy_not_claude_3() {
        // `claude-3-5-haiku-*` must NOT match the Claude 3 Haiku tier.
        let p = ModelPricing::for_model(Some("claude-3-5-haiku-20241022"));
        assert_eq!(
            p.input_per_mtok, 0.80,
            "3.5 Haiku keeps the $0.80 legacy rate"
        );
        assert_eq!(p.output_per_mtok, 4.0);
    }

    #[test]
    fn gpt4_turbo_pricing() {
        for id in [
            "gpt-4-turbo",
            "gpt-4-turbo-2024-04-09",
            "gpt-4-1106-preview",
        ] {
            assert!((input_1m(id) - 10.0).abs() < 0.0001, "{id} input");
            assert!((output_1m(id) - 30.0).abs() < 0.0001, "{id} output");
        }
    }

    #[test]
    fn gpt4_32k_pricing() {
        assert!((input_1m("gpt-4-32k") - 60.0).abs() < 0.0001);
        assert!((output_1m("gpt-4-32k") - 120.0).abs() < 0.0001);
    }

    #[test]
    fn gpt4_classic_8k_pricing() {
        for id in ["gpt-4", "gpt-4-0613", "gpt-4-0314"] {
            assert!((input_1m(id) - 30.0).abs() < 0.0001, "{id} input");
            assert!((output_1m(id) - 60.0).abs() < 0.0001, "{id} output");
        }
    }

    #[test]
    fn gpt4_family_disambiguation_unaffected() {
        // The new classic-GPT-4 tier must not steal gpt-4o / gpt-4.1 ids.
        assert!((input_1m("gpt-4o") - 2.50).abs() < 0.0001, "gpt-4o base");
        assert!(
            (input_1m("gpt-4o-mini") - 0.15).abs() < 0.0001,
            "gpt-4o-mini"
        );
        assert!((input_1m("gpt-4.1") - 2.0).abs() < 0.0001, "gpt-4.1");
        assert!(
            (input_1m("gpt-4.1-mini") - 0.40).abs() < 0.0001,
            "gpt-4.1-mini"
        );
    }

    #[test]
    fn gpt4_5_preview_is_premium_not_classic() {
        // `gpt-4.5-preview` must NOT fall into the classic GPT-4 8k tier ($30/$60);
        // it has its own premium rate ($75/$150).
        assert!(
            (input_1m("gpt-4.5-preview") - 75.0).abs() < 0.0001,
            "gpt-4.5 input"
        );
        assert!(
            (output_1m("gpt-4.5-preview") - 150.0).abs() < 0.0001,
            "gpt-4.5 output"
        );
        assert!(
            !is_gpt4_classic("gpt-4.5-preview"),
            "4.5 excluded from classic"
        );
    }

    #[test]
    fn effort_suffix_fallback_prices_antigravity_and_codex_models() {
        assert!((input_1m("gemini-4-neon-high") - 3.0).abs() < 0.0001);
        assert!((output_1m("gemini-4-neon-high") - 15.0).abs() < 0.0001);
        assert!((input_1m("gemini-4-hydrogen-tiered-high") - 1.50).abs() < 0.0001);
        assert!((input_1m("gemini-4-neon-thinking-high") - 3.0).abs() < 0.0001);
        assert!((input_1m("gemini-4-carbon-low") - 4.0).abs() < 0.0001);
        assert!((input_1m("claude-sonnet-5-5-high") - 2.0).abs() < 0.0001);
        assert!((input_1m("gpt-6-sol-xhigh") - 2.0).abs() < 0.0001);
        assert_eq!(ModelPricing::name(Some(" gpt-6-sol-xhigh ")), "Sol");
        assert_eq!(ModelPricing::name(Some("gpt-6-sol:thinking")), "Sol");
        // Must not break legitimate model names ending in `-medium`.
        assert!((input_1m("devstral-medium") - 0.30).abs() < 0.0001);
        // Free / local namespaces must still price at $0.
        assert_eq!(input_1m("ollama/gemini-4-neon-high"), 0.0);
        assert_eq!(input_1m("gemini-4-neon-high:free"), 0.0);
    }
}
