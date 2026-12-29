"""`agentcad run` with revisions and retry keys. They make random IDs, so `parity/masked_compare.py` runs these cases."""
import os
import subprocess
import sys
from pathlib import Path

from projects import one_version, scripted

X = ["--experimental-changes", "--no-view"]
KEYED = ["run", "part.py", "--label", "v2", "--idempotency-key", "k1", *X]
FAILING = ["run", "failing.py", "--label", "v1", "--idempotency-key", "k2", *X]
OLD = """
import sys
import agentcad.experimental_inspect as inspect_mode
inspect_mode.enabled = lambda: False
from agentcad.cli import cli
cli(sys.argv[1:])
"""


def old_run_key(folder):
    """A key that was saved while inspection was not on by default."""
    one_version(folder)
    subprocess.run([sys.executable, "-c", OLD, *KEYED], cwd=folder, check=True, capture_output=True, env={
        **os.environ, "AGENTCAD_DAEMON": "1", "AGENTCAD_NO_BROWSER": "1", "HOME": str(folder.parent / "home"),
        "PYTHONPATH": str(Path(__file__).resolve().parents[3] / "src")})


CASES = [
    {"name": "staged", "setup": one_version, "argv": ["run", "part.py", "--label", "v2", "--stage", *X]},
    {"name": "deferred", "setup": one_version, "argv": ["run", "part.py", "--label", "v2", "--defer-checks", *X]},
    {"name": "sketch-staged", "setup": one_version, "argv": ["run", "sketch.py", "--label", "v2", "--stage", *X]},
    {"name": "sketch-keyed", "setup": one_version, "argv": ["run", "sketch.py", "--label", "v2", "--idempotency-key", "k3", *X]},
    {"name": "keyed", "setup": one_version, "argv": KEYED},
    {"name": "replay", "setup": one_version, "before": [KEYED], "argv": KEYED},
    {"name": "status", "setup": one_version, "before": [KEYED], "argv": ["run", "--idempotency-key", "k1", "--status", "--experimental-changes"]},
    {"name": "replay-old", "setup": old_run_key, "argv": KEYED},
    {"name": "other-options", "setup": one_version, "before": [KEYED], "argv": [*KEYED, "--params", "width=9"]},
    {"name": "failing", "setup": scripted, "argv": FAILING},
    {"name": "failing-replay", "setup": scripted, "before": [FAILING], "argv": FAILING},
]
for case in CASES:
    case["close"] = 1e-6
