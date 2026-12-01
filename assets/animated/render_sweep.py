"""Draws the logo's Sweep animation (a dip travelling across the five bars,
left to right, then a rest) into the files beside this script:

- logo-sweep.svg   an animated SVG: any size, loops by itself in a browser,
                   an <img>, the site or the Cast receiver. The one to use as
                   a loader on the web.
- logo-sweep.webp  animated, with smooth edges on any background.
- logo-sweep.gif   animated, for anywhere that only takes a GIF (hard edges
                   round the disc, as GIF has no partial transparency).

and each again as logo-sweep-square.*: the bars on a full red square, as
assets/logo-square.svg, for places that crop icons themselves. The square's
GIF has no hard edges, as it has no transparent corners to cut.

Run it after changing the logo or the timing:
`python assets/animated/render_sweep.py`.
Needs Pillow. The timing is the constants below; an app drawing it as a
loader itself (Slint, Compose) can use `heights(t)` as it is.
"""
import math
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
TOP, BOTTOM = (0xFF, 0x4A, 0x4A), (0xD9, 0x1E, 0x2B)
# The logo, in its 64 units (assets/logo.svg): five bars 6 wide, round ends.
# The square one (assets/logo-square.svg) has the same bars.
BARS_X = [10.6, 19.8, 29.0, 38.2, 47.4]
HEIGHTS = [14, 26, 38, 26, 14]
BAR_W = 6.0

PERIOD = 2.4    # seconds a loop takes
SWEEP = 1.5     # seconds of it the dip takes to cross; the rest it rests
DEPTH = 0.45    # a bar at the dip's centre drops to 55% of its height
SPREAD = 0.42   # half-width of the dip, in spans across the bars (0 to 1)


def ease(t: float) -> float:
    """In and out along a sine: no sudden start or stop."""
    return 0.5 - 0.5 * math.cos(math.pi * t)


def bump(d: float) -> float:
    """A raised cosine: 1 at its centre, falling smoothly to 0 at +-SPREAD."""
    return 0.0 if abs(d) >= SPREAD else 0.5 + 0.5 * math.cos(math.pi * d / SPREAD)


def heights(t: float) -> list[float]:
    """Each bar's height, in logo units, `t` seconds into the loop. The dip
    starts and ends off the edges, so every bar is whole at the seam."""
    t %= PERIOD
    p = ease(t / SWEEP) if t < SWEEP else 1.0
    centre = -SPREAD + p * (1 + 2 * SPREAD)
    out = []
    for i, full in enumerate(HEIGHTS):
        pos = i / (len(HEIGHTS) - 1)
        out.append(max(BAR_W, full * (1 - DEPTH * bump(pos - centre))))
    return out


# ------------------------------------------------------------------ raster

def disc(size: int, square: bool = False) -> Image.Image:
    """The red disc with its diagonal gradient, on transparent; `square`,
    the gradient filling the whole square instead."""
    k = size / 64
    # Corner to corner: the colour depends on x + y.
    grad = Image.new("RGBA", (size, size))
    px = grad.load()
    row = [tuple(round(a + (b - a) * (s / (2 * (size - 1)))) for a, b in zip(TOP, BOTTOM)) for s in range(2 * size)]
    for y in range(size):
        for x in range(size):
            px[x, y] = row[x + y] + (255,)
    if square:
        return grad
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).ellipse([2 * k, 2 * k, 62 * k, 62 * k], fill=255)
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.paste(grad, (0, 0), mask)
    return out


def frames(px: int, fps: int, square: bool = False) -> list[Image.Image]:
    ss = 4
    size = px * ss
    k = size / 64
    base = disc(size, square)
    out = []
    count = round(PERIOD * fps)
    for n in range(count):
        img = base.copy()
        d = ImageDraw.Draw(img)
        for x, h in zip(BARS_X, heights(n / fps)):
            d.rounded_rectangle([x * k, (32 - h / 2) * k, (x + BAR_W) * k, (32 + h / 2) * k],
                                radius=BAR_W / 2 * k, fill=(255, 255, 255, 255))
        out.append(img.resize((px, px), Image.LANCZOS))
    return out


def save_webp(images: list[Image.Image], fps: int, path: Path) -> None:
    images[0].save(path, save_all=True, append_images=images[1:], duration=round(1000 / fps),
                   loop=0, lossless=True, method=6)


def save_gif(images: list[Image.Image], fps: int, path: Path) -> None:
    clear = 255
    out = []
    for img in images:
        rgb = img.convert("RGB").quantize(colors=255, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
        palette = rgb.getpalette()[: 255 * 3] + [0, 0, 0]
        rgb.putpalette(palette)
        alpha = img.getchannel("A").point(lambda a: 255 if a < 128 else 0)
        rgb.paste(clear, (0, 0), alpha)
        out.append(rgb)
    out[0].save(path, save_all=True, append_images=out[1:], duration=round(1000 / fps),
                loop=0, transparency=clear, disposal=2, optimize=False)


# --------------------------------------------------------------------- svg

def svg(samples: int = 96, square: bool = False) -> str:
    """The animation as SVG: each bar's y and height sampled through the
    loop, played straight through (linear between samples), so it moves as
    the formula does without needing any script. `square` puts the bars on
    a full red square instead of the disc."""
    times = [i / samples for i in range(samples + 1)]
    lines = [
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="256" height="256">',
        f"  <!-- Tonearm logo{', square' if square else ''}, Sweep: drawn by assets/animated/render_sweep.py.",
        f"       Loops every {PERIOD:g} s. Edit the script, not this file. -->",
        "  <defs>",
        '    <linearGradient id="red" x1="0" y1="0" x2="1" y2="1">',
        '      <stop offset="0" stop-color="#ff4a4a"/>',
        '      <stop offset="1" stop-color="#d91e2b"/>',
        "    </linearGradient>",
        "  </defs>",
        '  <rect width="64" height="64" fill="url(#red)"/>' if square
        else '  <circle cx="32" cy="32" r="30" fill="url(#red)"/>',
        '  <g fill="#ffffff">',
    ]
    key_times = ";".join(f"{t:.4f}".rstrip("0").rstrip(".") or "0" for t in times)
    for i, (x, full) in enumerate(zip(BARS_X, HEIGHTS)):
        hs = [heights(t * PERIOD)[i] for t in times]
        hs[-1] = hs[0]
        h_vals = ";".join(f"{h:.3f}" for h in hs)
        y_vals = ";".join(f"{32 - h / 2:.3f}" for h in hs)
        lines += [
            f'    <rect x="{x:g}" y="{32 - full / 2:g}" width="{BAR_W:g}" height="{full:g}" rx="3">',
            f'      <animate attributeName="height" dur="{PERIOD:g}s" repeatCount="indefinite" calcMode="linear"',
            f'               keyTimes="{key_times}" values="{h_vals}"/>',
            f'      <animate attributeName="y" dur="{PERIOD:g}s" repeatCount="indefinite" calcMode="linear"',
            f'               keyTimes="{key_times}" values="{y_vals}"/>',
            "    </rect>",
        ]
    lines += ["  </g>", "</svg>", ""]
    return "\n".join(lines)


if __name__ == "__main__":
    fps = 50
    for name, square in (("logo-sweep", False), ("logo-sweep-square", True)):
        (HERE / f"{name}.svg").write_text(svg(square=square), encoding="utf-8")
        images = frames(256, fps, square)
        save_webp(images, fps, HERE / f"{name}.webp")
        save_gif(images, fps, HERE / f"{name}.gif")
        for ext in ("svg", "webp", "gif"):
            print(f"{name}.{ext}", (HERE / f"{name}.{ext}").stat().st_size // 1024, "KB")
