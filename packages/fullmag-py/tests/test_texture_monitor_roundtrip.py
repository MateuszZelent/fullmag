"""Round-trip, lowering, backward-compatibility, and validation tests for TextureMonitor (Task 02)."""

from __future__ import annotations

import math
from pathlib import Path
from tempfile import TemporaryDirectory
import textwrap

import pytest

import fullmag as fm
from fullmag.model.texture_monitor import (
    TextureMonitor,
    TextureMonitorConfig,
    TextureSupportSpec,
)
from fullmag.runtime.script_builder import (
    render_loaded_problem_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.script_builder.domains.outputs_monitors import (
    emit_outputs_monitors,
)
from fullmag.runtime.script_builder.render import render_statement
from fullmag.world import (
    begin_script_capture,
    capture_declared_stages,
    finish_script_capture,
)


@pytest.fixture(autouse=True)
def _reset_world() -> None:
    fm.reset()
    yield
    fm.reset()


def _load_script(source: str, tmp_path: Path, filename: str = "study_textures.py"):
    script_path = tmp_path / filename
    script_path.write_text(textwrap.dedent(source), encoding="utf-8")
    return fm.load_problem_from_script(script_path, lightweight_assets=True)


def test_legacy_study_without_texture_monitor_preserves_backward_serialization(
    tmp_path: Path,
) -> None:
    """Studies without texture monitors must have zero texture_monitor IR entries."""
    loaded = _load_script(
        """
        import fullmag as fm

        study = fm.study("legacy_no_textures")
        study.engine("fdm")
        study.device("cpu", precision="double")
        film = study.geometry(fm.Box(100e-9, 100e-9, 2e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.02
        film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
        film.mesh(cell_size=(5e-9, 5e-9, 2e-9))
        study.save("m", every=20e-12)
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=10)
        study.stages.add_run(stage_id="run", until=100e-12)
        """,
        tmp_path,
    )
    assert len(loaded.stages) == 2
    for stage in loaded.stages:
        ir = stage.problem.to_ir(include_geometry_assets=False)
        assert ir["planar_monitors"] == []
        assert "texture_monitors" not in ir
        assert "texture_monitors" not in ir["problem_meta"]["runtime_metadata"]
        outputs = ir["study"]["sampling"]["outputs"]
        assert all(entry["kind"] != "texture_monitor" for entry in outputs)


def test_add_textures_lowers_to_sampling_outputs_for_targeted_stage_and_preserves_auto_device(
    tmp_path: Path,
) -> None:
    """study.monitors.add_textures lowers to {'kind': 'texture_monitor', ...} in sampling.outputs."""
    loaded = _load_script(
        """
        import fullmag as fm
        from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec

        study = fm.study("skyrmion_live_monitor")
        study.engine("fdm")
        study.device("auto", precision="double")
        film = study.geometry(fm.Box(200e-9, 200e-9, 2e-9), name="film")
        film.Ms = 384e3
        film.Aex = 8.78e-12
        film.alpha = 0.05
        film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
        film.mesh(cell_size=(2e-9, 2e-9, 2e-9))

        study.monitors.add_textures(
            monitor_id="skx-mon-1",
            name="skyrmion_midplane",
            stage_id="drive",
            support=TextureSupportSpec(
                object_id="film",
                plane="xy",
                slice_mode="coordinate",
                slice_coordinate_m=0.0,
                roi_bounds_m=(-90e-9, 90e-9, -90e-9, 90e-9),
            ),
            every_s=10e-12,
            storage="replayable",
            config=TextureMonitorConfig(
                texture_family="skyrmion",
                min_abs_mz=0.45,
                charge_threshold=0.30,
                max_cores=8,
            ),
            analysis_device="auto",
        )
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=50)
        study.stages.add_run(stage_id="drive", until=500e-12)
        study.stages.add_run(stage_id="post", until=200e-12)
        """,
        tmp_path,
    )

    relax_ir = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
    drive_ir = loaded.stages[1].problem.to_ir(include_geometry_assets=False)
    post_ir = loaded.stages[2].problem.to_ir(include_geometry_assets=False)

    assert relax_ir["study"]["sampling"]["outputs"] == []
    assert post_ir["study"]["sampling"]["outputs"] == []

    drive_outputs = drive_ir["study"]["sampling"]["outputs"]
    assert len(drive_outputs) == 1
    mon_ir = drive_outputs[0]
    assert mon_ir["kind"] == "texture_monitor"
    assert mon_ir["monitor_id"] == "skx-mon-1"
    assert mon_ir["name"] == "skyrmion_midplane"
    assert mon_ir["stage_id"] == "drive"
    assert mon_ir["object_id"] == "film"
    assert mon_ir["every_s"] == pytest.approx(10e-12)
    assert mon_ir["storage_policy"] == "replayable"
    assert mon_ir["texture_family"] == "skyrmion"
    # Critical contract: 'auto' must NOT disappear into 'cpu'
    assert mon_ir["analysis_device"] == "auto"
    assert mon_ir["support"]["plane"] == "xy"
    assert mon_ir["support"]["slice_mode"] == "coordinate"
    assert mon_ir["support"]["slice_coordinate_m"] == pytest.approx(0.0)
    assert mon_ir["support"]["roi_bounds_m"] == pytest.approx(
        [-90e-9, 90e-9, -90e-9, 90e-9]
    )
    assert mon_ir["config"]["min_abs_mz"] == pytest.approx(0.45)
    assert mon_ir["config"]["charge_threshold"] == pytest.approx(0.30)
    assert mon_ir["config"]["max_cores"] == 8


def test_add_textures_after_stage_declaration_and_unscoped_stage_id(
    tmp_path: Path,
) -> None:
    """Monitors declared after add_run or with stage_id=None attach to physical-time stages only."""
    loaded = _load_script(
        """
        import fullmag as fm

        study = fm.study("post_declared_monitor")
        study.engine("fdm")
        film = study.geometry(fm.Box(120e-9, 120e-9, 4e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        film.mesh(cell_size=(4e-9, 4e-9, 4e-9))

        study.monitors.add_textures(
            monitor_id="all-runs",
            name="global_tracks",
            stage_id=None,
            support={"object_id": "film", "plane": "xy", "slice_mode": "midplane"},
            every_s=25e-12,
            storage="tracks",
            config={"texture_family": "vortex"},
            analysis_device="cpu",
        )
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=20)
        study.stages.add_run(stage_id="run_a", until=100e-12)
        study.stages.add_run(stage_id="run_b", until=200e-12)
        study.monitors.add_textures(
            monitor_id="only-b",
            name="preview_b",
            stage_id="run_b",
            support={"object_id": "film", "plane": "xy", "slice_mode": "layer", "layer_index": 0},
            every_s=50e-12,
            storage="preview",
        )
        """,
        tmp_path,
    )
    relax_outputs = loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    run_a_outputs = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    run_b_outputs = loaded.stages[2].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]

    assert relax_outputs == []
    assert [o["monitor_id"] for o in run_a_outputs] == ["all-runs"]
    assert [o["monitor_id"] for o in run_b_outputs] == ["all-runs", "only-b"]


def test_script_export_round_trips_texture_monitor_ir_identically(
    tmp_path: Path,
) -> None:
    """LoadedProblem -> canonical script export -> reload preserves exact TextureMonitor IR."""
    loaded = _load_script(
        """
        import fullmag as fm
        from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec

        study = fm.study("roundtrip_texture_monitor")
        study.engine("fdm")
        study.device("cpu", precision="double")
        disk = study.geometry(fm.Box(160e-9, 160e-9, 10e-9), name="disk")
        disk.Ms = 800e3
        disk.Aex = 13e-12
        disk.alpha = 0.01
        disk.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
        disk.mesh(cell_size=(4e-9, 4e-9, 5e-9))

        study.save("m", every=50e-12)
        study.monitors.add_textures(
            monitor_id="vortex-track-1",
            name="vortex_core_track",
            stage_id="excite",
            support=TextureSupportSpec(
                object_id="disk",
                plane="xy",
                slice_mode="slab_average",
                slab_thickness_m=5e-9,
                roi_bounds_m=(-75e-9, 75e-9, -75e-9, 75e-9),
            ),
            every_s=5e-12,
            storage="replayable",
            config=TextureMonitorConfig(
                texture_family="vortex",
                min_abs_mz=0.5,
                power=4.0,
            ),
            analysis_device="auto",
        )
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=25)
        study.stages.add_run(stage_id="excite", until=200e-12)
        """,
        tmp_path,
        filename="original.py",
    )

    rendered = render_loaded_problem_as_script(loaded)
    assert "study.monitors.add_textures(" in rendered
    assert 'analysis_device="auto"' in rendered

    reloaded = _load_script(rendered, tmp_path, filename="rewritten.py")
    assert len(reloaded.stages) == 2

    orig_relax_outputs = loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    new_relax_outputs = reloaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    assert orig_relax_outputs == new_relax_outputs

    orig_excite_outputs = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    new_excite_outputs = reloaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    assert orig_excite_outputs == new_excite_outputs

    rewritten_bundle = rewrite_loaded_problem_script(loaded)
    assert "study.monitors.add_textures(" in str(rewritten_bundle["rendered_source"])


def test_statement_ir_emitter_renders_texture_monitors() -> None:
    mon = TextureMonitor(
        monitor_id="lat-1",
        name="lattice_watch",
        stage_id="run",
        every_s=20e-12,
        storage="tracks",
        support=TextureSupportSpec(object_id="film", plane="xy", slice_mode="midplane"),
        config=TextureMonitorConfig(texture_family="lattice"),
        analysis_device="cpu",
    )
    stmts = emit_outputs_monitors({"texture_monitors": [mon.to_ir()]}, surface="study")
    rendered_lines: list[str] = []
    for stmt in stmts:
        rendered_lines.extend(render_statement(stmt))
    joined = "\n".join(rendered_lines)
    assert "study.monitors.add_textures(" in joined
    assert 'monitor_id="lat-1"' in joined
    assert 'storage="tracks"' in joined


@pytest.mark.parametrize("bad_every", [0.0, -1e-12, math.nan, math.inf, -math.inf, True])
def test_rejects_non_positive_or_non_finite_period(bad_every: object) -> None:
    with pytest.raises((ValueError, TypeError)):
        TextureMonitor(
            name="bad_period",
            every_s=bad_every,  # type: ignore[arg-type]
        )


def test_rejects_invalid_mask_and_roi_bounds() -> None:
    # Inverted u bounds
    with pytest.raises(ValueError, match="roi_bounds_m"):
        TextureSupportSpec(roi_bounds_m=(50e-9, -50e-9, -20e-9, 20e-9))

    # Inverted v bounds
    with pytest.raises(ValueError, match="roi_bounds_m"):
        TextureSupportSpec(roi_bounds_m=(-50e-9, 50e-9, 20e-9, 20e-9))

    # Wrong tuple length
    with pytest.raises(ValueError, match="roi_bounds_m"):
        TextureSupportSpec(roi_bounds_m=(-50e-9, 50e-9))  # type: ignore[arg-type]

    # Empty whitespace mask_id
    with pytest.raises(ValueError, match="mask_id"):
        TextureSupportSpec(mask_id="   ")

    # Region without object_id
    with pytest.raises(ValueError, match="object_id"):
        TextureSupportSpec(region_id="core_region")

    # Missing coordinate when slice_mode == 'coordinate'
    with pytest.raises(ValueError, match="slice_coordinate_m"):
        TextureSupportSpec(slice_mode="coordinate")

    # Negative layer_index when slice_mode == 'layer'
    with pytest.raises(ValueError, match="layer_index"):
        TextureSupportSpec(slice_mode="layer", layer_index=-1)


def test_rejects_forced_unsupported_gpu_analysis_device() -> None:
    """Forced GPU analysis must fail closed without silent CPU fallback."""
    study = fm.study("forced_gpu_reject")
    study.engine("fdm")
    film = study.geometry(fm.Box(100e-9, 100e-9, 2e-9), name="film")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.01

    with pytest.raises(ValueError, match="analysis_device"):
        study.monitors.add_textures(
            name="gpu_mon",
            support={"object_id": "film"},
            every_s=10e-12,
            analysis_device="gpu",
        )

    with pytest.raises(ValueError, match="analysis_device"):
        TextureMonitor(name="cuda_mon", every_s=10e-12, analysis_device="cuda:0")  # type: ignore[arg-type]


def test_rejects_missing_target_object_and_incompatible_or_missing_stage(
    tmp_path: Path,
) -> None:
    """Missing target object_id, relax/eigen stage_id, or nonexistent stage_id must raise ValueError."""
    study = fm.study("target_and_stage_validation")
    study.engine("fdm")
    film = study.geometry(fm.Box(100e-9, 100e-9, 2e-9), name="film")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.01
    film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
    film.mesh(cell_size=(5e-9, 5e-9, 2e-9))

    # Missing target object
    with pytest.raises(ValueError, match="unknown_disk"):
        study.monitors.add_textures(
            name="missing_obj",
            support={"object_id": "unknown_disk"},
            every_s=10e-12,
        )

    # Incompatible already-declared relax stage
    study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=10)
    with pytest.raises(ValueError, match="relax"):
        study.monitors.add_textures(
            name="on_relax",
            stage_id="relax",
            support={"object_id": "film"},
            every_s=10e-12,
        )

    # Incompatible eigenmodes stage declared AFTER monitor targeting that stage_id
    fm.reset()
    study2 = fm.study("incompatible_future_stage")
    study2.engine("fem")
    disk = study2.geometry(fm.Box(100e-9, 100e-9, 5e-9), name="disk")
    disk.Ms = 800e3
    disk.Aex = 13e-12
    disk.alpha = 0.01
    disk.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
    study2.monitors.add_textures(
        name="on_eigen",
        stage_id="eig",
        support={"object_id": "disk"},
        every_s=10e-12,
    )
    with pytest.raises(ValueError, match="eig"):
        study2.stages.add_eigenmodes(stage_id="eig", count=4)

    # Undeclared / typo stage_id rejected upon script loading
    with pytest.raises(ValueError, match="missing_stage"):
        _load_script(
            """
            import fullmag as fm

            study = fm.study("typo_stage")
            study.engine("fdm")
            film = study.geometry(fm.Box(100e-9, 100e-9, 2e-9), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.01
            film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
            film.mesh(cell_size=(5e-9, 5e-9, 2e-9))
            study.monitors.add_textures(
                name="dangling",
                stage_id="missing_stage",
                support={"object_id": "film"},
                every_s=10e-12,
            )
            study.stages.add_run(stage_id="actual_run", until=50e-12)
            """,
            tmp_path,
            filename="dangling_stage.py",
        )


def test_duplicate_monitor_names_and_ids_rejected_across_planar_and_textures() -> None:
    study = fm.study("dup_monitors")
    film = study.geometry(fm.Box(100e-9, 100e-9, 2e-9), name="film")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.01

    study.monitors.add_planar(
        monitor_id="mon-1",
        name="shared_name",
        target=fm.MonitorTarget.object("film"),
        frame=fm.PlanarFrame.xy(position=0.0, extent=fm.PlanarExtent.target_bounds()),
        operator=fm.PlaneSample(),
    )
    with pytest.raises(ValueError, match="duplicate"):
        study.monitors.add_textures(
            name="shared_name",
            support={"object_id": "film"},
            every_s=10e-12,
        )
    with pytest.raises(ValueError, match="duplicate"):
        study.monitors.add_textures(
            monitor_id="mon-1",
            name="distinct_name",
            support={"object_id": "film"},
            every_s=10e-12,
        )


def test_rust_texture_monitor_ir_compat_slice_modes_roi_shapes_config_passthrough_and_every_seconds(
    tmp_path: Path,
) -> None:
    """Matches crates/fullmag-ir/src/texture_monitor.rs slice_mode, roi_bounds_m, extra config keys, and every_seconds."""
    # 1. Rejects non-Rust 'mean_occupied' slice_mode so Python never emits invalid Rust IR
    with pytest.raises(ValueError, match="slice_mode"):
        TextureSupportSpec(slice_mode="mean_occupied")  # type: ignore[arg-type]

    # 2. Accepts all canonical Rust slice modes & serde aliases, normalizing to canonical Rust strings
    assert TextureSupportSpec(slice_mode="auto").to_ir()["slice_mode"] == "auto"
    assert TextureSupportSpec(slice_mode="depth_profile").to_ir()["slice_mode"] == "depth_profile"
    assert TextureSupportSpec(slice_mode="profile").to_ir()["slice_mode"] == "depth_profile"  # type: ignore[arg-type]
    assert (
        TextureSupportSpec(slice_mode="layer_index", layer_index=3).to_ir()["slice_mode"]
        == "layer_index"
    )
    assert (
        TextureSupportSpec(slice_mode="layer", layer_index=3).to_ir()["slice_mode"]
        == "layer_index"
    )
    assert (
        TextureSupportSpec(slice_mode="position", slice_coordinate_m=1e-9).to_ir()["slice_mode"]  # type: ignore[arg-type]
        == "coordinate"
    )

    # 3. Normalizes all 3 Rust TextureRoiBoundsIR variants: Flat [4], Pairs [[2],[2]], Named {u_min_m..v_max_m}
    expected_roi = (-80e-9, 80e-9, -40e-9, 40e-9)
    assert TextureSupportSpec(roi_bounds_m=[-80e-9, 80e-9, -40e-9, 40e-9]).roi_bounds_m == pytest.approx(expected_roi)  # type: ignore[arg-type]
    assert TextureSupportSpec(roi_bounds_m=[[-80e-9, 80e-9], [-40e-9, 40e-9]]).roi_bounds_m == pytest.approx(expected_roi)  # type: ignore[arg-type]
    assert TextureSupportSpec(
        roi_bounds_m={"u_min_m": -80e-9, "u_max_m": 80e-9, "v_min_m": -40e-9, "v_max_m": 40e-9}  # type: ignore[arg-type]
    ).roi_bounds_m == pytest.approx(expected_roi)

    # 4. Full Rust TextureMonitorIR payload with every_seconds, layer_index, Named ROI, and TextureConfigV1 extra keys
    rust_payload = {
        "kind": "texture_monitor",
        "monitor_id": "rust-mon-42",
        "name": "rust_roundtrip",
        "stage_id": "drive",
        "object_id": "film",
        "support": {
            "plane": "auto",
            "slice_mode": "layer_index",
            "layer_index": 2,
            "roi_bounds_m": {
                "u_min_m": -60e-9,
                "u_max_m": 60e-9,
                "v_min_m": -30e-9,
                "v_max_m": 30e-9,
            },
        },
        "every_seconds": 15e-12,
        "storage_policy": "tracks",
        "texture_family": "skyrmion",
        "analysis_device": "auto",
        "config": {
            "core_threshold_mn": 0.42,
            "contour_level_mn": 0.0,
            "ambiguity_margin_min": 0.25,
            "max_speed_m_s": 450.0,
        },
    }
    mon = TextureMonitor.from_ir(rust_payload)
    assert mon.every_s == pytest.approx(15e-12)
    assert mon.support.plane == "auto"
    assert mon.support.slice_mode == "layer_index"
    assert mon.support.layer_index == 2
    assert mon.support.roi_bounds_m == pytest.approx((-60e-9, 60e-9, -30e-9, 30e-9))
    ir_out = mon.to_ir()
    assert ir_out["config"]["core_threshold_mn"] == pytest.approx(0.42)
    assert ir_out["config"]["contour_level_mn"] == pytest.approx(0.0)
    assert ir_out["config"]["ambiguity_margin_min"] == pytest.approx(0.25)
    assert ir_out["config"]["max_speed_m_s"] == pytest.approx(450.0)
    assert ir_out["config"]["texture_family"] == "skyrmion"

    # 5. Also round-trips extra TextureConfigV1 keys through full Python script export -> reload!
    loaded = _load_script(
        """
        import fullmag as fm

        study = fm.study("extra_config_roundtrip")
        study.engine("fdm")
        film = study.geometry(fm.Box(160e-9, 100e-9, 6e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.02
        film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
        film.mesh(cell_size=(4e-9, 4e-9, 2e-9))
        study.monitors.add_textures(
            monitor_id="extra-cfg-1",
            name="depth_watch",
            stage_id="run",
            support={
                "object_id": "film",
                "plane": "auto",
                "slice_mode": "depth_profile",
                "roi_bounds_m": [[-60e-9, 60e-9], [-40e-9, 40e-9]],
            },
            every_s=10e-12,
            config={
                "texture_family": "skyrmion",
                "core_threshold_mn": 0.4,
                "ambiguity_margin_min": 0.22,
            },
            analysis_device="auto",
        )
        study.stages.add_run(stage_id="run", until=100e-12)
        """,
        tmp_path,
        filename="extra_cfg.py",
    )
    rendered = render_loaded_problem_as_script(loaded)
    reloaded = _load_script(rendered, tmp_path, filename="extra_cfg_reloaded.py")
    out0 = loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"][0]
    out1 = reloaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"][0]
    assert out0 == out1
    assert out1["support"]["slice_mode"] == "depth_profile"
    assert out1["config"]["core_threshold_mn"] == pytest.approx(0.4)
    assert out1["config"]["ambiguity_margin_min"] == pytest.approx(0.22)


def test_texture_monitor_scene_script_ir_roundtrip(tmp_path: Path) -> None:
    from fullmag.runtime.scene_document import build_scene_document_from_builder
    from fullmag.runtime.script_builder import export_builder_draft
    from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem
    from fullmag.runtime.script_builder.render import render_scene_document_as_script

    loaded = _load_script(
        """
        import fullmag as fm
        study = fm.study("scene_texture_roundtrip")
        study.engine("fdm")
        study.device("cpu", precision="double")
        film = study.geometry(fm.Box(120e-9, 120e-9, 4e-9), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        film.mesh(cell_size=(4e-9, 4e-9, 4e-9))
        study.monitors.add_textures(
            monitor_id="tracks-1", name="vortex", stage_id="drive",
            support={"object_id": "film", "plane": "xy", "slice_mode": "midplane",
                     "roi_bounds_m": [-40e-9, 40e-9, -30e-9, 30e-9]},
            every_s=5e-12, storage="replayable",
            config={"texture_family": "vortex", "min_abs_mz": 0.4},
            analysis_device="auto",
        )
        study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=20)
        study.stages.add_run(stage_id="drive", until=100e-12)
        """,
        tmp_path,
    )
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert scene["monitors"]["textures"][0]["monitor_id"] == "tracks-1"
    # The Rust typed support stores object identity on the monitor itself.
    scene["monitors"]["textures"][0]["support"].pop("object_id", None)
    scene["monitors"]["textures"][0].pop("kind", None)
    rendered = render_scene_document_as_script(scene, _source_root=tmp_path)
    assert rendered.count("study.monitors.add_textures(") == 1
    reloaded = _load_script(rendered, tmp_path, "from_scene.py")
    materialized = materialize_loaded_problem(scene, source_root=tmp_path, lightweight_assets=True)

    def stage_outputs(result):
        return [
            [output for output in stage.problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
             if output.get("kind") == "texture_monitor"]
            for stage in result.stages
        ]

    expected = stage_outputs(loaded)
    assert expected[0] == []
    assert len(expected[1]) == 1
    assert stage_outputs(reloaded) == expected
    assert stage_outputs(materialized) == expected


def test_texture_monitor_name_alias_resolves_to_stable_object_id(tmp_path: Path) -> None:
    from fullmag.runtime.scene_document import build_scene_document_from_builder
    from fullmag.runtime.script_builder import export_builder_draft

    loaded = _load_script(
        """
        import fullmag as fm
        study = fm.study("alias_texture")
        study.engine("fdm")
        film = study.geometry(fm.Box(120e-9, 120e-9, 4e-9), name="film", object_id="object:film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        film.mesh(cell_size=(4e-9, 4e-9, 4e-9))
        study.monitors.add_textures(name="vortex", monitor_id="tracks-1", stage_id="drive",
            support={"object_id": "film", "plane": "xy"}, every_s=5e-12)
        study.stages.add_run(stage_id="drive", until=100e-12)
        """, tmp_path,
    )
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    monitor = scene["monitors"]["textures"][0]
    assert monitor["object_id"] == "object:film"
    assert monitor["support"]["object_id"] == "object:film"
    outputs = loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["sampling"]["outputs"]
    assert next(item for item in outputs if item["kind"] == "texture_monitor")["object_id"] == "object:film"
