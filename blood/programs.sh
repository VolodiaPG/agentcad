#!/bin/bash
# Builds only the Blood programs into build/bin: programs.sh PROGRAM... See build.sh.
# It doesn't use native/kernel or OpenCascade, so Nix can build the programs without them.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build/bin
# Blood's default for Linux needs a CPU with AVX2. The programs run on every x86_64 CPU without it.
[ "$(uname)" = Darwin ] || export BLOOD_CPU=${BLOOD_CPU:-generic}
./embed.sh
for program in "$@"; do
  blood build "$program.main" --release -o "build/bin/$program" > "build/$program.log" 2>&1 || { cat "build/$program.log" >&2; exit 1; }
done
