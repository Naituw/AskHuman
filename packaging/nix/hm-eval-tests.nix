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
      options.home.packages = lib.mkOption {
        type = lib.types.listOf lib.types.package;
        default = [ ];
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

  defaultPkgLinux = evalHm "x86_64-linux" {
    programs.askhuman.enable = true;
  };

  disabledLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = false;
      package = linuxDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "Disabled";
      };
      waylandWorkaround = true;
    };
  };

  # Scenario 2: extraEnv + waylandWorkaround behavior across Linux and Darwin.
  wrappedLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "NixWorkstation";
      };
      waylandWorkaround = true;
    };
  };

  waylandOnlyLinux = evalHm "x86_64-linux" {
    programs.askhuman = {
      enable = true;
      package = linuxDummyPkg;
      waylandWorkaround = true;
    };
  };

  waylandOnlyDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      waylandWorkaround = true;
    };
  };

  extraEnvDarwin = evalHm "aarch64-darwin" {
    programs.askhuman = {
      enable = true;
      package = darwinDummyPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "DarwinWorkstation";
      };
      waylandWorkaround = true;
    };
  };

  # Host-system runtime package that prints its observed env vars so the wrapper can be executed.
  hostEnvEchoPkg = pkgs.writeShellScriptBin "AskHuman" ''
    printf 'SOURCE=%s\n' "''${ASKHUMAN_ENV_SOURCE_NAME:-}"
    printf 'DMABUF=%s\n' "''${WEBKIT_DISABLE_DMABUF_RENDERER:-}"
    printf 'ARG1=%s\n' "''${1:-}"
  '';

  hostWrapped = evalHm hostSystem {
    programs.askhuman = {
      enable = true;
      package = hostEnvEchoPkg;
      extraEnv = {
        ASKHUMAN_ENV_SOURCE_NAME = "HostWrapped";
      };
      waylandWorkaround = true;
    };
  };

  hostAssertions =
    if pkgs.stdenv.hostPlatform.isLinux then
      ''
        grep -Fq -- 'WEBKIT_DISABLE_DMABUF_RENDERER' "${waylandOnlyLinux.programs.askhuman.finalPackage}/bin/AskHuman"
        grep -Fq -- 'exec -a "$0"' "${wrappedLinux.programs.askhuman.finalPackage}/bin/AskHuman"
        grep -Fq -- 'ASKHUMAN_ENV_SOURCE_NAME' "${wrappedLinux.programs.askhuman.finalPackage}/bin/AskHuman"
        grep -Fq -- 'WEBKIT_DISABLE_DMABUF_RENDERER' "${wrappedLinux.programs.askhuman.finalPackage}/bin/AskHuman"
        grep -Fq -- 'SOURCE=HostWrapped' "$out_wrapped"
        grep -Fq -- 'DMABUF=1' "$out_wrapped"
        grep -Fq -- 'ARG1=--version' "$out_wrapped"
      ''
    else
      ''
        grep -Fq -- 'exec -a "$0"' "${extraEnvDarwin.programs.askhuman.finalPackage}/bin/AskHuman"
        grep -Fq -- 'ASKHUMAN_ENV_SOURCE_NAME' "${extraEnvDarwin.programs.askhuman.finalPackage}/bin/AskHuman"
        if grep -Fq -- 'WEBKIT_DISABLE_DMABUF_RENDERER' "${extraEnvDarwin.programs.askhuman.finalPackage}/bin/AskHuman"; then
          echo "WEBKIT_DISABLE_DMABUF_RENDERER must not be set on Darwin" >&2
          exit 1
        fi
        grep -Fxq -- 'SOURCE=HostWrapped' "$out_wrapped"
        grep -Fxq -- 'DMABUF=' "$out_wrapped"
        grep -Fxq -- 'ARG1=--version' "$out_wrapped"
      '';

  evalAssertions = [
    {
      assertion = minimalLinux.programs.askhuman.finalPackage == linuxDummyPkg;
      message = "minimal Linux config should not wrap the package";
    }
    {
      assertion = minimalLinux.home.packages == [ linuxDummyPkg ];
      message = "minimal Linux config should expose the package in home.packages";
    }
    {
      assertion = minimalDarwin.programs.askhuman.finalPackage == darwinDummyPkg;
      message = "minimal Darwin config should not wrap the package";
    }
    {
      assertion = defaultPkgLinux.programs.askhuman.package == self.packages.x86_64-linux.askhuman;
      message = "default package should resolve from self.packages";
    }
    {
      assertion = disabledLinux.home.packages == [ ];
      message = "disabled config must not install packages";
    }
    {
      assertion = wrappedLinux.programs.askhuman.finalPackage != linuxDummyPkg;
      message = "extraEnv + waylandWorkaround on Linux must produce a wrapped package";
    }
    {
      assertion = waylandOnlyLinux.programs.askhuman.finalPackage != linuxDummyPkg;
      message = "waylandWorkaround on Linux must produce a wrapped package";
    }
    {
      assertion = waylandOnlyDarwin.programs.askhuman.finalPackage == darwinDummyPkg;
      message = "waylandWorkaround alone on Darwin must not wrap the package";
    }
    {
      assertion = extraEnvDarwin.programs.askhuman.finalPackage != darwinDummyPkg;
      message = "extraEnv on Darwin must produce a wrapped package";
    }
  ];

  failedAssertions = builtins.filter (a: !a.assertion) evalAssertions;
  failureMessages = lib.concatMapStringsSep "\n" (a: "- ${a.message}") failedAssertions;
in
assert lib.assertMsg (
  failedAssertions == [ ]
) "Home Manager eval tests failed:\n${failureMessages}";
pkgs.runCommand "askhuman-hm-module-eval" { } ''
  set -euo pipefail

  out_wrapped=$(mktemp)
  "${hostWrapped.programs.askhuman.finalPackage}/bin/AskHuman" --version > "$out_wrapped"

  ${hostAssertions}

  touch "$out"
''
