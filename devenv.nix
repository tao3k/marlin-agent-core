# SPDX-FileCopyrightText: 2026 tao3k team and Contributors
#
# SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

{
  pkgs,
  lib,
  config,
  inputs,
  ...
}:

let
  bazelDevTestPath = pkgs.lib.makeBinPath [
    pkgs.bash
    pkgs.coreutils
    pkgs.diffutils
    pkgs.findutils
    pkgs.gawk
    pkgs.gnugrep
    pkgs.gnused
    pkgs.lean4
  ];
  bazelNixRc = pkgs.writeTextFile {
    name = "marlin-agent-core-bazelrc";
    destination = "/share/marlin-agent-core/bazelrc";
    text = ''
      build --@rules_rust//rust/settings:extra_exec_rustc_flag=-Lnative=${pkgs.libiconv}/lib
      build --@rules_rust//rust/settings:extra_rustc_flag=-Lnative=${pkgs.libiconv}/lib
      ${lib.optionalString pkgs.stdenv.isDarwin "build --macos_minimum_os=10.12"}
      test:dev --test_env=PATH=${bazelDevTestPath}
    '';
  };
in
{
  # https://devenv.sh/basics/
  env.GREET = "devenv";
  env.USE_BAZEL_VERSION = "9.2.0";

  # https://devenv.sh/packages/
  tasks."bazel:deps-prepare" = {
    description = "Network-enabled refresh of the pinned Bazel dependency vendor tree";
    cwd = config.devenv.root;
    exec = ''
      export CARGO_HOME="$PWD/.data/cargo-home"
      mkdir -p "$CARGO_HOME"
      bazelisk mod deps \
        --config=deps_prepare \
        --repo_env=CARGO_BAZEL_REPIN=1 \
        --repo_env=CARGO_BAZEL_REPIN_ONLY=marlin_crates
      bazelisk vendor \
        --config=deps_prepare \
        --vendor_dir=bazel/vendor \
        --lockfile_mode=error
    '';
  };

  tasks."bazel:offline-test" = {
    description = "Run the full Bazel suite with fail-closed offline dependency policy";
    cwd = config.devenv.root;
    exec = "bazelisk test --config=dev //...";
  };

  packages = [
    bazelNixRc
    pkgs.bazelisk
    pkgs.buildifier
    pkgs.libiconv
    pkgs.libffi
    pkgs.lean4
    pkgs.openssl
    pkgs.pkg-config
    pkgs.protobuf
    pkgs.sqlite
    pkgs.zlib
    pkgs.just
    pkgs.asciinema
  ];

  languages.rust = {
    enable = true;
    channel = "stable";
    # Ensure rust can link python library
    components = [
      "rustc"
      "cargo"
      "clippy"
      "rustfmt"
    ];
  };

  # https://devenv.sh/languages/
  # languages.rust.enable = true;

  # https://devenv.sh/processes/
  # processes.dev.exec = "${lib.getExe pkgs.watchexec} -n -- ls -la";

  # https://devenv.sh/services/
  # services.postgres.enable = true;
  dotenv.enable = true;
  # https://devenv.sh/scripts/
  scripts.hello.exec = ''
    echo hello from $GREET
  '';

  # https://devenv.sh/basics/
  enterShell = "";

  # https://devenv.sh/tasks/
  # tasks = {
  #   "myproj:setup".exec = "mytool build";
  #   "devenv:enterShell".after = [ "myproj:setup" ];
  # };

  # https://devenv.sh/tests/
  enterTest = "";

  # https://devenv.sh/git-hooks/
  git-hooks.hooks = {
    shellcheck.enable = true;
    nixfmt.enable = true;
    agent-defense-g2 = {
      enable = true;
      name = "agent-defense-g2";
      description = "Audit staged production Rust and Scheme files against G2 AI anti-defensive-programming rules (Scheme-first via aitia)";
      entry = toString (
        pkgs.writeShellScript "marlin-agent-core-agent-defense-g2" ''
          set -euo pipefail
          AITIA_CLI="''${AITIA_BIN:-$HOME/.local/bin/aitia}"
          if [ -x "$AITIA_CLI" ]; then
            exec env -u GERBIL_LOADPATH -u GERBIL_PATH -u GERBIL_HOME \
              "$AITIA_CLI" sidecar audit-diff --repo . --staged --format agent-feedback
          fi
          CLI="''${DE_AGENT_DEFENSE_AUDIT_CLI:-$HOME/ghq/github.com/hardenedlinux/deterministic-engineering-qnt/packages/agent-defense-audit/src/agent-defense-audit.ts}"
          if [ ! -f "$CLI" ]; then
            echo "SKIP agent-defense-g2: neither native aitia ($AITIA_CLI) nor fallback shim ($CLI) found" >&2
            exit 0
          fi
          if ! command -v bun >/dev/null 2>&1; then
            echo "SKIP agent-defense-g2: native aitia absent and bun not found on PATH" >&2
            exit 0
          fi
          exec bun "$CLI" "$@"
        ''
      );
      files = "\\.(rs|ss)$";
      excludes = [ "(^tests/|/tests/|/t/|_test\\.rs$|-test\\.ss$|^target/|/target/)" ];
      pass_filenames = true;
    };
    agent-stability-adv-l4 = {
      enable = true;
      name = "agent-stability-adv-l4";
      description = "Audit staged production Rust files against SM2-SM36 stability and ADV-L4 confinement rules";
      entry = toString (
        pkgs.writeShellScript "marlin-agent-core-agent-stability-adv-l4" ''
          set -euo pipefail
          CLI="''${DE_AGENT_STABILITY_AUDIT_CLI:-$HOME/ghq/github.com/hardenedlinux/deterministic-engineering-qnt/languages-engineering/ts/stability/aging-contrast/agent-stability-audit.ts}"
          if [ ! -f "$CLI" ]; then
            echo "SKIP agent-stability-adv-l4: CLI not found at $CLI (set DE_AGENT_STABILITY_AUDIT_CLI)" >&2
            exit 0
          fi
          if ! command -v bun >/dev/null 2>&1; then
            echo "SKIP agent-stability-adv-l4: bun not found on PATH" >&2
            exit 0
          fi
          exec bun "$CLI" --files "$@"
        ''
      );
      files = "\\.rs$";
      excludes = [ "(^tests/|/tests/|/t/|_test\\.rs$|^target/|/target/)" ];
      pass_filenames = true;
    };
  };
  # See full reference at https://devenv.sh/reference/options/
}
