#!/usr/bin/env python3
"""Draws the brAInstorm mark and wordmark as plain SVG paths.
Usage: make.py BricolageGrotesque.ttf   (needs fonttools; the font is under the OFL)"""
import sys, pathlib
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
OUT = pathlib.Path(__file__).parent
INK, PAPER, CORAL, MINT, VOLT = '#16141F', '#F7F4EC', '#FF7D5C', '#3ED3AE', '#FFD02E'
# Two voices, and the spark between them: a waveform whose middle bar is lightning.
BOLT = 'M71 14 L43 68 H60 L55 114 L86 56 H68 Z'
def bar(x, h, fill): return f'<rect x="{x-5.5}" y="{64-h/2}" width="11" height="{h}" rx="5.5" fill="{fill}"/>'
def mark(left=CORAL, right=MINT, bolt=VOLT):
    return (bar(13.5, 38, left) + bar(31.5, 66, left)
            + f'<path d="{BOLT}" fill="{bolt}" stroke="{bolt}" stroke-width="5" stroke-linejoin="round"/>'
            + bar(96.5, 46, right) + bar(114.5, 20, right))
def svg(w, h, body): return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}">{body}</svg>\n'
def inset(body, s): return f'<g transform="translate({64-64*s} {64-64*s}) scale({s})">{body}</g>'
def save(name, text): (OUT / name).write_text(text)
save('mark.svg', svg(128, 128, mark()))
save('mark-mono.svg', svg(128, 128, mark('currentColor', 'currentColor', 'currentColor')))
save('icon.svg', svg(128, 128, f'<rect x="6" y="6" width="116" height="116" rx="28" fill="{INK}"/>' + inset(mark(), .74)))
base = sys.argv[1]
fonts = {w: instantiateVariableFont(TTFont(base), {'wght': w, 'wdth': 100, 'opsz': 48}) for w in (500, 800)}
def word(text_fill, ai_fill, size=92, y=92, x=0):
    out = []
    for part, w, fill in (('br', 500, text_fill), ('AI', 800, ai_fill), ('nstorm', 500, text_fill)):
        f = fonts[w]; s = size / f['head'].unitsPerEm; glyphs, cmap = f.getGlyphSet(), f.getBestCmap(); d = ''
        for ch in part:
            g = cmap[ord(ch)]; pen = SVGPathPen(glyphs, lambda v: f'{v:.1f}'.rstrip('0').rstrip('.'))
            glyphs[g].draw(TransformPen(pen, (s, 0, 0, -s, x, y))); d += pen.getCommands(); x += glyphs[g].width * s - .8
        out.append(f'<path d="{d}" fill="{fill}"/>')
    return ''.join(out), x
for name, text, ai in (('dark', PAPER, VOLT), ('light', INK, '#E2502C')):
    body, w = word(text, ai); save(f'wordmark-{name}.svg', svg(round(w + 2), 120, body))
    body, w = word(text, ai, x=146, y=94)
    m = mark() if name == 'dark' else mark('#F0623F', '#17A583', '#F2B600')
    save(f'logo-{name}.svg', svg(round(w + 4), 128, m + body))
