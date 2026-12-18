{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.askhuman;

  needsWrapper = cfg.extraEnv != { } || (pkgs.stdenv.hostPlatform.isLinux && cfg.waylandWorkaround);

  wrapperArgs =
    lib.concatLists (
      lib.mapAttrsToList (name: value: [
        "--set"
        name
        value
      ]) cfg.extraEnv
    )
    ++ lib.optionals (pkgs.stdenv.hostPlatform.isLinux && cfg.waylandWorkaround) [
      "--set"
      "WEBKIT_DISABLE_DMABUF_RENDERER"
      "1"
    ];

  wrappedPackage = pkgs.symlinkJoin {
    name = "${cfg.package.name or "askhuman"}-wrapped";
    paths = [ cfg.package ];
    nativeBuildInputs = [ pkgs.makeWrapper ];
    postBuild = ''
      rm -f "$out/bin/AskHuman"
      makeWrapper "${cfg.package}/bin/AskHuman" "$out/bin/AskHuman" \
        --inherit-argv0 \
        ${lib.escapeShellArgs wrapperArgs}
    '';
    meta = cfg.package.meta or { };
  };

  finalPackage = if needsWrapper then wrappedPackage else cfg.package;
in
{
  options.programs.askhuman = {
    enable = lib.mkEnableOption "AskHuman";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.askhuman;
      defaultText = lib.literalExpression "self.packages.\${pkgs.stdenv.hostPlatform.system}.askhuman";
      description = "AskHuman package to install.";
    };

    finalPackage = lib.mkOption {
      type = lib.types.package;
      readOnly = true;
      description = "Final AskHuman package wrapped with configured environment variables and workarounds.";
    };

    extraEnv = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      default = { };
      example = {
        ASKHUMAN_ENV_SOURCE_NAME = "AskHuman";
      };
      description = ''
        Additional environment variables injected into the AskHuman wrapper.
        Values are written into the wrapper in /nix/store, so do not put secrets here.
      '';
    };

    waylandWorkaround = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        On Linux, set WEBKIT_DISABLE_DMABUF_RENDERER=1 in the AskHuman wrapper to work
        around WebKitGTK DMABUF rendering issues under Wayland. Ignored on macOS.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    programs.askhuman.finalPackage = finalPackage;
    home.packages = [ finalPackage ];
  };
}
