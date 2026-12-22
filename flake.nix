{
  description = "Soapstone: markdown notes for people and LLM agents, over ContextVM";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The ContextVM SDK checkout with CEP-75. Override it with your own:
    #   --override-input contextvm-sdk git+file:///path/to/rs-sdk
    # The default is only a placeholder that explains this.
    contextvm-sdk = {
      url = "path:./packaging/nixos/no-sdk";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      contextvm-sdk,
    }:
    let
      inherit (nixpkgs) lib;
      linux = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      systems = linux ++ [ "aarch64-darwin" ];
    in
    {
      packages = lib.genAttrs systems (system: rec {
        soapstone = nixpkgs.legacyPackages.${system}.callPackage ./packaging/nixos/package.nix {
          inherit contextvm-sdk;
        };
        default = soapstone;
      });

      nixosModules.default =
        { lib, pkgs, ... }:
        {
          imports = [ ./packaging/nixos ];
          services.soapstone.package =
            lib.mkDefault
              self.packages.${pkgs.stdenv.hostPlatform.system}.soapstone;
        };

      checks = lib.genAttrs linux (system: {
        package = self.packages.${system}.soapstone;
        nixos = import ./packaging/nixos/test.nix {
          pkgs = nixpkgs.legacyPackages.${system};
          module = self.nixosModules.default;
        };
      });
    };
}
