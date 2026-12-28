"""Makes ui/Figtree-Lyrics.ttf: Figtree Bold with the strokes of weight 660,
its own widths and kerning kept, so a line is laid out as in Bold.

python assets/make_lyrics_font.py <Figtree[wght].ttf, from github.com/google/fonts>
"""

import sys

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

WEIGHT = 660

bold = TTFont("ui/Figtree-Bold.ttf")
thin = instantiateVariableFont(TTFont(sys.argv[1]), {"wght": WEIGHT})
glyphs, thin_names = thin.getGlyphSet(), thin.getBestCmap()
codes = {name: code for code, name in bold.getBestCmap().items()}
drawn = {}
for name in bold.getGlyphOrder():
    source = thin_names[codes[name]] if name in codes else name
    # Centred in Bold's width.
    shift = (bold["hmtx"][name][0] - thin["hmtx"][source][0]) / 2
    outline, pen = DecomposingRecordingPen(glyphs), TTGlyphPen(None)
    glyphs[source].draw(outline)
    outline.replay(TransformPen(pen, (1, 0, 0, 1, shift, 0)))
    drawn[name] = pen.glyph()
for name, glyph in drawn.items():
    bold["glyf"][name] = glyph
    glyph.recalcBounds(bold["glyf"])
    bold["hmtx"][name] = (bold["hmtx"][name][0], glyph.xMin if glyph.numberOfContours else 0)
# Hints for the outlines replaced.
for table in ("fpgm", "prep", "cvt "):
    if table in bold:
        del bold[table]
for record in bold["name"].names:
    if record.nameID in (1, 3, 4, 6, 16):
        old = record.toUnicode()
        record.string = old.replace("Figtree", "FigtreeLyrics" if record.nameID == 6 else "Figtree Lyrics")
bold.save("ui/Figtree-Lyrics.ttf")
