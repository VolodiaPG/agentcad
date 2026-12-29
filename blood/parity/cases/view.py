"""`view`, `viewer` and `parts view`.

These cases start a viewer service, in a state folder of their own that both programs share, so whichever runs first
starts it and the other one talks to it. It is stopped when the comparison ends.

View ids and config nonces are random in both programs, so they are replaced by fixed words before the comparison,
and so is the digest of a page that holds such an id (the page itself is compared). Nothing else is changed.
"""
import atexit
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

import projects

from projects import broken, empty, fresh, plain_stage_served, retained, shapes, viewer_damaged_parts, viewer_parts, viewer_parts_configured

STATE = tempfile.mkdtemp(prefix="acad-viewer-state-")
ENV = {"AGENTCAD_VIEWER_HOME": STATE, "BROWSER": "true"}
SOURCE = str(Path(__file__).resolve().parents[3] / "src")


def stop_configured():
    """Stops the services of configured build roots, so that each program starts its own."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    for port in projects.CONFIGURED_PORTS:
        request = urllib.request.Request(f"http://127.0.0.1:{port}/stop", data=b"{}",
                                         headers={"Authorization": f"Bearer {projects.CONFIGURED_SECRET}"})
        try:
            opener.open(request, timeout=2).read()
            for _ in range(100):
                with socket.create_connection(("127.0.0.1", port), timeout=1):
                    time.sleep(0.05)
        except OSError:
            pass


def stop():
    env = {**os.environ, "AGENTCAD_VIEWER_HOME": STATE, "PYTHONPATH": SOURCE}
    subprocess.run([sys.executable, "-m", "agentcad", "viewer", "stop"], cwd=STATE, env=env, capture_output=True)
    shutil.rmtree(STATE, ignore_errors=True)
    stop_configured()


atexit.register(stop)


def normalize(value):
    text = re.sub(r"\b(v|cfg)_[0-9a-f]{16}\b", r"\1_RANDOM", json.dumps(value))
    return json.loads(re.sub(r'"sha256": "[0-9a-f]{64}"', '"sha256": "DIGEST"', text))


harness = sys.modules["__main__"]
if not getattr(harness.execute, "normalizes", False):
    plain = harness.execute

    def execute(program, case, *rest):
        if case.get("normalize"):
            stop_configured()
        if case.get("record"):
            for path in Path(STATE).glob("project-*.json"):
                path.unlink()
        result, seconds, done = plain(program, case, *rest)
        if case.get("record"):
            result["records"] = [json.loads(p.read_text()) for p in Path(STATE).glob("project-*.json")]
        return (normalize(result) if case.get("normalize") else result), seconds, done

    execute.normalizes = True
    harness.execute = execute


def case(name, setup, *argv, **more):
    return {"name": name, "setup": setup, "argv": list(argv), "env": ENV, "normalize": True, **more}


X = "--experimental-changes"
UNKNOWN = "r_" + "0" * 32


def bare(folder):
    """Two models in a folder without a project."""
    with tempfile.TemporaryDirectory() as other:
        shapes(Path(other))
        shutil.copy(Path(other) / "loose.step", folder / "ball.step")
        shutil.copy(Path(other) / "parts" / "my plate.stp", folder / "plate.stp")


def retained_case(name, *argv, setup=retained, **more):
    """A case about retained changes. The project's viewer record starts empty and is compared too."""
    return case(name, setup, *argv, record=True, **more)


P = viewer_parts
CASES = [
    case("status-nothing", empty, "viewer", "status"),
    case("stop-nothing", empty, "viewer", "stop"),
    case("open-nothing", P, "viewer", "open"),
    case("configure-nothing", P, "viewer", "configure", "--mode", "parts"),
    case("configure-no-options", P, "viewer", "configure"),
    case("status-with-option", P, "viewer", "status", "--mode", "parts"),
    case("stop-with-reset", P, "viewer", "stop", "--reset-config"),
    case("reset-and-option", P, "viewer", "configure", "--reset-config", "--mode", "parts"),
    case("bad-json", P, "viewer", "configure", "--config-json", "{nope"),
    case("json-list", P, "viewer", "configure", "--config-json", "[1]"),
    case("unknown-key", P, "viewer", "configure", "--config-json", '{"zz": 1, "aa": 2}'),
    case("bad-mode", P, "viewer", "configure", "--config-json", '{"mode": "it\'s"}'),
    case("bad-schema", P, "viewer", "configure", "--config-json", '{"schema_version": 1.0}'),
    case("bad-camera", P, "viewer", "configure", "--config-json", '{"camera": {"preset": 3}}'),
    case("camera-both", P, "viewer", "configure", "--config-json", '{"camera": {"preset": "top", "target": [0,0,0]}}'),
    case("camera-half", P, "viewer", "configure", "--config-json", '{"camera": {"target": [0,0,0]}}'),
    case("bad-vector", P, "viewer", "configure", "--config-json", '{"camera": {"position": [0,0,true], "target": [0,0,0]}}'),
    case("bad-section", P, "viewer", "configure", "--section", "w=1"),
    case("empty-section", P, "viewer", "configure", "--section", " "),
    case("off-and-flip", P, "viewer", "configure", "--section", "off", "--section-flip"),
    case("flip-alone", P, "viewer", "configure", "--section-flip"),
    case("long-id", P, "viewer", "configure", "--isolate", "x" * 161),
    case("blank-id", P, "viewer", "configure", "--isolate", "  "),
    case("bad-nonce", P, "viewer", "configure", "--config-json", '{"config_nonce": "a b"}'),

    # `{"parts": 5}` ends in a TypeError traceback in build_viewer_config.
    case("parts-not-object", P, "viewer", "configure", "--config-json", '{"parts": 5}', python_fails=True),

    case("view-missing", P, "view", "nothing.glb", "--no-open"),
    case("view-format", P, "view", "parts.py", "--no-open"),
    case("view-overlay-one", P, "view", "loose.glb", "--overlay", "--no-open"),
    case("view-bad-config", P, "view", "loose.glb", "--section", "q"),
    case("view-validation-two", P, "view", "loose.glb", "other.glb", "--validation"),
    case("view-measure-glb", P, "view", "loose.glb", "--measure", "--no-open"),
    case("view-measure-missing", P, "view", "no.step", "--measure", "--no-open"),
    case("view-bad-manifest", broken, "view", "x.glb", "--no-open"),
    case("view-glb", P, "view", "loose.glb", "--no-open"),
    # The program that runs second finds the first one's claim on the shared service, so it opens no second tab.
    # parity/cases/viewer_server.py compares opening from the same state for each.
    case("view-glb-open", P, "view", "loose.glb", ignore=["opened", "reused"]),
    case("view-version-glb", P, "view", "v2_second/output.glb", "--no-open"),
    case("view-version-step", P, "view", "v2_second/output.step", "--no-open"),
    case("view-below", P, "view", "../v1_first/output.glb", "--no-open", cwd="below"),
    case("view-config", P, "view", "v1_first/output.glb", "--no-open", "--mode", "parts", "--camera", "top", "--isolate", "base",
         "--hide", "lid", "--focus", "base", "--isolate-group", "frame", "--hide-group", "g", "--focus-group", "frame", "--ghost-rest",
         "--comments-closed", "--spec-open", "--section", "-x=2.5", "--label", " look ", "--note", "a </script> é note",
         "--entity-id", "face:1", "--entity-id", "face:1"),
    case("view-config-json", P, "view", "loose.glb", "--no-open", "--config-json",
         '{"camera": {"position": [1, 2, 3], "target": [0, 0, 0]}, "section": {"axis": "Z", "offset_mm": 3}, "parts": {"selected": " ", "isolated": []}}'),
    case("view-diff", P, "view", "v1_first/output.glb", "v2_second/output.glb", "--no-open"),
    case("view-diff-overlay", P, "view", "loose.glb", "other.glb", "--overlay", "--no-open", "--section", "z"),
    case("view-diff-same-name", P, "view", "v1_first/output.glb", "v1_first/output.glb", "--no-open"),
    case("view-diff-missing", P, "view", "loose.glb", "none.glb", "--no-open"),
    case("view-configured", viewer_parts_configured, "view", "out/v1_first/output.glb", "--no-open"),
    case("view-configured-loose", viewer_parts_configured, "view", "loose.glb", "--no-open"),
    case("view-configured-diff", viewer_parts_configured, "view", "loose.glb", "out/v1_first/output.glb", "--no-open"),
    case("view-uninitialized-missing", empty, "view", "x.glb", "--no-open"),

    case("parts-all", P, "parts", "view", "2", "--no-open"),
    case("parts-isolate", P, "parts", "view", "v1", "--isolate", "base", "--isolate", "base", "--hide", "pin", "--ghost-rest", "--no-open"),
    case("parts-group", P, "parts", "view", "first", "--focus-group", "frame", "--hide-group", "frame", "--no-open"),
    case("parts-label", P, "parts", "view", "current", "--label", "Check the lid / pin!", "--note", "n", "--camera", "iso",
         "--comments-open", "--section", "x", "--focus", "lid", ignore=["opened", "reused"]),  # opens a tab, as view-glb-open does
    case("parts-latest", P, "parts", "view", "latest", "--no-open", "--isolate-group", "frame"),
    case("parts-path", P, "parts", "view", "v1_first/", "--no-open", "--config-json", '{"mode": "single-a"}'),
    case("parts-bad-config", P, "parts", "view", "1", "--section", "q", "--no-open"),
    case("parts-no-version", P, "parts", "view", "9", "--no-open"),
    case("parts-bad-group", P, "parts", "view", "1", "--hide-group", "zz", "--no-open"),
    case("parts-bad-part", P, "parts", "view", "1", "--isolate", "zz", "--focus", "yy", "--no-open"),
    case("parts-no-meta", viewer_damaged_parts, "parts", "view", "2", "--no-open"),
    case("parts-no-glb", viewer_damaged_parts, "parts", "view", "1", "--no-open"),
    case("parts-configured", viewer_parts_configured, "parts", "view", "1", "--no-open"),
    case("parts-no-project", empty, "parts", "view", "1", "--no-open"),

    # The service that the earlier cases started is running in this folder.
    case("status-running", P, "viewer", "status", ignore=["instance"]),  # a random id of each service process

    case("help-view", empty, "view", "--help"),
    case("help-viewer", empty, "viewer", "--help"),
    case("help-parts-view", empty, "parts", "view", "--help"),

    retained_case("pin-no-flag", "view", "{first}"),
    retained_case("pin-first", "view", "{first}", X, "--no-open"),
    retained_case("pin-staged", "view", "{staged}", X, "--no-open"),
    retained_case("pin-wrong", "view", "{wrong}", X, "--no-open"),
    retained_case("pin-deferred", "view", "{deferred}", X, "--no-open"),
    retained_case("pin-again", "view", "{again}", X),
    retained_case("pin-failed", "view", "{failed}", X),
    retained_case("pin-unknown", "view", UNKNOWN, X),
    retained_case("pin-bad", "view", "r_zz", X),
    retained_case("pin-two", "view", "{first}", "{staged}", X),
    retained_case("pin-spec", "view", "{first}", "--spec", "spec.json", X),
    retained_case("pin-overlay", "view", "{first}", "--overlay", X),
    retained_case("pin-config", "view", "{first}", X, "--no-open", "--mode", "spec", "--camera", "top", "--entity-id", "face:2"),
    retained_case("pin-config-cleared", "view", "{first}", X, "--no-open", before=[["view", "{first}", X, "--no-open", "--mode", "spec"]]),
    retained_case("pin-measure-failed", "view", "{failed}", X, "--measure"),
    retained_case("pin-below", "view", "{first}", X, "--no-open", cwd="below"),
    retained_case("pin-configured", "view", "{staged}", X, "--no-open", setup=plain_stage_served),
    retained_case("flag-file", "view", "loose.glb", X, "--no-open", setup=P),
    retained_case("flag-missing", "view", "nothing.glb", X, setup=P),
    retained_case("flag-bad-config", "view", "loose.glb", X, "--section", "q", setup=P),
    retained_case("flag-bad-manifest", "view", "x.glb", X, setup=broken),

    retained_case("working-status-no-viewer", "viewer", "status", X, setup=empty),
    retained_case("working-status-new", "viewer", "status", X, ignore=["instance"]),
    retained_case("working-status-flag", "viewer", "status", "--revision", "x"),
    retained_case("working-status-first", "viewer", "status", "--revision", "{first}", X, ignore=["instance"]),
    retained_case("working-status-pinned", "viewer", "status", "--revision", "{first}", X, ignore=["instance"], before=[["view", "{first}", X, "--no-open"]]),
    retained_case("working-status-wrong", "viewer", "status", "--revision", "{wrong}", X, ignore=["instance"], before=[["viewer", "open", X]]),
    retained_case("working-status-failed", "viewer", "status", "--revision", "{failed}", X, ignore=["instance"]),
    retained_case("working-status-staged", "viewer", "status", "--revision", "{staged}", X, ignore=["instance"]),
    retained_case("working-status-deferred", "viewer", "status", "--revision", "{deferred}", X, ignore=["instance"]),
    retained_case("working-status-unknown", "viewer", "status", "--revision", UNKNOWN, X, ignore=["instance"]),
    retained_case("working-status-bad", "viewer", "status", "--revision", "x", X, ignore=["instance"]),
    retained_case("working-status-after", "viewer", "status", X, ignore=["instance"], before=[["view", "{first}", X, "--no-open"], ["view", "{staged}", X, "--no-open"]]),
    retained_case("working-status-damaged", "viewer", "status", X, ignore=["instance"], before=[["viewer", "open", X]], setup=retained),
    # Python's text is "'NoneType' object is not subscriptable".
    retained_case("working-status-unaccepted", "viewer", "status", X, ignore=["instance", "message"], setup=fresh),
    retained_case("working-open-revision", "viewer", "open", "--revision", "{first}", X),
    retained_case("working-open-flag", "viewer", "open"),
    retained_case("working-configure-flag", "viewer", "configure", "--mode", "parts"),
    retained_case("working-open", "viewer", "open", X, ignore=["opened", "reused"]),
    retained_case("working-configure", "viewer", "configure", "--mode", "spec", "--no-open", X),
    retained_case("working-configure-reset", "viewer", "configure", "--reset-config", "--no-open", X),
    retained_case("working-open-empty", "viewer", "open", X, setup=fresh),
    retained_case("working-status-config", "viewer", "status", "--mode", "parts", X),

    # A folder without a project becomes one.
    case("new-view", bare, "view", "plate.stp", "--no-open"),
    case("new-view-overlay", bare, "view", "plate.stp", "--no-open", "--overlay"),
    case("new-view-flag", bare, "view", "plate.stp", "--no-open", X),
    # Python's `viewer` stops the service, which other cases need: these come last.
    retained_case("working-stop", "viewer", "stop", X),
]
