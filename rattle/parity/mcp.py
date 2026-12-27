"""Send the same requests to the Python MCP server and to the native one, and compare every message.

    python rattle/parity/mcp.py [-k TEXT] [--time]

    AGENTCAD_MCP   the native server (default: build/agentcad_mcp/agentcad_mcp)
    AGENTCAD_CLI   the native agentcad that it starts for local tools (default: its own choice)

Each group of requests goes to one server process, in a fresh copy of the same folder at the same path. A message
must be equal byte for byte once times, random names and ports are replaced. Cloud tools only reach the fake
service of fake_cloud.py, and every other service address points at a closed port.
"""
import argparse
import json
import os
import re
import selectors
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fake_cloud as fake  # noqa: E402
import projects  # noqa: E402

NATIVE = [os.environ.get("AGENTCAD_MCP", str(HERE.parent / "build" / "agentcad_mcp" / "agentcad_mcp"))]
PYTHON = [sys.executable, "-m", "agentcad.mcp"]
CATALOG = json.loads((HERE.parent / "src" / "mcp" / "server.json").read_text())


def closed_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return "http://127.0.0.1:%d" % s.getsockname()[1]


CLOSED = closed_port()


def request(method, params=None, number=2):
    message = {"jsonrpc": "2.0", "id": number, "method": method}
    if params is not None:
        message["params"] = params
    return message


def call(name, arguments, number=2):
    return request("tools/call", {"name": name, "arguments": arguments}, number)


def initialize(version="2025-06-18", capabilities=None):
    return request("initialize", {"protocolVersion": version, "capabilities": capabilities or {},
                                  "clientInfo": {"name": "parity", "version": "1"}}, 1)


UI = {"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}}
P, J = fake.PRJ, fake.JOB


def protocol():
    yield "before-initialize", [request("tools/list"), request("ping"), call("context", {"cwd": "."}), request("nope"),
                                request("resources/list"), initialize(), request("tools/list")], False
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25", "1999-01-01", 3]:
        yield f"initialize-{version}", [initialize(version)], False
    bad = [{}, {"protocolVersion": "2025-06-18"}, {"protocolVersion": "x", "capabilities": {}},
           {"protocolVersion": "x", "capabilities": [], "clientInfo": {"name": "a", "version": "1"}},
           {"protocolVersion": "x", "capabilities": {}, "clientInfo": {"name": "a"}}]
    yield "initialize-bad", [request("initialize", p, 1) for p in bad] + [request("initialize", None, 1), request("tools/list")], False
    lists = ["tools/list", "resources/list", "resources/templates/list", "prompts/list", "ping"]
    others = ["nope", "nope/x", "tools/nope", "logging/setLevel", "completion/complete", "resources/subscribe", "tasks/list", "tasks/get"]
    yield "methods", [request(m) for m in lists] + [request(m, {}) for m in lists + others] + [
        request("tools/list", {"cursor": "x"}), request("tools/list", {"cursor": 1}), request("logging/setLevel", {"level": "info"}),
        request("logging/setLevel", {"level": "loud"}), request("resources/subscribe", {"uri": "ui://x/y"}),
        request("tasks/get", {"taskId": "1"})], True
    uri = CATALOG["viewer"]["uri"]
    yield "resources", [request("resources/read", p) for p in [{"uri": uri}, {"uri": "ui://agentcad/nope"}, {"uri": "file:///etc/passwd"},
                                                             {"uri": "nonsense"}, {"uri": 3}, {}]], True
    yield "prompts", [request("prompts/get", p) for p in [{"name": "x"}, {}, {"name": 1}]], True
    yield "call-shape", [request("tools/call", p) for p in [{}, {"name": 1}, {"name": "context", "arguments": []}, {"name": "context"},
                                                           {"name": "nope"}, {"name": "nope", "arguments": {"experimental_changes": 1}}]], True
    lines = ["garbage", "", "[]", "1", "null", "{}", '{"id":1}', '{"jsonrpc":"1.0","id":1,"method":"ping"}', '{"jsonrpc":"2.0"}',
             '{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}', '{"jsonrpc":"2.0","id":1.5,"method":"ping"}',
             '{"jsonrpc":"2.0","id":null,"method":"ping"}', '{"jsonrpc":"2.0","method":"ping"}', '{"jsonrpc":"2.0","method":"notifications/initialized"}',
             '{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}', '{"jsonrpc":"2.0","method":"x/y"}',
             '{"jsonrpc":"2.0","id":7,"result":{}}', '{"jsonrpc":"2.0","id":7,"error":{"code":1,"message":"x"}}', '{"jsonrpc":"2.0","id":"text-id","method":"ping"}',
             '{"jsonrpc":"2.0","id":8,"method":"ping","extra":1}', '{"jsonrpc":"2.0","id":-1,"method":"ping"}']
    yield "malformed", lines, True


# One argument of each JSON type, and texts that pydantic converts.
ODD = {"text": "x", "five": 5, "half": 2.5, "three": 3.0, "yes": "yes", "number-text": " 12 ", "null": None, "true": True,
       "list": [1, "a", None], "object": {"k": "é" * 60}, "json-list": "[1]", "json-null": "null", "long": "y" * 200}


def fuzz():
    """Every parameter of every tool gets the same odd value. Tools that could then do real work are skipped."""
    for name, rows in CATALOG["args"].items():
        messages = [call(name, {})]
        for label, value in ODD.items():
            arguments = {row[0]: value for row in rows}
            # A value that every parameter accepts would run the tool; those are the good calls below.
            strict = {"str": {"text", "yes", "number-text", "json-list", "json-null", "long"}}
            if rows and all(label in strict.get(row[1], set()) for row in rows):
                continue
            if name.startswith("cloud_") or label in {"list", "object", "half", "null"} or any(row[1] in {"bool", "dict", "literal", "literals"} for row in rows):
                if name == "feedback":
                    arguments["send"] = arguments["diagnostics"] = "not a boolean"
                messages.append(call(name, arguments))
        messages.append(call(name, {"unknown_argument": 1}))
        yield f"fuzz-{name}", messages, True


def good():
    """Calls that do the work, in a project with two versions."""
    step = "v1_first/output.step"
    here = "."
    local = [
        ("context", {}), ("docs", {}), ("docs", {"section": "quickstart"}), ("docs", {"section": "nope"}), ("docs", {"runtime": "cadquery"}),
        ("diff", {"ref1": "1", "ref2": "2"}), ("diff", {"ref1": "1", "ref2": "9"}),
        ("measure", {"file": step}), ("measure", {"file": step, "features": True, "limit": 2}), ("measure", {"file": "no.step"}),
        ("measure", {"file": step, "cylinders_only": "yes", "diameter": "6", "tolerance": 0.1, "axis": "+z", "no_limit": 0}),
        ("export", {"step_file": step, "formats": "stl"}), ("export", {"step_file": step, "formats": "nope"}),
        ("recover", {"version_dir": "v1_first"}),
        ("run", {"script": "plate.py", "dry_run": True}), ("run", {"script": "plate.py", "output": "third", "params": "width=50", "view": False, "preview": False, "diff": False}),
        ("run", {"script": "plate.py"}), ("run", {"script": "plate.py", "output": "keyed", "idempotency_key": "k1", "view": False, "preview": False}),
        ("run_status", {"idempotency_key": "k1"}), ("run_status", {"idempotency_key": "none"}),
        ("check_spec", {"file": step, "spec_file": "spec.json"}), ("check_spec", {"file": step}),
        ("changes_list", {}), ("changes_list", {"experimental_changes": True, "limit": 3}),
        ("changes_show", {"revision": "working", "experimental_changes": True}), ("changes_compare", {"baseline": "accepted", "revision": "working", "experimental_changes": True}),
        ("changes_restore", {"idempotency_key": "k2", "revision": "accepted", "label": "again"}),
        ("changes_repair", {"idempotency_key": "k3", "status": True, "experimental_changes": True}),
        ("promote", {"idempotency_key": "k4", "status": True, "experimental_changes": True}), ("promote", {"idempotency_key": "k5"}),
        ("review_list", {}), ("review_comment", {"message": "look", "part_id": "nope"}), ("review_comment", {"message": "look", "part_id": "solid", "point_mm": [1, 2.5, 3]}),
        ("review_comment", {"message": "m", "part_id": "p", "point_mm": [1, 2]}), ("review_show", {"comment_id": "c1"}),
        ("review_reply", {"comment_id": "c1", "message": "m"}), ("review_mark_addressed", {"comment_id": "c1", "version": "2"}),
        ("review_resolve", {"comment_id": "c1"}), ("review_reopen", {"comment_id": "c1"}),
        ("feedback", {}), ("feedback", {"message": "a note", "local_only": True}), ("feedback", {"report": "long report", "local_only": True}),
        ("feedback", {"reviewed_payload": {"a": 1}, "message": "both"}),
        ("viewer", {"action": "status"}), ("viewer", {"action": "stop"}), ("view", {"file": "no.glb", "open_browser": False}),
        ("inspect", {"file": step}), ("inspect", {"file": step, "summary": True, "limit": 3}), ("inspect", {"file": "no.step"}),
        ("inspect", {"file": step, "delivery_dir": "/tmp"}),
    ]
    yield "local", [call(n, {"cwd": here, **a}) for n, a in local], True
    pictures = [
        ("render", {"step_file": step, "view": "iso"}), ("render", {"step_file": step, "view": "nope"}),
        ("inspect", {"file": step, "image": True}), ("inspect", {"file": step, "report": True, "max_images": 2}),
        ("inspect", {"file": step, "report": True, "report_images": False}),
        ("import_cad", {"file": step, "label": "imported", "view": False, "report": False}),
        ("import_cad", {"file": step, "label": "imported2", "view": False, "max_images": 1}),
        ("deliver_image", {"file": "v1_first/preview.png", "sha256": "0" * 64, "delivery_dir": "/nonexistent"}),
    ]
    yield "pictures", [call(n, {"cwd": here, **a}) for n, a in pictures], True
    yield "viewer-ui", [call(n, {"cwd": here, **a}) for n, a in [pictures[0], pictures[2], pictures[1]]], "ui"
    places = [("context", {"cwd": "/nonexistent"}), ("context", {"cwd": "plate.py"}), ("context", {"cwd": ""}), ("context", {"cwd": "below"}),
              ("context", {"cwd": here, "build_dir": "elsewhere"}), ("docs", {"cwd": None}), ("review_list", {"cwd": here, "build_dir": "below"})]
    yield "folders", [call(n, a) for n, a in places], True


def cloud():
    key = "retry-key-0001"
    calls = [
        ("cloud_create_project", {"name": "n"}), ("cloud_projects", {}), ("cloud_project", {"project": P}), ("cloud_project", {"project": "x"}),
        ("cloud_billing_prices", {}), ("cloud_billing", {}), ("cloud_billing_statement", {}), ("cloud_billing_statement", {"limit": 500}),
        ("cloud_billing_top_up", {"amount_usd": "25", "idempotency_key": "k" * 16, "accepted_credit_terms_version": "t"}),
        ("cloud_billing_top_up_status", {"top_up_id": fake.TUP, "test_mode": True}), ("cloud_retention", {}),
        ("cloud_retention_preview", {"delete_after_seconds": None}), ("cloud_retention_preview", {"delete_after_seconds": 3600.0}),
        ("cloud_retention_set", {"delete_after_seconds": 86400, "expected_revision": 2, "confirmation": "c" * 64}),
        ("cloud_activity", {}), ("cloud_run", {"project": P, "script": "plate.py", "label": "a", "idempotency_key": key}),
        ("cloud_run", {"project": P, "script": "no.py", "label": "a", "cwd": "below"}),
        ("cloud_import", {"project": P, "file": "v1_first/output.step", "idempotency_key": key}),
        ("cloud_measure", {"project": P, "version": 1}), ("cloud_inspect", {"project": P, "version": 1, "idempotency_key": key}),
        ("cloud_check_spec", {"project": P, "version": 1, "spec_file": "spec.json", "idempotency_key": key}),
        ("cloud_render", {"project": P, "version": 1, "idempotency_key": key}), ("cloud_diff", {"project": P, "from_version": 1, "to_version": 2, "idempotency_key": key}),
        ("cloud_export", {"project": P, "version": 1, "formats": ["stl"], "idempotency_key": key}), ("cloud_job", {"project": P, "job": J}),
        ("cloud_download", {"project": P, "destination": "got.step", "job": J}), ("cloud_download", {"project": P, "destination": "got.step", "job": J}),
        ("cloud_stage", {"project": P, "script": "plate.py", "label": "a", "idempotency_key": key, "experimental_changes": True}),
        ("cloud_change", {"project": P, "revision": fake.REV, "experimental_changes": True}),
        ("cloud_change_download", {"project": P, "revision": fake.REV, "destination": "saved.step", "experimental_changes": True}),
    ]
    yield "cloud", [call(n, a) for n, a in calls], True
    yield "cloud-unconfigured", [call("cloud_projects", {}), call("cloud_job", {"project": P, "job": J})], "unconfigured"
    yield "cloud-errors", [call("cloud_projects", {}), call("cloud_create_project", {"name": "x"})], "http422"


def concurrent():
    """Requests that arrive while a slow cloud call runs. The expected order is the order of the answers."""
    slow = call("cloud_projects", {}, 10)
    yield "beside-cloud", [slow, request("ping", None, 11), call("cloud_project", {"project": "x"}, 12), request("tools/list", None, 13)], [11, 12, 13, 10]
    cancel = {"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 10}}
    yield "cancel-cloud", [slow, cancel, request("ping", None, 11)], [10, 11]
    # A local tool holds the loop, so a ping waits for it.
    yield "behind-local", [call("measure", {"file": "v1_first/output.step", "cwd": "."}, 20), request("ping", None, 21)], [20, 21]


VOLATILE = [
    (r'(\\*"(?:[a-z_]+_ms|elapsed_s|elapsed_seconds)\\*":\s*)[0-9.eE+-]+', r"\1 0"),
    (r'(\\*"declaration_id\\*":\s*\\*")[0-9a-f]{32}', r"\1<random>"),
    (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(\+00:00|Z)?", "<time>"),
    (r"\d{8}T\d{6}Z-[0-9a-f]{32}", "<feedback bundle>"),
    (r"127\.0\.0\.1:\d+", "127.0.0.1:<port>"),
    (r"(?<![0-9a-z])(r|job|rev)_[0-9a-f]{32}", r"\1_<random>"),
]


def normal(line, folder):
    # `context` builds its review counts from a set, so their order changes from one Python process to the next.
    line = re.sub(r'((\\+)"counts\\+": \{)((?:\\n\s*\\+"[a-z]+\\+": \d+,?)+)', lambda m: m[1] + ",".join(sorted(x.rstrip(",") for x in re.findall(r'\\n[^,]+,?', m[3]))), line)
    for pattern, replacement in VOLATILE:
        line = re.sub(pattern, replacement, line)
    return line.replace(str(folder), "<folder>")


# Two runs of the Python server draw different PNG bytes, so anything that hashes or contains them differs too.
PICTURES = [
    (r'("data":\s*")[A-Za-z0-9+/=]{1000,}', r"\1<image>"),
    (r"(?<![0-9a-f])[0-9a-f]{64}(?![0-9a-f])", "<sha256>"),
    (r"_[0-9a-f]{16}\.(png|json)", r"_<hash>.\1"),
    (r'(\\*"(?:total_bytes|size_bytes|bytes)\\*":\s*)\d+', r"\1 0"),
]


def drawn(line):
    for pattern, replacement in PICTURES:
        line = re.sub(pattern, replacement, line)
    return line


class Server:
    def __init__(self, program, folder, env):
        self.process = subprocess.Popen(program, cwd=folder, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.buffer = b""
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.process.stdout, selectors.EVENT_READ)

    def send(self, message):
        text = message if isinstance(message, str) else json.dumps(message)
        self.process.stdin.write(text.encode() + b"\n")
        self.process.stdin.flush()

    def line(self, timeout=180):
        deadline = time.monotonic() + timeout
        while b"\n" not in self.buffer:
            if not self.selector.select(max(0, deadline - time.monotonic())):
                return "<no answer>"
            data = os.read(self.process.stdout.fileno(), 1 << 20)
            if not data:
                return "<closed>"
            self.buffer += data
        line, self.buffer = self.buffer.split(b"\n", 1)
        return line.decode()

    def until(self, number):
        """Every line up to the response to `number`."""
        lines = []
        while True:
            lines.append(self.line())
            if lines[-1].startswith("<") or json.loads(lines[-1]).get("id") == number:
                return lines

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(30)
        except subprocess.TimeoutExpired:
            self.process.kill()
        self.selector.close()


def converse(program, messages, mode, folder, env):
    server = Server(program, folder, env)
    answers, times = [], []
    try:
        if isinstance(mode, list):
            server.send(initialize())
            server.line()
            for message in messages:
                server.send(message)
                time.sleep(0.05)
            answers.append([server.line() for _ in mode])
            times.append(0)
        else:
            if mode:
                server.send(initialize(capabilities=UI if mode == "ui" else None))
                answers.append([server.line()])
                times.append(0)
            for number, message in enumerate(messages):
                start = time.perf_counter()
                if isinstance(message, dict):
                    server.send(message)
                    answers.append(server.until(message.get("id")))
                else:
                    # No answer may come, so a ping marks the end.
                    server.send(message)
                    server.send(request("ping", None, 1000000 + number))
                    answers.append(sorted(server.until(1000000 + number)))
                times.append(time.perf_counter() - start)
    finally:
        server.close()
    return answers, times


def prepare(folder):
    values = projects.built(folder)
    (folder / "spec.json").write_text(json.dumps({"features": [{"name": "holes", "type": "cylinder", "diameter_mm": 6, "count": 4}]}))
    return values


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("-k", default="")
    parser.add_argument("--time", action="store_true")
    options = parser.parse_args()
    good_count = bad = 0
    service = fake.serve("ok")
    slow = fake.serve("slow")
    failing = fake.serve("http422")
    url = lambda s: "http://127.0.0.1:%d" % s.server_port
    with tempfile.TemporaryDirectory(prefix="acad-mcp-") as temp:
        temp = Path(temp).resolve()
        folder, master, home = temp / "project", temp / "master", temp / "home"
        home.mkdir()
        folder.mkdir()
        prepare(folder)
        folder.rename(master)
        base = {k: v for k, v in os.environ.items() if not k.startswith("AGENTCAD_") and not k.lower().endswith("_proxy")}
        base.update(HOME=str(home), AGENTCAD_PYTHON=sys.executable, AGENTCAD_NO_BROWSER="1", BROWSER="true", PYTHONPATH=str(HERE.parent.parent / "src"),
                    AGENTCAD_FEEDBACK_URL=CLOSED, AGENTCAD_DOCS_URL=CLOSED, AGENTCAD_ACCOUNT_URL=CLOSED)
        # The native server's scripts run in a daemon, which gets a socket of its own here.
        base.update(AGENTCAD_SOCKET_PATH=str(temp / "d.sock"), AGENTCAD_PID_PATH=str(temp / "d.pid"))
        if os.environ.get("AGENTCAD_CLI"):
            base["AGENTCAD_CLI"] = os.environ["AGENTCAD_CLI"]
        keys = {"AGENTCAD_KEY_ID": fake.KEY_ID, "AGENTCAD_KEY_SECRET": fake.KEY_SECRET}
        for source in (protocol, fuzz, good, cloud, concurrent):
            for name, messages, mode in source():
                if options.k not in name:
                    continue
                env = {**base, **keys, "AGENTCAD_API_URL": url(slow if source is concurrent else failing if mode == "http422" else service)}
                if mode == "unconfigured":
                    env = base
                results = []
                for program in (PYTHON, NATIVE):
                    shutil.rmtree(folder, ignore_errors=True)
                    shutil.rmtree(home)
                    home.mkdir()
                    shutil.copytree(master, folder, symlinks=True)
                    results.append(converse(program, messages, mode, folder, env))
                    # Stop a viewer that the calls may have started.
                    subprocess.run([*PYTHON[:1], "-m", "agentcad", "viewer", "stop"], cwd=folder, env=env, capture_output=True, timeout=60)
                (want, slow_times), (got, fast_times) = results
                want = [[normal(x, folder) for x in step] for step in want]
                got = [[normal(x, folder) for x in step] for step in got]
                if name in ("pictures", "viewer-ui"):
                    want = [[drawn(x) for x in step] for step in want]
                    got = [[drawn(x) for x in step] for step in got]
                wrong = [i for i in range(len(want)) if i >= len(got) or want[i] != got[i]]
                good_count += len(want) - len(wrong)
                bad += len(wrong)
                times = f"  {sum(slow_times) * 1000:.0f} ms -> {sum(fast_times) * 1000:.0f} ms" if options.time else ""
                print(f"{'FAIL ' if wrong else 'ok   '} {name} ({len(want)} steps){times}", flush=True)
                offset = 1 if mode and not isinstance(mode, list) else 0
                for i in wrong[:4]:
                    sent = messages[i - offset] if i >= offset and not isinstance(mode, list) else "initialize"
                    a, b = "\n".join(want[i]), "\n".join(got[i] if i < len(got) else [])
                    at = next((k for k in range(min(len(a), len(b))) if a[k] != b[k]), min(len(a), len(b)))
                    print(f"       sent {json.dumps(sent)[:160]}")
                    print(f"       python ({len(a)}) ...{a[max(0, at - 100):at + 200]!r}")
                    print(f"       native ({len(b)}) ...{b[max(0, at - 100):at + 200]!r}")
        subprocess.run([*PYTHON[:1], "-m", "agentcad", "daemon", "stop"], cwd=temp, env=base, capture_output=True, timeout=60)
    for server in (service, slow, failing):
        server.shutdown()
    print(f"{good_count} equal, {bad} not")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
