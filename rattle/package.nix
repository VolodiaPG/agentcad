# The native program for Nix, for Macs with Apple silicon. ../flake.nix adds the Python package to it.
#
#   bin/agentcad, bin/libagentcad_kernel.dylib   what `build.sh --release` makes
#   pillow                                       the libraries that draw the labels. The kernel looks for them there.
{ lib, stdenv, fetchurl, fetchFromGitHub, cmake, ninja, perl, python3, sigtool, curl, apple-sdk_26, pillow }:
let
  # The compiler: the program of a release, and the scripts and libraries of the commit that it was built from.
  # To move to another release, change the tag, the commit and the four hashes.
  asset = name: sha256: fetchurl {
    url = "https://github.com/punnerud/rattle-mpe/releases/download/rattle-native-aarch64-macos-2026-12-23c/${name}";
    inherit sha256;
  };
  compiler = stdenv.mkDerivation {
    pname = "rattle-mpe";
    version = "2026-12-23c";
    src = fetchFromGitHub {
      owner = "punnerud";
      repo = "rattle-mpe";
      rev = "829049f4783e6d992f432281b771d640813e58c6";
      sparseCheckout = [ "rattle/tools/rattle-mac" "rattle/tools/prove" "rattle/library" "rattle/compiler/backend/runtime" ];
      hash = "sha256-cYgy8WLleR3rftxYuYCYEmGruPSaNRcLrqkUKx0dSjA=";
    };
    program = asset "rattle-aarch64-macos" "677212a97f3b88f313e2a7e5ba79e8b1e96b82fb20c859692965f210bb2c26e1";
    # `build.sh --release` compares the compiler with these two
    info = asset "BUILDINFO" "3db402c6735b22157a0adea5e9f0bd1a3f5db369b8a11722866b8fdde72b39de";
    sums = asset "SHA256SUMS" "ba2db0413905214556d4690e87012d4e815a0283781bbd68f7581259bcf1af6c";
    dontBuild = true;
    # Nix has its own stat, and its codesign can sign but can't check. macOS doesn't start a program with a bad
    # signature, so the program below is started once instead.
    installPhase = ''
      install -D -m 755 $program $out/bin/rattle
      install -D -m 644 $info $out/share/rattle/quick/BUILDINFO
      install -D -m 644 $sums $out/share/rattle/quick/SHA256SUMS
      cp -r rattle $out/rattle
      substituteInPlace $out/rattle/tools/rattle-mac/large-link.sh \
        --replace-fail "/usr/bin/stat -L -f %z" "stat -L -c %s"
      substituteInPlace $out/rattle/tools/rattle-mac/build.sh \
        --replace-fail 'codesign -v "$out" || die "codesign rejected $out"' ""
    '';
    dontFixup = true; # it would change the compiler, and then the hash is another one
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
    fileset = lib.fileset.unions [ ./build.sh ./native ./programs ./proved ./src ];
  };
  nativeBuildInputs = [ compiler perl python3 sigtool ];
  # The compiler's runtime needs a newer SDK than the default. Of curl only the header is used: the program loads the
  # libcurl of macOS.
  buildInputs = [ apple-sdk_26 curl ];
  RATTLE_SRC = compiler;
  dontConfigure = true;
  buildPhase = ''
    export RATTLE_STORE=$TMPDIR/store
    mkdir build
    ln -s ${opencascade} build/opencascade
    cp -r ${pillow}/${python3.sitePackages}/PIL/.dylibs build/pillow
    bash build.sh --release
  '';
  installPhase = ''
    install -D -t $out/bin build/agentcad/agentcad build/agentcad/libagentcad_kernel.dylib
    cp -r build/pillow $out/pillow
  '';
  dontFixup = true; # both files are signed
  doInstallCheck = true;
  installCheckPhase = "$out/bin/agentcad --help > /dev/null";
  passthru = { inherit compiler opencascade; };
}
