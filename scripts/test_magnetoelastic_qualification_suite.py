#!/usr/bin/env python3
"""Canonical qualification suite gate & capability-matrix verifier (Task 16 / PR-8).

Synchronized 1:1 with Chapter 02 §8.4 and Chapter 06 §§2.1-2.7, 3.4, 3.5, 4 of the
magnetoelastic-phonon solver specification, plus External Audit #2 §§7-8 conventions.

Usage:
  python3 -B scripts/test_magnetoelastic_qualification_suite.py --check-matrix-only
  python3 -B scripts/test_magnetoelastic_qualification_suite.py -v
"""
from __future__ import annotations

import argparse
import ast
import json
import math
import re
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

REPO_ROOT = Path(__file__).resolve().parent.parent

G_SCRIPTS: tuple[tuple[str, str], ...] = (
    ("G1", "examples/validation/magnetoelastic_g1_variational_fd.py"),
    ("G2", "examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py"),
    ("G3", "examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py"),
    ("G4", "examples/validation/magnetoelastic_g4_turov_shavrov_gap.py"),
    ("G5", "examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py"),
    ("G6", "examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py"),
    ("G7", "examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py"),
    ("G8", "examples/validation/magnetoelastic_g8_four_lane_parity.py"),
)

CAPABILITY_MATRIX_PATH = REPO_ROOT / "docs/specs/capability-matrix-v0.md"
QUALIFICATION_REPORT_PATH = (
    REPO_ROOT / "docs/reports/2026-11-26-magnetoelastic-phonon-qualification-report.md"
)

CANONICAL_CAPABILITY_IDS: tuple[str, ...] = (
    "magnetoelastic_prescribed_strain",
    "magnetoelastic_quasistatic_single_body",
    "magnetoelastic_quasistatic_multidomain_fm_nm",
    "magnetoelastic_elastodynamics_time_domain",
    "magnetoelastic_thermal_langevin_fdt",
    "magnetoelastic_coupled_modal_eigen",
    "magnetoelastic_coupled_frequency_response",
)

DEFERRED_OR_UNSUPPORTED_TOKENS: tuple[str, ...] = (
    "include_barnett_gyromagnetic",
    "include_shape_rotation",
    "incompressible_taylor_hood",
)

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


def _extract_qualification_section(matrix_text: str) -> str:
    """Extract the magnetoelastic qualification matrix section from capability-matrix-v0.md."""
    marker = "### Multi-domain magnetoelasticity & coupled magnon-phonon"
    idx = matrix_text.find(marker)
    if idx < 0:
        return ""
    return matrix_text[idx:]


class CapabilityMatrixPromotionGateTests(unittest.TestCase):
    """Gate checking capability-matrix-v0.md promotion & report evidence binding."""

    def test_capability_matrix_promotes_qualified_magnetoelastic_rows_honestly(self) -> None:
        self.assertTrue(
            CAPABILITY_MATRIX_PATH.is_file(),
            f"Missing capability matrix: {CAPABILITY_MATRIX_PATH}",
        )
        text = CAPABILITY_MATRIX_PATH.read_text(encoding="utf-8")
        section = _extract_qualification_section(text)
        self.assertTrue(
            section,
            "capability-matrix-v0.md missing magnetoelastic qualification section",
        )
        # Must bind explicitly to the qualification report and all 8 gates G1..G8
        self.assertIn(
            "2026-11-26-magnetoelastic-phonon-qualification-report.md",
            section,
            "capability-matrix-v0.md must reference the G1-G8 qualification report",
        )
        for gate_id, _ in G_SCRIPTS:
            self.assertRegex(
                section,
                rf"\b{gate_id}\b",
                f"capability-matrix-v0.md magnetoelastic section missing gate {gate_id}",
            )

        # Every canonical capability id must appear in a table row promoted to `validated`
        for cap_id in CANONICAL_CAPABILITY_IDS:
            rows = [
                line
                for line in section.splitlines()
                if line.strip().startswith("|") and cap_id in line
            ]
            self.assertTrue(
                rows,
                f"capability-matrix-v0.md missing qualification row for `{cap_id}`",
            )
            self.assertTrue(
                any("`validated`" in row for row in rows),
                f"capability-matrix-v0.md row for `{cap_id}` is not promoted to `validated`: {rows}",
            )

        # Also verify pure-phonon elastic_only bonus capability row is promoted to validated
        elastic_rows = [
            line
            for line in section.splitlines()
            if line.strip().startswith("|") and "elastic_only" in line
        ]
        self.assertTrue(
            elastic_rows and any("`validated`" in row for row in elastic_rows),
            "capability-matrix-v0.md missing `validated` row for `elastic_only` pure-phonon mode",
        )

        # Verify consciously deferred / unsupported items are NEVER falsely promoted to validated
        for deferred_tok in DEFERRED_OR_UNSUPPORTED_TOKENS:
            rows = [
                line
                for line in section.splitlines()
                if line.strip().startswith("|") and deferred_tok in line
            ]
            self.assertTrue(
                rows,
                f"capability-matrix-v0.md must retain explicit deferred/unsupported row for `{deferred_tok}`",
            )
            for row in rows:
                self.assertNotIn(
                    "`validated`",
                    row,
                    f"Deferred/unsupported item `{deferred_tok}` must NEVER be marked `validated`: {row}",
                )
                self.assertTrue(
                    any(
                        tok in row.lower()
                        for tok in ("deferred", "unsupported", "fail-closed", "planned")
                    ),
                    f"Row for `{deferred_tok}` must explicitly declare deferred/unsupported status: {row}",
                )

        # Top-level summary row for Magnetoelastic must no longer be stale 'planned | planned'
        summary_rows = [
            line
            for line in text.splitlines()
            if line.strip().startswith("| `Magnetoelastic` |")
        ]
        self.assertTrue(summary_rows, "Missing top-level `Magnetoelastic` summary row")
        self.assertIn(
            "validated",
            summary_rows[0].lower(),
            f"Top-level `Magnetoelastic` row was not updated to reflect G1-G8 validation: {summary_rows[0]}",
        )
        # Hybrid column in top-level Magnetoelastic row must remain planned/unsupported
        cols = [c.strip() for c in summary_rows[0].strip().strip("|").split("|")]
        self.assertGreaterEqual(len(cols), 5)
        self.assertIn(
            "planned",
            cols[3].lower(),
            f"Hybrid column in `Magnetoelastic` row must remain honestly planned: {cols}",
        )

    def test_qualification_report_exists_with_hashes_receipts_and_conventions(self) -> None:
        self.assertTrue(
            QUALIFICATION_REPORT_PATH.is_file(),
            f"Missing qualification report: {QUALIFICATION_REPORT_PATH}",
        )
        report = QUALIFICATION_REPORT_PATH.read_text(encoding="utf-8")

        # Must cover all 8 gates G1..G8, 4-rank MPI G8, and Task 15b elastic_only
        for token in (
            "G1",
            "G2",
            "G3",
            "G4",
            "G5",
            "G6",
            "G7",
            "G8",
            "docker-dev-mpi-script",
            "elastic_only",
            "Bulk",
            "Lamb",
            "Rayleigh",
            "Love",
            "Sezawa",
        ):
            self.assertIn(token, report, f"Qualification report missing required topic `{token}`")

        # Must record at least 8 distinct real 64-hex SHA-256 archive hashes
        sha_matches = sorted(set(re.findall(r"`([0-9a-f]{64})`", report)))
        self.assertGreaterEqual(
            len(sha_matches),
            8,
            f"Qualification report must record >= 8 distinct 64-hex SHA-256 .zarr archive hashes, found {len(sha_matches)}",
        )
        # Guard against fake placeholder hashes (all-zero, repeated nibble, etc.)
        for digest in sha_matches:
            self.assertGreater(
                len(set(digest)),
                6,
                f"Suspicious placeholder SHA-256 digest detected in report: {digest}",
            )

        # Must record canonical execution lanes & receipt telemetry
        for lane_tok in (
            "fdm_cpu_reference",
            "fdm_cpu_native_hpc",
            "fdm_gpu_cuda",
            "fem_cpu_native",
            "fem_native_gpu",
            "resolved_execution_lane",
            "execution_receipt",
        ):
            self.assertIn(
                lane_tok,
                report,
                f"Qualification report missing lane/receipt token `{lane_tok}`",
            )

        # Must record key numerical oracles from Chapter 02 §8.4
        for oracle_tok in (
            "-4.48228",
            "0.443746",
            "-2.971754",
            "3410.84",
            "3389.88",
            "36.040",
            "17.704",
            "8.535",
            "1.268",
            "0.623",
            "79.6312",
            "112.6155",
            "5.000",
            "0.8805",
            "1.1195",
            "0.9857",
            "Mason",
            "k_B T",
        ):
            self.assertIn(
                oracle_tok,
                report,
                f"Qualification report missing binding numerical oracle `{oracle_tok}`",
            )

        # External Audit #2 §§7-8: Explicit Conventions & v1/v2 Physics Scope Table
        for conv_tok in (
            "HWHM",
            "FWHM",
            "g/(2",
            "2g",
            "R^2",
            "include_shape_rotation",
            "include_barnett_gyromagnetic",
            "Schoenberg",
            "piezoelectric",
        ):
            self.assertIn(
                conv_tok,
                report,
                f"Qualification report missing Audit #2 §§7-8 convention/scope item `{conv_tok}`",
            )


class QualificationScriptsAndOracleTests(unittest.TestCase):
    """Verify all 8 benchmark scripts G1-G8 and analytical reference oracles."""

    def test_all_eight_benchmark_scripts_exist_parse_and_declare_schema(self) -> None:
        for gate_id, rel_path in G_SCRIPTS:
            script_path = REPO_ROOT / rel_path
            self.assertTrue(script_path.is_file(), f"Missing {gate_id} script: {rel_path}")
            source = script_path.read_text(encoding="utf-8")
            # Must parse cleanly as Python 3
            try:
                ast.parse(source, filename=str(script_path))
            except SyntaxError as exc:
                self.fail(f"{rel_path} has SyntaxError: {exc}")

            # Must declare gate_id, real fullmag imports, fullmag-bin execution, and structured JSON schema keys
            self.assertIn(f'"{gate_id}"', source, f"{rel_path} missing gate identifier {gate_id}")
            self.assertIn("import fullmag as fm", source, f"{rel_path} must use real `import fullmag as fm`")
            self.assertIn("fullmag-bin", source, f"{rel_path} must execute real `fullmag-bin`")
            for key in REQUIRED_RECORD_KEYS:
                self.assertIn(
                    f'"{key}"',
                    source,
                    f"{rel_path} missing structured JSON record field `{key}` (Chapter 06 §4)",
                )

    def test_g5_probe_archive_contains_the_measured_values(self) -> None:
        from examples.validation.magnetoelastic_g5_yig_magnon_polaron_anticrossing import (
            write_measurement_archive, zarr_tree_sha256,
        )

        with TemporaryDirectory() as directory:
            out = Path(directory)
            sha = write_measurement_archive(out, {"lane": "test"}, {"gap_MHz": 79.6, "residual": 0.02})
            self.assertRegex(sha, r"^[0-9a-f]{64}$")
            self.assertEqual(sha, zarr_tree_sha256(out))
            arr = out / "state.zarr" / "measurements"
            self.assertEqual(json.loads((arr / ".zattrs").read_text())["quantities"], ["gap_MHz", "residual"])
            np.testing.assert_array_equal(np.fromfile(arr / "0", dtype="<f8"), [79.6, 0.02])
            self.assertNotEqual(sha, write_measurement_archive(out, {"lane": "test"}, {"gap_MHz": 80.0}))
            with self.assertRaises(ValueError):
                write_measurement_archive(out, {}, {"gap_MHz": float("nan")})

    def test_g8_requires_each_rank_count_and_finite_measurement(self) -> None:
        from examples.validation.magnetoelastic_g8_four_lane_parity import _fdm_mpi_error

        good = dict(case="mpi_column_halo_g2", mpi_ranks=2, rel_u_diff=0.0, rel_v_diff=1e-14,
                    rel_e_el_diff=0.0, rel_e_mel_diff=0.0)
        self.assertEqual(_fdm_mpi_error(good, 2), 1e-14)
        for key in ("rel_u_diff", "rel_v_diff", "rel_e_el_diff", "rel_e_mel_diff"):
            for value in (None, float("nan"), float("inf"), -1.0, True):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    _fdm_mpi_error(dict(good, **{key: value}), 2)
            with self.assertRaises(ValueError):
                _fdm_mpi_error({k: v for k, v in good.items() if k != key}, 2)
        with self.assertRaises(ValueError):
            _fdm_mpi_error(good, 4)

    def test_g8_supports_mpi_batch_import_hook(self) -> None:
        g8_source = (REPO_ROOT / G_SCRIPTS[7][1]).read_text(encoding="utf-8")
        self.assertIn(
            'if __name__ != "__main__":',
            g8_source,
            "G8 script must provide `if __name__ != '__main__':` hook for `just docker-dev-mpi-script 4`",
        )
        self.assertIn("DEFAULT_UNTIL", g8_source)

    def test_analytical_oracles_g2_to_g7_exact_fp64_consistency(self) -> None:
        # G2: Flauger 1D Ni/Al bilayer
        c11_ni, c12_ni, lam100_ni = 254.0e9, 155.0e9, -46.0e-6
        b1_ni = -1.5 * lam100_ni * (c11_ni - c12_ni)
        self.assertAlmostEqual(b1_ni / 1.0e6, 6.831, places=6)
        eig = lam100_ni * np.array([0.25, 0.25, -0.5])
        eps_xx = eig[0] + (c12_ni / c11_ni) * (eig[1] + eig[2])
        c_ni = np.array(
            [[c11_ni, c12_ni, c12_ni], [c12_ni, c11_ni, c12_ni], [c12_ni, c12_ni, c11_ni]]
        )
        sig_mpa = c_ni @ (np.array([eps_xx, 0.0, 0.0]) - eig) / 1.0e6
        np.testing.assert_allclose(eps_xx, -4.4822834646e-6, rtol=1.0e-8)
        np.testing.assert_allclose(sig_mpa, [0.0, 0.443746063, -2.971753937], atol=1.0e-8)

        # G3: Isotropic SiO2 Rayleigh wave speed
        e_sio2, nu_sio2, rho_sio2 = 73.0e9, 0.17, 2200.0
        lam_s = e_sio2 * nu_sio2 / ((1.0 + nu_sio2) * (1.0 - 2.0 * nu_sio2))
        mu_s = e_sio2 / (2.0 * (1.0 + nu_sio2))
        c_l = math.sqrt((lam_s + 2.0 * mu_s) / rho_sio2)
        c_t = math.sqrt(mu_s / rho_sio2)
        r = (c_t / c_l) ** 2
        roots = np.roots([1.0, -8.0, 8.0 * (3.0 - 2.0 * r), -16.0 * (1.0 - r)])
        xi = min(x.real for x in roots if abs(x.imag) < 1e-12 and 0.0 < x.real < 1.0)
        v_r_sio2 = c_t * math.sqrt(xi)
        np.testing.assert_allclose(v_r_sio2, 3410.840442, rtol=1.0e-6)

        # G4 & G5: YIG Turov-Shavrov & magnon-polaron anticrossing
        b1, b2 = 0.348e6, 0.696e6
        c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
        ms, rho, gamma0 = 140.0e3, 5170.0, 2.211e5
        mu0 = 4.0 * math.pi * 1.0e-7
        h_sf_001 = b2**2 / (mu0 * ms * c44)
        h_sf_111 = (4.0 * b1**2 / (c11 - c12) + b2**2 / c44) / (3.0 * mu0 * ms)
        h_cl_001 = 2.0 * b1**2 / (mu0 * ms * (c11 - c12))
        h_cl_111 = b2**2 / (mu0 * ms * c44)
        df_ts_001_mhz = (gamma0 / (2.0 * math.pi)) * h_sf_001 / 1.0e6
        df_ts_111_mhz = (gamma0 / (2.0 * math.pi)) * h_sf_111 / 1.0e6
        np.testing.assert_allclose([h_sf_001, h_sf_111], [36.0402024, 17.7035670], rtol=1.0e-6)
        np.testing.assert_allclose([h_cl_001, h_cl_111], [8.5352494, 36.0402024], rtol=1.0e-6)
        np.testing.assert_allclose([df_ts_001_mhz, df_ts_111_mhz], [1.26822437, 0.62297362], rtol=1.0e-6)

        omega_star = 2.0 * math.pi * 5.0e9
        df_1ta_mhz = abs(b2) * math.sqrt(gamma0 * omega_star / (mu0 * ms * c44)) / (2.0 * math.pi * 1.0e6)
        df_3d_mhz = math.sqrt(2.0) * df_1ta_mhz
        np.testing.assert_allclose([df_1ta_mhz, df_3d_mhz], [79.6311614, 112.6154684], rtol=1.0e-6)

        # G6: YIG / GGG passive interface impedances and Fresnel transmission coefficients
        z_yig = math.sqrt(5170.0 * 76.4e9)
        z_ggg = math.sqrt(7080.0 * 90.2e9)
        t_uv = 2.0 * z_yig / (z_yig + z_ggg)
        t_sig = 2.0 * z_ggg / (z_yig + z_ggg)
        t_p = 4.0 * z_yig * z_ggg / (z_yig + z_ggg) ** 2
        r_p = ((z_ggg - z_yig) / (z_yig + z_ggg)) ** 2
        np.testing.assert_allclose(z_yig / 1.0e6, 19.874305, rtol=1.0e-5)
        np.testing.assert_allclose(z_ggg / 1.0e6, 25.270853, rtol=1.0e-5)
        np.testing.assert_allclose([t_uv, t_sig, t_p], [0.880464, 1.119536, 0.985712], rtol=1.0e-5)
        self.assertAlmostEqual(r_p + t_p, 1.0, places=15)

        # G7: Melcher rotational birefringence ratio with Ku1 != 0
        ku1 = 0.25e6
        ratio_elem = abs(b2 - ku1) / abs(b2 + ku1)
        ratio_3d = math.sqrt(2.0) * ratio_elem
        self.assertAlmostEqual(ratio_elem, 0.446 / 0.946, places=12)
        self.assertAlmostEqual(ratio_3d, math.sqrt(2.0) * 0.446 / 0.946, places=12)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="FullMag magnetoelastic G1-G8 qualification suite gate")
    parser.add_argument(
        "--check-matrix-only",
        action="store_true",
        help="Run only the capability-matrix-v0.md and qualification-report promotion gate",
    )
    parser.add_argument("-v", "--verbose", action="store_true", help="Verbose unittest output")
    args, remaining = parser.parse_known_args(argv)

    loader = unittest.TestLoader()
    suite = unittest.TestSuite()
    suite.addTests(loader.loadTestsFromTestCase(CapabilityMatrixPromotionGateTests))
    if not args.check_matrix_only:
        suite.addTests(loader.loadTestsFromTestCase(QualificationScriptsAndOracleTests))

    runner = unittest.TextTestRunner(verbosity=2 if args.verbose else 1)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
