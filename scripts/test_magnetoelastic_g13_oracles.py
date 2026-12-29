#!/usr/bin/env python3
"""Host unit tests for Gate G13 analytical oracles, conforming mesh builders,
2-BC scattering-matrix extractor, and Track B2 v2.2 ProblemIR builders.

Runs completely on the host with zero dependency on the compiled Docker binary.
"""
from __future__ import annotations

import json
import math
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[1]
for _p in (
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "examples" / "validation",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import magnetoelastic_g13_v22_th_schoenberg_nl as g13  # noqa: E402


def _synthetic_1d_schoenberg_slab_field(
    *,
    z_pts: np.ndarray,
    l_a: float,
    l_b: float,
    omega: float,
    c_wave: float,
    z_imp: float,
    k_if: float,
    d_if: float,
    top_bc: str,
    t0: complex = 1.0e5 + 0.0j,
) -> np.ndarray:
    """Exact analytical 1D harmonic displacement u(z) in [0, l_a] U [l_a, l_a + l_b].

    Solves the exact 4x4 boundary-value linear system for (A_+, A_-, B_+, B_-):
      u_A(z) = A_+ exp(-i*k*(z - l_a)) + A_- exp(+i*k*(z - l_a))
      u_B(z) = B_+ exp(-i*k*(z - l_a)) + B_- exp(+i*k*(z - l_a))
    subject to:
      (1) bottom z=0: sigma_A(0) = -t0  (outward normal -z => traction t_z = -sigma_zz = t0 -> sigma_zz = -t0)
      (2) interface z=l_a: sigma_A(l_a) = sigma_B(l_a)
      (3) interface z=l_a: sigma_B(l_a) = (K_if + i*omega*D_if) * (u_B(l_a) - u_A(l_a))
      (4) top z=l_a+l_b: sigma_B(l_a+l_b) = 0 ("free") or u_B(l_a+l_b) = 0 ("clamped").
    """
    k = omega / c_wave
    k_tilde = complex(k_if, omega * d_if)
    iwz = 1j * omega * z_imp
    e_m_a = np.exp(+1j * k * l_a)  # exp(-i*k*(0 - l_a))
    e_p_a = np.exp(-1j * k * l_a)  # exp(+i*k*(0 - l_a))
    e_m_b = np.exp(-1j * k * l_b)  # exp(-i*k*l_b)
    e_p_b = np.exp(+1j * k * l_b)  # exp(+i*k*l_b)

    # Unknowns x = [A_+, A_-, B_+, B_-]
    mat = np.zeros((4, 4), dtype=np.complex128)
    rhs = np.zeros(4, dtype=np.complex128)
    # (1) sigma_A(0) = -iwz * (A_+ * e_m_a - A_- * e_p_a) = -t0
    mat[0, 0] = -iwz * e_m_a
    mat[0, 1] = +iwz * e_p_a
    rhs[0] = -t0
    # (2) sigma_A(l_a) - sigma_B(l_a) = -iwz * (A_+ - A_- - B_+ + B_-) = 0
    mat[1, :] = [1.0, -1.0, -1.0, 1.0]
    # (3) sigma_B(l_a) - k_tilde * (u_B(l_a) - u_A(l_a)) = 0
    #     => -iwz*(B_+ - B_-) - k_tilde*(B_+ + B_- - A_+ - A_-) = 0
    mat[2, 0] = +k_tilde
    mat[2, 1] = +k_tilde
    mat[2, 2] = -iwz - k_tilde
    mat[2, 3] = +iwz - k_tilde
    # (4) top BC at z = l_a + l_b
    if top_bc == "free":
        mat[3, 2] = -e_m_b
        mat[3, 3] = +e_p_b
    elif top_bc == "clamped":
        mat[3, 2] = e_m_b
        mat[3, 3] = e_p_b
    else:
        raise ValueError(top_bc)

    ap, am, bp, bm = np.linalg.solve(mat, rhs)
    dz = z_pts - l_a
    out = np.empty(len(z_pts), dtype=np.complex128)
    ma = z_pts < l_a
    mb = ~ma
    out[ma] = ap * np.exp(-1j * k * dz[ma]) + am * np.exp(+1j * k * dz[ma])
    out[mb] = bp * np.exp(-1j * k * dz[mb]) + bm * np.exp(+1j * k * dz[mb])
    return out


class TestGateG13CliAndMeshes(unittest.TestCase):
    def test_mechanics_frames_follow_explicit_storage_layout(self) -> None:
        for name, count in (("u", 3), ("gl_strain", 6), ("pk2_stress", 6), ("pk1_stress", 9)):
            points = np.arange(2 * count, dtype=float).reshape(2, count)
            with self.subTest(field=name):
                np.testing.assert_array_equal(
                    g13._decode_zarr_field_frame(points.T.ravel(), name, count,
                                                  {"storage_layout": "soa_component_major"}),
                    points,
                )
                np.testing.assert_array_equal(
                    g13._decode_zarr_field_frame(points.ravel(), name, count, {}), points,
                )

    def test_execution_evidence_cannot_be_filled_from_expected_lane(self) -> None:
        with tempfile.TemporaryDirectory() as path:
            out = Path(path)
            run = {"status": "completed"}

            def check():
                return g13.extract_lane_and_receipt(
                    out, run, expected_engine="fdm", expected_device="gpu"
                )

            with self.assertRaises(AssertionError):
                check()
            resolution = {
                "fallback_occurred": False,
                "resolved_execution": {"backend": "fdm", "device": "gpu", "precision": "double", "mode": "strict"},
            }
            prov = {"execution_resolution": resolution, "execution_engine": "cuda_fdm"}
            metadata = out / "metadata.json"
            metadata.write_text(json.dumps({"execution_provenance": prov}))
            with self.assertRaises(AssertionError):
                check()
            prov["fdm_gpu_execution_receipt"] = {
                "accounting_valid": True, "fallback_count": 0, "required_operator_mask": 1 << 21,
                "executed_device_operator_mask": 1 << 21, "executed_host_operator_mask": 0,
                "executed_unknown_operator_mask": 0, "resolved_device_operator_mask": 1 << 21,
                "resolved_host_operator_mask": 0, "resolved_unknown_operator_mask": 0,
                "precision": "double", "resolved": "device_resident", "executed": "cuda_fdm",
            }
            metadata.write_text(json.dumps({"execution_provenance": prov}))
            self.assertEqual(check()[0], "fdm_gpu_cuda")
            for key, invalid in (("fallback_count", 1), ("executed_device_operator_mask", 8),
                                 ("executed_host_operator_mask", 4), ("accounting_valid", False)):
                with self.subTest(key=key):
                    gpu = prov["fdm_gpu_execution_receipt"]
                    good = gpu[key]
                    gpu[key] = invalid
                    metadata.write_text(json.dumps({"execution_provenance": prov}))
                    with self.assertRaises(AssertionError):
                        check()
                    gpu[key] = good
            gpu = prov["fdm_gpu_execution_receipt"]
            for key in ("required_operator_mask", "executed_device_operator_mask", "resolved_device_operator_mask"):
                gpu[key] = 12  # A consistent mask with no mechanical operator is not proof.
            metadata.write_text(json.dumps({"execution_provenance": prov}))
            with self.assertRaises(AssertionError):
                check()
            for key in ("required_operator_mask", "executed_device_operator_mask", "resolved_device_operator_mask"):
                gpu[key] = 1 << 21
            prov["execution_engine"] = "cpu_reference"
            metadata.write_text(json.dumps({"execution_provenance": prov}))
            with self.assertRaises(AssertionError):
                check()

    def test_cli_lane_and_pillar_parsers(self) -> None:
        self.assertEqual(g13.parse_lanes("all"), g13.ALL_FOUR_LANES)
        self.assertEqual(g13.parse_lanes("fem"), (("fem", "cpu"), ("fem", "gpu")))
        self.assertEqual(g13.parse_lanes("fdm_gpu,fem_cpu"), (("fdm", "gpu"), ("fem", "cpu")))
        self.assertEqual(g13.parse_pillars("all"), ("g13_1", "g13_2", "g13_3"))
        self.assertEqual(g13.parse_pillars("g13_2,g13_3"), ("g13_2", "g13_3"))
        with self.assertRaises(ValueError):
            g13.parse_lanes("bogus_lane")
        with self.assertRaises(ValueError):
            g13.parse_pillars("g13_9")

    def test_tet4_box_layered_and_detached_mesh_validity(self) -> None:
        # 1. Single periodic box
        assets, nodes, tets = g13.build_tet4_box_mesh(
            "plate", 1, 1, 6, (20e-9, 20e-9, 100e-9), periodic_axes=(True, True, False)
        )
        mesh = assets["fem_mesh_assets"][0]["mesh"]
        vol = 0.0
        for tet in tets:
            p0, p1, p2, p3 = (nodes[i] for i in tet)
            det = float(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0))))
            self.assertGreater(det, 0.0)
            vol += det / 6.0
        self.assertTrue(math.isclose(vol, 20e-9 * 20e-9 * 100e-9, rel_tol=1e-13))
        for pair in mesh["periodic_node_pairs"]:
            pa = nodes[pair["node_a"]]
            pb = nodes[pair["node_b"]]
            tr = (20e-9, 0.0, 0.0) if pair["pair_id"] == "x_faces" else (0.0, 20e-9, 0.0)
            np.testing.assert_allclose(pb - pa, tr, atol=1e-22)

        # 2. Layered 2-material and 3-material domain meshes
        a2, n2, t2, m2 = g13.build_layered_tet4_domain_mesh(
            mesh_name="bilayer",
            nx=1,
            ny=1,
            lx=20e-9,
            ly=20e-9,
            layer_specs=[("a", 1, 40e-9, 4), ("b", 2, 40e-9, 4)],
            periodic_axes=(True, True, False),
        )
        self.assertEqual(len(t2), 6 * 8)
        self.assertEqual(m2.count(1), 24)
        self.assertEqual(m2.count(2), 24)
        froles = a2["fem_domain_mesh_asset"]["mesh"]["facets"]["roles"]
        self.assertEqual(froles.count("material_interface"), 2)  # 1x1 square split into 2 triangles

        # 3. Detached 2-box mesh has 0 material_interface facets
        adet = g13.build_detached_two_box_tet4_domain_mesh(
            mesh_name="det", geom_a="a", geom_b="b", box_size=(20e-9, 20e-9, 20e-9), gap_z=20e-9
        )
        self.assertEqual(adet["fem_domain_mesh_asset"]["mesh"]["facets"]["roles"].count("material_interface"), 0)


class TestG13Pillar1TaylorHoodOracles(unittest.TestCase):
    def test_elastomer_plate_rayleigh_lamb_modes_and_thin_plate_asymptotics(self) -> None:
        # Exact plate modes at nu = 0.4995, kd = 1.0
        modes = g13.oracle_elastomer_plate_modes(
            thickness_m=100.0e-9, kx_rad_m=1.0e7, mu_pa=g13.MU_ELASTOMER, nu=g13.NU_ELASTOMER
        )
        self.assertLess(0.0, modes["f_A0_hz"])
        self.assertLess(modes["f_A0_hz"], modes["f_SH0_hz"])
        self.assertLess(modes["f_SH0_hz"], modes["f_S0_hz"])
        self.assertLess(modes["f_SH0_hz"], modes["f_SH1_hz"])

        # Thin-plate asymptotic check (kd = 0.05 << 1):
        #   c_A0 -> sqrt(mu / (6 * rho * (1 - nu))) * kd
        #   c_S0 -> sqrt(2 * mu / (rho * (1 - nu)))
        kd_small = 0.05
        d_m = 100.0e-9
        kx_small = kd_small / d_m
        m_small = g13.oracle_elastomer_plate_modes(
            thickness_m=d_m, kx_rad_m=kx_small, mu_pa=g13.MU_ELASTOMER, nu=g13.NU_ELASTOMER
        )
        c_a0_asym = math.sqrt(g13.MU_ELASTOMER / (6.0 * g13.RHO_ELASTOMER * (1.0 - g13.NU_ELASTOMER))) * kd_small
        c_s0_asym = math.sqrt(2.0 * g13.MU_ELASTOMER / (g13.RHO_ELASTOMER * (1.0 - g13.NU_ELASTOMER)))
        self.assertAlmostEqual(m_small["c_A0_m_s"] / c_a0_asym, 1.0, places=2)
        self.assertAlmostEqual(m_small["c_S0_m_s"] / c_s0_asym, 1.0, places=3)

    def test_bilayer_mason_shear_and_lorentzian_peak_refinement(self) -> None:
        props_el = g13.isotropic_from_mu_nu(g13.MU_ELASTOMER, g13.NU_ELASTOMER, g13.RHO_ELASTOMER)
        c_yig = math.sqrt(g13.YIG_C44 / g13.YIG_RHO)
        z_yig = g13.YIG_RHO * c_yig
        roots = g13.oracle_bilayer_clamped_free_shear_modes(
            t_a=40.0e-9,
            c_ta=c_yig,
            z_a=z_yig,
            t_b=80.0e-9,
            c_tb=props_el["c_T"],
            z_b=props_el["Z_T"],
            f_min_hz=0.5e9,
            f_max_hz=10.0e9,
        )
        self.assertGreaterEqual(len(roots), 1)
        f1 = roots[0]
        # Verify exact secular residual < 1e-12
        w = 2.0 * math.pi * f1
        sec = z_yig * math.cos(w * 40e-9 / c_yig) * math.cos(w * 80e-9 / props_el["c_T"]) - (
            props_el["Z_T"] * math.sin(w * 40e-9 / c_yig) * math.sin(w * 80e-9 / props_el["c_T"])
        )
        self.assertLess(abs(sec) / z_yig, 1.0e-12)

        # Synthetic Lorentzian peak refinement accuracy < 1e-9
        f0_true = 3.9123456e9
        gamma = 1.5e6
        fs = np.linspace(f0_true * (1.0 - 6e-4), f0_true * (1.0 + 6e-4), 9)
        resp_sq = 1.0 / ((fs - f0_true) ** 2 + gamma**2)
        f_fit = g13.oracle_lorentzian_peak_frequency(fs, resp_sq)
        self.assertLess(abs(f_fit - f0_true) / f0_true, 1.0e-12)

    def test_kramers_kronig_passivity_sign_and_power_identity(self) -> None:
        # Exact linearized Polder susceptibility under exp(+i*omega*t):
        #   [(w0 + i*a*w), -i*w; +i*w, (w0 + i*a*w)] [m_x; m_y] = gamma0 * Ms * [h_x; h_y]
        w0 = 2.0 * math.pi * 4.0e9
        w = 2.0 * math.pi * 3.95e9
        alpha = 0.01
        ms = g13.YIG_MS
        mat = np.array([[w0 + 1j * alpha * w, -1j * w], [+1j * w, w0 + 1j * alpha * w]], dtype=np.complex128)
        chi_2 = (g13.GAMMA0 * ms) * np.linalg.inv(mat)
        chi_3 = np.zeros((3, 3), dtype=np.complex128)
        chi_3[:2, :2] = chi_2
        v_fm = 20e-9 * 20e-9 * 40e-9
        h_rf = np.array([10.0, 0.0, 0.0], dtype=np.complex128)
        # P_abs = -(omega/2) * Im(mu0 * V * h^H * chi * h)
        p_abs = float(-0.5 * g13.MU0 * w * v_fm * np.imag(np.vdot(h_rf, chi_3 @ h_rf)))
        self.assertGreater(p_abs, 0.0)
        kk = g13.oracle_check_kramers_kronig_passivity(
            chi_3x3=chi_3, h_rf_a_m=h_rf, omega_rad_s=w, v_fm_m3=v_fm, p_abs_w=p_abs
        )
        self.assertGreaterEqual(kk["chi_diss_eig_min"], -1.0e-12 * kk["chi_diss_eig_max"])
        self.assertLess(kk["power_identity_rel_err"], 1.0e-14)
        # Flipped conjugate (active gain) must violate PSD!
        kk_bad = g13.oracle_check_kramers_kronig_passivity(
            chi_3x3=chi_3.conj(), h_rf_a_m=h_rf, omega_rad_s=w, v_fm_m3=v_fm, p_abs_w=p_abs
        )
        self.assertLess(kk_bad["chi_diss_eig_min"], -1.0e-3)


class TestG13Pillar2SchoenbergOracles(unittest.TestCase):
    def test_static_bilayer_jump_and_energy_balance(self) -> None:
        props = g13.isotropic_from_e_nu(g13.ISO_E, g13.ISO_NU, g13.ISO_RHO)
        area = (20.0e-9) ** 2
        sigma0, tau0 = 10.0e6, 5.0e6
        k_n, k_t = 2.0e18, 1.0e18
        ora = g13.oracle_schoenberg_static_bilayer(
            l_a=40e-9,
            l_b=40e-9,
            area_m2=area,
            lam_pa=props["lam"],
            mu_pa=props["mu"],
            k_n=k_n,
            k_t=k_t,
            sigma0_pa=sigma0,
            tau0_pa=tau0,
        )
        # Clapeyron theorem: E_bulk + E_if == 0.5 * W_ext = 0.5 * A * (sigma0 * u_z(L) + tau0 * u_x(L))
        w_half = 0.5 * area * (sigma0 * ora["u_z_top_m"] + tau0 * ora["u_x_top_m"])
        self.assertTrue(math.isclose(ora["e_total_el_j"], w_half, rel_tol=1e-15))
        self.assertTrue(math.isclose(ora["jump_un_m"], sigma0 / k_n, rel_tol=1e-15))
        self.assertTrue(math.isclose(ora["jump_ut_m"], tau0 / k_t, rel_tol=1e-15))

    def test_schoenberg_parity_checks_both_traces_on_the_same_clock(self) -> None:
        clock = np.array([0.0, 1.0e-12, 2.0e-12])
        energy = np.array([0.0, 2.0e-20, 1.0e-20])
        u = np.zeros((3, 2, 3))
        u[2, 0, 2] = 4.0e-12
        trace = (clock, energy, u)
        original = {"lossless": trace, "damped": trace}
        self.assertEqual(max(g13.schoenberg_dynamic_parity(original, original).values()), 0.0)

        for label, bad in (
            ("cropped", (clock[:-1], energy[:-1], u[:-1])),
            ("clock", (clock * 1.0001, energy, u)),
            ("energy", (clock, energy * 0.996, u)),
            ("displacement", (clock, energy, -u)),
            ("nonfinite", (clock, energy, u * np.nan)),
        ):
            with self.subTest(label=label), self.assertRaisesRegex(AssertionError, "damped"):
                g13.schoenberg_dynamic_parity(original, {"lossless": trace, "damped": bad})

    def test_schoenberg_rt_unitarity_absorption_and_thin_layer_convergence(self) -> None:
        props = g13.isotropic_from_e_nu(g13.ISO_E, g13.ISO_NU, g13.ISO_RHO)
        k_t = 2.0e17
        omega = 2.0 * math.pi * 7.5e9

        rt0 = g13.oracle_schoenberg_rt(omega_rad_s=omega, impedance_z=props["Z_T"], k_if=k_t, d_if=0.0)
        self.assertAlmostEqual(rt0["unitarity_sum"], 1.0, places=15)
        self.assertAlmostEqual(abs(rt0["R"] + rt0["T"] - 1.0), 0.0, places=15)

        rt_d = g13.oracle_schoenberg_rt(
            omega_rad_s=omega, impedance_z=props["Z_T"], k_if=k_t, d_if=0.25 * props["Z_T"]
        )
        self.assertLess(rt_d["unitarity_sum"], 1.0)
        self.assertGreater(rt_d["absorption"], 0.05)

        # Asymptotic welded (K -> inf) and decoupled (K -> 0) limits
        rt_weld = g13.oracle_schoenberg_rt(omega_rad_s=omega, impedance_z=props["Z_T"], k_if=1e26)
        self.assertLess(abs(rt_weld["T"] - 1.0), 1e-8)
        self.assertLess(abs(rt_weld["R"]), 1e-8)
        rt_free = g13.oracle_schoenberg_rt(omega_rad_s=omega, impedance_z=props["Z_T"], k_if=1e8)
        self.assertLess(abs(rt_free["R"] - 1.0), 1e-8)

        # Thin-layer O(h) convergence as h -> 0
        errs: list[float] = []
        rho_glue = 1000.0
        for h in (16.0e-9, 8.0e-9, 4.0e-9, 2.0e-9, 1.0e-9):
            c2 = math.sqrt((h * k_t) / rho_glue)
            z2 = rho_glue * c2
            rt_h = g13.oracle_thin_layer_rt(
                omega_rad_s=omega, z1=props["Z_T"], c2=c2, z2=z2, thickness_h=h
            )
            self.assertAlmostEqual(rt_h["unitarity_sum"], 1.0, places=14)
            errs.append(max(abs(rt_h["R"] - rt0["R"]), abs(rt_h["T"] - rt0["T"])))
        for i in range(len(errs) - 1):
            self.assertLess(errs[i + 1], errs[i])
        # Verify asymptotic O(h) halving rate at small h
        ratio = errs[-2] / errs[-1]
        self.assertGreater(ratio, 1.9)
        self.assertLess(ratio, 2.1)

    def test_2bc_scattering_matrix_extractor_recovers_exact_schoenberg_rt(self) -> None:
        props = g13.isotropic_from_e_nu(g13.ISO_E, g13.ISO_NU, g13.ISO_RHO)
        l_a, l_b = 120.0e-9, 120.0e-9
        z_a = np.linspace(5.0e-9, l_a - 5.0e-9, 16)
        z_b = np.linspace(l_a + 5.0e-9, l_a + l_b - 5.0e-9, 16)

        configs = (
            (props["c_T"], props["Z_T"], 2.0e17, 0.0, [4.5e9, 7.5e9, 11.5e9]),
            (props["c_T"], props["Z_T"], 2.0e17, 0.25 * props["Z_T"], [4.5e9, 7.5e9, 11.5e9]),
            (props["c_L"], props["Z_L"], 5.0e17, 0.0, [6.5e9, 10.0e9, 14.0e9]),
            (props["c_L"], props["Z_L"], 5.0e17, 0.25 * props["Z_L"], [6.5e9, 10.0e9, 14.0e9]),
        )
        for c_w, z_w, k_if, d_if, freqs in configs:
            for f_hz in freqs:
                omega = 2.0 * math.pi * f_hz
                u_a1 = _synthetic_1d_schoenberg_slab_field(
                    z_pts=z_a, l_a=l_a, l_b=l_b, omega=omega, c_wave=c_w, z_imp=z_w,
                    k_if=k_if, d_if=d_if, top_bc="free"
                )
                u_a2 = _synthetic_1d_schoenberg_slab_field(
                    z_pts=z_a, l_a=l_a, l_b=l_b, omega=omega, c_wave=c_w, z_imp=z_w,
                    k_if=k_if, d_if=d_if, top_bc="clamped"
                )
                u_b1 = _synthetic_1d_schoenberg_slab_field(
                    z_pts=z_b, l_a=l_a, l_b=l_b, omega=omega, c_wave=c_w, z_imp=z_w,
                    k_if=k_if, d_if=d_if, top_bc="free"
                )
                u_b2 = _synthetic_1d_schoenberg_slab_field(
                    z_pts=z_b, l_a=l_a, l_b=l_b, omega=omega, c_wave=c_w, z_imp=z_w,
                    k_if=k_if, d_if=d_if, top_bc="clamped"
                )
                sc = g13.extract_1d_scattering_matrix_from_two_drives(
                    z_a=z_a, u_a1=u_a1, u_a2=u_a2, z_b=z_b, u_b1=u_b1, u_b2=u_b2,
                    z_if=l_a, k_rad_m=omega / c_w,
                )
                ora = g13.oracle_schoenberg_rt(omega_rad_s=omega, impedance_z=z_w, k_if=k_if, d_if=d_if)
                self.assertLess(abs(sc["R"] - ora["R"]), 1.0e-13)
                self.assertLess(abs(sc["T"] - ora["T"]), 1.0e-13)
                self.assertLess(sc["reciprocity_diff"], 1.0e-13)
                self.assertLess(sc["cond_inc"], 50.0)

    def test_schoenberg_cavity_secular_matches_1d_fem_eigenproblem(self) -> None:
        props = g13.isotropic_from_e_nu(g13.ISO_E, g13.ISO_NU, g13.ISO_RHO)
        l_a, l_b = 120.0e-9, 120.0e-9
        k_t = 2.0e17
        roots = g13.oracle_schoenberg_clamped_free_modes(
            l_a=l_a, l_b=l_b, c_wave=props["c_T"], modulus_pa=props["mu"],
            k_if=k_t, f_min_hz=0.2e9, f_max_hz=15.0e9
        )
        self.assertGreaterEqual(len(roots), 2)

        # Independent 1D split-node P1 FEM assembly on N=80 elements per slab
        n_el = 80
        h = l_a / n_el
        # DOFs: Slab A nodes 1..n_el (node 0 clamped), Slab B nodes n_el+1..2*n_el+1
        n_dofs = 2 * n_el + 1
        k_mat = np.zeros((n_dofs, n_dofs), dtype=np.float64)
        m_mat = np.zeros((n_dofs, n_dofs), dtype=np.float64)
        ke = (props["mu"] / h) * np.array([[1.0, -1.0], [-1.0, 1.0]])
        me = (props["rho"] * h / 6.0) * np.array([[2.0, 1.0], [1.0, 2.0]])
        # Slab A elements (first element connects clamped node 0 -> dof 0)
        k_mat[0, 0] += ke[1, 1]
        m_mat[0, 0] += me[1, 1]
        for e in range(1, n_el):
            idx = slice(e - 1, e + 1)
            k_mat[idx, idx] += ke
            m_mat[idx, idx] += me
        # Slab B elements (dofs n_el .. 2*n_el)
        for e in range(n_el):
            idx = slice(n_el + e, n_el + e + 2)
            k_mat[idx, idx] += ke
            m_mat[idx, idx] += me
        # Schoenberg spring between Slab A top (dof n_el - 1) and Slab B bottom (dof n_el)
        i_a, i_b = n_el - 1, n_el
        k_mat[i_a, i_a] += k_t
        k_mat[i_b, i_b] += k_t
        k_mat[i_a, i_b] -= k_t
        k_mat[i_b, i_a] -= k_t

        # Solve generalized symmetric eigenproblem via Cholesky of M
        chol = np.linalg.cholesky(m_mat)
        chol_inv = np.linalg.inv(chol)
        evals = np.linalg.eigvalsh(chol_inv @ k_mat @ chol_inv.T)
        f_fem = np.sqrt(np.maximum(evals, 0.0)) / (2.0 * math.pi)
        self.assertLess(abs(f_fem[0] - roots[0]) / roots[0], 5.0e-4)
        self.assertLess(abs(f_fem[1] - roots[1]) / roots[1], 5.0e-4)


class TestG13Pillar3GreenLagrangeOracles(unittest.TestCase):
    def test_so3_rigid_rotation_objectivity_and_general_frame_indifference(self) -> None:
        props = g13.isotropic_from_e_nu(g13.NL_E, g13.NL_NU, g13.NL_RHO)
        vol = (40.0e-9) ** 3
        for model in ("saint_venant_kirchhoff", "neo_hookean"):
            for angle in (30.0, 60.0, 90.0):
                c = g13.oracle_so3_rigid_rotation_contrast(
                    theta_deg=angle, lam_pa=props["lam"], mu_pa=props["mu"],
                    volume_m3=vol, constitutive_model=model
                )
                self.assertLess(c["gl_max_abs_E"], 1.0e-15)
                self.assertLess(c["gl_max_abs_S_pa"] / c["small_max_abs_sigma_pa"], 1.0e-14)
                self.assertLess(c["gl_psi_j"], 1.0e-30)
                self.assertAlmostEqual(c["J"], 1.0, places=14)
                expected_eps = 1.0 - math.cos(math.radians(angle))
                self.assertAlmostEqual(c["small_max_abs_eps"], expected_eps, places=14)
                self.assertGreater(c["small_psi_j"], 1.0e-16)
        # Soft rubber (E = 100 kPa) satisfies absolute ||S||_inf < 1e-10 Pa in FP64 as well
        props_soft = g13.isotropic_from_e_nu(1.0e5, 0.30, 1100.0)
        c_soft = g13.oracle_so3_rigid_rotation_contrast(
            theta_deg=60.0, lam_pa=props_soft["lam"], mu_pa=props_soft["mu"],
            volume_m3=vol, constitutive_model="neo_hookean"
        )
        self.assertLess(c_soft["gl_max_abs_S_pa"], 1.0e-10)

        # General non-symmetric 3D F rotated by arbitrary Q in SO(3):
        #   E(QF) == E(F), S(QF) == S(F), Psi(QF) == Psi(F), P(QF) == Q P(F)
        f_gen = np.array([[1.22, 0.14, -0.05], [-0.08, 0.94, 0.11], [0.06, -0.09, 1.15]])
        q_rot = g13.oracle_rotation_matrix_z(math.radians(47.0))
        for model in ("saint_venant_kirchhoff", "neo_hookean"):
            r0 = g13.oracle_green_lagrange_tensors(
                f_gen, lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model=model
            )
            r1 = g13.oracle_green_lagrange_tensors(
                q_rot @ f_gen, lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model=model
            )
            np.testing.assert_allclose(r1["E"], r0["E"], atol=1e-14)
            np.testing.assert_allclose(r1["S"], r0["S"], rtol=1e-13, atol=1e-6)
            np.testing.assert_allclose(r1["P"], q_rot @ r0["P"], rtol=1e-13, atol=1e-6)
            self.assertTrue(math.isclose(r1["psi_density_j_m3"], r0["psi_density_j_m3"], rel_tol=1e-14))

    def test_first_pk_variational_derivative_and_uniaxial_oracles(self) -> None:
        props = g13.isotropic_from_e_nu(g13.NL_E, g13.NL_NU, g13.NL_RHO)
        f_gen = np.array([[1.18, 0.09, -0.04], [-0.05, 0.96, 0.07], [0.03, -0.06, 1.24]])
        h_fd = 1.0e-5  # optimal O(eps_mach^(1/3)) central-FD step (~1e-10 relative accuracy)
        for model in ("saint_venant_kirchhoff", "neo_hookean"):
            base = g13.oracle_green_lagrange_tensors(
                f_gen, lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model=model
            )
            p_fd = np.zeros((3, 3), dtype=np.float64)
            for i in range(3):
                for j in range(3):
                    df = np.zeros((3, 3), dtype=np.float64)
                    df[i, j] = h_fd
                    rp = g13.oracle_green_lagrange_tensors(
                        f_gen + df, lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model=model
                    )
                    rm = g13.oracle_green_lagrange_tensors(
                        f_gen - df, lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model=model
                    )
                    p_fd[i, j] = (rp["psi_density_j_m3"] - rm["psi_density_j_m3"]) / (2.0 * h_fd)
            np.testing.assert_allclose(
                base["P"], p_fd, rtol=1e-9, atol=1e-9 * float(np.linalg.norm(base["P"]))
            )

        # Uniaxial constrained & free-lateral consistency + quadratic Newton convergence
        for lam_s in (1.05, 1.15, 1.30):
            svk_1d = g13.oracle_uniaxial_constrained_svk(lam_s, props["M"])
            nh_1d = g13.oracle_uniaxial_constrained_neohookean(lam_s, props["lam"], props["mu"])
            svk_3d = g13.oracle_uniaxial_free_svk(lam_s, props["E"], g13.NL_NU)
            nh_3d = g13.oracle_uniaxial_free_neohookean(lam_s, props["lam"], props["mu"])
            self.assertLess(abs(nh_3d["P11_pa"]) / props["E"], 1.0e-13)
            self.assertLess(svk_3d["lambda_perp"], 1.0)
            self.assertLess(nh_3d["lambda_perp"], 1.0)

            for model, p_tgt in (("saint_venant_kirchhoff", svk_1d["P33_pa"]), ("neo_hookean", nh_1d["P33_pa"])):
                lam_sol, iters, rel_res = g13.oracle_1d_newton_stretch_solver(
                    p_target_pa=p_tgt,
                    constitutive_model=model,
                    lam_lame_pa=props["lam"],
                    mu_pa=props["mu"],
                )
                self.assertAlmostEqual(lam_sol, lam_s, places=12)
                self.assertLessEqual(iters, 8)
                self.assertLessEqual(rel_res, 1.0e-12)

        # Element inversion J <= 0 raises fail-closed error
        with self.assertRaises(ValueError):
            g13.oracle_green_lagrange_tensors(
                np.diag([1.0, 1.0, -0.2]), lam_pa=props["lam"], mu_pa=props["mu"], constitutive_model="neo_hookean"
            )


class TestG13IrBuildersAndSelfCheck(unittest.TestCase):
    def test_displacement_control_separates_small_loads_and_inversion(self):
        for strain in (1e-6, 0.1, -1.2):
            ir = g13.build_imposed_stretch_ir(engine="fem", device="cpu", strain=strain)
            bc = next(b for b in ir["mechanical_bcs"] if b["kind"] == "prescribed_displacement")
            self.assertEqual(bc["u"][2], strain * 40e-9)
            self.assertEqual(bc["surface"], "inv-cube-id:z+")
            self.assertEqual(1.0 + strain <= 0.0, strain == -1.2)

    def test_subpiconewton_traction_keeps_zero_absolute_cutoff(self):
        for engine, device in g13.ALL_FOUR_LANES:
            with self.subTest(engine=engine, device=device):
                ir = g13.build_zero_atol_probe_ir(engine, device)
                pol = ir["problem_meta"]["runtime_metadata"]["mechanical_policy"]
                self.assertEqual(pol["newton_atol"], 0.0)
                self.assertGreater(pol["newton_rtol"], 0.0)
                self.assertLess(g13.WEAK_TRACTION_PA * g13.WEAK_CUBE_M**2, 1.0e-12)


    def test_all_g13_ir_builders_produce_valid_serialized_ir(self) -> None:
        # G13.1a & G13.1b
        ir_1a = g13.build_g13_1a_elastomer_plate_eigen_ir(device="cpu")
        self.assertEqual(ir_1a["magnets"], [])
        self.assertEqual(ir_1a["study"]["kind"], "eigenmodes")
        self.assertTrue(json.dumps(ir_1a))

        u0_stub = {"u0_tensor_id": "/tmp/stub_u0.json", "u0_sha256": "0" * 64, "elastic_residual_norm": 0.0}
        ir_1b_eig, nodes_1b = g13.build_g13_1b_yig_elastomer_bilayer_spectral_ir(
            device="gpu", stage_kind="eigenmodes", u0_cert=u0_stub
        )
        self.assertEqual(len(ir_1b_eig["magnets"]), 1)
        self.assertEqual(len(ir_1b_eig["elasticity_modules"]), 2)
        self.assertGreater(len(nodes_1b), 0)

        ir_1b_fr, _ = g13.build_g13_1b_yig_elastomer_bilayer_spectral_ir(
            device="cpu", stage_kind="frequency_response", u0_cert=u0_stub, frequencies_hz=[3.8e9, 3.9e9]
        )
        obs = [o.get("observable") for o in ir_1b_fr["study"]["sampling"]["outputs"] if isinstance(o, dict)]
        self.assertIn("susceptibility_tensor", obs)
        self.assertIn("u_complex", obs)

        # G13.2a, G13.2b, G13.2c, G13.2d
        for eng in ("fdm", "fem"):
            ir_2a, _ = g13.build_g13_2a_schoenberg_static_ir(
                engine=eng, device="cpu", sigma0_pa=10e6, tau0_pa=5e6
            )
            self.assertEqual(len(ir_2a["mechanical_interfaces"]), 1)
            self.assertEqual(ir_2a["mechanical_interfaces"][0]["kind"], "schoenberg_linear_slip")

            ir_2b, _ = g13.build_g13_2b_schoenberg_fr_ir(
                engine=eng, device="gpu", frequencies_hz=[7.5e9], polarization="S", top_bc="free",
                k_n=5e17, k_t=2e17, d_t=1e6
            )
            self.assertEqual(ir_2b["mechanical_interfaces"][0]["d_t1_pa_s_per_m"], 1e6)

            ir_2c, _ = g13.build_g13_2c_thin_layer_fr_ir(
                engine=eng, device="cpu", frequencies_hz=[7.5e9], polarization="S", top_bc="clamped",
                thickness_h=8e-9, k_n=5e17, k_t=2e17
            )
            self.assertEqual(len(ir_2c["elasticity_modules"]), 3)

            ir_2d, t_p, t_e = g13.build_g13_2d_schoenberg_dynamics_ir(engine=eng, device="cpu", d_n=1e6)
            self.assertGreater(t_e, t_p)
            self.assertEqual(len(ir_2d["mechanical_interfaces"]), 1)

        # G13.3b, G13.3c, G13.3d
        for eng in ("fdm", "fem"):
            ir_3b, _ = g13.build_g13_3b_uniaxial_stretch_ir(
                engine=eng, device="gpu", constitutive_model="neo_hookean", p_traction_pa=1.0e9
            )
            self.assertEqual(ir_3b["elasticity_modules"][0]["kinematics"], "green_lagrange")
            self.assertEqual(ir_3b["elasticity_modules"][0]["constitutive_model"], "neo_hookean")
            mpol = ir_3b["problem_meta"]["runtime_metadata"]["mechanical_policy"]
            self.assertEqual(mpol["kinematics"], "green_lagrange")
            self.assertEqual(mpol["newton_max_iterations"], 25)
            fields = {item["name"] for item in ir_3b["study"]["sampling"]["outputs"]}
            self.assertTrue({"gl_strain", "pk1_stress", "pk2_stress"} <= fields)

            ir_3c, t_p3, t_e3 = g13.build_g13_3c_lossless_nl_dynamics_ir(engine=eng, device="cpu")
            self.assertGreater(t_e3, t_p3)

            ir_inv = g13.build_g13_3d_inversion_ir(engine=eng, device="cpu")
            self.assertTrue(json.dumps(ir_inv))

        neg_irs = g13.build_g13_3d_negative_gate_irs()
        self.assertEqual(
            set(neg_irs.keys()),
            {
                "fp32_green_lagrange",
                "fp32_schoenberg",
                "green_lagrange_eigenmodes",
                "green_lagrange_frequency_response",
                "anisotropic_neo_hookean",
                "schoenberg_no_contact_fdm",
                "schoenberg_no_contact_fem",
                "green_lagrange_incompressible_mixed_up",
            },
        )
        for key, ir in neg_irs.items():
            self.assertTrue(json.dumps(ir), f"IR {key} not JSON serializable")

    def test_oracles_only_cli_self_check(self) -> None:
        rec = g13.run_oracles_self_check()
        self.assertTrue(rec["passed"])
        self.assertEqual(rec["gate_id"], g13.GATE_ID)


if __name__ == "__main__":
    unittest.main()
