"""A fake account, cloud and docs service on 127.0.0.1, for the comparison. Every key here is invented.

`serve(mode, record)` starts one server. `record` gets one dict for each request, with random parts replaced.
"""
import gzip
import hashlib
import json
import re
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

KEY_ID = "key_" + "0123456789abcdef01234567"
KEY_SECRET = "invented-secret-DO-NOT-LEAK-0123456789"
CREDENTIAL = "acli_11111111-2222-4333-8444-555555555555." + "A" * 43
PERSONAL = "acad_sk_" + "a" * 24 + "." + "B" * 43
PRJ = "prj_" + "1" * 24
JOB = "job_" + "2" * 24
TUP = "tup_" + "3" * 24
REV = "r_" + "4" * 32
CURSOR = "0" * 20 + "_" + JOB + ".json"
WORKSPACE = "wsp_" + "5" * 24
ARTIFACT = b"ISO-10303-21;\nfake step\n" * 4000
SHOWN = ("authorization", "x-agentcad-key-id", "x-agentcad-key-secret", "x-agentcad-client-mode", "x-agentcad-client-version",
         "x-agentcad-client-source", "idempotency-key", "content-type", "accept", "accept-encoding", "cache-control", "content-length")


def job(kind, status="queued", **extra):
    return {"id": JOB, "project_id": PRJ, "kind": kind, "status": status, **extra}


def balance(**extra):
    keys = ["signup_credit_usd", "trial_credit_usd", "paid_credit_usd", "reserved_credit_usd", "available_credit_usd", "amount_due_usd", "payment_shortfall_usd"]
    return {"status": "success", "currency": "USD", "environment": "live", "spending_blocked": False, "billing_mode": "prepaid",
            "payments_enabled": True, **{k: "12.5" for k in keys}, **extra}


def topup(body_or_query, status=False):
    test = bool(body_or_query.get("test_mode"))
    value = {"status": "success", "currency": "USD", "environment": "test" if test else "live", "top_up_id": TUP, "checkout_state": "open",
             "amount_usd": body_or_query.get("amount_usd", "25.00"), "checkout_url": "https://checkout.stripe.com/c/pay/fake"}
    if status:
        value.update(checkout_state="paid", credited_usd="25", dispute_open=False, checkout_url=None)
    return value


def serve(mode="ok", record=None, state=None):
    """`state` counts job polls."""
    state = state if state is not None else {}

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def answer(self, status, body=b"", headers=None, length=None):
            if not isinstance(body, bytes):
                body = json.dumps(body).encode()
                headers = {"Content-Type": "application/json", **(headers or {})}
            self.send_response(status)
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(body) if length is None else length))
            self.send_header("Connection", "close")
            self.close_connection = True
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            self.handle_any()

        do_POST = do_PUT = do_GET

        def handle_any(self):
            size = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(size)
            url = urlsplit(self.path)
            if record:
                seen = {k: self.headers[k] for k in SHOWN if self.headers.get(k) is not None}
                text = body.decode("utf-8", "replace")
                boundary = re.search(r"boundary=([0-9a-f]{32})", seen.get("content-type", ""))
                if boundary:
                    seen["content-type"] = seen["content-type"].replace(boundary[1], "<boundary>")
                    text = text.replace(boundary[1], "<boundary>")
                if re.fullmatch(r"[0-9a-f]{32}", seen.get("idempotency-key", "")):
                    seen["idempotency-key"] = "<uuid>"
                record({"method": self.command, "path": self.path, "headers": seen, "body": text})
            try:
                self.route(url, body)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def route(self, url, body):
            path, query = url.path, parse_qs(url.query)
            auth = self.headers.get("Authorization", "") + self.headers.get("X-AgentCAD-Key-Secret", "")
            secret = auth.replace("Bearer ", "")
            if mode == "slow":
                time.sleep(2)
            if mode == "redirect":
                return self.answer(302, b"", {"Location": "http://127.0.0.1:1/steal"})
            if mode == "http401":
                return self.answer(401, {"detail": {"reason": "invalid_key", "message": f"Key {secret} is not valid"}, "reason": "invalid_credentials"})
            if mode == "http422":
                return self.answer(422, {"detail": [{"loc": ["body", "name"], "msg": f"bad {secret}", "n": 1.5, "ok": None, "b": True}]})
            if mode == "http402":
                return self.answer(402, {"detail": {"reason": "insufficient_credit", "message": "Add credit " * 80, "billing": {"note": secret, "available_credit_usd": "0"}}})
            if mode == "http500":
                return self.answer(500, b"<html>oops " + secret.encode() + b"</html>")
            if mode == "http404":
                return self.answer(404, {"detail": "Not Found"})
            if mode == "http429":
                return self.answer(429, {"reason": "slow_down"})
            if mode == "gone":
                return self.answer(410, {"reason": "request_expired"})
            if mode == "rejected":
                return self.answer(401, {"reason": "invalid_credentials"})
            if mode == "badjson":
                return self.answer(200, b"not json", {"Content-Type": "application/json"})
            if mode == "array":
                return self.answer(200, [1, 2])
            if mode == "empty":
                return self.answer(200, {})
            if mode == "nan":
                return self.answer(200, b'{"status":"success","x":NaN}', {"Content-Type": "application/json"})
            if mode == "html":
                return self.answer(200, b'{"state":"connected"}', {"Content-Type": "text/html"})
            if mode == "huge":
                return self.answer(200, b'{"a":"' + b"x" * (8 * 1024 * 1024) + b'"}', {"Content-Type": "application/json"})
            if mode == "cut":
                return self.answer(200, b'{"a":', {"Content-Type": "application/json"}, length=500)
            if mode == "echo":
                return self.answer(200, {"status": "success", secret: [secret, {"k" + secret: "Bearer " + secret}], "projects": []})
            if mode == "gzip":
                return self.answer(200, gzip.compress(json.dumps({"projects": [], "n": 1, "f": 1.0}).encode()), {"Content-Type": "application/json", "Content-Encoding": "gzip"})

            if path.startswith("/api/account/cli/"):
                name = path.rsplit("/", 1)[1]
                if name == "requests":
                    return self.answer(200, {"state": "approval_pending"})
                if name == "exchange":
                    if mode == "waiting":
                        return self.answer(200, {"state": "approval_pending"})
                    return self.answer(200, {"state": "connected", "workspace_id": WORKSPACE if mode != "noworkspace" else "nope",
                                             "api_url": "http://127.0.0.1:%d/" % self.server.server_port if mode != "badapi" else "http://example.com"})
                if name == "me":
                    return self.answer(200, {"state": "connected", "workspace_id": WORKSPACE})
                if name == "disconnect":
                    return self.answer(200, {"state": "disconnected" if mode != "stillthere" else "connected"})
            if path.startswith("/api/docs/cloud"):
                page = path.removeprefix("/api/docs/cloud").strip("/")
                if page == "missing":
                    return self.answer(404, {})
                if page == "broken":
                    return self.answer(200, {"schema_version": 1, "id": "other", "content": "x"})
                if page == "big":
                    return self.answer(200, {"schema_version": 1, "id": "big", "content": "x" * (1024 * 1024)})
                if page:
                    return self.answer(200, {"schema_version": 1, "id": page, "content": "# Page é\n\x1b[31mred\x1b[0m" + ("\n" if page == "newline" else ""), "extra": [1.0, 2]})
                return self.answer(200, {"schema_version": 1, "pages": [{"id": "start", "title": "Start — here", "url": "https://example.invalid/a", "availability": "live"},
                                                                  {"id": "run-code", "title": "Run", "url": "u", "availability": "wip"}], "status": "x"})

            if path == "/v1/projects":
                return self.answer(200, {"status": "success", "projects": []} if self.command == "GET" else {"id": PRJ, "name": "p"})
            if path == "/v1/billing/prices":
                return self.answer(200, {"currency": "USD", "rates": [{"kind": "run", "min": 0.5, "max": 2}]})
            if path == "/v1/billing":
                return self.answer(200, balance(**({"currency": "EUR"} if mode == "badmoney" else {})))
            if path == "/v1/billing/statement":
                return self.answer(200, {"status": "success", "currency": "USD", "entries": [{"id": 1}], "next_cursor": None})
            if path == "/v1/billing/top-ups":
                value = topup(json.loads(body))
                if mode == "evil":
                    value["checkout_url"] = "https://checkout.stripe.com.example.com/x"
                if mode == "otheramount":
                    value["amount_usd"] = "999"
                return self.answer(200, value)
            if path.startswith("/v1/billing/top-ups/"):
                value = topup({"test_mode": "test_mode" in query}, status=True)
                if mode == "badmoney":
                    value["credited_usd"] = "26"
                return self.answer(200, value)
            if path == "/v1/activity":
                return self.answer(200, {"items": [job("run")], "next_cursor": CURSOR if "cursor" not in query else None})
            if path.startswith("/v1/retention"):
                return self.answer(200, {"status": "success", "revision": 2, "delete_after_seconds": None, "confirmation": "c" * 64})
            if path == f"/v1/projects/{PRJ}":
                return self.answer(200, {"id": PRJ, "versions": 3})
            if path.endswith("/runs") and "/changes/" not in path:
                glb = b'name="export_glb"' in body
                return self.answer(202, job("run", export_glb=glb and mode != "noglb"))
            if path.endswith("/changes/runs"):
                return self.answer(202, job("staged_run"))
            for suffix, kind in (("/imports", "import"), ("/inspect", "inspect"), ("/check-spec", "check_spec"), ("/render", "render"), ("/diff", "diff"), ("/exports", "export")):
                if path.endswith(suffix) and self.command == "POST":
                    if mode == "wrongjob":
                        return self.answer(202, {**job(kind), "project_id": "prj_" + "9" * 24})
                    if mode == "wrongkind":
                        return self.answer(202, job("other"))
                    return self.answer(202, job(kind))
            if path.endswith("/measure"):
                return self.answer(200, {"metrics": {"volume": 1.0, "faces": 6}})
            if path.endswith(f"/jobs/{JOB}"):
                state["polls"] = state.get("polls", 0) + 1
                if mode == "running":
                    return self.answer(200, job("run", "running"))
                if mode == "second":
                    done = state["polls"] % 2 == 0
                    return self.answer(200, job("run", "succeeded" if done else "running", **({"result_url": "x"} if done else {})))
                if mode == "staged":
                    return self.answer(200, job("staged_run", "succeeded", revision_id=REV))
                if mode == "measure":
                    return self.answer(200, job("run", "succeeded", measure_url="x", version=2))
                if mode == "failedjob":
                    return self.answer(200, job("run", "failed", reason="boom"))
                if mode == "noresult":
                    return self.answer(200, job("run", "succeeded", measure_url="x", version="2"))
                return self.answer(200, job("run", "succeeded", result_url="x", artifact={"project": PRJ, "version": 1, "path": "v1_a b/output.step"}))
            if path.endswith("/result"):
                return self.answer(200, {"geometry_valid": True, "passed": None})
            if path.endswith(f"/changes/{REV}"):
                artifacts = {name: {"available": True, "path": name, "sha256": hashlib.sha256(ARTIFACT).hexdigest(), "size_bytes": len(ARTIFACT)} for name in ("geometry", "source")}
                return self.answer(200, {"revision_id": REV, "project_id": PRJ, "promotion_mode": "staged", "current_advanced": False, "experimental_changes": True, "artifacts": artifacts})
            if "/artifact-info/" in path:
                if mode == "oldhost":
                    return self.answer(404, {"detail": "Not Found"})
                return self.answer(200, {"project_id": PRJ, "revision_id": REV, "kind": path.rsplit("/", 1)[1], "available": mode != "unavailable",
                                         "path": "x", "sha256": hashlib.sha256(ARTIFACT).hexdigest() if mode != "mismatch" else "0" * 64,
                                         "size_bytes": len(ARTIFACT), "experimental_changes": True})
            if "/artifacts/" in path:
                if mode == "artifact-gzip":
                    return self.answer(200, gzip.compress(ARTIFACT), {"Content-Encoding": "gzip"})
                if mode == "artifact-empty":
                    return self.answer(200, b"")
                if mode == "artifact-cut":
                    return self.answer(200, b"abc", length=50)
                if mode == "artifact-declared-large":
                    return self.answer(200, b"abc", length=200 * 1024 * 1024)
                if mode == "artifact-302":
                    return self.answer(302, b"", {"Location": "/elsewhere"})
                return self.answer(200, ARTIFACT, {"Content-Type": "application/octet-stream"})
            return self.answer(404, {"detail": {"reason": "no_route", "message": path}})

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server
