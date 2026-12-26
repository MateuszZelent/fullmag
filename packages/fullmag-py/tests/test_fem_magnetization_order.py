"""Global magnetization space remains independent of Tet4 and Poisson order."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fullmag as fm
from fullmag.model.discretization import DiscretizationHints
from fullmag.model.problem import (
    _fem_mesh_cache_key,
    _fem_resolved_mesh_policy_sha256,
    _fem_shared_domain_cache_document,
    _geometry_asset_cache_key,
)
from fullmag.runtime.dsl_schema import DSL_SCHEMA_V1_PATH
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)
from fullmag.runtime.script_builder.render import render_domain_fragment
from fullmag.runtime.script_builder.statement_ir import StyleHints


SCRIPT = """import fullmag as fm
study = fm.study("magnetic-space")
study.engine("fem")
study.device("cpu", precision="double")
{selection}
study.universe(mode="manual", size=(90e-9, 90e-9, 50e-9))
study.universe.mesh(maximum_element_size=30e-9)
body = study.geometry(fm.Box(30e-9, 30e-9, 10e-9), name="Ni")
body.Ms = 490e3
body.Aex = 9e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1, 0, 0)
body.mesh(maximum_element_size=5e-9, order=1)
study.exchange()
study.b_ext(0.1, 0, 0)
study.demag(realization="poisson_robin")
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=2)
study.stages.add_frequency_response(
    frequencies_hz=[14.26e9], include_demag=True,
    excitation_field_au_per_m=(0., 0., 1.), damping_policy="include",
    equilibrium_source="provided", bc="free",
)
"""


class FemMagnetizationOrderTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def load(self, source, name="model.py"):
        path = self.root / name
        path.write_text(source, encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)

    def assert_order(self, ir, order):
        fem = ir["backend_policy"]["discretization_hints"]["fem"]
        self.assertEqual(fem["order"], order)
        workflow = ir["problem_meta"]["runtime_metadata"]["mesh_workflow"]
        self.assertEqual(workflow["fem"]["order"], 1)
        self.assertEqual(workflow["per_geometry"][0]["order"], 1)
        return workflow

    def test_choice_survives_scene_script_and_both_stages_without_remeshing(self):
        reference = None
        for authored in (None, 1, 2):
            with self.subTest(order=authored):
                select = "" if authored is None else f"study.fem_magnetization_order({authored})"
                loaded = self.load(SCRIPT.format(selection=select))
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                self.assertEqual(scene["study"].get("fem_magnetization_order"), authored)
                self.assertEqual(
                    build_builder_from_scene_document(scene).get("fem_magnetization_order"),
                    authored,
                )
                for index, rendered in enumerate((
                    render_loaded_problem_as_script(loaded), render_scene_document_as_script(scene)
                )):
                    self.assertEqual(rendered.count("fem_magnetization_order("), int(authored is not None))
                    if select:
                        self.assertIn(select, rendered)
                    reloaded = self.load(rendered, f"roundtrip{index}.py")
                    self.assertEqual(len(reloaded.stages), 2)
                    for stage in reloaded.stages:
                        workflow = self.assert_order(stage.problem.to_ir(include_geometry_assets=False), authored or 1)
                        if reference is None:
                            reference = workflow
                        self.assertEqual(workflow, reference)
                config = scene_document_to_execution_config(
                    scene, requested_backend="fem", requested_device="cpu",
                    requested_precision="double", requested_mode="strict", source_root=self.root,
                )
                self.assert_order(config["ir"], authored or 1)
                self.assertEqual(config["stages"], [])
                nodes = config["study_pipeline"]["nodes"]
                self.assertEqual([node["stage_kind"] for node in nodes], ["relax", "frequency_response"])
                self.assertEqual(nodes[1]["payload"]["frequency_equilibrium_source"], "provided")

    def test_order_parameter_binds_to_the_same_field_as_runtime_provenance(self):
        commands = json.loads(DSL_SCHEMA_V1_PATH.read_text(encoding="utf-8"))["commands"]
        for owner in ("study", "fm"):
            with self.subTest(owner=owner):
                param, = commands[f"{owner}.fem_magnetization_order"]["params"]
                self.assertEqual(param["name"], "order")
                self.assertEqual(param.get("scene_field"), "fem_magnetization_order")

    def test_order_fragment_extends_the_existing_study_without_resetting_it(self):
        payload = {"include_study_header": False, "fem_magnetization_order": 2}
        for surface, root in (("study", "job"), ("build_fn", "job"), ("flat", "mag")):
            with self.subTest(surface=surface):
                code = render_domain_fragment(
                    "runtime_solver", payload, surface=surface,
                    style=StyleHints(fm_alias="mag", study_var="job" if surface != "flat" else None),
                )
                self.assertEqual(code.strip(), f"{root}.fem_magnetization_order(2)")
        code = render_domain_fragment("runtime_solver", payload)
        source = SCRIPT.format(selection="").replace("study.stages.add_relax", code.rstrip() + "\nstudy.stages.add_relax")
        for stage in self.load(source).stages:
            self.assert_order(stage.problem.to_ir(include_geometry_assets=False), 2)

    def test_cannot_change_magnetic_space_between_relaxation_and_response(self):
        source = SCRIPT.format(selection="study.fem_magnetization_order(1)").replace(
            "study.stages.add_frequency_response(",
            "study.fem_magnetization_order(2)\nstudy.stages.add_frequency_response(",
        )
        with self.assertRaisesRegex(ValueError, "fem_magnetization_order.*before"):
            self.load(source)

    def test_geometry_cache_and_policy_identities_do_not_depend_on_the_field_order(self):
        body = fm.Box(30e-9, 30e-9, 10e-9)
        context = dict(
            study_universe=None, mesh_workflow=None,
            per_object_recipes=None, object_regions=None,
        )

        def identities(order, hmax=5e-9):
            hint = fm.FEM(order=1, maximum_element_size=hmax, magnetization_order=order)
            self.assertEqual(hint.to_ir()["order"], order)
            self.assertEqual(hint.to_mesh_ir()["order"], 1)
            return (
                _fem_resolved_mesh_policy_sha256(hint, **context),
                _fem_mesh_cache_key(body, hint),
                _fem_shared_domain_cache_document([body], hint, **context)[0],
                _geometry_asset_cache_key(
                    requested_backend=fm.BackendTarget.FEM, geometries=[body],
                    discretization=DiscretizationHints(fem=hint), fdm_only=False, **context,
                ),
            )

        self.assertEqual(identities(1), identities(2))
        for before, after in zip(identities(2), identities(2, 4e-9)):
            self.assertNotEqual(before, after)

    def test_nickel_woodpile_keeps_one_body_and_uniform_drive_after_reload(self):
        source = SCRIPT.format(selection="study.fem_magnetization_order(2)").replace(
            "fm.Box(30e-9, 30e-9, 10e-9)",
            "fm.Woodpile(layers=4, rods_per_layer=7, length=800e-9, radius=30e-9, "
            "half_height=10e-9, pitch=90e-9, axis_spacing=18e-9)",
        ).replace("90e-9, 90e-9, 50e-9", "2e-6, 2e-6, 1e-6").replace(
            "excitation_field_au_per_m=(0., 0., 1.)", "excitation_field_t=(0., 0., 1e-3)",
        )
        scene = build_scene_document_from_builder(export_builder_draft(self.load(source)))
        reloaded = self.load(render_scene_document_as_script(scene), "woodpile.py")
        relax, rf = (s.problem.to_ir(include_geometry_assets=False) for s in reloaded.stages)
        self.assertEqual(self.assert_order(relax, 2), self.assert_order(rf, 2))
        for ir in (relax, rf):
            selection = ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
            self.assertEqual(selection["device"], "cpu")
            self.assertEqual(selection["execution_precision"], "double")
            self.assertIsNone(ir.get("pbc"))
            self.assertIsNone(ir["backend_policy"]["discretization_hints"]["fem"].get("gpu_bb_preconditioner"))
        self.assertEqual(relax["study"]["algorithm"], "projected_gradient_bb")
        self.assertEqual(len(rf["magnets"]), 1)
        self.assertEqual(rf["object_regions"], [])
        self.assertIsNone(rf.get("temperature"))
        initial = rf["magnets"][0]["initial_magnetization"]
        self.assertEqual(initial.get("preset_kind", initial["kind"]), "uniform")
        stage = rf["study"]
        self.assertEqual(stage["equilibrium"], {"kind": "provided"})
        self.assertEqual(stage["operator"], {"kind": "linearized_llg", "include_demag": True})
        self.assertIsNone(stage["excitation"].get("spatial_profile"))
        self.assertAlmostEqual(stage["excitation"]["field_au_per_m"][2], 795.774715459, places=7)
        self.assertEqual(stage["frequencies_hz"]["values_hz"], [14.26e9])

    def test_cli_relaxed_equilibrium_request_survives_script_export(self):
        source = SCRIPT.format(selection="study.fem_magnetization_order(2)").replace(
            'equilibrium_source="provided"', 'equilibrium_source="relax"',
        )
        scene = build_scene_document_from_builder(export_builder_draft(self.load(source)))
        reloaded = self.load(render_scene_document_as_script(scene), "cli.py")
        relax, rf = (s.problem.to_ir(include_geometry_assets=False) for s in reloaded.stages)
        self.assertEqual(self.assert_order(relax, 2), self.assert_order(rf, 2))
        self.assertEqual(rf["study"]["equilibrium"], {"kind": "relaxed_initial_state"})

    def test_p2_rejects_gpu_auto_and_single_precision_overrides(self):
        source = SCRIPT.format(selection="study.fem_magnetization_order(2)")
        loaded = self.load(source)
        problem = loaded.stages[0].problem
        for kwargs in (
            {"runtime_device_override": "gpu"},
            {"runtime_device_override": "auto"},
            {"execution_precision": fm.ExecutionPrecision.SINGLE},
            {"requested_backend": fm.BackendTarget.FDM},
        ):
            with self.subTest(kwargs=kwargs):
                with self.assertRaisesRegex(ValueError, "fem_magnetization_order"):
                    problem.to_ir(include_geometry_assets=False, **kwargs)

    def test_explicit_cpu_profile_preserves_the_request_and_rejects_gpu(self):
        source = SCRIPT.format(selection="study.fem_magnetization_order(2)").replace(
            'study.engine("fem")\nstudy.device("cpu", precision="double")',
            'study.execution_profile(fm.ExecutionProfile("exec:ni", "1", '
            'defaults=fm.ExecutionOverrides(backend="fem", device="cpu", precision="double")))',
        )
        loaded = self.load(source)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        rendered = render_scene_document_as_script(scene)
        self.assertIn("study.execution_profile(", rendered)
        self.assertNotIn("study.device(", rendered)
        self.assertIn("study.fem_magnetization_order(2)", rendered)
        for stage in self.load(rendered, "profile.py").stages:
            self.assert_order(stage.problem.to_ir(include_geometry_assets=False), 2)
        for invalid in (
            source.replace('device="cpu"', 'device="gpu"'),
            source.replace('precision="double"', 'precision="single"'),
        ):
            with self.assertRaisesRegex(ValueError, "fem_magnetization_order"):
                self.load(invalid).problem.to_ir(include_geometry_assets=False)

    def test_invalid_order_is_never_coerced_or_replaced(self):
        scene = build_scene_document_from_builder(export_builder_draft(self.load(SCRIPT.format(selection=""))))
        for value in (0, 3, 1.5, 2.0, False, True, "2", None):
            with self.subTest(value=value):
                with self.assertRaisesRegex(ValueError, "fem_magnetization_order"):
                    fm.study("invalid").fem_magnetization_order(value)
                if value is not None:
                    scene["study"]["fem_magnetization_order"] = value
                    with self.assertRaisesRegex(ValueError, "fem_magnetization_order"):
                        render_scene_document_as_script(scene)

    def test_explicit_fdm_and_quadratic_geometry_conflicts_are_rejected(self):
        for order in (1, 2):
            source = SCRIPT.format(selection=f"study.fem_magnetization_order({order})")
            for case, invalid in enumerate((
                source.replace('engine("fem")', 'engine("fdm")'),
                source.replace("order=1", "order=2"),
            )):
                with self.subTest(order=order, case=case):
                    with self.assertRaisesRegex(ValueError, "fem_magnetization_order"):
                        self.load(invalid)
