#!/bin/bash
# Builds the native programs into build/bin: build.sh [PROGRAM...] (default: all three)
#
#   agentcad       the command line
#   agentcad_mcp   the MCP server
#   probes         library functions that no command reaches, for the comparisons in parity/
#
#   PYTHON         a Python with Pillow (default: python3), whose FreeType the first build copies
#   OPENCASCADE    the geometry library that opencascade.sh made (default: build/opencascade)
#
# The Blood compiler has to be on PATH as `blood`. package.blood names its version. On Linux it needs clang and lld too.
# Run opencascade.sh once before this.
set -euo pipefail
cd "$(dirname "$0")"
[ $# -gt 0 ] || set -- agentcad agentcad_mcp probes
mkdir -p build/bin build/kernel
# Blood's default for Linux needs a CPU with AVX2. The programs run on every x86_64 CPU without it.
[ "$(uname)" = Darwin ] || export BLOOD_CPU=${BLOOD_CPU:-generic}
./embed.sh
for program in "$@"; do
  blood build "$program.main" --release -o "build/bin/$program" > "build/$program.log" 2>&1 || { cat "build/$program.log" >&2; exit 1; }
done

export occt=${OPENCASCADE:-build/opencascade}
[ -f "$occt/done" ] || { echo "No geometry library: run ./opencascade.sh once." >&2; exit 1; }
if [ "$(uname)" = Darwin ]; then
  library=build/bin/libagentcad_kernel.dylib flags="-arch arm64" jobs=${NIX_BUILD_CORES:-$(sysctl -n hw.ncpu)}
else
  library=build/bin/libagentcad_kernel.so flags="-fPIC -ffunction-sections -fdata-sections" jobs=${NIX_BUILD_CORES:-$(nproc)}
fi
export flags
# Labels are drawn with Pillow's own FreeType, which gives the same pixels as Python.
if [ ! -d build/pillow ]; then
  site=$("${PYTHON:-python3}" -c 'import importlib.util, pathlib; print(pathlib.Path(importlib.util.find_spec("PIL").origin).parent)')
  fresh=$(mktemp -d build/pillow.XXXXXX)
  if [ "$(uname)" = Darwin ]; then cp "$site"/.dylibs/*.dylib "$fresh/"; else
    cp "$site"/../pillow.libs/*.so* "$fresh/"
    (cd "$fresh" && ln -s libfreetype-*.so* libfreetype.so.6) # the wheel adds a hash to the name
  fi
  mv "$fresh" build/pillow 2> /dev/null || rm -r "$fresh"
fi
# Files that didn't change since the last build keep their object.
newest=$(ls -t native/kernel/*.hpp | head -1)
for source in native/kernel/*.cpp; do
  object=build/kernel/$(basename "$source" .cpp).o
  [ "$object" -nt "$source" ] && [ "$object" -nt "$newest" ] || printf '%s\0%s\0' "$source" "$object"
done | xargs -0 -n 2 -P "$jobs" sh -c 'clang++ -std=c++17 -O2 $flags -Wall -isystem "$occt/include" -c "$1" -o "$2"' compile
[ ! -f "$library" ] || [ -n "$(find build/kernel -name '*.o' -newer "$library")" ] || exit 0
if [ "$(uname)" = Darwin ]; then
  clang++ $flags -dynamiclib build/kernel/*.o "$occt"/lib/*.a "$occt"/lib/*.a -Wl,-dead_strip \
    -framework AppKit -framework OpenGL -framework IOKit -framework CoreFoundation -lobjc -lz \
    -Wl,-exported_symbol,_agentcad_kernel_call -Wl,-exported_symbol,_agentcad_kernel_free \
    -install_name @rpath/libagentcad_kernel.dylib -Wl,-rpath,@loader_path/.. -o "$library.new" 2> build/link.log ||
    { grep -v 'duplicate' build/link.log >&2; exit 1; }
  codesign -f -s - "$library.new" 2> /dev/null
else
  echo '{ global: agentcad_kernel_call; agentcad_kernel_free; local: *; };' > build/kernel.map
  clang++ -shared build/kernel/*.o -Wl,--start-group "$occt"/lib/*.a -Wl,--end-group -Wl,--gc-sections -Wl,--no-undefined -Wl,-s \
    -Wl,--version-script=build/kernel.map -lGL -lX11 -lcrypto -lz -ldl -lpthread -o "$library.new"
fi
mv "$library.new" "$library"
