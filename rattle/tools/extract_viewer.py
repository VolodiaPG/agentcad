"""Write the viewer templates that the native CLI embeds, from the Python package.

    python rattle/tools/extract_viewer.py
"""
from pathlib import Path

from agentcad import project_viewer as live
from agentcad.commands import feedback, view
from agentcad.project_viewer_page import FAVICON_DATA_URI, FAVICON_SVG, PAGE

data = Path(__file__).resolve().parent.parent / "src" / "viewer" / "data"
data.mkdir(parents=True, exist_ok=True)
for name, text in {
    "viewer.html": view._HTML_UNIFIED,
    "page.html": PAGE,
    "favicon.svg": FAVICON_SVG,
    "favicon_uri.txt": FAVICON_DATA_URI,
    "feedback_url.txt": feedback._DEFAULT_FEEDBACK_URL,
    "protocol.txt": str(live.PROTOCOL),
}.items():
    (data / name).write_bytes(text.encode("utf-8"))
