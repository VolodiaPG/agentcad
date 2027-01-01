"""Make sure that kept answers about shapes change no result, and that a changed shape never gets an old one.

    python blood/parity/answer_cache.py

    AGENTCAD_NATIVE   the native agentcad (default: build/bin/agentcad)

The same model is built again with the cache as it is, with other numbers in it, with broken files in it, and after a change of one part.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

NATIVE = Path(os.environ.get("AGENTCAD_NATIVE", Path(__file__).resolve().parent.parent / "build" / "bin" / "agentcad"))

# Two wavy vases beside each other, and a box that crosses the first one. Then two rows of rings,
# whose distance takes long to find.
SCRIPT = """
from math import cos, pi, sin
from build123d import *
def vase(n):
    def level(z):
        points = [((20 + 2 * cos(n * t + z / 9)) * cos(t), (20 + 2 * cos(n * t + z / 9)) * sin(t), z) for t in [2 * pi * i / 60 for i in range(60)]]
        return Face(Wire([Edge.make_spline(points, periodic=True)]))
    return loft([level(z) for z in (0, 15, 30, 45)])
show_object(vase(7), id="a", name="a")
show_object(Pos(SHIFT, 0, 0) * vase(5), id="b", name="b")
show_object(Pos(0, 0, 50) * Box(20, 20, 20), id="c", name="c")
chain = lambda y: Compound([Pos(9 * i, y, 5 * sin(i)) * Rot(40 * i, 25 * i, 0) * Torus(3, 1) for i in range(20)])
show_object(chain(60), id="d", name="d")
show_object(chain(70), id="e", name="e")
"""
failures = []


def check(what, found, wanted=True):
    ok = found == wanted
    print(f"{'ok   ' if ok else 'FAIL '} {what}" + ("" if ok else f"\n        found  {found!r}\n        wanted {wanted!r}"))
    if not ok: failures.append(what)


def main():
    with tempfile.TemporaryDirectory(prefix="acad-answers-") as temp:
        temp = Path(temp).resolve()
        project, kept = temp / "project", temp / "home/.cache/agentcad/answers"
        project.mkdir(); (temp / "home").mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
        env.update(HOME=str(temp / "home"), AGENTCAD_PYTHON=os.environ.get("AGENTCAD_PYTHON", sys.executable), AGENTCAD_NO_BROWSER="1", BROWSER="true")

        def build(shift):
            """What the program says about the parts, and how long it asked about them."""
            (project / "part.py").write_text(SCRIPT.replace("SHIFT", str(shift)))
            ran = subprocess.run([str(NATIVE), "run", "part.py", "--label", "x", "--no-diff", "--no-preview", "--no-view", "--no-daemon"], cwd=project, env=env, capture_output=True, text=True, timeout=300)
            made = json.loads(ran.stdout)
            assert made["status"] == "success", ran.stdout[:400]
            # The overlap check has a time limit, so a busy computer changes its answer.
            parts = [(p["id"], p["metrics"], p["connection"].get("nearest_part_id"), p["connection"].get("distance_mm")) for p in made["parts"]]
            return json.loads(re.sub(r"v\d+_x", "v_x", json.dumps([made["metrics"], parts])))

        subprocess.run([str(NATIVE), "init", "--name", "demo"], cwd=project, env=env, capture_output=True)
        first = build(75)
        files = {p: p.read_text() for p in kept.iterdir()}
        volumes, distances = ({p: json.loads(t) for p, t in files.items() if key in t} for key in ("volume", "distance"))
        check("answers are kept", (len(volumes), len(distances) > 0, len(files)), (1, True, len(volumes) + len(distances)))
        check("only the user can read them", kept.stat().st_mode & 0o777, 0o700)
        check("same model, same answers", build(75), first)
        check("nothing new is kept", {p: p.read_text() for p in kept.iterdir()} == files)

        # Other numbers show that the program reads them.
        path, = volumes
        path.write_text(json.dumps({**volumes[path], "volume": 12345.5}))
        check("the kept volume is used", build(75)[0]["volume"], 12345.5)
        moved = build(76)
        check("but not for another shape", moved[0]["volume"] != 12345.5)
        check("the part that moved is asked about again", len(list(kept.iterdir())) > len(files))
        for path in kept.iterdir(): path.write_text("{" if path in distances else "[1]")
        check("broken files are not used", build(75), first)
        for path in kept.iterdir(): path.unlink()
        check("without the cache again", build(76), moved)
        check("no file is left half written", [p.name for p in kept.iterdir() if not re.fullmatch("[0-9a-f]{64}", p.name)], [])
    print(f"{len(failures)} failures")
    sys.exit(bool(failures))


main()
