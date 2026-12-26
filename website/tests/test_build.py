from __future__ import annotations

from html import unescape
from html.parser import HTMLParser
import json
import re
from pathlib import Path
from tempfile import TemporaryDirectory
import subprocess
import sys
import unittest
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from build import ASSETS, CURRENT_DOCS, DOCS, LEGACY_DOCS, ROOT, build


class SiteLinks(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.links: list[str] = []
        self.ids: set[str] = set()

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        for name, value in attrs:
            if value and name in ("src", "href"):
                self.links.append(value)
            if value and name == "id":
                if value in self.ids:
                    raise AssertionError(f"Duplicate HTML ID: {value}")
                self.ids.add(value)


class WebsiteBuildTest(unittest.TestCase):
    def test_build_uses_canonical_assets_and_valid_documentation_links(self) -> None:
        for docs_base in [CURRENT_DOCS, LEGACY_DOCS]:
            with self.subTest(docs_base=docs_base), TemporaryDirectory() as directory:
                output = Path(directory) / "site"
                build(output, docs_base)
                page = (output / "index.html").read_text(encoding="utf-8")
                self.assertNotIn("@@DOCS_BASE@@", page)
                parsed = SiteLinks()
                parsed.feed(page)
                for link in parsed.links:
                    if link.startswith("#"):
                        self.assertIn(link[1:], parsed.ids)
                    elif link.startswith(docs_base + "/") and link != "https://fullmag.mzelent.pl/":
                        path = urlsplit(link).path.lstrip("/")
                        if not path or path == "index.html":
                            continue
                        self.assertTrue(path.endswith(".html"), link)
                        self.assertTrue((DOCS / Path(path).with_suffix(".md")).is_file(), link)
                    elif not urlsplit(link).scheme:
                        self.assertTrue((output / urlsplit(link).path).is_file(), link)
                for asset, source in ASSETS.items():
                    self.assertEqual((output / "assets" / asset).read_bytes(), source.read_bytes())
                self.assertIn("Fullmag", (output / "assets/logo-mark.svg").read_text(encoding="utf-8"))
                for intro_file in ("intro.css", "intro.mjs", "intro-model.mjs", "intro-renderer.mjs", "intro.worker.mjs"):
                    self.assertTrue((output / intro_file).is_file(), intro_file)
                renderer = ROOT / "apps/control-room/public/brand/hybrid-assembly-renderer.mjs"
                self.assertEqual((output / "intro-renderer.mjs").read_bytes(), renderer.read_bytes())
                self.assertIn("European Union", (output / "assets/eu-emblem.svg").read_text())

    def test_homepage_distinguishes_illustration_from_solver_output(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory) / "site"
            build(output, CURRENT_DOCS)
            home = (output / "index.html").read_text(encoding="utf-8")
            self.assertIn("Illustrative texture · not solver output", home)
            self.assertIn("8.83 GHz", home)
            self.assertIn("8.86 GHz", home)
            self.assertIn("This does not install a solver", home)
            self.assertIn('href="authors.html#citation"', home)

    def test_authors_and_citation_match_the_archived_software(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory) / "site"
            build(output, CURRENT_DOCS)
            home = (output / "index.html").read_text(encoding="utf-8")
            authors = (output / "authors.html").read_text(encoding="utf-8")
            parsed = SiteLinks()
            parsed.feed(authors)
            homepage = SiteLinks()
            homepage.feed(home)
            for page in [home, authors]:
                self.assertNotIn("@@", page)
                self.assertIn('href="authors.html"', page)
                self.assertIn('href="https://zenodo.org/doi/10.5281/zenodo.24697660"', page)
            for link in parsed.links:
                if link.startswith("./#"):
                    self.assertIn(link[3:], homepage.ids)
                elif link.startswith("#"):
                    self.assertIn(link[1:], parsed.ids)
                elif not urlsplit(link).scheme:
                    self.assertTrue((output / urlsplit(link).path).is_file(), link)
            record = json.loads((ROOT / ".zenodo.json").read_text(encoding="utf-8"))
            names = [" ".join(reversed(entry["name"].split(", "))) for entry in record["creators"]]
            self.assertEqual(re.findall(r"<li>\s*<div>\s*<h2>(.*?)</h2>", authors), names)
            normalized = " ".join(authors.split())
            for entry in record["creators"]:
                self.assertIn(entry["affiliation"], normalized)
            self.assertIn(record["title"], normalized)
            citation = (ROOT / "CITATION.bib").read_text(encoding="utf-8")
            self.assertIn(citation, unescape(authors))
            self.assertIn("https://doi.org/10.5281/zenodo.24697660", parsed.links)
            profiles = {link for link in parsed.links if link.startswith("https://orcid.org/")}
            self.assertEqual(len(profiles), len(names))

    def test_privacy_page_and_contact_are_reachable(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory) / "site"
            build(output, CURRENT_DOCS)
            legal = SiteLinks()
            legal.feed((output / "privacy.html").read_text(encoding="utf-8"))
            for anchor in ("operator", "personal-data", "providers", "retention", "your-rights", "cookies", "cookie-settings", "website-terms"):
                self.assertIn(anchor, legal.ids)
            self.assertIn("mailto:mateusz.zelent@amu.edu.pl", legal.links)
            self.assertIn("https://orcid.org/0000-0001-7843-611X", legal.links)
            for name in ("index.html", "authors.html", "privacy.html"):
                page = SiteLinks()
                page.feed((output / name).read_text(encoding="utf-8"))
                self.assertIn("privacy.html", page.links)
                self.assertIn("privacy.html#cookies", page.links)
                self.assertIn("privacy.html#website-terms", page.links)
                self.assertIn("privacy-preferences.js", page.links)
                self.assertIn("privacy.css", page.links)
                self.assertIn("cookie-notice", page.ids)
                for link in page.links:
                    parsed = urlsplit(link)
                    if not parsed.scheme and parsed.path == "privacy.html" and parsed.fragment:
                        self.assertIn(parsed.fragment, legal.ids)

    def test_default_preview_links_use_the_documentation_subdomain(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory) / "site"
            subprocess.run(
                [sys.executable, "-B", str(Path(__file__).resolve().parents[1] / "build.py"),
                 "--output", str(output)],
                check=True,
            )
            page = (output / "index.html").read_text(encoding="utf-8")
            self.assertIn(f'href="{CURRENT_DOCS}/python-api/index.html"', page)
            self.assertIn(f'href="{CURRENT_DOCS}/"', page)
            self.assertIn('rel="canonical" href="https://fullmag.mzelent.pl/"', page)

    def test_refuses_to_overwrite_a_nonempty_output_directory(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "keep.txt").write_text("keep")
            with self.assertRaises(ValueError):
                build(output, CURRENT_DOCS)
            self.assertEqual((output / "keep.txt").read_text(), "keep")


if __name__ == "__main__":
    unittest.main()
