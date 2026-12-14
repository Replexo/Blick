{
  description = "Blick, a photo and video viewer and editor with a library";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      version = "1.5.1";
    in
    {
      packages = forAll (pkgs: rec {
        blick = pkgs.callPackage ./packaging/nix/package.nix {
          src = self;
          inherit version;
        };
        default = blick;
      });

      apps = forAll (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.system}.blick}/bin/blick";
        };
      });
    };
}
