# The native program for Nix, for Macs with Apple silicon. ../flake.nix adds the Python package to it.
#
#   bin/agentcad, bin/libagentcad_kernel.dylib   what build.sh makes
#   pillow                                       the libraries that draw the labels. The kernel looks for them there.
{ lib, stdenv, fetchurl, cmake, ninja, perl, python3, sigtool, curl, apple-sdk_26, pillow }:
let
  # The compiler of the release that package.blood names. To move to another one, change the version and the hash here
  # and `toolchain` there.
  compiler = stdenv.mkDerivation rec {
    pname = "blood";
    version = "0.0.26";
    src = fetchurl {
      url = "https://github.com/anomalyco/blood/releases/download/v${version}/blood-${version}-macos-arm64.tar.gz";
      sha256 = "d057a989731a975d68da322a5cee546b72dff5a0553ae9a7df0bf3cdbe2bf028";
    };
    sourceRoot = ".";
    dontConfigure = true;
    dontBuild = true;
    # The compiler finds its library beside its own file, so all files stay together.
    installPhase = ''
      mkdir -p $out/bin $out/toolchain
      cp -Rp . $out/toolchain/
      ln -s $out/toolchain/blood $out/bin/blood
    '';
    dontFixup = true; # the files are signed
  };

  opencascade = stdenv.mkDerivation {
    pname = "agentcad-opencascade";
    version = "7.8.1";
    # the two downloads of opencascade.sh, which compares their hashes too
    occt = fetchurl {
      url = "https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V7_8_1.tar.gz";
      sha256 = "7321af48c34dc253bf8aae3f0430e8cb10976961d534d8509e72516978aa82f5";
    };
    rapidjson = fetchurl {
      url = "https://github.com/Tencent/rapidjson/archive/ab1842a2dae061284c0a62dca1cc6d5e7e37e346.tar.gz";
      sha256 = "39f96f17b40f7201042c9b45d6444cb7eae1b7adfb7455412a86f6140450d32d";
    };
    dontUnpack = true;
    dontConfigure = true;
    nativeBuildInputs = [ cmake ninja perl ];
    buildPhase = ''
      cp ${./opencascade.sh} opencascade.sh
      mkdir -p build/opencascade.work
      cp $occt build/opencascade.work/occt.tgz
      cp $rapidjson build/opencascade.work/rapidjson.tgz
      bash opencascade.sh $NIX_BUILD_CORES
    '';
    installPhase = "mv build/opencascade $out";
  };
in
stdenv.mkDerivation {
  pname = "agentcad-native";
  inherit ((lib.importTOML ../pyproject.toml).project) version;
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [ ./base ./build.sh ./data ./embed.sh ./native ./package.blood ./src ];
  };
  nativeBuildInputs = [ compiler python3 sigtool ];
  # Of curl only the header is used: the program loads the libcurl of macOS.
  buildInputs = [ apple-sdk_26 curl ];
  BLOOD_TOOLCHAIN = "local";
  BLOOD_OFFLINE = "1";
  OPENCASCADE = opencascade;
  dontConfigure = true;
  buildPhase = ''
    export HOME=$TMPDIR # the compiler keeps its cache there
    mkdir build
    cp -r ${pillow}/${python3.sitePackages}/PIL/.dylibs build/pillow
    bash build.sh agentcad
  '';
  installPhase = ''
    install -D -t $out/bin build/bin/agentcad build/bin/libagentcad_kernel.dylib
    cp -r build/pillow $out/pillow
  '';
  dontFixup = true; # both files are signed
  doInstallCheck = true;
  installCheckPhase = "$out/bin/agentcad --help > /dev/null";
  passthru = { inherit compiler opencascade; };
}
