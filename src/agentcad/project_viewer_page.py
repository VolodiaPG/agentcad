"""The viewer's web pages, which the Python package and the native program share.

The originals are in blood/data of the repository. setup.py puts a copy of them into a wheel.
"""

import base64
from pathlib import Path


def _read(folder, name):
    packaged = Path(__file__).with_name("viewer_pages") / name
    original = Path(__file__).parents[2] / "blood" / "data" / folder / name
    return (packaged if packaged.is_file() else original).read_text(encoding="utf-8")


FAVICON_SVG = _read("viewer.texts", "favicon.svg")
FAVICON_DATA_URI = "data:image/svg+xml;base64," + base64.b64encode(FAVICON_SVG.encode("utf-8")).decode("ascii")
# Persistent project shell; model snapshots remain independently usable.
PAGE = _read("viewer.texts", "page.html")
# The template of one model viewer. agentcad.commands.view fills in its placeholders.
VIEWER = _read("viewer.render.texts", "viewer.html")
