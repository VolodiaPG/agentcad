from projects import empty, interrupted, lost, retained

CASES = [
    {"name": "no-project", "setup": empty, "argv": ["recover", "v1"]},
    {"name": "not-a-version", "setup": interrupted, "argv": ["recover", "below"]},
    {"name": "nested", "setup": interrupted, "argv": ["recover", "a/v1"]},
    {"name": "dot", "setup": interrupted, "argv": ["recover", "./v4_empty/"]},
    {"name": "missing", "setup": interrupted, "argv": ["recover", "v20"]},
    {"name": "link", "setup": interrupted, "argv": ["recover", "v10_link"]},
    {"name": "consistent", "setup": interrupted, "argv": ["recover", "v1_first"]},
    {"name": "no-step", "setup": interrupted, "argv": ["recover", "v4_empty"]},
    {"name": "corrupt", "setup": interrupted, "argv": ["recover", "v5_bad"]},
    {"name": "failed", "setup": interrupted, "argv": ["recover", "v6_fail"]},
    {"name": "shape", "setup": interrupted, "argv": ["recover", "v7_shape"]},
    {"name": "duplicate", "setup": interrupted, "argv": ["recover", "v8_a"]},
    {"name": "conflict", "setup": interrupted, "argv": ["recover", "v2_other"]},
    {"name": "flag", "setup": interrupted, "argv": ["recover", "v4_empty", "--experimental-changes"]},
    {"name": "guarded", "setup": retained, "argv": ["recover", "v1_first"]},
    {"name": "guarded-flag", "setup": retained, "argv": ["recover", "v1_first", "--experimental-changes"]},
    # Loading the STEP file needs the geometry area.
    {"name": "lost", "setup": lost, "argv": ["recover", "v3_lost"], "defer": True},
]
