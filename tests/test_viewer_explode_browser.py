"""The exploded view of the viewer: where the parts go, and that comments, section and overlay still work with it.

`blood/parity/technical_drawings.py` expects the same distances from `agentcad drawing --exploded` for the same model.
"""
import os

import pytest

from agentcad.commands.view import _render_unified


pytestmark = pytest.mark.browser


def _require_playwright():
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1 to run browser smoke tests")
    from playwright.sync_api import sync_playwright

    return sync_playwright


def _box(size, center):
    import trimesh

    return trimesh.creation.box(extents=size, transform=trimesh.transformations.translation_matrix(center))


def _export(scene, path):
    """The CAD model has Z up, and the file has Y up."""
    import trimesh

    scene.apply_transform(trimesh.transformations.rotation_matrix(-1.5707963267948966, [1, 0, 0]))
    path.write_bytes(scene.export(file_type="glb"))
    return path


def _housing(path):
    """An open housing with a board on posts inside, a lid, and two screws with heads."""
    import trimesh

    scene = trimesh.Scene()
    walls = [_box([80, 60, 3], [0, 0, 1.5])]
    walls += [_box([3, 60, 30], [x, 0, 15]) for x in (-38.5, 38.5)]
    walls += [_box([80, 3, 30], [0, y, 15]) for y in (-28.5, 28.5)]
    parts = {"housing": trimesh.util.concatenate(walls), "board": _box([60, 40, 2], [0, 0, 9]), "lid": _box([80, 60, 3], [0, 0, 31.5])}
    for number, x in enumerate((-30, 30), 1):
        parts[f"screw_{number}"] = trimesh.util.concatenate([_box([6, 6, 2], [x, 20, 34]), _box([3, 3, 8], [x, 20, 29])])
    for name, mesh in parts.items():
        scene.add_geometry(mesh, node_name=name, geom_name=name)
    return _export(scene, path), [{"id": name} for name in parts]


def _row(path):
    """Three boxes in a row, which only come apart along X."""
    import trimesh

    scene = trimesh.Scene()
    for i in range(3):
        scene.add_geometry(_box([10, 10, 10], [10 * i, 0, 5]), node_name=f"box_{i}", geom_name=f"box_{i}")
    return _export(scene, path), [{"id": f"box_{i}"} for i in range(3)]


def _open(page, html):
    page.goto(html.as_uri())
    page.wait_for_function("window.agentcadViewer?.debugState().ready", timeout=45_000)


def _explode(page):
    return page.evaluate("window.agentcadViewer.debugState().explode")


@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_explode_button_pulls_the_parts_apart(engine, tmp_path):
    sync_playwright = _require_playwright()
    glb, parts = _housing(tmp_path / "housing.glb")
    html = tmp_path / "viewer.html"
    _render_unified(html, glb, parts=parts)
    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        try:
            _open(page, html)
            page.click("#pause-btn")
            together = page.locator("#canvas").screenshot()
            page.click("#explode-btn")
            assert page.locator("#explode-controls").is_visible()
            assert page.locator("#explode-btn").get_attribute("aria-pressed") == "true"
            layout = _explode(page)["layout"]
            assert layout["axis"] == "z"
            # The board leaves through the open top, and the screws go over the lid.
            assert {name: round(by, 1) for name, by in layout["moved_mm"].items()} == {
                "housing": 0, "board": 26.8, "lid": 26.8, "screw_1": 39.6, "screw_2": 39.6}
            apart = page.locator("#canvas").screenshot()
            assert apart != together

            # The section still cuts the parts at their new places.
            page.click("#section-btn")
            page.wait_for_timeout(100)
            assert page.locator("#canvas").screenshot() != apart
            page.click("#section-close-btn")

            page.click('[data-explode-axis="x"]')
            assert _explode(page)["layout"]["axis"] == "x"
            page.locator("#explode-amount").fill("40")
            assert page.locator("#explode-amount-value").text_content() == "40 %"
            kept = page.evaluate("window.agentcadViewer.captureState()")

            # A rebuild opens a new page, and the parts stay apart in it.
            _open(page, html)
            assert not _explode(page)["enabled"]
            page.evaluate("state => window.agentcadViewer.restoreState(state)", kept)
            assert {k: _explode(page)[k] for k in ("enabled", "axis", "amount")} == {"enabled": True, "axis": "x", "amount": 40}

            page.click("#explode-close-btn")
            assert page.locator("#explode-controls").is_hidden()
            assert _explode(page)["layout"] is None
            assert errors == []
        finally:
            browser.close()


def test_axis_and_modes(tmp_path):
    sync_playwright = _require_playwright()
    row, parts = _row(tmp_path / "row.glb")
    single, _ = _row(tmp_path / "single.glb")
    html, alone = tmp_path / "compare.html", tmp_path / "alone.html"
    _render_unified(html, row, single, label_a="v1", label_b="v2", parts=parts, parts_model="b", previous_parts=parts, default_mode="single-b")
    import trimesh

    one = trimesh.Scene()
    one.add_geometry(_box([10, 10, 10], [0, 0, 5]), node_name="box", geom_name="box")
    _render_unified(alone, _export(one, tmp_path / "one.glb"), parts=[{"id": "box"}])
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(headless=True)
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        try:
            _open(page, alone)
            assert page.locator("#explode-btn").is_hidden()
            _open(page, html)
            page.click("#explode-btn")
            layout = _explode(page)["layout"]
            assert (layout["axis"], [round(by, 2) for by in layout["moved_mm"].values()]) == ("x", [0, 1.8, 3.6])
            # Overlay compares places, so the parts are together there.
            page.click("#btn-overlay")
            assert page.locator("#explode-btn").is_hidden() and page.locator("#explode-controls").is_hidden()
            assert not _explode(page)["active"]
            page.click("#btn-side")
            assert _explode(page)["active"] and page.locator("#explode-controls").is_visible()
        finally:
            browser.close()
