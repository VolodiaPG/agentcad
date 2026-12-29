"""`view` of STEP and BREP files, and its review options."""
import sys
from pathlib import Path

import json

from projects import diff_project, diff_versions
sys.path.insert(0, str(Path(__file__).resolve().parent))
from view import X, bare, case, retained_case
import embedded  # noqa: F401  (compares embedded images by their pixels)


def reviews(folder):
    diff_project(folder)
    cylinder = {"name": "bore", "type": "cylinder", "diameter_mm": 12, "count": 1}
    (folder / "pass.json").write_text(json.dumps({"features": [cylinder]}))
    (folder / "fail.json").write_text(json.dumps({"features": [dict(cylinder, count=4)], "expect_solids": 2}))
    (folder / "bad.json").write_text("{nope")
    (folder / "wrong.json").write_text('{"features": 3}')
    return {}


R, V = reviews, diff_versions
once = ["opened", "reused"]
CASES = [
    case("step", R, "view", "bored_box.step", "--no-open"),
    case("brep", R, "view", "box.brep", "--no-open"),
    case("compound", R, "view", "overlapping_compound.step", "--no-open"),
    case("broken", R, "view", "broken.step", "--no-open"),
    case("face", R, "view", "face.step", "--no-open"),
    case("recorded", V, "view", "v1_first/output.step", "--no-open"),
    case("step-diff", R, "view", "box.step", "bored_box.step", "--no-open"),
    case("step-diff-overlay", R, "view", "single_solid.step", "overlapping_compound.step", "--overlay", "--no-open"),
    case("step-glb-diff", V, "view", "v1_first/output.step", "v2_second/output.glb", "--no-open"),
    case("version-diff", V, "view", "v1_first/output.step", "v2_second/output.step", "--no-open"),
    case("step-diff-broken", R, "view", "box.step", "broken.step", "--no-open"),
    case("measure", R, "view", "bored_box.step", "--measure", "--no-open"),
    case("measure-recorded", V, "view", "v1_first/output.step", "--measure", "--no-open"),
    case("measure-broken", R, "view", "broken.step", "--measure", "--no-open"),
    case("spec-pass", R, "view", "bored_box.step", "--spec", "pass.json", "--no-open"),
    case("spec-fail", R, "view", "bored_box.step", "--spec", "fail.json", "--no-open"),
    case("spec-missing", R, "view", "bored_box.step", "--spec", "none.json", "--no-open"),
    case("spec-bad", R, "view", "bored_box.step", "--spec", "bad.json", "--no-open"),
    case("spec-wrong", R, "view", "bored_box.step", "--spec", "wrong.json", "--no-open"),
    case("validation", R, "view", "bored_box.step", "--validation", "--no-open"),
    case("validation-face", R, "view", "face.step", "--validation", "--no-open"),
    case("validation-spec", R, "view", "bored_box.step", "--validation", "--spec", "fail.json", "--measure", "--no-open"),
    case("measure-diff", R, "view", "bored_box.step", "box.step", "--measure", "--no-open"),
    case("step-open", R, "view", "box.step", ignore=once),

    # Retained changes and new projects, as in cases/view.py.
    retained_case("pin-measure", "view", "{staged}", X, "--no-open", "--measure"),
    retained_case("pin-validation", "view", "{wrong}", X, "--no-open", "--validation", "--camera", "iso"),
    retained_case("pin-both", "view", "{deferred}", X, "--no-open", "--validation", "--measure"),
    case("new-view-measure", bare, "view", "plate.stp", "--no-open", "--measure", "--camera", "top"),
    case("new-view-two", bare, "view", "ball.step", "plate.stp", "--no-open"),
    case("new-diff", bare, "diff", "ball.step", "plate.stp", "--visual", ignore=["opened", "reused"]),
]
