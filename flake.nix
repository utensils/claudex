{
  description = "scriber — query, search, and analyze AI coding agent sessions";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    devshell = {
      url = "github:numtide/devshell";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        inputs.devshell.flakeModule
        inputs.treefmt-nix.flakeModule
      ];

      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      perSystem =
        {
          system,
          lib,
          ...
        }:
        let
          pkgs = import inputs.nixpkgs {
            localSystem = system;
            overlays = [ inputs.rust-overlay.overlays.default ];
          };

          rustToolchain = pkgs.rust-bin.stable.latest.default.override {
            extensions = [
              "rust-src"
              "rustfmt"
              "clippy"
            ];
          };

          craneLib = (inputs.crane.mkLib pkgs).overrideToolchain rustToolchain;

          src = lib.cleanSourceWith {
            src = craneLib.path ./.;
            filter =
              path: type:
              let
                relPath = lib.removePrefix (toString ./. + "/") (toString path);
              in
              !(
                lib.hasPrefix "website" relPath
                || lib.hasPrefix "assets" relPath
                || lib.hasPrefix "packaging" relPath
                || lib.hasPrefix "target" relPath
              )
              && (
                craneLib.filterCargoSources path type
                || relPath == ".claude"
                || relPath == ".claude/skills"
                || lib.hasPrefix ".claude/skills/" relPath
                || relPath == "crates/scriber/README.md"
                || relPath == "crates/scriber-cli/README.md"
              );
          };

          darwinInputs = lib.optionals pkgs.stdenv.isDarwin [
            pkgs.libiconv
          ];

          # Cargo manifests are the source of truth for package metadata. All
          # crates inherit the product version that release-plz maintains in
          # [workspace.package].
          workspaceToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
          cliCargoToml = builtins.fromTOML (builtins.readFile ./crates/scriber-cli/Cargo.toml);

          scriberMeta = {
            description = cliCargoToml.package.description;
            homepage = workspaceToml.workspace.package.homepage;
            license = lib.licenses.mit;
            mainProgram = "scriber";
            maintainers = [
              {
                name = "James Brink";
                email = "brink.james@gmail.com";
                github = "jamesbrink";
                githubId = 28793;
              }
            ];
            platforms = lib.platforms.unix;
          };

          commonArgs = {
            inherit src;
            pname = "scriber";
            version = workspaceToml.workspace.package.version;
            strictDeps = true;
            buildInputs = darwinInputs;
            meta = scriberMeta;
            cargoExtraArgs = "-p scriber-cli --bin scriber";
          }
          // lib.optionalAttrs pkgs.stdenv.isDarwin {
            # On Darwin the Xcode clang invoked by crane can't find Nix-provided
            # libiconv without an explicit library path. Set both so the rustc
            # link step and bindgen's clang find the library.
            LIBRARY_PATH = "${pkgs.libiconv}/lib";
            NIX_LDFLAGS = "-L${pkgs.libiconv}/lib";
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

          scriber = craneLib.buildPackage (
            commonArgs
            // {
              inherit cargoArtifacts;
              postInstall = ''
                ln -s scriber "$out/bin/claudex"
              '';
            }
          );
        in
        {
          _module.args.pkgs = pkgs;

          packages = {
            inherit scriber;
            claudex = scriber;
            default = scriber;
          };

          apps.default = {
            type = "app";
            program = "${scriber}/bin/scriber";
            meta = scriberMeta;
          };

          devshells.default = {
            motd = ''
              {202}scriber{reset} — query, search, and analyze AI coding agent sessions ({bold}${system}{reset})
              $(type menu &>/dev/null && menu)
            '';

            packages = [
              rustToolchain
              pkgs.rust-analyzer
              pkgs.cargo-llvm-cov
              pkgs.git
              pkgs.gh
              pkgs.jq
              pkgs.sqlite
              # Docs site (VitePress, Tailwind v4, Vue 3) lives in ./website.
              # prettier is a devDependency installed by `bun install`.
              pkgs.bun
            ]
            ++ darwinInputs;

            env = [
              {
                name = "RUST_BACKTRACE";
                value = "1";
              }
            ]
            ++ lib.optionals pkgs.stdenv.isDarwin [
              {
                name = "LIBRARY_PATH";
                value = "${pkgs.libiconv}/lib";
              }
            ];

            commands = [
              {
                category = "build";
                name = "build";
                help = "cargo build -p scriber-cli --bin scriber (debug)";
                command = "cargo build -p scriber-cli --bin scriber \"$@\"";
              }
              {
                category = "build";
                name = "build-release";
                help = "cargo build --release -p scriber-cli --bin scriber";
                command = "cargo build --release -p scriber-cli --bin scriber \"$@\"";
              }
              {
                category = "check";
                name = "check";
                help = "cargo check --workspace --all-targets";
                command = "cargo check --workspace --all-targets \"$@\"";
              }
              {
                category = "check";
                name = "clippy";
                help = "cargo clippy --workspace --all-targets -- -D warnings (matches CI)";
                command = "cargo clippy --workspace --all-targets \"$@\" -- -D warnings";
              }
              {
                category = "check";
                name = "fmt";
                help = "cargo fmt";
                command = "cargo fmt \"$@\"";
              }
              {
                category = "check";
                name = "fmt-check";
                help = "cargo fmt --check (matches CI)";
                command = "cargo fmt --check \"$@\"";
              }
              {
                category = "check";
                name = "run-tests";
                help = "cargo test --workspace (matches CI)";
                command = "cargo test --workspace \"$@\"";
              }
              {
                category = "check";
                name = "ci-local";
                help = "run the same sequence CI runs: fmt-check, check, clippy, test, build";
                command = ''
                  set -euo pipefail
                  cargo fmt --all -- --check
                  cargo check --workspace --all-targets
                  cargo clippy --workspace --all-targets -- -D warnings
                  cargo test --workspace
                  cargo build --release -p scriber-cli --bin scriber
                  scripts/release/check-release-contract.sh
                '';
              }
              {
                category = "check";
                name = "coverage";
                help = "test coverage summary (pass --html for a browsable report)";
                command = ''
                  set -euo pipefail
                  # llvm-cov/llvm-profdata ship with the rustc toolchain but
                  # aren't on PATH; point cargo-llvm-cov at them explicitly.
                  LLVM_COV="$(find /nix/store -maxdepth 3 -name llvm-cov 2>/dev/null | head -1)"
                  LLVM_PROFDATA="$(find /nix/store -maxdepth 3 -name llvm-profdata 2>/dev/null | head -1)"
                  export LLVM_COV LLVM_PROFDATA
                  if [ "''${1:-}" = "--html" ]; then
                    cargo llvm-cov --workspace --html --output-dir target/coverage
                    echo "Report: target/coverage/html/index.html"
                  else
                    cargo llvm-cov --workspace --summary-only
                  fi
                '';
              }
              {
                category = "run";
                name = "scriber";
                help = "run scriber";
                command = "cargo run -p scriber-cli --bin scriber -- \"$@\"";
              }
              {
                category = "docs";
                name = "docs-dev";
                help = "start the VitePress dev server for the docs site";
                command = "cd website && bun install && bun run dev \"$@\"";
              }
              {
                category = "docs";
                name = "docs-build";
                help = "build the documentation site (static output in website/.vitepress/dist)";
                command = "cd website && bun install && bun run build";
              }
              {
                category = "docs";
                name = "docs-preview";
                help = "preview the built documentation site";
                command = "cd website && bun run preview \"$@\"";
              }
              {
                category = "docs";
                name = "docs-fmt";
                help = "format documentation with prettier";
                command = "cd website && bun run fmt";
              }
              {
                category = "docs";
                name = "docs-fmt-check";
                help = "check documentation formatting (matches CI)";
                command = "cd website && bun run fmt:check";
              }
            ];
          };

          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt = {
              enable = true;
              edition = "2024";
            };
          };
        };
    };
}
