"""Viewer pages hold PNGs as data URIs, and the two programs compress PNGs differently. Each embedded PNG is replaced
by a digest of its pixels, so that the pages compare equal only if the images do. Timings inside a page are set to 0,
as compare.py ignores them in responses.
"""
import base64
import hashlib
import io
import json
import re
import sys

from PIL import Image

CASES = []


def digest(match):
    with Image.open(io.BytesIO(base64.b64decode(match.group(1)))) as image:
        pixels = image.convert("RGB")
        return f"PIXELS:{pixels.width}x{pixels.height}:{hashlib.sha256(pixels.tobytes()).hexdigest()}"


harness = sys.modules["__main__"]
if not getattr(harness.execute, "reads_images", False):
    inner = harness.execute

    def execute(program, case, *rest):
        result, seconds, done = inner(program, case, *rest)
        text = re.sub(r"data:image/png;base64,([A-Za-z0-9+/=]{200,})", digest, json.dumps(result))
        text = re.sub(r'(duration_ms\\": )\d+', r"\g<1>0", text)
        return json.loads(text), seconds, done

    execute.reads_images = True
    execute.normalizes = True
    harness.execute = execute
