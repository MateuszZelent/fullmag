"""Comprehensive unit tests for Track B1 Coupled Piezoelectricity & IDT Electrodes Python DSL."""
from __future__ import annotations

import math
from pathlib import Path
import sys
import unittest

import numpy as np

_SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

import fullmag as fm


# Voigt [11, 22, 33, 23, 13, 12] <-> symmetric 3x3 index pairs
_VOIGT_TO_IJ = ((0, 0), (1, 1), (2, 2), (1, 2), (0, 2), (0, 1))


def _e_voigt_to_tensor3(e_voigt: tuple[tuple[float, ...], ...]) -> np.ndarray:
    t = np.zeros((3, 3, 3), dtype=np.float64)
    for k in range(3):
        for voigt_idx, (i, j) in enumerate(_VOIGT_TO_IJ):
            val = float(e_voigt[k][voigt_idx])
            t[k, i, j] = val
            t[k, j, i] = val
    return t


def _tensor3_to_e_voigt(t: np.ndarray) -> np.ndarray:
    out = np.zeros((3, 6), dtype=np.float64)
    for k in range(3):
        for voigt_idx, (i, j) in enumerate(_VOIGT_TO_IJ):
            out[k, voigt_idx] = t[k, i, j]
    return out


class PiezoelectricPhysicsAndPresetsTests(unittest.TestCase):
    def test_all_five_verified_si_presets_have_born_spd_and_valid_so3(self) -> None:
        presets = [
            ("YZ-LiNbO3", fm.PiezoelectricMaterial.yz_linbo3(), "trigonal_3m", 4647.0),
            ("128YX-LiNbO3", fm.PiezoelectricMaterial.linbo3_128yx(), "trigonal_3m", 4647.0),
            ("YX-LiTaO3", fm.PiezoelectricMaterial.yx_litao3(), "trigonal_3m", 7454.0),
            ("AlN", fm.PiezoelectricMaterial.aln(), "hexagonal", 3260.0),
            ("ZnO", fm.PiezoelectricMaterial.zno(), "hexagonal", 5680.0),
        ]
        for key, mat, expected_sym, expected_rho in presets:
            self.assertEqual(mat.symmetry, expected_sym)
            self.assertAlmostEqual(mat.rho, expected_rho, places=9)
            self.assertEqual(mat.material_class, "piezoelectric_solid")
            # Lookup by canonical and normalized aliases
            via_lookup = fm.PiezoelectricMaterial.preset(key)
            self.assertEqual(via_lookup.e_voigt, mat.e_voigt)
            self.assertEqual(via_lookup.epsilon_s, mat.epsilon_s)

            # Permittivity is strictly SPD in both crystal and lab frames
            eps_cryst = np.array(mat.epsilon_s, dtype=np.float64)
            np.testing.assert_allclose(eps_cryst, eps_cryst.T, atol=1e-26)
            eigvals_cryst = np.linalg.eigvalsh(eps_cryst)
            self.assertTrue(np.all(eigvals_cryst > 0.0), f"{key} crystal eps^S not SPD")

            e_lab, eps_lab = mat.piezoelectricity.rotated_tensors()
            eps_lab_arr = np.array(eps_lab, dtype=np.float64)
            eigvals_lab = np.linalg.eigvalsh(eps_lab_arr)
            np.testing.assert_allclose(np.sort(eigvals_lab), np.sort(eigvals_cryst), rtol=1e-13)
            self.assertEqual(len(e_lab), 3)
            self.assertTrue(all(len(row) == 6 for row in e_lab))

            if mat.crystal_axes is not None:
                r = np.array(mat.crystal_axes.matrix, dtype=np.float64)
                np.testing.assert_allclose(r.T @ r, np.eye(3), atol=1e-13)
                self.assertAlmostEqual(float(np.linalg.det(r)), 1.0, places=13)

        # Verify YZ-LiNbO3 specific reference constants (Warner-Onoe-Coquin 1967)
        ln = fm.PiezoelectricMaterial.yz_linbo3()
        self.assertAlmostEqual(ln.e_voigt[0][4], 3.70, places=12)  # e15
        self.assertAlmostEqual(ln.e_voigt[0][5], -2.50, places=12)  # e16 = -e22 (no factor 2!)
        self.assertAlmostEqual(ln.e_voigt[1][0], -2.50, places=12)  # e21 = -e22
        self.assertAlmostEqual(ln.e_voigt[1][1], 2.50, places=12)   # e22
        self.assertAlmostEqual(ln.e_voigt[2][0], 0.20, places=12)   # e31
        self.assertAlmostEqual(ln.e_voigt[2][2], 1.30, places=12)   # e33
        self.assertAlmostEqual(ln.epsilon_r[0][0], 44.0, places=12)
        self.assertAlmostEqual(ln.epsilon_r[2][2], 29.0, places=12)

    def test_so3_rotation_matches_exact_third_rank_tensor_contraction(self) -> None:
        # Arbitrary general SO(3) rotation built from QR of non-trivial matrix
        a = np.array([[0.3, -1.2, 0.7], [0.8, 0.5, -0.4], [-0.2, 0.9, 1.1]], dtype=np.float64)
        q, _ = np.linalg.qr(a)
        if np.linalg.det(q) < 0.0:
            q[:, 0] = -q[:, 0]
        rot = fm.CrystalOrientation.from_matrix(tuple(tuple(float(v) for v in row) for row in q))

        ln = fm.PiezoelectricMaterial.yz_linbo3()
        e_rot = np.array(fm.rotate_piezo_e_3x6(ln.e_voigt, rot), dtype=np.float64)
        eps_rot = np.array(fm.rotate_permittivity_3x3(ln.epsilon_s, rot), dtype=np.float64)

        e_cryst_3 = _e_voigt_to_tensor3(ln.e_voigt)
        e_lab_3_ref = np.einsum("kr,ip,jq,rpq->kij", q, q, q, e_cryst_3)
        e_rot_ref = _tensor3_to_e_voigt(e_lab_3_ref)
        np.testing.assert_allclose(e_rot, e_rot_ref, rtol=1e-14, atol=1e-14)

        eps_ref = q @ np.array(ln.epsilon_s, dtype=np.float64) @ q.T
        np.testing.assert_allclose(eps_rot, eps_ref, rtol=1e-14, atol=1e-26)

    def test_point_group_invariance_3m_and_6mm(self) -> None:
        # 3m invariance under C3z (120 deg about z)
        th120 = math.radians(120.0)
        rz120 = (
            (math.cos(th120), -math.sin(th120), 0.0),
            (math.sin(th120), math.cos(th120), 0.0),
            (0.0, 0.0, 1.0),
        )
        ln = fm.PiezoelectricMaterial.yz_linbo3()
        e_120 = np.array(fm.rotate_piezo_e_3x6(ln.e_voigt, rz120), dtype=np.float64)
        np.testing.assert_allclose(e_120, np.array(ln.e_voigt), rtol=1e-14, atol=1e-14)

        # 6mm invariance under arbitrary z-rotation (e.g. 37 deg)
        th37 = math.radians(37.0)
        rz37 = (
            (math.cos(th37), -math.sin(th37), 0.0),
            (math.sin(th37), math.cos(th37), 0.0),
            (0.0, 0.0, 1.0),
        )
        aln = fm.PiezoelectricMaterial.aln()
        e_37 = np.array(fm.rotate_piezo_e_3x6(aln.e_voigt, rz37), dtype=np.float64)
        np.testing.assert_allclose(e_37, np.array(aln.e_voigt), rtol=1e-14, atol=1e-14)

    def test_electric_enthalpy_derivatives_match_constitutive_T_and_D(self) -> None:
        ln = fm.PiezoelectricMaterial.yz_linbo3()
        eps_v = np.array([1.2e-4, -0.7e-4, 0.5e-4, 0.3e-4, -0.4e-4, 0.8e-4], dtype=np.float64)
        e_vec = np.array([2.5e5, -1.8e5, 3.1e5], dtype=np.float64)
        t_val, d_val = ln.constitutive(eps_v.tolist(), e_vec.tolist())

        # Finite-difference check dH/d(eps_I) == T_I
        h_eps = 1e-8
        for i in range(6):
            ep = eps_v.copy()
            em = eps_v.copy()
            ep[i] += h_eps
            em[i] -= h_eps
            dh_deps = (ln.enthalpy_density(ep.tolist(), e_vec.tolist()) - ln.enthalpy_density(em.tolist(), e_vec.tolist())) / (2.0 * h_eps)
            self.assertAlmostEqual(dh_deps, t_val[i], delta=1e-6 * max(1.0, abs(t_val[i])))

        # Finite-difference check -dH/d(E_k) == D_k
        h_e = 1.0
        for k in range(3):
            fp = e_vec.copy()
            fm_ = e_vec.copy()
            fp[k] += h_e
            fm_[k] -= h_e
            neg_dh_de = -(ln.enthalpy_density(eps_v.tolist(), fp.tolist()) - ln.enthalpy_density(eps_v.tolist(), fm_.tolist())) / (2.0 * h_e)
            self.assertAlmostEqual(neg_dh_de, d_val[k], delta=1e-9 * max(1.0, abs(d_val[k])))

    def test_validation_rejects_non_spd_permittivity_and_non_finite_e(self) -> None:
        zero_e = ((0.0,) * 6,) * 3
        with self.assertRaisesRegex(ValueError, "strictly positive definite"):
            fm.Piezoelectricity(e_voigt=zero_e, epsilon_r=(10.0, -1.0, 10.0))
        with self.assertRaisesRegex(ValueError, "strictly positive definite"):
            fm.Piezoelectricity(
                e_voigt=zero_e,
                epsilon_r=((1.0, 2.0, 0.0), (2.0, 1.0, 0.0), (0.0, 0.0, 1.0)),
            )
        with self.assertRaisesRegex(ValueError, "symmetric"):
            fm.Piezoelectricity(
                e_voigt=zero_e,
                epsilon_r=((10.0, 1.0, 0.0), (0.0, 10.0, 0.0), (0.0, 0.0, 10.0)),
            )
        with self.assertRaises(ValueError):
            fm.Piezoelectricity(
                e_voigt=((float("nan"), 0.0, 0.0, 0.0, 0.0, 0.0), (0.0,) * 6, (0.0,) * 6),
                epsilon_r=(10.0, 10.0, 10.0),
            )
        with self.assertRaises(ValueError):
            fm.Piezoelectricity(
                e_voigt=zero_e,
                epsilon_r=(10.0, 10.0, 10.0),
                epsilon_s=(1e-10, 1e-10, 1e-10),
            )


class PiezoelectricStudyAndProblemDslTests(unittest.TestCase):
    def setUp(self) -> None:
        fm.reset()

    def tearDown(self) -> None:
        fm.reset()

    def test_elastic_only_piezoelectric_substrate_and_all_electric_bcs_round_trip(self) -> None:
        s = fm.study("yz_linbo3_saw_idt")
        s.engine("fdm")
        s.cell(20e-9, 20e-9, 20e-9)

        sub = s.solid(fm.Box(2e-6, 1e-6, 0.4e-6), name="substrate")
        sub.material = fm.PiezoelectricMaterial.yz_linbo3()
        self.assertIsNotNone(sub.elasticity)
        self.assertIsNotNone(sub.piezoelectricity)

        sub.mechanical_bc.clamped("z-")
        sub.electric_bc.grounded("z-")
        sub.electric_bc.open_circuit("x-")
        sub.electric_bc.dirichlet("x+", voltage_v=1.5, envelope=fm.ConstantEnvelope(value=1.0))
        sub.electric_bc.floating_electrode("y+", electrode_id="float_top", total_charge_c=0.0)
        sub.electric_bc.idt_voltage(
            drive_id="idt_tx",
            surface="z+",
            center_m=(0.0, 0.0, 0.2e-6),
            direction=(1.0, 0.0, 0.0),
            pitch_m=0.4e-6,
            finger_pairs=3,
            aperture_m=0.8e-6,
            voltage_amplitude_v=2.0,
            frequency_hz=4.0e9,
            bipolar=True,
        )

        s.stages.add_run(
            1e-9,
            stage_id="saw",
            mechanics="elastodynamics",
        ).autosave(
            fm.StageAutosave(
                fields=(
                    fm.FieldAutosave("u", 1e-10),
                    fm.FieldAutosave("phi_e", 1e-10),
                    fm.FieldAutosave("e_field", 1e-10),
                    fm.FieldAutosave("d_field", 1e-10),
                ),
                table=fm.TableAutosave(
                    t_sampl=1e-10,
                    quantities=("E_el", "E_kin_el", "E_elec", "H_piezo"),
                ),
            )
        )

        ir = s.to_ir(include_geometry_assets=False)
        self.assertEqual(len(ir["piezoelectric_modules"]), 1)
        self.assertEqual(len(ir["electric_bcs"]), 5)
        mod_ir = ir["piezoelectric_modules"][0]
        self.assertEqual(mod_ir["object_id"], "substrate")
        self.assertEqual(len(mod_ir["e_voigt_c_per_m2"]), 3)
        self.assertEqual(len(mod_ir["epsilon_s_upper_f_per_m"]), 6)

        # Exact round-trip for ObjectPiezoelectricModule & every ElectricBoundary
        mod_rt = fm.ObjectPiezoelectricModule.from_ir(mod_ir)
        self.assertEqual(mod_rt.to_ir(), mod_ir)
        for bc_ir in ir["electric_bcs"]:
            bc_rt = fm.ElectricBoundary.from_ir(bc_ir)
            self.assertEqual(bc_rt.to_ir(), bc_ir)

        # Physics graph records elasticity -> piezoelectric edge
        graph = ir["physics_graph"]
        piezo_nodes = [m for m in graph["modules"] if m["kind"] == "piezoelectric"]
        self.assertEqual(len(piezo_nodes), 1)
        self.assertEqual(piezo_nodes[0]["activation"], "active")
        self.assertTrue(
            any(e["kind"] == "elasticity_to_piezoelectric" for e in graph["edges"])
        )

    def test_coupled_ni_on_yz_linbo3_heterostructure_and_multiferroic_magnet(self) -> None:
        s = fm.study("ni_on_yz_linbo3")
        s.engine("fem")
        s.objects.mesh.defaults(hmax=50e-9)

        sub = s.solid(fm.Box(1e-6, 0.5e-6, 0.4e-6), name="linbo3")
        sub.material = fm.PiezoelectricMaterial.yz_linbo3()
        sub.electric_bc.grounded("z-")
        sub.electric_bc.open_circuit("z+")

        ni = s.geometry(fm.Box(1e-6, 0.5e-6, 0.05e-6).translate((0.0, 0.0, 0.225e-6)), name="ni_film")
        ni.Ms = 4.85e5
        ni.Aex = 8.0e-12
        ni.alpha = 0.04
        ni.m = fm.texture.uniform(1, 0, 0)
        ni.elasticity = fm.Elasticity.isotropic(rho=8900.0, E=200e9, nu=0.31)
        ni.magnetoelastic = fm.MagnetoelasticCoupling.cubic(B1=6.2e6, B2=4.3e6)
        # Also test direct piezoelectricity attachment on a multiferroic MagnetHandle
        ni.piezoelectricity = fm.Piezoelectricity.aln()

        s.stages.add_relax(stage_id="eq", dt=1e-13, mechanics="quasistatic")
        ir = s.to_ir(include_geometry_assets=False)
        self.assertEqual(len(ir["elasticity_modules"]), 2)
        self.assertEqual(len(ir["piezoelectric_modules"]), 2)
        self.assertEqual(len(ir["magnetoelastic_modules"]), 1)
        self.assertEqual(len(ir["electric_bcs"]), 2)

    def test_low_level_problem_auto_derives_piezo_from_non_magnetic_solid(self) -> None:
        solid_obj = fm.NonMagneticSolid(
            name="aln_slab",
            geometry=fm.Box(1e-6, 1e-6, 0.2e-6),
            material=fm.PiezoelectricMaterial.aln(),
        )
        prob = fm.Problem(
            name="aln_cap",
            magnets=(),
            energy=(),
            solids=(solid_obj,),
            mechanical_bcs=(fm.MechanicalBoundaryCondition("clamped", "aln_slab:z-"),),
            electric_bcs=(
                fm.ElectricBoundary.grounded("aln_slab:z-"),
                fm.ElectricBoundary.voltage("aln_slab:z+", 5.0),
            ),
            study=fm.Relaxation(
                mechanics="quasistatic",
                outputs=(
                    fm.SaveField("phi_e", 1e-12),
                    fm.SaveField("e_field", 1e-12),
                    fm.SaveField("d_field", 1e-12),
                    fm.Snapshot("phi_e", "3D", 1e-12),
                    fm.SaveScalar("E_elec", 1e-12),
                    fm.SaveScalar("H_piezo", 1e-12),
                ),
            ),
            discretization=fm.DiscretizationHints(fdm=fm.FDM(default_cell=(50e-9, 50e-9, 20e-9))),
        )
        self.assertEqual(len(prob.elasticity_modules), 1)
        self.assertEqual(len(prob.piezoelectric_modules), 1)
        ir = prob.to_ir(include_geometry_assets=False)
        self.assertEqual(len(ir["piezoelectric_modules"]), 1)
        self.assertEqual(len(ir["electric_bcs"]), 2)

    def test_problem_validation_guards_piezo_requires_elasticity_and_electric_bc_requires_piezo(
        self,
    ) -> None:
        solid_no_el = fm.NonMagneticSolid(name="bare", geometry=fm.Box(1e-6, 1e-6, 0.2e-6))
        solid_with_el = fm.NonMagneticSolid(
            name="base",
            geometry=fm.Box(1e-6, 1e-6, 0.2e-6).translate((0.0, 0.0, -0.2e-6)),
            material=fm.ElasticMaterial(
                name="Si", elasticity=fm.Elasticity.isotropic(rho=2330.0, E=160e9, nu=0.22)
            ),
        )
        with self.assertRaisesRegex(ValueError, "piezoelectric_requires_object_elasticity"):
            fm.Problem(
                name="bad_no_el",
                magnets=(),
                energy=(),
                solids=(solid_no_el, solid_with_el),
                piezoelectric_modules=(
                    fm.ObjectPiezoelectricModule(
                        id="bare:piezo",
                        object_id="bare",
                        piezoelectricity=fm.Piezoelectricity.aln(),
                    ),
                ),
                study=fm.Relaxation(outputs=(fm.SaveField("u", 1e-12),), mechanics="quasistatic"),
            )

        solid_el_only = fm.NonMagneticSolid(
            name="si",
            geometry=fm.Box(1e-6, 1e-6, 0.2e-6),
            material=fm.ElasticMaterial(
                name="Si", elasticity=fm.Elasticity.isotropic(rho=2330.0, E=160e9, nu=0.22)
            ),
        )
        with self.assertRaisesRegex(ValueError, "electric_bc_requires_piezoelectric_module"):
            fm.Problem(
                name="bad_ebc_no_piezo",
                magnets=(),
                energy=(),
                solids=(solid_el_only,),
                electric_bcs=(fm.ElectricBoundary.grounded("si:z-"),),
                study=fm.Relaxation(outputs=(fm.SaveField("u", 1e-12),), mechanics="quasistatic"),
            )

        # Verify PiezoelectricMaterial.to_elastic_material() works cleanly
        em = fm.PiezoelectricMaterial.yz_linbo3().to_elastic_material()
        self.assertIsInstance(em, fm.ElasticMaterial)
        self.assertEqual(em.symmetry, "trigonal_3m")


if __name__ == "__main__":
    unittest.main()
