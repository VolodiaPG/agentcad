"""`feedback` and `subscribe`.

The names of the saved files hold a time and a random number, so their keys and the file list are not compared here.
Run this file to compare the saved files' contents:  python parity/cases/feedback.py
"""
import atexit
import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from projects import agentcad, broken, built, cadquery, configured, empty, fresh

NAMES = ["bundle_file", "upload_file", "next_actions", "files"]
REPORT = "## Summary\r\n<!-- a\n comment -->\n\n# heading\nThe fillet é failed on edge 3.\n" + "x" * 300 + "\n"


def reports(folder):
    built(folder)
    (folder / "report.md").write_bytes(REPORT.encode())
    (folder / "blank.md").write_text("  \n")
    (folder / "heads.md").write_text("# only\n## headings\n<!-- open")
    (folder / "bom.md").write_bytes(b"\xef\xbb\xbfwith a mark\n")
    (folder / "latin.md").write_bytes(b"abc\xff")
    (folder / "cut.md").write_bytes(b"ab\xe2\x82")
    (folder / "bad.md").write_bytes(b"\xe2\x82A")
    (folder / "taken.md").write_text("x")
    (folder / "dir").mkdir()
    (folder / "list.json").write_text("[1]")
    (folder / "none.json").write_text("{}")
    (folder / "good.json").write_text('{"summary": "x"}')
    (folder / "cut.json").write_text('{"summary": ')
    (folder / "bom.json").write_bytes(b"\xef\xbb\xbf{}")


def enabled(folder):
    """A human turned automatic sharing on."""
    reports(folder)
    (folder / ".agentcad" / "feedback-sharing.json").write_text(json.dumps({
        "policy_version": 1, "enabled": True, "recipient": "http://127.0.0.1:9/x", "scope": str(folder.resolve())}))


def damaged_log(folder):
    fresh(folder)
    with (folder / ".agentcad" / "session.jsonl").open("a") as log: log.write("{cut\n")


LOCAL = {"AGENTCAD_FEEDBACK_URL": "http://127.0.0.1:9/x"}
CASES = []


def case(name, setup, *argv, **more):
    CASES.append({"name": name, "setup": setup, "argv": list(argv), "env": LOCAL, **more})


for label, setup in (("empty", empty), ("fresh", fresh), ("cadquery", cadquery), ("configured", configured)):
    case(f"{label}-guide", setup, "feedback")
    case(f"{label}-template", setup, "feedback", "--template")
    case(f"{label}-template-file", setup, "feedback", "--template", "--output", "./t.md")
    case(f"{label}-message", setup, "feedback", "it broke: é", ignore=NAMES)
case("max-entries", reports, "feedback", "note", "--max-entries", "1", ignore=NAMES)
case("local-only", enabled, "feedback", "note", "--local-only", ignore=NAMES)
case("report", reports, "feedback", "--file", "report.md", ignore=NAMES)
case("report-headings", reports, "feedback", "--file", "heads.md", ignore=NAMES)
case("report-bom", reports, "feedback", "--file=bom.md", ignore=NAMES)
case("report-enabled", enabled, "feedback", "--file", "report.md", ignore=NAMES)
case("long-enabled", enabled, "feedback", "y" * 2001, ignore=NAMES)
case("diagnostics", reports, "feedback", "note", "--diagnostics", ignore=NAMES)
case("diagnostics-report", configured, "feedback", "--file", "plate.py", "--diagnostics", ignore=NAMES)
case("report-blank", reports, "feedback", "--file", "blank.md")
case("blank-message", reports, "feedback", "  ")
case("report-latin", reports, "feedback", "--file", "latin.md")
case("report-cut", reports, "feedback", "--file", "cut.md")
case("report-bad", reports, "feedback", "--file", "bad.md")
case("report-absent", reports, "feedback", "--file", "absent.md")
case("report-folder", reports, "feedback", "--file", "dir")
case("reviewed-absent", reports, "feedback", "--send-diagnostics", "absent.json", "--send")
case("template-taken", reports, "feedback", "--template", "--output", "taken.md")
case("template-folder", reports, "feedback", "--template", "--output", "dir/")
case("template-no-folder", reports, "feedback", "--template", "--output", "no//t.md")
case("local-and-send", reports, "feedback", "x", "--local-only", "--send")
case("diagnostics-send", reports, "feedback", "x", "--diagnostics", "--send")
case("reviewed-alone", reports, "feedback", "x", "--send-diagnostics", "good.json", "--send")
case("reviewed-no-send", reports, "feedback", "--send-diagnostics", "good.json")
for name in ("list", "none", "cut", "bom"):
    case(f"reviewed-{name}", reports, "feedback", "--send-diagnostics", f"{name}.json", "--send")
case("template-send", reports, "feedback", "--template", "--send")
case("nothing-diagnostics", empty, "feedback", "--diagnostics")
case("output-alone", reports, "feedback", "x", "--output", "a.md")
case("two-inputs", reports, "feedback", "x", "--file", "report.md")
case("broken-project", broken, "feedback", "x", ignore=NAMES)
case("damaged-log", damaged_log, "feedback", "x", ignore=NAMES, python_fails=True)  # Python stops on a damaged line of the log.


class Service(BaseHTTPRequestHandler):
    """A local stand-in for the services of agentcad.dev. The path says what it answers."""
    got = []

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.got.append({"path": self.path, "body": json.loads(body), "raw": body.decode(),
                         "headers": {k: self.headers[k] for k in ("Content-Type", "x-agentcad-key")}})
        status, answer = {
            "/ok": (200, {"discord": "ok", "neon_row_id": 7}), "/less": (200, {"other": [1, None]}), "/text": (200, "thanks"),
            "/large": (413, {"error": "too large"}), "/down": (503, {}), "/made": (201, {"neon_row_id": 1}),
        }[self.path]
        data = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_): pass


SERVICE = ThreadingHTTPServer(("127.0.0.1", 0), Service)
threading.Thread(target=SERVICE.serve_forever, daemon=True).start()
atexit.register(SERVICE.shutdown)
AT = "http://127.0.0.1:%d" % SERVICE.server_port


def shared(folder):
    """A human turned automatic sharing with the local service on."""
    reports(folder)
    (folder / ".agentcad" / "feedback-sharing.json").write_text(json.dumps({
        "policy_version": 1, "enabled": True, "recipient": AT + "/ok", "scope": str(folder.resolve())}))


def upload(name, setup, route, *argv, **more):
    """What the service got is part of the result."""
    case(name, setup, *argv, env={"AGENTCAD_FEEDBACK_URL": AT + route, "AGENTCAD_SUBSCRIBE_URL": AT + route}, sends=True, **more)


harness = sys.modules["__main__"]
if hasattr(harness, "execute") and not getattr(harness.execute, "sends", False):
    plain = harness.execute

    def execute(program, item, *rest):
        Service.got.clear()
        result, seconds, done = plain(program, item, *rest)
        if item.get("sends"): result["sent"] = list(Service.got)
        return result, seconds, done

    execute.sends = True
    harness.execute = execute

# Python adds the reason that the service gives to the status: `HTTP Error 413: Request Entity Too Large`.
WORDS = [*NAMES, "remote"]
upload("send", reports, "/ok", "feedback", "x é \U0001f600", "--send", ignore=NAMES)
upload("send-report", reports, "/ok", "feedback", "--file", "report.md", "--send", ignore=NAMES)
upload("send-long", reports, "/ok", "feedback", "y" * 2001, "--send", ignore=NAMES)
upload("send-configured", configured, "/less", "feedback", "x", "--send", ignore=NAMES)
upload("send-large", reports, "/large", "feedback", "x", "--send", ignore=WORDS)
upload("send-down", reports, "/down", "feedback", "x", "--send", ignore=WORDS)
upload("send-shared", shared, "/ok", "feedback", "x", ignore=NAMES)
upload("send-shared-local", shared, "/ok", "feedback", "x", "--local-only", ignore=NAMES)
upload("send-shared-report", shared, "/ok", "feedback", "--file", "report.md", ignore=NAMES)
upload("send-shared-long", shared, "/ok", "feedback", "y" * 2001, ignore=NAMES)
upload("send-shared-elsewhere", shared, "/less", "feedback", "x", ignore=NAMES)
upload("send-shared-preview", shared, "/ok", "feedback", "x", "--diagnostics", ignore=NAMES)
upload("send-reviewed", reports, "/ok", "feedback", "--send-diagnostics", "good.json", "--send", ignore=NAMES)
upload("send-reviewed-large", reports, "/large", "feedback", "--send-diagnostics", "good.json", "--send", ignore=WORDS)
# Python calls the upload a failure, because it looks for a key in the text or because it wants the status 200.
for name, route in (("send-text", "/text"), ("send-made", "/made")):
    upload(name, reports, route, "feedback", "x", "--send", native={"exit": 0, "status": "success", "submitted": True, "remote": "sent"})
# Nothing listens there. Python shows its own text for a refused connection.
case("send-nowhere", reports, "feedback", "x", "--send", ignore=WORDS)
case("send-nowhere-shared", enabled, "feedback", "x", ignore=WORDS)
upload("subscribe-send", empty, "/less", "subscribe", " A@b.co ")
upload("subscribe-text", empty, "/down", "subscribe", "a@b.co", ignore=["error"])
case("subscribe-nowhere", empty, "subscribe", "a@b.co", ignore=["error"], env={"AGENTCAD_SUBSCRIBE_URL": "http://127.0.0.1:9/x"})
for i, email in enumerate(["nope", "a@b", "a@@b.co", "a b@c.de", "@b.co", "a@.co", "a@b.", "  ", "it's \"x\"\n", "a@" + "b" * 260 + ".co", "é\t@x.y z"]):
    case(f"subscribe-bad-{i}", empty, "subscribe", email)


def files():
    """Both programs' saved bundles, without the times."""
    import shutil
    import tempfile
    import compare
    wrong = 0
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp).resolve()
        (temp / "home").mkdir()
        for item in CASES:
            if "bundle_file" not in item.get("ignore", ()) or item.get("python_fails"): continue
            master, work = temp / "master", temp / "project"
            for folder in (master, work):
                if folder.exists(): shutil.rmtree(folder)
            work.mkdir()
            item["setup"](work)
            work.rename(master)
            saved = []
            for program in (compare.PYTHON, [str(compare.NATIVE)]):
                compare.execute(program, item, master, work, {}, temp / "home")
                found = []
                for path in sorted(work.rglob("*.json")):
                    if "feedback" in path.parts or "feedback" in path.parent.name:
                        if not (master / path.relative_to(work)).exists():
                            text = path.read_text()
                            value = json.loads(text)
                            for entry in value.get("session_log", ()): entry.pop("timestamp")
                            for entry in value.get("session_log", ()):
                                for key in compare.IGNORED: entry["result"].pop(key, None)
                            found.append((len(path.name), text.endswith("}\n"), text.startswith('{\n  "summary": '), value))
                saved.append(found)
            differences = list(compare.differences(saved[0], saved[1], 1e-9, compare.IGNORED))
            bad = bool(differences) or not saved[0]
            wrong += bad
            print("FAIL " if bad else "ok   ", item["name"], differences[:5])
    sys.exit(bool(wrong))


if __name__ == "__main__":
    files()
