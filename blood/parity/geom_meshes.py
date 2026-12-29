"""Compare the meshes that `export` writes, byte for byte, which compare.py doesn't do for binary files.

A file may hold the same triangles in another order: OpenCascade sorts with the C++ library that it was compiled
with, and equal items may come out in any order. Such files are counted and named.

    python parity/geom_meshes.py [FILE...]
"""
import io
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import trimesh

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from compare import NATIVE, PYTHON, environment  # noqa: E402
from projects import samples  # noqa: E402

FORMATS = ("stl", "glb", "obj")


def triangles(data, fmt):
    """The triangles of a mesh file by their corners, in a fixed order. Each keeps its direction."""
    scene = trimesh.load(io.BytesIO(data), file_type=fmt, process=False)
    corners = np.concatenate([mesh.triangles for mesh in (scene.dump() if isinstance(scene, trimesh.Scene) else [scene])])
    out = []
    for t in corners.tolist():
        start = t.index(min(t))
        out.append((*t[start], *t[(start + 1) % 3], *t[(start + 2) % 3]))
    return sorted(out)


def export(program, master, work, name, home):
    if work.exists():
        shutil.rmtree(work)
    shutil.copytree(master, work, symlinks=True)
    subprocess.run([*program, "export", name, "--format", ",".join(FORMATS)], cwd=work, env=environment(home, {}),
                   capture_output=True, timeout=600)
    stem = Path(name).stem
    return {fmt: (work / f"{stem}.{fmt}") for fmt in FORMATS if (work / f"{stem}.{fmt}").is_file()}


def main():
    same = reordered = different = 0
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp).resolve()
        home, master, work = temp / "home", temp / "master", temp / "work"
        home.mkdir()
        master.mkdir()
        samples(master)
        for path in sorted(master.iterdir()):
            if len(sys.argv) > 1 and path.name not in sys.argv[1:]:
                continue
            if path.suffix.lower() not in (".step", ".stp", ".brep") or not path.is_file():
                continue
            want = {fmt: file.read_bytes() for fmt, file in export(PYTHON, master, work, path.name, home).items()}
            got = {fmt: file.read_bytes() for fmt, file in export([str(NATIVE)], master, work, path.name, home).items()}
            for fmt in sorted(want.keys() | got.keys()):
                if want.get(fmt) == got.get(fmt):
                    same += 1
                elif fmt in want and fmt in got and len(want[fmt]) == len(got[fmt]) and triangles(want[fmt], fmt) == triangles(got[fmt], fmt):
                    reordered += 1
                    print(f"ORDER  {path.name} {fmt}: the same triangles in another order")
                else:
                    different += 1
                    print(f"DIFFER {path.name} {fmt}: {len(want.get(fmt, b''))} bytes, native {len(got.get(fmt, b''))}")
    print(f"{same} files equal, {reordered} with another order, {different} not")
    sys.exit(bool(different))


if __name__ == "__main__":
    main()
