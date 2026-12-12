# skills

Generate or install the scriber [agent skill](/guide/skill) for Claude Code,
OpenAI Codex, Pi, or OpenClaw — a `SKILL.md` that teaches an agent how to drive scriber on
your behalf.

```bash
scriber skills generate            # write a review copy to ./scriber-skills
scriber skills install             # write into live config (project)
scriber skills install --global    # write into your user-level config (~/)
```

The skill body is generated from the live CLI, so it never drifts from the real
command set and flags.

## Subcommands

| Command                   | Effect                                                                      |
| ------------------------- | --------------------------------------------------------------------------- |
| `scriber skills generate` | Write skill files into a directory for review (default `./scriber-skills`). |
| `scriber skills install`  | Write skill files into live harness configuration locations.                |

## Options

Both subcommands accept the same flags:

| Flag           | Description                                                                    |
| -------------- | ------------------------------------------------------------------------------ |
| `--target <t>` | Which harness(es) to write for (repeatable or comma-separated). Default `all`. |
| `--dir <path>` | Output root (`generate`) or base directory override (`install`).               |
| `--global`     | Install into your user-level config (`~/`) instead of the current project.     |
| `--force`      | Overwrite existing files.                                                      |
| `--json`       | Emit the summary as JSON (`{ "mode", "written", "hint" }`).                    |

## Targets

| Target        | Writes                                                                                                     |
| ------------- | ---------------------------------------------------------------------------------------------------------- |
| `claude-code` | `.claude/skills/scriber/SKILL.md` (with `allowed-tools` + `argument-hint`)                                 |
| `codex`       | `.agents/skills/scriber/SKILL.md` (minimal Agent Skills subset)                                            |
| `pi`          | `.pi/skills/scriber/SKILL.md`                                                                              |
| `openclaw`    | `skills/scriber/SKILL.md`, or `${OPENCLAW_STATE_DIR:-~/.openclaw}/skills/scriber/SKILL.md` with `--global` |
| `agents-md`   | An idempotent block spliced into `AGENTS.md` (project root, or `~/.codex/AGENTS.md` with `--global`)       |
| `plugin`      | `.claude-plugin/plugin.json` + skill, as a distributable Claude Code plugin                                |
| `all`         | Expands to `claude-code` + `codex` + `pi` + `openclaw` + `agents-md`                                       |

## Examples

```bash
# Install the skill for Claude Code and Codex in this project
scriber skills install --target claude-code,codex

# Install globally for Pi
scriber skills install --target pi --global

# Install globally for OpenClaw
scriber skills install --target openclaw --global

# Generate a plugin bundle for distribution
scriber skills generate --target plugin --dir ./dist
```

`generate` writes a review copy and prints how to activate it; `install` writes
straight into the live locations. Re-running `install` refuses to overwrite an
existing file unless you pass `--force` — except the `AGENTS.md` block, which is
spliced in place idempotently (re-running never duplicates it).

::: tip Keep the committed skill in sync
The skill checked into the scriber repo at `.claude/skills/scriber/SKILL.md` is
itself generated. Maintainers regenerate it with
`scriber skills generate --target claude-code --dir . --force`; a test fails if
it drifts.
:::

See the [Claude Code Skill guide](/guide/skill) for how skills are loaded and
used.
