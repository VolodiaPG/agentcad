"""`diff`, and the parts of `view` that need geometry.

The visual cases use the viewer service of cases/view.py, with its normalization of random view ids.
"""
import sys
from pathlib import Path

from projects import diff_project, diff_variants, diff_versions, diff_versions_configured, empty
sys.path.insert(0, str(Path(__file__).resolve().parent))
from view import case as viewer_case
import embedded  # noqa: F401  (compares embedded images by their pixels)

REAL = ["overlapping_compound", "coincident_torus", "covered_rotor_7", "pump_manifold"]


def case(name, setup, *argv, **more):
    return {"name": name, "setup": setup, "argv": list(argv), **more}


F, V = diff_variants, diff_versions
CASES = [
    case(f"{name}-{kind}", F, "diff", f"{name}.step", f"{name}_{kind}.step")
    for name in REAL for kind in ("same", "moved", "cut")
]
CASES += [
    case("boxes", F, "diff", "box.step", "bored_box.step"),
    case("torus", F, "diff", "coincident_torus.step", "coincident_torus_cut.step"),
    case("compound", F, "diff", "single_solid.step", "overlapping_compound.step"),
    case("rotors", F, "diff", "covered_rotor_7.step", "covered_rotor_5.step"),
    case("no-shared", F, "diff", "box.step", "box_far.step"),
    case("brep", F, "diff", "box.brep", "bored_box.step"),
    case("same-names", F, "diff", "left/part.step", "right/part.step"),
    case("relative", F, "diff", "./box.step", "left//part.step"),
    case("no-solid", F, "diff", "box.step", "face.step"),
    case("missing-first", F, "diff", "none.step", "box.step"),
    case("missing-second", F, "diff", "box.step", "none.step"),
    case("missing-path", empty, "diff", "a/b", "c"),
    case("broken-file", F, "diff", "box.step", "broken.step"),
    case("glb-file", F, "diff", "model.glb", "box.step"),
    case("exact-timeout", F, "diff", "box.step", "bored_box.step", env={"AGENTCAD_DIFF_TIMEOUT_S": "0.000001"}),
    case("both-timeouts", F, "diff", "box.step", "bored_box.step",
         env={"AGENTCAD_DIFF_TIMEOUT_S": "0.000001", "AGENTCAD_APPROX_DIFF_TIMEOUT_S": "0.000001"}),
    case("no-timeout", F, "diff", "box.step", "bored_box.step", env={"AGENTCAD_DIFF_TIMEOUT_S": "0"}),
    case("approx-coarse", F, "diff", "box.step", "bored_box.step",
         env={"AGENTCAD_DIFF_TIMEOUT_S": "0.000001", "AGENTCAD_APPROX_RESOLUTION_MM": "1000"}),
    case("approx-fine", F, "diff", "box.step", "bored_box.step",
         env={"AGENTCAD_DIFF_TIMEOUT_S": "0.000001", "AGENTCAD_APPROX_RESOLUTION_MM": "0.7"}),
]
CASES += [
    case(f"approx-{a}-{b}", F, "diff", f"{a}.step", f"{b}.step", env={"AGENTCAD_DIFF_TIMEOUT_S": "0.000001"})
    for a, b in [("coincident_torus", "coincident_torus_cut"), ("single_solid", "overlapping_compound"),
                 ("covered_rotor_7", "covered_rotor_5"), ("pump_manifold", "pump_manifold_cut"), ("box", "box_far")]
]
CASES += [
    case("versions", V, "diff", "1", "2"),
    case("labels", V, "diff", "first", "first-again"),
    case("compound-version", V, "diff", "first", "compound"),
    case("no-step", V, "diff", "4", "nostep"),
    case("unknown-first", V, "diff", "9", "1"),
    case("unknown-second", V, "diff", "1", "zz"),
    case("no-project", empty, "diff", "1", "2"),
    case("configured", diff_versions_configured, "diff", "1", "2"),
    case("help", empty, "diff", "--help"),
    case("one-argument", V, "diff", "1"),
]
visual = ["opened", "reused"]
CASES += [
    viewer_case("visual-versions", V, "diff", "1", "2", "--visual", ignore=visual),
    viewer_case("visual-overlay", V, "diff", "first", "compound", "--visual", "--overlay", ignore=visual),
    viewer_case("visual-no-step", V, "diff", "4", "nostep", "--visual", ignore=visual),
    viewer_case("visual-configured", diff_versions_configured, "diff", "1", "2", "--visual", ignore=visual),
    viewer_case("visual-files", diff_project, "diff", "box.step", "bored_box.step", "--visual", ignore=visual),
    viewer_case("visual-compound", diff_project, "diff", "single_solid.step", "overlapping_compound.step", "--visual", ignore=visual),
    viewer_case("visual-pump", diff_project, "diff", "pump_manifold.step", "pump_manifold_cut.step", "--visual", ignore=visual),
    viewer_case("visual-approx", diff_project, "diff", "box.step", "bored_box.step", "--visual", ignore=visual),
    viewer_case("visual-missing", diff_project, "diff", "box.step", "none.step", "--visual"),
]
CASES[-2]["env"] = {**CASES[-2]["env"], "AGENTCAD_DIFF_TIMEOUT_S": "0.000001"}
