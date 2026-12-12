# `update`

Self-update scriber in place — or print the right upgrade command for your
package manager when in-place replacement would clobber a read-only store.

## Usage

```bash
scriber update [--check] [--force] [--version <tag>]
```

## Flags

| Flag              | Description                                                                             |
| ----------------- | --------------------------------------------------------------------------------------- |
| `--check`         | Only report whether an update is available. Does not touch disk or require write perms. |
| `--force`         | Reinstall or downgrade even when the target version matches the current one.            |
| `--version <tag>` | Install a specific tag (e.g. `v0.2.0`) instead of the latest release.                   |

## What it does per install source

`scriber update` starts by resolving its own executable path
(`std::env::current_exe()` → canonical) and classifying the install:

| Install source | Detected by                              | Behaviour                                                             |
| -------------- | ---------------------------------------- | --------------------------------------------------------------------- |
| `install.sh`   | anything not matching below              | Downloads the release tarball, verifies SHA-256, swaps the binary.    |
| Nix            | path contains `/nix/store/`              | Prints `nix profile upgrade scriber` / `nix flake update` and exits.  |
| cargo          | path contains `/.cargo/bin/`             | Prints `cargo install scriber-cli --version X.Y.Z --force` and exits. |
| Homebrew       | path contains `/Cellar/` or `/homebrew/` | Prints `brew upgrade scriber` and exits.                              |

The non-managed branches exit with a non-zero status so shell wrappers can
tell the difference between "did the upgrade" and "you need to run a different
command".

## How the latest tag is resolved

`scriber update` follows the redirect on
`https://github.com/utensils/scriber/releases/latest` and reads the final URL
(`…/releases/tag/vX.Y.Z`). **No call is made to `api.github.com`**, so the
command is never rate-limited for unauthenticated users — the same approach
`install.sh` takes.

## Examples

```bash
# Check without touching the binary
scriber update --check

# Install the latest release
scriber update

# Pin to a specific tag
scriber update --version v0.2.0

# Force a reinstall of the current version (e.g. recover from a corrupt binary)
scriber update --force
```

## How the swap works

When updating in place scriber:

1. Detects the correct asset for the current target triple
   (`scriber-<triple>.tar.gz`).
2. Downloads the tarball and `SHA256SUMS` for the target tag.
3. Verifies the tarball's SHA-256 against `SHA256SUMS`.
4. Extracts the `scriber` binary from the archive.
5. Writes to a sibling temp file (`.scriber-update-<pid>`), renames the
   current binary to `.old`, then renames the temp file into place. On
   failure the original is restored.
6. On macOS, clears `com.apple.quarantine` on the new binary.

All operations require write access to the directory containing the
binary; if the probe fails, the command exits early with a message about
re-running with `sudo` or reinstalling under `SCRIBER_INSTALL_DIR`.

## Requirements

- `curl` on `PATH` — used for all network I/O.

## Notes

- **No `--json` output.** This is an action with side effects, not a report.
- **Checksum is mandatory.** `scriber update` always verifies SHA-256 before
  swapping the binary. There is no opt-out flag.
- **Schema unchanged.** This command doesn't touch `~/.scriber/index.db`; the
  next read command will sync the index against the upgraded binary on its
  normal cadence.
