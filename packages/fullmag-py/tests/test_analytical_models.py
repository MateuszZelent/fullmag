"""Tests for `fm.analysis.models` lightweight PyO3 bindings & API v2 numerical parity.

Compatible with both `pytest` and stdlib `python3 -m unittest`.
"""

from __future__ import annotations

import math
import os
import unittest
from unittest import mock

import fullmag as fm
import fullmag.analysis.models as models_mod


class TestAnalyticalModelsWithoutExtension(unittest.TestCase):
    """Always runs (even on pure-Python base wheel) to verify readable errors without `fullmag[analytical]`."""

    def test_clear_actionable_error_when_native_extension_absent(self):
        with mock.patch.object(models_mod, "_native", None):
            self.assertFalse(models_mod.has_native_backend())
            with self.assertRaisesRegex(
                models_mod.AnalyticalModelsUnavailableError,
                r"fullmag\[analytical\]",
            ):
                models_mod.implementation_version()
            with self.assertRaisesRegex(
                models_mod.AnalyticalModelsUnavailableError,
                r"fullmag\[analytical\].*api_base_url",
            ):
                models_mod.list_models()
            with self.assertRaisesRegex(
                models_mod.AnalyticalModelsUnavailableError,
                r"fullmag\[analytical\].*api_base_url",
            ):
                models_mod.evaluate(
                    "fmr.kittel",
                    formulation="uniform_saturated",
                    effects=["demagnetization_shape"],
                    parameters={"Ms": 140e3, "B_ext": 0.1},
                    quantity="f0_scalar",
                )


@unittest.skipUnless(
    fm.analysis.models.has_native_backend(),
    "_fullmag_analytical extension not on PYTHONPATH",
)
class TestAnalyticalModels(unittest.TestCase):
    def test_list_models_and_manifests(self):
        manifests = fm.analysis.models.list_models()
        ids = {m["model_id"] for m in manifests}
        expected_ids = {
            "fmr.kittel",
            "dispersion.kalinikos_slavin",
            "dispersion.kalinikos_slavin_matrix",
            "dispersion.damon_eshbach",
            "dispersion.herring_kittel",
            "dispersion.exchange_only",
            "coupled.saf_bilayer",
            "damping.gilbert",
            "damping.two_magnon_arias_mills",
            "textures.thiele_vortex_gyration",
        }
        self.assertTrue(expected_ids.issubset(ids))

        kittel = fm.analysis.models.get_manifest("fmr.kittel")
        self.assertEqual(kittel["model_version"], "2.0.0")
        self.assertEqual(
            kittel["contract_version"], "fullmag.analytical_model_contract.v2"
        )
        self.assertEqual(
            kittel["implementation_validation_status"],
            "verified_publication_reproduction",
        )
        output_kinds = {q["kind"] for q in kittel["outputs"]}
        self.assertTrue({"f_of_H", "f0_scalar", "ellipticity_of_H"}.issubset(output_kinds))

        ks = fm.analysis.models.get_manifest("dispersion.kalinikos_slavin")
        self.assertEqual(ks["model_version"], "2.0.0")
        ks_outputs = {q["kind"] for q in ks["outputs"]}
        self.assertEqual(ks_outputs, {"f_of_k", "f_of_kx_ky", "v_g_of_k", "f0_scalar"})

    def test_kittel_f0_scalar_vs_f_of_h_units_and_composition_legality(self):
        preset = fm.analysis.models.load_preset(
            "fmr.kittel", "kittel_1948_thin_film_in_plane"
        )
        # Separate f0_scalar evaluation (SI Hz + stable branch/mode/sample identity)
        f0_res = fm.analysis.models.evaluate(
            "fmr.kittel",
            formulation=preset["formulation_id"],
            effects=preset["enabled_effects"],
            parameters=preset["parameters_si"],
            quantity="f0_scalar",
        )
        self.assertEqual(f0_res["payload"]["kind"], "scalar")
        self.assertEqual(f0_res["payload"]["unit_si"], "Hz")
        self.assertEqual(f0_res["payload"]["branch_id"], "kittel-fmr-0")
        self.assertEqual(f0_res["payload"]["mode_id"], "kittel-fmr-uniform")
        self.assertTrue(f0_res["payload"]["sample_id"])

        # Separate f_of_H curve evaluation (SI T -> Hz + stable sample_ids)
        res = fm.analysis.models.evaluate(
            "fmr.kittel",
            formulation=preset["formulation_id"],
            effects=preset["enabled_effects"],
            parameters=preset["parameters_si"],
            quantity="f_of_H",
            sampling={
                "axis_x": {
                    "min": 0.1,
                    "max": 0.3,
                    "samples": 2,
                    "explicit_values": [0.10, 0.30],
                }
            },
        )
        self.assertEqual(res["payload"]["x_unit_si"], "T")
        self.assertEqual(res["payload"]["y_unit_si"], "Hz")
        branch = res["payload"]["branches"][0]
        self.assertEqual(len(branch["sample_ids"]), 2)
        self.assertTrue(
            math.isclose(f0_res["payload"]["value_si"], branch["y_si"][0], rel_tol=1e-12)
        )
        for idx, ref in enumerate(preset["expected_reference_points"]):
            self.assertTrue(
                math.isclose(branch["y_si"][idx], ref["y_si"], rel_tol=1e-12, abs_tol=1e-15),
                f"point {idx} mismatch: {branch['y_si'][idx]} vs {ref['y_si']}",
            )

        # Smit-Beljers oblique preset verified reference points
        sb_preset = fm.analysis.models.load_preset(
            "fmr.kittel", "smit_beljers_1955_oblique_pma"
        )
        sb_xs = [pt["x_si"] for pt in sb_preset["expected_reference_points"]]
        self.assertGreaterEqual(len(sb_xs), 2)
        sb_res = fm.analysis.models.evaluate(
            "fmr.kittel",
            formulation=sb_preset["formulation_id"],
            effects=sb_preset["enabled_effects"],
            parameters=sb_preset["parameters_si"],
            quantity="f_of_H",
            sampling={
                "axis_x": {
                    "min": min(sb_xs),
                    "max": max(sb_xs),
                    "samples": len(sb_xs),
                    "explicit_values": sb_xs,
                }
            },
        )
        sb_y = sb_res["payload"]["branches"][0]["y_si"]
        for idx, ref in enumerate(sb_preset["expected_reference_points"]):
            self.assertTrue(
                math.isclose(sb_y[idx], ref["y_si"], rel_tol=ref["rel_tolerance"])
            )

        # Forbidden composition & negative B_ext in uniform_saturated fail closed
        with self.assertRaisesRegex(ValueError, "smit_beljers_equilibrium"):
            fm.analysis.models.evaluate(
                "fmr.kittel",
                formulation="uniform_saturated",
                effects=["demagnetization_shape", "oblique_field_tilt"],
                parameters={"Ms": 140e3, "B_ext": 0.1},
                quantity="f0_scalar",
            )
        with self.assertRaisesRegex(ValueError, "smit_beljers_equilibrium"):
            fm.analysis.models.evaluate(
                "fmr.kittel",
                formulation="uniform_saturated",
                effects=["demagnetization_shape"],
                parameters={"Ms": 140e3, "B_ext": -0.1},
                quantity="f0_scalar",
            )

    def test_kalinikos_slavin_presets_2d_surface_vg_and_python_reproduction(self):
        ks_manifest = fm.analysis.models.get_manifest("dispersion.kalinikos_slavin")
        self.assertEqual(len(ks_manifest["presets"]), 4)

        for preset in ks_manifest["presets"]:
            ks = [pt["x_si"] for pt in preset["expected_reference_points"]]
            sampling = dict(preset["default_sampling"])
            sampling["axis_x"] = {
                "min": min(ks),
                "max": max(ks),
                "samples": len(ks),
                "explicit_values": ks,
            }
            res = fm.analysis.models.evaluate(
                "dispersion.kalinikos_slavin",
                formulation=preset["formulation_id"],
                effects=preset["enabled_effects"],
                parameters=preset["parameters_si"],
                quantity="f_of_k",
                sampling=sampling,
            )
            self.assertEqual(res["payload"]["x_unit_si"], "rad/m")
            self.assertEqual(res["payload"]["y_unit_si"], "Hz")
            branch = res["payload"]["branches"][0]
            self.assertTrue(branch["branch_id"].startswith("ks-diag-"))
            self.assertTrue(branch["mode_id"].startswith("ks-pssw-"))
            self.assertEqual(len(branch["sample_ids"]), len(ks))
            for idx, ref in enumerate(preset["expected_reference_points"]):
                self.assertTrue(
                    math.isclose(
                        branch["y_si"][idx],
                        ref["y_si"],
                        rel_tol=ref["rel_tolerance"],
                    ),
                    f"{preset['preset_id']} point {idx}: {branch['y_si'][idx]} vs {ref['y_si']}",
                )

        # 2D dispersion surface f(kx, ky) + multi-mode PSSW stable IDs
        de_preset = fm.analysis.models.load_preset(
            "dispersion.kalinikos_slavin", "ks_1986_py_50nm_de"
        )
        surf = fm.analysis.models.evaluate(
            "dispersion.kalinikos_slavin",
            formulation=de_preset["formulation_id"],
            effects=de_preset["enabled_effects"],
            parameters=de_preset["parameters_si"],
            quantity="f_of_kx_ky",
            sampling={
                "axis_x": {"min": 0.0, "max": 10e6, "samples": 2, "explicit_values": [0.0, 10e6]},
                "axis_y": {"min": 0.0, "max": 10e6, "samples": 2, "explicit_values": [0.0, 10e6]},
                "max_modes": 2,
            },
        )
        self.assertEqual(surf["payload"]["kind"], "surface2_d")
        self.assertEqual(surf["payload"]["x_unit_si"], "rad/m")
        self.assertEqual(surf["payload"]["y_unit_si"], "rad/m")
        self.assertEqual(surf["payload"]["z_unit_si"], "Hz")
        grids = surf["payload"]["grids"]
        self.assertEqual(len(grids), 2)
        self.assertEqual(grids[0]["branch_id"], "ks-diag-unpinned-n0")
        self.assertEqual(grids[1]["branch_id"], "ks-diag-unpinned-n1")
        self.assertEqual(len(grids[0]["x_sample_ids"]), 2)
        self.assertEqual(len(grids[0]["y_sample_ids"]), 2)
        # DE (kx=0, ky=10e6) > f(0) > BV (kx=10e6, ky=0)
        z0 = grids[0]["z_si"]
        self.assertGreater(z0[2], z0[0])
        self.assertGreater(z0[0], z0[1])

        # KS v2.0.0 supports exact k=0 f0_scalar marker; unsupported linewidth delta_f_of_f and forbidden Ks_surf fail closed
        ks_f0 = fm.analysis.models.evaluate(
            "dispersion.kalinikos_slavin",
            formulation="diagonal_unpinned",
            effects=["dipole_exchange"],
            parameters=de_preset["parameters_si"],
            quantity="f0_scalar",
        )
        self.assertEqual(ks_f0["payload"]["kind"], "scalar")
        self.assertTrue(
            math.isclose(
                ks_f0["payload"]["value_si"],
                de_preset["expected_reference_points"][0]["y_si"],
                rel_tol=1e-10,
            )
        )
        with self.assertRaises(ValueError):
            fm.analysis.models.evaluate(
                "dispersion.kalinikos_slavin",
                formulation="diagonal_unpinned",
                effects=["dipole_exchange"],
                parameters=de_preset["parameters_si"],
                quantity="delta_f_of_f",
            )
        with self.assertRaisesRegex(ValueError, "diagonal_partial_pinning"):
            fm.analysis.models.evaluate(
                "dispersion.kalinikos_slavin",
                formulation="diagonal_unpinned",
                effects=["dipole_exchange", "surface_pinning_ks"],
                parameters=de_preset["parameters_si"],
                quantity="f_of_k",
            )

        # Python export snippet from manifest reproduces provenance & branches cleanly
        ns: dict[str, object] = {}
        exec(ks_manifest["documentation"]["python_example"], ns)  # noqa: S102
        exported_res = ns["res"]
        assert isinstance(exported_res, dict)
        self.assertEqual(
            exported_res["provenance"]["model_id"], "dispersion.kalinikos_slavin"
        )
        self.assertEqual(len(exported_res["payload"]["branches"]), 2)

    def test_kittel_fit_and_validate_with_stable_sample_ids(self):
        fields = [0.05, 0.10, 0.20, 0.30, 0.40, 0.50]
        sample_ids = [f"sim-fmr:h{i}" for i in range(len(fields))]
        true_ms = 550e3
        synth = fm.analysis.models.evaluate(
            "fmr.kittel",
            formulation="uniform_saturated",
            effects=["demagnetization_shape"],
            parameters={"Ms": true_ms},
            quantity="f_of_H",
            sampling={
                "axis_x": {
                    "min": 0.05,
                    "max": 0.50,
                    "samples": len(fields),
                    "explicit_values": fields,
                }
            },
        )
        obs = synth["payload"]["branches"][0]["y_si"]

        fit_res = fm.analysis.models.fit(
            "fmr.kittel",
            formulation="uniform_saturated",
            effects=["demagnetization_shape"],
            quantity="f_of_H",
            parameters={
                "Ms": {
                    "mode": "fit",
                    "initial_si": 400e3,
                    "lower_bound_si": 50e3,
                    "upper_bound_si": 2e6,
                },
            },
            x_si=fields,
            y_si=obs,
            branch_id="kittel-fmr-0",
            mode_id="kittel-fmr-uniform",
            sample_ids=sample_ids,
        )
        self.assertTrue(fit_res["converged"])
        self.assertEqual(fit_res["branch_id"], "kittel-fmr-0")
        self.assertEqual(fit_res["mode_id"], "kittel-fmr-uniform")
        self.assertEqual(fit_res["sample_ids"], sample_ids)
        self.assertTrue(
            math.isclose(fit_res["fitted_parameters_si"]["Ms"], true_ms, rel_tol=1e-6)
        )

        val_res = fm.analysis.models.validate(
            "fmr.kittel",
            formulation="uniform_saturated",
            effects=["demagnetization_shape"],
            parameters=fit_res["fitted_parameters_si"],
            quantity="f_of_H",
            x_si=fields,
            y_si=obs,
            branch_id="kittel-fmr-0",
            mode_id="kittel-fmr-uniform",
            sample_ids=sample_ids,
            tolerance_rel=1e-5,
            simulation_context={
                "geometry_kind": "thin_film",
                "spatially_uniform_ground_state": True,
                "ms_a_per_m": true_ms,
                "alpha": 0.01,
                "field_polar_angle_deg": 90.0,
            },
        )
        self.assertTrue(val_res["within_tolerance"])
        self.assertEqual(val_res["applicability"]["status"], "compatible")
        self.assertEqual(val_res["sample_ids"], sample_ids)

    def test_api_v2_and_pyo3_numerical_parity(self):
        api_url = os.environ.get("FULLMAG_ANALYTICAL_PARITY_API_URL")
        if not api_url:
            self.skipTest(
                "Set FULLMAG_ANALYTICAL_PARITY_API_URL to run live API <-> PyO3 parity test"
            )

        # 1. Kittel Smit-Beljers parity
        fields = [0.05, 0.15, 0.30, 0.60]
        kittel_kwargs = dict(
            formulation="smit_beljers_equilibrium",
            effects=["demagnetization_shape", "perpendicular_pma", "oblique_field_tilt"],
            parameters={
                "Ms": 800e3,
                "Ku_perp": 200e3,
                "field_polar_angle_deg": 45.0,
                "B_ext": 0.4,
            },
            quantity="f_of_H",
            sampling={
                "axis_x": {
                    "min": 0.05,
                    "max": 0.60,
                    "samples": len(fields),
                    "explicit_values": fields,
                }
            },
        )
        py_res = fm.analysis.models.evaluate("fmr.kittel", **kittel_kwargs)
        api_res = fm.analysis.models.evaluate(
            "fmr.kittel", api_base_url=api_url, **kittel_kwargs
        )
        for a, b in zip(
            py_res["payload"]["branches"][0]["y_si"],
            api_res["payload"]["branches"][0]["y_si"],
            strict=True,
        ):
            self.assertTrue(math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-15))
        self.assertEqual(
            py_res["provenance"]["input_sha256"],
            api_res["provenance"]["input_sha256"],
        )

        # 2. Kalinikos-Slavin diagonal iDMI parity
        ks_preset = fm.analysis.models.load_preset(
            "dispersion.kalinikos_slavin", "moon_2013_pt_cofeb_idmi"
        )
        ks_vals = [-10e6, 0.0, 10e6]
        ks_kwargs = dict(
            formulation=ks_preset["formulation_id"],
            effects=ks_preset["enabled_effects"],
            parameters=ks_preset["parameters_si"],
            quantity="f_of_k",
            sampling={
                "axis_x": {
                    "min": -10e6,
                    "max": 10e6,
                    "samples": len(ks_vals),
                    "explicit_values": ks_vals,
                },
                "propagation_angle_rad": math.pi / 2.0,
                "max_modes": 2,
            },
        )
        ks_py = fm.analysis.models.evaluate("dispersion.kalinikos_slavin", **ks_kwargs)
        ks_api = fm.analysis.models.evaluate(
            "dispersion.kalinikos_slavin", api_base_url=api_url, **ks_kwargs
        )
        for b_py, b_api in zip(
            ks_py["payload"]["branches"], ks_api["payload"]["branches"], strict=True
        ):
            self.assertEqual(b_py["branch_id"], b_api["branch_id"])
            self.assertEqual(b_py["mode_id"], b_api["mode_id"])
            self.assertEqual(b_py["sample_ids"], b_api["sample_ids"])
            for a, b in zip(b_py["y_si"], b_api["y_si"], strict=True):
                self.assertTrue(math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-15))
        self.assertEqual(
            ks_py["provenance"]["input_sha256"],
            ks_api["provenance"]["input_sha256"],
        )

        # 3. Stage 2 models parity: KS Matrix, SAF Bilayer, Two-Magnon, Thiele
        stage2_checks = [
            (
                "dispersion.kalinikos_slavin_matrix",
                dict(
                    formulation="matrix_unpinned",
                    effects=[],
                    parameters={
                        "Ms": 800e3,
                        "Aex": 13e-12,
                        "B_ext": 0.10,
                        "thickness_m": 100e-9,
                        "basis_modes": 6,
                    },
                    quantity="f_of_k",
                    sampling={
                        "axis_x": {"min": 0.0, "max": 5e6, "samples": 3, "explicit_values": [0.0, 1e6, 5e6]},
                        "propagation_angle_rad": math.pi / 2.0,
                        "max_modes": 2,
                    },
                ),
            ),
            (
                "coupled.saf_bilayer",
                dict(
                    formulation="gallardo_2019_symplectic",
                    effects=["uniaxial_in_plane_anisotropy"],
                    parameters={
                        "Ms1": 1200e3,
                        "Ms2": 1200e3,
                        "d1_m": 15e-9,
                        "d2_m": 15e-9,
                        "J1_j_per_m2": -1.5e-3,
                        "B_ext": 0.08,
                    },
                    quantity="f_of_k",
                    sampling={
                        "axis_x": {"min": -15e6, "max": 15e6, "samples": 3, "explicit_values": [-15e6, 0.0, 15e6]},
                        "propagation_angle_rad": 0.0,
                    },
                ),
            ),
            (
                "damping.two_magnon_arias_mills",
                dict(
                    formulation="in_plane_tms",
                    effects=["two_magnon_scattering", "inhomogeneous_broadening"],
                    parameters={
                        "alpha": 0.006,
                        "delta_f0_hz": 40e6,
                        "gamma_tms_hz": 350e6,
                        "Ms": 800e3,
                    },
                    quantity="delta_f_of_f",
                    sampling={
                        "axis_x": {"min": 5e9, "max": 20e9, "samples": 3, "explicit_values": [5e9, 10e9, 20e9]}
                    },
                ),
            ),
            (
                "textures.thiele_vortex_gyration",
                dict(
                    formulation="guslienko_vortex_disk",
                    effects=[],
                    parameters={
                        "Ms": 800e3,
                        "Aex": 13e-12,
                        "thickness_m": 20e-9,
                        "disk_radius_m": 150e-9,
                        "alpha": 0.008,
                    },
                    quantity="f0_scalar",
                ),
            ),
        ]
        for model_id, kwargs in stage2_checks:
            r_py = fm.analysis.models.evaluate(model_id, **kwargs)
            r_api = fm.analysis.models.evaluate(model_id, api_base_url=api_url, **kwargs)
            self.assertEqual(
                r_py["provenance"]["input_sha256"],
                r_api["provenance"]["input_sha256"],
            )
            if r_py["payload"]["kind"] == "scalar":
                self.assertTrue(
                    math.isclose(
                        r_py["payload"]["value_si"],
                        r_api["payload"]["value_si"],
                        rel_tol=1e-12,
                        abs_tol=1e-15,
                    )
                )
            else:
                for b_py, b_api in zip(
                    r_py["payload"]["branches"], r_api["payload"]["branches"], strict=True
                ):
                    self.assertEqual(b_py["branch_id"], b_api["branch_id"])
                    self.assertEqual(b_py["mode_id"], b_api["mode_id"])
                    self.assertEqual(b_py["sample_ids"], b_api["sample_ids"])
                    for a, b in zip(b_py["y_si"], b_api["y_si"], strict=True):
                        self.assertTrue(math.isclose(a, b, rel_tol=1e-12, abs_tol=1e-15))

    def test_all_stage2_models_presets_carbon2_ids_and_python_examples(self):
        stage2_ids = [
            "dispersion.kalinikos_slavin_matrix",
            "dispersion.damon_eshbach",
            "dispersion.herring_kittel",
            "dispersion.exchange_only",
            "coupled.saf_bilayer",
            "damping.gilbert",
            "damping.two_magnon_arias_mills",
            "textures.thiele_vortex_gyration",
        ]
        for model_id in stage2_ids:
            manifest = fm.analysis.models.get_manifest(model_id)
            self.assertEqual(
                manifest["implementation_validation_status"],
                "verified_publication_reproduction",
            )
            self.assertGreaterEqual(len(manifest["presets"]), 2)
            for preset in manifest["presets"]:
                refs = preset["expected_reference_points"]
                self.assertGreaterEqual(len(refs), 1)
                sampling = dict(preset["default_sampling"])
                if preset["default_quantity"] != "f0_scalar":
                    xs = [pt["x_si"] for pt in refs]
                    sampling["axis_x"] = {
                        "min": min(xs),
                        "max": max(xs),
                        "samples": len(xs),
                        "explicit_values": xs,
                    }
                res = fm.analysis.models.evaluate(
                    model_id,
                    formulation=preset["formulation_id"],
                    effects=preset["enabled_effects"],
                    parameters=preset["parameters_si"],
                    quantity=preset["default_quantity"],
                    sampling=sampling,
                )
                payload = res["payload"]
                if payload["kind"] == "scalar":
                    ref = refs[0]
                    self.assertEqual(payload["branch_id"], ref["branch_id"])
                    self.assertEqual(payload["mode_id"], ref["mode_id"])
                    self.assertTrue(payload["sample_id"])
                    self.assertTrue(
                        math.isclose(
                            payload["value_si"],
                            ref["y_si"],
                            rel_tol=ref["rel_tolerance"],
                        ),
                        f"{model_id}/{preset['preset_id']}: {payload['value_si']} vs {ref['y_si']}",
                    )
                else:
                    branches = payload["branches"]
                    self.assertGreaterEqual(len(branches), 1)
                    for b in branches:
                        self.assertTrue(b["branch_id"])
                        self.assertIsNotNone(b["mode_id"])
                        self.assertEqual(len(b["sample_ids"]), len(b["x_si"]))
                    for idx, ref in enumerate(refs):
                        target = next(
                            (b for b in branches if b["branch_id"] == ref["branch_id"]),
                            branches[0],
                        )
                        self.assertTrue(
                            math.isclose(
                                target["y_si"][idx],
                                ref["y_si"],
                                rel_tol=ref["rel_tolerance"],
                            ),
                            f"{model_id}/{preset['preset_id']} pt {idx}: {target['y_si'][idx]} vs {ref['y_si']}",
                        )

            # Verify manifest python_example runs end-to-end
            ns: dict[str, object] = {}
            exec(manifest["documentation"]["python_example"], ns)  # noqa: S102
            exported = ns["res"]
            assert isinstance(exported, dict)
            self.assertEqual(exported["provenance"]["model_id"], model_id)

        # Composition legality spot checks across Stage 2 models
        with self.assertRaises(ValueError):
            fm.analysis.models.evaluate(
                "damping.two_magnon_arias_mills",
                formulation="out_of_plane_suppressed",
                effects=["two_magnon_scattering"],
                parameters={"alpha": 0.006},
                quantity="delta_f_of_f",
            )
        with self.assertRaises(ValueError):
            fm.analysis.models.evaluate(
                "dispersion.damon_eshbach",
                formulation="out_of_plane_fvmsw",
                effects=["uniaxial_in_plane_anisotropy"],
                parameters={"Ms": 140e3, "B_ext": 0.30},
                quantity="f_of_k",
            )
        with self.assertRaises(ValueError):
            fm.analysis.models.evaluate(
                "textures.thiele_vortex_gyration",
                formulation="massless_harmonic_thiele",
                effects=[],
                parameters={"topological_charge_q": 0.0},
                quantity="f0_scalar",
            )


    def test_saved_record_fail_closed_restoration_and_proven_migration(self):
        # 1. 3255 KS diagonal 1.0.0 -> proven migration to 2.0.0
        ks_3255 = fm.analysis.models.restore_saved_record(
            {
                "model_id": "dispersion.kalinikos_slavin",
                "model_version": "1.0.0",
                "formulation_id": "diagonal_unpinned",
                "enabled_effects": ["dipole_exchange"],
                "parameters_si": {
                    "Ms": 800e3,
                    "Aex": 13e-12,
                    "B_ext": 0.1,
                    "thickness_m": 50e-9,
                },
                "quantity": "f_of_k",
            }
        )
        self.assertEqual(ks_3255["model_version"], "2.0.0")
        self.assertEqual(ks_3255["compatibility"]["status"], "proven_migration")

        # 2. 3241 KS unpinned multimode_matrix -> proven migration to kalinikos_slavin_matrix
        ks_3241_mat = fm.analysis.models.restore_saved_record(
            {
                "model_id": "dispersion.kalinikos_slavin",
                "model_version": "1.0.0",
                "formulation_id": "multimode_matrix",
                "enabled_effects": ["exchange", "dipolar"],
                "parameters_si": {
                    "Ms": 800e3,
                    "Aex": 13e-12,
                    "B_ext": 0.1,
                    "thickness": 100e-9,
                    "n_modes": 4,
                },
                "quantity": "f_of_k",
            }
        )
        self.assertEqual(ks_3241_mat["model_id"], "dispersion.kalinikos_slavin_matrix")
        self.assertEqual(ks_3241_mat["formulation_id"], "matrix_unpinned")

        # 3. 3241 KS with phenomenological pinning or D_int -> blocked read-only
        with self.assertRaises(fm.analysis.models.AnalyticalModelCompatibilityError):
            fm.analysis.models.restore_saved_record(
                {
                    "model_id": "dispersion.kalinikos_slavin",
                    "model_version": "1.0.0",
                    "formulation_id": "multimode_matrix",
                    "enabled_effects": ["exchange", "dipolar", "surface_pinning"],
                    "parameters_si": {
                        "Ms": 800e3,
                        "Aex": 13e-12,
                        "B_ext": 0.1,
                        "thickness": 100e-9,
                        "n_modes": 4,
                        "pinning_parameter": 0.5,
                    },
                    "quantity": "f_of_k",
                }
            )

        # 4. fmr.kittel@1.0.0 f_of_H migrates, while ellipticity_of_H is blocked read-only
        kittel_fh = fm.analysis.models.restore_saved_record(
            {
                "model_id": "fmr.kittel",
                "model_version": "1.0.0",
                "formulation_id": "uniform_saturated",
                "enabled_effects": ["demagnetization_shape"],
                "parameters_si": {"Ms": 140e3, "B_ext": 0.1},
                "quantity": "f_of_H",
            }
        )
        self.assertEqual(kittel_fh["model_version"], "2.0.0")
        with self.assertRaises(fm.analysis.models.AnalyticalModelCompatibilityError):
            fm.analysis.models.restore_saved_record(
                {
                    "model_id": "fmr.kittel",
                    "model_version": "1.0.0",
                    "formulation_id": "uniform_saturated",
                    "enabled_effects": ["demagnetization_shape"],
                    "parameters_si": {"Ms": 140e3, "B_ext": 0.1},
                    "quantity": "ellipticity_of_H",
                }
            )

        # 5. Unknown model and unknown contract version are blocked without substitution
        with self.assertRaises(fm.analysis.models.AnalyticalModelCompatibilityError):
            fm.analysis.models.restore_saved_record(
                {
                    "model_id": "unknown.missing_model",
                    "model_version": "1.0.0",
                    "formulation_id": "default",
                    "enabled_effects": [],
                    "parameters_si": {},
                }
            )
        with self.assertRaises(fm.analysis.models.AnalyticalModelCompatibilityError):
            fm.analysis.models.restore_saved_record(
                {
                    "model_id": "fmr.kittel",
                    "model_version": "2.0.0",
                    "contract_version": "fullmag.analytical_model_contract.v99",
                    "formulation_id": "uniform_saturated",
                    "enabled_effects": ["demagnetization_shape"],
                    "parameters_si": {"Ms": 140e3, "B_ext": 0.1},
                }
            )


if __name__ == "__main__":
    unittest.main()
