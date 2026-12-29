"""Compares the kernel's image operations with Pillow on random input.

    python blood/parity/image_operations.py
"""
import ctypes, json, os, random, sys, tempfile
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

NATIVE = Path(os.environ.get("AGENTCAD_NATIVE", Path(__file__).resolve().parent.parent / "build" / "bin" / "agentcad")).resolve()
lib = ctypes.CDLL(str(NATIVE.with_name("libagentcad_kernel" + (".dylib" if sys.platform == "darwin" else ".so"))))
lib.agentcad_kernel_call.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t,
                                     ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(ctypes.c_size_t)]
def call(name, **q):
    out, size, data = ctypes.c_void_p(), ctypes.c_size_t(), json.dumps(q).encode()
    status = lib.agentcad_kernel_call(name.encode(), len(name), data, len(data), ctypes.byref(out), ctypes.byref(size))
    text = ctypes.string_at(out, size.value).decode()
    if status: raise RuntimeError(f"{name}: {text}")
    return json.loads(text)

temp = Path(tempfile.mkdtemp())
def get(image):
    call("view_save", image=image, path=str(temp / "x.png"))
    with Image.open(temp / "x.png") as i: return i.copy()
def put(picture):
    n = len(picture.getbands())
    image = call("view_new", w=picture.width, h=picture.height, color=[0, 0, 0] if n == 3 else 0)["image"]
    # Paste pixel by pixel is slow, so make each image small.
    for y in range(picture.height):
        for x in range(picture.width):
            v = picture.getpixel((x, y))
            call("view_rect", image=image, box=[x, y, x, y], fill=list(v) if n == 3 else v)
    return image

failures = 0
def same(what, got, want):
    global failures
    if got.mode != want.mode or got.size != want.size or got.tobytes() != want.tobytes():
        failures += 1
        d = ImageChops.difference(got.convert("RGB"), want.convert("RGB")) if got.size == want.size else None
        print("DIFF", what, got.size, want.size, d and (d.getbbox(), d.getextrema()))

random.seed(1)
def noise(mode, w, h):
    return Image.frombytes(mode, (w, h), bytes(random.randrange(256) for _ in range(w * h * len(mode))))
def blob(w, h):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    for _ in range(3):
        x, y = random.randrange(w), random.randrange(h)
        d.rectangle((x, y, x + random.randrange(3, w // 2), y + random.randrange(3, h // 2)), fill=255)
    return m

# Both sides shrink or both grow, as agentcad's do; Pillow orders a mixed resize differently.
for w, h, tw, th in ((40, 30, 20, 15), (37, 41, 29, 33), (60, 44, 59, 44), (48, 36, 24, 18)):
    for mode in ("RGB", "L"):
        a = noise(mode, w, h)
        same(f"resize {mode} {w}x{h} {tw}x{th}", get(call("view_resize", image=put(a), w=tw, h=th)["image"]), a.resize((tw, th), Image.Resampling.LANCZOS))

a, m = noise("RGB", 48, 40), blob(48, 40)
ia, im = put(a), put(m)
grad = a.convert("L").filter(ImageFilter.GaussianBlur(radius=0.6)).filter(ImageFilter.FIND_EDGES).point(lambda v: 255 if v > 18 else 0)
def edge(image, mask):
    b = ImageChops.subtract(mask.filter(ImageFilter.MaxFilter(5)), mask.filter(ImageFilter.MinFilter(5)))
    g = image.convert("L").filter(ImageFilter.GaussianBlur(radius=0.6)).filter(ImageFilter.FIND_EDGES).point(lambda v: 255 if v > 18 else 0)
    return ImageChops.lighter(b, ImageChops.multiply(g, mask.filter(ImageFilter.MaxFilter(3))))
same("edge mask", get(call("view_edge_mask", image=ia, mask=im)["image"]), edge(a, m))
smooth = a.filter(ImageFilter.GaussianBlur(3))
same("edge mask smooth", get(call("view_edge_mask", image=put(smooth), mask=im)["image"]), edge(smooth, m))
diff = ImageChops.difference(a, Image.new("RGB", a.size, (100, 120, 140))).convert("L").point(lambda v: 255 if v > 120 else 0)
same("object mask", get(call("view_object_mask", image=ia, background=[100, 120, 140], threshold=120)["image"]), diff)
n = blob(48, 40)
for kind, f in (("multiply", ImageChops.multiply), ("subtract", ImageChops.subtract), ("lighter", ImageChops.lighter)):
    g = noise("L", 48, 40)
    same(kind, get(call("view_chop", a=im, b=put(g), kind=kind)["image"]), f(m, g))
base = noise("RGB", 48, 40)
for x, y, mask in ((0, 0, noise("L", 48, 40)), (5, -7, noise("L", 48, 40))):
    want = base.copy(); want.paste(a, (x, y), mask)
    ib = put(base); call("view_paste", dst=ib, src=ia, x=x, y=y, mask=put(mask)); same("paste", get(ib), want)
    want = base.copy(); want.paste((9, 200, 77), mask=mask)
    ib = put(base); call("view_paste", dst=ib, color=[9, 200, 77], mask=put(mask)); same("paste color", get(ib), want)

def canvas(w=200, h=60, color=(245, 245, 245)):
    return call("view_new", w=w, h=h, color=list(color))["image"], Image.new("RGB", (w, h), color)

texts = ["TOP", "BOTTOM", "UPPER ISO", "LOWER ISO", "A (previous) · v1_first", "B (current) · Wavy_Ta.fj gyqp", "COINCIDENT PROJECTED PIXELS",
         "REFERENCE-ONLY PROJECTION | A (previous) | x", "UPPER ISO | SILHOUETTE OVERLAP 87%", "X 60  Y 40  Z 12 mm | assembly coordinates",
         "face_v1_12", "0123456789", "APPROX. SHARED | 1,234.57 mm^3", "ORANGE: target shown through model", "é ü → ×", "1", "42", " x ", ""]
def font(size):
    """The font of agentcad's labels: `_image_label_font`."""
    try: return ImageFont.truetype("DejaVuSans.ttf", size=size)
    except OSError: return ImageFont.load_default(size=size)
for size in (10, 13, 15, 18, 20, 21, 24, 32, 72):
    for text in texts:
        want = list(ImageDraw.Draw(Image.new("RGB", (1, 1))).textbbox((0, 0), text, font=font(size)))
        got = call("view_textbbox", text=text, size=size)["box"]
        if got != want: failures += 1; print("DIFF bbox", size, repr(text), got, want)
        image, ref = canvas(int(size * 34) + 20, size * 2 + 10)
        call("view_text", image=image, x=10, y=4, text=text, size=size, color=[40, 40, 40])
        ImageDraw.Draw(ref).text((10, 4), text, fill=(40, 40, 40), font=font(size))
        same(f"text {size} {text!r}", get(image), ref)

for _ in range(150):
    image, ref = canvas(90, 70, (0, 0, 0))
    p = [random.randrange(-5, 95), random.randrange(-5, 75)]; q = [random.randrange(90), random.randrange(70)]
    width = random.choice([1, 2])
    if width == 1: q[random.randrange(2)] = p[0] if False else q[0]; p[0] = q[0]
    call("view_line", image=image, **{"from": p}, to=q, color=[255, 255, 255], width=width)
    ImageDraw.Draw(ref).line([tuple(p), tuple(q)], fill=(255, 255, 255), width=width)
    same(f"line {p} {q} {width}", get(image), ref)
image, ref = canvas(40, 40)
call("view_dot", image=image, x=17, y=19, color=[230, 95, 0]); ImageDraw.Draw(ref).ellipse((14, 16, 20, 22), fill=(230, 95, 0)); same("dot", get(image), ref)
image, ref = canvas(60, 40)
call("view_rect", image=image, box=[5, 6, 40, 30], fill=[255, 255, 255], outline=[150, 65, 0])
ImageDraw.Draw(ref).rectangle((5, 6, 40, 30), fill=(255, 255, 255), outline=(150, 65, 0)); same("rect", get(image), ref)
for size in (10, 14, 24, 32, 43, 60, 72):
    r, b = max(2, size // 4), max(1, size // 12)
    for w, h in ((size * 3, size + 2 * r), (2 * r + 4, 2 * r + 5)):
        image, ref = canvas(w + 10, h + 10, (9, 9, 9))
        call("view_rounded", image=image, box=[3, 4, 3 + w - 1, 4 + h - 1], radius=r, width=b, fill=[255, 255, 255], outline=[25, 25, 25])
        ImageDraw.Draw(ref).rounded_rectangle([(3, 4), (3 + w - 1, 4 + h - 1)], radius=r, fill=(255, 255, 255), outline=(25, 25, 25), width=b)
        same(f"rounded {size} {w}x{h}", get(image), ref)
print("failures:", failures)
sys.exit(bool(failures))
