# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Releases are managed by [release-plz](https://release-plz.dev/),
which prepends each new version below from the Conventional Commits landed on `main`.

## [0.18.3](https://github.com/utensils/scriber/compare/v0.18.2...v0.18.3) - 2026-12-19

### Fixed

- *(index)* stop re-parsing unchanged legacy transcripts after cache-write backfill ([#119](https://github.com/utensils/scriber/pull/119))

## [0.18.2](https://github.com/utensils/scriber/compare/v0.18.1...v0.18.2) - 2026-12-17

### Fixed

- *(index)* distinguish reported cache writes and backfill legacy usage safely ([#116](https://github.com/utensils/scriber/pull/116))

## [0.18.1](https://github.com/utensils/scriber/compare/v0.18.0...v0.18.1) - 2026-12-13

### Fixed

- *(index)* fix Cursor turn durations and serialize concurrent index writes ([#114](https://github.com/utensils/scriber/pull/114))

## [0.18.0](https://github.com/utensils/scriber/compare/v0.17.1...v0.18.0) - 2026-12-12

### Added

- *(pricing)* add GPT-6.3 Astra and Astra Healthcare support ([#112](https://github.com/utensils/scriber/pull/112))

## [0.17.1](https://github.com/utensils/scriber/compare/v0.17.0...v0.17.1) - 2026-12-12

### Fixed

- *(skills)* automatically remove legacy claudex skills on install

## [0.17.0](https://github.com/utensils/scriber/compare/v0.16.1...v0.17.0) - 2026-12-11

### Added

- **Breaking:** rename `claudex` to `scriber` (`scriber` library crate, `scriber-cli` binary crate, `~/.scriber` state dir) with automatic `~/.claudex` → `~/.scriber` migration, symlink bridge, and self-migrating `claudex` compatibility tarballs ([#110](https://github.com/utensils/scriber/pull/110))
- *(providers)* add 10 Tier-A coding-agent harnesses — **21 providers total**: Antigravity, Cursor, Goose, Zed, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, and OpenHands ([#110](https://github.com/utensils/scriber/pull/110))
- *(cli)* streamline CLI to bare 7-day executive dashboard + 8 core commands (`projects`, `sessions`, `show`, `search`, `cost`, `stats`, `export`, `sync`) + 5 system commands (`mcp`, `watch`, `skills`, `completions`, `update`) ([#110](https://github.com/utensils/scriber/pull/110))
- *(cli)* add canonical git-first worktree rollups (`scriber projects --worktrees`), `~` home-path shortening in human tables, outlier-resistant median turn duration (`p50`) in `scriber stats`, and cross-harness tool/stop-reason normalization (`scriber stats [--tools] --canonical`) ([#110](https://github.com/utensils/scriber/pull/110))
- *(mcp)* add built-in read-only stdio JSON-RPC 2.0 MCP server (`scriber mcp`) exposing 6 token-budgeted tools for coding agents ([#110](https://github.com/utensils/scriber/pull/110))
- *(index)* add read-only multi-machine index merging (`scriber sync --merge <other-index.db>`, `IndexStore::merge_from`, `Scriber::merge_index`) supporting v9+ and legacy v5–v8 databases ([#110](https://github.com/utensils/scriber/pull/110))
- *(config)* add custom model pricing overrides (`pricing_overrides` in `config.json` & `ScriberConfig`) with automatic in-place repricing and monthly budget threshold alerts/hooks in `scriber watch` (`--check-alerts`, `--alert-cmd`, `--notify`) ([#110](https://github.com/utensils/scriber/pull/110))
- *(lib)* add keyset-paginated `SessionIter` / `SearchIter` streaming iterators and JSON contract stability tests ([#110](https://github.com/utensils/scriber/pull/110))
- *(skills)* expand `scriber skills` to 11 agent harness targets + `all`, wire new Scriber logo into README and VitePress docs ([#110](https://github.com/utensils/scriber/pull/110))

### Performance

- *(engine)* migrate to Schema v10 with zstd-compressed `messages.content_zstd`, contentless FTS5 + `AFTER DELETE` trigger, covering indexes, fast read-only `IndexStore::open_at`, bounded parallel wave ingestion, and query predicate pushdown (~40% smaller SQLite DB, 1.3×–2.6× faster warm queries, ~16% smaller release binary) ([#110](https://github.com/utensils/scriber/pull/110))

## [0.16.1](https://github.com/utensils/claudex/compare/v0.16.0...v0.16.1) - 2026-11-19

### Fixed

- *(cli)* exit quietly when stdout is closed instead of panicking ([#108](https://github.com/utensils/claudex/pull/108))

## [0.16.0](https://github.com/utensils/claudex/compare/v0.15.1...v0.16.0) - 2026-11-18

### Added

- *(pricing)* add Nov 2026 Claude, GPT-6.2, Gemini 4, and Grok rates ([#105](https://github.com/utensils/claudex/pull/105))

## [0.15.1](https://github.com/utensils/claudex/compare/v0.15.0...v0.15.1) - 2026-10-21

### Fixed

- *(cost)* preserve Codex rollout usage and recorded fast pricing ([#103](https://github.com/utensils/claudex/pull/103))

## [0.15.0](https://github.com/utensils/claudex/compare/v0.14.1...v0.15.0) - 2026-10-21

### Added

- expand harness indexing and refresh model pricing ([#100](https://github.com/utensils/claudex/pull/100))

## [0.14.1](https://github.com/utensils/claudex/compare/v0.14.0...v0.14.1) - 2026-09-23

### Fixed

- *(pricing)* refresh model rates and family coverage

## [0.14.0](https://github.com/utensils/claudex/compare/v0.13.1...v0.14.0) - 2026-09-10

### Added

- *(pricing)* support GPT-6 Astra ([#96](https://github.com/utensils/claudex/pull/96))

## [0.13.1](https://github.com/utensils/claudex/compare/v0.13.0...v0.13.1) - 2026-08-12

### Fixed

- *(cost)* correct cumulative usage and project paths ([#87](https://github.com/utensils/claudex/pull/87))

## [0.13.0](https://github.com/utensils/claudex/compare/v0.12.0...v0.13.0) (2026-07-26)

### Features

* **pricing:** add Claude Opus 5 and Sonnet 5 ([#86](https://github.com/utensils/claudex/issues/86)) ([1ab7b8f](https://github.com/utensils/claudex/commit/1ab7b8f1519e3975a31bd47f0a23c8d4df6cc372))

## [0.12.0](https://github.com/utensils/claudex/compare/v0.11.0...v0.12.0) (2026-07-10)

### Features

* **pricing:** add GPT-5.6 model tiers ([#81](https://github.com/utensils/claudex/issues/81)) ([d1737e8](https://github.com/utensils/claudex/commit/d1737e8f8cdcf43de234b85d91806ca3f32d1187))

## [0.11.0](https://github.com/utensils/claudex/compare/v0.10.1...v0.11.0) (2026-06-11)

### Features

* **providers:** add GitHub Copilot CLI and VS Code Copilot Chat providers ([#77](https://github.com/utensils/claudex/issues/77)) ([e668ec6](https://github.com/utensils/claudex/commit/e668ec66b78701d3942779d8ab57cc9f840c6d96))

## [0.10.1](https://github.com/utensils/claudex/compare/v0.10.0...v0.10.1) (2026-06-10)

### Bug Fixes

* **pricing:** add Claude Fable 5 tier and Opus fast-mode rates ([71d6440](https://github.com/utensils/claudex/commit/71d6440e524aa9d4049eecb35afbd6347b948f2f))
* **release:** repair extra-files paths broken by the workspace split ([2b00518](https://github.com/utensils/claudex/commit/2b00518be56431704ca3b0f6546f380d6adf9e4c))

## [0.10.0](https://github.com/utensils/claudex/compare/v0.9.2...v0.10.0) (2026-06-03)

### Features

* **workspace:** split claudex into library and CLI crates ([a01cef3](https://github.com/utensils/claudex/commit/a01cef3b706f7f1abc5ede2d4dcd72ecd2af5edc))

### Bug Fixes

* **release:** use literal versions in crate manifests for release-please ([#67](https://github.com/utensils/claudex/issues/67)) ([8afdadc](https://github.com/utensils/claudex/commit/8afdadc611c086092e1e9e2e96e112f7fb5184d8))

## [0.9.2](https://github.com/utensils/claudex/compare/v0.9.1...v0.9.2) (2026-06-02)


### Bug Fixes

* **models:** classify local model families without sonnet fallback ([#64](https://github.com/utensils/claudex/issues/64)) ([c2e95bf](https://github.com/utensils/claudex/commit/c2e95bf98cd3151cfcf72dd4b8271771c9a8ea1b))

## [0.9.1](https://github.com/utensils/claudex/compare/v0.9.0...v0.9.1) (2026-06-01)


### Bug Fixes

* **codex:** inherit exec wrapper models from forks ([#62](https://github.com/utensils/claudex/issues/62)) ([f560a4e](https://github.com/utensils/claudex/commit/f560a4e826956cc301da2db478a9267191034bed))

## [0.9.0](https://github.com/utensils/claudex/compare/v0.8.2...v0.9.0) (2026-06-01)


### Features

* **cli:** add session intelligence reports ([#59](https://github.com/utensils/claudex/issues/59)) ([7750aed](https://github.com/utensils/claudex/commit/7750aeda68b03fa679639a09ead6259ab03ad7e9))

## [0.8.2](https://github.com/utensils/claudex/compare/v0.8.1...v0.8.2) (2026-06-01)


### Bug Fixes

* **aur:** support noninteractive Docker smoke tests ([#57](https://github.com/utensils/claudex/issues/57)) ([9277968](https://github.com/utensils/claudex/commit/927796833e3de8be2e62a24e780e0cf216182c39))

## [0.8.1](https://github.com/utensils/claudex/compare/v0.8.0...v0.8.1) (2026-06-01)


### Bug Fixes

* **providers:** address openclaw smoke gaps ([6b4985e](https://github.com/utensils/claudex/commit/6b4985e951422be472afe41486473d384cea201b))

## [0.8.0](https://github.com/utensils/claudex/compare/v0.7.0...v0.8.0) (2026-06-01)


### Features

* **providers:** add OpenClaw session indexing ([#42](https://github.com/utensils/claudex/issues/42)) ([cfd0fe5](https://github.com/utensils/claudex/commit/cfd0fe59d285c4a9030a53210f1cea2d7b4830f9))

## [0.7.0](https://github.com/utensils/claudex/compare/v0.6.0...v0.7.0) (2026-05-31)


### Features

* **prs:** extract provider PR links ([#39](https://github.com/utensils/claudex/issues/39)) ([451877e](https://github.com/utensils/claudex/commit/451877e85451634f13e69ee1af71aeb8b70f5614))

## [0.6.0](https://github.com/utensils/claudex/compare/v0.5.2...v0.6.0) (2026-05-30)


### Features

* **cost:** historical pricing accuracy + automatic in-place reprice ([#38](https://github.com/utensils/claudex/issues/38)) ([4a1971d](https://github.com/utensils/claudex/commit/4a1971de911b08fd76706f33e339b6cf3f6fba3e))
* index Codex and Pi sessions as first-class providers ([#33](https://github.com/utensils/claudex/issues/33)) ([71a7ccc](https://github.com/utensils/claudex/commit/71a7ccc22c767047fdba1f666d1a8a05a9eea6cd))


### Bug Fixes

* **cli:** improve usage errors and examples ([#36](https://github.com/utensils/claudex/issues/36)) ([b5d76bf](https://github.com/utensils/claudex/commit/b5d76bf1279743caa224595d30f67807c6e589b6))
* **cost:** grand-total TOTAL row + scoped CLI error usage ([#35](https://github.com/utensils/claudex/issues/35)) ([96dc7b5](https://github.com/utensils/claudex/commit/96dc7b52b54bf4df322cb38c7ee6c139256dab1e))

## [0.5.2](https://github.com/utensils/claudex/compare/v0.5.1...v0.5.2) (2026-05-30)


### Bug Fixes

* **session:** roll up subagents in the --no-index drill-down ([#31](https://github.com/utensils/claudex/issues/31)) ([1259c19](https://github.com/utensils/claudex/commit/1259c19817a43a6984359c9d35b73e8ecf3de371))

## [0.5.1](https://github.com/utensils/claudex/compare/v0.5.0...v0.5.1) (2026-05-30)


### Bug Fixes

* **aur:** preserve PKGBUILD perms when rewriting ([#29](https://github.com/utensils/claudex/issues/29)) ([6a4130d](https://github.com/utensils/claudex/commit/6a4130db4bc7222121ff70cecf5a69bfabcf2f4e))

## [0.5.0](https://github.com/utensils/claudex/compare/v0.4.0...v0.5.0) (2026-05-30)


### Features

* **aur:** add AUR packaging with auto-publish on release ([#23](https://github.com/utensils/claudex/issues/23)) ([2b76be2](https://github.com/utensils/claudex/commit/2b76be2433f7755aba7bf62317683d1a7c8b0c51))


### Bug Fixes

* **index:** include subagent transcripts in session accounting ([#26](https://github.com/utensils/claudex/issues/26)) ([219ed09](https://github.com/utensils/claudex/commit/219ed09bf7f6289efaf487539c5da8a6eb103df2))

## [0.4.0] — 2026-05-15

Third tagged release. Headline: a new `claudex codex` report that summarizes OpenAI Codex CLI activity from `~/.codex`, a `summary --plan flat-monthly:USD` flag that reframes the cost section for flat-fee subscribers (Pro / Pro Max / Team flat-fee), and a packaged Claude Code skill at `.claude/skills/claudex/` for end-user slash commands and autonomous-agent workflows.

### Added

- New `claudex codex` report ([#19](https://github.com/utensils/claudex/pull/19)): session and state-file stats for the OpenAI Codex CLI. Scans `~/.codex/sessions`, `~/.codex/archived_sessions`, the optional `~/.codex/state_5.sqlite` state DB, and `~/.codex/session_index.jsonl`. Surfaces session counts (today / week / total / archived / active files), message and tool-call totals, top projects, top tools, CLI versions, originators, sources, and optional state-DB thread/token totals. Supports `--json`. `codex` is intentionally outside the `~/.claudex/` index pipeline — it reads `~/.codex` directly on every invocation and so does not accept `--no-index`.
- New `claudex summary --plan <api|flat-monthly:USD>` flag ([#20](https://github.com/utensils/claudex/pull/20)) for users on flat Claude subscriptions. `--plan api` is the default and is bit-identical to v0.3.0. `--plan flat-monthly:250` keeps the historical `total_cost_usd` / `cost_this_week_usd` JSON keys (existing pipelines keep working) and additively emits `plan`, `actual_monthly_cost_usd`, `api_equivalent_total_usd`, `api_equivalent_week_usd`, and `leverage_this_week_multiple`. Leverage is computed against a calendar-accurate `365.25 / 12 / 7 ≈ 4.348` weeks-per-month; it serializes as JSON `null` when there's no usage this week, rather than a misleading `0.0`. The human-readable cost section becomes plan-aware (Plan / API equivalent / Leverage this week).
- New `src/plan.rs` module with shared `WEEKS_PER_MONTH` const and `Plan::leverage_this_week`, so the JSON output and the human-readable `summary` cost section share a single source of truth.
- Claude Code skill at `.claude/skills/claudex/SKILL.md` ([#18](https://github.com/utensils/claudex/pull/18)): a complete `/claudex` slash-command spec covering every subcommand, JSON shape, and agent-oriented `jq` pipeline. New `website/guide/skill.md` documents three installation paths (personal, project-local, repo clone) and updates the docs sidebar with an Integrations section.

### Docs

- `website/commands/codex.md` and `website/commands/summary.md` documented for the new report and flag. `website/commands/index.md` flag matrix lists `codex` and notes the `summary --plan` exception.
- `website/guide/json-output.md` documents the additive flat-monthly JSON keys explicitly, including the `null` leverage rule.
- `website/guide/quickstart.md` and `website/index.md` updated to feature `codex` alongside the Claude Code reports.
- `README.md` Quickstart shows `summary --plan flat-monthly:250`, and the subcommands table hyperlinks `codex`.
- `CLAUDE.md` records that `codex` bypasses the index pipeline (reads `~/.codex` directly), and adds `src/stats.rs` / `src/plan.rs` to the module layout. Documented schema version bumped 2 → 3 to match `src/index.rs`. ([#21](https://github.com/utensils/claudex/pull/21))
- `website/guide/architecture.md` and `website/guide/index.md` tightened so the "every read command supports `--no-index`" claim correctly carves out `codex` (reads `~/.codex` directly) and the index-only reports.

## [0.3.0] — 2026-04-23

Second tagged release. Headline: new `session` drill-down report, install-source-aware `claudex update` subcommand, per-model tracking, and a schema v3 rebuild of the index.

### Added

- New `claudex update` subcommand ([#16](https://github.com/utensils/claudex/pull/16)): in-place self-update for `install.sh` installs with SHA-256 verification, and source-aware upgrade hints for Nix (`nix profile upgrade claudex`), cargo (`cargo install … --tag vX.Y.Z --force claudex`), and Homebrew (`brew upgrade claudex`). Flags: `--check`, `--force`, `--version <tag>`. The latest tag is resolved via the `/releases/latest` redirect so the command never hits `api.github.com`.
- New `claudex session <selector>` drill-down report ([#15](https://github.com/utensils/claudex/pull/15)): overview, tokens, per-model usage, turn stats, tools, files, PR links, stop reasons, attachments, permission changes. Supports `--json` and `--no-index`.
- `claudex sessions --file <substring>` filter — only surface sessions that touched a matching file path.
- `claudex files --path <substring>` filter — limit the file-mods report by path substring.
- `claudex search --json` output with FTS5 `[[…]]` snippet markers and `bm25` rank.
- `cost`, `models`, and `summary` reports now surface Cache Write / Cache Read / avg-per-session / avg-tokens-per-session.
- `summary` gained Tokens, Top Stop Reasons, Model Distribution, and Metrics (thinking blocks, avg turn duration, PR links, files modified) sections; indexed and `--no-index` paths are at parity.
- `tools --per-session` shows the session date and sorts newest-first; NULL dates sort last to match SQLite.
- `files` table includes Modifications, Sessions, Last Touched, Top Project columns.
- Per-model tracking across parser and index: per-`(session, model)` token usage, inference_geo / service_tier / speed / iterations.
- Shared `src/stats.rs::percentile_sorted` helper; shared `src/store.rs::find_matching_sessions` with a UUID-prefix heuristic so short hex selectors don't fall back to project-name matching.

### Changed

- **Schema version 3.** Existing `~/.claudex/index.db` rebuilds on first open.
  - `token_usage` now stores one row per `(session, model)` with a new `assistant_message_count` column.
  - `token_usage.inference_geo` and `token_usage.service_tier` hold distinct reported values joined by ASCII Unit Separator (`\u001f`).
  - `sessions.model` now stores the sole model tag or `mixed` when a session switched models.
- `query_cost_per_session` aggregates with `GROUP BY s.id + SUM(...)` so mixed-model sessions sum correctly.
- `query_model_usage` aggregates in Rust with weighted speed averaging and deduped tier/geo sets.
- `summary.model_distribution` counts distinct sessions via a `HashSet`, avoiding double-counting on mixed-model sessions.
- `SessionCostRow.models` is sorted deterministically via `BTreeSet`.
- README restyled with a Quickstart block and a `session` subcommand entry.

### Fixed

- `claudex export --format json` now emits a proper JSON array when the selector resolves to multiple sessions (single match still returns an object) — previously concatenated objects produced invalid JSON.
- Zero-token per-model rows are no longer inserted into `token_usage`, preventing empty-signal models from polluting `query_model_usage` and the `session` drill-down.
- `tools --per-session --no-index` ordering matches the indexed path's `ORDER BY first_timestamp DESC NULLS LAST`.

### Docs

- New `website/commands/session.md` page.
- `website/reference/schema.md` updated for v3 (new column, multi-value columns).
- `website/commands/{cost,export,files,index,models,search,sessions,summary,tools}.md` and `website/guide/{json-output,recipes}.md` updated for the new fields, flags, and shapes.
- `website/commands/models.md` documents `avg_speed` as the mean of per-session-model averages (not throughput-weighted).

## [0.2.0] — 2026-04-19

First tagged release. Install paths: `install.sh`, `cargo install --git … --tag v0.2.0`, Nix flake.

### Added

- Shell completions via `clap_complete` ([#8](https://github.com/utensils/claudex/pull/8)).
- Terminal beautification, code coverage wiring, and CI ([#10](https://github.com/utensils/claudex/pull/10)).
- VitePress documentation site deployed via GitHub Pages ([#12](https://github.com/utensils/claudex/pull/12)).
- Release workflow, install script, and flake metadata ([#13](https://github.com/utensils/claudex/pull/13)).
- `CLAUDEX_DIR` override for index location ([#14](https://github.com/utensils/claudex/pull/14)).

### Fixed

- `watch` tails `--debug-file` path instead of the dead `~/.claude/debug/latest` ([#9](https://github.com/utensils/claudex/pull/9)).

### Changed

- Cleanup: untrack cruft, tighten `.gitignore`, sync docs, bump MSRV to 1.95 ([#11](https://github.com/utensils/claudex/pull/11)).
- Docs align recipes and command shapes with v0.2.0 ([#14](https://github.com/utensils/claudex/pull/14)).
