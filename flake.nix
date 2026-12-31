# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
{
  description = "calibre-files development and CI environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    {
      nixpkgs,
      rust-overlay,
      crane,
      ...
    }:
    let
      system = "x86_64-linux";
      overlays = [ rust-overlay.overlays.default ];
      pkgs = import nixpkgs { inherit system overlays; };
      pkgsCross = import nixpkgs {
        inherit system overlays;
        crossSystem.config = "x86_64-w64-mingw32";
      };
      rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      rustProxies = pkgs.callPackage ./nix/toolchain-proxy.nix {
        root = ./.;
        dirs = [
          "."
          "nightly"
        ];
      };
      calibreTables = pkgs.callPackage ./nix/calibre-tables.nix {
        script = ./nix/calibre-tables.py;
      };
      crate =
        craneLib: args:
        let
          common = {
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                (craneLib.fileset.commonCargoSources ./.)
                ./crates/calibre-files-naming/parity/fixtures
                ./oracle/fixtures
              ];
            };
            strictDeps = true;
            CALIBRE_FILES_TABLES = "${calibreTables}";
            inherit (craneLib.crateNameFromCargoToml { cargoToml = ./crates/calibre-files/Cargo.toml; }) pname;
          }
          // args;
        in
        craneLib.buildPackage (common // { cargoArtifacts = craneLib.buildDepsOnly common; });
      linuxCredentialStore = {
        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = [ pkgs.dbus ];
      };
      native = (crane.mkLib pkgs).overrideToolchain (_: rust);
      mingw = (crane.mkLib pkgsCross).overrideToolchain (_: rust);
      onWindows = {
        CARGO_BUILD_TARGET = "x86_64-pc-windows-gnu";
      };
      shipped = {
        cargoExtraArgs = "--locked --package calibre-files";
      };
      testSupport = {
        pname = "calibre-files-test-support";
        cargoExtraArgs = "--locked --package calibre-files-test-support";
        doCheck = false;
      };
      default = crate native (shipped // linuxCredentialStore);
      windows = (crate mingw (shipped // onWindows)).overrideAttrs {
        postInstall = "$OBJDUMP -p $out/bin/calibre-files-send-to.exe | grep 'Windows GUI'";
      };
      test-support = crate native testSupport;
      test-support-windows = crate mingw (testSupport // onWindows);
      python = pkgs.python315;
      oracle = pkgs.callPackage ./nix/oracle.nix { inherit python; };
      devShell = pkgs.mkShell {
        packages = [
          rustProxies
          python
          pkgs.uv
          pkgs.git
          pkgs.nixfmt-tree
          pkgs.cargo-deny
          pkgs.reuse
          pkgs.cargo-fuzz
          pkgs.pkg-config
          pkgs.dbus
        ];
        CALIBRE_FILES_DEV_SHELL = "1";
        CALIBRE_FILES_TABLES = "${calibreTables}";
        CARGO_BUILD_JOBS = "8";
        UV_PYTHON = pkgs.lib.getExe python;
        UV_PYTHON_DOWNLOADS = "never";
        shellHook = ''
          root=$(git rev-parse --show-toplevel)
          [[ -f $root/crates/calibre-files/Cargo.toml ]] || { echo "calibre-files: enter nix develop from inside the calibre-files checkout" >&2; exit 1; }
          export CARGO_HOME=$root/target/cargo-home
          uv sync --locked --quiet || { echo "calibre-files: uv sync --locked failed" >&2; exit 1; }
          export PATH=$root/.venv/bin:$PATH
        '';
      };
    in
    {
      devShells.${system} = {
        default = devShell;
        oracle = oracle.shell;
        oracle-calibre-files = oracle.shell.overrideAttrs {
          ORACLE_CALIBRE_FILES = "${test-support}";
          ORACLE_CALIBRE_FILES_CLI = "${default}";
        };
      };

      checks.${system} = {
        inherit default;
      }
      // rustProxies.passthru.tests;

      packages.${system} = {
        inherit
          default
          windows
          test-support
          test-support-windows
          ;
        inherit (pkgs) calibre;
        inherit (oracle) koreader-stable koreader-master-plugin;
        calibre-tables = calibreTables;
        nixcache-prepare = pkgs.callPackage ./nix/nixcache.nix { };
        nixcache-roots = pkgs.linkFarm "nixcache-roots" {
          dev-shell = devShell.inputDerivation;
          oracle-shell = oracle.shell.inputDerivation;
          calibre-tables = calibreTables;
          inherit
            default
            windows
            test-support
            test-support-windows
            ;
          default-deps = default.cargoArtifacts;
          windows-deps = windows.cargoArtifacts;
          test-support-deps = test-support.cargoArtifacts;
          test-support-windows-deps = test-support-windows.cargoArtifacts;
        };
      };
    };
}
