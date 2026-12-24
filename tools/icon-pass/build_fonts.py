"""Cuts both apps' icon fonts from the full Phosphor fonts in assets/icons.

Each weight keeps exactly the glyphs assets/icons/icons.json lists in it,
moved sideways where the file says (`shift`, in 1/256ths of the size) and
grown about its middle where its ink is far smaller than the rest
(`scale`), and the Windows and Android builds get the same files.

    python tools/icon-pass/build_fonts.py

Needs fontTools (pip install fonttools).
"""

from __future__ import annotations

import json
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "assets" / "icons"
OUT = {
    "regular": [ROOT / "ui" / "phosphor.ttf", ROOT / "android/app/src/main/res/font/phosphor.ttf"],
    "fill": [ROOT / "ui" / "phosphor-fill.ttf", ROOT / "android/app/src/main/res/font/phosphor_fill.ttf"],
}
FULL = {"regular": SOURCE / "Phosphor.ttf", "fill": SOURCE / "Phosphor-Fill.ttf"}


def cut(weight: str, glyphs: list[dict]) -> TTFont:
    wanted = [g for g in glyphs if weight in g["weights"]]
    font = TTFont(FULL[weight])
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


def main() -> None:
    glyphs = json.loads((SOURCE / "icons.json").read_text(encoding="utf-8"))["glyphs"]
    for weight, paths in OUT.items():
        font = cut(weight, glyphs)
        for path in paths:
            font.save(path)
        print(f"{weight}: {len(font.getBestCmap())} glyphs -> " + ", ".join(str(p.relative_to(ROOT)) for p in paths))


if __name__ == "__main__":
    main()
