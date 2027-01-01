"""Makes the window's fonts. ui/FigtreeEdge-*.ttf is Figtree, but a letter that
starts a text loses the space a font leaves before it, so words of every size
start exactly where they are put, big titles in line with small print.

It is a kerning rule in the font: a letter with nothing before it moves left
by its own space. Digits keep theirs, as rolling numbers draw each by itself.
Words drawn a piece at a time (lyrics) take plain Figtree.

ui/FigtreeFigures-*.ttf is that with Figtree's tabular digits in place of its
own, all as wide: Slint can't ask a font for its `tnum` feature.

python assets/make_edge_font.py
"""

import unicodedata

from fontTools.otlLib import builder
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables import otTables as ot


def save(font, was, now, weight):
    for name in font["name"].names:
        if name.nameID in (1, 3, 4, 6, 16):
            tight = name.nameID == 6
            old, new = (n.replace(" ", "") if tight else n for n in (was, now))
            name.string = name.toUnicode().replace(old, new)
    font.save(f"ui/{now.replace(' ', '')}-{weight}.ttf")


def tabular(font):
    """Each digit's tabular form, as the font's `tnum` feature has them."""
    gsub = font["GSUB"].table
    record = next(r for r in gsub.FeatureList.FeatureRecord if r.FeatureTag == "tnum")
    forms = {}
    for index in record.Feature.LookupListIndex:
        for subtable in gsub.LookupList.Lookup[index].SubTable:
            forms |= getattr(subtable, "ExtSubTable", subtable).mapping
    return forms


for weight in ("Regular", "Medium", "SemiBold", "Bold", "ExtraBold"):
    font = TTFont(f"ui/Figtree-{weight}.ttf")
    order = font.getReverseGlyphMap()
    spaces = {
        name: font["hmtx"][name][1]
        for code, name in font.getBestCmap().items()
        if unicodedata.category(chr(code)).startswith("L") and font["hmtx"][name][1] > 0
    }
    gpos = font["GPOS"].table
    lookups = gpos.LookupList.Lookup

    move = builder.buildLookup(
        builder.buildSinglePos({n: builder.buildValue({"XPlacement": -s, "XAdvance": -s}) for n, s in spaces.items()}, order)
    )

    def rule(before, records):
        st = ot.ChainContextPos()
        st.Format = 3
        st.BacktrackCoverage = [builder.buildCoverage(before, order)] if before else []
        st.InputCoverage = [builder.buildCoverage(spaces, order)]
        st.LookAheadCoverage = []
        st.PosLookupRecord = records
        st.BacktrackGlyphCount, st.InputGlyphCount = len(st.BacktrackCoverage), 1
        st.LookAheadGlyphCount, st.PosCount = 0, len(records)
        return st

    record = ot.PosLookupRecord()
    record.SequenceIndex, record.LookupListIndex = 0, len(lookups)
    # The first that fits is taken: after anything at all, nothing is done.
    first = builder.buildLookup([rule(font.getGlyphOrder(), []), rule(None, [record])])
    lookups += [move, first]
    gpos.LookupList.LookupCount = len(lookups)
    for entry in gpos.FeatureList.FeatureRecord:
        if entry.FeatureTag == "kern":
            entry.Feature.LookupListIndex.append(len(lookups) - 1)
            entry.Feature.LookupCount = len(entry.Feature.LookupListIndex)

    save(font, "Figtree", "Figtree Edge", weight)

    forms = tabular(font)
    for table in font["cmap"].tables:
        # Some tables are one and the same: a digit done already stays.
        table.cmap.update({code: forms.get(glyph, glyph) for code, glyph in table.cmap.items() if chr(code) in "0123456789"})
    save(font, "Figtree Edge", "Figtree Figures", weight)
