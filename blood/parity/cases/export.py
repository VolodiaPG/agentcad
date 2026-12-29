from projects import built, configured, empty, placed, samples

# Written-mesh checks are timed.
IGNORE = ["duration_ms"]


def case(name, setup, *argv, **more):
    return {"name": name, "setup": setup, "argv": ["export", *argv], "ignore": IGNORE, **more}


FILES = ["holes.step", "holes.brep", "tilted.step", "curved.step", "spline.step", "shell.step", "disc.step", "assembly.step",
         "overlap.step", "part name.stp", "pump_manifold.step", "open_shell.step", "nonmanifold_edge_prism.step",
         "bowtie_prism_invalid.brep", "disjoint_solids.step", "loose_face_compound.step", "touching_vertex_solids.step"]
# Python lets OpenCascade print "Warning: 2 faces have been skipped due to null triangulation" before its JSON.
CASES = [case(name, samples, name, "--format", "stl,glb,obj", python_noise=name.startswith("bowtie")) for name in FILES]
CASES += [case(f"bad {name}", samples, name, "--format", "stl") for name in
          ("empty.step", "text.step", "header.step", "truncated.step", "bad.brep", "noise.brep", "part.stl", "part.xyz", "part")]
CASES += [
    # The hash depends on the order of the triangles, which geom_meshes.py explains and checks.
    {**case("many", samples, "many.step", "--format", "stl"), "ignore": [*IGNORE, "sha256"]},
    case("order", samples, "holes.step", "--format", " obj ,,glb,obj "),
    case("below", samples, "../holes.step", "--format=obj", cwd="below"),
    case("no-formats", samples, "holes.step", "--format", " , "),
    case("bad-format", samples, "holes.step", "--format", "stl,step"),
    case("missing", samples, "absent.step", "--format", "stl"),
    case("folder", samples, "folder.step", "--format", "stl"),
    case("missing-built", built, "absent.step", "--format", "stl"),
    case("missing-configured", configured, "absent.step", "--format", "stl,glb", "--no-daemon"),
    case("version", built, "v1_first/output.step", "--format", "stl,obj"),
    case("configured", configured, "out dir/v1_first/output.step", "--format", "glb"),
    case("outside", placed, "outside part.step", "--format", "stl,glb,obj"),
    case("no-project", empty, "x.step", "--format", "stl"),
]
