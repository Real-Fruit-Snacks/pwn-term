"""Regenerate the native icons, site artwork and repository covers with RFS v3.3.2."""

import argparse
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
ART = DOCS / "assets"
ASSETS = ROOT / "assets"

# Preserve the folded edge and the cursor when the title bar switches to Day.
DAY = {
    "#050507": "#FFFFFF",
    "#245D85": "#82BCD9",
    "#374653": "#BDC9D3",
    "#74B8E8": "#23628C",
    "#F5F7F9": "#0D1823",
    "#F06E2B": "#CA4812",
}


def icons(tools):
    source = DOCS / "icon.svg"
    kit = tools / "make-app-icon.py"
    subprocess.run([
        sys.executable, "-B", kit, "--svg", source, "--out", DOCS,
        "--favicon-pngs", "--desktop-ico", ASSETS / "pwn-term.ico",
    ], check=True)
    render = runpy.run_path(str(kit))["render_png"]
    dark = source.read_text(encoding="utf-8")
    light = re.sub(r"#[0-9A-F]{6}", lambda m: DAY[m[0]], dark)
    for name, svg in (("icon-64", dark), ("icon-light-64", light)):
        pixels = render(svg, 64).convert("RGBA")
        (ASSETS / f"{name}.rgba").write_bytes(pixels.tobytes())
    print("[ok] Rendered the two native title bar icons")


def artwork(tools):
    landscape = runpy.run_path(str(tools / "make-afterglow.py"))["fragment"]
    drawing = (ROOT / "tools/prompt.svg").read_text(encoding="utf-8")
    prompt = drawing.split(">", 1)[1].rsplit("</svg>", 1)[0]
    # The cover generator nests this 2:1 image in a 528 x 448 panel.
    # Align the prompt's optical center (870, 410) to the panel midpoint.
    for theme in ("dark", "light"):
        # Keep the geese against the sun and clear of the folded prompt.
        sky = landscape(theme)
        if sky.count('<g class="birds"') != 1:
            raise ValueError("Review the Afterglow flock placement")
        sky = sky.replace('<g class="birds"', '<g class="birds" transform="translate(-14 87) scale(.77)"')
        art = f"""<svg xmlns="http://www.w3.org/2000/svg" x="-223.2" width="896" height="448" viewBox="0 0 1600 800" role="img" aria-label="A steel prompt and orange cursor reflected in an alpine lake at sunrise">
<g transform="translate(-8 -31) scale(1.14)">{sky}</g>
{prompt}</svg>
"""
        (ART / f"prompt-{theme}.svg").write_text(art, encoding="utf-8", newline="\n")
    # The README selects a finished still when the reader requests reduced motion.
    with TemporaryDirectory() as tmp:
        subprocess.run([
            sys.executable, "-B", tools / "make-cover.py", ART / "cover.toml", "--out", tmp,
        ], check=True)
        for theme in ("dark", "light"):
            for name in (f"cover-{theme}.svg", f"cover-{theme}.png", f"social-{theme}.png"):
                shutil.copyfile(Path(tmp) / name, ART / name)
    print("[ok] Rendered the site, README and social artwork")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--brand", type=Path, default=ROOT.parent / "rfs-brand",
                        help="Path to the RFS v3.3.2 checkout")
    args = parser.parse_args()
    tools = args.brand.resolve() / "tools"
    for name in ("make-app-icon.py", "make-afterglow.py", "make-cover.py"):
        if not (tools / name).is_file():
            parser.error(f"Missing {name} in {tools}")
    icons(tools)
    artwork(tools)
