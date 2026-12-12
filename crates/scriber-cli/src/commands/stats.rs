//! Unified telemetry & activity view (`scriber stats`).
//!
//! Consolidates `summary`, `tools`, `files`, `prs`, `turns`, `timeline`,
//! and `activity` into one intuitive command.

use anyhow::{Result, bail};

use crate::cli::ResolvedFilter;
use crate::commands::{activity, files, prs, summary, timeline, tools, turns};
use scriber::plan::Plan;

pub struct StatsOptions<'a> {
    pub project: Option<&'a str>,
    pub tools: bool,
    pub files: bool,
    pub prs: bool,
    pub turns: bool,
    pub timeline: bool,
    pub weekly: bool,
    pub activity: bool,
    pub per_session: bool,
    pub canonical: bool,
    pub path: Option<&'a str>,
    pub plan: Plan,
    pub limit: usize,
    pub json: bool,
    pub no_index: bool,
    pub filter: &'a ResolvedFilter,
}

pub fn run(opts: StatsOptions<'_>) -> Result<()> {
    let timeline_selected = opts.timeline || opts.weekly;
    let views = [
        opts.tools,
        opts.files,
        opts.prs,
        opts.turns,
        timeline_selected,
        opts.activity,
    ]
    .into_iter()
    .filter(|&v| v)
    .count();
    if views > 1 {
        bail!(
            "specify at most one stats view (--tools, --files, --prs, --turns, --timeline/--weekly, or --activity)"
        );
    }
    if opts.per_session && !opts.tools {
        bail!("--per-session can only be used with --tools");
    }
    if opts.canonical && views > 0 && !opts.tools {
        bail!("--canonical applies to the default summary view or --tools");
    }
    if opts.path.is_some() && !opts.files {
        bail!("--path can only be used with --files");
    }
    if views > 0 && !matches!(opts.plan, Plan::Api) {
        bail!("--plan applies to the default summary view only");
    }

    if opts.tools {
        return tools::run(
            opts.project,
            opts.per_session,
            opts.canonical,
            opts.limit,
            opts.json,
            opts.no_index,
            opts.filter,
        );
    }
    if opts.files {
        if opts.no_index {
            bail!("--files requires the index; remove --no-index");
        }
        return files::run(opts.project, opts.path, opts.limit, opts.json, opts.filter);
    }
    if opts.prs {
        if opts.no_index {
            bail!("--prs requires the index; remove --no-index");
        }
        return prs::run(opts.project, opts.limit, opts.json, opts.filter);
    }
    if opts.turns {
        if opts.no_index {
            bail!("--turns requires the index; remove --no-index");
        }
        return turns::run(opts.project, opts.limit, opts.json, opts.filter);
    }
    if timeline_selected {
        if opts.no_index {
            bail!("--timeline/--weekly requires the index; remove --no-index");
        }
        if opts.project.is_some() {
            bail!("--project is not supported with --timeline/--weekly");
        }
        return timeline::run(opts.weekly, opts.limit, opts.json, opts.filter);
    }
    if opts.activity {
        if opts.no_index {
            bail!("--activity requires the index; remove --no-index");
        }
        if opts.project.is_some() {
            bail!("--project is not supported with --activity");
        }
        return activity::run(opts.limit, opts.json, opts.filter);
    }

    if opts.project.is_some() {
        bail!(
            "--project is not supported with the default summary view; use --tools, --files, --prs, or --turns"
        );
    }
    summary::run(
        opts.json,
        opts.no_index,
        opts.canonical,
        opts.plan,
        opts.filter,
    )
}
