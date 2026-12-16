"""Register the reference engine built by the desktop release workflow."""
import json
import os
from pathlib import Path
import shutil
import sys


def stage(root: Path, version: str) -> None:
    cli = root / "bin" / ("fullmag.exe" if os.name == "nt" else "fullmag")
    if not cli.is_file() or not cli.stat().st_size:
        raise ValueError(f"Missing packaged Fullmag CLI: {cli}")
    pack = root / "runtimes" / "cpu-reference"
    pack.mkdir(parents=True)
    manifest = {
        "family": "cpu-reference",
        "version": version,
        "worker": f"../../bin/{cli.name}",
        "engines": [{
            "backend": "fdm", "device": "cpu", "mode": "strict",
            "precision": "double", "public": True, "stability": "reference",
        }],
    }
    (pack / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    repo = Path(__file__).resolve().parents[2]
    shutil.copyfile(repo / "docs/guides/desktop-release.md", root / "readme.md")
    (root / "examples").mkdir()
    shutil.copyfile(repo / "examples/fdm_cpu_relax_smoke.py", root / "examples/fdm_cpu_relax_smoke.py")


if __name__ == "__main__":
    stage(Path(sys.argv[1]), sys.argv[2])
