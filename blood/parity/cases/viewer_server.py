"""The viewer service and its clients, Python against native.

    python parity/cases/viewer_server.py [-k TEXT]

compare.py finds no cases here. Each scenario runs once per program, on the same project and state folder made anew,
with the same saved secret and port, and the two records of status codes, headers and bodies have to be equal.
Times and random ids are replaced by fixed words. No browser is opened: BROWSER names a script that writes the address
down.
"""
import base64
import hashlib
import hmac
import http.server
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
from pathlib import Path

CASES = []

HERE = Path(__file__).resolve().parent
SOURCE = str(HERE.parents[2] / "src")
NATIVE = os.environ.get("AGENTCAD_NATIVE", str(HERE.parents[1] / "build" / "bin" / "agentcad"))
PYTHON_CLI = [sys.executable, "-m", "agentcad"]
SECRET = "ab" * 32
SCENARIOS = []


def scenario(function):
    SCENARIOS.append(function)
    return function


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def scrub(value, world, key=""):
    if isinstance(value, dict):
        return {scrub(k, world): scrub(v, world, k) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [scrub(v, world) for v in value]
    if key in ("finished_at", "instance", "Content-Length"):
        return "VARIES"  # times, a random id, and lengths that follow from them
    if value == world.port or value == world.sink_port:
        return "PORT"
    if not isinstance(value, str):
        return value
    text = value.replace(str(world.port), "PORT").replace(str(world.sink_port), "SINK")
    text = re.sub(r"(HTTP Error \d+): [\w ]+", r"\1", text)  # only Python adds the service's reason
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?\+00:00", "TIME", text)
    text = re.sub(r'("(?:finished_at|seen)": )[0-9.e+]+', r"\1NUMBER", text)
    text = re.sub(r"\b(v|cfg)_[0-9a-f]{16}\b", r"\1_RANDOM", text)
    return re.sub(r"upload-[0-9a-f]{32}", "upload-RANDOM", text)


class Sink(http.server.BaseHTTPRequestHandler):
    """A local stand-in for the feedback endpoint."""
    received = []

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        Sink.received.append(json.loads(body))
        status = 413 if Sink.received[-1].get("fail") else 200
        data = json.dumps({"discord": "ok", "neon_row_id": 7}).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


class World:
    """A project with one registered version and one published view, and the state of a service."""

    def __init__(self, base, program, sink_port):
        self.program, self.sink_port = program, sink_port
        if base.exists():
            shutil.rmtree(base)
        self.base = base
        self.root = base / "project"
        self.state = base / "state"
        self.outside = base / "outside"
        for folder in (self.root / "v1_first", self.root / ".agentcad" / "views", self.state, self.outside, base / "home"):
            folder.mkdir(parents=True)
        self.state.chmod(0o700)
        self.port = self.saved_port
        (self.state / "config.json").write_text(json.dumps({"port": self.port, "secret": SECRET}))
        (self.root / "agentcad.json").write_text(json.dumps({"name": "demo", "versions": [
            {"version": 1, "label": "first", "status": "success", "path": "v1_first/"}]}))
        (self.root / "v1_first" / "viewer.html").write_text("<p>one</p>")
        (self.root / "v1_first" / "output.glb").write_bytes(b"glb")
        (self.root / "v1_first" / "meta.json").write_text(json.dumps(
            {"version": 1, "label": "first", "status": "success", "artifacts": {"viewer": {"status": "success"}}}))
        view = self.root / ".agentcad" / "views" / "v_one.html"
        view.write_text("<p>view</p>")
        self.token = hmac.new(SECRET.encode(), str(self.root).encode(), hashlib.sha256).hexdigest()
        item = {"view_id": "v_one", "kind": "view", "label": "one", "artifact": "views/v_one/viewer.html",
                "html": ".agentcad/views/v_one.html", "sha256": hashlib.sha256(b"<p>view</p>").hexdigest(),
                "version": 1, "viewer_config": {"schema_version": 1, "mode": "parts"}}
        self.record = {"root": str(self.root), "versions": {"1": str(self.root / "v1_first" / "viewer.html")},
                       "version_labels": {"1": "first"},
                       "latest": {"version": 1, "label": "first", "artifact": "artifacts/1/viewer.html"},
                       "active": {"version": 1, "label": "first", "artifact": "artifacts/1/viewer.html"},
                       "views": {"v_one": item}, "last_view": item}
        self.save_record()
        self.opened = base / "opened.txt"
        browser = base / "browser.sh"
        browser.write_text(f'#!/bin/sh\necho "$1" >> "{self.opened}"\n')
        browser.chmod(0o755)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_")}
        self.env.update(HOME=str(base / "home"), AGENTCAD_VIEWER_HOME=str(self.state), BROWSER=str(browser),
                        PYTHONPATH=SOURCE, AGENTCAD_PYTHON=sys.executable,
                        AGENTCAD_FEEDBACK_URL=f"http://127.0.0.1:{sink_port}/feedback", no_proxy="*")
        self.processes = []

    def save_record(self):
        (self.state / f"project-{self.token}.json").write_text(json.dumps(self.record, indent=2))

    # --- the service -------------------------------------------------------
    def start(self, program=None):
        program = program or self.program
        words = [sys.executable, "-m", "agentcad.viewer_service"] if program == "python" else [NATIVE, "__viewer-service"]
        log = (self.state / "service.log").open("ab")
        process = subprocess.Popen(words, cwd=self.state, env=self.env, stdout=log, stderr=log, stdin=subprocess.DEVNULL)
        self.processes.append(process)
        for _ in range(200):
            try:
                if self.send("GET", "/health", auth=SECRET)[0] == 200:
                    return process
            except OSError:
                pass
            time.sleep(0.05)
        raise RuntimeError("the service did not start: " + (self.state / "service.log").read_text())

    def stop(self):
        try:
            self.send("POST", "/stop", body={}, auth=SECRET)
        except OSError:
            pass
        for process in self.processes:
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

    def raw(self, data, wait=8):
        with socket.create_connection(("127.0.0.1", self.port), timeout=wait) as link:
            link.sendall(data)
            answer = b""
            while True:
                try:
                    piece = link.recv(65536)
                except ConnectionResetError:
                    break
                if not piece:
                    break
                answer += piece
        return answer

    def send(self, method, path, body=None, headers=None, auth=None, host=True, length=None):
        lines = [f"{method} {path} HTTP/1.1"]
        if host:
            lines.append(f"Host: 127.0.0.1:{self.port}")
        if auth:
            lines.append(f"Authorization: Bearer {auth}")
        data = b"" if body is None else body if isinstance(body, bytes) else json.dumps(body).encode()
        if method == "POST":
            lines.append(f"Content-Length: {len(data) if length is None else length}")
        lines += [f"{k}: {v.replace('PORT', str(self.port))}" for k, v in (headers or {}).items()]
        answer = self.raw(("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + data)
        head, _, payload = answer.partition(b"\r\n\r\n")
        if not head.startswith(b"HTTP/"):
            return None, {}, answer.decode("latin-1")
        status = int(head.split()[1])
        fields = dict(line.split(": ", 1) for line in head.decode("latin-1").split("\r\n")[1:])
        kept = {k: v for k, v in fields.items() if k not in ("Server", "Date")}
        text = payload.decode("utf-8", "replace")
        if kept.get("Content-Type") == "application/json":
            text = json.loads(text)
        elif kept.get("Content-Type", "").startswith("text/html;charset"):
            kept, text = {}, ""  # Python's own error pages, which no client reads.
        elif len(text) > 200:
            text = hashlib.sha256(payload).hexdigest()
        return status, kept, text

    def project(self, route, **more):
        return self.send(more.pop("method", "GET"), f"/projects/{self.token}/{route}", **more)

    def cli(self, *argv, program=None, extra=None):
        program = program or self.program
        words = PYTHON_CLI if program == "python" else [NATIVE]
        env = {**self.env, **(extra or {})}
        if program == "native":
            env["AGENTCAD_NATIVE_ONLY"] = "1"
        done = subprocess.run([*words, *argv], cwd=self.root, env=env, capture_output=True, text=True, timeout=120)
        try:
            out = json.loads(done.stdout)
        except ValueError:
            out = done.stdout + done.stderr[-2000:]
        return [done.returncode, out]


@scenario
def origin_checks(w):
    """Host, Origin and Sec-Fetch-Site."""
    w.start()
    out = []
    for headers, host in [({}, True), ({}, False), ({"Host": "localhost:PORT"}, False), ({"Host": "127.0.0.1"}, False),
                          ({"Host": "evil.example:PORT"}, False), ({"Host": "127.0.0.1:PORT "}, False),
                          ({"Origin": "http://127.0.0.1:PORT"}, True), ({"Origin": "http://evil.example"}, True),
                          ({"Origin": "null"}, True), ({"Origin": ""}, True), ({"Origin": "https://127.0.0.1:PORT"}, True),
                          ({"Sec-Fetch-Site": "cross-site"}, True), ({"Sec-Fetch-Site": "same-origin"}, True),
                          ({"Sec-Fetch-Site": "same-site"}, True), ({"host": "127.0.0.1:PORT"}, False),
                          ({"Bad Header": "x", "Origin": "http://evil.example"}, True), ({"X-A": "a\rOrigin: http://evil.example"}, True)]:
        out.append(w.project("state", headers=headers, host=host))
        out.append(w.send("POST", f"/projects/{w.token}/leave", body={"client": "a"}, headers=headers, host=host))
        out.append(w.send("GET", "/favicon.svg", headers=headers, host=host)[0])
    return out


@scenario
def authorization(w):
    """The bearer secret on /health, /stop, /open and /release."""
    w.start()
    out = []
    for auth in [None, "0" * 64, SECRET.upper(), SECRET[:-1], SECRET + "0"]:
        out.append(w.send("GET", "/health", auth=auth))
        for route in ["/stop", "/open", "/release", "/nothing"]:
            out.append(w.send("POST", route, body={"project": w.token}, auth=auth))
    out.append(w.send("GET", "/health", headers={"Authorization": f"bearer {SECRET}"}))
    out.append(w.send("GET", "/health", auth=SECRET))
    out.append(w.send("GET", "/health?x=1#y", auth=SECRET))
    return out


@scenario
def tokens_and_paths(w):
    """Only a 64-digit token of a saved record, and only registered artifacts."""
    w.start()
    (w.root / "secret.txt").write_text("secret")
    out = []
    for token in ["0" * 64, w.token.upper(), w.token[:-1], w.token + "0", "..", "%2e%2e"]:
        out.append(w.send("GET", f"/projects/{token}/state"))
    for route in ["", "nothing", "../secret.txt", "secret.txt", "artifacts/1/viewer.html", "artifacts/2/viewer.html",
                  "artifacts/1/../../secret.txt", "artifacts/01/viewer.html",
                  "artifacts//viewer.html", "views/v_one/viewer.html", "views/v_two/viewer.html",
                  "views/../../agentcad.json/viewer.html", "evidence/r_" + "0" * 32 + ".json", "revisions/x",
                  "artifacts/1/viewer.html?x=1", "artifacts/1/viewer%2ehtml"]:
        out.append(w.project(route))
    out.append(w.send("GET", f"//projects/{w.token}/state"))
    out.append(w.send("GET", f"/projects/{w.token}"))
    out.append(w.send("GET", f"http://127.0.0.1:{w.port}/projects/{w.token}/views/v_one/viewer.html"))
    for method in ["HEAD", "PUT", "DELETE", "OPTIONS"]:
        out.append(w.project("state", method=method)[0])
    # Python answers a request line that it cannot read without a status line, so only the code is compared.
    code = lambda data: re.search(rb"(?:^HTTP/1\.\d |Error code: )(\d+)", w.raw(data)).group(1).decode()
    out.append(code(f"GET /health HTTP/2.0\r\nHost: 127.0.0.1:{w.port}\r\n\r\n".encode()))
    out.append(code(b"GARBAGE\r\n\r\n"))
    out.append(code(b"GET /x HTTP/1.1\r\n" + b"X: y\r\n" * 101 + b"\r\n"))
    out.append(code(b"GET /" + b"x" * 70000 + b" HTTP/1.1\r\n\r\n"))
    return out


@scenario
def redirected_links(w):
    """A link in place of anything that is served or written is refused."""
    w.start()
    out = []
    artifact = w.root / "v1_first" / "viewer.html"
    (w.outside / "secret").write_text("secret")
    artifact.unlink()
    artifact.symlink_to(w.outside / "secret")
    out.append(w.project("artifacts/1/viewer.html"))
    artifact.unlink()
    out.append(w.project("artifacts/1/viewer.html"))  # gone
    artifact.symlink_to(w.outside / "missing")
    out.append(w.project("artifacts/1/viewer.html"))  # a dangling link
    view = w.root / ".agentcad" / "views" / "v_one.html"
    view.write_text("<p>changed</p>")
    out.append(w.project("views/v_one/viewer.html"))
    view.unlink()
    view.symlink_to(w.outside / "secret")
    out.append(w.project("views/v_one/viewer.html"))
    view.unlink()
    out.append(w.project("views/v_one/viewer.html"))
    header = {"X-AgentCAD-Review-Token": w.token}
    feedback = {"X-AgentCAD-Feedback-Token": w.token}
    reviews = w.root / ".agentcad" / "reviews"
    reviews.symlink_to(w.outside)
    comment = {"text": "t", "anchor": {"kind": "view"}}
    out.append(w.project("review/comments", headers=header))
    out.append(w.project("review/comments", method="POST", body=comment, headers=header))
    reviews.unlink()
    lock = w.root / ".agentcad" / "reviews-write.lock"
    lock.symlink_to(w.outside / "made-by-lock")
    out.append(w.project("review/comments", method="POST", body=comment, headers=header))
    out.append((w.outside / "made-by-lock").exists())
    lock.unlink()
    for name in ["feedback", "feedback-sharing.json"]:
        link = w.root / ".agentcad" / name
        link.symlink_to(w.outside / "nowhere")
        out.append(w.project("feedback/policy", headers=feedback))
        out.append(w.project("feedback/policy", method="POST", headers=feedback,
                             body={"human_authorized": True, "enabled": True, "recipient": "x"}))
        link.unlink()
    moved = w.base / "moved"
    w.root.rename(moved)
    out.append(w.project("state"))
    w.root.symlink_to(moved)
    for route in ["state", "review/comments", "artifacts/1/viewer.html"]:
        out.append(w.project(route, headers=header))
    out.append(w.project("review/comments", method="POST", body=comment, headers=header))
    out.append(w.project("feedback/policy", headers=feedback))
    out.append(sorted(p.name for p in w.outside.iterdir()))
    return out


@scenario
def state_route(w):
    """What the page polls, and how followed tabs are counted."""
    w.start()
    out = [w.project("state?client=tab-1"), w.project("state?client=bad_client"), w.project("state?client=" + "a" * 65)]
    clients = lambda: {k: sorted(v) for k, v in json.loads((w.state / "clients.json").read_text()).items()}
    out.append(clients())
    for query in ["view=v_one&client=pinned", "view=v_two", "view=bad.id", "version=1&client=pinned", "version=7",
                  "version=x", "version=-1", "revision=r_1&client=pinned", "view=", "version=1&view=v_one", "view=v%5Fone",
                  "client=tab+2", "client=tab%2D3"]:
        out.append(w.project("state?" + query))
    out.append(clients())
    w.record.update(experimental_changes=True)
    w.save_record()
    status, _, body = w.project("state")
    out.append([status, sorted(body) if isinstance(body, dict) else body])
    out.append(w.project("state?revision=bad"))
    return out


@scenario
def open_and_leave(w):
    """/open claims a tab, /release gives it back, and a followed tab is reused until it leaves."""
    w.start()
    post = lambda route, body, auth=SECRET: w.send("POST", route, body=body, auth=auth)
    out = [post("/open", {"project": w.token}), post("/open", {"project": w.token}), post("/release", {"project": w.token}),
           post("/open", {"project": w.token})]
    out.append(w.project("state?client=tab"))
    out.append(post("/open", {"project": w.token}))
    out.append(post(f"/projects/{w.token}/leave", {"client": "tab"}, None))
    out.append(post("/open", {"project": w.token}))
    for body in [{"project": "0" * 64}, {"project": "x"}, {"project": 1}, {}, [], "s", None]:
        out.append(post("/open", body))
    out.append(post("/elsewhere", {"project": w.token}))
    for body in [{"client": 1}, [], {"client": None}, {}]:
        out.append(post(f"/projects/{w.token}/leave", body, None))
    for data, length in [(b"{", None), (b"", None), (b"\xff", None), (b"{}", "x"), (b"{}", "-1"), (b"{}", "4097"),
                         (b"{}", " 2 "), (b"\xef\xbb\xbf{}", None)]:
        out.append(w.send("POST", f"/projects/{w.token}/leave", body=data, length=length))
    big = json.dumps({"client": "x" * 4000}).encode()
    out.append(w.send("POST", f"/projects/{w.token}/leave", body=big))
    return out


@scenario
def reviews(w):
    """Review comments from the page, and the file that the CLI shares."""
    w.start()
    header = {"X-AgentCAD-Review-Token": w.token}
    post = lambda route, body, headers=header, **more: w.project("review/" + route, method="POST", body=body,
                                                                 headers=headers, **more)
    png = "data:image/png;base64," + base64.b64encode(b"\x89PNG....").decode()
    full = {"text": "  look here  ", "anchor": {"kind": "surface", "point_mm": [1, 2.5, 3], "normal": [0, 0, 1]},
            "target": {"model": "a", "part_id": "lid"}, "view": {"position": [1, 2, 3], "target": [0, 0, 0]},
            "screenshot": png, "source_version": 1, "source_label": "first", "source_path": "v1_first/output.glb"}
    out = []
    for headers in [{}, {"X-AgentCAD-Review-Token": "0" * 64}, {"X-AgentCAD-Feedback-Token": w.token}]:
        out.append(w.project("review/comments", headers=headers))
        out.append(post("comments", full, headers))
    out.append(w.project("review/comments", headers=header))
    out.append(post("comments", full))
    out.append(post("comments", {"text": "sent", "anchor": {"kind": "view"}, "send": True}))
    bad = [{"text": ""}, {"text": "t"}, {"text": "t", "anchor": {"kind": "x"}}, {"text": "t", "anchor": {"kind": []}},
           {"text": "t", "anchor": {"kind": "surface"}}, {"text": "t", "anchor": {"kind": "part"}},
           {"text": "t", "anchor": {"kind": "view", "screen": [1]}}, {"text": "t", "anchor": {"kind": "view"}, "target": 3},
           {"text": "t", "anchor": {"kind": "view"}, "target": {"model": "c"}}, {"text": "t", "anchor": {"kind": "view"}, "view": None},
           {"text": "t", "anchor": {"kind": "view"}, "source_revision": "r_1"}, {"text": "t", "anchor": {"kind": "view"}, "source_path": " "},
           {"text": "t", "anchor": {"kind": "view"}, "screenshot": "data:image/gif;base64,AA=="},
           {"text": "t", "anchor": {"kind": "view"}, "screenshot": "data:image/png;base64,@@@@"},
           {"text": "t", "anchor": {"kind": "view"}, "screenshot": 5},
           {"text": "x" * 20001, "anchor": {"kind": "view"}}]
    out += [post("comments", body) for body in bad]
    out.append(post("comments", []))
    out.append(post("comments", b"{"))
    out.append(post("comments", b"{}", length="0"))
    out.append(post("comments", b"{}", length="2000001"))
    out.append(post("comments/C1/update", {"text": "changed", "anchor": {"kind": "view"}}))
    out.append(post("comments/C1/reply", {"message": "too early"}))
    out.append(post("comments/C1/resolve", {}))
    out.append(post("submit", {"comment_ids": "C1"}))
    out.append(post("submit", {"comment_ids": ["C9"]}))
    out.append(post("submit", {}))
    out.append(post("comments/C1/update", {"text": "late", "anchor": {"kind": "view"}}))
    out.append(post("comments/C1/delete", {}))
    out.append(post("comments/C1/reply", {"message": " yes "}))
    out.append(post("comments/C1/reply", {}))
    out.append(post("comments/C1/resolve", {"message": "done"}))
    out.append(post("comments/C1/resolve", {"message": 4}))
    out.append(post("comments/C1/reply", {"message": "closed"}))
    out.append(post("comments/C1/reopen", {}))
    out.append(post("comments/C3/resolve", {}))
    out.append(post("comments/C1/address", {}))
    out.append(post("comments/x/reply", {}))
    out.append(post("comments", {"text": "drop", "anchor": {"kind": "view"}, "screenshot": png}))
    out.append(post("comments/C3/delete", {}))
    saved = w.root / ".agentcad" / "reviews"
    out.append(json.loads((saved / "comments.json").read_text()))
    out.append(sorted(p.name for p in (saved / "screenshots").iterdir()))
    out.append([oct((saved / "comments.json").stat().st_mode & 0o777)])
    out.append(w.cli("review", "list", program="python"))
    (saved / "comments.json").write_text("{")
    out.append(w.project("review/comments", headers=header))
    status, _, body = post("comments", full)
    out.append([status, body["message"].split(":")[0]])
    return out


@scenario
def feedback(w):
    """Sharing is a human's choice for one recipient; a diagnostic is sent once, as reviewed."""
    w.start()
    Sink.received.clear()
    header = {"X-AgentCAD-Feedback-Token": w.token}
    recipient = f"http://127.0.0.1:{w.sink_port}/feedback"
    post = lambda route, body, headers=header, **more: w.project("feedback/" + route, method="POST", body=body,
                                                                 headers=headers, **more)
    ok = {"human_authorized": True, "recipient": recipient}
    out = [w.project("feedback/policy", headers=header)]
    for headers in [{}, {"X-AgentCAD-Feedback-Token": "0" * 64}]:
        out.append(w.project("feedback/policy", headers=headers))
        out.append(post("policy", {**ok, "enabled": True}, headers))
        out.append(post("diagnostics", {**ok, "payload": {"a": 1}}, headers))
    for body in [{}, {"human_authorized": 1}, {"human_authorized": True}, {**ok, "recipient": "other"}, {**ok, "enabled": 1}, []]:
        out.append(post("policy", body))
    out.append(post("policy", b"{}", length="0"))
    out.append(post("policy", b"{}", length="2000001"))
    out.append(post("policy", {**ok, "enabled": True}))
    out.append(json.loads((w.root / ".agentcad" / "feedback-sharing.json").read_text()))
    out.append(w.project("feedback/policy", headers=header))
    out.append(post("policy", {**ok, "enabled": False}))
    for payload in [None, {}, [1]]:
        out.append(post("diagnostics", {**ok, "payload": payload}))
    for payload in [{"note": "n \u00e9", "n": 1.5}, {"fail": True}]:
        status, _, body = post("diagnostics", {**ok, "payload": payload})
        uploaded = body.pop("upload_file")
        body.pop("bundle_file")
        out.append([status, body, json.loads(Path(uploaded).read_text())])
    out.append(Sink.received[:])
    return out


@scenario
def commands(w):
    """`viewer` against a running service of the same program."""
    w.start()

    def run(*argv):
        # A claim on a new tab lasts five seconds, so how fast a program is would decide whether the next one opens.
        answer = w.cli(*argv)
        try:
            w.send("POST", "/release", body={"project": w.token}, auth=SECRET)
        except OSError:
            pass  # stopped
        return answer

    out = [run("viewer", "status"), w.cli("viewer", "open"), w.cli("viewer", "open")]  # the second finds the claim
    w.send("POST", "/release", body={"project": w.token}, auth=SECRET)
    out.append(run("viewer", "configure", "--mode", "parts", "--camera", "top", "--label", "l", "--entity-id", "e1"))
    out.append(run("viewer", "status"))
    out.append(run("viewer", "configure", "--reset-config", "--no-open"))
    out.append(run("viewer", "open", "--section", "x=1"))
    out.append(w.opened.read_text() if w.opened.exists() else "")
    out.append(json.loads((w.state / f"project-{w.token}.json").read_text()))
    out.append(run("viewer", "stop"))
    out.append(run("viewer", "stop"))
    out.append(run("viewer", "status"))
    return out


@scenario
def start_on_demand(w):
    """A command starts the service itself, keeps the saved port, and a tab that is open is not opened twice."""
    out = [w.cli("view", "v1_first/output.glb")]
    out.append(w.cli("viewer", "status"))
    out.append(w.opened.read_text() if w.opened.exists() else "")
    out.append(sorted(p.name for p in w.state.iterdir()))
    out.append([oct((w.state / name).stat().st_mode & 0o777) for name in
                ["config.json", "clients.json" if (w.state / "clients.json").exists() else "config.json"]])
    out.append(w.cli("viewer", "stop"))
    w.opened.unlink(missing_ok=True)
    out.append(w.cli("parts", "view", "1"))  # no parts: refused without a service
    out.append(w.cli("viewer", "open", "--build-dir", str(w.root)))
    out.append(w.cli("viewer", "stop", "--build-dir", str(w.root)))
    return out


@scenario
def first_secret(w):
    """With no saved configuration, the state folder and the secret are private."""
    shutil.rmtree(w.state)
    out = [w.cli("view", "v1_first/output.glb", "--no-open")[0]]
    config = json.loads((w.state / "config.json").read_text())
    out.append([len(config["secret"]), config["port"] > 0, oct(w.state.stat().st_mode & 0o777),
                oct((w.state / "config.json").stat().st_mode & 0o777)])
    w.cli("viewer", "stop")
    return out


@scenario
def other_recipient(w):
    """A service with another feedback recipient is neither reused nor stopped."""
    w.start()
    other = {"AGENTCAD_FEEDBACK_URL": "http://127.0.0.1:9/other"}
    return [w.cli("viewer", "open", extra=other), w.cli("viewer", "status", extra=other)]


@scenario
def port_taken(w):
    """A program that holds the saved port without being the service is reported, and the port is kept."""
    with socket.socket() as holder:
        holder.bind(("127.0.0.1", w.port))
        holder.listen()
        out = [w.cli("viewer", "open")]
    out.append(json.loads((w.state / "config.json").read_text())["port"] == w.port)
    return out


@scenario
def loopback_only(w):
    """The service listens on 127.0.0.1 and nowhere else."""
    process = w.start()
    listed = subprocess.run(["lsof", "-nP", "-a", "-p", str(process.pid), "-iTCP", "-sTCP:LISTEN", "-Fn"],
                            capture_output=True, text=True).stdout
    return [line for line in listed.splitlines() if line.startswith("n")]


@scenario
def slow_clients(w):
    """A client that stops sending is dropped after five seconds."""
    w.start()
    out = []
    head = f"POST /projects/{w.token}/leave HTTP/1.1\r\nHost: 127.0.0.1:{w.port}\r\n"
    for data in [b"GET /health HTTP/1.1\r\n", (head + "Content-Length: 50\r\n\r\n{").encode()]:
        started = time.monotonic()
        answer = w.raw(data, wait=12)
        out.append([answer.decode(), 4 < time.monotonic() - started < 8])
    out.append(w.send("GET", "/health", auth=SECRET)[0])
    return out


@scenario
def one_service(w):
    """A second service waits for the first one's lock, then gives up without taking over the port."""
    w.start()
    words = [sys.executable, "-m", "agentcad.viewer_service"] if w.program == "python" else [NATIVE, "__viewer-service"]
    done = subprocess.run(words, cwd=w.state, env=w.env, capture_output=True, text=True, timeout=30)
    return [done.returncode != 0, "Viewer service is busy; retry shortly." in done.stderr, w.send("GET", "/health", auth=SECRET)[0]]


@scenario
def stale_tabs(w):
    """A tab counts for 90 seconds, and one from the future counts for nothing."""
    now = time.time()
    (w.state / "clients.json").write_text(json.dumps({w.token: {"old": now - 100, "future": now + 1000}}))
    w.start()
    out = [w.send("POST", "/open", body={"project": w.token}, auth=SECRET)]
    out.append(w.project("state?client=new"))
    out.append(sorted(json.loads((w.state / "clients.json").read_text())[w.token]))
    return out


@scenario
def gone_project(w):
    """A project whose folder moved or whose record is gone loses its tabs and its claim, and the others keep theirs."""
    other = "1" * 64
    (w.state / "clients.json").write_text(json.dumps({other: {"tab": time.time()}}))
    w.start()
    clients = lambda: {k: sorted(v) for k, v in json.loads((w.state / "clients.json").read_text()).items()}
    opened = lambda: w.send("POST", "/open", body={"project": w.token}, auth=SECRET)
    record, moved = w.state / f"project-{w.token}.json", w.base / "moved"
    out = []
    for lose, restore in [(lambda: w.root.rename(moved), lambda: moved.rename(w.root)), (record.unlink, w.save_record)]:
        out += [w.project("state?client=tab"), clients(), opened()]  # reused: the tab is open
        lose()
        out += [w.project("state?client=tab"), clients(), w.project("state?client=tab")]
        restore()
        out += [opened(), opened()]  # a new tab, which is then claimed
        lose()
        out.append(w.project(""))
        restore()
        out.append(opened())  # the claim went too
        w.send("POST", "/release", body={"project": w.token}, auth=SECRET)
    return out


@scenario
def screenshot_limit(w):
    """A screenshot holds at most 1,000,000 bytes."""
    w.start()
    out = []
    for size in [1_000_000, 1_000_001]:
        image = "data:image/jpeg;base64," + base64.b64encode(b"x" * size).decode()
        status, _, body = w.project("review/comments", method="POST", headers={"X-AgentCAD-Review-Token": w.token},
                                    body={"text": "t", "anchor": {"kind": "view"}, "screenshot": image})
        out.append([status, body.get("message"), body.get("comment", {}).get("screenshot")])
    return out


class Old(http.server.BaseHTTPRequestHandler):
    protocol, stopped = 3, False

    def do_GET(self):
        self.answer({"protocol": Old.protocol, "instance": "0" * 32})

    def do_POST(self):
        Old.stopped = True
        self.answer({"status": "stopping"})
        threading.Thread(target=self.server.shutdown).start()
        threading.Thread(target=self.server.server_close).start()

    def answer(self, value):
        data = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


@scenario
def older_and_newer(w):
    """An older service is stopped through /stop and replaced; a newer one is left alone."""
    out = []
    for protocol in [99, 3]:
        Old.protocol, Old.stopped = protocol, False
        server = http.server.HTTPServer(("127.0.0.1", w.port), Old)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        thread.start()
        out.append(w.cli("viewer", "status"))
        out.append(w.cli("viewer", "open"))
        out.append(Old.stopped)
        if not Old.stopped:
            server.shutdown()
            server.server_close()
    out.append(w.cli("viewer", "stop"))
    return out


def shared(base, sink_port):
    """Each program's commands against the other's service, on one set of state files."""
    failures = []
    for service, client in [("python", "native"), ("native", "python")]:
        w = World(base / "shared", service, sink_port)
        try:
            w.start()
            got = [w.cli("viewer", "status", program=client), w.cli("viewer", "open", program=client),
                   w.cli("view", "v1_first/output.glb", "--no-open", program=client),
                   w.cli("viewer", "configure", "--mode", "parts", program=client),
                   w.cli("viewer", "status", program=service)]
            instance = lambda answer: answer[1].get("instance")
            if any(code for code, _ in got) or instance(got[0]) != instance(got[-1]) or not instance(got[0]):
                failures.append(f"{client} client, {service} service: {got}")
            url = got[2][1]["project_viewer"]["direct_url"]
            status, _, text = w.send("GET", url.split(str(w.port))[1])
            if status != 200 or not text:
                failures.append(f"{service} service does not serve {client}'s page: {status}")
            stopped = w.cli("viewer", "stop", program=client)
            if stopped != [0, {**stopped[1], "running": False}] or w.processes[0].wait(timeout=5) != 0:
                failures.append(f"{client} cannot stop {service}'s service: {stopped}")
        finally:
            w.stop()
    return failures


def main():
    only = sys.argv[sys.argv.index("-k") + 1] if "-k" in sys.argv else ""
    sink = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Sink)
    threading.Thread(target=sink.serve_forever, daemon=True).start()
    bad = 0
    with tempfile.TemporaryDirectory(prefix="acad-viewer-") as temp:
        base = Path(temp).resolve()
        for function in SCENARIOS:
            if only not in function.__name__:
                continue
            World.saved_port = free_port()
            records = {}
            for program in ("python", "native"):
                world = World(base / "world", program, sink.server_port)
                try:
                    records[program] = scrub(function(world), world)
                finally:
                    world.stop()
            same = records["python"] == records["native"]
            bad += not same
            entries = records["python"]
            print(f"{'ok   ' if same else 'FAIL '} {function.__name__} ({len(entries)} answers)")
            if not same:
                got = records["native"]
                shown = 0
                for index, (want, have) in enumerate(zip(entries, got)):
                    if want != have and shown < 6:
                        shown += 1
                        print(f"        [{index}] native {json.dumps(have)[:600]}\n        [{index}] python {json.dumps(want)[:600]}")
        if only in "shared":
            World.saved_port = free_port()
            failures = shared(base, sink.server_port)
            bad += bool(failures)
            print(f"{'FAIL ' if failures else 'ok   '} shared")
            for failure in failures:
                print("       ", failure[:1500])
    sink.shutdown()
    print(f"{bad} scenarios differ")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
