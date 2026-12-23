"""Lightweight checks of the FeGe example's public DSL lowering."""

from __future__ import annotations

import json
import os
import unittest
from pathlib import Path
from unittest.mock import patch

import fullmag as fm
from fullmag.runtime.run_config_export import RunConfigExportOptions, export_run_config
from fullmag.init.preset_eval_v2 import evaluate_preset_texture_v2


SCRIPT = Path(__file__).resolve().parents[3] / "examples" / "skyrmion_fege.py"


class SkyrmionFeGeExampleTests(unittest.TestCase):
    def test_pulse_and_free_lower_with_signed_current(self) -> None:
        for profile, current, field, cell, period in (
            ("pilot", 0.0, 0.150, 5e-9, 0.1e-9),
            ("pilot", 5.7e10, 0.150, 5e-9, 0.1e-9),
            ("paper", 8.69e10, 0.234, 2e-9, 0.5e-9),
        ):
            with self.subTest(profile=profile, current=current, field=field):
                with patch.dict(os.environ, {
                    "FULLMAG_SKYRMION_PROFILE": profile,
                    "FULLMAG_SKYRMION_CURRENT": str(current),
                    "FULLMAG_SKYRMION_FIELD_T": str(field),
                }):
                    loaded = fm.load_problem_from_script(SCRIPT, lightweight_assets=True)
                self.assertEqual(
                    [stage.stage_id for stage in loaded.stages],
                    ["disable_stt_for_relax", "relax", "enable_stt_for_pulse",
                     "pulse", "disable_stt_for_free", "free"],
                )
                stages = [stage for stage in loaded.stages if stage.action is None]
                self.assertEqual([stage.default_until_seconds for stage in stages],
                                 [None, 5e-9, 10e-9])
                relax = stages[0].problem.to_ir(include_geometry_assets=False)["study"]
                self.assertEqual(relax["algorithm"], "llg_overdamped")
                for stage, activation in zip(stages, ("inactive", "active", "inactive")):
                    ir = stage.problem.to_ir(include_geometry_assets=False)
                    runtime = ir["problem_meta"]["runtime_metadata"]
                    self.assertEqual(runtime["runtime_selection"]["backend"], "fdm")
                    self.assertEqual(runtime["runtime_selection"]["device"], "gpu")
                    self.assertEqual(runtime["runtime_selection"]["execution_precision"], "double")
                    self.assertEqual(runtime["runtime_selection"]["execution_mode"], "strict")
                    self.assertEqual(runtime["skyrmion_fege"]["current_A_m2"], current)
                    self.assertEqual(runtime["skyrmion_fege"]["field_T"], field)
                    self.assertEqual(ir["backend_policy"]["discretization_hints"]["fdm"]["cell"], [cell] * 3)
                    self.assertEqual(ir["pbc"]["axes"], ["periodic", "open", "open"])
                    self.assertEqual(ir["energy_terms"], [
                        {"kind": "exchange"},
                        {"kind": "bulk_dmi", "D": 0.583e-3},
                        {"kind": "zeeman", "B": [0.0, 0.0, field]},
                    ])
                    texture = ir["magnets"][0]["initial_magnetization"]
                    self.assertEqual(texture["preset_kind"], "bloch_skyrmion")
                    self.assertEqual(texture["preset_params"]["core_polarity"], -1)
                    self.assertEqual(texture["preset_params"]["chirality"], 1)
                    torque = ir["spin_torque_modules"][0]
                    self.assertEqual(torque["current_density"], [current, 0.0, 0.0])
                    self.assertEqual(torque["degree"], 0.7)
                    self.assertEqual(torque["beta"], 0.1336)
                    self.assertEqual(torque["formula_version"], "zhang_li.mumax3.v1")
                    self.assertEqual(ir["physics_graph"]["modules"][-1]["activation"], activation)
                for stage in stages[1:]:
                    policy = stage.autosave.to_ir()
                    self.assertEqual(policy["fields"][0]["quantity"], "m")
                    self.assertEqual(policy["fields"][0]["every_seconds"], period)
                    self.assertEqual(policy["table"]["quantities"], ["t", "e_total"])
                    self.assertEqual(policy["table"]["sample_period_s"], period)
                self.assertEqual(
                    [node["stage_kind"] for node in loaded.study_pipeline_document()["nodes"]],
                    ["set_spin_torque_enabled", "relax", "set_spin_torque_enabled",
                     "run", "set_spin_torque_enabled", "run"],
                )

    def test_capture_keeps_the_analytic_seed_for_the_native_planner(self) -> None:
        with patch.dict(os.environ, {"FULLMAG_SKYRMION_PROFILE": "pilot"}):
            loaded = fm.load_problem_from_script(SCRIPT, lightweight_assets=True)
        ir = loaded.to_ir(
            requested_backend=None, execution_mode=None, execution_precision=None,
            include_geometry_assets=True, asset_cache=loaded.problem.geometry_asset_cache,
        )
        config = export_run_config(loaded, ir, options=RunConfigExportOptions())
        for stage in config["stages"]:
            seed = stage["ir"]["magnets"][0]["initial_magnetization"]
            self.assertEqual(seed["kind"], "preset_texture")
        self.assertLess(len(json.dumps(config).encode()), 16 * 1024**2)

    def test_bloch_texture_has_energy_lowering_helicity(self) -> None:
        with patch.dict(os.environ, {
            "FULLMAG_SKYRMION_PROFILE": "pilot",
            "FULLMAG_SKYRMION_CURRENT": "5.7e10",
        }):
            loaded = fm.load_problem_from_script(SCRIPT, lightweight_assets=True)
        ir = loaded.stages[1].problem.to_ir(include_geometry_assets=False)
        texture = ir["magnets"][0]["initial_magnetization"]
        params = texture["preset_params"]
        r, h = params["radius"], 0.1e-9
        points = [(0.0, 0.0, 0.0), (r, 0.0, 0.0), (r + h, 0.0, 0.0),
                  (r - h, 0.0, 0.0), (r, h, 0.0), (r, -h, 0.0)]
        center, wall, xp, xm, yp, ym = evaluate_preset_texture_v2(
            texture["preset_kind"], params, points, projection="object_local"
        ).values
        self.assertAlmostEqual(center[2], -1.0)
        self.assertGreater(wall[1], 0.999)
        # At (r, 0), the initialized Bloch texture has negative m·curl(m),
        # lowering the bulk-DMI energy for positive D.
        curl = ((yp[2] - ym[2]) / (2 * h),
                -(xp[2] - xm[2]) / (2 * h),
                (xp[1] - xm[1] - yp[0] + ym[0]) / (2 * h))
        density = sum(a * b for a, b in zip(wall, curl))
        self.assertLess(density, 0.0)
        self.assertGreater(ir["energy_terms"][1]["D"], 0.0)

    def test_invalid_configuration_is_rejected(self) -> None:
        for key, value in (("FULLMAG_SKYRMION_PROFILE", "invalid"),
                           ("FULLMAG_SKYRMION_CURRENT", "nan"),
                           ("FULLMAG_SKYRMION_FIELD_T", "inf")):
            with self.subTest(key=key), patch.dict(os.environ, {key: value}):
                with self.assertRaises(ValueError):
                    fm.load_problem_from_script(SCRIPT, lightweight_assets=True)


if __name__ == "__main__":
    unittest.main()
