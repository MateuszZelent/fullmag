import builtins
import copy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_domain_fragment,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.script_builder.extractors.extract_stages import (
    _infer_pipeline_stage_kind,
)
from fullmag.runtime.script_builder.domains.mesh_workflow import (
    _omit_scene_mesh_editor_defaults,
)


def test_analytic_ellipsoid_axes_survive_scene_roundtrip(tmp_path: Path) -> None:
    for shape, radii in (
        ("fm.Sphere(100e-9)", (100e-9, 100e-9, 100e-9)),
        ("fm.Ellipsoid(100e-9, 80e-9, 60e-9)", (100e-9, 80e-9, 60e-9)),
    ):
        source = tmp_path / "analytic.py"
        source.write_text(
            f"""import fullmag as fm
study = fm.study('analytic')
study.engine('fem')
body = study.geometry({shape}, name='permalloy')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
""",
            encoding="utf-8",
        )
        loaded = fm.load_problem_from_script(source, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        geometry = scene["objects"][0]["geometry"]
        assert geometry["geometry_kind"] == "Ellipsoid"
        assert geometry["geometry_params"] == dict(zip(("rx", "ry", "rz"), radii))

        canonical = tmp_path / "canonical.py"
        canonical.write_text(render_scene_document_as_script(scene), encoding="utf-8")
        reloaded = fm.load_problem_from_script(canonical, lightweight_assets=True)
        reloaded_geometry = reloaded.problem.to_ir(include_geometry_assets=False)["geometry"]
        assert tuple(reloaded_geometry["entries"][0]["radii"]) == radii


def test_run_response_survives_scene_without_extra_fft_stages(tmp_path: Path) -> None:
    for directive in (
        'study.stages.fft_response("mz", detrend="mean", stage_id="spectrum")',
        'study.stages.fft_response(fm.FiniteKResponseAnalysis(probe_count=64, '
        'thermal_sample_period_s=25e-12, thermal_warmup_s=5e-9), stage_id="thermal")',
        'study.runtime_metadata("spin_wave_response", '
        'fm.GammaResponseAnalysis(response_component="mz").to_runtime_metadata())',
    ):
        source = tmp_path / "response.py"
        source.write_text(
            f"""import fullmag as fm
study = fm.study("fft")
study.engine("fem")
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
{directive}
study.stages.add_run(stage_id="excite", until=2e-9)
""",
            encoding="utf-8",
        )
        original = fm.load_problem_from_script(source, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(original))
        canonical = tmp_path / "rendered.py"
        canonical.write_text(
            render_scene_document_as_script(scene, _source_root=tmp_path), encoding="utf-8"
        )
        restored = fm.load_problem_from_script(canonical, lightweight_assets=True)
        assert [s.stage_id for s in restored.stages] == [s.stage_id for s in original.stages]
        assert restored.stages[-1].problem.runtime_metadata["spin_wave_response"] == (
            original.stages[-1].problem.runtime_metadata["spin_wave_response"]
        )


def test_run_response_rejects_unrepresentable_spectrum_settings() -> None:
    import pytest

    for request in (
        {"schema_version": "spin_wave_response.request.v2"},
        {"analysis": "unknown"},
        {"analysis": "gamma", "probe_count": 12},
        {"analysis": "finite_k", "probe_count": 1},
    ):
        with pytest.raises(ValueError):
            render_domain_fragment(
                "stages",
                {"stages": [{"kind": "run", "until_seconds": 1e-9, "spin_wave_response": request}]},
            )


def test_pipeline_stage_inference_preserves_sweep_kinds() -> None:
    for kind in ("iv_sweep", "bias_current_sweep", "rf_frequency_sweep"):
        assert _infer_pipeline_stage_kind({"kind": kind}) == kind


def test_sweep_sampling_is_rendered_before_stage_registration() -> None:
    sampling = {
        "outputs": [{"kind": "field", "name": "m", "every_seconds": 2e-12}],
        "table_autosave": {
            "kind": "table_autosave",
            "sample_period_s": 3e-12,
            "quantities": ["t", "mx"],
        },
    }
    cases = (
        ("iv_sweep", {"mode": "voltage", "schedule": [1.0, 2.0]}),
        ("bias_current_sweep", {"currents_a": [1e-3, 2e-3]}),
        ("rf_frequency_sweep", {"frequencies_hz": [1e9, 2e9]}),
    )
    source = Path(__file__).resolve().parents[3] / "examples" / "fdm_hysteresis_smoke.py"
    base_scene = build_scene_document_from_builder(
        export_builder_draft(fm.load_problem_from_script(source, lightweight_assets=True))
    )
    for kind, fields in cases:
        code = render_domain_fragment(
            "stages",
            {"stages": [{"kind": kind, **fields, "sampling": sampling}]},
        )
        stage_call = f"study.stages.add_{kind}("
        assert code.index("study.clear_outputs()") < code.index(stage_call)
        assert code.index('study.save("m", every=2e-12)') < code.index(stage_call)
        assert code.index('study.tableautosave(3e-12') < code.index(stage_call)

        scene = copy.deepcopy(base_scene)
        node = scene["study"]["study_pipeline"]["nodes"][0]
        stage_id = f"{kind}-1"
        node["stage_kind"] = kind
        node["id"] = stage_id
        node["payload"] = {"kind": kind, **fields, "sampling": sampling, "stage_id": stage_id}
        rendered = render_scene_document_as_script(scene, _source_root=source.parent)
        call_index = rendered.index(stage_call)
        assert rendered.index('study.save("m", every=2e-12)') < call_index
        assert rendered.index('study.tableautosave(3e-12, quantities=["t", "mx"])') < call_index


def test_fdm_hysteresis_sampling_survives_scene_script_roundtrip(tmp_path: Path) -> None:
    source = Path(__file__).resolve().parents[3] / "examples" / "fdm_hysteresis_smoke.py"
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    pipeline = scene["study"]["study_pipeline"]
    node = next(item for item in pipeline["nodes"] if item.get("stage_kind") == "hysteresis")
    node["payload"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 2e-13}
    ]
    expected_sampling = node["payload"]["sampling"]

    rendered = render_scene_document_as_script(scene, _source_root=source.parent)
    assert 'study.save("m", every=2e-13)' in rendered
    assert "study.tableautosave(" in rendered
    canonical = tmp_path / "hysteresis_sampling_roundtrip.py"
    canonical.write_text(rendered, encoding="utf-8")
    roundtripped = fm.load_problem_from_script(canonical, lightweight_assets=True)
    actual_sampling = export_builder_draft(roundtripped)["stages"][0]["sampling"]
    assert actual_sampling == expected_sampling


def test_scene_document_round_trips_eigenmode_periodic_airbox_k0() -> None:
    builder = {
        "stages": [
            {
                "kind": "eigenmodes",
                "eigen_magnetostatic_bc": "periodic_airbox_k0",
            }
        ]
    }

    scene = build_scene_document_from_builder(builder)
    rebuilt = build_builder_from_scene_document(scene)

    assert rebuilt["stages"][0]["eigen_magnetostatic_bc"] == "periodic_airbox_k0"


def test_scene_document_preserves_declared_bias_field_sweep_order() -> None:
    builder = {
        "stages": [
            {
                "kind": "eigenmodes",
                "bias_field_sweep": {
                    "samples_a_per_m": [
                        [12_500.0, 0.0, 0.0],
                        [25_000.0, 0.0, 0.0],
                        [50_000.0, 0.0, 0.0],
                    ],
                    "equilibrium_policy": "continuation",
                    "ordering": "declared",
                    "continuation_seed": "previous_accepted_equilibrium",
                },
            }
        ]
    }

    scene = build_scene_document_from_builder(builder)
    rebuilt = build_builder_from_scene_document(scene)

    assert rebuilt["stages"][0]["bias_field_sweep"] == builder["stages"][0]["bias_field_sweep"]


def test_scene_document_round_trips_pinned_fem_domain_mesh_reference(
    tmp_path: Path,
) -> None:
    reference = {
        "source": "assets/sp4.fullmag-mesh",
        "sha256": "a" * 64,
        "build_requested": True,
    }
    source = tmp_path / "pinned_mesh.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('pinned-mesh')
study.engine('fem')
body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name='film')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
body.mesh(maximum_element_size=20e-9, algorithm_3d=1, order=1)
""",
        encoding="utf-8",
    )
    draft = export_builder_draft(fm.load_problem_from_script(source, lightweight_assets=True))
    draft["fem_domain_mesh"] = reference
    scene = build_scene_document_from_builder(draft)

    rebuilt = build_builder_from_scene_document(scene)
    overrides = builder_overrides_from_scene_document(scene)
    rendered = render_scene_document_as_script(scene)

    assert scene["study"]["fem_domain_mesh"] == reference
    assert rebuilt["fem_domain_mesh"] == reference
    assert overrides["fem_domain_mesh"] == reference
    assert (
        'study.mesh.load((Path(__file__).resolve().parent / '
        '"assets/sp4.fullmag-mesh"), expected_sha256="'
        + "a" * 64
        + '", build_requested=True)'
    ) in rendered


class TestSharedDomainMeshSceneRoundtrip(unittest.TestCase):
    def test_scene_document_round_trips_shared_domain_mesh_without_loading_mesh_asset(
        self,
    ) -> None:
        domain_mesh_source = "/user-data/fullmag-domain-roundtrip/relax.mesh.json"
        domain_mesh_path = Path(domain_mesh_source)
        with tempfile.TemporaryDirectory(prefix="fullmag-domain-roundtrip-") as temp_dir:
            tmp_path = Path(temp_dir)
            source = tmp_path / "explicit_domain_mesh.py"
            source.write_text(
                f"""import fullmag as fm
study = fm.study('explicit-domain-mesh')
study.engine('fem')
study.domain_mesh(
    source={domain_mesh_source!r},
    region_markers={{'left': 1, 'right': 2}},
    object_region_markers={{'left:core': 3}},
)
left = study.geometry(fm.Box(20e-9, 20e-9, 10e-9), name='left', geometry_name='left')
left.add_region('core', fm.Box(5e-9, 5e-9, 5e-9), region_id='left:core', realization_policy='conformal')
left.Ms = 800e3
left.Aex = 13e-12
left.m = fm.texture.uniform(1, 0, 0)
right = study.geometry(fm.Box(20e-9, 20e-9, 10e-9).translate((30e-9, 0, 0)), name='right', geometry_name='right')
right.Ms = 800e3
right.Aex = 13e-12
right.m = fm.texture.uniform(1, 0, 0)
study.run(1e-12)
""",
                encoding="utf-8",
            )

            path_open = Path.open

            def guarded_path_open(path: Path, *args, **kwargs):
                if path == domain_mesh_path:
                    raise AssertionError(
                        "lightweight scene capture opened the shared-domain mesh"
                    )
                return path_open(path, *args, **kwargs)

            builtin_open = builtins.open

            def guarded_builtin_open(file, *args, **kwargs):
                try:
                    is_domain_mesh = Path(file) == domain_mesh_path
                except (TypeError, ValueError):
                    is_domain_mesh = False
                if is_domain_mesh:
                    raise AssertionError(
                        "lightweight scene capture opened the shared-domain mesh"
                    )
                return builtin_open(file, *args, **kwargs)

            with patch.object(Path, "open", guarded_path_open), patch.object(
                builtins, "open", guarded_builtin_open
            ):
                loaded = fm.load_problem_from_script(source, lightweight_assets=True)
                expected_mode = "explicit_shared_domain_mesh"
                expected_regions = [
                    {"geometry_name": "left", "marker": 1},
                    {"geometry_name": "right", "marker": 2},
                ]
                expected_object_regions = [{"geometry_name": "left:core", "marker": 3}]
                captured = loaded.problem.runtime_metadata["mesh_workflow"]
                self.assertEqual(captured["domain_mesh_mode"], expected_mode)
                self.assertEqual(captured["domain_mesh_source"], domain_mesh_source)
                self.assertEqual(captured["domain_region_markers"], expected_regions)
                self.assertEqual(
                    captured["domain_object_region_markers"], expected_object_regions
                )

                draft = export_builder_draft(loaded)
                scene = build_scene_document_from_builder(draft)
                shared_domain_mesh = scene["study"]["shared_domain_mesh"]
                self.assertEqual(shared_domain_mesh.get("domain_mesh_mode"), expected_mode)
                self.assertEqual(
                    shared_domain_mesh.get("domain_mesh_source"), domain_mesh_source
                )
                self.assertEqual(
                    shared_domain_mesh.get("domain_region_markers"), expected_regions
                )
                self.assertEqual(
                    shared_domain_mesh.get("domain_object_region_markers"),
                    expected_object_regions,
                )

                overrides = builder_overrides_from_scene_document(scene)
                self.assertEqual(overrides["mesh"].get("domain_mesh_mode"), expected_mode)
                self.assertEqual(
                    overrides["mesh"].get("domain_mesh_source"), domain_mesh_source
                )
                self.assertEqual(
                    overrides["mesh"].get("domain_region_markers"), expected_regions
                )
                self.assertEqual(
                    overrides["mesh"].get("domain_object_region_markers"),
                    expected_object_regions,
                )

                canonical = render_scene_document_as_script(scene)
                self.assertIn(
                    f'study.domain_mesh(source="{domain_mesh_source}", '
                    'region_markers={"left": 1, "right": 2}, '
                    'object_region_markers={"left:core": 3}, marker_owners=',
                    canonical,
                )
                canonical_path = tmp_path / "explicit_domain_mesh_canonical.py"
                canonical_path.write_text(canonical, encoding="utf-8")
                reloaded = fm.load_problem_from_script(
                    canonical_path, lightweight_assets=True
                )
                reloaded_workflow = reloaded.problem.runtime_metadata["mesh_workflow"]
                self.assertEqual(reloaded_workflow["domain_marker_owners"], captured["domain_marker_owners"])
                self.assertEqual(reloaded_workflow["domain_mesh_mode"], expected_mode)
                self.assertEqual(
                    reloaded_workflow["domain_mesh_source"], domain_mesh_source
                )
                self.assertEqual(
                    reloaded_workflow["domain_region_markers"], expected_regions
                )
                self.assertEqual(
                    reloaded_workflow["domain_object_region_markers"],
                    expected_object_regions,
                )


def test_pinned_mesh_scene_keeps_authored_default_per_object_algorithm() -> None:
    overrides = {
        "fem_domain_mesh": {
            "source": "assets/sp4.fullmag-mesh",
            "sha256": "a" * 64,
            "build_requested": True,
        },
        "geometries": [
            {"mesh": {"algorithm_2d": 6, "algorithm_3d": 1}},
        ],
    }

    _omit_scene_mesh_editor_defaults(overrides)

    assert overrides["geometries"][0]["mesh"]["algorithm_3d"] == 1


def test_scene_document_exports_and_reloads_canonical_k0_problem_ir(tmp_path: Path) -> None:
    source = tmp_path / "k0.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('k0')
study.engine('fem')
study.device('cpu', precision='double')
study.pbc(x=True, y=True, demag='periodic_airbox_k0')
body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name='film')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
study.demag()
study.save('spectrum')
study.stages.add_eigenmodes(target='frequency_window', frequency_min=1e9, frequency_max=2e9, include_demag=True, magnetostatic_bc='periodic_airbox_k0', k_vector=(0.0, 0.0, 0.0), bc=fm.PeriodicBC(['x_faces', 'y_faces']))
""",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    draft = export_builder_draft(loaded)
    scene = build_scene_document_from_builder(draft)
    rewritten = rewrite_loaded_problem_script(
        loaded, overrides=builder_overrides_from_scene_document(scene)
    )["rendered_source"]
    exported = tmp_path / "k0_exported.py"
    exported.write_text(rewritten, encoding="utf-8")
    reloaded = fm.load_problem_from_script(exported, lightweight_assets=True)

    assert reloaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"] == loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]


def test_public_gpu_round_trips_through_scene_document_without_legacy_cuda_alias(
    tmp_path: Path,
) -> None:
    source = tmp_path / "public_gpu.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('public_gpu')
study.engine('fem')
study.device('gpu', precision='double')
body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name='film')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
""",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)

    runtime = loaded.problem.to_ir(include_geometry_assets=False)["problem_meta"][
        "runtime_metadata"
    ]["runtime_selection"]
    assert runtime["device"] == "gpu"

    draft = export_builder_draft(loaded)
    assert draft["requested_device"] == "gpu"
    scene = build_scene_document_from_builder(draft)
    assert scene["study"]["requested_device"] == "gpu"

    rendered_scene = render_scene_document_as_script(
        scene,
        include_authored_stages=False,
        include_legacy_relax_stages=False,
    )
    assert 'study.device("gpu", precision="double")' in rendered_scene
    assert "cuda:0" not in rendered_scene

    rendered_source = rewrite_loaded_problem_script(loaded)["rendered_source"]
    assert 'study.device("gpu", precision="double")' in rendered_source

    legacy_source = tmp_path / "legacy_cuda.py"
    legacy_source.write_text(
        source.read_text(encoding="utf-8").replace(
            "study.device('gpu', precision='double')",
            "study.device('cuda:0', precision='double')",
        ),
        encoding="utf-8",
    )
    legacy_loaded = fm.load_problem_from_script(legacy_source, lightweight_assets=True)
    legacy_runtime = legacy_loaded.problem.to_ir(include_geometry_assets=False)[
        "problem_meta"
    ]["runtime_metadata"]["runtime_selection"]
    assert legacy_runtime["device"] == "cuda"
    legacy_rendered = rewrite_loaded_problem_script(legacy_loaded)["rendered_source"]
    assert 'study.device("cuda:0", precision="double")' in legacy_rendered


def test_k0_requested_cpu_and_gpu_intent_survives_problem_ir(tmp_path: Path) -> None:
    for device in ("cpu", "cuda"):
        source = tmp_path / f"k0_{device}.py"
        source.write_text(
            f"""import fullmag as fm
study = fm.study('k0')
study.engine('fem')
study.device('{device}', precision='double')
study.pbc(x=True, y=True, demag='periodic_airbox_k0')
body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name='film')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
study.demag()
study.save('spectrum')
study.stages.add_eigenmodes(target='frequency_window', frequency_min=1e9, frequency_max=2e9, include_demag=True, magnetostatic_bc='periodic_airbox_k0', k_vector=(0.0, 0.0, 0.0), bc=fm.PeriodicBC(['x_faces', 'y_faces']))
""", encoding="utf-8")
        ir = fm.load_problem_from_script(source, lightweight_assets=True).stages[0].problem.to_ir(include_geometry_assets=False)
        assert ir["backend_policy"]["requested_backend"] == "fem"
        assert ir["backend_policy"]["execution_precision"] == "double"
        assert ir["validation_profile"]["execution_mode"] == "strict"
        assert ir["problem_meta"]["runtime_metadata"]["runtime_selection"]["device"] == device

def test_scene_round_trip_preserves_authored_global_mesh_order(tmp_path: Path) -> None:
    from fullmag.runtime.loader import load_problem_from_script

    for order in (None, 1, 2):
        order_arg = "" if order is None else f", order={order}"
        source = tmp_path / f"mesh_order_{order}.py"
        source.write_text(
            "import fullmag as fm\n"
            "study = fm.study('mesh-order-roundtrip')\n"
            "study.engine('fem')\n"
            f"study.objects.mesh.defaults(maximum_element_size=20e-9{order_arg})\n"
            "film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name='film')\n"
            "film.Ms = 800e3\n"
            "film.Aex = 13e-12\n"
            "study.stages.add_run(stage_id='run', until=1e-12)\n",
            encoding="utf-8",
        )
        loaded = load_problem_from_script(source, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        assert builder_overrides_from_scene_document(scene)["mesh"]["order"] == order
        exported = tmp_path / f"exported_mesh_order_{order}.py"
        exported.write_text(render_scene_document_as_script(scene), encoding="utf-8")
        reloaded = load_problem_from_script(exported, lightweight_assets=True)
        rebuilt = build_scene_document_from_builder(export_builder_draft(reloaded))
        assert builder_overrides_from_scene_document(rebuilt)["mesh"]["order"] == order


def test_scene_document_round_trips_material_constitutive_visualization_hint(
    tmp_path: Path,
) -> None:
    import pytest

    source = tmp_path / "material_constitutive_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('material-constitutive-roundtrip')
study.engine('fem')
study.airbox.visualization(show=True, opacity=35.0)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name='film')
body.Ms = 800e3
body.Aex = 13e-12
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_run(stage_id='run', until=1e-12)
""",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))

    constitutive_payload = {
        "mat:film": {
            "gamma": 1.847e11,
            "lande_g": 2.1,
            "conductivity": 5.8e6,
            "density": 8900.0,
            "magnetoelastic": {
                "enabled": True,
                "b1": -6.2e6,
                "b2": -4.3e6,
                "c11": 2.5e11,
                "c12": 1.6e11,
                "c44": 1.18e11,
            },
        }
    }
    scene["study"].setdefault("visualization_hint", {})[
        "material_constitutive"
    ] = constitutive_payload

    rebuilt_builder = build_builder_from_scene_document(scene)
    assert (
        rebuilt_builder["visualization_hint"]["material_constitutive"]
        == constitutive_payload
    )
    overrides = builder_overrides_from_scene_document(scene)
    assert (
        overrides["visualization_hint"]["material_constitutive"]
        == constitutive_payload
    )
    assert overrides["visualization_hint"]["airbox"]["show"] is True

    # 1. Direct SceneDocument -> canonical script -> reload -> SceneDocument round-trip
    rendered_direct = render_scene_document_as_script(scene)
    assert "fm.runtime_metadata('material_constitutive'" in rendered_direct
    assert "study.airbox.visualization(" in rendered_direct

    exported_direct = tmp_path / "exported_direct.py"
    exported_direct.write_text(rendered_direct, encoding="utf-8")
    reloaded_direct = fm.load_problem_from_script(exported_direct, lightweight_assets=True)
    rebuilt_scene_direct = build_scene_document_from_builder(
        export_builder_draft(reloaded_direct)
    )
    assert (
        rebuilt_scene_direct["study"]["visualization_hint"]["material_constitutive"]
        == constitutive_payload
    )
    assert (
        rebuilt_scene_direct["study"]["visualization_hint"]["airbox"]["show"]
        is True
    )

    # 2. Loaded script + SceneDocument overrides -> rewrite -> reload round-trip
    rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
        "rendered_source"
    ]
    exported_rewrite = tmp_path / "exported_rewrite.py"
    exported_rewrite.write_text(rewritten, encoding="utf-8")
    reloaded_rewrite = fm.load_problem_from_script(
        exported_rewrite, lightweight_assets=True
    )
    rebuilt_scene_rewrite = build_scene_document_from_builder(
        export_builder_draft(reloaded_rewrite)
    )
    assert (
        rebuilt_scene_rewrite["study"]["visualization_hint"]["material_constitutive"]
        == constitutive_payload
    )

    # 3. Unsupported fields inside material_constitutive are rejected explicitly
    bad_scene = build_scene_document_from_builder(export_builder_draft(loaded))
    bad_scene["study"]["visualization_hint"] = {
        "material_constitutive": {"mat:film": {"unknown_knob": 1.0}}
    }
    with pytest.raises(ValueError, match="unsupported fields"):
        build_builder_from_scene_document(bad_scene)


if __name__ == "__main__":
    unittest.main()


def test_scene_script_round_trip_preserves_hidden_cpw_geometry(tmp_path: Path) -> None:
    authored = tmp_path / "cpw.py"
    authored.write_text(
        """import fullmag as fm
study = fm.study("CPW visibility")
study.engine("fem")
study.objects.mesh.defaults(maximum_element_size=60e-9, order=1)
for name in ("copper_source", "open_gsg", "sampling"):
    shape = fm.Box(name=name, size=(1e-6, 10e-9, 10e-9))
    study.geometry_object(shape, name=name, type="geometry", object_id=name)
""",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(authored, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert all(obj["visible"] for obj in scene["objects"])
    source = next(obj for obj in scene["objects"] if obj["id"] == "copper_source")
    source["visible"] = False

    canonical = tmp_path / "canonical.py"
    canonical.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    reloaded = fm.load_problem_from_script(canonical, lightweight_assets=True)
    restored = build_scene_document_from_builder(export_builder_draft(reloaded))
    assert {obj["id"]: obj["visible"] for obj in restored["objects"]} == {
        "copper_source": False, "open_gsg": True, "sampling": True,
    }
    assert [g.geometry_name for g in reloaded.problem.auxiliary_geometries] == [
        g.geometry_name for g in loaded.problem.auxiliary_geometries
    ]
    next(obj for obj in restored["objects"] if obj["id"] == "copper_source")["visible"] = True
    rewritten = rewrite_loaded_problem_script(
        reloaded, overrides=builder_overrides_from_scene_document(restored)
    )["rendered_source"]
    canonical.write_text(rewritten, encoding="utf-8")
    all_visible = fm.load_problem_from_script(canonical, lightweight_assets=True)
    restored_again = build_scene_document_from_builder(export_builder_draft(all_visible))
    assert all(obj["visible"] for obj in restored_again["objects"])
