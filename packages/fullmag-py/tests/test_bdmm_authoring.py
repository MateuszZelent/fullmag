"""BDMM must survive the editable study, scene and IR round trip."""
from pathlib import Path

import pytest

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)


SCRIPT = """import fullmag as fm
study = fm.study('bdmm')
study.engine('fdm')
study.device('cpu', precision='double')
study.mode('strict')
study.cell(2e-9, 2e-9, 4e-9)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(18e-9, 2e-9, 8e-9), name='film')
film.Ms = 800e3
film.Aex = 13e-12
film.m = fm.texture.uniform(1, 0, 0)
study.exchange()
study.demag()
study.b_ext(0.1, 0, 0)
study.save('spectrum')
study.stages.add_eigenmodes(
    method='bdmm', basis=fm.BlochBasis(harmonics=2, thickness_modes=1),
    operator='full_2x2', bc='floquet', equilibrium_source='provided', count=3,
    k_sampling=fm.KPath([fm.KPoint('left', (-1e6,0,0)),
                         fm.KPoint('right', (1e6,0,0))], [2]),
)
"""


def load_stage(path: Path, text: str):
    path.write_text(text, encoding="utf-8")
    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
    return loaded, loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]


def test_stripe_example_replays_without_external_magnetization(tmp_path):
    source = Path(__file__).resolve().parents[3] / "examples/validation/bdmm_stripes.py"
    loaded, stage = load_stage(tmp_path / "stripes.py", source.read_text(encoding="utf-8"))
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    exported = render_scene_document_as_script(scene)
    restored, reloaded = load_stage(tmp_path / "export.py", exported)
    original_ir = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
    restored_ir = restored.stages[0].problem.to_ir(include_geometry_assets=False)
    original_grid = original_ir["backend_policy"]["discretization_hints"]["fdm"]
    assert restored_ir["backend_policy"]["discretization_hints"]["fdm"] == original_grid
    assert reloaded["operator"] == stage["operator"]
    assert reloaded["k_sampling"] == stage["k_sampling"]
    assert restored_ir["magnets"][0]["initial_magnetization"] == original_ir["magnets"][0]["initial_magnetization"]


def test_antidot_tutorial_waits_for_compute_and_matches_batch_study(tmp_path):
    repo = Path(__file__).resolve().parents[3]
    example = repo / "public_docs/site/_static/examples/tutorials/bdmm-antidot/model.py"
    batch = repo / "examples/validation/bdmm_fem_antidot.py"
    tutorial, _ = load_stage(tmp_path / "model.py", example.read_text(encoding="utf-8"))
    reference, _ = load_stage(tmp_path / "batch.py", batch.read_text(encoding="utf-8"))

    flags = tutorial.pipeline_base_problem().runtime_metadata
    assert flags["interactive_session_requested"] is True
    assert flags["wait_for_solve"] is True
    assert [stage.stage_id for stage in tutorial.stages] == ["relax", "antidot_bloch"]
    for actual, expected in zip(tutorial.stages, reference.stages, strict=True):
        assert actual.stage_id == expected.stage_id
        # Only the launch controls differ. Compare both stages including outputs.
        pair = [s.problem.to_ir(include_geometry_assets=False) for s in (actual, expected)]
        for ir in pair:
            metadata = ir["problem_meta"]["runtime_metadata"]
            metadata.pop("interactive_session_requested", None)
            metadata.pop("wait_for_solve", None)
        assert pair[0] == pair[1]


def test_bdmm_ir_and_scene_export(tmp_path):
    loaded, stage = load_stage(tmp_path / "input.py", SCRIPT)
    assert stage["operator"] == {
        "kind": {"bdmm": {"harmonics": 2, "thickness_modes": 1}},
        "include_demag": True,
    }
    assert stage["k_sampling"]["points"][0]["k_vector"][0] == -1e6
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    spec = scene["study"]["stages"][0]
    assert (spec["eigen_operator"], spec["bdmm_harmonics"], spec["bdmm_thickness_modes"]) == (
        "bdmm", 2, 1
    )
    rewritten = rewrite_loaded_problem_script(
        loaded, overrides=builder_overrides_from_scene_document(scene)
    )["rendered_source"]
    for i, script in enumerate((rewritten, render_scene_document_as_script(scene))):
        assert "fm.BlochBasis(" in script
        _, reloaded = load_stage(tmp_path / f"export{i}.py", script)
        assert reloaded["operator"] == stage["operator"]
        assert reloaded["k_sampling"] == stage["k_sampling"]
        assert reloaded["spin_wave_bc"] == stage["spin_wave_bc"]
    pipeline = scene["study"]["study_pipeline"]
    for key, payload in (("pipeline", pipeline["nodes"][0]["payload"]), ("flat", spec)):
        if key == "flat":
            scene["study"].pop("study_pipeline")
        payload.update(bdmm_harmonics=0, bdmm_thickness_modes=None)
        _, changed = load_stage(tmp_path / f"{key}.py", render_scene_document_as_script(scene))
        assert changed["operator"]["kind"]["bdmm"] == {"harmonics": 0, "thickness_modes": None}
    spec["bdmm_thickness_modes"] = "1.5"
    with pytest.raises(ValueError, match="bdmm_thickness_modes"):
        render_scene_document_as_script(scene)


@pytest.mark.parametrize("kwargs", [
    {"harmonics": -1}, {"harmonics": True}, {"thickness_modes": 0},
    {"thickness_modes": 1.1}, {"harmonics": 2**32},
])
def test_basis_validation(kwargs):
    with pytest.raises((ValueError, TypeError)):
        fm.BlochBasis(**kwargs)


def test_default_and_classic_operator():
    ordinary = fm.Eigenmodes(outputs=[fm.SaveSpectrum()], operator="full_2x2")
    assert ordinary.to_ir()["operator"]["kind"] == "full_2x2"
    bdmm = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()], operator="full_2x2", method="bdmm", spin_wave_bc="floquet"
    )
    assert bdmm.to_ir()["operator"]["kind"] == {
        "bdmm": {"harmonics": None, "thickness_modes": None}
    }


@pytest.mark.parametrize("dirs", ["x", "xyz"])
def test_fem_bdmm_magnetic_cell_has_aligned_periodic_faces(dirs):
    pytest.importorskip("gmsh")
    from fullmag.meshing import MeshOptions, generate_mesh

    length = 32e-9
    names = [f"{axis}_faces" for axis in dirs]
    mesh = generate_mesh(
        fm.Box(length, length, length), maximum_element_size=8e-9, order=1,
        options=MeshOptions(periodic_pair_ids=names),
    )
    parts = mesh.to_ir("cell")
    assert [p["pair_id"] for p in parts["periodic_boundary_pairs"]] == names
    for axis, pair_id in enumerate(names):
        pairs = [p for p in parts["periodic_node_pairs"] if p["pair_id"] == pair_id]
        assert len(pairs) > 4
        for pair in pairs:
            a, b = (parts["nodes"][pair[key]] for key in ("node_a", "node_b"))
            assert [v - u for u, v in zip(a, b)] == pytest.approx(
                [length * (i == axis) for i in range(3)], abs=1.0e-14,
            )


@pytest.mark.parametrize("demag", [False, True])
def test_fem_bdmm_keeps_signed_3d_path_and_selected_seams(tmp_path, demag):
    source = SCRIPT[:SCRIPT.index("study.engine")] + f"""
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.pbc(x=True, z=True)
study.objects.mesh.defaults(order=1, periodic_pair_ids=["x_faces", "z_faces"])
bar = study.geometry(fm.Box(80e-9, 20e-9, 60e-9), name="bar")
bar.Ms = 800e3
bar.Aex = 13e-12
bar.m = fm.texture.uniform(1, 0, 0)
bar.mesh(maximum_element_size=6e-9, order=1)
study.exchange()
{"study.demag(model='airbox', variant='dirichlet')" if demag else "study.disable_demag()"}
study.save("spectrum")
study.stages.add_eigenmodes(
    method="bdmm", operator="full_2x2", bc=fm.FloquetBC(["x_faces", "z_faces"]),
    include_demag={demag}, magnetostatic_bc="{'floquet_airbox' if demag else 'open'}",
    count=3, target="frequency_window", frequency_min=1e9, frequency_max=15e9,
    k_sampling=fm.KPath([fm.KPoint("A", (-1e6, 0, 2e6)),
                         fm.KPoint("B", (1e6, 0, -2e6))], [2]),
)
"""
    loaded, stage = load_stage(tmp_path / "input.py", source)
    assert stage["operator"]["kind"] == {"bdmm": {"harmonics": None, "thickness_modes": None}}
    assert stage["spin_wave_bc"]["pair_ids"] == ["x_faces", "z_faces"]
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    for i, script in enumerate((
        render_scene_document_as_script(scene),
        rewrite_loaded_problem_script(
            loaded, overrides=builder_overrides_from_scene_document(scene)
        )["rendered_source"],
    )):
        _, after = load_stage(tmp_path / f"export{i}.py", script)
        for key in ("operator", "spin_wave_bc", "magnetostatic_bc", "k_sampling", "target"):
            assert after[key] == stage[key]


def test_zero_frequency_is_an_explicit_bdmm_target():
    stage = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()], operator="full_2x2", method="bdmm",
        spin_wave_bc={"kind": "floquet"}, target="nearest", target_frequency=0.0,
    )
    assert stage.to_ir()["target"] == {"kind": "nearest", "frequency_hz": 0.0}


def test_full_basis_fem_bdmm_accepts_mode_tracking_while_truncated_fdm_basis_rejects_it():
    tracked = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        operator="full_2x2",
        method="bdmm",
        spin_wave_bc={"kind": "floquet", "pair_ids": ["x_faces"]},
        magnetostatic_bc="floquet_airbox",
        target="frequency_window",
        frequency_min=1e9,
        frequency_max=10e9,
        k_sampling=fm.KPath([fm.KPoint("A", (-1e6, 0, 0)), fm.KPoint("B", (1e6, 0, 0))], [2]),
        mode_tracking=fm.ModeTracking(),
    )
    assert "mode_tracking" in tracked.to_ir()
    with pytest.raises(ValueError, match="BDMM"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            operator="full_2x2",
            method="bdmm",
            basis=fm.BlochBasis(harmonics=1),
            spin_wave_bc="floquet",
            mode_tracking=fm.ModeTracking(),
        )


@pytest.mark.parametrize("extra", [
    {"method": "typo"}, {"method": None, "basis": "invalid"},
    {"basis": {"harmonics": 5}}, {"damping_policy": "include"},
    {"operator": "linearized_llg"}, {"include_mechanics": True},
    {"spin_wave_bc": "free"}, {"magnetostatic_bc": "floquet_airbox"},
    {"equilibrium_source": "relax", "equilibrium_acceptance": "force"},
])
def test_unsupported_method_combinations_fail_early(extra):
    kwargs = dict(operator="full_2x2", method="bdmm", spin_wave_bc="floquet")
    with pytest.raises((TypeError, ValueError), match="bdmm|BDMM|basis|method"):
        fm.Eigenmodes(outputs=[fm.SaveSpectrum()], **(kwargs | extra))
