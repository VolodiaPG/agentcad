# The native program for Nix, for Macs with Apple silicon and x86_64 Linux. ../flake.nix adds the Python that runs the scripts.
#
#   bin/agentcad, bin/agentcad_mcp, bin/libagentcad_kernel.*   what build.sh makes. The library is a link to its own package.
#   pillow                                   the libraries that draw the labels. The kernel looks for them there.
{ lib, stdenv, fetchurl, runCommand, cmake, ninja, perl, python3, curl, pillow, zlib
, sigtool, apple-sdk_26 # only for macOS
, llvmPackages, patchelf, libGL, libx11, openssl # only for Linux
}:
let
  inherit (stdenv.hostPlatform) isDarwin system;
  inherit ((lib.importTOML ../pyproject.toml).project) version;

  # The compiler of the release that package.blood names. To move to another one, change the version and the hashes here
  # and `toolchain` there.
  compiler = stdenv.mkDerivation rec {
    pname = "blood";
    version = "0.0.26";
    src = fetchurl {
      aarch64-darwin = {
        url = "https://github.com/anomalyco/blood/releases/download/v${version}/blood-${version}-macos-arm64.tar.gz";
        sha256 = "d057a989731a975d68da322a5cee546b72dff5a0553ae9a7df0bf3cdbe2bf028";
      };
      x86_64-linux = {
        url = "https://github.com/anomalyco/blood/releases/download/v${version}/blood-${version}-linux-x86_64.tar.gz";
        sha256 = "48d8559540831112ae35d5699db990eec5176566eee8e3ac29505fd34e62c1e6";
      };
    }.${system};
    unpackPhase = "mkdir toolchain && tar xzf $src -C toolchain"; # the archive has no folder of its own
    dontConfigure = true;
    dontBuild = true;
    # The compiler finds its library beside its own file, so all files stay together.
    installPhase = ''
      mkdir -p $out/bin
      cp -Rp toolchain $out/
      ln -s $out/toolchain/blood $out/bin/blood
    '' + lib.optionalString (!isDarwin) ''
      patchelf --set-interpreter ${stdenv.cc.bintools.dynamicLinker} --set-rpath ${lib.getLib stdenv.cc.libc}/lib $out/toolchain/blood
    '';
    nativeBuildInputs = lib.optional (!isDarwin) patchelf;
    dontFixup = true; # the files are signed on macOS, and Blood compares the hashes of its library
  };

  opencascade = stdenv.mkDerivation {
    pname = "agentcad-opencascade";
    version = "8.0.1";
    # the two downloads of opencascade.sh, which compares their hashes too
    occt = fetchurl {
      url = "https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V8_0_1.tar.gz";
      sha256 = "0d6913eae4bcc09a3653ceced6dda1aec11c35a1513d4c06762c9b002092c68a";
    };
    rapidjson = fetchurl {
      url = "https://github.com/Tencent/rapidjson/archive/ab1842a2dae061284c0a62dca1cc6d5e7e37e346.tar.gz";
      sha256 = "39f96f17b40f7201042c9b45d6444cb7eae1b7adfb7455412a86f6140450d32d";
    };
    dontUnpack = true;
    dontConfigure = true;
    nativeBuildInputs = [ cmake ninja perl ] ++ lib.optional (!isDarwin) llvmPackages.clang;
    buildInputs = lib.optionals (!isDarwin) [ libGL libx11 ];
    buildPhase = ''
      cp ${./opencascade.sh} opencascade.sh
      mkdir -p build/opencascade.work
      cp $occt build/opencascade.work/occt.tgz
      cp $rapidjson build/opencascade.work/rapidjson.tgz
      bash opencascade.sh $NIX_BUILD_CORES
    '';
    installPhase = "mv build/opencascade $out";
  };

  # The geometry library. It has its own derivation and no version, so a change of only the Blood sources doesn't build it again.
  kernel = stdenv.mkDerivation {
    name = "agentcad-kernel";
    src = lib.fileset.toSource {
      root = ./.;
      fileset = lib.fileset.unions [ ./kernel.sh ./native/kernel ];
    };
    nativeBuildInputs = [ python3 ] ++ (if isDarwin then [ sigtool ] else [ llvmPackages.clang llvmPackages.bintools ]);
    buildInputs = [ zlib ] ++ (if isDarwin then [ apple-sdk_26 ] else [ libGL libx11 openssl ]);
    OPENCASCADE = opencascade;
    dontConfigure = true;
    buildPhase = "PYTHONPATH=${pillow}/${python3.sitePackages} bash kernel.sh";
    # The library contains the needed parts of OpenCascade, so nothing else refers to its folder. Without the file in
    # nix-support, the garbage collector deletes that folder, and the next change here compiles OpenCascade again.
    installPhase = ''
      install -D -t $out/bin build/bin/libagentcad_kernel.*
      cp -r build/pillow $out/pillow
      mkdir $out/nix-support
      echo ${opencascade} > $out/nix-support/opencascade
    '';
    dontFixup = true; # on macOS the library is signed
  };

  # The programs, without the geometry library that they load when they need it
  programs = stdenv.mkDerivation {
    pname = "agentcad-programs";
    inherit version;
    src = lib.fileset.toSource {
      root = ./.;
      fileset = lib.fileset.unions [ ./base ./data ./embed.sh (lib.fileset.fileFilter (file: file.hasExt "c") ./native) ./package.blood ./programs.sh ./src ];
    };
    nativeBuildInputs = [ compiler ] ++ lib.optionals (!isDarwin) [ llvmPackages.clang llvmPackages.bintools patchelf ];
    # On macOS only the header of curl is used: the program loads the libcurl of the system.
    buildInputs = [ curl ] ++ lib.optional isDarwin apple-sdk_26;
    # Blood looks for a clang without the wrapper of Nix, and that one finds no headers.
    BLOOD_CC = if isDarwin then null else "${llvmPackages.clang}/bin/clang";
    BLOOD_TOOLCHAIN = "local";
    BLOOD_OFFLINE = "1";
    dontConfigure = true;
    buildPhase = ''
      export HOME=$TMPDIR # the compiler keeps its cache there
      bash programs.sh agentcad agentcad_mcp
    '';
    installPhase = ''
      install -D -t $out/bin build/bin/agentcad build/bin/agentcad_mcp
    '' + lib.optionalString (!isDarwin) ''
      patchelf --add-rpath ${lib.getLib curl}/lib $out/bin/agentcad $out/bin/agentcad_mcp # they load libcurl when they need it
    '';
    dontFixup = true; # on macOS the programs are signed
    doInstallCheck = true;
    installCheckPhase = "$out/bin/agentcad --help > /dev/null";
  };
in
# The programs look for the library beside their own file, with links followed, so they are copies. The files in nix-support
# keep the separate results from the garbage collector.
runCommand "agentcad-native-${version}" { passthru = { inherit compiler kernel opencascade programs; }; } ''
  mkdir -p $out/bin $out/nix-support
  cp ${programs}/bin/* $out/bin/
  ln -s ${kernel}/bin/libagentcad_kernel.* $out/bin/
  ln -s ${kernel}/pillow $out/pillow
  echo ${programs} > $out/nix-support/programs
''
