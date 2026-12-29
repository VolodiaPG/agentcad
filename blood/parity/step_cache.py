"""Check that a cached STEP file changes no answer, only the time.

    python parity/step_cache.py [STEP_FILE...]

Each command runs twice in its own home folder, so the first run reads the STEP file and the second reads the cache. Their
answers and the files that they write have to be the same, to the last digit. The other checks change the cache and the STEP file between runs.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
NATIVE = str(Path(os.environ.get("AGENTCAD_NATIVE", HERE.parent / "build" / "bin" / "agentcad")).resolve())
FIXTURES = HERE.parent.parent / "tests" / "fixtures"
TIMES = {"duration_ms", "elapsed_s", "timings", "phase_timings", "timestamp", "created_at"}
failures = []


def check(name, passed):
    print("ok  " if passed else "FAIL", name, flush=True)
    if not passed: failures.append(name)


def without_times(value):
    if isinstance(value, dict): return {k: without_times(v) for k, v in value.items() if k not in TIMES}
    return [without_times(v) for v in value] if isinstance(value, list) else value


def ask(home, folder, *argv):
    env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
    env.update(HOME=str(home), AGENTCAD_PYTHON=shutil.which("false"), AGENTCAD_NO_BROWSER="1")
    done = subprocess.run([NATIVE, *argv], cwd=folder, env=env, capture_output=True, text=True, timeout=300)
    return done.returncode, json.dumps(without_times(json.loads(done.stdout)))


def pictures_and_meshes(folder):
    """The digests of the pictures and meshes that a command left in `folder`, which are then removed."""
    found = {}
    for path in sorted(folder.rglob("*")):
        if path.suffix in {".png", ".stl", ".glb"}:
            found[path.relative_to(folder).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
            path.unlink()
    return found


def entries(home):
    folder = home / ".cache/agentcad/step"
    return sorted(folder.iterdir()) if folder.is_dir() else []


def main():
    base = Path(tempfile.mkdtemp(prefix="agentcad-step-cache-"))
    parts = [Path(p).resolve() for p in sys.argv[1:]] or sorted(FIXTURES.rglob("*.step"))
    other = FIXTURES / "real_world" / "pump_manifold.step"
    try:
        for part in parts:
            work = base / "work"; work.mkdir()
            shutil.copy(part, work / "a.step"); shutil.copy(other, work / "b.step")
            commands = [("measure", "a.step"), ("inspect", "a.step"), ("export", "a.step", "--format", "stl"),
                        ("render", "a.step", "--view", "iso"), ("diff", "a.step", "b.step")]
            for words in commands:
                home = base / "home"; home.mkdir()
                first, files = ask(home, work, *words), pictures_and_meshes(work)
                kept = entries(home)
                second, again = ask(home, work, *words), pictures_and_meshes(work)
                made = bool(files) or words[0] not in ("export", "render") or first[0] != 0
                note = "" if kept else " (this shape can't be cached)"
                check(f"{part.stem} {words[0]}{note}", first == second and files == again and made and entries(home) == kept)
                shutil.rmtree(home)
            shutil.rmtree(work)

        home, work = base / "home", base / "work"
        home.mkdir(); work.mkdir()
        box, pump = work / "box.step", work / "pump.step"
        shutil.copy(FIXTURES / "comparison" / "box.step", box); shutil.copy(other, pump)
        measure = lambda path: ask(home, work, "measure", path.name)[1].replace(path.name, "PART")
        key = lambda path: home / ".cache/agentcad/step" / hashlib.sha256(path.read_bytes()).hexdigest()
        right, wrong = measure(box), measure(pump)
        volume = lambda answer: json.loads(answer)["metrics"]["volume"]
        good = key(box).read_bytes()
        check("the cache folder is private", key(box).parent.stat().st_mode & 0o77 == 0)
        # Another part's shape under this name shows that the second run does read the cache.
        shutil.copy(key(pump), key(box))
        check("a second run uses the cache", volume(measure(box)) == volume(wrong) != volume(right))
        for name, content in [("an empty entry", b""), ("half an entry", good[:len(good) // 2]), ("another version", b"x" + good[1:]),
                              ("a changed byte", good[:-9] + bytes([good[-9] ^ 1]) + good[-8:])]:
            key(box).write_bytes(content)
            check(f"{name} is replaced", measure(box) == right and key(box).read_bytes() == good)
        box.write_bytes(pump.read_bytes())
        check("a changed STEP file is read again", volume(measure(box)) == volume(wrong))

        # A file whose digest starts with 0 makes the cache drop its oldest files.
        text, n = (FIXTURES / "comparison" / "bored_box.step").read_bytes(), 0
        while not hashlib.sha256(text).hexdigest().startswith("0"): n += 1; text = text.rstrip() + b"\n/* %d */\n" % n
        box.write_bytes(text)
        for i in range(4200):
            old = key(box).parent / f"old{i}"
            old.write_bytes(b""); os.utime(old, (1e9 + i, 1e9 + i))
        measure(box)
        left = {p.name for p in entries(home)}
        check("the oldest files are removed", len(left) == 4096 and key(box).name in left and "old0" not in left and "old4199" in left)

        shutil.rmtree(home / ".cache"); (home / ".cache").write_text("")
        check("a cache that can't be made is no error", volume(measure(pump)) == volume(wrong))
    finally:
        shutil.rmtree(base, ignore_errors=True)
    print(f"{len(failures)} failed")
    sys.exit(bool(failures))


main()
