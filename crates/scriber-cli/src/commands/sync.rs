//! Index synchronization, maintenance, and provider health (`scriber sync`).
//!
//! Consolidates the former `index` and `providers` commands. `--status` and
//! `--deep` are strictly read-only when no write flag (`--rebuild`, `--prune`,
//! `--vacuum`) is supplied.

use std::path::Path;

use anyhow::{Result, bail};
use chrono::DateTime;

use crate::cli::ResolvedFilter;
use crate::ui;
use scriber::index::MergeReport;
use scriber::providers::enabled_default;

pub struct SyncOptions<'a> {
    pub rebuild: bool,
    pub status: bool,
    pub deep: bool,
    pub prune_days: Option<u64>,
    pub merge: Option<&'a Path>,
    pub vacuum: bool,
    pub json: bool,
    pub filter: &'a ResolvedFilter,
}

pub fn run(opts: SyncOptions<'_>) -> Result<()> {
    if opts.rebuild && opts.prune_days.is_some() {
        bail!("--rebuild and --prune cannot be combined");
    }
    if opts.rebuild && opts.merge.is_some() {
        bail!("--rebuild and --merge cannot be combined");
    }
    if opts.merge.is_some() && opts.prune_days.is_some() {
        bail!("--merge and --prune cannot be combined");
    }
    if opts.merge.is_some() && !opts.filter.is_unfiltered() {
        bail!(
            "--merge imports all deduplicated sessions and cannot be combined with filters (--provider/--model/--since/--until/--on-disk-only)"
        );
    }
    if opts.rebuild && !opts.filter.is_unfiltered() {
        bail!(
            "--rebuild wipes the entire index and cannot be combined with filters (--provider/--model/--since/--until/--on-disk-only)"
        );
    }

    let read_only_inspect = (opts.status || opts.deep)
        && !opts.rebuild
        && opts.prune_days.is_none()
        && opts.merge.is_none()
        && !opts.vacuum;

    if !read_only_inspect
        && opts.prune_days.is_none()
        && (opts.filter.model.is_some()
            || opts.filter.since_ms.is_some()
            || opts.filter.until_ms.is_some()
            || opts.filter.on_disk_only)
    {
        bail!(
            "--model, --since, --until, and --on-disk-only apply to --status, --deep, or --prune (not incremental sync)"
        );
    }

    let all_providers = enabled_default()?;
    let mut idx = crate::commands::open_index_with_progress()?;

    let mut indexed_count: Option<usize> = None;
    let mut pruned_count: Option<usize> = None;
    let mut merge_report: Option<MergeReport> = None;
    let mut vacuumed = false;

    if let Some(merge_path) = opts.merge {
        let spinner = ui::Spinner::start(format!(
            "Merging index from {}...",
            ui::shorten_home(&merge_path.display().to_string())
        ));
        let res = idx.merge_from(merge_path);
        spinner.finish();
        let report = res?;
        if !opts.json {
            println!(
                "Merged {}: {} inserted, {} updated, {} skipped ({} messages).",
                ui::shorten_home(&merge_path.display().to_string()),
                ui::fmt_count(report.inserted as u64),
                ui::fmt_count(report.updated as u64),
                ui::fmt_count(report.skipped as u64),
                ui::fmt_count(report.messages_merged as u64),
            );
        }
        merge_report = Some(report);
    } else if opts.rebuild {
        let spinner = ui::Spinner::start("Rebuilding index (full)...");
        let res = idx.force_rebuild(&all_providers);
        spinner.finish();
        let count = res?;
        indexed_count = Some(count);
        if !opts.json {
            println!("Indexed {count} sessions.");
        }
    } else if let Some(days) = opts.prune_days {
        let secs = (days as i64).saturating_mul(86_400);
        let pruned = idx.prune_retained(secs, opts.filter)?;
        pruned_count = Some(pruned);
        if !opts.json {
            println!("Pruned {pruned} retained sessions older than {days} days.");
        }
    } else if !read_only_inspect && !opts.vacuum {
        let owned_scoped: Vec<_> = all_providers
            .into_iter()
            .filter(|p| opts.filter.includes_provider(p.id()))
            .collect();
        let spinner = ui::Spinner::start("Updating index...");
        let res = idx.sync_now(&owned_scoped);
        spinner.finish();
        let count = res?;
        indexed_count = Some(count);
        if !opts.json {
            println!("Updated {count} sessions.");
        }
        // Re-load enabled providers only if status/deep also requested below.
        let status_providers = if opts.status || opts.deep {
            owned_scoped
        } else {
            Vec::new()
        };
        return finish_sync(
            &idx,
            &status_providers,
            &opts,
            indexed_count,
            pruned_count,
            merge_report.as_ref(),
            vacuumed,
        );
    }

    if opts.vacuum {
        let spinner = ui::Spinner::start("Vacuuming index database...");
        let res = idx.vacuum();
        spinner.finish();
        res?;
        vacuumed = true;
        if !opts.json {
            println!("Vacuumed index database.");
        }
    }

    let owned_scoped: Vec<_> = all_providers
        .into_iter()
        .filter(|p| opts.filter.includes_provider(p.id()))
        .collect();
    finish_sync(
        &idx,
        &owned_scoped,
        &opts,
        indexed_count,
        pruned_count,
        merge_report.as_ref(),
        vacuumed,
    )
}

fn finish_sync(
    idx: &scriber::index::IndexStore,
    scoped_providers: &[scriber::providers::Provider],
    opts: &SyncOptions<'_>,
    indexed_count: Option<usize>,
    pruned_count: Option<usize>,
    merge_report: Option<&MergeReport>,
    vacuumed: bool,
) -> Result<()> {
    let count_key = if opts.rebuild {
        "indexed_sessions"
    } else {
        "updated_sessions"
    };

    if opts.status || opts.deep {
        let retention = idx.retention_stats(opts.filter)?;
        let provider_rows = idx.provider_status(scoped_providers, opts.deep, opts.filter)?;

        if opts.json {
            let providers_json: Vec<_> = provider_rows
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "provider": r.provider,
                        "root_dir": r.root_dir,
                        "root_dirs": scoped_providers
                            .iter()
                            .find(|p| p.id() == r.provider)
                            .map(|p| p.root_dirs())
                            .unwrap_or_default(),
                        "enabled": r.enabled,
                        "discovered_files": r.discovered_files,
                        "parse_failures": r.parse_failures,
                        "indexed_sessions": r.indexed_sessions,
                        "live_sessions": r.live_sessions,
                        "retained_sessions": r.retained_sessions,
                        "archived_sessions": r.archived_sessions,
                        "last_sync": r.last_sync
                            .and_then(|s| DateTime::from_timestamp(s, 0))
                            .map(|d| d.to_rfc3339()),
                    })
                })
                .collect();
            let mut payload = serde_json::json!({
                "retention": {
                    "total_sessions": retention.total_sessions,
                    "live_sessions": retention.live_sessions,
                    "retained_sessions": retention.retained_sessions,
                    "archived_sessions": retention.archived_sessions,
                },
                "providers": providers_json,
            });
            if let Some(n) = indexed_count {
                payload[count_key] = serde_json::json!(n);
            }
            if let Some(n) = pruned_count {
                payload["pruned_sessions"] = serde_json::json!(n);
            }
            if let Some(m) = merge_report {
                payload["merge"] = serde_json::json!(m);
            }
            if vacuumed {
                payload["vacuumed"] = serde_json::json!(true);
            }
            println!("{}", serde_json::to_string_pretty(&payload)?);
            return Ok(());
        }

        let mut ret_table = ui::table();
        ret_table.set_header(ui::header(["Total", "Live", "Retained", "Archived"]));
        ui::right_align(&mut ret_table, &[0, 1, 2, 3]);
        ret_table.add_row([
            ui::cell_count(retention.total_sessions as u64),
            ui::cell_count(retention.live_sessions as u64),
            ui::cell_count(retention.retained_sessions as u64),
            ui::cell_count(retention.archived_sessions as u64),
        ]);
        println!("{ret_table}");

        if !provider_rows.is_empty() {
            println!();
            let mut table = ui::table();
            table.set_header(ui::header([
                "Provider",
                "Root",
                "Files",
                "Indexed",
                "Live",
                "Retained",
                "Archived",
                "Parse Failures",
                "Last Sync",
            ]));
            ui::right_align(&mut table, &[2, 3, 4, 5, 6, 7]);
            for r in &provider_rows {
                let last_sync = r
                    .last_sync
                    .and_then(|s| DateTime::from_timestamp(s, 0))
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "-".to_string());
                table.add_row([
                    ui::cell_provider(&r.provider),
                    ui::cell_dim(&ui::shorten_home(&r.root_dir)),
                    ui::cell_count(r.discovered_files as u64),
                    ui::cell_count(r.indexed_sessions as u64),
                    ui::cell_count(r.live_sessions as u64),
                    ui::cell_count(r.retained_sessions as u64),
                    ui::cell_count(r.archived_sessions as u64),
                    r.parse_failures
                        .map(|n| ui::cell_count(n as u64))
                        .unwrap_or_else(|| ui::cell_dim("-")),
                    ui::cell_dim(&last_sync),
                ]);
            }
            println!("{table}");
        }
        return Ok(());
    }

    if opts.json {
        let mut payload = serde_json::Map::new();
        if let Some(n) = indexed_count {
            payload.insert(count_key.to_string(), serde_json::json!(n));
        }
        if let Some(n) = pruned_count {
            payload.insert("pruned_sessions".to_string(), serde_json::json!(n));
        }
        if let Some(m) = merge_report {
            payload.insert("merge".to_string(), serde_json::json!(m));
        }
        if vacuumed {
            payload.insert("vacuumed".to_string(), serde_json::json!(true));
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Object(payload))?
        );
    }

    Ok(())
}
