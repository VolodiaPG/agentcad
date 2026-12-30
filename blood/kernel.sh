#!/bin/bash
# Builds only the geometry library into build/bin, and copies Pillow's libraries to build/pillow. See build.sh.
# It uses only native/kernel, so Nix can keep its result when only the Blood sources change.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build/bin build/kernel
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
  if [ "$(uname)" = Darwin ]; then cp "$site"/.dylibs/*.dylib "$fresh/"; else cp "$site"/../pillow.libs/*.so* "$fresh/"; fi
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
