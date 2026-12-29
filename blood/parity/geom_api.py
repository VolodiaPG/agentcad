"""Compare the geometry library functions that no ported command reaches, on every sample file.

    python parity/geom_api.py [PROBE...]

It uses the program `probes`, which build.sh makes.
"""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from compare import IGNORED, differences, environment  # noqa: E402
from projects import samples  # noqa: E402

PROGRAM = os.environ.get("AGENTCAD_PROBES", str(HERE.parent / "build" / "bin" / "probes"))
PYTHON_PROBE = r'''
import dataclasses, json, sys
from agentcad import topo_ids
from agentcad.step_io import load_cad_shape
from agentcad.native_io import silence_native_stdout

name, file = sys.argv[1:]

def run():
    if name == "assembly":
        from agentcad.step_assembly import read_step_assembly
        a = read_step_assembly(file)
        rows = lambda items: [{k: v for k, v in dataclasses.asdict(dataclasses.replace(i, **({"shape": None} if hasattr(i, "shape") else {}))).items() if k != "shape"} for i in items]
        return {"definitions": rows(a.definitions), "occurrences": rows(a.occurrences),
                "source_length_units": list(a.source_length_units), "hierarchy_status": a.hierarchy_status}
    from agentcad import validation
    if name == "bounded":
        report = validation.bounded_validate_file(file)
        report.pop("timings", None)
        return report
    shape = load_cad_shape(file)
    if name == "vertices": return topo_ids.vertex_entries(shape)
    if name == "faces_legacy": return topo_ids.face_entries(shape, legacy_normals=True)
    if name == "markers":
        from agentcad.validation_guidance import validation_markers
        return validation_markers(shape, validation.validate_shape(shape))
    if name == "kernel_profile": return validation.validate_shape(shape, profile="kernel")
    if name == "roundtrip":
        from agentcad.export_validation import compare_step_reports
        before = validation.validate_shape(shape, skip_layers=validation.round_trip_skip_layers(shape),
                                           skip_reason=validation.ROUND_TRIP_SKIP_REASON)
        return compare_step_reports(before, validation.validate_file(file))

with silence_native_stdout():
    try: answer = run()
    except ValueError as exc: answer = {"error": str(exc)}
print(json.dumps(answer))
'''

PROBES = ("assembly", "vertices", "faces_legacy", "markers", "kernel_profile", "roundtrip", "bounded")
# Python's OpenCascade 8 package fails when it hands over what is wrong with this shape, so there is no answer to compare.
VALIDATING, UNANSWERED = ("markers", "kernel_profile", "roundtrip", "bounded"), ("bowtie_prism_invalid.brep",)


def main():
    probes = sys.argv[1:] or PROBES
    good = bad = 0
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp).resolve()
        home, folder = temp / "home", temp / "files"
        home.mkdir()
        folder.mkdir()
        samples(folder)
        for path in sorted(folder.iterdir()):
            if path.suffix.lower() not in (".step", ".stp", ".brep") or not path.is_file():
                continue
            for name in probes:
                if name == "assembly" and path.suffix.lower() == ".brep" or name in VALIDATING and path.name in UNANSWERED:
                    continue
                run = lambda argv, extra: subprocess.run(argv, cwd=folder, env=environment(home, extra), capture_output=True,
                                                         text=True, timeout=900).stdout
                want = run([sys.executable, "-c", PYTHON_PROBE, name, path.name], {})
                got = run([str(PROGRAM), "geometry", name, str(path)], {})
                try:
                    want, got = json.loads(want), json.loads(got)
                except ValueError:
                    print(f"UNREADABLE {name} {path.name}: {want[:200]!r} / {got[:200]!r}")
                    bad += 1
                    continue
                found = list(differences(want, got, 1e-9, IGNORED))
                good += not found
                bad += bool(found)
                if found:
                    print(f"FAIL {name} {path.name}")
                    for line in found[:6]:
                        print("    ", line)
    print(f"{good} equal, {bad} not")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
