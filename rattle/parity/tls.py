"""HTTPS of the native client, against servers on this machine: python parity/tls.py

A client that skips a certificate or host name check would hand the user's key to whoever answers, and no comparison
over plain HTTP can show that. So the key must arrive at the good server only, and at no other.
"""
import json
import os
import ssl
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
NATIVE = os.environ.get("AGENTCAD_NATIVE", str(HERE.parent / "build" / "agentcad" / "agentcad"))
PYTHON = [sys.executable, "-c", "import sys; del sys.path[0]; from agentcad.cli import cli; cli(prog_name='agentcad')"]
KEY = "acad_sk_" + "a" * 24 + "." + "B" * 43


def certificate(folder, name, names):
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", f"/CN={name}", "-addext", f"subjectAltName={names}",
                    "-keyout", folder / f"{name}.key", "-out", folder / f"{name}.pem"], check=True, capture_output=True)
    return folder / f"{name}.pem", folder / f"{name}.key"


def serve(pem, key):
    seen = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append(self.headers.get("Authorization"))
            data = json.dumps({"status": "success", "projects": []}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *_): pass

    class Server(HTTPServer):
        def handle_error(self, *_): pass  # A client that refuses the certificate hangs up.

    server = Server(("127.0.0.1", 0), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(pem, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port, seen


def main():
    bad = 0
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        good, other = certificate(folder, "good", "IP:127.0.0.1,DNS:localhost"), certificate(folder, "other", "DNS:other.example")
        for title, pair, trust, host, works in [
            ("trusted certificate", good, good[0], "127.0.0.1", True),
            ("trusted certificate, by name", good, good[0], "localhost", True),
            ("unknown certificate", good, None, "127.0.0.1", False),
            ("another trusted certificate", good, other[0], "127.0.0.1", False),
            ("trusted certificate of another host", other, other[0], "127.0.0.1", False),
        ]:
            for program, command in (("python", PYTHON), ("native", [NATIVE])):
                port, seen = serve(*pair)
                env = {k: v for k, v in os.environ.items() if not k.startswith(("AGENTCAD_", "SSL_")) and k.lower() not in ("https_proxy", "all_proxy")}
                env.update(HOME=temp, AGENTCAD_API_URL=f"https://{host}:{port}", AGENTCAD_API_KEY=KEY, AGENTCAD_PYTHON=sys.executable)
                if trust: env["SSL_CERT_FILE"] = str(trust)
                done = subprocess.run([*command, "cloud", "projects", "list"], cwd=temp, env=env, capture_output=True, text=True, timeout=60)
                right = (done.returncode == 0 and seen == [f"Bearer {KEY}"]) if works else (done.returncode != 0 and not seen)
                right = right and KEY not in done.stdout + done.stderr
                bad += not right
                print("ok   " if right else "FAIL ", f"{program:7}", title, "" if right else f"exit {done.returncode}, {len(seen)} requests, {done.stdout[:300]} {done.stderr[-300:]}")
    print(f"{bad} wrong")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
