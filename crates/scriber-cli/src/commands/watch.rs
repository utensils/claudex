use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use chrono::{Datelike, Local, NaiveDate};
use serde_json::{Value, json};

use crate::ui;
use scriber::filter::ResolvedFilter;
use scriber::index::IndexStore;
use scriber::providers::enabled_default;
use scriber::time_utils::local_day_start_ms;

const DEFAULT_ALERT_THRESHOLDS: &[f64] = &[75.0, 90.0, 100.0];

pub struct WatchOptions<'a> {
    pub raw: bool,
    pub follow: Option<&'a str>,
    pub budget: Option<f64>,
    pub alert_thresholds: Vec<f64>,
    pub alert_cmd: Option<&'a str>,
    pub notify: bool,
    pub check_alerts: bool,
    pub alert_interval_secs: u64,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub struct BudgetAlertEvent {
    pub month: String,
    pub threshold_pct: f64,
    pub used_pct: f64,
    pub spent_usd: f64,
    pub budget_usd: f64,
    pub projected_month_end_usd: f64,
    pub newly_triggered: bool,
}

impl BudgetAlertEvent {
    fn to_json(&self) -> Value {
        json!({
            "month": self.month,
            "threshold_pct": self.threshold_pct,
            "used_pct": self.used_pct,
            "spent_usd": self.spent_usd,
            "budget_usd": self.budget_usd,
            "projected_month_end_usd": self.projected_month_end_usd,
            "newly_triggered": self.newly_triggered,
        })
    }
}

pub fn run(opts: WatchOptions<'_>) -> Result<()> {
    let cfg = scriber::config::source_config().unwrap_or_default();
    let cfg_has_watch_alerts = cfg.watch_alerts.is_some();
    let cfg_alerts = cfg.watch_alerts.unwrap_or_default();
    let budget_usd = opts.budget.or(cfg.monthly_budget_usd);
    let mut thresholds = if !opts.alert_thresholds.is_empty() {
        opts.alert_thresholds.clone()
    } else if !cfg_alerts.thresholds_pct.is_empty() {
        cfg_alerts.thresholds_pct.clone()
    } else {
        DEFAULT_ALERT_THRESHOLDS.to_vec()
    };
    for &t in &thresholds {
        if !t.is_finite() || t <= 0.0 {
            bail!("--alert-threshold values must be positive numbers (got {t})");
        }
    }
    thresholds.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    thresholds.dedup();

    let alert_cmd = opts.alert_cmd.map(ToOwned::to_owned).or(cfg_alerts.command);
    let notify = opts.notify || cfg_alerts.notify;
    let alerts_active = opts.check_alerts
        || opts.budget.is_some()
        || !opts.alert_thresholds.is_empty()
        || cfg_has_watch_alerts
        || alert_cmd.is_some()
        || notify;

    if let Some(b) = budget_usd
        && (!b.is_finite() || b <= 0.0)
    {
        bail!("--budget must be a positive number");
    }

    if opts.check_alerts {
        let Some(budget) = budget_usd else {
            bail!("--check-alerts requires --budget <USD> or monthly_budget_usd in config.json");
        };
        let providers = enabled_default()?;
        let mut idx = crate::commands::open_fresh_index(&providers)?;
        let events =
            evaluate_budget_alerts(&mut idx, budget, &thresholds, alert_cmd.as_deref(), notify)?;
        if opts.json {
            let arr: Vec<Value> = events.iter().map(BudgetAlertEvent::to_json).collect();
            println!("{}", serde_json::to_string_pretty(&arr)?);
        } else if events.is_empty() {
            println!("No monthly budget thresholds crossed.");
        } else {
            for ev in &events {
                let status = if ev.newly_triggered {
                    "TRIGGERED"
                } else {
                    "already fired"
                };
                println!(
                    "[budget alert: {status}] {} crossed {:.0}% ({:.1}% used: {} / {}, projected {})",
                    ev.month,
                    ev.threshold_pct,
                    ev.used_pct,
                    ui::fmt_cost(ev.spent_usd),
                    ui::fmt_cost(ev.budget_usd),
                    ui::fmt_cost(ev.projected_month_end_usd),
                );
            }
        }
        return Ok(());
    }

    let path = match opts.follow {
        Some(p) => PathBuf::from(p),
        None => default_debug_log()?,
    };

    eprintln!(
        "Watching {} (Ctrl-C to exit)",
        ui::timestamp(&ui::shorten_home(&path.display().to_string()))
    );
    if alerts_active && let Some(budget) = budget_usd {
        eprintln!(
            "Budget alerts enabled: {} monthly (thresholds: {}%)",
            ui::fmt_cost(budget),
            thresholds
                .iter()
                .map(|t| format!("{t:.0}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !path.exists() {
        eprintln!(
            "{}  {}",
            ui::timestamp("waiting for"),
            ui::timestamp("claude --debug-file <path>"),
        );
    }

    let mut pos: u64 = file_len(&path);
    // Accumulate raw bytes; split on '\n' at the byte level so multi-byte
    // UTF-8 codepoints that straddle a read boundary stay intact.
    let mut leftover: Vec<u8> = Vec::new();
    let alert_interval = Duration::from_secs(opts.alert_interval_secs.max(5));
    let mut last_alert_check: Option<Instant> = None;

    loop {
        if alerts_active
            && let Some(budget) = budget_usd
            && last_alert_check
                .map(|t| t.elapsed() >= alert_interval)
                .unwrap_or(true)
        {
            if let Ok(providers) = enabled_default()
                && let Ok(mut idx) = IndexStore::open()
            {
                let _ = idx.ensure_fresh(&providers);
                if let Ok(events) = evaluate_budget_alerts(
                    &mut idx,
                    budget,
                    &thresholds,
                    alert_cmd.as_deref(),
                    notify,
                ) {
                    for ev in events.into_iter().filter(|e| e.newly_triggered) {
                        eprintln!(
                            "{} {} crossed {:.0}% ({:.1}% used: {} / {}, projected {})",
                            ui::level_warn("[budget alert]"),
                            ev.month,
                            ev.threshold_pct,
                            ev.used_pct,
                            ui::fmt_cost(ev.spent_usd),
                            ui::fmt_cost(ev.budget_usd),
                            ui::fmt_cost(ev.projected_month_end_usd),
                        );
                    }
                }
            }
            last_alert_check = Some(Instant::now());
        }

        let len = file_len(&path);
        if len < pos {
            eprintln!(
                "\n{}  {}",
                ui::banner("─── new session"),
                ui::timestamp(&ui::shorten_home(&path.display().to_string()))
            );
            pos = 0;
            leftover.clear();
        }
        if len > pos
            && let Ok(mut f) = fs::File::open(&path)
            && f.seek(SeekFrom::Start(pos)).is_ok()
        {
            let mut buf = Vec::new();
            if f.read_to_end(&mut buf).is_ok() {
                pos += buf.len() as u64;
                leftover.extend_from_slice(&buf);
                for line in lines_from_leftover(&mut leftover, opts.raw) {
                    println!("{line}");
                }
            }
        }

        thread::sleep(Duration::from_millis(500));
    }
}

/// Evaluate current month's spend against `thresholds` (% of `budget_usd`),
/// persisting fired keys in `IndexStore` `meta` so each threshold fires at most
/// once per calendar month (per configured budget).
pub fn evaluate_budget_alerts(
    idx: &mut IndexStore,
    budget_usd: f64,
    thresholds: &[f64],
    alert_cmd: Option<&str>,
    notify: bool,
) -> Result<Vec<BudgetAlertEvent>> {
    if !budget_usd.is_finite() || budget_usd <= 0.0 {
        bail!("budget_usd must be a positive finite number");
    }
    let today = Local::now().date_naive();
    let month_key = today.format("%Y-%m").to_string();
    let month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
    let next_month = if today.month() == 12 {
        NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
    }
    .unwrap_or(today);
    let days_in_month = (next_month - month_start).num_days().max(1) as f64;
    let day_of_month = today.day().max(1) as f64;
    let month_start_ms = local_day_start_ms(month_start);
    let month_filter = ResolvedFilter {
        since_ms: Some(month_start_ms),
        ..Default::default()
    };

    let totals = idx.query_spend_totals(None, &month_filter)?;
    let used_pct = (totals.total_cost / budget_usd) * 100.0;
    let projected = (totals.total_cost / day_of_month) * days_in_month;

    let mut events = Vec::new();
    for &threshold in thresholds {
        if used_pct < threshold {
            continue;
        }
        // Include budget and exact threshold value so raising the monthly budget
        // mid-month or configuring close fractional thresholds never collides.
        let meta_key = format!("watch_alert:{month_key}:{budget_usd:.2}:{threshold}");
        let newly_triggered = idx.meta_get_value(&meta_key).is_none();
        let event = BudgetAlertEvent {
            month: month_key.clone(),
            threshold_pct: threshold,
            used_pct,
            spent_usd: totals.total_cost,
            budget_usd,
            projected_month_end_usd: projected,
            newly_triggered,
        };
        if newly_triggered {
            let cmd_ok = match alert_cmd {
                Some(cmd) => run_alert_command(cmd, &event),
                None => true,
            };
            if notify {
                send_desktop_notification(&event);
            }
            if cmd_ok {
                idx.meta_set_value(&meta_key, &format!("{used_pct:.2}"))?;
            }
        }
        events.push(event);
    }
    Ok(events)
}

fn run_alert_command(cmd: &str, ev: &BudgetAlertEvent) -> bool {
    let mut command = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        c
    };
    // Route child stdout to stderr (via null/stderr) so `--check-alerts --json`
    // stdout is never corrupted by alert hook echo/logging output.
    match command
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .env("SCRIBER_ALERT_MONTH", &ev.month)
        .env(
            "SCRIBER_ALERT_THRESHOLD_PCT",
            format!("{:.2}", ev.threshold_pct),
        )
        .env("SCRIBER_ALERT_USED_PCT", format!("{:.2}", ev.used_pct))
        .env("SCRIBER_ALERT_SPENT_USD", format!("{:.4}", ev.spent_usd))
        .env("SCRIBER_ALERT_BUDGET_USD", format!("{:.4}", ev.budget_usd))
        .env(
            "SCRIBER_ALERT_PROJECTED_USD",
            format!("{:.4}", ev.projected_month_end_usd),
        )
        .status()
    {
        Ok(status) if status.success() => true,
        Ok(status) => {
            eprintln!("warning: budget alert command exited with {status}");
            false
        }
        Err(err) => {
            eprintln!("warning: failed to spawn budget alert command: {err}");
            false
        }
    }
}

fn send_desktop_notification(ev: &BudgetAlertEvent) {
    let body = format!(
        "{} crossed {:.0}% of {} monthly budget ({:.1}% used, {} spent)",
        ev.month,
        ev.threshold_pct,
        ui::fmt_cost(ev.budget_usd),
        ev.used_pct,
        ui::fmt_cost(ev.spent_usd),
    );
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 1 of argv) with title \"scriber budget alert\"",
                "-e",
                "end run",
                "--",
                &body,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("notify-send")
            .args(["scriber budget alert", &body])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = body;
    }
}

fn default_debug_log() -> Result<PathBuf> {
    default_debug_log_under(&scriber::scriber_dir()?)
}

fn default_debug_log_under(state_dir: &Path) -> Result<PathBuf> {
    let dir = state_dir.join("debug");
    fs::create_dir_all(&dir)?;
    Ok(dir.join("latest.log"))
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Extract every complete (`\n`-terminated) line from `buf` and return them
/// formatted for display. Any trailing partial line stays in `buf` for the
/// next poll. Operates on raw bytes so multi-byte UTF-8 codepoints that
/// straddle chunk boundaries survive intact.
fn lines_from_leftover(buf: &mut Vec<u8>, raw: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..buf.len() {
        if buf[i] == b'\n' {
            let line = String::from_utf8_lossy(&buf[start..i]);
            if !line.trim().is_empty() {
                out.push(if raw {
                    line.into_owned()
                } else {
                    format_line(&line)
                });
            }
            start = i + 1;
        }
    }
    if start > 0 {
        buf.drain(..start);
    }
    out
}

fn format_line(line: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(line) {
        format_json_line(&v, line)
    } else {
        ui::classify_text_line(line)
    }
}

fn format_json_line(v: &Value, raw_line: &str) -> String {
    let ts = v["timestamp"]
        .as_str()
        .or_else(|| v["ts"].as_str())
        .unwrap_or("");
    let ts_short = shorten_ts(ts);

    // Session JSONL record style (has a "type" field)
    if let Some(record_type) = v["type"].as_str() {
        if record_type == "system" {
            let dur = v["durationMs"].as_u64().unwrap_or(0);
            let suffix = if dur > 0 {
                format!(" {dur}ms")
            } else {
                String::new()
            };
            return format!(
                "{} [{}]{}",
                ui::timestamp(ts_short),
                ui::level_debug("system"),
                ui::level_debug(&suffix)
            );
        }
        return format!(
            "{} [{}]",
            ui::timestamp(ts_short),
            ui::record_type(record_type)
        );
    }

    // Structured log style (level + message)
    let level = v["level"]
        .as_str()
        .or_else(|| v["severity"].as_str())
        .unwrap_or("info");
    let msg = v["message"]
        .as_str()
        .or_else(|| v["msg"].as_str())
        .unwrap_or(raw_line);

    let (level_s, msg_s) = match level.to_lowercase().as_str() {
        "error" | "fatal" | "critical" => (ui::level_error(level), ui::level_error(msg)),
        "warn" | "warning" => (ui::level_warn(level), ui::level_warn(msg)),
        "debug" | "trace" => (ui::level_debug(level), ui::level_debug(msg)),
        _ => (level.to_string(), msg.to_string()),
    };

    if ts_short.is_empty() {
        format!("[{level_s}] {msg_s}")
    } else {
        format!("{} [{}] {}", ui::timestamp(ts_short), level_s, msg_s)
    }
}

fn shorten_ts(ts: &str) -> &str {
    // Extract HH:MM:SS from "YYYY-MM-DDTHH:MM:SS..." or "YYYY-MM-DD HH:MM:SS..."
    if ts.len() >= 19 && ts.is_char_boundary(11) && ts.is_char_boundary(19) {
        &ts[11..19]
    } else if ts.len() >= 8 && ts.is_char_boundary(8) {
        &ts[..8]
    } else {
        ts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn shorten_ts_iso_with_t_separator() {
        assert_eq!(shorten_ts("2026-04-18T12:34:56.789Z"), "12:34:56");
    }

    #[test]
    fn shorten_ts_iso_with_space_separator() {
        assert_eq!(shorten_ts("2026-04-18 12:34:56.789"), "12:34:56");
    }

    #[test]
    fn shorten_ts_short_input_returned_as_is() {
        assert_eq!(shorten_ts("12:34:56"), "12:34:56");
        assert_eq!(shorten_ts(""), "");
        assert_eq!(shorten_ts("abc"), "abc");
    }

    #[test]
    fn format_line_handles_structured_json_log() {
        let line = r#"{"timestamp":"2026-04-18T12:34:56.000Z","level":"error","message":"boom"}"#;
        let out = strip_ansi(&format_line(line));
        assert!(out.contains("12:34:56"), "got: {out}");
        assert!(out.contains("error"), "got: {out}");
        assert!(out.contains("boom"), "got: {out}");
    }

    #[test]
    fn format_line_handles_alt_field_names() {
        let line = r#"{"ts":"2026-04-18T09:00:00.000Z","severity":"warn","msg":"slow"}"#;
        let out = strip_ansi(&format_line(line));
        assert!(out.contains("09:00:00"));
        assert!(out.contains("warn"));
        assert!(out.contains("slow"));
    }

    #[test]
    fn format_line_missing_timestamp_omits_ts_prefix() {
        let line = r#"{"level":"info","message":"hello"}"#;
        let out = strip_ansi(&format_line(line));
        assert!(out.starts_with("[info] hello"), "got: {out}");
    }

    #[test]
    fn format_line_session_record_types() {
        for (record_type, ts) in [
            ("user", "2026-04-18T12:00:00.000Z"),
            ("assistant", "2026-04-18T12:00:01.000Z"),
            ("other", "2026-04-18T12:00:02.000Z"),
        ] {
            let line = format!(r#"{{"type":"{record_type}","timestamp":"{ts}"}}"#);
            let out = strip_ansi(&format_line(&line));
            assert!(out.contains(record_type), "type={record_type} got: {out}");
            assert!(out.contains(&ts[11..19]), "type={record_type} got: {out}");
        }
    }

    #[test]
    fn format_line_system_record_includes_duration() {
        let line = r#"{"type":"system","timestamp":"2026-04-18T12:00:00.000Z","durationMs":250}"#;
        let out = strip_ansi(&format_line(line));
        assert!(out.contains("system"));
        assert!(out.contains("250ms"), "got: {out}");
    }

    #[test]
    fn format_line_system_record_omits_zero_duration() {
        let line = r#"{"type":"system","timestamp":"2026-04-18T12:00:00.000Z"}"#;
        let out = strip_ansi(&format_line(line));
        assert!(out.contains("system"));
        assert!(!out.contains("ms"), "got: {out}");
    }

    #[test]
    fn format_line_falls_back_to_classify_for_non_json() {
        assert_eq!(
            strip_ansi(&format_line("plain log line")),
            strip_ansi(&ui::classify_text_line("plain log line")),
        );
    }

    #[test]
    fn lines_from_leftover_splits_complete_lines() {
        let mut buf = b"a\nb\nc\n".to_vec();
        let lines = lines_from_leftover(&mut buf, true);
        assert_eq!(lines, vec!["a", "b", "c"]);
        assert!(buf.is_empty());
    }

    #[test]
    fn lines_from_leftover_buffers_partial_line() {
        let mut buf = b"hello wor".to_vec();
        let first = lines_from_leftover(&mut buf, true);
        assert!(first.is_empty());
        assert_eq!(buf, b"hello wor");

        buf.extend_from_slice(b"ld\nnext\n");
        let second = lines_from_leftover(&mut buf, true);
        assert_eq!(second, vec!["hello world", "next"]);
        assert!(buf.is_empty());
    }

    #[test]
    fn lines_from_leftover_preserves_utf8_across_chunks() {
        // "é" is 0xC3 0xA9. If the reader hands us the first byte alone, we
        // must not insert a replacement character — the codepoint needs to
        // reassemble after the next chunk arrives.
        let mut buf = vec![b'a', 0xC3];
        let first = lines_from_leftover(&mut buf, true);
        assert!(first.is_empty());
        buf.push(0xA9);
        buf.push(b'\n');
        let second = lines_from_leftover(&mut buf, true);
        assert_eq!(second, vec!["aé"]);
    }

    #[test]
    fn lines_from_leftover_skips_blank_lines() {
        let mut buf = b"a\n\n   \nb\n".to_vec();
        let lines = lines_from_leftover(&mut buf, true);
        assert_eq!(lines, vec!["a", "b"]);
    }

    #[test]
    fn lines_from_leftover_raw_vs_formatted() {
        let json = br#"{"level":"error","message":"boom"}
"#;
        let mut buf1 = json.to_vec();
        let raw = lines_from_leftover(&mut buf1, true);
        let mut buf2 = json.to_vec();
        let formatted = lines_from_leftover(&mut buf2, false);

        assert_eq!(raw.len(), 1);
        assert_eq!(formatted.len(), 1);
        assert!(raw[0].contains("{\"level\""));
        assert!(!raw[0].contains('\x1b'));
        assert!(
            strip_ansi(&formatted[0]).contains("boom"),
            "got: {}",
            formatted[0]
        );
    }

    #[test]
    fn lines_from_leftover_trailing_newline() {
        let mut buf = b"a\n".to_vec();
        lines_from_leftover(&mut buf, true);
        assert!(buf.is_empty());

        buf.extend_from_slice(b"b");
        lines_from_leftover(&mut buf, true);
        assert_eq!(buf, b"b");

        buf.extend_from_slice(b"\n");
        let lines = lines_from_leftover(&mut buf, true);
        assert_eq!(lines, vec!["b"]);
        assert!(buf.is_empty());
    }

    #[test]
    fn file_len_missing_file_returns_zero() {
        let p = Path::new("/definitely/not/a/real/path/scriber-watch-test-xyz");
        assert_eq!(file_len(p), 0);
    }

    #[test]
    fn file_len_reports_size() {
        use std::io::Write;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut f = std::fs::File::create(tmp.path()).unwrap();
        f.write_all(b"hello").unwrap();
        assert_eq!(file_len(tmp.path()), 5);
    }

    #[test]
    fn default_debug_log_creates_dir_and_returns_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = default_debug_log_under(tmp.path()).unwrap();
        assert_eq!(path, tmp.path().join("debug/latest.log"));
        assert!(path.parent().unwrap().is_dir());
    }
}
