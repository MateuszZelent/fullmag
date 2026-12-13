from __future__ import annotations

from copy import deepcopy

import pytest

from examples.validation._fem_execution_attestation import require_fem_execution


def _gpu_payload():
    return {
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
        "execution": {
            "requested_execution": {"device": "gpu", "precision": "double", "mode": "strict"},
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "executor": "mfem_cuda_fourier_hill_v1",
                "linear_solver": "cusolverDnXgeev",
                "linear_solver_execution": "cuda_with_host_workspace",
                "host_solver_fallback": False,
                "device_ordinal": 0,
                "compute_capability": [8, 9],
                "device_uuid": "0123456789abcdef0123456789abcdef",
                "fallback": None,
            },
            "receipt": {
                "precision": "double",
                "compute_major": 8,
                "compute_minor": 9,
                "device_ordinal": 0,
                "device_uuid": "0123456789abcdef0123456789abcdef",
                "kernel_count": 14,
                "linear_solve_count": 3,
                "h2d_bytes": 4096,
                "d2h_bytes": 1024,
                "peak_workspace_bytes": 8192,
                "fallback_count": 0,
                "preparation_seconds": 0.1,
                "assembly_seconds": 0.2,
                "iteration_seconds": 0.3,
                "linear_solve_seconds": 0.4,
                "total_seconds": 1.0,
            },
        },
    }


def test_cpu_default_remains_a_strict_resolved_device_check():
    require_fem_execution(
        {"resolved_backend": "fem", "resolved_device": "cpu", "resolved_precision": "double"}
    )
    with pytest.raises(ValueError, match="GPU artifact is missing|legacy execution fields contradict"):
        require_fem_execution(
            {"resolved_backend": "fem", "resolved_device": "cpu", "resolved_precision": "double"},
            expected_device="gpu",
        )

def test_gpu_requires_a_matching_per_call_receipt_and_source_lane():
    require_fem_execution(
        _gpu_payload(), expected_device="gpu", expected_executor="mfem_cuda_fourier_hill_v1",
        expected_linear_solver="cusolverDnXgeev",
        expected_linear_solver_execution="cuda_with_host_workspace",
        expected_host_solver_fallback=False,
        minimum_linear_solve_count=2,
    )


def test_cpu_with_nested_execution_still_requires_a_strict_fp64_request():
    payload = {
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_precision": "double",
        "execution": {
            "requested_execution": {"device": "cpu", "precision": "double", "mode": "compatible"},
            "resolved_execution": {"backend": "fem", "device": "cpu", "precision": "double", "fallback": None},
        },
    }

    with pytest.raises(ValueError, match="strict FP64 request"):
        require_fem_execution(payload)


def test_cpu_nested_execution_must_record_no_fallback():
    payload = {
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_precision": "double",
        "execution": {
            "requested_execution": {"device": "cpu", "precision": "double", "mode": "strict"},
            "resolved_execution": {"backend": "fem", "device": "cpu", "precision": "double"},
        },
    }

    with pytest.raises(ValueError, match="omits fallback status"):
        require_fem_execution(payload)

@pytest.mark.parametrize(
    "mutate,match",
    [
        (lambda p: p.update(resolved_device="cpu"), "contradict"),
        (lambda p: p["execution"]["requested_execution"].update(device="cpu"), "strict FP64 request"),
        (lambda p: p["execution"]["requested_execution"].update(mode="compatible"), "strict FP64 request"),
        (lambda p: p["execution"]["resolved_execution"].pop("fallback"), "omits fallback"),
        (lambda p: p["execution"]["resolved_execution"].update(device_ordinal=True), "device ordinal"),
        (lambda p: p["execution"]["resolved_execution"].pop("linear_solver"), "linear solver identity"),
        (lambda p: p["execution"]["resolved_execution"].pop("linear_solver_execution"), "execution path"),
        (lambda p: p["execution"]["resolved_execution"].update(host_solver_fallback=True), "host solver fallback status"),
        (lambda p: p["execution"]["resolved_execution"].update(linear_solver="cusolverDnDgetrf_getrs"), "different linear solver"),
        (lambda p: p["execution"]["resolved_execution"].update(linear_solver_execution="cuda"), "different linear solver execution"),
        (lambda p: p["execution"]["resolved_execution"].update(executor="mfem_cpu_fourier_hill"), "executor"),
        (lambda p: p["execution"]["resolved_execution"].update(fallback="cpu"), "fallback"),
        (lambda p: p["execution"]["receipt"].update(fallback_count=1), "fallback"),
        (lambda p: p["execution"]["receipt"].update(fallback_count=False), "fallback"),
        (lambda p: p["execution"]["receipt"].update(kernel_count=0), "kernel execution"),
        (lambda p: p["execution"]["receipt"].update(linear_solve_count=1), "linear solves"),
        (lambda p: p["execution"]["receipt"].update(device_uuid="fedcba9876543210fedcba9876543210"), "UUID disagrees"),
        (lambda p: p["execution"]["receipt"].update(compute_major=7), "compute capability disagrees"),
    ],
)
def test_gpu_rejects_mislabeled_or_incomplete_execution_receipts(mutate, match):
    payload = deepcopy(_gpu_payload())
    mutate(payload)
    with pytest.raises(ValueError, match=match):
        require_fem_execution(
            payload, expected_device="gpu", expected_executor="mfem_cuda_fourier_hill_v1",
            expected_linear_solver="cusolverDnXgeev",
            expected_linear_solver_execution="cuda_with_host_workspace",
            expected_host_solver_fallback=False,
            minimum_linear_solve_count=2,
        )


@pytest.mark.parametrize("fault", ["no_uuid", "zero_major", "bad_minor", "bad_ordinal"])
def test_gpu_device_identity_must_be_representable_in_the_native_receipt(fault):
    payload = _gpu_payload()
    execution = payload["execution"]
    resolved = execution["resolved_execution"]
    receipt = execution["receipt"]
    if fault == "no_uuid":
        receipt["device_uuid"] = resolved["device_uuid"] = "0" * 32
    elif fault == "zero_major":
        receipt["compute_major"] = resolved["compute_capability"][0] = 0
    elif fault == "bad_minor":
        receipt["compute_minor"] = resolved["compute_capability"][1] = 1 << 32
    else:
        receipt["device_ordinal"] = resolved["device_ordinal"] = 1 << 31
    with pytest.raises(ValueError, match="UUID|capability|ordinal"):
        require_fem_execution(payload, expected_device="gpu")
