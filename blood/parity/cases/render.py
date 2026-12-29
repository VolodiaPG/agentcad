import shutil
import subprocess
import sys

from projects import empty, fresh, placed, shapes

STEP = "v1_first/output.step"


def case(name, *argv, setup=shapes, **extra):
    return {"name": name, "setup": setup, "argv": ["render", *argv, "--no-daemon"], **extra}


OPEN = """
from build123d import *
faces = Box(10, 10, 10).faces()
export_step(Compound(children=[Shell(faces[:-1]), Pos(20, 0, 0) * Face.make_rect(5, 5)]), "open.step")
"""


def defective(folder):
    """An open box and a loose face."""
    fresh(folder)
    subprocess.run([sys.executable, "-c", OPEN], cwd=folder, check=True, capture_output=True)



def accented(folder):
    values = placed(folder)
    shutil.copy(folder / "outside part.step", folder / "pièce ß·1.step")
    return values


CASES = [
    case("views", STEP, "--view", "front,back,left,right,top,bottom,iso,lower_iso"),
    case("all", "v2_second/output.step", "--view", "all"),
    case("angles", STEP, "--view", "front,45:30,-135:25.5"),
    case("legacy-angle", STEP, "--view", "30,-20"),
    case("size", STEP, "--view", "iso", "--size", "1200x500"),
    case("msaa", STEP, "--view", "iso", "--msaa", "4"),
    case("zoom", STEP, "--view", "iso,top", "--zoom", "2.5"),
    case("focus", STEP, "--view", "iso,front", "--focus", "10,5,0", "--zoom", "2"),
    case("no-fit", STEP, "--view", "top", "--focus", "0,0,0", "--no-fit"),
    case("name", STEP, "--view", "45:30", "--name", "shot"),
    case("name-nested", STEP, "--view", "top", "--name", "deep/er"),
    case("loose", "loose.step", "--view", "iso"),
    case("dotted", "./parts/my plate.stp", "--view", "top"),
    case("section", STEP, "--view", "iso,front", "--section", "x"),
    case("section-offset", STEP, "--view", "iso", "--section", " -y = 12 "),
    case("section-flip", "v3_hollow/output.step", "--view", "lower_iso,iso", "--section", "x=0", "--section-flip"),
    case("section-hollow", "v3_hollow/output.step", "--view", "iso,bottom", "--section", "y"),
    case("section-sealed", "v4_sealed/output.step", "--view", "front", "--section", "z=0"),
    case("section-outside", STEP, "--view", "iso", "--section", "z=100"),
    case("section-loose", "loose.step", "--view", "45:30", "--section", "z=-1.5"),
    case("section-empty", STEP, "--view", "iso", "--section", "z=-100"),
    case("section-off", STEP, "--view", "iso", "--section", "off"),
    case("section-bad", STEP, "--view", "iso", "--section", "w=1"),
    case("flip-alone", STEP, "--view", "iso", "--section-flip"),
    case("bad-view", STEP, "--view", "side"),
    case("bad-mix", STEP, "--view", "side,45:30"),
    case("bad-angle", STEP, "--view", "a:b"),
    case("bad-focus", STEP, "--view", "iso", "--focus", "1,2"),
    case("no-fit-alone", STEP, "--view", "iso", "--no-fit"),
    case("name-many", STEP, "--view", "iso,top", "--name", "x"),
    case("junk", "junk.step", "--view", "iso"),
    case("header-only", "header.step", "--view", "iso"),
    case("junk-brep", "junk.brep", "--view", "iso"),
    case("iges", "part.iges", "--view", "iso"),
    case("missing", "nope.step", "--view", "-45:30", "--section", "x", "--zoom", "2", "--focus", "-1,0,0"),
    case("missing-empty-project", "nope.step", "--view", "iso", setup=fresh),
    case("missing-no-project", "nope.step", "--view", "iso", setup=empty),
    case("configured", "out dir/v1_first/output.step", "--view", "iso,top", setup=placed),
    case("configured-outside", "outside part.step", "--view", "iso", setup=placed),
    case("configured-escape", "out dir/v1_first/output.step", "--view", "iso", "--name", "../../../x", setup=placed),
    case("configured-missing", "nope.step", "--view", "iso", setup=placed),
    case("from-below", "../v1_first/output.step", "--view", "iso", cwd="below"),
    case("help", "--help", setup=empty),
    case("focus-underscore", STEP, "--view", "4_5:3_0", "--focus", "1_0,0,0"),
    # Python also takes the digits of other scripts.
    case("focus-other-digits", STEP, "--view", "iso", "--focus", "１,0,0", native={"exit": 1, "status": "error"}),
    case("bad-view-other", STEP, "--view", "vue é"),
    case("section-bad-other", STEP, "--view", "iso", "--section", "é=1"),
    case("configured-accents", "pièce ß·1.step", "--view", "iso", setup=accented),
    case("big", STEP, "--view", "iso", "--size", "9000x10"),
    case("big-msaa", STEP, "--view", "iso", "--size", "4000x4000", "--msaa", "2"),
    case("highlight", STEP, "--view", "iso", "--highlight", "validation"),
    case("highlight-open", "loose.step", "--view", "iso,top", "--highlight", "validation"),
    case("highlight-section", "v3_hollow/output.step", "--view", "iso", "--highlight", "validation", "--section", "x"),
    case("highlight-open-shell", "open.step", "--view", "iso,front", "--highlight", "validation", setup=defective),
]
