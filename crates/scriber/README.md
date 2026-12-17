# scriber

Reusable Rust library for indexing and querying local coding-agent sessions across 21 harnesses.

The crate reads Claude Code, OpenAI Codex, Antigravity, Cursor, GitHub Copilot (CLI and VS Code), Goose, Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, and OpenClaw transcripts through the same provider/index pipeline used by the CLI, normalizes git worktrees into canonical projects, and returns typed report structs.

## Install

```toml
[dependencies]
scriber = "0.18.2" # x-release-plz-version
```

## Example

```rust
use scriber::api::{Scriber, Filter};

fn main() -> anyhow::Result<()> {
    let mut scriber = Scriber::new()?;
    let summary = scriber.summary(Filter::default())?;

    println!("sessions: {}", summary.total_sessions);
    println!("cost: ${:.2}", summary.total_cost);
    Ok(())
}
```

Use `scriber::api` for the supported facade. `scriber::index::IndexStore`
remains public for callers that need lower-level query control.

## Cache write coverage

Reports such as `Scriber::cost_summary` keep the numeric `cache_creation_tokens`
total. The adjacent `cache_write_coverage` field is also available in CLI JSON.

- `reported` counts selected usage samples with a nonnegative integer write
  counter, including explicit zero.
- `unreported` counts samples without a valid counter. Providers with only
  model totals contribute one sample per token-bearing model row.
- `unknown` counts legacy index rows whose original samples are unavailable
  or have yet to be checked.

Display a confirmed zero only when the total is zero, `reported > 0`,
`unreported == 0`, and `unknown == 0`. With mixed coverage the numeric total is
a subtotal. All three counts at zero means there are no usage samples.

Run `scriber sync` to backfill compatible legacy rows from available transcripts.
Repeat runs skip completed rows. Unavailable sources stay in the index with
unknown coverage. Avoid `sync --rebuild`, which discards retained history.
