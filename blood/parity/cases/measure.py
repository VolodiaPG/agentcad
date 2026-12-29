from pathlib import Path

from projects import built, checked_twice, configured, damaged_record, empty, placed, retained_files, samples

REPOSITORY = Path(__file__).resolve().parents[3]
FIXTURES = sorted(p.name for root in ("tests", "tests_b3d", "benchmarks", "examples") for p in (REPOSITORY / root).rglob("*")
                  if p.suffix.lower() in (".step", ".stp", ".brep") and p.is_file())
MODELS = ["holes.step", "holes.brep", "tilted.step", "many.step", "curved.step", "curved.brep", "spline.step", "shell.step",
          "disc.step", "assembly.step", "overlap.step", "upper.STEP", "part name.stp"]
OTHERS = ["empty.step", "text.step", "page.step", "mesh.step", "header.step", "truncated.step", "bad.brep", "noise.brep",
          "part.stl", "part.iges", "part.glb", "part.xyz", "part", "folder.step", "dangling.step", "absent.step"]

CASES = [{"name": name, "setup": samples, "argv": ["measure", name]} for name in FIXTURES + MODELS + OTHERS]
CASES += [{"name": f"features {name}", "setup": samples, "argv": ["measure", name, "--features"]}
          for name in FIXTURES + MODELS if name != "many.step"]
CASES += [
    {"name": "features-cut", "setup": samples, "argv": ["measure", "holes.step", "--features", "--limit", "3"]},
    {"name": "features-all", "setup": samples, "argv": ["measure", "many.step", "--features", "--no-limit"]},
    {"name": "many-default", "setup": samples, "argv": ["measure", "many.step", "--features"]},
    {"name": "cylinders", "setup": samples, "argv": ["measure", "tilted.step", "--cylinders-only"]},
    {"name": "cylinders-features", "setup": samples, "argv": ["measure", "tilted.step", "--cylinders-only", "--features"]},
    {"name": "diameter", "setup": samples, "argv": ["measure", "tilted.step", "--diameter", "8", "--tolerance", "0.2"]},
    {"name": "diameter-default", "setup": samples, "argv": ["measure", "holes.step", "--diameter=6.4"]},
    {"name": "axis", "setup": samples, "argv": ["measure", "tilted.step", "--axis", "other"]},
    {"name": "axis-z", "setup": samples, "argv": ["measure", "holes.step", "--axis", "+z", "--cylinders-only"]},
    {"name": "from-below", "setup": samples, "argv": ["measure", "../holes.step"], "cwd": "below"},
    {"name": "dotted", "setup": samples, "argv": ["measure", "./below/../holes.step"]},
    {"name": "no-timeout", "setup": samples, "argv": ["measure", "many.step"], "env": {"AGENTCAD_MESH_VALIDATION_TIMEOUT_S": "0"}},
    {"name": "mesh-timeout", "setup": samples, "argv": ["measure", "many.step"], "env": {"AGENTCAD_MESH_VALIDATION_TIMEOUT_S": "0.001"}},
    {"name": "version", "setup": built, "argv": ["measure", "v1_first/output.step"]},
    {"name": "configured", "setup": configured, "argv": ["measure", "out dir/v1_first/output.step"]},
    {"name": "outside", "setup": placed, "argv": ["measure", "outside part.step"]},
    {"name": "no-project", "setup": empty, "argv": ["measure", "x.step"]},
]
# Saved check times differ.
CASES += [{"name": name, "setup": setup, "argv": ["measure", "v1_first/output.step"], "ignore": ["checked_at", "declaration_id"]}
          for name, setup in (("checked", checked_twice), ("checked-damaged", damaged_record))]
CASES += [{"name": f"retained-{name}", "setup": retained_files, "argv": ["measure", "{%s}" % name], "ignore": ["checked_at", "declaration_id"]}
          for name in ("staged", "deferred", "first")]
