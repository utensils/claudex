# scriber

Reusable Rust library for indexing and querying local coding-agent sessions across 21 harnesses.

The crate reads Claude Code, OpenAI Codex, Antigravity, Cursor, GitHub Copilot (CLI and VS Code), Goose, Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, and OpenClaw transcripts through the same provider/index pipeline used by the CLI, normalizes git worktrees into canonical projects, and returns typed report structs.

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
