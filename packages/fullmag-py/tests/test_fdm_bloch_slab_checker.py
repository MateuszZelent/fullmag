"""Reject inconsistent provenance and residuals in FDM Bloch spectra."""

import json
import math
from pathlib import Path
import runpy

import pytest


@pytest.mark.parametrize(
    ("changed_field", "bad_value"),
    [
        (None, None),
        ("frequency_hz", 1.0),
        ("frequency_error_bound_rad_per_s", -1.0),
        ("frequency_error_bound_rad_per_s", float("nan")),
        ("pencil_residual_l2_per_s", 1.0e10),
    ],
)
def test_fdm_bloch_checker_requires_consistent_frequency_and_certificate(
    tmp_path, changed_field, bad_value
):
    repo_root = Path(__file__).resolve().parents[3]
    checker = runpy.run_path(str(repo_root / "examples/validation/check_fdm_bloch_slab_eigen.py"))
    q = math.pi / (8 * 6e-9)
    spectra = []
    for index, k in enumerate([0.0, q, -q]):
        omega = checker["expected_omega"](k)
        mode = {
            "omega_re_rad_s": omega,
            "omega_im_rad_s": 0.0,
            "frequency_hz": omega / math.tau,
            "frequency_error_bound_rad_per_s": 0.0,
            "pencil_residual_l2_per_s": 0.0,
        }
        if index == 0 and changed_field is not None:
            mode[changed_field] = bad_value
        payload = {
            "schema_version": "eigen_spectrum.v2",
            "backend_engine_id": "fdm_cpu_reference",
            "solver_model": "fdm_bloch_slab_hermitian",
            "used_gpu": False,
            "samples": [{"k_rad_per_m": [k, 0.0, 0.0], "modes": [mode]}],
        }
        path = tmp_path / f"spectrum-{index}.json"
        path.write_text(json.dumps(payload), encoding="utf-8")
        spectra.append(path)
    check_spectra = checker["check_fdm_bloch_slab"]
    if changed_field is None:
        assert check_spectra(spectra)["largest_analytic_relative_error"] == 0
    else:
        with pytest.raises(ValueError, match="frequencies|invalid or excessive"):
            check_spectra(spectra)
