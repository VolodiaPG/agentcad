from projects import built, configured, empty, fresh, legacy_parts

CASES = [
    {"name": "no-project", "setup": empty, "argv": ["parts", "list", "1"]},
    {"name": "no-version", "setup": fresh, "argv": ["parts", "list", "current"]},
    {"name": "number", "setup": built, "argv": ["parts", "list", "1"]},
    {"name": "vn", "setup": built, "argv": ["parts", "list", "v2"]},
    {"name": "label", "setup": built, "argv": ["parts", "list", "first"]},
    {"name": "path", "setup": built, "argv": ["parts", "list", "v1_first/"]},
    {"name": "current", "setup": built, "argv": ["parts", "list", "current"]},
    {"name": "latest", "setup": built, "argv": ["parts", "list", "latest"], "cwd": "below"},
    {"name": "unknown", "setup": built, "argv": ["parts", "list", "nope"]},
    {"name": "configured", "setup": configured, "argv": ["parts", "list", "1"]},
    {"name": "show-missing", "setup": built, "argv": ["parts", "show", "1", "nope"]},
    {"name": "legacy", "setup": legacy_parts, "argv": ["parts", "list", "1"]},
    {"name": "legacy-show", "setup": legacy_parts, "argv": ["parts", "show", "1", "0"]},
    {"name": "legacy-alias", "setup": legacy_parts, "argv": ["parts", "show", "1", "part_0"]},
    {"name": "legacy-missing", "setup": legacy_parts, "argv": ["parts", "show", "1", "zz"]},
    {"name": "no-meta", "setup": legacy_parts, "argv": ["parts", "list", "2"]},
]
