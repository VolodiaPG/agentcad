"""Run one user script for the native agentcad (blood/) and hand its geometry over as files.

The native program does everything around a script. The script itself needs Python, build123d and the injected
helpers, so it runs here: in a forked child of the daemon, which has them loaded, or in a fresh process that
reads one request from standard input:

    python -m agentcad.script_worker < request.json

Request: ``source``, ``runtime``, ``params`` (values, not text) or ``params_text`` (the ``--params`` string),
``cwd``, ``env``, and the output paths ``step``, ``shapes`` and ``stl`` (each may be null), and ``regions``, a
folder for the pictures of ``show_regions`` (null: none). ``shapes`` receives one binary BREP compound that holds
the whole result first and then each part, so that parts keep sharing faces with the result. ``validate_only``
checks the source and runs nothing. ``timeout_s`` ends a script that takes longer. ``detect`` (``override``,
``project_default``) asks only which runtime the source selects.
"""

from __future__ import annotations

import json
import os
import signal
import sys
import tempfile
import threading
from contextlib import contextmanager
from typing import Any


def _write_shapes(shapes: list, path: str) -> None:
    from OCP.BinTools import BinTools
    from OCP.BRep import BRep_Builder
    from OCP.TopoDS import TopoDS_Compound

    compound = TopoDS_Compound()
    builder = BRep_Builder()
    builder.MakeCompound(compound)
    for shape in shapes:
        builder.Add(compound, shape)
    # OpenCascade crashes the process on a path that it can't open, so let Python report that.
    with open(path, "wb"):
        pass
    if not BinTools.Write_s(compound, path):
        raise OSError(f"cannot write {path}")


class _TimedOut(BaseException):
    """Not an Exception, so that a script's own handlers don't swallow it."""


@contextmanager
def _time_limit(seconds: float | None):
    if not seconds or not hasattr(signal, "setitimer") or threading.current_thread() is not threading.main_thread():
        yield
        return

    def expire(_signum, _frame):
        raise _TimedOut

    previous = signal.signal(signal.SIGALRM, expire)
    signal.setitimer(signal.ITIMER_REAL, seconds)
    try:
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)


def _region_map(entry: dict, folder: str | None) -> dict:
    """What ``show_regions`` recorded, and its picture in ``folder``. Both need the live build123d faces."""
    from agentcad.commands.run import _region_zoom_hint, _window_json
    from agentcad.region_map import render_region_map
    from agentcad.sketch_regions import describe_regions, map_dimensions, plane_info

    name, faces, plane = entry["name"], entry["faces"], entry["plane"]
    window, naming = entry.get("window"), entry.get("naming")
    items = describe_regions(faces, plane, naming=naming)
    answer = {
        "name": name, "items": items, "plane": plane_info(plane), "dimensions": map_dimensions(faces, plane),
        "naming": naming.map_info() if naming is not None else {"strategy": "points"},
        "window": None if window is None else _window_json(window), "hint": None, "error": None,
    }
    if folder is None:
        return answer
    try:
        placements = render_region_map(faces, plane, os.path.join(folder, f"{name}.png"), window=window,
                                       interiors=[item["interior"] for item in items])
    except Exception as exc:
        answer["error"] = f"{type(exc).__name__}: {exc}"
        return answer
    for item, placement in zip(items, placements):
        item.update(label_placement=placement["label"], color=placement["color"], tiny=placement["tiny"])
    try:
        answer["hint"] = _region_zoom_hint(name, items, placements, faces, plane, window)
    except Exception:  # Advice only.
        pass
    return answer


def _detect(source: str, override: str | None, project_default: str | None) -> dict[str, Any]:
    """Runtime selection needs the syntax tree, so the native program asks for it when the text alone can't tell."""
    from agentcad.runners import dispatch

    runtime_source = "detection"
    try:
        name, runtime_source = dispatch.select_runtime(source, override=override, project_default=project_default)
        if runtime_source == "project":
            dispatch.validate_project_source(source, name)
        dispatch.get_runner(name)
    except ValueError as exc:
        answer = {"status": "runtime_error", "message": str(exc), "runtime_source": runtime_source}
        if dispatch.MISSING_CADQUERY_MESSAGE in str(exc):
            answer["suggestion"] = dispatch.PORT_TO_BUILD123D_HINT
        return answer
    return {"status": "detected", "runtime": name, "runtime_source": runtime_source}


def _static_errors(source: str, runtime: str) -> list:
    """The check of ``run`` on the script as written, so that line numbers are those of the file."""
    from agentcad.validate import validate_script, validate_script_allowing_regions

    if runtime == "build123d":
        return validate_script_allowing_regions(
            source, ("show_object", "show_compound", "show_assembly"), check_imports=False)
    return validate_script(source, ("show_object",), check_imports=False)


def _guidance(result: Any, runtime: str, source: str) -> tuple[str, dict]:
    from agentcad.commands.run import _enrich_error, _execution_error_guidance

    message = _enrich_error(result.exception)
    guidance = _execution_error_guidance(message, runtime=runtime, source=source)
    if result.error_kind:
        guidance["error_kind"] = result.error_kind
    return message, guidance


def execute(request: dict[str, Any]) -> dict[str, Any]:
    """Run the script of ``request`` in this process and describe the outcome."""
    from agentcad.native_io import capture_stdout
    from agentcad.runners.dispatch import get_runner

    source = request["source"]
    detect = request.get("detect")
    if detect is not None:
        return _detect(source, detect.get("override"), detect.get("project_default"))
    runtime = request["runtime"]
    errors = _static_errors(source, runtime)
    if errors:
        return {"status": "invalid_source", "static": True, "errors": errors}
    runner = get_runner(runtime)
    errors = runner.validate(source)
    if errors:
        return {"status": "invalid_source", "errors": errors}
    if request.get("validate_only"):
        return {"status": "valid"}
    params = request.get("params") or None
    if request.get("params_text"):
        from agentcad.commands.run import _parse_params

        params = _parse_params(request["params_text"])
    with capture_stdout() as printed:
        with _time_limit(request.get("timeout_s")):
            result = runner.execute(source, params)
    answer = {
        "status": result.status,
        "output": printed.text,
        "warnings": result.warnings,
        "exception": result.exception,
        "traceback": result.traceback,
        "error_kind": result.error_kind,
        "output_type": result.output_type,
        "loaded_files": result.loaded_files,
        "region_maps": [_region_map(entry, request.get("regions")) for entry in result.region_maps],
        "parts": [{k: v for k, v in part.items() if k != "topo_shape"} for part in result.parts],
        "has_shape": result.topo_shape is not None,
        "params": params,
    }
    if result.status == "execution_error":
        answer["message"], answer["guidance"] = _guidance(result, runtime, source)
    if result.success and result.topo_shape is not None:
        # The STL first: the triangles that it makes travel with the shapes to the other mesh formats. The shapes
        # before the STEP, whose writer can leave parts that no longer share faces with the result.
        if request.get("stl"):
            runner.export_stl(result.native_shape, request["stl"])
        if request.get("shapes"):
            _write_shapes([result.topo_shape, *(part["topo_shape"] for part in result.parts)], request["shapes"])
        if request.get("step"):
            runner.export_step(result.native_shape, request["step"])
    return answer


def handle(request: dict[str, Any], version: str, *, keep_stderr: bool = True) -> dict[str, Any]:
    """Serve a request in a process that ends after it: the caller's folder and settings stay in place."""
    from agentcad.daemon import _request_env_overrides

    for key, value in _request_env_overrides(request.get("env")).items():
        if value is None:
            os.environ.pop(key, None)
        else:
            os.environ[key] = value
    os.chdir(request["cwd"])
    if keep_stderr:
        # A daemon's standard error goes to its log, so the script's is sent back to the caller.
        with tempfile.TemporaryFile() as errors:
            sys.stderr.flush()
            saved = os.dup(2)
            os.dup2(errors.fileno(), 2)
            try:
                answer = handle(request, version, keep_stderr=False)
            finally:
                sys.stderr.flush()
                os.dup2(saved, 2)
                os.close(saved)
            errors.seek(0)
            answer["result"]["stderr"] = errors.read().decode("utf-8", errors="replace")
        return answer
    try:
        result = execute(request)
        json.dumps(result)  # A script's own objects, such as a color, can be values that JSON has no form for.
        return {"type": "script_result", "version": version, "result": result}
    except _TimedOut:
        return {"type": "script_result", "version": version, "result": {"status": "timeout"}}
    except Exception as exc:  # The caller words the error. Without an answer it could only report a crash.
        import traceback

        return {"type": "script_result", "version": version, "result": {
            "status": "worker_error", "exception": f"{type(exc).__name__}: {exc}", "traceback": traceback.format_exc()}}


def main() -> None:
    from agentcad import __version__

    request = json.loads(sys.stdin.read())
    if request.get("spawn_daemon"):
        # The next request then finds a warm process. This one doesn't wait for it.
        from agentcad.commands._daemon_routing import maybe_spawn_daemon_for_next_run

        maybe_spawn_daemon_for_next_run()
    # Standard output carries the answer only. OpenCascade prints there while it writes files.
    reply = os.dup(1)
    os.dup2(2, 1)
    answer = json.dumps(handle(request, __version__, keep_stderr=False))
    sys.stdout.flush()
    with os.fdopen(reply, "w", encoding="utf-8") as out:
        out.write(answer)


if __name__ == "__main__":
    main()
