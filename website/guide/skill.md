# Agent Skill

scriber ships an [agent skill](https://docs.anthropic.com/en/docs/claude-code/skills) that lets
Claude Code, OpenAI Codex, Pi, and OpenClaw run scriber commands on your behalf without
extra setup. Generate and install it with [`scriber skills`](/commands/skills).

## What is a skill?

A Claude Code skill is a `SKILL.md` file that teaches Claude how to use a tool. When the skill is
loaded, Claude knows every subcommand, flag, and JSON output shape for scriber. It can answer
questions like "which project cost the most this week?" or "find sessions where I worked on the auth
middleware" by running the right `scriber` command and interpreting the result.

## Installing the skill

The easiest way is the built-in [`skills`](/commands/skills) command, which
generates the skill from the live CLI (so it never drifts) and writes it into
the right place for your harness — Claude Code, OpenAI Codex, Pi, or OpenClaw.

```bash
scriber skills install --global --target claude-code
scriber skills install --global --target agents       # Codex, Antigravity, OpenCode shared standard
scriber skills install --global --target antigravity  # ~/.gemini/skills/scriber
scriber skills install --target claude-code,agents,antigravity,cursor,pi,openclaw
```

Run `scriber skills generate` first if you want to review the files before they
go live — it writes a copy to `./scriber-skills/`. See the
[`skills` command](/commands/skills) for every target and flag.

Upgrading from `claudex`? `scriber skills install` automatically removes legacy
`claudex` skill directories (and replaces any `<!-- claudex:start -->` block in
`AGENTS.md`) for the target harnesses you install so agents never load both
skills side by side.

### Manual install

If you'd rather not run scriber, fetch the committed skill directly:

```bash
mkdir -p ~/.claude/skills/scriber
curl -sL https://raw.githubusercontent.com/utensils/scriber/main/.claude/skills/scriber/SKILL.md \
  -o ~/.claude/skills/scriber/SKILL.md
```

Use `.claude/skills/scriber/` (no `~`) instead for a project-local skill.

## Using the skill

Once installed, you can invoke it directly:

```
/scriber projects --worktrees
/scriber search "schema migration"
/scriber cost --by model --project myrepo
```

Or just ask Claude naturally — it will invoke the skill automatically when your question is about
session history, costs, or tool usage:

> "How much have I spent on the utensils project this week?"
> "Find all sessions where I worked on the auth middleware."
> "What are my most-used tools across all projects?"

## For agents (openclaw and others)

The skill is designed so autonomous agents can extract structured data reliably. Every subcommand
that produces output supports `--json`, and the skill documents the exact JSON shape for each
command. Agents should:

1. Run `scriber <subcommand> --json` to get machine-readable output.
2. Pipe to `jq` (or parse in-process) for the specific field they need.
3. Never rely on the human-readable table output — column widths and formatting are
   terminal-dependent.

Example agent pattern — find the most expensive project:

```bash
scriber cost --json | jq 'max_by(.cost_usd) | {project, cost_usd}'
```

## Keeping the skill up to date

Pull the latest version any time scriber ships new subcommands or flag changes:

```bash
curl -sL https://raw.githubusercontent.com/utensils/scriber/main/.claude/skills/scriber/SKILL.md \
  -o ~/.claude/skills/scriber/SKILL.md
```

The skill file itself contains a self-update reminder at the bottom with this same command.

## Skill source

The canonical skill lives at
[`.claude/skills/scriber/SKILL.md`](https://github.com/utensils/scriber/blob/main/.claude/skills/scriber/SKILL.md)
in the repository.
