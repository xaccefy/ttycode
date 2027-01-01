#!/usr/bin/env python3
"""Removes the hinting instructions from a TrueType font.

The renderer runs a font's own instructions when it has any and hints by itself otherwise, the way
FreeType's light mode does. The latter is how Chromium draws text on Linux, and so how the original
looks. Usage: strip-hints.py IN.ttf OUT.ttf (needs fonttools)
"""
import sys

from fontTools.ttLib import TTFont

font = TTFont(sys.argv[1])
for table in ("fpgm", "prep", "cvt ", "hdmx", "VDMX", "LTSH", "TTFA"):
    if table in font:
        del font[table]
glyphs = font["glyf"]
for name in glyphs.keys():
    glyphs[name].removeHinting()
font["maxp"].maxSizeOfInstructions = 0
font.save(sys.argv[2])
