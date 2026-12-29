"""Compare JSON, number formats, hashes, paths and times with Python on random input.

    python blood/parity/formats.py
"""
import datetime, hashlib, json, os, pathlib, random, shlex, struct, subprocess, sys, tempfile, tomllib

random.seed(7)
ALPHABET = "ab \"\\\n\t\r\b\f\x7f\x01/é—漢😀'$`{}[]:,0"

def number():
    pick = random.random()
    if pick < .3: return random.randint(-10**6, 10**6)
    if pick < .5: return round(random.uniform(-1e4, 1e4), random.randint(0, 6))
    if pick < .6: return random.choice([0.0, -0.0, 1e16, 1e15, 9999999999999998.0, 1e-4, 1e-5, 1e22, 5e-324, 1.7976931348623157e308, 0.5, 2.5, 1.005])
    while True:
        v = struct.unpack("d", random.randbytes(8))[0]
        if v == v and abs(v) != float("inf"): return v

def text(): return "".join(random.choice(ALPHABET) for _ in range(random.randint(0, 9)))

def value(depth=0):
    pick = random.random()
    if depth > 3 or pick < .5: return random.choice([None, True, False, number(), number(), text()])
    if pick < .75: return [value(depth + 1) for _ in range(random.randint(0, 4))]
    return {text(): value(depth + 1) for _ in range(random.randint(0, 4))}

def general(v, n): return f"{v:.{n}g}"

def whole(v):
    if isinstance(v, str): return "".join("\ufffd" if 0xd800 <= ord(c) < 0xe000 else c for c in v)
    if isinstance(v, list): return [whole(x) for x in v]
    if isinstance(v, dict): return {whole(k): whole(x) for k, x in v.items()}
    return v

def bad(t):
    # Half of a surrogate pair has no UTF-8 form, so the native reader puts U+FFFD in its place.
    try: return json.dumps(whole(json.loads(t)))
    except ValueError as e: return f"error {e}"

cases = []
for _ in range(4000):
    v = value()
    cases.append((["dumps", v], [json.dumps(v), json.dumps(v, indent=2), json.dumps(v, sort_keys=True), json.dumps(v, indent=2, sort_keys=True),
                  json.dumps(v, sort_keys=True, separators=(",", ":")), json.dumps(v, separators=(",", ":"))]))
for _ in range(1500):
    t = json.dumps(value()); at = random.randint(0, len(t)); t = random.choice([t[:at], t[:at] + random.choice("{}[],:\"x\n1") + t[at:]])
    cases.append((["bad", t], bad(t)))
for _ in range(6000):
    v = float(random.choice([number(), random.uniform(-1000, 1000), random.randint(-99999, 99999) / 1000 + .0005])); n = random.randint(0, 6)
    if abs(v) > 1e250: continue
    if random.random() < .2: v = random.randint(1, 10**(n + 1)) * 10.0 ** random.randint(1, 9) + 5 * 10.0 ** random.randint(0, 8)  # often an exact half
    cases.append((["round", [v, n]], [repr(round(v, n)) if n else repr(float(round(v, 0))), f"{v:.{n}f}", f"{v:g}", general(v, n)]))
for _ in range(400):
    t = text() * random.randint(0, 30); cases.append((["sha", t], hashlib.sha256(t.encode()).hexdigest())); cases.append((["quote", t], shlex.quote(t)))
links = pathlib.Path(tempfile.mkdtemp()).resolve(); (links / "real" / "Deep").mkdir(parents=True)
for name, target in {"there": "real", "gone": "nothing/x", "up": "real/../real/Deep", "far": "/tmp/none", "loop": "loop", "chain": "gone"}.items(): (links / name).symlink_to(target)
for p in [*(f"{links}/{x}" for x in ("there/Deep", "gone", "gone/more", "up/..", "far/a", "chain", "real/deep", "there/none/../Deep", "gone/../real")), "/tmp", "/tmp/../etc/hosts", "nope/x/../y", ".", "/var/tmp/./zz", "/", "a//b/", "../..", "/etc/none/../../tmp"]:
    cases.append((["resolve", p], str(pathlib.Path(p).resolve())))
for n in (55, 56, 63, 64, 65, 1000, 300000): cases.append((["sha", "x" * n], hashlib.sha256(b"x" * n).hexdigest()))
PIECES = ["a", "b", "a.b", "a.b.c", '"q.r"', "'x'", "=", " = ", "=", "1", "-0", "+7", "0x1F", "0b11", "0o17", "1_000", "01", "1.5", "1.", "6e-3", "1e5",
          "inf", "-nan", "true", "false", '"text"', r'"\n\u00e9\U0001F600"', r'"\ud800"', r'"\q"', r"'lit\'", '"""long\n text\\\n   more""""', "'''\na'b'''",
          "1979-05-27", "1979-02-30", "1979-05-27T07:32:00Z", "07:32:00.5", "1979-05-27 07:32:00-08:00", "[", "]", "[[", "]]", "{", "}", ",", ".", "#c",
          "\n", "\n", "\n", "\r\n", " ", "\t", "é", "\x01", '"open', "build_dir"]
VALUES = ["1", "2.5", '"s"', "'s'", "true", "[1, 2]", "[1, # c\n 2,\n]", "{x = 1, y.z = 2}", "{}", "[]", "[{a = 1}, {b = [2]}]", "1979-05-27",
          '"""a\nb"""', "0x_1", "1__0", "nan", "{x = 1, x = 2}", "{x = {y = 1}, x.z = 2}", "[1 2]", "{a = 1"]

def toml_document():
    if random.random() < .4: return "".join(random.choice(PIECES) for _ in range(random.randint(1, 9)))
    key = lambda: ".".join(random.choice(["a", "b", "c", '"d e"', "build_dir"]) for _ in range(random.choice([1, 1, 1, 2, 3])))
    kinds = [lambda: f"{key()} = {random.choice(VALUES)}", lambda: f"[{key()}]", lambda: f"[[{key()}]]", lambda: "# note", lambda: "", lambda: f"  {key()}='x' # y"]
    lines = [random.choice([kinds[0], *kinds])() for _ in range(random.randint(1, 8))]
    return random.choice(["\n", "\n", "\r\n"]).join(lines)

def holds_time(v): return isinstance(v, (datetime.date, datetime.time)) or isinstance(v, (list, dict)) and any(map(holds_time, v.values() if isinstance(v, dict) else v))

for _ in range(12000):
    t = toml_document()
    try: found = tomllib.loads(t)
    except ValueError as e: found = f"error {e}"
    if not holds_time(found): cases.append((["toml", t], found if isinstance(found, str) else json.dumps(found)))  # the native reader keeps the text of a date
for a, b in [("/a/b/c", "/a/d"), ("/a", "/a"), ("/a", "/a/b/c"), ("/", "/x"), ("/x/y", "/")]: cases.append((["relpath", [a, b]], os.path.relpath(a, b)))
for _ in range(500):
    us = random.randint(0, 4 * 10**15) if random.random() < .9 else random.randint(0, 4 * 10**9) * 10**6
    cases.append((["iso", us * 1000], (datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc) + datetime.timedelta(microseconds=us)).isoformat()))
PROGRAM = os.environ.get("AGENTCAD_PROBES", str(pathlib.Path(__file__).resolve().parent.parent / "build" / "bin" / "probes"))
run = subprocess.run([PROGRAM, "formats"], input="\n".join(json.dumps(c) for c, _ in cases), capture_output=True, text=True)
lines = run.stdout.splitlines()
wrong = [(c, w, g) for (c, w), g in zip(cases, lines) if json.loads(g) != w]
print(f"{len(cases)} cases, {len(lines)} answers, {len(wrong)} wrong, exit {run.returncode}", run.stderr[-300:])
for c, w, g in wrong[:12]: print(" case", json.dumps(c)[:200], "\n  want", json.dumps(w)[:300], "\n  got ", g[:300])
sys.exit(bool(wrong) or len(lines) != len(cases))
