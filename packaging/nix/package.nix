{
  lib,
  pkgs,
  stdenv,
  rustPlatform,
  source ? ../..,
}:

let
  sourcePath =
    if builtins.isPath source then source else /. + builtins.unsafeDiscardStringContext source.outPath;

  packageJson = builtins.fromJSON (builtins.readFile (sourcePath + "/package.json"));
  inherit (packageJson) version;

  nodejs = pkgs.nodejs_24;
  pnpm = pkgs.pnpm_10.override { nodejs-slim = nodejs; };

  linuxGsettingsSchemas = lib.concatMapStringsSep ":" pkgs.glib.getSchemaDataDirPath [
    pkgs.gsettings-desktop-schemas
    pkgs.gtk3
  ];

  darwinSwift = pkgs.swift.override {
    apple-sdk_27 = pkgs.apple-sdk_26;
  };
in
rustPlatform.buildRustPackage {
  pname = "askhuman";
  inherit version;

  src = lib.fileset.toSource {
    root = sourcePath;
    fileset = lib.fileset.unions [
      (sourcePath + "/package.json")
      (sourcePath + "/pnpm-lock.yaml")
      (sourcePath + "/tsconfig.json")
      (sourcePath + "/vite.config.ts")
      (sourcePath + "/vite.attachment.config.ts")
      (sourcePath + "/src")
      (sourcePath + "/scripts/vite-mermaid.ts")
      (sourcePath + "/scripts/vite-inline-wasm.mjs")
      # Production frontend CSS and setup badge art import these shared assets from ios/.
      (sourcePath + "/ios/AskHuman/Resources/WebMarkdown/link-icons.css")
      (sourcePath + "/ios/AskHuman/Resources/WebMarkdown/LICENSE-pierre.txt")
      (sourcePath + "/ios/AskHuman/Resources/WebMarkdown/LICENSE-t3.txt")
      (sourcePath + "/ios/Tools/agent-logos/antigravity.svg")
      (sourcePath + "/ios/Tools/agent-logos/claude.svg")
      (sourcePath + "/ios/Tools/agent-logos/codex.svg")
      (sourcePath + "/ios/Tools/agent-logos/cursor.svg")
      (sourcePath + "/ios/Tools/agent-logos/dsh.svg")
      (sourcePath + "/ios/Tools/agent-logos/grok.svg")
      (sourcePath + "/ios/Tools/agent-logos/pi.svg")
      (sourcePath + "/src-tauri/Cargo.toml")
      (sourcePath + "/src-tauri/Cargo.lock")
      (sourcePath + "/src-tauri/build.rs")
      (sourcePath + "/src-tauri/build")
      (sourcePath + "/src-tauri/tauri.conf.json")
      (sourcePath + "/src-tauri/Info.plist")
      (sourcePath + "/src-tauri/capabilities")
      (sourcePath + "/src-tauri/crates")
      (sourcePath + "/src-tauri/icons")
      (sourcePath + "/src-tauri/resources")
      (sourcePath + "/src-tauri/src")
      (sourcePath + "/src-tauri/swift")
      (sourcePath + "/src-tauri/vendor")
      (sourcePath + "/src-tauri/examples")
    ];
  };

  pnpmDeps = pkgs.fetchPnpmDeps {
    pname = "askhuman";
    inherit version pnpm;
    src = lib.fileset.toSource {
      root = sourcePath;
      fileset = lib.fileset.unions [
        (sourcePath + "/package.json")
        (sourcePath + "/pnpm-lock.yaml")
      ];
    };
    fetcherVersion = 3;
    hash = "sha256-SEHVC60XJ7uwIlwSaZNPn4RdURx4xVHLH14kNgglstU=";
  };

  cargoRoot = "src-tauri";
  buildAndTestSubdir = "src-tauri";
  cargoLock.lockFile = sourcePath + "/src-tauri/Cargo.lock";
  buildFeatures = [ "custom-protocol" ];

  # Full test suites run in devShell and CI; package builds exclude docs/ and ios/ test fixtures.
  doCheck = false;

  nativeBuildInputs = [
    nodejs
    pnpm
    pkgs.pnpmConfigHook
    pkgs.pkg-config
  ]
  ++ lib.optionals stdenv.hostPlatform.isLinux [
    pkgs.patchelf
    pkgs.wrapGAppsHook3
  ]
  ++ lib.optionals stdenv.hostPlatform.isDarwin [
    darwinSwift
    pkgs.apple-sdk_26
  ];

  buildInputs = [
    pkgs.sqlite
  ]
  ++ lib.optionals stdenv.hostPlatform.isLinux [
    pkgs.webkitgtk_4_1
    pkgs.gtk3
    pkgs.libsoup_3
    pkgs.glib
    pkgs.glib-networking
    pkgs.cairo
    pkgs.pango
    pkgs.gdk-pixbuf
    pkgs.librsvg
    pkgs.openssl
    pkgs.libayatana-appindicator
    pkgs.gsettings-desktop-schemas
  ]
  ++ lib.optionals stdenv.hostPlatform.isDarwin [
    pkgs.apple-sdk_26
  ];

  env = {
    ASKHUMAN_NIX_STORE_DIR = builtins.storeDir;
  }
  // lib.optionalAttrs stdenv.hostPlatform.isLinux {
    GSETTINGS_SCHEMAS_PATH = linuxGsettingsSchemas;
  }
  // lib.optionalAttrs stdenv.hostPlatform.isDarwin {
    # Ensure __isPlatformVersionAtLeast and SDK Swift overlay .tbd libraries are found at link time.
    NIX_LDFLAGS = "-lclang_rt.osx -L${pkgs.apple-sdk_26.sdkroot}/usr/lib/swift";
  };

  postPatch = ''
    ${lib.getExe pkgs.python3} ${./check-lfs.py}
  ''
  + lib.optionalString stdenv.hostPlatform.isLinux ''
    substituteInPlace src-tauri/src/cursor_bg.rs \
      --replace-fail 'Command::new("/bin/ps")' 'Command::new("${pkgs.procps}/bin/ps")'
  '';

  preBuild = ''
    # Build both Vite bundles directly; `pnpm run build` runs vue-tsc over *.test.ts that reference excluded ios/Fixtures.
    pnpm exec vite build
    pnpm exec vite build --config vite.attachment.config.ts
  '';

  preFixup = lib.optionalString stdenv.hostPlatform.isLinux ''
    gappsWrapperArgs+=(
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath [ pkgs.libayatana-appindicator ]}"
      --prefix PATH : "${lib.makeBinPath [ pkgs.procps ]}"
    )
  '';

  # libayatana-appindicator is loaded via dlopen at tray startup rather than DT_NEEDED,
  # so add its RUNPATH after wrapGAppsHook3 and patchelf --shrink-rpath have completed.
  postFixup = lib.optionalString stdenv.hostPlatform.isLinux ''
    target="$out/bin/.AskHuman-wrapped"
    if [ ! -e "$target" ]; then
      target="$out/bin/AskHuman"
    fi
    patchelf --add-rpath "${lib.makeLibraryPath [ pkgs.libayatana-appindicator ]}" "$target"
  '';

  postInstall = lib.optionalString stdenv.hostPlatform.isLinux ''
    mkdir -p "$out/share/applications"
    cat > "$out/share/applications/askhuman.desktop" <<'EOF'
    [Desktop Entry]
    Name=AskHuman
    Comment=Human-in-the-loop interaction tool for AI agents
    Exec=AskHuman --settings
    Icon=askhuman
    Terminal=false
    Type=Application
    Categories=Development;Utility;
    EOF
    chmod 644 "$out/share/applications/askhuman.desktop"
    install -Dm644 src-tauri/icons/32x32.png "$out/share/icons/hicolor/32x32/apps/askhuman.png"
    install -Dm644 src-tauri/icons/128x128.png "$out/share/icons/hicolor/128x128/apps/askhuman.png"
  '';

  doInstallCheck = true;

  installCheckPhase = ''
    runHook preInstallCheck

    HOME=$(mktemp -d)
    export HOME
    for flag in --help --agent-help --scripting-help --version; do
      "$out/bin/AskHuman" "$flag" >/dev/null
    done
  ''
  + lib.optionalString stdenv.hostPlatform.isLinux ''
    target="$out/bin/.AskHuman-wrapped"
    if [ ! -e "$target" ]; then
      target="$out/bin/AskHuman"
    fi
    patchelf --print-rpath "$target" | grep -q 'libayatana-appindicator'
  ''
  + ''
    runHook postInstallCheck
  '';

  passthru = {
    inherit pnpm;
  };

  meta = {
    description = "Human-in-the-loop interaction tool for AI agents";
    homepage = "https://github.com/Naituw/AskHuman";
    license = lib.licenses.mit;
    mainProgram = "AskHuman";
    platforms = [
      "x86_64-linux"
      "aarch64-darwin"
    ];
  };
}
