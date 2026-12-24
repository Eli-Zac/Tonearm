"""Draws what Tonearm Mixes' covers need that the app can't draw itself.

A mix's cover is three of its artists in strips, each a duotone in the
scene's colours, with the mix's number big and white at the top right
(docs/tonearm-dj.md, "The cover: strips"). The app draws the strips
(crates/tonearm-core/src/dj_cover.rs) and lays a number from here over
them, as it has no fonts of its own:

- assets/dj/num-01.png .. num-05.png, num-radio.png: the number, white
  with a soft shadow, see-through around it, 640 square.
- assets/dj/live.png: Tonearm DJ's own cover, a record under the logo's
  sound wave in the same colours.
- site/public/dj/01.png .. 05.png, radio.png: a cover with no photos, the
  logo's sound wave in strips of Tonearm Radio's colours, for Cast and
  Discord, which need an address, and for when the photos can't be had.
  Served by the site (deploy site/).
- site/public/media/mix-01.webp .. mix-05.webp: the same in five of the
  scenes' colours, for the landing page.

Run it after changing them: `python assets/render_dj_covers.py`. Needs
Pillow.
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
OUT = ROOT / "site" / "public" / "dj"
MEDIA = ROOT / "site" / "public" / "media"
NUMBERS = HERE / "dj"
FONTS = ROOT / "site" / "public" / "fonts"

SIZE = 640
SS = 2  # drawn this many times over, then scaled down
# Tonearm Radio's colours: deep, mid, light.
RADIO = DEEP, MID, LIGHT = (0x3D, 0x0C, 0x1C), (0xFF, 0x7A, 0x4F), (0xFF, 0xC4, 0x6B)
# Scenes' colours, as dj_scenes.rs has them, for the landing page's covers.
SCENES = {
    "01": ((0x24, 0x12, 0x3F), (0xB0, 0x7C, 0xE0), (0xF4, 0xB6, 0xD2)),
    "02": ((0x26, 0x07, 0x0F), (0xE0, 0x34, 0x4A), (0xFF, 0x8A, 0x6E)),
    "03": ((0x06, 0x2A, 0x33), (0x2F, 0xB3, 0xC9), (0x8F, 0xF0, 0xE0)),
    "04": ((0x2B, 0x16, 0x06), (0xE0, 0x8A, 0x2C), (0xFF, 0xD2, 0x7A)),
    "05": ((0x0B, 0x16, 0x38), (0x4F, 0x78, 0xE0), (0xA9, 0xC8, 0xFF)),
}
GAP = 6  # between the strips, as dj_cover.rs

LABELS = ["01", "02", "03", "04", "05", "radio"]

# The logo's sound wave: each bar's x, top and bottom in its 64 units.
BARS = [(13.6, 25, 39), (22.8, 19, 45), (32, 13, 51), (41.2, 19, 45), (50.4, 25, 39)]


def number(label):
    """The number at the top right, white with a soft shadow, see-through."""
    size = SIZE * SS
    text = "Radio" if label == "radio" else label
    face = ImageFont.truetype(str(FONTS / "Figtree-ExtraBold.ttf"), (120 if label == "radio" else 200) * SS)
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    left, top, right, bottom = d.textbbox((0, 0), text, font=face)
    x = size - 40 * SS - right
    y = 36 * SS - top
    shadow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).text((x, y + 6 * SS), text, font=face, fill=(0, 0, 0, 110))
    shadow = shadow.filter(ImageFilter.GaussianBlur(18 * SS))
    img = Image.alpha_composite(img, shadow)
    ImageDraw.Draw(img).text((x, y), text, font=face, fill=(255, 255, 255, 255))
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def wave(img, share, middle):
    """The logo's sound wave in white: `share` of the picture wide, its
    middle `middle` of the way down."""
    size = img.width
    d = ImageDraw.Draw(img)
    unit = size * share / 64
    ox, oy = (size - 64 * unit) / 2, size * middle - 32 * unit
    for x, top, bottom in BARS:
        w = 6 * unit
        d.rounded_rectangle([ox + (x - 3) * unit, oy + top * unit, ox + (x - 3) * unit + w, oy + bottom * unit], radius=w / 2, fill=(255, 255, 255))


def blend(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def live():
    """Tonearm DJ's cover: a record on the mixes' colours, light to mid
    down it, with the sound wave on its label."""
    size = SIZE * SS
    img = Image.new("RGB", (size, size))
    d = ImageDraw.Draw(img)
    for y in range(size):
        d.line([(0, y), (size, y)], fill=blend(LIGHT, MID, y / size))

    def disc(radius, fill):
        r = size * radius
        d.ellipse([size / 2 - r, size / 2 - r, size / 2 + r, size / 2 + r], fill=fill)

    disc(0.43, DEEP)
    for n in range(7):
        disc(0.405 - n * 0.024, blend(DEEP, MID, 0.16))
        disc(0.402 - n * 0.024, DEEP)
    disc(0.225, MID)
    wave(img, 0.36, 0.5)
    return img.resize((SIZE, SIZE), Image.LANCZOS)


def still(label, colours=RADIO):
    """The cover with no photos: three strips, light, mid, light, fading to
    the deep colour, the logo's sound wave across them, and the number."""
    deep, mid, light = colours
    size = SIZE * SS
    img = Image.new("RGB", (size, size), deep)
    strip = (size - 2 * GAP * SS) // 3
    for n, colour in enumerate([light, mid, light]):
        left = n * (strip + GAP * SS)
        for y in range(size):
            t = y / size
            c = tuple(int(colour[i] * (1 - t) * 0.55 + deep[i] * (1 - (1 - t) * 0.55)) for i in range(3))
            ImageDraw.Draw(img).line([(left, y), (left + strip - 1, y)], fill=c)
    wave(img, 0.55, 0.58)
    img = img.resize((SIZE, SIZE), Image.LANCZOS).convert("RGBA")
    return Image.alpha_composite(img, number(label)).convert("RGB")


def main():
    NUMBERS.mkdir(parents=True, exist_ok=True)
    OUT.mkdir(parents=True, exist_ok=True)
    for old in NUMBERS.glob("*.png"):
        old.unlink()
    for label in LABELS:
        number(label).save(NUMBERS / f"num-{label}.png", optimize=True)
        still(label).save(OUT / f"{label}.png", optimize=True)
    for label, colours in SCENES.items():
        still(label, colours).resize((480, 480), Image.LANCZOS).save(MEDIA / f"mix-{label}.webp", quality=90)
    live().save(NUMBERS / "live.png", optimize=True)
    print("ok")


if __name__ == "__main__":
    main()
