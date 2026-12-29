from projects import (brep_input, broken, broken_cadquery, built, cad_inputs, cadquery, configured, configured_empty, empty, fresh,
                      guide_folder, in_the_way, latin1, latin1_only, noted, notes_only, only_claude, parent_project)

NO_CADQUERY = ('CadQuery compatibility is not installed. Install it with `pip install "agentcad[cadquery]"` in the same environment as agentcad, '
               "then run `agentcad daemon restart` if a daemon is running.")
CASES = []
for label, setup in (("empty", empty), ("fresh", fresh), ("cadquery", cadquery), ("configured", configured), ("noted", noted),
                     ("notes", notes_only), ("claude", only_claude), ("broken", broken), ("damaged", broken_cadquery),
                     ("configured-empty", configured_empty)):
    for argv in (["init"], ["init", "--force"], ["instructions", "show"], ["instructions", "install"], ["skill", "show"], ["skill", "install"]):
        CASES.append({"name": f"{label}-{'-'.join(a.strip('-') for a in argv)}", "setup": setup, "argv": argv})
for target in ("auto", "agents", "claude", "all"):
    for label, setup in (("empty", empty), ("noted", noted), ("claude", only_claude)):
        CASES.append({"name": f"target-{target}-{label}", "setup": setup, "argv": ["instructions", "install", "--target", target]})
CASES += [
    {"name": "init-name", "setup": empty, "argv": ["init", "--name", "my plate é"]},
    {"name": "init-empty-name", "setup": empty, "argv": ["init", "--name="]},
    {"name": "init-cadquery", "setup": empty, "argv": ["init", "--runtime", "cadquery"]},
    {"name": "init-build123d-force", "setup": cadquery, "argv": ["init", "--runtime", "build123d", "--force"]},
    {"name": "init-no-setup", "setup": empty, "argv": ["init", "--no-agent-setup"]},
    {"name": "init-inputs", "setup": cad_inputs, "argv": ["init"]},
    {"name": "init-brep", "setup": brep_input, "argv": ["init", "--build-dir", "out dir"]},
    {"name": "init-build-dir", "setup": empty, "argv": ["init", "--build-dir", "gen", "--name", "x"]},
    {"name": "init-build-dir-twice", "setup": built, "argv": ["init", "--build-dir", "."]},
    {"name": "init-below", "setup": parent_project, "argv": ["init"], "cwd": "below"},
    {"name": "init-built-force", "setup": built, "argv": ["init", "--force"]},
    {"name": "init-in-the-way", "setup": in_the_way, "argv": ["init"]},
    {"name": "init-guide-folder", "setup": guide_folder, "argv": ["init"]},
    {"name": "init-latin1", "setup": latin1_only, "argv": ["init"]},
    {"name": "init-latin1-skip", "setup": latin1_only, "argv": ["init", "--no-agent-setup"]},
    # Python also reads the encoding of the locale here.
    {"name": "init-latin1-locale", "setup": latin1_only, "argv": ["init"], "env": {"LC_ALL": "en_US.ISO8859-1"},
     "native": {"exit": 1, "status": "error", "reason": "instructions_encoding_error"}},
    # The Python of the cases has CadQuery, and this one has not.
    {"name": "init-cadquery-missing", "setup": empty, "argv": ["init", "--runtime", "cadquery"], "env": {"AGENTCAD_PYTHON": "/usr/bin/false"},
     "native": {"exit": 1, "status": "error", "message": NO_CADQUERY}},
    {"name": "install-latin1", "setup": latin1, "argv": ["instructions", "install"]},
    {"name": "install-latin1-agents", "setup": latin1, "argv": ["instructions", "install", "--target", "agents"]},
    # Python stops with a traceback when a guide file cannot be written.
    {"name": "install-guide-folder", "setup": guide_folder, "argv": ["instructions", "install"], "python_fails": True},
    {"name": "skill-in-the-way", "setup": in_the_way, "argv": ["skill", "install"], "python_fails": True},
    {"name": "show-cadquery", "setup": empty, "argv": ["instructions", "show", "--runtime", "cadquery"]},
    {"name": "skill-show-build123d", "setup": cadquery, "argv": ["skill", "show", "--runtime=build123d"]},
    {"name": "skill-group-build-dir", "setup": fresh, "argv": ["skill", "--build-dir", "gen", "install"]},
    {"name": "skill-configured-below", "setup": configured, "argv": ["skill", "install"], "cwd": "below"},
    {"name": "install-parent", "setup": parent_project, "argv": ["instructions", "install"], "cwd": "below"},
    {"name": "init-no-log", "setup": empty, "argv": ["init"], "env": {"AGENTCAD_NO_LOG": "1"}},
]
