---
layout: home

hero:
  name: scriber
  text: Query your AI coding sessions
  tagline:
    A fast Rust CLI that indexes local transcripts from 21 coding-agent harnesses
    — Claude Code, Codex, Antigravity, Cursor, Copilot, Goose, Zed, Pi, OMP,
    Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe, Crush, OpenHands,
    and OpenClaw — into one zstd-compressed SQLite + FTS5 index with git worktree rollups.
  image:
    src: /logo.jpg
    alt: scriber logo
  actions:
    - theme: brand
      text: Get Started →
      link: /guide/
    - theme: alt
      text: Commands
      link: /commands/
    - theme: alt
      text: GitHub
      link: https://github.com/utensils/scriber

features:
  - title: 21 providers, one index
    details:
      Claude Code, Codex, Antigravity, Cursor, Copilot (CLI & VS Code), Goose,
      Zed, Pi, OMP, Gemini CLI, OpenCode, Cline, Roo, Kilo, Droid, Kiro, Vibe,
      Crush, OpenHands, and OpenClaw are all first-class. Narrow anytime with --provider.
  - title: Git-first worktree rollups
    details:
      Linked git worktrees, subdirectories, and deleted ephemeral worktrees
      automatically resolve to their canonical repository. Inspect rollups with
      scriber projects --worktrees.
  - title: Additive & retentive
    details: Archive or delete a session from disk and its indexed metadata and
      zstd-compressed messages stay searchable and exportable forever.
  - title: Streamlined CLI
    details: Bare scriber opens an instant 7-day dashboard. Eight core commands
      (projects, sessions, show, search, cost, stats, export, sync) plus four
      system tools cover every workflow with --json support.
  - title: Millisecond warm queries
    details:
      Zstd-compressed messages, contentless FTS5, bounded parallel wave sync,
      and read-only fast-path opens deliver 13×–360× faster warm queries and ~40% smaller indexes.
  - title: Honest pricing math
    details:
      Claude Fable/Opus/Sonnet/Haiku, OpenAI GPT-6/5/4/o-series, Gemini 4/3/2,
      Grok, DeepSeek, and Mistral tiers plus effort/tier suffix matching. Provider-reported
      costs are trusted verbatim; local and :free models price at $0.
  - title: Full-text & case-sensitive search
    details:
      Contentless FTS5 search across every user and assistant message in all 21
      providers, with --case-sensitive, --context, --role, --tool, --file, and --pr facets.
  - title: Single binary, no daemon
    details:
      Lean 5.3 MB native binary with bundled SQLite and zstd. Runs on Linux and
      macOS via install.sh, Cargo, AUR, or Nix flake.
---

## At a glance

<div class="terminal">
<span class="prompt">$</span> scriber<br>
<br>
<span class="comment"># Canonical projects with worktrees rolled up</span><br>
<span class="prompt">$</span> scriber projects --worktrees --since 30d<br>
<br>
<span class="comment"># Spend by model or provider over the last 30 days</span><br>
<span class="prompt">$</span> scriber cost --by model --since 30d<br>
<span class="prompt">$</span> scriber cost --by provider --since 30d<br>
<br>
<span class="comment"># Monthly budget pacing</span><br>
<span class="prompt">$</span> scriber cost --budget 250<br>
<br>
<span class="comment"># Full-text search across all 21 harnesses</span><br>
<span class="prompt">$</span> scriber search "migration" --context 1<br>
<br>
<span class="comment"># Inspect or export any live or retained session</span><br>
<span class="prompt">$</span> scriber show &lt;session-prefix&gt; --messages<br>
<span class="prompt">$</span> scriber export &lt;session-prefix&gt; --json &gt; session.json<br>
</div>

## Install

```bash
# Prebuilt binary (macOS + Linux)
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh | sh

# With Cargo
cargo install scriber-cli

# Or with Nix flakes
nix run github:utensils/scriber
```

See the full [installation guide](/guide/installation) for AUR, Nix, devshell, and
shell-completion setup.

## Next steps

- **New here?** Start with [What is scriber?](/guide/) and
  [Quickstart](/guide/quickstart).
- **Explore commands:** Jump to [Commands overview](/commands/).
- **Piping to jq or embedding in Rust?** See
  [JSON output](/guide/json-output) and the
  [Library API](/reference/library).
