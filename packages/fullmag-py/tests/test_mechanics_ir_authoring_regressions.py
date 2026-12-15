from __future__ import annotations

from pathlib import Path
import sys
import unittest

_SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

from fullmag.model.mechanics import Elasticity, MagnetoelasticCoupling
from fullmag.runtime.script_builder.authoring_doc import (
    AuthoringDoc,
    authoring_doc_from_builder_draft,
    authoring_doc_from_scene_document,
)
from fullmag.runtime.script_builder.direct_problem import _builder_from_authoring_doc
from fullmag.runtime.script_builder.domains.mechanics import (
    _render_elasticity_expr,
    _render_magnetoelastic_expr,
)


class StrictMechanicsBooleanTests(unittest.TestCase):
    def setUp(self) -> None:
        elasticity = Elasticity.isotropic(rho=7800.0, E=200e9, nu=0.3)
        self.elasticity_ir = elasticity.to_module_ir(module_id="elastic", object_id="body")
        self.magnetoelastic_ir = MagnetoelasticCoupling(
            kind="cubic", B1=1.1e6, B2=-2.2e6
        ).to_module_ir(module_id="mel", object_id="body", elasticity=elasticity)

    def test_ir_import_rejects_non_boolean_values_for_all_mechanics_flags(self) -> None:
        bad_values = ("false", 0, 1, None, [])
        cases = (
            (self.elasticity_ir, "thermal_bath_enabled", Elasticity.from_module_ir),
            (self.magnetoelastic_ir, "include_lattice_rotation", MagnetoelasticCoupling.from_module_ir),
            (self.magnetoelastic_ir, "include_shape_rotation", MagnetoelasticCoupling.from_module_ir),
            (self.magnetoelastic_ir, "include_barnett_gyromagnetic", MagnetoelasticCoupling.from_module_ir),
        )
        for original, key, parser in cases:
            for bad in bad_values:
                with self.subTest(key=key, value=bad):
                    raw = {**original, key: bad}
                    with self.assertRaisesRegex(ValueError, key):
                        parser(raw)

    def test_ir_import_accepts_explicit_false_for_all_mechanics_flags(self) -> None:
        self.assertFalse(Elasticity.from_module_ir(self.elasticity_ir | {"thermal_bath_enabled": False})[2].thermal_bath)
        self.assertFalse(MagnetoelasticCoupling.from_module_ir(self.magnetoelastic_ir | {"include_lattice_rotation": False})[2].include_rotation)
        self.assertFalse(MagnetoelasticCoupling.from_module_ir(self.magnetoelastic_ir | {"include_shape_rotation": False})[2].include_shape_rotation)
        self.assertFalse(MagnetoelasticCoupling.from_module_ir(self.magnetoelastic_ir | {"include_barnett_gyromagnetic": False})[2].include_barnett_field)

    def test_canonical_renderer_rejects_non_boolean_mechanics_flags(self) -> None:
        cases = (
            (self.elasticity_ir, "thermal_bath_enabled", _render_elasticity_expr),
            (self.magnetoelastic_ir, "include_lattice_rotation", _render_magnetoelastic_expr),
            (self.magnetoelastic_ir, "include_shape_rotation", _render_magnetoelastic_expr),
            (self.magnetoelastic_ir, "include_barnett_gyromagnetic", _render_magnetoelastic_expr),
        )
        for original, key, renderer in cases:
            for bad in ("false", 0, 1, None, []):
                with self.subTest(key=key, value=bad):
                    with self.assertRaisesRegex(ValueError, key):
                        renderer({**original, key: bad})


class PiezoelectricAuthoringBridgeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.module = {
            "id": "piezo:body",
            "object_id": "body",
            "e_voigt_c_per_m2": [[0.0] * 6 for _ in range(3)],
            "epsilon_s_upper_f_per_m": [1.0] * 6,
            "free_charge_density_c_per_m3": 0.0,
        }
        self.electric_bc = {"kind": "grounded", "surface": "body/z-", "object_id": "body"}

    def test_both_authoring_doc_constructors_and_direct_projection_keep_piezo_fields(self) -> None:
        scene_doc = authoring_doc_from_scene_document({
            "scene": {"name": "piezo"},
            "objects": [],
            "piezoelectric_modules": [self.module],
            "electric_bcs": [self.electric_bc],
            "study": {},
        })
        builder_doc = authoring_doc_from_builder_draft({
            "study_name": "piezo",
            "geometries": [],
            "piezoelectric_modules": [self.module],
            "electric_bcs": [self.electric_bc],
        })
        for doc in (scene_doc, builder_doc):
            self.assertEqual(doc.mechanics["piezoelectric_modules"], [self.module])
            self.assertEqual(doc.mechanics["electric_bcs"], [self.electric_bc])
            projected = _builder_from_authoring_doc(doc)
            self.assertEqual(projected["piezoelectric_modules"], [self.module])
            self.assertEqual(projected["electric_bcs"], [self.electric_bc])

    def test_empty_piezo_collections_survive_authoring_doc_projection(self) -> None:
        doc = AuthoringDoc(mechanics={"piezoelectric_modules": [], "electric_bcs": []})
        projected = _builder_from_authoring_doc(doc)
        self.assertEqual(projected["piezoelectric_modules"], [])
        self.assertEqual(projected["electric_bcs"], [])


    def test_direct_materializer_attaches_piezo_module_and_electric_boundaries(self) -> None:
        import tempfile
        import fullmag as fm
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft
        from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem

        source = '''import fullmag as fm
study = fm.study("piezo-bridge")
study.engine("fem")
solid = study.solid(fm.Box(1e-6, 0.5e-6, 0.4e-6), name="linbo3", object_id="solid-id")
solid.material = fm.PiezoelectricMaterial.yz_linbo3()
solid.electric_bc.grounded("z-")
solid.electric_bc.open_circuit("z+")
study.stages.add_relax(stage_id="eq", dt=1e-13, mechanics="quasistatic")
'''
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "input.py"
            path.write_text(source, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            doc = authoring_doc_from_scene_document(scene)
            # Mesh authoring is independent of the mechanics collections here.
            doc.mesh.pop("shared_domain_mesh", None)
            direct = materialize_loaded_problem(
                doc, source_root=td, lightweight_assets=True, load_pinned_mesh=False
            )
            self.assertEqual(len(direct.problem.piezoelectric_modules), 1)
            self.assertEqual(len(direct.problem.electric_bcs), 2)


class StageMechanicsAndSpectralEditTests(unittest.TestCase):
    SCRIPT = '''import fullmag as fm
study = fm.study("stage-edit-roundtrip")
study.engine("fem")
study.device("cpu", precision="double")
film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film", object_id="film-id")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(0, 0, 1)
film.elasticity = fm.Elasticity(symmetry="cubic", rho=7800, C11=200e9, C12=120e9, C44=80e9)
film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1.1e6, B2=-2.2e6)
study.stages.add_relax(stage_id="eq", dt=1e-13, solver="rk23", mechanics="quasistatic", elastic_rtol=1e-9, mechanical_solver="direct", kinematics="green_lagrange", newton_max_iterations=18, newton_rtol=1e-8, newton_atol=1e-12)
study.stages.add_run(stage_id="run", until=1e-10, mechanics="elastodynamics", mechanical_scheme="central_difference", mechanical_solver="iterative", mechanical_dt=1e-13, kinematics="green_lagrange", newton_max_iterations=20, newton_rtol=1e-8, newton_atol=1e-12)
eq_state = fm.EquilibriumMechanicalState(u0_tensor_id="u0", elastic_residual_norm=1e-12, u0_sha256="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
study.stages.add_eigenmodes(stage_id="eig", count=2, equilibrium_source="provided", equilibrium_mechanics=eq_state, include_mechanics=True, damping_policy="include", mechanical_damping_policy="include")
study.stages.add_frequency_response(frequencies_hz=[1e9, 2e9], equilibrium_source="provided", equilibrium_mechanics=eq_state, include_mechanics=True, damping_policy="include", mechanical_damping_policy="include")
'''

    def _load(self, path: Path, source: str):
        import fullmag as fm

        path.write_text(source, encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)

    def _assert_cleared_spectral_values(self, loaded) -> None:
        eigen = loaded.stages[2].problem.study
        frequency = loaded.stages[3].problem.study
        self.assertFalse(eigen.include_mechanics)
        self.assertIsNone(eigen.equilibrium_mechanics)
        self.assertIsNone(eigen.mechanical_damping_policy)
        self.assertEqual(eigen.damping_policy, "ignore")
        self.assertFalse(frequency.include_mechanics)
        self.assertIsNone(frequency.equilibrium_mechanics)
        self.assertIsNone(frequency.mechanical_damping_policy)
        self.assertEqual(frequency.damping_policy, "ignore")

    def test_null_magnetic_policy_preserves_source_and_mechanical_clear_is_explicit(self) -> None:
        import tempfile
        from fullmag.runtime.script_builder import render_loaded_problem_as_script

        with tempfile.TemporaryDirectory() as td:
            loaded = self._load(Path(td) / "input.py", self.SCRIPT)
            stages = [{}, {"mechanical_dt": None, "newton_max_iterations": None,
                           "kinematics": None, "newton_rtol": None, "newton_atol": None},
                      {"eigen_damping_policy": None, "eigen_mechanical_damping_policy": None},
                      {"frequency_damping_policy": None, "frequency_mechanical_damping_policy": None}]
            script = render_loaded_problem_as_script(loaded, overrides={"stages": stages})
            replay = self._load(Path(td) / "cleared.py", script)
            run = replay.stages[1].problem.study
            self.assertIsNone(run.mechanical_dt)
            self.assertIsNone(run.kinematics)
            self.assertIsNone(run.newton_max_iterations)
            for entry in replay.stages[2:]:
                self.assertEqual(entry.problem.study.damping_policy, "include")
                self.assertIsNone(entry.problem.study.mechanical_damping_policy)

    def test_stage_mechanics_flags_reject_truthy_strings_on_both_export_paths(self) -> None:
        from fullmag.runtime.script_builder.authoring_doc import normalize_stage_mechanics_fields
        for key in ("include_mechanics", "eigen_include_mechanics", "frequency_include_mechanics"):
            with self.subTest(key=key):
                with self.assertRaisesRegex(ValueError, key):
                    normalize_stage_mechanics_fields({key: "false"})

    def test_flat_stage_edits_and_explicit_spectral_clears_round_trip(self) -> None:
        import tempfile
        from fullmag.runtime.script_builder import render_loaded_problem_as_script

        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "input.py"
            loaded = self._load(path, self.SCRIPT)
            overrides = {
                "stages": [
                    {"integrator": "rk4", "fixed_timestep": 2e-13, "elastic_rtol": 2e-8, "mechanical_solver": "iterative", "kinematics": "small_strain", "newton_max_iterations": 24, "newton_rtol": 2e-9, "newton_atol": 0.0},
                    {"integrator": "rk4", "fixed_timestep": 3e-13, "mechanics": "quasistatic", "elastic_rtol": 3e-8, "mechanical_scheme": "generalized_alpha", "mechanical_solver": "direct", "mechanical_dt": 2e-13, "kinematics": "small_strain", "newton_max_iterations": 25, "newton_rtol": 3e-9, "newton_atol": 0.0},
                    {"eigen_include_mechanics": False, "eigen_damping_policy": "ignore"},
                    {"frequency_include_mechanics": False, "frequency_damping_policy": "ignore"},
                ]
            }
            replay = self._load(Path(td) / "flat.py", render_loaded_problem_as_script(loaded, overrides=overrides))
            relax = replay.stages[0].problem.study
            run = replay.stages[1].problem.study
            self.assertEqual(relax.dynamics.integrator, "rk4")
            self.assertEqual(relax.dynamics.fixed_timestep, 2e-13)
            self.assertEqual(relax.elastic_rtol, 2e-8)
            self.assertEqual(relax.mechanical_solver, "iterative")
            self.assertEqual(relax.kinematics, "small_strain")
            self.assertEqual(relax.newton_max_iterations, 24)
            self.assertEqual(relax.newton_rtol, 2e-9)
            self.assertEqual(relax.newton_atol, 0.0)
            self.assertEqual(run.dynamics.fixed_timestep, 3e-13)
            self.assertEqual(run.mechanics, "quasistatic")
            self.assertEqual(run.elastic_rtol, 3e-8)
            self.assertEqual(run.mechanical_scheme, "generalized_alpha")
            self.assertEqual(run.mechanical_solver, "direct")
            self.assertEqual(run.mechanical_dt, 2e-13)
            self.assertEqual(run.kinematics, "small_strain")
            self.assertEqual(run.newton_max_iterations, 25)
            self.assertEqual(run.newton_rtol, 3e-9)
            self.assertEqual(run.newton_atol, 0.0)
            self._assert_cleared_spectral_values(replay)

    def test_pipeline_stage_edits_support_nested_mechanics_and_clear_spectral_payloads(self) -> None:
        import tempfile
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script

        with tempfile.TemporaryDirectory() as td:
            loaded = self._load(Path(td) / "input.py", self.SCRIPT)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            pipeline = scene["study"]["study_pipeline"]
            nodes = pipeline["nodes"]
            nodes[0]["payload"].update({
                "mechanics": {"kind": "quasistatic_elasticity", "picard_tolerance": 2e-8},
                "integrator": "rk4", "fixed_timestep": 2e-13, "mechanical_solver": "iterative",
                "kinematics": "small_strain", "newton_max_iterations": 24,
                "newton_rtol": 2e-9, "newton_atol": 0.0,
            })
            nodes[1]["payload"].update({
                "mechanics": {"kind": "quasistatic_elasticity", "picard_tolerance": 3e-8, "mechanical_dt": 2e-13},
                "integrator": "rk4", "fixed_timestep": 3e-13,
                "mechanical_scheme": "generalized_alpha", "mechanical_solver": "direct",
                "kinematics": "small_strain", "newton_max_iterations": 25,
                "newton_rtol": 3e-9, "newton_atol": 0.0,
            })
            nodes[2]["payload"].pop("eigen_equilibrium_mechanics", None)
            nodes[2]["payload"].pop("eigen_mechanical_damping_policy", None)
            nodes[2]["payload"].update({
                "eigen_include_mechanics": False, "eigen_damping_policy": "ignore",
            })
            nodes[3]["payload"].pop("frequency_equilibrium_mechanics", None)
            nodes[3]["payload"].pop("frequency_mechanical_damping_policy", None)
            nodes[3]["payload"].update({
                "frequency_include_mechanics": False, "frequency_damping_policy": "ignore",
            })
            replay = self._load(Path(td) / "pipeline.py", render_scene_document_as_script(scene))
            relax = replay.stages[0].problem.study
            run = replay.stages[1].problem.study
            self.assertEqual(relax.elastic_rtol, 2e-8)
            self.assertEqual(relax.dynamics.fixed_timestep, 2e-13)
            self.assertEqual(relax.newton_atol, 0.0)
            self.assertEqual(run.mechanics, "quasistatic")
            self.assertEqual(run.elastic_rtol, 3e-8)
            self.assertEqual(run.mechanical_scheme, "generalized_alpha")
            self.assertEqual(run.mechanical_dt, 2e-13)
            self.assertEqual(run.newton_atol, 0.0)
            self._assert_cleared_spectral_values(replay)


if __name__ == "__main__":
    unittest.main()
