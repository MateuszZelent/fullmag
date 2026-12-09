from __future__ import annotations

from pathlib import Path
import re

import fullmag as fm
import pytest
from fullmag.model.canonical import canonical_json_bytes
from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


def _without_source_identity(problem_ir: dict[str, object]) -> dict[str, object]:
    comparable = dict(problem_ir)
    problem_meta = dict(comparable["problem_meta"])
    problem_meta.pop("script_source", None)
    problem_meta.pop("source_hash", None)
    runtime_metadata = dict(problem_meta.get("runtime_metadata") or {})
    runtime_metadata.pop("output_storage_source_stem", None)
    # The scene has an editor asset inventory that a hand-written script may omit.
    runtime_metadata.pop("material_assets", None)
    problem_meta["runtime_metadata"] = runtime_metadata
    comparable["problem_meta"] = problem_meta
    return comparable


def _assert_output_storage_source_stem_contract(
    scene_ir: dict[str, object],
    reference_ir: dict[str, object],
    reference_stem: str,
) -> None:
    scene_runtime = scene_ir["problem_meta"]["runtime_metadata"]
    reference_runtime = reference_ir["problem_meta"]["runtime_metadata"]
    assert "output_storage_source_stem" not in scene_runtime
    assert reference_runtime["output_storage_source_stem"] == reference_stem


def _validated_postprocessing_analysis() -> dict[str, object]:
    """Fixture matching the non-physical shape accepted by Rust authoring."""
    return {
        "postprocessing_definitions": [
            {
                "definition_id": "dispersion-mode-1",
                "revision": 2,
                "module_id": "analysis.dispersion",
                "module_version": "0.1.0",
                "definition_schema": "analysis.dispersion.mode_visualization.v1",
                "node_kind": "analysis.dispersion.mode_visualization",
                "label": "Branch 1 · ky +15 rad/um · 12.025 GHz",
                "data_ref": {
                    "run_id": "run-1",
                    "dataset_id": "modal-k-path",
                    "dataset_revision": "r7",
                    "sample_id": "sample-0006",
                    "item_id": "mode-0001",
                },
                "settings": {
                    "placement": "beside",
                    "part": "real",
                    "component": "y",
                },
            }
        ]
    }


def test_rotated_dmi_without_exchange_round_trips_for_fully_periodic_3d() -> None:
    pbc = {
        "axes": ["periodic", "periodic", "periodic"],
        "demag": "truncated_images",
        "image_counts": [1, 1, 1],
    }
    builder = {
        "geometries": [],
        "exchange_enabled": False,
        "rotated_interfacial_dmi": 3.0e-3,
        "pbc": pbc,
    }

    scene = build_scene_document_from_builder(builder)
    assert scene["study"]["exchange_enabled"] is False
    assert scene["study"]["rotated_interfacial_dmi"] == 3.0e-3
    assert scene["study"]["pbc"] == pbc

    rebuilt = build_builder_from_scene_document(scene)
    assert rebuilt["exchange_enabled"] is False
    assert rebuilt["rotated_interfacial_dmi"] == 3.0e-3
    assert rebuilt["pbc"] == pbc


@pytest.mark.parametrize(
    ("pbc", "include_pbc"),
    [
        pytest.param(None, False, id="open-default"),
        pytest.param(
            {"axes": ["periodic", "periodic", "open"], "demag": "open"},
            True,
            id="partial-periodic",
        ),
    ],
)
def test_rotated_dmi_without_exchange_still_requires_exchange_on_open_axis(
    pbc: dict[str, object] | None,
    include_pbc: bool,
) -> None:
    builder: dict[str, object] = {
        "geometries": [],
        "exchange_enabled": False,
        "rotated_interfacial_dmi": 3.0e-3,
    }
    if include_pbc:
        builder["pbc"] = pbc

    message = "open magnetic boundaries requires Exchange"
    with pytest.raises(ValueError, match=message):
        build_scene_document_from_builder(builder)

    scene = build_scene_document_from_builder({"geometries": []})
    scene["study"]["exchange_enabled"] = False
    scene["study"]["rotated_interfacial_dmi"] = 3.0e-3
    if include_pbc:
        scene["study"]["pbc"] = pbc
    else:
        scene["study"].pop("pbc", None)
    with pytest.raises(ValueError, match=message):
        build_builder_from_scene_document(scene)


def test_scene_document_lowers_to_canonical_ir_with_runtime_and_scene_semantics(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_ir_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-lowering-study')
study.engine('fdm')
study.device('cpu', precision='double')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9, name='film').translate((10e-9, 0.0, 0.0)), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
film.alpha.absorbing_boundary(total_width=40e-9, ramp_width=20e-9, max_damping=0.35, faces=('x+',))
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    object_id = scene["objects"][0]["id"]
    selection = fm.SelectionDefinition(
        selection_id="whole-film",
        expression=fm.select.in_object(object_id),
        name="Whole film",
    )
    constraint = fm.FrozenSpins(
        id="freeze-film",
        selector=fm.select.in_object(object_id),
    )
    scene["selections"] = [selection.to_ir()]
    scene["magnetization_constraints"] = [
        constraint.to_ir(selections=[selection])
    ]
    scene["analysis"] = _validated_postprocessing_analysis()

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )

    canonical_source = tmp_path / "canonical_reference.py"
    canonical_source.write_text(render_loaded_problem_as_script(loaded), encoding="utf-8")
    reference_loaded = load_problem_from_script(
        canonical_source,
        lightweight_assets=True,
    )
    cleared_drives_source = render_loaded_problem_as_script(
        loaded,
        overrides={"field_drives": []},
    )
    assert "# Regional field drives" not in cleared_drives_source
    reference_ir = reference_loaded.to_ir(
        requested_backend=BackendTarget.FDM,
        execution_mode=ExecutionMode.STRICT,
        execution_precision=ExecutionPrecision.DOUBLE,
        include_geometry_assets=False,
        runtime_device_override="cpu",
        source_root=tmp_path,
    )
    reference_ir["selections"] = scene["selections"]
    reference_ir["magnetization_constraints"] = scene["magnetization_constraints"]

    _assert_output_storage_source_stem_contract(
        problem_ir, reference_ir, canonical_source.stem
    )
    assert problem_ir["problem_meta"]["name"] == "scene-lowering-study"
    assert problem_ir["problem_meta"]["runtime_metadata"]["runtime_selection"] == (
        reference_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
    )
    assert problem_ir["backend_policy"]["discretization_hints"] == (
        reference_ir["backend_policy"]["discretization_hints"]
    )
    assert problem_ir["problem_meta"]["runtime_metadata"].get("mesh_workflow") == (
        reference_ir["problem_meta"]["runtime_metadata"].get("mesh_workflow")
    )
    assert canonical_json_bytes(_without_source_identity(problem_ir)) == (
        canonical_json_bytes(_without_source_identity(reference_ir))
    )
    assert problem_ir["backend_policy"]["requested_backend"] == (
        reference_ir["backend_policy"]["requested_backend"]
    )
    assert problem_ir["backend_policy"]["execution_precision"] == (
        reference_ir["backend_policy"]["execution_precision"]
    )
    assert problem_ir["backend_policy"]["discretization_hints"] is None
    assert problem_ir["backend_policy"]["requested_backend"] == "fdm"
    assert problem_ir["backend_policy"]["execution_precision"] == "double"
    assert problem_ir["validation_profile"]["execution_mode"] == "strict"
    assert (
        problem_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]["device"]
        == "cpu"
    )
    assert problem_ir["selections"] == scene["selections"]
    assert problem_ir["magnetization_constraints"][0]["id"] == "freeze-film"
    assert problem_ir["magnets"][0]["absorbing_boundary"]["max_damping"] == 0.35
    assert problem_ir["geometry"]["entries"][0]["kind"] == "translate"
    assert problem_ir["geometry"]["entries"][0]["by"] == [10e-9, 0.0, 0.0]
    assert problem_ir["geometry_assets"] is None


def test_scene_document_problem_ir_preserves_auxiliary_conductor_geometry(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_auxiliary_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-auxiliary-study')
study.engine('fdm')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9, name='film'), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
study.geometry_object(fm.Box(20e-9, 10e-9, 5e-9, name='lead').translate((4e-9, 0.0, 0.0)), name='lead', type='conductor')
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    reference_ir = loaded.to_ir(
        requested_backend=BackendTarget.FDM,
        execution_mode=ExecutionMode.STRICT,
        execution_precision=ExecutionPrecision.DOUBLE,
        include_geometry_assets=False,
        runtime_device_override="cpu",
        source_root=tmp_path,
    )

    assert problem_ir["geometry"] == reference_ir["geometry"]
    assert problem_ir["regions"] == reference_ir["regions"]
    assert problem_ir["object_regions"] == reference_ir["object_regions"]


def test_scene_document_problem_ir_preserves_distinct_auxiliary_object_id_and_name(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_auxiliary_identity_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-auxiliary-identity-study')
study.engine('fdm')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
study.geometry_object(fm.Box(20e-9, 10e-9, 5e-9), name='lead', type='conductor')
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    auxiliary = next(obj for obj in scene["objects"] if obj["role"] == "conductor")
    auxiliary["id"] = "stable-lead-id"

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )

    auxiliary_ir = next(
        obj for obj in problem_ir["physics_objects"] if obj["type"] == "conductor"
    )
    assert (auxiliary_ir["object_id"], auxiliary_ir["name"], auxiliary_ir["geometry_id"]) == (
        "stable-lead-id",
        "lead",
        "lead",
    )
    assert problem_ir["physics_objects"] == [
        {
            "schema_version": "physics_object.v1",
            "object_id": "stable-lead-id",
            "name": "lead",
            "type": "conductor",
            "geometry_id": "lead",
            "material_assignment_ids": [],
        }
    ]
    assert [magnet["object_id"] for magnet in problem_ir["magnets"]] == ["film"]
    assert "stable-lead-id" not in {
        magnet["object_id"] for magnet in problem_ir["magnets"]
    }


@pytest.mark.parametrize(
    "transform_patch",
    [
        {"rotation_quat": [0.0, 0.0, 0.7071067811865476, 0.7071067811865476]},
        {"scale": [2.0, 1.0, 1.0]},
    ],
)
def test_scene_document_problem_ir_rejects_unrepresented_owner_transform(
    tmp_path: Path,
    transform_patch: dict[str, list[float]],
) -> None:
    source = tmp_path / "scene_transform_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-transform-study')
study.engine('fdm')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9), name='film')
film.Ms = 800e3
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    scene["objects"][0]["transform"].update(transform_patch)

    with pytest.raises(
        ValueError,
        match="owner_transform_rotation_scale_unsupported",
    ):
        scene_document_to_problem_ir(
            scene,
            requested_backend="fdm",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


def test_scene_document_problem_ir_preserves_sampled_field_magnetization(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_sampled_source.py"
    state_path = tmp_path / "initial_magnetization.json"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-sampled-study')
study.engine('fdm')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9), name='film')
film.Ms = 800e3
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
""",
        encoding="utf-8",
    )
    fm.save_magnetization(state_path, [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    magnetization = scene["magnetization_assets"][0]
    magnetization.update(
        {
            "kind": "sampled_field",
            "value": None,
            "source_path": str(state_path),
            "source_format": "json",
        }
    )

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )

    initial = problem_ir["magnets"][0]["initial_magnetization"]
    assert initial["kind"] == "sampled_field"
    assert initial["values"] == [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]


def test_scene_document_problem_ir_rejects_sampled_field_without_source(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_missing_sampled_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-missing-sampled-source-study')
study.engine('fdm')
film = study.geometry(fm.Box(200e-9, 20e-9, 6e-9), name='film')
film.Ms = 800e3
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    scene["magnetization_assets"][0].update(
        {
            "kind": "sampled_field",
            "value": None,
            "source_path": None,
            "source_format": None,
        }
    )

    with pytest.raises(
        ValueError,
        match="scene_document_sampled_magnetization_missing_source_path",
    ):
        scene_document_to_problem_ir(
            scene,
            requested_backend="fdm",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


def test_scene_document_problem_ir_matches_fem_authoring_surface(
    tmp_path: Path,
) -> None:
    source = tmp_path / "scene_fem_authoring_surface.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-fem-authoring-surface')
study.engine('fem')
study.device('cpu', precision='double')
study.wait_for_solve(True)
film = study.geometry(fm.Box(120e-9, 40e-9, 5e-9, name='film'), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(1, 0, 0)
core = film.add_region('core', fm.Cylinder(radius=18e-9, height=5e-9))
shell = film.add_region('shell', fm.Box(70e-9, 30e-9, 5e-9))
film.set_material_field(
    'Ms',
    fm.fields.linear(base=800000, gradient=(0.0, 1e11, 0.0)),
    assignment_id='core-ms',
    region='core',
)
study.couplings.exchange(core, shell, coupling_id='core-shell-exchange')
study.objects.mesh.defaults(maximum_element_size=12e-9, order=2)
study.monitors.add_planar(
    monitor_id='midplane',
    name='Midplane',
    target=fm.MonitorTarget.object('film'),
    frame=fm.PlanarFrame.xy(
        position=0.0,
        extent=fm.PlanarExtent.target_bounds(padding=1e-9),
    ),
    operator=fm.PlaneSample(),
)
antenna = fm.GaussianPlaneWaveAntenna(
    id='drive',
    amplitude_B_T=3e-3,
    frequency_hz=4.5e9,
    wavelength_m=196e-9,
    sigma_x_m=196e-9,
    fwhm_y_m=440e-9,
    center_x_m=-1e-6,
    carrier_origin_x_m=0.0,
    t0_s=2e-9,
    activation=fm.DriveActivation.stage_ids(['run']),
)
for drive in antenna.to_drives():
    study.field_drives.add(drive)
study.stages.add_run(stage_id='run', until=1e-12)
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    canonical_source = tmp_path / "scene_fem_canonical.py"
    canonical_source.write_text(render_loaded_problem_as_script(loaded), encoding="utf-8")
    reference_loaded = load_problem_from_script(
        canonical_source,
        lightweight_assets=True,
    )
    reference_ir = reference_loaded.to_ir(
        requested_backend=BackendTarget.FEM,
        execution_mode=ExecutionMode.STRICT,
        execution_precision=ExecutionPrecision.DOUBLE,
        include_geometry_assets=False,
        runtime_device_override="cpu",
        source_root=tmp_path,
    )

    _assert_output_storage_source_stem_contract(
        problem_ir, reference_ir, canonical_source.stem
    )
    assert canonical_json_bytes(_without_source_identity(problem_ir)) == (
        canonical_json_bytes(_without_source_identity(reference_ir))
    )
    runtime_metadata = problem_ir["problem_meta"]["runtime_metadata"]
    assert runtime_metadata["study_pipeline"] == scene["study"]["study_pipeline"]
    assert runtime_metadata["wait_for_solve"] is True

    physical_problem_ir = {
        key: value
        for key, value in problem_ir.items()
        if key not in {"problem_meta", "backend_policy"}
    }
    physical_reference_ir = {
        key: value
        for key, value in reference_ir.items()
        if key not in {"problem_meta", "backend_policy"}
    }
    assert physical_problem_ir.keys() == physical_reference_ir.keys()
    for key in physical_problem_ir:
        assert canonical_json_bytes(physical_problem_ir[key]) == canonical_json_bytes(
            physical_reference_ir[key]
        ), key
    assert canonical_json_bytes(physical_problem_ir) == canonical_json_bytes(
        physical_reference_ir
    )
    assert problem_ir["backend_policy"]["discretization_hints"] == (
        reference_ir["backend_policy"]["discretization_hints"]
    )
    # SceneDocument carries editor mesh defaults absent from this DSL source;
    # their normalization remains a separate full-parity gap.
    assert problem_ir["backend_policy"]["requested_backend"] == "fem"
    assert problem_ir["backend_policy"]["execution_precision"] == "double"
    assert problem_ir["problem_meta"]["runtime_metadata"]["runtime_selection"][
        "device"
    ] == "cpu"
    assert problem_ir["couplings"][0]["coupling_id"] == "core-shell-exchange"
    assert problem_ir["material_parameter_fields"][0]["assignment_id"] == "core-ms"
    assert problem_ir["planar_monitors"][0]["id"] == "midplane"
    assert [drive["id"] for drive in problem_ir["field_drives"]] == [
        "drive_x",
        "drive_z",
    ]
    assert [
        node["stage_kind"] for node in scene["study"]["study_pipeline"]["nodes"]
    ] == ["run"]

    malformed_scene = {
        **scene,
        "field_drives": {"drives": [None]},
    }
    with pytest.raises(
        ValueError,
        match=r"SceneDocument\.field_drives\.drives\[0\] must be an object",
    ):
        scene_document_to_problem_ir(
            malformed_scene,
            requested_backend="fem",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


@pytest.mark.parametrize("invalid_drives", [None, {}, "not-a-list", [None]])
def test_script_builder_rejects_malformed_field_drive_overrides(
    tmp_path: Path,
    invalid_drives: object,
) -> None:
    source = tmp_path / "field_drive_override_validation.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('field-drive-override-validation')
study.engine('fdm')
film = study.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='film')
film.Ms = 800000
film.Aex = 13e-12
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)

    expected_error = (
        "each field_drives override entry must be an object"
        if isinstance(invalid_drives, list)
        else "field_drives override must be a list"
    )
    with pytest.raises(ValueError, match=expected_error):
        render_loaded_problem_as_script(
            loaded,
            overrides={"field_drives": invalid_drives},
        )


def test_scene_document_problem_ir_preserves_study_table_autosave(tmp_path: Path) -> None:
    scene = _minimal_scene_document(tmp_path)
    autosave = fm.TableAutosave(
        every_steps=3,
        quantities=("step", "mx"),
        expressions=("mx+my",),
        table_id="scene-table",
    ).to_ir()
    scene["study"]["table_autosave"] = autosave

    problem_ir = _lower_scene_document(scene, tmp_path)

    assert problem_ir["study"]["sampling"]["table_autosave"] == autosave


def test_staged_scene_keeps_step_table_cadence_out_of_its_base_study(tmp_path: Path) -> None:
    source = tmp_path / "staged_table_autosave.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('staged-table-autosave')
study.engine('fdm')
film = study.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
study.tableautosave(every_steps=1, quantities=['t', 'step', 'mx'])
study.stages.add_minimize(method='bb', max_steps=10, tolA=1e-4)
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert scene["study"]["table_autosave"]["every_steps"] == 1

    problem_ir = _lower_scene_document(scene, tmp_path)

    assert problem_ir["study"]["kind"] != "relaxation"
    assert "table_autosave" not in problem_ir["study"]["sampling"]


def test_scene_document_problem_ir_accepts_default_empty_field_drive_state(
    tmp_path: Path,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    # Rust SceneDocument serializes its default field-drive state as an empty
    # object because the empty `drives` vector is omitted by serde.
    scene["field_drives"] = {}

    problem_ir = _lower_scene_document(scene, tmp_path)

    assert problem_ir["field_drives"] == []


@pytest.mark.parametrize(
    ("field_drives", "message"),
    [
        (None, "SceneDocument.field_drives must be an object"),
        ([], "SceneDocument.field_drives must be an object"),
        (
            {"drives": None},
            "SceneDocument.field_drives.drives must be a list",
        ),
        (
            {"future": []},
            "SceneDocument.field_drives has unsupported fields: future",
        ),
    ],
)
def test_scene_document_problem_ir_rejects_malformed_field_drive_state(
    tmp_path: Path,
    field_drives: object,
    message: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["field_drives"] = field_drives

    with pytest.raises(ValueError, match=message.replace(".", r"\.")):
        _lower_scene_document(scene, tmp_path)


def test_scene_document_problem_ir_accepts_default_empty_monitor_state(
    tmp_path: Path,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["monitors"] = {}

    problem_ir = _lower_scene_document(scene, tmp_path)

    assert problem_ir["planar_monitors"] == []


@pytest.mark.parametrize(
    ("monitors", "message"),
    [
        (None, "SceneDocument.monitors must be an object"),
        ([], "SceneDocument.monitors must be an object"),
        (
            {"planar": None},
            "SceneDocument.monitors.planar must be a list",
        ),
        (
            {"planar": "not-a-list"},
            "SceneDocument.monitors.planar must be a list",
        ),
        (
            {"future": []},
            "SceneDocument.monitors has unsupported fields: future",
        ),
        (
            {"planar": [None]},
            "SceneDocument.monitors.planar[0] must be an object",
        ),
    ],
)
def test_scene_document_problem_ir_rejects_malformed_monitor_state(
    tmp_path: Path,
    monitors: object,
    message: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["monitors"] = monitors

    with pytest.raises(ValueError, match=re.escape(message)):
        _lower_scene_document(scene, tmp_path)


def test_scene_document_problem_ir_accepts_default_empty_current_module_state(
    tmp_path: Path,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["current_modules"] = {}

    problem_ir = _lower_scene_document(scene, tmp_path)

    assert problem_ir["current_modules"] == []
    assert problem_ir["excitation_analysis"] is None


@pytest.mark.parametrize("transport_location", ["current_modules", "current_transports"])
def test_scene_document_problem_ir_rejects_unknown_current_transport_fields(
    tmp_path: Path,
    transport_location: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    transport = {
        "kind": "current_transport",
        "name": "legacy-drive",
        "model": "prescribed_density",
        "current_density": [0.0, 0.0, 1e10],
        "future_policy": "new",
    }
    if transport_location == "current_modules":
        scene["current_modules"] = {"modules": [transport]}
    else:
        scene["current_transports"] = [transport]

    with pytest.raises(
        ValueError,
        match="current_transport has unsupported fields: future_policy",
    ):
        _lower_scene_document(scene, tmp_path)


@pytest.mark.parametrize(
    ("transport_patch", "message"),
    [
        (
            {"domain": [{"object_id": "film", "future_policy": "new"}]},
            "current_transport.domain[0] has unsupported fields: future_policy",
        ),
        (
            {
                "time_envelope": {
                    "kind": "constant",
                    "value": 1.0,
                    "future_policy": "new",
                }
            },
            "current_transport.time_envelope has unsupported fields: future_policy",
        ),
    ],
)
def test_scene_document_problem_ir_rejects_unknown_nested_current_transport_fields(
    tmp_path: Path,
    transport_patch: dict[str, object],
    message: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    transport: dict[str, object] = {
        "kind": "current_transport",
        "name": "legacy-drive",
        "model": "prescribed_density",
        "current_density": [0.0, 0.0, 1e10],
    }
    transport.update(transport_patch)
    scene["current_transports"] = [transport]

    with pytest.raises(ValueError, match=re.escape(message)):
        _lower_scene_document(scene, tmp_path)


@pytest.mark.parametrize(
    ("current_modules", "message"),
    [
        (None, "SceneDocument.current_modules must be an object"),
        ([], "SceneDocument.current_modules must be an object"),
        (
            {"modules": None},
            "SceneDocument.current_modules.modules must be a list",
        ),
        (
            {"modules": [None]},
            "SceneDocument.current_modules.modules[0] must be an object",
        ),
        (
            {"future_policy": "new"},
            "SceneDocument.current_modules has unsupported fields: future_policy",
        ),
        (
            {"modules": [{"future_policy": "new"}]},
            "SceneDocument.current_modules.modules[0] has unsupported fields: future_policy",
        ),
        (
            {
                "modules": [
                    {
                        "kind": "antenna_field_source",
                        "name": "drive",
                        "solver": "mqs_2p5d_az",
                        "air_box_factor": 0.0,
                        "antenna_kind": "MicrostripAntenna",
                        "drive": {"current_a": 0.0, "future_policy": "new"},
                    }
                ]
            },
            "SceneDocument.current_modules.modules[0].drive has unsupported fields: future_policy",
        ),
        (
            {
                "modules": [
                    {
                        "kind": "antenna_field_source",
                        "name": "drive",
                        "solver": "mqs_2p5d_az",
                        "air_box_factor": 0.0,
                        "antenna_kind": "MicrostripAntenna",
                        "drive": None,
                    }
                ]
            },
            "SceneDocument.current_modules.modules[0].drive must be an object",
        ),
        (
            {"excitation_analysis": {"future_policy": "new"}},
            "SceneDocument.current_modules.excitation_analysis has unsupported "
            "fields: future_policy",
        ),
        (
            {"excitation_analysis": []},
            "SceneDocument.current_modules.excitation_analysis must be an object",
        ),
    ],
)
def test_scene_document_problem_ir_rejects_malformed_current_module_state(
    tmp_path: Path,
    current_modules: object,
    message: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["current_modules"] = current_modules

    with pytest.raises(ValueError, match=re.escape(message)):
        _lower_scene_document(scene, tmp_path)


@pytest.mark.parametrize(
    ("patch", "message"),
    [
        ({"unexpected_physics": {"D": 1.0}}, "scene_document_unlowered_fields"),
        (
            {"study": {"future_solver_policy": "new-policy"}},
            "scene_document_unlowered_study_fields",
        ),
        ({"outputs": "not-an-object"}, r"SceneDocument\.outputs must be an object"),
        (
            {"outputs": {"items": "not-a-list"}},
            r"SceneDocument\.outputs\.items must be a list",
        ),
        (
            {"study": {"mesh_interfaces": [{"id": "unlowered-interface"}]}},
            "scene_document_mesh_interfaces_not_supported",
        ),
    ],
)
def test_scene_document_problem_ir_rejects_unlowered_semantics(
    tmp_path: Path,
    patch: dict[str, object],
    message: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["analysis"] = _validated_postprocessing_analysis()
    if "study" in patch:
        scene["study"].update(patch["study"])
    else:
        scene.update(patch)

    with pytest.raises(ValueError, match=message):
        _lower_scene_document(scene, tmp_path)


@pytest.mark.parametrize("mode", ["serial", "adaptive"])
def test_scene_document_problem_ir_preserves_parallel_execution_through_dsl(
    tmp_path: Path,
    mode: str,
) -> None:
    policy = fm.ParallelExecutionPolicy(
        mode=mode,
        max_cpu_percent=67.5,
        max_memory_percent=72.25,
        memory_reserve_bytes=43_000_000,
        max_workers=None if mode == "serial" else 3,
        threads_per_worker=2,
    )
    source = tmp_path / "scene_parallel_policy.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('scene-parallel-policy')\n"
        "study.engine('fem')\n"
        "study.device('cpu', precision='double')\n"
        f"study.parallel_execution(**{policy.to_ir()!r})\n"
        "film = study.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='film', object_id='film')\n"
        "film.Ms = 800000\n"
        "film.Aex = 13e-12\n"
        "film.m = fm.texture.uniform(0, 0, 1)\n",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert scene["study"]["parallel_execution"] == policy.to_ir()

    rendered = tmp_path / "scene_parallel_policy_export.py"
    rendered.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    assert "study.parallel_execution(" in rendered.read_text(encoding="utf-8")
    reloaded = load_problem_from_script(rendered, lightweight_assets=True)
    assert reloaded.problem.runtime.parallel_execution == policy

    problem_ir = scene_document_to_problem_ir(
        scene,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    runtime = problem_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
    assert runtime["parallel_execution"] == policy.to_ir()
    reference_ir = reloaded.to_ir(
        requested_backend=BackendTarget.FEM,
        execution_mode=ExecutionMode.STRICT,
        execution_precision=ExecutionPrecision.DOUBLE,
        include_geometry_assets=False,
        runtime_device_override="cpu",
        source_root=tmp_path,
    )
    _assert_output_storage_source_stem_contract(
        problem_ir, reference_ir, rendered.stem
    )
    assert canonical_json_bytes(_without_source_identity(problem_ir)) == (
        canonical_json_bytes(_without_source_identity(reference_ir))
    )


@pytest.mark.parametrize("explicit_null", [False, True])
def test_scene_document_problem_ir_defaults_legacy_parallel_execution_to_serial(
    tmp_path: Path,
    explicit_null: bool,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    if explicit_null:
        scene["study"]["parallel_execution"] = None
    else:
        scene["study"].pop("parallel_execution")

    problem_ir = _lower_scene_document(scene, tmp_path)

    runtime = problem_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
    assert runtime["parallel_execution"] == fm.ParallelExecutionPolicy().to_ir()
    assert runtime["device"] == "cpu"
    assert problem_ir["backend_policy"]["requested_backend"] == "fdm"


@pytest.mark.parametrize(
    ("policy", "message", "error_type"),
    [
        (False, "parallel_execution must be a mapping", TypeError),
        ([], "parallel_execution must be a mapping", TypeError),
        ({"future_policy": "new"}, "parallel_execution contains unknown fields", ValueError),
        ({"max_cpu_percent": True}, "max_cpu_percent must be numeric", ValueError),
        ({"max_memory_percent": float("nan")}, "max_memory_percent must be finite", ValueError),
        ({"max_workers": 1.5}, "max_workers must be an integer", ValueError),
        ({"threads_per_worker": 0}, "threads_per_worker must be >= 1", ValueError),
        ({"memory_reserve_bytes": 2**64}, "memory_reserve_bytes must be in the range", ValueError),
    ],
)
def test_scene_document_problem_ir_rejects_malformed_parallel_execution(
    tmp_path: Path,
    policy: object,
    message: str,
    error_type: type[Exception],
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["study"]["parallel_execution"] = policy

    with pytest.raises(error_type, match=re.escape(message)):
        _lower_scene_document(scene, tmp_path)


@pytest.mark.parametrize(("backend", "device"), [("fdm", "cpu"), ("fem", "gpu")])
def test_scene_document_problem_ir_rejects_unsupported_adaptive_request(
    tmp_path: Path,
    backend: str,
    device: str,
) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["study"]["parallel_execution"] = {"mode": "adaptive"}

    with pytest.raises(ValueError, match="unsupported parallel_execution realization"):
        scene_document_to_problem_ir(
            scene,
            requested_backend=backend,
            requested_device=device,
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


def _minimal_scene_document(tmp_path: Path) -> dict[str, object]:
    source = tmp_path / "scene_projection_source.py"
    source.write_text(
        """import fullmag as fm
study = fm.study('scene-projection-study')
study.engine('fdm')
film = study.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
""",
        encoding="utf-8",
    )
    loaded = load_problem_from_script(source, lightweight_assets=True)
    return build_scene_document_from_builder(export_builder_draft(loaded))


def _lower_scene_document(
    scene: dict[str, object],
    source_root: Path,
) -> dict[str, object]:
    return scene_document_to_problem_ir(
        scene,
        requested_backend="fdm",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=source_root,
    )


def test_scene_document_rejects_pinned_mesh_path_escape(tmp_path: Path) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["study"]["requested_backend"] = "fem"
    scene["study"]["backend"] = "fem"
    outside_root = tmp_path.parent / f"{tmp_path.name}-outside"
    outside_root.mkdir()
    (tmp_path / "linked").symlink_to(outside_root, target_is_directory=True)
    scene["study"]["fem_domain_mesh"] = {
        "source": "linked/outside.fullmag-mesh",
        "sha256": "a" * 64,
        "build_requested": True,
    }

    with pytest.raises(ValueError, match="beneath source_root"):
        scene_document_to_problem_ir(
            scene,
            requested_backend="fem",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


def test_scene_document_rejects_pinned_fem_mesh_for_explicit_fdm(tmp_path: Path) -> None:
    scene = _minimal_scene_document(tmp_path)
    scene["study"]["fem_domain_mesh"] = {
        "source": "assets/domain.fullmag-mesh",
        "sha256": "a" * 64,
        "build_requested": True,
    }

    with pytest.raises(ValueError, match="requires the FEM backend"):
        scene_document_to_problem_ir(
            scene,
            requested_backend="fdm",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
            source_root=tmp_path,
        )


def test_scene_document_k0_eigenmodes_emits_all_modes_field_output(
    tmp_path: Path,
) -> None:
    from fullmag.runtime.scene_document_ir import scene_document_to_execution_config

    scene = _minimal_scene_document(tmp_path)
    scene["study"]["backend"] = "fem"
    scene["study"]["requested_backend"] = "fem"
    scene["study"]["demag_enabled"] = True
    scene["study"]["pbc"] = {
        "axes": ["periodic", "periodic", "open"],
        "demag": "periodic_airbox_k0",
    }
    scene["study"]["stages"] = [
        {
            "kind": "eigenmodes",
            "stage_id": "eigen_gamma",
            "eigen_count": 4,
            "eigen_operator": "full_2x2",
            "eigen_include_demag": True,
            "eigen_damping_policy": "ignore",
            "eigen_normalization": "unit_l2",
            "eigen_equilibrium_source": "relax",
            "eigen_magnetostatic_bc": "periodic_airbox_k0",
            "eigen_spin_wave_bc": "periodic",
            "eigen_k_vector": [0.0, 0.0, 0.0],
            "eigen_target": "frequency_window",
            "eigen_frequency_min": "4.0e9",
            "eigen_frequency_max": "12.0e9",
        }
    ]
    scene["study"].pop("study_pipeline", None)

    execution_config = scene_document_to_execution_config(
        scene,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
        source_root=tmp_path,
    )
    outputs = execution_config["stages"][0]["ir"]["study"]["sampling"]["outputs"]
    assert any(
        out.get("kind") == "eigen_mode"
        and out.get("field") == "mode"
        and out.get("all_modes") is True
        and out.get("profile", "scientific") == "scientific"
        and out.get("legacy_export", False) is False
        for out in outputs
    ), f"expected all_modes eigen_mode output, got {outputs!r}"


def test_eigen_mode_save_supports_storage_profile_and_legacy_export(
    tmp_path: Path,
) -> None:
    def _compile_eigen_outputs(save_line: str) -> list[dict[str, object]]:
        source = tmp_path / "eigen_profile_study.py"
        source.write_text(
            f"""import fullmag as fm
study = fm.study('eigen-profile-study')
study.engine('fem')
film = study.geometry(fm.Box(40e-9, 20e-9, 2e-9), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
{save_line}
study.eigenmodes(count=2, equilibrium_source='provided')
""",
            encoding="utf-8",
        )
        loaded = load_problem_from_script(source, lightweight_assets=True)
        ir = loaded.to_ir(
            requested_backend=BackendTarget.FEM,
            execution_mode=ExecutionMode.STRICT,
            execution_precision=ExecutionPrecision.DOUBLE,
            include_geometry_assets=False,
            source_root=tmp_path,
        )
        return [
            out
            for out in ir["study"]["sampling"]["outputs"]
            if out.get("kind") == "eigen_mode"
        ]

    default_modes = _compile_eigen_outputs('study.save("mode", all_modes=True)')
    assert default_modes == [
        {
            "kind": "eigen_mode",
            "field": "mode",
            "indices": [],
            "all_modes": True,
        }
    ]

    explicit_scientific = _compile_eigen_outputs(
        'study.save("mode", all_modes=True, profile="scientific", legacy_export=False)'
    )
    assert explicit_scientific == default_modes

    viz_modes = _compile_eigen_outputs(
        'study.save("mode", all_modes=True, profile="visualization")'
    )
    assert viz_modes == [
        {
            "kind": "eigen_mode",
            "field": "mode",
            "indices": [],
            "all_modes": True,
            "profile": "visualization",
        }
    ]

    qual_modes = _compile_eigen_outputs(
        'study.save("mode", all_modes=True, profile="qualification", legacy_export=True)'
    )
    assert qual_modes == [
        {
            "kind": "eigen_mode",
            "field": "mode",
            "indices": [],
            "all_modes": True,
            "profile": "qualification",
            "legacy_export": True,
        }
    ]
    qual_script_path = tmp_path / "qual_roundtrip_source.py"
    qual_script_path.write_text(
        """import fullmag as fm
study = fm.study('eigen-profile-study')
study.engine('fem')
film = study.geometry(fm.Box(40e-9, 20e-9, 2e-9), name='film', object_id='film')
film.Ms = 800000
film.Aex = 13e-12
film.m = fm.texture.uniform(0, 0, 1)
study.save("mode", all_modes=True, profile="qualification", legacy_export=True)
study.eigenmodes(count=2, equilibrium_source='provided')
""",
        encoding="utf-8",
    )
    rendered_qual = render_loaded_problem_as_script(
        load_problem_from_script(qual_script_path, lightweight_assets=True)
    )
    assert 'profile="qualification"' in rendered_qual
    assert "legacy_export=True" in rendered_qual

    flat_modes = _compile_eigen_outputs(
        'fm.save("mode", indices=[0], profile="qualification", legacy_export=True)'
    )
    assert flat_modes == [
        {
            "kind": "eigen_mode",
            "field": "mode",
            "indices": [0],
            "profile": "qualification",
            "legacy_export": True,
        }
    ]

    for bad_profile in ("invalid", "Scientific", "", 123, None):
        with pytest.raises(ValueError, match="profile"):
            fm.SaveMode(all_modes=True, profile=bad_profile)  # type: ignore[arg-type]

    for bad_legacy in (0, 1, "true", None):
        with pytest.raises(ValueError, match="legacy_export"):
            fm.SaveMode(all_modes=True, legacy_export=bad_legacy)  # type: ignore[arg-type]

    fm.reset()
    try:
        with pytest.raises(ValueError, match="profile"):
            fm.save("mode", all_modes=True, profile="bogus")  # type: ignore[arg-type]
        with pytest.raises(ValueError, match="only to mode"):
            fm.save("spectrum", profile="qualification")
        with pytest.raises(ValueError, match="only to mode"):
            fm.save("spectrum", legacy_export=True)
        with pytest.raises(ValueError, match="legacy_export"):
            fm.save("mode", all_modes=True, legacy_export=1)  # type: ignore[arg-type]
    finally:
        fm.reset()


