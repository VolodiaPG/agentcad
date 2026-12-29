"""Write the viewer templates that the native CLI embeds, from the Python package.

    python blood/tools/extract_viewer.py
"""
from pathlib import Path

from agentcad import project_viewer as live
from agentcad.commands import feedback, view
from agentcad.project_viewer_page import FAVICON_DATA_URI, FAVICON_SVG, PAGE

data = Path(__file__).resolve().parent.parent / "data"
for name, text in {
    "viewer.render.texts/viewer.html": view._HTML_UNIFIED,
    "viewer.texts/page.html": PAGE,
    "viewer.texts/favicon.svg": FAVICON_SVG,
    "viewer.render.texts/favicon_uri.txt": FAVICON_DATA_URI,
    "viewer.texts/feedback_url.txt": feedback._DEFAULT_FEEDBACK_URL,
    "viewer.texts/protocol.txt": str(live.PROTOCOL),
}.items():
    (data / name).write_bytes(text.encode("utf-8"))
