# AskHuman on Nix

AskHuman provides a Nix flake for running, installing, developing, and wrapping AskHuman via NixOS, nix-darwin, and Home Manager.

**Verified platforms:**

- `x86_64-linux`
- `aarch64-darwin`

## Quick Start

Run AskHuman setup (or pass `-- --help` for full CLI usage; bare `AskHuman` with no arguments prints usage and exits with code `1`):

```bash
nix run 'git+https://github.com/Naituw/AskHuman.git?lfs=1' -- setup
```

Install AskHuman into your user profile:

```bash
nix profile install 'git+https://github.com/Naituw/AskHuman.git?lfs=1'
```

Once installed, run `AskHuman setup` to connect your Agents or channels. Because `AskHuman setup` records the resolved store binary path in generated agent MCP configs and hooks, re-run `AskHuman setup` after Nix profile upgrades or garbage collection. On Linux, the package also installs the `askhuman.desktop` entry (`Exec=AskHuman --settings`) and hicolor icons under `$out/share/applications` and `$out/share/icons/hicolor`.

### Why `?lfs=1` and `inputs.self.lfs = true`

App icons under `src-tauri/icons/` are stored in Git LFS, and the Nix build (`packaging/nix/check-lfs.py`) checks that these files are materialized rather than unsmudged LFS pointers. GitHub's `github:` tarball fetcher downloads archive tarballs that do not support `?lfs=1` and omit LFS binary objects, so remote references must use the Git flake URL `git+https://github.com/Naituw/AskHuman.git?lfs=1`.

- **Nix 2.27+:** [`flake.nix`](../../flake.nix) declares `inputs.self.lfs = true;` so supported Nix versions fetch LFS objects automatically for Git sources.
- **Older Nix and local checkouts:** Pass `?lfs=1` on the Git or local flake reference (for example, `git+https://github.com/Naituw/AskHuman.git?lfs=1` remotely, or `nix build '.?lfs=1#askhuman'` from a local checkout).

## Overlay (`overlays.default`)

The flake exposes `overlays.default`, which adds `pkgs.askhuman`.

Add AskHuman as a flake input and apply the overlay in your NixOS or nix-darwin configuration:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    nix-darwin = {
      url = "github:nix-darwin/nix-darwin";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    askhuman = {
      url = "git+https://github.com/Naituw/AskHuman.git?lfs=1";
      # Optional: reuse your system nixpkgs (ensure it matches nixos-unstable packages
      # such as nodejs_24, pnpm_10, webkitgtk_4_1, and apple-sdk_26 on macOS).
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, nix-darwin, askhuman, ... }: {
    # NixOS (x86_64-linux)
    nixosConfigurations.my-linux-host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ({ pkgs, ... }: {
          nixpkgs.overlays = [ askhuman.overlays.default ];
          environment.systemPackages = [ pkgs.askhuman ];
        })
      ];
    };

    # nix-darwin (aarch64-darwin)
    darwinConfigurations.my-mac = nix-darwin.lib.darwinSystem {
      system = "aarch64-darwin";
      modules = [
        ({ pkgs, ... }: {
          nixpkgs.overlays = [ askhuman.overlays.default ];
          environment.systemPackages = [ pkgs.askhuman ];
        })
      ];
    };
  };
}
```

## Development Shell (`nix develop`)

Enter the development shell from a clone of the repository:

```bash
nix develop '.?lfs=1'
```

The shell inherits build inputs from `packaging/nix/package.nix` (`rustc`, `cargo`, `pnpm`, `nodejs_24`, `pkg-config`, `sqlite`, plus platform GUI/SDK dependencies such as WebKitGTK, GTK 3, and `libayatana-appindicator` on Linux or Swift and `apple-sdk_26` on macOS) and adds:

- `rust-analyzer`
- `clippy`
- `rustfmt`
- `cargo-audit`
- `git`

On Linux, the shell hook also populates `GSETTINGS_SCHEMAS_PATH`, `LD_LIBRARY_PATH`, `GIO_EXTRA_MODULES`, and `XDG_DATA_DIRS` so `cargo run --manifest-path src-tauri/Cargo.toml` and `pnpm install && pnpm tauri dev` work immediately inside `nix develop` (the Cargo workspace lives under `src-tauri/`, so pass `--manifest-path src-tauri/Cargo.toml` and install JS dependencies with `pnpm install` before `pnpm tauri dev`).

To format Nix files or run the flake verification suite locally:

```bash
nix fmt
nix flake check '.?lfs=1' --print-build-logs
```

## Home Manager (`homeManagerModules.default`)

The flake exports `homeManagerModules.default` (aliased to `homeManagerModules.askhuman`), which defines `programs.askhuman`.

### Example

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    askhuman.url = "git+https://github.com/Naituw/AskHuman.git?lfs=1";
  };

  outputs = { nixpkgs, home-manager, askhuman, ... }: {
    homeConfigurations.my-user = home-manager.lib.homeManagerConfiguration {
      pkgs = nixpkgs.legacyPackages.x86_64-linux; # or aarch64-darwin
      modules = [
        askhuman.homeManagerModules.default
        ({ config, ... }: {
          programs.askhuman = {
            enable = true;

            # Optional environment variables baked into the AskHuman wrapper.
            # Values enter /nix/store (world-readable), so do not place secrets here.
            extraEnv = {
              ASKHUMAN_ENV_SOURCE_NAME = "Workstation";
            };

            # Linux only: work around WebKitGTK DMABUF rendering issues on Wayland.
            # Ignored on macOS.
            waylandWorkaround = true;
          };

          # Reference `finalPackage` in custom agent wrappers or IDE MCP configs so
          # `extraEnv` and `waylandWorkaround` apply:
          # command = "${config.programs.askhuman.finalPackage}/bin/AskHuman";
          # args = [ "mcp" ];
        })
      ];
    };
  };
}
```

### Option Reference

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `programs.askhuman.enable` | `bool` | `false` | Enables AskHuman and adds `finalPackage` to `home.packages`. |
| `programs.askhuman.package` | `package` | `self.packages.${system}.askhuman` | Base AskHuman package to install (can be set to `pkgs.askhuman` if using the overlay). |
| `programs.askhuman.finalPackage` | `package` (read-only) | Derived from `package` | Effective package wrapped with `extraEnv` and `waylandWorkaround` when configured. Use `"${config.programs.askhuman.finalPackage}/bin/AskHuman"` in custom agent wrappers and IDE MCP configurations so every invocation shares the same wrapper environment. |
| `programs.askhuman.extraEnv` | `attrsOf str` | `{ }` | Environment variables injected into the AskHuman wrapper (for example, `ASKHUMAN_ENV_SOURCE_NAME`; see [Environment Variables](../../docs/wiki/environment-variables.en.md)). Values are written into the wrapper in `/nix/store`, so do not store secrets here. |
| `programs.askhuman.waylandWorkaround` | `bool` | `false` | Linux only: sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` in the wrapper to mitigate WebKitGTK DMABUF rendering glitches on Wayland. Ignored on macOS. |

> **Note on wrapper propagation:** When you run `AskHuman setup` or enable AskHuman's own login item, AskHuman records the resolved binary path (`.AskHuman-wrapped` on Linux). Those direct invocations bypass the outer Home Manager wrapper, so reference `"${config.programs.askhuman.finalPackage}/bin/AskHuman"` explicitly in custom MCP/agent configs when you rely on `extraEnv` or `waylandWorkaround`.

## Self-Update Behavior on Nix

Because binaries inside `/nix/store` are read-only and immutable, AskHuman detects Nix-managed installations and reports updates in externally-managed mode (`UpdateApplyMode::ExternallyManaged`): version checks and release notes still work, while in-place self-updates and Windows manual-prepare actions are hidden/refused with Nix upgrade guidance.

To upgrade AskHuman:

- **Flake / Home Manager / NixOS / nix-darwin:** Run `nix flake update askhuman` and rebuild/switch your configuration.
- **Nix profile:** Run `nix profile upgrade askhuman` (or reinstall with `nix profile install 'git+https://github.com/Naituw/AskHuman.git?lfs=1'`).

## Maintainer Cheat Sheet

### Updating `pnpmDeps.hash` after `pnpm-lock.yaml` changes

`packaging/nix/package.nix` pins frontend dependencies with `pkgs.fetchPnpmDeps` (`fetcherVersion = 3`). Whenever `pnpm-lock.yaml` changes, update `pnpmDeps.hash`:

1. **From CI:** Inspect the failing `nix` workflow job logs for the fixed-output derivation hash mismatch error, copy the `got: sha256-...` value, and update `hash` inside `pnpmDeps` in [`packaging/nix/package.nix`](./package.nix).
2. **Locally:** Temporarily replace `hash = "sha256-...";` in [`packaging/nix/package.nix`](./package.nix) with `hash = lib.fakeHash;`, run:

   ```bash
   nix build '.?lfs=1#askhuman'
   ```

   Copy the printed `got: sha256-...` hash back into `pnpmDeps.hash`.

### Rust dependencies and versions

- **`src-tauri/Cargo.lock`:** No manual hash updates are needed. `packaging/nix/package.nix` uses `cargoLock.lockFile = sourcePath + "/src-tauri/Cargo.lock";`, so `rustPlatform.buildRustPackage` reads the lockfile directly.
- **App version:** No manual Nix edit is needed. `packaging/nix/package.nix` reads `version` directly from `package.json`.
- **Adding build-time files:** `packaging/nix/package.nix` filters inputs with `lib.fileset.toSource`. If a build change imports new files outside the currently listed directories (for example, a new shared asset under `ios/`), add that path to `fileset` in [`packaging/nix/package.nix`](./package.nix) and verify with `nix flake check '.?lfs=1' --print-build-logs`.
