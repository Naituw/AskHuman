{
  description = "AskHuman - Human-in-the-loop interaction tool for AI agents";

  inputs = {
    self.lfs = true;
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      supportedSystems = [
        "x86_64-linux"
        "aarch64-darwin"
      ];
      forSupportedSystems =
        f: lib.genAttrs supportedSystems (system: f system nixpkgs.legacyPackages.${system});
    in
    {
      packages = forSupportedSystems (
        system: pkgs:
        let
          askhuman = pkgs.callPackage ./packaging/nix/package.nix { source = self; };
        in
        {
          inherit askhuman;
          default = askhuman;
        }
      );

      overlays.default = import ./packaging/nix/overlay.nix;

      homeManagerModules = {
        askhuman = import ./packaging/nix/hm-module.nix { inherit self; };
        default = self.homeManagerModules.askhuman;
      };

      devShells = forSupportedSystems (
        system: pkgs: {
          default = pkgs.callPackage ./packaging/nix/devshell.nix {
            askhuman = self.packages.${system}.askhuman;
          };
        }
      );

      formatter = forSupportedSystems (_system: pkgs: pkgs.nixfmt);

      checks = forSupportedSystems (
        system: pkgs:
        let
          askhuman = self.packages.${system}.askhuman;
        in
        {
          build = askhuman;
          smoke-test = pkgs.runCommand "askhuman-smoke-test" { } ''
            HOME=$(mktemp -d)
            export HOME
            bin="${askhuman}/bin/AskHuman"
            "$bin" --help >/dev/null
            "$bin" --agent-help >/dev/null
            "$bin" --scripting-help >/dev/null
            "$bin" --version >/dev/null
            touch "$out"
          '';
          hm-module-eval = import ./packaging/nix/hm-eval-tests.nix {
            inherit self nixpkgs pkgs;
          };
        }
      );
    };
}
