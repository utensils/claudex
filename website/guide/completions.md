# Shell completions

`scriber completions <shell>` generates a completion script. Source it from
your shell init file or persist to disk, depending on your shell.

Supported shells: **bash**, **zsh**, **fish**, **elvish**, **powershell**.

## zsh

```bash
# Add to ~/.zshrc
source <(scriber completions zsh)
```

The zsh script is a custom completer, not clap's default. It:

- Shows **subcommands** for `scriber <TAB>` and **flags** for
  `scriber --<TAB>` — no mixing.
- Falls back to zsh's native `_files` for file-path flags (`--output`, `-o`,
  `--follow`) so tilde expansion and directory traversal work naturally.

## bash

```bash
# Add to ~/.bashrc
source <(scriber completions bash)
```

## fish

```bash
# Quick test in the current shell
scriber completions fish | source

# Persist across sessions
scriber completions fish > ~/.config/fish/completions/scriber.fish
```

## elvish

```sh
eval (scriber completions elvish | slurp)
```

## PowerShell

```powershell
# Add to $PROFILE
scriber completions powershell | Out-String | Invoke-Expression
```

## What it completes

- Subcommand names at the first position.
- Flag names after `--` (and short flags after `-`).
- `--color` values: `auto`, `always`, `never`.
- File paths for `--output` / `-o` / `--follow` (zsh only — other shells fall
  back to their default behavior).

## Regenerating

The script is generated on the fly every time you call `scriber completions`,
so it always reflects the binary you're running. Re-source after upgrading if
you added new flags.

## Troubleshooting

**zsh shows "no such argument" on unknown subcommands.**
Compinit caches old completion metadata. Try `rm -f ~/.zcompdump*` and restart
the shell.

**bash shows nothing after `scriber `.**
Check that `bash-completion` is installed and sourced — scriber relies on it
as a carrier.

**fish completes flags but not values.**
The fish script uses clap_complete's dynamic mode; make sure you're running
fish 3.4 or newer.
