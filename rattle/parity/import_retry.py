"""Retry keys of `agentcad import` with the Python and the native program on one project: replay, conflicts, two
calls at once and a killed import.

    AGENTCAD_NATIVE=... python rattle/parity/import_retry.py
"""
import json
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import compare

STEP = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "real_world" / "pump_manifold.step"
PROGRAMS = {"python": compare.PYTHON, "native": [str(compare.NATIVE)]}
failures = []


def check(name, condition, detail=""):
    print("ok   " if condition else "FAIL ", name, "" if condition else str(detail)[:600])
    if not condition:
        failures.append(name)


def project(temp, name):
    folder = temp / name
    folder.mkdir()
    shutil.copy(STEP, folder / "part.step")
    subprocess.run([*compare.PYTHON, "init", "--no-agent-setup"], cwd=folder, env=compare.environment(temp, {}), check=True, capture_output=True)
    return folder


def start(temp, folder, who, key, *more):
    env = compare.environment(temp, {"AGENTCAD_NATIVE_ONLY": "1"} if who == "native" else {})
    return subprocess.Popen([*PROGRAMS[who], "import", "part.step", "--no-view", "--idempotency-key", key, *more], cwd=folder, env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)


def finish(process):
    out, err = process.communicate(timeout=300)
    try:
        return process.returncode, json.loads(out)
    except ValueError:
        return process.returncode, {"unparsed": out, "stderr": err}


def versions(folder):
    return json.loads((folder / "agentcad.json").read_text())["versions"]


def state(payload):
    return (payload.get("idempotency") or {}).get("state")


with tempfile.TemporaryDirectory(prefix="acad-retry-") as temp:
    temp = Path(temp).resolve()
    # compare.py can't copy a file that nobody can read.
    folder = project(temp, "locked")
    (folder / "part.step").chmod(0)
    for more in (("k",), ()):
        answers = []
        for who in ("python", "native"):
            env = compare.environment(temp, {"AGENTCAD_NATIVE_ONLY": "1"} if who == "native" else {})
            key = ["--idempotency-key", *more] if more else []
            answers.append(finish(subprocess.Popen([*PROGRAMS[who], "import", "part.step", "--no-view", *key], cwd=folder, env=env,
                                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)))
        check(f"unreadable source, key={bool(more)}", answers[0] == answers[1], answers)

    # A source that is rewritten while it is read: the version must hold one whole file or nothing.
    for who in ("python", "native"):
        folder = project(temp, f"changing-{who}")
        data = (folder / "part.step").read_bytes()
        process = start(temp, folder, who, "k")
        while process.poll() is None:
            (folder / "part.step").write_bytes(data[: len(data) // 2])
            time.sleep(0.003)
            (folder / "part.step").write_bytes(data)
            time.sleep(0.02)
        code, got = finish(process)
        kept = list(folder.glob("v1_*/source.step"))
        check(f"{who}: changing source (exit {code}, {got.get('status')})",
              not kept or kept[0].read_bytes() == data or code != 0, (code, got))

    for first, then in (("python", "native"), ("native", "python")):
        pair = f"{first} then {then}"
        folder = project(temp, f"replay-{first}")
        code, made = finish(start(temp, folder, first, "k"))
        again, replayed = finish(start(temp, folder, then, "k"))
        check(f"{pair}: replay", code == again == 0 and replayed["idempotency"]["replayed"] and replayed.get("version") == 1
              and len(versions(folder)) == 1, (code, again, replayed))
        other, refused = finish(start(temp, folder, then, "k", "--no-report"))
        check(f"{pair}: other options", other == 1 and refused.get("reason") == "idempotency_conflict" and len(versions(folder)) == 1, refused)

        folder = project(temp, f"together-{first}")
        one = start(temp, folder, first, "k")
        record = folder / ".agentcad" / "import_requests"
        deadline = time.time() + 60
        while not list(record.glob("*/request.json")) and time.time() < deadline:
            time.sleep(0.005)
        # A second call waits ten seconds for the lock, so the first is stopped while it holds it.
        one.send_signal(signal.SIGSTOP)
        code, busy = finish(start(temp, folder, then, "k"))
        conflict_code, conflict = finish(start(temp, folder, then, "k", "--no-report"))
        one.send_signal(signal.SIGCONT)
        done_code, done = finish(one)
        check(f"{pair}: second call while running", code == 1 and busy.get("status") == "in_progress" and state(busy) == "in_progress", busy)
        check(f"{pair}: other options while running", conflict_code == 1 and conflict.get("reason") == "idempotency_conflict", conflict)
        check(f"{pair}: first call finishes", done_code == 0 and len(versions(folder)) == 1, done)

        # Kill after each stage that leaves a different state behind.
        for stage, marker in (("request", ".agentcad/import_requests/*/request.json"), ("reserved", "v1_part"),
                              ("committed", "v1_part/meta.json"), ("preview", "v1_part/preview.png")):
            folder = project(temp, f"killed-{first}-{stage}")
            process = start(temp, folder, first, "k")
            deadline = time.time() + 60
            while not list(folder.glob(marker)) and process.poll() is None and time.time() < deadline:
                time.sleep(0.001)
            process.kill()
            process.communicate()
            code, got = finish(start(temp, folder, then, "k"))
            again, second = finish(start(temp, folder, first, "k"))
            count = len(versions(folder))
            committed = count == 1
            expected = (code == 0 and state(got) == "recovered") if committed else (code == 1 and got.get("reason") == "import_interrupted")
            check(f"{pair}: killed at {stage} (versions {count}, {state(got)})", expected and again == code and state(second) == state(got)
                  and len(versions(folder)) == count, (code, got, again, second))

print(f"{len(failures)} failed")
sys.exit(bool(failures))
