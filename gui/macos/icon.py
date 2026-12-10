#!/usr/bin/env python3
"""Render icon.svg into AppIcon.icns (the .app's icon) and icon.png (the Dock icon when the
program runs outside the .app, as with `cargo run`).

    gui/macos/icon.py

Needs Playwright (Chromium) and macOS's iconutil. The outputs are checked in, so building the
app does not need either.
"""

import shutil
import subprocess
import tempfile
from pathlib import Path

from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
SVG = (HERE / "icon.svg").read_text()

# iconutil's names: icon_<size>x<size>[@2x].png
SIZES = [(16, 1), (16, 2), (32, 1), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)]


def render(page, px: int, out: Path) -> None:
    page.set_viewport_size({"width": px, "height": px})
    page.set_content(
        f"<html><body style='margin:0;background:transparent'>"
        f"<div style='width:{px}px;height:{px}px'>{SVG.replace('width=\"1024\" height=\"1024\"', f'width=\"{px}\" height=\"{px}\"')}</div>"
        f"</body></html>"
    )
    page.screenshot(path=str(out), omit_background=True, clip={"x": 0, "y": 0, "width": px, "height": px})


def main() -> None:
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as p:
        browser = p.chromium.launch()
        page = browser.new_page(device_scale_factor=1)
        iconset = Path(tmp) / "AppIcon.iconset"
        iconset.mkdir()
        for size, scale in SIZES:
            name = f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
            render(page, size * scale, iconset / name)
        render(page, 256, HERE / "icon.png")
        browser.close()
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(HERE / "AppIcon.icns")], check=True)
    print(HERE / "AppIcon.icns")


if __name__ == "__main__":
    main()
