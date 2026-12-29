#!/bin/bash
# Makes the Python that all.sh compares with: reference.sh FOLDER. It needs uv.
#
# It holds build123d and a copy of the Python package, changed as reference.patch says. After a change to src/agentcad,
# the patch or blood-python/uv.lock, run this again on the same folder.
set -euo pipefail
repository=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$1"
folder=$(cd "$1" && pwd)
UV_PROJECT_ENVIRONMENT=$folder uv sync --quiet --project "$repository/blood-python" --frozen --group reference --no-install-package agentcad
copy=$(mktemp -d)
trap 'rm -r "$copy"' EXIT
tar cf - -C "$repository" --exclude __pycache__ pyproject.toml setup.py MANIFEST.in README.md src/agentcad blood/data | tar xf - -C "$copy"
patch --silent -p1 -d "$copy" < "$repository/blood/parity/reference.patch"
uv pip install --quiet --python "$folder/bin/python" --no-deps --reinstall "$copy"
# The comparisons use OpenCascade directly too, by the names of version 7.
echo 'import agentcad.occt8' > "$("$folder/bin/python" -c 'import site; print(site.getsitepackages()[0])')/agentcad_occt8.pth"
