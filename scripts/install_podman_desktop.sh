#!/usr/bin/env bash
# The same script is shipped by makeself and installed as uninstall.sh.
set -euo pipefail

prefix=""
case "${0##*/}" in
  install.sh)
    read -r -p "New installation directory [${HOME}/.local/fullmag]: " prefix
    prefix="${prefix:-${HOME}/.local/fullmag}"
    ;;
  uninstall.sh) ;;
  *) echo "Use the installer or an installed uninstall.sh" >&2; exit 2 ;;
esac

exec python3 -I - "$0" "$prefix" <<'PY'
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys


def fingerprint(path):
    mode = path.lstat().st_mode
    if stat.S_ISLNK(mode):
        return "link:" + os.readlink(path)
    if stat.S_ISDIR(mode):
        return "directory"
    if stat.S_ISREG(mode):
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        return "sha256:" + digest.hexdigest()
    raise ValueError(f"Unexpected file type: {path}")


def remove_empty(path):
    try:
        path.rmdir()
    except OSError as error:
        if error.errno != errno.ENOTEMPTY:
            raise


tool = Path(sys.argv[1]).absolute()
if tool.is_symlink() or tool.parent.resolve() != tool.parent:
    sys.exit("Run the installer directly, outside symlinks.")
base = tool.parent
receipt = ".fullmag-podman-install.json"

if tool.name == "install.sh":
    root = Path(sys.argv[2])
    if not root.is_absolute() or ".." in root.parts or root.resolve() != root:
        sys.exit("Choose an absolute installation path outside symlinks.")
    if any(c in str(root) for c in '\n\r\t"\\$`%'):
        sys.exit("Choose a path compatible with a desktop entry.")
    metadata = json.loads((base / "share/version.json").read_text())
    # A missing destination is required even if an existing directory looks empty.
    try:
        root.mkdir(mode=0o700, parents=True, exist_ok=False)
    except FileExistsError:
        sys.exit(f"Installation directory already exists: {root}")
    for name in ("bin", "share", "web", "runtimes", ".fullmag"):
        source = base / name
        if source.is_dir():
            shutil.copytree(source, root / name, symlinks=True)
    desktop = root / "share/fullmag.desktop"
    if desktop.is_file() and not desktop.is_symlink():
        desktop.write_text(desktop.read_text().replace("__INSTALL_PREFIX__", str(root)))
    shutil.copyfile(tool, root / "uninstall.sh")
    (root / "uninstall.sh").chmod(0o755)
    entries = {str(p.relative_to(root)): fingerprint(p) for p in root.rglob("*")}
    with (root / receipt).open("x") as stream:
        json.dump({"prefix": str(root), "entries": entries}, stream)
    print(f"Installed Fullmag in {root}")
    if metadata["external_ui_required"]:
        print("Diagnostic build. Set FULLMAG_UI_URL to a running Control Room before launch.")
    print(f"Run {root}/bin/fullmag-ui")
else:
    record = base / receipt
    if record.is_symlink() or not record.is_file():
        sys.exit("Missing installation record.")
    inventory = json.loads(record.read_text())
    entries = inventory["entries"]
    if inventory["prefix"] != str(base) or entries.get(tool.name) != fingerprint(tool):
        sys.exit("Installation record does not match this directory and uninstaller.")
    paths = [base / name for name in entries]
    if any(not name or Path(name).is_absolute() or ".." in Path(name).parts or
           str(Path(name)) != name or name in (".", receipt) for name in entries):
        sys.exit("Invalid path in installation record.")
    # Never traverse a replaced parent or recursively delete an install directory.
    for path in sorted(paths, key=lambda p: len(p.parts), reverse=True):
        if path == tool or path.parent.resolve() != path.parent:
            continue
        try:
            expected = entries[str(path.relative_to(base))]
            if fingerprint(path) == expected:
                if expected == "directory":
                    remove_empty(path)
                else:
                    path.unlink()
        except FileNotFoundError:
            continue
    record.unlink()
    tool.unlink()
    remove_empty(base)
    if base.exists():
        print(f"Retained user data and modified files in {base}")
    else:
        print(f"Removed Fullmag from {base}")
PY
