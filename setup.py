"""Puts the viewer's web pages into the wheel. pyproject.toml has everything else.

The originals are in blood/data, outside the Python package, because the native program shares them.
"""

from pathlib import Path

from setuptools import setup
from setuptools.command.build_py import build_py

PAGES = [
    "blood/data/viewer.render.texts/viewer.html",
    "blood/data/viewer.texts/favicon.svg",
    "blood/data/viewer.texts/page.html",
]


class BuildWithPages(build_py):
    def run(self):
        super().run()
        # An editable install reads the originals.
        if self.editable_mode:
            return
        target = Path(self.build_lib) / "agentcad" / "viewer_pages"
        self.mkpath(str(target))
        for page in PAGES:
            self.copy_file(page, str(target / Path(page).name))


setup(cmdclass={"build_py": BuildWithPages})
