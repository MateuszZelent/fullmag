"""Constant bias field of a Hysteresis stage: H_i = H_bias + h_i u_H.

See docs/physics/0930-hysteresis-sweep-semantics.md, section 2.1.
"""

from __future__ import annotations

import math
import tempfile
import textwrap
import unittest
import warnings
from pathlib import Path

import fullmag as fm
from fullmag.model.study import Hysteresis, SaveScalar
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.script_builder.domains.stages import _render_hysteresis_payload_args

_HEAD = textwrap.dedent(
    """
    import fullmag as fm
    study = fm.study("hysteresis_bias")
    study.engine("fdm")
    study.device("gpu", precision="single")
    study.universe(mode="manual", size=(40e-9, 80e-9, 10e-9), center=(0.0, 0.0, 0.0))
    study.cell(10e-9, 10e-9, 10e-9)
    film = study.geometry(fm.Box(size=(40e-9, 80e-9, 10e-9), name="film"), name="film")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.02
    film.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))
    study.exchange()
    study.demag()
    study.solver(dt=1e-13)
    tol = 1e-6 / (4e-7 * 3.141592653589793)
    bb = fm.RelaxStep(method="projected_gradient_bb", torque_tolerance=tol,
                      max_steps=1000, on_non_convergence="stop_stage")
    settle = fm.RelaxStep(method="llg_overdamped", torque_tolerance=tol,
                          max_steps=1000, on_non_convergence="run_next_algorithm")
    storage = fm.HysteresisStorage(magnetization="every_n", every_n=1, scalar_history=True)
    def loop(values, steps, **extra):
        study.stages.add_hysteresis_sweep(
            field_values_mT=values, direction=(0.0, 1.0, 0.0), initial_protocol="as_authored",
            settle_pipeline=fm.SettlePipeline(steps), storage=storage, **extra)
    """
)


def _load(tail: str):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "model.py"
        path.write_text(_HEAD + textwrap.dedent(tail))
        return load_problem_from_script(path, lightweight_assets=True)


class HysteresisBiasFieldTests(unittest.TestCase):
    def _study(self, **kwargs) -> Hysteresis:
        return Hysteresis(
            outputs=[SaveScalar(scalar="E_total", every=1e-12)],
            field_values_mT=[-99.0, -98.0],
            direction=(0.0, 1.0, 0.0),
            initial_protocol="as_authored",
            **kwargs,
        )

    def test_absent_bias_keeps_ir_without_key(self) -> None:
        self.assertNotIn("bias_field_mT", self._study().to_ir())

    def test_bias_round_trips_in_ir(self) -> None:
        ir = self._study(bias_field_mT=(0, 0, 1e-6)).to_ir()
        self.assertEqual(ir["bias_field_mT"], [0.0, 0.0, 1e-6])

    def test_bias_must_be_finite_vec3(self) -> None:
        with self.assertRaises(ValueError):
            self._study(bias_field_mT=(0.0, math.nan, 0.0))
        with self.assertRaises(ValueError):
            self._study(bias_field_mT=(0.0, 1.0))

    def test_bias_is_rejected_with_angular_family(self) -> None:
        with self.assertRaises(ValueError):
            self._study(
                bias_field_mT=(0.0, 0.0, 1e-6),
                angular_family=fm.HysteresisAngularFamily.sample_angles([0.0, 45.0]),
            )

    def test_canonical_script_renders_bias(self) -> None:
        args = _render_hysteresis_payload_args(self._study(bias_field_mT=(0, 0, 1e-6)).to_ir())
        self.assertIn("bias_field_mT=(0, 0, 1e-06)", args)
        self.assertFalse(
            any(arg.startswith("bias_field_mT") for arg in _render_hysteresis_payload_args(self._study().to_ir()))
        )

    def test_loops_of_any_shape_are_one_stage_each(self) -> None:
        flow = _load(
            """
            study.b_ext(0.0, -0.1, 1e-9)
            study.stages.add_relax(dt=1e-13, tolT=1e-6, max_steps=1000)
            loop([-99, -98], [bb], bias_field_mT=(0.0, 0.0, 1e-6))
            loop([-97, -96, -95], [bb], bias_field_mT=(0.0, 0.0, 1e-6))
            loop([-94, -93, -92, -91], [settle, bb], bias_field_mT=(0.0, 0.0, 2e-6))
            study.stages.add_run(until=1e-12)
            """
        )
        kinds = [stage.entrypoint_kind for stage in flow.stages]
        self.assertEqual(
            kinds,
            ["flat_relax", "flat_hysteresis", "flat_hysteresis", "flat_hysteresis", "flat_run"],
        )
        sweeps = [stage.problem.study.to_ir() for stage in flow.stages[1:4]]
        self.assertEqual([len(sweep["field_values_mT"]) for sweep in sweeps], [2, 3, 4])
        self.assertEqual([len(sweep["settle_pipeline"]["steps"]) for sweep in sweeps], [1, 1, 2])
        self.assertEqual(
            [sweep["bias_field_mT"] for sweep in sweeps],
            [[0.0, 0.0, 1e-6], [0.0, 0.0, 1e-6], [0.0, 0.0, 2e-6]],
        )

    def test_active_b_ext_without_bias_warns(self) -> None:
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            _load(
                """
                study.b_ext(0.0, -0.1, 1e-9)
                study.stages.add_relax(dt=1e-13, tolT=1e-6, max_steps=1000)
                loop([-99, -98], [bb])
                """
            )
        messages = [str(warning.message) for warning in caught]
        self.assertTrue(any("replaces the active b_ext" in message for message in messages), messages)

    def test_explicit_bias_does_not_warn(self) -> None:
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            _load(
                """
                study.b_ext(0.0, -0.1, 1e-9)
                study.stages.add_relax(dt=1e-13, tolT=1e-6, max_steps=1000)
                loop([-99, -98], [bb], bias_field_mT=(0.0, 0.0, 1e-6))
                """
            )
        self.assertFalse(any("replaces the active b_ext" in str(w.message) for w in caught))


if __name__ == "__main__":
    unittest.main()
