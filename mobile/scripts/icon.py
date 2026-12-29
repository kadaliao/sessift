#!/usr/bin/env python3
"""Render the phone icons from the desktop app's icon (gui/macos/icon.svg).

    mobile/scripts/icon.py

icon.png is the tile filling the whole square, as iOS and Android mask it
themselves; icon-foreground.png is the glyph alone on a transparent square,
inside the safe zone of Android's adaptive icons, whose background is a
color (mygo.json). Needs Playwright (Chromium); the outputs are checked in.
"""

import re
from pathlib import Path

from playwright.sync_api import sync_playwright

OUT = Path(__file__).resolve().parent.parent / "resources"
SVG = (OUT.parent.parent / "gui" / "macos" / "icon.svg").read_text()

# The desktop tile and its shadow; the glyph is everything after it.
TILE = re.compile(r'\s*<!-- The tile:.*?/>\n', re.S)
defs, glyph = TILE.split(SVG, maxsplit=1)
glyph = glyph.replace("</svg>", "")
head = defs + "\n"


def svg(body: str) -> str:
    return head + body + "</svg>"


def scaled(k: float) -> str:
    return f'<g transform="translate(512 512) scale({k}) translate(-512 -512)">{glyph}</g>'


# The tile fills the whole square; the glyph grows a little, not as much.
FULL = svg('<rect width="1024" height="1024" fill="url(#bg)"/>' + scaled(1.1))
# Android shows the middle 66 of 108 dp at least: the glyph fits in it.
FOREGROUND = svg(scaled(0.74))


def render(page, src: str, out: Path) -> None:
    page.set_viewport_size({"width": 1024, "height": 1024})
    page.set_content(f"<html><body style='margin:0;background:transparent'>{src}</body></html>")
    page.locator("svg").screenshot(path=str(out), omit_background=True)


with sync_playwright() as p:
    b = p.chromium.launch()
    page = b.new_page()
    render(page, FULL, OUT / "icon.png")
    render(page, FOREGROUND, OUT / "icon-foreground.png")
    b.close()
