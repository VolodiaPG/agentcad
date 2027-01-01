"""Make sure that `agentcad slicer` writes files that a slicer can use, and changes only what it has to in agentcad.toml.

    python blood/parity/slicer.py

    AGENTCAD_NATIVE   the native agentcad (default: build/bin/agentcad)

Python has no such command to compare with. The volumes of the parts are known.
"""
import json
import math
import os
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from collections import Counter
from pathlib import Path

NATIVE = Path(os.environ.get("AGENTCAD_NATIVE", Path(__file__).resolve().parent.parent / "build" / "bin" / "agentcad"))
CORE = "{http://schemas.microsoft.com/3dmanufacturing/core/2015/02}"

# Shapes with a seam, a pole, a tip and a hollow inside: there, two points of a mesh are easily taken for different ones.
SCRIPT = """
from build123d import *
show_object(Box(60, 40, 10) - Cylinder(5, 10), id="plate", name='Plate <1> & "co"')
show_object(Pos(0, 0, 30) * Cylinder(4.9, 40), id="pin")
show_object(Pos(50, 0, 20) * (Sphere(12) - Sphere(8)), id="ball")
show_object(Pos(-60, 0, 20) * Cone(10, 0, 20), id="cone")
show_object(Pos(0, 60, 0) * Torus(15, 4), id="ring", name="Größe é")
"""
VOLUMES = {"plate": 24000 - math.pi * 250, "pin": math.pi * 4.9 ** 2 * 40, "ball": math.pi * 4 / 3 * (12 ** 3 - 8 ** 3),
           "cone": math.pi * 2000 / 3, "ring": 2 * math.pi ** 2 * 15 * 16}

TOML = """# The project.
[production]
material = "PLA"   # black

[production.slicer]
wall_loops = 3
# The next line is the default.
sparse_infill_density = "20%"

# It carries the load.
[production.parts.pin]
material = "PETG"

  [production.parts."pin".slicer]
wall_loops = 6  # "screws" # pull

[production.parts.cone]
process = "turning"
"""

failures = []


def check(what, found, wanted=True):
    ok = found == wanted
    print(f"{'ok   ' if ok else 'FAIL '} {what}" + ("" if ok else f"\n        found  {found!r}\n        wanted {wanted!r}"))
    if not ok: failures.append(what)


def read(path):
    """The objects of a 3MF: name, settings, points on the plate, and triangles."""
    with zipfile.ZipFile(path) as file:
        assert file.testzip() is None
        model = ET.fromstring(file.read("3D/3dmodel.model"))
        name = "Metadata/model_settings.config"
        config = ET.fromstring(file.read(name)) if name in file.namelist() else ET.Element("config")
    settings = {o.get("id"): {m.get("key"): m.get("value") for m in o} for o in config}
    moves = {i.get("objectid"): [float(v) for v in i.get("transform").split()][9:] for i in model.iter(CORE + "item")}
    out = []
    for o in model.iter(CORE + "object"):
        move = moves[o.get("id")]
        points = [tuple(float(v.get(k)) + d for k, d in zip("xyz", move)) for v in o.iter(CORE + "vertex")]
        out.append((o.get("name"), settings.get(o.get("id"), {}), points, [tuple(int(t.get(k)) for k in ("v1", "v2", "v3")) for t in o.iter(CORE + "triangle")]))
    return out


def volume(points, triangles):
    total = 0
    for a, b, c in triangles:
        (ax, ay, az), (bx, by, bz), (cx, cy, cz) = points[a], points[b], points[c]
        total += ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)
    return total / 6


def shapes(project, agentcad):
    status, made = agentcad("slicer")
    check("3MF", (status, made["outputs"], made["warnings"]), (0, {"3mf": "v1_first/print/model.3mf"}, []))
    objects = read(project / made["outputs"]["3mf"])
    check("names", [o[0] for o in objects], ['Plate <1> & "co"', "pin", "ball", "cone", "Größe é"])
    check("no settings yet", [o[1] for o in objects], [{}] * 5)
    boxes = []
    for (name, _, points, triangles), (part, wanted) in zip(objects, VOLUMES.items()):
        sides = Counter((t[i], t[(i + 1) % 3]) for t in triangles for i in range(3))
        check(f"{part}: closed", all(n == 1 and sides[b, a] == 1 for (a, b), n in sides.items()))
        check(f"{part}: volume", abs(volume(points, triangles) / wanted - 1) < 0.005)
        check(f"{part}: on the plate", abs(min(p[2] for p in points)) < 0.01)
        boxes.append([(min(p[k] for p in points), max(p[k] for p in points)) for k in (0, 1)])
    apart = lambda a, b: any(a[k][1] + 4 < b[k][0] or b[k][1] + 4 < a[k][0] for k in (0, 1))
    check("parts apart", all(apart(a, b) for i, a in enumerate(boxes) for b in boxes[:i]))
    status, made = agentcad("slicer", "--part", "pin", "--format", "stl,STEP,obj,3mf")
    check("one part in each format", (status, made["outputs"]), (0, {f: f"v1_first/print/pin.{f}" for f in ("stl", "step", "obj", "3mf")}))
    size = agentcad("measure", "v1_first/print/pin.step")[1]
    check("STEP has only that part", "9.8" in json.dumps(size) and "60.0" not in json.dumps(size))
    before = (project / "v1_first/print/pin.3mf").read_bytes()
    agentcad("slicer", "--part", "pin")
    check("same model, same file", (project / "v1_first/print/pin.3mf").read_bytes() == before)
    (project / "loose.step").write_bytes((project / "v1_first/print/pin.step").read_bytes())
    check("a STEP file", agentcad("slicer", "loose.step")[1]["outputs"], {"3mf": "print/loose_whole.3mf"})


def settings(project, agentcad):
    config = project / "agentcad.toml"
    check("first setting makes the file", (agentcad("slicer", "--set", "wall_loops=4", "--settings-only")[0], config.read_text()), (0, "[production.slicer]\nwall_loops = 4\n"))
    config.write_text(TOML)
    made = agentcad("slicer", "--settings-only")[1]
    parts = {p["part_id"]: p for p in made["parts"]}
    check("a part adds its own to those of every part", (parts["pin"]["slicer"], parts["pin"]["own"], parts["pin"]["material"]), ({"wall_loops": 6, "sparse_infill_density": "20%"}, {"wall_loops": 6}, "PETG"))
    check("another part has those of every part", (parts["plate"]["slicer"], parts["plate"]["own"]), ({"wall_loops": 3, "sparse_infill_density": "20%"}, {}))
    check("no file is made", "outputs" in made, False)
    config.write_text(TOML.replace("[production]\n", '[production]\nprocess = "3D printing"\n'))
    check("another process takes none", {p["part_id"]: p["slicer"] for p in agentcad("slicer", "--settings-only")[1]["parts"]}["cone"], {})
    config.write_text(TOML)
    status, made = agentcad("slicer", "--part", "pin", "--set", "wall_loops=5", "--set", "enable_support=true", "--set", "layer_height=0.16", "--set", "brim_type=no_brim")
    check("settings get into the 3MF", read(project / made["outputs"]["3mf"])[0][1],
          {"name": "pin", "wall_loops": "5", "sparse_infill_density": "20%", "enable_support": "1", "layer_height": "0.16", "brim_type": "no_brim"})
    wanted = TOML.replace('wall_loops = 6  # "screws" # pull\n', 'wall_loops = 5  # "screws" # pull\nenable_support = true\nlayer_height = 0.16\nbrim_type = "no_brim"\n')
    check("the rest of agentcad.toml stays", config.read_text(), wanted)
    agentcad("slicer", "--part", "pin", "--unset", "enable_support", "--unset", "layer_height", "--unset", "brim_type", "--set", "wall_loops=6", "--settings-only")
    check("and back", config.read_text(), TOML)
    agentcad("slicer", "--set", "brim_width=2.5", "--unset", "wall_loops", "--settings-only")
    check("for every part", config.read_text(), TOML.replace("wall_loops = 3\n", "").replace('"20%"\n', '"20%"\nbrim_width = 2.5\n'))
    config.write_text(TOML.rstrip("\n"))
    agentcad("slicer", "--part", "ball", "--part", "ring", "--set", "wall_loops=2", "--settings-only")
    check("two parts without a table", config.read_text(), TOML + "\n[production.parts.ball.slicer]\nwall_loops = 2\n\n[production.parts.ring.slicer]\nwall_loops = 2\n")
    for words, why in ((["--set", "bad key=1"], "has the key 'bad key'"), (["--set", "wall_loops="], "has no usable value"), (["--set", "a=1", "--unset", "a"], "both name 'a'"),
                       (["--part", "nope", "--set", "a=1"], "No part has the id 'nope'."), (["--format", "gcode"], "--format must name"), (["--settings-only", "--format", "stl"], "--settings-only makes no file")):
        config.write_text(TOML)
        status, made = agentcad("slicer", *words)
        check(f"refused: {' '.join(words)}", (status, why in made["message"], config.read_text()), (1, True, TOML))
    check("refused for a STEP file", agentcad("slicer", "loose.step", "--set", "a=1")[0], 1)
    config.write_text("[production]\nslicer = { wall_loops = 3 }\n")
    status, made = agentcad("slicer", "--set", "wall_loops=4")
    check("a table in one line stays", (status, "Change the file by hand" in made["message"], config.read_text()), (1, True, "[production]\nslicer = { wall_loops = 3 }\n"))
    check("but it is read", agentcad("slicer", "--settings-only")[1]["every_part"], {"wall_loops": 3})
    config.write_text(TOML)
    check("no settings in an STL", "Only a 3MF file has the slicer settings." in agentcad("slicer", "--format", "stl")[1]["warnings"][0])


def bought(project, agentcad):
    config = project / "agentcad.toml"
    config.write_text('[production]\nprocess = "3D printing"\n[production.parts.pin]\nprocess = "Bought part"\n[production.parts.ring]\nprocess = "purchased"\n')
    printed = ["plate", "ball", "cone"]
    status, made = agentcad("slicer", "--format", "3mf,step")
    check("bought parts are left out", (status, [p["part_id"] for p in made["parts"]], made["left_out"], made["outputs"]["3mf"]), (0, printed, ["pin", "ring"], "v1_first/print/model.3mf"))
    check("3MF without them", [o[0] for o in read(project / made["outputs"]["3mf"])], ['Plate <1> & "co"', "ball", "cone"])
    made = agentcad("slicer", *[w for p in printed for w in ("--part", p)])[1]
    check("the same parts by name, same file", made["outputs"], {"3mf": "v1_first/print/model.3mf"})
    made = agentcad("slicer", "--part", "pin", "--part", "cone")[1]
    check("a bought part by name", ([p["part_id"] for p in made["parts"]], made["left_out"]), (["pin", "cone"], []))
    check("settings tell which", [p["part_id"] for p in agentcad("slicer", "--settings-only")[1]["parts"] if p["bought"]], ["pin", "ring"])
    config.write_text('[production]\nprocess = "bought"\n')
    status, made = agentcad("slicer")
    check("nothing to print", (status, "every part is bought" in made["message"]), (1, True))
    config.write_text(TOML)


def print_versions(project, agentcad):
    config = project / "agentcad.toml"
    # The form for printing has a foot of its own, and the same id as a part of the first version.
    (project / "flat.py").write_text('from build123d import *\nshow_object(Pos(0, 0, 1) * Box(30, 30, 2), id="foot")\nshow_object(Pos(0, 0, 12) * Box(10, 10, 20), id="pin")\n')
    check("print version", agentcad("run", "flat.py", "--label", "flat", "--no-daemon")[1]["status"], "success")
    (project / "old.py").write_text('from build123d import *\nshow_object(Box(1, 1, 1), id="pin")\n')
    agentcad("run", "old.py", "--label", "flat", "--no-daemon")
    agentcad("run", "flat.py", "--label", "flat", "--no-daemon")
    config.write_text('[production.slicer]\nwall_loops = 3\n[production.parts.pin]\nmaterial = "PETG"\nprint_version = "flat"\n[production.parts.pin.slicer]\nwall_loops = 6\n'
                      '[production.parts.cone]\nmaterial = "steel"\nprint_version = "flat"\n')
    status, made = agentcad("slicer", "v1", "--part", "pin", "--part", "cone", "--part", "plate", "--format", "3mf,stl")
    check("they are in the answer", [(p["print_version"] or {}).get("version") for p in made["parts"]], [None, 4, 4])
    objects = read(project / made["outputs"]["3mf"])
    check("3MF has their shape", [(o[0], round(volume(o[2], o[3])), o[1].get("wall_loops")) for o in objects], [('Plate <1> & "co"', round(volume(*objects[0][2:])), "3"), ("pin", 3800, "6"), ("cone", 3800, "6")])
    check("bodies stay together", [round(max(p[2] for p in o[2]) - min(p[2] for p in o[2]), 3) for o in objects[1:]], [22, 22])
    check("material is that of the print version", [p["material"] for p in made["parts"]], [None, "PETG", "PETG"])
    check("STL keeps the shown shape", "Only a 3MF file has the print versions" in made["warnings"][-1])
    check("the print version is printed as it is", [p["print_version"] for p in agentcad("slicer", "v2")[1]["parts"]], [None, None])
    agentcad("slicer", "v1", "--part", "cone", "--set", "wall_loops=7", "--settings-only")
    check("a setting goes to its table", ("wall_loops = 7" in config.read_text(), "parts.cone.slicer" in config.read_text()), (True, False))
    config.write_text('[production.parts.pin]\nprint_version = "nope"\n')
    for words in ([], ["--part", "pin", "--set", "a=1"]):
        status, made = agentcad("slicer", "v1", *words)
        check(f"no such version: {' '.join(words)}", (status, "'pin' is printed as 'nope'" in made["message"]), (1, True))
    check("but it is shown", [p["print_version"] for p in agentcad("slicer", "v1", "--settings-only")[1]["parts"]][1], {"source": "nope"})
    config.write_text('[production]\nprint_version = "flat"\n')
    check("not for every part", "belongs to one part" in agentcad("slicer", "v1")[1]["message"])
    config.write_text(TOML)


def viewer(url, project, agentcad):
    token = url.rstrip("/").split("/")[-1]

    def ask(path, body=None, key=token):
        request = urllib.request.Request(url + path, None if body is None else json.dumps(body).encode(), {"X-AgentCAD-Review-Token": key})
        try:
            with urllib.request.urlopen(request, timeout=60) as answer: return answer.status, answer.headers["Content-Type"], answer.read()
        except urllib.error.HTTPError as error: return error.code, error.headers["Content-Type"], error.read()

    post = lambda body, key=token: (lambda a: (a[0], json.loads(a[2])))(ask("slicer", body, key))
    check("viewer: settings", [p["part_id"] for p in post({"version": 1})[1]["parts"]], list(VOLUMES))
    check("viewer: change", post({"version": 1, "parts": ["pin"], "settings": {"wall_loops": "9", "brim_width": None}})[1]["parts"][0]["own"], {"wall_loops": 9})
    status, made = post({"version": 1, "parts": ["pin"], "format": "3mf"})
    status, kind, data = ask(made["links"]["3mf"].split(token + "/")[1])
    check("viewer: file", (status, kind, data == (project / "v1_first/print/pin.3mf").read_bytes()), (200, "model/3mf", True))
    check("viewer: refused", [post(b)[0] for b in ({}, {"version": 99}, {"version": 1, "parts": []}, {"version": 1, "parts": [3]}, {"version": 1, "parts": ["--whole"]}, {"version": 1, "settings": {"a": 1}},
                                                  {"version": 1, "format": "3mf", "open": "/bin/sh"}, [])], [404, 404, 400, 400, 400, 400, 400, 404])
    check("viewer: without permission", post({"version": 1}, "0" * 64)[0], 403)
    (project / "v1_first/print/link.stl").symlink_to(project / "part.py")
    wanted = {"1/none.stl": 404, "1/../meta.json": 404, "1/..%2Fmeta.json": 404, "1/link.stl": 403, "99/pin.3mf": 404}
    check("viewer: only these files", {path: ask(f"print/{path}")[0] for path in wanted}, wanted)


def main():
    with tempfile.TemporaryDirectory(prefix="acad-slicer-") as temp:
        temp = Path(temp).resolve()
        project, home = temp / "project", temp / "home"
        project.mkdir(); home.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
        env.update(HOME=str(home), AGENTCAD_VIEWER_HOME=str(temp / "viewer"), AGENTCAD_NO_BROWSER="1", BROWSER="true", AGENTCAD_PYTHON=sys.executable,
                   AGENTCAD_SOCKET_PATH=str(temp / "d.sock"), AGENTCAD_PID_PATH=str(temp / "d.pid"), no_proxy="*")

        def agentcad(*words):
            ran = subprocess.run([str(NATIVE), *map(str, words)], cwd=project, env=env, capture_output=True, text=True, timeout=120)
            return ran.returncode, json.loads(ran.stdout)

        (project / "part.py").write_text(SCRIPT)
        agentcad("init", "--name", "demo")
        check("no version", agentcad("slicer")[1]["message"], "This project has no successful version.")
        status, run = agentcad("run", "part.py", "--label", "first", "--no-daemon")
        check("run", (status, run["status"]), (0, "success"))
        try:
            shapes(project, agentcad)
            settings(project, agentcad)
            bought(project, agentcad)
            print_versions(project, agentcad)
            viewer(run["project_viewer"]["url"], project, agentcad)
        finally:
            agentcad("viewer", "stop")
    print(f"{len(failures)} failures")
    sys.exit(bool(failures))


main()
