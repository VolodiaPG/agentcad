"""Write the viewer's constants that the native CLI embeds, from the Python package.

    PYTHON blood/tools/extract_viewer.py     where PYTHON is the one that parity/reference.sh makes

The pages themselves (viewer.html, page.html and favicon.svg) are originals. Python reads them from data/.
"""
from pathlib import Path

from agentcad import project_viewer as live
from agentcad.commands import feedback
from agentcad.project_viewer_page import FAVICON_DATA_URI

data = Path(__file__).resolve().parent.parent / "data"
for name, text in {
    "viewer.render.texts/favicon_uri.txt": FAVICON_DATA_URI,
    "viewer.texts/feedback_url.txt": feedback._DEFAULT_FEEDBACK_URL,
    "viewer.texts/protocol.txt": str(live.PROTOCOL),
}.items():
    (data / name).write_bytes(text.encode("utf-8"))
