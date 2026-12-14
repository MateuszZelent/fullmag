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

    def test_static_probe_cli_decodes_utf8_from_hub_even_on_legacy_console(self) -> None:
        source = """// Sześcian, pole średnie w T, μ₀
SetGridsize(2, 2, 2)
SetCellsize(1e-9, 1e-9, 1e-9)
Msat = 1 / mu0
m = Uniform(1, 0, 0)
expect("kxx", B_demag.Average()[0], -1./3., 5e-4)
"""
        proc = subprocess.run(
            [sys.executable, "-B", "-m", "mx3.valid_bridge"],
            input=source.encode("utf-8"),
            capture_output=True,
            env={**self._importers_env(), "PYTHONIOENCODING": "ascii"},
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["fidelity_status"], "verified")
        self.assertEqual(payload["static_demag_bindings"], [
            {"stage_id": "probe_1", "key": "kxx", "axis": 0, "m": [1, 0, 0]},
        ])
        self.assertEqual(payload["extracted_expects"][0]["line"], 6)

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

    def test_stage_sampling_pins_ids_and_isolates_singleton_get_snapshots(self) -> None:
        vb = _import_valid_bridge()

        # 1. Prevent CPython id() recycling from poisoning final-stage Expect after freed stage-1 temporaries
        recycle_mx3 = """
        SetGridsize(8, 8, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        m = Uniform(1, 0.1, 0)
        Relax()
        print(m.Average())
        print(m.Comp(0).Average())
        print(m.Comp(1).Average())
        Run(1e-11)
        Expect("etot", E_total, -1e-18, 1e-21)
        Expect("mx_end", m.Comp(0).Average(), 0.99, 1e-3)
        """
        recycled = vb.build_valid_bridge_payload(recycle_mx3, study_name="id_recycle")
        self.assertEqual(len(recycled["extracted_expects"]), 2)
        for item in recycled["extracted_expects"]:
            self.assertNotIn("comparison_issue", item, f"Unexpected stale issue: {item}")
        self.assertEqual(recycled["extracted_expects"][0]["observable_key"], "e_total_final")
        self.assertEqual(recycled["extracted_expects"][1]["observable_key"], "mx_final")

        # 2. Prevent singleton .Get() aliasing across stages & keep live E_total proxy untagged
        singleton_mx3 = """
        SetGridsize(8, 8, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        m = Uniform(1, 0.1, 0)
        e_handle := E_total
        e0 := E_total.Get()
        Run(1e-9)
        e1 := E_total.Get()
        Expect("stale_e0", e0, 0.0, 1e-20)
        Expect("fresh_e1", e1, 0.0, 1e-20)
        Expect("live_etot", E_total, 0.0, 1e-20)
        Expect("handle_get", e_handle.Get(), 0.0, 1e-20)
        Expect("stale_composite", e1 - e0, 0.0, 1e-20)
        """
        snap = vb.build_valid_bridge_payload(singleton_mx3, study_name="singleton_get")
        by_label = {e["label"]: e for e in snap["extracted_expects"]}
        self.assertIn("sprzed ostatniego etapu", by_label["stale_e0"].get("comparison_issue", ""))
        self.assertNotIn("comparison_issue", by_label["fresh_e1"])
        self.assertEqual(by_label["fresh_e1"]["observable_key"], "e_total_final")
        self.assertNotIn("comparison_issue", by_label["live_etot"])
        self.assertEqual(by_label["live_etot"]["observable_key"], "e_total_final")
        self.assertNotIn("comparison_issue", by_label["handle_get"])
        self.assertEqual(by_label["handle_get"]["observable_key"], "e_total_final")
        self.assertIn("comparison_issue", by_label["stale_composite"])

    def test_canonical_anisenergy_reference_maps_energy_ratio_r_cleanly(self) -> None:
        vb = _import_valid_bridge()
        repo_root = _PACKAGE_ROOT.parent.parent
        ref_path = (
            repo_root
            / "testlab"
            / "adapters"
            / "fullmag-scenarios"
            / "anisenergy-parity-convergence"
            / "reference.mx3"
        )
        anis_mx3 = ref_path.read_text(encoding="utf-8")

        payload = vb.build_valid_bridge_payload(anis_mx3, study_name="anisenergy_canonical")
        self.assertNotEqual(payload["fidelity_status"], "blocked_by_fidelity")
        self.assertEqual(len(payload["extracted_expects"]), 1)
        exp = payload["extracted_expects"][0]
        self.assertEqual(exp["observable_key"], "energy_ratio_R")
        self.assertEqual(exp["unit"], "1")
        self.assertEqual(exp["expected_value"], 0.0)
        self.assertAlmostEqual(exp["tolerance"], 1e-6)
        self.assertNotIn("comparison_issue", exp)

        # Reassigned variable form (before/after reused across both stages) must also map cleanly
        reused_mx3 = (
            anis_mx3.replace("alpha = 1\nE1_0 := E_total.Get()", "before := E_total.get()\nalpha = 1")
            .replace("E1_1 := E_total.Get()", "after := E_total.Get()")
            .replace("dE1 := E1_1 - E1_0", "loss := after - before")
            .replace("alpha = 0\nE2_0 := E_total.Get()", "before = E_total.get()\nalpha = 0")
            .replace("E2_1 := E_total.Get()", "after = E_total.get()")
            .replace("dE0 := E2_1 - E2_0", "drift := after-before\nquotient := abs(drift/loss)")
            .replace('"energy_ratio_R", abs(dE0/dE1)', '"Relative energy non-conservation:", quotient')
        )
        reused_payload = vb.build_valid_bridge_payload(reused_mx3, study_name="anisenergy_reused")
        reused_exp = reused_payload["extracted_expects"][0]
        self.assertEqual(reused_exp["observable_key"], "energy_ratio_R")
        self.assertNotIn("comparison_issue", reused_exp)

        # Forged/stale/swapped energy ratio expressions must be rejected with comparison_issue
        for bad_from, bad_to in (
            ("E2_1 := E_total.Get()", "E2_1 := E1_1"),
            ("E1_1 - E1_0", "E1_0 - E1_1"),
            ("E2_0 := E_total.Get()", "E2_0 := E_anis.Get()"),
            ("dE0/dE1", "dE1/dE0"),
            ("dE0/dE1", "dE0/dE0"),
            ("m = uniform(1, 0, 0.1)\nalpha = 0", "alpha = 0"),
            ("Run(1e-9)\nE1_1", "Run(1e-9)\nRun(1e-9)\nE1_1"),
        ):
            forged = anis_mx3.replace(bad_from, bad_to)
            self.assertNotEqual(forged, anis_mx3)
            forged_exp = vb.build_valid_bridge_payload(forged)["extracted_expects"][0]
            self.assertIn(
                "comparison_issue",
                forged_exp,
                f"Expected comparison_issue for mutation {bad_from!r} -> {bad_to!r}, got {forged_exp}",
            )

    def test_unpainted_setregion_entries_do_not_skew_heterogeneous_ms_or_lengths(self) -> None:
        vb = _import_valid_bridge()
        mx3 = """
        SetGridsize(16, 16, 1)
        SetCellsize(4e-9, 4e-9, 4e-9)
        Msat = 800e3
        Aex = 13e-12
        for i := 1; i <= 6; i++ {
            Msat.SetRegion(i, 400e3 + i * 50e3)
            Aex.SetRegion(i, 2e-12)
            Ku1.SetRegion(i, 2e6)
        }
        m = Uniform(1, 0, 0)
        Run(1e-11)
        Expect("mx", m.Comp(0).Average(), 1.0, 1e-3)
        """
        payload = vb.build_valid_bridge_payload(mx3, study_name="unpainted_regions")
        self.assertIs(payload["heterogeneous_ms"], False)
        self.assertEqual(payload["extracted_expects"][0]["observable_key"], "mx_final")
        self.assertIsNone(payload["characteristic_lengths_nm"]["delta_w_nm"])
        l_ex_nm = payload["characteristic_lengths_nm"]["l_ex_nm"]
        self.assertIsNotNone(l_ex_nm)
        assert l_ex_nm is not None
        # For Ms=800e3, Aex=13e-12: l_ex ~= 5.6858 nm (whereas unpainted Aex=2e-12 would yield < 3.5 nm)
        self.assertGreater(l_ex_nm, 5.5)
        self.assertLess(l_ex_nm, 5.9)


if __name__ == "__main__":
    unittest.main()
