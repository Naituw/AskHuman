{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.askhuman;
  jsonFormat = pkgs.formats.json { };

  hmDagEntryAfter =
    lib.hm.dag.entryAfter or (after: data: {
      inherit after data;
      before = [ ];
    });

  needsWrapper =
    cfg.extraEnv != { }
    || cfg.environmentFile != null
    || (pkgs.stdenv.hostPlatform.isLinux && cfg.waylandWorkaround);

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
    ]
    ++ lib.optionals (cfg.environmentFile != null) [
      "--run"
      "if [ -r ${lib.escapeShellArg (toString cfg.environmentFile)} ]; then set -a; . ${lib.escapeShellArg (toString cfg.environmentFile)}; set +a; fi"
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
      description = "Additional environment variables injected into the AskHuman wrapper.";
    };

    environmentFile = lib.mkOption {
      type = lib.types.nullOr (
        lib.types.oneOf [
          lib.types.str
          lib.types.path
        ]
      );
      default = null;
      example = "/run/secrets/askhuman";
      description = ''
        Optional runtime environment file sourced by the AskHuman wrapper before
        launching the binary (for secrets such as sops-nix or agenix paths).
        The path is referenced as a runtime string and is never copied into the Nix store.
      '';
    };

    waylandWorkaround = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        On Linux, set WEBKIT_DISABLE_DMABUF_RENDERER=1 in the AskHuman wrapper to work
        around WebKitGTK DMABUF rendering issues under Wayland.
      '';
    };

    settings = lib.mkOption {
      type = lib.types.nullOr (lib.types.attrsOf lib.types.anything);
      default = null;
      description = ''
        Optional configuration written or merged into ~/.askhuman/config.json on both
        Linux and macOS.
      '';
    };

    settingsMode = lib.mkOption {
      type = lib.types.enum [
        "mutable-merge"
        "immutable"
      ];
      default = "mutable-merge";
      description = ''
        How Nix-declared settings are applied to ~/.askhuman/config.json:
        "mutable-merge" deep-merges Nix settings into a writable file during activation
        so GUI edits to other keys persist; "immutable" manages ~/.askhuman/config.json
        as a read-only Home Manager symlink.
      '';
    };

    daemon = {
      enable = lib.mkEnableOption "AskHuman background daemon";

      extraArgs = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [ ];
        description = "Extra CLI arguments appended to `AskHuman daemon run`.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    programs.askhuman.finalPackage = finalPackage;
    home.packages = [ finalPackage ];

    # AskHuman always reads ~/.askhuman/config.json on both Linux and macOS.
    home.file = lib.mkIf (cfg.settings != null && cfg.settingsMode == "immutable") {
      ".askhuman/config.json".source = jsonFormat.generate "askhuman-config.json" cfg.settings;
    };

    home.activation = lib.mkIf (cfg.settings != null && cfg.settingsMode == "mutable-merge") (
      let
        nixSettings = jsonFormat.generate "askhuman-settings.json" cfg.settings;
      in
      {
        askhumanSettings = hmDagEntryAfter [ "writeBoundary" ] ''
          (
            dir="$HOME/.askhuman"
            target="$dir/config.json"

            if [ -n "''${DRY_RUN:-}" ]; then
              echo "Would merge AskHuman settings into $target"
            else
              install -d -m 700 "$dir"

              if [ -L "$target" ]; then
                if [ -e "$target" ]; then
                  tmp_orig=$(mktemp "$dir/config.json.orig.XXXXXX")
                  if ! cp -L -- "$target" "$tmp_orig"; then
                    rm -f "$tmp_orig"
                    exit 1
                  fi
                  chmod 600 "$tmp_orig"
                  mv -f "$tmp_orig" "$target"
                else
                  rm -f "$target"
                fi
              fi

              tmp=$(mktemp "$dir/config.json.XXXXXX")
              if [ -f "$target" ] && [ -s "$target" ]; then
                if ! ${pkgs.jq}/bin/jq -s --slurpfile nix "${nixSettings}" '
                  if length == 0 then {}
                  elif length == 1 and (.[0] | type == "object") then .[0]
                  else error("AskHuman settings merge expects a single JSON object")
                  end | . * $nix[0]
                ' "$target" > "$tmp"; then
                  rm -f "$tmp"
                  exit 1
                fi
              else
                if ! ${pkgs.jq}/bin/jq -n --slurpfile nix "${nixSettings}" '$nix[0]' > "$tmp"; then
                  rm -f "$tmp"
                  exit 1
                fi
              fi

              chmod 600 "$tmp"
              mv -f "$tmp" "$target"
            fi
          )
        '';
      }
    );

    systemd.user.services = lib.mkIf (cfg.daemon.enable && pkgs.stdenv.hostPlatform.isLinux) {
      askhuman = {
        Unit = {
          Description = "AskHuman background daemon";
          After = [ "graphical-session.target" ];
          PartOf = [ "graphical-session.target" ];
        };
        Service = {
          ExecStart = lib.escapeShellArgs (
            [
              "${finalPackage}/bin/AskHuman"
              "daemon"
              "run"
            ]
            ++ cfg.daemon.extraArgs
          );
          Restart = "on-failure";
          RestartSec = 3;
        };
        Install = {
          WantedBy = [ "graphical-session.target" ];
        };
      };
    };

    launchd.agents = lib.mkIf (cfg.daemon.enable && pkgs.stdenv.hostPlatform.isDarwin) {
      askhuman = {
        enable = true;
        config = {
          ProgramArguments = [
            "${finalPackage}/bin/AskHuman"
            "daemon"
            "run"
          ]
          ++ cfg.daemon.extraArgs;
          RunAtLoad = true;
          KeepAlive = {
            SuccessfulExit = false;
          };
        };
      };
    };
  };
}
