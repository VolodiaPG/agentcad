"""Make sure that `agentcad drawing` says the truth about parts of known size. Python has no such command to compare with.

    python blood/parity/technical_drawings.py

    AGENTCAD_NATIVE   the native agentcad (default: build/bin/agentcad)
    AGENTCAD_MCP      the native MCP server (default: the one beside it)

The parts are made here, so their dimensions are known. The size on paper comes from the lines in the PDF.
"""
import json
import math
import os
import re
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

NATIVE = Path(os.environ.get("AGENTCAD_NATIVE", Path(__file__).resolve().parent.parent / "build" / "bin" / "agentcad"))
MCP = Path(os.environ.get("AGENTCAD_MCP", NATIVE.with_name("agentcad_mcp")))
POINTS_PER_MM = 72 / 25.4

SCRIPT = """
from build123d import *
with BuildPart() as p:
    Box(80, 50, 12, align=(Align.MIN, Align.MIN, Align.MIN))
    with Locations((0, 0, 12)):
        Box(12, 50, 30, align=(Align.MIN, Align.MIN, Align.MIN))
    with Locations(*[(x, y, 12) for x in (24, 70) for y in (10, 40)]):
        CounterBoreHole(2.25, 4.5, 4.5)
    with Locations(Plane(origin=(12, 25, 30), x_dir=(0, 1, 0), z_dir=(1, 0, 0))):
        Hole(4, depth=8)
    fillet(p.edges().filter_by(Axis.Z).group_by(Axis.X)[-1], 6)
show_object(p.part, id="bracket", name="Winkel (Größe 1)")
show_object(Pos(45, 25, -5) * Cylinder(8, 25, align=(Align.CENTER, Align.CENTER, Align.MIN)), id="pin")
"""

FILES = """
import sys
from build123d import *
out = sys.argv[1]
with BuildPart() as p:
    Box(500, 400, 30)
    Hole(20)
export_step(p.part, f"{out}/plate.step")
export_step(Box(6000, 300, 300), f"{out}/beam.step")
with BuildPart() as p:
    Box(60, 40, 20)
    with Locations(Plane.XY.rotated((30, 0, 0))): Hole(4)
export_step(p.part, f"{out}/tilted.step")
with BuildPart() as p:
    Box(60, 40, 20)
    with Locations(Plane(origin=(5, 3, -10), z_dir=(0.6, 0, -0.8))): Hole(3, depth=10)
export_step(p.part, f"{out}/blind.step")
sleeve = Cylinder(10, 30, align=(Align.CENTER, Align.CENTER, Align.MIN)) - Cylinder(4, 22, align=(Align.CENTER, Align.CENTER, Align.MIN))
export_step(Compound(children=[Box(60, 40, 14, align=(Align.CENTER, Align.CENTER, Align.MIN)) - Cylinder(10, 99), sleeve]), f"{out}/sleeve.step")
export_step(Torus(20, 5), f"{out}/ring.step")
export_step(Compound(children=[Pos(10 * i, 0, 0) * Box(10, 10, 10) for i in range(3)]), f"{out}/row.step")
for count in (3, 30):
    export_step(Compound(children=[Pos(12 * i, 0, 0) * Box(10, 10, 1 + i) for i in range(count)]), f"{out}/boxes{count}.step")
"""

failures = []


def check(what, found, wanted=True):
    ok = found == wanted
    print(f"{'ok   ' if ok else 'FAIL '} {what}" + ("" if ok else f"\n        found  {found!r}\n        wanted {wanted!r}"))
    if not ok: failures.append(what)


class Pdf:
    """The pages of a PDF of this program: their size in mm, their straight lines in mm, and where a shared view lies."""

    def __init__(self, path):
        data = path.read_bytes()
        places = [int(line.split()[0]) for line in data[data.rindex(b"\nxref\n") + 1:].split(b"\n")[3:] if line.endswith(b" n ")]
        assert all(data[at:].startswith(b"%d 0 obj\n" % (i + 1)) for i, at in enumerate(places)), "the table of objects is wrong"
        self.data, self.pages = data, []
        # Views that are cut into pieces, in mm.
        self.shared = [self.straight(part[:part.index(b"\nendstream")].decode("latin-1").split("\n")) for part in data.split(b"/Subtype /Form")[1:]]
        for w, h, content in re.findall(rb"/Type /Page /Parent.*?/MediaBox \[0 0 (\S+) (\S+)\] /Contents (\d+) 0 R", data):
            start = data.index(b"stream\n", places[int(content) - 1]) + 7
            lines = data[start:data.index(b"\nendstream", start)].decode("latin-1").split("\n")
            offset = re.search(r"1 0 0 1 (\S+) (\S+) cm /V Do", lines[0])
            scale = next(float(x.split()[0]) for x in lines if x.endswith("0 0 cm"))
            self.pages.append({"size": (round(float(w) / POINTS_PER_MM, 2), round(float(h) / POINTS_PER_MM, 2)), "scale": scale,
                               "offset": offset and tuple(map(float, offset.groups())), "lines": self.straight(lines)})

    @staticmethod
    def straight(lines):
        out, at = [], None
        for line in lines:
            if line.endswith((" m", " l")):
                here = tuple(map(float, line.split()[:2]))
                if line.endswith(" l"): out.append((at, here))
                at = here
        return out

    @staticmethod
    def lengths(lines, scale=1):
        """The lengths on paper of the lines that run along the page or across it."""
        return {round(max(abs(a[0] - b[0]), abs(a[1] - b[1])) * scale, 2) for a, b in lines if a[0] == b[0] or a[1] == b[1]}


def main():
    with tempfile.TemporaryDirectory(prefix="acad-drawings-") as temp:
        temp = Path(temp).resolve()
        project, home = temp / "project", temp / "home"
        project.mkdir(); home.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
        env.update(HOME=str(home), AGENTCAD_VIEWER_HOME=str(temp / "viewer"), AGENTCAD_NO_BROWSER="1", BROWSER="true", AGENTCAD_PYTHON=sys.executable,
                   AGENTCAD_SOCKET_PATH=str(temp / "d.sock"), AGENTCAD_PID_PATH=str(temp / "d.pid"), no_proxy="*")
        # On a Mac, OpenCascade needs no home folder, but Python looks for its packages there.
        making = subprocess.Popen([sys.executable, "-c", FILES, str(project)])

        def agentcad(*words):
            ran = subprocess.run([str(NATIVE), *map(str, words)], cwd=project, env=env, capture_output=True, text=True, timeout=120)
            return ran.returncode, json.loads(ran.stdout)

        def drawn(*words):
            status, answer = agentcad("drawing", *words)
            if status: check(f"drawing {' '.join(map(str, words))}", answer, "a drawing"); sys.exit(1)
            return answer

        (project / "part.py").write_text(SCRIPT)
        agentcad("init", "--name", "demo")
        check("no version", agentcad("drawing")[1]["message"], "This project has no successful version.")
        status, run = agentcad("run", "part.py", "--label", "first")
        check("run", (status, run["status"]), (0, "success"))
        try:
            assert making.wait() == 0
            facts(project, agentcad, drawn)
            loose(project, agentcad, drawn)
            viewer(run["project_viewer"]["url"], project)
            mcp(project, env)
            measured(project, agentcad, drawn)
            production(project, agentcad, drawn)
            exploded(project, agentcad, drawn, run["project_viewer"]["url"])
        finally:
            making.wait()
            agentcad("viewer", "stop"); agentcad("daemon", "stop")
    print(f"{len(failures)} wrong")
    sys.exit(bool(failures))


def facts(project, agentcad, drawn):
    answer = drawn()
    check("version", [answer[k] for k in ("source", "version", "label", "paper", "projection", "warnings")], ["v1_first/output.step", 1, "first", "A4", "first_angle", []])
    bracket, pin = answer["drawings"]
    check("parts", (bracket["part_id"], bracket["name"], pin["part_id"]), ("bracket", "Winkel (Größe 1)", "pin"))
    check("size", bracket["size_mm"], {"x": 80.0, "y": 50.0, "z": 42.0})
    check("flat faces", bracket["flat_faces_mm"], {"x": [0.0, 4.0, 12.0, 80.0], "y": [0.0, 50.0], "z": [0.0, 7.5, 12.0, 42.0]})
    centers = [{"x": x, "y": y} for y in (10.0, 40.0) for x in (24.0, 70.0)]
    check("counterbored holes", bracket["holes"][0], {
        "name": "H1", "view": "top", "axis": "z", "count": 4, "centers_mm": centers, "centers_from_datum_mm": centers,
        "steps": [{"diameter_mm": 4.5, "through": True, "depth_mm": 7.5, "z_mm": [0.0, 7.5]}, {"diameter_mm": 9.0, "through": False, "opens_toward": "+z", "depth_mm": 4.5, "z_mm": [7.5, 12.0]}]})
    check("blind hole", bracket["holes"][1], {"name": "H2", "view": "left", "axis": "x", "count": 1, "centers_mm": [{"y": 25.0, "z": 30.0}], "centers_from_datum_mm": [{"y": 25.0, "z": 30.0}],
                                              "steps": [{"diameter_mm": 8.0, "through": False, "opens_toward": "+x", "depth_mm": 8.0, "x_mm": [4.0, 12.0]}]})
    check("rounded edges", bracket["rounded_edges"], [{"name": "E1", "view": "top", "axis": "z", "radius_mm": 6.0, "inside_corner": False, "count": 2}])
    check("pin", (pin["datum_mm"], pin["round_bodies"]), ({"x": 37.0, "y": 17.0, "z": -5.0}, [
        {"name": "B1", "view": "top", "axis": "z", "count": 1, "centers_mm": [{"x": 45.0, "y": 25.0}], "centers_from_datum_mm": [{"x": 8.0, "y": 8.0}], "steps": [{"diameter_mm": 16.0, "length_mm": 25.0, "z_mm": [-5.0, 20.0]}]}]))
    check("files", sorted(p.name for p in (project / "v1_first/drawings").iterdir()), sorted(f"{n}.{e}" for n in ("bracket", "pin") for e in ("json", "pdf", "png", "svg")))
    saved = json.loads((project / pin["outputs"]["json"]).read_text())
    check("saved data", ({k: v for k, v in saved.items() if k in pin and k != "outputs"}, saved["outputs"], [saved[k] for k in ("model", "units")], "tolerances" in saved["how_to_read"]),
          ({k: v for k, v in pin.items() if k != "outputs"}, {e: f"pin.{e}" for e in ("pdf", "svg", "png", "json")}, ["demo, v1 first", "mm"], True))
    svg = (project / bracket["outputs"]["svg"]).read_text()
    check("sheet", (svg.count("H1: 4× Ø4.5 through"), svg.count("Ø9 × 4.5 deep"), svg.count("Winkel (Größe 1)") > 0), (1, 1, True))
    # The pin is on a sheet at 5:1, and on paper it has its true size.
    for part, sides in ((bracket, {80.0, 50.0, 42.0}), (pin, {16.0, 25.0})):
        pdf = Pdf(project / part["outputs"]["pdf"])
        page = pdf.pages[0]
        check(f"{part['part_id']} on paper", (len(pdf.pages), page["size"], sides - pdf.lengths(page["lines"], page["scale"] / POINTS_PER_MM)), (1, (297.0, 210.0), set()))
    check("the printer keeps the size", b"/PrintScaling /None" in pdf.data)
    check("scale of the sheet", pin["sheet"]["scale"], "5:1")
    for source in ("current", "latest", "1", "v1", "first", "v1_first", "v1_first/output.step"):
        check(f"source {source}", [d["part_id"] for d in drawn(source, "--part", "pin")["drawings"]], ["pin"])
    whole = drawn("--whole")["drawings"][0]
    check("whole", (whole["part_id"], whole["name"], whole["size_mm"]["z"]), ("whole", "demo", 47.0))
    own = lambda rows: [{k: v for k, v in row.items() if k not in ("part_id", "centers_from_datum_mm")} for row in rows]
    check("whole has the holes and bodies of its parts", (own(whole["holes"]), own(whole["round_bodies"])), (own(bracket["holes"]), own(pin["round_bodies"])))
    check("whole says whose they are", ([row["part_id"] for row in whole["holes"] + whole["round_bodies"]], [part["part_id"] for part in whole["parts"]]), (["bracket", "bracket", "pin"], ["bracket", "pin"]))
    # A sleeve in the hole of a plate has the same axis, but its hole isn't a step of the other one.
    sleeve = drawn("sleeve.step", "--whole")["drawings"][0]
    check("one part in the hole of another", [(h["steps"][0]["diameter_mm"], h["steps"][0]["through"], h["steps"][0].get("opens_toward"), len(h["steps"])) for h in sleeve["holes"]],
          [(20.0, True, None, 1), (8.0, False, "-z", 1)])
    for words, message in ((("--part", "nope"), "No part has the id 'nope'."), (("--part", "pin", "--whole"), "--whole and --part can't be used together."),
                           (("nope",), "'nope' is neither a version nor a STEP file."), (("nope.step",), "There is no file 'nope.step'."), (("part.py",), "'part.py' is not a STEP file. Its name must end in .step or .stp.")):
        status, answer = agentcad("drawing", *words)
        check(" ".join(words), (status, answer["status"], answer["message"]), (1, "error", message))
    check("ids to choose from", agentcad("drawing", "--part", "nope")[1]["available_ids"], ["bracket", "pin"])
    (project / "broken.step").write_text("ISO-10303-21;\nHEADER;\n")
    check("broken file", (lambda s, a: (s, a["status"]))(*agentcad("drawing", "broken.step")), (1, "malformed"))


def measured(project, agentcad, drawn):
    """Writing a complex shape to STEP and reading it again changes its numbers a little. The saved parts still have to be found."""
    file = project / "v1_first/meta.json"
    kept = file.read_text()
    meta = json.loads(kept)
    pin = next(part["metrics"] for part in meta["parts"] if part["id"] == "pin")
    pin["edge_count"] += 2; pin["volume"] *= 1.000004; pin["bounding_box"]["x"][0] += 0.002
    file.write_text(json.dumps(meta))
    check("a part with slightly other numbers", [d["part_id"] for d in drawn("v1")["drawings"]], ["bracket", "pin"])
    # The volume of a thin free-form part can change by more than its place does. The order of the parts then decides.
    pin["volume"] *= 1.01
    file.write_text(json.dumps(meta))
    answer = drawn("v1", "--part", "pin")
    check("a part with another volume", ([d["size_mm"]["z"] for d in answer["drawings"]], answer["warnings"]), ([25.0], []))
    pin["bounding_box"]["x"] = [x + 5 for x in pin["bounding_box"]["x"]]
    file.write_text(json.dumps(meta))
    status, answer = agentcad("drawing", "v1", "--part", "pin")
    check("a part that isn't in the file", (status, answer["message"], answer["next_actions"]),
          (1, "The STEP file has no shape where the version's saved data has 'pin'. Draw the whole model instead.", ["agentcad drawing v1 --whole"]))
    answer = drawn("v1")
    check("the parts beside it", ([d["part_id"] for d in answer["drawings"]], answer["warnings"]),
          (["bracket"], ["The STEP file has no shape where the version's saved data has 'pin'. The other parts have drawings, but they don't show fits with a part that is missing."]))
    check("one part beside it", [d["part_id"] for d in drawn("v1", "--part", "bracket")["drawings"]], ["bracket"])
    check("the whole model with it", [(d["part_id"], d["size_mm"]["z"]) for d in drawn("v1", "--whole")["drawings"]], [("whole", 47.0)])
    file.write_text(kept)


def production(project, agentcad, drawn):
    """What agentcad.toml says about making the parts, and how the parts fit."""
    config = project / "agentcad.toml"
    none = {"material": None, "process": None, "tolerance_mm": None, "hole_tolerance_mm": None, "process_settings": None, "slicer": None, "notes": None, "print_version": None}
    check("nothing stated", (drawn("--part", "pin")["drawings"][0]["production"], agentcad("context")[1]["production"]), (None, None))
    # The sleeve of 20 mm is in a hole of 20 mm.
    rows = [drawn("sleeve.step", "--part", part)["drawings"][0]["fits"] for part in ("solid_1", "solid_2")]
    fit = {"hole": {"part_id": "solid_1", "name": "H1", "diameter_mm": 20.0}, "body": {"part_id": "solid_2", "name": "B1", "diameter_mm": 20.0}, "count": 1, "shared_length_mm": 14.0,
           "play_on_diameter_mm": {"in_model": 0.0, "least": None, "most": None}, "goes_in": None}
    check("fit, from both parts", rows, [[fit], [fit]])
    config.write_text('''[production]
material = "PLA"
process = "3D printing"
tolerance_mm = 0.2
hole_tolerance_mm = [0, 0.3]
process_settings = { layer_height_mm = 0.2 }
[production.parts.pin]
material = "Stahl (1.4301)"
tolerance_mm = [-0.05, 0]
notes = "Bought."
''')
    common = {**none, "material": "PLA", "process": "3D printing", "tolerance_mm": {"lowest": -0.2, "highest": 0.2}, "hole_tolerance_mm": {"lowest": 0.0, "highest": 0.3}, "process_settings": {"layer_height_mm": 0.2}}
    steel = {**common, "material": "Stahl (1.4301)", "tolerance_mm": {"lowest": -0.05, "highest": 0.0}, "notes": "Bought."}
    bracket, pin = drawn()["drawings"]
    check("made of", (bracket["production"], pin["production"]), (common, steel))
    check("context", agentcad("context")[1]["production"], {"every_part": common, "parts": {"pin": steel}})
    svg = (project / pin["outputs"]["svg"]).read_text()
    check("on the sheet", [svg.count(words) for words in ("Stahl (1.4301)", "3D printing", "-0.05 / 0, holes 0 / +0.3", "Bought.")], [1] * 4)
    whole = drawn("--whole")["drawings"][0]
    check("whole: what the parts have in common", (whole["production"], [part["production"] for part in whole["parts"]]), ({**common, "material": None, "tolerance_mm": None}, [common, steel]))
    check("a STEP file from elsewhere", drawn("plate.step")["drawings"][0]["production"], None)
    # What is true of a 3D printer is not true of a lathe.
    stated = config.read_text()
    config.write_text(stated.replace('notes = "Bought."', 'process = "turning"'))
    turned = {**none, "material": "Stahl (1.4301)", "process": "turning", "tolerance_mm": {"lowest": -0.05, "highest": 0.0}}
    check("another process", agentcad("context")[1]["production"], {"every_part": common, "parts": {"pin": turned}})
    config.write_text(stated)
    # A hole of 20 mm that is 0 to 0.3 larger, and a shaft of 19.8 mm that is up to 0.05 smaller.
    (project / "fit.py").write_text("""
from build123d import *
show_object(Box(60, 40, 14, align=(Align.CENTER, Align.CENTER, Align.MIN)) - Cylinder(10, 99), id="plate")
show_object(Pos(0, 0, 4) * Cylinder(9.9, 30, align=(Align.CENTER, Align.CENTER, Align.MIN)), id="pin")
""")
    agentcad("run", "fit.py", "--label", "fit")
    fits = drawn("--part", "pin")["drawings"][0]
    check("fit with tolerances", ([(f["shared_length_mm"], f["play_on_diameter_mm"], f["goes_in"]) for f in fits["fits"]], fits["nearest_part"]),
          ([(10.0, {"in_model": 0.2, "least": 0.2, "most": 0.55}, "always")], {"part_id": "plate", "surface_distance_mm": 0.1}))
    svg = (project / fits["outputs"]["svg"]).read_text()
    check("fit on the sheet", svg.count("sits in plate, play 0.2"), 1)
    # Holes that come out smaller than the shaft, some or all of them. Both parts have the same warning, and the answer has it once.
    for low, high, goes_in, how, play in ((-0.3, 0, "sometimes", "can be", "-0.3 to 0.4"), (-1, -0.5, "never", "is", "-1 to -0.1")):
        config.write_text(f"[production]\ntolerance_mm = 0.2\nhole_tolerance_mm = [{low}, {high}]\n")
        answer = drawn()
        check(f"goes in {goes_in}", ([d["fits"][0]["goes_in"] for d in answer["drawings"]], answer["warnings"]),
              ([goes_in] * 2, [f"Part 'pin' (B1) {how} too large for the hole H1 of part 'plate': with their tolerances, the play is {play} mm on the diameter."]))
    config.write_text(f"[production]\nnotes = '{'Many words. ' * 30}'\n")
    check("a note that is too long", ["has no room for all of this: notes." in w for w in drawn("--part", "pin")["warnings"]], [True])
    config.write_text("[production]\nmaterial = 'PLA'\n[production.parts.axle]\nmaterial = 'PETG'\n")
    check("facts for an unknown part", drawn("--part", "pin")["warnings"], ["agentcad.toml has [production.parts.axle], but no version has a part 'axle'. The parts of this one are plate, pin."])
    # Only the first version has the bracket.
    config.write_text("[production.parts.bracket]\nmaterial = 'PETG'\n")
    check("facts for a part of another version", drawn("--part", "pin")["warnings"], [])
    for words, why in (("tolerence_mm = 1", "[production] has the unknown key 'tolerence_mm'"), ("tolerance_mm = -1", "tolerance_mm in [production] must be"), ("tolerance_mm = [1]", "tolerance_mm in [production] must be"),
                       ("hole_tolerance_mm = 'H7'", "hole_tolerance_mm in [production] must be"), ("material = 7", "material in [production] must be text"),
                       ("process_settings = 1", "process_settings in [production] must be a table"), ("parts = 1", "[production.parts] must have"),
                       ("[production.parts]\npin = 1", "[production.parts.pin] must be a table"), ("material", "")):
        config.write_text(f"[production]\n{words}\n")
        status, answer = agentcad("drawing")
        told = agentcad("context")[1] if words != "material" else {"production": {"error": why}}
        check(f"refused: {words!r}", (status, why in answer["message"], why in told["production"]["error"]), (1, True, True))
    # `viewer stop` reads the file too.
    config.unlink()


def exploded(project, agentcad, drawn, url):
    """All parts in one picture. `tests/test_viewer_explode_browser.py` expects the same distances from the button in the viewer."""
    (project / "housing.py").write_text("""
from build123d import *
low = (Align.CENTER, Align.CENTER, Align.MIN)
show_object(Box(80, 60, 30, align=low) - Pos(0, 0, 3) * Box(74, 54, 30, align=low), id="housing", name="Housing")
show_object(Pos(0, 0, 8) * Box(60, 40, 2, align=low), id="board", name="Board")
show_object(Pos(0, 0, 30) * Box(80, 60, 3, align=low), id="lid", name="Lid")
for i, x in enumerate((-30, 30), 1):
    show_object(Pos(x, 20, 33) * Cylinder(3, 2, align=low) + Pos(x, 20, 25) * Cylinder(1.5, 8, align=low), id=f"screw_{i}", name=f"Screw {i}")
""")
    agentcad("run", "housing.py", "--label", "housing")
    (project / "agentcad.toml").write_text("[production]\nmaterial = 'PLA'\n[production.parts.board]\nmaterial = 'FR4'\n")
    answer = drawn("housing", "--exploded")
    view = answer["drawings"][0]
    version = answer["version"]
    check("exploded", (view["part_id"], view["sheet"]["scale"], view["exploded_along"], answer["warnings"]), ("exploded", "not to scale", "z", []))
    check("exploded: distances", {p["part_id"]: p["moved_mm"] for p in view["parts"]}, {"housing": 0.0, "board": 26.8, "lid": 26.8, "screw_1": 39.6, "screw_2": 39.6})
    check("exploded: numbers and materials", [(p["number"], p["production"]["material"]) for p in view["parts"]], [(1, "PLA"), (2, "FR4"), (3, "PLA"), (4, "PLA"), (5, "PLA")])
    svg = (project / view["outputs"]["svg"]).read_text()
    check("exploded: parts list", [svg.count(f">{words}<") for words in ("Housing", "Screw 2", "FR4", "not to scale")], [1] * 4)
    # Each number is in the list and beside the picture.
    check("exploded: numbers", [svg.count(f">{i}<") for i in range(1, 6)], [2] * 5)
    check("exploded: one page", len(Pdf(project / view["outputs"]["pdf"]).pages), 1)
    saved = json.loads((project / view["outputs"]["json"]).read_text())
    check("exploded: saved data", (saved["parts"], "moved_mm" in saved["how_to_read"], saved["outputs"]["pdf"]), (view["parts"], True, "exploded.pdf"))
    check("exploded: chosen axis", drawn("housing", "--exploded", "--along", "x")["drawings"][0]["exploded_along"], "x")
    # Boxes that touch in a row are not above each other, so they come apart to the side.
    row = drawn("row.step", "--exploded")["drawings"][0]
    check("exploded: a row of boxes", (row["exploded_along"], [p["moved_mm"] for p in row["parts"]], row["outputs"]["svg"]), ("x", [0.0, 1.8, 3.6], "drawings/row_exploded.svg"))
    for words, message in ((("housing", "--exploded", "--whole"), "--exploded shows every part, so it can't be used together with --whole or --part."), (("housing", "--along", "x"), "--along needs --exploded."),
                           (("plate.step", "--exploded"), "An exploded view needs at least two parts, and 'plate.step' has one.")):
        status, answer = agentcad("drawing", *words)
        check(" ".join(words), (status, answer.get("message")), (1, message))
    base, token = url[:url.index("/projects")], url.rstrip("/").split("/")[-1]
    for along, wanted in (("y", (200, "y")), (None, (200, "z")), ("up", (400, None))):
        request = urllib.request.Request(url + "drawing", json.dumps({"version": version, "exploded": True, "along": along}).encode(), {"X-AgentCAD-Review-Token": token})
        try:
            with urllib.request.urlopen(request, timeout=60) as reply: found = reply.status, json.loads(reply.read())["drawing"]["exploded_along"]
        except urllib.error.HTTPError as error: found = error.code, None
        check(f"viewer: exploded along {along}", found, wanted)
    (project / "agentcad.toml").unlink()


def loose(project, agentcad, drawn):
    plate = drawn("plate.step")["drawings"][0]
    check("files beside a STEP file", plate["outputs"]["pdf"], "drawings/plate_whole.pdf")
    pdf, rows = Pdf(project / plate["outputs"]["pdf"]), plate["pdf_pages"]
    check("pages", (len(pdf.pages), [r["page"] for r in rows]), (len(rows), list(range(1, len(rows) + 1))))
    check("first page, then true size", [r["scale"] for r in rows], ["1:5"] + ["1:1"] * (len(rows) - 1))
    # Neighboring pieces of the same view share 10 mm of a page that is 277 mm wide.
    top = [(row["piece"], page["offset"]) for row, page in zip(rows, pdf.pages) if row["view"] == "top"]
    places = dict(top)
    check("pieces of the top view", (len(top), round(places["A1"][0] - places["B1"][0], 3)), (rows[-3]["pieces"], 267.0))
    check("the pieces are in true size", ([sides - pdf.lengths(lines) for lines, sides in zip(pdf.shared, ({500.0, 30.0}, {500.0, 400.0}, {400.0, 30.0}))],
                                          {round(page["scale"], 6) for page in pdf.pages}), ([set()] * 3, {round(POINTS_PER_MM, 6)}))
    answer = drawn("beam.step")
    beam = answer["drawings"][0]
    check("too large for paper", (sorted(beam["outputs"]), beam["pdf_pages"], len(answer["warnings"]), beam["sheet"]["scale"]), (["json", "png", "svg"], [], 1, "1:50"))
    # The top of the box is 10 above the middle, and the hole leans by 30 degrees around X.
    tilted = drawn("tilted.step")["drawings"][0]
    lean = round(10 * math.tan(math.radians(30)), 3)
    check("tilted hole", (tilted["holes"], tilted["tilted_holes"], tilted["not_dimensioned"]["tilted_cylinders"]), ([], [
        {"name": "H1", "view": "top", "tilted_from": "z", "angle_degrees": 30.0, "count": 1, "diameter_mm": 8.0, "through": True, "depth_mm": round(20 / math.cos(math.radians(30)), 3),
         "centers_mm": [{"enters": {"x": 0.0, "y": -lean, "z": 10.0}, "ends": {"x": 0.0, "y": lean, "z": -10.0}}],
         "centers_from_datum_mm": [{"x": 30.0, "y": round(20 - lean, 3)}]}], 0))
    # A hole of 10 mm from below, along (-0.6, 0, 0.8).
    check("tilted blind hole", drawn("blind.step")["drawings"][0]["tilted_holes"], [
        {"name": "H1", "view": "top", "tilted_from": "z", "angle_degrees": 36.87, "count": 1, "diameter_mm": 6.0, "through": False, "depth_mm": 10.0,
         "centers_mm": [{"enters": {"x": 5.0, "y": 3.0, "z": -10.0}, "ends": {"x": -1.0, "y": 3.0, "z": -2.0}}],
         "centers_from_datum_mm": [{"x": 35.0, "y": 23.0}]}])
    # The visible outline of a ring reaches both ends of the front view, which is at 2:1 in the upper left corner.
    ring = drawn("ring.step")["drawings"][0]
    visible = re.findall(r'<path d="([^"]*)"', (project / ring["outputs"]["svg"]).read_text())[-1]
    ends = [float(x) for x, y in re.findall(r"([0-9.]+) ([0-9.]+)(?=[ML]|$)", visible) if float(x) < 150 and float(y) < 60 and float(x) > 11]
    check("ring", (ring["size_mm"], ring["sheet"]["scale"], round(max(ends) - min(ends))), ({"x": 50.0, "y": 50.0, "z": 10.0}, "2:1", 100))
    answer = drawn("boxes3.step")
    check("solids without names", ([d["part_id"] for d in answer["drawings"]], len(answer["warnings"])), (["solid_1", "solid_2", "solid_3"], 1))
    status, answer = agentcad("drawing", "boxes30.step")
    check("too many parts", (status, len(answer["available_ids"])), (1, 30))
    check("one of many", [d["size_mm"]["z"] for d in drawn("boxes30.step", "--part", "solid_30")["drawings"]], [30.0])
    check("many as one", len(drawn("boxes30.step", "--whole")["drawings"]), 1)
    answer = drawn("plate.step", "--build-dir", "out")
    path = answer["drawings"][0]["outputs"]["svg"]
    check("build folder", (path.startswith("out/derived/drawing/plate-"), (project / path).is_file()), (True, True))


def viewer(url, project):
    token = url.rstrip("/").split("/")[-1]
    base = url[:url.index("/projects")]

    def ask(path, body=None, headers=None):
        request = urllib.request.Request(base + path if path.startswith("/") else url + path, None if body is None else json.dumps(body).encode(), headers or {})
        try:
            with urllib.request.urlopen(request, timeout=60) as answer: return answer.status, answer.headers["Content-Type"], answer.read()
        except urllib.error.HTTPError as error: return error.code, error.headers["Content-Type"], error.read()

    def draw(body, key=token):
        status, _, data = ask("drawing", body, {"X-AgentCAD-Review-Token": key})
        return status, json.loads(data)

    status, made = draw({"version": 1, "part": "pin"})
    check("viewer: part", (status, made["drawing"]["part_id"], sorted(made["links"])), (200, "pin", ["json", "pdf", "png", "svg"]))
    for ending, kind in (("json", "application/json"), ("pdf", "application/pdf"), ("svg", "image/svg+xml"), ("png", "image/png")):
        status, found, data = ask(made["links"][ending])
        check(f"viewer: {ending}", (status, found, data == (project / f"v1_first/drawings/pin.{ending}").read_bytes()), (200, kind, True))
    check("viewer: whole", draw({"version": 1, "part": None})[1]["drawing"]["part_id"], "whole")
    check("viewer: unknown part", draw({"version": 1, "part": "nope"}), (400, {"message": "No part has the id 'nope'."}))
    check("viewer: option as part", draw({"version": 1, "part": "--whole"})[0], 400)
    check("viewer: other version", draw({"version": 2, "part": None})[0], 404)
    check("viewer: no version", [draw(b)[0] for b in ({}, {"version": "1/.."}, {"version": 1, "part": 3}, [])], [404, 404, 400, 404])
    check("viewer: without permission", draw({"version": 1, "part": None}, "0" * 64), (403, {"message": "Invalid drawing capability"}))
    (project / "v1_first/drawings/other.txt").write_text("no")
    (project / "v1_first/drawings/link.svg").symlink_to(project / "part.py")
    wanted = {"1/none.svg": 404, "2/pin.svg": 404, "1/other.txt": 404, "1/../meta.json": 404, "1/..%2Fmeta.json": 404, "1/.svg": 404, "1/link.svg": 403, "pin.svg": 404}
    check("viewer: only drawings", {path: ask(f"drawings/{path}")[0] for path in wanted}, wanted)


def mcp(project, env):
    calls = [{"cwd": str(project)}, {"cwd": str(project), "source": "v1", "parts": "pin", "images": False}, {"cwd": str(project), "source": "boxes30.step", "whole": True}, {"cwd": str(project), "part": "pin"},
             {"cwd": str(project), "source": "v1", "exploded": True, "along": "z"}]
    messages = [{"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "check", "version": "1"}}},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                *[{"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": "drawing", "arguments": a}} for i, a in enumerate(calls)]]
    server = subprocess.Popen([str(MCP)], cwd=project, env={**env, "AGENTCAD_CLI": str(NATIVE)}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    server.stdin.write("".join(json.dumps(m) + "\n" for m in messages)); server.stdin.flush()
    answers = {}
    while len(answers) < len(calls) + 1:
        message = json.loads(server.stdout.readline())
        if "id" in message: answers[message["id"]] = message["result"]
    server.stdin.close(); server.wait(timeout=30)
    both, one, whole, wrong, apart = (answers[i + 1] for i in range(5))
    check("MCP: pictures", ([c["type"] for c in both["content"]], json.loads(both["content"][0]["text"])["images_attached"]), (["text", "image", "image"], ["bracket", "pin"]))
    check("MCP: one part", ([c["type"] for c in one["content"]], [d["part_id"] for d in json.loads(one["content"][0]["text"])["drawings"]]), (["text"], ["pin"]))
    check("MCP: whole", json.loads(whole["content"][0]["text"])["images_attached"], ["whole"])
    check("MCP: exploded", json.loads(apart["content"][0]["text"])["images_attached"], ["exploded"])
    check("MCP: unknown argument", (wrong["isError"], "Invalid drawing arguments" in wrong["content"][0]["text"]), (True, True))


if __name__ == "__main__":
    main()
