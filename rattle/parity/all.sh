#!/bin/bash
# Runs every comparison with the Python agentcad, and prints the failures and a total for each: all.sh [PROGRAM]
#
#   PROGRAM   the native program (default: build/agentcad/agentcad). Compare the release build.
#   PYTHON    a Python that has agentcad's dependencies (default: python3)
set -uo pipefail
cd "$(dirname "$0")"
export AGENTCAD_NATIVE=${1:-$PWD/../build/agentcad/agentcad}
python=${PYTHON:-python3}
"$AGENTCAD_NATIVE" --help > /dev/null || { echo "Can't run $AGENTCAD_NATIVE" >&2; exit 1; }
for file in cases/*.py; do
  [ "$file" = cases/embedded.py ] && continue # a helper of other cases
  name=$(basename "$file" .py)
  printf '== %s\n' "$name"
  case $name in
    import|run_keys) "$python" masked_compare.py "$file" ;;
    history_interop|viewer_server) "$python" "$file" ;; # these have a program of their own
    *) "$python" compare.py "$file" ;;
  esac 2>&1 | grep -v '^ok'
done
