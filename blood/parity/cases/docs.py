import json
from pathlib import Path

from agentcad.commands.docs import get_sections
from projects import broken, broken_cadquery, cadquery, configured, configured_empty, empty, fresh, parent_project

CASES = []
for runtime, setup in (("build123d", fresh), ("cadquery", cadquery)):
    for section in get_sections(runtime):
        CASES.append({"name": f"{runtime}-{section}", "setup": setup, "argv": ["docs", section]})
CASES += [
    {"name": "empty", "setup": empty, "argv": ["docs"]},
    {"name": "fresh", "setup": fresh, "argv": ["docs"]},
    {"name": "cadquery", "setup": cadquery, "argv": ["docs"]},
    {"name": "configured", "setup": configured, "argv": ["docs"]},
    {"name": "configured-below", "setup": configured, "argv": ["docs", "workflow"], "cwd": "below"},
    {"name": "configured-empty", "setup": configured_empty, "argv": ["docs", "mcp"]},
    {"name": "parent", "setup": parent_project, "argv": ["docs", "preamble"], "cwd": "below"},
    {"name": "override", "setup": cadquery, "argv": ["docs", "--runtime", "build123d"]},
    {"name": "override-equals", "setup": fresh, "argv": ["docs", "--runtime=cadquery", "quickstart"]},
    {"name": "no-cadquery-examples", "setup": cadquery, "argv": ["docs", "examples"]},
    {"name": "unknown", "setup": empty, "argv": ["docs", "nope"]},
    {"name": "unknown-quote", "setup": cadquery, "argv": ["docs", "it's é"]},
    {"name": "empty-section", "setup": fresh, "argv": ["docs", ""]},
    {"name": "build-dir", "setup": fresh, "argv": ["docs", "--build-dir", "else", "install"]},
    {"name": "build-dir-runtime", "setup": cadquery, "argv": ["docs", "--build-dir", "."]},
    {"name": "broken", "setup": broken, "argv": ["docs", "parts"]},
    {"name": "damaged-manifest", "setup": broken_cadquery, "argv": ["docs", "schema"]},
]
