"""`agentcad run` with revisions and retry keys. They make random IDs, so `parity/masked_compare.py` runs these cases."""
import os
import subprocess
import sys
from pathlib import Path

from projects import one_version, retained, scripted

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


def repairable(folder):
    """Retained changes, and edited scripts for them."""
    values = retained(folder)
    plate = (folder / "plate.py").read_text()
    (folder / "-odd name.py").write_text(plate)
    (folder / "typo.py").write_text(plate + "\nresult = (\n")
    (folder / "sketch.py").write_text("from build123d import *\nresult = Rectangle(4, 5)\nshow_object(result)\n")
    (folder / "forever.py").write_text("print('started')\nwhile True: pass\n")
    return values


def repairable_below(folder):
    folder.mkdir(exist_ok=True)
    (folder / "agentcad.toml").write_text('build_dir = "out"\n')
    return repairable(folder)


def repair(name, revision, script, *extra, setup=repairable, **more):
    CASES.append({"name": f"repair-{name}", "setup": setup, **more, "argv": [
        "changes", "repair", revision, script, "--label", "fixed", "--idempotency-key", "k4", "--experimental-changes", *extra]})


SLOW = {"env": {"AGENTCAD_RUN_TIMEOUT_S": "12"}, "ignore": ["active_phase_elapsed_ms", "validation_ms"]}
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
CASES.append({"name": "timeout-keyed", "setup": scripted, "argv": ["run", "forever.py", "--label", "v1", "--idempotency-key", "k5", *X], **SLOW})
repair("plain", "{first}", "plate.py")
repair("params", "{first}", "plate.py", "--params", "width=62")
repair("odd-name", "{first}", "./-odd name.py")
repair("requirements", "{staged}", "plate.py")
repair("unmet", "{staged}", "plate.py", "--params", "width=61")
repair("of-failed", "{failed}", "plate.py")
repair("raises", "{first}", "bad.py")
repair("typo", "{first}", "typo.py")
repair("sketch", "{first}", "sketch.py")
repair("bad-params", "{first}", "plate.py", "--params", "width")
repair("below", "{first}", "plate.py", setup=repairable_below)
repair("timeout", "{first}", "forever.py", **SLOW)
for case in CASES:
    case["close"] = 1e-6
