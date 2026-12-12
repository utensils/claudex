# `scriber show`

Inspect a single coding session in full detail: provider, canonical project, model breakdown, token counts, cost, tools, modified files, linked PRs, turn timing percentiles, subagents, and optionally full conversation messages.

## Usage

```bash
scriber show <SELECTOR> [OPTIONS]
```

## Options

- `<SELECTOR>` — session ID prefix or project substring
- `-p, --project <SUBSTR>` — disambiguate candidate sessions by project
- `--provider <PROVIDER>` — restrict candidate sessions to a specific provider
- `--messages` — include full conversation messages from the compressed index
- `--json` — emit structured JSON object
- `--no-index` — scan Claude Code transcripts directly

## Examples

```bash
scriber show abc12345
scriber show abc12345 --messages
scriber show scriber --provider antigravity --json
```
