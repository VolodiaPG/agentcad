from projects import broken, built, cadquery, checked, checked_twice, commented, configured, damaged, empty, fresh, lost, planted, retained, reviewed

CASES = [
    {"name": "no-project", "setup": empty, "argv": ["context"]},
    {"name": "fresh", "setup": fresh, "argv": ["context"]},
    {"name": "cadquery", "setup": cadquery, "argv": ["context"]},
    {"name": "built", "setup": built, "argv": ["context"]},
    {"name": "from-below", "setup": built, "argv": ["context"], "cwd": "below"},
    # A corrupt meta.json raises JSONDecodeError in commands/context.py, though `context` is what reports the damage.
    {"name": "damaged", "setup": damaged, "argv": ["context"], "python_fails": True},
    {"name": "damaged-below", "setup": damaged, "argv": ["context"], "cwd": "below", "python_fails": True},
    {"name": "lost", "setup": lost, "argv": ["context"]},
    {"name": "checked", "setup": checked, "argv": ["context"]},
    {"name": "configured", "setup": configured, "argv": ["context"]},
    {"name": "configured-below", "setup": configured, "argv": ["context"], "cwd": "below"},
    {"name": "other-root", "setup": built, "argv": ["context", "--build-dir", "elsewhere"]},
    {"name": "other-root-no-project", "setup": empty, "argv": ["context", "--build-dir", "else where"]},
    {"name": "same-root", "setup": built, "argv": ["context", "--build-dir=."]},
    {"name": "broken", "setup": broken, "argv": ["context"]},
    {"name": "no-log", "setup": built, "argv": ["context"], "env": {"AGENTCAD_NO_LOG": "1"}},
    {"name": "help", "setup": empty, "argv": ["context", "--help"]},
    {"name": "help-nested", "setup": empty, "argv": ["cloud", "billing", "top-up", "--help"]},
    {"name": "help-then-unknown", "setup": empty, "argv": ["context", "--help", "--nope"]},
    {"name": "unknown-option", "setup": empty, "argv": ["context", "--nope"]},
    {"name": "reviewed", "setup": reviewed, "argv": ["context"]},
    {"name": "experimental", "setup": built, "argv": ["context", "--experimental-changes"]},
    {"name": "retained", "setup": retained, "argv": ["context", "--experimental-changes"]},
    {"name": "retained-plain", "setup": retained, "argv": ["context"]},
    {"name": "commented", "setup": commented, "argv": ["context"]},
    {"name": "checked-twice", "setup": checked_twice, "argv": ["context"]},
    # The project's own files must not stand in for modules, in either program.
    {"name": "planted", "setup": planted, "argv": ["context"]},
]
