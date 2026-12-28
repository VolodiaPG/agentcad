"""`compare.py` for cases whose outputs hold random IDs, hashes of timed files and measured sizes of those.

Each is replaced by a fixed word in both answers, so this shows that the values are there, and not that they are right.

    python rattle/parity/masked_compare.py [CASE_FILE...] [-k TEXT] [--time]
"""
import re

import compare

MASKS = [# The models and images inside a viewer page: the exporters and PNG writers differ. They go first, since their text
         # can hold what looks like an ID.
         (re.compile(r"base64,[A-Za-z0-9+/=]{2000,}"), "base64,*"),
         (re.compile(r"r_[0-9a-f]{32}"), "r_*"), (re.compile(r"p_[0-9a-f]{32}"), "p_*"), (re.compile(r"(?<![0-9a-f])(?:[0-9a-f]{16}|[0-9a-f]{20})(?![0-9a-f])|(?<![0-9a-f])[0-9a-f]{64}(?![0-9a-f])"), "*"),
         (re.compile(r"\d{4}-\d\d-\d\dT[\d:.]+(\+00:00|Z)"), "TIME"),
         (re.compile(r"prepare-\w+"), "prepare-*")]
compare.IGNORED |= {"started_ns", "duration_ms", "elapsed_ms", "heartbeat_ns", "updated_ns", "created_ns", "pid", "committed_at",
                    "recovered_at", "expires_at", "accessed_at", "last_used", "run_token", "launch_deadline", "completed_at", "protected_bytes", "finished_at", "estimated_text_tokens", "estimated_combined_tokens"}


def masked(value):
    if isinstance(value, str):
        for pattern, text in MASKS:
            value = pattern.sub(text, value)
        return value
    if isinstance(value, dict):
        return {masked(k): masked(v) for k, v in value.items()}
    if isinstance(value, list):
        return [masked(v) for v in value]
    return value


def forget(value, key):
    if isinstance(value, dict):
        value.pop(key, None)
    for child in value.values() if isinstance(value, dict) else value if isinstance(value, list) else []:
        forget(child, key)


def named_artifacts(files):
    """A retained artifact's file name is a hash of its path. Name it by what it holds, so that no two collide."""
    names = {}
    for name, content in files.items():
        if name.endswith("/outcome.json") and isinstance(content, dict):
            for artifact in content.get("artifacts", []):
                label = masked(artifact["name"])
                names[artifact["path"]] = f"artifact {label}"
    for path, label in names.items():
        for name in [n for n in files if n.endswith(path)]:
            files[label] = files.pop(name)


execute = compare.execute


def run(*args):
    result, seconds, done = execute(*args)
    named_artifacts(result["files"])
    result = masked(result)
    for name, content in result["files"].items():
        # Retained copies of images and reports: the PNG writers differ, and so do the sizes.
        if "changes/attempts/" in name:
            forget(content, "size_bytes")
    result["removed"] = sorted(result["removed"])
    return result, seconds, done


compare.execute = run
compare.main()
