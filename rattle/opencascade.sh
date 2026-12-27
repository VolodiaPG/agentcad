#!/bin/bash
# Builds OpenCascade 7.8.1, the version that build123d 0.10 uses, as static libraries in build/opencascade.
# It takes about 10 minutes on 4 cores and needs cmake, ninja and 1 GB of disk. Run it once: opencascade.sh [JOBS]
#
# The Python wheel has the same code in 50 shared libraries. Loading those takes 150 ms in every command, and one
# library with only the needed parts loads in 5 ms.
set -euo pipefail
cd "$(dirname "$0")"
out=$PWD/build/opencascade
[ ! -f "$out/done" ] || { echo "$out is complete. Remove it to build it again."; exit 0; }
work=$PWD/build/opencascade.work
mkdir -p "$work" && cd "$work"
fetch() {
  [ -f "$1.tgz" ] || curl -fsSL -o "$1.tgz" "$2"
  echo "$3  $1.tgz" | shasum -a 256 -c - > /dev/null || { echo "$1.tgz has another content than expected" >&2; exit 1; }
  mkdir -p "$1" && tar xzf "$1.tgz" -C "$1" --strip-components 1
}
fetch occt https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V7_8_1.tar.gz 7321af48c34dc253bf8aae3f0430e8cb10976961d534d8509e72516978aa82f5
# The commit prints numbers in GLB files with the same digits as the wheel. Version 1.1.0 doesn't.
fetch rapidjson https://github.com/Tencent/rapidjson/archive/ab1842a2dae061284c0a62dca1cc6d5e7e37e346.tar.gz 39f96f17b40f7201042c9b45d6444cb7eae1b7adfb7455412a86f6140450d32d
# INSTALL_DIR only matters to `cmake --install`, which would write to /usr/local. Nothing here runs it.
cmake -G Ninja -S occt -B objects -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_BUILD_TYPE=Release -DBUILD_LIBRARY_TYPE=Static \
  -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 -DCMAKE_CXX_FLAGS=-w -DINSTALL_DIR="$work/unused" \
  -DBUILD_MODULE_Draw=OFF -DBUILD_MODULE_DETools=OFF -DBUILD_DOC_Overview=OFF \
  -DUSE_FREETYPE=OFF -DUSE_TK=OFF -DUSE_FREEIMAGE=OFF -DUSE_VTK=OFF -DUSE_TBB=OFF \
  -DUSE_RAPIDJSON=ON -D3RDPARTY_RAPIDJSON_DIR="$work/rapidjson" -D3RDPARTY_RAPIDJSON_INCLUDE_DIR="$work/rapidjson/include" > cmake.log
nice ninja -C objects -j "${1:-4}" > ninja.log || { grep -m 5 -E 'error:|FAILED' ninja.log >&2; exit 1; }
mkdir -p "$out/lib" "$out/include"
cp objects/mac64/clang/lib/*.a "$out/lib/"
find occt/src -type f \( -name '*.hxx' -o -name '*.lxx' -o -name '*.gxx' -o -name '*.h' \) -exec cp {} "$out/include/" \;
touch "$out/done"
cd .. && rm -rf "$work"
echo "built $out"
