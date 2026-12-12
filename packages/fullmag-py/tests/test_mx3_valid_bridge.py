"""Unit and CLI tests for the FullMagValid MuMax3 (.mx3) AST bridge (valid_bridge.py)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

_TESTS_DIR = Path(__file__).resolve().parent
_PACKAGE_ROOT = _TESTS_DIR.parent
_SRC_DIR = _PACKAGE_ROOT / "src"
_IMPORTERS_DIR = _SRC_DIR / "fullmag" / "importers"
_BRIDGE_SCRIPT = _IMPORTERS_DIR / "mx3" / "valid_bridge.py"


def _import_valid_bridge():
    try:
        from mx3 import valid_bridge as vb

        return vb
    except ModuleNotFoundError:
        try:
            from fullmag.importers.mx3 import valid_bridge as vb

            return vb
        except ModuleNotFoundError:
            imp_str = str(_IMPORTERS_DIR)
            if imp_str not in sys.path:
                sys.path.insert(0, imp_str)
            from mx3 import valid_bridge as vb

            return vb


class TestMx3ValidBridge(unittest.TestCase):
    """Tests for valid_bridge.py CLI and build_valid_bridge_payload."""

    def _importers_env(self) -> dict[str, str]:
        env = dict(os.environ)
        existing = env.get("PYTHONPATH", "")
        env["PYTHONPATH"] = (
            f"{_IMPORTERS_DIR}{os.pathsep}{existing}" if existing else str(_IMPORTERS_DIR)
        )
        return env

    def test_zero_aex_and_default_zero_alpha_without_permalloy_fabrication(self) -> None:
        mx3 = """
        SetGridsize(16, 16, 16)
        SetCellsize(5e-9, 5e-9, 5e-9)
        Msat = 800e3
        Aex = 0
        m = Uniform(1, 0.1, 0)
        Run(5e-11)
        """
        proc = subprocess.run(
            [sys.executable, "-B", "-m", "mx3.valid_bridge", "--study-name", "demagcube"],
            input=mx3,
            text=True,
            capture_output=True,
            check=True,
            env=self._importers_env(),
        )
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["translator_source"], "fullmag_importer")
        script = payload["canonical_python_script"]
        self.assertIn("disable_exchange", script)
        self.assertNotIn("13e-12", script)
        self.assertNotIn("1.3e-11", script)
        self.assertTrue("alpha=0.0" in script or "alpha = 0.0" in script, script)
        self.assertIn("1.7595e11", script)
        self.assertIs(payload["heterogeneous_ms"], False)
        self.assertIsNone(payload["characteristic_lengths_nm"]["l_ex_nm"])
        self.assertIsNone(payload["characteristic_lengths_nm"]["delta_w_nm"])
        self.assertEqual(payload["geometry_summary"]["grid_size"], [16, 16, 16])

    def test_valid_bridge_flags_heterogeneous_ms_and_characteristic_lengths(self) -> None:
        mx3 = """
        SetGridsize(32, 16, 2)
        SetCellsize(2e-9, 2e-9, 2e-9)
        SetGeom(Cylinder(60e-9, 4e-9))
        DefRegion(1, Layer(0))
        DefRegion(2, Layer(1))
        Msat.SetRegion(1, 800e3)
        Msat.SetRegion(2, 1100e3)
        Aex.SetRegion(1, 13e-12)
        Aex.SetRegion(2, 16e-12)
        Ku1.SetRegion(1, 5e5)
        anisU = vector(0, 0, 1)
        Relax()
        """
        proc = subprocess.run(
            [sys.executable, "-B", "-m", "mx3.valid_bridge"],
            input=mx3,
            text=True,
            capture_output=True,
            check=True,
            env=self._importers_env(),
        )
        payload = json.loads(proc.stdout)
        self.assertIs(payload["heterogeneous_ms"], True)
        l_ex_nm = payload["characteristic_lengths_nm"]["l_ex_nm"]
        delta_w_nm = payload["characteristic_lengths_nm"]["delta_w_nm"]
        self.assertIsNotNone(l_ex_nm)
        assert l_ex_nm is not None
        self.assertGreater(l_ex_nm, 4.0)
        self.assertLess(l_ex_nm, 6.0)
        self.assertIsNotNone(delta_w_nm)
        assert delta_w_nm is not None
        self.assertAlmostEqual(delta_w_nm, (13e-12 / 5e5) ** 0.5 * 1e9, places=6)
        self.assertIn("Cylinder", payload["canonical_python_script"])

    def test_direct_script_and_fullmag_module_entrypoints_match(self) -> None:
        mx3 = """
        SetGridsize(8, 8, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        m = Uniform(1, 0, 0)
        Run(1e-11)
        """
        direct_proc = subprocess.run(
            [sys.executable, "-B", str(_BRIDGE_SCRIPT), "--study-name", "direct_test"],
            input=mx3,
            text=True,
            capture_output=True,
            check=True,
        )
        direct_payload = json.loads(direct_proc.stdout)

        mod_proc = subprocess.run(
            [sys.executable, "-B", "-m", "mx3.valid_bridge", "--study-name", "direct_test"],
            input=mx3,
            text=True,
            capture_output=True,
            check=True,
            env=self._importers_env(),
        )
        mod_payload = json.loads(mod_proc.stdout)
        self.assertEqual(direct_payload, mod_payload)

        # Also verify fullmag.importers.mx3.valid_bridge dotted package entrypoint
        try:
            import numpy as _np  # noqa: F401

            has_numpy = True
        except ModuleNotFoundError:
            has_numpy = False

        if has_numpy:
            env = dict(os.environ)
            existing = env.get("PYTHONPATH", "")
            env["PYTHONPATH"] = f"{_SRC_DIR}{os.pathsep}{existing}" if existing else str(_SRC_DIR)
            pkg_proc = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    "-m",
                    "fullmag.importers.mx3.valid_bridge",
                    "--study-name",
                    "direct_test",
                ],
                input=mx3,
                text=True,
                capture_output=True,
                check=True,
                env=env,
            )
            self.assertEqual(direct_payload, json.loads(pkg_proc.stdout))
        else:
            with tempfile.TemporaryDirectory() as tmp_dir:
                pkg_root = Path(tmp_dir) / "fullmag"
                pkg_root.mkdir()
                (pkg_root / "__init__.py").write_text("", encoding="utf-8")
                (pkg_root / "importers").symlink_to(_IMPORTERS_DIR, target_is_directory=True)
                env = dict(os.environ)
                env["PYTHONPATH"] = tmp_dir
                pkg_proc = subprocess.run(
                    [
                        sys.executable,
                        "-B",
                        "-m",
                        "fullmag.importers.mx3.valid_bridge",
                        "--study-name",
                        "direct_test",
                    ],
                    input=mx3,
                    text=True,
                    capture_output=True,
                    check=True,
                    env=env,
                )
                self.assertEqual(direct_payload, json.loads(pkg_proc.stdout))

    def test_extracted_expects_and_heterogeneous_ms_volume_weighted_observables(self) -> None:
        vb = _import_valid_bridge()

        homog_mx3 = """
        SetGridsize(16, 16, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        TOL := 1e-4
        m = Uniform(1, 0.2, 0)
        Run(1e-11)
        Expect("mx_check", m.Comp(0).Average(), 0.95, 2 * TOL)
        ExpectV("m_vec", m.Average(), vector(0.95, 0.2, 0.0), TOL)
        Expect("etot", E_total.Get(), -1.2e-18, 1e-21)
        """
        homog = vb.build_valid_bridge_payload(homog_mx3, study_name="homog_expects")
        self.assertIs(homog["heterogeneous_ms"], False)
        expects = homog["extracted_expects"]
        self.assertEqual(len(expects), 5)
        self.assertEqual(expects[0]["label"], "mx_check")
        self.assertEqual(expects[0]["observable_key"], "mx_final")
        self.assertAlmostEqual(expects[0]["expected_value"], 0.95)
        self.assertAlmostEqual(expects[0]["tolerance"], 2e-4)
        self.assertEqual(
            [e["observable_key"] for e in expects[1:4]],
            ["mx_final", "my_final", "mz_final"],
        )
        self.assertEqual(expects[4]["observable_key"], "e_total_final")
        self.assertEqual(expects[4]["unit"], "J")

        hetero_mx3 = """
        SetGridsize(16, 16, 2)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        DefRegion(1, Layer(1))
        Msat.SetRegion(1, 1200e3)
        m = Uniform(1, 0, 0)
        Relax()
        Expect("mx_avg", m.Average()[0], 1.0, 1e-3)
        ExpectV("m_avg", m.Average(), vector(1.0, 0.0, 0.0), 1e-3)
        """
        hetero = vb.build_valid_bridge_payload(hetero_mx3, study_name="hetero_expects")
        self.assertIs(hetero["heterogeneous_ms"], True)
        self.assertEqual(
            [e["observable_key"] for e in hetero["extracted_expects"]],
            [
                "mx_volume_weighted",
                "mx_volume_weighted",
                "my_volume_weighted",
                "mz_volume_weighted",
            ],
        )

    def test_fidelity_diagnostics_map_unsupported_blockers_unknowns_and_warnings(self) -> None:
        vb = _import_valid_bridge()
        mx3 = """
        SetGridsize(8, 8, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        OpenBC = true
        UnknownCustomCall(42)
        Run(1e-11)
        """
        payload = vb.build_valid_bridge_payload(mx3)
        diags = payload["fidelity_diagnostics"]
        severities_by_symbol = {d.get("symbol"): d["severity"] for d in diags if d.get("symbol")}
        self.assertEqual(severities_by_symbol.get("OpenBC"), "unsupported")
        self.assertEqual(severities_by_symbol.get("UnknownCustomCall"), "unsupported")
        self.assertTrue(
            any(d["severity"] == "approximated" for d in diags),
            f"Expected warnings mapped to severity='approximated', got {diags}",
        )
        self.assertEqual(payload["fidelity_status"], "blocked_by_fidelity")


if __name__ == "__main__":
    unittest.main()
