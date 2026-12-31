"""Check the analytical PyO3 module against the API of this DEV group."""
from __future__ import annotations

import hashlib
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import unittest


def main() -> None:
    target = Path("/build/verification/authoring-contracts/target")
    source = Path("/opt/fullmag/source")
    home = os.environ.get("FULLMAG_SHARED_CARGO_HOME") or "/build/cargo"
    if (Path.cwd() != source or os.environ.get("CARGO_TARGET_DIR") != str(target)
            or home not in ("/build/cargo", "/opt/fullmag/shared-cargo")
            or os.environ.get("CARGO_HOME") != home):
        raise RuntimeError("Run via the selected Compose backend and its verification target")
    subprocess.run([
        "/root/.cargo/bin/cargo", "build", "--locked", "--profile", "backend-dev",
        "-p", "fullmag-analytical-py", "--features", "pyo3/extension-module",
    ], check=True)
    library = target / "backend-dev/lib_fullmag_analytical.so"
    name = "_fullmag_analytical"
    spec = importlib.util.spec_from_file_location(name, library)
    if not spec or not spec.loader or name in sys.modules:
        raise RuntimeError("Expected the newly built analytical extension")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    sys.modules[name] = module
    print("PyO3 SHA-256", hashlib.sha256(library.read_bytes()).hexdigest())
    os.environ["FULLMAG_ANALYTICAL_PARITY_API_URL"] = "http://127.0.0.1:8081"
    tests = unittest.defaultTestLoader.discover(
        str(source / "packages/fullmag-py/tests"), pattern="test_analytical_models.py",
    )
    result = unittest.TextTestRunner(verbosity=2).run(tests)
    if result.testsRun < 8 or result.skipped or not result.wasSuccessful():
        raise SystemExit("All analytical tests including live API v2 parity are required")


if __name__ == "__main__":
    main()
