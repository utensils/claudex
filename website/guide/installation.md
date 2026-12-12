# Installation

scriber is a single Rust binary. It runs on Linux and macOS, x86_64 and
aarch64. It needs no system dependencies at runtime — rusqlite is bundled.

Four supported install paths:

1. **One-line script** — prebuilt tarball from GitHub Releases (fastest).
2. **Cargo** — install the published `scriber-cli` package from crates.io.
3. **AUR** — three Arch Linux packages: `scriber-bin`, `scriber`, `scriber-git`.
4. **Nix flake** — reproducible build via crane, with an app and a devshell.

Minimum supported Rust version (for source builds): **1.95**.

## Install script

The quickest path. Downloads a prebuilt, stripped tarball from the latest
release, verifies its SHA256, and drops `scriber` in `~/.local/bin`.

```bash
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh | sh
```

### Pinning a version

```bash
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh \
  | SCRIBER_VERSION=v0.5.2 sh
```

### Changing the install directory

```bash
curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh \
  | SCRIBER_INSTALL_DIR=/usr/local/bin sh
```

### What the script does

- Detects `uname -s` / `uname -m` and picks the matching asset:
  - `scriber-aarch64-apple-darwin.tar.gz`
  - `scriber-x86_64-apple-darwin.tar.gz`
  - `scriber-x86_64-unknown-linux-gnu.tar.gz`
  - `scriber-aarch64-unknown-linux-gnu.tar.gz`
- Downloads `SHA256SUMS` from the same release and verifies the tarball.
- Extracts, installs `scriber` mode `0755` into `$SCRIBER_INSTALL_DIR`
  (default `~/.local/bin`).
- On macOS, clears the quarantine attribute so the binary can run.
- Warns if the install directory isn't on `$PATH`.

### Manual download

If you prefer to eyeball the release page and run the steps yourself:

```bash
# Pick the tarball for your platform
curl -LO https://github.com/utensils/scriber/releases/latest/download/scriber-aarch64-apple-darwin.tar.gz
curl -LO https://github.com/utensils/scriber/releases/latest/download/SHA256SUMS

# Verify
shasum -a 256 -c SHA256SUMS --ignore-missing   # macOS
sha256sum  -c SHA256SUMS --ignore-missing      # Linux

# Extract + install
tar xzf scriber-aarch64-apple-darwin.tar.gz
install -m 755 scriber ~/.local/bin/scriber
```

## Cargo

Install from crates.io:

```bash
cargo install scriber-cli
```

Pin to a specific version:

```bash
cargo install scriber-cli --version 0.9.1
```

The binary lands in `~/.cargo/bin/scriber`. Make sure that directory is on
your `PATH`.

## AUR (Arch Linux)

scriber ships three AUR packages, all maintained in-tree under
[`packaging/aur/`](https://github.com/utensils/scriber/tree/main/packaging/aur)
and auto-published to the AUR on every tagged release:

| Package       | Source                                | Audience                                 |
| ------------- | ------------------------------------- | ---------------------------------------- |
| `scriber-bin` | Repackages the upstream Linux tarball | Most users — fastest install, no compile |
| `scriber`     | Builds from the release tarball       | Users who want a local source build      |
| `scriber-git` | Builds from `main` HEAD               | Bleeding-edge users tracking `main`      |

Install via any AUR helper:

```bash
paru -S scriber-bin      # prebuilt binary (fastest)
paru -S scriber          # build from source
paru -S scriber-git      # track main HEAD
```

Or with `yay`, `pikaur`, etc. — same package names. Manual install
via `makepkg`:

```bash
git clone https://aur.archlinux.org/scriber-bin.git
cd scriber-bin && makepkg -si
```

The PKGBUILDs install shell completions for bash, zsh, and fish into
the canonical Arch dirs (`/usr/share/{bash-completion/completions,zsh/site-functions,fish/vendor_completions.d}/`),
so completions work out of the box without any per-user setup.

## Nix flake

The repo ships a flake with a reproducible build (crane) and a devshell.
Flakes must be enabled (`experimental-features = nix-command flakes`).

```bash
# Run without installing
nix run github:utensils/scriber -- summary

# Pin to a release tag
nix run github:utensils/scriber/v0.5.2 -- summary

# Install into the user profile
nix profile install github:utensils/scriber

# Build the binary into ./result (then ./result/bin/scriber)
nix build github:utensils/scriber

# Enter a dev shell for development (auto-activates via direnv + use_flake)
nix develop github:utensils/scriber
```

### As a NixOS / nix-darwin module input

In your system flake:

```nix
{
  inputs.scriber.url = "github:utensils/scriber";
  # Optional: dedupe nixpkgs
  inputs.scriber.inputs.nixpkgs.follows = "nixpkgs";

  outputs = { self, nixpkgs, scriber, ... }: {
    # home-manager / NixOS / nix-darwin — reference the package:
    environment.systemPackages = [ scriber.packages.${system}.default ];
  };
}
```

The package's `meta` is populated from the workspace and CLI Cargo manifests
(description, homepage, license, maintainer, `mainProgram = "scriber"`), so
`lib.getExe` works out of the box.

## From a local clone

```bash
git clone https://github.com/utensils/scriber
cd scriber

# Inside the Nix devshell (preferred)
nix develop
ci-local            # fmt-check → check → clippy → test → build

# Or straight cargo
cargo build --release -p scriber-cli --bin scriber
./target/release/scriber --help
```

The devshell exposes convenience commands (`build`, `build-release`, `check`,
`clippy`, `fmt`, `fmt-check`, `run-tests`, `ci-local`, `coverage`, `scriber`,
plus `docs-dev`, `docs-build`, `docs-preview`, `docs-fmt`, `docs-fmt-check`).
See the project
[CLAUDE.md](https://github.com/utensils/scriber/blob/main/CLAUDE.md) for the
full table.

## Verify the install

```bash
scriber --version
scriber --help
scriber summary        # first run will index ~/.claude/projects/
```

If `~/.claude/projects/` is empty (you've never run Claude Code), you'll see
an empty summary — that's expected.

## Shell completions

Completions are generated on demand by the `completions` subcommand. See the
[Shell completions](/guide/completions) guide for setup in zsh, bash, fish,
elvish, and PowerShell.

## Upgrading

The easiest path for any install source is to let scriber tell you:

```bash
scriber update --check      # report availability without writing anything
scriber update              # install-script: swap binary in place
                            # everything else: print the right upgrade command
```

`scriber update` classifies its own install path and only replaces the
binary when it was installed by `install.sh` (or copied into any writable
directory). For package-manager installs it exits with the right upgrade
recipe and non-zero status, so it's safe in automation.

See the [`update` command page](/commands/update) for flags
(`--check`, `--force`, `--version <tag>`) and the full story on how the
SHA-256 verification and atomic swap work.

By install source:

- **Install script:** `scriber update` — or rerun the one-liner, which also
  fetches the latest tarball and replaces the binary.
- **Cargo:** `cargo install scriber-cli --version X.Y.Z --force`.
- **AUR:** `paru -Syu scriber-bin` (or any AUR helper) — `scriber update` exits cleanly on AUR installs and points at pacman.
- **Nix profile:** `nix profile upgrade '.*scriber.*'` (or remove + reinstall).
- **Nix flake input:** `nix flake update scriber` in your system flake.
- **Homebrew:** `brew upgrade scriber`.

The index at `~/.scriber/index.db` carries a `schema_version` — newer
binaries rebuild the index automatically on first run if the schema bumped.

## Uninstall

scriber writes only to `~/.scriber/` (the index and, if you use watch,
`~/.scriber/debug/`). To wipe it:

```bash
# Drop the index and debug logs
rm -rf ~/.scriber

# Remove the binary
rm ~/.local/bin/scriber       # install script
rm ~/.cargo/bin/scriber       # cargo
sudo pacman -R scriber-bin    # AUR (or scriber / scriber-git)
nix profile remove scriber    # nix profile
```

Nothing lives in `~/.claude/` that scriber owns — it only reads from there.
