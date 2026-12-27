"""`agentcad run` with revisions and retry keys. They make random IDs, so `parity/masked_compare.py` runs these cases."""
from projects import one_version, scripted

X = ["--experimental-changes", "--no-view"]
KEYED = ["run", "part.py", "--label", "v2", "--idempotency-key", "k1", *X]
FAILING = ["run", "failing.py", "--label", "v1", "--idempotency-key", "k2", *X]
CASES = [
    {"name": "staged", "setup": one_version, "argv": ["run", "part.py", "--label", "v2", "--stage", *X]},
    {"name": "deferred", "setup": one_version, "argv": ["run", "part.py", "--label", "v2", "--defer-checks", *X]},
    {"name": "keyed", "setup": one_version, "argv": KEYED},
    {"name": "replay", "setup": one_version, "before": [KEYED], "argv": KEYED},
    {"name": "status", "setup": one_version, "before": [KEYED], "argv": ["run", "--idempotency-key", "k1", "--status", "--experimental-changes"]},
    {"name": "other-options", "setup": one_version, "before": [KEYED], "argv": [*KEYED, "--params", "width=9"]},
    {"name": "failing", "setup": scripted, "argv": FAILING},
    {"name": "failing-replay", "setup": scripted, "before": [FAILING], "argv": FAILING},
]
for case in CASES:
    case["close"] = 1e-6
