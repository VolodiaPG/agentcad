import base64
import json
import sys
import webbrowser
from pathlib import Path

import click
from agentcad.project import get_project, project_options, derived_dir

from agentcad.comparison_phases import ComparisonPhaseRecorder


def _error(message):
    click.echo(json.dumps({
        "command": "view",
        "status": "error",
        "message": message,
    }))
    sys.exit(1)


def _open_browser(url):
    """Single seam for opening the viewer in a browser. Tests stub this
    (or the autouse fixture stubs `webbrowser.open` directly)."""
    return webbrowser.open(url)


def _resolve_to_glb(file_str):
    """Resolve a file path to a GLB, auto-converting STEP if needed."""
    glb_path, _shape, err = _resolve_to_glb_and_shape(file_str, need_shape=False)
    return glb_path, err


def _resolve_to_glb_and_shape(file_str, *, need_shape=True):
    """Resolve a file path to (glb_path, topods_shape_or_none, error).

    TopoDS_Shape is returned for STEP/BREP inputs when `need_shape=True` (or when
    exporting a fresh GLB). Recorded project versions with an existing, up-to-date
    named `output.glb` reuse that GLB directly so per-part node names and colors
    for Part controls are never overwritten.
    """
    file_path = Path(file_str).resolve()
    if not file_path.exists():
        return None, None, f"File '{file_str}' not found"

    suffix = file_path.suffix.lower()
    if suffix not in (".glb", ".step", ".stp", ".brep"):
        return None, None, f"Unsupported format '{suffix}'. Use .glb, .step, or .brep"

    if suffix in (".step", ".stp", ".brep"):
        from agentcad.canonical_viewer import resolve_recorded_version_assets
        from agentcad.export import export_glb
        from agentcad.part_rendering import saved_render_parts
        from agentcad.step_io import load_cad_shape

        recorded = None
        try:
            recorded = resolve_recorded_version_assets(get_project(), file_path)
        except Exception:
            recorded = None

        is_recorded_output = bool(
            recorded is not None
            and file_path == (recorded["version_dir"] / "output.step").resolve()
        )
        recorded_glb = recorded.get("glb") if is_recorded_output else None
        if (
            recorded_glb is not None
            and recorded_glb.is_file()
            and recorded_glb.stat().st_size > 0
            and recorded_glb.stat().st_mtime >= file_path.stat().st_mtime - 1e-3
        ):
            shape = None
            if need_shape:
                try:
                    shape = load_cad_shape(file_path)
                except ValueError as exc:
                    return None, None, str(exc)
            return recorded_glb, shape, None

        try:
            shape = load_cad_shape(file_path)
        except ValueError as exc:
            # load_cad_shape raises with an agent-actionable message; surface
            # it as a clean error string so the command's JSON envelope picks
            # it up instead of a Python traceback escaping to stderr.
            return None, None, str(exc)
        glb_path = derived_dir("view", file_path) / (file_path.stem + ".glb")
        if get_project().configured:
            glb_path = get_project().artifact_path(glb_path)
        matched_parts = (
            saved_render_parts(shape, recorded.get("parts"))
            if is_recorded_output and recorded and recorded.get("parts")
            else None
        )
        export_glb(shape, str(glb_path), parts=matched_parts)
        return glb_path, shape, None

    return file_path, None, None


def _embed_data_uri(path):
    """Read a binary file and return it as a base64 data URI. Empty if path is None."""
    if path is None:
        return ""
    data = Path(path).read_bytes()
    b64 = base64.b64encode(data).decode("ascii")
    mime = "image/png" if str(path).endswith(".png") else "application/octet-stream"
    return f"data:{mime};base64,{b64}"


def _diff_name_parts(glb_a, glb_b):
    """Pick readable identifiers, disambiguating collisions."""
    if glb_a.stem != glb_b.stem:
        return glb_a.stem, glb_b.stem
    return f"{glb_a.parent.name}_{glb_a.stem}", f"{glb_b.parent.name}_{glb_b.stem}"


def _diff_display_labels(path_a, path_b):
    """Keep distinct basenames short and disambiguate repeated output names."""
    path_a = Path(path_a)
    path_b = Path(path_b)
    if path_a.name != path_b.name:
        return path_a.name, path_b.name
    return (
        f"{path_a.parent.name}/{path_a.name}",
        f"{path_b.parent.name}/{path_b.name}",
    )


# Unified viewer template: blood/data/viewer.render.texts/viewer.html, which the
# native program uses too. Handles all display modes in a single HTML file:
#   - single-a        → one model, orbit/zoom (current `agentcad view FILE` behavior)
#   - single-b        → second/comparison model alone
#   - side-by-side    → two viewports, synchronized camera
#   - overlay         → both models tinted (blue A, orange B), opacity sliders
#   - agent-view      → shows agent-visible images and structured handoff state
#   - spec            → docked measurement/spec review panel with 3D highlights
#
# A mode is enabled only if the data it needs was embedded. The mode toggle
# bar hides unavailable buttons automatically.
#
# Placeholder replacements (in _render_unified):
#   __MODEL_A_URL__          base64 data URI (always present)
#   __MODEL_B_URL__          base64 data URI, or "" if absent
#   __LABEL_A__              human-readable label for A
#   __LABEL_B__              human-readable label for B, or ""
#   __PREVIEW_PNG_URL__      base64 data URI for preview.png, or ""
#   __DIFF_SIDE_PNG_URL__    base64 data URI for diff_side.png, or ""
#   __DIFF_OVERLAY_PNG_URL__ base64 data URI for diff_overlay.png, or ""
#   __DIFF_VOLUME_PNG_URL__  base64 data URI for diff_volume.png, or ""
#   __DEFAULT_MODE__         starting mode string
#   __PARTS_MODEL__          model ("a" or "b") represented by PARTS
#   __PART_CHANGES_JSON__    previous/current named-part change summary, or null
#   __GROUPS_JSON__          part groups payload
#   __REVIEW_JSON__          measure/check-spec review payload, or null
#   __PART_REVIEW_JSON__     part visibility/focus state, or null
#   __VIEWER_CONTEXT_JSON__  source version/label metadata for review comments
def _render_unified(
    out_html_path,
    glb_a,
    glb_b=None,
    label_a=None,
    label_b=None,
    default_mode="single-a",
    preview_png=None,
    diff_side_png=None,
    diff_overlay_png=None,
    diff_volume_png=None,
    parts=None,
    parts_model="a",
    part_changes=None,
    groups=None,
    review=None,
    part_review=None,
    viewer_context=None,
    viewer_config=None,
    previous_parts=None,
):
    """Write a unified viewer HTML embedding the given artifacts.

    Any optional arg left None is simply absent in the output; the viewer's
    mode toggle will grey out the buttons that depend on missing data.
    """
    part_fields = ("id", "id_source", "name", "color", "part_of", "connection")
    parts_payload = [
        {k: p[k] for k in part_fields if k in p}
        for p in (parts or [])
    ]
    previous_parts_payload = [
        {k: p[k] for k in part_fields if k in p}
        for p in (previous_parts or [])
    ]
    groups_payload = [
        {k: g[k] for k in ("id", "name", "color", "part_ids") if k in g}
        for g in (groups or [])
    ]
    from agentcad.project_viewer_page import FAVICON_DATA_URI, VIEWER

    replacements = {
        "__FAVICON_URL__": FAVICON_DATA_URI,
        "__MODEL_A_URL__": _embed_data_uri(glb_a),
        "__MODEL_B_URL__": _embed_data_uri(glb_b),
        "__LABEL_A__": label_a or (glb_a.name if glb_a else ""),
        "__LABEL_B__": label_b or (glb_b.name if glb_b else ""),
        "__PREVIEW_PNG_URL__": _embed_data_uri(preview_png),
        "__DIFF_SIDE_PNG_URL__": _embed_data_uri(diff_side_png),
        "__DIFF_OVERLAY_PNG_URL__": _embed_data_uri(diff_overlay_png),
        "__DIFF_VOLUME_PNG_URL__": _embed_data_uri(diff_volume_png),
        "__DEFAULT_MODE__": default_mode,
        "__PARTS_MODEL__": parts_model,
        "__PARTS_JSON__": json.dumps(parts_payload),
        "__PART_CHANGES_JSON__": json.dumps(part_changes) if part_changes else "null",
        "__GROUPS_JSON__": json.dumps(groups_payload),
        "__REVIEW_JSON__": json.dumps(review).replace("</", "<\\/") if review else "null",
        "__PART_REVIEW_JSON__": json.dumps(part_review) if part_review else "null",
        "__VIEWER_CONTEXT_JSON__": json.dumps(viewer_context or {}),
        "__VIEWER_CONFIG_JSON__": json.dumps(viewer_config).replace("</", "<\\/") if viewer_config else "null",
        "__COMMENT_PARTS_JSON__": json.dumps(previous_parts_payload),
    }
    html = VIEWER
    for k, v in replacements.items():
        html = html.replace(k, v)
    Path(out_html_path).write_text(html, encoding="utf-8")


def _render_single(
    glb_path,
    *,
    review=None,
    label=None,
    parts=None,
    groups=None,
    preview_png=None,
    diff_side_png=None,
    diff_overlay_png=None,
    diff_volume_png=None,
    viewer_context=None,
    viewer_config=None,
):
    """Write single-model viewer HTML. Returns (html_path, url)."""
    html_path = derived_dir("view", glb_path) / f"{glb_path.stem}_viewer.html"
    resolved_label = label or (
        review["change_receipt"]["candidate"]["revision_id"]
        if review and review.get("change_receipt") else glb_path.name
    )
    _render_unified(
        html_path,
        glb_a=glb_path,
        label_a=resolved_label,
        default_mode="spec" if review else "single-a",
        preview_png=preview_png,
        diff_side_png=diff_side_png,
        diff_overlay_png=diff_overlay_png,
        diff_volume_png=diff_volume_png,
        parts=parts,
        groups=groups,
        review=review,
        viewer_context=viewer_context,
        viewer_config=viewer_config,
    )
    return html_path, html_path.as_uri()


def _render_diff(
    glb_a,
    glb_b,
    overlay=False,
    out_dir=None,
    review=None,
    diff_side_png=None,
    diff_overlay_png=None,
    diff_volume_png=None,
    parts=None,
    groups=None,
    previous_parts=None,
    part_changes=None,
    viewer_context=None,
    viewer_config=None,
    label_a=None,
    label_b=None,
):
    """Write diff viewer HTML (with side-by-side or overlay as default).

    Returns (html_path, url, mode).
    """
    mode = "spec" if review else ("overlay" if overlay else "side-by-side")
    name_a, name_b = _diff_name_parts(glb_a, glb_b)
    default_a, default_b = _diff_display_labels(glb_a, glb_b)
    resolved_label_a = label_a or default_a
    resolved_label_b = label_b or default_b
    if part_changes is None and (previous_parts or parts):
        from agentcad.commands.run import _part_change_summary

        part_changes = _part_change_summary(
            previous_parts or [], parts or [], resolved_label_a
        )
    target_dir = out_dir if out_dir is not None else glb_a.parent
    html_path = target_dir / f"diff_{name_a}_{name_b}.html"
    _render_unified(
        html_path,
        glb_a=glb_a,
        glb_b=glb_b,
        label_a=resolved_label_a,
        label_b=resolved_label_b,
        default_mode=mode,
        diff_side_png=diff_side_png,
        diff_overlay_png=diff_overlay_png,
        diff_volume_png=diff_volume_png,
        parts=parts,
        parts_model="b",
        part_changes=part_changes,
        groups=groups,
        review=review,
        viewer_context=viewer_context,
        viewer_config=viewer_config,
        previous_parts=previous_parts,
    )
    return html_path, html_path.as_uri(), mode


def _diff_png_path(glb_a, glb_b, out_dir):
    label_a, label_b = _diff_name_parts(glb_a, glb_b)
    return out_dir / f"diff_{label_a}_{label_b}.png"


def _render_diff_png(shape_a, shape_b, glb_a, glb_b, out_dir):
    """Render the four-view side-by-side comparison next to the diff HTML."""
    from agentcad.render import render_diff_side_by_side

    png_path = _diff_png_path(glb_a, glb_b, out_dir)
    label_a, label_b = _diff_display_labels(glb_a, glb_b)
    source_views = render_diff_side_by_side(
        shape_a, shape_b, label_a, label_b, png_path
    )
    return png_path, source_views


def _render_diff_overlay_png(
    shape_a,
    shape_b,
    glb_a,
    glb_b,
    out_dir,
    *,
    source_views=None,
):
    """Render the four-view semantic difference map next to the diff HTML."""
    from agentcad.render import render_diff_overlay

    name_a, name_b = _diff_name_parts(glb_a, glb_b)
    label_a, label_b = _diff_display_labels(glb_a, glb_b)
    png_path = out_dir / f"diff_{name_a}_{name_b}_overlay.png"
    comparison = render_diff_overlay(
        shape_a,
        shape_b,
        label_a,
        label_b,
        png_path,
        source_views=source_views,
    )
    return png_path, comparison


def _render_solid_comparison_artifacts(
    solid_comparison,
    glb_a,
    glb_b,
    out_dir,
):
    """Write colored source-frame Boolean comparison artifacts."""
    from agentcad.solid_compare import write_solid_comparison_artifacts

    label_a, label_b = _diff_name_parts(glb_a, glb_b)
    base = out_dir / f"diff_{label_a}_{label_b}_volume"
    glb_path = base.with_suffix(".glb")
    png_path = base.with_suffix(".png")
    try:
        written = write_solid_comparison_artifacts(
            solid_comparison,
            glb_path,
            png_path,
        )
    except Exception:
        # Numeric comparison remains authoritative if rendering/export fails.
        return None, None
    if not written:
        return None, None
    return glb_path, png_path


def _review_error(message):
    return (
        f"{message} Review mode requires a STEP/STP source model (or BREP) so "
        "agentcad can measure B-rep geometry."
    )


def _load_spec_json(spec_file):
    try:
        data = json.loads(Path(spec_file).read_text())
    except FileNotFoundError:
        return None, f"Spec file '{spec_file}' not found"
    except json.JSONDecodeError as exc:
        return None, f"Spec file '{spec_file}' is not valid JSON: {exc.msg}"

    from agentcad.commands.check_spec import _validate_spec

    errors = _validate_spec(data)
    if errors:
        return None, "Spec file does not match check-spec schema: " + "; ".join(errors)
    return data, None


def _build_review_payload(file_str, *, include_measure=False, spec_file=None, include_validation=False):
    if not include_measure and spec_file is None and not include_validation:
        return None, None

    file_path = Path(file_str).resolve()
    if not file_path.exists():
        return None, f"File '{file_str}' not found"
    if file_path.suffix.lower() not in (".step", ".stp", ".brep"):
        return None, _review_error(f"Unsupported review input '{file_path.suffix}'.")

    from agentcad import file_detect
    from agentcad.commands.measure import measure_tier0_payload, validity_from_metrics

    detection = file_detect.detect_file_type(file_path)
    if detection["category"] != file_detect.TIER0_BREP:
        return None, _review_error(
            f"Could not measure '{file_str}' for viewer review."
        )

    spec = None
    if spec_file is not None:
        spec, err = _load_spec_json(spec_file)
        if err:
            return None, err

    from agentcad.commands.check_spec import (
        _declared_probe_boxes,
        _needs_precise_cylinders,
    )

    try:
        measurement = measure_tier0_payload(
            str(file_path),
            detection,
            with_features=False,
            precise_cylinders=(
                _needs_precise_cylinders(spec) if spec is not None else False
            ),
            probe_boxes=(
                _declared_probe_boxes(spec) if spec is not None else None
            ),
        )
    except Exception as exc:
        return None, f"Could not measure '{file_str}' for viewer review: {exc}"

    review = {"measure": measurement}
    if include_validation:
        from agentcad.step_io import load_cad_shape
        from agentcad.validation_guidance import validation_markers
        review["validation"] = measurement["validation"]
        review["validation_markers"] = validation_markers(load_cad_shape(file_path), measurement["validation"])

    if spec is not None:
        from agentcad.commands.check_spec import check_measurement_against_spec

        check = check_measurement_against_spec(measurement, spec)
        if include_validation:
            review["validation"] = measurement["validation"]
        check.update({
            "command": "check-spec",
            "status": "success",
            "file": str(file_path),
            "spec_file": str(Path(spec_file).resolve()),
            "validity": validity_from_metrics(measurement["metrics"]),
            "metrics": measurement["metrics"],
            "next_actions": [
                "revise the CAD so each missing or failed feature matches the spec",
                f"agentcad check-spec {file_path} {Path(spec_file).resolve()}",
            ] if not check["passed"] else [
                "record this check-spec result with the completed model",
                f"agentcad measure {file_path}",
            ],
        })
        review["check_spec"] = check

    return review, None


@click.command()
@click.argument("file")
@click.argument("file_b", required=False)
@click.option("--overlay", is_flag=True, default=False, help="Tinted overlay mode (single viewport, blue/orange).")
@click.option("--validation", "with_validation", is_flag=True,
              help="Show validation failures in red with repair guidance (one STEP/BREP file).")
@click.option(
    "--measure",
    "with_measure",
    is_flag=True,
    default=False,
    help="Embed measurement review data in the viewer's Spec check mode.",
)
@click.option(
    "--spec",
    "spec_file",
    help="Run check-spec with this JSON spec and open the viewer in Spec check mode.",
)
@click.option(
    "--mode",
    "viewer_mode",
    type=click.Choice(["single-a", "single-b", "side-by-side", "overlay", "agent-view", "parts", "spec"]),
    default=None,
    help="Initial viewer mode override.",
)
@click.option(
    "--camera",
    "camera_preset",
    type=click.Choice(["iso", "top", "bottom", "front", "back", "left", "right", "lower_iso"]),
    default=None,
    help="Initial camera preset.",
)
@click.option("--isolate", "isolate_ids", multiple=True, help="Part id to isolate in the viewer.")
@click.option("--hide", "hide_ids", multiple=True, help="Part id to hide in the viewer.")
@click.option("--focus", "focus_id", default=None, help="Part id to focus the camera on.")
@click.option("--isolate-group", "isolate_group_ids", multiple=True, help="Group id to isolate in the viewer.")
@click.option("--hide-group", "hide_group_ids", multiple=True, help="Group id to hide in the viewer.")
@click.option("--focus-group", "focus_group_id", default=None, help="Group id to focus the camera on.")
@click.option("--ghost-rest/--no-ghost-rest", default=None, help="Make non-selected parts transparent.")
@click.option("--comments-open/--comments-closed", default=None, help="Open or close the comments panel.")
@click.option("--spec-open/--spec-closed", default=None, help="Open or close the spec/validation panel.")
@click.option(
    "--section",
    "section_spec",
    default=None,
    help="Initial cutaway plane: X|Y|Z[=OFFSET_MM] (default midpoint), '-x=5' to flip, or 'off'.",
)
@click.option("--section-flip/--no-section-flip", default=None, help="Flip the kept side of the interactive section plane.")
@click.option("--label", "handoff_label", default=None, help="Short handoff banner label.")
@click.option("--note", "handoff_note", default=None, help="Human-facing note explaining what to inspect.")
@click.option("--entity-id", "entity_ids", multiple=True, help="Selected geometry entity ID to carry into handoff context.")
@click.option("--config-json", default=None, help="Declarative ViewerConfig JSON object.")
@click.option("--open/--no-open", "open_browser", default=True, help="Open or reuse the live browser tab.")
@project_options
def view(
    file,
    file_b,
    overlay,
    with_measure,
    spec_file,
    with_validation=False,
    viewer_mode=None,
    camera_preset=None,
    isolate_ids=(),
    hide_ids=(),
    focus_id=None,
    isolate_group_ids=(),
    hide_group_ids=(),
    focus_group_id=None,
    ghost_rest=None,
    comments_open=None,
    spec_open=None,
    section_spec=None,
    section_flip=None,
    handoff_label=None,
    handoff_note=None,
    entity_ids=(),
    config_json=None,
    open_browser=True,
):
    """Open a GLB, STEP, or retained revision in the canonical live viewer.

    Routes through the local loopback HTTP viewer service with persistent
    review comments enabled, automatically initializing a project manifest
    when run in an uninitialized directory.

    With one file: single-model viewer (enriched with recorded parts/preview
    when the file belongs to a project version).
    With two files: diff view (side-by-side by default, or --overlay for tinted overlay).
    A retained revision opens its diagnostic geometry and pinned check receipt.
    """
    from agentcad.viewer_config import build_viewer_config

    try:
        viewer_config = build_viewer_config(
            config_json=config_json,
            mode=viewer_mode,
            camera_preset=camera_preset,
            isolate_ids=isolate_ids,
            hide_ids=hide_ids,
            focus_id=focus_id,
            isolate_group_ids=isolate_group_ids,
            hide_group_ids=hide_group_ids,
            focus_group_id=focus_group_id,
            ghost_rest=ghost_rest,
            comments_open=comments_open,
            spec_open=spec_open,
            section_spec=section_spec,
            section_flip=section_flip,
            label=handoff_label,
            note=handoff_note,
            entity_ids=entity_ids,
        )
    except ValueError as exc:
        _error(str(exc))

    selected_entity_ids = (
        list((viewer_config.get("handoff") or {}).get("selected_entity_ids") or [])
        if viewer_config
        else []
    )
    retained_review = None
    revision_id = None
    if file.startswith("r_") and not Path(file).exists():
        if file_b or spec_file or overlay:
            _error("Open a retained revision alone; its requirements are already pinned.")
        from agentcad.canonical_viewer import viewer_capabilities, viewer_handoff_context
        from agentcad.change_store import ChangeStore
        layout = get_project()
        store = ChangeStore(layout.build_root)
        revision_id = file
        if not with_measure and not with_validation:
            try:
                from agentcad.working_viewer import prepare, reference, set_revision_viewer_config
                item = prepare(store.root, revision_id, ensure_live_url=True)
                if item is None:
                    _error("This revision has no renderable geometry. Inspect its retained source and diagnostics; no older model was substituted.")
                set_revision_viewer_config(store.root, revision_id, viewer_config)
                project = reference(
                    store.root,
                    revision_id,
                    open_browser=open_browser,
                    pinned=True,
                    ensure_live=True,
                )
                html = store.root / item["html"]
                canonical_url = project.get("url") or html.as_uri()
                retained_response = {
                    "command": "view",
                    "status": "success",
                    "mode": "checks",
                    "url": canonical_url,
                    "snapshot_url": html.as_uri(),
                    "snapshot": str(html),
                    "model": str(html.parent / "output.glb"),
                    "project_viewer": project,
                    "viewer_capabilities": viewer_capabilities(project, has_review=True),
                    "context": viewer_handoff_context(
                        layout,
                        revision_id=revision_id,
                        label=item.get("label"),
                        selected_ids=selected_entity_ids or None,
                    ),
                    "revision_id": revision_id,
                    "receipt": store.read_checks(revision_id)["receipt_path"],
                    "review": True,
                    "current_advanced": False,
                }
                if viewer_config is not None:
                    retained_response["viewer_config"] = viewer_config
                click.echo(json.dumps(retained_response))
                return
            except (OSError, ValueError, RuntimeError) as exc:
                _error(str(exc))
        try:
            saved = store.read(revision_id)
            checked = store.read_checks(revision_id)
            geometry = next((a for a in (saved["candidate"] or {}).get("inputs", []) if a["role"] == "geometry"), None)
            if geometry is None:
                _error("This revision has no renderable geometry. Inspect its retained source and diagnostics; no older model was substituted.")
            file = str(store.root / geometry["path"])
            retained_review = {"change_receipt": checked["receipt"], "check_policy": saved["policy"]}
        except ValueError as exc:
            _error(str(exc))
    if with_validation and file_b is not None:
        _error("--validation accepts one STEP/BREP file; omit the second file.")
    review, err = _build_review_payload(
        file,
        include_measure=with_measure,
        spec_file=spec_file,
        include_validation=with_validation,
    )
    if err:
        _error(err)
    if retained_review:
        review = {**(review or {}), **retained_review}

    from agentcad import project_viewer as live
    from agentcad.canonical_viewer import (
        build_viewer_context,
        ensure_project_for_view,
        resolve_recorded_version_assets,
        validate_project_for_view,
        viewer_capabilities,
        viewer_handoff_context,
    )

    if file_b is None:
        if overlay:
            _error("--overlay requires two files")
        validate_project_for_view()
        glb_a, _shape_a, err = _resolve_to_glb_and_shape(file, need_shape=False)
        if err:
            _error(err)
        layout, auto_initialized = ensure_project_for_view()
        recorded = None if retained_review else resolve_recorded_version_assets(layout, file)
        source_display = layout.response_path(Path(file))
        label_a = (
            revision_id
            if retained_review
            else (recorded["label"] if recorded and recorded.get("label") else glb_a.name)
        )
        view_id = live.make_view_id()
        viewer_context = build_viewer_context(
            root=layout.build_root,
            label=label_a,
            kind="revision" if retained_review else ("version" if recorded else "view"),
            version=recorded["version"] if recorded else None,
            revision_id=revision_id if retained_review else None,
            receipt_sha256=(
                retained_review["change_receipt"]["content_sha256"]
                if retained_review and retained_review.get("change_receipt")
                else None
            ),
            view_id=None if retained_review else view_id,
            source=source_display,
            ensure_live_url=True,
        )
        html_path, snapshot_url = _render_single(
            glb_a,
            review=review,
            label=label_a,
            parts=recorded["parts"] if recorded else None,
            groups=recorded["groups"] if recorded else None,
            preview_png=recorded["preview_png"] if recorded else None,
            diff_side_png=recorded["diff_side_png"] if recorded else None,
            diff_overlay_png=recorded["diff_overlay_png"] if recorded else None,
            diff_volume_png=recorded["diff_volume_png"] if recorded else None,
            viewer_context=viewer_context,
            viewer_config=viewer_config,
        )
        single_metadata = {
            "version": recorded["version"] if recorded else None,
            "revision_id": revision_id if retained_review else None,
            "source": source_display,
        }
        if viewer_config is not None:
            single_metadata["viewer_config"] = viewer_config
        project_viewer = live.handoff_view(
            layout.build_root,
            html_path,
            label=label_a,
            kind="view",
            view_id=view_id,
            metadata=single_metadata,
            open_browser=open_browser,
        )
        canonical_url = project_viewer.get("url")
        if open_browser and not canonical_url:
            _open_browser(snapshot_url)
        response = {
            "command": "view",
            "status": "success",
            "url": canonical_url or snapshot_url,
            "snapshot_url": snapshot_url,
            "snapshot": str(html_path),
            "model": str(glb_a),
            "project_viewer": project_viewer,
            "viewer_capabilities": viewer_capabilities(
                project_viewer,
                has_parts=bool(recorded and recorded.get("parts")),
                has_agent_view=bool(recorded and recorded.get("preview_png")),
                has_review=bool(review),
            ),
            "context": viewer_handoff_context(
                layout,
                version=recorded["version"] if recorded else None,
                revision_id=revision_id if retained_review else None,
                label=label_a,
                source=source_display,
                selected_ids=selected_entity_ids or None,
            ),
        }
        if viewer_config is not None:
            response["viewer_config"] = viewer_config
        if auto_initialized:
            response["project_initialized"] = True
        if review:
            response["mode"] = "validation" if with_validation else "spec"
            response["review"] = True
            if retained_review:
                response.update(mode="checks", revision_id=revision_id,
                                receipt=checked["receipt_path"], current_advanced=False)
            if with_validation:
                response["validation"] = review["validation"]
                response["is_valid"] = review["validation"]["is_valid"]
        click.echo(json.dumps(response))
        return

    validate_project_for_view()
    phase_recorder = ComparisonPhaseRecorder()
    with phase_recorder.observe("source_loading"):
        glb_a, shape_a, err = _resolve_to_glb_and_shape(file)
        if err:
            _error(err)
        glb_b, shape_b, err = _resolve_to_glb_and_shape(file_b)
    if err:
        _error(err)

    out_dir = (derived_dir("view", Path(file), Path(file_b))
               if get_project().configured else glb_a.parent)
    png_path = None
    overlay_png_path = None
    volume_glb_path = None
    volume_png_path = None
    projection_comparison = None
    solid_comparison = None
    if shape_a is not None and shape_b is not None:
        from agentcad.solid_compare import compare_solid_volumes_with_fallback

        with phase_recorder.observe("comparison_rendering"):
            png_path, source_views = _render_diff_png(
                shape_a, shape_b, glb_a, glb_b, out_dir
            )
        with phase_recorder.observe("projection_comparison"):
            overlay_png_path, projection_comparison = (
                _render_diff_overlay_png(
                    shape_a,
                    shape_b,
                    glb_a,
                    glb_b,
                    out_dir,
                    source_views=source_views,
                )
            )
        try:
            solid_comparison = compare_solid_volumes_with_fallback(
                shape_a,
                shape_b,
                phase_recorder=phase_recorder,
            )
        except Exception:
            solid_comparison = None
        if solid_comparison is not None and solid_comparison.available:
            with phase_recorder.observe(
                "difference_artifact_export"
            ) as phase:
                volume_glb_path, volume_png_path = (
                    _render_solid_comparison_artifacts(
                        solid_comparison,
                        glb_a,
                        glb_b,
                        out_dir,
                    )
                )
                if volume_glb_path is None and volume_png_path is None:
                    phase.status = "unavailable"
                    phase.message = (
                        "3D difference artifacts were not available."
                    )
        else:
            phase_recorder.skip(
                "difference_artifact_export",
                "3D comparison produced no exportable geometry.",
            )
    else:
        for phase_name in (
            "comparison_rendering",
            "projection_comparison",
            "exact_3d_comparison",
            "approximate_3d_comparison",
            "difference_artifact_export",
        ):
            phase_recorder.skip(
                phase_name,
                "Loaded inputs did not include B-rep shapes.",
            )

    layout, auto_initialized = ensure_project_for_view()
    recorded_a = resolve_recorded_version_assets(layout, file)
    recorded_b = resolve_recorded_version_assets(layout, file_b)
    default_a, default_b = _diff_display_labels(glb_a, glb_b)
    label_a = recorded_a["label"] if recorded_a and recorded_a.get("label") else default_a
    label_b = recorded_b["label"] if recorded_b and recorded_b.get("label") else default_b
    source_a = layout.response_path(Path(file))
    source_b = layout.response_path(Path(file_b))
    view_id = live.make_view_id()
    diff_context = build_viewer_context(
        root=layout.build_root,
        label=f"{label_a} vs {label_b}",
        kind="diff",
        version=recorded_b["version"] if recorded_b else None,
        view_id=view_id,
        models={
            "a": {
                "version": recorded_a["version"] if recorded_a else None,
                "label": label_a,
                "source": source_a,
            },
            "b": {
                "version": recorded_b["version"] if recorded_b else None,
                "label": label_b,
                "source": source_b,
            },
        },
        ensure_live_url=True,
    )

    with phase_recorder.observe("viewer_generation"):
        html_path, snapshot_url, mode = _render_diff(
            glb_a,
            glb_b,
            overlay=overlay,
            review=review,
            out_dir=out_dir,
            diff_side_png=png_path,
            diff_overlay_png=overlay_png_path,
            diff_volume_png=volume_png_path,
            parts=recorded_b["parts"] if recorded_b else None,
            groups=recorded_b["groups"] if recorded_b else None,
            previous_parts=recorded_a["parts"] if recorded_a else None,
            viewer_context=diff_context,
            viewer_config=viewer_config,
            label_a=label_a,
            label_b=label_b,
        )

    diff_metadata = {"mode": mode, "source_a": source_a, "source_b": source_b}
    if viewer_config is not None:
        diff_metadata["viewer_config"] = viewer_config
    project_viewer = live.handoff_view(
        layout.build_root,
        html_path,
        label=f"{label_a} vs {label_b}",
        kind="diff",
        view_id=view_id,
        metadata=diff_metadata,
        open_browser=open_browser,
    )
    canonical_url = project_viewer.get("url")
    if open_browser and not canonical_url:
        _open_browser(snapshot_url)

    response = {
        "command": "view",
        "status": "success",
        "mode": mode,
        "url": canonical_url or snapshot_url,
        "snapshot_url": snapshot_url,
        "snapshot": str(html_path),
        "model_a": str(glb_a),
        "model_b": str(glb_b),
        "project_viewer": project_viewer,
        "viewer_capabilities": viewer_capabilities(
            project_viewer,
            has_b=True,
            has_parts=bool(
                (recorded_b and recorded_b.get("parts"))
                or (recorded_a and recorded_a.get("parts"))
            ),
            has_agent_view=bool(png_path or overlay_png_path or volume_png_path),
            has_review=bool(review),
        ),
        "context": viewer_handoff_context(
            layout,
            version=recorded_b["version"] if recorded_b else None,
            label=f"{label_a} vs {label_b}",
            selected_ids=selected_entity_ids or None,
        ),
        "comparison_phases": phase_recorder.entries,
    }
    if viewer_config is not None:
        response["viewer_config"] = viewer_config
    if auto_initialized:
        response["project_initialized"] = True
    if review:
        response["review"] = True

    if png_path is not None:
        response["png"] = str(png_path)
    if overlay_png_path is not None:
        response["overlay_png"] = str(overlay_png_path)
    if projection_comparison is not None:
        response["projection_comparison"] = projection_comparison
    if solid_comparison is not None:
        response["comparison_3d"] = solid_comparison.data
    if volume_glb_path is not None:
        response["volume_glb"] = str(volume_glb_path)
    if volume_png_path is not None:
        response["volume_png"] = str(volume_png_path)

    click.echo(json.dumps(response))
