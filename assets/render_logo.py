"""Draws the Tonearm logo (assets/logo.svg) into the Windows icon file, and
the December one in its hat (assets/logo-christmas.svg) into another.

Run it after changing either: `python assets/render_logo.py`. Needs
Pillow. Each size is drawn on its own, four times over and scaled down, so
small icons stay sharp.
"""
from math import cos, radians, sin
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
TOP, BOTTOM = (0xFF, 0x4A, 0x4A), (0xD9, 0x1E, 0x2B)
HAT_TOP, HAT_BOTTOM = (0xE0, 0x24, 0x34), (0xA8, 0x0F, 0x1F)
WHITE = (255, 255, 255, 255)
# The sound wave, in the logo's 64 units: five bars, mirrored about the middle.
HEIGHTS = [14, 26, 38, 26, 14]
WIDTH, GAP = 6.0, 3.2


def gradient(size: int, box, top, bottom) -> Image.Image:
    """A diagonal gradient across `box` (left, top, right, bottom), in pixels."""
    grad = Image.new("RGBA", (size, size))
    g = grad.load()
    left, up, right, down = box
    for y in range(size):
        for x in range(size):
            t = min(1, max(0, ((x - left) / (right - left) + (y - up) / (down - up)) / 2))
            g[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)) + (255,)
    return grad


def curve(points, steps=24):
    """The points along a run of cubic curves: a start, then three each."""
    out = [points[0]]
    for i in range(1, len(points), 3):
        p = [out[-1], *points[i:i + 3]]
        for s in range(1, steps + 1):
            t = s / steps
            w = [(1 - t) ** 3, 3 * t * (1 - t) ** 2, 3 * t * t * (1 - t), t ** 3]
            out.append(tuple(sum(k * q[axis] for k, q in zip(w, p)) for axis in (0, 1)))
    return out


def hat(img: Image.Image, k: float):
    """The Santa hat, leaning over the disc's top right."""
    a = radians(27)

    def turned(x, y):
        x, y = x - 40, y - 20
        return ((40 + x * cos(a) - y * sin(a)) * k, (20 + x * sin(a) + y * cos(a)) * k)

    cloth = [turned(*p) for p in curve([
        (26.5, 18.5), (27.5, 10.5), (32, 2.5), (40.5, 1), (49.5, -0.5), (57, 4), (59.2, 13),
        (56, 10), (52.8, 9.8), (50.6, 11.8), (52.2, 13.8), (53, 16), (53.4, 18.5)])]
    mask = Image.new("L", img.size, 0)
    ImageDraw.Draw(mask).polygon(cloth, fill=255)
    xs, ys = zip(*cloth)
    img.paste(gradient(img.width, (min(xs), min(ys), max(xs), max(ys)), HAT_TOP, HAT_BOTTOM), (0, 0), mask)

    d = ImageDraw.Draw(img)
    r = 3.9 * k
    ends = [turned(26.9, 19.7), turned(52.5, 19.7)]
    d.line(ends, fill=WHITE, width=round(2 * r))
    for x, y in [*ends, turned(59.2, 13.6)]:
        d.ellipse([x - r, y - r, x + r, y + r], fill=WHITE)


def render(px: int, christmas: bool = False) -> Image.Image:
    ss = 4
    size = px * ss
    k = size / 64  # grid units to pixels
    # The disc's middle and size. It makes room for the hat.
    cx, cy, scale = (28, 37, 26 / 30) if christmas else (32, 32, 1)
    r = 30 * scale
    disc = [(cx - r) * k, (cy - r) * k, (cx + r) * k, (cy + r) * k]

    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).ellipse(disc, fill=255)
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    img.paste(gradient(size, disc, TOP, BOTTOM), (0, 0), mask)

    d = ImageDraw.Draw(img)
    total = len(HEIGHTS) * WIDTH + (len(HEIGHTS) - 1) * GAP
    x = -total / 2
    for h in HEIGHTS:
        d.rounded_rectangle([(cx + x * scale) * k, (cy - h / 2 * scale) * k,
                             (cx + (x + WIDTH) * scale) * k, (cy + h / 2 * scale) * k],
                            radius=WIDTH / 2 * scale * k, fill=WHITE)
        x += WIDTH + GAP
    if christmas:
        hat(img, k)

    return img.resize((px, px), Image.LANCZOS)


def write(name: str, christmas: bool):
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = {px: render(px, christmas) for px in sizes}
    images[256].save(HERE / name, sizes=[(p, p) for p in sizes],
                     append_images=[images[p] for p in sizes if p != 256])
    print(f"wrote assets/{name}")


if __name__ == "__main__":
    write("tonearm.ico", False)
    write("tonearm-christmas.ico", True)
