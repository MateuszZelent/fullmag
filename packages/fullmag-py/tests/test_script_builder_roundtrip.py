from __future__ import annotations

import json
import textwrap
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Literal, get_args, get_origin, get_type_hints

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.script_builder.domains.outputs_monitors import (
    _requested_sampling_period_from_ir,
)


def _load_text(script: str, directory: Path, name: str = "problem.py"):
    path = directory / name
    path.write_text(textwrap.dedent(script), encoding="utf-8")
    return fm.load_problem_from_script(path, lightweight_assets=True)


_SCRIPT = """
import fullmag as fm

study = fm.study("drive-roundtrip")
study.engine("fem")
film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
study.antenna_object(fm.Box(20e-9, 40e-9, 5e-9), name="source-mask")

study.field_drives.add(fm.RegionalFieldDrive(
    id="global-sinc",
    name="Global sinc",
    target=fm.FieldTarget.global_domain(),
    amplitude_B_T=1e-3,
    direction=(0, 1, 0),
    spatial_profile=fm.UniformFieldProfile(),
    waveform=fm.SincPulse(cutoff_hz=20e9, t0=100e-12),
    time_origin="stage_local",
    activation=fm.DriveActivation.stage_ids(["excite"]),
))
study.field_drives.add(fm.RegionalFieldDrive(
    id="masked-pwl",
    name="Masked PWL",
    target=fm.FieldTarget.object("film"),
    amplitude_B_T=0.5e-3,
    direction=(0, 0, 1),
    spatial_profile=fm.GeometryMaskFieldProfile(
        object_id="source-mask",
        envelope=fm.SincFieldProfile(
            axis=(1, 0, 0), period_m=20e-9, center_m=0, width_m=40e-9, window="hann"
        ),
    ),
    waveform=fm.PiecewiseLinear([(0, 0), (1e-12, 1), (2e-12, 0)]),
    time_origin="absolute",
    activation=fm.DriveActivation.all_time_evolution(),
))
study.stages.add_relax(stage_id="relax", max_steps=2, dt=1e-15)
study.stages.add_run(stage_id="excite", until=4e-12)
"""


def _requested_layered_mesh(loaded: object) -> dict[str, object]:
    problem = loaded.stages[-1].problem  # type: ignore[attr-defined]
    per_geometry = problem.runtime_metadata["mesh_workflow"]["per_geometry"]
    return dict(per_geometry[0])


class LayeredMeshAuthoringRoundTripTests(unittest.TestCase):
    def _load_layered(self, root: Path, call: str, name: str) -> object:
        return _load_text(
            f"""
            import fullmag as fm

            study = fm.study("layered-roundtrip")
            study.engine("fem")
            film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.01
            {call}
            study.stages.add_run(stage_id="run", until=1e-12)
            """,
            root,
            name,
        )

    def test_prismatic_thin_film_preserves_requested_layered_mesh_ir(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded = self._load_layered(
                Path(tmp_dir),
                'film.mesh.thin_film(maximum_element_size=3e-9, layers=1, topology="prismatic", exact_layers=True, order=1)',
                "thin_film.py",
            )

        mesh = _requested_layered_mesh(loaded)
        self.assertEqual(mesh["topology"], "prismatic")
        self.assertEqual(mesh["sweep_direction"], "auto")
        self.assertEqual(mesh["element_family"], "prism")
        self.assertEqual(mesh["transition_policy"], "pyramid_to_tetrahedra")
        self.assertIs(mesh["exact_layer_count"], True)
        self.assertEqual(mesh["through_thickness_elements"], 1)

    def test_public_layered_mesh_enum_arguments_use_literal_types(self) -> None:
        thin_film_hints = get_type_hints(fm.world.GeometryMeshHandle.thin_film)
        swept_hints = get_type_hints(fm.world.GeometryMeshHandle.swept)

        topology_literal = next(
            argument
            for argument in get_args(thin_film_hints["topology"])
            if get_origin(argument) is Literal
        )
        transition_literal = next(
            argument
            for argument in get_args(thin_film_hints["transition"])
            if get_origin(argument) is Literal
        )
        self.assertIs(get_origin(topology_literal), Literal)
        self.assertEqual(
            set(get_args(topology_literal)),
            {"tetrahedral", "prismatic"},
        )
        self.assertIs(get_origin(transition_literal), Literal)
        self.assertEqual(
            set(get_args(transition_literal)),
            {"pyramid_to_tetrahedra", "pure_prism", "reject"},
        )
        self.assertIs(get_origin(swept_hints["distribution"]), Literal)
        self.assertEqual(
            set(get_args(swept_hints["distribution"])),
            {"fixed", "linear", "exponential"},
        )
        self.assertIs(get_origin(swept_hints["face_meshing"]), Literal)
        self.assertEqual(
            set(get_args(swept_hints["face_meshing"])),
            {"triangular", "quadrilateral"},
        )

        expected_direct_literals = {
            "topology": {"tetrahedral", "prismatic"},
            "through_thickness_distribution": {"fixed", "linear", "exponential"},
            "sweep_face_meshing": {"triangular", "quadrilateral"},
            "sweep_direction": {"auto", "x", "y", "z"},
            "element_family": {"prism", "hex"},
            "transition_policy": {"pyramid_to_tetrahedra", "pure_prism", "reject"},
        }
        for method in (
            fm.world.GeometryMeshHandle.__call__,
            fm.world.GeometryMeshHandle.configure,
        ):
            hints = get_type_hints(method)
            for argument, expected in expected_direct_literals.items():
                literal = next(
                    member
                    for member in get_args(hints[argument])
                    if get_origin(member) is Literal
                )
                self.assertEqual(set(get_args(literal)), expected)

    def test_ui_scene_exports_canonical_prismatic_python_and_round_trips_ir(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                'film.mesh.thin_film(layers=1, topology="prismatic", exact_layers=True, order=1)',
                "source.py",
            )
            expected = _requested_layered_mesh(loaded)
            scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded))))
            builder = build_builder_from_scene_document(scene)
            rendered = rewrite_loaded_problem_script(loaded, overrides=builder)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn(".mesh.thin_film(", rendered)
        self.assertIn('topology="prismatic"', rendered)
        self.assertIn("exact_layers=True", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), expected)

    def test_pure_prism_thin_film_round_trips_scene_python_and_ir(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                'film.mesh.thin_film(maximum_element_size=3e-9, layers=4, topology="prismatic", transition="pure_prism", exact_layers=True, order=1)',
                "pure_prism_source.py",
            )
            expected = _requested_layered_mesh(loaded)
            self.assertEqual(expected["transition_policy"], "pure_prism")
            self.assertEqual(expected["through_thickness_elements"], 4)
            scene = json.loads(
                json.dumps(build_scene_document_from_builder(export_builder_draft(loaded)))
            )
            builder = build_builder_from_scene_document(scene)
            rendered = rewrite_loaded_problem_script(loaded, overrides=builder)[
                "rendered_source"
            ]
            rewritten = _load_text(str(rendered), root, "pure_prism_rewritten.py")

        self.assertIn(".mesh.thin_film(", rendered)
        self.assertIn('topology="prismatic"', rendered)
        self.assertIn('transition="pure_prism"', rendered)
        self.assertIn("layers=4", rendered)
        self.assertIn("exact_layers=True", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), expected)

    def test_complete_ui_exact_prism_policy_round_trips_scene_python_and_ir(self) -> None:
        expected_policy = {
            "mesh_strategy": "swept_prism",
            "topology": "prismatic",
            "through_thickness_elements": 1,
            "through_thickness_distribution": "fixed",
            "through_thickness_element_ratio": 1.0,
            "through_thickness_symmetric": False,
            "sweep_face_meshing": "triangular",
            "sweep_direction": "auto",
            "element_family": "prism",
            "transition_policy": "pyramid_to_tetrahedra",
            "exact_layer_count": True,
            "order": 1,
        }
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                "film.mesh(maximum_element_size=3e-9)",
                "ui_exact_source.py",
            )
            builder = export_builder_draft(loaded)
            builder["geometries"][0]["mesh"].update(expected_policy)
            scene = build_scene_document_from_builder(builder)
            round_tripped_builder = build_builder_from_scene_document(scene)
            self.assertIs(
                round_tripped_builder["geometries"][0]["mesh"][
                    "through_thickness_symmetric"
                ],
                False,
            )
            rendered = rewrite_loaded_problem_script(
                loaded,
                overrides=round_tripped_builder,
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "ui_exact_rewritten.py")

        actual = _requested_layered_mesh(rewritten)
        self.assertIn("body.mesh(", rendered)
        self.assertIn('mesh_strategy="swept_prism"', rendered)
        self.assertIn('topology="prismatic"', rendered)
        for key, value in expected_policy.items():
            actual_value = (
                actual.get(key, False)
                if key == "through_thickness_symmetric"
                else actual[key]
            )
            self.assertEqual(actual_value, value, key)

    def test_ui_free_tetra_policy_round_trips_without_layered_intent(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                "film.mesh(maximum_element_size=3e-9)",
                "ui_tetra_source.py",
            )
            builder = export_builder_draft(loaded)
            mesh = builder["geometries"][0]["mesh"]
            for key in (
                "topology",
                "through_thickness_elements",
                "through_thickness_distribution",
                "through_thickness_element_ratio",
                "through_thickness_symmetric",
                "sweep_face_meshing",
                "sweep_direction",
                "element_family",
                "transition_policy",
                "exact_layer_count",
            ):
                mesh.pop(key, None)
            mesh.update({"mesh_strategy": "free_tetrahedral", "order": 1})
            scene = build_scene_document_from_builder(builder)
            round_tripped_builder = build_builder_from_scene_document(scene)
            rendered = rewrite_loaded_problem_script(
                loaded,
                overrides=round_tripped_builder,
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "ui_tetra_rewritten.py")

        actual = _requested_layered_mesh(rewritten)
        self.assertEqual(actual["mesh_strategy"], "free_tetrahedral")
        self.assertEqual(actual["order"], 1)
        for key in (
            "topology",
            "through_thickness_elements",
            "through_thickness_distribution",
            "through_thickness_element_ratio",
            "through_thickness_symmetric",
            "sweep_face_meshing",
            "sweep_direction",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        ):
            self.assertNotIn(key, actual)
        self.assertNotIn("topology=", rendered)

    def test_swept_defaults_and_prismatic_thin_film_lower_to_equivalent_hints(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            thin = self._load_layered(
                root,
                'film.mesh.thin_film(layers=1, topology="prismatic", order=1)',
                "thin.py",
            )
            swept = self._load_layered(root, "film.mesh.swept(elements=1)", "swept.py")

        keys = (
            "sweep_direction",
            "through_thickness_elements",
            "through_thickness_distribution",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        )
        thin_mesh = _requested_layered_mesh(thin)
        swept_mesh = _requested_layered_mesh(swept)
        self.assertEqual(
            {key: thin_mesh[key] for key in keys},
            {key: swept_mesh[key] for key in keys},
        )

    def test_legacy_thin_film_remains_tetrahedral_across_authoring_round_trip(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                "film.mesh.thin_film(maximum_element_size=3e-9, layers=1)",
                "legacy.py",
            )
            draft = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(draft)
            builder = build_builder_from_scene_document(scene)
            rendered = rewrite_loaded_problem_script(loaded, overrides=builder)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "legacy_rewritten.py")

        before = _requested_layered_mesh(loaded)
        after = _requested_layered_mesh(rewritten)
        self.assertEqual(
            before,
            {
                "geometry": "film",
                "mode": "custom",
                "hmax": 3e-9,
                "maximum_element_size": 3e-9,
                "hmin": 5e-9,
                "minimum_element_size": 5e-9,
                "interface_hmax": 3e-9,
                "interface_thickness": 3e-9,
                "transition_distance": 24e-9,
                "edge_hmax": 5e-9,
                "edge_thickness": 3e-9,
                "edge_transition_distance": 12e-9,
                "corner_hmax": 5e-9,
                "corner_extent": 3e-9,
                "corner_transition_distance": 12e-9,
                "mesh_strategy": "thin_film_tetrahedral",
                "through_thickness_elements": 1,
                "through_thickness_distribution": "fixed",
                "sweep_face_meshing": "triangular",
            },
        )
        self.assertEqual(after, before)
        self.assertNotIn("topology=", rendered)

    def test_scene_rewrite_rejects_non_integral_or_non_positive_layer_counts(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            thin_loaded = self._load_layered(
                root,
                'film.mesh.thin_film(layers=1, topology="prismatic")',
                "scene_thin.py",
            )
            swept_loaded = self._load_layered(
                root,
                "film.mesh.swept(elements=1)",
                "scene_swept.py",
            )

            for loaded in (thin_loaded, swept_loaded):
                for invalid in (True, 1.5, 0, -1):
                    with self.subTest(strategy=_requested_layered_mesh(loaded)["mesh_strategy"], invalid=invalid):
                        builder = export_builder_draft(loaded)
                        builder["geometries"][0]["mesh"]["through_thickness_elements"] = invalid
                        with self.assertRaises((TypeError, ValueError)):
                            rewrite_loaded_problem_script(loaded, overrides=builder)

    def test_extended_prismatic_exact_false_round_trips_without_early_rejection(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                'study.mode("extended"); film.mesh.thin_film(layers=1, topology="prismatic", exact_layers=False)',
                "extended.py",
            )
            builder = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(builder)
            rendered = rewrite_loaded_problem_script(loaded, overrides=builder)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "extended_rewritten.py")

        self.assertEqual(builder["requested_mode"], "extended")
        self.assertEqual(scene["study"]["requested_mode"], "extended")
        self.assertIs(_requested_layered_mesh(loaded)["exact_layer_count"], False)
        self.assertIn("exact_layers=False", rendered)
        self.assertIs(_requested_layered_mesh(rewritten)["exact_layer_count"], False)

    def test_prismatic_thin_film_with_generic_controls_preserves_typed_export(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                'film.mesh.thin_film(layers=2, topology="prismatic").configure(compute_quality=True, growth_rate=1.3, algorithm_3d=1)',
                "controlled.py",
            )
            before = _requested_layered_mesh(loaded)
            rendered = rewrite_loaded_problem_script(
                loaded, overrides=export_builder_draft(loaded)
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "controlled_rewritten.py")

        self.assertIn(".mesh(", rendered)
        self.assertIn(".thin_film(", rendered)
        self.assertIn('topology="prismatic"', rendered)
        self.assertIn("compute_quality=True", rendered)
        self.assertIn("growth_rate=1.3", rendered)
        self.assertIn("algorithm_3d=1", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), before)

    def test_prismatic_then_explicit_swept_direction_exports_swept_call(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                'film.mesh.thin_film(layers=1, topology="prismatic").swept(elements=2, sweep_direction="x", transition="reject")',
                "sequence.py",
            )
            rendered = rewrite_loaded_problem_script(
                loaded, overrides=export_builder_draft(loaded)
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "sequence_rewritten.py")

        self.assertIn(".swept(", rendered)
        self.assertIn('sweep_direction="x"', rendered)
        self.assertIn('transition="reject"', rendered)
        self.assertNotIn(".thin_film(", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), _requested_layered_mesh(loaded))

    def test_direct_prismatic_configure_round_trips_explicit_sweep_direction(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                """film.mesh.configure(
                    mesh_strategy="swept_prism",
                    topology="prismatic",
                    through_thickness_elements=1,
                    through_thickness_distribution="fixed",
                    sweep_face_meshing="triangular",
                    sweep_direction="x",
                    element_family="prism",
                    transition_policy="pyramid_to_tetrahedra",
                    exact_layer_count=True,
                    order=1,
                )""",
                "direct_configure.py",
            )
            before = _requested_layered_mesh(loaded)
            rendered = rewrite_loaded_problem_script(
                loaded, overrides=export_builder_draft(loaded)
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "direct_configure_rewritten.py")

        self.assertIn('topology="prismatic"', rendered)
        self.assertIn('sweep_direction="x"', rendered)
        self.assertIn('element_family="prism"', rendered)
        self.assertIn('transition_policy="pyramid_to_tetrahedra"', rendered)
        self.assertIn("exact_layer_count=True", rendered)
        self.assertNotIn(".thin_film(", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), before)

    def test_direct_prismatic_configure_round_trips_graded_symmetric_intent(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                """study.mode("extended"); film.mesh.configure(
                    mesh_strategy="swept_prism",
                    topology="prismatic",
                    through_thickness_elements=2,
                    through_thickness_distribution="fixed",
                    through_thickness_element_ratio=1.5,
                    through_thickness_symmetric=True,
                    sweep_face_meshing="triangular",
                    sweep_direction="auto",
                    element_family="prism",
                    transition_policy="pyramid_to_tetrahedra",
                    exact_layer_count=False,
                    order=1,
                )""",
                "direct_graded.py",
            )
            before = _requested_layered_mesh(loaded)
            rendered = rewrite_loaded_problem_script(
                loaded, overrides=export_builder_draft(loaded)
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "direct_graded_rewritten.py")

        self.assertIn("through_thickness_element_ratio=1.5", rendered)
        self.assertIn("through_thickness_symmetric=True", rendered)
        self.assertNotIn(".thin_film(", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), before)

    def test_direct_prismatic_configure_without_order_does_not_gain_order_on_export(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = self._load_layered(
                root,
                """film.mesh.configure(
                    mesh_strategy="swept_prism",
                    topology="prismatic",
                    through_thickness_elements=1,
                    through_thickness_distribution="fixed",
                    sweep_face_meshing="triangular",
                    sweep_direction="auto",
                    element_family="prism",
                    transition_policy="pyramid_to_tetrahedra",
                    exact_layer_count=True,
                )""",
                "direct_without_order.py",
            )
            before = _requested_layered_mesh(loaded)
            rendered = rewrite_loaded_problem_script(
                loaded, overrides=export_builder_draft(loaded)
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "direct_without_order_rewritten.py")

        self.assertNotIn(".thin_film(", rendered)
        self.assertEqual(_requested_layered_mesh(rewritten), before)


class ScriptBuilderEigenOutputRoundTripTests(unittest.TestCase):
    @staticmethod
    def _study_ir_by_stage(loaded):
        return [
            stage.problem.to_ir(include_geometry_assets=False)["study"]
            for stage in loaded.stages
        ]

    def test_explicit_dispersion_output_survives_pipeline_export_roundtrip(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("eigen-dispersion-pipeline-output")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.texture.uniform(1, 0, 0)
        study.save("spectrum")
        study.save("dispersion")
        study.stages.add_eigenmodes(
            stage_id="dispersion",
            count=4,
            bc=fm.FloquetBC(["x_faces"]),
            k_sampling=fm.KPath(
                points=[
                    fm.KPoint("Left", (-60.0e6, 0.0, 0.0)),
                    fm.KPoint("Right", (60.0e6, 0.0, 0.0)),
                ],
                samples_per_segment=[41],
            ),
        )
        study.clear_outputs()
        study.save("spectrum")
        study.stages.add_eigenmodes(
            stage_id="spectrum-only-path",
            count=4,
            bc=fm.FloquetBC(["x_faces"]),
            k_sampling=fm.KPath(
                points=[
                    fm.KPoint("Left", (-60.0e6, 0.0, 0.0)),
                    fm.KPoint("Right", (60.0e6, 0.0, 0.0)),
                ],
                samples_per_segment=[41],
            ),
        )
        """

        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "eigen_dispersion_pipeline.py")
            pipeline = loaded.study_pipeline_document()
            self.assertIsNotNone(pipeline)
            pipeline_payloads = [node["payload"] for node in pipeline["nodes"]]
            self.assertEqual(pipeline_payloads[0]["eigen_calculation_mode"], "dispersion_modal")
            self.assertNotIn("eigen_calculation_mode", pipeline_payloads[1])
            expected_k_path = "Left:-60000000,0,0; Right:60000000,0,0 | samples=41"
            self.assertEqual(pipeline_payloads[0]["eigen_k_path"], expected_k_path)
            stage_outputs = [
                [output["kind"] for output in stage["sampling"]["outputs"]]
                for stage in self._study_ir_by_stage(loaded)
            ]
            self.assertEqual(
                stage_outputs,
                [["eigen_spectrum", "dispersion_curve"], ["eigen_spectrum"]],
            )

            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            scene_payloads = [
                node["payload"] for node in scene["study"]["study_pipeline"]["nodes"]
            ]
            self.assertEqual(scene_payloads[0]["eigen_calculation_mode"], "dispersion_modal")
            self.assertEqual(scene_payloads[0]["eigen_k_path"], expected_k_path)
            self.assertNotIn("eigen_calculation_mode", scene_payloads[1])
            rendered_scene_script = render_scene_document_as_script(scene)
            self.assertEqual(rendered_scene_script.count('study.save("dispersion")'), 1)
            rewritten = _load_text(
                rendered_scene_script,
                root,
                "eigen_dispersion_pipeline_rewritten.py",
            )

        rewritten_payloads = [
            node["payload"] for node in rewritten.study_pipeline_document()["nodes"]
        ]
        self.assertEqual(rewritten_payloads[0]["eigen_calculation_mode"], "dispersion_modal")
        self.assertEqual(rewritten_payloads[0]["eigen_k_path"], expected_k_path)
        self.assertNotIn("eigen_calculation_mode", rewritten_payloads[1])
        self.assertEqual(
            self._study_ir_by_stage(rewritten),
            self._study_ir_by_stage(loaded),
        )

    def test_eigen_stage_output_selectors_do_not_leak_across_stages(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("eigen-stage-output-snapshots")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.texture.uniform(1, 0, 0)
        study.save("spectrum", spectrum_scope="global")
        study.save(
            "mode",
            field="mode_complex",
            indices=[0, 2],
            branches=[4],
            sample_indices=[0, 2],
            sample_labels=["Gamma", "X"],
        )
        study.stages.add_eigenmodes(
            stage_id="spectrum-and-mode",
            count=5,
            include_demag=False,
        )
        study.clear_outputs()
        study.save("dispersion", name="bands", include_branch_table=False)
        study.save(
            "diagnostics",
            include_tracking=False,
            include_overlaps=False,
        )
        study.stages.add_eigenmodes(
            stage_id="dispersion-and-diagnostics",
            count=4,
            include_demag=False,
        )
        """

        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "eigen_stages.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(rendered, root, "eigen_stages_rewritten.py")

        self.assertEqual(
            self._study_ir_by_stage(rewritten),
            self._study_ir_by_stage(loaded),
        )
        pipeline_payloads = [
            node["payload"] for node in loaded.study_pipeline_document()["nodes"]
        ]
        self.assertNotIn("eigen_calculation_mode", pipeline_payloads[0])
        self.assertNotIn("eigen_calculation_mode", pipeline_payloads[1])
        first_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="spectrum-and-mode"'
        )
        clear_before_second = rendered.index("study.clear_outputs()", first_stage)
        second_dispersion = rendered.index(
            'study.save("dispersion", name="bands", include_branch_table=False)',
            clear_before_second,
        )
        second_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="dispersion-and-diagnostics"',
            second_dispersion,
        )
        self.assertLess(first_stage, clear_before_second)
        self.assertLess(clear_before_second, second_dispersion)
        self.assertLess(second_dispersion, second_stage)

    def test_stage_output_snapshots_preserve_time_eigen_time_and_autosave_order(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("mixed-stage-output-snapshots")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.texture.uniform(1, 0, 0)
        study.save("m", every=1e-12)
        study.save("E_total", every=1e-12)
        study.stages.add_run(stage_id="initial-run", until=2e-12)
        study.save("spectrum", spectrum_scope="global")
        study.stages.add_eigenmodes(
            stage_id="modal-output",
            count=5,
            include_demag=False,
        )
        study.stages.autosave("m", every=2e-12, stage_id="resume-m-autosave")
        study.stages.add_run(stage_id="follow-up-run", until=2e-12)
        """

        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "mixed_stages.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(rendered, root, "mixed_stages_rewritten.py")

        self.assertEqual(
            self._study_ir_by_stage(rewritten),
            self._study_ir_by_stage(loaded),
        )
        initial_output = rendered.index('study.save("m", every=1e-12)')
        initial_run = rendered.index('study.stages.add_run(stage_id="initial-run"')
        eigen_output = rendered.index(
            'study.save("spectrum", spectrum_scope="global")'
        )
        eigen_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="modal-output"'
        )
        autosave_action = rendered.index(
            'study.stages.autosave("m", every=2e-12, stage_id="resume-m-autosave")'
        )
        follow_up = rendered.index(
            'study.stages.add_run(stage_id="follow-up-run"'
        )
        self.assertLess(initial_output, initial_run)
        self.assertLess(initial_run, eigen_output)
        self.assertLess(eigen_output, eigen_stage)
        self.assertLess(eigen_stage, autosave_action)
        self.assertLess(autosave_action, follow_up)

        expected_outputs_by_stage = [
            [
                {"kind": "field", "name": "m", "every_seconds": 1e-12},
                {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
            ],
            [
                {
                    "kind": "eigen_spectrum",
                    "quantity": "eigenfrequency",
                    "scope": "global",
                }
            ],
            [
                {"kind": "field", "name": "m", "every_seconds": 1e-12},
                {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
            ],
            [
                {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
                {"kind": "field", "name": "m", "every_seconds": 2e-12},
            ],
        ]
        expected_final_outputs = [
            {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
            {"kind": "field", "name": "m", "every_seconds": 2e-12},
        ]
        for candidate in (loaded, rewritten):
            self.assertEqual(
                [
                    stage.problem.study.to_ir()["sampling"]["outputs"]
                    for stage in candidate.stages
                ],
                expected_outputs_by_stage,
            )
            self.assertEqual(
                candidate.problem.study.to_ir()["sampling"]["outputs"],
                expected_final_outputs,
            )

    def test_disabling_all_autosave_outputs_resets_between_eigen_stages(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("eigen-stage-autosave-reset")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.texture.uniform(1, 0, 0)
        study.save("spectrum", spectrum_scope="global")
        study.stages.add_eigenmodes(
            stage_id="spectrum-before-reset",
            count=5,
            include_demag=False,
        )
        study.stages.autosave(enabled=False, stage_id="disable-all-outputs")
        study.save("mode", field="mode_complex", indices=[1])
        study.stages.add_eigenmodes(
            stage_id="mode-after-reset",
            count=4,
            include_demag=False,
        )
        """

        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "eigen_autosave_reset.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(
                rendered,
                root,
                "eigen_autosave_reset_rewritten.py",
            )

        self.assertEqual(
            self._study_ir_by_stage(rewritten),
            self._study_ir_by_stage(loaded),
        )
        first_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="spectrum-before-reset"'
        )
        disabled_action = rendered.index(
            'study.stages.autosave(enabled=False, stage_id="disable-all-outputs")'
        )
        second_output = rendered.index(
            'study.save("mode", field="mode_complex", indices=[1])',
            disabled_action,
        )
        second_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="mode-after-reset"',
            second_output,
        )
        self.assertLess(first_stage, disabled_action)
        self.assertLess(disabled_action, second_output)
        self.assertLess(second_output, second_stage)
        self.assertEqual(
            rendered.count('study.save("spectrum", spectrum_scope="global")'),
            1,
        )
        self.assertEqual(
            rendered.count('study.save("mode", field="mode_complex", indices=[1])'),
            1,
        )
        self.assertNotIn("study.clear_outputs()", rendered)

    def test_frequency_response_and_eigen_outputs_roundtrip_across_stages(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("frequency-and-eigen-output-families")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.texture.uniform(1, 0, 0)
        study.save_response("susceptibility_tensor")
        study.save("spectrum", spectrum_scope="global")
        study.stages.add_frequency_response(
            frequencies_hz=[1e9, 2e9],
            excitation_field_au_per_m=(0.0, 1.0, 0.0),
            include_demag=False,
        )
        study.save("mode", field="mode_complex", indices=[0, 2])
        study.stages.add_eigenmodes(
            stage_id="spectrum-and-mode",
            count=5,
            include_demag=False,
        )
        """

        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "frequency_eigen_outputs.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(
                rendered,
                root,
                "frequency_eigen_outputs_rewritten.py",
            )

        self.assertEqual(
            self._study_ir_by_stage(rewritten),
            self._study_ir_by_stage(loaded),
        )
        self.assertEqual(
            [
                output["kind"]
                for output in loaded.stages[0].problem.study.to_ir()["sampling"]["outputs"]
            ],
            ["frequency_response_output", "eigen_spectrum"],
        )
        self.assertEqual(
            [
                output["kind"]
                for output in loaded.stages[1].problem.study.to_ir()["sampling"]["outputs"]
            ],
            ["eigen_spectrum", "eigen_mode"],
        )
        response_output = rendered.index(
            'study.save_response("susceptibility_tensor")'
        )
        spectrum_output = rendered.index(
            'study.save("spectrum", spectrum_scope="global")'
        )
        response_stage = rendered.index(
            'study.stages.add_frequency_response(frequencies_hz=[1000000000, 2000000000]'
        )
        mode_output = rendered.index(
            'study.save("mode", field="mode_complex", indices=[0, 2])'
        )
        eigen_stage = rendered.index(
            'study.stages.add_eigenmodes(stage_id="spectrum-and-mode"'
        )
        self.assertLess(response_output, spectrum_output)
        self.assertLess(spectrum_output, response_stage)
        self.assertLess(response_stage, mode_output)
        self.assertLess(mode_output, eigen_stage)
        self.assertEqual(
            rendered.count('study.save_response("susceptibility_tensor")'),
            1,
        )
        self.assertEqual(
            rendered.count('study.save("spectrum", spectrum_scope="global")'),
            1,
        )
        self.assertEqual(
            rendered.count('study.save("mode", field="mode_complex", indices=[0, 2])'),
            1,
        )
        self.assertNotIn("study.clear_outputs()", rendered)


class ScriptBuilderRegionalDriveRoundTripTests(unittest.TestCase):
    def test_stage_autosave_does_not_leak_into_earlier_stage_outputs(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("ordered-stage-autosave")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_relax(
            stage_id="initial-relax",
            algorithm="projected_gradient_bb",
            max_steps=2,
        )
        study.stages.autosave("m", every=1e-12, stage_id="enable-m-output")
        study.stages.add_run(stage_id="sampled-run", until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        initial_stage = rendered.index("study.stages.add_relax(")
        autosave_action = rendered.index(
            'study.stages.autosave("m", every=1e-12, stage_id="enable-m-output")'
        )
        sampled_stage = rendered.index("study.stages.add_run(")
        self.assertLess(initial_stage, autosave_action)
        self.assertLess(autosave_action, sampled_stage)

        expected_later_outputs = [
            {"kind": "field", "name": "m", "every_seconds": 1e-12}
        ]
        expected_outputs_by_stage = [[], [], expected_later_outputs]
        for candidate in (loaded, rewritten):
            self.assertEqual(
                [
                    stage.problem.study.to_ir()["sampling"]["outputs"]
                    for stage in candidate.stages
                ],
                expected_outputs_by_stage,
            )
            self.assertEqual(
                candidate.problem.study.to_ir()["sampling"]["outputs"],
                expected_later_outputs,
            )

    def test_stage_autosave_roundtrips_for_relax_and_run(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("stage-autosave-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_relax(
            stage_id="relax",
            algorithm="projected_gradient_bb",
            max_steps=20,
        ).autosave(fm.StageAutosave(
            table=fm.TableAutosave(every_steps=10, quantities=["step", "mx"]),
            fields=[fm.FieldAutosave("m", every_steps=20)],
        ))
        study.stages.add_run(stage_id="run", until=2e-12).autosave(
            fm.StageAutosave(
                target="reversal",
                layout="separate",
                format="hdf5",
                table=fm.TableAutosave(t_sampl=1e-12, quantities=["step", "t", "mx"]),
                fields=[fm.FieldAutosave("m", every=2e-12)],
            )
        )
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn(".autosave(fm.StageAutosave(", rendered)
        self.assertIn('target="reversal"', rendered)
        self.assertIn('layout="separate"', rendered)
        self.assertIn('format="hdf5"', rendered)
        self.assertEqual(
            [node["payload"]["autosave"] for node in loaded.study_pipeline_document()["nodes"]],
            [node["payload"]["autosave"] for node in rewritten.study_pipeline_document()["nodes"]],
        )

    def test_txt_table_only_stage_autosave_roundtrips(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("txt-autosave-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        study.stages.add_run(stage_id="run", until=2e-12).autosave(
            fm.StageAutosave(
                target="table",
                layout="separate",
                format="txt",
                table=fm.TableAutosave(t_sampl=1e-12, quantities=["step", "t", "mx"]),
            )
        )
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertEqual(
            loaded.study_pipeline_document()["nodes"][0]["payload"]["autosave"],
            rewritten.study_pipeline_document()["nodes"][0]["payload"]["autosave"],
        )

    def test_relax_stage_table_autosave_roundtrips_as_fluent_chain(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("relax-table-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_relax(
            stage_id="relax",
            algorithm="projected_gradient_bb",
            max_steps=20,
        ).tableautosave(every_steps=10, quantities=["step", "mx"])
        study.stages.add_run(stage_id="after", until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn(
            ').tableautosave(every_steps=10, quantities=["step", "mx"])',
            rendered,
        )
        self.assertEqual(
            loaded.study_pipeline_document()["nodes"][0]["payload"]["table_autosave"],
            rewritten.study_pipeline_document()["nodes"][0]["payload"]["table_autosave"],
        )
        self.assertNotIn(
            "table_autosave",
            rewritten.study_pipeline_document()["nodes"][1]["payload"],
        )

    def test_planar_monitors_roundtrip_through_scene_and_canonical_python(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("planar-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.monitors.add_planar(
            monitor_id="plane",
            name="Plane",
            target=fm.MonitorTarget.object("film"),
            frame=fm.PlanarFrame.xy(
                position=0.0,
                extent=fm.PlanarExtent.target_bounds(padding=1e-9),
            ),
            operator=fm.PlaneSample(),
        )
        study.monitors.add_planar(
            monitor_id="slab",
            name="Slab",
            target=fm.MonitorTarget.magnetic_domain(),
            frame=fm.PlanarFrame.yz(
                position=2e-9,
                extent=fm.PlanarExtent.magnetic_domain(),
            ),
            operator=fm.SlabAverage(thickness=3e-9),
        )
        study.monitors.add_planar(
            monitor_id="depth",
            name="Depth",
            target=fm.MonitorTarget.domain(),
            frame=fm.PlanarFrame(
                origin=(0.0, 0.0, 0.0),
                normal=(1.0, 1.0, 1.0),
                u_axis=(1.0, -1.0, 0.0),
                extent=fm.PlanarExtent.universe(padding=2e-9),
            ),
            operator=fm.DepthProjection(
                reduction="thickness_integral",
                empty_policy="exclude_empty",
            ),
        )
        study.monitors.add_planar(
            monitor_id="surface",
            name="Surface",
            target=fm.MonitorTarget.object("film"),
            frame=fm.PlanarFrame.xz(
                position=0.0,
                extent=fm.PlanarExtent.explicit(
                    u=(-50e-9, 50e-9),
                    v=(-2.5e-9, 2.5e-9),
                ),
            ),
            operator=fm.SurfaceProjection(
                boundary=fm.SurfaceBoundary.object_boundary(),
                visibility_policy="frontmost",
            ),
        )
        study.stages.add_run(stage_id="run", until=1e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            draft = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(draft)
            builder = build_builder_from_scene_document(scene)
            rendered = rewrite_loaded_problem_script(
                loaded,
                overrides=builder,
            )["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        expected = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)[
            "planar_monitors"
        ]
        actual = rewritten.stages[-1].problem.to_ir(include_geometry_assets=False)[
            "planar_monitors"
        ]
        self.assertEqual(scene["monitors"]["planar"], expected)
        self.assertEqual(builder["planar_monitors"], expected)
        self.assertEqual(actual, expected)
        self.assertEqual(rendered.count("study.monitors.add_planar("), 4)
        self.assertNotIn('"quantity"', rendered)
        self.assertNotIn('"resolution"', rendered)

    def test_ui_planar_monitor_create_and_patch_roundtrip_to_canonical_python(self) -> None:
        script = """
        import fullmag as fm

        study = fm.study("ui-planar-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_run(stage_id="run", until=1e-12)
        """
        ui_fixture = json.loads(
            (Path(__file__).parent / "fixtures" / "planar_monitor_ui_roundtrip.json").read_text()
        )
        ui_created = ui_fixture["create"]
        ui_patched = ui_fixture["patch"]
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            scene["monitors"]["planar"] = [ui_created]
            created_source = rewrite_loaded_problem_script(
                loaded,
                overrides=build_builder_from_scene_document(scene),
            )["rendered_source"]
            created = _load_text(str(created_source), root, "created.py")

            patched_scene = build_scene_document_from_builder(export_builder_draft(created))
            patched_scene["monitors"]["planar"] = [ui_patched]
            patched_source = rewrite_loaded_problem_script(
                created,
                overrides=build_builder_from_scene_document(patched_scene),
            )["rendered_source"]
            patched = _load_text(str(patched_source), root, "patched.py")

        created_ir = created.stages[-1].problem.to_ir(include_geometry_assets=False)
        patched_ir = patched.stages[-1].problem.to_ir(include_geometry_assets=False)
        self.assertEqual(created_ir["planar_monitors"], [ui_created])
        self.assertEqual(patched_ir["planar_monitors"], [ui_patched])
        self.assertIn("study.monitors.add_planar(", created_source)
        self.assertIn('monitor_id="plane-1"', patched_source)
        self.assertIn("fm.PlaneSample()", patched_source)

    def test_add_field_drive_roundtrip_preserves_pipeline_order_without_global_leakage(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("ordered-drive")
        study.engine("fem")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_minimize(stage_id="relax", method="bb", max_steps=2)
        study.stages.add_field_drive(
            fm.RegionalFieldDrive(
                id="k0-sinc",
                name="K0 sinc",
                target=fm.FieldTarget.global_domain(),
                amplitude_B_T=1e-3,
                direction=(0, 1, 0),
                spatial_profile=fm.UniformFieldProfile(),
                waveform=fm.SincPulse(cutoff_hz=40e9, t0=50e-12),
                time_origin="stage_local",
            ),
            stage_id="add-antenna",
        )
        study.stages.add_run(stage_id="excite", until=2e-9)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertNotIn("study.field_drives.add(", rendered)
        relax_at = rendered.index('study.stages.add_relax(stage_id="relax"')
        add_at = rendered.index("study.stages.add_field_drive(")
        run_at = rendered.index('study.stages.add_run(stage_id="excite"')
        self.assertLess(relax_at, add_at)
        self.assertLess(add_at, run_at)
        self.assertEqual(
            [
                stage.action["kind"] if stage.action else stage.problem.study.to_ir()["kind"]
                for stage in rewritten.stages
            ],
            ["relaxation", "add_field_drive", "time_evolution"],
        )
        self.assertEqual(rewritten.stages[0].problem.field_drives, ())
        self.assertEqual(
            [drive.id for drive in rewritten.stages[2].problem.field_drives],
            ["k0-sinc"],
        )

    def test_remove_field_drive_roundtrip_preserves_drive_and_action_ids(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("remove-drive-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_field_drive(fm.RegionalFieldDrive(
            id="antenna", name="Antenna", target=fm.FieldTarget.global_domain(),
            amplitude_B_T=1e-3, direction=(0, 1, 0),
            spatial_profile=fm.UniformFieldProfile(), waveform=fm.Constant(),
        ), stage_id="add-antenna")
        study.stages.add_run(stage_id="driven", until=1e-12)
        study.stages.remove_field_drive("antenna", stage_id="remove-antenna")
        study.stages.add_run(stage_id="free", until=1e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn(
            'study.stages.remove_field_drive("antenna", stage_id="remove-antenna")',
            rendered,
        )
        self.assertEqual(rewritten.stages[2].action["drive_id"], "antenna")
        self.assertEqual(rewritten.stages[2].stage_id, "remove-antenna")
        self.assertEqual([drive.id for drive in rewritten.stages[1].problem.field_drives], ["antenna"])
        self.assertEqual(rewritten.stages[3].problem.field_drives, ())

    def test_independent_autosave_and_fft_stages_roundtrip_before_simple_run(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("sampling-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.tableautosave(
            5e-13,
            quantities=["time", "step", "mx", "my", "mz", "E_drive"],
            stage_id="table-on",
        )
        study.stages.autosave("m", every=2e-12, stage_id="autosave-m")
        study.stages.autosave("H_drive", every=5e-13, stage_id="autosave-drive")
        study.stages.fft_response("my", stage_id="analyse-k0")
        study.stages.add_run(stage_id="excite", until=2e-9)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn("study.stages.tableautosave(", rendered)
        self.assertIn('study.stages.autosave("m", every=2e-12', rendered)
        self.assertIn('study.stages.fft_response("my"', rendered)
        self.assertIn('study.stages.add_run(stage_id="excite", until=2e-09)', rendered)
        self.assertNotIn("table_autosave=", rendered)
        self.assertNotIn("outputs=[", rendered)
        self.assertNotIn("spin_wave_response=", rendered)
        before = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)
        after = rewritten.stages[-1].problem.to_ir(include_geometry_assets=False)
        self.assertEqual(before["study"]["sampling"], after["study"]["sampling"])
        self.assertEqual(
            before["problem_meta"]["runtime_metadata"]["spin_wave_response"],
            after["problem_meta"]["runtime_metadata"]["spin_wave_response"],
        )

    def test_relax_stage_table_autosave_roundtrips_without_leaking(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("relax-table-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_relax(
            stage_id="relax",
            algorithm="projected_gradient_bb",
            max_steps=20,
        ).tableautosave(
            every_steps=10,
            quantities=["step", "mx"],
            table_id="relax_metrics",
        )
        study.stages.add_run(stage_id="after", until=4e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn(
            ').tableautosave(every_steps=10, quantities=["step", "mx"], '
            'table_id="relax_metrics")',
            rendered,
        )
        self.assertEqual(
            rewritten.stages[0].table_autosave.to_ir(),
            loaded.stages[0].table_autosave.to_ir(),
        )
        self.assertIsNone(rewritten.stages[1].table_autosave)
        self.assertNotIn(
            "table_autosave",
            rewritten.pipeline_base_problem().study.to_ir()["sampling"],
        )

    def test_automatic_sampling_stages_roundtrip_as_literal_auto(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("auto-sampling-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.tableautosave("auto", quantities=["t", "mx"], stage_id="table-auto")
        study.stages.autosave("m", every="auto", stage_id="field-auto")
        study.stages.add_run(stage_id="excite", until=2e-9)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")

        self.assertIn('study.stages.tableautosave("auto"', rendered)
        self.assertIn('study.stages.autosave("m", every="auto"', rendered)
        before = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)
        after = rewritten.stages[-1].problem.to_ir(include_geometry_assets=False)
        self.assertEqual(before["study"]["sampling"], after["study"]["sampling"])

    def test_auto_sampling_export_ignores_resolved_cadence(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("auto-sampling-resolved")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.tableautosave("auto", stage_id="table-auto")
        study.stages.add_run(stage_id="excite", until=2e-9)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "source.py")
            loaded.stages[0].action["table_autosave"]["resolved_sample_period_s"] = 7.6923e-11
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]

        self.assertIn('study.stages.tableautosave("auto"', rendered)
        self.assertNotIn("7.6923e-11", rendered)

    def test_resolved_auto_output_ir_imports_as_requested_auto_intent(self) -> None:
        policy = {
            "kind": "auto_sinc_cutoff",
            "nyquist_guard_factor": 1.3,
        }
        for kind in ("field_resolved_auto", "scalar_resolved_auto"):
            with self.subTest(kind=kind):
                self.assertEqual(
                    _requested_sampling_period_from_ir(
                        {
                            "kind": kind,
                            "name": "m" if kind.startswith("field") else "mx",
                            "every_seconds": 7.6923e-11,
                            "requested_policy": policy,
                        },
                        "every_seconds",
                    ),
                    "auto",
                )

    def test_ordered_resolved_auto_outputs_rewrite_as_literal_auto(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("resolved-auto-output-roundtrip")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.autosave("m", every="auto", stage_id="field-auto")
        study.stages.autosave("mx", every="auto", stage_id="scalar-auto")
        study.stages.add_run(stage_id="excite", until=2e-9)
        """
        policy = {
            "kind": "auto_sinc_cutoff",
            "nyquist_guard_factor": 1.3,
        }
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(script, Path(tmp_dir), "source.py")
            for index, kind in enumerate(("field_resolved_auto", "scalar_resolved_auto")):
                output = loaded.stages[index].action["output"]
                output.clear()
                output.update(
                    {
                        "kind": kind,
                        "name": "m" if kind.startswith("field") else "mx",
                        "every_seconds": 7.6923e-11,
                        "requested_policy": policy,
                    }
                )
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]

        self.assertIn('study.stages.autosave("m", every="auto"', rendered)
        self.assertIn('study.stages.autosave("mx", every="auto"', rendered)
        self.assertNotIn("7.6923e-11", rendered)

    def test_resolved_auto_output_rejects_invalid_requested_policy(self) -> None:
        with self.assertRaisesRegex(ValueError, "unsupported automatic sampling period policy"):
            _requested_sampling_period_from_ir(
                {
                    "kind": "field_resolved_auto",
                    "name": "m",
                    "every_seconds": 7.6923e-11,
                    "requested_policy": {
                        "kind": "auto_sinc_cutoff",
                        "nyquist_guard_factor": 1.2,
                    },
                },
                "every_seconds",
            )

    def test_table_autosave_override_rejects_invalid_numeric_ir_cadence(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("invalid-imported-sampling")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.add_run(stage_id="run", until=2e-9)
        """
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(script, Path(tmp_dir), "source.py")
            for invalid in (0.0, -1e-12, float("nan"), float("inf"), "1e-12", True):
                with self.subTest(invalid=invalid):
                    with self.assertRaises(ValueError):
                        rewrite_loaded_problem_script(
                            loaded,
                            overrides={
                                "table_autosave": {
                                    "kind": "table_autosave",
                                    "sample_period_s": invalid,
                                }
                            },
                        )

    def test_ordered_sampling_stages_reject_invalid_numeric_ir_cadence(self) -> None:
        script = """
        import fullmag as fm
        study = fm.study("invalid-ordered-sampling")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.stages.tableautosave(1e-12, stage_id="table")
        study.stages.autosave("m", every=1e-12, stage_id="field")
        study.stages.add_run(stage_id="run", until=2e-9)
        """
        invalid_values = (0.0, -1e-12, float("nan"), float("inf"), "1e-12", True)
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            for stage_index, payload_key, cadence_key in (
                (0, "table_autosave", "sample_period_s"),
                (1, "output", "every_seconds"),
            ):
                for invalid in invalid_values:
                    with self.subTest(stage_index=stage_index, invalid=invalid):
                        loaded = _load_text(script, root, f"source-{stage_index}.py")
                        loaded.stages[stage_index].action[payload_key][cadence_key] = invalid
                        with self.assertRaises(ValueError):
                            rewrite_loaded_problem_script(loaded)

    def test_canonical_rewrite_preserves_drives_and_stage_ids(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(_SCRIPT, root, "source.py")
            before = loaded.problem.to_ir(include_geometry_assets=False)["field_drives"]
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "rewritten.py")
            after = rewritten.problem.to_ir(include_geometry_assets=False)["field_drives"]

        self.assertIn("study.field_drives.add(fm.RegionalFieldDrive(", rendered)
        self.assertIn('stage_id="relax"', rendered)
        self.assertIn('stage_id="excite"', rendered)
        self.assertEqual(before, after)
        self.assertEqual(
            [stage.stage_id for stage in rewritten.stages],
            ["relax", "excite"],
        )

    def test_scene_document_keeps_field_drives_as_typed_state(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(_SCRIPT, Path(tmp_dir))
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
        expected = loaded.problem.to_ir(include_geometry_assets=False)["field_drives"]
        self.assertEqual(scene["field_drives"]["drives"], expected)
        self.assertNotIn("field_drives", scene["current_modules"])

    def test_legacy_prescribed_mask_migrates_one_way(self) -> None:
        legacy = """
        import fullmag as fm
        study = fm.study("legacy-mask")
        film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        study.antenna_object(fm.Box(20e-9, 40e-9, 5e-9), name="source-mask")
        study.antenna_field_source(
            name="legacy-drive",
            model="prescribed_zeeman_mask",
            object="source-mask",
            B=1e-3,
            direction=(0, 1, 0),
            spatial_profile={"kind": "uniform"},
            waveform=fm.SincPulse(cutoff_hz=20e9, t0=100e-12),
        )
        study.stages.add_run(stage_id="excite", until=1e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(legacy, root)
            ir = loaded.problem.to_ir(include_geometry_assets=False)
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]

        self.assertEqual(ir["current_modules"], [])
        self.assertEqual(ir["field_drives"][0]["kind"], "regional")
        self.assertEqual(
            ir["field_drives"][0]["migration"],
            {"migrated_from": "prescribed_zeeman_mask"},
        )
        self.assertNotIn('model="prescribed_zeeman_mask"', rendered)
        self.assertIn("RegionalFieldDrive", rendered)

    def test_canonical_scene_roundtrip_json_is_idempotent(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(_SCRIPT, root, "first.py")
            first_scene = build_scene_document_from_builder(export_builder_draft(loaded))
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            loaded_again = _load_text(str(rendered), root, "second.py")
            second_scene = build_scene_document_from_builder(export_builder_draft(loaded_again))
        self.assertEqual(
            json.dumps(first_scene["field_drives"], sort_keys=True),
            json.dumps(second_scene["field_drives"], sort_keys=True),
        )

    def test_flat_thermal_noise_roundtrip_preserves_temperature_and_seed(self) -> None:
        script = """
        import fullmag as fm
        fm.engine("fdm")
        film = fm.geometry(fm.Box(40e-9, 20e-9, 5e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        fm.thermal_noise(300.0, seed=123)
        fm.run(1e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root, "thermal_source.py")
            rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
            rewritten = _load_text(str(rendered), root, "thermal_rewritten.py")

        before = loaded.problem.to_ir(include_geometry_assets=False)
        after = rewritten.problem.to_ir(include_geometry_assets=False)
        self.assertIn("fm.thermal_noise(temperature=300.0, seed=123)", rendered)
        self.assertEqual(after["temperature"], before["temperature"])
        self.assertEqual(after["energy_terms"], before["energy_terms"])

    def test_output_path_writes_copy_and_leaves_source_untouched(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(_SCRIPT, root, "source.py")
            source_path = root / "source.py"
            before = source_path.read_bytes()
            before_entries = {path.name for path in root.iterdir()}
            copy_path = root / "exports" / "source.canonical.py"
            result = rewrite_loaded_problem_script(loaded, output_path=copy_path)

            self.assertTrue(result["written"])
            self.assertEqual(result["script_path"], str(copy_path))
            self.assertNotIn("rendered_source", result)
            self.assertIn("study.field_drives.add(", copy_path.read_text(encoding="utf-8"))
            self.assertEqual(source_path.read_bytes(), before)
            self.assertEqual({path.name for path in root.iterdir()}, before_entries | {"exports"})
            with self.assertRaises(ValueError):
                rewrite_loaded_problem_script(loaded, write=True, output_path=copy_path)
            self.assertEqual(source_path.read_bytes(), before)


class AuxiliaryScriptOverrideRoundTripTests(unittest.TestCase):
    def test_layout_overrides_preserve_renamed_owner_without_magnetic_assignments(self) -> None:
        layouts = (
            "fm.CPWAntennaLayout(name='layout', length=2e-6, thickness=10e-9, "
            "conductivity=58e6, stations=("
            "fm.CPWWidthStation.symmetric(s=0, signal_width=200e-9, gap=50e-9, ground_width=300e-9), "
            "fm.CPWWidthStation(s=0.5, signal_width_m=80e-9, left_gap_m=40e-9, right_gap_m=60e-9, "
            "left_ground_width_m=200e-9, right_ground_width_m=400e-9), "
            "fm.CPWWidthStation.symmetric(s=1, signal_width=200e-9, gap=50e-9, ground_width=300e-9)), "
            "signal_part_id='trace', left_ground_part_id='left', right_ground_part_id='right', "
            "transform=fm.RigidTransform(translation=(1e-6, 0, 0)))",
            "fm.MicrostripAntennaLayout(name='layout', length=2e-6, thickness=10e-9, "
            "conductivity=58e6, return_width=500e-9, return_offset_m=30e-9, stations=("
            "fm.MicrostripWidthStation(s=0, signal_width=200e-9), "
            "fm.MicrostripWidthStation(s=0.5, signal_width=80e-9), "
            "fm.MicrostripWidthStation(s=1, signal_width=200e-9)), "
            "signal_part_id='trace', return_part_id='plane', "
            "transform=fm.RigidTransform(translation=(1e-6, 0, 0)))",
        )
        for layout in layouts:
            with self.subTest(layout=layout), TemporaryDirectory() as temporary:
                root = Path(temporary)
                loaded = _load_text(
                    "import fullmag as fm\nstudy = fm.study('auxiliary-export')\n"
                    "study.engine('fem')\n"
                    "film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name='film', object_id='film-id')\n"
                    "film.Ms = 800e3\nfilm.Aex = 13e-12\nfilm.alpha = 0.01\n"
                    f"study.antenna_object({layout}, name='antenna', object_id='immutable-owner')\n"
                    "study.stages.add_run(stage_id='run', until=1e-12)\n",
                    root,
                )
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                antenna = next(obj for obj in scene["objects"] if obj["id"] == "immutable-owner")
                antenna["name"] = "Renamed antenna"
                antenna["transform"]["translation"] = [0.0, 0.0, 50e-9]
                overrides = builder_overrides_from_scene_document(scene)
                expected = next(g for g in overrides["geometries"] if g["object_id"] == "immutable-owner")
                self.assertNotIn("material", expected)
                self.assertNotIn("magnetization", expected)
                source = render_loaded_problem_as_script(loaded, overrides=overrides)
                reloaded = _load_text(source, root, "exported.py")
                rebuilt = build_builder_from_scene_document(
                    build_scene_document_from_builder(export_builder_draft(reloaded))
                )
                actual = next(g for g in rebuilt["geometries"] if g["object_id"] == "immutable-owner")
                for key in ("object_id", "name", "role", "geometry_kind", "geometry_params"):
                    self.assertEqual(actual[key], expected[key], key)
                self.assertNotIn("material", actual)
                self.assertNotIn("magnetization", actual)
                self.assertNotIn("physics_stack", actual)
                self.assertEqual(len(reloaded.problem.magnets), 1)
                self.assertEqual(rebuilt["geometries"][0]["object_id"], "film-id")


_SCENE_BODY = """
f = study.geometry(fm.Box(size=(40e-9, 40e-9, 10e-9)), name="f")
f.Ms = 8e5
f.Aex = 1.3e-11
f.alpha = 0.5
f.m = fm.texture.uniform(1, 0, 0)
"""
# The scripts below indent their text by 16 spaces; keep one common margin.
_SCENE_BODY = textwrap.indent(_SCENE_BODY, " " * 16)


def _scene_round_trip(
    script: str, root: Path, *, drop_sampling: bool = False
) -> tuple[object, object, str]:
    """Script -> SceneDocument (as JSON) -> rendered script -> loaded again."""
    loaded = _load_text(script, root, "original.py")
    scene = json.loads(
        json.dumps(build_scene_document_from_builder(export_builder_draft(loaded)))
    )
    if drop_sampling:
        for stage in scene["study"]["stages"]:
            stage.pop("sampling", None)
    source = render_scene_document_as_script(scene)
    return loaded, _load_text(source, root, "rendered.py"), source


def _stage_study_ir(loaded: object) -> list[dict[str, object]]:
    return [
        stage.problem.study.to_ir()  # type: ignore[attr-defined]
        for stage in loaded.stages  # type: ignore[attr-defined]
        if stage.action is None
    ]


class SceneRoundTripFidelityTests(unittest.TestCase):
    """The scene renderer must reproduce the physics the original script means."""

    def test_region_mesh_policy_survives_scene_and_python_export(self) -> None:
        from fullmag.runtime.script_builder.render import render_domain_fragment

        script = 'import fullmag as fm\nstudy=fm.study("region-mesh")\nstudy.engine("fem")\n'
        script += textwrap.dedent(_SCENE_BODY)
        script += 'part = f.add_region("core", fm.Box(6e-9, 6e-9, 6e-9), realization_policy="conformal")\n'
        script += 'part.mesh(maximum_element_size=2e-9, minimum_element_size=5e-10, transition_distance=1e-9, order=1)\n'
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root)
            expected = loaded.problem.to_ir(include_geometry_assets=False)["object_regions"][0]
            self.assertEqual(expected["mesh_policy"]["maximum_element_size"], 2e-9)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            fragment = render_domain_fragment(
                "geometry_materials",
                {"objects": [{**scene["objects"][0], "material": {"Ms": 8e5, "Aex": 1.3e-11, "alpha": 0.5}}]},
                surface="study",
            )
            for route, source in (
                ("scene", render_scene_document_as_script(scene)),
                ("python", render_loaded_problem_as_script(loaded)),
                ("fragment", 'import fullmag as fm\nstudy=fm.study("region-mesh")\nstudy.engine("fem")\n' + fragment),
            ):
                with self.subTest(route=route):
                    restored = _load_text(source, root, route + ".py")
                    region = restored.problem.to_ir(include_geometry_assets=False)["object_regions"][0]
                    for field in ("region_id", "owner_object", "realization_policy", "mesh_policy"):
                        self.assertEqual(region.get(field), expected[field], field)

    def test_translate_node_and_owner_translation_round_trip_independently(self) -> None:
        inner_offset = [4e-9, 0.0, 0.0]
        node_offset = [0.0, 5e-9, 0.0]
        owner_offset = [0.0, 0.0, 2e-9]
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            script = (
                'import fullmag as fm\n'
                'study = fm.study("translate-owner-roundtrip")\n'
                'study.engine("fdm")\n'
                + textwrap.dedent(_SCENE_BODY)
                + "study.geometry_object("
                "fm.Box(20e-9, 10e-9, 5e-9, name='lead')"
                ".translate((4e-9, 0.0, 0.0))"
                ".translate((0.0, 5e-9, 0.0)), "
                "name='lead', type='conductor')\n"
            )
            loaded = _load_text(script, root, "source.py")
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            lead = next(obj for obj in scene["objects"] if obj["name"] == "lead")
            geometry_params = lead["geometry"]["geometry_params"]
            self.assertEqual(geometry_params["by"], node_offset)
            self.assertEqual(
                geometry_params["base"]["geometry_params"]["by"], inner_offset
            )
            self.assertEqual(lead["transform"]["translation"], [0, 0, 0])

            lead["transform"]["translation"] = owner_offset
            projected = build_builder_from_scene_document(scene)
            projected_lead = next(
                geometry
                for geometry in projected["geometries"]
                if geometry["object_id"] == lead["id"]
            )
            self.assertEqual(projected_lead["geometry_params"]["by"], node_offset)
            self.assertEqual(
                projected_lead["geometry_params"]["translation"], owner_offset
            )

            rendered_source = render_scene_document_as_script(scene)
            rendered = _load_text(rendered_source, root, "rendered.py")
            entries = rendered.problem.to_ir(include_geometry_assets=False)["geometry"]["entries"]
            translate_entry = next(
                entry for entry in entries if entry.get("kind") == "translate"
            )
            offsets = []
            current = translate_entry
            while isinstance(current, dict) and current.get("kind") == "translate":
                offsets.append(current["by"])
                current = current.get("base")
            self.assertEqual(offsets, [owner_offset, node_offset, inner_offset])

    def test_region_shape_center_and_cylinder_axis_survive_both_export_routes(self) -> None:
        shapes = [
            'fm.Box(size=(10e-9, 12e-9, 4e-9))',
            'fm.Cylinder(radius=3e-9, height=8e-9, axis=(1, 0, 0))',
            'fm.Sphere(radius=3e-9)',
        ]
        for shape in shapes:
            with self.subTest(shape=shape), TemporaryDirectory() as tmp_dir:
                root = Path(tmp_dir)
                script = 'import fullmag as fm\nstudy=fm.study("region-shape")\nstudy.engine("fdm")\n'
                script += textwrap.dedent(_SCENE_BODY)
                script += f'part = f.add_region("offset", {shape}.translate((8e-9, -2e-9, 1e-9)))\n'
                script += 'part.material.Ms = 400e3\n'
                loaded = _load_text(script, root)
                expected = loaded.problem.to_ir(include_geometry_assets=False)['object_regions'][0]['shape']
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                for route, source in [('python', render_loaded_problem_as_script(loaded)),
                                      ('scene', render_scene_document_as_script(scene))]:
                    actual = _load_text(source, root, route+'.py')
                    self.assertEqual(actual.problem.to_ir(include_geometry_assets=False)['object_regions'][0]['shape'], expected)

    def test_csg_region_shape_is_preserved_instead_of_becoming_a_box(self) -> None:
        script = 'import fullmag as fm\nstudy=fm.study("csg-region")\nstudy.engine("fdm")\n'
        script += textwrap.dedent(_SCENE_BODY)
        script += 'shape = {"kind": "csg", "expression": (fm.Box(size=(10e-9, 10e-9, 4e-9)) - fm.Sphere(2e-9)).to_ir()}\n'
        script += 'f.add_region("cut", shape).material.Ms = 400e3\n'
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root)
            expected = loaded.problem.to_ir(include_geometry_assets=False)['object_regions'][0]['shape']
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            for route, source in [('python', render_loaded_problem_as_script(loaded)),
                                  ('scene', render_scene_document_as_script(scene))]:
                actual = _load_text(source, root, route+'.py')
                self.assertEqual(actual.problem.to_ir(include_geometry_assets=False)['object_regions'][0]['shape'], expected)

    def test_bb_stage_does_not_inherit_global_llg_timestep_controls(self) -> None:
        for solver in (
            'study.solver(fix_dt=1e-14, integrator="heun")',
            'study.solver(dt_initial=1e-14, max_err=1e-6, integrator="rk23")',
        ):
            with self.subTest(solver=solver), TemporaryDirectory() as tmp_dir:
                loaded, rendered, source = _scene_round_trip(
                    'import fullmag as fm\nstudy = fm.study("bb-global-solver")\n'
                    'study.engine("fdm")\nstudy.cell(5e-9, 5e-9, 5e-9)\n'
                    + textwrap.dedent(_SCENE_BODY) + '\n' + solver + '\n'
                    'study.stages.add_relax(stage_id="bb", algorithm="projected_gradient_bb", '
                    'max_steps=5, tolA=1e-5)\n', Path(tmp_dir),
                )
                self.assertStagesAgree(rendered, loaded)
                self.assertIsNone(rendered.stages[0].problem.study.dynamics)
                solver_draft = export_builder_draft(rendered)['solver']
                if 'rk23' in solver:
                    self.assertEqual(solver_draft['integrator'], 'rk23')
                    self.assertAlmostEqual(float(solver_draft['dt_initial']) / 1e-14, 1.0)
                    self.assertAlmostEqual(float(solver_draft['max_err']) / 1e-6, 1.0)
                else:
                    self.assertAlmostEqual(float(solver_draft['fixed_timestep']) / 1e-14, 1.0)
                stage_lines = [line for line in source.splitlines() if 'study.stages.add_relax(' in line]
                self.assertEqual(len(stage_lines), 1)
                for key in ('dt=', 'solver=', 'max_err=', 'dt_initial=', 'dt_min='):
                    self.assertNotIn(key, stage_lines[0])

    def test_bb_explicit_stage_timestep_is_still_rejected(self) -> None:
        from fullmag.runtime.script_builder.domains.stages import _render_scene_stage_bootstrap
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            stage_lines = _render_scene_stage_bootstrap(
                {'kind': 'relax', 'algorithm': 'projected_gradient_bb',
                 'max_steps': 5, 'fixed_timestep': 1e-14},
                index=0, solver={}, magnet_vars={},
            )
            source = (
                'import fullmag as fm\nstudy = fm.study("invalid-bb-stage-time")\n'
                + textwrap.dedent(_SCENE_BODY) + '\n'
                + '\n'.join(stage_lines) + '\n'
            )
            with self.assertRaisesRegex(TypeError, "supported only for algorithm='llg_overdamped'"):
                _load_text(source, root, 'invalid.py')

    def assertStagesAgree(self, rendered: object, loaded: object) -> None:
        def close(a: object, b: object, path: str) -> None:
            if isinstance(a, dict) and isinstance(b, dict):
                self.assertEqual(sorted(a), sorted(b), path)
                for key in a:
                    close(a[key], b[key], f"{path}/{key}")
            elif isinstance(a, list) and isinstance(b, list):
                self.assertEqual(len(a), len(b), path)
                for index, (x, y) in enumerate(zip(a, b)):
                    close(x, y, f"{path}[{index}]")
            elif isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool):
                self.assertAlmostEqual(a / b if b else a, 1.0 if b else 0.0, places=9, msg=path)
            else:
                self.assertEqual(a, b, path)

        close(_stage_study_ir(rendered), _stage_study_ir(loaded), "stages")

    def test_adaptive_solver_is_not_combined_with_a_fixed_step(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("adaptive")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(integrator="rk45", max_err=1e-5, dt_initial=1e-15, dt_max=1e-11)
                study.stages.add_relax(
                    max_steps=10, tolT=1e-6, solver="rk45",
                    max_err=1e-5, dt_min=1e-16, dt_max=1e-11,
                )
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
        self.assertNotIn("fix_dt", source)
        self.assertStagesAgree(rendered, loaded)
        relax_dynamics = _stage_study_ir(rendered)[0]["dynamics"]
        self.assertIsNone(relax_dynamics["fixed_timestep"])  # type: ignore[index]

    def test_missing_fixed_step_is_not_invented(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("no_step")
                study.engine("fem")
                """
                + _SCENE_BODY
                + """
                study.stages.add_eigenmodes(count=3, include_demag=False)
                """,
                Path(tmp_dir),
            )
        self.assertNotIn("fix_dt", source)
        self.assertNotIn("dt=", source)
        self.assertStagesAgree(rendered, loaded)

    def test_custom_gamma_survives_the_scene(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("gamma")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13, g=2.115)
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
        self.assertIn("gamma=", source)
        original_gamma = _stage_study_ir(loaded)[0]["dynamics"]["gyromagnetic_ratio"]  # type: ignore[index]
        rendered_gamma = _stage_study_ir(rendered)[0]["dynamics"]["gyromagnetic_ratio"]  # type: ignore[index]
        self.assertAlmostEqual(rendered_gamma / original_gamma, 1.0, places=9)

    def test_default_gamma_is_not_written_out(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            _, _, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("default_gamma")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13)
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
        self.assertNotIn("gamma=", source)

    def test_run_eigenmode_and_frequency_stages_are_kept_in_order(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, _ = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("stages")
                study.engine("fem")
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13)
                study.stages.add_relax(stage_id="relax", max_steps=5, tolT=1e-6, dt=1e-13)
                study.stages.add_run(2e-11, stage_id="pulse")
                study.stages.add_frequency_response(
                    frequencies_hz=[1e9, 2e9], excitation_field_au_per_m=(0.0, 1.0, 0.0),
                    equilibrium_source="relax", magnetostatic_bc="open",
                )
                study.stages.add_eigenmodes(count=4, include_demag=False, equilibrium_source="relax")
                """,
                Path(tmp_dir),
            )
        original_kinds = [stage.problem.study.to_ir()["kind"] for stage in loaded.stages]  # type: ignore[attr-defined]
        rendered_kinds = [stage.problem.study.to_ir()["kind"] for stage in rendered.stages]  # type: ignore[attr-defined]
        self.assertEqual(rendered_kinds, original_kinds)
        self.assertEqual(len(rendered_kinds), 4)
        self.assertStagesAgree(rendered, loaded)
        self.assertEqual(
            [stage.default_until_seconds for stage in rendered.stages],  # type: ignore[attr-defined]
            [stage.default_until_seconds for stage in loaded.stages],  # type: ignore[attr-defined]
        )

    def test_hysteresis_stage_is_kept(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("hysteresis")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13)
                study.stages.add_hysteresis_sweep(
                    field_values_mT=[50.0, 0.0, -50.0],
                    orientation=fm.FieldOrientation.preset("in_plane_y"),
                    initial_protocol="as_authored",
                )
                """,
                Path(tmp_dir),
            )
        self.assertIn("add_hysteresis_sweep(", source)
        self.assertStagesAgree(rendered, loaded)

    def test_fdm_cell_with_editor_mesh_defaults_still_loads(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(
                """
                import fullmag as fm
                study = fm.study("cell_only")
                study.engine("auto")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13)
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
        for editor_default in ("size_factor", "size_from_curvature", "smoothing_steps"):
            self.assertNotIn(editor_default, source)
        self.assertStagesAgree(rendered, loaded)

    def test_fdm_lane_scene_has_no_demag_realization(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(
                """
                import fullmag as fm
                study = fm.study("fdm_demag")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.demag()
                study.solver(fix_dt=1e-13)
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
            draft = export_builder_draft(loaded)
        self.assertIsNone(draft["demag_realization"])

    def test_problem_with_fdm_cell_and_fem_controls_renders_loadable_script(self) -> None:
        script = """
        import fullmag as fm
        DEFAULT_UNTIL = 1e-11
        problem = fm.Problem(
            name="both_grids",
            magnets=[fm.Ferromagnet(
                name="track",
                geometry=fm.Box(size=(200e-9, 20e-9, 5e-9)),
                material=fm.Material(name="Py", Ms=8e5, A=1.3e-11, alpha=0.01),
                m0=fm.texture.uniform((1.0, 0.0, 0.0)),
            )],
            energy=[fm.Exchange(), fm.Zeeman(B=(0.0, 0.0, 0.1))],
            study=fm.TimeEvolution(
                dynamics=fm.LLG(fixed_timestep=1e-13),
                outputs=[fm.SaveScalar("E_total", every=1e-11)],
            ),
            discretization=fm.DiscretizationHints(
                fdm=fm.FDM(cell=(2e-9, 2e-9, 1e-9)),
                fem=fm.FEM(order=1, maximum_element_size=2e-9),
            ),
        )
        """
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(script, Path(tmp_dir))
        self.assertIn("study.cell(", source)
        self.assertNotIn("cell_size=(2e-09, 2e-09, 1e-09)", source)
        before = loaded.problem.to_ir(include_geometry_assets=False)
        after = rendered.problem.to_ir(include_geometry_assets=False)
        self.assertEqual(before["study"]["sampling"], after["study"]["sampling"])
        self.assertEqual(
            after["backend_policy"]["discretization_hints"],
            before["backend_policy"]["discretization_hints"],
        )

    def test_boolean_geometry_round_trips_through_the_scene(self) -> None:
        for expression in (
            "fm.Box(size=(100e-9, 100e-9, 10e-9)) - fm.Cylinder(radius=15e-9, height=10e-9)",
            "fm.Box(size=(100e-9, 40e-9, 10e-9)) + fm.Box(size=(40e-9, 100e-9, 10e-9))",
            "fm.Box(size=(100e-9, 40e-9, 10e-9)) & fm.Cylinder(radius=30e-9, height=10e-9)",
        ):
            with self.subTest(expression=expression):
                with TemporaryDirectory() as tmp_dir:
                    loaded, rendered, source = _scene_round_trip(
                        f"""
                        import fullmag as fm
                        study = fm.study("csg")
                        study.engine("fdm")
                        study.cell(5e-9, 5e-9, 5e-9)
                        f = study.geometry({expression}, name="f")
                        f.Ms = 8e5
                        f.Aex = 1.3e-11
                        f.alpha = 0.5
                        f.m = fm.texture.uniform(1, 0, 0)
                        study.solver(fix_dt=1e-13)
                        study.stages.add_run(1e-11)
                        """,
                        Path(tmp_dir),
                    )
                self.assertNotIn("does not support", source)
                before = loaded.problem.to_ir(include_geometry_assets=False)
                after = rendered.problem.to_ir(include_geometry_assets=False)

                def without_names(value: object) -> object:
                    if isinstance(value, dict):
                        return {k: without_names(v) for k, v in value.items() if k != "name"}
                    if isinstance(value, list):
                        return [without_names(item) for item in value]
                    return value

                self.assertEqual(
                    without_names(after["geometry"]["entries"]),
                    without_names(before["geometry"]["entries"]),
                )

    def test_unknown_stage_kind_fails_instead_of_being_dropped(self) -> None:
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(
                """
                import fullmag as fm
                study = fm.study("unknown_stage")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                """
                + _SCENE_BODY
                + """
                study.solver(fix_dt=1e-13)
                study.stages.add_run(1e-11)
                """,
                Path(tmp_dir),
            )
            scene = json.loads(
                json.dumps(build_scene_document_from_builder(export_builder_draft(loaded)))
            )
        for canonical in (False, True):
            with self.subTest(canonical=canonical):
                invalid = json.loads(json.dumps(scene))
                if canonical:
                    invalid["study"]["study_pipeline"]["nodes"][0]["stage_kind"] = "teleport"
                else:
                    invalid["study"]["study_pipeline"] = None
                    invalid["study"]["stages"][0]["kind"] = "teleport"
                with self.assertRaisesRegex(ValueError, "stage kind 'teleport' cannot be captured"):
                    render_scene_document_as_script(invalid)

    def test_run_sampling_changes_preserve_outputs_without_extra_stages(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('sampling')\nstudy.engine('fdm')\nstudy.cell(5e-9,5e-9,5e-9)\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += """
study.save('m', every=2e-12)
study.save('E_total', every=3e-12)
study.snapshot(f, 'mz', every=4e-12)
study.stages.add_run(stage_id='first', until=1e-11)
study.clear_outputs()
study.save('H_ant', every='auto')
study.stages.add_run(stage_id='second', until=2e-11)
study.clear_outputs()
study.stages.add_run(stage_id='third', until=1e-11)
"""
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, source = _scene_round_trip(script, Path(tmp_dir))
        self.assertEqual([stage.stage_id for stage in rendered.stages], ['first', 'second', 'third'])
        self.assertEqual(
            [stage.problem.study.to_ir()['sampling'] for stage in loaded.stages],
            [stage.problem.study.to_ir()['sampling'] for stage in rendered.stages],
        )
        self.assertIn('every="auto"', source)

    def test_canonical_grouped_run_sampling_rejects_unknown_fields(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('sampling')\nstudy.engine('fdm')\nstudy.cell(5e-9,5e-9,5e-9)\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += "study.save('m', every=2e-12)\nstudy.stages.add_run(stage_id='run', until=1e-11)\n"
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(script, Path(tmp_dir))
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            node = scene['study']['study_pipeline']['nodes'][0]
            scene['study']['study_pipeline']['nodes'] = [dict(id='group', node_kind='group', enabled=True, children=[node])]
            scene['study']['stages'] = []
            source = render_scene_document_as_script(scene)
            rendered = _load_text(source, Path(tmp_dir), 'group.py')
            self.assertEqual(loaded.stages[0].problem.study.to_ir()['sampling'], rendered.stages[0].problem.study.to_ir()['sampling'])
            node['payload']['sampling']['unsupported'] = 1
            with self.assertRaisesRegex(ValueError, 'run_sampling_unrendered_fields: unsupported'):
                render_scene_document_as_script(scene)

    def test_captured_runs_keep_distinct_adaptive_policies_after_duration_edit(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('adaptive-runs')\nstudy.engine('fdm')\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += """
study.solver(integrator='rk45', max_err=1e-5, dt_initial=1e-14, dt_max=1e-12)
study.stages.add_run(stage_id='first', until=1e-11)
study.solver(integrator='rk45', max_err=1e-7, dt_initial=2e-15, dt_max=2e-13)
study.stages.add_run(stage_id='second', until=2e-11)
"""
        with TemporaryDirectory() as tmp_dir:
            root = Path(tmp_dir)
            loaded = _load_text(script, root)
            expected = [stage.problem.study.dynamics.to_ir()['adaptive_timestep'] for stage in loaded.stages]
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            nodes = scene['study']['study_pipeline']['nodes']
            self.assertNotEqual(expected[0], expected[1])
            self.assertEqual([node['payload']['adaptive_timestep'] for node in nodes], expected)
            nodes[1]['payload']['until_seconds'] = '3e-11'
            rewritten = _load_text(render_scene_document_as_script(scene), root, 'rewritten.py')
            self.assertEqual([stage.problem.study.dynamics.to_ir()['adaptive_timestep'] for stage in rewritten.stages], expected)
            self.assertEqual(rewritten.stages[1].default_until_seconds, 3e-11)
            for invalid in ['invalid', True, [], {'atol': -1}]:
                broken = json.loads(json.dumps(scene))
                broken['study']['study_pipeline']['nodes'][0]['payload']['adaptive_timestep'] = invalid
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    render_scene_document_as_script(broken)
            for key, invalid in [('dt_initial', True), ('dt_max', 'invalid'), ('atol', float('nan')), ('unknown_control', 1)]:
                broken = json.loads(json.dumps(scene))
                broken['study']['study_pipeline']['nodes'][0]['payload']['adaptive_timestep'][key] = invalid
                with self.subTest(key=key), self.assertRaises(ValueError):
                    render_scene_document_as_script(broken)
            cleared = json.loads(json.dumps(scene))
            payload = cleared['study']['study_pipeline']['nodes'][1]['payload']
            payload.update(integrator='rk4', fixed_timestep='', adaptive_timestep=None)
            # The public solver preserves omitted controls; clearing to an
            # unspecified RK4 step cannot be represented after an adaptive Run.
            with self.assertRaises(ValueError):
                render_scene_document_as_script(cleared)
            payload['fixed_timestep'] = '2e-15'
            actual = _load_text(render_scene_document_as_script(cleared), root, 'cleared.py')
            self.assertIsNone(actual.stages[1].problem.study.dynamics.adaptive_timestep)
            self.assertEqual(actual.stages[1].problem.study.dynamics.fixed_timestep, 2e-15)

    def test_captured_run_preserves_all_advanced_adaptive_controls(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('advanced-runs')\nstudy.engine('fdm')\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += """
study.solver(integrator='rk45', adaptive_timestep=fm.AdaptiveTimestep(
    atol=1e-7, rtol=1e-3, dt_initial=1e-15, dt_min=1e-18, dt_max=1e-12,
    safety=.8, growth_limit=1.5, shrink_limit=.25, max_spin_rotation=.2, norm_tolerance=1e-4))
study.stages.add_run(stage_id='advanced', until=1e-11)
study.solver(integrator='rk45', max_err=1e-5, dt_initial=2e-15, dt_max=2e-13)
study.stages.add_run(stage_id='maximum-error', until=2e-11)
"""
        with TemporaryDirectory() as tmp_dir:
            loaded, rewritten, _ = _scene_round_trip(script, Path(tmp_dir))
            self.assertEqual(_stage_study_ir(loaded), _stage_study_ir(rewritten))

    def test_captured_run_tables_roundtrip_with_cadence_expressions_and_ids(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('run-tables')\nstudy.engine('fdm')\nstudy.cell(5e-9,5e-9,5e-9)\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += """
study.tableautosave(2e-12, quantities=['t', 'mx'], table_id='first-table')
study.tableadd('mx+my')
study.stages.add_run(stage_id='first', until=1e-11)
study.tableautosave(3e-12, quantities=['t', 'mz'], table_id='second-table')
study.stages.add_run(stage_id='second', until=2e-11)
"""
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, _ = _scene_round_trip(script, Path(tmp_dir))
            self.assertEqual([s.stage_id for s in rendered.stages], ['first', 'second'])
            self.assertEqual(_stage_study_ir(loaded), _stage_study_ir(rendered))
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            table = scene['study']['study_pipeline']['nodes'][0]['payload']['sampling']['table_autosave']
            for key, invalid in [('quantities', 'mx'), ('expressions', 'mx+my'), ('table_id', False), ('every_steps', True), ('every_steps', '2')]:
                with self.subTest(key=key):
                    broken = json.loads(json.dumps(scene))
                    broken['study']['study_pipeline']['nodes'][0]['payload']['sampling']['table_autosave'][key] = invalid
                    with self.assertRaises(ValueError):
                        render_scene_document_as_script(broken)
            table['unsupported'] = True
            with self.assertRaisesRegex(ValueError, 'run_table_autosave_unrendered_fields: unsupported'):
                render_scene_document_as_script(scene)

    def test_run_table_can_be_cleared_without_an_extra_authored_stage(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('clear-run-table')\nstudy.engine('fdm')\nstudy.cell(5e-9,5e-9,5e-9)\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += """
study.tableautosave(2e-12, quantities=['t', 'mx'])
study.stages.add_run(stage_id='first', until=1e-11)
study.tableautosave(enabled=False)
study.stages.add_run(stage_id='second', until=2e-11)
"""
        with TemporaryDirectory() as tmp_dir:
            loaded, rendered, _ = _scene_round_trip(script, Path(tmp_dir))
            self.assertEqual([s.stage_id for s in rendered.stages], ['first', 'second'])
            self.assertEqual(_stage_study_ir(loaded), _stage_study_ir(rendered))
            self.assertNotIn('table_autosave', _stage_study_ir(rendered)[1]['sampling'])
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            second = scene['study']['study_pipeline']['nodes'][1]['payload']['sampling']
            second['table_autosave'] = None
            explicit_null = _load_text(render_scene_document_as_script(scene), Path(tmp_dir), 'null.py')
            self.assertEqual(_stage_study_ir(loaded), _stage_study_ir(explicit_null))

    def test_disabled_flat_and_study_tables_reject_conflicting_configuration(self) -> None:
        study = fm.study('table-disabled-validation')
        for configure in (fm.tableautosave, study.tableautosave):
            with self.assertRaises(TypeError):
                configure(enabled='false')
            for fields in [dict(every=1e-12), dict(every_steps=2), dict(quantities=['mx']), dict(table_id='other')]:
                with self.subTest(fields=fields), self.assertRaises(ValueError):
                    configure(enabled=False, **fields)

    def test_canonical_run_resolved_sampling_preserves_requested_auto(self) -> None:
        script = "import fullmag as fm\nstudy=fm.study('sampling')\nstudy.engine('fdm')\nstudy.cell(5e-9,5e-9,5e-9)\n"
        script += textwrap.dedent(_SCENE_BODY)
        script += "study.stages.add_run(stage_id='run', until=1e-11)\n"
        with TemporaryDirectory() as tmp_dir:
            loaded = _load_text(script, Path(tmp_dir))
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            node = scene['study']['study_pipeline']['nodes'][0]
            node['payload']['sampling'] = {'outputs': [
                dict(kind=kind, name=name, every_seconds=7.6923e-11, requested_policy=dict(kind='auto_sinc_cutoff', nyquist_guard_factor=1.3))
                for kind, name in [('field_resolved_auto', 'm'), ('scalar_resolved_auto', 'mx')]
            ]}
            source = render_scene_document_as_script(scene)
            rendered = _load_text(source, Path(tmp_dir), 'resolved.py')
        self.assertEqual([output['kind'] for output in rendered.stages[0].problem.study.to_ir()['sampling']['outputs']], ['field_auto', 'scalar_auto'])
        self.assertIn('study.save("m", every="auto")', source)
        self.assertIn('study.save("mx", every="auto")', source)


class ClosedLoopNonmagneticRoundTripTests(unittest.TestCase):
    def test_original_full_3d_circuit_survives_both_export_routes(self) -> None:
        source = Path(__file__).resolve().parents[3] / "examples/fem_antenna_closed_loop_nonmagnetic.py"
        loaded = fm.load_problem_from_script(source, lightweight_assets=True)
        expected = loaded.problem.to_ir(include_geometry_assets=False, source_root=source.parent)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        nodes = scene["study"]["study_pipeline"]["nodes"]
        self.assertEqual(len(nodes), len(loaded.stages))
        for stage, node in zip(loaded.stages, nodes):
            for key in ("interactive_session_requested", "wait_for_solve"):
                self.assertIs(node["payload"][key], stage.problem.runtime_metadata.get(key, False))
        scripts = {
            "python": render_loaded_problem_as_script(loaded),
            "scene_document": render_scene_document_as_script(scene),
        }
        with TemporaryDirectory() as tmp_dir:
            for route, script in scripts.items():
                with self.subTest(route=route):
                    replay = _load_text(script, Path(tmp_dir), f"{route}.py")
                    actual = replay.problem.to_ir(include_geometry_assets=False, source_root=source.parent)
                    for key in (
                        "current_modules", "antenna_port_modes", "antenna_field_solve_stages",
                        "geometry", "backend_policy", "validation_profile",
                    ):
                        self.assertIn(key, expected)
                        self.assertIn(key, actual)
                        self.assertEqual(expected[key], actual[key], key)
                    self.assertEqual(loaded.problem.discretization, replay.problem.discretization)
                    self.assertFalse(replay.problem.magnets)
                    self.assertIn("closed_loop=True", script)
                    self.assertIn("fm.AntennaSourceCutRt0(", script)
                    self.assertNotIn("add_run(", script)
                    self.assertNotIn("add_relax(", script)


if __name__ == "__main__":
    unittest.main()
