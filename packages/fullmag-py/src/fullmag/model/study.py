from __future__ import annotations

from dataclasses import dataclass, field
import math
import re
from typing import Annotated, Literal, Mapping, Sequence

from fullmag._schema_meta import ParamMeta
from fullmag.model.constraints import FrozenSpins
from fullmag.model.dynamics import LLBDynamics, LLG, MagneticDynamics
from fullmag.model.eigen import BiasFieldSweep, BlochBasis, ModeTracking, coerce_k_sampling
from fullmag.model.sweep import ParametricModeTracking
from fullmag.model.mechanics import EquilibriumMechanicalState
from fullmag.model.outputs import (
    SaveDispersion,
    SaveEigenDiagnostics,
    SaveField,
    SaveMode,
    SaveResponse,
    SaveScalar,
    SaveSpectrum,
    Snapshot,
)
from fullmag._validation import (
    SamplingPeriod,
    auto_sinc_sampling_policy_ir,
    normalize_sampling_period,
    parse_finite_float,
    parse_integer,
    require_non_empty,
    require_non_negative,
    require_positive,
)

_UNSET = object()

TimeOutputSpec = SaveField | SaveScalar | Snapshot
EigenOutputSpec = SaveSpectrum | SaveMode | SaveDispersion | SaveEigenDiagnostics
FrequencyOutputSpec = EigenOutputSpec | SaveResponse
OutputSpec = TimeOutputSpec | EigenOutputSpec
SUPPORTED_RELAXATION_ALGORITHMS = {
    "llg_overdamped",
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
    "tangent_newton",
}
DEFAULT_RELAXATION_TORQUE_TOLERANCE_T = 1e-6
DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM = (
    DEFAULT_RELAXATION_TORQUE_TOLERANCE_T / (4.0e-7 * math.pi)
)
DEFAULT_RELAXATION_MAX_STEPS = 50_000
DIRECT_MINIMIZER_RELAXATION_ALGORITHMS = {
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
}
SUPPORTED_EIGEN_OPERATORS = {"linearized_llg", "full_2x2"}
SUPPORTED_EIGEN_TARGETS = {"lowest", "nearest", "frequency_window"}
SUPPORTED_EQUILIBRIUM_SOURCES = {"provided", "relax", "artifact"}
SUPPORTED_EIGEN_NORMALIZATIONS = {"unit_l2", "unit_max_amplitude"}
SUPPORTED_EIGEN_DAMPING_POLICIES = {"ignore", "include"}
SUPPORTED_RELAX_MECHANICS = ("none", "prescribed_strain", "quasistatic")
SUPPORTED_RUN_MECHANICS = ("none", "prescribed_strain", "quasistatic", "elastodynamics")
SUPPORTED_MECHANICAL_SOLVERS = ("auto", "direct", "iterative")
SUPPORTED_MECHANICAL_SCHEMES = (
    "auto",
    "verlet",
    "imex_z",
    "implicit_hht",
    "central_difference",
    "generalized_alpha",
)
SUPPORTED_ELASTIC_KINEMATICS = ("small_strain", "green_lagrange")
SUPPORTED_MECHANICAL_LAYOUTS = ("lebedev_4grid",)
MechanicalLayoutLiteral = Literal["lebedev_4grid"]
lebedev: MechanicalLayoutLiteral = "lebedev_4grid"
DEFAULT_QUASISTATIC_MAX_PICARD_ITERATIONS = 50
DEFAULT_ELASTIC_RTOL = 1e-10


def _normalize_optional_kinematics(value: str | None) -> str | None:
    if value is None:
        return None
    normalized = require_non_empty(str(value), "kinematics").strip().lower()
    if normalized not in SUPPORTED_ELASTIC_KINEMATICS:
        raise ValueError(
            f"kinematics must be one of {SUPPORTED_ELASTIC_KINEMATICS!r}, got {value!r}"
        )
    return normalized


def _normalize_optional_mechanical_layout(value: str | None) -> str | None:
    if value is None:
        return None
    normalized = require_non_empty(str(value), "mechanical_layout").strip().lower()
    if normalized not in SUPPORTED_MECHANICAL_LAYOUTS:
        raise ValueError(
            f"mechanical_layout must be one of {SUPPORTED_MECHANICAL_LAYOUTS!r}, got {value!r}"
        )
    return normalized


def _normalize_optional_rho_inf(value: float | None) -> float | None:
    if value is None:
        return None
    if isinstance(value, bool):
        raise TypeError("rho_inf must be a finite float in [0, 1], got bool")
    normalized = float(value)
    if not math.isfinite(normalized) or not 0.0 <= normalized <= 1.0:
        raise ValueError(f"rho_inf must be finite and in [0, 1], got {value!r}")
    return normalized


def _normalize_optional_positive_int(value: int | None, name: str) -> int | None:
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{name} must be a positive int, got {type(value).__name__}")
    if value <= 0:
        raise ValueError(f"{name} must be > 0, got {value!r}")
    return int(value)


def _normalize_optional_positive_float(value: float | None, name: str) -> float | None:
    if value is None:
        return None
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a positive float, got bool")
    return require_positive(float(value), name)


def _normalize_optional_non_negative_float(value: float | None, name: str) -> float | None:
    if value is None:
        return None
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a non-negative float, got bool")
    val = float(value)
    if not math.isfinite(val) or val < 0.0:
        raise ValueError(f"{name} must be finite and >= 0, got {value!r}")
    return val


def _normalize_mechanics_mode(value: str | None, allowed: Sequence[str], context: str) -> str | None:
    if value is None:
        return None
    normalized = require_non_empty(str(value), context).strip().lower()
    if normalized == "quasistatic_elasticity":
        normalized = "quasistatic"
    if normalized not in allowed:
        raise ValueError(f"{context} must be one of {tuple(allowed)!r}, got {value!r}")
    return normalized


def _normalize_mechanical_solver(value: str) -> str:
    normalized = require_non_empty(str(value), "mechanical_solver").strip().lower()
    if normalized not in SUPPORTED_MECHANICAL_SOLVERS:
        raise ValueError(
            f"mechanical_solver must be one of {SUPPORTED_MECHANICAL_SOLVERS!r}, got {value!r}"
        )
    return normalized


def _normalize_mechanical_scheme(value: str) -> str:
    normalized = require_non_empty(str(value), "mechanical_scheme").strip().lower()
    if normalized not in SUPPORTED_MECHANICAL_SCHEMES:
        raise ValueError(
            f"mechanical_scheme must be one of {SUPPORTED_MECHANICAL_SCHEMES!r}, got {value!r}"
        )
    return normalized


def _mechanics_mode_to_ir(
    mode: str | None,
    *,
    elastic_rtol: float = DEFAULT_ELASTIC_RTOL,
    max_picard_iterations: int = DEFAULT_QUASISTATIC_MAX_PICARD_ITERATIONS,
    mechanical_dt: float | None = None,
) -> dict[str, object] | None:
    if mode is None:
        return None
    if mode == "none":
        return {"kind": "none"}
    if mode == "prescribed_strain":
        return {"kind": "prescribed_strain"}
    if mode == "quasistatic":
        return {
            "kind": "quasistatic_elasticity",
            "max_picard_iterations": int(max_picard_iterations),
            "picard_tolerance": float(elastic_rtol),
        }
    if mode == "elastodynamics":
        payload: dict[str, object] = {"kind": "elastodynamics"}
        if mechanical_dt is not None:
            payload["mechanical_dt"] = float(mechanical_dt)
        return payload
    raise ValueError(f"unsupported mechanics mode {mode!r}")
SUPPORTED_SPIN_WAVE_BCS = {"free", "pinned", "periodic", "floquet", "surface_anisotropy"}
SUPPORTED_MAGNETOSTATIC_BCS = {"open", "periodic_airbox_k0", "floquet_airbox", "open_airbox_k0"}
# Modal-only boundary: an isolated body in a Robin airbox without periodic seams.
EIGEN_ONLY_MAGNETOSTATIC_BCS = {"open_airbox_k0"}
SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES = {"include_stop", "skip_start", "include_both"}
SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES = {
    "continue_with_warning",
    "stop_stage",
    "run_next_algorithm",
    "retry_with_smaller_dt",
}
SUPPORTED_SETTLE_APPLIES_TO = {
    "all_points",
    "preparation",
    "saturation_probe",
    "major",
    "major_descending",
    "major_ascending",
    "minor",
    "recoil",
    "key_events",
}
SUPPORTED_SETTLE_APPLIES_TO_OBJECT_KINDS = SUPPORTED_SETTLE_APPLIES_TO | {
    "branch_id",
    "point_selector",
}
SUPPORTED_SETTLE_STOP_CRITERIA = {
    "torque_below",
    "energy_delta_below",
    "max_steps",
    "max_pseudotime_s",
    "max_physical_time_s",
    "m_delta_below",
}
SUPPORTED_SETTLE_STOP_CRITERIA_GROUPS = {"all_of", "any_of"}
SUPPORTED_SATURATION_FAILURE_POLICIES = {
    "continue_with_warning",
    "stop_stage",
}
SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS = {
    "auto",
    "dense_reference",
    "cpu_sparse_direct",
    "lagrange_direct_fp32",
    "full_coupled_field_split",
    "schur_reduced",
    "modal_reduced",
    "gpu_operator_host_krylov",
    "gpu_device_krylov",
    "gpu_sparse_direct",
}

SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS = {
    "auto",
    "graph_demag_coarse",
    "bernstein_two_level",
    "bernstein_poisson",
    "bernstein_poisson_ras",
    "bernstein_poisson_fp32",
    "demag_coarse",
    "block_jacobi",
    "none",
}


_COUPLED_POISSON_PRECONDITIONERS = frozenset({
    "bernstein_poisson", "bernstein_poisson_ras", "bernstein_poisson_fp32",
})


def validate_preconditioner_workspace(
    preconditioner: object, value: object, *, method: object = None,
) -> int:
    field_name = "solver_preconditioner_workspace_bytes"
    budget = _positive_int(value, field_name)
    if budget > 64 << 30:
        raise ValueError(f"{field_name} must be <= 68719476736 (64 GiB)")
    if method == "lagrange_direct_fp32" and preconditioner is None:
        return budget
    if not isinstance(preconditioner, str) or preconditioner not in _COUPLED_POISSON_PRECONDITIONERS:
        raise ValueError(f"{field_name} requires a coupled Bernstein + Poisson preconditioner")
    return budget


@dataclass(frozen=True, slots=True)
class FrequencyResponseSolverPolicy:
    method: str | None = None
    preconditioner: str | None = None
    rtol: float | None = None
    max_iterations: int | None = None
    restart_iterations: int | None = None
    preconditioner_workspace_bytes: int | None = None

    def __post_init__(self) -> None:
        if self.method is not None:
            method = require_non_empty(self.method, "solver_method")
            if method not in SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS:
                supported = ", ".join(sorted(SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS))
                raise ValueError(f"solver_method must be one of: {supported}")
            object.__setattr__(self, "method", method)
        if self.preconditioner is not None:
            preconditioner = require_non_empty(
                self.preconditioner,
                "solver_preconditioner",
            )
            if preconditioner not in SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS:
                supported = ", ".join(
                    sorted(SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS)
                )
                raise ValueError(f"solver_preconditioner must be one of: {supported}")
            object.__setattr__(self, "preconditioner", preconditioner)
        if self.preconditioner_workspace_bytes is not None:
            validate_preconditioner_workspace(
                self.preconditioner, self.preconditioner_workspace_bytes, method=self.method
            )
        if self.rtol is not None:
            rtol = float(self.rtol)
            if not math.isfinite(rtol) or rtol <= 0.0:
                raise ValueError("solver_rtol must be finite and positive")
            object.__setattr__(self, "rtol", rtol)
        if self.max_iterations is not None:
            object.__setattr__(
                self,
                "max_iterations",
                _positive_int(self.max_iterations, "solver_max_iterations"),
            )
        if self.restart_iterations is not None:
            restart_iterations = _positive_int(
                self.restart_iterations,
                "solver_restart_iterations",
            )
            if self.max_iterations is not None and restart_iterations > self.max_iterations:
                raise ValueError(
                    "solver_restart_iterations must be <= solver_max_iterations"
                )
            object.__setattr__(self, "restart_iterations", restart_iterations)
        if self.method == "lagrange_direct_fp32":
            if self.preconditioner is not None or self.restart_iterations is not None:
                raise ValueError("lagrange_direct_fp32 does not use a preconditioner or Krylov restart")
            if self.rtol is not None and self.rtol > 1e-5:
                raise ValueError("lagrange_direct_fp32 requires solver_rtol <= 1e-5")
            if self.max_iterations is not None and self.max_iterations > 64:
                raise ValueError("lagrange_direct_fp32 supports up to 64 refinement iterations")

    def to_ir(self) -> dict[str, object]:
        policy: dict[str, object] = {}
        if self.method is not None:
            policy["method"] = self.method
        if self.preconditioner is not None:
            policy["preconditioner"] = self.preconditioner
        if self.preconditioner_workspace_bytes is not None:
            policy["preconditioner_workspace_bytes"] = self.preconditioner_workspace_bytes
        if self.rtol is not None:
            policy["rtol"] = self.rtol
        if self.max_iterations is not None:
            policy["max_iterations"] = self.max_iterations
        if self.restart_iterations is not None:
            policy["restart_iterations"] = self.restart_iterations
        return policy


# The native FEM modal planner bounds both counters by i32::MAX.
_MAX_FEM_EIGEN_SOLVER_ITERATIONS = (1 << 31) - 1


@dataclass(frozen=True, slots=True)
class FemEigenSolverPolicy:
    """Optional native PETSc/SLEPc controls for FEM modal eigensolves."""

    residual_tolerance: float | None = None
    max_outer_iterations: int | None = None
    max_linear_iterations: int | None = None

    def __post_init__(self) -> None:
        if self.residual_tolerance is not None:
            if isinstance(self.residual_tolerance, bool):
                raise TypeError("residual_tolerance must be a real number")
            tolerance = float(self.residual_tolerance)
            if not math.isfinite(tolerance) or tolerance <= 0.0:
                raise ValueError("residual_tolerance must be finite and positive")
            object.__setattr__(self, "residual_tolerance", tolerance)
        if self.max_outer_iterations is not None:
            object.__setattr__(
                self,
                "max_outer_iterations",
                _positive_fem_eigen_solver_iterations(
                    self.max_outer_iterations, "max_outer_iterations"
                ),
            )
        if self.max_linear_iterations is not None:
            object.__setattr__(
                self,
                "max_linear_iterations",
                _positive_fem_eigen_solver_iterations(
                    self.max_linear_iterations, "max_linear_iterations"
                ),
            )

    def to_ir(self) -> dict[str, object]:
        policy: dict[str, object] = {}
        if self.residual_tolerance is not None:
            policy["residual_tolerance"] = self.residual_tolerance
        if self.max_outer_iterations is not None:
            policy["max_outer_iterations"] = self.max_outer_iterations
        if self.max_linear_iterations is not None:
            policy["max_linear_iterations"] = self.max_linear_iterations
        return policy


def _positive_int(value: object, field_name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{field_name} must be an integer")
    if value <= 0:
        raise ValueError(f"{field_name} must be positive")
    return value


def _positive_fem_eigen_solver_iterations(value: object, field_name: str) -> int:
    iterations = _positive_int(value, field_name)
    if iterations > _MAX_FEM_EIGEN_SOLVER_ITERATIONS:
        raise ValueError(
            f"{field_name} must fit the native signed iteration limit "
            f"(<= {_MAX_FEM_EIGEN_SOLVER_ITERATIONS})"
        )
    return iterations


SUPPORTED_FIELD_ORIENTATION_PRESETS = {
    "oop_positive",
    "oop_negative",
    "in_plane_x",
    "in_plane_y",
}
SUPPORTED_HYSTERESIS_MEASUREMENT_AXES = {
    "field_axis",
    "sample_normal",
    "easy_axis",
}
SUPPORTED_HYSTERESIS_INITIAL_PROTOCOLS = {
    "as_authored",
    "zero_field_relaxed",
    "positive_saturation",
    "negative_saturation",
    "checkpoint",
}
SUPPORTED_HYSTERESIS_BRANCH_MODES = {
    "major_loop",
    "major_with_minor_loops",
    "virgin_curve",
    "virgin_then_major_loop",
}
SUPPORTED_HYSTERESIS_MINOR_LOOP_CONTINUATION_POLICIES = {
    "branch_only",
    "replace_parent",
    "resume_parent",
}
SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION = {
    "none",
    "selected",
    "every_n",
    "every_step",
    "key_events",
}
MU0_H_PER_M = 1.2566370614359172e-6
DEFAULT_HYSTERESIS_FIELD_UNIT_PROVENANCE = {
    "authored_quantity": "mu0_h",
    "authored_unit": "mT",
    "canonical_quantity": "h_ext",
    "canonical_unit": "A/m",
    "display_unit": "mT",
    "mu0_h_per_m": MU0_H_PER_M,
}
DEFAULT_TABLE_AUTOSAVE_QUANTITIES = (
    "step",
    "t",
    "mx",
    "my",
    "mz",
    "e_total",
    "max_torque",
)
SUPPORTED_TABLE_AUTOSAVE_QUANTITIES = frozenset(
    (
        "step",
        "t",
        "time",
        "dt",
        "solver_dt",
        "mx",
        "my",
        "mz",
        "e_ex",
        "e_demag",
        "e_ext",
        "e_drive",
        "e_ani",
        "e_dmi",
        "e_rotated_dmi",
        "e_el",
        "e_mel",
        "e_kin_el",
        "e_elec",
        "h_piezo",
        "e_total",
        "elastic_residual_norm",
        "gauss_residual_norm",
        "max_dm_dt",
        "max_h_eff",
        "max_h_demag",
        "max_torque",
        "max_torque_Apm",
        "max_torque_T",
        "mtj_resistance",
        "mtj_conductance",
        "mtj_voltage",
        "mtj_current",
        "mtj_tmr",
        "mtj_joule_power",
        "mtj_breakdown_ratio",
        "spin_diode_rectified_voltage",
        "spin_diode_in_phase",
        "spin_diode_quadrature",
        "spin_diode_sensitivity",
        "vortex_core_state",
        "vortex_core_local_energy",
    )
)
TABLE_AUTOSAVE_QUANTITY_ALIASES = {
    "time": "t",
    "solver_dt": "dt",
    "E_total": "e_total",
    "E_drive": "e_drive",
    "E_rotated_dmi": "e_rotated_dmi",
    "E_el": "e_el",
    "E_mel": "e_mel",
    "E_kin_el": "e_kin_el",
    "E_elec": "e_elec",
    "H_piezo": "h_piezo",
    "max_torque_Apm": "max_torque",
}

SUPPORTED_AUTOSAVE_LAYOUTS = {"continuous", "separate"}
SUPPORTED_AUTOSAVE_FORMATS = {"zarr", "hdf5", "txt"}
_AUTOSAVE_TARGET_PATTERN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")


@dataclass(frozen=True, slots=True)
class TableAutosave:
    t_sampl: SamplingPeriod | None = None
    every_steps: int | None = None
    quantities: Sequence[str] | None = None
    extra_quantities: Sequence[str] = ()
    expressions: Sequence[str] = ()
    table_id: str = "default"

    def __post_init__(self) -> None:
        has_time_cadence = self.t_sampl is not None
        has_step_cadence = self.every_steps is not None
        if has_time_cadence == has_step_cadence:
            raise ValueError("exactly one of t_sampl or every_steps must be specified")
        if has_time_cadence:
            object.__setattr__(
                self,
                "t_sampl",
                normalize_sampling_period(self.t_sampl, "t_sampl"),
            )
        else:
            every_steps = self.every_steps
            if isinstance(every_steps, bool) or not isinstance(every_steps, int) or every_steps <= 0:
                raise ValueError("every_steps must be a positive integer")
        table_id = require_non_empty(self.table_id, "table_id")
        base_quantities = (
            DEFAULT_TABLE_AUTOSAVE_QUANTITIES
            if self.quantities is None
            else tuple(_require_supported_table_quantity(quantity) for quantity in self.quantities)
        )
        if not base_quantities:
            raise ValueError("quantities must not be empty")
        normalized_extra = tuple(
            _require_supported_table_quantity(quantity) for quantity in self.extra_quantities
        )
        expressions = tuple(
            _normalize_table_expression(expression) for expression in self.expressions
        )
        normalized_quantities = tuple(dict.fromkeys((*base_quantities, *normalized_extra)))
        object.__setattr__(self, "table_id", table_id)
        object.__setattr__(self, "quantities", normalized_quantities)
        object.__setattr__(self, "extra_quantities", normalized_extra)
        object.__setattr__(self, "expressions", expressions)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "table_autosave",
            "table_id": self.table_id,
            "quantities": list(self.quantities or DEFAULT_TABLE_AUTOSAVE_QUANTITIES),
        }
        if self.expressions:
            payload["expressions"] = list(self.expressions)
        if self.every_steps is not None:
            payload["every_steps"] = self.every_steps
        elif self.t_sampl == "auto":
            payload["sample_period_policy"] = auto_sinc_sampling_policy_ir()
        else:
            payload["sample_period_s"] = self.t_sampl
        return payload

    def add_expression(self, expression: object) -> "TableAutosave":
        normalized = _normalize_table_expression(expression)
        if normalized in self.expressions:
            return self
        return TableAutosave(
            t_sampl=self.t_sampl,
            every_steps=self.every_steps,
            quantities=self.quantities,
            expressions=(*self.expressions, normalized),
            table_id=self.table_id,
        )


@dataclass(frozen=True, slots=True)
class FieldAutosave:
    quantity: str
    every: SamplingPeriod | None = None
    every_steps: int | None = None

    def __post_init__(self) -> None:
        quantity = require_non_empty(self.quantity, "quantity")
        SaveField(quantity, every=1.0)
        has_time_cadence = self.every is not None
        has_step_cadence = self.every_steps is not None
        if has_time_cadence == has_step_cadence:
            raise ValueError("exactly one of every or every_steps must be specified")
        if has_time_cadence:
            object.__setattr__(
                self,
                "every",
                normalize_sampling_period(self.every, "every"),
            )
        else:
            every_steps = self.every_steps
            if (
                isinstance(every_steps, bool)
                or not isinstance(every_steps, int)
                or every_steps <= 0
            ):
                raise ValueError("every_steps must be a positive integer")
        object.__setattr__(self, "quantity", quantity)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "field_autosave",
            "quantity": self.quantity,
        }
        if self.every_steps is not None:
            payload["every_steps"] = self.every_steps
        elif self.every == "auto":
            payload["sample_period_policy"] = auto_sinc_sampling_policy_ir()
        else:
            payload["every_seconds"] = self.every
        return payload


@dataclass(frozen=True, slots=True)
class StageAutosave:
    target: str = "main"
    layout: str = "continuous"
    format: str = "zarr"
    table: TableAutosave | None = None
    fields: Sequence[FieldAutosave] = ()

    def __post_init__(self) -> None:
        target = require_non_empty(self.target, "target")
        if _AUTOSAVE_TARGET_PATTERN.fullmatch(target) is None:
            raise ValueError(
                "target must start with an alphanumeric character and contain only "
                "letters, digits, '.', '_', or '-'"
            )
        if self.layout not in SUPPORTED_AUTOSAVE_LAYOUTS:
            supported = ", ".join(sorted(SUPPORTED_AUTOSAVE_LAYOUTS))
            raise ValueError(f"layout must be one of: {supported}")
        if self.format not in SUPPORTED_AUTOSAVE_FORMATS:
            supported = ", ".join(sorted(SUPPORTED_AUTOSAVE_FORMATS))
            raise ValueError(f"format must be one of: {supported}")
        if self.table is not None and not isinstance(self.table, TableAutosave):
            raise TypeError("table must be TableAutosave or None")
        fields = tuple(self.fields)
        if any(not isinstance(field, FieldAutosave) for field in fields):
            raise TypeError("fields must contain only FieldAutosave values")
        seen: set[str] = set()
        for field_policy in fields:
            if field_policy.quantity in seen:
                raise ValueError(
                    f"duplicate field autosave quantity {field_policy.quantity!r}"
                )
            seen.add(field_policy.quantity)
        if self.table is None and not fields:
            raise ValueError("stage autosave requires at least one table or field policy")
        if self.format == "txt" and fields:
            raise ValueError("txt supports scalar tables only")
        object.__setattr__(self, "target", target)
        object.__setattr__(self, "fields", fields)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "stage_autosave",
            "target": self.target,
            "layout": self.layout,
            "format": self.format,
            "table": self.table.to_ir() if self.table is not None else None,
            "fields": [field_policy.to_ir() for field_policy in self.fields],
        }


@dataclass(frozen=True, slots=True)
class FiniteKResponseAnalysis:
    response_component: str = "my"
    probe_count: int = 128
    analysis_x_min_m: float | None = None
    analysis_x_max_m: float | None = None
    thermal_sample_period_s: float | None = None
    thermal_warmup_s: float = 0.0

    def __post_init__(self) -> None:
        if self.response_component not in {"mx", "my", "mz"}:
            raise ValueError("response_component must be 'mx', 'my', or 'mz'")
        if isinstance(self.probe_count, bool) or not isinstance(self.probe_count, int):
            raise TypeError("probe_count must be an integer")
        if not 4 <= self.probe_count <= 2048:
            raise ValueError("probe_count must be in 4..2048")
        for name in ("analysis_x_min_m", "analysis_x_max_m"):
            value = getattr(self, name)
            if value is not None:
                if isinstance(value, bool):
                    raise TypeError(f"{name} must be a finite real number")
                resolved = float(value)
                if not math.isfinite(resolved):
                    raise ValueError(f"{name} must be finite")
                object.__setattr__(self, name, resolved)
        if (
            self.analysis_x_min_m is not None
            and self.analysis_x_max_m is not None
            and self.analysis_x_max_m <= self.analysis_x_min_m
        ):
            raise ValueError("analysis_x_max_m must exceed analysis_x_min_m")
        for name in ("thermal_sample_period_s", "thermal_warmup_s"):
            value = getattr(self, name)
            if name == "thermal_sample_period_s" and value is None:
                continue
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise TypeError(f"{name} must be a real number in seconds")
            if not math.isfinite(value) or value < 0:
                raise ValueError(f"{name} must be finite and nonnegative")
        if self.thermal_sample_period_s == 0:
            raise ValueError("thermal_sample_period_s must be positive")
        if self.thermal_sample_period_s is None and self.thermal_warmup_s != 0:
            raise ValueError("thermal_warmup_s requires thermal_sample_period_s")

    def to_runtime_metadata(self) -> dict[str, object]:
        request: dict[str, object] = {
            "schema_version": "spin_wave_response.request.v1",
            "analysis": "finite_k",
            "response_component": self.response_component,
            "probe_count": self.probe_count,
        }
        for name in ("analysis_x_min_m", "analysis_x_max_m"):
            value = getattr(self, name)
            if value is not None:
                request[name] = value
        if self.thermal_sample_period_s is not None:
            request["thermal_sample_period_s"] = float(self.thermal_sample_period_s)
            request["thermal_warmup_s"] = float(self.thermal_warmup_s)
        return request


@dataclass(frozen=True, slots=True)
class GammaResponseAnalysis:
    response_component: str = "my"
    weighting: str = "Ms_times_lumped_volume"
    detrend: str = "linear"
    window: str = "hann"
    susceptibility_floor_fraction: float = 1e-6

    def __post_init__(self) -> None:
        if self.response_component not in {"my", "mz"}:
            raise ValueError("response_component must be 'my' or 'mz'")
        if self.weighting != "Ms_times_lumped_volume":
            raise ValueError("weighting must be 'Ms_times_lumped_volume'")
        if self.detrend not in {"none", "mean", "linear"}:
            raise ValueError("detrend must be 'none', 'mean', or 'linear'")
        if self.window != "hann":
            raise ValueError("window must be 'hann'")
        floor = float(self.susceptibility_floor_fraction)
        if not math.isfinite(floor) or not 0.0 <= floor < 1.0:
            raise ValueError("susceptibility_floor_fraction must be finite in [0, 1)")
        object.__setattr__(self, "susceptibility_floor_fraction", floor)

    def to_runtime_metadata(self) -> dict[str, object]:
        return {
            "schema_version": "spin_wave_response.request.v1",
            "analysis": "gamma",
            "response_component": self.response_component,
            "weighting": self.weighting,
            "detrend": self.detrend,
            "window": self.window,
            "susceptibility_floor_fraction": self.susceptibility_floor_fraction,
        }


def _require_supported_table_quantity(quantity: str) -> str:
    normalized = require_non_empty(quantity, "quantity")
    normalized = TABLE_AUTOSAVE_QUANTITY_ALIASES.get(normalized, normalized)
    if normalized not in SUPPORTED_TABLE_AUTOSAVE_QUANTITIES:
        raise ValueError(f"unsupported table_autosave quantity '{normalized}'")
    return normalized


def _normalize_table_expression(expression: object) -> str:
    if isinstance(expression, str):
        normalized = expression.strip()
    else:
        normalized = getattr(expression, "table_expression", None)
        if not isinstance(normalized, str):
            raise TypeError(
                "tableadd() expects a quantity string or a quantity handle with "
                "a table_expression"
            )
        normalized = normalized.strip()
    if not normalized:
        raise ValueError("table expression must not be empty")
    if any(character.isspace() for character in normalized):
        raise ValueError("table expression must not contain whitespace")
    return normalized


def _require_supported_eigen_options(
    *,
    damping_policy: str,
    equilibrium_artifact: str | None,
    equilibrium_source: str,
    normalization: str,
    operator: str,
) -> str | None:
    if operator not in SUPPORTED_EIGEN_OPERATORS:
        supported = ", ".join(sorted(SUPPORTED_EIGEN_OPERATORS))
        raise ValueError(f"operator must be one of: {supported}")
    if equilibrium_source not in SUPPORTED_EQUILIBRIUM_SOURCES:
        supported = ", ".join(sorted(SUPPORTED_EQUILIBRIUM_SOURCES))
        raise ValueError(f"equilibrium_source must be one of: {supported}")
    normalized_equilibrium_artifact = equilibrium_artifact
    if equilibrium_source == "artifact":
        if equilibrium_artifact is None:
            raise ValueError("equilibrium_artifact is required when equilibrium_source='artifact'")
        normalized_equilibrium_artifact = require_non_empty(
            equilibrium_artifact,
            "equilibrium_artifact",
        )
    elif equilibrium_artifact is not None:
        normalized_equilibrium_artifact = require_non_empty(
            equilibrium_artifact,
            "equilibrium_artifact",
        )
    if normalization not in SUPPORTED_EIGEN_NORMALIZATIONS:
        supported = ", ".join(sorted(SUPPORTED_EIGEN_NORMALIZATIONS))
        raise ValueError(f"normalization must be one of: {supported}")
    if damping_policy not in SUPPORTED_EIGEN_DAMPING_POLICIES:
        supported = ", ".join(sorted(SUPPORTED_EIGEN_DAMPING_POLICIES))
        raise ValueError(f"damping_policy must be one of: {supported}")
    return normalized_equilibrium_artifact


def _normalize_finite_vec3(
    value: Sequence[float],
    field_name: str,
) -> tuple[float, float, float]:
    if len(value) != 3:
        raise ValueError(f"{field_name} must contain exactly 3 values")
    normalized = (float(value[0]), float(value[1]), float(value[2]))
    if not all(math.isfinite(component) for component in normalized):
        raise ValueError(f"{field_name} must contain finite values")
    return normalized


@dataclass(frozen=True, slots=True)
class PeriodicBC:
    pair_ids: Sequence[str]

    def __post_init__(self) -> None:
        normalized = tuple(require_non_empty(pair_id, "pair_id") for pair_id in self.pair_ids)
        if not normalized:
            raise ValueError("PeriodicBC requires at least one pair_id")
        object.__setattr__(self, "pair_ids", normalized)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "periodic",
            "pair_ids": list(self.pair_ids),
        }


@dataclass(frozen=True, slots=True)
class FloquetBC:
    pair_ids: Sequence[str]
    phase_convention: str = "exp_minus_i_k_dot_delta_r"

    def __post_init__(self) -> None:
        normalized = tuple(require_non_empty(pair_id, "pair_id") for pair_id in self.pair_ids)
        if not normalized:
            raise ValueError("FloquetBC requires at least one pair_id")
        object.__setattr__(self, "pair_ids", normalized)
        object.__setattr__(
            self,
            "phase_convention",
            require_non_empty(self.phase_convention, "phase_convention"),
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "floquet",
            "pair_ids": list(self.pair_ids),
            "phase_convention": self.phase_convention,
        }


SpinWaveBoundarySpec = str | dict[str, object] | PeriodicBC | FloquetBC


def _spin_wave_bc_kind(value: SpinWaveBoundarySpec) -> str:
    serialized = _serialize_spin_wave_bc(value)
    return serialized if isinstance(serialized, str) else str(serialized["kind"])


def _serialize_spin_wave_bc(value: SpinWaveBoundarySpec) -> str | dict[str, object]:
    if hasattr(value, "to_ir"):
        serialized = value.to_ir()
    else:
        serialized = value
    if isinstance(serialized, str):
        if serialized not in SUPPORTED_SPIN_WAVE_BCS:
            supported = ", ".join(sorted(SUPPORTED_SPIN_WAVE_BCS))
            raise ValueError(f"spin_wave_bc must be one of: {supported}")
        return serialized
    if isinstance(serialized, dict):
        kind = serialized.get("kind")
        if kind not in SUPPORTED_SPIN_WAVE_BCS:
            supported = ", ".join(sorted(SUPPORTED_SPIN_WAVE_BCS))
            raise ValueError(f"spin_wave_bc.kind must be one of: {supported}")
        return serialized
    raise ValueError("spin_wave_bc must be a string, mapping, PeriodicBC, or FloquetBC")


@dataclass(frozen=True, slots=True)
class FieldOnly:
    """Static field-stage authoring without magnetic state or dynamics.

    Results are owned by explicit antenna solve stages and their carriers,
    rather than time-dependent magnetization sampling.
    """

    outputs: Sequence[TimeOutputSpec] = ()
    constraints: Sequence[FrozenSpins] = ()

    def __post_init__(self) -> None:
        if self.outputs or self.constraints:
            raise ValueError("FieldOnly uses stage-owned outputs and has no magnetic constraints")

    def to_ir(self) -> dict[str, object]:
        return {"kind": "field_only", "sampling": {"outputs": []}}


@dataclass(frozen=True, slots=True)
class AntennaFieldSolve:
    """Standalone charge/antenna stage family without magnetic dynamics."""

    @property
    def outputs(self) -> tuple[TimeOutputSpec, ...]:
        return ()

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "antenna_field_solve",
            "sampling": {"outputs": []},
        }


@dataclass(frozen=True, slots=True)
class TimeEvolution:
    dynamics: MagneticDynamics
    outputs: Sequence[TimeOutputSpec]
    constraints: Sequence[FrozenSpins]
    _table_autosave: TableAutosave | None = field(default=None, repr=False)
    mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] | None = None
    mechanical_scheme: Literal[
        "auto",
        "verlet",
        "imex_z",
        "implicit_hht",
        "central_difference",
        "generalized_alpha",
    ] = "auto"
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto"
    elastic_rtol: float = DEFAULT_ELASTIC_RTOL
    mechanical_dt: float | None = None
    kinematics: Literal["small_strain", "green_lagrange"] | None = None
    newton_max_iterations: int | None = None
    newton_rtol: float | None = None
    newton_atol: float | None = None
    load_steps: int | None = None
    mechanical_layout: MechanicalLayoutLiteral | None = None
    rho_inf: Annotated[
        float | None,
        ParamMeta(unit="1", min=0.0, max=1.0, control="scientific_number"),
    ] = None

    def __init__(
        self,
        dynamics: MagneticDynamics,
        outputs: Sequence[TimeOutputSpec],
        constraints: Sequence[FrozenSpins] = (),
        table_autosave: TableAutosave | None = None,
        mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] | None = None,
        mechanical_scheme: Literal[
            "auto",
            "verlet",
            "imex_z",
            "implicit_hht",
            "central_difference",
            "generalized_alpha",
        ] = "auto",
        mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
        elastic_rtol: float = DEFAULT_ELASTIC_RTOL,
        mechanical_dt: float | None = None,
        kinematics: Literal["small_strain", "green_lagrange"] | None = None,
        newton_max_iterations: int | None = None,
        newton_rtol: float | None = None,
        newton_atol: float | None = None,
        load_steps: int | None = None,
        mechanical_layout: MechanicalLayoutLiteral | None = None,
        rho_inf: Annotated[
            float | None,
            ParamMeta(unit="1", min=0.0, max=1.0, control="scientific_number"),
        ] = None,
    ) -> None:
        object.__setattr__(self, "dynamics", dynamics)
        object.__setattr__(self, "outputs", outputs)
        object.__setattr__(self, "constraints", tuple(constraints))
        object.__setattr__(self, "_table_autosave", table_autosave)
        object.__setattr__(
            self,
            "mechanics",
            _normalize_mechanics_mode(mechanics, SUPPORTED_RUN_MECHANICS, "TimeEvolution.mechanics"),
        )
        object.__setattr__(
            self,
            "mechanical_scheme",
            _normalize_mechanical_scheme(mechanical_scheme),
        )
        object.__setattr__(
            self,
            "mechanical_solver",
            _normalize_mechanical_solver(mechanical_solver),
        )
        object.__setattr__(self, "elastic_rtol", require_positive(float(elastic_rtol), "elastic_rtol"))
        object.__setattr__(
            self,
            "mechanical_dt",
            require_positive(float(mechanical_dt), "mechanical_dt")
            if mechanical_dt is not None
            else None,
        )
        object.__setattr__(self, "kinematics", _normalize_optional_kinematics(kinematics))
        object.__setattr__(
            self,
            "newton_max_iterations",
            _normalize_optional_positive_int(newton_max_iterations, "newton_max_iterations"),
        )
        object.__setattr__(
            self,
            "newton_rtol",
            _normalize_optional_positive_float(newton_rtol, "newton_rtol"),
        )
        object.__setattr__(
            self,
            "newton_atol",
            _normalize_optional_non_negative_float(newton_atol, "newton_atol"),
        )
        object.__setattr__(
            self,
            "load_steps",
            _normalize_optional_positive_int(load_steps, "load_steps"),
        )
        object.__setattr__(
            self,
            "mechanical_layout",
            _normalize_optional_mechanical_layout(mechanical_layout),
        )
        object.__setattr__(self, "rho_inf", _normalize_optional_rho_inf(rho_inf))
        self.__post_init__()

    def __post_init__(self) -> None:
        # An empty output list is a valid unsampled integration interval. The
        # final solver state remains available for continuation/checkpointing.
        pass

    def to_ir(self) -> dict[str, object]:
        sampling: dict[str, object] = {
            "outputs": [output.to_ir() for output in self.outputs],
        }
        if self._table_autosave is not None:
            sampling["table_autosave"] = self._table_autosave.to_ir()
        payload: dict[str, object] = {
            "kind": "time_evolution",
            "dynamics": self.dynamics.to_ir(),
            "sampling": sampling,
        }
        mechanics_ir = _mechanics_mode_to_ir(
            self.mechanics,
            elastic_rtol=self.elastic_rtol,
            mechanical_dt=self.mechanical_dt,
        )
        if mechanics_ir is not None:
            payload["mechanics"] = mechanics_ir
        return payload

    def table_autosave(
        self,
        *,
        t_sampl: SamplingPeriod,
        quantities: Sequence[str] | None = None,
        extra_quantities: Sequence[str] = (),
        table_id: str = "default",
    ) -> "TimeEvolution":
        return TimeEvolution(
            dynamics=self.dynamics,
            outputs=self.outputs,
            constraints=self.constraints,
            table_autosave=TableAutosave(
                t_sampl=t_sampl,
                quantities=quantities,
                extra_quantities=extra_quantities,
                table_id=table_id,
            ),
            mechanics=self.mechanics,
            mechanical_scheme=self.mechanical_scheme,
            mechanical_solver=self.mechanical_solver,
            elastic_rtol=self.elastic_rtol,
            mechanical_dt=self.mechanical_dt,
            kinematics=self.kinematics,
            newton_max_iterations=self.newton_max_iterations,
            newton_rtol=self.newton_rtol,
            newton_atol=self.newton_atol,
            load_steps=self.load_steps,
            mechanical_layout=self.mechanical_layout,
            rho_inf=self.rho_inf,
        )

    def tableadd(self, expression: object) -> "TimeEvolution":
        if self._table_autosave is None:
            raise ValueError("tableadd() requires table_autosave() to be configured first")
        return TimeEvolution(
            dynamics=self.dynamics,
            outputs=self.outputs,
            constraints=self.constraints,
            table_autosave=self._table_autosave.add_expression(expression),
            mechanics=self.mechanics,
            mechanical_scheme=self.mechanical_scheme,
            mechanical_solver=self.mechanical_solver,
            elastic_rtol=self.elastic_rtol,
            mechanical_dt=self.mechanical_dt,
            kinematics=self.kinematics,
            newton_max_iterations=self.newton_max_iterations,
            newton_rtol=self.newton_rtol,
            newton_atol=self.newton_atol,
            load_steps=self.load_steps,
            mechanical_layout=self.mechanical_layout,
            rho_inf=self.rho_inf,
        )

    table_add = tableadd


@dataclass(frozen=True, slots=True, init=False)
class RelaxStop:
    torque_tolerance_apm: float | None = DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM
    energy_tolerance_j: float | None = None
    max_steps: int | None = DEFAULT_RELAXATION_MAX_STEPS
    max_relaxation_time_s: float | None = None

    def __init__(
        self,
        torque_tolerance_apm: float | None = DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM,
        energy_tolerance_j: float | None = None,
        max_steps: int | None = DEFAULT_RELAXATION_MAX_STEPS,
        max_relaxation_time_s: object = _UNSET,
        *,
        max_pseudotime_s: object = _UNSET,
        max_physical_time_s: object = _UNSET,
    ) -> None:
        time_values = [
            ("max_relaxation_time_s", max_relaxation_time_s),
            ("max_pseudotime_s", max_pseudotime_s),
            ("max_physical_time_s", max_physical_time_s),
        ]
        supplied = [(name, value) for name, value in time_values if value is not _UNSET]
        if supplied:
            resolved_time = None if supplied[0][1] is None else float(supplied[0][1])
            for name, value in supplied[1:]:
                candidate = None if value is None else float(value)
                if candidate != resolved_time:
                    raise ValueError(
                        f"{name} conflicts with {supplied[0][0]}"
                    )
        else:
            resolved_time = None

        object.__setattr__(self, "torque_tolerance_apm", torque_tolerance_apm)
        object.__setattr__(self, "energy_tolerance_j", energy_tolerance_j)
        object.__setattr__(self, "max_steps", max_steps)
        object.__setattr__(self, "max_relaxation_time_s", resolved_time)
        self.__post_init__()

    def __post_init__(self) -> None:
        if self.torque_tolerance_apm is not None:
            require_positive(self.torque_tolerance_apm, "torque_tolerance_apm")
        if self.energy_tolerance_j is not None:
            require_positive(self.energy_tolerance_j, "energy_tolerance_j")
        if self.max_steps is not None:
            object.__setattr__(self, "max_steps", _positive_int(self.max_steps, "max_steps"))
        if self.max_relaxation_time_s is not None:
            require_positive(self.max_relaxation_time_s, "max_relaxation_time_s")
        if (
            self.torque_tolerance_apm is None
            and self.energy_tolerance_j is None
            and self.max_steps is None
            and self.max_relaxation_time_s is None
        ):
            raise ValueError("RelaxStop requires at least one stop criterion")

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {}
        if self.torque_tolerance_apm is not None:
            payload["torque_tolerance_apm"] = self.torque_tolerance_apm
        if self.energy_tolerance_j is not None:
            payload["energy_tolerance_j"] = self.energy_tolerance_j
        if self.max_steps is not None:
            payload["max_steps"] = self.max_steps
        if self.max_relaxation_time_s is not None:
            payload["max_relaxation_time_s"] = self.max_relaxation_time_s
        return payload


@dataclass(frozen=True, slots=True)
class Relaxation:
    """Find a constrained equilibrium for the selected magnetic formulation.

    See the relaxation and frequency-domain equations in physics notes 0500 and 0700.

    * ``"llg_overdamped"`` — damping-only Landau–Lifshitz–Gilbert relaxation.
      Reuses the LLG pipeline but disables precession during relax(), matching
      the expected mumax-style semantics. Convergence speed still depends on
      damping and time step, but a large ``alpha`` is not required just to
      suppress orbiting.

    * ``"projected_gradient_bb"`` — projected steepest descent with
      Barzilai–Borwein step selection on the sphere product manifold.  Uses
      alternating BB1/BB2 step sizes with Armijo backtracking line search.
      Typically faster than overdamped LLG for smooth energy landscapes.

    * ``"nonlinear_cg"`` — nonlinear conjugate gradient (Polak–Ribière+) with
      tangent-space vector transport, periodic restarts every 50 iterations,
      and Armijo backtracking.  Generally the fastest for large-scale problems.

    * ``"tangent_newton"`` — FEM CPU equilibrium in the nodal P2 tangent space
      with consistent mass and a quadrature-point constraint multiplier.

    * ``"tangent_plane_implicit"`` — FEM-only linearly implicit tangent-plane
      relaxation.  Not yet executable; reserved for future FEM production use.

    Parameters
    ----------
    outputs : Sequence[OutputSpec]
        Optional output specifications (fields and/or scalars) to record.
        An empty sequence performs relaxation without periodic output.
    algorithm : str, default ``"llg_overdamped"``
        Relaxation algorithm identifier.  Must be one of the strings listed
        above.
    stop : RelaxStop, optional
        Canonical stop contract for relaxation. Legacy scalar arguments
        (``torque_tolerance``, ``energy_tolerance``, ``max_steps``) remain
        supported as compatibility aliases and lower into ``RelaxStop``.
    dynamics : LLG, optional
        LLG parameters used only by ``"llg_overdamped"``. When omitted for
        that algorithm, canonical ``LLG(integrator="auto")`` dynamics are
        supplied. Direct minimizers reject this field.
    """

    outputs: Sequence[TimeOutputSpec]
    algorithm: str = "llg_overdamped"
    stop: RelaxStop = field(default_factory=RelaxStop)
    dynamics: MagneticDynamics | None = None
    constraints: Sequence[FrozenSpins] = ()
    _table_autosave: TableAutosave | None = field(default=None, repr=False)
    mechanics: Literal["none", "prescribed_strain", "quasistatic"] | None = None
    elastic_rtol: float = DEFAULT_ELASTIC_RTOL
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto"
    kinematics: Literal["small_strain", "green_lagrange"] | None = None
    newton_max_iterations: int | None = None
    newton_rtol: float | None = None
    newton_atol: float | None = None
    load_steps: int | None = None
    mechanical_layout: MechanicalLayoutLiteral | None = None
    torque_tolerance: float | None = field(init=False)
    torque_tolerance_unit: str = field(init=False)
    energy_tolerance: float | None = field(init=False)
    max_steps: int | None = field(init=False)

    def __init__(
        self,
        outputs: Sequence[TimeOutputSpec],
        algorithm: str = "llg_overdamped",
        stop: RelaxStop | None = None,
        torque_tolerance: object = _UNSET,
        energy_tolerance: object = _UNSET,
        max_steps: object = _UNSET,
        max_relaxation_time_s: object = _UNSET,
        max_pseudotime_s: object = _UNSET,
        max_physical_time_s: object = _UNSET,
        dynamics: MagneticDynamics | None = None,
        constraints: Sequence[FrozenSpins] = (),
        table_autosave: TableAutosave | None = None,
        torque_tolerance_unit: str = "T",
        mechanics: Literal["none", "prescribed_strain", "quasistatic"] | None = None,
        elastic_rtol: float = DEFAULT_ELASTIC_RTOL,
        mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
        kinematics: Literal["small_strain", "green_lagrange"] | None = None,
        newton_max_iterations: int | None = None,
        newton_rtol: float | None = None,
        newton_atol: float | None = None,
        load_steps: int | None = None,
        mechanical_layout: MechanicalLayoutLiteral | None = None,
    ) -> None:
        if torque_tolerance_unit not in {"T", "A/m"}:
            raise ValueError("torque_tolerance_unit must be 'T' or 'A/m'")
        object.__setattr__(self, "outputs", outputs)
        object.__setattr__(self, "algorithm", algorithm)
        object.__setattr__(
            self,
            "stop",
            _resolve_relax_stop(
                stop=stop,
                torque_tolerance=torque_tolerance,
                energy_tolerance=energy_tolerance,
                max_steps=max_steps,
                max_relaxation_time_s=max_relaxation_time_s,
                max_pseudotime_s=max_pseudotime_s,
                max_physical_time_s=max_physical_time_s,
                torque_tolerance_unit=torque_tolerance_unit,
            ),
        )
        object.__setattr__(self, "dynamics", dynamics)
        object.__setattr__(self, "constraints", tuple(constraints))
        object.__setattr__(self, "_table_autosave", table_autosave)
        object.__setattr__(
            self,
            "mechanics",
            _normalize_mechanics_mode(mechanics, SUPPORTED_RELAX_MECHANICS, "Relaxation.mechanics"),
        )
        object.__setattr__(self, "elastic_rtol", require_positive(float(elastic_rtol), "elastic_rtol"))
        object.__setattr__(
            self,
            "mechanical_solver",
            _normalize_mechanical_solver(mechanical_solver),
        )
        object.__setattr__(self, "kinematics", _normalize_optional_kinematics(kinematics))
        object.__setattr__(
            self,
            "newton_max_iterations",
            _normalize_optional_positive_int(newton_max_iterations, "newton_max_iterations"),
        )
        object.__setattr__(
            self,
            "newton_rtol",
            _normalize_optional_positive_float(newton_rtol, "newton_rtol"),
        )
        object.__setattr__(
            self,
            "newton_atol",
            _normalize_optional_non_negative_float(newton_atol, "newton_atol"),
        )
        object.__setattr__(
            self,
            "load_steps",
            _normalize_optional_positive_int(load_steps, "load_steps"),
        )
        object.__setattr__(
            self,
            "mechanical_layout",
            _normalize_optional_mechanical_layout(mechanical_layout),
        )
        object.__setattr__(self, "torque_tolerance", self.stop.torque_tolerance_apm)
        object.__setattr__(self, "torque_tolerance_unit", torque_tolerance_unit)
        object.__setattr__(self, "energy_tolerance", self.stop.energy_tolerance_j)
        object.__setattr__(self, "max_steps", self.stop.max_steps)
        self.__post_init__()

    def __post_init__(self) -> None:
        if self.algorithm not in SUPPORTED_RELAXATION_ALGORITHMS:
            supported = ", ".join(sorted(SUPPORTED_RELAXATION_ALGORITHMS))
            raise ValueError(f"algorithm must be one of: {supported}")
        if self.algorithm == "tangent_newton" and (
            self.stop.torque_tolerance_apm is None
            or not 0.0 < self.stop.torque_tolerance_apm <= 0.003
            or self.stop.energy_tolerance_j is not None
        ):
            raise ValueError("tangent_newton requires 0 < tolA <= 0.003 A/m and no energy stop")
        is_llg = self.algorithm == "llg_overdamped"
        if is_llg and self.dynamics is None:
            object.__setattr__(self, "dynamics", LLG(integrator="auto"))
        if not is_llg and self.dynamics is not None:
            raise ValueError(
                f"relaxation algorithm {self.algorithm!r} does not accept dynamics"
            )
        if not is_llg and self.stop.max_relaxation_time_s is not None:
            raise ValueError(
                "max_relaxation_time_s is valid only for algorithm='llg_overdamped'"
            )

    @property
    def max_pseudotime_s(self) -> float | None:
        return self.stop.max_relaxation_time_s

    @property
    def max_physical_time_s(self) -> float | None:
        return self.stop.max_relaxation_time_s

    def to_ir(self) -> dict[str, object]:
        """Serialize to ProblemIR-compatible dictionary."""
        sampling: dict[str, object] = {
            "outputs": [output.to_ir() for output in self.outputs],
        }
        if self._table_autosave is not None:
            sampling["table_autosave"] = self._table_autosave.to_ir()
        payload: dict[str, object] = {
            "kind": "relaxation",
            "algorithm": self.algorithm,
            "stop": self.stop.to_ir(),
            "sampling": sampling,
        }
        if self.dynamics is not None:
            payload["dynamics"] = self.dynamics.to_ir()
        mechanics_ir = _mechanics_mode_to_ir(
            self.mechanics,
            elastic_rtol=self.elastic_rtol,
        )
        if mechanics_ir is not None:
            payload["mechanics"] = mechanics_ir
        return payload

    def table_autosave(
        self,
        *,
        every_steps: int,
        quantities: Sequence[str] | None = None,
        extra_quantities: Sequence[str] = (),
        table_id: str = "default",
    ) -> "Relaxation":
        return Relaxation(
            algorithm=self.algorithm,
            dynamics=self.dynamics,
            outputs=self.outputs,
            constraints=self.constraints,
            stop=self.stop,
            torque_tolerance_unit=self.torque_tolerance_unit,
            mechanics=self.mechanics,
            elastic_rtol=self.elastic_rtol,
            mechanical_solver=self.mechanical_solver,
            kinematics=self.kinematics,
            newton_max_iterations=self.newton_max_iterations,
            newton_rtol=self.newton_rtol,
            newton_atol=self.newton_atol,
            load_steps=self.load_steps,
            mechanical_layout=self.mechanical_layout,
            table_autosave=TableAutosave(
                every_steps=every_steps,
                quantities=quantities,
                extra_quantities=extra_quantities,
                table_id=table_id,
            ),
        )

    def tableadd(self, expression: object) -> "Relaxation":
        if self._table_autosave is None:
            raise ValueError("tableadd() requires table_autosave() to be configured first")
        return Relaxation(
            algorithm=self.algorithm,
            dynamics=self.dynamics,
            outputs=self.outputs,
            constraints=self.constraints,
            stop=self.stop,
            torque_tolerance_unit=self.torque_tolerance_unit,
            mechanics=self.mechanics,
            elastic_rtol=self.elastic_rtol,
            mechanical_solver=self.mechanical_solver,
            kinematics=self.kinematics,
            newton_max_iterations=self.newton_max_iterations,
            newton_rtol=self.newton_rtol,
            newton_atol=self.newton_atol,
            load_steps=self.load_steps,
            mechanical_layout=self.mechanical_layout,
            table_autosave=self._table_autosave.add_expression(expression),
        )

    table_add = tableadd


def _resolve_relax_stop(
    *,
    stop: RelaxStop | None,
    torque_tolerance: object,
    energy_tolerance: object,
    max_steps: object,
    max_relaxation_time_s: object,
    max_pseudotime_s: object,
    max_physical_time_s: object,
    torque_tolerance_unit: str,
) -> RelaxStop:
    def maybe_float(value: object) -> float | None:
        if value is _UNSET or value is None:
            return None
        return float(value)

    def maybe_int(value: object) -> int | None:
        if value is _UNSET or value is None:
            return None
        return int(value)

    alias_torque = maybe_float(torque_tolerance)
    if alias_torque is not None and torque_tolerance_unit == "T":
        alias_torque /= 4.0e-7 * math.pi
    alias_energy = maybe_float(energy_tolerance)
    alias_max_steps = maybe_int(max_steps)
    time_kwargs = {
        "max_relaxation_time_s": max_relaxation_time_s,
        "max_pseudotime_s": max_pseudotime_s,
        "max_physical_time_s": max_physical_time_s,
    }

    if stop is None:
        return RelaxStop(
            torque_tolerance_apm=(
                DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM
                if torque_tolerance is _UNSET
                else alias_torque
            ),
            energy_tolerance_j=alias_energy,
            max_steps=(
                DEFAULT_RELAXATION_MAX_STEPS if max_steps is _UNSET else alias_max_steps
            ),
            **{name: value for name, value in time_kwargs.items() if value is not _UNSET},
        )

    resolved_torque = stop.torque_tolerance_apm
    resolved_energy = stop.energy_tolerance_j
    resolved_max_steps = stop.max_steps

    if torque_tolerance is not _UNSET:
        if resolved_torque is not None and resolved_torque != alias_torque:
            raise ValueError("torque_tolerance conflicts with stop.torque_tolerance_apm")
        resolved_torque = alias_torque
    if energy_tolerance is not _UNSET:
        if resolved_energy is not None and resolved_energy != alias_energy:
            raise ValueError("energy_tolerance conflicts with stop.energy_tolerance_j")
        resolved_energy = alias_energy
    if max_steps is not _UNSET:
        if resolved_max_steps is not None and resolved_max_steps != alias_max_steps:
            raise ValueError("max_steps conflicts with stop.max_steps")
        resolved_max_steps = alias_max_steps
    supplied_times = [
        (name, value)
        for name, value in time_kwargs.items()
        if value is not _UNSET
    ]
    resolved_time = stop.max_relaxation_time_s
    for name, value in supplied_times:
        candidate = None if value is None else float(value)
        if candidate != resolved_time:
            raise ValueError(f"{name} conflicts with stop.max_relaxation_time_s")

    return RelaxStop(
        torque_tolerance_apm=resolved_torque,
        energy_tolerance_j=resolved_energy,
        max_steps=resolved_max_steps,
        max_relaxation_time_s=resolved_time,
    )


@dataclass(frozen=True, slots=True)
class Eigenmodes:
    outputs: Sequence[EigenOutputSpec]
    count: int = 20
    target: str = "lowest"
    target_frequency: float | None = None
    frequency_min: float | None = None
    frequency_max: float | None = None
    operator: str = "linearized_llg"
    equilibrium_source: str = "provided"
    equilibrium_artifact: str | None = None
    include_demag: bool = True
    k_sampling: object | None = None
    k_vector: tuple[float, float, float] | None = None
    bias_field_sweep: BiasFieldSweep | None = None
    mode_tracking: ModeTracking | ParametricModeTracking | None = None
    normalization: str = "unit_l2"
    damping_policy: str = "ignore"
    spin_wave_bc: SpinWaveBoundarySpec = "free"
    magnetostatic_bc: str = "open"
    solver_policy: FemEigenSolverPolicy | None = None
    # Note 0830, eq-k0-forced-residual-torque: "force" linearizes around a relax
    # state that stopped without converging. Diagnostic only; never the default.
    equilibrium_acceptance: str = "certified"
    include_mechanics: bool = False
    equilibrium_mechanics: EquilibriumMechanicalState | None = None
    mechanical_damping_policy: str | None = None
    dynamics: LLG = field(default_factory=LLG)
    method: str | None = None
    basis: BlochBasis | None = None

    def __post_init__(self) -> None:
        if not self.outputs:
            raise ValueError("Eigenmodes requires at least one output")
        if self.method not in (None, "bdmm"):
            raise ValueError("Eigenmodes method must be 'bdmm' or None")
        if self.method == "bdmm":
            if self.basis is None:
                object.__setattr__(self, "basis", BlochBasis())
            elif not isinstance(self.basis, BlochBasis):
                raise TypeError("BDMM basis must be a BlochBasis")
            if self.magnetostatic_bc == "floquet_airbox" and (
                not self.include_demag or self.target != "frequency_window"
                or self.k_sampling is None or self.basis != BlochBasis()
            ):
                raise ValueError(
                    "FEM BDMM with floquet_airbox requires demag, frequency_window, "
                    "a KPath and the complete nodal basis"
                )
            if (self.operator != "full_2x2" or _spin_wave_bc_kind(self.spin_wave_bc) != "floquet"
                    or self.magnetostatic_bc not in ("open", "floquet_airbox")
                    or self.damping_policy != "ignore"
                    or self.equilibrium_source not in ("relax", "provided")
                    or self.equilibrium_acceptance != "certified"
                    or self.normalization != "unit_l2"):
                raise ValueError(
                    "BDMM requires full_2x2, bc='floquet', open or floquet_airbox magnetostatics, unit_l2, "
                    "ignored damping and a certified provided or relaxed equilibrium"
                )
            is_truncated_fdm_basis = self.basis is not None and (
                self.basis.harmonics is not None or self.basis.thickness_modes is not None
            )
            if (self.include_mechanics or self.equilibrium_mechanics is not None
                    or self.mechanical_damping_policy is not None or self.solver_policy is not None
                    or self.bias_field_sweep is not None
                    or (self.mode_tracking is not None and is_truncated_fdm_basis)):
                raise ValueError("BDMM does not accept mechanics, solver overrides or bias sweeps")
        elif self.basis is not None:
            raise ValueError("basis requires method='bdmm'")
        if any(isinstance(output, SaveResponse) for output in self.outputs):
            raise ValueError("Eigenmodes outputs do not support frequency response observables")
        if self.count <= 0:
            raise ValueError("count must be positive")
        if self.operator not in SUPPORTED_EIGEN_OPERATORS:
            supported = ", ".join(sorted(SUPPORTED_EIGEN_OPERATORS))
            raise ValueError(f"operator must be one of: {supported}")
        if self.target not in SUPPORTED_EIGEN_TARGETS:
            supported = ", ".join(sorted(SUPPORTED_EIGEN_TARGETS))
            raise ValueError(f"target must be one of: {supported}")
        if self.target == "nearest":
            if self.method == "bdmm" and self.target_frequency is not None:
                require_non_negative(self.target_frequency, "target_frequency")
            else:
                require_positive(self.target_frequency, "target_frequency")
            if self.frequency_min is not None or self.frequency_max is not None:
                raise ValueError(
                    "frequency_min/frequency_max require target='frequency_window'"
                )
        elif self.target == "frequency_window":
            require_non_negative(self.frequency_min, "frequency_min")
            require_positive(self.frequency_max, "frequency_max")
            if self.frequency_min is not None and self.frequency_max is not None:
                if self.frequency_min >= self.frequency_max:
                    raise ValueError("frequency_min must be less than frequency_max")
            if self.target_frequency is not None:
                require_positive(self.target_frequency, "target_frequency")
        elif self.target_frequency is not None:
            require_positive(self.target_frequency, "target_frequency")
        elif self.frequency_min is not None or self.frequency_max is not None:
            raise ValueError(
                "frequency_min/frequency_max require target='frequency_window'"
            )
        object.__setattr__(
            self,
            "equilibrium_artifact",
            _require_supported_eigen_options(
                damping_policy=self.damping_policy,
                equilibrium_artifact=self.equilibrium_artifact,
                equilibrium_source=self.equilibrium_source,
                normalization=self.normalization,
                operator=self.operator,
            ),
        )
        _serialize_spin_wave_bc(self.spin_wave_bc)
        magnetostatic_bc = require_non_empty(self.magnetostatic_bc, "magnetostatic_bc")
        if magnetostatic_bc not in SUPPORTED_MAGNETOSTATIC_BCS:
            supported = ", ".join(sorted(SUPPORTED_MAGNETOSTATIC_BCS))
            raise ValueError(f"magnetostatic_bc must be one of: {supported}")
        object.__setattr__(self, "magnetostatic_bc", magnetostatic_bc)
        if self.solver_policy is not None and not isinstance(
            self.solver_policy,
            FemEigenSolverPolicy,
        ):
            raise TypeError("solver_policy must be FemEigenSolverPolicy")
        if not isinstance(self.include_mechanics, bool):
            raise TypeError("include_mechanics must be a bool")
        if self.equilibrium_mechanics is not None and not isinstance(
            self.equilibrium_mechanics, EquilibriumMechanicalState
        ):
            raise TypeError("equilibrium_mechanics must be EquilibriumMechanicalState or None")
        if self.mechanical_damping_policy is not None:
            mdp = str(self.mechanical_damping_policy).strip().lower()
            if mdp not in SUPPORTED_EIGEN_DAMPING_POLICIES:
                raise ValueError(
                    f"mechanical_damping_policy must be one of {sorted(SUPPORTED_EIGEN_DAMPING_POLICIES)!r}"
                )
            object.__setattr__(self, "mechanical_damping_policy", mdp)
        if self.equilibrium_acceptance not in {"certified", "force"}:
            raise ValueError("equilibrium_acceptance must be 'certified' or 'force'")
        if self.equilibrium_acceptance == "force" and self.equilibrium_source != "relax":
            raise ValueError(
                "equilibrium_acceptance='force' requires equilibrium_source='relax'"
            )
        if magnetostatic_bc == "periodic_airbox_k0":
            if not self.include_demag:
                raise ValueError("periodic_airbox_k0 requires include_demag=True")
            if _spin_wave_bc_kind(self.spin_wave_bc) != "periodic":
                raise ValueError("periodic_airbox_k0 requires spin_wave_bc='periodic'")
            sampling = coerce_k_sampling(k_sampling=self.k_sampling, legacy_k_vector=self.k_vector)
            if sampling != {"kind": "single", "k_vector": [0.0, 0.0, 0.0]}:
                raise ValueError("periodic_airbox_k0 requires k_vector=(0.0, 0.0, 0.0)")
        if magnetostatic_bc == "open_airbox_k0":
            if not self.include_demag:
                raise ValueError("open_airbox_k0 requires include_demag=True")
            if _spin_wave_bc_kind(self.spin_wave_bc) not in {"free", "surface_anisotropy"}:
                raise ValueError(
                    "open_airbox_k0 requires spin_wave_bc='free' or 'surface_anisotropy'"
                )
            sampling = coerce_k_sampling(k_sampling=self.k_sampling, legacy_k_vector=self.k_vector)
            if sampling != {"kind": "single", "k_vector": [0.0, 0.0, 0.0]}:
                raise ValueError("open_airbox_k0 requires k_vector=(0.0, 0.0, 0.0)")
        # Validate alias / primary representation early to fail loudly.
        sampling = coerce_k_sampling(k_sampling=self.k_sampling, legacy_k_vector=self.k_vector)
        bc_kind = _spin_wave_bc_kind(self.spin_wave_bc)
        # C-5: Fail-closed routing for finite-sample BCs and floquet_airbox consistency.
        if bc_kind in {"free", "pinned", "surface_anisotropy"} and sampling is not None:
            if sampling.get("kind") == "path":
                points = sampling.get("points") or []
                has_nonzero_k = any(
                    any(
                        abs(float(c)) > 0.0
                        for c in (point.get("k_vector") or [0.0, 0.0, 0.0])
                    )
                    for point in points
                    if isinstance(point, dict)
                )
                if has_nonzero_k:
                    raise ValueError(
                        f"spin_wave_bc={bc_kind!r} does not support KPath dispersion sampling; "
                        "use FloquetBC for k != 0 dispersion"
                    )
            k_vec = sampling.get("k_vector", [0.0, 0.0, 0.0])
            if isinstance(k_vec, list) and any(abs(float(c)) > 0.0 for c in k_vec):
                raise ValueError(
                    f"spin_wave_bc={bc_kind!r} requires k_vector == (0.0, 0.0, 0.0); "
                    "use FloquetBC for nonzero wavevectors"
                )
        if magnetostatic_bc == "floquet_airbox":
            if not self.include_demag:
                raise ValueError("floquet_airbox requires include_demag=True")
            if bc_kind != "floquet":
                raise ValueError("floquet_airbox requires spin_wave_bc=FloquetBC(...)")
        if self.mode_tracking is not None and not isinstance(
            self.mode_tracking, (ModeTracking, ParametricModeTracking)
        ):
            raise TypeError(
                "mode_tracking must be ModeTracking, ParametricModeTracking, or None"
            )
        if self.bias_field_sweep is not None:
            if not isinstance(self.bias_field_sweep, BiasFieldSweep):
                raise TypeError("bias_field_sweep must be a BiasFieldSweep")
            if sampling != {"kind": "single", "k_vector": [0.0, 0.0, 0.0]}:
                raise ValueError("bias_field_sweep requires k_sampling at single Gamma")
            if not self.include_demag:
                raise ValueError("bias_field_sweep requires include_demag=True")
            if magnetostatic_bc != "periodic_airbox_k0":
                raise ValueError("bias_field_sweep requires magnetostatic_bc='periodic_airbox_k0'")
            if _spin_wave_bc_kind(self.spin_wave_bc) != "periodic":
                raise ValueError("bias_field_sweep requires spin_wave_bc='periodic'")
            if self.damping_policy != "ignore":
                raise ValueError("bias_field_sweep requires damping_policy='ignore'")

    def to_ir(self) -> dict[str, object]:
        target: dict[str, object]
        if self.target == "nearest":
            target = {"kind": "nearest", "frequency_hz": self.target_frequency}
        elif self.target == "frequency_window":
            target = {
                "kind": "frequency_window",
                "frequency_min_hz": self.frequency_min,
                "frequency_max_hz": self.frequency_max,
            }
        else:
            target = {"kind": "lowest"}

        equilibrium: dict[str, object]
        if self.equilibrium_source == "artifact":
            equilibrium = {
                "kind": "artifact",
                "path": self.equilibrium_artifact,
            }
        elif self.equilibrium_source == "relax":
            equilibrium = {"kind": "relaxed_initial_state"}
        else:
            equilibrium = {"kind": "provided"}

        payload: dict[str, object] = {
            "kind": "eigenmodes",
            "dynamics": self.dynamics.to_ir(),
            "operator": {
                "kind": self.operator if self.basis is None else {"bdmm": self.basis.to_ir()},
                "include_demag": self.include_demag,
            },
            "count": self.count,
            "target": target,
            "equilibrium": equilibrium,
            "k_sampling": coerce_k_sampling(
                k_sampling=self.k_sampling,
                legacy_k_vector=self.k_vector,
            ),
            "normalization": self.normalization,
            "damping_policy": self.damping_policy,
            "spin_wave_bc": _serialize_spin_wave_bc(self.spin_wave_bc),
            "magnetostatic_bc": self.magnetostatic_bc,
            "sampling": {"outputs": [output.to_ir() for output in self.outputs]},
        }
        if self.mode_tracking is not None:
            payload["mode_tracking"] = self.mode_tracking.to_ir()
        if self.bias_field_sweep is not None:
            payload["bias_field_sweep"] = self.bias_field_sweep.to_ir()
        if self.solver_policy is not None:
            payload["solver_policy"] = self.solver_policy.to_ir()
        if self.include_mechanics:
            payload["include_mechanics"] = True
        if self.equilibrium_mechanics is not None:
            payload["equilibrium_mechanics"] = self.equilibrium_mechanics.to_ir()
        if self.mechanical_damping_policy is not None:
            payload["mechanical_damping_policy"] = self.mechanical_damping_policy
        return payload


def _waveguide_object(
    value: object,
    context: str,
    *,
    required: set[str],
    optional: set[str] = frozenset(),
) -> dict[str, object]:
    if not isinstance(value, Mapping):
        raise TypeError(f"{context} must be a mapping")
    payload = dict(value)
    if any(not isinstance(key, str) for key in payload):
        raise TypeError(f"{context} keys must be strings")
    missing = required - set(payload)
    if missing:
        raise ValueError(f"{context} is missing required field(s): {', '.join(sorted(missing))}")
    unknown = set(payload) - required - optional
    if unknown:
        raise ValueError(f"{context} has unsupported field(s): {', '.join(sorted(unknown))}")
    return payload


def _waveguide_sequence(value: object, context: str) -> list[object]:
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes, bytearray)):
        raise TypeError(f"{context} must be a sequence")
    return list(value)


def _waveguide_float_vector(value: object, length: int, context: str) -> list[float]:
    entries = _waveguide_sequence(value, context)
    if len(entries) != length:
        raise ValueError(f"{context} must contain exactly {length} values")
    output: list[float] = []
    for index, entry in enumerate(entries):
        number = parse_finite_float(entry, f"{context}[{index}]")
        assert number is not None
        output.append(number)
    return output


def _waveguide_u64(value: object, context: str) -> int:
    number = parse_integer(value, context, minimum=0)
    assert number is not None
    if number > 0xFFFF_FFFF_FFFF_FFFF:
        raise ValueError(f"{context} must fit in the u64 range")
    return number


def _waveguide_id(value: object, context: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{context} must be a non-empty string")
    return value


def _validate_waveguide_frame(frame: Mapping[str, Sequence[float]]) -> None:
    """Match the right-handed orthonormal frame contract in ProblemIR."""
    axes = []
    for name in ("e_u", "e_v", "axis_unit"):
        axis = frame[name]
        length = math.hypot(*axis)
        if abs(length - 1.0) > 1e-12:
            raise ValueError(f"waveguide.frame.{name} must be a unit vector")
        axes.append(tuple(value / length for value in axis))
    u, v, axis = axes
    for a, b in ((u, v), (u, axis), (v, axis)):
        if abs(math.fsum(x * y for x, y in zip(a, b))) > 1e-12:
            raise ValueError("waveguide.frame axes must be orthogonal")
    cross = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
    if abs(math.fsum(x * y for x, y in zip(cross, axis)) - 1.0) > 1e-12:
        raise ValueError("waveguide.frame must be right-handed")


def _normalize_waveguide_request(value: object) -> dict[str, object]:
    """Validate and copy the strict cross-section waveguide request wire shape."""
    request = _waveguide_object(
        value,
        "waveguide",
        required={"frame", "cross_section_mesh", "k_vector_rad_per_m", "reference_m_xyz"},
        optional={"magnetostatic_bc", "action_target_j_s_per_m"},
    )

    raw_frame = _waveguide_object(
        request["frame"],
        "waveguide.frame",
        required={"origin_m", "e_u", "e_v", "axis_unit"},
    )
    frame = {
        key: _waveguide_float_vector(raw_frame[key], 3, f"waveguide.frame.{key}")
        for key in ("origin_m", "e_u", "e_v", "axis_unit")
    }
    _validate_waveguide_frame(frame)

    raw_mesh = _waveguide_object(
        request["cross_section_mesh"],
        "waveguide.cross_section_mesh",
        required={"schema", "nodes_uv_m", "triangles", "edges", "regions", "boundary_components"},
    )
    if raw_mesh["schema"] != "fullmag.waveguide-cross-section-mesh.v1":
        raise ValueError("waveguide.cross_section_mesh.schema is unsupported")
    nodes_raw = _waveguide_sequence(raw_mesh["nodes_uv_m"], "waveguide.cross_section_mesh.nodes_uv_m")
    if not nodes_raw:
        raise ValueError("waveguide.cross_section_mesh.nodes_uv_m must not be empty")
    nodes = [
        _waveguide_float_vector(node, 2, f"waveguide.cross_section_mesh.nodes_uv_m[{index}]")
        for index, node in enumerate(nodes_raw)
    ]

    triangles_raw = _waveguide_sequence(raw_mesh["triangles"], "waveguide.cross_section_mesh.triangles")
    if not triangles_raw:
        raise ValueError("waveguide.cross_section_mesh.triangles must not be empty")
    triangles: list[dict[str, object]] = []
    magnetic_region_ids: set[str] = set()
    for index, raw_triangle in enumerate(triangles_raw):
        context = f"waveguide.cross_section_mesh.triangles[{index}]"
        triangle = _waveguide_object(raw_triangle, context, required={"nodes", "region_id"})
        triangle_nodes = _waveguide_sequence(triangle["nodes"], f"{context}.nodes")
        if len(triangle_nodes) != 3:
            raise ValueError(f"{context}.nodes must contain exactly 3 indices")
        node_ids = [_waveguide_u64(node, f"{context}.nodes[{i}]") for i, node in enumerate(triangle_nodes)]
        if any(node >= len(nodes) for node in node_ids):
            raise ValueError(f"{context}.nodes contains an out-of-range index")
        region_id = _waveguide_id(triangle["region_id"], f"{context}.region_id")
        triangles.append({"nodes": node_ids, "region_id": region_id})

    edges_raw = _waveguide_sequence(raw_mesh["edges"], "waveguide.cross_section_mesh.edges")
    if not edges_raw:
        raise ValueError("waveguide.cross_section_mesh.edges must not be empty")
    edges: list[dict[str, object]] = []
    for index, raw_edge in enumerate(edges_raw):
        context = f"waveguide.cross_section_mesh.edges[{index}]"
        edge = _waveguide_object(raw_edge, context, required={"nodes", "incidences"})
        edge_nodes = _waveguide_sequence(edge["nodes"], f"{context}.nodes")
        if len(edge_nodes) != 2:
            raise ValueError(f"{context}.nodes must contain exactly 2 indices")
        node_ids = [_waveguide_u64(node, f"{context}.nodes[{i}]") for i, node in enumerate(edge_nodes)]
        if any(node >= len(nodes) for node in node_ids):
            raise ValueError(f"{context}.nodes contains an out-of-range index")
        incidences_raw = _waveguide_sequence(edge["incidences"], f"{context}.incidences")
        incidences: list[dict[str, int]] = []
        for incidence_index, raw_incidence in enumerate(incidences_raw):
            incidence_context = f"{context}.incidences[{incidence_index}]"
            incidence = _waveguide_object(
                raw_incidence,
                incidence_context,
                required={"triangle_index", "local_edge_index"},
            )
            triangle_index = _waveguide_u64(
                incidence["triangle_index"], f"{incidence_context}.triangle_index"
            )
            local_edge_index = _waveguide_u64(
                incidence["local_edge_index"], f"{incidence_context}.local_edge_index"
            )
            if triangle_index >= len(triangles) or local_edge_index > 2:
                raise ValueError(f"{incidence_context} has an out-of-range index")
            incidences.append({"triangle_index": triangle_index, "local_edge_index": local_edge_index})
        edges.append({"nodes": node_ids, "incidences": incidences})

    regions_raw = _waveguide_sequence(raw_mesh["regions"], "waveguide.cross_section_mesh.regions")
    if not regions_raw:
        raise ValueError("waveguide.cross_section_mesh.regions must not be empty")
    regions: list[dict[str, str]] = []
    region_ids: set[str] = set()
    for index, raw_region in enumerate(regions_raw):
        context = f"waveguide.cross_section_mesh.regions[{index}]"
        if not isinstance(raw_region, Mapping):
            raise TypeError(f"{context} must be a mapping")
        kind = raw_region.get("kind")
        if kind == "magnetic":
            region = _waveguide_object(
                raw_region,
                context,
                required={"kind", "region_id", "object_id", "material_id"},
            )
            magnetic_region_ids.add(_waveguide_id(region["region_id"], f"{context}.region_id"))
            normalized_region = {
                "kind": "magnetic",
                "region_id": _waveguide_id(region["region_id"], f"{context}.region_id"),
                "object_id": _waveguide_id(region["object_id"], f"{context}.object_id"),
                "material_id": _waveguide_id(region["material_id"], f"{context}.material_id"),
            }
        elif kind == "air":
            region = _waveguide_object(
                raw_region,
                context,
                required={"kind", "region_id", "object_id"},
            )
            normalized_region = {
                "kind": "air",
                "region_id": _waveguide_id(region["region_id"], f"{context}.region_id"),
                "object_id": _waveguide_id(region["object_id"], f"{context}.object_id"),
            }
        else:
            raise ValueError(f"{context}.kind must be 'magnetic' or 'air'")
        if normalized_region["region_id"] in region_ids:
            raise ValueError("waveguide.cross_section_mesh region ids must be unique")
        region_ids.add(normalized_region["region_id"])
        regions.append(normalized_region)
    if not magnetic_region_ids:
        raise ValueError("waveguide.cross_section_mesh must declare a magnetic region")
    if any(triangle["region_id"] not in region_ids for triangle in triangles):
        raise ValueError("waveguide.cross_section_mesh.triangles references an unknown region_id")
    magnetic_nodes = {
        node
        for triangle in triangles
        if triangle["region_id"] in magnetic_region_ids
        for node in triangle["nodes"]
    }
    if not magnetic_nodes:
        raise ValueError("waveguide.cross_section_mesh magnetic regions contain no nodes")

    boundary_raw = _waveguide_sequence(
        raw_mesh["boundary_components"], "waveguide.cross_section_mesh.boundary_components"
    )
    if not boundary_raw:
        raise ValueError("waveguide.cross_section_mesh.boundary_components must not be empty")
    boundaries: list[dict[str, object]] = []
    boundary_ids: set[str] = set()
    for index, raw_boundary in enumerate(boundary_raw):
        context = f"waveguide.cross_section_mesh.boundary_components[{index}]"
        boundary = _waveguide_object(
            raw_boundary,
            context,
            required={"boundary_component_id", "region_id", "loop_kind", "half_edges"},
        )
        loop_kind = boundary["loop_kind"]
        if loop_kind not in {"outer", "hole"}:
            raise ValueError(f"{context}.loop_kind must be 'outer' or 'hole'")
        half_edges_raw = _waveguide_sequence(boundary["half_edges"], f"{context}.half_edges")
        half_edges: list[dict[str, int]] = []
        for half_index, raw_half_edge in enumerate(half_edges_raw):
            half_context = f"{context}.half_edges[{half_index}]"
            half_edge = _waveguide_object(
                raw_half_edge,
                half_context,
                required={"triangle_index", "local_edge_index"},
            )
            triangle_index = _waveguide_u64(half_edge["triangle_index"], f"{half_context}.triangle_index")
            local_edge_index = _waveguide_u64(half_edge["local_edge_index"], f"{half_context}.local_edge_index")
            if triangle_index >= len(triangles) or local_edge_index > 2:
                raise ValueError(f"{half_context} has an out-of-range index")
            half_edges.append({"triangle_index": triangle_index, "local_edge_index": local_edge_index})
        boundary_id = _waveguide_id(boundary["boundary_component_id"], f"{context}.boundary_component_id")
        if boundary_id in boundary_ids:
            raise ValueError("waveguide.cross_section_mesh boundary component ids must be unique")
        boundary_ids.add(boundary_id)
        region_id = _waveguide_id(boundary["region_id"], f"{context}.region_id")
        if region_id not in region_ids:
            raise ValueError(f"{context}.region_id references an unknown region")
        boundaries.append({
            "boundary_component_id": boundary_id,
            "region_id": region_id,
            "loop_kind": loop_kind,
            "half_edges": half_edges,
        })

    normalized_mesh: dict[str, object] = {
        "schema": "fullmag.waveguide-cross-section-mesh.v1",
        "nodes_uv_m": nodes,
        "triangles": triangles,
        "edges": edges,
        "regions": regions,
        "boundary_components": boundaries,
    }
    k_vector = _waveguide_float_vector(
        request["k_vector_rad_per_m"], 3, "waveguide.k_vector_rad_per_m"
    )
    _project_waveguide_axial_vector(k_vector, frame["axis_unit"], "waveguide.k_vector_rad_per_m")
    reference_raw = _waveguide_sequence(request["reference_m_xyz"], "waveguide.reference_m_xyz")
    if len(reference_raw) != len(nodes):
        raise ValueError("waveguide.reference_m_xyz must contain one vector per cross-section node")
    reference = [
        _waveguide_float_vector(vector, 3, f"waveguide.reference_m_xyz[{index}]")
        for index, vector in enumerate(reference_raw)
    ]
    for node_index, vector in enumerate(reference):
        if node_index in magnetic_nodes:
            magnitude = math.hypot(*vector)
            if not math.isclose(magnitude, 1.0, rel_tol=1e-12, abs_tol=1e-12):
                raise ValueError(
                    f"waveguide.reference_m_xyz[{node_index}] must be a unit magnetic vector"
                )
        elif any(component != 0.0 for component in vector):
            raise ValueError(
                f"waveguide.reference_m_xyz[{node_index}] must be zero at air nodes"
            )

    normalized: dict[str, object] = {
        "frame": frame,
        "cross_section_mesh": normalized_mesh,
        "k_vector_rad_per_m": k_vector,
        "reference_m_xyz": reference,
    }
    raw_bc = request.get("magnetostatic_bc")
    if raw_bc is not None:
        bc = _waveguide_object(
            raw_bc,
            "waveguide.magnetostatic_bc",
            required={"kind", "boundary_component_ids"},
        )
        if bc["kind"] != "finite_air_cross_section_dirichlet":
            raise ValueError("waveguide.magnetostatic_bc.kind is unsupported")
        boundary_component_ids_raw = _waveguide_sequence(
            bc["boundary_component_ids"],
            "waveguide.magnetostatic_bc.boundary_component_ids",
        )
        boundary_component_ids = [
            _waveguide_id(item, f"waveguide.magnetostatic_bc.boundary_component_ids[{index}]")
            for index, item in enumerate(boundary_component_ids_raw)
        ]
        if not boundary_component_ids or len(set(boundary_component_ids)) != len(boundary_component_ids):
            raise ValueError("waveguide.magnetostatic_bc requires nonempty, unique boundary component ids")
        if any(item not in boundary_ids for item in boundary_component_ids):
            raise ValueError("waveguide.magnetostatic_bc references an unknown boundary component")
        outer_air_ids = {
            boundary["boundary_component_id"]
            for boundary in boundaries
            if boundary["loop_kind"] == "outer" and boundary["region_id"] not in magnetic_region_ids
        }
        if any(item not in outer_air_ids for item in boundary_component_ids):
            raise ValueError("waveguide.magnetostatic_bc requires outer air contours")
        normalized["magnetostatic_bc"] = {
            "kind": "finite_air_cross_section_dirichlet",
            "boundary_component_ids": boundary_component_ids,
        }
    raw_action = request.get("action_target_j_s_per_m")
    if raw_action is not None:
        action = parse_finite_float(
            raw_action,
            "waveguide.action_target_j_s_per_m",
            positive=True,
        )
        assert action is not None
        normalized["action_target_j_s_per_m"] = action

    return normalized


@dataclass(frozen=True, slots=True)
class WaveguideOrbit:
    """Strict authoring request for a 2.5D nonlinear waveguide orbit."""

    frame: Mapping[str, object]
    cross_section_mesh: Mapping[str, object]
    k_vector_rad_per_m: Annotated[
        Sequence[float],
        ParamMeta(unit="rad/m", control="expression"),
    ]
    reference_m_xyz: Annotated[
        Sequence[Sequence[float]],
        ParamMeta(control="expression"),
    ]
    magnetostatic_bc: Annotated[
        Mapping[str, object] | None,
        ParamMeta(control="expression"),
    ] = None
    action_target_j_s_per_m: Annotated[
        float | None,
        ParamMeta(unit="J*s/m", min=0.0, exclusive_min=True, control="scientific_number"),
    ] = None

    def __post_init__(self) -> None:
        request: dict[str, object] = {
            "frame": self.frame,
            "cross_section_mesh": self.cross_section_mesh,
            "k_vector_rad_per_m": self.k_vector_rad_per_m,
            "reference_m_xyz": self.reference_m_xyz,
        }
        if self.magnetostatic_bc is not None:
            request["magnetostatic_bc"] = self.magnetostatic_bc
        if self.action_target_j_s_per_m is not None:
            request["action_target_j_s_per_m"] = self.action_target_j_s_per_m
        normalized = _normalize_waveguide_request(request)
        object.__setattr__(self, "frame", normalized["frame"])
        object.__setattr__(self, "cross_section_mesh", normalized["cross_section_mesh"])
        object.__setattr__(self, "k_vector_rad_per_m", normalized["k_vector_rad_per_m"])
        object.__setattr__(self, "reference_m_xyz", normalized["reference_m_xyz"])
        object.__setattr__(self, "magnetostatic_bc", normalized.get("magnetostatic_bc"))
        object.__setattr__(
            self,
            "action_target_j_s_per_m",
            normalized.get("action_target_j_s_per_m"),
        )

    def to_ir(self) -> dict[str, object]:
        request: dict[str, object] = {
            "frame": self.frame,
            "cross_section_mesh": self.cross_section_mesh,
            "k_vector_rad_per_m": self.k_vector_rad_per_m,
            "reference_m_xyz": self.reference_m_xyz,
        }
        if self.magnetostatic_bc is not None:
            request["magnetostatic_bc"] = self.magnetostatic_bc
        if self.action_target_j_s_per_m is not None:
            request["action_target_j_s_per_m"] = self.action_target_j_s_per_m
        return _normalize_waveguide_request(request)


@dataclass(frozen=True, slots=True)
class PalcContinuationPolicy:
    """Pseudo-arclength continuation and Newton controls for nonlinear stages."""

    initial_arc_step: Annotated[
        float, ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number")
    ] = 0.01
    min_arc_step: Annotated[
        float, ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number")
    ] = 1e-5
    max_arc_step: Annotated[
        float, ParamMeta(unit="1", min=0.0, exclusive_min=True, max=2.0, control="scientific_number")
    ] = 0.05
    max_steps: Annotated[
        int, ParamMeta(unit="1", min=1.0, max=10000.0, control="integer")
    ] = 160
    newton_rtol: Annotated[
        float, ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number")
    ] = 1e-10
    max_newton_iterations: Annotated[
        int, ParamMeta(unit="1", min=1.0, max=200.0, control="integer")
    ] = 20

    def __post_init__(self) -> None:
        initial = parse_finite_float(
            self.initial_arc_step, "continuation.initial_arc_step", positive=True
        )
        minimum = parse_finite_float(
            self.min_arc_step, "continuation.min_arc_step", positive=True
        )
        maximum = parse_finite_float(
            self.max_arc_step, "continuation.max_arc_step", positive=True
        )
        assert initial is not None and minimum is not None and maximum is not None
        if maximum > 2.0 or not minimum <= initial <= maximum:
            raise ValueError(
                "continuation steps must satisfy 0 < min_arc_step <= "
                "initial_arc_step <= max_arc_step <= 2"
            )
        object.__setattr__(self, "initial_arc_step", initial)
        object.__setattr__(self, "min_arc_step", minimum)
        object.__setattr__(self, "max_arc_step", maximum)

        max_steps = parse_integer(
            self.max_steps, "continuation.max_steps", minimum=1
        )
        max_newton_iterations = parse_integer(
            self.max_newton_iterations,
            "continuation.max_newton_iterations",
            minimum=1,
        )
        assert max_steps is not None and max_newton_iterations is not None
        if max_steps > 10_000:
            raise ValueError("continuation.max_steps must be at most 10000")
        if max_newton_iterations > 200:
            raise ValueError(
                "continuation.max_newton_iterations must be at most 200"
            )
        object.__setattr__(self, "max_steps", max_steps)
        object.__setattr__(self, "max_newton_iterations", max_newton_iterations)

        newton_rtol = parse_finite_float(
            self.newton_rtol, "continuation.newton_rtol", positive=True
        )
        assert newton_rtol is not None
        if newton_rtol >= 1.0:
            raise ValueError("continuation.newton_rtol must be in (0, 1)")
        object.__setattr__(self, "newton_rtol", newton_rtol)

    def to_ir(self) -> dict[str, object]:
        return {
            "initial_arc_step": self.initial_arc_step,
            "min_arc_step": self.min_arc_step,
            "max_arc_step": self.max_arc_step,
            "max_steps": self.max_steps,
            "newton_rtol": self.newton_rtol,
            "max_newton_iterations": self.max_newton_iterations,
        }


def _normalize_driven_field_vector(
    value: object,
    field_name: str,
) -> tuple[float, float, float]:
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes, Mapping)):
        raise TypeError(f"{field_name} must be a sequence of 3 finite real values")
    try:
        components = tuple(value)  # type: ignore[arg-type]
    except TypeError as exc:
        raise TypeError(
            f"{field_name} must be a sequence of 3 finite real values"
        ) from exc
    if len(components) != 3:
        raise ValueError(f"{field_name} must contain exactly 3 values")
    normalized = tuple(
        parse_finite_float(component, f"{field_name}[{index}]")
        for index, component in enumerate(components)
    )
    assert all(component is not None for component in normalized)
    return (normalized[0], normalized[1], normalized[2])  # type: ignore[return-value]


def _normalize_orbit_controls(
    study: NonlinearFrequencyResponse | NonlinearDispersion | NonlinearAutoOscillator,
) -> None:
    """Resolve the same minimum grids as the native v1 solvers before allocation."""
    def count(value: object, name: str, minimum: int) -> int:
        result = parse_integer(value, name, minimum=minimum)
        assert result is not None
        if result > 0xFFFF_FFFF:
            raise ValueError(f"{name} must fit in the u32 range")
        return result

    harmonics = count(study.harmonics, "harmonics", 1)
    object.__setattr__(study, "harmonics", harmonics)
    projection = max(8 * harmonics + 1, 64)
    if study.phase_samples is not None:
        projection = count(study.phase_samples, "phase_samples", 4 * harmonics + 1)
        object.__setattr__(study, "phase_samples", projection)
    minimum_validation = 2 * projection + 1
    if minimum_validation > 0xFFFF_FFFF:
        raise ValueError("the required validation_samples count exceeds the native u32 range")
    if study.validation_samples is not None:
        validation = count(study.validation_samples, "validation_samples", minimum_validation)
        object.__setattr__(study, "validation_samples", validation)
    output = count(study.output_phase_count, "output_phase_count", 2 * harmonics + 1)
    object.__setattr__(study, "output_phase_count", output)
    tolerance = parse_finite_float(study.llg_residual_rtol, "llg_residual_rtol", positive=True)
    assert tolerance is not None
    if tolerance >= 1.0:
        raise ValueError("llg_residual_rtol must be in (0, 1)")
    object.__setattr__(study, "llg_residual_rtol", tolerance)
    if not isinstance(study.dynamics, LLG):
        raise TypeError("dynamics must be an LLG instance")


@dataclass(frozen=True, slots=True)
class NonlinearFrequencyResponse:
    """Forced nonlinear periodic response with pseudo-arclength continuation."""

    frequency_start_hz: Annotated[
        float,
        ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
    ]
    frequency_stop_hz: Annotated[
        float,
        ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
    ]
    excitation_field_a_per_m: Annotated[
        tuple[float, float, float],
        ParamMeta(unit="A/m", control="expression"),
    ]
    excitation_quadrature_field_a_per_m: Annotated[
        tuple[float, float, float] | None,
        ParamMeta(unit="A/m", control="expression"),
    ] = None
    excitation_phase_rad: Annotated[
        float, ParamMeta(unit="rad", control="scientific_number")
    ] = 0.0
    continuation: Annotated[
        PalcContinuationPolicy | Mapping[str, object] | None,
        ParamMeta(control="expression"),
    ] = None
    dynamics: LLG = field(default_factory=LLG)
    harmonics: int = 5
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8

    def __post_init__(self) -> None:
        frequency_start = parse_finite_float(
            self.frequency_start_hz, "frequency_start_hz", positive=True
        )
        frequency_stop = parse_finite_float(
            self.frequency_stop_hz, "frequency_stop_hz", positive=True
        )
        assert frequency_start is not None and frequency_stop is not None
        angular_start = frequency_start * math.tau
        angular_stop = frequency_stop * math.tau
        if not math.isfinite(angular_start) or not math.isfinite(angular_stop):
            raise ValueError(
                "frequency endpoints must remain representable after conversion to rad/s"
            )
        if angular_start == angular_stop:
            raise ValueError("frequency_start_hz and frequency_stop_hz must differ in rad/s")
        object.__setattr__(self, "frequency_start_hz", frequency_start)
        object.__setattr__(self, "frequency_stop_hz", frequency_stop)

        excitation = _normalize_driven_field_vector(
            self.excitation_field_a_per_m, "excitation_field_a_per_m"
        )
        object.__setattr__(self, "excitation_field_a_per_m", excitation)

        quadrature = (
            (0.0, 0.0, 0.0)
            if self.excitation_quadrature_field_a_per_m is None
            else _normalize_driven_field_vector(
                self.excitation_quadrature_field_a_per_m,
                "excitation_quadrature_field_a_per_m",
            )
        )
        object.__setattr__(self, "excitation_quadrature_field_a_per_m", quadrature)
        if math.hypot(*excitation, *quadrature) == 0.0:
            raise ValueError(
                "cosine and quadrature excitation fields must not both be zero"
            )

        phase = parse_finite_float(self.excitation_phase_rad, "excitation_phase_rad")
        assert phase is not None
        object.__setattr__(self, "excitation_phase_rad", phase)

        continuation = self.continuation
        if continuation is None:
            normalized_continuation = PalcContinuationPolicy()
        elif isinstance(continuation, PalcContinuationPolicy):
            normalized_continuation = continuation
        elif isinstance(continuation, Mapping):
            allowed = {
                "initial_arc_step",
                "min_arc_step",
                "max_arc_step",
                "max_steps",
                "newton_rtol",
                "max_newton_iterations",
            }
            unknown = set(continuation) - allowed
            if unknown:
                raise ValueError(
                    "continuation contains unsupported fields: "
                    + ", ".join(sorted(str(key) for key in unknown))
                )
            normalized_continuation = PalcContinuationPolicy(**continuation)
        else:
            raise TypeError(
                "continuation must be a PalcContinuationPolicy, mapping, or None"
            )
        object.__setattr__(self, "continuation", normalized_continuation)

        _normalize_orbit_controls(self)

    def to_ir(self) -> dict[str, object]:
        continuation = self.continuation
        assert isinstance(continuation, PalcContinuationPolicy)
        quadrature = self.excitation_quadrature_field_a_per_m
        assert quadrature is not None
        payload: dict[str, object] = {
            "kind": "nonlinear_dispersion",
            "dynamics": self.dynamics.to_ir(),
            "method": "hbm_s2",
            "regime": "driven_frc",
            "harmonics": self.harmonics,
            "output_phase_count": self.output_phase_count,
            "llg_residual_rtol": self.llg_residual_rtol,
            "driven_response": {
                "frequency_start_hz": self.frequency_start_hz,
                "frequency_stop_hz": self.frequency_stop_hz,
                "excitation_field_a_per_m": list(self.excitation_field_a_per_m),
                "excitation_quadrature_field_a_per_m": list(quadrature),
                "excitation_phase_rad": self.excitation_phase_rad,
                "continuation": continuation.to_ir(),
            },
            "sampling": {"outputs": []},
        }
        if self.phase_samples is not None:
            payload["phase_samples"] = self.phase_samples
        if self.validation_samples is not None:
            payload["validation_samples"] = self.validation_samples
        return payload


def _normalize_floquet_arc_step_selector(
    value: object,
) -> Literal["last", "all"] | tuple[int, ...]:
    if isinstance(value, str):
        if value not in {"last", "all"}:
            raise ValueError("arc_step_selector must be 'last', 'all', or ascending u64 indices")
        return value  # type: ignore[return-value]
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes, Mapping)):
        raise TypeError("arc_step_selector must be 'last', 'all', or a sequence of u64 indices")
    indices = tuple(value)
    if not indices:
        raise ValueError("arc_step_selector index sequence must not be empty")
    normalized: list[int] = []
    previous = -1
    for index, raw_value in enumerate(indices):
        step = parse_integer(raw_value, f"arc_step_selector[{index}]", minimum=0)
        assert step is not None
        if step > 0xFFFF_FFFF_FFFF_FFFF:
            raise ValueError("arc_step_selector indices must fit in the u64 range")
        if step <= previous:
            raise ValueError("arc_step_selector indices must be distinct and ascending")
        normalized.append(step)
        previous = step
    return tuple(normalized)


def _normalize_floquet_modulation_q_grid(
    value: object,
) -> tuple[tuple[float, float, float], ...]:
    if not isinstance(value, Sequence) or isinstance(value, (str, bytes, Mapping)):
        raise TypeError("modulation_q_grid must be a non-empty sequence of finite 3-vectors")
    vectors = tuple(value)
    if not vectors:
        raise ValueError("modulation_q_grid must not be empty")
    return tuple(
        _normalize_driven_field_vector(vector, f"modulation_q_grid[{index}]")
        for index, vector in enumerate(vectors)
    )


def _project_waveguide_axial_vector(
    vector: Sequence[float], axis: Sequence[float], context: str
) -> float:
    """Project a finite global vector onto a validated waveguide axis."""
    axis_scale = max(abs(value) for value in axis)
    if not math.isfinite(axis_scale) or axis_scale == 0.0:
        raise ValueError("waveguide.frame.axis_unit must be finite and nonzero")
    scaled_axis = tuple(value / axis_scale for value in axis)
    axis_norm = math.hypot(*scaled_axis)
    if not math.isfinite(axis_norm) or axis_norm == 0.0:
        raise ValueError("waveguide.frame.axis_unit must be finite and nonzero")
    unit_axis = tuple(value / axis_norm for value in scaled_axis)

    vector_scale = max(abs(value) for value in vector)
    if vector_scale == 0.0:
        return 0.0
    scaled_vector = tuple(value / vector_scale for value in vector)
    projection = math.fsum(value * axis_value for value, axis_value in zip(scaled_vector, unit_axis))
    residual = tuple(value - projection * axis_value for value, axis_value in zip(scaled_vector, unit_axis))
    vector_norm = math.hypot(*scaled_vector)
    relative_error = math.hypot(*residual) / vector_norm
    if not math.isfinite(relative_error) or relative_error > 1e-12:
        raise ValueError(f"{context} must be axial to the TW waveguide frame axis")
    axial = vector_scale * projection
    if not math.isfinite(axial):
        raise ValueError(f"{context} axial projection is not finite")
    return axial


def _validate_floquet_waveguide_q_grid(
    q_grid: Sequence[Sequence[float]], waveguide: Mapping[str, object]
) -> None:
    frame = waveguide["frame"]
    assert isinstance(frame, Mapping)
    axis = frame["axis_unit"]
    assert isinstance(axis, Sequence)
    carrier = waveguide["k_vector_rad_per_m"]
    assert isinstance(carrier, Sequence)
    carrier_k = _project_waveguide_axial_vector(
        carrier, axis, "waveguide.k_vector_rad_per_m"
    )
    if carrier_k == 0.0:
        raise ValueError(
            "TW Bloch Floquet stability requires a nonzero carrier wave number k0"
        )
    for index, q_vector in enumerate(q_grid):
        _project_waveguide_axial_vector(
            q_vector, axis, f"modulation_q_grid[{index}]"
        )


@dataclass(frozen=True, slots=True)
class FloquetStability:
    """Linear stability spectrum of a previously authored periodic orbit."""

    orbit_stage_id: str
    orbit_method: Literal["hbm_s2", "tw_bloch_s2"] | None = field(
        default=None, kw_only=True
    )
    dynamics: LLG = field(default_factory=LLG)
    arc_step_selector: Literal["last", "all"] | Sequence[int] = "last"
    modulation_q_grid: Sequence[Sequence[float]] = ((0.0, 0.0, 0.0),)
    hill_harmonics: int = 5
    num_exponents: int = 12
    goldstone_multiplier_tol: float = 1e-6

    def __post_init__(self) -> None:
        if not isinstance(self.orbit_stage_id, str):
            raise TypeError("orbit_stage_id must be a non-empty string")
        object.__setattr__(self, "orbit_stage_id", require_non_empty(self.orbit_stage_id, "orbit_stage_id"))
        object.__setattr__(
            self,
            "arc_step_selector",
            _normalize_floquet_arc_step_selector(self.arc_step_selector),
        )
        object.__setattr__(
            self,
            "modulation_q_grid",
            _normalize_floquet_modulation_q_grid(self.modulation_q_grid),
        )
        if len(set(self.modulation_q_grid)) != len(self.modulation_q_grid):
            raise ValueError("modulation_q_grid must contain distinct Bloch sectors")
        if self.orbit_method not in (None, "hbm_s2", "tw_bloch_s2"):
            raise ValueError("orbit_method must be 'hbm_s2' or 'tw_bloch_s2'")
        if any(value != 0.0 for vector in self.modulation_q_grid for value in vector) and self.orbit_method not in (
            "hbm_s2",
            "tw_bloch_s2",
        ):
            raise ValueError(
                "nonzero modulation_q_grid requires an explicitly pinned hbm_s2 or tw_bloch_s2 source orbit"
            )

        hill_harmonics = parse_integer(self.hill_harmonics, "hill_harmonics", minimum=1)
        assert hill_harmonics is not None
        if hill_harmonics > 31:
            raise ValueError("hill_harmonics must be in [1, 31]")
        object.__setattr__(self, "hill_harmonics", hill_harmonics)

        num_exponents = parse_integer(self.num_exponents, "num_exponents", minimum=1)
        assert num_exponents is not None
        if num_exponents > 256:
            raise ValueError("num_exponents must be in [1, 256]")
        object.__setattr__(self, "num_exponents", num_exponents)

        tolerance = parse_finite_float(
            self.goldstone_multiplier_tol,
            "goldstone_multiplier_tol",
            positive=True,
        )
        assert tolerance is not None
        if tolerance > 1e-2:
            raise ValueError("goldstone_multiplier_tol must be in (0, 1e-2]")
        object.__setattr__(self, "goldstone_multiplier_tol", tolerance)
        if not isinstance(self.dynamics, LLG):
            raise TypeError("dynamics must be an LLG instance")

    def to_ir(self) -> dict[str, object]:
        selector = self.arc_step_selector
        payload: dict[str, object] = {
            "kind": "floquet_stability",
            "dynamics": self.dynamics.to_ir(),
            "orbit_stage_id": self.orbit_stage_id,
            "arc_step_selector": list(selector) if not isinstance(selector, str) else selector,
            "modulation_q_grid": [list(vector) for vector in self.modulation_q_grid],
            "hill_harmonics": self.hill_harmonics,
            "num_exponents": self.num_exponents,
            "goldstone_multiplier_tol": self.goldstone_multiplier_tol,
            "sampling": {"outputs": []},
        }
        if self.orbit_method == "tw_bloch_s2" or any(
            value != 0.0 for vector in self.modulation_q_grid for value in vector
        ):
            payload["orbit_method"] = self.orbit_method
        return payload


@dataclass(frozen=True, slots=True)
class DispersiveNep:
    """Magnetoelastic nonlinear eigenproblem around an authored equilibrium."""

    frequency_min_hz: float
    frequency_max_hz: float
    equilibrium_source: Literal["provided", "relax"] = "relax"
    dynamics: LLG = field(default_factory=LLG)
    k_vector: Sequence[float] = (0.0, 0.0, 0.0)
    provider: Literal["finite_elastic_slab"] = "finite_elastic_slab"
    engine: Literal["auto", "slepc_real_eps_rational"] = "auto"
    max_candidates: int = 24
    backward_error_tol: float = 1e-8
    min_magnetic_participation: float = 1e-8

    def __post_init__(self) -> None:
        frequency_min = parse_finite_float(
            self.frequency_min_hz, "frequency_min_hz", positive=True
        )
        frequency_max = parse_finite_float(
            self.frequency_max_hz, "frequency_max_hz", positive=True
        )
        assert frequency_min is not None and frequency_max is not None
        if frequency_min >= frequency_max:
            raise ValueError("frequency_min_hz must be less than frequency_max_hz")
        omega_min = frequency_min * math.tau
        omega_max = frequency_max * math.tau
        if not (omega_min < omega_max and math.isfinite(omega_max)):
            raise ValueError("frequency endpoints must remain finite and distinct after conversion to rad/s")
        object.__setattr__(self, "frequency_min_hz", frequency_min)
        object.__setattr__(self, "frequency_max_hz", frequency_max)

        source = self.equilibrium_source
        if source not in {"provided", "relax"}:
            raise ValueError("equilibrium_source must be 'provided' or 'relax'")

        k_vector = _normalize_finite_vec3(self.k_vector, "k_vector")
        object.__setattr__(self, "k_vector", k_vector)

        if self.provider != "finite_elastic_slab":
            raise ValueError("provider must be 'finite_elastic_slab'")
        if self.engine not in {"auto", "slepc_real_eps_rational"}:
            raise ValueError("engine must be 'auto' or 'slepc_real_eps_rational'")

        max_candidates = parse_integer(self.max_candidates, "max_candidates", minimum=1)
        assert max_candidates is not None
        if max_candidates > 256:
            raise ValueError("max_candidates must be in [1, 256]")
        object.__setattr__(self, "max_candidates", max_candidates)

        backward_error_tol = parse_finite_float(
            self.backward_error_tol, "backward_error_tol", positive=True
        )
        assert backward_error_tol is not None
        if backward_error_tol > 1e-3:
            raise ValueError("backward_error_tol must be in (0, 1e-3]")
        object.__setattr__(self, "backward_error_tol", backward_error_tol)

        participation = parse_finite_float(
            self.min_magnetic_participation,
            "min_magnetic_participation",
            positive=True,
        )
        assert participation is not None
        if participation > 1.0:
            raise ValueError("min_magnetic_participation must be in (0, 1]")
        object.__setattr__(self, "min_magnetic_participation", participation)
        if not isinstance(self.dynamics, LLG):
            raise TypeError("dynamics must be an LLG instance")

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "dispersive_nep",
            "dynamics": self.dynamics.to_ir(),
            "equilibrium_source": self.equilibrium_source,
            "frequency_min_hz": self.frequency_min_hz,
            "frequency_max_hz": self.frequency_max_hz,
            "k_vector": list(self.k_vector),
            "provider": self.provider,
            "engine": self.engine,
            "max_candidates": self.max_candidates,
            "backward_error_tol": self.backward_error_tol,
            "min_magnetic_participation": self.min_magnetic_participation,
            "sampling": {"outputs": []},
        }


@dataclass(frozen=True, slots=True)
class NonlinearDispersion:
    """Conservative nonlinear periodic-orbit study using HBM or waveguide Bloch dynamics."""

    seed_angle_rad: float
    frequency_seed_rad_s: float
    dynamics: LLG = field(default_factory=LLG)
    action_target_j_s: float | None = None
    harmonics: int = 8
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8
    waveguide: WaveguideOrbit | Mapping[str, object] | None = None

    def __post_init__(self) -> None:
        seed_angle = parse_finite_float(self.seed_angle_rad, "seed_angle_rad")
        assert seed_angle is not None
        if not 0.0 < seed_angle < math.pi:
            raise ValueError("seed_angle_rad must be in (0, pi)")
        object.__setattr__(self, "seed_angle_rad", seed_angle)

        frequency = parse_finite_float(
            self.frequency_seed_rad_s,
            "frequency_seed_rad_s",
            positive=True,
        )
        assert frequency is not None
        object.__setattr__(self, "frequency_seed_rad_s", frequency)

        if self.action_target_j_s is not None:
            action = parse_finite_float(
                self.action_target_j_s,
                "action_target_j_s",
                positive=True,
            )
            assert action is not None
            object.__setattr__(self, "action_target_j_s", action)

        waveguide = None
        if isinstance(self.waveguide, WaveguideOrbit):
            waveguide = self.waveguide.to_ir()
        elif self.waveguide is not None:
            waveguide = _normalize_waveguide_request(self.waveguide)
        if waveguide is not None and self.action_target_j_s is not None:
            raise ValueError(
                "waveguide orbit action must use waveguide.action_target_j_s_per_m; "
                "action_target_j_s is only for full 3D hbm_s2"
            )
        object.__setattr__(self, "waveguide", waveguide)

        _normalize_orbit_controls(self)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "nonlinear_dispersion",
            "dynamics": self.dynamics.to_ir(),
            "method": "tw_bloch_s2" if self.waveguide is not None else "hbm_s2",
            "regime": "conservative_nnm",
            "seed_angle_rad": self.seed_angle_rad,
            "frequency_seed_rad_s": self.frequency_seed_rad_s,
            "harmonics": self.harmonics,
            "output_phase_count": self.output_phase_count,
            "llg_residual_rtol": self.llg_residual_rtol,
            "sampling": {"outputs": []},
        }
        if self.waveguide is not None:
            payload["waveguide"] = _normalize_waveguide_request(self.waveguide)
        if self.action_target_j_s is not None:
            payload["action_target_j_s"] = self.action_target_j_s
        if self.phase_samples is not None:
            payload["phase_samples"] = self.phase_samples
        if self.validation_samples is not None:
            payload["validation_samples"] = self.validation_samples
        return payload


@dataclass(frozen=True, slots=True)
class NonlinearAutoOscillator:
    """Autonomous current-controlled periodic LLG orbit and optional PALC branch."""

    seed_angle_rad: float
    frequency_seed_rad_s: float
    current_density_a_per_m2: float
    power_balance_rtol: float = 1e-6
    second_current_density_a_per_m2: float | None = None
    second_seed_angle_rad: float | None = None
    second_frequency_seed_rad_s: float | None = None
    continuation: PalcContinuationPolicy | Mapping[str, object] | None = None
    dynamics: LLG = field(default_factory=LLG)
    harmonics: int = 8
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8

    def __post_init__(self) -> None:
        seed_angle = parse_finite_float(self.seed_angle_rad, "seed_angle_rad")
        assert seed_angle is not None
        if not 0.0 < seed_angle < math.pi:
            raise ValueError("seed_angle_rad must be in (0, pi)")
        object.__setattr__(self, "seed_angle_rad", seed_angle)

        frequency = parse_finite_float(
            self.frequency_seed_rad_s, "frequency_seed_rad_s", positive=True
        )
        assert frequency is not None
        object.__setattr__(self, "frequency_seed_rad_s", frequency)

        current = parse_finite_float(
            self.current_density_a_per_m2, "current_density_a_per_m2"
        )
        assert current is not None
        if current == 0.0:
            raise ValueError("current_density_a_per_m2 must be nonzero")
        object.__setattr__(self, "current_density_a_per_m2", current)

        power_rtol = parse_finite_float(
            self.power_balance_rtol, "power_balance_rtol", positive=True
        )
        assert power_rtol is not None
        if power_rtol >= 1.0:
            raise ValueError("power_balance_rtol must be in (0, 1)")
        object.__setattr__(self, "power_balance_rtol", power_rtol)

        optional_anchor_fields = (
            self.second_current_density_a_per_m2,
            self.second_seed_angle_rad,
            self.second_frequency_seed_rad_s,
            self.continuation,
        )
        present = tuple(value is not None for value in optional_anchor_fields)
        if any(present) and not all(present):
            raise ValueError(
                "two-anchor continuation requires second_current_density_a_per_m2, "
                "second_seed_angle_rad, second_frequency_seed_rad_s, and continuation together"
            )

        normalized_continuation = None
        if all(present):
            second_current = parse_finite_float(
                self.second_current_density_a_per_m2,
                "second_current_density_a_per_m2",
            )
            assert second_current is not None
            if second_current == 0.0:
                raise ValueError("second_current_density_a_per_m2 must be nonzero")
            if second_current == current:
                raise ValueError(
                    "second_current_density_a_per_m2 must differ from current_density_a_per_m2"
                )
            if (second_current < 0.0) != (current < 0.0):
                raise ValueError("both anchor current densities must have the same sign")
            object.__setattr__(
                self, "second_current_density_a_per_m2", second_current
            )

            second_angle = parse_finite_float(
                self.second_seed_angle_rad, "second_seed_angle_rad"
            )
            assert second_angle is not None
            if not 0.0 < second_angle < math.pi:
                raise ValueError("second_seed_angle_rad must be in (0, pi)")
            object.__setattr__(self, "second_seed_angle_rad", second_angle)

            second_frequency = parse_finite_float(
                self.second_frequency_seed_rad_s,
                "second_frequency_seed_rad_s",
                positive=True,
            )
            assert second_frequency is not None
            object.__setattr__(
                self, "second_frequency_seed_rad_s", second_frequency
            )

            continuation = self.continuation
            if isinstance(continuation, PalcContinuationPolicy):
                normalized_continuation = continuation
            elif isinstance(continuation, Mapping):
                allowed = {
                    "initial_arc_step",
                    "min_arc_step",
                    "max_arc_step",
                    "max_steps",
                    "newton_rtol",
                    "max_newton_iterations",
                }
                unknown = set(continuation) - allowed
                if unknown:
                    raise ValueError(
                        "continuation contains unsupported fields: "
                        + ", ".join(sorted(str(key) for key in unknown))
                    )
                normalized_continuation = PalcContinuationPolicy(**continuation)
            else:
                raise TypeError(
                    "continuation must be a PalcContinuationPolicy or mapping"
                )
        object.__setattr__(self, "continuation", normalized_continuation)
        _normalize_orbit_controls(self)

    def to_ir(self) -> dict[str, object]:
        auto_oscillator: dict[str, object] = {
            "current_density_a_per_m2": self.current_density_a_per_m2,
            "power_balance_rtol": self.power_balance_rtol,
        }
        continuation = self.continuation
        if self.second_current_density_a_per_m2 is not None:
            assert self.second_seed_angle_rad is not None
            assert self.second_frequency_seed_rad_s is not None
            assert isinstance(continuation, PalcContinuationPolicy)
            auto_oscillator.update(
                {
                    "second_current_density_a_per_m2":
                        self.second_current_density_a_per_m2,
                    "second_seed_angle_rad": self.second_seed_angle_rad,
                    "second_frequency_seed_rad_s":
                        self.second_frequency_seed_rad_s,
                    "continuation": continuation.to_ir(),
                }
            )
        payload: dict[str, object] = {
            "kind": "nonlinear_dispersion",
            "dynamics": self.dynamics.to_ir(),
            "method": "hbm_s2",
            "regime": "auto_oscillator",
            "seed_angle_rad": self.seed_angle_rad,
            "frequency_seed_rad_s": self.frequency_seed_rad_s,
            "harmonics": self.harmonics,
            "output_phase_count": self.output_phase_count,
            "llg_residual_rtol": self.llg_residual_rtol,
            "auto_oscillator": auto_oscillator,
            "sampling": {"outputs": []},
        }
        if self.phase_samples is not None:
            payload["phase_samples"] = self.phase_samples
        if self.validation_samples is not None:
            payload["validation_samples"] = self.validation_samples
        return payload


_MU_0_T_M_PER_A = 4.0e-7 * math.pi


@dataclass(frozen=True, slots=True)
class SpatialRfProfile:
    """Typed spatial profile for localized RF excitation in FrequencyResponse studies.

    Implements h_omega(r) = h_0 * g(r - r_s) * exp(i [k_src . (r - r_s) + phase_rad])
    (Note 0831, eq-fem-localized-rf-source; Audit §6.1).
    """

    kind: str = "uniform"
    center_m: tuple[float, float, float] | None = None
    sigma_m: float | None = None
    k_src_rad_per_m: tuple[float, float, float] = (0.0, 0.0, 0.0)
    region_id: str | None = None

    @classmethod
    def uniform(cls) -> "SpatialRfProfile":
        return cls(kind="uniform")

    @classmethod
    def gaussian_spot(
        cls,
        *,
        center_m: Sequence[float],
        sigma_m: float,
        k_src_rad_per_m: Sequence[float] = (0.0, 0.0, 0.0),
        region_id: str | None = None,
    ) -> "SpatialRfProfile":
        if sigma_m is None or isinstance(sigma_m, bool):
            raise ValueError("gaussian_spot SpatialRfProfile requires positive finite sigma_m")
        return cls(
            kind="gaussian_spot",
            center_m=_normalize_finite_vec3(center_m, "center_m"),
            sigma_m=float(sigma_m),
            k_src_rad_per_m=_normalize_finite_vec3(k_src_rad_per_m, "k_src_rad_per_m"),
            region_id=region_id,
        )

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> "SpatialRfProfile":
        if not isinstance(payload, Mapping):
            raise TypeError("spatial_profile must be a SpatialRfProfile or mapping")
        kind = payload.get("kind")
        if kind == "uniform":
            return cls.uniform()
        if kind == "gaussian_spot":
            return cls.gaussian_spot(
                center_m=payload.get("center_m"),  # type: ignore[arg-type]
                sigma_m=payload.get("sigma_m"),  # type: ignore[arg-type]
                k_src_rad_per_m=payload.get("k_src_rad_per_m", (0.0, 0.0, 0.0)),  # type: ignore[arg-type]
                region_id=payload.get("region_id"),  # type: ignore[arg-type]
            )
        raise ValueError(f"spatial_profile.kind must be 'uniform' or 'gaussian_spot', got {kind!r}")

    def __post_init__(self) -> None:
        if self.kind == "uniform":
            if self.center_m is not None or self.sigma_m is not None:
                raise ValueError("uniform SpatialRfProfile must not set center_m or sigma_m")
        elif self.kind == "gaussian_spot":
            if self.center_m is None:
                raise ValueError("gaussian_spot SpatialRfProfile requires center_m")
            object.__setattr__(self, "center_m", _normalize_finite_vec3(self.center_m, "center_m"))
            if self.sigma_m is None or isinstance(self.sigma_m, bool):
                raise ValueError("gaussian_spot SpatialRfProfile requires positive finite sigma_m")
            sigma = float(self.sigma_m)
            if not math.isfinite(sigma) or sigma <= 0.0:
                raise ValueError("sigma_m must be finite and > 0")
            object.__setattr__(self, "sigma_m", sigma)
            object.__setattr__(
                self,
                "k_src_rad_per_m",
                _normalize_finite_vec3(self.k_src_rad_per_m, "k_src_rad_per_m"),
            )
            if self.region_id is not None:
                object.__setattr__(self, "region_id", require_non_empty(self.region_id, "region_id"))
        else:
            raise ValueError(f"SpatialRfProfile kind must be 'uniform' or 'gaussian_spot', got {self.kind!r}")

    def to_ir(self) -> dict[str, object]:
        if self.kind == "uniform":
            return {"kind": "uniform"}
        assert self.center_m is not None and self.sigma_m is not None
        payload: dict[str, object] = {
            "kind": "gaussian_spot",
            "center_m": list(self.center_m),
            "sigma_m": self.sigma_m,
            "k_src_rad_per_m": list(self.k_src_rad_per_m),
        }
        if self.region_id is not None:
            payload["region_id"] = self.region_id
        return payload


@dataclass(frozen=True, slots=True)
class FrequencyResponse:
    outputs: Sequence[FrequencyOutputSpec]
    frequencies_hz: Sequence[float]
    excitation_field_au_per_m: tuple[float, float, float] = (0.0, 0.0, 1.0)
    excitation_phase_rad: float = 0.0
    operator: str = "linearized_llg"
    equilibrium_source: str = "provided"
    equilibrium_artifact: str | None = None
    include_demag: bool = True
    k_sampling: object | None = None
    k_vector: tuple[float, float, float] | None = None
    normalization: str = "unit_l2"
    damping_policy: str = "include"
    spin_wave_bc: SpinWaveBoundarySpec = "free"
    magnetostatic_bc: str = "open"
    solver_policy: FrequencyResponseSolverPolicy | None = None
    include_mechanics: bool = False
    equilibrium_mechanics: EquilibriumMechanicalState | None = None
    mechanical_damping_policy: str | None = None
    dynamics: LLG = field(default_factory=LLG)
    excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None
    excitation_field_t: tuple[float, float, float] | None = None

    def __post_init__(self) -> None:
        if not self.outputs:
            raise ValueError("FrequencyResponse requires at least one output")
        normalized_freqs = tuple(float(freq) for freq in self.frequencies_hz)
        if not normalized_freqs:
            raise ValueError("frequencies_hz must not be empty")
        if any(not math.isfinite(freq) or freq <= 0.0 for freq in normalized_freqs):
            raise ValueError("frequencies_hz must contain finite positive values only")
        object.__setattr__(self, "frequencies_hz", normalized_freqs)
        if self.excitation_field_t is not None:
            existing_au = _normalize_finite_vec3(
                self.excitation_field_au_per_m,
                "excitation_field_au_per_m",
            )
            if existing_au != (0.0, 0.0, 1.0):
                raise ValueError(
                    "Cannot specify both excitation_field_au_per_m and excitation_field_t"
                )
            b_vec = _normalize_finite_vec3(self.excitation_field_t, "excitation_field_t")
            object.__setattr__(self, "excitation_field_t", b_vec)
            object.__setattr__(
                self,
                "excitation_field_au_per_m",
                (b_vec[0] / _MU_0_T_M_PER_A, b_vec[1] / _MU_0_T_M_PER_A, b_vec[2] / _MU_0_T_M_PER_A),
            )
        else:
            object.__setattr__(
                self,
                "excitation_field_au_per_m",
                _normalize_finite_vec3(
                    self.excitation_field_au_per_m,
                    "excitation_field_au_per_m",
                ),
            )
        if not self.include_mechanics and math.hypot(*self.excitation_field_au_per_m) <= 0.0:
            raise ValueError(
                "excitation field must be non-zero for magnetic FrequencyResponse"
            )
        if self.excitation_spatial_profile is not None:
            if isinstance(self.excitation_spatial_profile, Mapping):
                object.__setattr__(
                    self,
                    "excitation_spatial_profile",
                    SpatialRfProfile.from_ir(self.excitation_spatial_profile),
                )
            elif not isinstance(self.excitation_spatial_profile, SpatialRfProfile):
                raise TypeError(
                    "excitation_spatial_profile must be a SpatialRfProfile, mapping, or None"
                )
        phase_rad = float(self.excitation_phase_rad)
        if not math.isfinite(phase_rad):
            raise ValueError("excitation_phase_rad must be finite")
        object.__setattr__(self, "excitation_phase_rad", phase_rad)
        object.__setattr__(
            self,
            "equilibrium_artifact",
            _require_supported_eigen_options(
                damping_policy=self.damping_policy,
                equilibrium_artifact=self.equilibrium_artifact,
                equilibrium_source=self.equilibrium_source,
                normalization=self.normalization,
                operator=self.operator,
            ),
        )
        resolved_k = coerce_k_sampling(k_sampling=self.k_sampling, legacy_k_vector=self.k_vector)
        serialized_sw_bc = _serialize_spin_wave_bc(self.spin_wave_bc)
        sw_bc_kind = (
            serialized_sw_bc.get("kind")
            if isinstance(serialized_sw_bc, Mapping)
            else serialized_sw_bc
        )
        magnetostatic_bc = require_non_empty(self.magnetostatic_bc, "magnetostatic_bc")
        if magnetostatic_bc not in SUPPORTED_MAGNETOSTATIC_BCS:
            supported = ", ".join(sorted(SUPPORTED_MAGNETOSTATIC_BCS))
            raise ValueError(f"magnetostatic_bc must be one of: {supported}")
        if magnetostatic_bc in EIGEN_ONLY_MAGNETOSTATIC_BCS:
            raise ValueError(f"magnetostatic_bc={magnetostatic_bc!r} is supported only by Eigenmodes")
        if magnetostatic_bc == "periodic_airbox_k0":
            if not self.include_demag:
                raise ValueError(
                    "magnetostatic_bc='periodic_airbox_k0' requires include_demag=True"
                )
            if sw_bc_kind != "periodic":
                raise ValueError(
                    "magnetostatic_bc='periodic_airbox_k0' requires periodic spin_wave_bc"
                )
            if resolved_k is not None and resolved_k != {
                "kind": "single",
                "k_vector": [0.0, 0.0, 0.0],
            }:
                raise ValueError(
                    "magnetostatic_bc='periodic_airbox_k0' requires k_vector=(0.0, 0.0, 0.0)"
                )
        if magnetostatic_bc == "floquet_airbox":
            if sw_bc_kind != "floquet":
                raise ValueError(
                    "magnetostatic_bc='floquet_airbox' requires floquet spin_wave_bc"
                )
            if not self.include_demag:
                raise ValueError(
                    "magnetostatic_bc='floquet_airbox' requires include_demag=True"
                )
        if isinstance(resolved_k, Mapping):
            if resolved_k.get("kind") != "single":
                raise ValueError(
                    "FrequencyResponse supports single-wavevector k_sampling only; use Eigenmodes for multi-k dispersion"
                )
            if sw_bc_kind in {"free", "pinned", "surface_anisotropy", "periodic"}:
                k_vec = resolved_k.get("k_vector", [0.0, 0.0, 0.0])
                if isinstance(k_vec, list) and any(abs(float(c)) > 0.0 for c in k_vec):
                    raise ValueError(
                        f"spin_wave_bc={sw_bc_kind!r} requires k_vector == (0.0, 0.0, 0.0); "
                        "use FloquetBC for nonzero wavevectors"
                    )
        object.__setattr__(self, "magnetostatic_bc", magnetostatic_bc)
        if self.solver_policy is not None and not isinstance(
            self.solver_policy,
            FrequencyResponseSolverPolicy,
        ):
            raise TypeError("solver_policy must be FrequencyResponseSolverPolicy")
        if (self.solver_policy is not None
                and (self.solver_policy.preconditioner == "bernstein_two_level"
                     or self.solver_policy.preconditioner in _COUPLED_POISSON_PRECONDITIONERS)
                and (self.solver_policy.method not in (None, "auto")
                     or len(normalized_freqs) != 1 or not self.include_demag
                     or self.include_mechanics or self.excitation_spatial_profile is not None
                     or sw_bc_kind != "free" or magnetostatic_bc != "open")):
            raise ValueError(
                f"{self.solver_policy.preconditioner} requires auto solver, a single frequency, uniform drive, "
                "free spin boundaries and open demagnetization without mechanics"
            )
        if not isinstance(self.include_mechanics, bool):
            raise TypeError("include_mechanics must be a bool")
        if self.equilibrium_mechanics is not None and not isinstance(
            self.equilibrium_mechanics, EquilibriumMechanicalState
        ):
            raise TypeError("equilibrium_mechanics must be EquilibriumMechanicalState or None")
        if self.mechanical_damping_policy is not None:
            mdp = str(self.mechanical_damping_policy).strip().lower()
            if mdp not in SUPPORTED_EIGEN_DAMPING_POLICIES:
                raise ValueError(
                    f"mechanical_damping_policy must be one of {sorted(SUPPORTED_EIGEN_DAMPING_POLICIES)!r}"
                )
            object.__setattr__(self, "mechanical_damping_policy", mdp)

    def to_ir(self) -> dict[str, object]:
        equilibrium: dict[str, object]
        if self.equilibrium_source == "artifact":
            equilibrium = {"kind": "artifact", "path": self.equilibrium_artifact}
        elif self.equilibrium_source == "relax":
            equilibrium = {"kind": "relaxed_initial_state"}
        else:
            equilibrium = {"kind": "provided"}
        ir = {
            "kind": "frequency_response",
            "dynamics": self.dynamics.to_ir(),
            "operator": {
                "kind": self.operator,
                "include_demag": self.include_demag,
            },
            "equilibrium": equilibrium,
            "k_sampling": coerce_k_sampling(
                k_sampling=self.k_sampling,
                legacy_k_vector=self.k_vector,
            ),
            "normalization": self.normalization,
            "damping_policy": self.damping_policy,
            "spin_wave_bc": _serialize_spin_wave_bc(self.spin_wave_bc),
            "magnetostatic_bc": self.magnetostatic_bc,
            "excitation": {
                "field_au_per_m": list(self.excitation_field_au_per_m),
                "phase_rad": self.excitation_phase_rad,
                **(
                    {"spatial_profile": self.excitation_spatial_profile.to_ir()}
                    if isinstance(self.excitation_spatial_profile, SpatialRfProfile)
                    else {}
                ),
            },
            "frequencies_hz": {"values_hz": list(self.frequencies_hz)},
            "sampling": {"outputs": [output.to_ir() for output in self.outputs]},
        }
        if self.solver_policy is not None:
            ir["solver_policy"] = self.solver_policy.to_ir()
        if self.include_mechanics:
            ir["include_mechanics"] = True
        if self.equilibrium_mechanics is not None:
            ir["equilibrium_mechanics"] = self.equilibrium_mechanics.to_ir()
        if self.mechanical_damping_policy is not None:
            ir["mechanical_damping_policy"] = self.mechanical_damping_policy
        return ir


@dataclass(frozen=True, slots=True)
class FieldOrientation:
    kind: str
    preset_name: str | None = None
    theta_deg: float | None = None
    phi_deg: float | None = None
    vector: tuple[float, float, float] | None = None

    @classmethod
    def preset(cls, name: str) -> FieldOrientation:
        return cls(kind="preset", preset_name=name)

    @classmethod
    def sample(cls, theta_deg: float, phi_deg: float) -> FieldOrientation:
        return cls(kind="sample", theta_deg=theta_deg, phi_deg=phi_deg)

    @classmethod
    def global_vector(cls, vector: Sequence[float]) -> FieldOrientation:
        return cls(kind="global", vector=tuple(vector))

    def __post_init__(self) -> None:
        if self.kind == "preset":
            preset_name = require_non_empty(self.preset_name, "FieldOrientation.preset_name")
            if preset_name not in SUPPORTED_FIELD_ORIENTATION_PRESETS:
                supported = ", ".join(sorted(SUPPORTED_FIELD_ORIENTATION_PRESETS))
                raise ValueError(f"FieldOrientation preset must be one of: {supported}")
            object.__setattr__(self, "preset_name", preset_name)
            return
        if self.kind == "sample":
            if self.theta_deg is None or self.phi_deg is None:
                raise ValueError("FieldOrientation.sample requires theta_deg and phi_deg")
            theta = float(self.theta_deg)
            phi = float(self.phi_deg)
            if not math.isfinite(theta) or not math.isfinite(phi):
                raise ValueError("FieldOrientation.sample theta_deg and phi_deg must be finite")
            object.__setattr__(self, "theta_deg", theta)
            object.__setattr__(self, "phi_deg", phi)
            return
        if self.kind == "global":
            if self.vector is None:
                raise ValueError("FieldOrientation.global requires vector")
            vector = _normalize_finite_vec3(self.vector, "FieldOrientation.vector")
            if sum(component * component for component in vector) <= 1e-30:
                raise ValueError("FieldOrientation.vector must not be the zero vector")
            object.__setattr__(self, "vector", vector)
            return
        raise ValueError("FieldOrientation.kind must be preset, sample, or global")

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {"kind": self.kind}
        if self.kind == "preset":
            payload["preset_name"] = self.preset_name
        elif self.kind == "sample":
            payload["theta"] = self.theta_deg
            payload["phi"] = self.phi_deg
        elif self.kind == "global":
            payload["vector"] = list(self.vector)
        return payload


@dataclass(frozen=True, slots=True)
class MeasurementAxis:
    kind: str
    vector: tuple[float, float, float] | None = None

    @classmethod
    def field_axis(cls) -> MeasurementAxis:
        return cls(kind="field_axis")

    @classmethod
    def sample_normal(cls) -> MeasurementAxis:
        return cls(kind="sample_normal")

    @classmethod
    def easy_axis(cls) -> MeasurementAxis:
        return cls(kind="easy_axis")

    @classmethod
    def custom(cls, vector: Sequence[float]) -> MeasurementAxis:
        return cls(kind="custom", vector=tuple(vector))

    def __post_init__(self) -> None:
        kind = require_non_empty(self.kind, "MeasurementAxis.kind")
        if kind in SUPPORTED_HYSTERESIS_MEASUREMENT_AXES:
            if self.vector is not None:
                raise ValueError(f"MeasurementAxis.{kind} must not define vector")
            object.__setattr__(self, "kind", kind)
            return
        if kind == "custom":
            if self.vector is None:
                raise ValueError("MeasurementAxis.custom requires vector")
            vector = _normalize_finite_vec3(self.vector, "MeasurementAxis.vector")
            if sum(component * component for component in vector) <= 1e-30:
                raise ValueError("MeasurementAxis.vector must not be the zero vector")
            object.__setattr__(self, "vector", vector)
            return
        supported = ", ".join(sorted((*SUPPORTED_HYSTERESIS_MEASUREMENT_AXES, "custom")))
        raise ValueError(f"MeasurementAxis kind must be one of: {supported}")

    def to_ir(self) -> str | dict[str, object]:
        if self.kind == "custom":
            return {"kind": "custom", "vector": list(self.vector)}
        return self.kind


@dataclass(frozen=True, slots=True)
class HysteresisAngularVariant:
    variant_id: str
    orientation: FieldOrientation
    label: str = ""
    measurement_axis: str | MeasurementAxis | None = None

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "variant_id",
            require_non_empty(self.variant_id, "HysteresisAngularVariant.variant_id"),
        )
        if not isinstance(self.orientation, FieldOrientation):
            raise ValueError("HysteresisAngularVariant.orientation must be a FieldOrientation")
        if self.label:
            object.__setattr__(
                self,
                "label",
                require_non_empty(self.label, "HysteresisAngularVariant.label"),
            )
        if self.measurement_axis is None:
            return
        if isinstance(self.measurement_axis, MeasurementAxis):
            return
        measurement_axis = require_non_empty(
            str(self.measurement_axis),
            "HysteresisAngularVariant.measurement_axis",
        )
        if measurement_axis not in SUPPORTED_HYSTERESIS_MEASUREMENT_AXES:
            supported = ", ".join(sorted((*SUPPORTED_HYSTERESIS_MEASUREMENT_AXES, "custom")))
            raise ValueError(
                "HysteresisAngularVariant.measurement_axis must be one of "
                f"{supported} or fm.MeasurementAxis.custom(vector)"
            )
        object.__setattr__(self, "measurement_axis", measurement_axis)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "variant_id": self.variant_id,
            "orientation": self.orientation.to_ir(),
        }
        if self.label:
            payload["label"] = self.label
        if self.measurement_axis is not None:
            payload["measurement_axis"] = (
                self.measurement_axis.to_ir()
                if isinstance(self.measurement_axis, MeasurementAxis)
                else self.measurement_axis
            )
        return payload


@dataclass(frozen=True, slots=True)
class HysteresisAngularFamily:
    variants: Sequence[HysteresisAngularVariant]
    family_id: str = "angular_family"
    label: str = ""

    @classmethod
    def sample_angles(
        cls,
        theta_deg: Sequence[float],
        phi_deg: float = 0.0,
        *,
        family_id: str = "angular_family",
        label: str = "",
        measurement_axis: str | MeasurementAxis | None = None,
    ) -> HysteresisAngularFamily:
        variants = tuple(
            HysteresisAngularVariant(
                variant_id=f"theta_{idx:03}",
                orientation=FieldOrientation.sample(theta_deg=value, phi_deg=phi_deg),
                label=f"theta={float(value):.6g} deg",
                measurement_axis=measurement_axis,
            )
            for idx, value in enumerate(theta_deg)
        )
        return cls(variants=variants, family_id=family_id, label=label)

    def __post_init__(self) -> None:
        family_id = require_non_empty(self.family_id, "HysteresisAngularFamily.family_id")
        variants = tuple(self.variants)
        if not variants:
            raise ValueError("HysteresisAngularFamily.variants must not be empty")
        seen: set[str] = set()
        for variant in variants:
            if not isinstance(variant, HysteresisAngularVariant):
                raise ValueError(
                    "HysteresisAngularFamily.variants must contain HysteresisAngularVariant"
                )
            if variant.variant_id in seen:
                raise ValueError("HysteresisAngularFamily variant_id values must be unique")
            seen.add(variant.variant_id)
        object.__setattr__(self, "family_id", family_id)
        object.__setattr__(self, "variants", variants)
        if self.label:
            object.__setattr__(
                self,
                "label",
                require_non_empty(self.label, "HysteresisAngularFamily.label"),
            )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "angular_family",
            "family_id": self.family_id,
            "variants": [variant.to_ir() for variant in self.variants],
        }
        if self.label:
            payload["label"] = self.label
        return payload


@dataclass(frozen=True, slots=True)
class SaturationProbe:
    mode: str = "auto"
    max_field_mT: float = 300.0
    susceptibility_threshold: float = 1e-3
    transverse_threshold: float = 1e-2
    on_failure: str = "continue_with_warning"

    def __post_init__(self) -> None:
        object.__setattr__(self, "mode", require_non_empty(self.mode, "SaturationProbe.mode"))
        on_failure = require_non_empty(self.on_failure, "SaturationProbe.on_failure")
        if on_failure not in SUPPORTED_SATURATION_FAILURE_POLICIES:
            supported = ", ".join(sorted(SUPPORTED_SATURATION_FAILURE_POLICIES))
            raise ValueError(f"SaturationProbe.on_failure must be one of: {supported}")
        max_field = float(self.max_field_mT)
        susceptibility = float(self.susceptibility_threshold)
        transverse = float(self.transverse_threshold)
        if not math.isfinite(max_field) or max_field <= 0.0:
            raise ValueError("SaturationProbe.max_field_mT must be finite and positive")
        if not math.isfinite(susceptibility) or susceptibility <= 0.0:
            raise ValueError("SaturationProbe.susceptibility_threshold must be finite and positive")
        if not math.isfinite(transverse) or transverse <= 0.0:
            raise ValueError("SaturationProbe.transverse_threshold must be finite and positive")
        object.__setattr__(self, "max_field_mT", max_field)
        object.__setattr__(self, "susceptibility_threshold", susceptibility)
        object.__setattr__(self, "transverse_threshold", transverse)
        object.__setattr__(self, "on_failure", on_failure)

    def to_ir(self) -> dict[str, object]:
        return {
            "mode": self.mode,
            "max_field_mT": self.max_field_mT,
            "susceptibility_threshold": self.susceptibility_threshold,
            "transverse_threshold": self.transverse_threshold,
            "on_failure": self.on_failure,
        }


@dataclass(frozen=True, slots=True)
class HysteresisStorage:
    scalar_history: bool = True
    magnetization: str = "selected"
    every_n: int = 5
    key_events: bool = True
    key_event_threshold_dm: float = 0.02

    def __post_init__(self) -> None:
        magnetization = require_non_empty(self.magnetization, "HysteresisStorage.magnetization")
        if magnetization not in SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION:
            supported = ", ".join(sorted(SUPPORTED_HYSTERESIS_STORAGE_MAGNETIZATION))
            raise ValueError(f"HysteresisStorage.magnetization must be one of: {supported}")
        if self.every_n < 0:
            raise ValueError("HysteresisStorage.every_n must be non-negative")
        if magnetization in {"selected", "every_n"} and self.every_n <= 0:
            raise ValueError(
                "HysteresisStorage.every_n must be positive when magnetization is selected or every_n"
            )
        threshold = float(self.key_event_threshold_dm)
        if not math.isfinite(threshold) or threshold <= 0.0:
            raise ValueError("HysteresisStorage.key_event_threshold_dm must be finite and positive")
        object.__setattr__(self, "magnetization", magnetization)
        object.__setattr__(self, "every_n", int(self.every_n))
        object.__setattr__(self, "key_event_threshold_dm", threshold)

    def to_ir(self) -> dict[str, object]:
        return {
            "scalar_history": self.scalar_history,
            "magnetization": self.magnetization,
            "every_n": self.every_n,
            "key_events": self.key_events,
            "key_event_threshold_dm": self.key_event_threshold_dm,
        }


@dataclass(frozen=True, slots=True)
class MinorLoop:
    reversal_mT: float
    return_mT: float
    intermediate_fields_mT: Sequence[float] | None = None
    continuation_policy: str = "branch_only"

    def __post_init__(self) -> None:
        reversal = float(self.reversal_mT)
        return_field = float(self.return_mT)
        intermediate_fields = tuple(
            float(field_value) for field_value in (self.intermediate_fields_mT or ())
        )
        if not math.isfinite(reversal) or not math.isfinite(return_field):
            raise ValueError("MinorLoop reversal_mT and return_mT must be finite")
        if not all(math.isfinite(field_value) for field_value in intermediate_fields):
            raise ValueError("MinorLoop.intermediate_fields_mT values must be finite")
        if reversal == return_field:
            raise ValueError("MinorLoop reversal_mT and return_mT must differ")
        scheduled_fields = (reversal, *intermediate_fields, return_field)
        if any(
            left == right
            for left, right in zip(scheduled_fields, scheduled_fields[1:])
        ):
            raise ValueError("MinorLoop.intermediate_fields_mT must not repeat adjacent fields")
        if self.continuation_policy not in SUPPORTED_HYSTERESIS_MINOR_LOOP_CONTINUATION_POLICIES:
            supported = ", ".join(sorted(SUPPORTED_HYSTERESIS_MINOR_LOOP_CONTINUATION_POLICIES))
            raise ValueError(f"MinorLoop.continuation_policy must be one of: {supported}")
        object.__setattr__(self, "reversal_mT", reversal)
        object.__setattr__(self, "return_mT", return_field)
        object.__setattr__(self, "intermediate_fields_mT", intermediate_fields)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "reversal_mT": self.reversal_mT,
            "return_mT": self.return_mT,
            "continuation_policy": self.continuation_policy,
        }
        if self.intermediate_fields_mT:
            payload["intermediate_fields_mT"] = list(self.intermediate_fields_mT)
        return payload


@dataclass(frozen=True, slots=True)
class FieldSegment:
    start: float
    stop: float
    step: float
    segment_id: str = ""
    label: str = ""
    endpoint_policy: str = "include_stop"
    reason: str = ""

    def __post_init__(self) -> None:
        start = float(self.start)
        stop = float(self.stop)
        step = float(self.step)
        if not all(math.isfinite(value) for value in (start, stop, step)):
            raise ValueError("FieldSegment start, stop, and step must be finite")
        if step == 0.0:
            raise ValueError("FieldSegment.step must not be zero")
        if start == stop:
            raise ValueError("FieldSegment.start and stop must differ")
        label = require_non_empty(self.label, "FieldSegment.label") if self.label else ""
        segment_id = (
            require_non_empty(self.segment_id, "FieldSegment.segment_id")
            if self.segment_id
            else label
        )
        if not segment_id:
            raise ValueError("FieldSegment.segment_id is required")
        if self.endpoint_policy not in SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES:
            supported = ", ".join(sorted(SUPPORTED_FIELD_SEGMENT_ENDPOINT_POLICIES))
            raise ValueError(f"FieldSegment.endpoint_policy must be one of: {supported}")
        object.__setattr__(self, "start", start)
        object.__setattr__(self, "stop", stop)
        object.__setattr__(self, "step", abs(step))
        object.__setattr__(self, "segment_id", segment_id)
        object.__setattr__(self, "label", label)
        object.__setattr__(
            self,
            "reason",
            require_non_empty(self.reason, "FieldSegment.reason") if self.reason else "",
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "start": self.start,
            "stop": self.stop,
            "step": self.step,
            "segment_id": self.segment_id,
            "label": self.label,
            "endpoint_policy": self.endpoint_policy,
            "reason": self.reason,
        }


@dataclass(frozen=True, slots=True)
class PiecewiseFieldSchedule:
    segments: Sequence[FieldSegment]

    def __post_init__(self) -> None:
        segments = tuple(self.segments)
        if not segments:
            raise ValueError("PiecewiseFieldSchedule requires at least one segment")
        object.__setattr__(self, "segments", segments)

    @classmethod
    def mT(cls, segments: Sequence[FieldSegment]) -> PiecewiseFieldSchedule:
        return cls(segments=tuple(segments))

    @classmethod
    def dense_windows(cls, windows: Sequence[FieldWindow]) -> tuple[FieldWindow, ...]:
        return _normalize_dense_windows(windows)

    def to_ir(self) -> dict[str, object]:
        return {
            "segments": [seg.to_ir() for seg in self.segments],
        }


@dataclass(frozen=True, slots=True)
class FieldWindow:
    center_mT: float
    half_width_mT: float
    step_mT: float
    reason: str = ""
    priority: int | None = None

    def __post_init__(self) -> None:
        center = float(self.center_mT)
        half_width = float(self.half_width_mT)
        step = float(self.step_mT)
        if not all(math.isfinite(value) for value in (center, half_width, step)):
            raise ValueError("FieldWindow center_mT, half_width_mT, and step_mT must be finite")
        require_positive(half_width, "FieldWindow.half_width_mT")
        require_positive(step, "FieldWindow.step_mT")
        if self.priority is not None and self.priority < 0:
            raise ValueError("FieldWindow.priority must be non-negative")
        object.__setattr__(self, "center_mT", center)
        object.__setattr__(self, "half_width_mT", half_width)
        object.__setattr__(self, "step_mT", step)
        object.__setattr__(
            self,
            "reason",
            require_non_empty(self.reason, "FieldWindow.reason") if self.reason else "",
        )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "center_mT": self.center_mT,
            "half_width_mT": self.half_width_mT,
            "step_mT": self.step_mT,
            "reason": self.reason,
        }
        if self.priority is not None:
            payload["priority"] = self.priority
        return payload


@dataclass(frozen=True, slots=True)
class AdaptiveRefinement:
    enabled: bool = True
    max_passes: int = 1
    max_insertions_per_pass: int = 16
    dm_dh_threshold_per_mT: float = 0.02
    max_step_mT: float = 5.0
    min_step_mT: float = 0.1
    include_zero_crossings: bool = True
    include_high_susceptibility: bool = True
    include_in_metrics: bool = False

    def __post_init__(self) -> None:
        if self.max_passes <= 0:
            raise ValueError("AdaptiveRefinement.max_passes must be positive")
        if self.max_insertions_per_pass <= 0:
            raise ValueError("AdaptiveRefinement.max_insertions_per_pass must be positive")
        require_positive(self.dm_dh_threshold_per_mT, "AdaptiveRefinement.dm_dh_threshold_per_mT")
        require_positive(self.max_step_mT, "AdaptiveRefinement.max_step_mT")
        require_positive(self.min_step_mT, "AdaptiveRefinement.min_step_mT")
        if self.min_step_mT > self.max_step_mT:
            raise ValueError("AdaptiveRefinement.min_step_mT must not exceed max_step_mT")

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "adaptive_refinement",
            "enabled": bool(self.enabled),
            "max_passes": int(self.max_passes),
            "max_insertions_per_pass": int(self.max_insertions_per_pass),
            "dm_dh_threshold_per_mT": float(self.dm_dh_threshold_per_mT),
            "max_step_mT": float(self.max_step_mT),
            "min_step_mT": float(self.min_step_mT),
            "include_zero_crossings": bool(self.include_zero_crossings),
            "include_high_susceptibility": bool(self.include_high_susceptibility),
            "include_in_metrics": bool(self.include_in_metrics),
        }


SUPPORTED_AUTO_FIELD_SCHEDULE_MODES = ("physics_and_probe", "physics_only")
SUPPORTED_AUTO_FIELD_ANGULAR_POLICIES = ("per_variant", "shared_envelope")


@dataclass(frozen=True, slots=True)
class AutoFieldSchedule:
    """Physics-based automatic hysteresis field bounds and step policy.

    When authored directly or triggered via ``field_min_mT="auto"``,
    ``field_max_mT="auto"``, or ``field_step_mT="auto"``, the planner computes
    a deterministic Layer-A estimate from model geometry, materials, demag,
    anisotropy, DMI, RKKY, exchange bias, and constant ``bias_field_mT``.
    In ``mode="physics_and_probe"`` the runtime additionally verifies
    saturation via Layer-B bracketing on the persistent backend session.
    """

    mode: str = "physics_and_probe"
    auto_min: bool | None = None
    auto_max: bool | None = None
    auto_step: bool | None = None
    margin_factor: float = 1.25
    target_points_per_branch: int = 21
    enable_adaptive_refinement: bool = True
    adaptive_min_step_ratio: float = 0.1
    max_probe_field_mT: float | None = None
    angular_policy: str = "per_variant"

    def __post_init__(self) -> None:
        mode = require_non_empty(str(self.mode), "AutoFieldSchedule.mode").strip().lower()
        if mode not in SUPPORTED_AUTO_FIELD_SCHEDULE_MODES:
            raise ValueError(
                f"AutoFieldSchedule.mode must be one of {SUPPORTED_AUTO_FIELD_SCHEDULE_MODES!r}, got {self.mode!r}"
            )
        object.__setattr__(self, "mode", mode)
        for attr in ("auto_min", "auto_max", "auto_step"):
            val = getattr(self, attr)
            if val is not None and not isinstance(val, bool):
                raise TypeError(f"AutoFieldSchedule.{attr} must be bool or None")
        if (
            self.auto_min is False
            and self.auto_max is False
            and self.auto_step is False
        ):
            raise ValueError(
                "AutoFieldSchedule requires at least one of auto_min, auto_max, or auto_step to be True"
            )
        margin = float(self.margin_factor)
        if not math.isfinite(margin) or margin < 1.0 or margin > 20.0:
            raise ValueError("AutoFieldSchedule.margin_factor must be finite and in [1.0, 20.0]")
        object.__setattr__(self, "margin_factor", margin)
        if isinstance(self.target_points_per_branch, bool) or not isinstance(
            self.target_points_per_branch, int
        ):
            raise TypeError("AutoFieldSchedule.target_points_per_branch must be an int")
        if not 3 <= self.target_points_per_branch <= 500:
            raise ValueError("AutoFieldSchedule.target_points_per_branch must be in [3, 500]")
        if not isinstance(self.enable_adaptive_refinement, bool):
            raise TypeError("AutoFieldSchedule.enable_adaptive_refinement must be bool")
        ratio = float(self.adaptive_min_step_ratio)
        if not math.isfinite(ratio) or ratio <= 0.0 or ratio >= 1.0:
            raise ValueError(
                "AutoFieldSchedule.adaptive_min_step_ratio must be finite and in (0.0, 1.0)"
            )
        object.__setattr__(self, "adaptive_min_step_ratio", ratio)
        if self.max_probe_field_mT is not None:
            cap = float(self.max_probe_field_mT)
            if not math.isfinite(cap) or cap <= 0.0:
                raise ValueError(
                    "AutoFieldSchedule.max_probe_field_mT must be finite and positive"
                )
            object.__setattr__(self, "max_probe_field_mT", cap)
        angular_policy = require_non_empty(
            str(self.angular_policy), "AutoFieldSchedule.angular_policy"
        ).strip().lower()
        if angular_policy not in SUPPORTED_AUTO_FIELD_ANGULAR_POLICIES:
            raise ValueError(
                "AutoFieldSchedule.angular_policy must be one of "
                f"{SUPPORTED_AUTO_FIELD_ANGULAR_POLICIES!r}, got {self.angular_policy!r}"
            )
        object.__setattr__(self, "angular_policy", angular_policy)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "auto_field_schedule",
            "mode": self.mode,
            "auto_min": True if self.auto_min is None else bool(self.auto_min),
            "auto_max": True if self.auto_max is None else bool(self.auto_max),
            "auto_step": True if self.auto_step is None else bool(self.auto_step),
            "margin_factor": float(self.margin_factor),
            "target_points_per_branch": int(self.target_points_per_branch),
            "enable_adaptive_refinement": bool(self.enable_adaptive_refinement),
            "adaptive_min_step_ratio": float(self.adaptive_min_step_ratio),
            "angular_policy": self.angular_policy,
        }
        if self.max_probe_field_mT is not None:
            payload["max_probe_field_mT"] = float(self.max_probe_field_mT)
        return payload


SUPPORTED_HYSTERESIS_SUPERVISOR_MODES = (
    "off",
    "conservative",
    "auto",
    "pbc_realistic",
    "custom",
)
SUPPORTED_SUPERVISOR_TOOL_POLICIES = ("off", "advise", "auto")
SUPPORTED_SUPERVISOR_REALISM_POLICIES = (
    "off",
    "advise",
    "preflight_auto",
    "restart_auto",
)
SUPPORTED_GRAINS_AXIS_DISTRIBUTIONS = (
    "cone",
    "cone_around_axis",
    "uniform_3d",
    "in_plane",
    "uniform_in_plane",
)
SUPPORTED_NUCLEATION_SPOT_PARAMETERS = ("auto", "ku1", "ms")


def _require_supervisor_bool(value: object, name: str) -> bool:
    if not isinstance(value, bool):
        raise TypeError(f"{name} must be bool, got {type(value).__name__}")
    return value


def _require_supervisor_int(
    value: object,
    name: str,
    *,
    min_value: int,
    max_value: int | None = None,
) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{name} must be an int, got {type(value).__name__}")
    if value < min_value or (max_value is not None and value > max_value):
        if max_value is not None:
            raise ValueError(f"{name} must be in [{min_value}, {max_value}], got {value!r}")
        raise ValueError(f"{name} must be >= {min_value}, got {value!r}")
    return int(value)


def _require_supervisor_u64(value: object, name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{name} must be a non-negative 64-bit int, got {type(value).__name__}")
    if value < 0 or value >= (1 << 64):
        raise ValueError(f"{name} must satisfy 0 <= {name} < 2**64, got {value!r}")
    return int(value)


def _require_supervisor_float(
    value: object,
    name: str,
    *,
    min_value: float | None = None,
    exclusive_min: bool = False,
    max_value: float | None = None,
    exclusive_max: bool = False,
) -> float:
    if isinstance(value, bool):
        raise TypeError(f"{name} must be a finite float, got bool")
    numeric = float(value)  # type: ignore[arg-type]
    if not math.isfinite(numeric):
        raise ValueError(f"{name} must be finite, got {value!r}")
    if min_value is not None:
        if exclusive_min and numeric <= min_value:
            raise ValueError(f"{name} must be > {min_value}, got {numeric!r}")
        if not exclusive_min and numeric < min_value:
            raise ValueError(f"{name} must be >= {min_value}, got {numeric!r}")
    if max_value is not None:
        if exclusive_max and numeric >= max_value:
            raise ValueError(f"{name} must be < {max_value}, got {numeric!r}")
        if not exclusive_max and numeric > max_value:
            raise ValueError(f"{name} must be <= {max_value}, got {numeric!r}")
    return numeric


def _require_supervisor_choice(
    value: object,
    allowed: tuple[str, ...],
    name: str,
) -> str:
    if not isinstance(value, str):
        raise TypeError(f"{name} must be a string, got {type(value).__name__}")
    normalized = require_non_empty(value, name).strip().lower()
    if normalized not in allowed:
        raise ValueError(f"{name} must be one of {allowed!r}, got {value!r}")
    return normalized


@dataclass(frozen=True, slots=True)
class AdaptiveFieldStep:
    """Online adaptive field-step and ring-buffer rollback controls for hysteresis sweeps."""

    enable_shrink: bool = True
    enable_grow: bool = True
    min_step_mT: float | None = None
    max_step_mT: float | None = None
    max_dm: float = 0.06
    max_angle_deg: float = 15.0
    max_structural_energy_jump_rel: float = 0.10
    flat_dm: float = 0.004
    flat_chi_per_mT: float = 0.001
    flat_streak: int = 3
    grow_factor: float = 1.6
    shrink_factor: float = 0.5
    rollback_depth: int = 2
    preserve_exact_fields_mT: Sequence[float] = (0.0,)

    def __post_init__(self) -> None:
        _require_supervisor_bool(self.enable_shrink, "AdaptiveFieldStep.enable_shrink")
        _require_supervisor_bool(self.enable_grow, "AdaptiveFieldStep.enable_grow")
        min_step = (
            _require_supervisor_float(
                self.min_step_mT, "AdaptiveFieldStep.min_step_mT", min_value=0.0, exclusive_min=True
            )
            if self.min_step_mT is not None
            else None
        )
        max_step = (
            _require_supervisor_float(
                self.max_step_mT, "AdaptiveFieldStep.max_step_mT", min_value=0.0, exclusive_min=True
            )
            if self.max_step_mT is not None
            else None
        )
        if min_step is not None and max_step is not None and min_step > max_step:
            raise ValueError(
                f"AdaptiveFieldStep.min_step_mT ({min_step}) must be <= max_step_mT ({max_step})"
            )
        object.__setattr__(self, "min_step_mT", min_step)
        object.__setattr__(self, "max_step_mT", max_step)
        object.__setattr__(
            self,
            "max_dm",
            _require_supervisor_float(
                self.max_dm, "AdaptiveFieldStep.max_dm", min_value=0.0, exclusive_min=True, max_value=2.0
            ),
        )
        object.__setattr__(
            self,
            "max_angle_deg",
            _require_supervisor_float(
                self.max_angle_deg,
                "AdaptiveFieldStep.max_angle_deg",
                min_value=0.0,
                exclusive_min=True,
                max_value=180.0,
            ),
        )
        object.__setattr__(
            self,
            "max_structural_energy_jump_rel",
            _require_supervisor_float(
                self.max_structural_energy_jump_rel,
                "AdaptiveFieldStep.max_structural_energy_jump_rel",
                min_value=0.0,
                exclusive_min=True,
            ),
        )
        object.__setattr__(
            self,
            "flat_dm",
            _require_supervisor_float(
                self.flat_dm, "AdaptiveFieldStep.flat_dm", min_value=0.0, exclusive_min=True, max_value=2.0
            ),
        )
        object.__setattr__(
            self,
            "flat_chi_per_mT",
            _require_supervisor_float(
                self.flat_chi_per_mT,
                "AdaptiveFieldStep.flat_chi_per_mT",
                min_value=0.0,
                exclusive_min=True,
            ),
        )
        object.__setattr__(
            self,
            "flat_streak",
            _require_supervisor_int(self.flat_streak, "AdaptiveFieldStep.flat_streak", min_value=1),
        )
        object.__setattr__(
            self,
            "grow_factor",
            _require_supervisor_float(
                self.grow_factor, "AdaptiveFieldStep.grow_factor", min_value=1.0, exclusive_min=True
            ),
        )
        object.__setattr__(
            self,
            "shrink_factor",
            _require_supervisor_float(
                self.shrink_factor,
                "AdaptiveFieldStep.shrink_factor",
                min_value=0.0,
                exclusive_min=True,
                max_value=1.0,
                exclusive_max=True,
            ),
        )
        object.__setattr__(
            self,
            "rollback_depth",
            _require_supervisor_int(
                self.rollback_depth, "AdaptiveFieldStep.rollback_depth", min_value=1, max_value=4
            ),
        )
        if isinstance(self.preserve_exact_fields_mT, (str, bytes)) or not isinstance(
            self.preserve_exact_fields_mT, Sequence
        ):
            raise TypeError("AdaptiveFieldStep.preserve_exact_fields_mT must be a sequence of floats")
        preserved = tuple(
            _require_supervisor_float(v, "AdaptiveFieldStep.preserve_exact_fields_mT")
            for v in self.preserve_exact_fields_mT
        )
        object.__setattr__(self, "preserve_exact_fields_mT", preserved)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "enable_shrink": bool(self.enable_shrink),
            "enable_grow": bool(self.enable_grow),
            "max_dm": float(self.max_dm),
            "max_angle_deg": float(self.max_angle_deg),
            "max_structural_energy_jump_rel": float(self.max_structural_energy_jump_rel),
            "flat_dm": float(self.flat_dm),
            "flat_chi_per_mT": float(self.flat_chi_per_mT),
            "flat_streak": int(self.flat_streak),
            "grow_factor": float(self.grow_factor),
            "shrink_factor": float(self.shrink_factor),
            "rollback_depth": int(self.rollback_depth),
            "preserve_exact_fields_mT": list(self.preserve_exact_fields_mT),
        }
        if self.min_step_mT is not None:
            payload["min_step_mT"] = float(self.min_step_mT)
        if self.max_step_mT is not None:
            payload["max_step_mT"] = float(self.max_step_mT)
        return payload

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> AdaptiveFieldStep:
        if not isinstance(payload, Mapping):
            raise TypeError("AdaptiveFieldStep.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in (
            "enable_shrink",
            "enable_grow",
            "min_step_mT",
            "max_step_mT",
            "max_dm",
            "max_angle_deg",
            "max_structural_energy_jump_rel",
            "flat_dm",
            "flat_chi_per_mT",
            "flat_streak",
            "grow_factor",
            "shrink_factor",
            "rollback_depth",
            "preserve_exact_fields_mT",
        ):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class SaddleProbe:
    """Deterministic variational T=0 saddle-point perturbation probe policy."""

    policy: str = "auto"
    angle_rad: float = 0.02
    include_low_k_modes: bool = True
    min_energy_drop_rel: float = 1e-6
    min_energy_drop_abs_j: float = 1e-22
    probe_every_n_locked: int = 2
    seed: int = 1337

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "policy",
            _require_supervisor_choice(
                self.policy, SUPPORTED_SUPERVISOR_TOOL_POLICIES, "SaddleProbe.policy"
            ),
        )
        object.__setattr__(
            self,
            "angle_rad",
            _require_supervisor_float(
                self.angle_rad,
                "SaddleProbe.angle_rad",
                min_value=0.0,
                exclusive_min=True,
                max_value=math.pi,
            ),
        )
        _require_supervisor_bool(self.include_low_k_modes, "SaddleProbe.include_low_k_modes")
        object.__setattr__(
            self,
            "min_energy_drop_rel",
            _require_supervisor_float(
                self.min_energy_drop_rel, "SaddleProbe.min_energy_drop_rel", min_value=0.0
            ),
        )
        object.__setattr__(
            self,
            "min_energy_drop_abs_j",
            _require_supervisor_float(
                self.min_energy_drop_abs_j, "SaddleProbe.min_energy_drop_abs_j", min_value=0.0
            ),
        )
        object.__setattr__(
            self,
            "probe_every_n_locked",
            _require_supervisor_int(
                self.probe_every_n_locked, "SaddleProbe.probe_every_n_locked", min_value=1
            ),
        )
        object.__setattr__(self, "seed", _require_supervisor_u64(self.seed, "SaddleProbe.seed"))

    def to_ir(self) -> dict[str, object]:
        return {
            "policy": self.policy,
            "angle_rad": float(self.angle_rad),
            "include_low_k_modes": bool(self.include_low_k_modes),
            "min_energy_drop_rel": float(self.min_energy_drop_rel),
            "min_energy_drop_abs_j": float(self.min_energy_drop_abs_j),
            "probe_every_n_locked": int(self.probe_every_n_locked),
            "seed": int(self.seed),
        }

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> SaddleProbe:
        if not isinstance(payload, Mapping):
            raise TypeError("SaddleProbe.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in (
            "policy",
            "angle_rad",
            "include_low_k_modes",
            "min_energy_drop_rel",
            "min_energy_drop_abs_j",
            "probe_every_n_locked",
            "seed",
        ):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class ThermalKickPolicy:
    """In-loop finite-temperature kick + T=0 variational quench escape policy."""

    policy: str = "auto"
    temperature_K: float = 150.0
    duration_s: float = 50e-12
    timestep_s: float = 1e-13
    quench_to_zero_K: bool = True
    seed: int = 271828

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "policy",
            _require_supervisor_choice(
                self.policy, SUPPORTED_SUPERVISOR_TOOL_POLICIES, "ThermalKickPolicy.policy"
            ),
        )
        object.__setattr__(
            self,
            "temperature_K",
            _require_supervisor_float(
                self.temperature_K,
                "ThermalKickPolicy.temperature_K",
                min_value=0.0,
                exclusive_min=True,
            ),
        )
        duration = _require_supervisor_float(
            self.duration_s, "ThermalKickPolicy.duration_s", min_value=0.0, exclusive_min=True
        )
        dt = _require_supervisor_float(
            self.timestep_s, "ThermalKickPolicy.timestep_s", min_value=0.0, exclusive_min=True
        )
        if dt > duration:
            raise ValueError(
                f"ThermalKickPolicy.timestep_s ({dt}) must be <= duration_s ({duration})"
            )
        object.__setattr__(self, "duration_s", duration)
        object.__setattr__(self, "timestep_s", dt)
        _require_supervisor_bool(self.quench_to_zero_K, "ThermalKickPolicy.quench_to_zero_K")
        object.__setattr__(
            self, "seed", _require_supervisor_u64(self.seed, "ThermalKickPolicy.seed")
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "policy": self.policy,
            "temperature_K": float(self.temperature_K),
            "duration_s": float(self.duration_s),
            "timestep_s": float(self.timestep_s),
            "quench_to_zero_K": bool(self.quench_to_zero_K),
            "seed": int(self.seed),
        }

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> ThermalKickPolicy:
        if not isinstance(payload, Mapping):
            raise TypeError("ThermalKickPolicy.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in (
            "policy",
            "temperature_K",
            "duration_s",
            "timestep_s",
            "quench_to_zero_K",
            "seed",
        ):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class IsothermalPolicy:
    """Explicit finite-temperature isothermal hysteresis dwell-and-average policy."""

    temperature_K: float
    dwell_time_s: float = 500e-12
    average_window_s: float = 100e-12
    timestep_s: float = 1e-13
    seed: int = 42

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "temperature_K",
            _require_supervisor_float(
                self.temperature_K,
                "IsothermalPolicy.temperature_K",
                min_value=0.0,
                exclusive_min=True,
            ),
        )
        dwell = _require_supervisor_float(
            self.dwell_time_s, "IsothermalPolicy.dwell_time_s", min_value=0.0, exclusive_min=True
        )
        avg = _require_supervisor_float(
            self.average_window_s,
            "IsothermalPolicy.average_window_s",
            min_value=0.0,
            exclusive_min=True,
        )
        dt = _require_supervisor_float(
            self.timestep_s, "IsothermalPolicy.timestep_s", min_value=0.0, exclusive_min=True
        )
        if avg > dwell:
            raise ValueError(
                f"IsothermalPolicy.average_window_s ({avg}) must be <= dwell_time_s ({dwell})"
            )
        if dt > avg:
            raise ValueError(
                f"IsothermalPolicy.timestep_s ({dt}) must be <= average_window_s ({avg})"
            )
        object.__setattr__(self, "dwell_time_s", dwell)
        object.__setattr__(self, "average_window_s", avg)
        object.__setattr__(self, "timestep_s", dt)
        object.__setattr__(
            self, "seed", _require_supervisor_u64(self.seed, "IsothermalPolicy.seed")
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "temperature_K": float(self.temperature_K),
            "dwell_time_s": float(self.dwell_time_s),
            "average_window_s": float(self.average_window_s),
            "timestep_s": float(self.timestep_s),
            "seed": int(self.seed),
        }

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> IsothermalPolicy:
        if not isinstance(payload, Mapping):
            raise TypeError("IsothermalPolicy.from_ir expects a mapping")
        if "temperature_K" not in payload or payload["temperature_K"] is None:
            raise ValueError("IsothermalPolicy.from_ir requires 'temperature_K'")
        kwargs: dict[str, object] = {"temperature_K": payload["temperature_K"]}
        for key in ("dwell_time_s", "average_window_s", "timestep_s", "seed"):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class GrainsPreset:
    """Model-level polycrystalline Voronoi grain disorder preset."""

    grain_size_m: float = 25e-9
    seed: int = 1337
    ms_std_rel: float = 0.03
    ku1_std_rel: float = 0.05
    axis_distribution: str = "cone"
    cone_angle_rad: float = 0.05
    gb_exchange_scale: float = 1.0
    object_ids: Sequence[str] | None = None

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "grain_size_m",
            _require_supervisor_float(
                self.grain_size_m, "GrainsPreset.grain_size_m", min_value=0.0, exclusive_min=True
            ),
        )
        object.__setattr__(self, "seed", _require_supervisor_u64(self.seed, "GrainsPreset.seed"))
        object.__setattr__(
            self,
            "ms_std_rel",
            _require_supervisor_float(
                self.ms_std_rel, "GrainsPreset.ms_std_rel", min_value=0.0, max_value=0.5
            ),
        )
        object.__setattr__(
            self,
            "ku1_std_rel",
            _require_supervisor_float(
                self.ku1_std_rel, "GrainsPreset.ku1_std_rel", min_value=0.0, max_value=0.5
            ),
        )
        object.__setattr__(
            self,
            "axis_distribution",
            _require_supervisor_choice(
                self.axis_distribution,
                SUPPORTED_GRAINS_AXIS_DISTRIBUTIONS,
                "GrainsPreset.axis_distribution",
            ),
        )
        object.__setattr__(
            self,
            "cone_angle_rad",
            _require_supervisor_float(
                self.cone_angle_rad,
                "GrainsPreset.cone_angle_rad",
                min_value=0.0,
                max_value=math.pi / 2.0,
            ),
        )
        object.__setattr__(
            self,
            "gb_exchange_scale",
            _require_supervisor_float(
                self.gb_exchange_scale,
                "GrainsPreset.gb_exchange_scale",
                min_value=0.0,
                max_value=1.0,
            ),
        )
        if self.object_ids is not None:
            if isinstance(self.object_ids, (str, bytes)) or not isinstance(
                self.object_ids, Sequence
            ):
                raise TypeError("GrainsPreset.object_ids must be a sequence of non-empty strings or None")
            ids = tuple(require_non_empty(str(oid), "GrainsPreset.object_ids[]") for oid in self.object_ids)
            if not ids:
                raise ValueError("GrainsPreset.object_ids must not be empty when provided")
            object.__setattr__(self, "object_ids", ids)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "grain_size_m": float(self.grain_size_m),
            "seed": int(self.seed),
            "ms_std_rel": float(self.ms_std_rel),
            "ku1_std_rel": float(self.ku1_std_rel),
            "axis_distribution": self.axis_distribution,
            "cone_angle_rad": float(self.cone_angle_rad),
            "gb_exchange_scale": float(self.gb_exchange_scale),
        }
        if self.object_ids is not None:
            payload["object_ids"] = list(self.object_ids)
        return payload

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> GrainsPreset:
        if not isinstance(payload, Mapping):
            raise TypeError("GrainsPreset.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in (
            "grain_size_m",
            "seed",
            "ms_std_rel",
            "ku1_std_rel",
            "axis_distribution",
            "cone_angle_rad",
            "gb_exchange_scale",
            "object_ids",
        ):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class NucleationSpot:
    """Model-level radial nucleation defect preset for hysteresis realism."""

    position_frac: tuple[float, float, float] = (0.25, 0.25, 0.5)
    radius_m: float = 20e-9
    parameter: str = "auto"
    scale: float = 0.85
    object_id: str | None = None

    def __post_init__(self) -> None:
        vec = _normalize_finite_vec3(self.position_frac, "NucleationSpot.position_frac")
        if any(c < 0.0 or c > 1.0 for c in vec):
            raise ValueError(
                f"NucleationSpot.position_frac components must be in [0.0, 1.0], got {vec!r}"
            )
        object.__setattr__(self, "position_frac", vec)
        object.__setattr__(
            self,
            "radius_m",
            _require_supervisor_float(
                self.radius_m, "NucleationSpot.radius_m", min_value=0.0, exclusive_min=True
            ),
        )
        object.__setattr__(
            self,
            "parameter",
            _require_supervisor_choice(
                self.parameter, SUPPORTED_NUCLEATION_SPOT_PARAMETERS, "NucleationSpot.parameter"
            ),
        )
        object.__setattr__(
            self,
            "scale",
            _require_supervisor_float(
                self.scale, "NucleationSpot.scale", min_value=0.0, exclusive_min=True, max_value=1.0
            ),
        )
        if self.object_id is not None:
            object.__setattr__(
                self, "object_id", require_non_empty(str(self.object_id), "NucleationSpot.object_id")
            )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "position_frac": list(self.position_frac),
            "radius_m": float(self.radius_m),
            "parameter": self.parameter,
            "scale": float(self.scale),
        }
        if self.object_id is not None:
            payload["object_id"] = self.object_id
        return payload

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> NucleationSpot:
        if not isinstance(payload, Mapping):
            raise TypeError("NucleationSpot.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in ("position_frac", "radius_m", "parameter", "scale", "object_id"):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class SupervisorBudget:
    """Hard per-branch intervention budgets guaranteeing deterministic supervisor termination."""

    max_rollbacks_per_branch: int = 40
    max_probes_per_branch: int = 16
    max_points_per_branch: int = 500
    max_restarts: int = 1

    def __post_init__(self) -> None:
        object.__setattr__(
            self,
            "max_rollbacks_per_branch",
            _require_supervisor_int(
                self.max_rollbacks_per_branch,
                "SupervisorBudget.max_rollbacks_per_branch",
                min_value=0,
            ),
        )
        object.__setattr__(
            self,
            "max_probes_per_branch",
            _require_supervisor_int(
                self.max_probes_per_branch, "SupervisorBudget.max_probes_per_branch", min_value=0
            ),
        )
        object.__setattr__(
            self,
            "max_points_per_branch",
            _require_supervisor_int(
                self.max_points_per_branch, "SupervisorBudget.max_points_per_branch", min_value=1
            ),
        )
        object.__setattr__(
            self,
            "max_restarts",
            _require_supervisor_int(self.max_restarts, "SupervisorBudget.max_restarts", min_value=0),
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "max_rollbacks_per_branch": int(self.max_rollbacks_per_branch),
            "max_probes_per_branch": int(self.max_probes_per_branch),
            "max_points_per_branch": int(self.max_points_per_branch),
            "max_restarts": int(self.max_restarts),
        }

    @classmethod
    def from_ir(cls, payload: Mapping[str, object]) -> SupervisorBudget:
        if not isinstance(payload, Mapping):
            raise TypeError("SupervisorBudget.from_ir expects a mapping")
        kwargs: dict[str, object] = {}
        for key in (
            "max_rollbacks_per_branch",
            "max_probes_per_branch",
            "max_points_per_branch",
            "max_restarts",
        ):
            if key in payload and payload[key] is not None:
                kwargs[key] = payload[key]
        return cls(**kwargs)  # type: ignore[arg-type]


@dataclass(frozen=True, slots=True)
class HysteresisSupervisor:
    """Online verification, rollback, adaptive stepping, and saddle-escape supervisor for hysteresis sweeps."""

    mode: str = "auto"
    adaptive_step: AdaptiveFieldStep | None = None
    solver_escalation: str | None = None
    perturbation_probe: SaddleProbe | None = None
    thermal_kick: ThermalKickPolicy | None = None
    isothermal: IsothermalPolicy | None = None
    grains_policy: str | None = None
    grains_preset: GrainsPreset | None = None
    nucleation_spot_policy: str | None = None
    nucleation_spot: NucleationSpot | None = None
    budget: SupervisorBudget | None = None

    @classmethod
    def off(cls) -> HysteresisSupervisor:
        """Disable the hysteresis supervisor completely (zero overhead)."""
        return cls(mode="off")

    @classmethod
    def conservative(cls) -> HysteresisSupervisor:
        """Shrink step and escalate solver automatically; advise on saddle probes and realism."""
        return cls(mode="conservative")

    @classmethod
    def auto(cls) -> HysteresisSupervisor:
        """Full online adaptive step (shrink+grow), solver escalation, and variational saddle escape."""
        return cls(mode="auto")

    @classmethod
    def pbc_realistic(
        cls,
        *,
        grains_preset: GrainsPreset | None = None,
    ) -> HysteresisSupervisor:
        """Auto supervisor plus preflight polycrystalline Voronoi grains under ideal PBC."""
        return cls(mode="pbc_realistic", grains_preset=grains_preset)

    def __post_init__(self) -> None:
        mode = _require_supervisor_choice(
            self.mode, SUPPORTED_HYSTERESIS_SUPERVISOR_MODES, "HysteresisSupervisor.mode"
        )
        object.__setattr__(self, "mode", mode)

        if self.adaptive_step is not None and not isinstance(self.adaptive_step, AdaptiveFieldStep):
            raise TypeError("HysteresisSupervisor.adaptive_step must be AdaptiveFieldStep or None")
        if self.perturbation_probe is not None and not isinstance(
            self.perturbation_probe, SaddleProbe
        ):
            raise TypeError("HysteresisSupervisor.perturbation_probe must be SaddleProbe or None")
        if self.thermal_kick is not None and not isinstance(self.thermal_kick, ThermalKickPolicy):
            raise TypeError("HysteresisSupervisor.thermal_kick must be ThermalKickPolicy or None")
        if self.isothermal is not None and not isinstance(self.isothermal, IsothermalPolicy):
            raise TypeError("HysteresisSupervisor.isothermal must be IsothermalPolicy or None")
        if self.grains_preset is not None and not isinstance(self.grains_preset, GrainsPreset):
            raise TypeError("HysteresisSupervisor.grains_preset must be GrainsPreset or None")
        if self.nucleation_spot is not None and not isinstance(
            self.nucleation_spot, NucleationSpot
        ):
            raise TypeError("HysteresisSupervisor.nucleation_spot must be NucleationSpot or None")
        if self.budget is not None and not isinstance(self.budget, SupervisorBudget):
            raise TypeError("HysteresisSupervisor.budget must be SupervisorBudget or None")

        if self.solver_escalation is not None:
            object.__setattr__(
                self,
                "solver_escalation",
                _require_supervisor_choice(
                    self.solver_escalation,
                    SUPPORTED_SUPERVISOR_TOOL_POLICIES,
                    "HysteresisSupervisor.solver_escalation",
                ),
            )
        if self.grains_policy is not None:
            object.__setattr__(
                self,
                "grains_policy",
                _require_supervisor_choice(
                    self.grains_policy,
                    SUPPORTED_SUPERVISOR_REALISM_POLICIES,
                    "HysteresisSupervisor.grains_policy",
                ),
            )
        if self.nucleation_spot_policy is not None:
            object.__setattr__(
                self,
                "nucleation_spot_policy",
                _require_supervisor_choice(
                    self.nucleation_spot_policy,
                    SUPPORTED_SUPERVISOR_REALISM_POLICIES,
                    "HysteresisSupervisor.nucleation_spot_policy",
                ),
            )

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "mode": self.mode,
        }
        if self.adaptive_step is not None:
            payload["adaptive_step"] = self.adaptive_step.to_ir()
        if self.solver_escalation is not None:
            payload["solver_escalation"] = self.solver_escalation
        if self.perturbation_probe is not None:
            payload["perturbation_probe"] = self.perturbation_probe.to_ir()
        if self.thermal_kick is not None:
            payload["thermal_kick"] = self.thermal_kick.to_ir()
        if self.isothermal is not None:
            payload["isothermal"] = self.isothermal.to_ir()
        if self.grains_policy is not None:
            payload["grains_policy"] = self.grains_policy
        if self.grains_preset is not None:
            payload["grains_preset"] = self.grains_preset.to_ir()
        if self.nucleation_spot_policy is not None:
            payload["nucleation_spot_policy"] = self.nucleation_spot_policy
        if self.nucleation_spot is not None:
            payload["nucleation_spot"] = self.nucleation_spot.to_ir()
        if self.budget is not None:
            payload["budget"] = self.budget.to_ir()
        return payload

    @classmethod
    def from_ir(cls, payload: str | Mapping[str, object]) -> HysteresisSupervisor:
        if isinstance(payload, str):
            return coerce_hysteresis_supervisor(payload)  # type: ignore[return-value]
        if not isinstance(payload, Mapping):
            raise TypeError("HysteresisSupervisor.from_ir expects a string preset or mapping")
        mode = str(payload.get("mode", "auto"))
        kwargs: dict[str, object] = {"mode": mode}
        if isinstance(payload.get("adaptive_step"), Mapping):
            kwargs["adaptive_step"] = AdaptiveFieldStep.from_ir(payload["adaptive_step"])  # type: ignore[arg-type]
        if payload.get("solver_escalation") is not None:
            kwargs["solver_escalation"] = str(payload["solver_escalation"])
        if isinstance(payload.get("perturbation_probe"), Mapping):
            kwargs["perturbation_probe"] = SaddleProbe.from_ir(payload["perturbation_probe"])  # type: ignore[arg-type]
        if isinstance(payload.get("thermal_kick"), Mapping):
            kwargs["thermal_kick"] = ThermalKickPolicy.from_ir(payload["thermal_kick"])  # type: ignore[arg-type]
        if isinstance(payload.get("isothermal"), Mapping):
            kwargs["isothermal"] = IsothermalPolicy.from_ir(payload["isothermal"])  # type: ignore[arg-type]
        if payload.get("grains_policy") is not None:
            kwargs["grains_policy"] = str(payload["grains_policy"])
        if isinstance(payload.get("grains_preset"), Mapping):
            kwargs["grains_preset"] = GrainsPreset.from_ir(payload["grains_preset"])  # type: ignore[arg-type]
        if payload.get("nucleation_spot_policy") is not None:
            kwargs["nucleation_spot_policy"] = str(payload["nucleation_spot_policy"])
        if isinstance(payload.get("nucleation_spot"), Mapping):
            kwargs["nucleation_spot"] = NucleationSpot.from_ir(payload["nucleation_spot"])  # type: ignore[arg-type]
        if isinstance(payload.get("budget"), Mapping):
            kwargs["budget"] = SupervisorBudget.from_ir(payload["budget"])  # type: ignore[arg-type]
        return cls(**kwargs)  # type: ignore[arg-type]


def coerce_hysteresis_supervisor(
    value: str | HysteresisSupervisor | None,
) -> HysteresisSupervisor | None:
    """Coerce a preset name or HysteresisSupervisor instance into a canonical instance."""
    if value is None:
        return None
    if isinstance(value, HysteresisSupervisor):
        return value
    if isinstance(value, str):
        normalized = require_non_empty(value, "supervisor").strip().lower()
        if normalized == "off":
            return HysteresisSupervisor.off()
        if normalized == "conservative":
            return HysteresisSupervisor.conservative()
        if normalized == "auto":
            return HysteresisSupervisor.auto()
        if normalized == "pbc_realistic":
            return HysteresisSupervisor.pbc_realistic()
        if normalized == "custom":
            raise ValueError(
                "supervisor='custom' requires an explicit fm.HysteresisSupervisor(mode='custom', ...) instance"
            )
        raise ValueError(
            "supervisor must be 'off', 'conservative', 'auto', 'pbc_realistic', "
            f"a HysteresisSupervisor instance, or None; got {value!r}"
        )
    raise TypeError(
        f"supervisor must be a preset str, HysteresisSupervisor, or None; got {type(value).__name__}"
    )


def _normalize_dense_windows(windows: Sequence[FieldWindow]) -> tuple[FieldWindow, ...]:
    normalized = tuple(windows)
    by_start = sorted(
        (
            (window.center_mT - window.half_width_mT, window.center_mT + window.half_width_mT, window)
            for window in normalized
        ),
        key=lambda item: (item[0], item[1]),
    )
    previous_end: float | None = None
    previous_window: FieldWindow | None = None
    for start, end, window in by_start:
        if previous_end is not None and start < previous_end and previous_window is not None:
            if window.priority is None or previous_window.priority is None:
                raise ValueError("overlapping FieldWindow ranges require explicit priority")
            if window.priority == previous_window.priority:
                raise ValueError("overlapping FieldWindow ranges require distinct priority values")
        previous_end = max(previous_end, end) if previous_end is not None else end
        previous_window = window
    return normalized


def _require_supported_settle_non_convergence(policy: str) -> str:
    normalized = require_non_empty(policy, "on_non_convergence")
    if normalized not in SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES:
        supported = ", ".join(sorted(SUPPORTED_SETTLE_NON_CONVERGENCE_POLICIES))
        raise ValueError(f"on_non_convergence must be one of: {supported}")
    return normalized


def _settle_step_non_convergence(step: SettleStep) -> str:
    if isinstance(step, (RelaxStep, MinimizeStep, DynamicsSettleStep)):
        return step.on_non_convergence
    raise ValueError("settle pipeline steps must be RelaxStep, MinimizeStep, or DynamicsSettleStep")


def _validate_settle_retry_policy(
    on_non_convergence: str,
    retry_timestep_scale: float | None,
    retry_max_attempts: int | None,
) -> None:
    if retry_timestep_scale is not None:
        require_positive(retry_timestep_scale, "retry_timestep_scale")
        if retry_timestep_scale >= 1.0:
            raise ValueError("retry_timestep_scale must be smaller than 1.0")
    if retry_max_attempts is not None and retry_max_attempts <= 0:
        raise ValueError("retry_max_attempts must be positive")
    if on_non_convergence == "retry_with_smaller_dt" and retry_timestep_scale is None:
        raise ValueError("retry_with_smaller_dt requires retry_timestep_scale")


def _require_supported_settle_applies_to(value: object | None) -> object | None:
    if value is None:
        return None
    if isinstance(value, str):
        normalized = require_non_empty(value, "applies_to")
        if normalized not in SUPPORTED_SETTLE_APPLIES_TO:
            supported = ", ".join(sorted(SUPPORTED_SETTLE_APPLIES_TO))
            raise ValueError(f"applies_to must be one of: {supported}")
        return normalized
    if isinstance(value, Sequence):
        normalized = [
            _require_supported_settle_applies_to(item)
            for item in value
            if item is not None
        ]
        if not normalized:
            raise ValueError("applies_to list must not be empty")
        return normalized
    if isinstance(value, Mapping):
        kind = require_non_empty(str(value.get("kind", "")), "applies_to.kind")
        if kind not in SUPPORTED_SETTLE_APPLIES_TO_OBJECT_KINDS:
            supported = ", ".join(sorted(SUPPORTED_SETTLE_APPLIES_TO_OBJECT_KINDS))
            raise ValueError(f"applies_to.kind must be one of: {supported}")
        if kind == "branch_id":
            require_non_empty(str(value.get("branch_id", "")), "applies_to.branch_id")
        if kind == "point_selector":
            point_ids = value.get("point_ids")
            if (
                not isinstance(point_ids, Sequence)
                or isinstance(point_ids, (str, bytes))
                or not point_ids
                or any(not isinstance(point_id, int) or point_id < 0 for point_id in point_ids)
            ):
                raise ValueError("applies_to.point_ids must be a non-empty list of point ids")
        return dict(value)
    raise TypeError("applies_to must be a string, list, mapping, or None")


def _require_supported_settle_stop_criteria(value: object | None) -> object | None:
    if value is None:
        return None
    if isinstance(value, str):
        normalized = require_non_empty(value, "stop_criteria")
        if normalized not in SUPPORTED_SETTLE_STOP_CRITERIA:
            supported = ", ".join(sorted(SUPPORTED_SETTLE_STOP_CRITERIA))
            raise ValueError(f"stop_criteria must be one of: {supported}")
        return normalized
    if isinstance(value, Sequence):
        normalized = [
            _require_supported_settle_stop_criteria(item)
            for item in value
            if item is not None
        ]
        if not normalized:
            raise ValueError("stop_criteria list must not be empty")
        return normalized
    if isinstance(value, Mapping):
        kind = require_non_empty(str(value.get("kind", "")), "stop_criteria.kind")
        if kind not in SUPPORTED_SETTLE_STOP_CRITERIA_GROUPS:
            supported = ", ".join(sorted(SUPPORTED_SETTLE_STOP_CRITERIA_GROUPS))
            raise ValueError(f"stop_criteria.kind must be one of: {supported}")
        criteria = value.get("criteria")
        if not isinstance(criteria, Sequence) or isinstance(criteria, str):
            raise ValueError("stop_criteria.criteria must be a non-empty list")
        normalized_criteria = [
            _require_supported_settle_stop_criteria(item)
            for item in criteria
            if item is not None
        ]
        if not normalized_criteria:
            raise ValueError("stop_criteria.criteria must not be empty")
        return {"kind": kind, "criteria": normalized_criteria}
    raise TypeError("stop_criteria must be a string, list, mapping, or None")


def _validate_settle_physical_time(method: str, max_physical_time_s: float | None) -> None:
    if max_physical_time_s is None:
        return
    if method in DIRECT_MINIMIZER_RELAXATION_ALGORITHMS:
        raise ValueError(
            f"{method} is a direct minimizer and does not advance physical time; "
            "max_physical_time_s is unsupported. Use max_pseudotime_s or "
            'method="llg_overdamped" for physical-time relaxation.'
        )


class SettleStep:
    pass


@dataclass(frozen=True, slots=True)
class RelaxStep(SettleStep):
    method: str = "llg_overdamped"
    alpha: float = 1.0
    torque_tolerance: float = 1e-5
    max_steps: int = 10000
    applies_to: object | None = None
    stop_criteria: object | None = None
    timestep_s: float | None = None
    max_pseudotime_s: float | None = None
    max_physical_time_s: float | None = None
    on_non_convergence: str = "continue_with_warning"
    retry_timestep_scale: float | None = None
    retry_max_attempts: int | None = None

    def __post_init__(self) -> None:
        require_positive(self.alpha, "alpha")
        require_positive(self.torque_tolerance, "torque_tolerance")
        if self.max_steps <= 0:
            raise ValueError("max_steps must be positive")
        if self.timestep_s is not None:
            require_positive(self.timestep_s, "timestep_s")
        if self.max_pseudotime_s is not None:
            require_positive(self.max_pseudotime_s, "max_pseudotime_s")
        if self.max_physical_time_s is not None:
            require_positive(self.max_physical_time_s, "max_physical_time_s")
        _validate_settle_physical_time(self.method, self.max_physical_time_s)
        policy = _require_supported_settle_non_convergence(self.on_non_convergence)
        _validate_settle_retry_policy(policy, self.retry_timestep_scale, self.retry_max_attempts)
        object.__setattr__(
            self, "applies_to", _require_supported_settle_applies_to(self.applies_to)
        )
        object.__setattr__(
            self,
            "stop_criteria",
            _require_supported_settle_stop_criteria(self.stop_criteria),
        )

    def to_ir(self) -> dict[str, object]:
        payload = {
            "kind": "relax",
            "method": self.method,
            "alpha": self.alpha,
            "torque_tolerance": self.torque_tolerance,
            "max_steps": self.max_steps,
            "on_non_convergence": self.on_non_convergence,
        }
        if self.applies_to is not None:
            payload["applies_to"] = self.applies_to
        if self.stop_criteria is not None:
            payload["stop_criteria"] = self.stop_criteria
        if self.timestep_s is not None:
            payload["timestep_s"] = self.timestep_s
        if self.max_pseudotime_s is not None:
            payload["max_pseudotime_s"] = self.max_pseudotime_s
        if self.max_physical_time_s is not None:
            payload["max_physical_time_s"] = self.max_physical_time_s
        if self.retry_timestep_scale is not None:
            payload["retry_timestep_scale"] = self.retry_timestep_scale
        if self.retry_max_attempts is not None:
            payload["retry_max_attempts"] = self.retry_max_attempts
        return payload


@dataclass(frozen=True, slots=True)
class MinimizeStep(SettleStep):
    method: str = "projected_gradient_bb"
    torque_tolerance: float = 5e-5
    energy_tolerance: float = 1e-20
    max_steps: int = 2000
    applies_to: object | None = None
    stop_criteria: object | None = None
    timestep_s: float | None = None
    max_pseudotime_s: float | None = None
    max_physical_time_s: float | None = None
    on_non_convergence: str = "run_next_algorithm"
    retry_timestep_scale: float | None = None
    retry_max_attempts: int | None = None

    def __post_init__(self) -> None:
        require_positive(self.torque_tolerance, "torque_tolerance")
        require_positive(self.energy_tolerance, "energy_tolerance")
        if self.max_steps <= 0:
            raise ValueError("max_steps must be positive")
        if self.timestep_s is not None:
            require_positive(self.timestep_s, "timestep_s")
        if self.max_pseudotime_s is not None:
            require_positive(self.max_pseudotime_s, "max_pseudotime_s")
        if self.max_physical_time_s is not None:
            require_positive(self.max_physical_time_s, "max_physical_time_s")
        _validate_settle_physical_time(self.method, self.max_physical_time_s)
        policy = _require_supported_settle_non_convergence(self.on_non_convergence)
        _validate_settle_retry_policy(policy, self.retry_timestep_scale, self.retry_max_attempts)
        object.__setattr__(
            self, "applies_to", _require_supported_settle_applies_to(self.applies_to)
        )
        object.__setattr__(
            self,
            "stop_criteria",
            _require_supported_settle_stop_criteria(self.stop_criteria),
        )

    def to_ir(self) -> dict[str, object]:
        payload = {
            "kind": "minimize",
            "method": self.method,
            "torque_tolerance": self.torque_tolerance,
            "energy_tolerance": self.energy_tolerance,
            "max_steps": self.max_steps,
            "on_non_convergence": self.on_non_convergence,
        }
        if self.applies_to is not None:
            payload["applies_to"] = self.applies_to
        if self.stop_criteria is not None:
            payload["stop_criteria"] = self.stop_criteria
        if self.timestep_s is not None:
            payload["timestep_s"] = self.timestep_s
        if self.max_pseudotime_s is not None:
            payload["max_pseudotime_s"] = self.max_pseudotime_s
        if self.max_physical_time_s is not None:
            payload["max_physical_time_s"] = self.max_physical_time_s
        if self.retry_timestep_scale is not None:
            payload["retry_timestep_scale"] = self.retry_timestep_scale
        if self.retry_max_attempts is not None:
            payload["retry_max_attempts"] = self.retry_max_attempts
        return payload


@dataclass(frozen=True, slots=True)
class DynamicsSettleStep(SettleStep):
    method: str = "heun_dynamics_settle"
    damping: float = 1.0
    max_steps: int = 10000
    applies_to: object | None = None
    stop_criteria: object | None = None
    timestep_s: float | None = None
    max_pseudotime_s: float | None = None
    max_physical_time_s: float | None = None
    on_non_convergence: str = "continue_with_warning"
    retry_timestep_scale: float | None = None
    retry_max_attempts: int | None = None

    def __post_init__(self) -> None:
        require_positive(self.damping, "damping")
        if self.max_steps <= 0:
            raise ValueError("max_steps must be positive")
        if self.timestep_s is not None:
            require_positive(self.timestep_s, "timestep_s")
        if self.max_pseudotime_s is not None:
            require_positive(self.max_pseudotime_s, "max_pseudotime_s")
        if self.max_physical_time_s is not None:
            require_positive(self.max_physical_time_s, "max_physical_time_s")
        if self.stop_criteria is not None:
            raise ValueError(
                "DynamicsSettleStep stop_criteria is unsupported because dynamics-settle "
                "is duration-based; use RelaxStep or MinimizeStep for convergence criteria."
            )
        policy = _require_supported_settle_non_convergence(self.on_non_convergence)
        _validate_settle_retry_policy(policy, self.retry_timestep_scale, self.retry_max_attempts)
        object.__setattr__(
            self, "applies_to", _require_supported_settle_applies_to(self.applies_to)
        )

    def to_ir(self) -> dict[str, object]:
        payload = {
            "kind": "dynamics_settle",
            "method": self.method,
            "damping": self.damping,
            "max_steps": self.max_steps,
            "on_non_convergence": self.on_non_convergence,
        }
        if self.applies_to is not None:
            payload["applies_to"] = self.applies_to
        if self.stop_criteria is not None:
            payload["stop_criteria"] = self.stop_criteria
        if self.timestep_s is not None:
            payload["timestep_s"] = self.timestep_s
        if self.max_pseudotime_s is not None:
            payload["max_pseudotime_s"] = self.max_pseudotime_s
        if self.max_physical_time_s is not None:
            payload["max_physical_time_s"] = self.max_physical_time_s
        if self.retry_timestep_scale is not None:
            payload["retry_timestep_scale"] = self.retry_timestep_scale
        if self.retry_max_attempts is not None:
            payload["retry_max_attempts"] = self.retry_max_attempts
        return payload


@dataclass(frozen=True, slots=True)
class SettleBranch:
    when: str
    run: SettleStep

    def __post_init__(self) -> None:
        object.__setattr__(self, "when", require_non_empty(self.when, "SettleBranch.when"))

    def to_ir(self) -> dict[str, object]:
        return {
            "when": self.when,
            "run": self.run.to_ir(),
        }


@dataclass(frozen=True, slots=True)
class SettlePipeline:
    steps: Sequence[SettleStep]

    def __post_init__(self) -> None:
        steps = tuple(self.steps)
        if not steps:
            raise ValueError("SettlePipeline requires at least one step")
        for idx, step in enumerate(steps):
            if _settle_step_non_convergence(step) == "run_next_algorithm" and idx == len(steps) - 1:
                raise ValueError("run_next_algorithm requires a following step")
        object.__setattr__(self, "steps", steps)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "sequence",
            "steps": [step.to_ir() for step in self.steps],
        }


@dataclass(frozen=True, slots=True)
class SettleTree:
    default: SettleStep
    branches: Sequence[SettleBranch]

    def __post_init__(self) -> None:
        branches = tuple(self.branches)
        if _settle_step_non_convergence(self.default) == "run_next_algorithm" and not any(
            branch.when in {"non_converged", "fallback", "run_next_algorithm"} for branch in branches
        ):
            raise ValueError("run_next_algorithm requires a non_converged fallback branch")
        object.__setattr__(self, "branches", branches)

    def to_ir(self) -> dict[str, object]:
        return {
            "kind": "tree",
            "default": self.default.to_ir(),
            "branches": [b.to_ir() for b in self.branches],
        }


@dataclass(frozen=True, slots=True)
class Hysteresis:
    outputs: Sequence[TimeOutputSpec]
    field_min_mT: float | Literal["auto"] | None = None
    field_max_mT: float | Literal["auto"] | None = None
    field_step_mT: float | Literal["auto"] | None = None
    field_values_mT: Sequence[float] | None = None
    direction: tuple[float, float, float] | None = None
    orientation: FieldOrientation | None = None
    measurement_axis: str | MeasurementAxis = "field_axis"
    angular_family: HysteresisAngularFamily | None = None
    initial_protocol: str = "positive_saturation"
    initial_state_ref: str | None = None
    saturation: SaturationProbe | None = None
    branch_mode: str = "major_loop"
    settle_pipeline: SettlePipeline | SettleTree | None = None
    storage: HysteresisStorage | None = None
    field_schedule: PiecewiseFieldSchedule | None = None
    schedule_refinements: Sequence[FieldWindow] | None = None
    adaptive_refinement: AdaptiveRefinement | None = None
    auto_field_schedule: AutoFieldSchedule | None = None
    minor_loops: Sequence[MinorLoop] | None = None
    record_electrical: bool = False
    per_layer_magnetization: bool = False
    dc_bias_current: float = 0.0
    circuit_id: str | None = None
    # Constant mu0*H_bias in mT added to every point: H_i = H_bias + h_i u_H.
    bias_field_mT: tuple[float, float, float] | None = None
    supervisor: str | HysteresisSupervisor | None = None
    dynamics: MagneticDynamics | None = None
    _table_autosave: TableAutosave | None = field(default=None, repr=False)

    def __post_init__(self) -> None:
        def _parse_bound_or_auto(raw: object, name: str, *, non_zero: bool = False) -> tuple[float | None, bool]:
            if raw is None:
                return None, False
            if isinstance(raw, str):
                if raw.strip().lower() == "auto":
                    return None, True
                raise ValueError(f"{name} must be a finite float or 'auto', got {raw!r}")
            if isinstance(raw, bool):
                raise TypeError(f"{name} must be a finite float or 'auto', got bool")
            val = float(raw)
            if not math.isfinite(val):
                raise ValueError(f"{name} must be finite")
            if non_zero and val == 0.0:
                raise ValueError(f"{name} must not be zero")
            return val, False

        field_min_num, min_is_auto = _parse_bound_or_auto(self.field_min_mT, "field_min_mT")
        field_max_num, max_is_auto = _parse_bound_or_auto(self.field_max_mT, "field_max_mT")
        field_step_num, step_is_auto = _parse_bound_or_auto(
            self.field_step_mT, "field_step_mT", non_zero=True
        )
        object.__setattr__(self, "field_min_mT", field_min_num)
        object.__setattr__(self, "field_max_mT", field_max_num)
        object.__setattr__(self, "field_step_mT", field_step_num)

        if self.auto_field_schedule is not None and not isinstance(
            self.auto_field_schedule, AutoFieldSchedule
        ):
            raise TypeError("auto_field_schedule must be an AutoFieldSchedule or None")

        if min_is_auto or max_is_auto or step_is_auto or self.auto_field_schedule is not None:
            if self.field_values_mT is not None or self.field_schedule is not None:
                raise ValueError(
                    "auto_field_schedule / 'auto' bounds cannot be combined with explicit "
                    "field_values_mT or piecewise field_schedule"
                )
            base = self.auto_field_schedule or AutoFieldSchedule(
                auto_min=min_is_auto,
                auto_max=max_is_auto,
                auto_step=step_is_auto,
            )
            if self.auto_field_schedule is not None:
                if base.auto_min is True and field_min_num is not None:
                    raise ValueError(
                        "cannot specify both numeric field_min_mT and AutoFieldSchedule(auto_min=True)"
                    )
                if base.auto_max is True and field_max_num is not None:
                    raise ValueError(
                        "cannot specify both numeric field_max_mT and AutoFieldSchedule(auto_max=True)"
                    )
                if base.auto_step is True and field_step_num is not None:
                    raise ValueError(
                        "cannot specify both numeric field_step_mT and AutoFieldSchedule(auto_step=True)"
                    )
                resolved_auto_min = (
                    True
                    if min_is_auto
                    else (
                        (field_min_num is None)
                        if base.auto_min is None
                        else bool(base.auto_min)
                    )
                )
                resolved_auto_max = (
                    True
                    if max_is_auto
                    else (
                        (field_max_num is None)
                        if base.auto_max is None
                        else bool(base.auto_max)
                    )
                )
                resolved_auto_step = (
                    True
                    if step_is_auto
                    else (
                        (field_step_num is None)
                        if base.auto_step is None
                        else bool(base.auto_step)
                    )
                )
                resolved_schedule = AutoFieldSchedule(
                    mode=base.mode,
                    auto_min=resolved_auto_min,
                    auto_max=resolved_auto_max,
                    auto_step=resolved_auto_step,
                    margin_factor=base.margin_factor,
                    target_points_per_branch=base.target_points_per_branch,
                    enable_adaptive_refinement=base.enable_adaptive_refinement,
                    adaptive_min_step_ratio=base.adaptive_min_step_ratio,
                    max_probe_field_mT=base.max_probe_field_mT,
                    angular_policy=base.angular_policy,
                )
            else:
                resolved_schedule = base
            object.__setattr__(self, "auto_field_schedule", resolved_schedule)
        if self.field_values_mT is not None and not self.field_values_mT:
            raise ValueError("field_values_mT must not be empty")
        if self.field_values_mT is not None:
            values = tuple(float(value) for value in self.field_values_mT)
            if not all(math.isfinite(value) for value in values):
                raise ValueError("field_values_mT must contain finite values")
            object.__setattr__(self, "field_values_mT", values)
        if self.direction is not None:
            direction = _normalize_finite_vec3(self.direction, "direction")
            norm_sq = sum(component * component for component in direction)
            if norm_sq <= 1e-30:
                raise ValueError("direction must not be the zero vector")
            object.__setattr__(self, "direction", direction)
        if isinstance(self.measurement_axis, MeasurementAxis):
            measurement_axis: str | MeasurementAxis = self.measurement_axis
        else:
            measurement_axis_name = require_non_empty(
                str(self.measurement_axis),
                "measurement_axis",
            )
            if measurement_axis_name not in SUPPORTED_HYSTERESIS_MEASUREMENT_AXES:
                supported = ", ".join(sorted((*SUPPORTED_HYSTERESIS_MEASUREMENT_AXES, "custom")))
                raise ValueError(
                    "measurement_axis must be one of field_axis, sample_normal, easy_axis, "
                    f"or fm.MeasurementAxis.custom(vector); supported names: {supported}"
                )
            measurement_axis = measurement_axis_name
        object.__setattr__(self, "measurement_axis", measurement_axis)
        if self.angular_family is not None and not isinstance(
            self.angular_family, HysteresisAngularFamily
        ):
            raise ValueError("angular_family must be a HysteresisAngularFamily")
        if self.initial_protocol not in SUPPORTED_HYSTERESIS_INITIAL_PROTOCOLS:
            supported = ", ".join(sorted(SUPPORTED_HYSTERESIS_INITIAL_PROTOCOLS))
            raise ValueError(f"initial_protocol must be one of: {supported}")
        if self.initial_protocol == "checkpoint":
            initial_state_ref = require_non_empty(
                self.initial_state_ref,
                "initial_state_ref",
            )
            object.__setattr__(self, "initial_state_ref", initial_state_ref)
        if self.branch_mode not in SUPPORTED_HYSTERESIS_BRANCH_MODES:
            supported = ", ".join(sorted(SUPPORTED_HYSTERESIS_BRANCH_MODES))
            raise ValueError(f"branch_mode must be one of: {supported}")
        if self.schedule_refinements is not None:
            object.__setattr__(
                self,
                "schedule_refinements",
                _normalize_dense_windows(self.schedule_refinements),
            )
        if self.minor_loops is not None:
            object.__setattr__(self, "minor_loops", tuple(self.minor_loops))
        if not isinstance(self.record_electrical, bool):
            raise TypeError("record_electrical must be bool")
        if not isinstance(self.per_layer_magnetization, bool):
            raise TypeError("per_layer_magnetization must be bool")
        dc_bias = float(self.dc_bias_current)
        if not math.isfinite(dc_bias):
            raise ValueError("dc_bias_current must be finite")
        object.__setattr__(self, "dc_bias_current", dc_bias)
        if self.circuit_id is not None:
            object.__setattr__(self, "circuit_id", require_non_empty(str(self.circuit_id), "circuit_id"))
        if self.bias_field_mT is not None:
            object.__setattr__(
                self,
                "bias_field_mT",
                _normalize_finite_vec3(self.bias_field_mT, "bias_field_mT"),
            )
        object.__setattr__(self, "supervisor", coerce_hysteresis_supervisor(self.supervisor))
        if self.dynamics is not None:
            if isinstance(self.dynamics, LLBDynamics):
                raise ValueError("Hysteresis does not support LLB dynamics; use LLG dynamics")
            if not isinstance(self.dynamics, LLG):
                raise TypeError("dynamics must be LLG or None")

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "kind": "hysteresis",
            "field_unit_provenance": dict(DEFAULT_HYSTERESIS_FIELD_UNIT_PROVENANCE),
            "measurement_axis": (
                self.measurement_axis.to_ir()
                if isinstance(self.measurement_axis, MeasurementAxis)
                else self.measurement_axis
            ),
            "initial_protocol": self.initial_protocol,
            "branch_mode": self.branch_mode,
            "sampling": {"outputs": [output.to_ir() for output in self.outputs]},
        }
        if self.initial_state_ref is not None:
            payload["initial_state_ref"] = self.initial_state_ref
        if self.field_min_mT is not None:
            payload["field_min_mT"] = self.field_min_mT
        if self.field_max_mT is not None:
            payload["field_max_mT"] = self.field_max_mT
        if self.field_step_mT is not None:
            payload["field_step_mT"] = self.field_step_mT
        if self.field_values_mT is not None:
            payload["field_values_mT"] = list(self.field_values_mT)
        if self.direction is not None:
            payload["direction"] = list(self.direction)
        if self.orientation is not None:
            payload["orientation"] = self.orientation.to_ir()
        if self.angular_family is not None:
            payload["angular_family"] = self.angular_family.to_ir()
        if self.saturation is not None:
            payload["saturation"] = self.saturation.to_ir()
        if self.settle_pipeline is not None:
            payload["settle_pipeline"] = self.settle_pipeline.to_ir()
        if self.storage is not None:
            payload["storage"] = self.storage.to_ir()
        if self.field_schedule is not None:
            payload["field_schedule"] = self.field_schedule.to_ir()
        if self.schedule_refinements is not None:
            payload["schedule_refinements"] = [w.to_ir() for w in self.schedule_refinements]
        if self.adaptive_refinement is not None:
            payload["adaptive_refinement"] = self.adaptive_refinement.to_ir()
        if self.auto_field_schedule is not None:
            payload["auto_field_schedule"] = self.auto_field_schedule.to_ir()
        if self.minor_loops is not None:
            payload["minor_loops"] = [l.to_ir() for l in self.minor_loops]
        if self.record_electrical:
            payload["record_electrical"] = True
        if self.per_layer_magnetization:
            payload["per_layer_magnetization"] = True
        if self.dc_bias_current != 0.0:
            payload["dc_bias_current"] = self.dc_bias_current
        if self.circuit_id is not None:
            payload["circuit_id"] = self.circuit_id
        if self.bias_field_mT is not None:
            payload["bias_field_mT"] = list(self.bias_field_mT)
        if self.supervisor is not None:
            payload["supervisor"] = self.supervisor.to_ir()
        if self.dynamics is not None:
            payload["dynamics"] = self.dynamics.to_ir()
        if self._table_autosave is not None:
            payload["sampling"]["table_autosave"] = self._table_autosave.to_ir()
        return payload


@dataclass(frozen=True, slots=True)
class IvSweep:
    """Quasistatic current-voltage sweep stage with dielectric breakdown guard (§3.5)."""

    mode: str = "voltage"
    schedule: Sequence[float] = ()
    circuit_id: str | None = None
    settle_policy: str = "damped_llg_steady_state"
    stop_on_breakdown_ratio: float = 1.0
    record_per_layer_magnetization: bool = True
    outputs: Sequence[TimeOutputSpec] = ()
    _table_autosave: TableAutosave | None = field(default=None, repr=False)

    def __post_init__(self) -> None:
        mode = require_non_empty(str(self.mode), "mode").lower()
        if mode not in {"voltage", "current"}:
            raise ValueError(f"IvSweep.mode must be 'voltage' or 'current', got {self.mode!r}")
        values = tuple(float(v) for v in self.schedule)
        if not values or not all(math.isfinite(v) for v in values):
            raise ValueError("IvSweep.schedule must be a non-empty sequence of finite floats")
        stop_ratio = require_positive(float(self.stop_on_breakdown_ratio), "stop_on_breakdown_ratio")
        settle = require_non_empty(str(self.settle_policy), "settle_policy")
        if settle != "damped_llg_steady_state":
            raise ValueError("IvSweep.settle_policy must be 'damped_llg_steady_state'")
        if not isinstance(self.record_per_layer_magnetization, bool):
            raise TypeError("record_per_layer_magnetization must be bool")
        cid = require_non_empty(str(self.circuit_id), "circuit_id") if self.circuit_id is not None else None
        object.__setattr__(self, "mode", mode)
        object.__setattr__(self, "schedule", values)
        object.__setattr__(self, "circuit_id", cid)
        object.__setattr__(self, "settle_policy", settle)
        object.__setattr__(self, "stop_on_breakdown_ratio", stop_ratio)

    def to_ir(self) -> dict[str, object]:
        sampling: dict[str, object] = {"outputs": [output.to_ir() for output in self.outputs]}
        if self._table_autosave is not None:
            sampling["table_autosave"] = self._table_autosave.to_ir()
        payload: dict[str, object] = {
            "kind": "iv_sweep",
            "schema_version": "mtj_iv_sweep_stage.v1",
            "mode": self.mode,
            "schedule": list(self.schedule),
            "settle_policy": self.settle_policy,
            "stop_on_breakdown_ratio": self.stop_on_breakdown_ratio,
            "record_per_layer_magnetization": bool(self.record_per_layer_magnetization),
            "sampling": sampling,
        }
        if self.circuit_id is not None:
            payload["circuit_id"] = self.circuit_id
        return payload


@dataclass(frozen=True, slots=True)
class BiasCurrentSweep:
    """DC bias current sweep stage for STNO thresholds & chirality writing (§3.5)."""

    currents_a: Sequence[float]
    transient_discard_s: float = 5.0e-9
    window_duration_s: float = 10.0e-9
    circuit_id: str | None = None
    record_psd: bool = True
    record_vortex_core: bool = True
    outputs: Sequence[TimeOutputSpec] = ()
    _table_autosave: TableAutosave | None = field(default=None, repr=False)

    def __post_init__(self) -> None:
        currents = tuple(float(v) for v in self.currents_a)
        if not currents or not all(math.isfinite(v) for v in currents):
            raise ValueError("BiasCurrentSweep.currents_a must be a non-empty sequence of finite floats")
        t_discard = float(self.transient_discard_s)
        if not math.isfinite(t_discard) or t_discard < 0.0:
            raise ValueError("BiasCurrentSweep.transient_discard_s must be finite and >= 0")
        t_window = require_positive(float(self.window_duration_s), "window_duration_s")
        if not isinstance(self.record_psd, bool) or not isinstance(self.record_vortex_core, bool):
            raise TypeError("record_psd and record_vortex_core must be bool")
        cid = require_non_empty(str(self.circuit_id), "circuit_id") if self.circuit_id is not None else None
        object.__setattr__(self, "currents_a", currents)
        object.__setattr__(self, "transient_discard_s", t_discard)
        object.__setattr__(self, "window_duration_s", t_window)
        object.__setattr__(self, "circuit_id", cid)

    def to_ir(self) -> dict[str, object]:
        sampling: dict[str, object] = {"outputs": [output.to_ir() for output in self.outputs]}
        if self._table_autosave is not None:
            sampling["table_autosave"] = self._table_autosave.to_ir()
        payload: dict[str, object] = {
            "kind": "bias_current_sweep",
            "schema_version": "mtj_bias_current_sweep_stage.v1",
            "currents_a": list(self.currents_a),
            "transient_discard_s": self.transient_discard_s,
            "window_duration_s": self.window_duration_s,
            "record_psd": bool(self.record_psd),
            "record_vortex_core": bool(self.record_vortex_core),
            "sampling": sampling,
        }
        if self.circuit_id is not None:
            payload["circuit_id"] = self.circuit_id
        return payload


@dataclass(frozen=True, slots=True)
class RfFrequencySweep:
    """Time-domain RF frequency + power spin-diode rectification sweep stage (§3.5)."""

    frequencies_hz: Sequence[float]
    rf_power_dbm: float | Sequence[float] = -20.0
    circuit_id: str | None = None
    field_vector_T: tuple[float, float, float] | None = None
    field_schedule_t: Sequence[tuple[float, float, float]] | None = None
    dc_bias_current: float = 0.0
    transient_cycles: int = 10
    average_cycles: int = 10
    lockin_demodulation: bool = True
    record_spatial_fft_snapshots: bool = False
    outputs: Sequence[TimeOutputSpec] = ()
    _table_autosave: TableAutosave | None = field(default=None, repr=False)

    def __post_init__(self) -> None:
        freqs = tuple(float(f) for f in self.frequencies_hz)
        if not freqs or not all(math.isfinite(f) and f > 0.0 for f in freqs):
            raise ValueError("RfFrequencySweep.frequencies_hz must contain positive finite frequencies")
        if isinstance(self.rf_power_dbm, Sequence) and not isinstance(self.rf_power_dbm, (str, bytes)):
            powers: float | tuple[float, ...] = tuple(float(p) for p in self.rf_power_dbm)
            if not powers or not all(math.isfinite(p) for p in powers):
                raise ValueError("RfFrequencySweep.rf_power_dbm list must be non-empty finite floats")
        else:
            p = float(self.rf_power_dbm)  # type: ignore[arg-type]
            if not math.isfinite(p):
                raise ValueError("RfFrequencySweep.rf_power_dbm must be finite")
            powers = p
        if self.field_vector_T is not None and self.field_schedule_t is not None:
            raise ValueError("field_vector_T and field_schedule_t are mutually exclusive")
        if self.field_vector_T is not None:
            object.__setattr__(self, "field_vector_T", _normalize_finite_vec3(self.field_vector_T, "field_vector_T"))
        if self.field_schedule_t is not None:
            sched = tuple(_normalize_finite_vec3(v, "field_schedule_t") for v in self.field_schedule_t)
            if not sched:
                raise ValueError("field_schedule_t must not be empty")
            object.__setattr__(self, "field_schedule_t", sched)
        dc_bias = float(self.dc_bias_current)
        if not math.isfinite(dc_bias):
            raise ValueError("dc_bias_current must be finite")
        if isinstance(self.transient_cycles, bool) or self.transient_cycles < 1:
            raise ValueError("transient_cycles must be integer >= 1")
        if isinstance(self.average_cycles, bool) or self.average_cycles < 1:
            raise ValueError("average_cycles must be integer >= 1")
        if not isinstance(self.lockin_demodulation, bool) or not isinstance(
            self.record_spatial_fft_snapshots, bool
        ):
            raise TypeError("lockin_demodulation and record_spatial_fft_snapshots must be bool")
        cid = require_non_empty(str(self.circuit_id), "circuit_id") if self.circuit_id is not None else None
        object.__setattr__(self, "frequencies_hz", freqs)
        object.__setattr__(self, "rf_power_dbm", powers)
        object.__setattr__(self, "dc_bias_current", dc_bias)
        object.__setattr__(self, "circuit_id", cid)

    def to_ir(self) -> dict[str, object]:
        sampling: dict[str, object] = {"outputs": [output.to_ir() for output in self.outputs]}
        if self._table_autosave is not None:
            sampling["table_autosave"] = self._table_autosave.to_ir()
        payload: dict[str, object] = {
            "kind": "rf_frequency_sweep",
            "schema_version": "mtj_rf_frequency_sweep_stage.v1",
            "frequencies_hz": list(self.frequencies_hz),
            "rf_power_dbm": (
                list(self.rf_power_dbm)
                if isinstance(self.rf_power_dbm, tuple)
                else self.rf_power_dbm
            ),
            "dc_bias_current": self.dc_bias_current,
            "transient_cycles": int(self.transient_cycles),
            "average_cycles": int(self.average_cycles),
            "lockin_demodulation": bool(self.lockin_demodulation),
            "record_spatial_fft_snapshots": bool(self.record_spatial_fft_snapshots),
            "sampling": sampling,
        }
        if self.circuit_id is not None:
            payload["circuit_id"] = self.circuit_id
        if self.field_vector_T is not None:
            payload["field_vector_T"] = list(self.field_vector_T)
        if self.field_schedule_t is not None:
            payload["field_schedule_t"] = [list(v) for v in self.field_schedule_t]
        return payload
