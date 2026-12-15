{ pkgs, askhuman }:

let
  inherit (pkgs) lib stdenv;

  linuxSchemaDirs = lib.concatMapStringsSep ":" pkgs.glib.getSchemaDataDirPath [
    pkgs.gsettings-desktop-schemas
    pkgs.gtk3
  ];

  linuxLibPath = lib.makeLibraryPath [
    pkgs.libayatana-appindicator
    pkgs.webkitgtk_4_1
    pkgs.gtk3
    pkgs.libsoup_3
    pkgs.glib
    pkgs.cairo
    pkgs.pango
    pkgs.gdk-pixbuf
    pkgs.librsvg
    pkgs.openssl
    pkgs.sqlite
  ];
in
pkgs.mkShell {
  inputsFrom = [ askhuman ];

  packages = with pkgs; [
    rust-analyzer
    clippy
    rustfmt
    cargo-audit
    git
  ];

  shellHook = lib.optionalString stdenv.hostPlatform.isLinux ''
    export GSETTINGS_SCHEMAS_PATH="${linuxSchemaDirs}''${GSETTINGS_SCHEMAS_PATH:+:$GSETTINGS_SCHEMAS_PATH}"
    export LD_LIBRARY_PATH="${linuxLibPath}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export GIO_EXTRA_MODULES="${pkgs.glib-networking}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
    export XDG_DATA_DIRS="${linuxSchemaDirs}:${pkgs.gtk3}/share:''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
  '';
}
