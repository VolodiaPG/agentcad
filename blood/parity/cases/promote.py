from projects import empty, fresh, plain_stage, plain_stage_configured, retained

X = "--experimental-changes"
# A new promotion seals new random and timed records.
# finished_at is the clock of the viewer record.
NEW = ["finished_at", "content_sha256", "check_receipt_sha256", "request_sha256", "project_id", "recovered_at"]
CASES = [
    {"name": "needs-flag", "setup": retained, "argv": ["promote", "x", "--idempotency-key", "k"]},
    {"name": "no-key", "setup": retained, "argv": ["promote", "{again}", X]},
    {"name": "no-revision", "setup": retained, "argv": ["promote", "--idempotency-key", "k", X]},
    {"name": "no-project", "setup": empty, "argv": ["promote", "x", "--idempotency-key", "k", X]},
    {"name": "unknown-key", "setup": retained, "argv": ["promote", "--status", "--idempotency-key", "zz", X]},
    {"name": "status", "setup": retained, "argv": ["promote", "--status", "--idempotency-key", "key-1", X]},
    {"name": "status-refused", "setup": retained, "argv": ["promote", "--status", "--idempotency-key", "key-2", X]},
    {"name": "status-other", "setup": retained, "argv": ["promote", "{again}", "--status", "--idempotency-key", "key-1", X]},
    {"name": "replay", "setup": retained, "argv": ["promote", "{staged}", "--idempotency-key", "key-1", X]},
    {"name": "replay-refused", "setup": retained, "argv": ["promote", "{wrong}", "--idempotency-key", "key-2", X]},
    {"name": "conflict", "setup": retained, "argv": ["promote", "{again}", "--idempotency-key", "key-1", X]},
    {"name": "bad-revision", "setup": retained, "argv": ["promote", "abc", "--idempotency-key", "k", X]},
    {"name": "bad-target", "setup": retained, "argv": ["promote", "{again}", "--idempotency-key", "k", "--target", "robot", X]},
    {"name": "long-key", "setup": retained, "argv": ["promote", "{again}", "--idempotency-key", "k" * 201, X]},
    {"name": "superseded", "setup": retained, "argv": ["promote", "{wrong}", "--idempotency-key", "k3", X], "ignore": NEW},
    {"name": "accept", "setup": retained, "argv": ["promote", "{again}", "--idempotency-key", "k4", X], "ignore": NEW},
    {"name": "accept-plain", "setup": plain_stage, "argv": ["promote", "{staged}", "--idempotency-key", "k5", X], "ignore": NEW},
    {"name": "accept-configured", "setup": plain_stage_configured, "argv": ["promote", "{staged}", "--idempotency-key", "k6", X], "ignore": NEW},
]
