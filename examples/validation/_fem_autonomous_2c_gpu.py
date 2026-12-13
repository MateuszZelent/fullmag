"""Strict GPU provenance checks for the finite autonomous 2C examples."""

from __future__ import annotations

import math
from typing import Any

if __package__:
    from ._fem_execution_attestation import require_fem_execution
else:
    from _fem_execution_attestation import require_fem_execution


GPU_ORBIT_EXECUTOR = "mfem_cuda_autonomous_orbit_hbm_v1"
GPU_HILL_EXECUTOR = "mfem_cuda_dc_fourier_hill_v1"
GPU_POISSON_SOLVER = "cusolverDnDgetrf_getrs"


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def require_2c_floquet_engine(
    manifest: dict[str, Any], *, expected_device: str = "cpu"
) -> None:
    """Keep the legacy CPU default and pin the explicit GPU DC Hill engine."""
    _require(expected_device in {"cpu", "gpu"}, "expected 2C device must be cpu or gpu")
    expected_engine = (
        GPU_HILL_EXECUTOR if expected_device == "gpu" else "fem_cpu_llgs_fourier_hill"
    )
    _require(manifest.get("engine") == expected_engine, "unexpected 2C Hill engine")
    _require(
        manifest.get("resolved_backend") == "fem"
        and manifest.get("resolved_device") == expected_device
        and manifest.get("resolved_precision") == "double",
        "2C Hill manifest resolved to a different FEM device or precision",
    )
    if expected_device == "gpu":
        _require(
            manifest.get("requested_device") == "gpu",
            "2C Hill manifest lost the requested GPU device",
        )


def _check_gpu_poisson_execution(
    payload: dict[str, Any],
    *,
    demag: bool,
    expected_rhs_count: int | None = None,
    minimum_non_poisson_solves: int = 0,
) -> None:
    execution = payload.get("execution")
    _require(isinstance(execution, dict), "2C GPU result is missing execution provenance")
    requested = execution.get("requested_execution")
    resolved = execution.get("resolved_execution")
    receipt = execution.get("receipt")
    _require(
        isinstance(requested, dict) and isinstance(resolved, dict) and isinstance(receipt, dict),
        "2C GPU result has incomplete requested/resolved execution or receipt",
    )
    _require(
        type(receipt.get("abi_version")) is int
        and receipt.get("abi_version") == 1
        and type(receipt.get("struct_size")) is int
        and receipt.get("struct_size") == 128,
        "2C GPU receipt has an unsupported native ABI",
    )

    rhs_count = resolved.get("poisson_rhs_count")
    maximum = resolved.get("poisson_max_relative_residual")
    tolerance = resolved.get("poisson_residual_tolerance")
    linear_solves = receipt.get("linear_solve_count")
    _require(type(rhs_count) is int and rhs_count >= 0, "invalid GPU Poisson RHS count")
    _require(
        type(linear_solves) is int and linear_solves >= minimum_non_poisson_solves,
        "GPU receipt has too few linear solves",
    )

    if demag:
        if (
            requested.get("demag_solver") != "CG"
            or requested.get("demag_preconditioner") != "AMG"
            or requested.get("demag_relative_tolerance") != 1.0e-12
            or requested.get("demag_has_absolute_tolerance") is not False
            or requested.get("demag_absolute_tolerance") is not None
            or requested.get("demag_max_iterations") != 1000
        ):
            raise ValueError("GPU Poisson request differs from the authored CG/AMG policy")
        _require(
            resolved.get("poisson_solver") == GPU_POISSON_SOLVER
            and resolved.get("poisson_solver_execution") == "cuda"
            and resolved.get("poisson_solver_kind") == "dense_direct"
            and resolved.get("poisson_requested_policy_honored") is False,
            "GPU Poisson solver is not the resolved dense Dgetrf/getrs path",
        )
        _require(rhs_count > 0, "demag GPU result has no certified Poisson right-hand sides")
        if expected_rhs_count is not None:
            _require(
                rhs_count == expected_rhs_count,
                "GPU Poisson RHS count differs from the expected field evaluations",
            )
        _require(
            type(tolerance) in (int, float)
            and math.isfinite(float(tolerance))
            and float(tolerance) == 1.0e-8,
            "GPU Poisson residual tolerance differs from 1e-8",
        )
        _require(
            type(maximum) in (int, float)
            and math.isfinite(float(maximum))
            and 0.0 <= float(maximum) <= float(tolerance),
            "GPU Poisson maximum relative residual is missing or out of tolerance",
        )
        _require(
            linear_solves >= rhs_count + minimum_non_poisson_solves,
            "GPU linear solve count does not cover the certified Poisson RHS count",
        )
    else:
        _require(
            resolved.get("poisson_solver") is None
            and resolved.get("poisson_solver_execution") == "none"
            and resolved.get("poisson_solver_kind") == "none"
            and resolved.get("poisson_requested_policy_honored") is True
            and rhs_count == 0
            and maximum == 0.0
            and tolerance == 0.0,
            "unexpected GPU Poisson execution for a no-demag 2C case",
        )


def require_2c_gpu_autonomous_execution(
    provenance: dict[str, Any], *, demag: bool, point_count: int
) -> None:
    """Check the final receipt for a completed autonomous source branch."""
    require_fem_execution(
        provenance,
        expected_backend="fem",
        expected_device="gpu",
        expected_executor=GPU_ORBIT_EXECUTOR,
        expected_point_count=point_count,
        expected_linear_solver=GPU_POISSON_SOLVER,
        expected_linear_solver_execution="cuda",
        expected_host_solver_fallback=False,
        # An exact analytic anchor can converge without a Newton correction.
        minimum_linear_solve_count=0,
    )
    _check_gpu_poisson_execution(provenance, demag=demag)


def require_2c_gpu_hill_execution(
    spec: dict[str, Any], *, demag: bool
) -> None:
    """Check per-row DC Hill proof, including both Xgeev solves and Poisson."""
    analysis = spec.get("analysis")
    _require(isinstance(analysis, dict), "2C GPU Hill row is missing analysis")
    phases = analysis.get("operator_phase_count")
    active = analysis.get("active_node_count")
    field_evaluations = analysis.get("field_evaluations")
    if any(type(value) is not int or value < 1 for value in (phases, active, field_evaluations)):
        raise ValueError("invalid 2C GPU Hill phase or node counts")
    expected_fields = phases * (1 + 2 * active)
    _require(
        field_evaluations == expected_fields,
        "2C GPU Hill field evaluations differ from P*(1+2*N)",
    )
    require_fem_execution(
        spec,
        expected_backend="fem",
        expected_device="gpu",
        expected_executor=GPU_HILL_EXECUTOR,
        expected_linear_solver="cusolverDnXgeev",
        expected_linear_solver_execution="cuda_with_host_workspace",
        expected_host_solver_fallback=False,
        minimum_linear_solve_count=2,
    )
    _check_gpu_poisson_execution(
        spec,
        demag=demag,
        expected_rhs_count=field_evaluations if demag else 0,
        minimum_non_poisson_solves=2,
    )
