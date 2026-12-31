"""Projects for the cases, made with the Python agentcad."""
import json
import os
import shutil
import socket
import subprocess
import sys
from pathlib import Path

PLATE = """width = 60
box = Box(width, 40, 12)
part = box - [Pos(x, y, 0) * Cylinder(3, 20) for x in (-22, 22) for y in (-12, 12)]
show_object(part)
"""


def agentcad(folder, *argv, check=True):
    env = {**os.environ, "AGENTCAD_DAEMON": "1", "BROWSER": "true", "HOME": str(folder.parent / "home")}
    done = subprocess.run([sys.executable, "-m", "agentcad", *argv], cwd=folder, env=env, capture_output=True, text=True)
    if check and done.returncode: raise SystemExit(f"setup failed: agentcad {' '.join(argv)}\n{done.stdout}\n{done.stderr}")
    return done


def empty(folder): pass


def fresh(folder): agentcad(folder, "init", "--name", "demo")


def cadquery(folder):
    """A project that an earlier release made for CadQuery."""
    fresh(folder)
    manifest = folder / "agentcad.json"
    manifest.write_text(json.dumps({**json.loads(manifest.read_text()), "runtime": "cadquery"}, indent=2) + "\n")


def built(folder):
    """Two versions of a plate with four holes."""
    fresh(folder)
    (folder / "plate.py").write_text(PLATE)
    agentcad(folder, "run", "plate.py", "--label", "first", "--no-view")
    agentcad(folder, "run", "plate.py", "--label", "second", "--no-view", "--params", "width=70")
    (folder / "below").mkdir()
    return {"step": "v1_first/output.step", "step2": "v2_second/output.step"}


def lost(folder):
    """History that `recover` would have to repair, and guides that are out of date."""
    values = built(folder)
    shutil.copytree(folder / "v1_first", folder / "v3_lost")
    (folder / "v2_second" / "meta.json").unlink()
    (folder / "v4").mkdir(); (folder / "v04_x").mkdir(); (folder / "v0_no").mkdir()
    text = (folder / "AGENTS.md").read_text()
    (folder / "AGENTS.md").write_text(text.replace("agentcad-guide: ", "agentcad-guide: 0"))
    shutil.rmtree(folder / ".claude")
    return values


def damaged(folder):
    values = lost(folder)
    (folder / "v2_second" / "meta.json").write_text("{")
    return values


def checked(folder):
    """A failed specification check that is saved with the version."""
    values = built(folder)
    (folder / "spec.json").write_text(json.dumps({"features": [{"name": "holes", "type": "cylinder", "diameter_mm": 6, "count": 9}]}))
    answer = json.loads(agentcad(folder, "check-spec", "v1_first/output.step", "spec.json", check=False).stdout)
    assert answer["passed"] is False and any((folder / ".agentcad" / "intent").iterdir()), answer
    return values


def configured(folder):
    """A build folder set in agentcad.toml."""
    (folder / "agentcad.toml").write_text('# project\nbuild_dir = "./out dir"  # generated files\n')
    fresh(folder)
    (folder / "plate.py").write_text(PLATE)
    agentcad(folder, "run", "plate.py", "--label", "first", "--no-view")
    (folder / "below").mkdir()
    return {"step": "out dir/v1_first/output.step"}


def reviewed(folder):
    values = built(folder)
    agentcad(folder, "review", "comment", "--help")
    (folder / ".agentcad" / "reviews").mkdir()
    (folder / ".agentcad" / "reviews" / "comments.json").write_text(json.dumps({"schema_version": 1, "comments": [{"id": "c1", "status": "open"}]}))
    return values


def broken(folder):
    fresh(folder)
    (folder / "agentcad.json").write_text('{"name": "demo", "versions": [{"version": 1}]}')


def noted(folder):
    """A project whose guide files have the user's own text before and after the managed block."""
    fresh(folder)
    (folder / "AGENTS.md").write_text("# Mine\n\nKeep this.\n\n" + (folder / "AGENTS.md").read_text() + "\n\n## After\n\nAnd this.  \n\n")
    (folder / "CLAUDE.md").write_bytes(b"\xef\xbb\xbfnotes\r\nwith CRLF\r\n\r\n<!-- agentcad:start -->\r\nold\r\n<!-- agentcad:end -->\r\ntail\r\n")


def notes_only(folder):
    """Guide files of the user's own and no project: no markers, a lone marker, markers in the wrong order, empty."""
    (folder / "CLAUDE.md").write_text("<!-- agentcad:end -->\nfirst\n<!-- agentcad:start -->\n")
    (folder / "AGENTS.md").write_text("  \n\n")


def only_claude(folder): (folder / "CLAUDE.md").write_text("# Claude\n<!-- agentcad:start -->\nno end\x0c\n\x1c\n")


def latin1(folder):
    """A guide file that is not UTF-8."""
    fresh(folder)
    (folder / "CLAUDE.md").write_bytes(b"caf\xe9\n")


def latin1_only(folder): (folder / "AGENTS.md").write_bytes(b"caf\xe9\n")


def in_the_way(folder):
    """A file where the skill folder goes."""
    (folder / ".claude").write_text("x")


def guide_folder(folder): (folder / "AGENTS.md").mkdir()


def cad_inputs(folder):
    for name in ("b.STEP", "A.stp", "a plate.brep", ".step", "note.txt"): (folder / name).write_text("x")
    (folder / "c.step").mkdir()


def brep_input(folder): (folder / "it's a part.BREP").write_text("x")


def parent_project(folder):
    cadquery(folder)
    (folder / "below").mkdir()


def configured_empty(folder): (folder / "agentcad.toml").write_text('build_dir = "gen"\n')


def scripts(folder):
    fresh(folder)
    for name in ("edit.py", "it's.py", "b.py"): (folder / name).write_text("")


def one_script(folder): (folder / "part.py").write_text("")


def many_scripts(folder):
    for i in range(7): (folder / f"s{i}.py").write_text("")


def edit_only(folder): (folder / "edit.py").write_text("")


def broken_cadquery(folder):
    cadquery(folder)
    (folder / "agentcad.json").write_text("{")


def viewer_parts(folder):
    """Two versions with named parts and a group, a build without parts metadata, and loose copies of the models."""
    fresh(folder)
    script = ('base = Box(40, 30, 5)\nlid = Pos(0, 0, 10) * Box(width, 30, 2)\npin = Pos(0, 0, 20) * Cylinder(2, 6)\n'
              'show_object(base, name="base", part_of="frame", options={"color": "#aa0000"})\n'
              'show_object(lid, name="lid", part_of="frame")\nshow_object(pin, name="pin", options={"color": "green"})\n')
    (folder / "parts.py").write_text("width = 40\n" + script)
    agentcad(folder, "run", "parts.py", "--label", "first", "--no-view")
    agentcad(folder, "run", "parts.py", "--label", "second", "--no-view", "--params", "width=50")
    (folder / "below").mkdir()
    shutil.copy(folder / "v1_first" / "output.glb", folder / "loose.glb")
    shutil.copy(folder / "v2_second" / "output.glb", folder / "other.glb")
    shutil.copy(folder / "v1_first" / "output.step", folder / "loose.step")
    (folder / "spec.json").write_text('{"features": []}')
    return {}


CONFIGURED_SECRET = "5" * 64
CONFIGURED_PORTS = []


def saved_service(folder):
    """A configured build root holds its own service state. A saved port and secret make both programs use one service."""
    state = folder / "out" / ".agentcad" / "viewer"
    state.mkdir(parents=True, exist_ok=True)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    (state / "config.json").write_text(json.dumps({"port": port, "secret": CONFIGURED_SECRET}))
    CONFIGURED_PORTS.append(port)


def viewer_parts_configured(folder):
    (folder / "agentcad.toml").write_text('build_dir = "out"\n')
    viewer_parts_in(folder)
    saved_service(folder)
    return {}


def viewer_parts_in(folder):
    fresh(folder)
    (folder / "parts.py").write_text('show_object(Box(10, 10, 2), name="base")\nshow_object(Pos(0, 0, 5) * Box(4, 4, 2), name="lid")\n')
    agentcad(folder, "run", "parts.py", "--label", "first", "--no-view")
    shutil.copy(folder / "out" / "v1_first" / "output.glb", folder / "loose.glb")


def viewer_damaged_parts(folder):
    viewer_parts(folder)
    (folder / "v2_second" / "meta.json").unlink()
    (folder / "v1_first" / "output.glb").unlink()
    return {}


def retained(folder):
    """Retained attempts: accepted, staged, failed checks, deferred checks, promoted, refused and imported."""
    fresh(folder)
    (folder / "plate.py").write_text(PLATE)
    (folder / "bad.py").write_text("raise ValueError('boom ü')\n")
    flag = "--experimental-changes"

    def run(label, *extra, script="plate.py"):
        done = agentcad(folder, "run", script, "--label", label, "--no-view", "--no-daemon", flag, *extra, check=False)
        answer = json.loads(done.stdout)
        assert "change" in answer and "revision_id" in answer["change"], (label, done.stdout, done.stderr)
        return answer["change"]["revision_id"]

    values = {"first": run("first")}
    spec = {"schema_version": 1, "checks": [{"check_id": "width", "kind": "dimension", "axis": "x", "expected_mm": 60}]}
    (folder / "spec.json").write_text(json.dumps(spec))
    values["staged"] = run("staged", "--stage", "--params", "width=60", "--checks", "spec.json")
    done = agentcad(folder, "promote", values["staged"], "--idempotency-key", "key-1", flag, check=False)
    assert json.loads(done.stdout)["status"] == "success", done.stdout
    values["wrong"] = run("wrong", "--params", "width=70")
    done = agentcad(folder, "promote", values["wrong"], "--idempotency-key", "key-2", flag, check=False)
    assert json.loads(done.stdout)["status"] == "not_promoted", done.stdout
    values["deferred"] = run("deferred", "--defer-checks")
    values["failed"] = run("failed", script="bad.py")
    values["again"] = run("again", "--stage", "--params", "width=60")
    (folder / "below").mkdir()
    return values


def plain_stage_served(folder):
    values = plain_stage_configured(folder)
    saved_service(folder)
    return values


def retained_files(folder):
    """Retained changes with their own checks: one that passed, and one whose checks wait."""
    values = retained(folder)
    (folder / "good.json").write_text(json.dumps(GOOD_SPEC))
    attempts = ".agentcad/changes/attempts"
    return {name: f"{attempts}/{values[name]}/geometry/output.step" for name in ("staged", "deferred", "first")}


def plain_stage(folder):
    """A staged candidate without declared checks, and one staged with them, neither accepted yet."""
    fresh(folder)
    (folder / "plate.py").write_text(PLATE)
    agentcad(folder, "run", "plate.py", "--label", "first", "--no-view")
    done = agentcad(folder, "run", "plate.py", "--label", "next", "--no-view", "--no-daemon", "--stage", "--experimental-changes",
                    "--params", "width=64", check=False)
    return {"staged": json.loads(done.stdout)["change"]["revision_id"]}


def plain_stage_configured(folder):
    (folder / "agentcad.toml").write_text('build_dir = "out"\n')
    return plain_stage(folder)


def commented(folder):
    """Two versions and comments in every status, one of them a draft with a screenshot."""
    values = built(folder)
    meta = json.loads((folder / "v2_second" / "meta.json").read_text())
    values["part"] = str(meta["parts"][0]["id"])
    agentcad(folder, "review", "comment", "--part", values["part"], "--message", "first ünicode 😀")
    agentcad(folder, "review", "comment", "--part", values["part"], "--message", "second", "--scope", "both", "--point-mm", "1,2,3")
    agentcad(folder, "review", "comment", "--part", values["part"], "--message", "third", "--scope", "previous")
    agentcad(folder, "review", "mark-addressed", "C2", "--version", "v2", "--message", "done")
    agentcad(folder, "review", "resolve", "C3")
    code = ("from agentcad.reviews import create_comment\n"
            "for text in ('draft one', 'draft two'):\n"
            "    create_comment('.', {'text': text, 'anchor': {'kind': 'view'}, 'source_version': 2,"
            " 'screenshot': 'data:image/png;base64,aGVsbG8='})\n")
    subprocess.run([sys.executable, "-c", code], cwd=folder, check=True)
    return values


def legacy_parts(folder):
    """A version whose meta.json has numeric part ids and no groups."""
    values = built(folder)
    path = folder / "v1_first" / "meta.json"
    meta = json.loads(path.read_text())
    meta["parts"] = [{"id": 0, "part_of": "g", "color": "red"}, {"part_of": "g"}, {"id": "named"}]
    meta.pop("groups", None)
    path.write_text(json.dumps(meta))
    (folder / "v2_second" / "meta.json").unlink()
    return values


def interrupted(folder):
    """Version folders that `recover` can't or need not register."""
    values = built(folder)
    shutil.copytree(folder / "v1_first", folder / "v9_copy")
    (folder / "v4_empty").mkdir()
    (folder / "v5_bad").mkdir(); (folder / "v5_bad" / "meta.json").write_text("{")
    (folder / "v6_fail").mkdir(); (folder / "v6_fail" / "meta.json").write_text('{"status": "error"}')
    (folder / "v7_shape").mkdir(); (folder / "v7_shape" / "meta.json").write_text('{"outputs": []}')
    (folder / "v8_a").mkdir(); (folder / "v8_b").mkdir()
    (folder / "v10_link").symlink_to(folder / "v1_first")
    return values


HOLLOW = """body = Box(40, 30, 20)
part = body - Pos(0, 0, -3) * Box(32, 22, 18)
show_object(part)
"""

SEALED = """part = Sphere(14) - Sphere(9) + Pos(40, 0, 0) * Box(10, 10, 10)
show_object(part)
"""


def shapes(folder):
    """A plate, an open box, a hollow ball beside a cube, STEP files outside version folders, and bad files."""
    values = built(folder)
    for name, script in (("hollow", HOLLOW), ("sealed", SEALED)):
        (folder / f"{name}.py").write_text(script)
        agentcad(folder, "run", f"{name}.py", "--label", name, "--no-view")
    shutil.copy(folder / "v3_hollow" / "output.step", folder / "loose.step")
    (folder / "parts").mkdir()
    shutil.copy(folder / "v1_first" / "output.step", folder / "parts" / "my plate.stp")
    (folder / "junk.step").write_text("not a STEP file\n")
    (folder / "header.step").write_text("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n")
    (folder / "junk.brep").write_text("nothing\n")
    (folder / "part.iges").write_text("x\n")
    return values


def placed(folder):
    """A build folder set in agentcad.toml, and a STEP file outside of it."""
    values = configured(folder)
    shutil.copy(folder / "out dir" / "v1_first" / "output.step", folder / "outside part.step")
    return values


GEOMETRY_MODELS = '''
import math, sys
from build123d import *
from OCP.BRepTools import BRepTools

def step(shape, name): export_step(shape, name)
def brep(shape, name): BRepTools.Write_s(shape.wrapped, name)

holes = Box(60, 40, 12) - [Pos(x, y, 0) * Cylinder(3, 20) for x in (-22, 22) for y in (-12, 12)]
step(holes, "holes.step")
brep(holes, "holes.brep")
tilted = Box(40, 40, 40) - Rot(30, 40, 0) * Cylinder(4.04, 90) - Pos(10, 0, 0) * Rot(90, 0, 0) * Cylinder(2.45, 90)
step(tilted, "tilted.step")
# Over 500 faces, so that the mesh layer runs in a worker.
many = Box(240, 240, 5) - [Pos(x * 10 - 105, y * 10 - 105, 0) * Cylinder(2, 10) for x in range(22) for y in range(23)]
step(many, "many.step")
curved = Compound(children=[Sphere(8), Pos(30, 0, 0) * Cone(8, 2, 12), Pos(60, 0, 0) * Torus(10, 3),
                            Pos(90, 0, 0) * loft([Circle(6), Pos(0, 0, 12) * Rectangle(8, 5)])])
step(curved, "curved.step")
brep(curved, "curved.brep")
ellipse = extrude(Ellipse(12, 5), 4)
step(ellipse + Pos(0, 0, 4) * extrude(make_face(Spline((-5, 0), (0, 3), (5, 0)) + Line((5, 0), (-5, 0))), 3), "spline.step")
step(Sphere(5).shell(), "shell.step")
step(Face(Wire.make_circle(5)), "disc.step")
plate = Box(30, 20, 4); plate.label = "Base plate"; plate.color = Color("red")
pin = Cylinder(3, 10); pin.label = "Pin \\u00e9"; pin.color = Color("blue")
left = Pos(-8, 0, 7) * pin; right = Pos(8, 0, 7) * pin
left.label, right.label = "Pin left", "Pin right"
pins = Compound(label="pins", children=[left, right])
step(Compound(label="fixture", children=[plate, pins]), "assembly.step")
step(Compound(children=[Box(10, 10, 10), Pos(5, 0, 0) * Box(10, 10, 10)]), "overlap.step")
'''


def samples(folder):
    """Every STEP and BREP fixture of the repository, some generated models, and files that are not what they say."""
    repository = Path(__file__).resolve().parent.parent.parent
    fixtures = []
    for root in ("tests", "tests_b3d", "benchmarks", "examples"):
        for path in sorted((repository / root).rglob("*")):
            if path.suffix.lower() in (".step", ".stp", ".brep") and path.is_file():
                shutil.copy(path, folder / path.name)
                fixtures.append(path.name)
    subprocess.run([sys.executable, "-c", GEOMETRY_MODELS], cwd=folder, check=True, capture_output=True)
    (folder / "empty.step").write_bytes(b"")
    (folder / "text.step").write_text("this is not a STEP file\n")
    (folder / "page.step").write_text("<!DOCTYPE html><html><body>404</body></html>\n")
    (folder / "mesh.step").write_text("solid x\nendsolid x\n")
    (folder / "header.step").write_text("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n")
    whole = (folder / "holes.step").read_bytes()
    (folder / "truncated.step").write_bytes(whole[: len(whole) // 2])
    (folder / "bad.brep").write_text("DBRep_DrawableShape\n\nCASCADE Topology V1, (c) Matra-Datavision\nLocations 0\n")
    (folder / "noise.brep").write_text("nothing\n")
    (folder / "upper.STEP").write_bytes(whole)
    (folder / "part name.stp").write_bytes(whole)
    for name in ("part.stl", "part.iges", "part.glb", "part.xyz", "part"):
        (folder / name).write_text("solid x\nendsolid x\n" if name.endswith("stl") else "data\n")
    (folder / "folder.step").mkdir()
    (folder / "dangling.step").symlink_to("nowhere.step")
    (folder / "below").mkdir()
    return {"fixtures": fixtures}


GOOD_SPEC = {"features": [{"name": "holes", "type": "cylinder", "diameter_mm": 6, "count": 4, "axis": "+z"}]}
BAD_SPEC = {"features": [{"name": "holes", "type": "cylinder", "diameter_mm": 6, "count": 9},
                         {"name": "none", "type": "cylinder", "diameter_mm": 11.5, "count": 2, "count_tolerance": 1}]}


def checked_twice(folder):
    """A failed check with a spec file, so that a later command finds saved evidence."""
    values = built(folder)
    (folder / "bad.json").write_text(json.dumps(BAD_SPEC))
    (folder / "good.json").write_text(json.dumps(GOOD_SPEC))
    agentcad(folder, "check-spec", "v1_first/output.step", "bad.json", check=False)
    return values


def damaged_record(folder):
    values = checked_twice(folder)
    for path in (folder / ".agentcad" / "intent").iterdir():
        path.write_text("{")
    return values


def restored(folder):
    """A retained project with a finished restore and repair, and a restore whose response was lost."""
    values = retained(folder)
    flag = "--experimental-changes"
    for argv in (["restore", values["first"], "--label", "back", "--idempotency-key", "r1"],
                 ["repair", values["first"], "plate.py", "--label", "fixed", "--idempotency-key", "r2"],
                 ["restore", values["staged"], "--label", "lost", "--idempotency-key", "r3"]):
        done = agentcad(folder, "changes", *argv, flag, check=False)
        assert json.loads(done.stdout)["action"] == argv[0], (done.stdout, done.stderr)
    for path in (folder / ".agentcad" / "changes" / "recovery_requests").glob("*/response.json"):
        if json.loads(path.read_text())["payload"]["change"]["revision_id"] and '"lost"' in (path.parent / "request.json").read_text():
            path.unlink()
    return values


def planted(folder):
    """A project with files that have the names of modules that agentcad imports."""
    fresh(folder)
    for name in ("agentcad", "click", "json", "platform", "typing", "tomllib"):
        (folder / f"{name}.py").write_text(f'raise SystemExit("the project\'s {name}.py ran")\n')


# ---- diff -----------------------------------------------------------------

DIFF_REAL = ["overlapping_compound", "coincident_torus", "covered_rotor_7", "pump_manifold"]


def diff_variants(folder):
    """Fixtures with compounds and multi-solid bodies, each with a moved, a cut and an identical copy."""
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
    from OCP.BRepBndLib import BRepBndLib
    from OCP.BRepBuilderAPI import BRepBuilderAPI_MakePolygon, BRepBuilderAPI_MakeFace, BRepBuilderAPI_Transform
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox
    from OCP.BRepTools import BRepTools
    from OCP.Bnd import Bnd_Box
    from OCP.STEPControl import STEPControl_AsIs, STEPControl_Reader, STEPControl_Writer
    from OCP.gp import gp_Pnt, gp_Trsf, gp_Vec

    def read(path):
        reader = STEPControl_Reader()
        reader.ReadFile(str(path))
        reader.TransferRoots()
        return reader.OneShape()

    def write(shape, name):
        writer = STEPControl_Writer()
        writer.Transfer(shape, STEPControl_AsIs)
        writer.Write(str(folder / name))

    fixtures = Path(__file__).resolve().parents[2] / "tests" / "fixtures"
    for path in [*fixtures.glob("comparison/*.step"), fixtures / "real_world" / "pump_manifold.step"]:
        shutil.copy(path, folder / path.name)
    for name in DIFF_REAL:
        shape = read(folder / f"{name}.step")
        box = Bnd_Box()
        BRepBndLib.Add_s(shape, box)
        x0, y0, z0, x1, y1, z1 = box.Get()
        shift = gp_Trsf()
        shift.SetTranslation(gp_Vec((x1 - x0) * 0.13, 0, 0))
        write(BRepBuilderAPI_Transform(shape, shift, True).Shape(), f"{name}_moved.step")
        tool = BRepPrimAPI_MakeBox(gp_Pnt(x0 - 1, y0 - 1, z0 - 1), gp_Pnt(x0 + (x1 - x0) * 0.4, y1 + 1, z1 + 1)).Shape()
        write(BRepAlgoAPI_Cut(shape, tool).Shape(), f"{name}_cut.step")
        shutil.copy(folder / f"{name}.step", folder / f"{name}_same.step")
    far = gp_Trsf()
    far.SetTranslation(gp_Vec(500, 0, 0))
    write(BRepBuilderAPI_Transform(read(folder / "box.step"), far, True).Shape(), "box_far.step")
    polygon = BRepBuilderAPI_MakePolygon(gp_Pnt(0, 0, 0), gp_Pnt(10, 0, 0), gp_Pnt(0, 10, 0), True)
    face = BRepBuilderAPI_MakeFace(polygon.Wire()).Face()
    write(face, "face.step")
    BRepTools.Write_s(read(folder / "box.step"), str(folder / "box.brep"))
    (folder / "broken.step").write_text("ISO-10303-21;\nnonsense\n")
    (folder / "model.glb").write_bytes(b"glTF")
    for side in ("left", "right"):
        (folder / side).mkdir()
    shutil.copy(folder / "box.step", folder / "left" / "part.step")
    shutil.copy(folder / "bored_box.step", folder / "right" / "part.step")
    return {}


def diff_project(folder):
    """A project beside the files, for the visual comparison."""
    diff_variants(folder)
    fresh(folder)
    return {}


def diff_versions(folder):
    """Versions with parts, params and colors; one without STEP; one without parts metadata."""
    fresh(folder)
    script = ('base = Box(40, 30, 5)\nlid = Pos(0, 0, 10) * Box(width, 30, 2)\npin = Pos(0, 0, height) * Cylinder(2, 6)\n'
              'show_object(base, name="base", options={"color": "#aa0000"})\nshow_object(lid, name="lid")\n'
              'show_object(pin, name="pin", options={"color": "green"})\n')
    (folder / "parts.py").write_text("width = 40\nheight = 20\n" + script)
    agentcad(folder, "run", "parts.py", "--label", "first", "--no-view", "--no-diff")
    agentcad(folder, "run", "parts.py", "--label", "second", "--no-view", "--no-diff", "--params", "width=50")
    agentcad(folder, "run", "parts.py", "--label", "first-again", "--no-view", "--no-diff")
    (folder / "two.py").write_text('a = Box(10, 10, 10)\nb = Pos(8, 0, 0) * Box(10, 10, 10)\nshow_object(Compound(children=[a, b]))\n')
    agentcad(folder, "run", "two.py", "--label", "compound", "--no-view", "--no-diff")
    agentcad(folder, "run", "two.py", "--label", "nostep", "--no-view", "--no-diff")
    (folder / "v5_nostep" / "output.step").unlink()
    return {}


def diff_versions_configured(folder):
    (folder / "agentcad.toml").write_text('build_dir = "out"\n')
    diff_versions_in(folder)
    saved_service(folder)
    return {}


def diff_versions_in(folder):
    fresh(folder)
    (folder / "plate.py").write_text(PLATE)
    agentcad(folder, "run", "plate.py", "--label", "first", "--no-view", "--no-diff")
    agentcad(folder, "run", "plate.py", "--label", "second", "--no-view", "--no-diff", "--params", "width=70")


# Scripts for `run`.
RUN_SCRIPTS = {
    "part.py": "width = 30\nbody = Box(width, 20, 10) - Cylinder(4, 10)\nshow_object(body)\n",
    "parts.py": (
        "plate = Box(40, 20, 4)\npin = Pos(0, 0, 7) * Cylinder(3, 10)\nfar = Pos(60, 0, 0) * Box(5, 5, 5)\n"
        "show_object(plate, name='Plate', options={'color': 'red', 'expect_solids': 1})\n"
        "show_object(pin, name='Pin', part_of='Hardware', group_color='#3366cc')\n"
        "show_object(far, id='far', options={'expect_solids': 1})\n"
    ),
    "materials.py": (
        "show_object(Box(10, 10, 10), name='gold', options={'color': '#D4A84D', 'metalness': 0.9, 'roughness': 0.35})\n"
        "show_object(Pos(20, 0, 0) * Box(9, 9, 9), name='glow', options={'opacity': 0.9, 'emissive': '#C89A62'})\n"
        "show_object(Pos(40, 0, 0) * Box(8, 8, 8), name='plain', options={'color': 'red'})\n"
    ),
    "bad_material.py": "show_object(Box(1, 1, 1), options={'opacity': 90})\n",
    "overlap.py": "show_object(Box(10, 10, 10), name='a')\nshow_object(Pos(5, 0, 0) * Box(10, 10, 10), name='b')\n",
    "surface.py": "show_object(Face.make_rect(10, 10))\n",
    "syntax.py": "show_object(Box(1, 1, 1)\n",
    "missing.py": "body = Box(1, 1, 1)\n",
    "failing.py": "print('before')\nshow_object(Box(1, 1, 1) - nothing)\n",
    "vec.py": "show_object(Box(1, 1, 1).translated((1, 2, 3)))\n",
    "noisy.py": "import sys, warnings\nprint('hello')\nprint('x' * 5000)\nwarnings.warn('careful')\nsys.stderr.write('note\\n')\nshow_object(Box(2, 3, 4))\n",
    "cq.py": "import cadquery as cq\nshow_object(cq.Workplane('XY').box(10, 10, 5))\n",
    "bare_cq.py": "# 45° chamfer\nshow_object(cq.Workplane('XY').box(10, 10, 5))\n",
    "not_cq.py": "cq = 5  # not cadquery\nshow_object(Box(cq, cq, cq))\n",
    "both.py": "import cadquery as cq\nfrom build123d import Box\nshow_object(Box(1, 1, 1))\n",
    "sketch.py": "with BuildSketch() as s:\n    Rectangle(20, 10)\nshow_regions(s.sketch)\n",
    "maps.py": (
        "size = 6\nsketch = sketch_regions(Rectangle(40, 20), Circle(size), Pos(15, 0) * Circle(size), Line((-20, 0), (20, 0)))\n"
        "show_regions(sketch)\nshow_regions(sketch, name='near', window=((-8, -8), (8, 8)))\n"
    ),
    "many_regions.py": (
        "with BuildSketch() as s:\n    with GridLocations(10, 10, 9, 7):\n        Rectangle(6, 6)\n    with Locations((60, 0)):\n        Rectangle(0.05, 0.05)\n"
        "show_regions(s.sketch, name='grid')\n"
    ),
    "map_and_part.py": "with BuildSketch() as s:\n    Rectangle(20, 10)\nshow_regions(s.sketch, name='base')\nshow_object(extrude(s.sketch, amount=3))\n",
    "notes.txt": "not a script\n",
    "forever.py": "while True:\n    pass\nshow_object(Box(1, 1, 1))\n",
}


def unmade(folder):
    (folder / "part.py").write_text(RUN_SCRIPTS["part.py"])


def unmade_cadquery(folder):
    """A CadQuery script in a project whose agentcad.json names no runtime."""
    fresh(folder)
    manifest = folder / "agentcad.json"
    manifest.write_text(json.dumps({k: v for k, v in json.loads(manifest.read_text()).items() if k != "runtime"}, indent=2) + "\n")
    (folder / "cq.py").write_text(RUN_SCRIPTS["cq.py"])


def unmade_text(folder):
    fresh(folder)
    (folder / "latin1.py").write_bytes("# é\nshow_object(Box(1, 1, 1))\n".encode("latin-1"))


def scripted(folder):
    fresh(folder)
    for name, text in RUN_SCRIPTS.items():
        (folder / name).write_text(text)


def one_version(folder):
    scripted(folder)
    agentcad(folder, "run", "part.py", "--label", "base", "--no-view")


def two_parts(folder):
    scripted(folder)
    agentcad(folder, "run", "parts.py", "--label", "base", "--no-view")


def expected(folder):
    scripted(folder)
    (folder / "unmet.py").write_text("show_object(Box(5, 5, 5), name='far', options={'expect_solids': 2})\n")


def core_only(folder):
    scripted(folder)
    agentcad(folder, "run", "part.py", "--label", "base", "--no-preview", "--no-diff", "--no-view")
    agentcad(folder, "run", "failing.py", "--label", "bad", "--no-view", check=False)
    (folder / "moved.py").write_text("show_object(Pos(200, 0, 0) * Box(3, 3, 3))\n")
    (folder / "changed.py").write_text(
        "show_object(Box(44, 20, 4), name='Plate', options={'color': 'blue'})\n"
        "show_object(Pos(0, 0, 9) * Cylinder(3, 14), name='Post')\n")


def cadquery_project(folder):
    cadquery(folder)
    for name in ("cq.py", "part.py"): (folder / name).write_text(RUN_SCRIPTS[name])
