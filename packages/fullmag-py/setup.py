"""Setuptools compatibility entry point with managed Fullmag versioning."""

import os
from pathlib import Path
import sys

from setuptools import setup
from setuptools.command.build_py import build_py

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fullmag_build_backend import get_version


class DesktopBuildPy(build_py):
    """Keep the test lab's private MuMax3 bridge out of the desktop wheel."""

    def find_package_modules(self, package, package_dir):
        modules = super().find_package_modules(package, package_dir)
        return [entry for entry in modules if entry[:2] != ("fullmag.importers.mx3", "valid_bridge")]


commands = {"build_py": DesktopBuildPy} if os.environ.get("FULLMAG_DESKTOP_WHEEL") == "1" else {}
setup(version=get_version(), cmdclass=commands)
