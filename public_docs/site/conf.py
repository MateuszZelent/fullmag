"""Sphinx configuration for the public FullMag documentation portal."""

from __future__ import annotations

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent / "_extensions"))

project = "FullMag"
copyright = "FullMag contributors"
author = "FullMag contributors"
release = os.environ.get("FULLMAG_DOCS_VERSION", "latest")
version = release

# Strict CI imports every local entry at Sphinx startup, so this inventory must
# remain synchronized with the tracked modules in ``public_docs/site/_extensions``.
extensions = [
    "myst_parser",
    "sphinx_design",
    "sphinx_copybutton",
    "legacy_redirects",
    "responsive_tables",
    "status_navigation",
    "page_last_modified",
    "documentation_changelog",
    "themed_diagrams",
]
templates_path = ["_templates", "../../website"]

# Site-global publication time shown as "Zbudowano w" under the doc header.
# GitHub Actions sets FULLMAG_DOCS_BUILD_TIME; fall back to the current UTC
# time so local builds still carry a meaningful value.
from datetime import datetime, timezone
build_time = os.environ.get("FULLMAG_DOCS_BUILD_TIME")
if not build_time:
    build_time = datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC")

ALLOWED_FORUM_URL = "https://forum.fullmag.mzelent.pl"
forum_url = os.environ.get("FULLMAG_FORUM_URL", "").strip().rstrip("/")
if forum_url and forum_url != ALLOWED_FORUM_URL:
    raise ValueError(f"Unsupported FullMag forum origin: {forum_url}")

forum_nav = (
    f'\n          <a href="{forum_url}/"\n'
    '            >Forum\n'
    '            <svg class="icon up" aria-hidden="true">\n'
    '              <use href="#icon-up"></use></svg\n'
    '          ></a>'
    if forum_url
    else ""
)

html_context = {
    "fem_docs_build_time": build_time,
    "fullmag_forum_url": forum_url,
    "fullmag_forum_nav": forum_nav,
}
exclude_patterns = ["_build", "internal", "generated", "README.md", "**/PAGE_TEMPLATE.md"]
source_suffix = {".md": "markdown", ".rst": "restructuredtext"}

myst_enable_extensions = [
    "colon_fence",
    "dollarmath",
    "fieldlist",
    "linkify",
    "substitution",
]
myst_fence_as_directive = ["math"]
myst_heading_anchors = 3

# MathJax 3 does not ship the stmaryrd jump delimiters. Preserve the TeX
# notation used in the elasticity equations and render the Unicode symbols.
mathjax3_config = {
    "tex": {
        "macros": {
            "llbracket": r"\mathopen{\unicode{x27E6}}",
            "rrbracket": r"\mathclose{\unicode{x27E7}}",
        },
    },
}

numfig = True
numfig_format = {
    "figure": "Fig. %s",
    "table": "Table %s",
    "code-block": "Listing %s",
    "section": "Section %s",
}

copybutton_prompt_text = r">>> |\.\.\. |\$ "
copybutton_prompt_is_regexp = True

html_theme = "sphinx_clarity_theme"
html_title = "FullMag public documentation"
html_baseurl = "https://docs.fullmag.mzelent.pl/"
html_theme_options = {
    "header_menu": [
        {"content": "Getting started", "url": "getting-started/index"},
        {"content": "Live Python", "url": "getting-started/interactive-python"},
        {"content": "Control Room", "url": "frontend/index"},
        {"content": "Python API", "url": "python-api/index"},
        {
            "content": "Validation",
            "url": "validation/index",
            "tooltip": "Analytical oracles, µMAG Standard Problems, CPU/GPU parity, and FEM/FDM benchmarks",
        },
        {
            "content": "Acknowledgements",
            "url": "acknowledgements/index",
            "tooltip": "EU Horizon Europe MSCA Grant 101208951 (CNMA) & Scientific Heritage",
        },
        {"content": "Changelog", "url": "changelog/index"},
    ],
}
# Public documentation uses the same assets as the product website. Pass only
# the individual files so Sphinx never copies website markup or private assets.
html_static_path = [
    "_static",
    "../../website/site/theme.css",
    "../../website/site/product-chrome.css",
    "../../website/site/product-navigation.js",
    "../../apps/control-room/public/fonts/InterVariable-v4.1.woff2",
    "../../apps/control-room/public/fonts/LICENSE-Inter-OFL.txt",
]
html_favicon = "../../apps/control-room/public/brand/fullmag-favicon.svg"
html_extra_path = ["CNAME"]
html_css_files = [
    "theme.css",
    "product-chrome.css",
    "fullmag-docs.css",
    "page-last-modified.css",
    "documentation-changelog.css",
    "fullmag-embed.css",
    "interactive-dispersion-figures.css",
    "fullmag-public.css",
]
html_js_files = [
    "product-navigation.js",
    "status-navigation.js",
    "fullmag-embed.js",
    "fullmag-scientific-content.js",
    "fullmag-figure-theme.js",
    "interactive-dispersion-figures.js",
    "interactive-mc-fmr-figures.js",
    "interactive-hysteresis-figures.js",
    "interactive-pyramid-hysteresis-figures.js",
]

page_last_modified_label = "Last changes:"
page_last_modified_format = "%H:%M %d.%m.%Y"
page_last_modified_timezone = "Europe/Warsaw"

documentation_changelog_repository_url = "https://github.com/MateuszZelent/fullmag"
documentation_changelog_limit = 80
documentation_changelog_timezone = "Europe/Warsaw"

nitpicky = True
