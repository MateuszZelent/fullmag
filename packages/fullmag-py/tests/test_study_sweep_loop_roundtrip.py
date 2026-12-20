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


if __name__ == "__main__":
    unittest.main()
