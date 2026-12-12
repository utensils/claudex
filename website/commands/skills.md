# `scriber skills`

Generate or install the `scriber` agent skill so coding-agent harnesses know every command, flag, and JSON output shape out of the box.

## Usage

```bash
scriber skills generate [OPTIONS]
scriber skills install [OPTIONS]
```

## Targets (`--target`)

| Target                         | Project Path                                                                     | Global Path (`--global`)                                     |
| ------------------------------ | -------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| `claude-code`                  | `.claude/skills/scriber/SKILL.md`                                                | `~/.claude/skills/scriber/SKILL.md`                          |
| `agents` (alias `codex`)       | `.agents/skills/scriber/SKILL.md`                                                | `~/.agents/skills/scriber/SKILL.md`                          |
| `antigravity` (alias `gemini`) | `.gemini/skills/scriber/SKILL.md`                                                | `~/.gemini/skills/scriber/SKILL.md`                          |
| `opencode`                     | `.opencode/skills/scriber/SKILL.md`                                              | `~/.config/opencode/skills/scriber/SKILL.md`                 |
| `copilot`                      | `.github/skills/scriber/SKILL.md`                                                | `~/.copilot/skills/scriber/SKILL.md`                         |
| `cursor`                       | `.cursor/skills/scriber/SKILL.md`                                                | `~/.cursor/skills/scriber/SKILL.md`                          |
| `omp`                          | `.omp/agent/skills/scriber/SKILL.md`                                             | `~/.omp/agent/skills/scriber/SKILL.md`                       |
| `pi`                           | `.pi/skills/scriber/SKILL.md`                                                    | `~/.pi/agent/skills/scriber/SKILL.md`                        |
| `openclaw`                     | `skills/scriber/SKILL.md`                                                        | `${OPENCLAW_STATE_DIR:-~/.openclaw}/skills/scriber/SKILL.md` |
| `agents-md`                    | `AGENTS.md` (idempotent block)                                                   | `~/.codex/AGENTS.md`                                         |
| `plugin`                       | `scriber/.claude-plugin/plugin.json` + skill                                     | —                                                            |
| `all` (default)                | Expands to `claude-code`, `agents`, `antigravity`, `pi`, `openclaw`, `agents-md` | Same                                                         |

## Options

- `--target <TARGET[,TARGET...]>` — repeatable or comma-separated (default: `all`)
- `--dir <DIR>` — output root (`generate`, default `./scriber-skills`) or base directory override (`install`)
- `--global` — install to user-level config (`~/...`) instead of the current project
- `--force` — overwrite existing files
- `--json` — emit summary as JSON

## Examples

```bash
scriber skills generate
scriber skills install --global --target agents
scriber skills install --global --target claude-code,antigravity,cursor --force
```
