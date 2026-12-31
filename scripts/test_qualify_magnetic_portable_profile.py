"""Lightweight tests for the portable qualification profile's guardrails."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).parent / "analysis" / "qualify_magnetic_portable_profile.py"
SPEC = importlib.util.spec_from_file_location("qualify_magnetic_portable_profile", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class ProfileGuardTests(unittest.TestCase):
    def test_only_profile_writes_and_explicit_reads(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            profile, archive, other = root / "profile", root / "input.zip", root / "other"
            counters = {"opens": 0, "denied": 0}
            hook = MODULE.make_audit_hook(profile, archive, [], counters)
            hook("open", (str(archive), "rb", 0))
            hook("open", (str(profile / "output"), "wb", 1))
            for event, args in (
                ("open", (str(other), "rb", 0)),
                ("open", (str(archive), "wb", 1)),
                ("os.remove", (str(archive), -1)),
                ("os.rename", (str(profile / "output"), str(other), -1, -1)),
                ("socket.connect", ()),
                ("subprocess.Popen", ()),
            ):
                with self.assertRaises(PermissionError):
                    hook(event, args)
            self.assertEqual(counters, {"opens": 2, "denied": 6})

    def test_allowed_dependency_root_is_read_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            deps = root / "dependencies"
            counters = {"opens": 0, "denied": 0}
            hook = MODULE.make_audit_hook(root / "profile", root / "input.zip", [deps], counters)
            hook("open", (str(deps / "module.py"), "rb", 0))
            with self.assertRaises(PermissionError):
                hook("open", (str(deps / "module.py"), "wb", 1))


if __name__ == "__main__":
    unittest.main()
