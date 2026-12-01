{
  description = "";

  inputs = {
    # Pinned nixpkgs (2026-04-14) - locked via flake.lock
    # Includes: fish, starship, atuin, sccache, just, taplo, nixfmt, jq, podman
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    # Rust toolchains (stable + nightly) provided as pre-built derivations
    # rather than `pkgs.rustup`, so the `rust-toolchain.toml` pin is actually
    # honoured (rustup would defer to a network install at first use and the
    # default nix cargo 1.95 would otherwise win on PATH).
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # Opencode with pre-built binaries (auto-updating)
    opencode-flake = {
      url = "github:dan-online/opencode-nix";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
      rust-overlay,
      opencode-flake,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        overlays = [ rust-overlay.overlays.default ];
        pkgs = import nixpkgs {
          inherit system;
          overlays = overlays;
          config.allowUnsupportedSystem = true;
        };
        opencode-pkg = opencode-flake.packages.${system}.opencode;
        isDarwin = pkgs.stdenv.isDarwin;

        # Stable Rust toolchain, pinned via rust-toolchain.toml (1.100.0).
        # `fromRustupToolchainFile` honours the `components` list (rustfmt,
        # clippy, rust-src, rust-analyzer, llvm-tools) so cargo, clippy,
        # rustfmt, rust-analyzer and the llvm-tools needed by cargo-llvm-cov
        # all come from the same pinned toolchain.
        stableToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

        # Nightly toolchain for `just check-minimal-versions`, pinned via
        # rust-toolchain-nightly.toml (nightly-2026-10-29). Exposed as a
        # distinct binary (RUDZIO_NIGHTLY_CARGO) instead of `cargo +nightly`
        # because there is no rustup to resolve the `+` channel selector.
        nightlyToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain-nightly.toml;
      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = [
            # Stable Rust toolchain (1.100.0), pinned via rust-toolchain.toml.
            stableToolchain

            # Task runner
            pkgs.just

            # Formatters
            pkgs.taplo # TOML
            pkgs.nixfmt # Nix

            # Rust build cache
            pkgs.sccache

            # LLVM source-based coverage (`just coverage`); the backing
            # llvm-cov/llvm-profdata binaries come from the `llvm-tools`
            # component of `stableToolchain` (pinned via rust-toolchain.toml),
            # resolved through `rustc --print sysroot` by cargo-llvm-cov.
            pkgs.cargo-llvm-cov

            # Security + policy auditors required by `just ci` aggregate
            # (check-audit + check-deny). cargo's binary lookup goes
            # `cargo <sub>` -> `cargo-<sub>` on PATH; both ship as nix
            # packages so they belong in the devShell rather than
            # `cargo install` at runtime (would be uncached + would
            # need network at every CI run).
            pkgs.cargo-audit
            pkgs.cargo-deny

            # Linter tooling required by the ported recproc linters
            # (`just lint` -> scripts/lint/*.fish).
            pkgs.ast-grep
            pkgs.cargo-machete

            # Shell environment (fish 4.6.0, starship 1.24.2, atuin 18.13.6)
            pkgs.fish
            pkgs.starship
            pkgs.atuin

            # Opencode (pre-built binaries from dan-online/opencode-nix)
            opencode-pkg

            # Additional tools
            pkgs.jq
            pkgs.podman
            pkgs.git

            # Demo GIF generation (`just demo`): asciinema records the
            # terminal session to a .cast; agg (asciinema-agg) renders it
            # to assets/demo.gif. Both are needed only to regenerate the
            # README demo, but live in the devShell so the recipe is
            # runnable out of the box.
            pkgs.asciinema
            pkgs.asciinema-agg
          ];

          shellHook = ''
            # Load machine-local TMPDIR/TMP/TEMP with strict validation
            # (REL020-DEVSHELL-ENV). sccache 0.14.0 cannot write to the
            # nested temp dir `nix develop` injects, so these three MUST
            # point at a writable dir before the sccache wrapper vars below
            # are relied on. The loader exits non-zero (aborting the
            # devshell) on any missing/malformed config — no bypass.
            source ${./nix/load-devshell-env.sh} "$PWD" || exit $?

            export IN_NIX_SHELL=1
            export RUST_BACKTRACE=full

            # Use sccache for cargo builds
            export RUSTC_WRAPPER="${pkgs.sccache}/bin/sccache"
            export SCCACHE_CACHE_DIR="$PWD/.cache/sccache-nix"
            export SCCACHE_DIRECT=true
            export SCCACHE_COMPRESS=true

            # Pinned nightly for `just check-minimal-versions` (REL020-DEPRANGES).
            # The exact date is pinned in rust-toolchain-nightly.toml and
            # `RUDZIO_NIGHTLY_TOOLCHAIN` keeps the human-readable date in
            # lockstep with it. `RUDZIO_NIGHTLY_CARGO` points the recipe at
            # the nightly cargo binary (no rustup `+` selector).
            export RUDZIO_NIGHTLY_TOOLCHAIN="nightly-2026-10-29"
            export RUDZIO_NIGHTLY_CARGO="${nightlyToolchain}/bin/cargo"

            # Stamp the source revision into the cargo-rudzio binary so a
            # build from a git-less source tree (nix store copy, tarball)
            # still reports a real git identity instead of `unknown`. The
            # build script honours these over `git rev-parse`.
            export CARGO_RUDZIO_BUILD_GIT_HEAD="${
              if self ? rev then
                self.rev
              else if self ? dirtyRev then
                self.dirtyRev
              else
                ""
            }"
            export CARGO_RUDZIO_BUILD_GIT_DIRTY="${
              if self ? rev then
                "clean"
              else if self ? dirtyRev then
                "dirty"
              else
                "unknown"
            }"

            # Isolated opencode configuration (use nix-specific config)
            export OPENCODE_CONFIG_DIR="$PWD/.config/opencode"
            export OPENCODE_CONFIG="$PWD/.config/opencode/opencode.nix.json"

            # Isolated fish shell configuration (prevent using global ~/.config/fish)
            export XDG_CONFIG_HOME="$PWD/.config"
            export XDG_CACHE_HOME="$PWD/.cache/fish-nix"
            export XDG_DATA_HOME="$PWD/.local/fish-nix"

            # Isolated starship configuration
            export STARSHIP_CONFIG="$PWD/.config/starship-nix.toml"

            # Isolated atuin configuration
            export ATUIN_CONFIG_DIR="$PWD/.config/atuin-nix"
            export ATUIN_DB_DIR="$PWD/.data/atuin"

            # Podman/Docker socket for host access (macOS only)
            ${
              if isDarwin then
                ''export DOCKER_HOST="unix://$HOME/.local/share/containers/podman/machine/podman.sock"''
              else
                ""
            }

            # Start fish shell as default ONLY for interactive shells.
            # `nix develop --command <CMD>` (CI, `just` recipes, scripts)
            # MUST stay in bash — otherwise `exec fish` replaces the
            # current process and the `<CMD>` never runs, producing a
            # silent phantom-green workflow (exit 0, command swallowed).
            # The `[ -t 0 ] && [ -t 1 ]` TTY guard detects non-interactive
            # invocation (no terminal on stdin/stdout) and skips the fish
            # exec.
            if [ -t 0 ] && [ -t 1 ] && [ "$SHELL" != "${pkgs.fish}/bin/fish" ]
            then
              exec ${pkgs.fish}/bin/fish --login
            fi

            echo "  just build   — cargo build"
            echo "  just test    — cargo test"
            echo "  just check   — fmt + clippy + test"
            echo "  just fmt     — format all (Rust, TOML, Nix)"
          '';
        };
      }
    );
}
