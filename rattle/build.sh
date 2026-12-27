#!/bin/bash
# Builds a program of programs/ into build/NAME/: build.sh [NAME] [--release] (default: agentcad).
#
#   --release    compile all sources at once with the compiler's Quick mode. That takes minutes, and the program uses
#                about a tenth of the CPU time. The default compiles changed crates only, without optimization.
#   RATTLE_SRC   a checkout of github.com/punnerud/rattle-mpe, for tools/rattle-mac. Its compiler has to be on PATH.
#   PYTHON       a Python with Pillow (default: python3), whose FreeType the first build copies.
#
# Run opencascade.sh once before this. Without it the geometry library isn't built.
#
# programs/NAME/program.crates lists the program's crates. programs/NAME/kernel.txt lists its files of native/kernel/;
# without it the geometry library has them all.
set -euo pipefail
cd "$(dirname "$0")"
name=agentcad mode=()
for argument in "$@"; do case $argument in --release) mode=(--quick) ;; *) name=$argument ;; esac; done
out=build/$name
mkdir -p "$out/kernel"
: "${RATTLE_SRC:?set RATTLE_SRC to a checkout of github.com/punnerud/rattle-mpe}"
"$(command -v bash)" "$RATTLE_SRC/rattle/tools/rattle-mac/build.sh" "programs/$name/program.crates" -o "$out/$name" --work "$out/work" ${mode[@]+"${mode[@]}"} 2> "$out/build.log" ||
  { grep -vE 'rattle-mac: (phase|store|library bundle|rattle )' "$out/build.log" >&2; exit 1; }
occt=build/opencascade
[ -f "$occt/done" ] || { echo "No geometry library: run ./opencascade.sh once." >&2; exit 0; }

if [ -f "programs/$name/kernel.txt" ]; then sources="$(cat "programs/$name/kernel.txt") exit.cpp"; else sources=$(cd native/kernel && ls *.cpp); fi
# Labels are drawn with Pillow's own FreeType, which gives the same pixels as Python.
if [ ! -d build/pillow ]; then
  site=$("${PYTHON:-python3}" -c 'import importlib.util, pathlib; print(pathlib.Path(importlib.util.find_spec("PIL").origin).parent)')
  fresh=$(mktemp -d build/pillow.XXXXXX)
  cp "$site"/.dylibs/*.dylib "$fresh/" && { mv "$fresh" build/pillow 2> /dev/null || rm -r "$fresh"; }
fi
objects=()
for source in $sources; do
  object=$out/kernel/${source%.cpp}.o
  newest=$(ls -t "native/kernel/$source" native/kernel/*.hpp | head -1)
  if [ ! "$object" -nt "$newest" ]; then
    clang++ -std=c++17 -O2 -arch arm64 -Wall -isystem "$occt/include" -c "native/kernel/$source" -o "$object"
  fi
  objects+=("$object")
done
library=$out/libagentcad_kernel.dylib
clang++ -arch arm64 -dynamiclib "${objects[@]}" "$occt"/lib/*.a "$occt"/lib/*.a -Wl,-dead_strip \
  -framework AppKit -framework OpenGL -framework IOKit -framework CoreFoundation -lobjc -lz \
  -Wl,-exported_symbol,_agentcad_kernel_call -Wl,-exported_symbol,_agentcad_kernel_free \
  -install_name @rpath/libagentcad_kernel.dylib -Wl,-rpath,@loader_path/.. -o "$library.new" 2> "$out/link.log" ||
  { grep -v 'duplicate' "$out/link.log" >&2; exit 1; }
codesign -f -s - "$library.new" 2> /dev/null
mv "$library.new" "$library"
