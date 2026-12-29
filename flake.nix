{
  description = "agentcad: a CAD tool for AI agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    pyproject-nix = {
      url = "github:pyproject-nix/pyproject.nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    uv2nix = {
      url = "github:pyproject-nix/uv2nix";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.pyproject-nix.follows = "pyproject-nix";
    };
    pyproject-build-systems = {
      url = "github:pyproject-nix/build-system-pkgs";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.pyproject-nix.follows = "pyproject-nix";
      inputs.uv2nix.follows = "uv2nix";
    };
  };

  outputs = { nixpkgs, pyproject-nix, uv2nix, pyproject-build-systems, ... }:
    let
      inherit (nixpkgs) lib;
      # The systems that have a wheel of OpenCascade, a compiler of Blood and a current nixpkgs
      systems = [ "aarch64-darwin" "x86_64-linux" ];
      workspace = uv2nix.lib.workspace.loadWorkspace { workspaceRoot = ./blood-python; };

      package = pkgs:
        let
          python = pkgs.python312;
          pythonSet = (pkgs.callPackage pyproject-nix.build.packages { inherit python; }).overrideScope
            (lib.composeManyExtensions [
              pyproject-build-systems.overlays.wheel
              (workspace.mkPyprojectOverlay { sourcePreference = "wheel"; })
            ]);
          # The Python that runs the scripts
          environment = pythonSet.mkVirtualEnv "agentcad-scripts" workspace.deps.default;
          native = pkgs.callPackage ./blood/package.nix {
            inherit (pkgs.darwin) sigtool;
            inherit (pythonSet) pillow;
            python3 = python;
          };
        in
        pkgs.runCommand "agentcad" {
          nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
          passthru = { inherit native environment; };
        } ''
          for program in agentcad agentcad_mcp; do
            makeWrapper ${native}/bin/$program $out/bin/$program --set AGENTCAD_PYTHON ${environment}/bin/python
          done
        '';
    in
    {
      packages = lib.genAttrs systems (system: { default = package nixpkgs.legacyPackages.${system}; });
    };
}
