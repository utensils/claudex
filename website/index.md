---
layout: home

hero:
  name: scriber
  text: Precision telemetry for your AI coding sessions
  tagline:
    One fast Rust CLI & MCP server indexing local transcripts across 21 coding-agent
    harnesses — Claude Code, Codex, Antigravity, Cursor, Copilot, Goose, Zed, Pi, OMP,
    Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe, Crush, OpenHands, and
    OpenClaw — with git worktree rollups and zstd-compressed FTS5 search.
  image:
    src: /logo.svg
    alt: scriber logo
  actions:
    - theme: brand
      text: Get Started →
      link: /guide/
    - theme: alt
      text: Commands
      link: /commands/
    - theme: alt
      text: MCP Server
      link: /commands/mcp
    - theme: alt
      text: GitHub
      link: https://github.com/utensils/scriber

features:
  - title: 21 harnesses, one index
    details:
      Claude Code, Codex, Antigravity, Cursor, Copilot (CLI & VS Code), Goose,
      Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe,
      Crush, OpenHands, and OpenClaw are all first-class. Narrow anytime with --provider.
  - title: Git-first worktree rollups
    details:
      Linked git worktrees, subdirectories, and deleted ephemeral worktrees
      automatically resolve to their canonical repository. Inspect rollups with
      scriber projects --worktrees.
  - title: Built-in stdio MCP server
    details:
      Run scriber mcp to expose 6 read-only, token-budgeted tools directly to
      Claude Code, Cursor, Antigravity, Codex, and Zed — zero shell-escaping needed.
  - title: Millisecond queries, -40% disk
    details:
      Schema v10 zstd-compressed messages, contentless FTS5, covering indexes,
      and fast read-only opens deliver 13×–360× faster warm queries on multi-GB histories.
  - title: Additive, retentive & mergeable
    details:
      Archived or deleted transcripts stay searchable and exportable forever.
      Merge multi-machine databases read-only with scriber sync --merge <other-index.db>.
  - title: Honest & customizable pricing
    details:
      Up-to-date Claude, OpenAI, Gemini, Grok, DeepSeek, and Mistral rate cards
      plus custom pricing_overrides in config.json and budget alert hooks in scriber watch.
  - title: Cross-harness canonical telemetry
    details:
      Outlier-resistant median turn latency (p50) and --canonical grouping unify
      Bash/exec/run_command, Read/read_file, and stop reasons across every agent.
  - title: Single ~6 MB binary, no daemon
    details:
      Bundled SQLite and zstd with zero runtime dependencies. Install on Linux or
      macOS via install.sh, Cargo, AUR (scriber-bin / scriber), or Nix flake.
---

<div class="scriber-metrics">
  <div class="scriber-metric">
    <div class="scriber-metric-value">21</div>
    <div class="scriber-metric-label">Coding-agent harnesses</div>
  </div>
  <div class="scriber-metric">
    <div class="scriber-metric-value">-40%</div>
    <div class="scriber-metric-label">Smaller zstd + FTS5 index</div>
  </div>
  <div class="scriber-metric">
    <div class="scriber-metric-value">~6 MB</div>
    <div class="scriber-metric-label">Single native Rust binary</div>
  </div>
  <div class="scriber-metric">
    <div class="scriber-metric-value">&lt;10 ms</div>
    <div class="scriber-metric-label">Warm budget &amp; session queries</div>
  </div>
  <div class="scriber-metric">
    <div class="scriber-metric-value">MCP</div>
    <div class="scriber-metric-label">Built-in stdio agent server</div>
  </div>
</div>

## At a glance

<div class="terminal-window">
  <div class="terminal-chrome">
    <span class="terminal-dot copper"></span>
    <span class="terminal-dot"></span>
    <span class="terminal-dot"></span>
    <span class="terminal-title">scriber — local multi-harness analytics</span>
  </div>
  <div class="terminal">
<span class="comment"># Instant 7-day executive dashboard</span><br>
<span class="prompt">$</span> scriber<br>
<span class="accent">scriber</span>  <span class="out">21,719 sessions (14 today · 66 this week)  ·  </span><span class="green">$7,763.49</span><span class="out"> this week</span><br>
<br>
<span class="comment"># Canonical repositories with ephemeral worktrees rolled up</span><br>
<span class="prompt">$</span> scriber projects --worktrees --since 30d<br>
<br>
<span class="comment"># Cross-harness canonical tool &amp; stop-reason breakdown + p50 turn latency</span><br>
<span class="prompt">$</span> scriber stats --tools --canonical<br>
<br>
<span class="comment"># Spend by model, provider, or monthly budget pacing</span><br>
<span class="prompt">$</span> scriber cost --by provider --since 30d<br>
<span class="prompt">$</span> scriber cost --budget 250<br>
<br>
<span class="comment"># Full-text search across all 21 harnesses (including deleted/retained transcripts)</span><br>
<span class="prompt">$</span> scriber search "migration" --context 1<br>
<br>
<span class="comment"># Merge another workstation's index or expose native MCP tools</span><br>
<span class="prompt">$</span> scriber sync --merge ~/backups/workstation-index.db<br>
<span class="prompt">$</span> scriber mcp<br>
  </div>
</div>

## Install

```bash
# Prebuilt binary (macOS + Linux)
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh | sh

# Cargo
cargo install scriber-cli

# Arch Linux (AUR)
yay -S scriber-bin   # or `scriber` to build from source

# Nix flake
nix run github:utensils/scriber
```

See the full [installation guide](/guide/installation) for AUR, Nix, devshell, and
shell-completion setup.

## Next steps

- **New here?** Start with [What is scriber?](/guide/) and
  [Quickstart](/guide/quickstart).
- **Explore commands:** Jump to [Commands overview](/commands/) or [MCP server](/commands/mcp).
- **Piping to jq or embedding in Rust?** See
  [JSON output](/guide/json-output) and the
  [Library API](/reference/library).
