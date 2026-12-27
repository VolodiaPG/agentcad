"""Prove the crates of this folder: python proved/prove.py [NAME...] [--wrong]

    --wrong      also change each crate in the ways of WRONG, one at a time, and see that the proof refuses each. A proof
                 that accepts wrong code would show that a contract says too little.
    RATTLE_SRC   a checkout of github.com/punnerud/rattle-mpe at the commit that the compiler was built from
    RATTLE_PROVE_CACHE   where the proofs of the standard library are kept (default: ~/.cache/rattle-prove)

The first run also proves the parts of the standard library that these crates use. That takes about 25 minutes and 4 GB of
disk. After that, a crate takes about 15 seconds.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Each is a mistake that is easy to make: the crate, the code and what stands in its place.
WRONG = [
    ("voxels", "x + 1 < self.nx", "x < self.nx"),  # reads the first cell of the next row
    ("voxels", "self.is_in(region, at - layer)", "self.is_in(region, at - self.nx)"),
    ("voxels", "Region::Candidate => cell == 2 || cell == 3", "Region::Candidate => cell == 2"),
    ("voxels", "if cells.is_empty() || ", "if "),
    ("versions", "Some(used + 1)", "Some(used)"),  # gives out a number that is in use
    ("versions", "if number > used {\n                used = number;", "if number < used {\n                used = number;"),
    ("versions", "name.push(b'_');", "name.push(b'0');"),  # version 1 would look like version 10
    ("versions", "write(number / 10, out)", "write(number / 100, out)"),
    ("versions", "if used >= LIMIT - 1 {\n        return None;\n    }", ""),
    ("json_text", "digit(unit / 0x100 % 0x10)", "digit(unit / 0x10 % 0x10)"),
    ("json_text", "0x5c => b'\\\\',", ""),  # a backslash would start an escape
    ("json_text", "0xdc00 + (code - 0x10000) % 0x400", "0xdc00 + code % 0x3ff"),
    ("json_text", "} else if byte < 32 {", "} else if byte < 31 {"),
    ("json_text", "left: 4, value: 0", "left: 3, value: 0"),
]
# How the prover says that a claim is false, or that a proof of it doesn't fit.
REASONS = ("has goals that its tactic doesn't prove", "finds no proof", "the two types")


def crates():
    """The proved crates of the program, with what each depends on."""
    lines = (HERE.parent / "programs" / "agentcad" / "program.crates").read_text().splitlines()
    return {m[1]: m[2].split() for m in (re.match(r"(\w+)\s+\.\./\.\./proved/\S+\s*(.*)", line) for line in lines) if m}


def prove(name, needs, folder, work):
    """What the proof driver says, or None if every proof is accepted."""
    driver = Path(os.environ["RATTLE_SRC"]) / "rattle" / "tools" / "prove" / "rattle-prove"
    words = ["bash", driver, "--rattle", shutil.which("rattle"), "--prove-only", "--work", work, ",".join([f"{name}={folder}", *needs])]
    done = subprocess.run([str(w) for w in words], capture_output=True, text=True)
    return None if done.returncode == 0 else done.stdout + done.stderr


def main():
    known = crates()
    names = [a for a in sys.argv[1:] if not a.startswith("-")] or list(known)
    failed = 0
    with tempfile.TemporaryDirectory() as temp:
        for name in names:
            refusal = prove(name, known[name], HERE / name, Path(temp) / name)
            print(f"{'FAIL ' if refusal else 'ok   '} {name}", flush=True)
            if refusal:
                failed += 1
                print(refusal)
        for index, (name, right, wrong) in enumerate(WRONG if "--wrong" in sys.argv else []):
            if name not in names:
                continue
            copy = Path(temp) / f"wrong{index}" / name
            shutil.copytree(HERE / name, copy)
            code = copy / "src" / "lib.rt"
            assert code.read_text().count(right) == 1, f"{name} doesn't have {right!r} once"
            code.write_text(code.read_text().replace(right, wrong))
            refusal = prove(name, known[name], copy, copy.parent / "work")
            # Code that doesn't compile doesn't count, nor does an edit that only gives a goal another name.
            refused = refusal and any(reason in refusal for reason in REASONS)
            print(f"{'ok   ' if refused else 'FAIL '} refuses {name}: {' '.join(right.split())!r} as {' '.join(wrong.split())!r}", flush=True)
            if not refused:
                failed += 1
                print(refusal or "It was accepted.")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
