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
      # The systems that have both a wheel of cadquery-ocp 7.8 and a current nixpkgs
      systems = [ "aarch64-darwin" "x86_64-linux" ];
      workspace = uv2nix.lib.workspace.loadWorkspace { workspaceRoot = ./.; };

      package = pkgs:
        let
          python = pkgs.python312;
          pythonSet = (pkgs.callPackage pyproject-nix.build.packages { inherit python; }).overrideScope
            (lib.composeManyExtensions [
              pyproject-build-systems.overlays.wheel
              (workspace.mkPyprojectOverlay { sourcePreference = "wheel"; })
              # OCP looks for the libraries of VTK in the folder beside its own, and in Nix each package has its own folder.
              (final: prev: {
                cadquery-ocp = prev.cadquery-ocp.overrideAttrs (old:
                  let packages = "${final.vtk}/${python.sitePackages}"; in
                  if pkgs.stdenv.hostPlatform.isDarwin then {
                    # a changed library needs a new signature
                    nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.darwin.sigtool ];
                    postFixup = ''
                      library=$(echo $out/${python.sitePackages}/OCP/OCP.*.so)
                      install_name_tool -add_rpath ${packages}/vtkmodules/.dylibs $library
                      codesign -f -s - $library
                    '';
                  } else {
                    preFixup = "addAutoPatchelfSearchPath ${packages}";
                  });
              })
            ]);
          # agentcad with its Python commands, and a Python that has agentcad and build123d. Nobody can add an extra to it
          # later, so it has `mcp`, which includes what `cloud` needs.
          environment = pythonSet.mkVirtualEnv "agentcad" { agentcad = [ "mcp" ]; };
          native = pkgs.callPackage ./rattle/package.nix {
            inherit (pkgs.darwin) sigtool;
            inherit (pythonSet) pillow;
            python3 = python;
          };
        in
        if !pkgs.stdenv.hostPlatform.isDarwin then environment else
        pkgs.symlinkJoin {
          name = "agentcad";
          paths = [ environment ];
          nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
          postBuild = ''
            rm $out/bin/agentcad
            makeWrapper ${native}/bin/agentcad $out/bin/agentcad --set AGENTCAD_PYTHON ${environment}/bin/python
          '';
          passthru = { inherit native environment; };
        };
    in
    {
      packages = lib.genAttrs systems (system: { default = package nixpkgs.legacyPackages.${system}; });
    };
}
