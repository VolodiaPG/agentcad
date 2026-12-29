"""`agentcad import` on every kind of input and option.

Revision IDs, hashes of STEP files (their header holds the time of writing) and what is derived from them differ
between any two runs, so `parity/masked_compare.py` runs these cases and masks them.
"""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

from projects import agentcad, retained

REPO = Path(__file__).resolve().parents[3]
FIXTURES = REPO / "tests" / "fixtures"
FILES = sorted(p.relative_to(FIXTURES).as_posix() for p in FIXTURES.rglob("*") if p.suffix.lower() in (".step", ".stp", ".brep"))

GENERATE = r"""
from build123d import Box, Cylinder, Compound, Color, Location, export_step, export_brep
from OCP.Interface import Interface_Static
from OCP.STEPControl import STEPControl_Writer, STEPControl_AsIs
a = Box(10, 10, 10); a.label = "base plate"; a.color = Color("red")
b = Cylinder(3, 20).moved(Location((20, 0, 0))); b.label = "pïn \"q\""; b.color = Color(0, 0, 1)
export_step(Compound(label="Assembly été", children=[a, b]), "assembly.step")
export_brep(Box(5, 6, 7), "box.brep")
STEPControl_Writer()
Interface_Static.SetCVal_s("write.step.unit", "INCH")
w = STEPControl_Writer(); w.Transfer(Box(25.4, 25.4, 50.8).wrapped, STEPControl_AsIs); w.Write("inch.step")
"""


def inputs(folder):
    for name in FILES:
        shutil.copy(FIXTURES / name, folder / Path(name).name)
    subprocess.run([sys.executable, "-I", "-c", GENERATE], cwd=folder, check=True, capture_output=True)
    box = folder / "closed_box.step"
    for name in ("part one.step", "it's \"q\".step", "über-Деталь_कि².STP", "-dash.step", ".hidden.step"):
        shutil.copy(box, folder / name)
    (folder / "link.step").symlink_to("closed_box.step")
    (folder / "broken.step").symlink_to("nowhere.step")
    (folder / "folder.step").mkdir()
    (folder / "empty.step").write_bytes(b"")
    (folder / "page.step").write_text("<!DOCTYPE html><html></html>")
    (folder / "text.step").write_text("not a step file at all\n")
    (folder / "truncated.step").write_bytes(box.read_bytes()[:900])
    (folder / "header.step").write_text("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n")
    (folder / "bad.brep").write_text("DBRep_DrawableShape\n\nnonsense\n")
    (folder / "mislabel.brep").write_bytes(box.read_bytes())
    for name in ("part.stl", "part.glb", "part.iges", "part.xyz", "part.3mf", "part.obj", "part.ply", "part.dxf"):
        (folder / name).write_bytes(b"solid x\n" if name.endswith("stl") else b"data\n")


def bare(folder):
    inputs(folder)


def ready(folder):
    agentcad(folder, "init", "--name", "demo", "--no-agent-setup")
    inputs(folder)


def cq(folder):
    agentcad(folder, "init", "--name", "demo", "--runtime", "cadquery", "--no-agent-setup")
    inputs(folder)


def second(folder):
    ready(folder)
    agentcad(folder, "import", "closed_box.step", "--no-view")


def keyed(folder):
    ready(folder)
    agentcad(folder, "import", "closed_box.step", "--no-view", "--idempotency-key", "k1")


OLD = '''
import agentcad.experimental_inspect as inspect_mode
inspect_mode.enabled = lambda: False
from agentcad.cli import cli
cli(["import", "closed_box.step", "--no-view", "--idempotency-key", "k1", "--no-report", "--no-inspection-image"])
'''


def old_key(folder):
    """A key that was saved while inspection was not on by default."""
    ready(folder)
    subprocess.run([sys.executable, "-c", OLD], cwd=folder, check=True, capture_output=True, env={**os.environ, "AGENTCAD_DAEMON": "1", "AGENTCAD_NO_BROWSER": "1",
                   "HOME": str(folder.parent / "home"), "PYTHONPATH": str(REPO / "src")})


def old_damaged(folder):
    old_key(folder)
    for path in folder.glob(".agentcad/import_requests/*/request.json"): path.write_text(path.read_text().replace('"show_report": false', '"show_report": 0'))


def configured(folder):
    (folder / "agentcad.toml").write_text('build_dir = "out dir"\n')
    ready(folder)
    (folder / "sub").mkdir()


def declared(folder):
    second(folder)
    (folder / "checks.json").write_text(json.dumps({"checks": [{"id": "size", "kind": "dimension", "axis": "x", "nominal_mm": 20, "tolerance_mm": 0.1}]}))
    (folder / "list.json").write_text("[]")


def case(name, setup, *argv, **more):
    return dict({"name": name, "setup": setup, "argv": ["import", *argv]}, **more)


E = "--experimental-changes"
Q = "--no-view"
CASES = [case(f"file-{Path(n).name}", ready, Path(n).name, Q) for n in FILES]
CASES += [case(f"kernel-{Path(n).name}", ready, Path(n).name, Q, "--validation-profile", "kernel") for n in FILES if "validation" in n]
CASES += [case(n, ready, n, Q) for n in (
    "assembly.step", "box.brep", "inch.step", "part one.step", "it's \"q\".step", "über-Деталь_कि².STP",
    ".hidden.step", "link.step", "broken.step", "folder.step", "empty.step", "page.step", "text.step", "truncated.step",
    "header.step", "bad.brep", "mislabel.brep", "absent.step", "part.stl", "part.glb", "part.iges",
    "part.xyz", "part.3mf", "part.obj", "part.ply", "part.dxf")]
CASES += [
    case("dash", ready, Q, "--", "-dash.step"),
    case("label", ready, "closed_box.step", Q, "--label", "my part/é2"),
    case("label-empty", ready, "closed_box.step", Q, "--label", ""),
    case("cadquery", cq, "closed_box.step", Q),
    case("no-project", bare, "closed_box.step", Q),
    case("no-project-stl", bare, "part.stl"),
    case("init", bare, "closed_box.step", Q, "--init"),
    case("init-runtime", bare, "closed_box.step", Q, "--init", "--runtime", "build123d"),
    case("init-existing", ready, "closed_box.step", Q, "--init"),
    case("runtime-existing", ready, "closed_box.step", "--init", "--runtime", "build123d"),
    case("runtime-without-init", bare, "closed_box.step", "--runtime", "build123d"),
    case("second", second, "bored_box.step", Q),
    case("second-same", second, "closed_box.step", Q),
    case("second-assembly", second, "assembly.step", Q),
    case("second-no-diff", second, "bored_box.step", Q, "--no-diff"),
    case("second-invalid", second, "open_shell.step", Q),
    # Both programs share one home, so the second one finds the first one's browser claim.
    case("view", second, "bored_box.step", ignore=["opened", "reused", "viewer_opened"]),
    case("no-report", ready, "closed_box.step", Q, "--no-report"),
    case("no-image", ready, "closed_box.step", Q, "--no-inspection-image"),
    case("no-images", ready, "closed_box.step", Q, "--max-images", "0"),
    case("two-images", ready, "assembly.step", Q, "--max-images", "2"),
    case("tiny-text", ready, "closed_box.step", Q, "--text-budget", "1"),
    case("full", ready, "closed_box.step", Q, "--full-response"),
    case("budget", ready, "closed_box.step", Q, "--response-budget", "600"),
    case("window", ready, "closed_box.step", Q, "--context-window", "100000", "--image-budget", "0"),
    case("vision", ready, "closed_box.step", Q, "--response-budget", "8000", "--vision-profile", '{"name":"h","tokens_per_image":1000}'),
    case("bad-vision", ready, "closed_box.step", "--vision-profile", "{}"),
    # Python reports usage errors of `import` as internal errors.
    case("full-and-budget", ready, "closed_box.step", "--full-response", "--response-budget", "9",
         native={"exit": 2, "error_kind": "usage_error", "message": "--full-response cannot be combined with caller delivery budgets."}),
    case("two-waits", ready, "closed_box.step", "--inspection-background", "--inspection-wait-timeout", "1",
         native={"exit": 2, "error_kind": "usage_error", "message": "Choose --inspection-background or --inspection-wait-timeout."}),
    case("no-file", ready, native={"exit": 2, "error_kind": "missing_parameter", "message": "Missing argument 'FILE'."}),
    case("no-option", ready, "x.step", "--nope", native={"exit": 2, "error_kind": "unknown_option", "invalid_option": "--nope"}),
    # The Python of the cases has CadQuery, and this one has not.
    case("cadquery-missing", bare, "closed_box.step", "--init", "--runtime", "cadquery", env={"AGENTCAD_PYTHON": "/usr/bin/false"}, native={"exit": 1, "status": "error"}),
    case("configured", configured, "closed_box.step", Q),
    case("configured-below", configured, "../closed_box.step", Q, cwd="sub"),
    case("configured-bad", configured, "../absent.step", cwd="sub"),
    case("key", ready, "closed_box.step", Q, "--idempotency-key", "k1"),
    case("key-replay", keyed, "closed_box.step", Q, "--idempotency-key", "k1"),
    case("key-other-options", keyed, "closed_box.step", Q, "--idempotency-key", "k1", "--no-report"),
    case("key-other-source", keyed, "bored_box.step", Q, "--idempotency-key", "k1"),
    case("key-absent", keyed, "absent.step", "--idempotency-key", "k1"),
    case("key-bad", ready, "closed_box.step", "--idempotency-key", "a b"),
    case("key-stl", ready, "part.stl", "--idempotency-key", "s"),
    case("key-truncated", ready, "truncated.step", "--idempotency-key", "t"),
    case("key-invalid", ready, "open_shell.step", "--idempotency-key", "o"),
    case("key-old", old_key, "closed_box.step", Q, "--idempotency-key", "k1"),
    case("key-old-options", old_key, "closed_box.step", Q, "--idempotency-key", "k1", "--report"),
    case("key-old-budget", old_key, "closed_box.step", Q, "--idempotency-key", "k1", "--response-budget", "900"),
    case("key-old-damaged", old_damaged, "closed_box.step", Q, "--idempotency-key", "k1"),
    case("checks-without-flag", declared, "bored_box.step", "--stage"),
    case("stage", declared, "bored_box.step", Q, "--stage", E),
    case("checks-pass", declared, "closed_box.step", Q, "--checks", "checks.json", E),
    case("checks-fail", declared, "bored_box.step", Q, "--checks", "checks.json", "--stage", E),
    case("checks-deferred", declared, "closed_box.step", Q, "--checks", "checks.json", "--defer-checks", E),
    case("checks-missing", declared, "closed_box.step", "--checks", "no.json", E),
    case("checks-list", declared, "closed_box.step", "--checks", "list.json", E),
    case("automatic", declared, "bored_box.step", Q, E),
    case("automatic-key", declared, "bored_box.step", Q, E, "--idempotency-key", "e"),
]

# `run` with a CAD file means `import`.
for name, setup, *argv in (("step", ready, "closed_box.step", "--label", "v1", Q), ("brep", second, "box.brep", "--output", "next", Q, "--no-diff"),
                           ("mesh", ready, "part.stl", "--label", "v1"), ("absent", ready, "absent.step", "--label", "v1"), ("folder", ready, "folder.step", "--label", "v1"),
                           ("no-label", ready, "closed_box.step"), ("dry", ready, "closed_box.step", "--dry-run", Q), ("no-project", bare, "closed_box.step", "--label", "x", Q),
                           ("bad-export", ready, "closed_box.step", "--label", "v1", "--export", "dxf"), ("key", ready, "closed_box.step", "--label", "v1", Q, "--idempotency-key", "r1"),
                           ("stage", declared, "bored_box.step", "--label", "v2", Q, "--stage", E), ("configured", configured, "closed_box.step", "--label", "v1", Q)):
    CASES.append({"name": f"run-{name}", "setup": setup, "argv": ["run", *argv]})

# Retained revisions that the native program completes and restores.
X_ = "--experimental-changes"
for name, argv in (
    ("restore-first", ["changes", "restore", "{first}", "--label", "back", "--idempotency-key", "n1", X_]),
    ("restore-staged", ["changes", "restore", "{staged}", "--label", "again", "--idempotency-key", "n2", X_]),
    ("restore-deferred", ["changes", "restore", "{deferred}", "--label", "later", "--idempotency-key", "n3", X_]),
    ("check-read", ["check-spec", "{first}", X_]),
    ("check-read-deferred", ["check-spec", "{deferred}", X_]),
    ("check-complete", ["check-spec", "{deferred}", "--complete", X_]),
    ("check-complete-again", ["check-spec", "{staged}", "--complete", X_]),
    ("check-spec-given", ["check-spec", "{first}", "x.json", X_]),
    ("check-unknown", ["check-spec", "r_" + "0" * 32, X_]),
    ("check-no-flag", ["check-spec", "{first}"]),
):
    CASES.append({"name": name, "setup": retained, "argv": argv})
