"""Verify the extracted release against its build identity and complete inventory."""
import argparse
import hashlib
import json
from pathlib import Path
import zipfile


def verify_desktop_importer(root: Path) -> None:
    python = root / "python"
    site = python / "site-packages"
    wheels = list(python.glob("fullmag-*.whl"))
    if len(wheels) != 1:
        raise ValueError("Expected one Fullmag desktop wheel")
    cli = "fullmag/importers/mx3/cli.py"
    bridge = "fullmag/importers/mx3/valid_bridge.py"
    with zipfile.ZipFile(wheels[0]) as wheel:
        if bridge in wheel.namelist() or (site / bridge).exists():
            raise ValueError("The developer module valid_bridge is present in the desktop release")
        if cli not in wheel.namelist() or not (site / cli).is_file() or wheel.read(cli) != (site / cli).read_bytes():
            raise ValueError("The desktop wheel and installed package must include the same MuMax3 importer")


def verify(root: Path, tag: str, commit: str, platform: str, desktop=None) -> None:
    manifest_path = root / "release-manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8-sig"))
    if (manifest["tag"], manifest["git_sha"], manifest["source_identity"]["head_commit_full"],
            manifest["platform"]) != (tag, commit, commit, platform):
        raise ValueError("release manifest does not match the requested tag, build SHA or platform")
    if desktop is not None:
        profile, build, repository = desktop
        if (manifest.get("product") != "fullmag" or manifest.get("repository") != repository
                or manifest.get("solver_profile") != profile or profile not in {"native-mpi", "native", "reference"}
                or type(manifest.get("release_build")) is not int
                or manifest["release_build"] != int(build) or int(build) < 1):
            raise ValueError("the desktop update identity does not match the release workflow")
    expected = manifest["files_sha256"]
    files = {
        path.relative_to(root).as_posix(): path for path in root.rglob("*")
        if path.is_file() and path != manifest_path
    }
    if not expected or set(expected) != files.keys():
        raise ValueError(f"release file inventory differs: {sorted(set(expected) ^ files.keys())}")
    required = {"LICENSE", "NOTICE", "CITATION.cff", "CITATION.bib"}
    missing = required - files.keys()
    if missing:
        raise ValueError(f"release is missing license or citation files: {sorted(missing)}")
    for name, path in files.items():
        digest = hashlib.sha256()
        with path.open("rb") as source:
            for chunk in iter(lambda: source.read(2**20), b""):
                digest.update(chunk)
        if digest.hexdigest() != expected[name]:
            raise ValueError(f"SHA-256 mismatch: {name}")
    verify_desktop_importer(root)
    print(f"Verified {len(files)} files for {tag} ({platform}, {commit})")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("tag")
    parser.add_argument("commit")
    parser.add_argument("platform")
    parser.add_argument("--desktop", nargs=3, metavar=("PROFILE", "BUILD", "REPOSITORY"),
                        help="Also verify the update identity against this workflow run")
    args = parser.parse_args()
    verify(args.root, args.tag, args.commit, args.platform, args.desktop)
