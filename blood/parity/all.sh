#!/bin/bash
# Runs every comparison with the Python agentcad and prints the failures and a total for each: all.sh [NAME[:PARTS]...]
#
#   NAME              a file of this folder or of cases/, such as `run`. `run:3` cuts its cases in three parts that run
#                     side by side. The default is everything.
#   JOBS              how many comparisons run at once (default: 6)
#   PYTHON            the Python that reference.sh made (default: python3)
#   AGENTCAD_NATIVE   the native program (default: build/bin/agentcad)
set -uo pipefail
python=$(command -v "${PYTHON:-python3}") || { echo "Can't run ${PYTHON:-python3}" >&2; exit 1; }
[[ $python == /* ]] || python=$PWD/$python
export python
cd "$(dirname "$0")"
export AGENTCAD_NATIVE=${AGENTCAD_NATIVE:-$PWD/../build/bin/agentcad} AGENTCAD_SOFTWARE_RENDERING=1
export LIBGL_ALWAYS_SOFTWARE=1 # On Linux, Mesa draws for both programs.
"$AGENTCAD_NATIVE" --help > /dev/null || { echo "Can't run $AGENTCAD_NATIVE" >&2; exit 1; }
[ $# -gt 0 ] || set -- import:6 inspect_cmd:4 diff:4 run:3 render:3 check_spec:2 measure:2 usage:2 export:2 view:2 geom_api:7 images \
  geom_meshes import_retry context setup docs feedback changes recover run_keys view_geometry parts review promote account cloud \
  history_interop viewer_server mcp drawing technical_drawings slicer step_cache answer_cache cloud_secrets tls image_operations formats daemon

compare() {
  local name=${1%%:*} part=${1#*:} out
  case $name in
    import|run_keys) out=$("$python" masked_compare.py "cases/$name.py" --part "$part" 2>&1) ;;
    history_interop|viewer_server) out=$("$python" "cases/$name.py" 2>&1) ;;  # these have a program of their own
    geom_api)
      local probes=(assembly vertices faces_legacy markers kernel_profile roundtrip bounded)
      out=$("$python" geom_api.py $(for i in "${!probes[@]}"; do ((i % ${part#*/} == ${part%/*})) && echo "${probes[i]}"; done) 2>&1) ;;
    cloud_secrets) out=$("$python" cloud_secrets.py "$AGENTCAD_NATIVE" 2>&1) ;;
    *) if [ -f "cases/$name.py" ]; then out=$("$python" compare.py "cases/$name.py" --part "$part" 2>&1); else out=$("$python" "$name.py" 2>&1); fi ;;
  esac
  local status=$?
  printf '== %s: %s\n' "$1" "$([ $status = 0 ] && echo "$out" | tail -1 || echo failed)"
  [ $status = 0 ] || echo "$out" | grep -vE '^(ok|skip) '
  return $status
}
export -f compare
for argument in "$@"; do
  count=1
  [[ $argument == *:* ]] && count=${argument#*:}
  for ((i = 0; i < count; i++)); do echo "${argument%%:*}:$i/$count"; done
done | xargs -P "${JOBS:-6}" -I{} bash -c 'compare {}'
