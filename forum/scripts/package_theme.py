#!/usr/bin/env python3
"""Package the FullMag Discourse theme together with canonical Inter font and brand mark."""

from __future__ import annotations

import argparse
from pathlib import Path
import shutil
import tempfile
import zipfile


FORUM_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = FORUM_DIR.parent
THEME_SRC = FORUM_DIR / "theme/fullmag-discourse-theme"
# Assets under assets/ must use Discourse theme_authorized_extensions (woff2, svg, etc.).
CANONICAL_ASSETS = {
    "InterVariable-v4.1.woff2": REPO_ROOT / "apps/control-room/public/fonts/InterVariable-v4.1.woff2",
    "fullmag-favicon.svg": REPO_ROOT / "apps/control-room/public/brand/fullmag-favicon.svg",
}
# License notices live at the theme root so Discourse's assets/ extension filter never rejects .txt.
ROOT_NOTICES = {
    "LICENSE-Inter-OFL.txt": REPO_ROOT / "apps/control-room/public/fonts/LICENSE-Inter-OFL.txt",
}


def populate_theme_dir(destination: Path) -> None:
    if destination.is_symlink() or (
        destination.exists() and (not destination.is_dir() or any(destination.iterdir()))
    ):
        raise FileExistsError(f"Theme output must be a new or empty directory: {destination}")
    shutil.copytree(THEME_SRC, destination, dirs_exist_ok=True)
    assets_dir = destination / "assets"
    assets_dir.mkdir(parents=True, exist_ok=True)
    for name, src in CANONICAL_ASSETS.items():
        if not src.is_file():
            raise FileNotFoundError(f"Canonical theme asset missing: {src}")
        shutil.copyfile(src, assets_dir / name)
    for name, src in ROOT_NOTICES.items():
        if not src.is_file():
            raise FileNotFoundError(f"Canonical theme notice missing: {src}")
        shutil.copyfile(src, destination / name)


def build_theme_zip(output_zip: Path) -> None:
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    if output_zip.is_symlink() or (output_zip.exists() and not output_zip.is_file()):
        raise FileExistsError(f"Expected a regular theme archive: {output_zip}")
    # Publish only a complete archive. Never truncate the target of an existing hard link.
    with tempfile.TemporaryDirectory(dir=output_zip.parent) as work:
        staged = Path(work) / "theme.zip"
        _write_theme_zip(staged)
        staged.replace(output_zip)


def _write_theme_zip(path: Path) -> None:
    with zipfile.ZipFile(path, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        for file_path in sorted(THEME_SRC.rglob("*")):
            if file_path.is_file():
                rel = file_path.relative_to(THEME_SRC)
                archive.write(file_path, arcname=rel.as_posix())
        for name, src in CANONICAL_ASSETS.items():
            if not src.is_file():
                raise FileNotFoundError(f"Canonical theme asset missing: {src}")
            archive.write(src, arcname=f"assets/{name}")
        for name, src in ROOT_NOTICES.items():
            if not src.is_file():
                raise FileNotFoundError(f"Canonical theme notice missing: {src}")
            archive.write(src, arcname=name)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--output-dir", type=Path, help="Output directory for assembled theme")
    group.add_argument("--output-zip", type=Path, help="Output .zip archive importable in Discourse Admin")
    args = parser.parse_args(argv)

    if args.output_dir:
        populate_theme_dir(args.output_dir)
        print(f"Assembled FullMag Discourse theme directory at {args.output_dir}")
    else:
        build_theme_zip(args.output_zip)
        print(f"Packaged FullMag Discourse theme archive at {args.output_zip}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
