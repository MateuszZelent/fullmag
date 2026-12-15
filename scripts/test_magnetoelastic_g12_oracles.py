#!/usr/bin/env python3
"""Host unit tests for Gate G12 piezoelectric analytical oracles, Stroh 8x8 SAW solver & IR builders.

Verifies without requiring `fullmag-bin`:
1. Independent pure-Python/NumPy Stroh / Campbell-Jones 8x8 state-space SAW root-finder
   reproducing textbook `YZ-LiNbO3` (v_short=3423.1 m/s, v_open_vac=3507.6 m/s,
   v_open_dn0=3509.3 m/s, K^2=4.82%-4.92%), `128YX-LiNbO3` (v_short=3909.7 m/s,
   v_open_vac=4016.9 m/s, K^2=5.34%), `YX-LiTaO3`, `AlN`, and `ZnO`, plus strict K^2
   monotonicity, Ingebrigtsen effective permittivity roots/poles, uncoupled Rayleigh limit,
   hexagonal 6mm basal isotropy, SO(3) frame invariance, and independent 1D FEM Bloch cross-check.
2. Exact 1D parallel-plate actuator, open-circuit sensor (C^D_33, V_oc, enthalpy H),
   and clamped floating-electrode oracles against `PiezoelectricMaterial.constitutive`
   and `.enthalpy_density`.
3. Coupled `Ni / YZ-LiNbO3` SAW-FMR hybridization oracle & Kittel+exchange dispersion.
4. Conforming single-body & bilayer periodic Tet4 mesh builders, all G12.1-G12.4 ProblemIR
   builders, IDT finger non-degeneracy margins, CLI lane parsing, and `--oracles-only` JSON receipt.
"""
from __future__ import annotations

import ast
import json
import math
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np

REPO_ROOT = Path(__file__).resolve().parent.parent
for _p in (
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "examples" / "validation",
):
    if str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402
from fullmag.model.mechanics import EPSILON_0_F_PER_M  # noqa: E402
import magnetoelastic_g12_piezo_saw as g12  # noqa: E402

REQUIRED_RECORD_KEYS: tuple[str, ...] = (
    "geometry",
    "boundary_conditions",
    "si_parameters",
    "observable_definition",
    "reference_oracle",
    "error_norm",
    "resolved_execution_lane",
    "execution_receipt",
    "zarr_archive_sha256",
)


def _independent_1d_fem_bloch_saw(
    preset_name: str,
    *,
    k_h: float = 18.0,
    nz: int = 64,
    top_bc: str = "short",
) -> float:
    """Independent 1D P1 Galerkin finite-slab piezoelectric Bloch SAW eigenmode cross-check."""
    mat = fm.PiezoelectricMaterial.preset(preset_name)
    c4, e3, eps_lab, rho = g12.lab_piezo_tensors(mat)
    h_slab = 1.0
    k = k_h / h_slab
    dz = h_slab / nz
    n = nz + 1
    k_uu = np.zeros((3 * n, 3 * n), dtype=np.complex128)
    k_up = np.zeros((3 * n, n), dtype=np.complex128)
    k_pp = np.zeros((n, n), dtype=np.complex128)
    m_uu = np.zeros((3 * n, 3 * n), dtype=np.complex128)
    gp = (0.5 * (1.0 - 1.0 / math.sqrt(3.0)), 0.5 * (1.0 + 1.0 / math.sqrt(3.0)))
    gw = (0.5 * dz, 0.5 * dz)
    for e in range(nz):
        n0, n1 = e, e + 1
        for xi, w in zip(gp, gw):
            nv = (1.0 - xi, xi)
            dnv = (-1.0 / dz, 1.0 / dz)
            for a, na in enumerate((n0, n1)):
                for b, nb in enumerate((n0, n1)):
                    for i in range(3):
                        m_uu[3 * na + i, 3 * nb + i] += w * rho * nv[a] * nv[b]
                    ga = (-1j * k * nv[a], 0.0, dnv[a])
                    gb = (+1j * k * nv[b], 0.0, dnv[b])
                    for i in range(3):
                        for kk in range(3):
                            s_uu = 0.0j
                            for j in (0, 2):
                                for l in (0, 2):
                                    s_uu += ga[j] * c4[i, j, kk, l] * gb[l]
                            k_uu[3 * na + i, 3 * nb + kk] += w * s_uu
                    for i in range(3):
                        s_up = 0.0j
                        for j in (0, 2):
                            for l in (0, 2):
                                s_up += ga[j] * e3[l, i, j] * gb[l]
                        k_up[3 * na + i, nb] += w * s_up
                    s_pp = 0.0j
                    for j in (0, 2):
                        for l in (0, 2):
                            s_pp += ga[j] * eps_lab[j, l] * gb[l]
                    k_pp[na, nb] += w * s_pp
    if top_bc == "vac":
        k_pp[n - 1, n - 1] += EPSILON_0_F_PER_M * abs(k)
    free_u = list(range(3, 3 * n))
    free_p = list(range(1, n - 1 if top_bc == "short" else n))
    k_eff = k_uu[np.ix_(free_u, free_u)] + k_up[np.ix_(free_u, free_p)] @ np.linalg.solve(
        k_pp[np.ix_(free_p, free_p)], k_up[np.ix_(free_u, free_p)].conj().T
    )
    k_eff = 0.5 * (k_eff + k_eff.conj().T)
    m_f = 0.5 * (m_uu[np.ix_(free_u, free_u)] + m_uu[np.ix_(free_u, free_u)].conj().T)
    chol = np.linalg.cholesky(m_f)
    chol_inv = np.linalg.inv(chol)
    evals = np.linalg.eigvalsh(chol_inv @ k_eff @ chol_inv.conj().T)
    return float(math.sqrt(max(float(evals[0]), 0.0)) / k)


class MechanicalArchiveEvidenceTests(unittest.TestCase):
    def test_gauss_norm_requires_a_finite_nonnegative_measurement(self):
        for row in ({}, {"gauss_residual_norm": math.nan}, {"gauss_residual_norm": -0.5},
                    {"gauss_residual_norm": False}):
            with self.subTest(row=row), self.assertRaises(AssertionError):
                g12._extract_gauss_residual(row, {}, None)
        self.assertEqual(g12._extract_gauss_residual({"gauss_residual_norm": 0.0}, {}, None), 0.0)
        self.assertEqual(g12._extract_gauss_residual(
            {}, {"piezoelectric_telemetry": {"gauss_residual_norm": 2e-14}}, None,
        ), 2e-14)

    def test_soa_electromechanical_components_are_decoded_before_node_remapping(self):
        data = np.array([11., 12., 21., 22., 31., 32.])
        for name in ("u", "e_field", "d_field"):
            with self.subTest(name=name):
                actual = g12._decode_zarr_field_frame(data, name, 3, {"storage_layout": "soa_component_major"})
                np.testing.assert_array_equal(actual, [[11., 21., 31.], [12., 22., 32.]])

    def test_spectral_evidence_disagrees_with_request_or_device(self):
        for device in ("gpu", ""):
            with self.subTest(device=device), tempfile.TemporaryDirectory() as tmp:
                summary = {"resolved_engine_id": "cpu_reference", "device": device}
                with self.assertRaises(AssertionError):
                    g12.extract_lane_and_receipt(
                        Path(tmp), summary, expected_engine="fdm", expected_device="gpu",
                    )

    def test_gauss_time_series_needs_a_measurement_at_every_time(self):
        self.assertEqual(g12._max_gauss_residual([
            {"gauss_residual_norm": 3e-15}, {"gauss_residual_norm": 1e-14},
        ]), 1e-14)
        with self.assertRaises(AssertionError):
            g12._max_gauss_residual([{"gauss_residual_norm": 1e-15}, {}])

    def test_requested_device_never_substitutes_for_archive_provenance(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("plate.zarr", "spectrum"):
                with self.subTest(name=name), self.assertRaises(AssertionError):
                    g12.extract_lane_and_receipt(
                        Path(tmp) / name, {"status": "completed"},
                        expected_engine="fem", expected_device="gpu",
                    )


class StrohSawOracleTests(unittest.TestCase):
    def test_stroh_8x8_yz_linbo3_and_128yx_linbo3_textbook_benchmarks(self) -> None:
        yz = g12.solve_stroh_saw("YZ-LiNbO3")
        self.assertAlmostEqual(yz.v_short_m_s, 3423.0958, delta=0.05)
        self.assertAlmostEqual(yz.v_open_vac_m_s, 3507.6032, delta=0.05)
        self.assertAlmostEqual(yz.v_open_dn0_m_s, 3509.3411, delta=0.05)
        self.assertAlmostEqual(yz.v_elastic_uncoupled_m_s, 3389.8793, delta=0.02)
        self.assertAlmostEqual(yz.k2_vac_percent, 4.8185, delta=0.01)
        self.assertAlmostEqual(yz.k2_dn0_percent, 4.9152, delta=0.01)
        self.assertLess(yz.det_short, 1.0e-13)
        self.assertLess(yz.det_open_vac, 1.0e-13)
        self.assertLess(yz.det_open_dn0, 1.0e-13)
        # YZ-LiNbO3 Rayleigh SAW is purely sagittal (u_y == 0 on mirror plane X_cryst = y_lab)
        self.assertLess(yz.surface_displacement_short[1], 1.0e-12)

        ln128 = g12.solve_stroh_saw("128YX-LiNbO3")
        self.assertAlmostEqual(ln128.v_short_m_s, 3909.6600, delta=0.05)
        self.assertAlmostEqual(ln128.v_open_vac_m_s, 4016.9215, delta=0.05)
        self.assertAlmostEqual(ln128.v_open_dn0_m_s, 4018.9303, delta=0.05)
        self.assertAlmostEqual(ln128.k2_vac_percent, 5.3405, delta=0.01)
        self.assertAlmostEqual(ln128.k2_dn0_percent, 5.4378, delta=0.01)
        self.assertLess(ln128.det_short, 1.0e-13)
        self.assertLess(ln128.det_open_vac, 1.0e-13)
        self.assertLess(ln128.det_open_dn0, 1.0e-13)

    def test_stroh_8x8_all_five_presets_and_k2_monotonicity(self) -> None:
        oracles = g12.solve_all_preset_saw_oracles()
        self.assertEqual(tuple(oracles.keys()), g12.G12_PRESET_ORDER)

        expected = {
            "YX-LiTaO3": (3146.1149, 3147.2689, 3147.2884, 0.0733),
            "AlN": (5604.0174, 5612.8234, 5613.7751, 0.3138),
            "ZnO": (2668.1216, 2681.1417, 2682.4127, 0.9712),
            "YZ-LiNbO3": (3423.0958, 3507.6032, 3509.3411, 4.8185),
            "128YX-LiNbO3": (3909.6600, 4016.9215, 4018.9303, 5.3405),
        }
        for name, (v_sh, v_vac, v_dn0, k2_pct) in expected.items():
            res = oracles[name]
            self.assertAlmostEqual(res.v_short_m_s, v_sh, delta=0.05, msg=name)
            self.assertAlmostEqual(res.v_open_vac_m_s, v_vac, delta=0.05, msg=name)
            self.assertAlmostEqual(res.v_open_dn0_m_s, v_dn0, delta=0.05, msg=name)
            self.assertAlmostEqual(res.k2_vac_percent, k2_pct, delta=0.01, msg=name)

            # Subsonic bound vs slowest stiffened bulk wave along +x
            c4, e3, eps_lab, rho = g12.lab_piezo_tensors(fm.PiezoelectricMaterial.preset(name))
            v_bulk_slow, _, _ = g12.stiffened_christoffel_velocities(c4, e3, eps_lab, rho, (1.0, 0.0, 0.0))
            self.assertLessEqual(res.v_limiting_m_s, v_bulk_slow + 1.0e-6)
            self.assertLess(res.v_open_dn0_m_s, res.v_limiting_m_s)

        k2_list = [oracles[n].k2_vac for n in g12.G12_PRESET_ORDER]
        self.assertEqual(k2_list, sorted(k2_list))
        self.assertTrue(all(k2_list[i] < k2_list[i + 1] for i in range(len(k2_list) - 1)))

    def test_ingebrigtsen_effective_permittivity_matches_short_vac_and_dn0(self) -> None:
        for name in ("YZ-LiNbO3", "128YX-LiNbO3", "ZnO"):
            res = g12.solve_stroh_saw(name)
            eps_at_dn0 = g12.stroh_effective_permittivity(name, res.v_open_dn0_m_s)
            eps_at_vac = g12.stroh_effective_permittivity(name, res.v_open_vac_m_s)
            eps_below_sh = g12.stroh_effective_permittivity(name, res.v_short_m_s - 0.5)
            eps_above_sh = g12.stroh_effective_permittivity(name, res.v_short_m_s + 0.5)
            assert eps_at_dn0 is not None and eps_at_vac is not None
            assert eps_below_sh is not None and eps_above_sh is not None

            # Zero at v_open_dn0, +epsilon_0 at v_open_vac, pole sign-flip across v_short
            self.assertLess(abs(eps_at_dn0) / EPSILON_0_F_PER_M, 1.0e-7, msg=name)
            self.assertLess(abs(eps_at_vac - EPSILON_0_F_PER_M) / EPSILON_0_F_PER_M, 1.0e-7, msg=name)
            self.assertLess(eps_below_sh * eps_above_sh, 0.0, msg=f"{name} missing pole sign flip at v_short")

    def test_stroh_8x8_uncoupled_limit_matches_exact_isotropic_sio2_rayleigh(self) -> None:
        e_sio2, nu_sio2, rho_sio2 = 73.0e9, 0.17, 2200.0
        lam = e_sio2 * nu_sio2 / ((1.0 + nu_sio2) * (1.0 - 2.0 * nu_sio2))
        mu = e_sio2 / (2.0 * (1.0 + nu_sio2))
        c_l = math.sqrt((lam + 2.0 * mu) / rho_sio2)
        c_t = math.sqrt(mu / rho_sio2)
        r = (c_t / c_l) ** 2
        roots = np.roots([1.0, -8.0, 8.0 * (3.0 - 2.0 * r), -16.0 * (1.0 - r)])
        xi = min(x.real for x in roots if abs(x.imag) < 1.0e-12 and 0.0 < x.real < 1.0)
        v_r_exact = c_t * math.sqrt(xi)  # 3410.840442 m/s

        sio2_mat = fm.PiezoelectricMaterial(
            name="SiO2_uncoupled",
            elasticity=fm.Elasticity.isotropic(rho=rho_sio2, E=e_sio2, nu=nu_sio2),
            piezoelectricity=fm.Piezoelectricity(e_voigt=((0.0,) * 6,) * 3, epsilon_r=(3.9, 3.9, 3.9)),
        )
        res = g12.solve_stroh_saw(sio2_mat)
        self.assertAlmostEqual(res.v_short_m_s, v_r_exact, delta=1.0e-8)
        self.assertAlmostEqual(res.v_open_vac_m_s, v_r_exact, delta=1.0e-8)
        self.assertAlmostEqual(res.v_open_dn0_m_s, v_r_exact, delta=1.0e-8)
        self.assertLess(abs(res.k2_vac), 1.0e-11)
        self.assertLess(abs(res.k2_dn0), 1.0e-11)

    def test_basal_isotropy_6mm_and_so3_frame_invariance(self) -> None:
        # Hexagonal 6mm (AlN, ZnO): SAW speed is invariant for any propagation angle in the basal xy-plane
        for name in ("AlN", "ZnO"):
            ref = g12.solve_stroh_saw(name, propagation_angle_deg=0.0)
            for psi in (23.0, 45.0, 90.0, 137.5):
                rot = g12.solve_stroh_saw(name, propagation_angle_deg=psi)
                self.assertAlmostEqual(rot.v_short_m_s, ref.v_short_m_s, delta=1.0e-7)
                self.assertAlmostEqual(rot.v_open_vac_m_s, ref.v_open_vac_m_s, delta=1.0e-7)
                self.assertAlmostEqual(rot.v_open_dn0_m_s, ref.v_open_dn0_m_s, delta=1.0e-7)

        # Anisotropic YZ-LiNbO3: rotating lab axes by +37 deg about z and propagating at +37 deg is identical
        psi_deg = 37.0
        psi = math.radians(psi_deg)
        rz_plus = np.array(
            [[math.cos(psi), -math.sin(psi), 0.0], [math.sin(psi), math.cos(psi), 0.0], [0.0, 0.0, 1.0]],
            dtype=np.float64,
        )
        base = fm.PiezoelectricMaterial.yz_linbo3()
        r_new = rz_plus @ np.asarray(base.crystal_axes.matrix, dtype=np.float64)
        rot_axes = fm.CrystalOrientation.from_matrix(tuple(tuple(float(v) for v in row) for row in r_new))
        rotated_mat = fm.PiezoelectricMaterial.yz_linbo3(crystal_axes=rot_axes)
        ref = g12.solve_stroh_saw(base, propagation_angle_deg=0.0)
        got = g12.solve_stroh_saw(rotated_mat, propagation_angle_deg=psi_deg)
        self.assertAlmostEqual(got.v_short_m_s, ref.v_short_m_s, delta=1.0e-7)
        self.assertAlmostEqual(got.v_open_vac_m_s, ref.v_open_vac_m_s, delta=1.0e-7)
        self.assertAlmostEqual(got.v_open_dn0_m_s, ref.v_open_dn0_m_s, delta=1.0e-7)

    def test_stroh_8x8_cross_validated_by_independent_1d_fem_bloch_solver(self) -> None:
        oracles = g12.solve_all_preset_saw_oracles()
        fem_k2_dn0: list[float] = []
        for name in g12.G12_PRESET_ORDER:
            orc = oracles[name]
            v_sh = _independent_1d_fem_bloch_saw(name, k_h=18.0, nz=64, top_bc="short")
            v_vac = _independent_1d_fem_bloch_saw(name, k_h=18.0, nz=64, top_bc="vac")
            v_dn0 = _independent_1d_fem_bloch_saw(name, k_h=18.0, nz=64, top_bc="dn0")
            self.assertLess(v_sh, v_vac)
            self.assertLess(v_vac, v_dn0)
            self.assertLess(abs(v_sh - orc.v_short_m_s) / orc.v_short_m_s, 0.003, msg=name)
            self.assertLess(abs(v_vac - orc.v_open_vac_m_s) / orc.v_open_vac_m_s, 0.003, msg=name)
            self.assertLess(abs(v_dn0 - orc.v_open_dn0_m_s) / orc.v_open_dn0_m_s, 0.003, msg=name)
            fem_k2_dn0.append(2.0 * (v_dn0 - v_sh) / v_dn0)
        self.assertTrue(all(fem_k2_dn0[i] < fem_k2_dn0[i + 1] for i in range(len(fem_k2_dn0) - 1)))


class ParallelPlateAndHybridOracleTests(unittest.TestCase):
    def test_g12_1_1d_oracles_match_full_constitutive_and_enthalpy_densities(self) -> None:
        lz = 80.0e-9
        area = 1.6e-15
        vol = lz * area
        v0 = 5.0
        sigma0 = 1.0e8
        q0 = 1.0e-16

        for name in ("AlN", "ZnO"):
            mat = fm.PiezoelectricMaterial.preset(name)

            # (a) Actuator: T_3 == 0, H == -(E_el + E_elec)
            act = g12.piezo_1d_actuator_oracle(mat, voltage_v=v0, thickness_m=lz, area_m2=area)
            t_v, d_v = mat.constitutive([0.0, 0.0, act["eps_33"], 0.0, 0.0, 0.0], [0.0, 0.0, act["E_z_V_m"]])
            h_dens = mat.enthalpy_density([0.0, 0.0, act["eps_33"], 0.0, 0.0, 0.0], [0.0, 0.0, act["E_z_V_m"]])
            self.assertAlmostEqual(t_v[2], 0.0, delta=1.0e-6)
            self.assertAlmostEqual(d_v[2], act["D_3_C_m2"], delta=1.0e-14)
            self.assertAlmostEqual(h_dens * vol, act["H_piezo_J"], delta=1.0e-26)
            self.assertAlmostEqual(act["H_piezo_J"], -(act["E_el_J"] + act["E_elec_J"]), delta=1.0e-26)

            # (b) Open-circuit sensor: T_3 == sigma0, D_3 == 0, H == 0.5 * C^D_33 * eps^2 * V == E_el + E_elec
            oc = g12.piezo_1d_open_circuit_sensor_oracle(mat, axial_stress_pa=sigma0, thickness_m=lz, area_m2=area)
            t_oc, d_oc = mat.constitutive([0.0, 0.0, oc["eps_33"], 0.0, 0.0, 0.0], [0.0, 0.0, oc["E_z_V_m"]])
            h_oc = mat.enthalpy_density([0.0, 0.0, oc["eps_33"], 0.0, 0.0, 0.0], [0.0, 0.0, oc["E_z_V_m"]])
            self.assertAlmostEqual(t_oc[2], sigma0, delta=1.0e-5)
            self.assertAlmostEqual(d_oc[2], 0.0, delta=1.0e-14)
            self.assertAlmostEqual(h_oc * vol, oc["H_piezo_J"], delta=1.0e-26)
            self.assertAlmostEqual(oc["H_piezo_J"], oc["E_el_J"] + oc["E_elec_J"], delta=1.0e-26)
            self.assertGreater(oc["C33_D_Pa"], oc["C33_E_Pa"])
            self.assertAlmostEqual(oc["k_t_squared"], 1.0 - oc["C33_E_Pa"] / oc["C33_D_Pa"], places=14)

            # (c) Floating electrode (clamped eps = 0): Q_0 = -D_3 * A, V = Q_0 / C, E_elec = Q_0^2 / (2C)
            fl = g12.piezo_1d_floating_electrode_oracle(mat, total_charge_c=q0, thickness_m=lz, area_m2=area)
            t_fl, d_fl = mat.constitutive([0.0] * 6, [0.0, 0.0, fl["E_z_V_m"]])
            h_fl = mat.enthalpy_density([0.0] * 6, [0.0, 0.0, fl["E_z_V_m"]])
            self.assertAlmostEqual(-d_fl[2] * area, q0, delta=1.0e-28)
            self.assertAlmostEqual(t_fl[2], fl["T_3_blocking_Pa"], delta=1.0e-5)
            self.assertAlmostEqual(h_fl * vol, fl["H_piezo_J"], delta=1.0e-26)
            self.assertAlmostEqual(fl["H_piezo_J"], -fl["E_elec_J"], delta=1.0e-26)

    def test_ni_yz_linbo3_saw_fmr_oracle_and_kittel_crossing(self) -> None:
        hyb = g12.solve_ni_yz_linbo3_saw_fmr_oracle()
        self.assertGreater(hyb["v_saw_m_s"], 3000.0)
        self.assertLess(hyb["v_saw_m_s"], 3510.0)
        f_mag = g12.kittel_exchange_frequency_hz(hyb["h0_crossing_a_m"], hyb["k_saw_rad_m"])
        self.assertAlmostEqual(f_mag, hyb["f_saw_hz"], delta=1.0e-3)
        self.assertGreater(hyb["gap_plus_k_mhz"], 50.0)
        self.assertGreater(hyb["gap_minus_k_mhz"], 30.0)
        self.assertNotAlmostEqual(hyb["gap_plus_k_mhz"], hyb["gap_minus_k_mhz"], places=1)


class MeshBuildersAndProblemIRTests(unittest.TestCase):
    def test_script_parses_cleanly_and_supports_all_lane_selectors(self) -> None:
        script_path = REPO_ROOT / "examples" / "validation" / "magnetoelastic_g12_piezo_saw.py"
        ast.parse(script_path.read_text(encoding="utf-8"), filename=str(script_path))
        self.assertEqual(len(g12.parse_lanes("all")), 4)
        self.assertEqual(g12.parse_lanes("fdm"), [("fdm", "cpu"), ("fdm", "gpu")])
        self.assertEqual(g12.parse_lanes("fem"), [("fem", "cpu"), ("fem", "gpu")])
        self.assertEqual(g12.parse_lanes("fdm_gpu"), [("fdm", "gpu")])
        self.assertEqual(g12.parse_lanes("fem_cpu"), [("fem", "cpu")])
        with self.assertRaises(ValueError):
            g12.parse_lanes("invalid_lane")

    def test_tet4_single_and_bilayer_meshes_have_positive_jacobians_and_periodic_seams(self) -> None:
        assets, nodes, tets = g12.build_tet4_box_mesh(
            "box_per", 4, 1, 6, (400.0e-9, 25.0e-9, 600.0e-9), periodic_axes=(True, True, False)
        )
        total_vol = 0.0
        for tet in tets:
            p0, p1, p2, p3 = (nodes[k] for k in tet)
            det = float(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0))))
            self.assertGreater(det, 0.0)
            total_vol += det / 6.0
        self.assertAlmostEqual(total_vol, 400.0e-9 * 25.0e-9 * 600.0e-9, delta=1.0e-33)
        mesh_ir = assets["fem_mesh_assets"][0]["mesh"]
        self.assertEqual(len(mesh_ir["periodic_boundary_pairs"]), 2)
        for pair in mesh_ir["periodic_node_pairs"]:
            diff = nodes[pair["node_b"]] - nodes[pair["node_a"]]
            expected = [400.0e-9, 0.0, 0.0] if pair["pair_id"] == "x_faces" else [0.0, 25.0e-9, 0.0]
            np.testing.assert_allclose(diff, expected, atol=1.0e-18)

        b_assets, b_nodes, b_tets, b_marks = g12.build_bilayer_tet4_domain_mesh(
            bottom_geom_name="sub",
            top_geom_name="ni",
            nx=2,
            ny=1,
            nz_bottom=4,
            nz_top=2,
            dx=20.0e-9,
            dy=20.0e-9,
            dz=20.0e-9,
        )
        self.assertEqual(set(b_marks), {1, 2})
        b_vol = sum(
            float(np.linalg.det(np.column_stack((b_nodes[t[1]] - b_nodes[t[0]], b_nodes[t[2]] - b_nodes[t[0]], b_nodes[t[3]] - b_nodes[t[0]])))) / 6.0
            for t in b_tets
        )
        self.assertAlmostEqual(b_vol, 40.0e-9 * 20.0e-9 * 120.0e-9, delta=1.0e-34)
        roles = b_assets["fem_domain_mesh_asset"]["mesh"]["facets"]["roles"]
        self.assertIn("material_interface", roles)
        self.assertIn("exterior", roles)

    def test_all_g12_problem_ir_builders_produce_valid_fp64_json_and_clean_idt_margins(self) -> None:
        for engine in ("fdm", "fem"):
            for mode in ("actuator", "open_circuit_sensor", "floating_electrode"):
                ir, _, _ = g12.build_g12_1_plate_ir(preset_name="AlN", mode=mode, engine=engine, device="cpu")
                json.dumps(ir)
                self.assertEqual(len(ir["piezoelectric_modules"]), 1)
                self.assertEqual(ir["backend_policy"]["execution_precision"], "double")

            ir_saw, _ = g12.build_g12_2_saw_eigen_ir(
                preset_name="YZ-LiNbO3", top_electric_bc="open_circuit", engine=engine, device="cpu"
            )
            json.dumps(ir_saw)
            self.assertEqual(len(ir_saw["piezoelectric_modules"]), 1)
            self.assertEqual(len(ir_saw["electric_bcs"]), 2)

            ir_fr = g12.build_g12_3_idt_fr_ir(engine=engine, device="cpu", frequencies_hz=[8.0e9, 8.66e9, 9.2e9])
            json.dumps(ir_fr)
            idt_bcs = [b for b in ir_fr["electric_bcs"] if b["kind"] == "idt_voltage_drive"]
            self.assertEqual(len(idt_bcs), 1)
            # Verify IDT finger edge margin >= 0.20*dx on BOTH nx=14 FEM nodes and FDM cell centers!
            lam = idt_bcs[0]["pitch_m"]
            half_p = 0.5 * lam
            half_w = 0.5 * idt_bcs[0]["metallization_ratio"] * half_p
            cx = idt_bcs[0]["center_m"][0]
            dx_fr = lam / 14.0
            for pts in (
                [i * dx_fr for i in range(15)],
                [(i + 0.5) * dx_fr for i in range(14)],
            ):
                for x in pts:
                    for k_f in (0, 1):
                        f_center = cx + (k_f - 0.5) * half_p
                        dist_to_edge = abs(abs(x - f_center) - half_w)
                        self.assertGreaterEqual(dist_to_edge, 0.20 * dx_fr)

            ir_td, _, _, _ = g12.build_g12_3_idt_burst_ir(engine=engine, device="cpu", f0_hz=8.66e9)
            json.dumps(ir_td)
            self.assertEqual(len(ir_td["piezoelectric_modules"]), 1)

            ir_rec, _, _ = g12.build_g12_3_reciprocity_ir(engine=engine, device="cpu", tx_port=1)
            json.dumps(ir_rec)
            self.assertEqual(
                sum(1 for b in ir_rec["electric_bcs"] if b["kind"] == "floating_electrode"), 2
            )

            for st_kind in ("relax", "eigenmodes"):
                ir_e1 = g12.build_g12_3_ni_linbo3_eigen_ir(
                    engine=engine,
                    device="cpu",
                    stage_kind=st_kind,
                    h0_a_m=2.27e5,
                    b1_pa=g12.NI_B1,
                    b2_pa=g12.NI_B2,
                    k_saw_rad_m=2.0 * math.pi / 400.0e-9,
                )
                json.dumps(ir_e1)
                self.assertEqual(len(ir_e1["magnets"]), 1)
                self.assertEqual(len(ir_e1["piezoelectric_modules"]), 1)
                if engine == "fem":
                    rm = ir_e1["geometry_assets"]["fem_domain_mesh_asset"]["region_markers"]
                    gnames = {e["name"] for e in ir_e1["geometry"]["entries"]}
                    self.assertEqual({r["geometry_name"] for r in rm}, gnames)

            for st_kind in ("relax", "frequency_response"):
                ir_f1 = g12.build_g12_3_ni_linbo3_idt_fr_ir(
                    engine=engine,
                    device="cpu",
                    stage_kind=st_kind,
                    h0_a_m=2.64e5,
                    b1_pa=g12.NI_B1,
                    b2_pa=g12.NI_B2,
                    frequencies_hz=[9.52e9],
                )
                json.dumps(ir_f1)
                self.assertEqual(len(ir_f1["magnets"]), 1)
                self.assertEqual(len(ir_f1["piezoelectric_modules"]), 1)
                if st_kind == "frequency_response":
                    self.assertTrue(any(b["kind"] == "idt_voltage_drive" for b in ir_f1["electric_bcs"]))
                if engine == "fem":
                    rm = ir_f1["geometry_assets"]["fem_domain_mesh_asset"]["region_markers"]
                    gnames = {e["name"] for e in ir_f1["geometry"]["entries"]}
                    self.assertEqual({r["geometry_name"] for r in rm}, gnames)

    def test_oracles_only_cli_produces_valid_receipt_and_zarr_sha256(self) -> None:
        with tempfile.TemporaryDirectory(prefix="g12_oracle_test_") as tmp:
            work_dir = Path(tmp) / "work"
            json_out = Path(tmp) / "g12_record.json"
            rc = g12.main(["--oracles-only", "--work-dir", str(work_dir), "--json-out", str(json_out)])
            self.assertEqual(rc, 0)
            rec = json.loads(json_out.read_text(encoding="utf-8"))
            self.assertEqual(rec["gate_id"], "G12_piezo_saw")
            self.assertTrue(rec["passed"])
            self.assertGreaterEqual(rec["case_count"], 1)
            for case in rec["cases"]:
                for key in REQUIRED_RECORD_KEYS:
                    self.assertIn(key, case, f"Missing required receipt key {key!r}")
                sha = case["zarr_archive_sha256"]
                self.assertEqual(len(sha), 64)
                self.assertGreater(len(set(sha)), 6)


if __name__ == "__main__":
    unittest.main()
