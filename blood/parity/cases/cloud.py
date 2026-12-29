"""`agentcad cloud ...` against the fake service. Each request that the service gets is written to requests.log
in the project, so the two programs must also send the same requests."""
import json
import os
import socket
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import fake_cloud as fake

HERE = {}


def record(request):
    with open(HERE["folder"] / "requests.log", "a") as log:
        request["headers"].pop("content-length", None)
        log.write(json.dumps(request, sort_keys=True) + "\n")


SERVERS = {}


def url(mode="ok"):
    if mode not in SERVERS:
        SERVERS[mode] = fake.serve(mode, record)
    return "http://127.0.0.1:%d" % SERVERS[mode].server_port


def files(folder):
    HERE["folder"] = folder
    (folder / "part.py").write_text("box = 1  # é\n")
    (folder / "big.py").write_bytes(b"#" * (256 * 1024 + 1))
    (folder / "empty.py").write_bytes(b"")
    (folder / "nul.py").write_bytes(b"a\x00")
    (folder / "latin.py").write_bytes(b"\xff")
    (folder / "bom.py").write_bytes(b"\xef\xbb\xbfx\n")
    (folder / 'qu"ote %41.py').write_text("x")
    (folder / "bad%2fname.py").write_text("x")
    (folder / "a.STP").write_text("ISO")
    (folder / "spec.json").write_text('{"features": [], "n": 1.0, "s": "é"}')
    (folder / "list.json").write_text("[1]")
    (folder / "nan.json").write_text('{"a": NaN}')
    (folder / "down").mkdir()
    (folder / "old.step").write_text("keep")
    (folder / "link.step").symlink_to("old.step")


def env(mode="ok", **extra):
    return {"AGENTCAD_API_URL": url(mode), "AGENTCAD_KEY_ID": fake.KEY_ID, "AGENTCAD_KEY_SECRET": fake.KEY_SECRET,
            "AGENTCAD_ACCOUNT_STATE": "none/account.json", "AGENTCAD_DOCS_URL": url(mode), "BROWSER": "true", **extra}


CASES = []


def case(name, argv, mode="ok", env_extra=None, raw_env=None, **extra):
    environment = raw_env if raw_env is not None else env(mode, **(env_extra or {}))
    # Without --idempotency-key each program makes a random one. requests.log shows that it has the same form.
    submits = argv[0] in {"run", "import", "inspect", "check-spec", "render", "diff", "export"}
    if submits and "--idempotency-key" not in argv:
        extra.setdefault("ignore", ["idempotency_key"])
    CASES.append({"name": name, "setup": files, "argv": ["cloud", *argv], "env": environment, **extra})


P, J = fake.PRJ, fake.JOB
KEY = "my-retry-key-0001"
# Reads.
for name, argv in [("list", ["projects", "list"]), ("get", ["projects", "get", P]), ("create", ["projects", "create", "--name", "Né \"x\""]),
                   ("create-cq", ["projects", "create", "--name", "x", "--runtime", "cadquery"]), ("create-blank", ["projects", "create", "--name", "  "]),
                   ("create-long", ["projects", "create", "--name", "x" * 101]), ("get-path", ["projects", "get", "../x"]),
                   ("measure", ["measure", P, "2"]), ("prices", ["billing", "prices"]), ("balance", ["billing", "status"]),
                   ("statement", ["billing", "statement"]), ("statement-before", ["billing", "statement", "--limit", "3", "--before", "2026-01-02T03:04:05.000006Z|ab:c"]),
                   ("statement-bad", ["billing", "statement", "--before", "yesterday"]),
                   ("activity", ["activity"]), ("activity-cursor", ["activity", "--limit", "5", "--cursor", fake.CURSOR]), ("activity-bad", ["activity", "--cursor", "x"]),
                   ("retention", ["retention", "status"]), ("preview-keep", ["retention", "preview", "--after", "keep"]), ("preview-1d", ["retention", "preview", "--after", "1d"]),
                   ("set", ["retention", "set", "--after", "30d", "--revision", "2", "--confirm", "c" * 64]), ("set-bad", ["retention", "set", "--after", "1h", "--revision", "2", "--confirm", "no"]),
                   ("topup", ["billing", "top-up", "--amount-usd", "25.00", "--idempotency-key", "k" * 16, "--accept-credit-terms", "credit-terms-2026-12-11", "--no-browser"]),
                   ("topup-open", ["billing", "top-up", "--amount-usd", "10", "--idempotency-key", "k" * 16, "--accept-credit-terms", "t", "--test-mode"]),
                   ("topup-small", ["billing", "top-up", "--amount-usd", "9.99", "--idempotency-key", "k" * 16, "--accept-credit-terms", "t"]),
                   ("topup-large", ["billing", "top-up", "--amount-usd", "1000.01", "--idempotency-key", "k" * 16, "--accept-credit-terms", "t"]),
                   ("topup-shortkey", ["billing", "top-up", "--amount-usd", "50", "--idempotency-key", "k", "--accept-credit-terms", "t"]),
                   ("topup-status", ["billing", "top-up-status", fake.TUP]), ("topup-status-test", ["billing", "top-up-status", fake.TUP, "--test-mode"]),
                   ("topup-status-bad", ["billing", "top-up-status", "tup_1"])]:
    case(name, argv)
# Submissions.
for name, argv in [("run", ["run", P, "part.py", "--label", "A b_c-1"]), ("run-key", ["run", P, "part.py", "--label", "a", "--idempotency-key", KEY]),
                   ("run-glb", ["run", P, "part.py", "--label", "a", "--export", "glb"]), ("run-bom", ["run", P, "bom.py", "--label", "a"]),
                   ("run-quoted", ["run", P, 'qu"ote %41.py', "--label", "a"]), ("run-hidden-slash", ["run", P, "bad%2fname.py", "--label", "a"]),
                   ("run-label", ["run", P, "part.py", "--label", "1x"]), ("run-label-space", ["run", P, "part.py", "--label", "a "]),
                   ("run-project", ["run", "p", "part.py", "--label", "a"]), ("run-badkey", ["run", P, "part.py", "--label", "a", "--idempotency-key", "a b"]),
                   ("run-missing", ["run", P, "no.py", "--label", "a"]), ("run-folder", ["run", P, "down", "--label", "a"]),
                   ("run-suffix", ["run", P, "a.STP", "--label", "a"]), ("run-big", ["run", P, "big.py", "--label", "a"]),
                   ("run-empty", ["run", P, "empty.py", "--label", "a"]), ("run-nul", ["run", P, "nul.py", "--label", "a"]),
                   ("run-latin", ["run", P, "latin.py", "--label", "a"]), ("run-cwd", ["run", P, "../part.py", "--label", "a", "--cwd", "down"]),
                   ("run-bad-cwd", ["run", P, "part.py", "--label", "a", "--cwd", "nowhere"]), ("run-nofile", ["run", P, "", "--label", "a"]),
                   ("import", ["import", P, "a.STP", "--idempotency-key", KEY]), ("import-suffix", ["import", P, "part.py"]),
                   ("inspect", ["inspect", P, "1", "--ids", "--summary", "--limit", "7"]), ("inspect-validate", ["inspect", P, "1", "--validate-only"]),
                   ("inspect-both", ["inspect", P, "1", "--validate-only", "--ids"]), ("check-spec", ["check-spec", P, "1", "spec.json"]),
                   ("check-spec-list", ["check-spec", P, "1", "list.json"]), ("check-spec-nan", ["check-spec", P, "1", "nan.json"]),
                   ("render", ["render", P, "1"]), ("diff", ["diff", P, "1", "2"]), ("export", ["export", P, "1", "--format", "stl, glb"]),
                   ("export-twice", ["export", P, "1", "--format", "stl,stl"]), ("export-bad", ["export", P, "1", "--format", "step"]),
                   ("stage", ["changes", "run", P, "part.py", "--label", "a", "--idempotency-key", KEY, "--experimental-changes"]),
                   ("stage-requirements", ["changes", "run", P, "part.py", "--label", "a", "--idempotency-key", KEY, "--experimental-changes", "--requirements", "spec.json"]),
                   ("stage-bad-requirements", ["changes", "run", P, "part.py", "--label", "a", "--idempotency-key", KEY, "--experimental-changes", "--requirements", "list.json"]),
                   ("stage-no-opt-in", ["changes", "run", P, "part.py", "--label", "a", "--idempotency-key", KEY]),
                   ("show", ["changes", "show", P, fake.REV, "--experimental-changes"]), ("show-no-opt-in", ["changes", "show", P, fake.REV]),
                   ("show-bad", ["changes", "show", P, "r_1", "--experimental-changes"])]:
    case(name, argv)
for name, mode in [("run-noglb", "noglb"), ("run-wrongjob", "wrongjob"), ("render-wrongjob", "wrongjob"), ("render-wrongkind", "wrongkind")]:
    case(name, ["run", P, "part.py", "--label", "a", "--export", "glb", "--idempotency-key", KEY] if name.startswith("run") else ["render", P, "1", "--idempotency-key", KEY], mode)
# Jobs.
case("job", ["job", P, J])
case("job-bad", ["job", P, "x"])
case("job-wait", ["job", P, J, "--wait-seconds", "1"], "running")
case("job-wait-flag", ["job", P, J, "--wait"], "second")
case("job-running", ["job", P, J, "--experimental-changes"], "running")
case("job-staged", ["job", P, J, "--experimental-changes"], "staged")
case("job-staged-no-opt-in", ["job", P, J], "staged")
case("job-measure", ["job", P, J], "measure")
case("job-failed", ["job", P, J], "failedjob")
case("job-bad-version", ["job", P, J], "noresult")
# Downloads.
D = ["download", P]
case("download-job", [*D, "down/out.step", "--job", J])
case("download-version", [*D, "out.step", "--version", "1", "--path", "v1_a b/output.step", "--cwd", "down"])
case("download-render", [*D, "out.png", "--job", J, "--kind", "render"])
case("download-report", [*D, "out.json", "--job", J, "--kind", "report"])
case("download-glb", [*D, "out.glb", "--job", J, "--kind", "glb"])
case("download-exists", [*D, "old.step", "--job", J])
case("download-overwrite", [*D, "old.step", "--job", J, "--overwrite"])
case("download-link", [*D, "link.step", "--job", J, "--overwrite"])
case("download-folder", [*D, "down", "--job", J])
case("download-no-parent", [*D, "no/out", "--job", J])
case("download-both", [*D, "o", "--job", J, "--version", "1"])
case("download-nothing", [*D, "o"])
case("download-kind", [*D, "o", "--version", "1", "--path", "v/output.step", "--kind", "stl"])
for name, path in [("dots", "v1/../output.step"), ("absolute", "/v1/output.step"), ("double", "v1//output.step"), ("other", "v1/x.step"), ("backslash", "v\\x/output.step")]:
    case("download-path-" + name, [*D, "o", "--version", "1", "--path", path])
for mode in ["artifact-gzip", "artifact-empty", "artifact-cut", "artifact-declared-large", "artifact-302", "http404", "http401"]:
    case("download-" + mode, [*D, "o.stl", "--job", J, "--kind", "stl"], mode)
for name, kind, mode in [("change-step", "step", "ok"), ("change-source", "source", "ok"), ("change-old-host", "step", "oldhost"),
                         ("change-unavailable", "step", "unavailable"), ("change-mismatch", "step", "mismatch")]:
    case(name, ["changes", "download", P, fake.REV, "saved", "--kind", kind, "--experimental-changes"], mode)
# Errors of the service.
for mode in ["redirect", "http401", "http422", "http402", "http500", "http404", "badjson", "array", "nan", "huge", "cut", "echo", "gzip", "empty"]:
    case("list-" + mode, ["projects", "list"], mode)
case("create-cut", ["projects", "create", "--name", "x"], "cut")
case("run-cut", ["run", P, "part.py", "--label", "a", "--idempotency-key", KEY], "cut")
case("run-401", ["run", P, "part.py", "--label", "a"], "http401", ignore=["idempotency_key"])  # a random key
case("balance-bad", ["billing", "status"], "badmoney")
case("topup-status-money", ["billing", "top-up-status", fake.TUP], "badmoney")
for mode in ["evil", "otheramount"]:
    case("topup-" + mode, ["billing", "top-up", "--amount-usd", "25", "--idempotency-key", "k" * 16, "--accept-credit-terms", "t", "--no-browser"], mode)

# Configuration and credentials.
closed = socket.socket()
closed.bind(("127.0.0.1", 0))
CLOSED = "http://127.0.0.1:%d" % closed.getsockname()[1]
closed.close()
BASE = {"AGENTCAD_ACCOUNT_STATE": "none/account.json"}
PILOT = {"AGENTCAD_KEY_ID": fake.KEY_ID, "AGENTCAD_KEY_SECRET": fake.KEY_SECRET}
case("refused", ["projects", "list"], raw_env={**BASE, **PILOT, "AGENTCAD_API_URL": CLOSED})
case("refused-create", ["projects", "create", "--name", "x"], raw_env={**BASE, **PILOT, "AGENTCAD_API_URL": CLOSED})
case("no-config", ["projects", "list"], raw_env=BASE)
case("pilot-incomplete", ["projects", "list"], raw_env={**BASE, "AGENTCAD_KEY_ID": fake.KEY_ID, "AGENTCAD_API_URL": url()})
case("pilot-bad-key-id", ["projects", "list"], env_extra={"AGENTCAD_KEY_ID": "key_1"})
case("pilot-short-secret", ["projects", "list"], env_extra={"AGENTCAD_KEY_SECRET": "short"})
case("personal", ["projects", "list"], raw_env={**BASE, "AGENTCAD_API_URL": url(), "AGENTCAD_API_KEY": fake.PERSONAL})
case("personal-401", ["projects", "list"], raw_env={**BASE, "AGENTCAD_API_URL": url("http401"), "AGENTCAD_API_KEY": fake.PERSONAL})
case("personal-bad", ["projects", "list"], raw_env={**BASE, "AGENTCAD_API_URL": url(), "AGENTCAD_API_KEY": "nope"})
case("personal-empty", ["projects", "list"], raw_env={**BASE, "AGENTCAD_API_URL": url(), "AGENTCAD_API_KEY": ""})
case("personal-and-pilot", ["projects", "list"], env_extra={"AGENTCAD_API_KEY": fake.PERSONAL})
case("personal-no-url", ["projects", "list"], raw_env={**BASE, "AGENTCAD_API_KEY": fake.PERSONAL})
for name, value in [("http-remote", "http://example.invalid"), ("userinfo", "http://u:p@127.0.0.1:1"), ("path", "https://example.invalid/v1"),
                    ("query", "https://example.invalid?a=1"), ("port-zero", "https://example.invalid:0"), ("port-big", "https://example.invalid:99999"),
                    ("spaces", " https://example.invalid"), ("scheme", "ftp://127.0.0.1"), ("empty", ""), ("no-host", "https://")]:
    case("url-" + name, ["projects", "list"], env_extra={"AGENTCAD_API_URL": value})
case("url-slash", ["projects", "list"], env_extra={"AGENTCAD_API_URL": url() + "/"})


# A saved connection.
def saved(folder, **value):
    files(folder)
    (folder / "state").mkdir()
    path = folder / "state" / "account.json"
    path.write_text(json.dumps(value))
    path.chmod(0o600)


def connected(folder):
    saved(folder, site="http://127.0.0.1:1", api_url=url(), credential=fake.CREDENTIAL)


def open_to_others(folder):
    connected(folder)
    (folder / "state" / "account.json").chmod(0o644)


def damaged(folder):
    connected(folder)
    (folder / "state" / "account.json").write_text("{")


def linked(folder):
    connected(folder)
    (folder / "state" / "account.json").rename(folder / "state" / "real.json")
    (folder / "state" / "account.json").symlink_to("real.json")


def wrong_credential(folder):
    saved(folder, api_url=url(), credential="acli_nope")


STATE = {"AGENTCAD_ACCOUNT_STATE": "state/account.json"}
for name, setup, extra in [("saved", connected, {}), ("saved-same-url", connected, {"AGENTCAD_API_URL": url() + "/"}),
                           ("saved-other-url", connected, {"AGENTCAD_API_URL": url("echo")}), ("saved-mode", open_to_others, {}),
                           ("saved-damaged", damaged, {}), ("saved-link", linked, {}), ("saved-wrong", wrong_credential, {}),
                           ("pilot-over-saved", connected, {"AGENTCAD_API_URL": url(), **PILOT})]:
    CASES.append({"name": name, "setup": setup, "argv": ["cloud", "projects", "list"], "env": {**STATE, **extra}})

# Guides: no account or key.
DOCS = {"AGENTCAD_DOCS_URL": url()}
for name, argv, extra in [("docs-list", ["docs"], {}), ("docs-list-json", ["docs", "--format", "json"], {}), ("docs-page", ["docs", "start"], {}),
                          ("docs-page-newline", ["docs", "newline"], {}), ("docs-page-json", ["docs", "start", "--format", "json"], {}),
                          ("docs-bad-id", ["docs", "../x"], {}), ("docs-long-id", ["docs", "a" * 101], {}), ("docs-missing", ["docs", "missing"], {}),
                          ("docs-other", ["docs", "broken"], {}), ("docs-big", ["docs", "big"], {}), ("docs-500", ["docs"], {"AGENTCAD_DOCS_URL": url("http500")}),
                          ("docs-redirect", ["docs"], {"AGENTCAD_DOCS_URL": url("redirect")}), ("docs-badjson", ["docs"], {"AGENTCAD_DOCS_URL": url("badjson")}),
                          ("docs-refused", ["docs"], {"AGENTCAD_DOCS_URL": CLOSED}), ("docs-origin", ["docs"], {"AGENTCAD_DOCS_URL": "http://example.invalid"})]:
    # requests.log shows that no credential goes out with a guide.
    case(name, argv, raw_env={**env(), **DOCS, **extra})
for name, argv in [("help", ["--help"]), ("help-run", ["run", "--help"]), ("help-docs", ["docs", "--help"]), ("help-billing", ["billing", "--help"])]:
    case(name, argv)
