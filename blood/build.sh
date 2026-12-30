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
./programs.sh "$@"
./kernel.sh
