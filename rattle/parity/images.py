"""Compare the PNG files that the Python and the native command of each case make, pixel by pixel.

    python rattle/parity/images.py [CASE_FILE] [-k TEXT] [--keep FOLDER]

It reports, for each PNG, the size, the share of pixels that differ and the largest difference per channel. The accepted
difference is none: both programs draw with the same OpenCascade libraries and the same software renderer, and the
native image code repeats Pillow's arithmetic, so any differing pixel means that a setting or an operation differs.
The native program draws on the GPU unless it is told not to, as it is here. So each case also runs on the GPU, and
those images may differ from Python's within NEARLY: rounding, and the edges that a triangle's border falls on.
Where two edges lie at the same depth, such as a section cap's outline on the cut body's edges, the software renderer
decides by thread timing which one shows, in either program. So a case with a differing image runs again, up to three
times in all, and an image passes when one run of each program gives equal pixels. The PNG bytes are not compared, since the two encoders compress differently. The geometry sheet, which no ported
command makes yet, is the one exception to the tolerance; programs/render/check_api.py compares it and says why.
"""
import argparse
import shutil
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageChops

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare


# The share of pixels that may differ at all, and by more than 8 of 255.
NEARLY = (0.005, 0.0005)


def pixels(want, got, allowed=(0, 0)):
    """(equal, text) for two PNG files."""
    with Image.open(want) as a, Image.open(got) as b:
        if a.size != b.size or a.mode != b.mode: return False, f"{b.size} {b.mode}, want {a.size} {a.mode}"
        channels = ImageChops.difference(a.convert("RGB"), b.convert("RGB")).split()
        most = tuple(c.getextrema()[1] for c in channels)
        any_channel = ImageChops.lighter(ImageChops.lighter(channels[0], channels[1]), channels[2])
        counts, size = any_channel.histogram(), a.width * a.height
        share, far = sum(counts[1:]) / size, sum(counts[9:]) / size
        return share <= allowed[0] and far <= allowed[1], f"{a.width}x{a.height}  differing {share:.4%}, far {far:.4%}  largest {most}"


def made(master, project):
    """The PNG files that are new or changed."""
    return {p.relative_to(project) for p in project.rglob("*.png")
            if not (master / p.relative_to(project)).is_file() or p.read_bytes() != (master / p.relative_to(project)).read_bytes()}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("file", nargs="?", type=Path, default=Path(__file__).resolve().parent / "cases" / "render.py")
    parser.add_argument("-k", default="", help="comma-separated parts of case names")
    parser.add_argument("--keep", type=Path, help="copy differing pairs here")
    options = parser.parse_args()
    good = bad = 0
    with tempfile.TemporaryDirectory(prefix="acad-images-") as temp:
        temp = Path(temp).resolve()
        home = temp / "home"; home.mkdir()
        masters = {}
        for case in compare.load(options.file):
            if not any(k in case["name"] for k in options.k.split(",")) or case.get("defer"): continue
            setup = case.get("setup")
            if setup not in masters:
                master = temp / f"master{len(masters)}"; work = temp / "project"
                if work.exists(): shutil.rmtree(work)
                work.mkdir()
                values = setup(work) if setup else None
                work.rename(master)
                masters[setup] = (master, values or {})
            master, values = masters[setup]
            results = {}
            for attempt in range(1, 4):
                compare.execute(compare.PYTHON, case, master, temp / "project", values, home)
                wanted = made(master, temp / "project")
                if (temp / "python").exists(): shutil.rmtree(temp / "python")
                (temp / "project").rename(temp / "python")
                native = dict(case, env={**(case.get("env") or {}), "AGENTCAD_NATIVE_ONLY": "1"})
                compare.execute([str(compare.NATIVE)], native, master, temp / "project", values, home)
                found = made(master, temp / "project")
                for name in sorted(wanted | found):
                    if results.get(name, (False,))[0]: continue
                    if name not in wanted or name not in found:
                        results[name] = (False, f"only made by {'Python' if name in wanted else 'the native program'}", attempt)
                        continue
                    results[name] = (*pixels(temp / "python" / name, temp / "project" / name), attempt)
                    if not results[name][0] and options.keep:
                        options.keep.mkdir(parents=True, exist_ok=True)
                        stem = f"{case['name']}_{name.stem}"
                        shutil.copy(temp / "python" / name, options.keep / f"{stem}_python.png")
                        shutil.copy(temp / "project" / name, options.keep / f"{stem}_native.png")
                if all(r[0] for r in results.values()): break
            on_gpu = dict(native, env={**native["env"], "AGENTCAD_SOFTWARE_RENDERING": ""})
            compare.execute([str(compare.NATIVE)], on_gpu, master, temp / "project", values, home)
            for name in sorted(wanted | made(master, temp / "project")):
                shown = temp / "project" / name
                found = pixels(temp / "python" / name, shown, NEARLY) if name in wanted and shown.is_file() else (False, "made by only one of them")
                results[f"{name} (GPU)"] = (*found, 1)
                if not found[0] and options.keep and shown.is_file():
                    options.keep.mkdir(parents=True, exist_ok=True)
                    shutil.copy(shown, options.keep / f"{case['name']}_{name.stem}_gpu.png")
            for name, (equal, text, attempt) in sorted(results.items(), key=lambda r: str(r[0])):
                good += equal; bad += not equal
                print(f"{'ok   ' if equal else 'FAIL '} {case['name']}/{name}  {text}" + (f"  (run {attempt})" if attempt > 1 else ""), flush=True)
    print(f"{good} images equal, {bad} not")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
