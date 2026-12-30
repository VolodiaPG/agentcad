"""`agentcad inspect`.

Snapshot IDs, search IDs, job tokens and times differ between any two runs, so this file teaches the harness to
replace them by fixed words before it compares. Everything else has to be equal.
"""
import hashlib
import json
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

from projects import agentcad, built, empty, fresh, shapes

_HARNESS = sys.modules["__main__"]
_SCRUB = [(re.compile(p), r) for p, r in (
    (r"(delivery|search)_[0-9a-f]{64}", r"\1_ID"), (r"(search_ID:\d+):[0-9a-f]{16}", r"\1:CHECK"),
    (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|\+00:00)", "TIME"), (r"result_[0-9a-f]{16}", "result_HASH"),
    (r"\.render-[0-9a-f]+", ".render"))]
_VOLATILE = {"expires_at", "created_at", "completed_at", "launch_deadline", "released_at", "run_token", "elapsed_s", "duration_ms"}


# The two programs compress PNG files differently, so their bytes, and every digest of those bytes, differ. The sheet
# also differs between two runs of one program, where the depth prepass lets threads decide. So a digest of a PNG
# becomes its size here, and `parity/images.py parity/cases/inspect_cmd.py` compares the pixels.
_PIXELS = {}
_SCRUB += [(re.compile(p), r) for p, r in ((r"bundle_[0-9a-f]{16}", "bundle_HASH"), (r"needs \d+ bytes", "needs N bytes"))]


def _pictures(folder):
    from PIL import Image
    for path in folder.rglob("*.png"):
        with Image.open(path) as image:
            _PIXELS[hashlib.sha256(path.read_bytes()).hexdigest()] = "PNG %dx%d" % image.size


def _await_jobs(folder):
    """The next case removes the folder, so a job that still writes there has to end first."""
    end = time.monotonic() + 120
    for path in folder.rglob("inspection/jobs/*/state.json"):
        while json.loads(path.read_text())["status"] in ("queued", "running") and time.monotonic() < end: time.sleep(0.1)


def _ahead(made):
    """Whether a job finished one of its stages."""
    return any(stage["status"] == "complete" for path, state in made.items() if path.endswith("state.json") for stage in state["stages"].values())


def _scrub(value, key=""):
    if key in _VOLATILE and value is not None: return "VOLATILE"
    if key in ("metadata_sha256", "total_bytes", "returned_bytes", "data") and value is not None: return "BYTES"
    if isinstance(value, str):
        value = _PIXELS.get(value, value)
        for pattern, replacement in _SCRUB: value = pattern.sub(replacement, value)
        # A response or argument that is JSON inside a string.
        return value
    if isinstance(value, list): return [_scrub(v) for v in value]
    if isinstance(value, dict):
        out = {_scrub(k): _scrub(v, k) for k, v in value.items()}
        # A background job may start before the command that made it ends.
        if "launch_deadline" in out and out.get("status") == "running": out["status"] = "queued"
        # The cache names a group by a digest of its paths.
        if key == "groups": return sorted((out.values()), key=json.dumps)
        # A digest of a catalogue that holds PNG digests.
        if str(out.get("reference", "")).endswith(("bundle_HASH.json", ".png")): out.update(sha256="SUM")
        # Digests of records that hold times.
        if "checksum" in out: out["checksum"] = "SUM"
        if str(out.get("id", "")).startswith(("delivery_ID", "search_ID")) and "sha256" in out: out["sha256"] = "SUM"
        if str(out.get("reference", "")).startswith("search_ID"): out.update(sha256="SUM", data="DATA", total_bytes=0, returned_bytes=0)
        if "candidate_manifest" in out: out["candidate_manifest"].update(sha256="SUM")
        return out
    return value


if hasattr(_HARNESS, "execute") and not hasattr(_HARNESS, "pixels") and not getattr(_HARNESS, "_scrubbing", False):
    _execute = _HARNESS.execute

    def _scrubbed(*args, **kwargs):
        for _ in range(5):
            result, seconds, done = _execute(*args, **kwargs)
            # The job can end before the command answers, and then the answer is the report. Or it can end a stage before
            # the harness reads its state. This case is about a job that only just started, so it tries again.
            if args[1]["name"] != "job-background" or result["stdout"]["status"] != "success" and not _ahead(result["files"]): break
            _await_jobs(args[3])
        # An estimate counts bytes, and a time of zero microseconds is shorter.
        _pictures(args[3])
        result = _scrub(result)
        result["removed"] = sorted(_scrub(result["removed"]))
        _await_jobs(args[3])
        return result, seconds, done

    _HARNESS.execute, _HARNESS._scrubbing = _scrubbed, True

ASSEMBLY = """
from build123d import *
bolt = Cylinder(2, 8); bolt.label = "bolt"
plate = Box(30, 20, 3); plate.label = "plate"
parts = [plate] + [Pos(x, 0, 5.5) * bolt for x in (-10, 0, 10)]
for i, p in enumerate(parts[1:]): p.label = f"bolt{i}"
group = Compound(children=parts[1:], label="fasteners")
export_step(Compound(children=[plate, group], label="assy"), "assy.step")
"""


def inspected(folder):
    """A generated plate (v1, v2), an imported assembly (v3) and region-free loose files."""
    values = built(folder)
    subprocess.run([sys.executable, "-c", ASSEMBLY], cwd=folder, check=True, capture_output=True)
    agentcad(folder, "import", "assy.step", "--label", "assy", "--no-report")
    shutil.copy(folder / "v1_first" / "output.step", folder / "loose.step")
    values["assy"] = "v3_assy/output.step"
    return values


def reported(folder):
    """The assembly with a report, its images and a saved response."""
    values = inspected(folder)
    answer = json.loads(agentcad(folder, "inspect", values["assy"], "--report", "--full-response").stdout)
    values["bundle"] = answer["inventory"]["bundle"]
    values["report"] = answer["inventory"]["report"]
    values["image"] = answer["inventory"]["image_root"] + "/" + answer["media"][0]["png"]
    return values


def quota(folder):
    values = inspected(folder)
    (folder / "agentcad.toml").write_text("[inspection.cache]\nmax_bytes = 2000\n[inspection.snapshots]\nmax_bytes = 100\n")
    return values


def bad_config(folder):
    values = inspected(folder)
    (folder / "agentcad.toml").write_text("[inspection.cache]\nmax_bytes = 0\n")
    return values


def case(name, *argv, setup=inspected, **extra):
    # The harness fills "{step}" in, so the braces of JSON have to be doubled.
    if setup is not empty: argv = [a.replace("{", "{{").replace("}", "}}") if a.startswith("{\"") or a == "{" else a for a in argv]
    return {"name": name, "setup": setup, "argv": ["inspect", *argv], **extra}


V, A = "{step}", "{assy}"
CASES = [
    case("plain", V), case("assembly", A), case("loose", "loose.step"), case("ids", V, "--ids"), case("ids-limit", A, "--ids", "--limit", "4"),
    case("ids-all", A, "--ids", "--no-limit"), case("summary", A, "--summary"), case("summary-limit", V, "--summary", "--limit", "2"),
    case("both", V, "--ids", "--summary", "--limit", "3"), case("cavity", "v3_hollow/output.step", "--cavity", setup=shapes),
    case("sealed", "v4_sealed/output.step", "--cavity", setup=shapes), case("validate", V, "--validate-only"),
    case("kernel", V, "--validation-profile", "kernel"),
    # The time can run out before Python's `try`, and then Python stops without an answer.
    case("timeout", V, "--validation-timeout", "0.000001", python_fails=True),
    case("no-timeout", V, "--validation-timeout", "0"), case("env-timeout", V, env={"AGENTCAD_INSPECT_TIMEOUT_S": "45"}),
    case("junk", "junk.step", setup=shapes), case("header", "header.step", setup=shapes), case("iges", "part.iges", setup=shapes),
    case("missing", "nope.step"), case("folder", "."), case("no-project", "x.step", setup=empty),
    case("validate-ids", V, "--validate-only", "--ids"), case("id-ids", V, "--id", "face_v1_1", "--ids"), case("isolate-alone", V, "--isolate"),
    case("report-id", V, "--report", "--id", "face_v1_1"), case("no-images-alone", V, "--no-images"), case("background-alone", V, "--background"),
    # Every number has to be finite, so this one is refused with the other numbers.
    case("wait-inf", V, "--report", "--wait-timeout", "inf", native={"exit": 2, "error_kind": "invalid_value", "invalid_option": "--wait-timeout"}), case("action-alone", V, "--report", "--job-action", "wait"),
    case("budget-alone", V, "--response-budget", "500"), case("full-budget", V, "--report", "--full-response", "--response-budget", "500"),
    case("bad-profile", V, "--report", "--vision-profile", "{"), case("bad-profile-2", V, "--report", "--vision-profile", '{"name": ""}'),
    case("face", V, "--id", "face_v1_2"), case("edge", V, "--id", "edge_v1_3"), case("solid", V, "--id", "solid_v1_1"),
    case("part", A, "--id", "part_v3_2"), case("occurrence", A, "--id", "occurrence_v3_1"), case("other-version", V, "--id", "face_v2_1"),
    case("unknown-id", V, "--id", "face_v1_999"), case("bad-id", V, "--id", "face_1"), case("no-manifest", "loose.step", "--id", "face_v1_1"),
    case("image", V, "--image"), case("image-face", V, "--id", "face_v1_2", "--image"), case("image-isolate", A, "--id", "part_v3_2", "--image", "--isolate"),
    case("image-occurrence", A, "--id", "occurrence_v3_1", "--image"), case("image-no-manifest", "loose.step", "--image"),
    case("image-quota", V, "--image", setup=quota), case("image-bad-config", V, "--image", setup=bad_config),
    case("report", A, "--report"), case("report-no-images", A, "--report", "--no-images"),
    # Its images show single edges, on the border between two pixels: the GPU draws them one pixel beside, and in full
    # where the software renderer loses most of one.
    case("report-plate", V, "--report", nearly=(0.005, 0.0025)),
    case("report-two-images", A, "--report", "--max-images", "2"), case("report-small", A, "--report", "--text-budget", "700"),
    case("report-too-small", A, "--report", "--text-budget", "5"), case("report-full", A, "--report", "--full-response"),
    case("report-response-budget", A, "--report", "--response-budget", "600"), case("report-context", A, "--report", "--context-window", "20000"),
    case("report-images-budget", A, "--report", "--image-budget", "2500", "--vision-profile", '{"name":"h","tokens_per_image":1000}'),
    case("report-image-zero", A, "--report", "--image-budget", "0"), case("report-text-budget", A, "--report", "--response-text-budget", "200"),
    case("report-missing", "nope.step", "--report"), case("report-loose", "loose.step", "--report"), case("report-quota", A, "--report", setup=quota),
    case("report-again", A, "--report", setup=reported),
    case("artifact-manifest", A, "--artifact", "manifest"), case("artifact-baseline", V, "--artifact", "baseline", "--artifact-bytes", "100"),
    case("artifact-report", A, "--artifact", "{report}", setup=reported), case("artifact-bundle", A, "--artifact", "{bundle}", setup=reported),
    case("artifact-image", A, "--artifact", "{image}", "--artifact-bytes", "60", setup=reported),
    case("artifact-offset", A, "--artifact", "manifest", "--artifact-offset", "5"), case("artifact-escape", A, "--artifact", "../x"),
    case("artifact-outside", A, "--artifact", "assy.step"), case("artifact-mixed", A, "--artifact", "manifest", "--ids"),
    case("artifact-bytes-alone", A, "--artifact-bytes", "10"),
    case("job", A, "--report", "--wait-timeout", "60"),
    # The job may start before the command writes its answer. That changes `worker_running`, and so the answer's length.
    case("job-background", A, "--report", "--background", "--no-images", ignore=["worker_running", "estimated_text_tokens", "estimated_combined_tokens"]),
    case("job-bad", A, "--report", "--job", "x"), case("job-unknown", A, "--report", "--job", "inspection_" + "0" * 64),
    case("snapshot-bad", A, "--report", "--response-snapshot", "x"), case("snapshot-missing", A, "--report", "--response-snapshot", "delivery_" + "0" * 64),
]

FLAG = "--experimental-geometry-search"
QUERIES = {
    "faces": {"kind": "face", "where": {"surface_type": "cylinder"}},
    "radius": {"kind": "face", "where": {"radius": {"value": 2, "units": "mm"}, "orientation": {"direction": [0, 0, 1]}}},
    "area": {"kind": "face", "where": {"any": [{"area": {"min": 1, "units": "cm2"}}, {"not": {"surface_type": ["plane"]}}]}},
    "edges": {"kind": "edge", "where": {"curve_type": "circle", "axis": {"origin": [0, 0, 0], "direction": [0, 0, 2], "units": "mm", "tolerance": 0.1}}},
    "bounds": {"kind": "edge", "where": {"bounds": {"min": [-20, -20, -20], "max": [0, 20, 20], "relation": "contained", "units": "mm"}, "length": {"max": 1, "units": "in"}}},
    "plane": {"kind": "face", "where": {"plane": {"origin": [0, 0, 1.5], "normal": [0, 0, 1], "units": "mm", "tolerance": 0.01, "relation": "coplanar"}}},
    "cut": {"kind": "solid", "where": {"plane": {"origin": [0, 0, 1.5], "normal": [0, 0, 1], "units": "mm", "tolerance": 0.01, "relation": "intersecting"}}},
    "parts": {"kind": "part", "where": {"volume": {"min": 1, "units": "mm3"}, "dimensions": {"x": {"max": 10, "units": "mm"}}}},
    "definitions": {"kind": "part", "result_mode": "definitions"},
    "placement": {"kind": "occurrence", "where": {"placement": {"origin": [0, 0, 5.5], "units": "mm", "tolerance": 0.1}, "location": {"origin": [0, 0, 5.5], "units": "mm", "tolerance": 1}}},
    "adjacent": {"kind": "face", "where": {"relation": {"type": "adjacent", "to": "face_v3_1"}}},
    "distance": {"kind": "solid", "where": {"relation": {"type": "distance", "to": "solid_v3_1", "distance": {"max": 0, "units": "mm"}}}},
    "coaxial": {"kind": "face", "where": {"relation": {"type": "coaxial", "to": "face_v3_7", "units": "mm", "tolerance": 0.01}}},
    "none": {"kind": "face", "where": {"surface_type": "torus"}},
    "by-id": {"kind": "face", "where": {"part_id": "part_v3_2", "occurrence_id": ["occurrence_v3_2", "occurrence_v3_3"]}},
}
BAD = {
    "json": "{", "duplicate": '{"kind":"face","kind":"edge"}', "kind": '{"kind":"x"}', "field": '{"kind":"face","where":{"volume":1}}',
    "units": '{"kind":"face","where":{"area":{"min":1,"units":"mm"}}}', "keys": '{"kind":"face","x":1}', "mode": '{"kind":"face","result_mode":"definitions"}',
    "zero": '{"kind":"face","where":{"orientation":{"direction":[0,0,0]}}}', "id": '{"kind":"face","where":{"id":"face_v1_1"}}',
    "range": '{"kind":"face","where":{"area":{"min":2,"max":1,"units":"mm2"}}}',
}
CASES += [case(f"search-{name}", A, FLAG, "--query", json.dumps(query), "--search-images", "1") for name, query in QUERIES.items()]
CASES += [case(f"search-bad-{name}", A, FLAG, "--query", text) for name, text in BAD.items()]
ALL = json.dumps({"kind": "face"})
CASES += [
    case("search-images", A, FLAG, "--query", ALL, "--page-size", "3"), case("search-no-images", A, FLAG, "--query", ALL, "--no-images"),
    case("search-budget", A, FLAG, "--query", ALL, "--text-budget", "900", "--search-images", "0"),
    case("search-tiny", A, FLAG, "--query", ALL, "--text-budget", "50"), case("search-full", A, FLAG, "--query", ALL, "--full-response", "--search-images", "0"),
    case("search-profile", A, FLAG, "--query", ALL, "--response-budget", "4000", "--vision-profile", '{"name":"h","tokens_per_image":300}', "--page-size", "4"),
    case("search-no-flag", A, "--query", ALL), case("search-mixed", A, FLAG, "--query", ALL, "--ids"),
    case("search-nothing", A, FLAG, "--search-id", "face_v3_1"), case("search-cursor-bad", A, FLAG, "--cursor", "x"),
    case("search-snapshot-missing", A, FLAG, "--search-snapshot", "search_" + "0" * 64),
]


SKETCH = """\
regions = sketch_regions(Rectangle(40, 20), Circle(6), Pos(15, 0) * Circle(6),
                         Line((-20, 0), (20, 0)))
show_regions(regions)
"""


def mapped(folder):
    """A sketch-only run with its region map, and a damaged copy."""
    fresh(folder)
    (folder / "sketch.py").write_text(SKETCH)
    answer = agentcad(folder, "run", "sketch.py", "--label", "map", "--no-view")
    assert (folder / "v1_map_sketch" / "regions" / "regions.json").is_file(), answer.stdout
    other = folder / "bad" / "regions"
    other.mkdir(parents=True)
    (other / "regions.json").write_text('{"kind": "x"}')
    shutil.copy(folder / "v1_map_sketch" / "regions" / "regions.json", other / "nopng.json")
    return {}


def paged(folder):
    """A retained search with several pages and a saved response."""
    values = inspected(folder)
    query = json.dumps({"kind": "face"})
    first = json.loads(agentcad(folder, "inspect", values["assy"], FLAG, "--query", query, "--page-size", "4", "--search-images", "2").stdout)
    values["search"] = first["search_snapshot"]["id"]
    values["cursor"] = first["page"]["next"]["mcp"]["arguments"]["cursor"]
    values["match"] = first["results"][1]["id"]
    saved = json.loads(agentcad(folder, "inspect", values["assy"], "--report").stdout)
    values["delivery"] = saved["response_snapshot"]["id"]
    imported = json.loads(agentcad(folder, "import", "assy.step", "--label", "again").stdout)
    values["imported"] = imported["response_snapshot"]["id"]
    values["second"] = "v4_again/output.step"
    values["job"] = imported["inspection_job"]["id"]
    return values


def built_out(folder):
    """The assembly in a build folder set by agentcad.toml."""
    (folder / "agentcad.toml").write_text('build_dir = "out"\n')
    fresh(folder)
    subprocess.run([sys.executable, "-c", ASSEMBLY], cwd=folder, check=True, capture_output=True)
    agentcad(folder, "import", "assy.step", "--label", "assy", "--no-report")
    shutil.copy(folder / "out" / "v1_assy" / "output.step", folder / "outside.step")
    # The viewer service that `import` starts would write into the folder while it is copied.
    agentcad(folder, "viewer", "stop", check=False)
    shutil.rmtree(folder / "out" / ".agentcad" / "viewer", ignore_errors=True)
    return {"assy": "out/v1_assy/output.step"}


M = "v1_map_sketch/regions/regions.json"
CASES += [case(name, *argv, setup=mapped) for name, argv in (
    ("map", [M]), ("map-limit", [M, "--limit", "2"]), ("map-all", [M, "--no-limit"]), ("map-id", [M, "--id", "region_v1_regions_2"]),
    ("map-image", [M, "--image"]), ("map-id-image", [M, "--id", "region_v1_regions_0", "--image"]), ("map-wrong", [M, "--id", "region_v2_x_1"]),
    ("map-range", [M, "--id", "region_v1_regions_99"]), ("map-bad-id", [M, "--id", "face_v1_1"]), ("map-options", [M, "--ids", "--report"]),
    ("map-not", ["bad/regions/regions.json"]), ("map-no-png", ["bad/regions/nopng.json", "--image"]), ("map-missing", ["x/regions/a.json"]))]
S = ("{assy}", FLAG)
CASES += [case(name, *argv, setup=paged) for name, argv in (
    ("page-cursor", [*S, "--cursor", "{cursor}"]), ("page-snapshot", [*S, "--search-snapshot", "{search}"]),
    ("page-id", [*S, "--search-snapshot", "{search}", "--search-id", "{match}"]), ("page-settings", [*S, "--search-snapshot", "{search}", "--page-size", "3"]),
    ("page-other", ["{second}", FLAG, "--search-snapshot", "{search}"]), ("page-artifact", ["{assy}", FLAG, "--artifact", "{search}", "--artifact-bytes", "90"]),
    ("page-artifact-no-flag", ["{assy}", "--artifact", "{search}"]),
    ("replay", ["{assy}", "--report", "--response-snapshot", "{delivery}"]),
    ("replay-budget", ["{assy}", "--report", "--response-snapshot", "{delivery}", "--response-budget", "700"]),
    ("replay-import", ["{second}", "--report", "--response-snapshot", "{imported}"]),
    ("replay-other", ["{second}", "--report", "--response-snapshot", "{delivery}"]),
    ("job-status", ["{second}", "--report", "--job", "{job}", "--job-action", "status"]), ("job-wait", ["{second}", "--report", "--job", "{job}"]),
    ("job-cancel", ["{second}", "--report", "--job", "{job}", "--job-action", "cancel"]),
    ("job-resume", ["{second}", "--report", "--job", "{job}", "--job-action", "resume"]),
    ("job-other", ["{assy}", "--report", "--job", "{job}"]))]
CASES += [case(f"out-{name}", *argv, setup=built_out) for name, argv in (
    ("plain", ["{assy}"]), ("ids", ["{assy}", "--ids"]), ("id", ["{assy}", "--id", "face_v1_1"]), ("image", ["{assy}", "--image"]),
    ("report", ["{assy}", "--report"]), ("outside", ["outside.step", "--report"]), ("search", ["{assy}", FLAG, "--query", ALL, "--search-images", "1"]),
    ("artifact", ["{assy}", "--artifact", "manifest"]))]


def made_by(kernel):
    """The faces and edges of the assembly were numbered by this version of OpenCascade."""
    def setup(folder):
        values = inspected(folder)
        path = (folder / A.format(**values)).with_name("geometry_manifest.json")
        manifest = {**json.loads(path.read_text()), "kernel_version": kernel}
        del manifest["manifest_id"]
        manifest["manifest_id"] = hashlib.sha256(json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        path.write_text(json.dumps(manifest))
        return values
    return setup


CASES += [case(f"kernel-{name}", A, "--id", "face_v3_1", setup=made_by(kernel), **more) for name, kernel, more in (
    ("same", "8.0.1", {}), ("older", "7.8.1.1.post1", {}), ("longer", "8.0.10", {}), ("number", 8, {}),
    # Python's own package has two more numbers than OpenCascade. The Python of the cases leaves them out.
    ("package", "8.0.1.2.0", {"native": {"exit": 0, "status": "success"}}))]
