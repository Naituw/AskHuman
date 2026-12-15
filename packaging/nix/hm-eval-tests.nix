{
  self,
  nixpkgs,
  pkgs,
  lib ? pkgs.lib,
}:

let
  hostSystem = pkgs.stdenv.hostPlatform.system;
  pkgsFor = system: if system == hostSystem then pkgs else nixpkgs.legacyPackages.${system};

  hmModule = import ./hm-module.nix { inherit self; };

  # Minimal Home Manager stub options so evaluation runs purely against nixpkgs.
  hmStubModule =
    { lib, ... }:
    {
      options = {
        home.packages = lib.mkOption {
          type = lib.types.listOf lib.types.package;
          default = [ ];
        };

        home.file = lib.mkOption {
          type = lib.types.attrsOf (
            lib.types.submodule {
              options.source = lib.mkOption {
                type = lib.types.path;
              };
            }
          );
          default = { };
        };

        home.activation = lib.mkOption {
          type = lib.types.attrsOf (
            lib.types.submodule {
              options = {
                after = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                };
                before = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                };
                data = lib.mkOption {
                  type = lib.types.str;
                  default = "";
                };
              };
            }
          );
          default = { };
        };

        systemd.user.services = lib.mkOption {
          type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
          default = { };
        };

        launchd.agents = lib.mkOption {
          type = lib.types.attrsOf (
            lib.types.submodule {
              options = {
                enable = lib.mkEnableOption "launchd agent";
                config = lib.mkOption {
                  type = lib.types.attrsOf lib.types.anything;
                  default = { };
                };
              };
            }
          );
          default = { };
        };
      };
    };

  evalHm =
    system: extraModule:
    let
      targetPkgs = pkgsFor system;
    in
    (targetPkgs.lib.evalModules {
      modules = [
        { _module.args.pkgs = targetPkgs; }
        hmStubModule
        hmModule
        extraModule
      ];
    }).config;

  mkDummyPkg = system: (pkgsFor system).writeShellScriptBin "AskHuman" "exit 0";

  linuxDummyPkg = mkDummyPkg "x86_64-linux";
  darwinDummyPkg = mkDummyPkg "aarch64-darwin";

  # Scenario 1: minimal enable = true, default package resolution, and enable = false guard.
  minimalLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
    };
  };

  minimalDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
    };
  };

  disabledLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = false;
      package = linuxDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Disabled";
      };
      settings = {
        general.theme = "dark";
      };
      daemon.enable = true;
    };
  };

  disabledDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = false;
      package = darwinDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Disabled";
      };
      settings = {
        general.theme = "dark";
      };
      daemon.enable = true;
    };
  };

  defaultPkgLinux = evalHm "x86_64-linux" {
    programs.askhuman.enable = true;
  };

  defaultPkgDarwin = evalHm "aarch64-darwin" {
    programs.askhuman.enable = true;
  };

  # Scenario 2: extraEnv + environmentFile + waylandWorkaround.
  linuxEnvCfg = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Nix Loop";
      };
      environmentFile = "/run/secrets/askhuman-env";
      waylandWorkaround = true;
    };
  };

  linuxWaylandOnlyCfg = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      waylandWorkaround = true;
    };
  };

  linuxPathEnvFileCfg = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      environmentFile = /run/secrets/askhuman-path-literal;
    };
  };

  darwinWaylandOnlyCfg = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      waylandWorkaround = true;
    };
  };

  # Scenario 3: settings + settingsMode = "immutable" on both platforms.
  nixSettings = {
    general = {
      theme = "dark";
    };
    nixManaged = true;
  };

  immutableLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      settings = nixSettings;
      settingsMode = "immutable";
    };
  };

  immutableDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      settings = nixSettings;
      settingsMode = "immutable";
    };
  };

  # Scenario 4: settings + settingsMode = "mutable-merge" (default) on both platforms.
  mutableLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      settings = nixSettings;
    };
  };

  mutableDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      settings = nixSettings;
    };
  };

  # Scenario 5: daemon.enable = true on x86_64-linux.
  linuxDaemonCfg = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      daemon = {
        enable = true;
        extraArgs = [ "--verbose" ];
      };
    };
  };

  # Scenario 6: daemon.enable = true on aarch64-darwin.
  darwinDaemonCfg = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      daemon = {
        enable = true;
        extraArgs = [ "--verbose" ];
      };
    };
  };

  # Native host configurations for runtime verification inside pkgs.runCommand.
  stubAskHuman = pkgs.writeShellScriptBin "AskHuman" ''
    printf 'ASKHUMAN_ENV_SOURCE_NAME=%s\n' "''${ASKHUMAN_ENV_SOURCE_NAME:-}"
    printf 'WEBKIT_DISABLE_DMABUF_RENDERER=%s\n' "''${WEBKIT_DISABLE_DMABUF_RENDERER:-}"
    printf 'ASKHUMAN_SECRET_TOKEN=%s\n' "''${ASKHUMAN_SECRET_TOKEN:-}"
    printf 'ARGS=%s\n' "$*"
  '';

  hostMissingEnvFileCfg = evalHm hostSystem {
    programs.askhuman = {
      enable = true;
      package = stubAskHuman;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Nix Loop";
      };
      environmentFile = "/run/secrets/askhuman-env";
      waylandWorkaround = true;
    };
  };

  hostRuntimeEnvFileCfg = evalHm hostSystem {
    programs.askhuman = {
      enable = true;
      package = stubAskHuman;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Nix Loop";
      };
      environmentFile = "./askhuman-test-env";
      waylandWorkaround = true;
    };
  };

  hostSpaceEnvFileCfg = evalHm hostSystem {
    programs.askhuman = {
      enable = true;
      package = stubAskHuman;
      environmentFile = "./env dir/secret env";
    };
  };

  hostImmutableCfg = if hostSystem == "x86_64-linux" then immutableLinux else immutableDarwin;

  hostMutableCfg = evalHm hostSystem {
    programs.askhuman = {
      enable = true;
      package = stubAskHuman;
      settings = nixSettings;
    };
  };

  seedConfig = pkgs.writeText "seed-config.json" (
    builtins.toJSON {
      general = {
        theme = "light";
        customKey = "keep";
      };
      channels = {
        telegram = {
          enabled = true;
        };
      };
    }
  );

  pureAssertions =
    # Scenario 1 assertions
    assert minimalLinux.programs.askhuman.finalPackage.drvPath == linuxDummyPkg.drvPath;
    assert map (p: p.drvPath) minimalLinux.home.packages == [ linuxDummyPkg.drvPath ];
    assert minimalLinux.home.file == { };
    assert minimalLinux.home.activation == { };
    assert minimalLinux.systemd.user.services == { };
    assert minimalLinux.launchd.agents == { };

    assert minimalDarwin.programs.askhuman.finalPackage.drvPath == darwinDummyPkg.drvPath;
    assert map (p: p.drvPath) minimalDarwin.home.packages == [ darwinDummyPkg.drvPath ];
    assert minimalDarwin.home.file == { };
    assert minimalDarwin.home.activation == { };
    assert minimalDarwin.systemd.user.services == { };
    assert minimalDarwin.launchd.agents == { };

    assert disabledLinux.home.packages == [ ];
    assert disabledLinux.home.file == { };
    assert disabledLinux.home.activation == { };
    assert disabledLinux.systemd.user.services == { };
    assert disabledLinux.launchd.agents == { };

    assert disabledDarwin.home.packages == [ ];
    assert disabledDarwin.home.file == { };
    assert disabledDarwin.home.activation == { };
    assert disabledDarwin.systemd.user.services == { };
    assert disabledDarwin.launchd.agents == { };

    assert
      defaultPkgLinux.programs.askhuman.finalPackage.drvPath
      == self.packages."x86_64-linux".askhuman.drvPath;
    assert
      defaultPkgDarwin.programs.askhuman.finalPackage.drvPath
      == self.packages."aarch64-darwin".askhuman.drvPath;

    # Scenario 2 assertions
    assert linuxEnvCfg.programs.askhuman.finalPackage.drvPath != linuxDummyPkg.drvPath;
    assert linuxWaylandOnlyCfg.programs.askhuman.finalPackage.drvPath != linuxDummyPkg.drvPath;
    assert linuxPathEnvFileCfg.programs.askhuman.finalPackage.drvPath != linuxDummyPkg.drvPath;
    assert darwinWaylandOnlyCfg.programs.askhuman.finalPackage.drvPath == darwinDummyPkg.drvPath;

    # Scenario 3 assertions
    assert immutableLinux.home.file ? ".askhuman/config.json";
    assert !(immutableLinux.home.activation ? askhumanSettings);
    assert immutableDarwin.home.file ? ".askhuman/config.json";
    assert !(immutableDarwin.home.activation ? askhumanSettings);

    # Scenario 4 assertions
    assert !(mutableLinux.home.file ? ".askhuman/config.json");
    assert mutableLinux.home.activation ? askhumanSettings;
    assert mutableLinux.home.activation.askhumanSettings.after == [ "writeBoundary" ];
    assert mutableLinux.home.activation.askhumanSettings.before == [ ];

    assert !(mutableDarwin.home.file ? ".askhuman/config.json");
    assert mutableDarwin.home.activation ? askhumanSettings;
    assert mutableDarwin.home.activation.askhumanSettings.after == [ "writeBoundary" ];
    assert mutableDarwin.home.activation.askhumanSettings.before == [ ];

    # Scenario 5 assertions
    assert linuxDaemonCfg.systemd.user.services ? askhuman;
    assert
      linuxDaemonCfg.systemd.user.services.askhuman.Unit.Description == "AskHuman background daemon";
    assert linuxDaemonCfg.systemd.user.services.askhuman.Unit.After == [ "graphical-session.target" ];
    assert linuxDaemonCfg.systemd.user.services.askhuman.Unit.PartOf == [ "graphical-session.target" ];
    assert
      linuxDaemonCfg.systemd.user.services.askhuman.Service.ExecStart
      == "${linuxDaemonCfg.programs.askhuman.finalPackage}/bin/AskHuman daemon run --verbose";
    assert lib.hasInfix
      (builtins.unsafeDiscardStringContext "${linuxDaemonCfg.programs.askhuman.finalPackage}/bin/AskHuman daemon run --verbose")
      linuxDaemonCfg.systemd.user.services.askhuman.Service.ExecStart;
    assert linuxDaemonCfg.systemd.user.services.askhuman.Service.Restart == "on-failure";
    assert linuxDaemonCfg.systemd.user.services.askhuman.Service.RestartSec == 3;
    assert
      linuxDaemonCfg.systemd.user.services.askhuman.Install.WantedBy == [ "graphical-session.target" ];
    assert linuxDaemonCfg.launchd.agents == { };

    # Scenario 6 assertions
    assert darwinDaemonCfg.launchd.agents ? askhuman;
    assert darwinDaemonCfg.launchd.agents.askhuman.enable == true;
    assert
      darwinDaemonCfg.launchd.agents.askhuman.config.ProgramArguments == [
        "${darwinDaemonCfg.programs.askhuman.finalPackage}/bin/AskHuman"
        "daemon"
        "run"
        "--verbose"
      ];
    assert darwinDaemonCfg.launchd.agents.askhuman.config.RunAtLoad == true;
    assert darwinDaemonCfg.launchd.agents.askhuman.config.KeepAlive == { SuccessfulExit = false; };
    assert darwinDaemonCfg.systemd.user.services == { };

    true;
in
assert pureAssertions;
pkgs.runCommand "askhuman-hm-module-eval"
  {
    nativeBuildInputs = [ pkgs.jq ];
    activationScript = hostMutableCfg.home.activation.askhumanSettings.data;
    passAsFile = [ "activationScript" ];
  }
  ''
    set -euo pipefail

    file_mode() {
      if stat -c '%a' "$1" >/dev/null 2>&1; then
        stat -c '%a' "$1"
      else
        stat -f '%Lp' "$1"
      fi
    }

    # Scenario 2: inspect wrapper and test runtime env + environmentFile execution.
    missing_wrapper="${hostMissingEnvFileCfg.programs.askhuman.finalPackage}/bin/AskHuman"
    test -x "$missing_wrapper"
    grep -qF 'ASKHUMAN_ENV_SOURCE_NAME' "$missing_wrapper"
    grep -qF 'Nix Loop' "$missing_wrapper"
    grep -qF '/run/secrets/askhuman-env' "$missing_wrapper"
    if grep -qE '/nix/store/[^[:space:]]*askhuman-env' "$missing_wrapper"; then
      echo "environmentFile path must not be copied into /nix/store" >&2
      exit 1
    fi
    ${
      if pkgs.stdenv.hostPlatform.isLinux then
        ''
          grep -qF 'WEBKIT_DISABLE_DMABUF_RENDERER' "$missing_wrapper"
        ''
      else
        ''
          if grep -qF 'WEBKIT_DISABLE_DMABUF_RENDERER' "$missing_wrapper"; then
            echo "WEBKIT_DISABLE_DMABUF_RENDERER must not be set on Darwin" >&2
            exit 1
          fi
        ''
    }

    missing_out=$("$missing_wrapper" --probe)
    printf '%s\n' "$missing_out" | grep -qx 'ASKHUMAN_ENV_SOURCE_NAME=Nix Loop'
    printf '%s\n' "$missing_out" | grep -qx 'ARGS=--probe'
    ${
      if pkgs.stdenv.hostPlatform.isLinux then
        ''printf '%s\n' "$missing_out" | grep -qx 'WEBKIT_DISABLE_DMABUF_RENDERER=1' ''
      else
        ''printf '%s\n' "$missing_out" | grep -qx 'WEBKIT_DISABLE_DMABUF_RENDERER=' ''
    }

    cat > ./askhuman-test-env <<'EOF'
    ASKHUMAN_SECRET_TOKEN=ok
    EOF
    chmod 600 ./askhuman-test-env
    runtime_out=$("${hostRuntimeEnvFileCfg.programs.askhuman.finalPackage}/bin/AskHuman" run)
    printf '%s\n' "$runtime_out" | grep -qx 'ASKHUMAN_ENV_SOURCE_NAME=Nix Loop'
    printf '%s\n' "$runtime_out" | grep -qx 'ASKHUMAN_SECRET_TOKEN=ok'
    printf '%s\n' "$runtime_out" | grep -qx 'ARGS=run'
    ${
      if pkgs.stdenv.hostPlatform.isLinux then
        ''printf '%s\n' "$runtime_out" | grep -qx 'WEBKIT_DISABLE_DMABUF_RENDERER=1' ''
      else
        ''printf '%s\n' "$runtime_out" | grep -qx 'WEBKIT_DISABLE_DMABUF_RENDERER=' ''
    }

    mkdir -p "./env dir"
    printf 'ASKHUMAN_SECRET_TOKEN=space-ok\n' > "./env dir/secret env"
    chmod 600 "./env dir/secret env"
    space_out=$("${hostSpaceEnvFileCfg.programs.askhuman.finalPackage}/bin/AskHuman")
    printf '%s\n' "$space_out" | grep -qx 'ASKHUMAN_SECRET_TOKEN=space-ok'

    # Scenario 3: verify immutable config.json contents.
    jq -e '.general.theme == "dark" and .nixManaged == true' \
      "${hostImmutableCfg.home.file.".askhuman/config.json".source}" >/dev/null

    # Scenario 4a: mutable-merge on pre-seeded regular file.
    home_seed=$(mktemp -d)
    mkdir -p "$home_seed/.askhuman"
    cp "${seedConfig}" "$home_seed/.askhuman/config.json"
    chmod 600 "$home_seed/.askhuman/config.json"
    HOME="$home_seed" DRY_RUN="" bash -euo pipefail "$activationScriptPath"
    target_seed="$home_seed/.askhuman/config.json"
    test ! -L "$target_seed"
    test -f "$target_seed"
    test -w "$target_seed"
    test "$(file_mode "$home_seed/.askhuman")" = "700"
    test "$(file_mode "$target_seed")" = "600"
    jq -e '
      .general.theme == "dark"
      and .general.customKey == "keep"
      and .channels.telegram.enabled == true
      and .nixManaged == true
    ' "$target_seed" >/dev/null

    # Scenario 4b: mutable-merge converts pre-existing symlink into writable regular file.
    home_symlink=$(mktemp -d)
    mkdir -p "$home_symlink/.askhuman"
    ln -s "${seedConfig}" "$home_symlink/.askhuman/config.json"
    HOME="$home_symlink" bash -euo pipefail "$activationScriptPath"
    target_symlink="$home_symlink/.askhuman/config.json"
    test ! -L "$target_symlink"
    test -f "$target_symlink"
    test -w "$target_symlink"
    test "$(file_mode "$target_symlink")" = "600"
    jq -e '
      .general.theme == "dark"
      and .general.customKey == "keep"
      and .channels.telegram.enabled == true
      and .nixManaged == true
    ' "$target_symlink" >/dev/null

    # Scenario 4c: mutable-merge on fresh HOME with no ~/.askhuman directory.
    home_fresh=$(mktemp -d)
    HOME="$home_fresh" bash -euo pipefail "$activationScriptPath"
    target_fresh="$home_fresh/.askhuman/config.json"
    test ! -L "$target_fresh"
    test -f "$target_fresh"
    test -w "$target_fresh"
    test "$(file_mode "$home_fresh/.askhuman")" = "700"
    test "$(file_mode "$target_fresh")" = "600"
    jq -e '.general.theme == "dark" and .nixManaged == true' "$target_fresh" >/dev/null

    # Scenario 4d: mutable-merge replaces broken symlink cleanly.
    home_broken=$(mktemp -d)
    mkdir -p "$home_broken/.askhuman"
    ln -s "/nonexistent/askhuman-config.json" "$home_broken/.askhuman/config.json"
    HOME="$home_broken" bash -euo pipefail "$activationScriptPath"
    target_broken="$home_broken/.askhuman/config.json"
    test ! -L "$target_broken"
    test -f "$target_broken"
    test -w "$target_broken"
    jq -e '.general.theme == "dark" and .nixManaged == true' "$target_broken" >/dev/null

    # Scenario 4e: DRY_RUN=1 does not modify HOME.
    home_dry=$(mktemp -d)
    HOME="$home_dry" DRY_RUN=1 bash -euo pipefail "$activationScriptPath" >/dev/null
    test ! -e "$home_dry/.askhuman"

    # Scenario 4f: whitespace-only config.json merges as an empty object instead of null.
    home_ws=$(mktemp -d)
    mkdir -p "$home_ws/.askhuman"
    printf '   \n\t ' > "$home_ws/.askhuman/config.json"
    chmod 600 "$home_ws/.askhuman/config.json"
    HOME="$home_ws" bash -euo pipefail "$activationScriptPath"
    jq -e 'type == "object" and .general.theme == "dark" and .nixManaged == true' \
      "$home_ws/.askhuman/config.json" >/dev/null

    # Scenario 4g: non-object JSON in config.json aborts without overwriting the file.
    home_bad=$(mktemp -d)
    mkdir -p "$home_bad/.askhuman"
    printf '[]\n' > "$home_bad/.askhuman/config.json"
    chmod 600 "$home_bad/.askhuman/config.json"
    if HOME="$home_bad" bash -euo pipefail "$activationScriptPath" 2>/dev/null; then
      echo "expected non-object config.json to fail activation" >&2
      exit 1
    fi
    test "$(cat "$home_bad/.askhuman/config.json")" = "[]"

    touch "$out"
  ''
