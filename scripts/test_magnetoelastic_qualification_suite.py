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
# The documented script entry point starts Python in scripts/, outside the checkout packages.
sys.path[:0] = [str(REPO_ROOT), str(REPO_ROOT / "packages/fullmag-py/src"), str(REPO_ROOT / "scripts")]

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



class G13SpectralEvidenceTests(unittest.TestCase):
    """Bind selected G13 spectra to their requested plan and completed native artifacts."""

    @staticmethod
    def _publish_modes(out: Path, *, immutable: bool = False, kind: str = "eigenmodes") -> str:
        from test_frequency_domain_generation import install_generation
        from scripts.frequency_domain_generation import SCHEMA_V1, SCHEMA_V2

        names = (
            "metadata.json", "frequency_domain/manifest.v1.json",
            "eigen/spectrum.v2.json", "eigen/diagnostics/solver.v1.json",
        )
        payloads = {name: (out / name).read_bytes() for name in names if (out / name).is_file()}
        owner = {"run_id": "run-test", "stage_id": "stage-001", "stage_kind": kind} if immutable else None
        if owner is not None:
            metadata = json.loads(payloads["metadata.json"])
            runtime = metadata["problem_meta"]["runtime_metadata"]
            for key, value in owner.items():
                runtime.setdefault("producer_" + key, value)
            payloads["metadata.json"] = json.dumps(metadata).encode()
        return install_generation(out, SCHEMA_V2 if immutable else SCHEMA_V1, payloads, owner)[0]

    @staticmethod
    def _fixture(root: Path, *, backend: str, device: str, kind: str,
                 frequencies: tuple[float, ...] = (4.5e9, 7.5e9, 11.5e9),
                 top_bc: str = "traction_free", density: float = 2700.0, mesh_scale: float = 1.0,
                 ) -> tuple[Path, dict[str, object], dict[str, object], str]:
        engine_id = {
            ("fdm", "cpu"): "fdm_cpu_native_hpc", ("fdm", "gpu"): "fdm_cuda",
            ("fem", "cpu"): "fem_cpu_native", ("fem", "gpu"): "fem_native_gpu",
        }[(backend, device)]
        if backend == "fem" and kind == "eigenmodes":
            engine_id = "fem_eigen_native_gpu" if device == "gpu" else "fem_eigen_cpu_baseline"
        if backend == "fdm" and kind == "frequency_response":
            model = f"fdm_virieux_harmonic_balance_3d_{'gpu_cudss_c64f' if device == 'gpu' else 'cpu_mkl_pardiso_mtype13'}"
        elif backend == "fdm":
            model = f"fdm_virieux_floquet_1d_{'gpu_cusolver_xgeev' if device == 'gpu' else 'cpu_mkl_zgeev'}"
        elif backend == "fem" and kind == "eigenmodes":
            model = f"coupled_magnon_polaron_{'gpu_cudss_block_ritz' if device == 'gpu' else 'cpu_slepc_gnhep'}"
        else:
            model = f"coupled_magnon_polaron_{'cudss_c64f' if device == 'gpu' else 'mkl_pardiso_mtype13'}"
        resolved = {"backend": backend, "device": device, "precision": "double", "mode": "strict"}
        provenance = {
            "execution_engine": engine_id,
            "precision": "double",
            "resolved_linear_solver": model,
            "uses_cuda_kernels": device == "gpu",
            "device_name": "NVIDIA GeForce RTX 4080 SUPER" if backend == "fem" and device == "gpu" else None,
            "execution_resolution": {
                "authored_request": resolved, "effective_request": resolved,
                "resolved_execution": resolved, "fallback_occurred": False,
            },
        }
        out = root / "run.zarr"
        out.mkdir(parents=True)
        plan: dict[str, object] = {
            "problem_meta": {"runtime_metadata": {"runtime_selection": {
                "backend": backend, "device": device, "execution_precision": "double", "execution_mode": "strict",
            }}},
            "study": {"kind": kind},
            "mechanical_bcs": [{"surface": "slab-b-id:z+", "kind": top_bc}],
            "elasticity_modules": [{"density_kg_m3": density}],
            "geometry_assets": {"fem_domain_mesh_asset": {"mesh": {
                "mesh_name": root.name, "nodes": [[0.0, 0.0, mesh_scale]],
            }}} if backend == "fem" else None,
        }
        if kind == "eigenmodes":
            plan["study"]["count"] = 2
        manifest = {
            "schema_version": "frequency_domain_manifest.v1", "status": "ready",
            "backend_engine_id": engine_id, "solver_model": model,
        }
        if kind == "frequency_response":
            manifest["solve_kind"] = (
                "fdm_coupled_3d_harmonic_balance_response" if backend == "fdm"
                else "coupled_magnon_polaron_driven_response"
            )
        elif backend == "fdm":
            manifest["solve_kind"] = "fdm_coupled_floquet_1d_modal_eigen"
            manifest["artifacts"] = {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
            }
        elif backend == "fem":
            manifest["solve_kind"] = "coupled_magnon_polaron_modal_eigen"
            manifest["artifacts"] = {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "solver_diagnostics_path": "eigen/diagnostics/solver.v1.json",
            }
        if kind == "eigenmodes":
            eigen = out / "eigen"
            eigen.mkdir()
            spectrum: dict[str, object] = {
                "schema_version": "eigen_spectrum.v2", "backend_engine_id": engine_id,
                "mode_count": 2,
                "modes": [
                    {"frequency_hz": 2.0e9, "max_block_residual": 1.0e-12},
                    {"frequency_hz": 3.0e9, "max_block_residual": 2.0e-12},
                ],
            }
            if backend == "fdm":
                spectrum.update(solver_model=model, used_gpu=device == "gpu", coupled_mechanics=True)
            spectrum["coupled_mechanics"] = True
            if backend == "fem":
                manifest.pop("solver_model")
            (eigen / "spectrum.v2.json").write_text(json.dumps(spectrum))
            diag = out / "eigen" / "diagnostics"
            diag.mkdir()
            diagnostics = {
                "status": "ready", "backend_engine_id": engine_id, "coupled_mechanics": True,
            }
            if backend == "fdm":
                diagnostics.update(solver_model=model, used_gpu=device == "gpu")
            if backend == "fem" and device == "gpu":
                diagnostics.update(cudss_npivots_status="measured", cudss_npivots_max=0)
            (diag / "solver.v1.json").write_text(json.dumps(diagnostics))
        else:
            plan["study"]["frequencies_hz"] = {"values_hz": list(frequencies)}
            v1 = {
                "schema_version": "magnetic_response_sweep.v1", "backend_engine_id": engine_id,
                "solver_model": model, "used_gpu": device == "gpu", "coupled_mechanics": True,
                "point_count": len(frequencies),
                "points": [{"frequency_hz": f, "max_block_residual": 1.0e-12,
                            "u_complex": {"zarr_array_path": f"response/field_payloads.zarr/frequency_{i:04d}/u_complex"}}
                           for i, f in enumerate(frequencies)],
            }
            v2 = {**v1, "schema_version": "magnetic_response_sweep.v2", "status": "completed",
                  "complete": True, "interrupted": False}
            response = out / "response"
            response.mkdir()
            for i in range(len(frequencies)):
                array_dir = out / f"response/field_payloads.zarr/frequency_{i:04d}/u_complex"
                array_dir.mkdir(parents=True)
                (array_dir / ".zarray").write_text(json.dumps({
                    "zarr_format": 2, "shape": [1, 1, 1, 3, 2], "chunks": [1, 1, 1, 3, 2],
                    "dtype": "<f8", "compressor": None, "fill_value": 0.0, "order": "C", "filters": None,
                }))
                (array_dir / "0.0.0.0.0").write_bytes(bytes(48))
            (response / "magnetic_response_sweep.v1.json").write_text(json.dumps(v1))
            (response / "magnetic_response_sweep.v2.json").write_text(json.dumps(v2))
            manifest["artifacts"] = {
                "response_sweep_v1_path": "response/magnetic_response_sweep.v1.json",
                "response_sweep_v2_path": "response/magnetic_response_sweep.v2.json",
            }
        import hashlib

        canonical = json.dumps(plan, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
        runtime = {"g13_spectral_input_sha256": hashlib.sha256(canonical.encode()).hexdigest()}
        (out / "metadata.json").write_text(json.dumps({
            "status": "completed", "execution_provenance": provenance,
            "problem_meta": {"runtime_metadata": runtime},
            "execution_plan": {"backend_plan": {
                "mechanical_plan" if backend == "fem" else "elastodynamics": {
                    "boundary_conditions": plan["mechanical_bcs"] if backend == "fem" else [
                        {"object_id": "slab-b-id", "surface": "z+", "bc": plan["mechanical_bcs"][0]}
                    ]
                }
            }},
        }))
        fd = out / "frequency_domain"
        fd.mkdir()
        (fd / "manifest.v1.json").write_text(json.dumps(manifest))
        if kind == "eigenmodes":
            G13SpectralEvidenceTests._publish_modes(out)
        return out, plan, {"status": "completed"}, model

    def test_fdm_gpu_frequency_response_uses_native_spectral_proof_without_generic_dynamic_receipt(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="gpu", kind="frequency_response")
            lane, receipt, sweep = extract_spectral_lane_and_receipt(
                out, summary, problem_ir=plan, expected_engine="fdm", expected_device="gpu",
                spectral_kind="frequency_response",
            )
            self.assertEqual(lane, "fdm_gpu_cuda")
            self.assertEqual(receipt["resolved_linear_solver"], "fdm_virieux_harmonic_balance_3d_gpu_cudss_c64f")
            self.assertEqual([p["frequency_hz"] for p in sweep["points"]], [4.5e9, 7.5e9, 11.5e9])

    def test_spectral_device_flags_are_required_in_both_sweeps_and_fdm_eigen_diagnostics(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        for kind, file in (
            ("frequency_response", "response/magnetic_response_sweep.v1.json"),
            ("frequency_response", "response/magnetic_response_sweep.v2.json"),
            ("eigenmodes", "eigen/diagnostics/solver.v1.json"),
        ):
            with self.subTest(file=file), TemporaryDirectory() as directory:
                out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="gpu", kind=kind)
                doc = json.loads((out / file).read_bytes())
                del doc["used_gpu"]
                (out / file).write_text(json.dumps(doc))
                if kind == "eigenmodes":
                    self._publish_modes(out)
                with self.assertRaisesRegex(ValueError, "used_gpu"):
                    extract_spectral_lane_and_receipt(
                        out, summary, problem_ir=plan, expected_engine="fdm", expected_device="gpu",
                        spectral_kind=kind,
                    )

    def test_eigen_requires_current_solver_diagnostics(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(
                Path(directory), backend="fem", device="cpu", kind="eigenmodes",
            )
            (out / "eigen/diagnostics/solver.v1.json").unlink()
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "Missing current eigen solver.v1"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="cpu",
                    spectral_kind="eigenmodes",
                )

    def test_modal_generation_selects_verified_bytes_and_fails_closed(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fem", device="cpu", kind="eigenmodes")

            def read_modes():
                return extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="cpu",
                    spectral_kind="eigenmodes",
                )

            marker = out / "frequency_domain/generation.v1.json"
            marker.unlink()
            with self.assertRaisesRegex(ValueError, "generation"):
                read_modes()
            old_id = self._publish_modes(out)
            self.assertEqual(read_modes()[1]["generation_id"], old_id)
            wrong = self._publish_modes(out, immutable=True, kind="frequency_response")
            with self.assertRaisesRegex(ValueError, "producer"):
                read_modes()
            original = (out / "metadata.json").read_bytes()
            different = json.loads(original)
            different["problem_meta"]["runtime_metadata"]["producer_run_id"] = "run-unrelated"
            (out / "metadata.json").write_text(json.dumps(different))
            self._publish_modes(out, immutable=True)
            with self.assertRaisesRegex(ValueError, "producer"):
                read_modes()
            (out / "metadata.json").write_bytes(original)
            current = self._publish_modes(out, immutable=True)
            self.assertNotEqual(wrong, current)
            (out / "metadata.json").write_bytes(b"stale")
            self.assertEqual(read_modes()[1]["generation_id"], current)
            member = out / "frequency_domain/generations" / current[7:] / "eigen/spectrum.v2.json"
            member.write_bytes(member.read_bytes().replace(b"2000000000", b"2100000000"))
            with self.assertRaisesRegex(ValueError, "changed"):
                read_modes()
            (out / "frequency_domain/generation.v2.json").write_bytes(b"{}")
            with self.assertRaises(ValueError):
                read_modes()

    def test_g13_scattering_requires_independent_matching_sweeps_on_both_boundaries(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_response_pair

        with TemporaryDirectory() as directory:
            def fixture(name: str, frequency: float = 7.5e9):
                return self._fixture(
                    Path(directory) / name, backend="fem", device="cpu",
                    kind="frequency_response", frequencies=(frequency,),
                    top_bc="traction_free" if name == "free" else "clamped",
                )[:3]

            free = fixture("free")
            clamped = fixture("clamped")

            def pair(other):
                return extract_spectral_response_pair(
                    free, other, expected_engine="fem", expected_device="cpu", frequencies_hz=[7.5e9]
                )

            _, receipts, first, second = pair(clamped)
            self.assertEqual(set(receipts), {"free", "clamped"})
            self.assertEqual((len(first), len(second)), (1, 1))
            with self.assertRaisesRegex(ValueError, "distinct"):
                pair(free)
            with self.assertRaisesRegex(ValueError, "frequency"):
                pair(fixture("shifted", 7.6e9))
            # A second execution can be individually valid and still come from a different model.
            other = self._fixture(
                Path(directory) / "other", backend="fem", device="cpu", kind="frequency_response",
                frequencies=(7.5e9,), top_bc="clamped", density=3900.0,
            )
            with self.assertRaisesRegex(ValueError, "elasticity_modules"):
                pair(other[:3])
            other_mesh = self._fixture(
                Path(directory) / "mesh", backend="fem", device="cpu", kind="frequency_response",
                frequencies=(7.5e9,), top_bc="clamped", mesh_scale=1.1,
            )
            with self.assertRaisesRegex(ValueError, "mesh"):
                pair(other_mesh[:3])
            with self.assertRaisesRegex(ValueError, "boundary"):
                extract_spectral_response_pair(
                    clamped, free, expected_engine="fem", expected_device="cpu", frequencies_hz=[7.5e9],
                )
            with self.assertRaisesRegex(ValueError, "input"):
                extract_spectral_response_pair(
                    (clamped[0], free[1], clamped[2]), (free[0], clamped[1], free[2]),
                    expected_engine="fem", expected_device="cpu", frequencies_hz=[7.5e9],
                )
            meta = clamped[0] / "metadata.json"
            original = meta.read_bytes()
            mismatch = json.loads(original)
            mismatch["execution_plan"]["backend_plan"]["mechanical_plan"]["boundary_conditions"][0]["kind"] = "traction_free"
            meta.write_text(json.dumps(mismatch))
            with self.assertRaisesRegex(ValueError, "boundary"):
                pair(clamped)
            meta.write_bytes(original)
            doc = clamped[0] / "response/magnetic_response_sweep.v2.json"
            doc.write_text(json.dumps({**json.loads(doc.read_bytes()), "interrupted": True}))
            with self.assertRaisesRegex(ValueError, "interrupted"):
                pair(clamped)

    def test_spectral_evidence_is_bound_to_the_actual_input(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        for kind in ("eigenmodes", "frequency_response"):
            with self.subTest(kind=kind), TemporaryDirectory() as directory:
                out, plan, summary, _ = self._fixture(Path(directory), backend="fem", device="cpu", kind=kind)

                def verify():
                    return extract_spectral_lane_and_receipt(
                        out, summary, problem_ir=plan, expected_engine="fem", expected_device="cpu",
                        spectral_kind=kind,
                    )

                verify()
                plan["elasticity_modules"][0]["density_kg_m3"] = 3100.0
                with self.assertRaisesRegex(ValueError, "input"):
                    verify()
                plan["elasticity_modules"][0]["density_kg_m3"] = 2700.0
                evidence = json.loads((out / "metadata.json").read_bytes())
                digest = evidence["problem_meta"]["runtime_metadata"].pop("g13_spectral_input_sha256")
                self.assertEqual(verify()[1]["input_sha256"], digest)
                (out / "metadata.json").write_text(json.dumps(evidence))
                if kind == "eigenmodes":
                    self._publish_modes(out)
                with self.assertRaisesRegex(ValueError, "input"):
                    verify()

    def test_bound_spectral_input_is_stable_and_rejects_stale_digests(self) -> None:
        from examples.validation._mechanical_run_evidence import bind_spectral_input

        original = {"study": {"kind": "eigenmodes"}, "problem_meta": {"runtime_metadata": {}},
                    "geometry_assets": {"nodes": [[0, 0, 0]]}}
        bound = bind_spectral_input(original)
        self.assertEqual(original["problem_meta"]["runtime_metadata"], {})
        self.assertEqual(bound, bind_spectral_input(json.loads(json.dumps(bound, sort_keys=True))))
        bound["geometry_assets"] = {"nodes": [[1, 0, 0]]}
        with self.assertRaisesRegex(ValueError, "input"):
            bind_spectral_input(bound)

    def test_spectral_override_is_limited_to_the_explicit_g13_call_sites(self) -> None:
        source = Path(__file__).parents[1] / "examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py"
        tree = ast.parse(source.read_text(encoding="utf-8"), filename=str(source))
        calls_by_function: dict[str, int] = {}
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Name):
                continue
            if node.func.id not in {"extract_spectral_lane_and_receipt", "extract_spectral_response_pair"}:
                continue
            owner = next(
                (function.name for function in ast.walk(tree)
                 if isinstance(function, (ast.FunctionDef, ast.AsyncFunctionDef))
                 and node in ast.walk(function)),
                None,
            )
            self.assertIn(owner, {"run_g13_1", "run_g13_2"})
            calls_by_function[owner] = calls_by_function.get(owner, 0) + 1
        self.assertEqual(calls_by_function, {"run_g13_1": 4, "run_g13_2": 3})

    def test_spectral_loader_requires_current_canonical_artifacts(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(
                Path(directory), backend="fdm", device="cpu", kind="eigenmodes",
            )
            canonical = out / "eigen/spectrum.v2.json"
            legacy = out / "eigen/spectrum.json"
            canonical.replace(legacy)
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "current eigen spectrum v2"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="eigenmodes",
                )

    def test_generic_gpu_receipt_validation_remains_required_outside_g13_spectral_path(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, _, summary, _ = self._fixture(
                Path(directory), backend="fdm", device="gpu", kind="frequency_response",
            )
            with self.assertRaisesRegex(AssertionError, "GPU execution receipt"):
                extract_lane_and_receipt(out, summary, expected_engine="fdm", expected_device="gpu")

    def test_fem_eigen_and_response_engines_cannot_be_substituted(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        for device, modal, harmonic in (
            ("cpu", "fem_eigen_cpu_baseline", "fem_cpu_native"),
            ("gpu", "fem_eigen_native_gpu", "fem_native_gpu"),
        ):
            for kind, expected, other in (
                ("eigenmodes", modal, harmonic), ("frequency_response", harmonic, modal),
            ):
                with self.subTest(device=device, kind=kind), TemporaryDirectory() as directory:
                    out, plan, summary, _ = self._fixture(Path(directory), backend="fem", device=device, kind=kind)
                    def validate():
                        return extract_spectral_lane_and_receipt(
                            out, summary, problem_ir=plan, expected_engine="fem", expected_device=device,
                            spectral_kind=kind,
                        )
                    lane, receipt, _ = validate()
                    self.assertEqual(lane, harmonic)
                    self.assertEqual(receipt["execution_engine"], expected)
                    # Corrupt all copies consistently. Looking only for disagreement
                    # between metadata and spectrum would accept the wrong engine.
                    for path in out.rglob("*.json"):
                        path.write_text(path.read_text().replace(expected, other))
                    if kind == "eigenmodes":
                        self._publish_modes(out)
                    with self.assertRaisesRegex(ValueError, "engine"):
                        validate()

    def test_fem_eigen_requires_actual_solver_cuda_name_and_no_conflicting_gpu_flags(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, model = self._fixture(
                Path(directory), backend="fem", device="gpu", kind="eigenmodes",
            )
            lane, receipt, spectrum = extract_spectral_lane_and_receipt(
                out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                spectral_kind="eigenmodes", expected_mode_count=2,
            )
            self.assertEqual(lane, "fem_native_gpu")
            self.assertEqual(receipt["resolved_linear_solver"], model)
            self.assertEqual(spectrum["mode_count"], 2)
            metadata = json.loads((out / "metadata.json").read_text())
            metadata["execution_provenance"]["device_name"] = "Tesla V100-SXM2-32GB"
            (out / "metadata.json").write_text(json.dumps(metadata))
            self._publish_modes(out)
            self.assertEqual(extract_spectral_lane_and_receipt(
                out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                spectral_kind="eigenmodes", expected_mode_count=2,
            )[0], "fem_native_gpu")
            metadata["execution_provenance"]["device_name"] = "gpu"
            (out / "metadata.json").write_text(json.dumps(metadata))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "device name"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )
            metadata["execution_provenance"]["device_name"] = "CPU-only execution"
            (out / "metadata.json").write_text(json.dumps(metadata))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "CPU device"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )
            metadata["execution_provenance"]["device_name"] = "NVIDIA GeForce RTX 4080 SUPER"
            (out / "metadata.json").write_text(json.dumps(metadata))
            self._publish_modes(out)
            spectrum_path = out / "eigen" / "spectrum.v2.json"
            spectrum = json.loads(spectrum_path.read_text())
            spectrum["used_gpu"] = False
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "used_gpu"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )
            spectrum["used_gpu"] = True
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            metadata["execution_provenance"]["resolved_linear_solver"] = "coupled_magnon_polaron_gpu_cudss_wrong"
            (out / "metadata.json").write_text(json.dumps(metadata))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "Unexpected spectral solver"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fem", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )

    def test_g13_eigen_spectrum_rejects_missing_residual_and_bad_mode_count(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="gpu", kind="eigenmodes")
            spectrum_path = out / "eigen" / "spectrum.v2.json"
            spectrum = json.loads(spectrum_path.read_text())
            del spectrum["modes"][0]["max_block_residual"]
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "residual"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )
            spectrum["modes"][0]["max_block_residual"] = 1.0e-12
            spectrum["mode_count"] = 1
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "mode_count"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
                )

    def test_g13_eigen_spectrum_binds_sample_modes_and_plan_count(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="cpu", kind="eigenmodes")
            spectrum_path = out / "eigen" / "spectrum.v2.json"
            spectrum = json.loads(spectrum_path.read_text())
            spectrum["samples"] = [{"sample_index": 0, "modes": json.loads(json.dumps(spectrum["modes"]))}]
            spectrum["samples"][0]["modes"][0]["frequency_hz"] = 2.1e9
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "root modes differ"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="eigenmodes",
                )
            spectrum["samples"][0]["modes"] = list(spectrum["modes"])
            spectrum_path.write_text(json.dumps(spectrum))
            self._publish_modes(out)
            plan["study"]["count"] = 3
            with self.assertRaisesRegex(ValueError, "mode_count"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="eigenmodes",
                )

    def test_g13_frequency_response_rejects_incomplete_status_plan_mismatch_and_missing_residual(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="cpu", kind="frequency_response")
            v2_path = out / "response" / "magnetic_response_sweep.v2.json"
            original = json.loads(v2_path.read_text())
            for field, value, message in (("complete", False, "complete"), ("interrupted", True, "interrupted"),
                                          ("status", "failed", "status")):
                damaged = dict(original, **{field: value})
                v2_path.write_text(json.dumps(damaged))
                with self.subTest(field=field), self.assertRaisesRegex(ValueError, message):
                    extract_spectral_lane_and_receipt(
                        out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                        spectral_kind="frequency_response",
                    )
            v2_path.write_text(json.dumps(original))
            damaged_v2 = dict(original, point_count=2)
            v2_path.write_text(json.dumps(damaged_v2))
            with self.assertRaisesRegex(ValueError, "point_count"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="frequency_response",
                )
            v2_path.write_text(json.dumps(original))
            v1_path = out / "response" / "magnetic_response_sweep.v1.json"
            v1 = json.loads(v1_path.read_text())
            v1["points"][1]["frequency_hz"] = 8.0e9
            v1_path.write_text(json.dumps(v1))
            with self.assertRaisesRegex(ValueError, "frequency.*plan|plan.*frequency"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="frequency_response",
                )
            v1["points"][1]["frequency_hz"] = 7.5e9
            v1_path.write_text(json.dumps(v1))
            v2 = json.loads(v2_path.read_text())
            v2["points"][1]["max_block_residual"] = 2.0e-12
            v2_path.write_text(json.dumps(v2))
            with self.assertRaisesRegex(ValueError, "v1/v2 point"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="frequency_response",
                )
            v2["points"][1]["max_block_residual"] = 1.0e-12
            v2_path.write_text(json.dumps(v2))
            del v1["points"][0]["max_block_residual"]
            v1_path.write_text(json.dumps(v1))
            with self.assertRaisesRegex(ValueError, "residual"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="cpu",
                    spectral_kind="frequency_response",
                )

    def test_fdm_gpu_spectral_declaration_without_executed_cuda_provenance_is_rejected(self) -> None:
        from examples.validation._mechanical_run_evidence import extract_spectral_lane_and_receipt

        with TemporaryDirectory() as directory:
            out, plan, summary, _ = self._fixture(Path(directory), backend="fdm", device="gpu", kind="eigenmodes")
            metadata_path = out / "metadata.json"
            metadata = json.loads(metadata_path.read_text())
            metadata["execution_provenance"]["uses_cuda_kernels"] = False
            metadata_path.write_text(json.dumps(metadata))
            self._publish_modes(out)
            with self.assertRaisesRegex(ValueError, "CUDA kernels"):
                extract_spectral_lane_and_receipt(
                    out, summary, problem_ir=plan, expected_engine="fdm", expected_device="gpu",
                    spectral_kind="eigenmodes", expected_mode_count=2,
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

    def test_ultrashort_coupled_step_requires_terminal_scalar_and_frame(self) -> None:
        from examples.validation._mechanical_run_evidence import require_single_coupled_step

        dt = 1.0e-22
        completed = {"status": "completed", "final_step": 1}
        with TemporaryDirectory() as work:
            out = Path(work)
            metadata = {"status": "completed", "accepted_solver_steps": 1}
            (out / "metadata.json").write_text(json.dumps(metadata), encoding="utf-8")
            stage = out / "state.zarr" / "stages" / "stage_0000_run"
            field = stage / "fields" / "m"
            field.mkdir(parents=True)
            (stage / "manifest.json").write_text(
                '{"complete":true,"field_quantities":["m"]}', encoding="utf-8"
            )
            (field / ".zarray").write_text('{"shape":[2,3],"chunks":[1,3],"dtype":"<f8"}', encoding="utf-8")
            np.array([1., 0., 0.], dtype="<f8").tofile(field / "0.0")
            np.array([1., 2e-12, 0.], dtype="<f8").tofile(field / "1.0")
            host = out / "fields" / "m" / "step_000001.json"
            host.parent.mkdir(parents=True)
            host.write_text(json.dumps({
                "step": 1, "time": dt, "observable": "m", "values": [[1., 2e-12, 0.]]
            }), encoding="utf-8")
            # FDM includes the initial row. FEM may publish only the final scalar.
            for initial in ("", "0,0,0\n"):
                for time_s, solver_dt, frame_time in (
                    (dt, dt, dt), (0.0, dt, dt), (dt, 0.0, dt), (dt, dt, 0.0),
                    (dt, dt, 2 * dt), (dt, dt, float("nan")),
                ):
                    (out / "scalars.csv").write_text(
                        f"step,time,solver_dt\n{initial}1,{time_s},{solver_dt}\n", encoding="utf-8"
                    )
                    frames = [
                        {"step": 0, "time_s": 0, "quantity_ids": ["m"]},
                        {"step": 1, "time_s": frame_time, "quantity_ids": ["m"]},
                    ]
                    (out / "frames.json").write_text(json.dumps({"frames": frames}), encoding="utf-8")
                    if (time_s, solver_dt, frame_time) == (dt, dt, dt):
                        require_single_coupled_step(out, completed, dt)
                    else:
                        with self.assertRaises(ValueError):
                            require_single_coupled_step(out, completed, dt)

            frames[-1]["time_s"] = dt
            (out / "frames.json").write_text(json.dumps({"frames": frames}), encoding="utf-8")
            # Native magnetic fields can coexist with JSON mechanical fields. A
            # valid stage copy must not hide an empty standalone native array.
            host.rename(host.with_suffix(".missing"))
            with self.assertRaisesRegex(ValueError, "missing regular field"):
                require_single_coupled_step(out, completed, dt)
            regular = out / "fields" / "m.zarr"
            regular.mkdir(parents=True)
            index = "sample,step,time,solver_dt,chunk_key\n0,0,0,0,0.0.0\n1,1,1e-22,1e-22,1.0.0\n"
            (regular / "samples.csv").write_text(index, encoding="utf-8")
            for n in (0, 1):
                (regular / f"{n}.0.0").write_bytes((field / f"{n}.0").read_bytes())
            spec = {"shape": [0, 3, 1], "chunks": [1, 3, 1], "dtype": "<f8"}
            (regular / ".zarray").write_text(json.dumps(spec), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "native field"):
                require_single_coupled_step(out, completed, dt)
            spec["shape"][0] = 2
            (regular / ".zarray").write_text(json.dumps(spec), encoding="utf-8")
            require_single_coupled_step(out, completed, dt)
            (regular / "samples.csv").write_text(index.replace("1,1,", "1,0,"), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "native field"):
                require_single_coupled_step(out, completed, dt)
            (regular / "samples.csv").write_text(index, encoding="utf-8")
            (regular / "1.0.0").write_bytes((field / "0.0").read_bytes())
            with self.assertRaisesRegex(ValueError, "native field"):
                require_single_coupled_step(out, completed, dt)
            (regular / "1.0.0").write_bytes((field / "1.0").read_bytes())
            # A complete time index alone must not qualify a missing or invalid final field.
            for content in ([], [1., 2.], [1., float("nan"), 0.]):
                np.array(content, dtype="<f8").tofile(field / "1.0")
                with self.assertRaisesRegex(ValueError, "terminal field"):
                    require_single_coupled_step(out, completed, dt)

    def test_ultrashort_coupled_step_rejects_success_at_step_zero_and_row_counts(self) -> None:
        from examples.validation._mechanical_run_evidence import require_single_coupled_step

        with TemporaryDirectory() as work:
            out = Path(work)
            (out / "scalars.csv").write_text("step,time,solver_dt\n0,0,0\n1,1e-22,1e-22\n", encoding="utf-8")
            (out / "frames.json").write_text('{"frames":[{"step":1,"time_s":1e-22}]}', encoding="utf-8")
            for final, accepted in ((0, 1), (True, 1), (1, 0), (1, 2), (1, True)):
                metadata = {"status": "completed", "accepted_solver_steps": accepted}
                (out / "metadata.json").write_text(json.dumps(metadata), encoding="utf-8")
                with self.assertRaises(ValueError):
                    require_single_coupled_step(out, {"status": "completed", "final_step": final}, 1e-22)

    def test_interface_force_check_rejects_a_missing_half_load(self) -> None:
        from examples.validation.magnetoelastic_uniform_loads import build_split_body, check_free_translation

        force = (0., 0., 2.7e16)
        for device in ("cpu", "gpu"):
            ir = build_split_body(device, force)
            self.assertEqual(ir["mechanical_loads"], [dict(kind="body_force", f=list(force))])
            self.assertEqual([m["density_kg_m3"] for m in ir["elasticity_modules"]], [2700., 2700.])
            self.assertEqual(len(ir["mechanical_interfaces"]), 1)
            self.assertEqual(ir["study"]["mechanics"]["mechanical_dt"], 1e-13)
        with TemporaryDirectory() as work:
            out = Path(work)
            (out / "metadata.json").write_text('{"accepted_solver_steps":3}')
            frames = [{"step": i, "time_s": i * 1e-13} for i in range(4)]
            (out / "frames.json").write_text(json.dumps({"frames": frames}))
            directory = out / "fields/u"
            directory.mkdir(parents=True)
            for i in range(4):
                values = np.tile([0., 0., 5e-14 * i**2], (32, 1))
                (directory / f"step_{i}.json").write_text(json.dumps(
                    {"component_count": 3, "values": values.tolist()},
                ))
            summary = {"final_step": 3}
            self.assertLess(check_free_translation(out, summary, force)["max_displacement_error_m"], 1e-25)
            first = directory / "step_1.json"
            snapshot = json.loads(first.read_text())
            for fraction in (0.75, 0.5):
                snapshot["values"][16][2] = fraction * 5e-14
                first.write_text(json.dumps(snapshot))
                with self.assertRaisesRegex(AssertionError, "step 1 translation error"):
                    check_free_translation(out, summary, force)

    def test_tilted_cube_requires_work_in_the_reduced_energy(self) -> None:
        from examples.validation.magnetoelastic_uniform_loads import _cube_response, build_cube

        phi = math.atan2(0.6, 0.8)
        delta = 2e-5
        for sign, target in ((-1, -51.452928), (1, 87.910272)):
            stress = sign * 1.613e6

            def energy(t):
                spin = np.array([math.cos(t), math.sin(t), 0.0])
                return np.array(_cube_response(spin, stress)[:2])

            derivative = (energy(phi + delta) - energy(phi - delta)) / (2 * delta)
            np.testing.assert_allclose(derivative, [18.228672, target], atol=2e-7, rtol=0.0)
            _, _, tau = _cube_response(np.array([0.8, 0.6, 0.0]), stress)
            self.assertAlmostEqual(-4e-7 * math.pi * 140e3 * tau, target, places=8)
            for algorithm in ("nonlinear_cg", "projected_gradient_bb"):
                ir, _, _ = build_cube("fdm", "cpu", sign * 1e-5, loaded_step=algorithm)
                self.assertEqual(ir["study"]["algorithm"], algorithm)
                self.assertEqual(ir["study"]["stop"], dict(torque_tolerance_apm=1e-12, max_steps=1))
                self.assertEqual(ir["magnets"][0]["initial_magnetization"]["preset_params"]["direction"],
                                 [0.96, 0.28, 0.0])
                self.assertAlmostEqual(ir["mechanical_loads"][0]["stress"][0], stress)

    def test_g1_binds_requested_lane_to_completed_device_execution(self) -> None:
        from examples.validation.magnetoelastic_g1_variational_fd import extract_lane_and_receipt

        with TemporaryDirectory() as directory:
            out = Path(directory)
            def extract(engine="cuda_fdm", *, device="gpu", fallback=False, mask=0x200100, precision="double"):
                provenance = {
                    "execution_engine": engine,
                    "execution_resolution": {
                        "resolved_execution": {
                            "backend": "fdm", "device": device, "precision": precision, "mode": "strict",
                        },
                        "fallback_occurred": fallback,
                    },
                    "fdm_gpu_execution_receipt": {
                        "executed": "cuda_fdm", "executed_device_operator_mask": mask, "fallback_count": 0,
                        "required_operator_mask": mask, "resolved_device_operator_mask": mask,
                        "resolved_host_operator_mask": 0, "resolved_unknown_operator_mask": 0,
                        "executed_host_operator_mask": 0, "executed_unknown_operator_mask": 0,
                        "accounting_valid": True, "precision": "double", "resolved": "device_resident",
                    },
                }
                (out / "metadata.json").write_text(json.dumps({"execution_provenance": provenance}))
                return extract_lane_and_receipt(
                    out, {"status": "completed"}, expected_engine="fdm", expected_device="gpu",
                )

            self.assertEqual(extract()[0], "fdm_gpu_cuda")
            for override in ({"engine": "fem_native_gpu"}, {"engine": "cpu_reference"},
                             {"engine": ""}, {"fallback": True}, {"device": "cpu"},
                             {"mask": 0}, {"mask": 1}, {"mask": 256}, {"precision": "single"}):
                with self.subTest(override=override), self.assertRaises(AssertionError):
                    extract(**override)

    def test_g1_validates_the_native_fem_initial_equilibrium_receipt(self) -> None:
        from examples.validation.magnetoelastic_g1_variational_fd import extract_lane_and_receipt

        with TemporaryDirectory() as directory:
            out = Path(directory)

            def extract(*, identity="projected_gradient_bb", expected=None, **updates):
                accounting = {
                    "executed": "cuda_fem_initial_equilibrium", "requested": "strict_device",
                    "precision": "double", "resolved": "device_resident", "execution_class": "device_resident",
                    "integrator": "not_used", "device_ordinal": 0, "required_operator_mask": 25873,
                    "resolved_device_operator_mask": 25873, "executed_device_operator_mask": 24849,
                    "resolved_host_operator_mask": 0, "resolved_unknown_operator_mask": 0,
                    "executed_host_operator_mask": 0, "executed_unknown_operator_mask": 0,
                    "accepted_step_count": 0, "failed_attempt_count": 0,
                    "fallback_count": 0, "accounting_valid": True, **updates,
                }
                provenance = {
                    "execution_engine": "fem_native_gpu",
                    "execution_resolution": {
                        "resolved_execution": {
                            "backend": "fem", "device": "gpu", "precision": "double", "mode": "strict",
                        },
                        "fallback_occurred": False,
                    },
                    "fem_gpu_minimizer_execution_receipt": {
                        "schema_version": "fullmag.fem.gpu.minimizer-execution-receipt.v1",
                        "algorithm": identity, "accounting": accounting,
                    },
                }
                (out / "metadata.json").write_text(json.dumps({"execution_provenance": provenance}))
                return extract_lane_and_receipt(
                    out, {"status": "completed"}, expected_engine="fem", expected_device="gpu",
                    **({"expected_minimizer": expected} if expected else {}),
                )

            self.assertEqual(extract()[0], "fem_native_gpu")
            for override in ({"accepted_step_count": 1}, {"executed_device_operator_mask": 0},
                             {"executed_device_operator_mask": 25873}, {"executed_host_operator_mask": 1},
                             {"required_operator_mask": 1024}, {"accounting_valid": False}, {"fallback_count": 1}):
                with self.subTest(override=override), self.assertRaises(AssertionError):
                    extract(**override)

            # A real one-step NCG evaluation differs from BB only by its minimizer bit.
            ncg = dict(identity="nonlinear_cg", expected="nonlinear_cg", executed="cuda_fem",
                       accepted_step_count=1, required_operator_mask=26897,
                       resolved_device_operator_mask=26897, executed_device_operator_mask=26897)
            self.assertEqual(extract(**ncg)[0], "fem_native_gpu")
            initial = {**ncg, "executed": "cuda_fem_initial_equilibrium",
                       "accepted_step_count": 0, "executed_device_operator_mask": 24849}
            self.assertEqual(extract(**initial)[0], "fem_native_gpu")
            for override in ({"identity": "projected_gradient_bb"}, {"expected": "projected_gradient_bb"},
                             {"expected": None}, {"accepted_step_count": True}, {"executed_device_operator_mask": 24849},
                             {"required_operator_mask": 25873, "resolved_device_operator_mask": 25873,
                              "executed_device_operator_mask": 25873},
                             {"required_operator_mask": 27921, "resolved_device_operator_mask": 27921,
                              "executed_device_operator_mask": 27921}):
                with self.subTest(ncg=override), self.assertRaises(AssertionError):
                    extract(**{**ncg, **override})

    def test_qualified_mode_selectors_reach_the_eigenstage_ir(self) -> None:
        import fullmag as fm
        from examples.validation.test_task14_fdm_floquet_magnon_polaron import _add_hbar_eigen_stage
        from examples.validation.test_task15b_pure_phonon_elastic_only import _add_bulk_fem_eigen_stage

        for backend in ("fdm", "fem"):
            fm.reset()
            study = fm.study("gate-selected-mode-fields")
            study.engine(backend)
            if backend == "fdm":
                study.cell(1e-8, 1e-8, 1e-8)
            solid = study.solid(fm.Box(2e-8, 2e-8, 2e-8), name="solid", object_id="solid")
            solid.elasticity = fm.Elasticity(symmetry="isotropic", rho=5000.0, E=1e11, nu=0.25)
            if backend == "fdm":
                _add_hbar_eigen_stage(study)
                expected = [fm.SaveMode(indices=[1], branches=[0], sample_indices=[1], sample_labels=["KX"]),
                            fm.SaveMode(all_modes=True, sample_labels=["G"])]
            else:
                _add_bulk_fem_eigen_stage(study, 1e7)
                expected = [fm.SaveMode(indices=[0, 1, 2])]
            outputs = study.to_ir(stage_index=0, include_geometry_assets=False)["study"]["sampling"]["outputs"]
            self.assertEqual([o for o in outputs if o["kind"] == "eigen_mode"], [mode.to_ir() for mode in expected])
            self.assertTrue(any(o["kind"] == "eigen_spectrum" for o in outputs))

    def test_g3_uses_the_periodic_series_and_rejects_missing_or_irregular_samples(self) -> None:
        from examples.validation.magnetoelastic_g3_rayleigh_saw_and_thomsen import load_periodic_frames

        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage = root / "state.zarr" / "stages" / "stage_0000"
            table, field = stage / "table", stage / "fields" / "u"
            for group, shape, chunks, meta in (
                (table, [3, 2], [3, 2], {"quantities": ["step", "t"]}),
                (field, [3, 3], [1, 3], {"quantity": "u"}),
            ):
                group.mkdir(parents=True)
                (group / ".zarray").write_text(json.dumps({
                    "shape": shape, "chunks": chunks, "dtype": "<f8", "compressor": None, "order": "C",
                }))
                (group / ".zattrs").write_text(json.dumps(meta))
            h = 2.0e-22
            end = 2.5 * h
            times = np.array([[0, 0.0], [2, h], [4, 2 * h]], dtype="<f8")
            (table / "0.0").write_bytes(times.tobytes())
            regular = np.arange(9, dtype="<f8").reshape(3, 3)
            for i, row in enumerate(regular):
                (field / f"{i}.0").write_bytes(row.tobytes())
            snapshots = root / "fields" / "u"
            snapshots.mkdir(parents=True)
            for i, t in enumerate([0.0, h, 2 * h, end]):
                (snapshots / f"step_{i:06}.json").write_text(json.dumps({
                    "component_count": 3, "time": t, "values": [3*i, 3*i+1, 3*i+2],
                }))
            grid, frames = load_periodic_frames(root, "u", h, end)
            np.testing.assert_array_equal(grid, times[:, 1])
            np.testing.assert_array_equal(np.asarray(frames).reshape(3, 3), regular)
            # If the horizon actually lands on a deadline it must be present.
            with self.assertRaisesRegex(ValueError, "sample"):
                load_periodic_frames(root, "u", h, 3 * h)
            for incorrect in (0.0, 1.5 * h, float("nan")):
                shifted = times.copy()
                shifted[1, 1] = incorrect
                (table / "0.0").write_bytes(shifted.tobytes())
                with self.assertRaisesRegex(ValueError, "sample"):
                    load_periodic_frames(root, "u", h, end)
            (table / "0.0").write_bytes(times.tobytes())
            (field / "2.0").write_bytes(regular[2, :2].tobytes())
            with self.assertRaisesRegex(ValueError, "sample"):
                load_periodic_frames(root, "u", h, end)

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

    @staticmethod
    def _write_g7_shear(out: Path, field: float) -> Path:
        stage = out / "state.zarr" / "stages" / out.stem
        dataset = stage / "fields" / "H_eff"
        dataset.mkdir(parents=True, exist_ok=True)
        host = out / "fields" / "H_eff" / "step_000001.json"
        host.parent.mkdir(parents=True, exist_ok=True)
        host.write_text(json.dumps({
            "step": 1, "time": 1e-22, "observable": "H_eff", "values": [field, 0., 0.]
        }), encoding="utf-8")
        (out / "state.zarr" / ".zgroup").write_text('{"zarr_format":2}')
        (stage / "manifest.json").write_text('{"complete":true,"field_quantities":["H_eff"]}')
        (dataset / ".zarray").write_text('{"shape":[2,3],"chunks":[1,3],"dtype":"<f8"}')
        (dataset / ".zattrs").write_text('{"quantity":"H_eff"}')
        np.array([0., 0., 0.], dtype="<f8").tofile(dataset / "0.0")
        np.array([field, 0., 0.], dtype="<f8").tofile(dataset / "1.0")
        (out / "scalars.csv").write_text("step,time,solver_dt\n0,0,0\n1,1e-22,1e-22\n")
        (out / "frames.json").write_text(json.dumps({"frames": [
            {"step": i, "time_s": i * 1e-22, "quantity_ids": ["H_eff"]} for i in (0, 1)
        ]}))
        return dataset / "1.0"

    def test_g7_matrix_ratio_indexes_both_measured_fields(self) -> None:
        import struct
        from examples.validation import magnetoelastic_g7_melcher_rotational_birefringence as g7

        with TemporaryDirectory() as directory:
            work = Path(directory)
            metrics = {"ratio_mat_meas": 0.5, "ratio_mat_exact": 0.5, "err_mat": 0.0, "shear_summaries": {}}
            resolved = {"backend": "fdm", "device": "cpu", "precision": "double", "mode": "strict"}
            provenance = {"execution_resolution": {"resolved_execution": resolved, "fallback_occurred": False}}
            def write_metadata(axis, engine):
                out = work / f"g7_matel_{axis}.zarr"
                (out / "metadata.json").write_text(json.dumps({
                    "status": "completed", "accepted_solver_steps": 1,
                    "execution_provenance": {"execution_engine": engine, "precision": "double", **provenance},
                }))
                metrics["shear_summaries"][axis] = {"status": "completed", "final_step": 1, "output_dir": str(out)}

            paths = {}
            for axis, field in (("z", 2.0), ("x", 4.0)):
                paths[axis] = self._write_g7_shear(work / f"g7_matel_{axis}.zarr", field)

            write_metadata("z", "cpu_reference")
            write_metadata("x", "fdm_cpu_reference")
            archives = {}
            case = g7._matrix_element_case(work, metrics, archives)
            expected = {key: g7.zarr_tree_sha256(work / f"{key}.zarr") for key in ("g7_matel_z", "g7_matel_x")}
            self.assertEqual(archives, expected)
            self.assertEqual(case["zarr_archive_sha256"], expected["g7_matel_z"])
            self.assertEqual(case["resolved_execution_lane"], "fdm_cpu_reference")
            runs = case["execution_receipt"]["runs"]
            self.assertEqual((runs["numerator"]["archive_key"], runs["numerator"]["execution_engine"]), ("g7_matel_z", "cpu_reference"))
            self.assertEqual((runs["denominator"]["archive_key"], runs["denominator"]["execution_engine"]), ("g7_matel_x", "fdm_cpu_reference"))
            metrics["shear_summaries"]["x"]["final_step"] = 0
            with self.assertRaises(ValueError):
                g7._matrix_element_case(work, metrics, {})
            metrics["shear_summaries"]["x"]["final_step"] = 1
            paths["x"].write_bytes(struct.pack("<3d", 3.0, 0.0, 0.0))
            with self.assertRaisesRegex(ValueError, "JSON field differs"):
                g7._matrix_element_case(work, metrics, {})
            self._write_g7_shear(work / "g7_matel_x.zarr", 3.0)
            with self.assertRaisesRegex(ValueError, "ratio"):
                g7._matrix_element_case(work, metrics, {})
            self._write_g7_shear(work / "g7_matel_x.zarr", -4.0)
            g7._matrix_element_case(work, metrics, archives)
            self.assertNotEqual(archives["g7_matel_x"], expected["g7_matel_x"])
            self.assertEqual(archives["g7_matel_z"], expected["g7_matel_z"])
            write_metadata("x", "fdm_cpu_native_hpc")
            with self.assertRaisesRegex(ValueError, "different CPU realizations"):
                g7._matrix_element_case(work, metrics, {})
            write_metadata("z", "fdm_cpu_native_hpc")
            self.assertEqual(g7._matrix_element_case(work, metrics, {})["resolved_execution_lane"], "fdm_cpu_native_hpc")
            provenance["execution_resolution"]["fallback_occurred"] = True
            write_metadata("x", "fdm_cpu_native_hpc")
            with self.assertRaisesRegex(ValueError, "without fallback"):
                g7._matrix_element_case(work, metrics, {})
            metrics["shear_summaries"]["z"]["output_dir"] = metrics["shear_summaries"]["x"]["output_dir"]
            with self.assertRaisesRegex(ValueError, "missing completed native run"):
                g7._matrix_element_case(work, metrics, {})

    def test_g7_compares_independent_files_and_actual_realizations(self) -> None:
        import hashlib
        import shutil
        from unittest.mock import patch
        from subprocess import CompletedProcess
        from examples.validation import magnetoelastic_g7_melcher_rotational_birefringence as g7

        with TemporaryDirectory() as directory:
            work = Path(directory) / "container" / "user-data" / "g7"
            work.mkdir(parents=True)
            index, cases = {}, []

            def publish(case_id, alias, runs, primary):
                evidence = g7._comparison_evidence(runs, primary, index)
                index[alias] = evidence["zarr_archive_sha256"]
                cases.append({"case_id": case_id, **evidence})

            def direct(key, role, engine, device, mode, spectrum=False):
                out = work / key
                state = out / "state.zarr"
                state.mkdir(parents=True)
                (state / ".zgroup").write_text('{"zarr_format":2}')
                (state / "sample").write_text(key)
                (work / f"{out.stem}.problem.json").write_text(json.dumps({"validation_profile": {"execution_mode": mode}}))
                resolved = dict(backend="fdm", device=device, precision="double", mode=mode)
                model = "fdm_virieux_floquet_1d_" + ("gpu_cusolver_xgeev" if device == "gpu" else "cpu_mkl_zgeev")
                provenance = dict(execution_engine=engine, precision="double", resolved_linear_solver=model if spectrum else None,
                                  execution_resolution=dict(resolved_execution=resolved, fallback_occurred=False))
                if key.startswith("g7_matel_"):
                    self._write_g7_shear(out, 2.0 if role == "z" else 4.0)
                (out / "metadata.json").write_text(json.dumps({
                    "status": "completed", "accepted_solver_steps": 1, "execution_provenance": provenance,
                }))
                summary = dict(status="completed", final_step=1, output_dir=str(out))
                run = g7._direct_evidence(out, summary, device, role, spectral=spectrum)
                if spectrum:
                    path = out / "eigen" / "spectrum.json"
                    path.parent.mkdir()
                    path.write_text(json.dumps(dict(backend_engine_id=engine, solver_model=model, used_gpu=device == "gpu",
                                                    coupled_mechanics=True, mode_count=1, modes=[{"frequency_hz": 15e9}])))
                    self.assertEqual(g7._read_spectrum_modes(out, run), [{"frequency_hz": 15e9}])
                return run

            for device, engine, mode in (("cpu", "fdm_cpu_native_hpc", "strict"), ("gpu", "fdm_cuda", "extended")):
                runs = {axis: direct(f"g7_spec_{axis}_{device}", axis, engine, device, mode, True) for axis in ("k_z", "k_x")}
                archives = {}
                comparison = g7._comparison_evidence(runs, "k_z", archives)
                self.assertEqual(set(archives), {r["archive_key"] for r in runs.values()})
                self.assertEqual(comparison["zarr_archive_sha256"], runs["k_z"]["zarr_archive_sha256"])
                self.assertEqual(comparison["execution_receipt"]["runs"]["k_x"]["used_gpu"], device == "gpu")
                for bad in ({"k_z": runs["k_z"]}, {"k_z": runs["k_z"], "k_x": runs["k_z"]},
                            {"k_z": runs["k_x"], "k_x": runs["k_z"]}):
                    with self.assertRaises(ValueError):
                        g7._comparison_evidence(bad, "k_z", {})
                x = Path(runs["k_x"]["output_dir"]) / "eigen" / "spectrum.json"
                self.assertEqual(runs["k_x"]["files_sha256"]["eigen/spectrum.json"], hashlib.sha256(x.read_bytes()).hexdigest())
                original = x.read_bytes()
                x.write_bytes(original + b" ")
                self.assertEqual(g7.zarr_tree_sha256(x.parents[1]), runs["k_x"]["zarr_archive_sha256"])
                with self.assertRaisesRegex(ValueError, "spectrum.json"):
                    g7._comparison_evidence(runs, "k_z", {})
                x.unlink()
                with self.assertRaisesRegex(ValueError, "spectrum.json"):
                    g7._comparison_evidence(runs, "k_z", {})
                x.write_bytes(original.replace(b'"used_gpu": true', b'"used_gpu": false') if device == "gpu"
                              else original.replace(b'"used_gpu": false', b'"used_gpu": true'))
                with self.assertRaisesRegex(ValueError, "spectral realization"):
                    g7._read_spectrum_modes(x.parents[1], runs["k_x"])
                x.write_bytes(original)
                publish(f"g7_melcher_3d_spectral_gap_ratio_fdm_{device}", f"g7_melcher_3d_{device}", runs, "k_z")

            times = {f"dt_{fs}fs": direct(f"g7_pow_{fs}.zarr", f"dt_{fs}fs", "cpu_reference", "cpu", "strict") for fs in (200, 100, 50)}
            rotations = {role: direct(f"g7_am_{role}.zarr", role, "fdm_cpu_native_hpc", "cpu", "strict") for role in ("rot_on", "rot_off")}
            for role, cmd, case, payload in (
                ("fdm_adjoint", "fdm-cpu-mechanics-probe", "melcher_theorem11_adjoint",
                 {"power_identity_rel_err": 1e-14, "fd_h_mel_rel_err": 1e-12}),
                ("fem_newmark", "fem-cpu-mechanics-probe", "elastodynamics_fdt_pml_drives",
                 {"ok": True, "coupled_rk4_newmark_energy_order_ratio": 4.1}),
            ):
                argv = [g7.CLI_BIN, cmd, "--case", case]
                stdout = "native probe output\n" + json.dumps(payload) + "\n"
                with patch.object(g7.subprocess, "run", return_value=CompletedProcess(argv, 0, stdout.encode(), b"")) as native:
                    measured, record = g7.run_probe(work, cmd, case)
                self.assertEqual(native.call_args.args[0], argv)
                self.assertEqual(measured, payload)
                self.assertEqual(record["command"], argv)
                artifact = Path(record["output_dir"]) / "probe.stdout"
                self.assertEqual(artifact.read_text(), stdout)
                self.assertEqual(record["files_sha256"]["probe.stdout"], hashlib.sha256(artifact.read_bytes()).hexdigest())
                times[role] = record
            power = g7._comparison_evidence(times, "dt_50fs", {})
            self.assertEqual(set(power["execution_receipt"]["runs"]), {"dt_200fs", "dt_100fs", "dt_50fs", "fdm_adjoint", "fem_newmark"})
            self.assertEqual(g7._comparison_evidence(rotations, "rot_on", {})["resolved_execution_lane"], "fdm_cpu_native_hpc")
            with self.assertRaisesRegex(ValueError, "incompatible observed realization"):
                direct("g7_bad_td.zarr", "rot_off", "fdm_cpu_native_hpc", "cpu", "extended")
            cancel = {r: direct(f"g7_cancel_{r}", r, "fdm_cpu_native_hpc", "cpu", "strict", True) for r in ("k_z", "k_x")}
            publish("g7_melcher_exact_cancellation_b2_eq_ku1", "g7_melcher_cancel", cancel, "k_z")
            publish("g7_thm51_semi_discrete_power_identity_o_dt2", "g7_power_o_dt2", times, "dt_50fs")
            publish("g7_linearized_total_angular_momentum_conservation", "g7_angmom_rot_on", rotations, "rot_on")
            shear = {axis: direct(f"g7_matel_{axis}.zarr", axis, "cpu_reference", "cpu", "strict") for axis in ("z", "x")}
            cases.append(g7._matrix_element_case(work, {
                "shear_summaries": shear, "ratio_mat_exact": 0.5, "ratio_mat_meas": 0.5, "err_mat": 0,
            }, index))
            record = {"gate_id": "G7", "cases": cases, "archives_sha256": index}
            manifest = Path(directory) / "g7_record.json"
            original_record = json.dumps(record).encode()
            manifest.write_bytes(original_record)
            copied = Path(directory) / "wsl" / "archived-results"
            shutil.copytree(work, copied)

            (Path(rotations["rot_off"]["output_dir"]) / "state.zarr/sample").unlink()
            with self.assertRaisesRegex(ValueError, "archive"):
                g7._comparison_evidence(rotations, "rot_on", {})
            (Path(times["fem_newmark"]["output_dir"]) / "probe.stdout").unlink()
            with self.assertRaisesRegex(ValueError, "probe.stdout"):
                g7._comparison_evidence(times, "dt_50fs", {})

            shutil.rmtree(work)
            self.assertFalse(work.exists())
            with self.assertRaises((ValueError, FileNotFoundError)):
                g7.verify_g7_evidence(record)
            self.assertEqual(g7.main(["--verify-record", str(manifest), "--evidence-dir", str(copied)]), 0)
            g7.verify_g7_evidence(record, evidence_dir=copied)
            self.assertEqual(manifest.read_bytes(), original_record)
            self.assertEqual(json.dumps(record).encode(), original_record)
            forged = json.loads(original_record)
            entry = forged["cases"][0]["execution_receipt"]["runs"]["k_x"]
            entry["output_dir"] = str(work.parent / "other-run" / Path(entry["output_dir"]).name)
            with self.assertRaisesRegex(ValueError, "run layout"):
                g7.verify_g7_evidence(forged, evidence_dir=copied)
            secondary = copied / Path(cancel["k_x"]["output_dir"]).name / "eigen" / "spectrum.json"
            other_spectrum = copied / "g7_spec_k_x_gpu" / "eigen" / "spectrum.json"
            shutil.copyfile(other_spectrum, secondary)
            with self.assertRaisesRegex(ValueError, "spectrum.json"):
                g7.verify_g7_evidence(record, evidence_dir=copied)

    def test_g8_requires_each_rank_count_and_finite_measurement(self) -> None:
        from examples.validation.magnetoelastic_g8_four_lane_parity import _fdm_mpi_error

        good = dict(case="mpi_column_halo_g2", mpi_ranks=2, rel_u_diff=0.0, rel_v_diff=1e-14,
                    rel_e_el_diff=0.0, rel_e_kin_diff=0.0, rel_e_mel_diff=0.0)
        self.assertEqual(_fdm_mpi_error(good, 2), 1e-14)
        for key in ("rel_u_diff", "rel_v_diff", "rel_e_el_diff", "rel_e_kin_diff", "rel_e_mel_diff"):
            for value in (None, float("nan"), float("inf"), -1.0, True):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    _fdm_mpi_error(dict(good, **{key: value}), 2)
            with self.assertRaises(ValueError):
                _fdm_mpi_error({k: v for k, v in good.items() if k != key}, 2)
        with self.assertRaises(ValueError):
            _fdm_mpi_error(good, 4)

    def test_g8_archive_binds_each_measured_mpi_run_and_signed_field(self) -> None:
        import hashlib
        from unittest.mock import patch
        from examples.validation import magnetoelastic_g8_four_lane_parity as g8

        fdm = "mpi_column_halo_g2"
        mumps = "mpi_mumps_blr_and_inertia_and_hypre_amg"
        part = "parmetis_ncon3_yig_ggg_airbox"
        u = np.array([[0, 0, 0], [1, -3, 5], [-2, 4, 6], [3, 2, -1], [1, -4, 7]], dtype=float) * 1e-9
        xyz = [[0, 0, 0], [6e-6, 3e-6, 4.05e-6], [3e-6, 6e-6, 2e-6], [6e-6, 6e-6, 0], [2e-6, 0, 0]]
        def native(probe, case, *, mpi_np):
            if case == fdm:
                self.assertEqual(probe, "fdm-cpu-hpc-probe")
                return dict(case=fdm, measured_against_serial=True, mpi_ranks=mpi_np, mpi_grid=[mpi_np, 1, 1], global_active_cells=16,
                            sum_owned_cells=16, global_n_dof=52, sum_owned_dofs=52, rel_u_diff=1e-14,
                            rel_v_diff=0., rel_e_el_diff=0., rel_e_kin_diff=0., rel_e_mel_diff=0.)
            self.assertEqual(probe, "fem-cpu-hpc-probe")
            if case == part:
                return dict(case=part, ok=True, mpi_size=mpi_np, ncon=3, rank_fm_elems=[1]*mpi_np,
                            rank_mech_elems=[2]*mpi_np, rank_total_elems=[4]*mpi_np,
                            par_submesh_pyramid5_count=0, par_submesh_air_only_vertex_count=0, facekey_mismatch_count=0)
            self.assertEqual(case, mumps)
            measured = u.copy()
            measured[-1, -1] *= 1 + mpi_np*1e-11
            field = dict(layout="parent_vertex_id_ascending_xyz", unit="m", parent_vertex_ids=[2, 4, 9, 15, 16],
                         xyz_m=np.ravel(xyz).tolist(), values_m=measured.ravel().tolist(),
                         owned_dofs_per_rank=[len(a) for a in np.array_split(u.ravel(), mpi_np)])
            return dict(case=mumps, ok=True, mpi_size=mpi_np, global_ndofs=u.size,
                        mumps_blr_icntl28=2, mumps_blr_icntl29=2, mumps_blr_icntl35=1,
                        mumps_blr_rel_residual=1e-14, mumps_blr_force_balance_rel=2e-14,
                        mumps_blr_u_l2_norm=float(np.linalg.norm(measured)), mumps_blr_probe_u=measured[1:4].ravel().tolist(),
                        mumps_blr_displacement=field)

        with TemporaryDirectory() as directory:
            with patch.object(g8, "run_probe", side_effect=native) as mocked:
                result = g8._run_mpi_parity(Path(directory))
            self.assertEqual(mocked.call_count, 7)
            archive = Path(result["execution_receipt"]["archive"])
            digest = result["zarr_archive_sha256"]
            self.assertEqual(digest, g8.zarr_tree_sha256(archive))
            root = archive / "state.zarr"
            runs = json.loads((root / ".zattrs").read_text())["runs"]
            self.assertEqual([(r["probe"], r["ranks"]) for r in runs],
                             [(case, n) for case in (fdm, mumps) for n in (1, 2, 4)] + [(part, 4)])
            for entry in runs:
                self.assertRegex(entry["native_payload_sha256"], r"^[0-9a-f]{64}$")
            self.assertEqual({r["evidence_kind"] for r in runs}, {"halo_parity_telemetry", "signed_nodal_displacement", "partition_telemetry"})
            arr = root / "fem_displacement_m"
            self.assertEqual(json.loads((arr / ".zarray").read_text())["shape"], [3, len(u), 3])
            chunk = arr / "0.0.0"
            actual = np.fromfile(chunk, dtype="<f8").reshape(3, -1, 3)
            ids = np.fromfile(root / "fem_parent_vertex_id" / "0", dtype="<i8").tolist()
            coords = np.fromfile(root / "fem_parent_xyz_m" / "0.0", dtype="<f8").tolist()
            for entry in runs:
                case, ranks = entry["probe"], entry["ranks"]
                restored = dict(entry["telemetry"])
                if case == mumps:
                    axis = (1, 2, 4).index(ranks)
                    restored["mumps_blr_displacement"] = {
                        **restored["mumps_blr_displacement"], "parent_vertex_ids": ids,
                        "xyz_m": coords, "values_m": actual[axis].ravel().tolist(),
                    }
                cmd = "fdm-cpu-hpc-probe" if case == fdm else "fem-cpu-hpc-probe"
                self.assertEqual(restored, native(cmd, case, mpi_np=ranks))
                raw = json.dumps(restored, sort_keys=True, separators=(",", ":"), allow_nan=False)
                self.assertEqual(hashlib.sha256(raw.encode()).hexdigest(), entry["native_payload_sha256"])
            self.assertGreater(result["measured_value"]["fem_np4_rel_field_l2"], 0)
            with patch.object(g8, "run_probe", side_effect=native):
                self.assertEqual(digest, g8._run_mpi_parity(Path(directory))["zarr_archive_sha256"])
                chunk.write_bytes((-actual).astype("<f8").tobytes())
                self.assertNotEqual(digest, g8.zarr_tree_sha256(archive))
                with self.assertRaisesRegex(ValueError, "archive"):
                    g8._run_mpi_parity(Path(directory))
                chunk.unlink()
                with self.assertRaisesRegex(ValueError, "archive"):
                    g8._run_mpi_parity(Path(directory))

        def corrupted(case, key, expected):
            def probe(cmd, name, *, mpi_np):
                p = native(cmd, name, mpi_np=mpi_np)
                if name != case or mpi_np != 4:
                    return p
                if key == "legacy":
                    p.pop("mumps_blr_displacement")
                elif key == "sign":
                    p["mumps_blr_displacement"]["values_m"][-1] *= -1  # leaves both norm and nine samples intact
                elif key == "permutation":
                    v = p["mumps_blr_displacement"]["values_m"]
                    v[-2], v[-1] = v[-1], v[-2]
                elif key in ("parent_vertex_ids", "xyz_m", "owned_dofs_per_rank", "values_m"):
                    p["mumps_blr_displacement"][key] = expected
                else:
                    p[key] = expected
                return p
            return probe

        for case, key, value in (
            (mumps, "sign", None), (mumps, "permutation", None), (mumps, "legacy", None),
            (mumps, "parent_vertex_ids", [2, 9, 4, 15, 16]), (mumps, "parent_vertex_ids", [2, 4, 9, 15, 17]),
            (mumps, "xyz_m", np.ravel(xyz[::-1]).tolist()), (mumps, "values_m", [float("nan")]*u.size),
            (mumps, "owned_dofs_per_rank", [5, 5, 4, 2]), (mumps, "mumps_blr_u_l2_norm", 1.0),
            (mumps, "mumps_blr_probe_u", [-4.]*9), (mumps, "mumps_blr_rel_residual", -1.0),
            (mumps, "mpi_size", 2), (mumps, "case", fdm), (part, "mpi_size", 1),
            (part, "rank_mech_elems", [2]*3), (fdm, "mpi_grid", [1, 1, 1]),
            (fdm, "measured_against_serial", False), (fdm, "sum_owned_dofs", 0), (fdm, "rel_e_kin_diff", float("inf")),
        ):
            with self.subTest(case=case, key=key), TemporaryDirectory() as directory:
                with patch.object(g8, "run_probe", side_effect=corrupted(case, key, value)):
                    with self.assertRaises(ValueError):
                        g8._run_mpi_parity(Path(directory))
                self.assertEqual(list(Path(directory).iterdir()), [])

    def test_spectral_equilibrium_uses_the_indexed_final_field_and_its_native_residual(self) -> None:
        import hashlib
        from examples.validation._mechanical_equilibrium_snapshot import final_displacement

        with TemporaryDirectory() as directory:
            out = Path(directory)
            field = out / "fields/u"
            field.mkdir(parents=True)
            index = out / "frames.json"
            summary = dict(status="completed", output_dir=str(out), final_step=7, final_elastic_residual_norm=1.1e-15)
            def save(step):
                path = field / f"step_{step:06d}.json"
                data = dict(observable="u", step=step, time=0.0, component_order="xyz", component_count=3,
                            unit="m", scope="mech_submesh", location="node", values=[step*1e-12, 0.0, 0.0])
                path.write_text(json.dumps(data))
                return dict(step=step, time_s=0.0, quantity_ids=["u"], path=str(path.relative_to(out)))
            first = save(0)
            index.write_text(json.dumps(dict(frames=[first])))
            with self.assertRaisesRegex(ValueError, "final step"):
                final_displacement(out, summary, "node")
            last = save(7)
            index.write_text(json.dumps(dict(frames=[first, last])))
            eq, raw = final_displacement(out, summary, "node")
            self.assertEqual(eq["elastic_residual_norm"], summary["final_elastic_residual_norm"])
            self.assertEqual(eq["u0_sha256"], hashlib.sha256(raw).hexdigest())
            self.assertEqual(json.loads(raw)["values"][0], 7e-12)
            index.write_text(json.dumps(dict(frames=[dict(last, quantity_ids=["m", "u"], path="fields")])))
            self.assertEqual(final_displacement(out, summary, "node"), (eq, raw))
            for bad in (dict(summary, final_step=6), dict(summary, final_elastic_residual_norm=float("nan")),
                        dict(summary, final_elastic_residual_norm=1e-4), dict(summary, output_dir=str(field))):
                with self.assertRaises(ValueError):
                    final_displacement(out, bad, "node")
            index.write_text(json.dumps(dict(frames=[last, last])))
            with self.assertRaisesRegex(ValueError, "final step"):
                final_displacement(out, summary, "node")
            last["path"] = first["path"]
            index.write_text(json.dumps(dict(frames=[last])))
            with self.assertRaisesRegex(ValueError, "displacement metadata"):
                final_displacement(out, summary, "node")

    def test_t13_roller_box_static_handoff_against_assembled_tet4(self) -> None:
        from examples.validation._mechanical_equilibrium_snapshot import check_fem_box_handoff

        # Assemble the virtual work of six Tet4s. Only the normal component on each
        # negative face is fixed. Internal nodes/edges use their parent mesh indices.
        from itertools import product
        nodes = (np.array(list(product((0., 1.), repeat=3))) - 0.5) * 20e-9
        tets = ((0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4),
                (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6))
        c11, c12, c44, b1 = 269e9, 107.7e9, 76.4e9, 0.348e6
        stiffness = np.diag([c11-c12]*3 + [c44]*3)
        stiffness[:3, :3] += c12
        magnetic_stress = b1 * np.array([-1/3, -1/3, 2/3, 0, 0, 0])
        K, force = np.zeros((24, 24)), np.zeros(24)
        for tet in tets:
            pos = nodes[list(tet)]
            edges = pos[1:] - pos[0]
            dN = np.linalg.inv(edges).T
            dx, dy, dz = np.vstack((-dN.sum(axis=0), dN)).T
            B = np.zeros((6, 12))  # epsilon_xx, yy, zz, gamma_yz, xz, xy
            B[0, 0::3], B[1, 1::3], B[2, 2::3] = dx, dy, dz
            B[3, 1::3], B[3, 2::3] = dz, dy
            B[4, 0::3], B[4, 2::3] = dz, dx
            B[5, 0::3], B[5, 1::3] = dy, dx
            volume = abs(np.linalg.det(edges)) / 6
            dofs = (3 * np.array(tet)[:, None] + np.arange(3)).ravel()
            K[np.ix_(dofs, dofs)] += volume * B.T @ stiffness @ B
            force[dofs] -= volume * B.T @ magnetic_stress
        free = np.flatnonzero((nodes != nodes.min(axis=0)).ravel())
        u = np.zeros(24)
        u[free] = np.linalg.solve(K[np.ix_(free, free)], force[free])
        u = u.reshape(-1, 3)
        order = [4, 0, 7, 2, 1, 6, 5, 3]
        mesh = dict(mesh_name="box", nodes=nodes.tolist())
        layout = dict(backend="fem", mesh_name="box", fe_order=1, n_nodes=8,
                      topology_fingerprint="sha256:" + "a" * 64)
        m = dict(observable="m", unit="1", step=0, time=0.,
                 values=[[0., 0., 1.] for _ in nodes],
                 layout=dict(layout, field_semantics=dict(active_node_mask=[True]*8)))
        field = dict(observable="u", location="node", scope="mech_submesh", unit="m",
                     component_order="xyz", component_count=3, step=0, time=0.,
                     layout=dict(layout, explicit_node_indices=order, mech_submesh_node_count=8),
                     values=u[order].ravel().tolist())
        slope = b1 / (3 * (c11 - c12))
        check_fem_box_handoff(m, m, field, mesh, free_strain=slope)
        for bad_m, bad_u, message in (
            (dict(m, values=m["values"][:-1] + [[math.sin(1.83e-6), 0., math.cos(1.83e-6)]]),
             field, "magnetization differs from spectral"),
            (m, dict(field, layout=dict(field["layout"], explicit_node_indices=order[::-1])), "displacement"),
            (m, dict(field, layout=dict(field["layout"], explicit_node_indices=[0]*8)), "indices"),
            (dict(m, step=1), field, "step/time"), (dict(m, time=1e-12), field, "step/time"),
            (m, dict(field, layout=dict(field["layout"], topology_fingerprint="other")), "topology"),
        ):
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                check_fem_box_handoff(m, bad_m, bad_u, mesh, free_strain=slope)
        with self.assertRaisesRegex(ValueError, "advance"):
            check_fem_box_handoff(m, m, field, mesh, free_strain=None)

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
    suite.addTests(loader.loadTestsFromTestCase(G13SpectralEvidenceTests))
    if not args.check_matrix_only:
        suite.addTests(loader.loadTestsFromTestCase(QualificationScriptsAndOracleTests))

    runner = unittest.TextTestRunner(verbosity=2 if args.verbose else 1)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
