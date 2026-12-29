#!/bin/bash
# Makes the Python that all.sh compares with: reference.sh FOLDER
#
#   PYTHON   a Python 3.12 (default: python3.12)
#
# It has the version of OpenCascade that the native program contains. The Python package itself asks for an older one, and
# the two make slightly different triangles. occt8.py lets the package run on the newer one.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
"${PYTHON:-python3.12}" -m venv "$1"
"$1/bin/pip" install --quiet --disable-pip-version-check --no-deps -r "$here/reference.txt"
# The agentcad of this checkout. Its answers hold the version that pip notes.
"$1/bin/pip" install --quiet --disable-pip-version-check --no-deps -e "$here/../.."
site=$("$1/bin/python" -c 'import site; print(site.getsitepackages()[0])')
cp "$here/occt8.py" "$site/agentcad_occt8.py"
echo 'import agentcad_occt8' > "$site/agentcad_occt8.pth"
