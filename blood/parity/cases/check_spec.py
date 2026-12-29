import json
from pathlib import Path

from projects import BAD_SPEC, GOOD_SPEC, checked_twice as twice, configured, damaged_record, empty, retained_files, samples

SPECS = {
    "good": GOOD_SPEC,
    "bad": BAD_SPEC,
    "placed": {"spec_id": "mounts.v1", "expect_solids": 1, "expect_shells": 1, "features": [
        {"name": "mounts", "type": "positioned_cylinders", "axis": "z", "diameter_mm": 6, "positions_mm": [[-22, -12], [-22, 12], [22, -12], [22, 12.05]]},
        {"name": "off", "type": "positioned_cylinders", "axis": "+z", "diameter_mm": 6, "positions_mm": [[0, 0], [22, 12]], "position_tolerance_mm": 0.5},
        {"name": "side", "type": "positioned_cylinders", "axis": "x", "diameter_mm": 6, "positions_mm": [[0, 0]]},
        {"name": "clear", "type": "keepout", "box_mm": [-23, -13, -1, -21, -11, 1]},
        {"name": "full", "type": "keepout", "box_mm": [-5, -5, -5, 5, 5, 5], "max_volume_mm3": 2},
        {"name": "wall", "type": "material", "box_mm": [0, 0, 0, 4, 4, 4], "min_volume_mm3": 60},
        {"name": "thin", "type": "material", "box_mm": [0, 0, 0, 1e-7, 1, 1], "min_volume_mm3": 1}]},
    "structure": {"expect_solids": 3},
    "unsupported": {"features": [{"name": "holes", "type": "cylinder", "diameter_mm": 6, "count": 4, "depth_mm": 3}], "material": "steel"},
    "invalid": {"spec_id": " x", "expect_solids": -1, "diameter_tolerance_mm": "a", "features": [
        1, {"type": "cylinder", "diameter_mm": True, "count": 1.5, "axis": "-z", "count_tolerance": -1},
        {"name": " ", "type": "wedge"}, {"name": "p", "type": "positioned_cylinders", "positions_mm": [[1, 2], [1.0, 2.0]]},
        {"name": "q", "type": "positioned_cylinders", "axis": "z", "diameter_mm": 3, "positions_mm": [[1]]},
        {"name": "k", "type": "keepout", "box_mm": [0, 0, 0, 0, 1, 1], "max_volume_mm3": -1}, {"name": "m", "type": "material", "box_mm": [1, 2]}]},
    "empty-features": {"features": []},
    "no-features": {},
    "list": [],
}


def specs(folder):
    samples(folder)
    for name, spec in SPECS.items():
        (folder / f"{name}.json").write_text(json.dumps(spec))
    (folder / "broken.json").write_text('{"features": [}')
    (folder / "marked.json").write_bytes(b"\xef\xbb\xbf" + json.dumps(GOOD_SPEC).encode())
    (folder / "wide.json").write_text(json.dumps(GOOD_SPEC), encoding="utf-16")
    (folder / "latin.json").write_bytes(b'{"spec_id": "\xe9"}')


def configured_spec(folder):
    values = configured(folder)
    (folder / "good.json").write_text(json.dumps(GOOD_SPEC))
    return values


# Declaration IDs are random, and check times differ.
IGNORE = ["declaration_id", "checked_at"]


def case(name, setup, *argv, **more):
    return {"name": name, "setup": setup, "argv": ["check-spec", *argv], "ignore": IGNORE, **more}


CASES = [case(name, specs, "holes.step", f"{name}.json") for name in [*SPECS, "broken"]]
CASES += [case(f"{name} on overlap", specs, "overlap.step", f"{name}.json") for name in ("placed", "structure")]
CASES += [case(f"on {name}", specs, name, "good.json") for name in
          ("tilted.step", "shell.step", "assembly.step", "empty.step", "text.step", "page.step", "truncated.step", "part.stl",
           "part.xyz", "folder.step", "absent.step", "open_shell.step", "holes.brep")]
CASES += [
    case("placed-brep", specs, "holes.brep", "placed.json"),
    case("marked", specs, "holes.step", "marked.json"),
    # Python reads UTF-16 too, and stops with a traceback at bytes that are no text and at a file that it can't read.
    case("wide", specs, "holes.step", "wide.json", native={"exit": 1, "status": "invalid_spec"}),
    case("latin", specs, "holes.step", "latin.json", native={"exit": 1, "status": "invalid_spec"}),
    case("no-spec", specs, "holes.step", "absent.json"),
    case("spec-folder", specs, "holes.step", "below"),
    case("spec-missing", specs, "holes.step"),
    case("from-below", specs, "../holes.step", "../good.json", cwd="below"),
    case("version", twice, "v1_first/output.step", "good.json"),
    case("version-again", twice, "v1_first/output.step", "bad.json"),
    case("version-other", twice, "v2_second/output.step", "good.json"),
    case("damaged-record", damaged_record, "v1_first/output.step", "good.json"),
    case("configured", configured_spec, "out dir/v1_first/output.step", "good.json"),
    *(case(f"retained-{name}", retained_files, "{%s}" % name, "good.json") for name in ("staged", "deferred", "first")),
    case("no-project", empty, "x.step", "y.json"),
]
