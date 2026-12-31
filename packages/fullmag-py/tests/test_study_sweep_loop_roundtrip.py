from __future__ import annotations

import ast
import copy
import json
import math
import textwrap
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    authoring_doc_from_scene_document,
    build_script_plan,
    export_builder_draft,
    materialize_loaded_problem,
    render_scene_document_as_script,
    render_script_plan,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.static_field_probe import MU_0


def _load(script_body: str):
    with TemporaryDirectory() as tmp_dir:
        path = Path(tmp_dir) / "sweep_study.py"
        path.write_text(textwrap.dedent(script_body), encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)


_PREAMBLE = """
import fullmag as fm
study = fm.study("yig-sweep-study")
study.engine("fem")
film = study.geometry(fm.Box(100e-9, 100e-9, 10e-9), name="film")
film.Ms = 140e3
film.Aex = 3.5e-12
film.alpha = 1e-4
film.m = fm.texture.uniform(1, 0, 0)
"""


class StudySweepLoopRoundTripTests(unittest.TestCase):
    def test_field_map_example_keeps_per_visit_pin_before_stage_snapshot(self) -> None:
        example = Path(__file__).resolve().parents[3] / "examples/fem_fmr_field_map.py"
        scene = build_scene_document_from_builder(export_builder_draft(_load(example.read_text())))
        sweep = scene["study"]["study_pipeline"]["nodes"][0]
        self.assertEqual(sweep["state_policy"]["kind"], "pipelined_continuation")
        grid = [1e9 + j * 10e6 for j in range(301)]
        previous = None
        for row, field_t in enumerate((0.030, 0.029)):
            self.assertAlmostEqual(sweep["axes"][0]["values_si"][row] * MU_0, field_t)
            current = {
                "kind": "pinned_artifact", "artifact_id": f"relax-{row}",
                "content_sha256": ("ab"[row]) * 64,
            }
            received = []
            for stage_kind, frequencies in (("relax", None), ("rf", grid[:151]), ("rf", grid[151:])):
                case = copy.deepcopy(scene)
                study = case["study"]
                study["external_field"] = [field_t, 0, 0]
                study["stages"] = []
                stage = copy.deepcopy(sweep["children"][1 if stage_kind == "relax" else 2])
                study["study_pipeline"] = {"version": "study_pipeline.v1", "nodes": [stage]}
                if frequencies is not None:
                    stage["payload"]["frequency_values_hz"] = frequencies
                    stage["payload"]["frequency_equilibrium_source"] = "provided"
                    stage["payload"].pop("frequency_equilibrium_artifact", None)
                pin = previous if stage_kind == "relax" else current
                metadata = {"stage": stage_kind, "relax_handoff": pin}
                source = render_scene_document_as_script(case, include_authored_stages=True)
                self.assertRegex(source, r"study\.build_(?:domain_)?mesh\(\)")
                wrapper = (
                    "import fullmag as _fm\n"
                    f"_fm.runtime_metadata('fmr_map', {metadata!r})\n"
                    f"exec(compile({source!r}, 'shard_scene.py', 'exec'), globals())"
                )
                captured = _load(wrapper)
                self.assertEqual(captured.study_pipeline_document()["version"], "study_pipeline.v1")
                (loaded_stage,) = captured.stages
                ir = loaded_stage.to_ir(
                    requested_backend="fem", execution_mode="strict", execution_precision="double",
                    include_geometry_assets=False, script_source=wrapper,
                )
                self.assertEqual(ir["problem_meta"]["runtime_metadata"]["fmr_map"], metadata)
                zeeman = next(t for t in ir["energy_terms"] if t["kind"] == "zeeman")
                self.assertEqual(zeeman["B"], [field_t, 0, 0])
                if frequencies is not None:
                    self.assertEqual(ir["study"]["equilibrium"], {"kind": "provided"})
                    received.extend(ir["study"]["frequencies_hz"]["values_hz"])
            self.assertEqual(received, grid)
            previous = current

    def test_descending_field_sweep_preserves_declared_order_and_si_precision_across_roundtrip(
        self,
    ) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "sweep_bias_field_scan",
    axes=[fm.SweepAxis("B_ext_x", fm.linspace(0.30, -0.30, 31), unit="T")],
    state_policy="independent",
    label="Bias Field B_x [300 -> -300 mT]",
) as sw:
    study.b_ext(sw.B_ext_x, 2e-3, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )

        pipeline = loaded.study_pipeline_document()
        self.assertIsNotNone(pipeline)
        assert pipeline is not None
        self.assertEqual(pipeline["version"], "study_pipeline.v3")
        self.assertEqual(len(pipeline["nodes"]), 1)

        sweep_node = pipeline["nodes"][0]
        self.assertEqual(sweep_node["node_kind"], "sweep")
        self.assertEqual(sweep_node["id"], "sweep_bias_field_scan")
        self.assertEqual(sweep_node["label"], "Bias Field B_x [300 -> -300 mT]")
        self.assertTrue(sweep_node["enabled"])
        self.assertEqual(sweep_node["combinator"], "product")
        self.assertEqual(
            sweep_node["state_policy"],
            {"kind": "independent", "seed": {"kind": "authored_initial_state"}},
        )

        axis = sweep_node["axes"][0]
        self.assertEqual(axis["name"], "B_ext_x")
        self.assertEqual(axis["target_path"], "interactions.zeeman.field_a_per_m[0]")
        self.assertEqual(axis["si_unit"], "A/m")
        self.assertEqual(axis["display_unit"], "T")
        self.assertEqual(axis["generator"]["kind"], "linspace")
        self.assertEqual(axis["generator"]["count"], 31)
        self.assertEqual(axis["generator"]["start_si"], 0.30 / MU_0)
        self.assertEqual(axis["generator"]["stop_si"], -0.30 / MU_0)

        values_si = axis["values_si"]
        self.assertEqual(len(values_si), 31)
        self.assertGreater(values_si[0], values_si[-1])
        self.assertEqual(values_si[0], 0.30 / MU_0)
        self.assertEqual(values_si[-1], -0.30 / MU_0)
        self.assertTrue(all(values_si[i] > values_si[i + 1] for i in range(len(values_si) - 1)))

        set_field_node, relax_node = sweep_node["children"]
        self.assertEqual(set_field_node["node_kind"], "primitive")
        self.assertEqual(set_field_node["stage_kind"], "set_field")
        self.assertEqual(
            set_field_node["payload"]["h_ext_a_per_m_expr"],
            ["$sw.B_ext_x", 2e-3 / MU_0, 0.0],
        )
        self.assertEqual(relax_node["node_kind"], "primitive")
        self.assertEqual(relax_node["id"], "eq")
        self.assertEqual(relax_node["stage_kind"], "relax")

        # Export -> SceneDocument -> Builder -> Materialize -> Execution Config -> Script -> Reload
        draft = export_builder_draft(loaded)
        self.assertEqual(draft["study_pipeline"], pipeline)
        scene = build_scene_document_from_builder(draft)
        self.assertEqual(scene["study"]["study_pipeline"], pipeline)

        rebuilt_builder = build_builder_from_scene_document(scene)
        self.assertEqual(rebuilt_builder["study_pipeline"], pipeline)

        materialized = materialize_loaded_problem(scene)
        self.assertEqual(materialized.study_pipeline_document(), pipeline)

        exec_cfg = scene_document_to_execution_config(
            scene,
            requested_backend="fem",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
        )
        self.assertEqual(exec_cfg["study_pipeline"], pipeline)

        # Render via both canonical renderers and StatementIR ScriptPlan
        rendered_from_scene = render_scene_document_as_script(scene)
        rendered_from_loaded = rewrite_loaded_problem_script(loaded)["rendered_source"]
        doc = authoring_doc_from_scene_document(scene)
        rendered_from_plan = render_script_plan(build_script_plan(doc))

        for label, source in (
            ("render_scene_document_as_script", rendered_from_scene),
            ("rewrite_loaded_problem_script", rendered_from_loaded),
            ("render_script_plan", rendered_from_plan),
        ):
            with self.subTest(renderer=label):
                ast.parse(source)
                self.assertIn("with study.sweep(", source)
                self.assertIn("study.b_ext(sw.B_ext_x,", source)
                self.assertNotIn("runtime_metadata('study_pipeline'", source)
                self.assertNotIn('runtime_metadata("study_pipeline"', source)
                reloaded = _load(source)
                self.assertEqual(reloaded.study_pipeline_document(), pipeline)

    def test_nested_independent_angle_over_continuation_field_sweep_roundtrip(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "angle_scan",
    axes=[fm.SweepAxis("phi", fm.linspace(0.0, 90.0, 4), unit="deg")],
    state_policy="independent",
    label="In-Plane Field Angle [0 -> 90 deg]",
) as sw_angle:
    with study.sweep(
        "field_scan",
        axes=[fm.SweepAxis("B_ext", fm.linspace(0.30, -0.30, 5), unit="T")],
        state_policy="continuation",
        label="Field Scan [+300 -> -300 mT]",
    ) as sw_field:
        study.b_ext(sw_field.B_ext, theta=90.0, phi=sw_angle.phi)
        study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )

        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(pipeline["version"], "study_pipeline.v3")
        outer = pipeline["nodes"][0]
        self.assertEqual(outer["node_kind"], "sweep")
        self.assertEqual(outer["id"], "angle_scan")
        self.assertEqual(outer["state_policy"]["kind"], "independent")
        self.assertEqual(outer["axes"][0]["si_unit"], "rad")
        self.assertEqual(outer["axes"][0]["display_unit"], "deg")
        self.assertAlmostEqual(outer["axes"][0]["values_si"][-1], math.pi / 2.0, places=15)
        self.assertEqual(len(outer["children"]), 1)

        inner = outer["children"][0]
        self.assertEqual(inner["node_kind"], "sweep")
        self.assertEqual(inner["id"], "field_scan")
        self.assertEqual(inner["state_policy"], {"kind": "continuation", "carry_ports": []})
        self.assertEqual(inner["axes"][0]["si_unit"], "A/m")
        self.assertEqual(inner["axes"][0]["display_unit"], "T")
        self.assertEqual(len(inner["children"]), 2)
        self.assertEqual(inner["children"][0]["stage_kind"], "set_field")
        self.assertEqual(inner["children"][1]["stage_kind"], "relax")

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertEqual(rendered.count("with study.sweep("), 2)
        self.assertNotIn("runtime_metadata('study_pipeline'", rendered)
        self.assertNotIn('runtime_metadata("study_pipeline"', rendered)

        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

    def test_pipelined_continuation_field_retention_and_mode_tracking_roundtrip(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "sweep_fmr_pipeline",
    axes=[fm.SweepAxis("B_ext_x", fm.linspace(0.01, 0.30, 5), unit="T")],
    combinator="product",
    state_policy="pipelined_continuation",
    field_retention=fm.FieldRetention.top_modes(6, store_equilibrium_m=True),
    adaptive_bisection=fm.AdaptiveBisectionPolicy(
        enabled=True,
        max_depth=3,
        max_additional_cases=16,
        min_step_si=79.57747154594767,
        overlap_trigger_threshold=0.75,
        equilibrium_jump_trigger=0.15,
        soft_mode_frequency_hz=1e8,
        holonomy_trigger=True,
    ),
    compute_routing=fm.SweepComputeRouting(
        default="pcss_per_compute",
        stage_kind_routes={"mesh": "local"},
        max_workers=20,
    ),
    label="Bias Field FMR Scan",
) as sw:
    study.b_ext(sw.B_ext_x, 2e-3, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
    study.stages.add_eigenmodes(
        stage_id="eigen",
        count=12,
        mode_tracking=fm.ParametricModeTracking(
            method="overlap_hungarian",
            track_axes=("B_ext_x", "k"),
            overlap_floor=0.55,
            switching_threshold=0.35,
            antiparallel_eps=1e-6,
            frequency_window_hz=2.5e9,
            max_branch_gap=1,
            plaquette_holonomy_check=True,
        ),
    )
"""
        )

        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(pipeline["version"], "study_pipeline.v3")
        sweep = pipeline["nodes"][0]

        self.assertEqual(
            sweep["state_policy"],
            {
                "kind": "pipelined_continuation",
                "carry_ports": [
                    {
                        "from_stage_id": "eq",
                        "from_port": "final_state",
                        "to_stage_id": "eq",
                        "to_port": "initial_state",
                    }
                ],
                "sequential_prefix_until_stage_id": "eq",
            },
        )
        self.assertEqual(
            sweep["field_retention"],
            {
                "policy": "top_modes",
                "top_k": 6,
                "store_equilibrium_m": True,
            },
        )
        self.assertEqual(
            sweep["adaptive_bisection"],
            {
                "enabled": True,
                "max_depth": 3,
                "max_additional_cases": 16,
                "min_step_si": 79.57747154594767,
                "overlap_trigger_threshold": 0.75,
                "equilibrium_jump_trigger": 0.15,
                "soft_mode_frequency_hz": 1e8,
                "holonomy_trigger": True,
            },
        )
        self.assertEqual(
            sweep["compute_routing"],
            {
                "default": "pcss_per_compute",
                "stage_kind_routes": {"mesh": "local"},
                "max_workers": 20,
            },
        )

        eigen_node = sweep["children"][2]
        self.assertEqual(eigen_node["stage_kind"], "eigenmodes")
        self.assertEqual(
            eigen_node["payload"]["mode_tracking"],
            {
                "method": "overlap_hungarian",
                "track_axes": ["B_ext_x", "k"],
                "overlap_floor": 0.55,
                "switching_threshold": 0.35,
                "antiparallel_eps": 1e-6,
                "frequency_window_hz": 2.5e9,
                "max_branch_gap": 1,
                "plaquette_holonomy_check": True,
            },
        )

        # Verify all FieldRetention factory helpers & symmetric_loop / logspace
        self.assertEqual(
            fm.FieldRetention.all().to_ir(),
            {"policy": "all", "store_equilibrium_m": True},
        )
        stride_ret = fm.FieldRetention.stride(3, store_equilibrium_m=False)
        self.assertEqual(stride_ret.stride, 3)
        self.assertEqual(
            stride_ret.to_ir(),
            {"policy": "stride", "stride": 3, "store_equilibrium_m": False},
        )
        self.assertEqual(
            fm.FieldRetention.spectrum_only(store_equilibrium_m=False).to_ir(),
            {"policy": "spectrum_only", "store_equilibrium_m": False},
        )

        sym_axis = fm.SweepAxis("B_hyst", fm.symmetric_loop(0.20, 5), unit="T")
        self.assertEqual(len(sym_axis.values_si), 9)
        self.assertEqual(sym_axis.values_si[0], 0.20 / MU_0)
        self.assertEqual(sym_axis.values_si[4], -0.20 / MU_0)
        self.assertEqual(sym_axis.values_si[-1], 0.20 / MU_0)

        log_axis = fm.SweepAxis("freq", fm.logspace(1e9, 10e9, 4), unit="Hz", target_path="frequency_hz")
        self.assertEqual(log_axis.values_si[0], 1e9)
        self.assertEqual(log_axis.values_si[-1], 10e9)

        # Full round-trip
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

        # StatementIR plan round-trip
        plan_src = render_script_plan(build_script_plan(authoring_doc_from_scene_document(scene)))
        ast.parse(plan_src)
        self.assertEqual(_load(plan_src).study_pipeline_document(), pipeline)

    def test_zip_vs_product_and_validation_errors(self) -> None:
        # Valid zip with matching axis lengths
        loaded_zip = _load(
            _PREAMBLE
            + """
with study.sweep(
    "zip_scan",
    axes=[
        fm.SweepAxis("B_x", fm.linspace(0.0, 0.1, 4), unit="T"),
        fm.SweepAxis("B_y", [0.0, 0.01, 0.02, 0.03], unit="T"),
    ],
    combinator="zip",
) as sw:
    study.b_ext(sw.B_x, sw.B_y, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline_zip = loaded_zip.study_pipeline_document()
        assert pipeline_zip is not None
        self.assertEqual(pipeline_zip["nodes"][0]["combinator"], "zip")
        self.assertEqual(
            pipeline_zip["nodes"][0]["axes"][0]["target_path"],
            "interactions.zeeman.field_a_per_m[0]",
        )
        self.assertEqual(
            pipeline_zip["nodes"][0]["axes"][1]["target_path"],
            "interactions.zeeman.field_a_per_m[1]",
        )

        # Mismatched lengths under zip rejected eagerly
        with self.assertRaises(ValueError):
            _load(
                _PREAMBLE
                + """
with study.sweep(
    "bad_zip",
    axes=[
        fm.SweepAxis("B_x", fm.linspace(0.0, 0.1, 4), unit="T"),
        fm.SweepAxis("B_y", fm.linspace(0.0, 0.1, 3), unit="T"),
    ],
    combinator="zip",
) as sw:
    study.b_ext(sw.B_x, sw.B_y, 0.0)
    study.stages.add_relax(stage_id="eq")
"""
            )

        # Unknown sw.missing_axis raises AttributeError
        with self.assertRaises(AttributeError):
            _load(
                _PREAMBLE
                + """
with study.sweep(
    "attr_err",
    axes=[fm.SweepAxis("B_x", fm.linspace(0.0, 0.1, 2), unit="T")],
) as sw:
    _ = sw.missing_axis
"""
            )

        # Eager validation of generators, counts, NaN/Inf, max_workers, retention, tracking, bisection
        with self.assertRaises(ValueError):
            fm.linspace(0.0, 1.0, 0)
        with self.assertRaises(ValueError):
            fm.linspace(0.0, 1.0, 10_001)
        with self.assertRaises(ValueError):
            fm.linspace(float("nan"), 1.0, 3)
        with self.assertRaises(ValueError):
            fm.linspace(0.0, float("inf"), 3)
        with self.assertRaises(ValueError):
            fm.logspace(0.0, 1.0, 3)
        with self.assertRaises(ValueError):
            fm.symmetric_loop(0.1, 1)
        with self.assertRaises(ValueError):
            fm.symmetric_loop(-0.1, 3)
        with self.assertRaises(ValueError):
            fm.SweepAxis("bad name", [1.0])
        with self.assertRaises(ValueError):
            fm.SweepAxis("x", [1.0, float("nan")])
        with self.assertRaises(ValueError):
            fm.SweepComputeRouting(max_workers=0)
        with self.assertRaises(ValueError):
            fm.SweepComputeRouting(max_workers=33)
        with self.assertRaises(ValueError):
            fm.FieldRetention.top_modes(0)
        with self.assertRaises(ValueError):
            fm.FieldRetention.stride(0)
        with self.assertRaises(ValueError):
            fm.AdaptiveBisectionPolicy(enabled=True, min_step_si=None)
        with self.assertRaises(ValueError):
            fm.ParametricModeTracking(overlap_floor=1.2)
        with self.assertRaises(ValueError):
            fm.ParametricModeTracking(switching_threshold=0.0)
        with self.assertRaises(ValueError):
            fm.ParametricModeTracking(antiparallel_eps=0.05)
        with self.assertRaises(ValueError):
            fm.ParametricModeTracking(track_axes=(" k",))

        # Legacy non-sweep script stays study_pipeline.v1
        legacy = _load(
            _PREAMBLE
            + """
study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )
        legacy_pipeline = legacy.study_pipeline_document()
        assert legacy_pipeline is not None
        self.assertEqual(legacy_pipeline["version"], "study_pipeline.v1")

        # Legacy macro blocker remains active (top-level AND nested inside sweep)
        scene = build_scene_document_from_builder(export_builder_draft(legacy))
        scene["study"]["study_pipeline"]["nodes"].append(
            {
                "node_kind": "macro",
                "id": "legacy_macro",
                "label": "Legacy Macro",
                "enabled": True,
                "macro_kind": "parameter_sweep",
                "config": {},
            }
        )
        with self.assertRaisesRegex(ValueError, "scene_document_macro_requires_shared_study_pipeline_materializer"):
            render_scene_document_as_script(scene)

        nested_macro_scene = build_scene_document_from_builder(export_builder_draft(loaded_zip))
        nested_macro_scene["study"]["study_pipeline"]["nodes"][0]["children"].append(
            {
                "node_kind": "macro",
                "id": "nested_macro",
                "label": "Nested Legacy Macro",
                "enabled": True,
                "macro_kind": "parameter_sweep",
                "config": {},
            }
        )
        with self.assertRaisesRegex(ValueError, "scene_document_macro_requires_shared_study_pipeline_materializer"):
            render_scene_document_as_script(nested_macro_scene)

        # Empty sweep body fails closed
        with self.assertRaises(ValueError):
            _load(
                _PREAMBLE
                + """
with study.sweep(
    "empty_sweep",
    axes=[fm.SweepAxis("B_x", fm.linspace(0.0, 0.1, 2), unit="T", target_path="interactions.zeeman.field_a_per_m[0]")],
) as sw:
    pass
"""
            )

        # Nesting depth > 4 fails closed
        with self.assertRaises(ValueError):
            _load(
                _PREAMBLE
                + """
with study.sweep("s1", axes=[fm.SweepAxis("a1", [1.0], target_path="temperature")]) as sw1:
    with study.sweep("s2", axes=[fm.SweepAxis("a2", [1.0], target_path="temperature")]) as sw2:
        with study.sweep("s3", axes=[fm.SweepAxis("a3", [1.0], target_path="temperature")]) as sw3:
            with study.sweep("s4", axes=[fm.SweepAxis("a4", [1.0], target_path="temperature")]) as sw4:
                with study.sweep("s5", axes=[fm.SweepAxis("a5", [1.0], target_path="temperature")]) as sw5:
                    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
            )

        # Duplicate axis name across nested sweeps fails closed
        with self.assertRaises(ValueError):
            _load(
                _PREAMBLE
                + """
with study.sweep("outer", axes=[fm.SweepAxis("B_x", [0.1], unit="T", target_path="interactions.zeeman.field_a_per_m[0]")]) as sw1:
    with study.sweep("inner", axes=[fm.SweepAxis("B_x", [0.2], unit="T")]) as sw2:
        study.b_ext(sw2.B_x, 0.0, 0.0)
        study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
            )

        # Using SweepParamRef outside its active with-block fails closed
        with self.assertRaises(ValueError):
            _load(
                _PREAMBLE
                + """
with study.sweep("s1", axes=[fm.SweepAxis("B_x", [0.1], unit="T")]) as sw:
    study.b_ext(sw.B_x, 0.0, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
study.b_ext(sw.B_x, 0.0, 0.0)
"""
            )

    def test_h_ext_explicit_policies_mixed_stages_and_problem_ir_embedding(self) -> None:
        digest = "a" * 64
        loaded = _load(
            _PREAMBLE
            + f"""
study.stages.add_relax(stage_id="pre_eq", tolA=1e-4, dt=1e-13)
with study.sweep(
    "si_field_scan",
    axes=[fm.SweepAxis("H_x", fm.linspace(1000.0, 5000.0, 5), unit="A/m")],
    state_policy=fm.SweepStatePolicy.independent(
        seed=fm.SweepInitialStateSeed.pinned_artifact("art_init_01", {digest!r}),
    ),
    field_retention=fm.FieldRetention.stride(2, store_equilibrium_m=False),
) as sw:
    study.h_ext(sw.H_x, 500.0, 0.0)
    study.stages.add_relax(stage_id="eq_in_loop", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(pipeline["version"], "study_pipeline.v3")
        self.assertEqual([n["node_kind"] for n in pipeline["nodes"]], ["primitive", "sweep"])
        self.assertEqual(pipeline["nodes"][0]["id"], "pre_eq")
        sweep = pipeline["nodes"][1]
        self.assertEqual(sweep["axes"][0]["si_unit"], "A/m")
        self.assertNotIn("display_unit", sweep["axes"][0])
        self.assertEqual(
            sweep["state_policy"],
            {
                "kind": "independent",
                "seed": {
                    "kind": "pinned_artifact",
                    "artifact_id": "art_init_01",
                    "content_sha256": digest,
                },
            },
        )
        self.assertEqual(
            sweep["children"][0]["payload"]["h_ext_a_per_m_expr"],
            ["$sw.H_x", 500.0, 0.0],
        )

        # ProblemIR embeds study_pipeline.v3 cleanly
        ir = loaded.to_ir(
            requested_backend=fm.BackendTarget.FEM,
            execution_mode=fm.ExecutionMode.STRICT,
            execution_precision=fm.ExecutionPrecision.DOUBLE,
            include_geometry_assets=False,
        )
        rm = ir["problem_meta"]["runtime_metadata"]
        self.assertEqual(rm["study_pipeline"]["version"], "study_pipeline.v3")
        self.assertEqual(rm["study_pipeline"], pipeline)
        self.assertEqual(rm["script_sync"]["study_pipeline_version"], "study_pipeline.v3")

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertIn("study.h_ext(sw.H_x, 500.0, 0.0)", rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

    def test_emitted_v3_json_conforms_strictly_to_rust_serde_contract(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "sweep_bias_field_scan",
    axes=[fm.SweepAxis("B_ext_x", fm.linspace(0.30, -0.30, 5), unit="T")],
    state_policy="pipelined_continuation",
    field_retention=fm.FieldRetention.top_modes(4),
    compute_routing=fm.SweepComputeRouting(default="local", max_workers=4),
    label="Bias Field Scan",
) as sw:
    study.b_ext(sw.B_ext_x, 2e-3, 0.0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
    study.stages.add_eigenmodes(
        stage_id="eigen",
        count=8,
        mode_tracking=fm.ParametricModeTracking(track_axes=("B_ext_x", "k")),
    )
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        # Strict JSON round-trip check (no non-JSON Python types, no NaN/Inf)
        encoded = json.dumps(pipeline, allow_nan=False)
        decoded = json.loads(encoded)
        self.assertEqual(decoded, pipeline)

        sweep = decoded["nodes"][0]
        self.assertEqual(
            set(sweep["field_retention"].keys()),
            {"policy", "top_k", "store_equilibrium_m"},
        )
        self.assertEqual(
            set(sweep["compute_routing"].keys()),
            {"default", "max_workers"},
        )
        self.assertEqual(
            set(sweep["state_policy"].keys()),
            {"kind", "carry_ports", "sequential_prefix_until_stage_id"},
        )
        self.assertEqual(
            set(sweep["axes"][0]["generator"].keys()),
            {"kind", "start_si", "stop_si", "count"},
        )
        self.assertEqual(
            set(sweep["children"][2]["payload"]["mode_tracking"].keys()),
            {
                "method",
                "track_axes",
                "overlap_floor",
                "switching_threshold",
                "antiparallel_eps",
                "max_branch_gap",
                "plaquette_holonomy_check",
            },
        )

    def test_action_stages_inside_and_beside_sweep_roundtrip(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
study.stages.tableautosave(5e-14, quantities=["t", "mx"], stage_id="top_table")
with study.sweep(
    "sweep_with_actions",
    axes=[fm.SweepAxis("B_ext_x", fm.linspace(0.05, 0.10, 2), unit="T")],
    state_policy="independent",
) as sw:
    study.b_ext(sw.B_ext_x, 0.0, 0.0)
    study.stages.add_field_drive(
        fm.RegionalFieldDrive(
            id="rf_drive",
            name="RF Drive",
            target=fm.FieldTarget.global_domain(),
            amplitude_B_T=1e-3,
            direction=(0.0, 1.0, 0.0),
            spatial_profile=fm.UniformFieldProfile(),
            waveform=fm.Constant(),
        ),
        stage_id="add_rf",
    )
    study.stages.tableautosave(1e-13, quantities=["t", "my"], stage_id="inner_table")
    study.stages.autosave("m", every=2e-12, stage_id="inner_field_autosave")
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
    study.stages.autosave(
        fm.StageAutosave(table=fm.TableAutosave(every_steps=10, quantities=["step", "mx"]))
    )
    study.stages.add_run(1e-11, stage_id="dyn")
    study.stages.remove_field_drive("rf_drive", stage_id="rm_rf")
study.stages.add_relax(stage_id="after_sweep_eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(pipeline["version"], "study_pipeline.v3")
        self.assertEqual(
            [node["id"] for node in pipeline["nodes"]],
            ["top_table", "sweep_with_actions", "after_sweep_eq"],
        )
        sweep_node = pipeline["nodes"][1]
        self.assertEqual(
            [child["id"] for child in sweep_node["children"]],
            [
                "set_field",
                "add_rf",
                "inner_table",
                "inner_field_autosave",
                "eq",
                "dyn",
                "rm_rf",
            ],
        )
        eq_child = sweep_node["children"][4]
        self.assertIsNotNone(eq_child["payload"].get("autosave"))
        # Actions inside sweep must not leak onto workspace_problem
        self.assertFalse(loaded.workspace_problem.field_drives)

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        materialized = materialize_loaded_problem(scene)
        self.assertEqual(materialized.study_pipeline_document(), pipeline)

        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertNotIn("fm.runtime_metadata('study_pipeline'", rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

        rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]
        ast.parse(str(rewritten))
        reloaded_rw = _load(str(rewritten))
        self.assertEqual(reloaded_rw.study_pipeline_document(), pipeline)

    def test_sweep_stage_overrides_damping_magnetization_field_and_frozen_spins_roundtrip(
        self,
    ) -> None:
        loaded = _load(
            _PREAMBLE
            + """
study.b_ext(0.05, 0.0, 0.0)
study.stages.add_relax(stage_id="pre_eq", tolA=1e-4, dt=1e-13)
with study.sweep(
    "sweep_overrides",
    axes=[fm.SweepAxis("B_ext_x", fm.linspace(0.05, 0.10, 2), unit="T")],
    state_policy="independent",
) as sw:
    study.b_ext(sw.B_ext_x, 0.0, 0.0)
    study.stages.add_relax(
        stage_id="eq",
        tolA=1e-4,
        dt=1e-13,
        constraints=[
            fm.FrozenSpins(
                id="pin_edge",
                selector=fm.select.coordinate("x") < 10e-9,
            )
        ],
    )
    film.m = fm.texture.uniform(0, 1, 0)
    film.alpha = 0.05
    study.stages.add_run(1e-11, stage_id="dyn")
    film.alpha = 1e-4
study.b_ext(0.02, 0.0, 0.0)
study.stages.add_relax(stage_id="post_eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(
            [node["id"] for node in pipeline["nodes"]],
            ["pre_eq", "sweep_overrides", "post_eq"],
        )
        self.assertEqual(pipeline["nodes"][0]["payload"]["external_field"], [0.05, 0.0, 0.0])
        self.assertNotIn("external_field", pipeline["nodes"][2]["payload"])
        dyn_payload = pipeline["nodes"][1]["children"][2]["payload"]
        self.assertEqual(dyn_payload["gilbert_damping_by_object"], {"film": 0.05})
        self.assertIn("magnetization_assignments", dyn_payload)
        self.assertEqual(
            dyn_payload["magnetization_assignments"]["assignments"][0]["initializer"]["preset_params"][
                "direction"
            ],
            [0.0, 1.0, 0.0],
        )
        self.assertEqual(len(loaded.workspace_problem.magnetization_constraints), 1)
        expected_activation = {"kind": "stage_ids", "stage_ids": ["eq"]}
        self.assertEqual(
            loaded.workspace_problem.magnetization_constraints[0].to_ir()["activation"],
            expected_activation,
        )

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        materialized = materialize_loaded_problem(scene)
        self.assertEqual(materialized.study_pipeline_document(), pipeline)
        self.assertEqual(len(materialized.workspace_problem.magnetization_constraints), 1)
        self.assertEqual(
            materialized.workspace_problem.magnetization_constraints[0].to_ir()["activation"],
            expected_activation,
        )

        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertIn("FrozenSpins", rendered)
        self.assertNotIn("study.add(fm.FrozenSpins", rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)
        self.assertEqual(len(reloaded.workspace_problem.magnetization_constraints), 1)
        self.assertEqual(
            reloaded.workspace_problem.magnetization_constraints[0].to_ir()["activation"],
            expected_activation,
        )

        rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]
        ast.parse(str(rewritten))
        self.assertNotIn("study.add(fm.FrozenSpins", str(rewritten))
        reloaded_rw = _load(str(rewritten))
        self.assertEqual(reloaded_rw.study_pipeline_document(), pipeline)
        self.assertEqual(
            reloaded_rw.workspace_problem.magnetization_constraints[0].to_ir()["activation"],
            expected_activation,
        )

    def test_spherical_set_field_bit_exact_roundtrip_zero_ulp_drift(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "spherical_scan",
    axes=[
        fm.SweepAxis("B_mag", fm.linspace(0.05, 0.15, 3), unit="T"),
        fm.SweepAxis("phi", [0.0, 45.0, 90.0], unit="deg"),
    ],
    combinator="zip",
    state_policy="independent",
) as sw:
    study.b_ext(0.1, theta=30.0, phi=45.0, stage_id="lit_sph")
    study.b_ext(sw.B_mag, theta=30.0, phi=sw.phi, stage_id="sym_sph")
    study.h_ext(123456.789, theta_rad=0.7, phi_rad=sw.phi, stage_id="raw_si_sph")
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        children = pipeline["nodes"][0]["children"]
        lit_sph = children[0]["payload"]["h_ext_spherical_si_expr"]
        sym_sph = children[1]["payload"]["h_ext_spherical_si_expr"]
        raw_si_sph = children[2]["payload"]["h_ext_spherical_si_expr"]

        self.assertEqual(lit_sph["magnitude_a_per_m"], 0.1 / MU_0)
        self.assertEqual(lit_sph["theta_rad"], math.radians(30.0))
        self.assertEqual(lit_sph["phi_rad"], math.radians(45.0))
        self.assertEqual(sym_sph["magnitude_a_per_m"], "$sw.B_mag")
        self.assertEqual(sym_sph["theta_rad"], math.radians(30.0))
        self.assertEqual(sym_sph["phi_rad"], "$sw.phi")
        self.assertEqual(raw_si_sph["magnitude_a_per_m"], 123456.789)
        self.assertEqual(raw_si_sph["theta_rad"], 0.7)
        self.assertEqual(raw_si_sph["phi_rad"], "$sw.phi")

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        materialized = materialize_loaded_problem(scene)
        self.assertEqual(materialized.study_pipeline_document(), pipeline)

        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertIn("study.b_ext(0.1, theta=30.0, phi=45.0", rendered)
        self.assertIn("study.b_ext(sw.B_mag, theta=30.0, phi=sw.phi", rendered)
        self.assertIn("study.h_ext(123456.789, theta_rad=0.7, phi_rad=sw.phi", rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

        rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]
        reloaded_rw = _load(str(rewritten))
        self.assertEqual(reloaded_rw.study_pipeline_document(), pipeline)

    def test_display_unit_dimensional_compatibility_and_oersted_units(self) -> None:
        from fullmag.model.sweep import try_si_to_display_roundtrip

        with self.assertRaises(ValueError):
            fm.SweepAxis("B_x", [1000.0], unit="A/m", display_unit="GHz")
        with self.assertRaises(ValueError):
            fm.SweepAxis.from_ir(
                {
                    "name": "B_x",
                    "target_path": "interactions.zeeman.field_a_per_m[0]",
                    "generator": {"kind": "explicit_list", "values_si": [1000.0]},
                    "si_unit": "A/m",
                    "display_unit": "GHz",
                    "values_si": [1000.0],
                }
            )
        self.assertIsNone(try_si_to_display_roundtrip(1e9, "GHz", expected_si_unit="A/m"))
        self.assertEqual(try_si_to_display_roundtrip(1e9, "GHz", expected_si_unit="Hz"), 1.0)

        oe_axis = fm.SweepAxis("H_oe", [1000.0, -1000.0], unit="Oe")
        self.assertEqual(oe_axis.si_unit, "A/m")
        self.assertEqual(oe_axis.display_unit, "Oe")
        self.assertEqual(oe_axis.values_si[0], 1000.0 * (1000.0 / (4.0 * math.pi)))
        self.assertEqual(oe_axis.values_si[1], -1000.0 * (1000.0 / (4.0 * math.pi)))

        koe_axis = fm.SweepAxis("H_koe", fm.linspace(1.0, -1.0, 3), unit="kOe")
        self.assertEqual(koe_axis.si_unit, "A/m")
        self.assertEqual(koe_axis.display_unit, "kOe")
        self.assertEqual(koe_axis.values_si[0], 1e6 / (4.0 * math.pi))

    def test_set_field_stage_id_omission_handles_custom_then_set_field_2(self) -> None:
        loaded = _load(
            _PREAMBLE
            + """
with study.sweep(
    "set_field_id_case",
    axes=[fm.SweepAxis("B_ext_x", [0.05, 0.10], unit="T")],
    state_policy="independent",
) as sw:
    study.b_ext(sw.B_ext_x, 0.0, 0.0, stage_id="custom")
    study.b_ext(sw.B_ext_x, 0.001, 0.0, stage_id="set_field_2")
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        self.assertEqual(
            [child["id"] for child in pipeline["nodes"][0]["children"]],
            ["custom", "set_field_2", "eq"],
        )

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        self.assertIn('stage_id="custom"', rendered)
        self.assertIn('stage_id="set_field_2"', rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

    def test_study_solver_adaptive_max_err_preserved_without_spurious_overrides_in_sweep(
        self,
    ) -> None:
        loaded = _load(
            _PREAMBLE
            + """
study.solver(integrator="rk45", max_err=1e-5)
with study.sweep(
    "solver_sweep",
    axes=[fm.SweepAxis("B_ext_x", [0.05, 0.10], unit="T")],
    state_policy="independent",
) as sw:
    study.b_ext(sw.B_ext_x, 0.0, 0.0)
    study.stages.add_run(1e-11, stage_id="dyn")
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None

        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        for script in (
            render_scene_document_as_script(scene),
            str(rewrite_loaded_problem_script(loaded)["rendered_source"]),
        ):
            ast.parse(script)
            # Only the single top-level study.solver call should appear; none inside `with study.sweep`
            self.assertEqual(script.count("study.solver("), 1, msg=script)
            reloaded = _load(script)
            self.assertEqual(reloaded.study_pipeline_document(), pipeline)
            self.assertAlmostEqual(
                reloaded.workspace_problem.study.dynamics.adaptive_timestep.atol,
                1e-5,
            )

    def test_rust_parity_validation_supervisor_carry_ports_depth_and_b_ext_literals(
        self,
    ) -> None:
        # 1. Unknown key and bad mode in rollback_supervisor
        with self.assertRaises(ValueError):
            fm.SweepStatePolicy.continuation(
                rollback_supervisor={"mode": "auto", "unknown_key": True}
            )
        with self.assertRaises(ValueError):
            fm.SweepStatePolicy.continuation(rollback_supervisor={"mode": "bogus_mode"})
        # Valid supervisor passes
        valid_pol = fm.SweepStatePolicy.continuation(rollback_supervisor={"mode": "conservative"})
        self.assertEqual(valid_pol.to_ir()["rollback_supervisor"], {"mode": "conservative"})

        # 2. carry_ports referencing unknown stage or downstream spectral stage
        relax_child = {
            "node_kind": "primitive",
            "id": "eq",
            "label": "Relax",
            "enabled": True,
            "stage_kind": "relax",
            "payload": {"kind": "relax"},
        }
        eigen_child = {
            "node_kind": "primitive",
            "id": "eigen",
            "label": "Eigenmodes",
            "enabled": True,
            "stage_kind": "eigenmodes",
            "payload": {"kind": "eigenmodes"},
        }
        base_axis = fm.SweepAxis(
            "B_x", [0.1, 0.2], unit="T", target_path="interactions.zeeman.field_a_per_m[0]"
        )
        with self.assertRaises(ValueError):
            fm.SweepLoopSpec(
                id="bad_cont",
                label="Bad Cont",
                axes=(base_axis,),
                state_policy=fm.SweepStatePolicy.continuation(
                    carry_ports=(fm.PortCarryRule(from_stage_id="missing", to_stage_id="eq"),)
                ),
                children=(relax_child,),
            )
        with self.assertRaises(ValueError):
            fm.SweepLoopSpec(
                id="bad_pipe",
                label="Bad Pipe",
                axes=(base_axis,),
                state_policy=fm.SweepStatePolicy.pipelined_continuation(
                    sequential_prefix_until_stage_id="eq",
                    carry_ports=(fm.PortCarryRule(from_stage_id="eigen", to_stage_id="eq"),),
                ),
                children=(relax_child, eigen_child),
            )
        inner_sweep = fm.SweepLoopSpec(
            id="inner",
            label="Inner",
            axes=(
                fm.SweepAxis(
                    "B_y", [0.0, 0.1], unit="T", target_path="interactions.zeeman.field_a_per_m[1]"
                ),
            ),
            state_policy=fm.SweepStatePolicy.independent(),
            children=(relax_child,),
        ).to_ir()
        with self.assertRaises(ValueError):
            fm.SweepLoopSpec(
                id="outer_bad_cont",
                label="Outer",
                axes=(base_axis,),
                state_policy=fm.SweepStatePolicy.continuation(
                    carry_ports=(fm.PortCarryRule(from_stage_id="eq", to_stage_id="eq"),)
                ),
                children=(inner_sweep,),
            )

        # 3. Duplicate axis name and nesting depth > 4 in SweepLoopSpec.from_ir
        dup_inner = fm.SweepLoopSpec(
            id="inner_dup",
            label="Inner Dup",
            axes=(base_axis,),
            state_policy=fm.SweepStatePolicy.independent(),
            children=(relax_child,),
        ).to_ir()
        with self.assertRaises(ValueError):
            fm.SweepLoopSpec.from_ir(
                {
                    "node_kind": "sweep",
                    "id": "outer_dup",
                    "label": "Outer Dup",
                    "enabled": True,
                    "axes": [base_axis.to_ir()],
                    "combinator": "product",
                    "state_policy": {"kind": "independent", "seed": {"kind": "authored_initial_state"}},
                    "field_retention": {"policy": "all", "store_equilibrium_m": True},
                    "children": [dup_inner],
                }
            )
        node: dict[str, object] = relax_child
        for depth_idx in range(5):
            ax = fm.SweepAxis(
                f"ax_{depth_idx}",
                [1.0, 2.0],
                unit="1",
                target_path=f"material.p{depth_idx}",
            )
            node = {
                "node_kind": "sweep",
                "id": f"lvl_{depth_idx}",
                "label": f"Level {depth_idx}",
                "enabled": True,
                "axes": [ax.to_ir()],
                "combinator": "product",
                "state_policy": {"kind": "independent", "seed": {"kind": "authored_initial_state"}},
                "field_retention": {"policy": "all", "store_equilibrium_m": True},
                "children": [node],
            }
        with self.assertRaises(ValueError):
            fm.SweepLoopSpec.from_ir(node)

        # 4. Non-finite / bool literals in b_ext and h_ext inside sweep
        for bad_call in (
            "study.b_ext(float('nan'), theta=30.0, phi=0.0)",
            "study.b_ext(0.1, theta=float('inf'), phi=0.0)",
            "study.b_ext(True, 0.0, 0.0)",
            "study.h_ext(False, 0.0, 0.0)",
        ):
            with self.subTest(bad_call=bad_call):
                with self.assertRaises((ValueError, TypeError)):
                    _load(
                        _PREAMBLE
                        + f"""
with study.sweep("bad_lit", axes=[fm.SweepAxis("B_x", [0.1], unit="T")]) as sw:
    {bad_call}
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
                    )

        # 5. Rollback hygiene on exception inside sweep: constraints must not leak
        loaded_after_err = _load(
            _PREAMBLE
            + """
try:
    with study.sweep("aborted", axes=[fm.SweepAxis("B_x", [0.1], unit="T")]) as sw:
        study.b_ext(sw.B_x, 0.0, 0.0)
        study.stages.add_relax(
            stage_id="aborted_eq",
            tolA=1e-4,
            dt=1e-13,
            constraints=[
                fm.FrozenSpins(
                    id="should_rollback",
                    selector=fm.select.coordinate("x") < 10e-9,
                )
            ],
        )
        raise RuntimeError("boom")
except RuntimeError:
    pass
study.stages.add_relax(stage_id="ok_eq", tolA=1e-4, dt=1e-13)
"""
        )
        self.assertEqual(loaded_after_err.workspace_problem.magnetization_constraints, ())

    def test_sweep_scope_variable_avoids_collision_with_magnet_named_sw(self) -> None:
        loaded = _load(
            """
import fullmag as fm
study = fm.study("sw-collision-study")
study.engine("fem")
film = study.geometry(fm.Box(100e-9, 100e-9, 10e-9), name="film")
film.Ms = 140e3
film.Aex = 3.5e-12
film.alpha = 1e-4
film.m = fm.texture.uniform(1, 0, 0)
sw = study.geometry(fm.Box(50e-9, 50e-9, 10e-9).translate((200e-9, 0, 0)), name="sw")
sw.Ms = 140e3
sw.Aex = 3.5e-12
sw.alpha = 1e-4
sw.m = fm.texture.uniform(1, 0, 0)
with study.sweep(
    "bias_scan",
    axes=[fm.SweepAxis("B_ext_x", [0.05, 0.10], unit="T")],
    state_policy="independent",
) as sw_loop:
    study.b_ext(sw_loop.B_ext_x, 0.0, 0.0)
    sw.m = fm.texture.uniform(0, 1, 0)
    study.stages.add_relax(stage_id="eq", tolA=1e-4, dt=1e-13)
"""
        )
        pipeline = loaded.study_pipeline_document()
        assert pipeline is not None
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        plan_script = render_script_plan(build_script_plan(authoring_doc_from_scene_document(scene)))
        ast.parse(plan_script)
        self.assertIn('sw = study.geometry(', plan_script)
        self.assertNotIn(") as sw:", plan_script)
        self.assertIn(") as sw_loop:", plan_script)
        reloaded_plan = _load(plan_script)
        self.assertEqual(reloaded_plan.study_pipeline_document(), pipeline)

        rendered = render_scene_document_as_script(scene)
        ast.parse(rendered)
        reloaded = _load(rendered)
        self.assertEqual(reloaded.study_pipeline_document(), pipeline)

    def test_sweep_dataclasses_have_no_unhashable_defaults_for_python_311_plus(self) -> None:
        import dataclasses
        import inspect
        import fullmag.model.sweep as sweep_mod

        for name, obj in inspect.getmembers(sweep_mod, inspect.isclass):
            if obj.__module__ != sweep_mod.__name__ or not dataclasses.is_dataclass(obj):
                continue
            for f in dataclasses.fields(obj):
                if f.default is not dataclasses.MISSING:
                    self.assertIsNotNone(
                        f.default.__class__.__hash__,
                        f"{name}.{f.name} uses unhashable default {type(f.default)!r}; use field(default_factory=...)",
                    )


if __name__ == "__main__":
    unittest.main()
