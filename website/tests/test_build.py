from __future__ import annotations

from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
import sys
import unittest
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from build import ASSETS, CURRENT_DOCS, DOCS, FUTURE_DOCS, build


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
        for docs_base in [CURRENT_DOCS, FUTURE_DOCS]:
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
                        self.assertTrue((output / link).is_file(), link)
                for asset, source in ASSETS.items():
                    self.assertEqual((output / "assets" / asset).read_bytes(), source.read_bytes())
                self.assertIn("European Union", (output / "assets/eu-emblem.svg").read_text())

    def test_refuses_to_overwrite_a_nonempty_output_directory(self) -> None:
        with TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "keep.txt").write_text("keep")
            with self.assertRaises(ValueError):
                build(output, CURRENT_DOCS)
            self.assertEqual((output / "keep.txt").read_text(), "keep")


if __name__ == "__main__":
    unittest.main()
