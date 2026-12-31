"""Browser verification for PR 3 viewer UX fixes (#331, #330, #329)."""
from __future__ import annotations

import json
import math
import os
from pathlib import Path

import pytest
from build123d import Box, export_step

from agentcad import project_viewer as live
from agentcad.cli import cli


def _invoke(runner, *args, code=0):
    result = runner.invoke(cli, list(args))
    assert result.exit_code == code, (result.stdout, result.exception)
    return json.loads(result.stdout)


def _wait_for_active_frame(page, timeout=60_000):
    page.wait_for_function(
        "() => { const f = document.querySelector('#frames iframe:not(.pending)'); "
        "return Boolean(f && f.contentWindow && f.contentWindow.agentcadViewer?.debugState()?.ready === true); }",
        timeout=timeout,
    )
    handle = page.locator("#frames iframe:not(.pending)").element_handle()
    assert handle is not None
    frame = handle.content_frame()
    assert frame is not None
    return frame


def _boxes_overlap(a: dict, b: dict, tol: float = 1.0) -> bool:
    if not a or not b or a["width"] <= 0 or a["height"] <= 0 or b["width"] <= 0 or b["height"] <= 0:
        return False
    return not (
        a["x"] + a["width"] <= b["x"] + tol
        or b["x"] + b["width"] <= a["x"] + tol
        or a["y"] + a["height"] <= b["y"] + tol
        or b["y"] + b["height"] <= a["y"] + tol
    )


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_overlay_surface_pinning_matrix(engine, runner, isolated_dir, monkeypatch):
    """#331: Overlay mode supports surface pinning with Previous/Current target selection,
    visibility rules, exact CAD coordinate binding, preserved comparison state, and Both scope."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    from playwright.sync_api import sync_playwright

    monkeypatch.setenv("AGENTCAD_VIEWER_HOME", str(isolated_dir / "runtime"))
    _invoke(runner, "init", "--name", "overlay-pin-smoke", "--no-agent-setup")
    (isolated_dir / "assembly.py").write_text(
        'show_object(Box(40, 30, 8), id="base", name="Base")\n'
        'show_object(Pos(0, 0, 8) * Box(14, 14, 8), id="lid", name="Lid")\n'
    )
    _invoke(runner, "run", "assembly.py", "--label", "v1-base", "--no-preview", "--no-diff", "--no-daemon")
    (isolated_dir / "assembly.py").write_text(
        'show_object(Box(40, 30, 8), id="base", name="Base")\n'
        'show_object(Pos(0, 0, 8) * Box(18, 18, 12), id="lid", name="Lid")\n'
    )
    v2 = _invoke(runner, "run", "assembly.py", "--label", "v2-tall-lid", "--no-preview", "--no-daemon")

    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        page = browser.new_page(viewport={"width": 1400, "height": 900})
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        try:
            page.goto(v2["project_viewer"]["url"])
            frame = _wait_for_active_frame(page)
            frame.click("#pause-btn")

            # Verify exact CAD coordinate match between single-b and overlay Current clicks.
            frame.click("#btn-single-b")
            frame.click("#comment-toggle-btn")
            frame.click("#new-comment-btn")
            box = frame.locator("#canvas").bounding_box()
            cx, cy = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
            page.mouse.click(cx, cy)
            frame.locator("#comment-composer.open").wait_for(timeout=10_000)
            single_b_point = frame.evaluate("window.agentcadViewer.reviewDebugState().pending_anchor.point_mm")
            frame.click("#cancel-comment-btn")

            # Enter Overlay mode and customize opacity sliders.
            frame.click("#btn-overlay")
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            frame.locator("#opacity-a").fill("45")
            frame.locator("#opacity-a").dispatch_event("input")
            frame.locator("#opacity-b").fill("85")
            frame.locator("#opacity-b").dispatch_event("input")
            cam_before = frame.evaluate("window.agentcadViewer.debugState().camera")

            # 1. Both visible: default pin target is Current (b); exact point_mm matches single-b.
            frame.click("#new-comment-btn")
            frame.locator("#overlay-pin-target").wait_for(state="visible", timeout=5_000)
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().overlay_pin_target") == "b"
            assert frame.locator("#overlay-target-a").text_content() == "Previous"
            assert frame.locator("#overlay-target-b").text_content() == "Current"
            page.mouse.click(cx, cy)
            frame.locator("#comment-composer.open").wait_for(timeout=10_000)
            overlay_b_point = frame.evaluate("window.agentcadViewer.reviewDebugState().pending_anchor.point_mm")
            assert math.dist(single_b_point, overlay_b_point) < 0.05

            frame.fill("#comment-text", "Overlay current pin")
            frame.click("#send-comment-btn")
            frame.wait_for_function("() => window.agentcadViewer.reviewDebugState().comments.length === 1", timeout=10_000)
            # Comparison context preserved after save.
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            assert frame.locator("#opacity-a").input_value() == "45"
            assert frame.locator("#opacity-b").input_value() == "85"
            assert math.dist(frame.evaluate("window.agentcadViewer.debugState().camera").get("position"), cam_before["position"]) < 1e-2
            c1 = frame.evaluate("window.agentcadViewer.reviewDebugState().comments[0]")
            assert c1["source_version"] == 2
            assert c1["target"]["source_model"] == "b"
            assert c1["view"]["mode"] == "overlay"

            # 2. Switch target to Previous (a) before placing.
            frame.click("#new-comment-btn")
            frame.click("#overlay-target-a")
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().overlay_pin_target") == "a"
            page.mouse.click(cx, cy)
            frame.locator("#comment-composer.open").wait_for(timeout=10_000)
            frame.fill("#comment-text", "Overlay previous pin")
            frame.click("#send-comment-btn")
            frame.wait_for_function("() => window.agentcadViewer.reviewDebugState().comments.length === 2", timeout=10_000)
            c2 = frame.evaluate("window.agentcadViewer.reviewDebugState().comments[1]")
            assert c2["source_version"] == 1
            assert c2["target"]["source_model"] == "a"

            # 3. Only Previous visible: auto-targets Previous and disables Current target button.
            frame.uncheck("#visible-b")
            frame.click("#new-comment-btn")
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().overlay_pin_target") == "a"
            assert frame.locator("#overlay-target-b").is_disabled()
            page.keyboard.press("Escape")
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            assert not frame.locator("#visible-b").is_checked()

            # 4. Both hidden: actionable status, does not open composer or mention A/B jargon.
            frame.uncheck("#visible-a")
            frame.click("#new-comment-btn")
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().overlay_pin_target") is None
            page.mouse.click(cx, cy)
            assert frame.locator("#comment-composer.open").count() == 0
            status_text = frame.locator("#comment-status").text_content() or ""
            assert "Show Previous or Current in Overlay controls" in status_text
            assert "A or B" not in status_text
            page.keyboard.press("Escape")

            # 5. Re-enable both, place a pin with Both scope, then verify 0% opacity hiding
            # and clicking saved Overlay comments restores hidden / 0%-opacity targets.
            frame.check("#visible-a")
            frame.check("#visible-b")
            frame.click("#new-comment-btn")
            page.mouse.click(cx, cy)
            frame.locator("#comment-composer.open").wait_for(timeout=10_000)
            frame.click('[data-comment-scope="both"]')
            frame.fill("#comment-text", "Compare lid height increase")
            frame.click("#send-comment-btn")
            frame.wait_for_function("() => window.agentcadViewer.reviewDebugState().comments.length === 3", timeout=10_000)
            c3 = frame.evaluate("window.agentcadViewer.reviewDebugState().comments[2]")
            assert c3["target"]["scope"] == "both"
            assert c3["target"]["model"] == "both"
            assert c3["target"]["source_model"] in {"a", "b"}
            assert c3["source_version"] in {1, 2}

            # Setting Current opacity to 0% must hide C1's pin in Overlay mode.
            pin_c1 = frame.locator('.comment-pin[data-comment-id="C1"]')
            pin_c2 = frame.locator('.comment-pin[data-comment-id="C2"]')
            assert pin_c1.is_visible()
            assert pin_c2.is_visible()
            frame.locator("#opacity-b").fill("0")
            frame.locator("#opacity-b").dispatch_event("input")
            assert pin_c1.is_hidden()
            assert pin_c2.is_visible()

            # Clicking C1 while Current is unchecked and at 0% opacity must restore Current & show pin.
            frame.uncheck("#visible-b")
            frame.locator('.comment-row[data-comment-id="C1"]').click()
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            assert frame.locator("#visible-b").is_checked()
            assert int(frame.locator("#opacity-b").input_value()) > 0
            assert pin_c1.is_visible()

            # Clicking Both-scoped C3 while Previous is at 0% opacity restores Previous too.
            frame.locator("#opacity-a").fill("0")
            frame.locator("#opacity-a").dispatch_event("input")
            assert pin_c2.is_hidden()
            frame.locator('.comment-row[data-comment-id="C3"]').click()
            assert frame.locator("#visible-a").is_checked()
            assert int(frame.locator("#opacity-a").input_value()) > 0
            assert frame.locator("#visible-b").is_checked()
            assert int(frame.locator("#opacity-b").input_value()) > 0
            assert pin_c2.is_visible()

            # Switching away and clicking saved Overlay comment C1 restores Overlay mode.
            frame.click("#btn-single-a")
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "single-a"
            frame.locator('.comment-row[data-comment-id="C1"]').click()
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            assert not errors
        finally:
            browser.close()
            live.stop_service()


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_topbar_non_overlap_and_spec_panel_dismissal(engine, runner, isolated_dir, monkeypatch):
    """#330 + #329: Coordinated wrapping topbar never overlaps long retained revision labels,
    floating panels, or placement HUD across desktop and narrow viewports; #spec-panel closes
    cleanly via Close button, active toolbar toggle, and Escape while preserving camera & receipt."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    from playwright.sync_api import sync_playwright

    monkeypatch.setenv("AGENTCAD_VIEWER_HOME", str(isolated_dir / "runtime"))
    _invoke(runner, "init", "--name", "ux-layout-smoke", "--no-agent-setup")
    (isolated_dir / "part.py").write_text(
        'show_object(Box(30, 20, 8), id="base", name="Base")\n'
        'show_object(Pos(0, 0, 8) * Box(12, 12, 8), id="lid", name="Lid")\n'
    )
    acc = _invoke(
        runner, "run", "part.py", "--label", "accepted-base",
        "--no-preview", "--no-diff", "--no-daemon", "--experimental-changes",
    )
    accepted_rev = acc["change"]["revision_id"]
    (isolated_dir / "part.py").write_text(
        'show_object(Box(34, 22, 8), id="base", name="Base")\n'
        'show_object(Pos(0, 0, 8) * Box(14, 14, 10), id="lid", name="Lid")\n'
    )
    staged = _invoke(
        runner, "run", "part.py", "--label", "staged-candidate", "--stage",
        "--no-preview", "--no-diff", "--no-daemon", "--experimental-changes",
    )
    staged_rev = staged["change"]["revision_id"]
    viewed = _invoke(runner, "view", staged_rev, "--experimental-changes", "--no-open")

    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        page = browser.new_page(viewport={"width": 1400, "height": 900})
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        try:
            page.goto(viewed["url"])
            frame = _wait_for_active_frame(page)
            frame.locator("#spec-panel").wait_for(state="visible", timeout=15_000)

            # #329: Accessible Close button, aria-expanded/pressed, immutable receipt, camera preserved.
            close_btn = frame.get_by_role("button", name="Close Change checks")
            assert close_btn.is_visible()
            assert frame.locator("#btn-spec").get_attribute("aria-expanded") == "true"
            assert frame.locator("#btn-spec").get_attribute("aria-pressed") == "true"

            frame.click("#pause-btn")
            cam_open = frame.evaluate("window.agentcadViewer.debugState().camera")
            receipt_text = frame.locator("#spec-panel .scroll").inner_text()

            # #330: Check topbar non-overlap across desktop and narrow viewports with drawers open/closed.
            assert frame.locator("#label-left").get_attribute("data-full-label") == f"Retained · {staged_rev}"
            assert frame.locator("#label-left").get_attribute("title") == f"Retained · {staged_rev}"
            assert frame.locator("#label-left-copy").is_visible()

            for width, height in ((1400, 900), (1370, 900), (900, 700), (640, 700)):
                page.set_viewport_size({"width": width, "height": height})
                frame.wait_for_timeout(120)
                label_box = frame.locator("#label-left").bounding_box()
                modes_box = frame.locator("#modes").bounding_box()
                assert not _boxes_overlap(label_box, modes_box), f"Overlap at {width}x{height}: {label_box} vs {modes_box}"
                assert modes_box["x"] >= 0 and modes_box["x"] + modes_box["width"] <= width + 1

            page.set_viewport_size({"width": 1400, "height": 900})
            frame.wait_for_timeout(100)

            # Close via Close button -> unobstructed single-a 3D view with preserved camera.
            close_btn.click()
            assert frame.locator("#spec-panel").is_hidden()
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "single-a"
            assert frame.locator("#btn-spec").get_attribute("aria-expanded") == "false"
            cam_closed = frame.evaluate("window.agentcadViewer.debugState().camera")
            assert math.dist(cam_open["position"], cam_closed["position"]) < 1e-3

            # Reopen via #btn-spec -> exact same receipt, accepted revision unchanged.
            frame.click("#btn-spec")
            assert frame.locator("#spec-panel").is_visible()
            assert frame.locator("#spec-panel .scroll").inner_text() == receipt_text

            # Close via active #btn-spec toggle.
            frame.click("#btn-spec")
            assert frame.locator("#spec-panel").is_hidden()

            # Reopen, test Escape priority with comment placement, then Escape closes #spec-panel.
            frame.click("#btn-spec")
            assert frame.locator("#spec-panel").is_visible()
            frame.click("#comment-toggle-btn")
            frame.click("#new-comment-btn")
            assert frame.locator("#comment-placement-hud").is_visible()
            # Ensure HUD doesn't overlap #viewer-topbar even with both drawers open.
            assert not _boxes_overlap(
                frame.locator("#viewer-topbar").bounding_box(),
                frame.locator("#comment-placement-hud").bounding_box(),
            )
            # First Escape cancels placement only; #spec-panel stays open.
            page.keyboard.press("Escape")
            assert frame.locator("#comment-placement-hud").is_hidden()
            assert frame.locator("#spec-panel").is_visible()
            # Second Escape closes #spec-panel.
            page.keyboard.press("Escape")
            assert frame.locator("#spec-panel").is_hidden()

            # Verify acceptance was never mutated by opening/closing checks.
            status = _invoke(runner, "viewer", "status", "--experimental-changes")
            assert status["accepted"]["revision_id"] == accepted_rev

            # Also verify non-overlap in Overlay + Side-by-side + Part-controls on a 2-version viewer.
            std_dir = isolated_dir.parent / f"{isolated_dir.name}_std"
            std_dir.mkdir(exist_ok=True)
            monkeypatch.chdir(std_dir)
            _invoke(runner, "init", "--name", "std-layout-smoke", "--no-agent-setup")
            (std_dir / "two.py").write_text(
                'show_object(Box(30, 20, 6), id="base", name="Base")\n'
                'show_object(Pos(0, 0, 6) * Box(12, 12, 8), id="lid", name="Lid")\n'
            )
            _invoke(runner, "run", "two.py", "--label", "very-long-previous-version-label-001", "--no-preview", "--no-diff", "--no-daemon")
            (std_dir / "two.py").write_text(
                'show_object(Box(34, 22, 6), id="base", name="Base")\n'
                'show_object(Pos(0, 0, 6) * Box(15, 15, 10), id="lid", name="Lid")\n'
            )
            v2 = _invoke(runner, "run", "two.py", "--label", "very-long-current-version-label-002", "--no-preview", "--no-daemon")
            page.goto(v2["project_viewer"]["url"])
            frame = _wait_for_active_frame(page)

            # Verify #modes stays anchored top-right (no horizontal jump) when #label-left hides,
            # and #label-left hugs its text rather than stretching across the topbar.
            page.set_viewport_size({"width": 1400, "height": 900})
            frame.click("#btn-single-b")
            frame.wait_for_timeout(100)
            modes_x_single = frame.locator("#modes").bounding_box()["x"]
            label_box = frame.locator("#label-left").bounding_box()
            assert label_box["width"] < 480, f"#label-left stretched too wide: {label_box}"
            for btn in ("#btn-overlay", "#btn-parts", "#btn-agent", "#btn-side", "#btn-single-b"):
                frame.click(btn)
                frame.wait_for_timeout(80)
                modes_x = frame.locator("#modes").bounding_box()["x"]
                assert abs(modes_x - modes_x_single) < 2.0, f"#modes jumped on {btn}: {modes_x_single} -> {modes_x}"

            for width, height in ((1500, 900), (1450, 900), (1400, 900), (1370, 900), (900, 700), (640, 700)):
                page.set_viewport_size({"width": width, "height": height})
                frame.click("#btn-side")
                frame.wait_for_timeout(100)
                modes_box = frame.locator("#modes").bounding_box()
                left_box = frame.locator("#label-left").bounding_box()
                right_box = frame.locator("#label-right").bounding_box()
                assert not _boxes_overlap(modes_box, left_box), f"side modes/left overlap at {width}x{height}"
                assert not _boxes_overlap(modes_box, right_box), f"side modes/right overlap at {width}x{height}"
                assert not _boxes_overlap(left_box, right_box), f"side left/right overlap at {width}x{height}"

                frame.click("#btn-overlay")
                if not frame.evaluate("window.agentcadViewer.debugState().comments_open"):
                    frame.click("#comment-toggle-btn")
                frame.click("#new-comment-btn")
                frame.wait_for_timeout(120)
                modes_box = frame.locator("#modes").bounding_box()
                ov_box = frame.locator("#overlay-controls").bounding_box()
                hud_box = frame.locator("#comment-placement-hud").bounding_box()
                assert not _boxes_overlap(modes_box, ov_box), f"overlay modes/controls overlap at {width}x{height}"
                assert not _boxes_overlap(modes_box, hud_box), f"overlay modes/hud overlap at {width}x{height}"
                assert not _boxes_overlap(ov_box, hud_box), f"overlay controls/hud overlap at {width}x{height}: {ov_box} vs {hud_box}"
                page.keyboard.press("Escape")

                frame.click("#btn-single-b")
                frame.click("#new-comment-btn")
                frame.wait_for_timeout(120)
                modes_box = frame.locator("#modes").bounding_box()
                label_box = frame.locator("#label-left").bounding_box()
                parts_box = frame.locator("#part-controls").bounding_box()
                hud_box = frame.locator("#comment-placement-hud").bounding_box()
                tools_box = frame.locator("#viewer-tools").bounding_box()
                assert not _boxes_overlap(modes_box, label_box), f"single modes/label overlap at {width}x{height}"
                assert not _boxes_overlap(modes_box, parts_box), f"single modes/parts overlap at {width}x{height}"
                assert not _boxes_overlap(label_box, parts_box), f"single label/parts overlap at {width}x{height}"
                assert not _boxes_overlap(parts_box, hud_box), f"single parts/hud overlap at {width}x{height}: {parts_box} vs {hud_box}"
                assert not _boxes_overlap(modes_box, hud_box), f"single modes/hud overlap at {width}x{height}"
                assert not _boxes_overlap(parts_box, tools_box), f"single parts/tools overlap at {width}x{height}"
                page.keyboard.press("Escape")
                frame.wait_for_timeout(80)
                parts_after = frame.locator("#part-controls").bounding_box()
                assert parts_after["y"] <= parts_box["y"] + 1

            assert not errors
        finally:
            browser.close()
            live.stop_service()


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_overlay_unnamed_previous_and_two_file_spec_close(engine, runner, isolated_dir, monkeypatch):
    """Regressions for PR #337 review:
    - Pinning Previous in Overlay when Previous is an unnamed STEP (and Current has named parts)
      leaves part_id=None instead of assigning a Current-only part_id that turns the pin Unplaced.
    - Closing #spec-panel on a 2-file --measure view stays on Model A (single-a) instead of
      swapping to Model B (single-b), and reopening preserves the selected review row."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    from build123d import Cylinder, Pos
    from playwright.sync_api import sync_playwright

    monkeypatch.setenv("AGENTCAD_VIEWER_HOME", str(isolated_dir / "runtime"))
    _invoke(runner, "init", "--name", "mismatched-parts-smoke", "--no-agent-setup")
    (isolated_dir / "named.py").write_text(
        'show_object(Box(36, 26, 8), id="base", name="Base")\n'
        'show_object(Pos(0, 0, 8) * Box(16, 16, 10), id="lid", name="Lid")\n'
    )
    v1 = _invoke(runner, "run", "named.py", "--label", "named-v1", "--no-preview", "--no-diff", "--no-daemon")
    named_step = str(isolated_dir / v1["outputs"]["step"])

    raw_a = isolated_dir / "raw_a.step"
    export_step(Box(36, 26, 8), str(raw_a))

    # Build a single-file model with two cylindrical holes so --measure yields multiple check rows.
    holed_step = isolated_dir / "holed.step"
    holed = Box(40, 30, 8) - Pos(-8, 0, 0) * Cylinder(3, 12) - Pos(8, 0, 0) * Cylinder(4, 12)
    export_step(holed, str(holed_step))

    overlay_view = _invoke(runner, "view", str(raw_a), named_step, "--overlay", "--no-open")

    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        page = browser.new_page(viewport={"width": 1400, "height": 900})
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        try:
            # 1. Overlay with unnamed raw_a.step (Previous) vs named_v1 (Current).
            page.goto(overlay_view["url"])
            frame = _wait_for_active_frame(page)
            frame.click("#pause-btn")
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "overlay"
            frame.click("#comment-toggle-btn")
            frame.click("#new-comment-btn")
            frame.click("#overlay-target-a")
            box = frame.locator("#canvas").bounding_box()
            page.mouse.click(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2)
            frame.locator("#comment-composer.open").wait_for(timeout=10_000)
            assert frame.locator("#comment-part-field").is_hidden()
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().pending_anchor.part_id") is None
            frame.fill("#comment-text", "Pin on unnamed Previous STEP")
            frame.click("#send-comment-btn")
            frame.wait_for_function("() => window.agentcadViewer.reviewDebugState().comments.length === 1", timeout=10_000)
            c1 = frame.evaluate("window.agentcadViewer.reviewDebugState().comments[0]")
            assert c1["target"]["part_id"] is None
            assert c1["target"]["source_model"] == "a"
            assert frame.locator(".comment-unplaced").count() == 0
            assert frame.locator('.comment-pin[data-comment-id="C1"]').is_visible()

            # 2. Two-file --measure view opens in spec mode on Model A.
            measure_view = _invoke(runner, "view", str(holed_step), str(raw_a), "--measure", "--no-open")
            page.goto(measure_view["url"])
            frame = _wait_for_active_frame(page)
            frame.locator("#spec-panel").wait_for(state="visible", timeout=15_000)
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "spec"
            rows = frame.locator("#spec-panel .review-row")
            assert rows.count() >= 2, f"Expected >= 2 measure rows, got {rows.count()}"
            rows.nth(1).click()
            assert "active" in (rows.nth(1).get_attribute("class") or "")

            # Closing #spec-panel must keep Model A (single-a), not swap to Model B (single-b).
            frame.click("#close-spec-btn")
            assert frame.locator("#spec-panel").is_hidden()
            assert frame.evaluate("window.agentcadViewer.debugState().mode") == "single-a"

            # Reopening #spec-panel must preserve row 1's active selection.
            frame.click("#btn-spec")
            assert frame.locator("#spec-panel").is_visible()
            assert "active" in (rows.nth(1).get_attribute("class") or "")

            assert not errors
        finally:
            browser.close()
            live.stop_service()


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_phone_layout_keeps_the_model_in_view(engine, runner, isolated_dir, monkeypatch):
    """On a phone in portrait the panels are sheets under the model, never on top of it."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    from playwright.sync_api import sync_playwright

    monkeypatch.setenv("AGENTCAD_VIEWER_HOME", str(isolated_dir / "runtime"))
    _invoke(runner, "init", "--name", "phone-smoke", "--no-agent-setup")
    script = isolated_dir / "assembly.py"
    for label, height, options in (("v1-base", 8, ["--no-diff"]), ("v2-base", 12, [])):
        script.write_text(
            'show_object(Box(40, 30, 8), id="base", name="Base")\n'
            f'show_object(Pos(0, 0, 8) * Box(14, 14, {height}), id="lid", name="Lid")\n'
        )
        built = _invoke(runner, "run", "assembly.py", "--label", label, "--no-preview", "--no-daemon", *options)

    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        context = browser.new_context(viewport={"width": 360, "height": 707}, is_mobile=True, has_touch=True)
        page = context.new_page()
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        try:
            page.goto(built["project_viewer"]["url"])
            frame = _wait_for_active_frame(page)

            def box(selector):
                return frame.locator(selector).bounding_box()

            def settle():
                frame.wait_for_timeout(150)

            def assert_canvas_ends_at(selector):
                canvas, sheet = box("#canvas"), box(selector)
                assert canvas["width"] == 360
                assert canvas["y"] + canvas["height"] == pytest.approx(sheet["y"], abs=1.5)

            # The shell shows the status, and the menu holds the other items.
            assert "Up to date" in page.locator("#status").inner_text()
            assert page.locator("#feedback-toggle").is_hidden()
            page.tap("#menu-toggle")
            assert page.locator("#feedback-toggle").is_visible()
            assert page.locator("#snapshot").is_visible()
            page.touchscreen.tap(180, 600)
            assert page.locator("#feedback-toggle").is_hidden()

            # The part list starts closed, so the model gets most of the screen.
            frame.tap("#btn-single-b")
            _tap_more(frame, "pause-btn")
            settle()
            assert frame.locator("#part-control-rows").is_hidden()
            assert box("#canvas")["height"] > 707 * 0.6
            assert_canvas_ends_at("#part-controls")
            assert box("#modes")["height"] < 50
            closed = frame.evaluate("window.agentcadViewer.captureState()")

            frame.tap("#part-sheet-toggle")
            settle()
            assert frame.locator("#part-sheet-toggle").get_attribute("aria-expanded") == "true"
            assert_canvas_ends_at("#part-controls")
            assert not _boxes_overlap(box("#part-controls"), box("#viewer-tools"))
            frame.tap('#part-controls [data-part-id="lid"] [data-action="hide"]')
            opened = frame.evaluate("window.agentcadViewer.captureState()")
            assert opened["partsOpen"] is True and opened["hidden"] == ["lid"]

            # A rebuild restores the open sheet and the same camera, and closing the sheet returns the first view.
            frame.tap("#part-sheet-toggle")
            settle()
            again = frame.evaluate("window.agentcadViewer.captureState()")
            assert math.dist(again["position"], closed["position"]) < 1e-3
            frame.evaluate("saved => window.agentcadViewer.restoreState(saved)", {**opened, "hidden": []})
            settle()
            restored = frame.evaluate("window.agentcadViewer.captureState()")
            assert restored["partsOpen"] is True
            assert math.dist(restored["position"], opened["position"]) < 1e-3
            frame.tap("#part-sheet-toggle")

            # Previous is above Current, and a tap in the lower half pins Current.
            frame.tap("#btn-side")
            settle()
            canvas = box("#canvas")
            middle = canvas["y"] + canvas["height"] / 2
            assert box("#label-left")["y"] < middle < box("#label-right")["y"]
            frame.tap("#comment-toggle-btn")
            settle()
            assert box("#comments-panel")["width"] == 360
            assert_canvas_ends_at("#comments-panel")
            frame.tap("#new-comment-btn")
            settle()
            assert not _boxes_overlap(box("#comment-placement-hud"), box("#modes"))
            frame.tap("#cancel-placement-btn")
            assert frame.evaluate("window.agentcadViewer.reviewDebugState().placement") is None
            for role, share in (("a", 0.25), ("b", 0.75)):
                frame.tap("#new-comment-btn")
                settle()
                canvas = box("#canvas")
                page.touchscreen.tap(180, canvas["y"] + canvas["height"] * share)
                settle()
                assert frame.evaluate("window.agentcadViewer.reviewDebugState().pending_anchor?.role") == role
                canvas, target = box("#canvas"), box("#comment-target-preview")
                assert target["y"] + target["height"] / 2 == pytest.approx(
                    canvas["y"] + canvas["height"] * share, abs=canvas["height"] * 0.1)
                assert_canvas_ends_at("#comments-panel")
                frame.tap("#cancel-comment-btn")
            assert not errors
        finally:
            browser.close()
            live.stop_service()


def _tap_more(frame, button):
    frame.tap("#more-btn")
    frame.tap(f'#more-menu [data-for="{button}"]')


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_phone_reaches_every_tool_and_view(engine, tmp_path):
    """Nothing is cut off at the edge of a phone: each button is in a bar or in "More"."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    import trimesh
    from playwright.sync_api import sync_playwright

    from agentcad.commands.view import _render_unified

    scene = trimesh.Scene()
    for i, name in enumerate(("base", "lid")):
        scene.add_geometry(trimesh.creation.box(extents=[20, 5, 10], transform=trimesh.transformations.translation_matrix([0, 5 * i, 0])),
                           node_name=name, geom_name=name)
    glb = tmp_path / "model.glb"
    glb.write_bytes(scene.export(file_type="glb"))
    html = tmp_path / "viewer.html"
    _render_unified(html, glb, glb, parts=[{"id": "base"}, {"id": "lid"}], parts_model="b", default_mode="single-b")
    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        errors = []
        try:
            for width, height in ((320, 568), (390, 844)):
                page = browser.new_context(viewport={"width": width, "height": height}, is_mobile=True, has_touch=True).new_page()
                page.on("pageerror", lambda err: errors.append(str(err)))
                page.goto(html.as_uri())
                page.wait_for_function("window.agentcadViewer?.debugState().ready", timeout=45_000)
                bars = page.evaluate("""[...document.querySelectorAll('#modes button, #viewer-tools button')]
                    .map(b => [b.id, b.getBoundingClientRect()]).filter(([, r]) => r.width)
                    .map(([id, r]) => [id, r.left, r.right, r.width, r.height])""")
                for name, left, right, *size in bars:
                    assert left >= 0 and right <= width and min(size) >= 44, name
                in_bars = {bar[0] for bar in bars}
                assert {"section-btn", "explode-btn", "comment-toggle-btn", "more-btn"} <= in_bars

                page.tap("#more-btn")
                menu = page.locator("#more-menu")
                assert menu.is_visible()
                in_menu = set(menu.locator("[data-for]").evaluate_all("all => all.map(item => item.dataset.for)"))
                every = set(page.evaluate("[...document.querySelectorAll('#modes button, #viewer-tools button:not([hidden])')].map(b => b.id)"))
                assert in_bars | in_menu == every
                # A view without data says why, and a tap on it does nothing.
                spec = menu.locator('[data-for="btn-spec"]')
                assert spec.get_attribute("aria-disabled") == "true" and "--spec" in spec.inner_text()
                spec.tap(force=True)
                assert menu.is_visible()
                page.touchscreen.tap(width / 2, 20)
                assert menu.is_hidden()

                _tap_more(page, "pan-btn")
                assert menu.is_hidden()
                assert page.locator("#pan-btn").get_attribute("aria-pressed") == "true"
                assert "active" in page.locator("#more-btn").get_attribute("class")
                _tap_more(page, "pan-btn")
                assert "active" not in page.locator("#more-btn").get_attribute("class")
                _tap_more(page, "btn-parts")
                assert page.locator("#parts-view").is_visible()
                assert "active" in page.locator("#more-btn").get_attribute("class")
                page.tap("#btn-single-b")
                assert page.locator("#canvas").is_visible()

            # A phone on its side: the panels are beside the model, not on top of it.
            page.set_viewport_size({"width": 740, "height": 360})
            page.wait_for_timeout(200)
            assert page.locator("#more-btn").is_hidden() and page.locator("#pan-btn").is_visible()
            for button, panel in (("#section-btn", "#section-controls"), ("#explode-btn", "#explode-controls")):
                for _ in ("open list", "folded list"):
                    page.tap(button)
                    page.wait_for_timeout(200)
                    assert not _boxes_overlap(page.locator("#canvas").bounding_box(), page.locator(panel).bounding_box())
                    page.tap(f"{panel} [id$=close-btn]")
                    page.tap("#part-sheet-toggle")
            assert not errors
        finally:
            browser.close()


@pytest.mark.browser
@pytest.mark.timeout(240)
@pytest.mark.parametrize("engine", ["chromium", "webkit"])
def test_desktop_panels_never_cover_the_model(engine, tmp_path):
    """The canvas is the space that the panels leave, and switching between the models never moves it."""
    if os.environ.get("AGENTCAD_BROWSER_SMOKE") != "1":
        pytest.skip("set AGENTCAD_BROWSER_SMOKE=1")
    import trimesh
    from playwright.sync_api import sync_playwright

    from agentcad.commands.view import _render_unified

    glb = tmp_path / "model.glb"
    glb.write_bytes(trimesh.creation.box(extents=[20, 10, 5]).export(file_type="glb"))
    html = tmp_path / "viewer.html"
    _render_unified(html, glb, glb, parts=[{"id": "box", "name": "Box"}], parts_model="b", default_mode="single-b")
    with sync_playwright() as playwright:
        browser = getattr(playwright, engine).launch(headless=True)
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        try:
            page.goto(html.as_uri())
            page.wait_for_function("window.agentcadViewer?.debugState().ready", timeout=45_000)
            page.click("#pause-btn")

            def box(selector):
                return page.locator(selector).bounding_box()

            current = box("#canvas")
            for panel in ("#viewer-topbar", "#part-controls", "#viewer-tools"):
                assert not _boxes_overlap(current, box(panel)), panel
            assert page.locator("#part-control-rows").is_visible()

            # Previous and Overlay name the parts, but only Current can hide them.
            for button in ("#btn-single-a", "#btn-overlay"):
                page.click(button)
                assert box("#canvas") == current
                assert page.locator("#part-readonly-rows").is_visible()
                assert page.locator("#part-control-rows").is_hidden()
            page.click("#btn-single-b")
            assert page.locator("#part-control-rows").is_visible()

            hide = page.get_by_role("button", name="Hide Box")
            hide.click()
            page.get_by_role("button", name="Show Box").click()
            assert hide.is_visible()

            # The folded list gives its space to the model.
            page.click("#part-sheet-toggle")
            assert page.locator("#part-control-rows").is_hidden()
            assert box("#canvas")["width"] > current["width"] + 200
            page.click("#part-sheet-toggle")
            assert box("#canvas") == current

            # A page that starts too narrow, as a new frame can, opens the list when it gets its width.
            page.set_viewport_size({"width": 400, "height": 800})
            page.reload()
            page.wait_for_function("window.agentcadViewer?.debugState().ready", timeout=45_000)
            assert page.locator("#part-control-rows").is_hidden()
            page.set_viewport_size({"width": 1280, "height": 800})
            page.wait_for_timeout(150)
            assert page.locator("#part-control-rows").is_visible()
            assert box("#canvas") == current
            assert not errors
        finally:
            browser.close()
