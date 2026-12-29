"""Makes ui/FigtreeEdge-*.ttf, the window's font: Figtree, but a letter that
starts a text loses the space a font leaves before it, so words of every size
start exactly where they are put, big titles in line with small print.

It is a kerning rule in the font: a letter with nothing before it moves left
by its own space. Digits keep theirs, as rolling numbers draw each by itself.
Words drawn a piece at a time (lyrics) take plain Figtree.

python assets/make_edge_font.py
"""

import unicodedata

from fontTools.otlLib import builder
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables import otTables as ot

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

    for name in font["name"].names:
        if name.nameID in (1, 3, 4, 6, 16):
            name.string = name.toUnicode().replace("Figtree", "FigtreeEdge" if name.nameID == 6 else "Figtree Edge")
    font.save(f"ui/FigtreeEdge-{weight}.ttf")
