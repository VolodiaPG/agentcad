"""`agentcad account ...` against the fake service. State files are made in the project, so they are compared too.
A new pending connection has random values; parity/cloud_secrets.py covers it."""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cloud import CLOSED, HERE, fake, url

PENDING = {"id": "11111111-2222-4333-8444-555555555555", "installation_id": "66666666-7777-4888-9999-aaaaaaaaaaaa",
           "secret": "S" * 43, "name": "lap top é"}


def make(value=None, mode=0o600, raw=None):
    def setup(folder):
        HERE["folder"] = folder
        (folder / "state").mkdir()
        if value is None and raw is None:
            return
        path = folder / "state" / "account.json"
        site = dict(value or {})
        if site.get("site") == "@":
            site["site"] = url()
        path.write_bytes(raw if raw is not None else json.dumps(site).encode())
        path.chmod(mode)
    return setup


nothing = make()
pending = make({"site": "@", "pending": PENDING})
connected = make({"site": "@", "api_url": "http://127.0.0.1:1", "credential": fake.CREDENTIAL})
CASES = []


def case(name, setup, argv, mode="ok", env=None, **extra):
    # The saved site is the "ok" server, so another mode needs the same site: the server is chosen by URL,
    # and the state then names it.
    CASES.append({"name": name, "setup": setup, "argv": ["account", *argv],
                  "env": {"AGENTCAD_ACCOUNT_STATE": "state/account.json", "BROWSER": "true", **(env or {})}, **extra})


def moded(name, value, argv, mode, **extra):
    setup = make({**value, "site": url(mode)})
    case(name, setup, argv, **extra)


P = {"pending": PENDING}
C = {"api_url": "http://127.0.0.1:1", "credential": fake.CREDENTIAL}
case("status-nothing", nothing, ["status"], env={"AGENTCAD_ACCOUNT_URL": url()})
case("disconnect-nothing", nothing, ["disconnect"], env={"AGENTCAD_ACCOUNT_URL": url()})
case("connect-pending", pending, ["connect"])
case("connect-pending-nobrowser", pending, ["connect", "--no-browser"])
case("connect-name-blank", nothing, ["connect", "--name", " "], env={"AGENTCAD_ACCOUNT_URL": url()})
case("connect-name-long", nothing, ["connect", "--name", "x" * 81], env={"AGENTCAD_ACCOUNT_URL": url()})
case("connect-name-control", nothing, ["connect", "--name", "a\tb"], env={"AGENTCAD_ACCOUNT_URL": url()})
case("connect-connected", connected, ["connect"])
case("connect-browser-fails", pending, ["connect"], env={"BROWSER": "true"})
case("status-exchange", pending, ["status"])
case("status-connected", connected, ["status"])
case("disconnect-connected", connected, ["disconnect"])
case("disconnect-pending", pending, ["disconnect"])
case("disconnect-forget", connected, ["disconnect", "--forget"])
for mode in ["waiting", "noworkspace", "badapi", "http429", "http500", "redirect", "badjson", "array", "empty", "html", "gone", "rejected", "cut", "huge"]:
    moded("exchange-" + mode, P, ["status"], mode)
for mode in ["rejected", "http500", "http429", "html", "gzip", "empty", "gone"]:
    moded("me-" + mode, C, ["status"], mode)
    moded("disconnect-" + mode, C, ["disconnect"], mode)
moded("disconnect-stillthere", C, ["disconnect"], "stillthere")
moded("request-http500", P, ["connect"], "http500")
moded("request-gone", P, ["connect"], "gone")
case("refused", make({"site": CLOSED, "pending": PENDING}), ["status"])
case("profile-mismatch", connected, ["status"], env={"AGENTCAD_ACCOUNT_URL": "https://example.invalid"})
for name, value in [("http", "http://example.invalid"), ("path", "https://example.invalid/a"), ("user", "https://u@example.invalid")]:
    case("origin-" + name, nothing, ["status"], env={"AGENTCAD_ACCOUNT_URL": value})
case("mode-group", make({}, mode=0o640), ["status"])
case("mode-status", make({}, mode=0o400), ["status"], env={"AGENTCAD_ACCOUNT_URL": url()})
case("damaged", make(raw=b"{"), ["status"])
case("not-object", make(raw=b"[1]"), ["status"])
case("not-utf8", make(raw=b"\xff"), ["disconnect", "--forget"])
case("too-big", make(raw=b"{" + b" " * 20000 + b"}"), ["status"])
case("bad-pending", make({"site": "@", "pending": {"id": "x"}}), ["status"])
case("bad-credential", make({"site": "@", "credential": "acli_x"}), ["status"])
case("state-is-folder", nothing, ["status"], env={"AGENTCAD_ACCOUNT_STATE": "state"})
case("state-new-folders", nothing, ["disconnect"], env={"AGENTCAD_ACCOUNT_STATE": "new/deep/account.json", "AGENTCAD_ACCOUNT_URL": url()})


def lock_open(folder):
    pending(folder)
    (folder / "state" / "account.json.lock").write_text("")
    (folder / "state" / "account.json.lock").chmod(0o644)


def under_a_file(folder):
    (folder / "file").write_text("")
    nothing(folder)


case("lock-mode", lock_open, ["status"])
case("state-under-file", under_a_file, ["status"], env={"AGENTCAD_ACCOUNT_STATE": "file/account.json"})
for name, argv in [("help", ["--help"]), ("help-connect", ["connect", "--help"]), ("help-disconnect", ["disconnect", "--help"])]:
    case(name, nothing, argv)
