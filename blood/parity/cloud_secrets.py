"""Proofs about keys that the cases can't make, against the fake service only.

    python parity/cloud_secrets.py [NATIVE]

1. A new connection from nothing to disconnected, for both programs, with the random parts replaced.
2. No key or pending secret is in any output, in any file but the private state file, or in any URL.
3. The state and lock files are private.
"""
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import unquote

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fake_cloud as fake  # noqa: E402

NATIVE = [sys.argv[1] if len(sys.argv) > 1 else str(HERE.parent / "build" / "bin" / "agentcad")]
PYTHON = [sys.executable, "-c", "from agentcad.cli import cli; cli(prog_name='agentcad')"]
problems = []


def check(ok, what):
    if not ok:
        problems.append(what)


def flow(program, root):
    """Every account step and a few cloud calls. Returns the normalized results and requests."""
    home = root / "home"
    home.mkdir(parents=True)
    work = root / "work"
    work.mkdir()
    (work / "agentcad.json").write_text('{"name": "p", "versions": []}')
    (work / "p.py").write_text("x = 1\n")
    (work / "spec.json").write_text("{}")
    requests, outputs, secrets = [], [], set()
    servers = {mode: fake.serve(mode, requests.append) for mode in ("ok", "echo", "http401", "http422", "http500", "redirect", "http402", "cut")}
    urls = {mode: "http://127.0.0.1:%d" % s.server_port for mode, s in servers.items()}
    state = home / ".config" / "agentcad" / "account.json"
    base = {"HOME": str(home), "PATH": os.environ["PATH"], "BROWSER": "true", "PYTHONPATH": str(HERE.parent.parent / "src"),
            "AGENTCAD_ACCOUNT_URL": urls["ok"], "AGENTCAD_NATIVE_ONLY": "1", "AGENTCAD_PYTHON": sys.executable}

    def run(*argv, **env):
        done = subprocess.run([*program, *argv], cwd=work, env={**base, **env}, capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
        if state.exists() and state.read_text().strip() not in ("", "{}"):
            saved = json.loads(state.read_text())
            if "pending" in saved:
                secrets.add(saved["pending"]["secret"])
            if "credential" in saved:
                secrets.add(saved["credential"])
                secrets.add(saved["credential"].split(".", 1)[1])
            check(stat.S_IMODE(state.stat().st_mode) == 0o600, "state file is not 0600")
        outputs.append((argv, done.returncode, done.stdout, done.stderr))

    run("account", "status")
    run("account", "connect", "--name", "box")
    check(stat.S_IMODE(state.parent.stat().st_mode) == 0o700, "state folder is not 0700")
    check(stat.S_IMODE(Path(str(state) + ".lock").stat().st_mode) == 0o600, "lock file is not 0600")
    run("account", "connect")
    run("account", "status")
    run("account", "status")
    run("cloud", "projects", "list")
    run("cloud", "run", fake.PRJ, "p.py", "--label", "a")
    for mode in ("http401", "http422", "http500", "redirect", "http402", "cut", "echo"):
        # The saved connection names the "ok" service, so point it at the failing one.
        saved = json.loads(state.read_text())
        state.write_text(json.dumps({**saved, "api_url": urls[mode]}))
        run("cloud", "projects", "list")
        run("cloud", "run", fake.PRJ, "p.py", "--label", "a")
        if mode != "echo":  # A downloaded file holds what the service sends, here the echoed key.
            run("cloud", "download", fake.PRJ, "out", "--job", fake.JOB, "--kind", "stl", "--overwrite")
        state.write_text(json.dumps(saved))
    run("account", "disconnect")
    for extra in ({"AGENTCAD_API_KEY": fake.PERSONAL}, {"AGENTCAD_KEY_ID": fake.KEY_ID, "AGENTCAD_KEY_SECRET": fake.KEY_SECRET}):
        secrets.update({fake.PERSONAL, fake.KEY_SECRET})
        for mode in ("ok", "echo", "http401", "http422", "http500", "redirect", "http402", "cut"):
            run("cloud", "projects", "list", AGENTCAD_API_URL=urls[mode], **extra)
            run("cloud", "check-spec", fake.PRJ, "1", "spec.json", AGENTCAD_API_URL=urls[mode], **extra)
        run("cloud", "projects", "list", AGENTCAD_API_URL="http://example.invalid", **extra)
        run("cloud", "projects", "list", AGENTCAD_API_URL="http://127.0.0.1:1", **extra)
    # A key with a line break can't add a header.
    before = len(requests)
    run("cloud", "projects", "list", AGENTCAD_API_URL=urls["ok"], AGENTCAD_KEY_ID=fake.KEY_ID, AGENTCAD_KEY_SECRET="x" * 30 + "\r\nX-Evil: 1")
    check(len(requests) == before, "a key with a line break was sent")

    check(len(secrets) >= 4, "the flow did not make the secrets that it should")
    for server in servers.values():
        server.shutdown()
        server.server_close()

    def leaks(text):
        return [s for s in secrets if s in text or s in unquote(text)]

    for argv, _, out, err in outputs:
        check(not leaks(out + err), f"a secret in the output of {' '.join(argv)}")
    for path in work.rglob("*"):
        if path.is_file():
            check(not leaks(path.read_bytes().decode("utf-8", "replace")), f"a secret in {path.name}")
    for path in home.rglob("*"):
        if path.is_file() and path != state:
            check(not leaks(path.read_bytes().decode("utf-8", "replace")), f"a secret in {path}")
    for request in requests:
        check(not leaks(request["path"]), f"a secret in the URL {request['path']}")
    check(not (work / ".agentcad" / "session.jsonl").exists(), "account or cloud wrote the session log")
    check(not list(work.glob(".agentcad-download-*")) and not list(state.parent.glob(".account-*")), "a temporary file stayed")

    def normal(text):
        for url in urls.values():
            text = text.replace(url, "<url>").replace(url.split("//")[1], "<host>")
        for secret in sorted(secrets, key=len, reverse=True):
            text = text.replace(secret, "<secret>")
        text = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", "<uuid4>", text)
        text = re.sub(r"(?<![0-9a-z_])[0-9a-f]{32}(?![0-9a-z])", "<hex32>", text)
        text = re.sub(r'(challenge\\?":\\?")[0-9a-f]{64}', r"\1<sha>", text)
        return text

    results = [(argv, code, normal(out)) for argv, code, out, _ in outputs]
    sent = [json.loads(normal(json.dumps({k: v for k, v in r.items() if k != "headers"} | {"headers": {k: v for k, v in r["headers"].items() if k != "content-length"}}))) for r in requests]
    return results, sent


with tempfile.TemporaryDirectory(prefix="acad-secrets-") as temp:
    temp = Path(temp).resolve()
    want, asked = flow(PYTHON, temp / "python")
    count = len(problems)
    got, sent = flow(NATIVE, temp / "native")
    for a, b in zip(want, got):
        if a != b:
            problems.append(f"differs: {' '.join(a[0])}\n  python {a[1]} {a[2].strip()[:400]}\n  native {b[1]} {b[2].strip()[:400]}")
    check(len(want) == len(got), "a different number of commands")
    for a, b in zip(asked, sent):
        if a != b:
            problems.append(f"different request\n  python {a}\n  native {b}")
            break
    check(len(asked) == len(sent), f"Python sent {len(asked)} requests and native {len(sent)}")

for line in problems[:30]:
    print(line)
print(f"{len(got)} commands and {len(sent)} requests compared, {len(problems)} problems ({count} of them in the Python run)")
sys.exit(bool(problems))
