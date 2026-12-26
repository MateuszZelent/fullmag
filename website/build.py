#!/usr/bin/env python3
"""Package the public website from versioned FullMag sources."""

from __future__ import annotations

import argparse
from html import escape
import re
import shutil
from pathlib import Path


WEBSITE = Path(__file__).resolve().parent
ROOT = WEBSITE.parent
LEGACY_DOCS = "https://fullmag.mzelent.pl"
CURRENT_DOCS = "https://docs.fullmag.mzelent.pl"
DOCS = ROOT / "public_docs/site"
UI = DOCS / "_static/images/ui"
FONTS = ROOT / "apps/control-room/public/fonts"
TUTORIALS = DOCS / "_static/images/tutorials"
CRYSTAL = TUTORIALS / "control-room-magnonic-crystal-fmr"
ASSETS = {
    "fullmag-theme-preference.js": DOCS / "_static/fullmag-theme-preference.js",
    "CITATION.bib": ROOT / "CITATION.bib",
    "logo.png": ROOT / "apps/desktop/src-tauri/icons/icon.png",
    "logo.svg": ROOT / "apps/control-room/public/brand/fullmag-favicon.svg",
    "logo-mark.svg": ROOT / "apps/control-room/public/brand/fullmag-logo-vector.svg",
    "favicon.svg": ROOT / "apps/control-room/public/brand/fullmag-favicon.svg",
    "favicon.ico": ROOT / "apps/control-room/public/favicon.ico",
    "inter.woff2": FONTS / "InterVariable-v4.1.woff2",
    "LICENSE-Inter-OFL.txt": FONTS / "LICENSE-Inter-OFL.txt",
    "workspace.png": CRYSTAL / "c06-fem-eigen-mode-3d.png",
    "mesh.png": CRYSTAL / "b04-fem-shared-domain-mesh.png",
    "spectrum.png": CRYSTAL / "b08-fem-analyze-fmr-spectrum.png",
    "eigenmode.png": UI / "viewport-3d-eigenmode-spatial-profile.png",
    "dispersion.png": TUTORIALS / "control-room-spin-wave-dispersion/13-dispersion-skf-2d.png",
    "hysteresis.png": UI / "charts-hysteresis-loop-playback.png",
    "antidot-data.json": DOCS / "_static/data/mc-fmr-tutorial-data.json",
    "fege-trajectory.png": DOCS / "_static/tutorials/skyrmion-fege/trajectory.png",
    "fdm-benchmark.csv": ROOT / "benchmarks/mumax3-fdm-fem/benchmark_summary.csv",
}


def build(output: Path, docs_base: str) -> None:
    if docs_base not in (CURRENT_DOCS, LEGACY_DOCS):
        raise ValueError(f"Unsupported FullMag documentation origin: {docs_base}")
    if output.exists() and any(output.iterdir()):
        raise ValueError(f"Output directory must be empty: {output}")
    output.mkdir(parents=True, exist_ok=True)
    shutil.copytree(WEBSITE / "site", output, dirs_exist_ok=True)
    shutil.copyfile(
        ROOT / "apps/control-room/public/brand/hybrid-assembly-renderer.mjs",
        output / "intro-renderer.mjs",
    )
    theme_head = (WEBSITE / "theme-head.html").read_text(encoding="utf-8")
    header = (WEBSITE / "header.html").read_text(encoding="utf-8")
    footer = (WEBSITE / "footer.html").read_text(encoding="utf-8")
    bibtex = ASSETS["CITATION.bib"].read_text(encoding="utf-8")
    for page in output.glob("*.html"):
        html = page.read_text(encoding="utf-8")
        html = html.replace("@@THEME_HEAD@@", theme_head)
        html = html.replace("@@THEME_CSS@@", "/theme.css" if page.name == "404.html" else "theme.css")
        theme_script = "assets/fullmag-theme-preference.js"
        html = html.replace("@@THEME_SCRIPT@@", "/" + theme_script if page.name == "404.html" else theme_script)
        asset_prefix = "/" if page.name == "404.html" else ""
        html = html.replace("@@PRIVACY_CSS@@", asset_prefix + "privacy.css")
        html = html.replace("@@PRIVACY_SCRIPT@@", asset_prefix + "privacy-preferences.js")
        html = html.replace("@@HEADER@@", header).replace("@@FOOTER@@", footer)
        html = html.replace("@@HOME@@", "" if page.name == "index.html" else "./")
        html = html.replace("@@AUTHORS_CURRENT@@", "page" if page.name == "authors.html" else "false")
        html = html.replace("@@AUTHORS_URL@@", "authors.html").replace("@@BRAND_LOGO@@", "assets/logo.svg")
        html = html.replace("@@DOCS_LINK@@", docs_base + "/").replace("@@DOCS_CURRENT@@", "false")
        html = html.replace("@@DOCS_BASE@@", docs_base).replace("@@BIBTEX@@", escape(bibtex))
        page.write_text(html, encoding="utf-8")
    assets = output / "assets"
    assets.mkdir()
    for name, source in ASSETS.items():
        shutil.copyfile(source, assets / name)
    acknowledgements = (DOCS / "acknowledgements/index.md").read_text(encoding="utf-8")
    emblem = re.search(r'<svg viewBox="0 0 54 36".*?</svg>', acknowledgements, re.DOTALL)
    if emblem is None:
        raise ValueError("European Union emblem missing from canonical acknowledgements")
    (assets / "eu-emblem.svg").write_text(emblem.group(), encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=WEBSITE / "dist")
    parser.add_argument("--docs-base", choices=[CURRENT_DOCS, LEGACY_DOCS], default=CURRENT_DOCS)
    args = parser.parse_args()
    build(args.output, args.docs_base)


if __name__ == "__main__":
    main()
