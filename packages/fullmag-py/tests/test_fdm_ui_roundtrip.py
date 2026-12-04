from __future__ import annotations

import textwrap
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from fullmag import load_problem_from_script
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.script_builder import export_builder_draft, rewrite_loaded_problem_script


class FdmUiRoundTripTests(unittest.TestCase):
    def test_scene_ui_round_trip_keeps_exchange_only_time_dependent_stt(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "exchange_only_stt.py"
            source.write_text(
                textwrap.dedent(
                    """
                    import fullmag as fm

                    study = fm.study("exchange_only_stt")
                    study.engine("fdm")
                    study.device("gpu", precision="double")
                    study.mode("extended")
                    study.universe(mode="manual", size=(8e-9, 4e-9, 1e-9))
                    study.cell(2e-9, 2e-9, 1e-9)
                    film = study.geometry(fm.Box(size=(8e-9, 4e-9, 1e-9)), name="film")
                    film.Ms = 5e5
                    film.Aex = 15e-12
                    film.alpha = 0.02
                    film.m = fm.texture.uniform(1.0, 0.0, 0.0)
                    study.exchange()
                    study.disable_demag()
                    study.spin_torque(
                        fm.SlonczewskiSTT(
                            current_density=(0, 0, -2.6e10),
                            id="stt",
                            spin_polarization=(0, 1, 0),
                            free_layer_thickness_m=1e-9,
                            target=fm.RegionRef("film"),
                            stack_normal=(0, 0, -1),
                            time_expression=fm.TimeExpression(
                                "heaviside(t-on) * sin(2*pi*f*(t-on))",
                                constants={"f": 4e9, "on": 10e-12},
                                event_times_s=(10e-12,),
                            ),
                        )
                    )
                    study.solver(integrator="rk45", dt=1e-12)
                    study.stages.add_run(1e-9)
                    """
                ).strip()
                + "\n",
                encoding="utf-8",
            )
            loaded = load_problem_from_script(source, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            self.assertFalse(scene["study"]["demag_enabled"])

            # Apply the same SceneDocument override path used by Control Room.
            scene["study"]["demag_enabled"] = False
            rendered = rewrite_loaded_problem_script(
                loaded,
                overrides=builder_overrides_from_scene_document(scene),
            )["rendered_source"]
            self.assertIsInstance(rendered, str)
            self.assertIn("study.disable_demag()", rendered)
            self.assertIn("fm.TimeExpression(", rendered)

            rewritten = root / "exchange_only_stt_rewritten.py"
            rewritten.write_text(rendered, encoding="utf-8")
            round_tripped = load_problem_from_script(
                rewritten,
                lightweight_assets=True,
            )

        problem_ir = round_tripped.problem.to_ir()
        self.assertEqual(
            [term["kind"] for term in problem_ir["energy_terms"]],
            ["exchange"],
        )
        torque = next(
            module
            for module in problem_ir["spin_torque_modules"]
            if module.get("kind") == "slonczewski"
        )
        self.assertEqual(
            torque["time_expression"],
            {
                "source": "heaviside(t-on) * sin(2*pi*f*(t-on))",
                "constants": {"f": 4e9, "on": 10e-12},
                "event_times_s": [10e-12],
            },
        )

    def test_cell_size_authoring_rewrites_without_legacy_fdm_wrappers(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "cell_size_source.py"
            source.write_text(
                textwrap.dedent(
                    """
                    import fullmag as fm

                    study = fm.study("heterogeneous_cells")
                    study.engine("fdm")
                    study.mode("strict")
                    bottom = study.geometry(fm.Box(size=(100e-9, 50e-9, 10e-9)), name="bottom")
                    top = study.geometry(
                        fm.Box(size=(100e-9, 50e-9, 10e-9)).translate((0.0, 0.0, 20e-9)),
                        name="top",
                    )
                    bottom.Ms = top.Ms = 800e3
                    bottom.Aex = top.Aex = 13e-12
                    bottom.mesh(cell_size=(2e-9, 2e-9, 10e-9))
                    top.mesh(cell_size=(5e-9, 5e-9, 10e-9))
                    study.universe.mesh(cell_size=(2e-9, 2e-9, 2.5e-9))
                    study.demag()
                    study.stages.add_relax(
                        stage_id="relax",
                        algorithm="llg_overdamped",
                        max_steps=10,
                        dt=1e-13,
                    )
                    """
                ).strip()
                + "\n",
                encoding="utf-8",
            )
            loaded = load_problem_from_script(source, lightweight_assets=True)
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = root / "cell_size_rewritten.py"
            rewritten.write_text(rendered, encoding="utf-8")
            round_tripped = load_problem_from_script(
                rewritten,
                lightweight_assets=True,
            )

        self.assertIn(
            "bottom.mesh(cell_size=(2e-09, 2e-09, 1e-08))",
            rendered,
        )
        self.assertIn(
            "top.mesh(cell_size=(5e-09, 5e-09, 1e-08))",
            rendered,
        )
        self.assertIn(
            "study.universe.mesh(cell_size=(2e-09, 2e-09, 2.5e-09))",
            rendered,
        )
        original_energy = [term.to_ir() for term in loaded.problem.energy]
        self.assertIn({"kind": "demag", "realization": "auto"}, original_energy)
        self.assertEqual(
            [term.to_ir() for term in round_tripped.problem.energy],
            original_energy,
        )
        self.assertNotIn("study.fdm(", rendered)
        self.assertNotIn("fm.fdm(", rendered)
        self.assertNotIn("FDMGrid", rendered)
        self.assertNotIn("FDMDemag", rendered)
        self.assertEqual(
            round_tripped.problem.discretization.fdm.to_ir(),
            loaded.problem.discretization.fdm.to_ir(),
        )

    def test_scene_fdm_policy_exports_to_public_python_and_problem_ir(self) -> None:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source.py"
            source.write_text(
                textwrap.dedent(
                    """
                    import fullmag as fm

                    fm.engine("fdm")
                    fm.fdm(
                        default_cell=(2e-9, 2e-9, 1e-9),
                        per_magnet={
                            "free": fm.FDMGrid(cell=(1e-9, 1e-9, 1e-9)),
                        },
                        demag=fm.FDMDemag(
                            strategy="single_grid",
                            mode="three_d",
                            fft_backend="rustfft",
                            common_cells=(64, 32, 4),
                            explain=True,
                        ),
                        boundary_correction="full",
                        boundary_phi_floor=0.1,
                        boundary_delta_min=0.2e-9,
                    )
                    free = fm.geometry(
                        fm.Difference(
                            fm.Box(size=(20e-9, 16e-9, 2e-9), name="base"),
                            fm.Box(size=(6e-9, 16e-9, 2e-9), name="cutter").translate(
                                (7e-9, 0.0, 0.0)
                            ),
                            name="free",
                        ),
                        name="free",
                    )
                    free.Ms = 800e3
                    free.Aex = 13e-12
                    free.m = fm.texture.uniform(1.0, 0.0, 0.0)
                    fm.run(1e-12)
                    """
                ).strip()
                + "\n",
                encoding="utf-8",
            )
            loaded = load_problem_from_script(source, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            # The canonical SceneDocument uses object ids for per-object FDM
            # overrides.  The public Python renderer must accept that name
            # while continuing to emit the stable ``per_magnet`` DSL keyword.
            # The runtime geometry realization reports the post-boolean extent [-10, 4] nm.
            # The authored Difference base still spans 20 nm along x.
            scene["objects"][0]["geometry"]["bounds_min"] = [-10e-9, -8e-9, -1e-9]
            scene["objects"][0]["geometry"]["bounds_max"] = [4e-9, 8e-9, 1e-9]
            scene["study"]["fdm"]["grid_shape"] = [14, 8, 2]
            scene["study"]["fdm"]["per_object_grid"] = scene["study"]["fdm"].pop(
                "per_magnet"
            )
            scene["study"]["fdm"]["per_object_grid"]["free"]["cell"] = [
                3e-9,
                3e-9,
                3e-9,
            ]
            scene["study"]["fdm"]["demag"].update(
                {
                    "strategy": "multilayer_convolution",
                    "mode": "two_d_stack",
                    "common_cells": None,
                    "common_cells_xy": [64, 32],
                    "explain": False,
                }
            )

            rebuilt = build_builder_from_scene_document(scene)
            overrides = builder_overrides_from_scene_document(scene)
            # SceneDocument records the requested count; lowering realizes it as
            # the canonical public FDM cell spacing using the post-CSG bounds.
            self.assertNotIn("grid_shape", rebuilt["fdm"])
            self.assertEqual(rebuilt["fdm"]["default_cell"], [1e-9, 2e-9, 1e-9])
            self.assertEqual(overrides["fdm"]["default_cell"], [1e-9, 2e-9, 1e-9])
            self.assertEqual(scene["study"]["fdm"]["grid_shape"], [14, 8, 2])
            rendered = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            assert isinstance(rendered, str)
            self.assertIn(
                'fm.fdm(default_cell=(1e-09, 2e-09, 1e-09), per_magnet={"free": fm.FDMGrid(cell=(3e-09, 3e-09, 3e-09))',
                rendered,
            )
            self.assertIn(
                'demag=fm.FDMDemag(strategy="multilayer_convolution", mode="two_d_stack", fft_backend="rustfft", explain=False',
                rendered,
            )
            self.assertNotIn('fm.demag(realization="multilayer_convolution")', rendered)

            rewritten = root / "rewritten.py"
            rewritten.write_text(rendered, encoding="utf-8")
            round_tripped = load_problem_from_script(rewritten, lightweight_assets=True)

        fdm = round_tripped.problem.discretization.fdm
        self.assertIsNotNone(fdm)
        self.assertEqual(fdm.demag.strategy, "multilayer_convolution")
        self.assertEqual(fdm.demag.mode, "two_d_stack")
        self.assertEqual(fdm.demag.fft_backend, "rustfft")
        self.assertEqual(fdm.demag.common_cells_xy, (64, 32))
        self.assertFalse(fdm.demag.explain)
        self.assertEqual(fdm.boundary_correction, "full")
        self.assertEqual(fdm.boundary_phi_floor, 0.1)
        self.assertEqual(fdm.boundary_delta_min, 0.2e-9)
        self.assertEqual(
            round_tripped.problem.to_ir()["backend_policy"]["discretization_hints"]["fdm"]["demag"],
            {
                "strategy": "multilayer_convolution",
                "mode": "two_d_stack",
                "fft_backend": "rustfft",
                "common_cells_xy": [64, 32],
            },
        )
        self.assertEqual(rebuilt["fdm"]["demag"]["common_cells_xy"], [64, 32])


if __name__ == "__main__":
    unittest.main()
