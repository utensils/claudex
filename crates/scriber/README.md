# scriber

Reusable Rust library for indexing and querying local agent coding sessions.

The crate reads Claude Code, OpenAI Codex, GitHub Copilot (CLI and VS Code), Pi, and OpenClaw transcripts through
the same provider/index pipeline used by the CLI, then returns typed report
structs instead of terminal-rendered tables.

## Install

```toml
[dependencies]
scriber = "0.16.1" # x-release-plz-version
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
