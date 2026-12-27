"""The script worker that the native agentcad (rattle/) uses."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import pytest

from agentcad import daemon, script_worker

SCRIPT = """
print("hello from the script")
width = 30
a = Box(width, 20, 10)
b = Pos(40, 0, 0) * Cylinder(5, 10)
show_object(a, name="Plate", options={"color": "red"})
show_object(b, id="pin")
"""


def request(folder: Path, source: str = SCRIPT, **changes) -> dict:
    return {"type": "script", "source": source, "runtime": "build123d", "params": {}, "cwd": str(folder), "env": {},
            "step": str(folder / "out.step"), "shapes": str(folder / "shapes.bin"), **changes}


def read_shapes(path: Path) -> list:
    from OCP.BinTools import BinTools
    from OCP.TopoDS import TopoDS_Iterator, TopoDS_Shape

    whole = TopoDS_Shape()
    assert BinTools.Read_s(whole, str(path))
    found, it = [], TopoDS_Iterator(whole)
    while it.More():
        found.append(it.Value())
        it.Next()
    return found


def volume(shape) -> float:
    from OCP.BRepGProp import BRepGProp
    from OCP.GProp import GProp_GProps

    properties = GProp_GProps()
    BRepGProp.VolumeProperties_s(shape, properties)
    return properties.Mass()


def test_hands_over_the_result_and_its_parts(tmp_path):
    answer = script_worker.execute(request(tmp_path, params={"width": 40}))
    assert answer["status"] == "success"
    assert answer["output"] == "hello from the script\n"
    assert answer["output_type"] == "assembly"
    assert [(p["name"], p["explicit_id"], p["color"]) for p in answer["parts"]] == [("Plate", None, "red"), (None, "pin", None)]
    json.dumps(answer)
    whole, plate, pin = read_shapes(tmp_path / "shapes.bin")
    assert volume(plate) == pytest.approx(40 * 20 * 10)
    assert volume(whole) == pytest.approx(volume(plate) + volume(pin))
    # The parts are the same faces as in the result, not copies.
    from OCP.TopAbs import TopAbs_FACE
    from OCP.TopExp import TopExp
    from OCP.TopTools import TopTools_IndexedMapOfShape

    faces = TopTools_IndexedMapOfShape()
    TopExp.MapShapes_s(whole, TopAbs_FACE, faces)
    count = faces.Extent()
    TopExp.MapShapes_s(plate, TopAbs_FACE, faces)
    TopExp.MapShapes_s(pin, TopAbs_FACE, faces)
    assert faces.Extent() == count
    from agentcad.step_io import load_cad_shape

    assert volume(load_cad_shape(tmp_path / "out.step")) == pytest.approx(volume(whole))


@pytest.mark.parametrize("source, status", [
    ("show_object(Box(1, 1, 1)", "invalid_source"),
    ("show_object(Box(1, 1, 1) - nothing)", "execution_error"),
])
def test_reports_failures_without_files(tmp_path, source, status):
    answer = script_worker.execute(request(tmp_path, source))
    assert answer["status"] == status
    assert not (tmp_path / "out.step").exists() and not (tmp_path / "shapes.bin").exists()


def test_missing_folder_is_an_error_and_not_a_crash(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(os, "environ", os.environ.copy())
    answer = script_worker.handle(request(tmp_path, shapes=str(tmp_path / "none" / "shapes.bin")), "1")
    assert answer["result"]["status"] == "worker_error"
    assert "FileNotFoundError" in answer["result"]["exception"]


def test_fresh_process_serves_one_request(tmp_path):
    done = subprocess.run([sys.executable, "-m", "agentcad.script_worker"], input=json.dumps(request(tmp_path)),
                          capture_output=True, text=True, timeout=90, cwd="/")
    answer = json.loads(done.stdout)
    assert answer["type"] == "script_result" and answer["result"]["status"] == "success", done.stderr


@pytest.mark.skipif(not daemon.daemon_supported(), reason="needs fork and AF_UNIX")
def test_daemon_serves_scripts_from_a_warm_process(tmp_path, monkeypatch):
    monkeypatch.delenv("AGENTCAD_DAEMON", raising=False)
    # AF_UNIX paths are short on macOS, so keep them out of tmp_path.
    with tempfile.TemporaryDirectory(prefix="acad-", dir="/tmp") as short:
        paths = {"socket_path": short + "/d.sock", "pid_path": short + "/d.pid"}
        started = daemon.start_daemon(**paths, timeout_s=90)
        assert started["started"], started
        try:
            for folder in ("one", "two"):
                (tmp_path / folder).mkdir()
                begin = time.perf_counter()
                answer = daemon.send_request(request(tmp_path / folder), socket_path=paths["socket_path"])
                assert answer["type"] == "script_result" and answer["result"]["status"] == "success", answer
                assert (tmp_path / folder / "out.step").is_file()
            # A cold import of build123d takes well over a second.
            assert time.perf_counter() - begin < 1
            assert os.getcwd() != str(tmp_path / "two")
        finally:
            daemon.stop_daemon(**paths)
