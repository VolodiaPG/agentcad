"""Run each case with the Python agentcad and with the native one, and compare everything a user can see.

    python blood/parity/compare.py [CASE_FILE...] [-k TEXT] [--part I/N] [--time]

A case file is a Python file in cases/ that defines CASES, a list of dicts:

    name    unique in the file
    argv    the command line after `agentcad`; "{step}" and the like come from the setup's `values`
    setup   a function (folder) -> dict or None, run once with the Python agentcad to make the project
    cwd     a folder below the project to run in
    env     extra environment
    before  command lines that the same program runs in the project first, such as a call that this case repeats
    ignore  JSON keys whose values may differ, on top of IGNORED (say why in a comment)
    close   relative tolerance for floats (default 1e-9)
    python_fails  True if the Python command crashes here (say why in a comment): native only has to answer in JSON
    python_noise  True if Python prints something else before its JSON (say what in a comment): only the JSON is compared
    native  exit status (`exit`) and answer keys of the native program, where it answers differently from Python on purpose
            (say why in a comment): Python doesn't run
    hand_over  True to let the native program start Python here, and compare the result of that
    defer   True if this case is known to go to the Python command

Both programs run in the same absolute folder, one after the other, on fresh copies of the project, so paths are
equal. Compared are: exit status, standard output (as JSON, floats within `close`, or as text), the files that the
command made, changed or removed, and the new lines of the session log.
"""
import argparse
import hashlib
import importlib.util
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
NATIVE = Path(os.environ.get("AGENTCAD_NATIVE", HERE.parent / "build" / "bin" / "agentcad"))
# Like the installed command, this keeps the current folder out of the import path.
PYTHON = [sys.executable, "-c", "import sys; del sys.path[0]; from agentcad.cli import cli; cli(prog_name='agentcad')"]
# Times and random names. Anything else that differs is a difference.
# These need masked_compare.py.
MASKED = {"import", "run_keys"}
# Python's OpenCascade 8 package can't return the list of what is wrong with a shape, so its answer for one says only this.
NO_ANSWER = "Unable to convert function return value to a Python type"
IGNORED = {"duration_ms", "timestamp", "created", "created_at", "updated_at", "elapsed_s", "timings", "phase_timings"}


def environment(home, extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
    env.update(HOME=str(home), AGENTCAD_DAEMON="1", AGENTCAD_PYTHON=sys.executable, COLUMNS="80", AGENTCAD_NO_BROWSER="1",
               # Python draws in software, so only that gives equal pixels. images.py also checks the GPU's.
               AGENTCAD_SOFTWARE_RENDERING="1", PYTHONPATH=str(HERE.parent.parent / "src"))
    env.update(extra or {})
    return env


def differences(want, got, close, ignore, at="$"):
    if isinstance(want, dict) and isinstance(got, dict):
        for key in [*want, *(k for k in got if k not in want)]:
            if key in ignore: continue
            if key not in got: yield f"{at}.{key}: missing (want {json.dumps(want[key])[:160]})"
            elif key not in want: yield f"{at}.{key}: extra {json.dumps(got[key])[:160]}"
            else: yield from differences(want[key], got[key], close, ignore, f"{at}.{key}")
    elif isinstance(want, list) and isinstance(got, list):
        if len(want) != len(got): yield f"{at}: {len(got)} items, want {len(want)}"
        for i, (a, b) in enumerate(zip(want, got)): yield from differences(a, b, close, ignore, f"{at}[{i}]")
    elif type(want) in (int, float) and type(got) in (int, float):
        # An int where Python prints a float is a difference that agents can see.
        if type(want) is not type(got) or not math.isclose(want, got, rel_tol=close, abs_tol=close): yield f"{at}: {got!r}, want {want!r}"
    elif want != got or type(want) is not type(got):
        yield f"{at}: {json.dumps(got)[:200]}, want {json.dumps(want)[:200]}"


def parsed(text):
    try: return json.loads(text)
    except ValueError: return text


def snapshot(folder):
    files = {}
    for path in sorted(folder.rglob("*")):
        name = path.relative_to(folder).as_posix()
        if path.is_symlink(): files[name] = ("link", os.readlink(path))
        elif name.endswith("inspection_cache/index.json"):
            # Python writes the groups in the order in which the file system lists the files, and a copy can list them in another.
            files[name] = ("file", json.dumps(json.loads(path.read_text()), sort_keys=True))
        elif path.is_file(): files[name] = ("file", hashlib.sha256(path.read_bytes()).hexdigest())
        else: files[name] = ("folder", "")
    return files


def execute(program, case, master, work, values, home):
    if work.exists(): shutil.rmtree(work)
    shutil.copytree(master, work, symlinks=True)
    argv = lambda words: [a.format(**values) if "{" in a and values else a for a in words]
    start_in, env = work / case.get("cwd", "."), environment(home, case.get("env"))
    for words in case.get("before", ()):
        subprocess.run([*program, *argv(words)], cwd=start_in, env=env, capture_output=True, timeout=300, stdin=subprocess.DEVNULL)
    before = snapshot(work)
    logged = {p.relative_to(work): len(p.read_text().splitlines()) for p in work.rglob(".agentcad/session.jsonl")}
    start = time.perf_counter()
    done = subprocess.run([*program, *argv(case["argv"])], cwd=start_in, env=env, capture_output=True, text=True, timeout=300,
                          stdin=subprocess.DEVNULL)
    seconds = time.perf_counter() - start
    stop_viewer(home)
    after = snapshot(work)
    changed = {n: v for n, v in after.items() if before.get(n) != v and not n.endswith(".agentcad/session.jsonl")}
    contents = {}
    for name, (kind, digest) in changed.items():
        path = work / name
        if kind != "file" or path.suffix in {".png", ".glb", ".stl", ".step", ".gif"}: contents[name] = kind if kind != "file" else "binary"
        else:
            try: text = path.read_text(errors="replace")
            except FileNotFoundError: continue  # a temporary file of a service that still runs
            contents[name] = parsed(text) if path.suffix == ".json" else text
    lines = [x for p in sorted(work.rglob(".agentcad/session.jsonl")) for x in p.read_text().splitlines()[logged.get(p.relative_to(work), 0):]]
    return {"exit": done.returncode, "stdout": parsed(done.stdout), "files": contents, "removed": sorted(set(before) - set(after)),
            "log": [json.loads(x) for x in lines]}, seconds, done


def stop_viewer(home):
    """Stop the viewer service that a command may have left running for this home folder."""
    try:
        config = json.loads((home / ".cache/agentcad/viewer/config.json").read_text())
        request = urllib.request.Request(f"http://127.0.0.1:{config['port']}/stop", b"{}", {"Authorization": f"Bearer {config['secret']}"})
        urllib.request.urlopen(request, timeout=5).read()
    except (OSError, ValueError, KeyError):
        pass  # No service, or one that has ended.


def load(path):
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.CASES


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("files", nargs="*", type=Path)
    parser.add_argument("-k", default="")
    parser.add_argument("--part", default="0/1", help="only every Nth case, from the Ith on")
    parser.add_argument("--time", action="store_true")
    options = parser.parse_args()
    part, parts = map(int, options.part.split("/"))
    sys.path.insert(0, str(HERE))
    good = bad = deferred = skipped = 0
    with tempfile.TemporaryDirectory(prefix="acad-parity-") as temp:
        temp = Path(temp).resolve()
        home = temp / "home"; home.mkdir()
        masters = {}
        for path in options.files or [p for p in sorted((HERE / "cases").glob("*.py")) if p.stem not in MASKED]:
            for case in load(path)[part::parts]:
                title = f"{path.stem}/{case['name']}"
                if options.k not in title: continue
                setup = case.get("setup")
                if setup not in masters:
                    master = temp / f"master{len(masters)}"; work = temp / "project"
                    if work.exists(): shutil.rmtree(work)
                    work.mkdir()
                    # The project is made where the cases will run, since manifests and logs may hold absolute paths.
                    values = setup(work) if setup else None
                    work.rename(master)
                    masters[setup] = (master, values or {})
                master, values = masters[setup]
                if "native" in case:
                    got, fast, done = execute([str(NATIVE)], case, master, temp / "project", values, home)
                    wanted = dict(case["native"])
                    want = {"exit": wanted.pop("exit"), "stdout": wanted}
                    said = got["stdout"] if isinstance(got["stdout"], dict) else {}
                    found = list(differences(want, {"exit": got["exit"], "stdout": {k: said[k] for k in wanted if k in said}}, 1e-9, ()))
                    good += not found; bad += bool(found)
                    print(f"{'FAIL ' if found else 'ok   '} {title}  (native only)", *found, sep="\n        ")
                    continue
                want, slow, crash = execute(PYTHON, case, master, temp / "project", values, home)
                if NO_ANSWER in json.dumps([want["stdout"], want["files"], want["log"]]):
                    skipped += 1
                    print(f"skip  {title}: {NO_ANSWER}")
                    continue
                crash = crash.stderr or "no message"
                native = dict(case, env={**(case.get("env") or {}), **({} if case.get("hand_over") else {"AGENTCAD_NATIVE_ONLY": "1"})})
                got, fast, done = execute([str(NATIVE)], native, master, temp / "project", values, home)
                if got["exit"] == 70 and "not native yet" in done.stderr:
                    deferred += 1
                    print(f"{'defer' if case.get('defer') else 'DEFER'} {title}")
                    bad += not case.get("defer")
                    continue
                if case.get("python_fails") and want["exit"] and not want["stdout"]: want = got if isinstance(got["stdout"], dict) else want
                if case.get("python_noise") and isinstance(want["stdout"], str): want["stdout"] = parsed(want["stdout"][want["stdout"].index('{"'):])
                found = list(differences(want, got, case.get("close", 1e-9), IGNORED | set(case.get("ignore", ()))))
                good += not found; bad += bool(found)
                print(f"{'FAIL ' if found else 'ok   '} {title}" + (f"  {slow * 1000:.0f} ms -> {fast * 1000:.0f} ms" if options.time else ""))
                for line in found[:12]: print("       ", line)
                if len(found) > 12: print(f"        ... {len(found) - 12} more")
                if found and want["exit"] and not want["stdout"]: print("        Python stopped with:", crash.strip().splitlines()[-1][:300])
                if found and done.stderr: print("        stderr:", done.stderr.strip()[-300:])
    sys.stdout.flush(); print(f"{good} equal, {bad} not, {deferred} handed to Python" + (f", {skipped} without an answer from Python" if skipped else ""))
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
