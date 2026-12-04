"""Unit and roundtrip contract tests for Track B2 v2.2 mechanics Python DSL.

Covers:
  - Pillar 2: Compliant Schoenberg linear-slip acoustic interfaces
    (`SchoenbergInterface`, stiffness/damping SPD/PSD tensor assembly, constructors,
    validation, `study.mechanical_interfaces`, `study.add`, `fm.add_mechanical_interface`,
    `ProblemIR`, `PhysicsGraph`, and lossless SceneDocument/ScriptBuilder roundtrip).
  - Pillar 3: Finite-strain Green-Lagrange nonlinear elasticity
    (`kinematics`, `constitutive_model`, Newton-Raphson stage parameters on
    `Relaxation`/`TimeEvolution`/`relax_stage`/`run_stage`/`study.stages`,
    `mechanical_policy` serialization, validation, and lossless roundtrip).
"""

from __future__ import annotations

import json
import math
from pathlib import Path
import pytest

import fullmag as fm
from fullmag.model.mechanics import (
    Elasticity,
    ElasticMaterial,
    MagnetoelasticMaterial,
    SchoenbergInterface,
    mechanical_interface_from_ir,
)
from fullmag.model.physics_scope import build_physics_graph
from fullmag.model.study import Relaxation, TimeEvolution
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
)


class TestSchoenbergInterfaceDsl:
    def test_constructors_and_exact_so3_stiffness_tensor(self) -> None:
        # Arbitrary non-axis-aligned normal and tangent axis
        raw_n = (1.0, 2.0, 3.0)
        raw_t = (2.0, -1.0, 0.5)
        k_n, k_t1, k_t2 = 1.2e16, 4.5e15, 2.0e15
        d_n, d_t1, d_t2 = 1.5e6, 3.0e5, 1.0e5

        iface = SchoenbergInterface(
            id="bond_1",
            object_a="yig",
            object_b="ggg",
            k_n=k_n,
            k_t1=k_t1,
            k_t2=k_t2,
            d_n=d_n,
            d_t1=d_t1,
            d_t2=d_t2,
            normal=raw_n,
            tangent_axis=raw_t,
        )

        n, t1, t2 = iface.orthonormal_triad()
        # Orthonormal right-handed basis checks
        for v in (n, t1, t2):
            assert math.isclose(sum(c * c for c in v), 1.0, rel_tol=1e-13, abs_tol=1e-13)
        assert abs(sum(a * b for a, b in zip(n, t1))) < 1e-13
        assert abs(sum(a * b for a, b in zip(n, t2))) < 1e-13
        assert abs(sum(a * b for a, b in zip(t1, t2))) < 1e-13

        k_mat = iface.stiffness_matrix_3x3()
        d_mat = iface.damping_matrix_3x3()
        for i in range(3):
            for j in range(3):
                assert math.isclose(k_mat[i][j], k_mat[j][i], rel_tol=1e-13, abs_tol=1e-6)
                assert math.isclose(d_mat[i][j], d_mat[j][i], rel_tol=1e-13, abs_tol=1e-6)

        # Eigenvalue / eigenvector identities: K v = lambda v
        for eig, vec in ((k_n, n), (k_t1, t1), (k_t2, t2)):
            kv = [sum(k_mat[i][j] * vec[j] for j in range(3)) for i in range(3)]
            for i in range(3):
                assert math.isclose(kv[i], eig * vec[i], rel_tol=1e-12, abs_tol=1e-6)

        # Trace and Frobenius norm invariants
        trace_k = k_mat[0][0] + k_mat[1][1] + k_mat[2][2]
        assert math.isclose(trace_k, k_n + k_t1 + k_t2, rel_tol=1e-13)
        frob2_k = sum(k_mat[i][j] ** 2 for i in range(3) for j in range(3))
        assert math.isclose(frob2_k, k_n**2 + k_t1**2 + k_t2**2, rel_tol=1e-12)

        # IR roundtrip
        ir = iface.to_ir()
        assert ir["kind"] == "schoenberg_linear_slip"
        assert ir["id"] == "bond_1"
        assert ir["object_a"] == "yig"
        assert ir["object_b"] == "ggg"
        assert ir["k_n_pa_per_m"] == k_n
        assert ir["k_t1_pa_per_m"] == k_t1
        assert ir["k_t2_pa_per_m"] == k_t2
        assert ir["d_n_pa_s_per_m"] == d_n
        assert mechanical_interface_from_ir(ir) == iface

    def test_convenience_constructors_isotropic_compliance_thin_layer(self) -> None:
        iso = SchoenbergInterface.isotropic(
            "iso_bond", "a", "b", k_n=5e15, k_t=2e15, d_n=10.0, d_t=5.0
        )
        assert iso.k_t1 == 2e15 and iso.k_t2 == 2e15
        assert iso.d_t1 == 5.0 and iso.d_t2 == 5.0

        comp = SchoenbergInterface.from_compliance(
            "comp_bond", "a", "b", z_n=2e-16, z_t=5e-16
        )
        assert math.isclose(comp.k_n, 5e15, rel_tol=1e-14)
        assert math.isclose(comp.k_t1, 2e15, rel_tol=1e-14)
        assert math.isclose(comp.k_t2, 2e15, rel_tol=1e-14)

        # Thin-layer asymptotic limit: K_n = (lambda + 2*mu)/h, K_t = mu/h
        e_mod, nu, h = 10.0e9, 0.25, 2.0e-9
        lam = e_mod * nu / ((1.0 + nu) * (1.0 - 2.0 * nu))
        mu = e_mod / (2.0 * (1.0 + nu))
        thin = SchoenbergInterface.from_thin_layer(
            "thin_glue", "a", "b", thickness_m=h, E=e_mod, nu=nu
        )
        assert math.isclose(thin.k_n, (lam + 2.0 * mu) / h, rel_tol=1e-14)
        assert math.isclose(thin.k_t1, mu / h, rel_tol=1e-14)
        assert math.isclose(thin.k_t2, mu / h, rel_tol=1e-14)

        thin_lame = SchoenbergInterface.from_thin_layer(
            "thin_glue_lame", "a", "b", thickness_m=h, lam=lam, mu=mu
        )
        assert math.isclose(thin_lame.k_n, thin.k_n, rel_tol=1e-14)
        assert math.isclose(thin_lame.k_t1, thin.k_t1, rel_tol=1e-14)

        # Zero damping omitted from IR for minimal wire form
        ir = thin.to_ir()
        assert "d_n_pa_s_per_m" not in ir
        assert "d_t1_pa_s_per_m" not in ir
        assert "d_t2_pa_s_per_m" not in ir

    def test_validation_rejects_unphysical_parameters(self) -> None:
        with pytest.raises(ValueError, match="distinct"):
            SchoenbergInterface("bad", "a", "a", k_n=1e15, k_t=1e15)
        with pytest.raises(ValueError):
            SchoenbergInterface("bad", "a", "b", k_n=0.0, k_t=1e15)
        with pytest.raises(ValueError):
            SchoenbergInterface("bad", "a", "b", k_n=1e15, k_t=-1.0)
        with pytest.raises(ValueError):
            SchoenbergInterface("bad", "a", "b", k_n=float("nan"), k_t=1e15)
        with pytest.raises(ValueError):
            SchoenbergInterface("bad", "a", "b", k_n=1e15, k_t=1e15, d_n=-1.0)
        with pytest.raises(ValueError):
            SchoenbergInterface("bad", "a", "b", k_n=1e15, k_t=1e15, normal=(0.0, 0.0, 0.0))
        with pytest.raises(ValueError, match="collinear"):
            SchoenbergInterface(
                "bad", "a", "b", k_n=1e15, k_t=1e15, normal=(0.0, 0.0, 1.0), tangent_axis=(0.0, 0.0, -2.0)
            )
        with pytest.raises(ValueError, match="not both"):
            SchoenbergInterface("bad", "a", "b", k_n=1e15, k_t=1e15, k_t1=1e15, k_t2=1e15)

    def test_study_api_problem_ir_physics_graph_and_scene_roundtrip(self, tmp_path: Path) -> None:
        fm.reset()
        study = fm.study("schoenberg_bilayer_test")
        study.engine("fdm")
        study.device("cpu", precision="double")
        study.objects.mesh.defaults(cell_size=(5e-9, 5e-9, 5e-9))

        bottom = study.solid(fm.Box(size=(20e-9, 20e-9, 10e-9)), name="bottom_al")
        bottom.elasticity = fm.Elasticity.isotropic(rho=2700.0, E=70e9, nu=0.33)
        top = study.solid(
            fm.Translate(fm.Box(size=(20e-9, 20e-9, 10e-9)), (0.0, 0.0, 10e-9)), name="top_si"
        )
        top.elasticity = fm.Elasticity.isotropic(rho=2329.0, E=130e9, nu=0.28)
        bottom.mechanical_bc.clamped(faces=("z-",))
        top.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1e6))

        iface = study.mechanical_interfaces.add_schoenberg(
            "al_si_bond",
            bottom,
            top,
            k_n=5.0e15,
            k_t=2.5e15,
            d_n=1.0e5,
            normal=(0.0, 0.0, 1.0),
        )
        assert len(study.mechanical_interfaces) == 1
        assert iface.object_a == bottom._object_id
        assert iface.object_b == top._object_id

        # Duplicate pair rejected
        with pytest.raises(ValueError, match="duplicate mechanical interface pair"):
            study.mechanical_interfaces.add_schoenberg("dup_pair", top, bottom, k_n=1e15, k_t=1e15)

        study.stages.add_relax(mechanics="quasistatic")
        problem = study.to_problem()
        ir = problem.to_ir()
        assert "mechanical_interfaces" in ir
        assert len(ir["mechanical_interfaces"]) == 1
        assert ir["mechanical_interfaces"][0]["id"] == "al_si_bond"
        assert ir["mechanical_interfaces"][0]["k_n_pa_per_m"] == 5.0e15
        assert ir["mechanical_interfaces"][0]["k_t1_pa_per_m"] == 2.5e15
        assert ir["mechanical_interfaces"][0]["d_n_pa_s_per_m"] == 1.0e5

        # PhysicsGraph includes mechanical_interface node & edge
        graph = build_physics_graph(problem)
        iface_nodes = [m for m in graph.modules if m.kind == "mechanical_interface"]
        assert len(iface_nodes) == 1
        assert iface_nodes[0].id == "al_si_bond"
        iface_edges = [e for e in graph.edges if e.kind == "mechanical_interface_coupling"]
        assert len(iface_edges) == 1

        # Lossless roundtrip via SceneDocument -> canonical Python script -> load -> ProblemIR
        script_src = """
import fullmag as fm
study = fm.study("schoenberg_roundtrip")
study.engine("fdm")
study.device("cpu", precision="double")
study.objects.mesh.defaults(cell_size=(5e-9, 5e-9, 5e-9))
bottom = study.solid(fm.Box(size=(20e-9, 20e-9, 10e-9)), name="bottom_al")
bottom.elasticity = fm.Elasticity.isotropic(rho=2700.0, E=70e9, nu=0.33)
top = study.solid(fm.Translate(fm.Box(size=(20e-9, 20e-9, 10e-9)), (0.0, 0.0, 10e-9)), name="top_si")
top.elasticity = fm.Elasticity.isotropic(rho=2329.0, E=130e9, nu=0.28)
bottom.mechanical_bc.clamped(faces=("z-",))
study.add(fm.SchoenbergInterface(id="al_si_bond", object_a=bottom, object_b=top, k_n=5e15, k_t=2.5e15, d_n=1e5, normal=(0.0, 0.0, 1.0)))
study.stages.add_relax(mechanics="quasistatic")
"""
        p1 = tmp_path / "schoenberg_orig.py"
        p1.write_text(script_src, encoding="utf-8")
        loaded = load_problem_from_script(p1, lightweight_assets=True)
        draft = export_builder_draft(loaded)
        assert len(draft.get("mechanical_interfaces") or []) == 1
        scene = json.loads(json.dumps(build_scene_document_from_builder(draft)))
        assert len(scene.get("mechanical_interfaces") or []) == 1
        direct_ir = scene_document_to_problem_ir(
            scene,
            requested_backend="fdm",
            requested_device="cpu",
            requested_precision="double",
            requested_mode="strict",
        )
        assert direct_ir["mechanical_interfaces"] == loaded.problem.to_ir(include_geometry_assets=False)["mechanical_interfaces"]
        rendered_script = render_scene_document_as_script(scene)
        assert "SchoenbergInterface" in rendered_script
        p2 = tmp_path / "schoenberg_rt.py"
        p2.write_text(rendered_script, encoding="utf-8")
        reloaded = load_problem_from_script(p2, lightweight_assets=True)
        assert (
            reloaded.problem.to_ir(include_geometry_assets=False)["mechanical_interfaces"]
            == loaded.problem.to_ir(include_geometry_assets=False)["mechanical_interfaces"]
        )


class TestGreenLagrangeFiniteStrainDsl:
    def test_elasticity_and_material_kinematics_serialization_and_validation(self) -> None:
        # Default small_strain + SVK omits both keys to keep legacy IR byte-identical
        e_small = Elasticity.isotropic(rho=2700.0, E=70e9, nu=0.33)
        ir_small = e_small.to_module_ir("al")
        assert "kinematics" not in ir_small
        assert "constitutive_model" not in ir_small

        # Green-Lagrange SVK on anisotropic/cubic crystal
        e_gl_cubic = Elasticity.cubic(
            rho=5170.0,
            C11=269.0e9,
            C12=107.7e9,
            C44=76.4e9,
            kinematics="green_lagrange",
            constitutive_model="svk",
        )
        assert e_gl_cubic.kinematics == "green_lagrange"
        assert e_gl_cubic.constitutive_model == "saint_venant_kirchhoff"
        ir_gl_cubic = e_gl_cubic.to_module_ir("yig")
        assert ir_gl_cubic["kinematics"] == "green_lagrange"
        assert "constitutive_model" not in ir_gl_cubic
        _, _, rt_cubic = Elasticity.from_module_ir(ir_gl_cubic)
        assert rt_cubic.kinematics == "green_lagrange"
        assert rt_cubic.constitutive_model == "saint_venant_kirchhoff"

        # Green-Lagrange compressible Neo-Hookean on isotropic material
        e_nh = Elasticity.isotropic(
            rho=1100.0,
            E=1.0e7,
            nu=0.4,
            kinematics="green_lagrange",
            constitutive_model="neo_hookean",
        )
        ir_nh = e_nh.to_module_ir("elastomer")
        assert ir_nh["kinematics"] == "green_lagrange"
        assert ir_nh["constitutive_model"] == "neo_hookean"
        _, _, rt_nh = Elasticity.from_module_ir(ir_nh)
        assert rt_nh.kinematics == "green_lagrange"
        assert rt_nh.constitutive_model == "neo_hookean"

        # ElasticMaterial & MagnetoelasticMaterial pass-through
        mat_el = ElasticMaterial(
            "rubber",
            rho=1100.0,
            E=1.0e7,
            nu=0.4,
            kinematics="green_lagrange",
            constitutive_model="neo_hookean",
        )
        assert mat_el.kinematics == "green_lagrange"
        assert mat_el.constitutive_model == "neo_hookean"

        mat_mel = MagnetoelasticMaterial(
            "yig_nl",
            Ms=140e3,
            Aex=3.7e-12,
            alpha=1e-4,
            rho=5170.0,
            C11=269e9,
            C12=107.7e9,
            C44=76.4e9,
            B1=0.348e6,
            B2=0.696e6,
            kinematics="green_lagrange",
        )
        assert mat_mel.kinematics == "green_lagrange"
        assert mat_mel.constitutive_model == "saint_venant_kirchhoff"

        # Reject invalid combinations
        with pytest.raises(ValueError, match="neo_hookean.*green_lagrange"):
            Elasticity.isotropic(rho=1100.0, E=1e7, nu=0.4, constitutive_model="neo_hookean")
        with pytest.raises(ValueError, match="neo_hookean.*isotropic"):
            Elasticity.cubic(
                rho=5170.0,
                C11=269e9,
                C12=107.7e9,
                C44=76.4e9,
                kinematics="green_lagrange",
                constitutive_model="neo_hookean",
            )
        with pytest.raises(ValueError, match="kinematics"):
            Elasticity.isotropic(rho=2700.0, E=70e9, nu=0.33, kinematics="invalid")  # type: ignore[arg-type]

    def test_stage_level_kinematics_newton_policy_and_scene_roundtrip(self, tmp_path: Path) -> None:
        # Validation checks on Relaxation and TimeEvolution
        with pytest.raises(ValueError, match="newton_max_iterations"):
            Relaxation(outputs=(), newton_max_iterations=0)
        with pytest.raises(ValueError, match="newton_rtol"):
            Relaxation(outputs=(), newton_rtol=-1e-8)
        with pytest.raises(ValueError, match="newton_atol"):
            Relaxation(outputs=(), newton_atol=-1.0)
        with pytest.raises(ValueError, match="load_steps"):
            TimeEvolution(dynamics=fm.LLG(), outputs=(), load_steps=0)
        with pytest.raises(TypeError, match="newton_max_iterations"):
            Relaxation(outputs=(), newton_max_iterations=True)  # type: ignore[arg-type]

        script_src = """
import fullmag as fm
study = fm.study("green_lagrange_bar")
study.engine("fem")
study.device("cpu", precision="double")
study.objects.mesh.defaults(hmax=5e-9)
bar = study.solid(fm.Box(size=(50e-9, 10e-9, 10e-9)), name="bar")
bar.elasticity = fm.Elasticity.isotropic(
    rho=1100.0, E=1.0e7, nu=0.35,
    kinematics="green_lagrange",
    constitutive_model="neo_hookean",
)
bar.mechanical_bc.clamped(faces=("x-",))
bar.mechanical_bc.prescribed_traction(faces=("x+",), t=(1.0e6, 0.0, 0.0))
study.save("u", every=1e-12)
study.save("eps", every=1e-12)
study.save("sigma", every=1e-12)
study.stages.add_relax(
    mechanics="quasistatic",
    kinematics="green_lagrange",
    newton_max_iterations=40,
    newton_rtol=1e-11,
    newton_atol=1e-14,
    load_steps=5,
)
study.stages.add_run(
    until=1e-10,
    mechanics="elastodynamics",
    kinematics="green_lagrange",
    newton_max_iterations=30,
    newton_rtol=1e-10,
    newton_atol=1e-13,
    load_steps=2,
)
"""
        p1 = tmp_path / "gl_orig.py"
        p1.write_text(script_src, encoding="utf-8")
        loaded = load_problem_from_script(p1, lightweight_assets=True)
        relax_ir = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
        run_ir = loaded.stages[1].problem.to_ir(include_geometry_assets=False)

        assert relax_ir["elasticity_modules"][0]["kinematics"] == "green_lagrange"
        assert relax_ir["elasticity_modules"][0]["constitutive_model"] == "neo_hookean"

        relax_pol = relax_ir["problem_meta"]["runtime_metadata"]["mechanical_policy"]
        assert relax_pol["kinematics"] == "green_lagrange"
        assert relax_pol["newton_max_iterations"] == 40
        assert relax_pol["newton_rtol"] == 1e-11
        assert relax_pol["newton_atol"] == 1e-14
        assert relax_pol["load_steps"] == 5

        run_pol = run_ir["problem_meta"]["runtime_metadata"]["mechanical_policy"]
        assert run_pol["kinematics"] == "green_lagrange"
        assert run_pol["newton_max_iterations"] == 30
        assert run_pol["newton_rtol"] == 1e-10
        assert run_pol["newton_atol"] == 1e-13
        assert run_pol["load_steps"] == 2

        # Roundtrip through SceneDocument -> canonical script -> reload
        draft = export_builder_draft(loaded)
        scene = json.loads(json.dumps(build_scene_document_from_builder(draft)))
        rendered = render_scene_document_as_script(scene)
        assert 'kinematics="green_lagrange"' in rendered or "kinematics='green_lagrange'" in rendered
        assert 'constitutive_model="neo_hookean"' in rendered or "constitutive_model='neo_hookean'" in rendered
        assert "newton_max_iterations=40" in rendered
        assert "load_steps=5" in rendered
        p2 = tmp_path / "gl_rt.py"
        p2.write_text(rendered, encoding="utf-8")
        reloaded = load_problem_from_script(p2, lightweight_assets=True)
        assert (
            reloaded.stages[0].problem.to_ir(include_geometry_assets=False)["problem_meta"]["runtime_metadata"]["mechanical_policy"]
            == relax_pol
        )
        assert (
            reloaded.stages[1].problem.to_ir(include_geometry_assets=False)["problem_meta"]["runtime_metadata"]["mechanical_policy"]
            == run_pol
        )
        assert (
            reloaded.stages[0].problem.to_ir(include_geometry_assets=False)["elasticity_modules"]
            == relax_ir["elasticity_modules"]
        )
