"""Python and native programs on one project: records, digests, bytes, modes and concurrent writers.

    python parity/cases/history_interop.py

It also uses the program `probes`, which build.sh makes. compare.py runs no case of it.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

CASES = []
HERE = Path(__file__).resolve().parent
SRC = HERE.parent.parent.parent / "src"
FLAG = "--experimental-changes"
MEASUREMENTS = {
    "dimensions": {"x": 60.0, "y": 40.0, "z": 12.000000000000002},
    "cylinders": [
        {"diameter_mm": 6.0, "direction": [0.0, 0.0, 1.0], "center_mm": [x, y, 0.0], "face_indices": [i + 7]}
        for i, (x, y) in enumerate([(-22.0, -12.0), (-22.0, 12.0), (22.0, -12.0), (22.0, 12.0)])
    ],
    "material_volumes": [{"box_mm": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0], "volume_mm3": 0.25},
                         {"box_mm": [5.0, 0.0, 0.0, 6.0, 1.0, 1.0], "error": "boom"}],
}
CHECKS = {"schema_version": 1, "checks": [
    {"check_id": "width", "kind": "dimension", "axis": "x", "expected_mm": 60},
    {"check_id": "holes", "kind": "cylinders", "axis": "z", "diameter_mm": 6, "count": 4},
    {"check_id": "at", "kind": "positioned_cylinders", "axis": "z", "diameter_mm": 6.05,
     "positions_mm": [[-22, -12], [-22, 12], [22, -12], [22, 12.3]]},
    {"check_id": "clear", "kind": "keepout", "box_mm": [0, 0, 0, 1, 1, 1], "required": False},
    {"check_id": "solid", "kind": "material", "box_mm": [0, 0, 0, 1, 1, 1], "min_volume_mm3": 0.5},
    {"check_id": "lost", "kind": "material", "box_mm": [5, 0, 0, 6, 1, 1], "min_volume_mm3": 1},
    {"check_id": "other", "kind": "external", "validator": "ünicode-validator"},
]}


def native_path():
    return str(Path(os.environ.get("AGENTCAD_NATIVE", HERE.parent.parent / "build" / "bin" / "agentcad")).resolve())


# This program calls library functions directly.
PROBES = [os.environ.get("AGENTCAD_PROBES", str(HERE.parent.parent / "build" / "bin" / "probes")), "history"]


def environment(**extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
    env.update(PYTHONPATH=str(SRC), AGENTCAD_DAEMON="1", AGENTCAD_NATIVE_ONLY="1", AGENTCAD_NO_BROWSER="1", **extra)
    return env


def probe(folder, *args, check=True):
    done = subprocess.run([*PROBES, *map(str, args)], cwd=folder, env=environment(), capture_output=True, text=True)
    if check:
        assert done.returncode == 0, (args, done.stdout, done.stderr)
    return json.loads(done.stdout)


def cli(folder, program, *args):
    command = [native_path()] if program == "native" else [sys.executable, "-m", "agentcad"]
    done = subprocess.run([*command, *args], cwd=folder, env=environment(), capture_output=True, text=True)
    assert done.stdout, (program, args, done.stderr)
    return json.loads(done.stdout)


def project(base, name):
    folder = base / name
    folder.mkdir()
    cli(folder, "python", "init", "--name", "demo")
    shutil.copyfile(base / "part.step", folder / "part.step")
    return folder


def spec(folder, label="one", *, staged=False, checks=None, defer=False, status="success", valid=True, **extra):
    return {"label": label, "source": f"# {label}\nshow_object(1)\n", "model": {"runtime": "build123d", "params": None, "validation_profile": "deliverable"},
            "baseline": None, "staged": staged, "requirements": checks, "defer": defer, "geometry": str(folder / "part.step"),
            "response": {"command": "run", "status": status, "label": label, "validation": {"is_valid": valid, "profile": "deliverable"},
                         "metrics": {"is_valid": valid, "volume": 1.5, "dimensions": {"x": 60.0}}, "outputs": {"step": None}}, **extra}


def attempt(folder, program, arguments):
    """One retained attempt, through `program`'s change store."""
    path = folder / "spec_input.json"
    path.write_text(json.dumps(arguments))
    if program == "native":
        return probe(folder, "attempt", folder, path)["revision_id"]
    code = """
import json, sys
from pathlib import Path
from agentcad.change_store import ChangeStore
a = json.loads(Path(sys.argv[2]).read_text())
store = ChangeStore(sys.argv[1])
attempt = store.begin(command='run', label=a['label'], source=a['source'].encode(), source_name='part.PY', model=a['model'],
    legacy_baseline=a['baseline'], promotion_mode='staged' if a['staged'] else 'automatic', requirements=a['requirements'],
    defer_checks=a['defer'])
attempt.prepare(a['response'], geometry=Path(a['geometry']) if a['geometry'] else None)
attempt.finish(a['response'])
if a.get('complete'):
    store.complete_checks(attempt.revision_id)
print(attempt.revision_id)
"""
    return python(folder, code, folder, path).strip()


def python(folder, code, *args):
    done = subprocess.run([sys.executable, "-c", code, *map(str, args)], cwd=folder, env=environment(), capture_output=True, text=True)
    assert done.returncode == 0, done.stderr
    return done.stdout


def normalized(folder):
    """Every state file with random names, times and digests replaced, in the order of its keys, and its mode."""
    out = {}
    names = {}

    # Name the attempts by their generation, so that both projects number them alike.
    attempts = [json.loads((d / "request.json").read_text()) for d in (folder / ".agentcad/changes/attempts").glob("r_*")]
    for request in sorted(attempts, key=lambda r: r["selection_generation"]):
        names[request["revision_id"]] = f"r_{len(names)}"

    def rename(text):
        text = text.replace(str(folder), "ROOT")
        text = re.sub(r"(r|p)_[0-9a-f]{32}", lambda m: names.setdefault(m.group(0), f"{m.group(1)}_{len(names)}"), text)
        text = re.sub(r"[0-9a-f]{64}", "DIGEST", text)
        text = re.sub(r"\d{4}-\d\d-\d\dT[\d:.]+\+00:00", "TIME", text)
        return re.sub(r'("started_ns": )\d+', r"\g<1>0", text)

    files = [p for p in [folder / "agentcad.json", *(folder / ".agentcad").rglob("*"), *folder.glob("v*/*")]
             if p.is_file() and p.name not in ("session.jsonl",) and "spec_input" not in p.name]
    # Order by what a file is, not by its random folder.
    for path in sorted(files, key=lambda p: rename(p.relative_to(folder).as_posix())):
        name = rename(path.relative_to(folder).as_posix())
        text = path.read_bytes().decode("utf-8", "replace")
        if path.suffix == ".json":
            assert text == json.dumps(json.loads(text), indent=2) + "\n", f"{path} is not written as Python writes it"
        out[name] = (oct(path.stat().st_mode & 0o777), rename(text))
    return out


def same(one, two):
    a, b = normalized(one), normalized(two)
    assert a.keys() == b.keys(), sorted(a.keys() ^ b.keys())
    for name in a:
        assert a[name][0] == b[name][0], (name, "mode", a[name][0], b[name][0])
        assert a[name][1] == b[name][1], (name, a[name][1][:1500], b[name][1][:1500])


VERIFY = """
import sys
from agentcad.change_store import ChangeStore
from agentcad.change_promotion import PromotionStore
from agentcad import change_contract as contract
store = ChangeStore(sys.argv[1])
for request in store.list_attempts():
    store.read_checks(request['revision_id'])
promotions = PromotionStore(sys.argv[1])
promotions._state(promotions._manifest())
"""


def test_attempts(base):
    variants = {
        "plain": {}, "unicode": {"label": "bügel 😀"}, "failed": {"status": "error", "valid": False, "geometry": None},
        "staged": {"staged": True}, "checks": {"checks": CHECKS}, "deferred": {"checks": CHECKS, "defer": True},
        "completed": {"checks": CHECKS, "defer": True, "complete": True},
    }
    for name, options in variants.items():
        folders = {}
        for program in ("python", "native"):
            folder = folders[program] = project(base, f"{name}-{program}")
            values = spec(folder, **options)
            if "geometry" in options:
                values["geometry"] = None
            attempt(folder, program, values)
            # A second attempt has a parent, inherits the policy and supersedes a pending one.
            attempt(folder, program, spec(folder, "two"))
            # Each program reads and verifies what the other wrote.
            python(folder, VERIFY, folder)
            for request in (folder / ".agentcad/changes/attempts").iterdir():
                probe(folder, "read", folder, request.name)
        same(folders["python"], folders["native"])
    print("ok    attempts: same files, bytes and modes; each side reads the other")


CHANGE = """
import json, shutil, sys, click
from pathlib import Path
from agentcad.change_retention import assess_change, attach_change, begin_change, capture_geometry, prepare_change
from agentcad.project import resolve_project
from agentcad.versioning import commit_version, reserve_version
a = json.loads(Path(sys.argv[2]).read_text())
with click.Context(click.Command('run')) as ctx:
    ctx.meta.update(experimental_changes=True, project_layout=resolve_project(), change_requirements=a['requirements'],
                    change_defer_checks=a['defer'], change_stage=a['staged'])
    begin_change(command='run', label=a['label'], source=a['source'].encode(), source_name='part.PY', model=a['model'])
    geometry = Path(a['geometry'])
    capture_geometry(geometry)
    response = a['response']
    blocked = assess_change(response, geometry)
    if blocked is not None:
        print(json.dumps(attach_change(blocked)))
    else:
        r = reserve_version(sys.argv[1], a['label'])
        shutil.copyfile(geometry, r.path / 'output.step')
        (r.path / 'script.py').write_text(a['source'])
        meta = {**response, 'version': r.number, 'outputs': {'step': r.dir_name + '/output.step'}}
        prepare_change(meta, geometry=r.path / 'output.step')
        commit_version(r, meta, {'version': r.number, 'label': a['label'], 'status': 'success', 'path': r.dir_name + '/'},
                       advance_current=True)
        print(json.dumps(attach_change(response)))
"""


def test_run_calls(base):
    """`begin` to `attach`, with the acceptance in `commit_version`."""
    variants = {"accepted": {}, "gated": {"checks": CHECKS}, "staged": {"staged": True},
                "passing": {"checks": {"schema_version": 1, "checks": CHECKS["checks"][:2]}},
                "deferred": {"checks": CHECKS, "defer": True}}
    for name, options in variants.items():
        folders, answers = {}, {}
        for program in ("python", "native"):
            folder = folders[program] = project(base, f"change-{name}-{program}")
            outputs = []
            for label in ("one", "two"):
                path = folder / "spec_input.json"
                values = spec(folder, label, **options)
                values["response"] = {**values["response"], "command": "run"}
                path.write_text(json.dumps(values))
                if program == "native":
                    outputs.append(probe(folder, "change", folder, path))
                else:
                    outputs.append(json.loads(python(folder, CHANGE, folder, path)))
            answers[program] = outputs
            python(folder, VERIFY, folder)

        def plain(folder, value):
            text = json.dumps(value, sort_keys=True).replace(str(folder), "ROOT")
            text = re.sub(r"(r|p)_[0-9a-f]{32}", r"\1_", text)
            return re.sub(r"[0-9a-f]{64}", "DIGEST", text)

        a, b = (plain(folders[p], answers[p]) for p in ("python", "native"))
        assert a == b, (name, a[:2000], b[:2000])
        same(folders["python"], folders["native"])
    print("ok    run calls: accepted, gated, staged and deferred attempts leave the same files and responses")


def test_digests(base):
    """The same candidate and measurements give the same receipt, digest for digest."""
    folder = project(base, "digests")
    revision = attempt(folder, "python", spec(folder, checks=CHECKS))
    directory = folder / ".agentcad/changes/attempts" / revision
    records = {name: json.loads((directory / f"{name}.json").read_text()) for name in ("candidate", "policy", "receipt")}
    variants = [MEASUREMENTS, {**MEASUREMENTS, "cylinders": MEASUREMENTS["cylinders"][:2], "material_volumes": []},
                {"dimensions": {}, "cylinders": [], "material_volumes": []}]
    for i, measurements in enumerate(variants):
        path = folder / "input.json"
        path.write_text(json.dumps({**records, "measurements": measurements}))
        theirs = json.loads(python(folder, """
import json, sys
from agentcad import change_contract as c
from agentcad.change_checks import evaluate_checks
a = json.load(open(sys.argv[1]))
results = evaluate_checks(a['candidate'], a['policy'], a['measurements'])
print(json.dumps(c.make_change_receipt(a['candidate'], a['policy'], results)))
""", path))
        ours = probe(folder, "evaluate", folder, path)
        assert json.dumps(ours, sort_keys=True) == json.dumps(theirs, sort_keys=True), (i, ours, theirs)
    preserve = {"schema_version": 1, "actor": "a", "rationale": "r", "checks": [
        {"check_id": "keep", "kind": "preserve_cylinders", "axis": "z", "diameter_mm": 6, "baseline_revision_id": revision}]}
    for declaration in (preserve, CHECKS, {**CHECKS, "checks": CHECKS["checks"][:1]}, {"schema_version": 1, "checks": [{"check_id": "execution"}]},
                        {"schema_version": 2, "checks": []}, {"schema_version": 1, "checks": [{"check_id": "a", "kind": "dimension", "axis": "w"}]}):
        path = folder / "input.json"
        path.write_text(json.dumps({"declaration": declaration, "previous": records["policy"]}))
        theirs = json.loads(python(folder, """
import json, sys
from agentcad.change_checks import compile_policy
a = json.load(open(sys.argv[1]))
try:
    print(json.dumps(compile_policy(a['declaration'], previous=a['previous'], core=True)))
except ValueError as e:
    print(json.dumps({'error': str(e), 'reason': ''}))
""", path))
        ours = probe(folder, "compile", folder, path, check=False)
        assert json.dumps(ours, sort_keys=True) == json.dumps(theirs, sort_keys=True), (declaration, ours, theirs)
    # A preservation check against a moved baseline.
    new = python(folder, """
import json, sys
from agentcad.change_checks import compile_policy
print(json.dumps(compile_policy(json.loads(sys.argv[1]), previous=json.load(open(sys.argv[2])), core=True)))
""", json.dumps(preserve), directory / "policy.json")
    policy = json.loads(new)
    candidate = json.loads(python(folder, """
import json, sys
from agentcad import change_contract as c
old = json.load(open(sys.argv[1])); policy = json.loads(sys.argv[2])
print(json.dumps(c.make_candidate(revision_id=old['revision_id'], inputs=old['inputs'], model=old['model'], policies=[policy])))
""", directory / "candidate.json", new))
    moved = json.loads(json.dumps(MEASUREMENTS))
    moved["cylinders"][0]["center_mm"][0] += 0.05
    moved["cylinders"].reverse()
    path = folder / "input.json"
    path.write_text(json.dumps({"candidate": candidate, "policy": policy, "measurements": moved, "baselines": {"keep": MEASUREMENTS}}))
    theirs = json.loads(python(folder, """
import json, sys
from agentcad import change_contract as c
from agentcad.change_checks import evaluate_checks
a = json.load(open(sys.argv[1]))
print(json.dumps(c.make_change_receipt(a['candidate'], a['policy'], evaluate_checks(a['candidate'], a['policy'], a['measurements'], baselines=a['baselines']))))
""", path))
    assert probe(folder, "evaluate", folder, path) == theirs
    print("ok    digests: policies and receipts of every check kind are identical")


def test_promotions(base):
    """Each program promotes what the other staged, and both leave the same files."""
    folders = {}
    for writer, promoter in (("python", "python"), ("python", "native"), ("native", "python"), ("native", "native")):
        folder = folders[writer, promoter] = project(base, f"promote-{writer}-{promoter}")
        first = attempt(folder, writer, spec(folder, "one", staged=True, checks={"schema_version": 1, "checks": CHECKS["checks"][:1]}))
        answer = cli(folder, promoter, "promote", first, "--idempotency-key", "a", FLAG)
        assert answer["status"] == "success" and answer["current_advanced"], answer
        second = attempt(folder, writer, spec(folder, "two", staged=True))
        third = attempt(folder, writer, spec(folder, "three", staged=True))
        refused = cli(folder, promoter, "promote", second, "--idempotency-key", "b", FLAG)
        assert refused["status"] == "not_promoted", refused
        assert cli(folder, promoter, "promote", third, "--idempotency-key", "c", FLAG)["status"] == "success"
        python(folder, VERIFY, folder)
        for program in ("python", "native"):
            seen = cli(folder, program, "promote", "--status", "--idempotency-key", "b", FLAG)
            assert seen["status"] == "not_promoted" and seen["promotion"] == refused["promotion"], seen
        answers = [cli(folder, program, "changes", "show", "accepted", FLAG) for program in ("python", "native")]
        assert answers[0] == answers[1], answers
    for key, folder in folders.items():
        same(folders["python", "python"], folder)
    print("ok    promotions: both programs promote each other's attempts and write the same files")


def test_requests(base):
    """The records have no random parts, so they are identical byte for byte."""
    python_run = """
import json, sys, click
from agentcad.run_requests import RunRequest
from agentcad.import_requests import ImportRequest
from agentcad.project import ProjectError
kind, key, file = sys.argv[1:4]
semantic = {'label': 'x', 'scale': 1.5, 'note': 'é'}
response = {'command': kind, 'status': 'success', 'outputs': {'step': None}}
with click.Context(click.Command(kind)) as ctx:
    try:
        if kind == 'run':
            request = RunRequest(key, script=file, semantic=semantic)
            def operation():
                print(json.dumps(request.complete(response)[0]))
        else:
            request = ImportRequest(key, file=file, semantic=semantic)
            def operation():
                print(json.dumps(request.complete(response, 0)))
        request.run(operation)
    except ProjectError as e:
        print(json.dumps({'error': str(e), 'reason': e.reason}))
    except SystemExit:
        pass
"""
    folder = project(base, "requests")
    (folder / "plate.py").write_text("show_object(1)\n")
    (folder / "other.py").write_text("show_object(2)\n")
    for kind in ("run", "import"):
        records = {}
        for program in ("python", "native"):
            shutil.rmtree(folder / ".agentcad", ignore_errors=True)

            def call(who, key, file="plate.py"):
                if who == "native":
                    return probe(folder, f"{kind}-request", folder, key, file, check=False)
                return json.loads(python(folder, python_run, kind, key, file))

            first = call(program, "k1")
            records[program] = {p.relative_to(folder).as_posix(): (oct(p.stat().st_mode & 0o777), p.read_bytes())
                                for p in (folder / ".agentcad").rglob("*") if p.is_file() and p.name != "session.jsonl"}
            replays = [call(who, "k1") for who in ("python", "native")]
            assert replays[0] == replays[1] and replays[0]["idempotency"]["replayed"], (first, replays)
            conflicts = [call(who, "k1", "other.py") for who in ("python", "native")]
            assert conflicts[0] == conflicts[1] and conflicts[0]["reason"] == "idempotency_conflict", conflicts
            bad = [call(who, "-bad") for who in ("python", "native")]
            assert bad[0] == bad[1], bad
            if kind == "run":
                looked = probe(folder, "status", folder, "k1")
                theirs = cli(folder, "python", "run", "--idempotency-key", "k1", "--status", FLAG)
                for extra in ("project_root", "build_root", "build_root_source", "experimental_changes"):
                    theirs.pop(extra, None)
                assert looked == theirs, (looked, theirs)
        # A lost response is recovered alike.
        recovered = []
        for who in ("python", "native"):
            next((folder / ".agentcad").rglob("response.json")).unlink()
            recovered.append((call(who, "k1"), next((folder / ".agentcad").rglob("response.json")).read_bytes()))
        assert recovered[0] == recovered[1], recovered
        assert records["python"].keys() == records["native"].keys(), records
        for name in records["python"]:
            assert records["python"][name] == records["native"][name], (name, records["python"][name], records["native"][name])
    print("ok    run and import requests: identical records and modes; each side replays the other's")


def test_reviews(base):
    folders = {}
    payload = {"text": " edited ü ", "anchor": {"kind": "surface", "point_mm": [1, 2.5, 3]}, "target": {"model": "a"},
               "screenshot": "data:image/jpeg;base64,aGVsbG8gd29ybGQ=", "source_path": "a.py"}
    python_steps = """
import json, sys
from agentcad import reviews as r
for text in ('one', 'two'):
    r.create_comment('.', {'text': 'native', 'anchor': {'kind': 'view'}}, actor='human')
r.update_draft_comment('.', 'C1', json.load(open(sys.argv[1])))
r.update_draft_comment('.', 'C2', json.load(open(sys.argv[1])))
r.delete_draft_comment('.', 'C2')
"""
    for program in ("python", "native"):
        folder = folders[program] = project(base, f"reviews-{program}")
        (folder / "payload.json").write_text(json.dumps(payload))
        if program == "python":
            python(folder, python_steps, folder / "payload.json")
        else:
            probe(folder, "comment", folder, 2)
            probe(folder, "review", folder, "keep", "C1", folder / "payload.json")
            probe(folder, "review", folder, "delete", "C2", folder / "payload.json")
    same(folders["python"], folders["native"])
    for program, folder in folders.items():
        other = "native" if program == "python" else "python"
        assert cli(folder, other, "review", "submit")["batch_id"] == "R1"
        a, b = (cli(folder, who, "review", "list") for who in ("python", "native"))
        assert a == b and a["count"] == 1, (a, b)
        summary = probe(folder, "summary", folder)
        theirs = json.loads(python(folder, "import json; from agentcad.reviews import review_summary as s; print(json.dumps(s('.')))"))
        assert summary == theirs, (summary, theirs)
    print("ok    reviews: same files, screenshots and modes; each side reads the other")


def together(folder, commands):
    """Starts every command at once and returns the outputs."""
    running = [subprocess.Popen(c, cwd=folder, env=environment(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) for c in commands]
    finished = [process.communicate(timeout=600) for process in running]
    for command, (out, err) in zip(commands, finished):
        assert out, (command, err)
    return [out for out, _ in finished]


def test_writers(base):
    folder = project(base, "writers")
    count = 15
    # Each writer pauses between turns. A tight loop would take the lock again before a waiting process polls.
    reserve = ("import json, sys, time\nfrom agentcad.versioning import reserve_version, commit_version\nout = []\n"
               f"for _ in range({count}):\n"
               "    r = reserve_version('.', 'load')\n"
               "    commit_version(r, {'version': r.number}, {'version': r.number, 'label': 'load', 'status': 'success', 'path': r.dir_name + '/'}, advance_current=False)\n"
               "    out.append(r.number)\n"
               "    time.sleep(0.03)\n"
               "print(json.dumps(out))\n")
    comment = ("import json, time\nfrom agentcad.reviews import create_comment\nout = []\n"
               f"for _ in range({count * 3}):\n"
               "    out.append(create_comment('.', {'text': 'python', 'anchor': {'kind': 'view'}})['id'])\n"
               "    time.sleep(0.03)\n"
               "print(json.dumps(out))\n")
    commands = []
    for _ in range(2):
        commands += [[sys.executable, "-c", reserve], [*PROBES, "reserve", str(folder), str(count), "load"],
                     [sys.executable, "-c", comment], [*PROBES, "comment", str(folder), str(count * 3)]]
    outputs = [json.loads(o) for o in together(folder, commands)]
    numbers = [n for i, o in enumerate(outputs) if i % 4 < 2 for n in o]
    ids = [n for i, o in enumerate(outputs) if i % 4 >= 2 for n in o]
    manifest = json.loads((folder / "agentcad.json").read_text())
    assert sorted(numbers) == list(range(1, 4 * count + 1)), sorted(numbers)
    assert [v["version"] for v in manifest["versions"]] == list(range(1, 4 * count + 1)), "lost manifest updates"
    saved = json.loads((folder / ".agentcad/reviews/comments.json").read_text())
    assert len(ids) == len(set(ids)) == len(saved["comments"]) == 12 * count and saved["next_comment"] == 12 * count + 1, (len(ids), len(set(ids)), len(saved["comments"]), saved["next_comment"], ids[:5])
    assert not (folder / ".agentcad/version.lock").exists()
    print(f"ok    8 writers: {len(numbers)} versions and {len(ids)} comments, no lost update, no duplicate")

    # 8 attempts begin at once, then 8 processes promote at once.
    specs = []
    for i in range(8):
        path = folder / f"spec_input{i}.json"
        path.write_text(json.dumps(spec(folder, f"a{i}", staged=True)))
        specs.append(path)
    begin = ("import json, sys\nfrom pathlib import Path\nfrom agentcad.change_store import ChangeStore\n"
             "a = json.load(open(sys.argv[1]))\n"
             "t = ChangeStore('.').begin(command='run', label=a['label'], source=a['source'].encode(), source_name='part.PY', model=a['model'], promotion_mode='staged')\n"
             "t.prepare(a['response'], geometry=Path(a['geometry'])); t.finish(a['response']); print(json.dumps({'revision_id': t.revision_id}))\n")
    commands = [[sys.executable, "-c", begin, str(p)] if i % 2 else [*PROBES, "attempt", str(folder), str(p)] for i, p in enumerate(specs)]
    revisions = [json.loads(o)["revision_id"] for o in together(folder, commands)]
    generations = sorted(json.loads((folder / ".agentcad/changes/attempts" / r / "request.json").read_text())["selection_generation"] for r in revisions)
    assert generations == list(range(1, 9)), generations
    python(folder, VERIFY, folder)
    print("ok    8 attempts: generations 1 to 8")
    commands = []
    for i, revision in enumerate(revisions):
        program = [sys.executable, "-m", "agentcad"] if i % 2 else [native_path()]
        commands.append([*program, "promote", revision, "--idempotency-key", f"k{i}", FLAG])
    answers = [json.loads(o) for o in together(folder, commands)]
    assert sorted(a["status"] for a in answers) == ["not_promoted"] * 7 + ["success"], answers
    state = json.loads((folder / "agentcad.json").read_text())["promotion_state"]
    assert len(state["operations"]) == 8
    python(folder, VERIFY, folder)
    working = json.loads((folder / ".agentcad/changes/working.json").read_text())["revision_id"]
    fresh = attempt(folder, "python", spec(folder, "last", staged=True))
    commands = [[*( [sys.executable, "-m", "agentcad"] if i % 2 else [native_path()]), "promote", fresh, "--idempotency-key", "same", FLAG] for i in range(8)]
    answers = [json.loads(o) for o in together(folder, commands)]
    assert all(a["status"] == "success" for a in answers) and sum(not a["replayed"] for a in answers) == 1, answers
    assert len({a["version"] for a in answers}) == 1
    assert len(list(folder.glob("v*_last"))) == 1
    python(folder, VERIFY, folder)
    print("ok    8 promotions of one key: one acceptance, one version, 7 replays")


PART = """
import sys
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
part = BRepPrimAPI_MakeBox(gp_Pnt(-30, -20, 0), 60, 40, 12).Shape()
for x, y in (-22, -12), (-22, 12), (22, -12), (22, 12):
    part = BRepAlgoAPI_Cut(part, BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x, y, 0), gp_Dir(0, 0, 1)), 3, 12).Shape()).Shape()
writer = STEPControl_Writer()
writer.Transfer(part, STEPControl_AsIs)
writer.Write(sys.argv[1])
"""


def main():
    with tempfile.TemporaryDirectory(prefix="acad-history-") as temp:
        temp = Path(temp).resolve()
        os.environ["HOME"] = str(temp / "home")
        (temp / "home").mkdir()
        part = temp / "part.step"
        python(temp, PART, part)  # the part that MEASUREMENTS describes
        only = sys.argv[1:]

        def run(test):
            if only and not any(word in test.__name__ for word in only):
                return
            base = temp / test.__name__
            base.mkdir()
            shutil.copyfile(part, base / "part.step")
            test(base)

        # Each test has its own folder. The writers go last and alone, since they need many processes at once.
        with ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(run, (test_attempts, test_run_calls, test_digests, test_promotions, test_requests, test_reviews)))
        run(test_writers)


if __name__ == "__main__":
    main()
