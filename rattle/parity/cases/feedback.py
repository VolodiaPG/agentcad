"""`feedback` and `subscribe`.

The names of the saved files hold a time and a random number, so their keys and the file list are not compared here.
Run this file to compare the saved files' contents:  python parity/cases/feedback.py
"""
import json
import sys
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
# Every upload goes to Python.
case("send", reports, "feedback", "x", "--send", defer=True)
case("send-report", reports, "feedback", "--file", "report.md", "--send", defer=True)
case("send-enabled", enabled, "feedback", "x", defer=True)
case("send-reviewed", reports, "feedback", "--send-diagnostics", "good.json", "--send", defer=True)
case("subscribe-send", empty, "subscribe", "a@b.co", defer=True)
CASES[-1]["env"] = {"AGENTCAD_SUBSCRIBE_URL": "http://127.0.0.1:9/x"}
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
            if item.get("ignore") != NAMES or item.get("python_fails"): continue
            master, work = temp / "master", temp / "project"
            for folder in (master, work):
                if folder.exists(): shutil.rmtree(folder)
            work.mkdir()
            item["setup"](work)
            work.rename(master)
            saved = []
            for program in (compare.PYTHON, [str(compare.NATIVE)]):
                run = dict(item, env={**item["env"], **({"AGENTCAD_NATIVE_ONLY": "1"} if program != compare.PYTHON else {})})
                compare.execute(program, run, master, work, {}, temp / "home")
                found = []
                for path in sorted(work.rglob("*.json")):
                    if "feedback" in path.parts or "feedback" in path.parent.name:
                        if not (master / path.relative_to(work)).exists():
                            text = path.read_text()
                            value = json.loads(text)
                            for entry in value["session_log"]: entry.pop("timestamp")
                            for entry in value["session_log"]:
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
