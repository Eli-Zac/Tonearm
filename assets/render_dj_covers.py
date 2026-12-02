"""Draws the Tonearm DJ mix covers' bands and still covers.

A mix's cover is the art of its first song with a band across the bottom,
as YouTube Music's My Mix covers: the band is in the style of the update
dialog and the Discord banner, a diagonal gradient in the mood's colours
with a record's grooves arcing up from below, "TONEARM DJ" and the mood's
name. The apps lay the band over the art (crates/tonearm-core/src/dj.rs
builds the bands in):

- assets/dj/<mood>.png: the band, see-through above it.
- site/public/dj/<mood>.png: the cover with no art, the logo's sound wave
  over the gradient, for Cast and Discord, which need an address. Served
  by the site (deploy site/).

Run it after changing them: `python assets/render_dj_covers.py`. Needs
Pillow.
"""
import math
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
OUT = ROOT / "site" / "public" / "dj"
BANDS = HERE / "dj"
FONTS = ROOT / "site" / "public" / "fonts"

SIZE = 640
SS = 2  # drawn this many times over, then scaled down
DARK = (0x1C, 0x1C, 0x21)

# slug: (title, the top left colour, the middle colour)
MOODS = {
    "chill": ("Chill", (0x2B, 0xB5, 0xA8), (0x1B, 0x4F, 0x72)),
    "feel-good": ("Feel good", (0xF7, 0xB7, 0x33), (0xE2, 0x55, 0x2B)),
    "late-night": ("Late night", (0x7A, 0x5C, 0xFF), (0x3A, 0x1F, 0x8F)),
    "energy": ("Energy", (0xEC, 0x34, 0x3A), (0x8E, 0x1B, 0x3A)),
    "slow-burn": ("Slow burn", (0xFF, 0x7A, 0x45), (0x9B, 0x1F, 0x5A)),
}

# The logo's sound wave (ui/tonearm-wave.svg), in its 64 units: each bar's
# left edge, top and bottom; all 8 wide with round ends.
BARS = [(4, 22, 42), (16, 13, 51), (28, 4, 60), (40, 13, 51), (52, 22, 42)]


def mix(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def gradient(size, top, middle):
    """135 degrees: `top` at the top left, `middle` at 45%, dark at the end."""
    small = 128
    img = Image.new("RGB", (small, small))
    px = img.load()
    for y in range(small):
        for x in range(small):
            t = (x + y) / (2 * (small - 1))
            px[x, y] = mix(top, middle, t / 0.45) if t < 0.45 else mix(middle, DARK, (t - 0.45) / 0.55)
    return img.resize((size, size), Image.BICUBIC).convert("RGBA")


def light(size):
    """A soft white light from the top right corner."""
    layer = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    r = size * 0.8
    cx, cy = size * 0.95, -size * 0.1
    small = 128
    a = Image.new("L", (small, small))
    px = a.load()
    for y in range(small):
        for x in range(small):
            d = math.hypot(x / small * size - cx, y / small * size - cy) / r
            px[x, y] = round(0x40 * max(0.0, 1 - d / 0.7)) if d < 0.7 else 0
    a = a.resize((size, size), Image.BICUBIC)
    layer.putalpha(a)
    white = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    white.putalpha(a)
    return white


def grooves(size):
    """The record's grooves, its middle below the cover, every ninth a
    track gap a touch brighter, and a sheen where the light catches them."""
    layer = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    cx, cy = size / 2, size * 1.12
    step = size / 90
    r, i = size * 0.42, 0
    while r < size * 1.6:
        gap = i % 9 == 8
        alpha = 0x48 if gap else 0x22
        d.ellipse([cx - r, cy - r, cx + r, cy + r], outline=(255, 255, 255, alpha), width=round(1.4 * SS))
        r += step * (1.8 if gap else 1.0)
        i += 1
    # The sheen: a faint band of light across the grooves, up and to the left.
    sheen = Image.new("L", (size, size), 0)
    ImageDraw.Draw(sheen).pieslice([cx - size * 1.6, cy - size * 1.6, cx + size * 1.6, cy + size * 1.6],
                                   start=228, end=250, fill=34)
    sheen = sheen.filter(ImageFilter.GaussianBlur(size / 18))
    ring = Image.new("L", (size, size), 0)
    ImageDraw.Draw(ring).ellipse([cx - size * 1.6, cy - size * 1.6, cx + size * 1.6, cy + size * 1.6], fill=255)
    ImageDraw.Draw(ring).ellipse([cx - size * 0.42, cy - size * 0.42, cx + size * 0.42, cy + size * 0.42], fill=0)
    sheen = Image.composite(sheen, Image.new("L", (size, size), 0), ring)
    white = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    white.putalpha(sheen)
    return Image.alpha_composite(layer, white)


def wave(img, cx, cy, side):
    """The logo's sound wave alone, `side` square, centred on cx, cy, with
    a soft shadow under it."""
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    k = side / 64
    ox, oy = cx - side / 2, cy - side / 2
    for left, top, bottom in BARS:
        d.rounded_rectangle([ox + left * k, oy + top * k, ox + (left + 8) * k, oy + bottom * k],
                            radius=4 * k, fill=(255, 255, 255, 255))
    shadow = Image.new("RGBA", img.size, (0, 0, 0, 0))
    shadow.putalpha(layer.getchannel("A").point(lambda a: a * 0.3).filter(ImageFilter.GaussianBlur(12 * SS)))
    return Image.alpha_composite(Image.alpha_composite(img, shadow), layer)


def spaced(d, xy, text, face, fill, spacing):
    x, y = xy
    for ch in text:
        d.text((x, y), ch, font=face, fill=fill)
        x += d.textlength(ch, font=face) + spacing


BAND = 0.22  # the band's share of the cover's height


def background(size, top, middle):
    img = gradient(size, top, middle)
    img = Image.alpha_composite(img, light(size))
    return Image.alpha_composite(img, grooves(size))


def band(title, top, middle):
    """The band across the bottom, see-through above it: the mood's
    gradient and grooves (the bottom of `background`), "TONEARM DJ" and the
    mood's name. The apps lay it over the mix's art."""
    size = SIZE * SS
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    y = round(size * (1 - BAND))
    img.paste(background(size, top, middle).crop((0, y, size, size)), (0, y))
    words = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(words)
    big = ImageFont.truetype(str(FONTS / "Figtree-ExtraBold.ttf"), 76 * SS)
    small = ImageFont.truetype(str(FONTS / "Figtree-ExtraBold.ttf"), 20 * SS)
    spaced(d, (31 * SS, y + 18 * SS), "TONEARM DJ", small, (255, 255, 255, 0xD9), 2.6 * SS)
    d.text((28 * SS, y + 40 * SS), title, font=big, fill=(255, 255, 255, 255))
    shadow = Image.new("RGBA", img.size, (0, 0, 0, 0))
    shadow.putalpha(words.getchannel("A").point(lambda a: a * 0.3).filter(ImageFilter.GaussianBlur(8 * SS)))
    img = Image.alpha_composite(img, shadow)
    img = Image.alpha_composite(img, words)
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def still(title, top, middle):
    """The cover with no art: the mood's gradient and grooves, the logo's
    sound wave above the band. For Cast and Discord, which need an address,
    and for when the art cannot be had."""
    size = SIZE * SS
    img = background(size, top, middle)
    img = wave(img, size / 2, size * (1 - BAND) / 2, 150 * SS)
    img = img.resize((SIZE, SIZE), Image.LANCZOS)
    return Image.alpha_composite(img, band(title, top, middle)).convert("RGB")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    BANDS.mkdir(parents=True, exist_ok=True)
    for slug, (title, top, middle) in MOODS.items():
        band(title, top, middle).save(BANDS / f"{slug}.png", optimize=True)
        still(title, top, middle).save(OUT / f"{slug}.png", optimize=True)
        print(f"wrote assets/dj/{slug}.png and site/public/dj/{slug}.png")


if __name__ == "__main__":
    main()
