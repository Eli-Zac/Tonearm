"""Cuts both apps' icon fonts from the full Phosphor fonts in assets/icons.

Each weight keeps exactly the glyphs assets/icons/icons.json lists in it,
moved sideways where the file says (`shift`, in 1/256ths of the size) and
grown about its middle where its ink is far smaller than the rest
(`scale`), and the Windows and Android builds get the same files. A glyph
with a `shape` is one of our own marks, drawn in from `shapes`. The
Android pictures under `drawables` are written from the glyphs too.

    python tools/icon-pass/build_fonts.py

Needs fontTools (pip install fonttools).
"""

from __future__ import annotations

import json
import re
from pathlib import Path

from fontTools import subset
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "assets" / "icons"
OUT = {
    "regular": [ROOT / "ui" / "phosphor.ttf", ROOT / "android/app/src/main/res/font/phosphor.ttf"],
    "fill": [ROOT / "ui" / "phosphor-fill.ttf", ROOT / "android/app/src/main/res/font/phosphor_fill.ttf"],
}
DRAWABLES = ROOT / "android/app/src/main/res/drawable"
FULL = {"regular": SOURCE / "Phosphor.ttf", "fill": SOURCE / "Phosphor-Fill.ttf"}


def draw_in(font: TTFont, g: dict, shape: dict) -> None:
    """Adds a mark of our own to the font, filling its em as Phosphor's do."""
    upm = font["head"].unitsPerEm
    scale = upm / shape["box"]
    pen = TTGlyphPen(None)
    top = font["hhea"].ascent
    edge = (shape["box"] - shape.get("ink", shape["box"])) / 2 * scale
    parse_path(shape["path"], TransformPen(Cu2QuPen(pen, 1.0), (scale, 0, 0, -scale, edge, top - edge)))
    name = g["name"]
    font.setGlyphOrder(font.getGlyphOrder() + [name])
    font["glyf"][name] = pen.glyph()
    font["hmtx"][name] = (upm, 0)
    for table in font["cmap"].tables:
        if table.isUnicode():
            table.cmap[int(g["code"], 16)] = name


def logo(file: str) -> dict:
    """A logo's file as a shape: its 24 units inked at 81% of the size."""
    svg = (SOURCE / file).read_text(encoding="utf-8")
    return {"box": 24 / 0.81, "ink": 24, "path": re.search(r'<path d="([^"]+)"', svg)[1]}


def cut(weight: str, glyphs: list[dict], shapes: dict) -> TTFont:
    wanted = [g for g in glyphs if weight in g["weights"]]
    font = TTFont(FULL[weight])
    for g in wanted:
        if "shape" in g:
            draw_in(font, g, shapes[g["shape"]])
        if "logo" in g:
            draw_in(font, g, logo(g["logo"]))
    options = subset.Options()
    options.layout_features = []
    options.name_IDs = ["*"]
    options.notdef_outline = True
    options.recalc_bounds = True
    sub = subset.Subsetter(options)
    sub.populate(unicodes=[int(g["code"], 16) for g in wanted])
    sub.subset(font)
    upm = font["head"].unitsPerEm
    cmap = font.getBestCmap()
    glyf = font["glyf"]
    for g in wanted:
        shift = g.get("shift", {}).get(weight, 0)
        scale = g.get("scale", {}).get(weight, 1)
        if not shift and scale == 1:
            continue
        name = cmap[int(g["code"], 16)]
        glyph = glyf[name]
        glyph.recalcBounds(glyf)
        coords, _, _ = glyph.getCoordinates(glyf)
        if scale != 1:
            # About the ink's own middle, so it stays where it was.
            cx, cy = (glyph.xMin + glyph.xMax) / 2, (glyph.yMin + glyph.yMax) / 2
            coords.translate((-cx, -cy))
            coords.scale((scale, scale))
            coords.translate((cx, cy))
            coords.toInt()
        if shift:
            coords.translate((round(shift * upm / 256), 0))
    # Phosphor's files keep stale bounds and a left side bearing of 0 for
    # every glyph; renderers that place a glyph by its bearing then draw it
    # against the left edge. Both are set from the outline.
    for name in font.getGlyphOrder():
        glyph = glyf[name]
        glyph.recalcBounds(glyf)
        width, _ = font["hmtx"][name]
        font["hmtx"][name] = (width, glyph.xMin if glyph.numberOfContours else 0)
    missing = [g["name"] for g in wanted if int(g["code"], 16) not in cmap]
    if missing:
        raise SystemExit(f"not in Phosphor {weight}: {', '.join(missing)}")
    return font


def write_drawable(name: str, glyph: str, weight: str, fonts: dict, codes: dict) -> None:
    font = fonts[weight]
    pen = SVGPathPen(font.getGlyphSet())
    font.getGlyphSet()[font.getBestCmap()[codes[glyph]]].draw(pen)
    upm, top = font["head"].unitsPerEm, font["hhea"].ascent
    (DRAWABLES / f"{name}.xml").write_text(
        f"""<?xml version="1.0" encoding="utf-8"?>
<!-- The {weight} "{glyph}" glyph, made by tools/icon-pass/build_fonts.py:
     change assets/icons/icons.json, not this. -->
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="24dp"
    android:height="24dp"
    android:viewportWidth="{upm}"
    android:viewportHeight="{upm}">
    <group android:scaleY="-1" android:translateY="{top}">
        <path
            android:fillColor="#FFFFFFFF"
            android:pathData="{pen.getCommands()}" />
    </group>
</vector>
""",
        encoding="utf-8",
    )


def main() -> None:
    sheet = json.loads((SOURCE / "icons.json").read_text(encoding="utf-8"))
    glyphs = sheet["glyphs"]
    fonts = {}
    for weight, paths in OUT.items():
        font = fonts[weight] = cut(weight, glyphs, sheet["shapes"])
        for path in paths:
            font.save(path)
        print(f"{weight}: {len(font.getBestCmap())} glyphs -> " + ", ".join(str(p.relative_to(ROOT)) for p in paths))
    codes = {g["name"]: int(g["code"], 16) for g in glyphs}
    for name, spec in sheet["drawables"].items():
        if name != "about":
            write_drawable(name, *spec, fonts, codes)


if __name__ == "__main__":
    main()
