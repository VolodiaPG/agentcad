"""Compares `agentcad daemon` of both programs: with a real daemon that each program starts or stops for the other, and
with files and sockets that are stale, unsafe or somebody else's.

    python blood/parity/daemon.py [NAME...]
"""
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from compare import NATIVE, PYTHON, environment

ACTIONS = ("status", "stop", "start", "restart")


def call(program, folder, action, extra=None):
    env = environment(folder / "home", {"AGENTCAD_SOCKET_PATH": str(folder / "d.sock"), "AGENTCAD_PID_PATH": str(folder / "d.pid"),
                                        **(extra or {})})
    del env["AGENTCAD_DAEMON"]
    env = {k: v for k, v in env.items() if v is not None}
    done = subprocess.run([*program, "daemon", action], cwd=folder, env=env, capture_output=True, text=True, timeout=200)
    try: answer = json.loads(done.stdout)
    except ValueError: answer = done.stdout + done.stderr
    return done.returncode, answer


def metadata(folder, pid, instance="abc", mode=0o600, text=None):
    path = folder / "d.pid"
    value = {"version": 1, "pid": pid} if instance is None else {"version": 1, "pid": pid, "instance_id": instance}
    path.write_text(json.dumps(value) if text is None else text); path.chmod(mode)


SERVER = """
import json, os, socket, struct, sys
answers, path = json.loads(sys.argv[1]), sys.argv[2]
server = socket.socket(socket.AF_UNIX); server.bind(path); os.chmod(path, 0o600); server.listen(8); print("ready", flush=True)
while True:
    peer, _ = server.accept()
    head = peer.recv(4)
    if len(head) < 4: continue
    request = json.loads(peer.recv(struct.unpack("!I", head)[0]))
    answer = answers.get(request["type"])
    if answer == "wait": kept = globals().setdefault("kept", []); kept.append(peer); continue
    if answer is not None:
        data = answer.encode() if isinstance(answer, str) else json.dumps(answer).encode()
        peer.sendall(struct.pack("!I", len(data)) + data)
    peer.close()
"""


def listen(folder, **answers):
    """A process that listens on the socket and answers each kind of request with a fixed text."""
    process = subprocess.Popen([sys.executable, "-c", SERVER, json.dumps(answers), str(folder / "d.sock")], stdout=subprocess.PIPE)
    process.stdout.readline()
    # Nobody waits for a process that a test ends, so it would stay as a zombie, and a zombie counts as alive.
    threading.Thread(target=process.wait, daemon=True).start()
    return process


def sleeper():
    process = subprocess.Popen(["sleep", "60"])
    threading.Thread(target=process.wait, daemon=True).start()
    return process


def dead():
    process = subprocess.Popen(["true"]); process.wait()
    return process.pid


def with_pid(instance="abc", **answers):
    def make(folder):
        process = listen(folder, **answers); metadata(folder, process.pid, instance)
        return process
    return make


PONG = {"type": "pong", "version": "0.8.5", "instance_id": "abc", "cadquery_available": False}


def stranger(folder):
    process = sleeper(); metadata(folder, process.pid)
    return [process, listen(folder, ping=PONG)]


def alone(folder):
    process = sleeper(); metadata(folder, process.pid)
    return process


def stale_socket(folder):
    listen(folder).kill(); time.sleep(0.2); metadata(folder, dead())


def refused_socket(folder):
    listen(folder).kill(); time.sleep(0.2); process = sleeper(); metadata(folder, process.pid)
    return process


def linked(folder):
    (folder / "real").write_text("1"); (folder / "d.pid").symlink_to(folder / "real")


def hard_links(folder):
    metadata(folder, dead()); os.link(folder / "d.pid", folder / "other")


def file_as_socket(folder):
    (folder / "d.sock").write_text(""); (folder / "d.sock").chmod(0o600); metadata(folder, os.getpid())


def loose_socket(folder):
    process = listen(folder, ping=PONG); (folder / "d.sock").chmod(0o666); metadata(folder, process.pid)
    return process


def locked(folder):
    """Another program holds the lock, as a daemon does while it starts."""
    code = "import fcntl, sys, time; f = open(sys.argv[1], 'w'); fcntl.flock(f, fcntl.LOCK_EX); print('ready', flush=True); time.sleep(60)"
    (folder / "d.sock.lock").touch(mode=0o600)
    process = subprocess.Popen([sys.executable, "-c", code, str(folder / "d.sock.lock")], stdout=subprocess.PIPE)
    process.stdout.readline(); threading.Thread(target=process.wait, daemon=True).start()
    return process


def locked_alive(folder): return [locked(folder), with_pid(ping=PONG)(folder)]


def directory(folder): (folder / "d.pid").mkdir()


def texts(text):
    return lambda folder: metadata(folder, 0, text=text)


# name: (setup, the actions to compare)
STATES = {
    "nothing": (lambda folder: None, ("status", "stop")),
    "broken-project": (lambda folder: (folder / "agentcad.toml").write_text("[") and None, ("status", "stop")),
    "dead": (lambda folder: metadata(folder, dead()), ("status", "stop")),
    "stale-socket": (stale_socket, ("status", "stop")),
    "refused-socket": (refused_socket, ("status", "stop")),
    "no-socket": (alone, ("status", "stop")),
    "stranger": (stranger, ACTIONS),
    "silent": (with_pid(ping="wait", shutdown="wait"), ("status", "stop")),
    "closed": (with_pid(), ("status", "stop")),
    "not-json": (with_pid(ping="{", shutdown="{"), ("status", "stop")),
    "pong": (with_pid(ping=PONG), ("status", "start")),
    "old-version": (with_pid(ping={**PONG, "version": "0.1.0"}), ("status",)),
    "no-version": (with_pid(ping={"type": "pong", "instance_id": "abc"}), ("status",)),
    "other-answer": (with_pid(ping={"type": "error"}), ("status",)),
    "progress": (with_pid(ping={"type": "progress"}), ("status",)),
    "other-instance": (with_pid(ping={**PONG, "instance_id": "x"}, shutdown={"type": "error", "error_kind": "daemon_identity_mismatch"}), ACTIONS),
    "ignores-stop": (with_pid(ping=PONG, shutdown={"type": "ack"}), ("stop",)),
    "refuses-stop": (with_pid(ping=PONG, shutdown={"type": "error"}), ("stop",)),
    "legacy": (with_pid(None, ping={"type": "pong", "version": "0.8.5"}, shutdown={"type": "error"}), ("status", "stop", "start")),
    "socket-only": (lambda folder: listen(folder, ping=PONG), ("status", "stop", "start")),
    "link": (linked, ACTIONS), "hard-links": (hard_links, ("status", "stop")), "loose-socket": (loose_socket, ("status", "stop")),
    "file-as-socket": (file_as_socket, ("status", "stop")), "folder": (directory, ("status", "start")),
    "loose-metadata": (lambda folder: metadata(folder, dead(), mode=0o644), ACTIONS),
    "locked": (locked, ("status", "stop")), "locked-alive": (locked_alive, ("status", "start")),
    **{f"metadata-{i}": (texts(t), ("status", "stop")) for i, t in enumerate(
        ("", "12x", "true", "-5", "0", "[1]", '{"pid": "7"}', '{"pid": true}', '{"pid": 7, "instance_id": ""}', '{"pid": 7, "instance_id": 5}', "\n 99999999 \n"))},
}


def masked(answer, pids):
    text = json.dumps(answer)
    for i, pid in enumerate(pids): text = re.sub(rf"\b{pid}\b", f"PID{i}", text)
    return text


def left(folder): return sorted(p.name for p in folder.iterdir() if p.name.startswith("d."))


def state(name, action):
    """The answers of both programs in the same state, and the files that each one leaves."""
    setup, _ = STATES[name]
    seen = []
    for program in (PYTHON, [str(NATIVE)]):
        # The path of a socket can have about 100 characters, and answers name the path.
        folder = Path(tempfile.gettempdir()).resolve() / f"acd-{os.getpid()}-{name}-{action}"
        folder.mkdir(mode=0o700); (folder / "home").mkdir()
        made = setup(folder) or []
        made = made if isinstance(made, list) else [made]
        try:
            code, answer = call(program, folder, action)
            time.sleep(0.05)
            seen.append((code, masked(answer, [p.pid for p in made]), left(folder), [p.poll() is None for p in made]))
        finally:
            for process in made: process.kill()
            shutil.rmtree(folder)
    return seen


def life(first, second):
    """One program starts a real daemon, and the other one sees and ends it."""
    folder = Path(tempfile.mkdtemp(prefix="acd-", dir=Path(tempfile.gettempdir()).resolve())); (folder / "home").mkdir()
    out = []
    try:
        for program, action in ((first, "start"), (second, "status"), (second, "start"), (first, "restart"), (second, "stop"), (first, "status")):
            code, answer = call(program, folder, action)
            out.append((action, code, {k: ("PID" if k == "pid" else v) for k, v in answer.items()} if isinstance(answer, dict) else answer))
        out.append(left(folder))
    finally:
        call(PYTHON, folder, "stop"); shutil.rmtree(folder)
    return out


# Python runs a module of this name at its start.
BROKEN = """import sys
class Broken:
    @staticmethod
    def find_spec(name, path=None, target=None):
        if name == "build123d": raise SystemError("broken on purpose")
sys.meta_path.insert(0, Broken)
"""


def broken():
    """A daemon that ends while it starts: both programs show its last words."""
    out = []
    for program in (PYTHON, [str(NATIVE)]):
        folder = Path(tempfile.gettempdir()).resolve() / f"acd-{os.getpid()}-broken"; folder.mkdir(mode=0o700); (folder / "home").mkdir()
        bad = folder / "bad"; bad.mkdir(); (bad / "sitecustomize.py").write_text(BROKEN)
        out.append((*call(program, folder, "start", {"PYTHONPATH": str(bad)}), left(folder)))
        shutil.rmtree(folder)
    return out


def places():
    """The folder that nobody chose: XDG_RUNTIME_DIR has to be private."""
    out = []
    for program in (PYTHON, [str(NATIVE)]):
        folder = Path(tempfile.gettempdir()).resolve() / f"acd-{os.getpid()}-xdg"; folder.mkdir(mode=0o700); (folder / "home").mkdir()
        own = folder / "run"; seen = []
        for mode, root in ((None, own), (0o755, own), (0o700, own), (0o700, "run")):
            if mode: own.mkdir(exist_ok=True); own.chmod(mode)
            seen.append(call(program, folder, "status", {"AGENTCAD_SOCKET_PATH": None, "AGENTCAD_PID_PATH": None, "XDG_RUNTIME_DIR": str(root)}))
        out.append(seen); shutil.rmtree(folder)
    return out


def main():
    wanted, native = sys.argv[1:], [str(NATIVE)]
    jobs = {f"{name}/{action}": (lambda n=name, a=action: state(n, a)) for name, (_, actions) in STATES.items() for action in actions}
    jobs |= {"broken": broken, "places": places,
             "life": lambda: [life(PYTHON, PYTHON), life(native, native)], "life-python-first": lambda: [life(PYTHON, PYTHON), life(PYTHON, native)],
             "life-native-first": lambda: [life(PYTHON, PYTHON), life(native, PYTHON)]}
    bad = 0
    with ThreadPoolExecutor(4) as pool:
        running = {name: pool.submit(job) for name, job in jobs.items() if not wanted or name in wanted or name.split("/")[0] in wanted}
        for name, job in running.items():
            want, got = job.result()
            if want == got: print("ok   ", name)
            else: bad += 1; print("FAIL ", name, "\n        got ", got, "\n        want", want)
    print(f"{len(running) - bad} equal, {bad} not")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
