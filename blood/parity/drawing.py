"""Compares the public functions of `render` with the Python functions that they port, on made-up models.

    python blood/parity/drawing.py
"""
import json
import math
import os
import random
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent.parent / "src"))
PROGRAM = os.environ.get("AGENTCAD_PROBES", str(HERE.parent / "build" / "bin" / "probes"))
from images import pixels
from PIL import Image, ImageChops

from OCP.BRep import BRep_Builder
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakeSphere
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
from OCP.TopoDS import TopoDS_Compound

from agentcad import geometry_images, label_layout, render, section
from agentcad.part_rendering import _measure, saved_render_parts
from agentcad.step_io import load_cad_shape, write_step_shape

os.environ["AGENTCAD_SOFTWARE_RENDERING"] = "1"  # Python draws in software
temp = Path(tempfile.mkdtemp(prefix="acad-api-")).resolve()
failures = []


def compound(*shapes):
    out, builder = TopoDS_Compound(), BRep_Builder()
    builder.MakeCompound(out)
    for s in shapes: builder.Add(out, s)
    return out


def step(name, shape):
    write_step_shape(shape, temp / f"{name}.step")
    return str(temp / f"{name}.step")


def measured(path):
    """Saved part metrics, as `run` would record them for each solid."""
    from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer, TopExp
    from OCP.TopTools import TopTools_IndexedMapOfShape
    shape = load_cad_shape(path)
    parts, explorer = [], TopExp_Explorer(shape, TopAbs_SOLID)
    colors = ["#c06020", None, "teal", [0.2, 0.3, 0.4]]
    while explorer.More():
        faces = TopTools_IndexedMapOfShape()
        TopExp.MapShapes_s(explorer.Current(), TopAbs_FACE, faces)
        i = len(parts)
        parts.append({"name": f"p{i}", "color": colors[i % 4], "material": "matte" if i == 1 else None,
                      "metrics": _measure(explorer.Current(), faces.Extent())})
        explorer.Next()
    return parts


def native(job):
    path = temp / "job.json"
    path.write_text(json.dumps(job))
    done = subprocess.run([PROGRAM, "drawing", str(path)], capture_output=True, text=True, timeout=600)
    if done.returncode: raise SystemExit(f"check stopped: {done.returncode} {done.stderr[-500:]}")
    answer = json.loads(done.stdout)
    if "error" in answer: raise SystemExit(f"check: {answer['error']} for {job['what']}")
    return answer["result"]


def same_image(name, want, got):
    equal, text = pixels(want, got)
    print("ok   " if equal else "FAIL ", name, text)
    if not equal: failures.append(name)


def same(name, want, got):
    want = json.loads(json.dumps(want))
    found = list(compare_values(want, got, name))
    print("ok   " if not found else "FAIL ", name, "" if not found else found[:6])
    failures.extend(found[:1])


def compare_values(want, got, at):
    from compare import differences
    return differences(want, got, 1e-9, set(), at)


def plate(width, dx=0):
    box = BRepPrimAPI_MakeBox(gp_Pnt(-width / 2, -20, 0), width, 40, 12).Shape()
    hole = BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(dx, 0, -5), gp_Dir(0, 0, 1)), 8, 30).Shape()
    return BRepAlgoAPI_Cut(box, hole).Shape()


first = step("first", plate(60))
second = step("second", plate(44, 6))
many = step("many", compound(plate(30), BRepPrimAPI_MakeSphere(gp_Pnt(35, 0, 8), 9).Shape(),
                             BRepPrimAPI_MakeBox(gp_Pnt(-45, -5, 0), 10, 10, 30).Shape()))
many_parts = measured(many)
assert len(many_parts) == 3

for label, path, meta in (("plain", first, None), ("parts", many, many_parts)):
    shape = load_cad_shape(path)
    parts = saved_render_parts(shape, meta) if meta else None
    render.render_composite_4view(shape, temp / f"py_{label}.png", parts=parts)
    native({"what": "composite", "a": path, "out": str(temp / f"rs_{label}.png"), **({"parts_a": meta} if meta else {})})
    same_image(f"composite {label}", temp / f"py_{label}.png", temp / f"rs_{label}.png")

shape = load_cad_shape(many)
(temp / "py_parts").mkdir()
for i, part in enumerate(saved_render_parts(shape, many_parts)):
    render.render_shape(part["topo_shape"], "iso", temp / "py_parts" / f"part{i}.png", parts=[part])
native({"what": "parts", "a": many, "parts_a": many_parts, "out": str(temp / "rs_parts")})
for i in range(3):
    same_image(f"part preview {i}", temp / "py_parts" / f"part{i}.png", temp / "rs_parts" / f"part{i}.png")

for label, a, b, meta_b in (("plates", first, second, None), ("to parts", first, many, many_parts)):
    out = temp / f"diff_{label[0]}"
    (out / "py").mkdir(parents=True), (out / "rs").mkdir()
    sa, sb = load_cad_shape(a), load_cad_shape(b)
    pb = saved_render_parts(sb, meta_b) if meta_b else None
    views = render.render_diff_side_by_side(sa, sb, "v1_first · é", "v2_second", out / "py" / "side.png", parts_b=pb)
    shared = render.render_diff_overlay(sa, sb, "v1_first", "v2_second", out / "py" / "shared.png", source_views=views, parts_b=pb)
    alone = render.render_diff_overlay(sa, sb, "v1_first", "v2_second", out / "py" / "alone.png", width=700, height=700, parts_b=pb)
    got = native({"what": "diff", "a": a, "b": b, "out": str(out / "rs"), **({"parts_b": meta_b} if meta_b else {})})
    for name in ("side", "shared", "alone"):
        same_image(f"diff {label} {name}", out / "py" / f"{name}.png", out / "rs" / f"{name}.png")
    same(f"diff {label} result", {"shared": shared, "alone": alone}, got)

for label, data in (("exact", {"accuracy": "exact", "units": {"volume": "mm^3"}, "volumes": {"shared": 12345.678901, "reference_only": 0, "candidate_only": 1000000.5}}),
                    ("approximate", {"accuracy": "approximate", "units": {"volume": "mm^3"}, "volumes": {"shared": 1234.567, "candidate_only": 3}}),
                    ("none", {})):
    shape = load_cad_shape(many)
    render.render_solid_comparison(shape, saved_render_parts(shape, many_parts), temp / f"py_solid_{label}.png", comparison_data=data)
    native({"what": "solid", "a": many, "parts_a": many_parts, "data": data, "out": str(temp / f"rs_solid_{label}.png")})
    same_image(f"solid comparison {label}", temp / f"py_solid_{label}.png", temp / f"rs_solid_{label}.png")

target = step("target", BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), 8, 12).Shape())
annotations = [{"id": "face_v1_1", "point": [30.0, 0.0, 6.0]}, {"id": "edge_v1_12", "point": [-30.0, -20.0, 12.0]},
               {"id": "solid_v1_1", "point": [8.0, 0.0, 0.0]}]
for label, goal in (("overall", None), ("highlighted", target)):
    shape = load_cad_shape(first)
    other = load_cad_shape(goal) if goal else None
    dimensions = geometry_images._bounds(shape)["dimensions"]
    projections = render.render_geometry_sheet(shape, temp / f"py_sheet_{label}.png", annotations=annotations, dimensions=dimensions,
                                               title="MODEL v1", target=other)
    got = native({"what": "sheet", "a": first, "annotations": annotations, "out": str(temp / f"rs_sheet_{label}.png"), **({"b": goal} if goal else {})})
    # With the depth prepass, which the sheet asks for, the software renderer leaves stray pixels that move from run to
    # run: stripes through faces in some of Python's sheets, and a few specks on the see-through highlight in both.
    # So the reference is Python's sheet without the prepass. The plain sheet has to equal it; on the highlighted one,
    # up to 0.01% of the pixels (specks of one or a few pixels) may differ.
    setup = render._setup_render
    render._setup_render = lambda *a, **k: setup(*a, **{**k, "depth_prepass": False})
    again = load_cad_shape(first)
    geometry_images._bounds(again)
    render.render_geometry_sheet(again, temp / f"ref_sheet_{label}.png", annotations=annotations, dimensions=dimensions,
                                 title="MODEL v1", target=load_cad_shape(goal) if goal else None)
    render._setup_render = setup
    for name, other in (("Python", "py"), ("Python without prepass", "ref")):
        equal, text = pixels(temp / f"{other}_sheet_{label}.png", temp / f"rs_sheet_{label}.png")
        print("     ", f"geometry sheet {label} against {name}: {text}")
    with Image.open(temp / f"rs_sheet_{label}.png") as made, Image.open(temp / f"ref_sheet_{label}.png") as theirs:
        difference = ImageChops.difference(made.convert("RGB"), theirs.convert("RGB")).split()
    mask = ImageChops.lighter(ImageChops.lighter(difference[0], difference[1]), difference[2]).point(lambda v: 255 if v else 0)
    left, allowed = mask.histogram()[255], 0 if goal is None else 105
    print("ok   " if left <= allowed else "FAIL ", f"geometry sheet {label}: {left} pixels differ, {allowed} allowed")
    if left > allowed: failures.append(label)
    fresh = load_cad_shape(first)
    same(f"geometry sheet {label} values", {"projections": projections, "bounds": geometry_images._bounds(fresh),
                                            "anchor": geometry_images._anchor(fresh)}, got)

# The cavity evidence and the cut, on shapes that reach its different classifications.
def box(x0, y0, z0, dx, dy, dz): return BRepPrimAPI_MakeBox(gp_Pnt(x0, y0, z0), dx, dy, dz).Shape()
def cut(a, b): return BRepAlgoAPI_Cut(a, b).Shape()
outer = box(-20, -15, 0, 40, 30, 20)
models = {
    "solid": outer, "open_under": cut(outer, box(-16, -11, -1, 32, 22, 17)), "open_top": cut(outer, box(-16, -11, 4, 32, 22, 30)),
    "side": cut(outer, box(-16, -11, 4, 60, 22, 12)), "sealed": cut(outer, box(-10, -8, 4, 20, 16, 10)),
    "bridged": cut(outer, box(-30, -11, 4, 60, 22, 12)), "corner": cut(outer, box(5, 5, -1, 30, 30, 40)),
    "surface": __import__("OCP.BRepBuilderAPI", fromlist=["x"]).BRepBuilderAPI_MakeFace(
        __import__("OCP.gp", fromlist=["x"]).gp_Pln(), -5, 5, -5, 5).Face(),
    "tube": cut(BRepPrimAPI_MakeCylinder(10, 30).Shape(), BRepPrimAPI_MakeCylinder(7, 30).Shape()), "many": load_cad_shape(many),
}
seen = set()
for name, model in models.items():
    path = step(name, model)
    for axis, offset in (("x", None), ("z", 3.0)):
        shape = load_cad_shape(path)
        meta = many_parts if name == "many" else None
        try:
            result = section.cut_shape_by_section(shape, axis=axis, offset_mm=offset, parts=saved_render_parts(shape, meta) if meta else None)
        except ValueError:
            continue
        evidence = section.analyze_cavity_evidence(shape)
        seen.add(evidence["classification"])
        got = native({"what": "section", "a": path, "axis": axis, "offset": offset, **({"parts_a": meta} if meta else {})})
        same(f"section {name} {axis}", {"metadata": result["metadata"], "parts": len(result["parts"]) if result["parts"] is not None else None,
                                        "evidence": evidence}, got)
print("classifications:", sorted(seen))

# Label placement on random region maps.
import numpy as np
random.seed(7)
for trial in range(6):
    width, height, count = random.choice([(160, 120, 6), (320, 240, 9), (200, 300, 14)])
    labels = np.zeros((height, width), dtype=np.int64)
    for k in range(1, count + 1):
        w, h = random.choice([(random.randrange(3, 12), random.randrange(3, 12)), (random.randrange(20, 70), random.randrange(20, 70))])
        x, y = random.randrange(width - w), random.randrange(height - h)
        if k != 3: labels[y:y + h, x:x + w] = k
    style = label_layout.LabelStyle(width, height)
    sizes = [style.box_size(str(k)) for k in range(1, count + 1)]
    fits = label_layout.fit_labels(labels, sizes, max_clearance=style.padding * 3)
    picture = Image.new("RGB", (width, height), (200, 200, 200))
    anchors, boxes, blocked, inside = [], [], [], []
    for i, fit in enumerate(fits):
        if fit["position"]:
            inside.append(list(fit["position"]))
            blocked.append((*fit["position"], *sizes[i]))
            style.draw(picture, str(i + 1), fit["position"])
        else:
            inside.append(fit["status"])
            point = label_layout.interior_point(labels == i + 1)
            if point: anchors.append(point), boxes.append(sizes[i])
    leaders = label_layout.place_leader_labels(labels != 0, anchors, boxes, blocked_boxes=blocked, away_from=(width / 2, height / 2))
    picture.save(temp / f"py_labels{trial}.png")
    got = native({"what": "labels", "size": [width, height], "count": [count], "labels": labels.ravel().tolist(),
                  "out": str(temp / f"rs_labels{trial}.png")})
    same(f"labels {trial}", {"sizes": sizes, "inside": inside, "outside": [[list(l["position"]), l["clear"]] for l in leaders]}, got)
    same_image(f"labels {trial} image", temp / f"py_labels{trial}.png", temp / f"rs_labels{trial}.png")

print(f"{len(failures)} failures; files in {temp}")
sys.exit(bool(failures))
