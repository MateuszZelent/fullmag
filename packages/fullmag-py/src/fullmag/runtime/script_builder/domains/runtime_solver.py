"""StatementIR emitter and canonical renderers for runtime, execution intent, FDM/FEM, PBC, energy terms, and solver."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import math
from pathlib import Path
import re
from typing import TYPE_CHECKING

from fullmag.model.discretization import (
    validate_fem_geometry_order,
    validate_fem_magnetization_order,
    validate_fem_p2_formulation,
)

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc, scene_pbc_from_ir
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    AssignStmt,
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    format_compact_roundtrip,
    format_float_roundtrip,
    format_literal,
    format_number,
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_float_roundtrip(value: float) -> str:
    return format_float_roundtrip(value)


def _py_lattice_tuple(value: Sequence[float]) -> str:
    # Rounding either the cell pitch or k can move an exported endpoint
    # outside the first Brillouin zone.
    return "(" + ", ".join(format_compact_roundtrip(v) for v in value) + ")"


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
    )


def _py_parameter_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="parameter rewrite",
    )


def _render_mesh_kwargs(*args, **kwargs):
    from fullmag.runtime.script_builder.domains.mesh_workflow import (
        _render_mesh_kwargs as _impl,
    )

    return _impl(*args, **kwargs)


def _render_output_storage(*args, **kwargs):
    from fullmag.runtime.script_builder.domains.outputs_monitors import (
        _render_output_storage as _impl,
    )

    return _impl(*args, **kwargs)


try:
    from fullmag.runtime.script_builder.extractors import (
        _compute_resources_values,
        _execution_profile_values,
        _export_fem_bb_preconditioner,
        _export_thermal_noise,
        _fem_demag_solver_policy_from_value,
        _finite_number,
        _is_exact_max_err_policy,
        _is_pure_fdm_problem,
        _normalize_mapping,
        _number_or_none,
        _optional_vec3,
        _problem_demag_realization,
        _problem_has_demag,
        _problem_has_exchange,
        _problem_rotated_interfacial_dmi_term,
        _resolve_universe,
        _study_global_mesh_config,
        _universe_feature_refinement_kwargs,
    )
    from fullmag.model.compute_resources import ComputeResources
    from fullmag.model.discretization import FDM, FDMDemag, FDMGrid, FEM, FemLinearSolverPolicy
    from fullmag.model.dynamics import ADAPTIVE_INTEGRATORS, AdaptiveTimestep, DEFAULT_GAMMA, LLG
    from fullmag.model.energy import RotatedInterfacialDMI
    from fullmag.model.execution_profile import (
        ExecutionProfile,
        ExecutionRequestLayer,
        _parallel_execution_lane,
    )
    from fullmag.model.problem import ParallelExecutionPolicy, Problem
    from fullmag.runtime.execution_intent import (
        copy_execution_intent,
        validate_execution_intent_fields,
    )
    from fullmag.runtime.fem_demag_accuracy import (
        validate_authored_fem_demag_accuracy_contract,
        validate_fem_demag_accuracy_contract,
    )
    from fullmag.runtime.thermal_noise_authoring import canonical_thermal_noise
except ModuleNotFoundError:
    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _number_or_none(value: object) -> float | None:
        if value is None or isinstance(value, bool):
            return None
        if isinstance(value, (int, float)):
            return float(value) if math.isfinite(float(value)) else None
        if isinstance(value, str):
            stripped = value.strip()
            if not stripped:
                return None
            try:
                num = float(stripped)
            except ValueError:
                return None
            return num if math.isfinite(num) else None
        return None

    def _finite_number(value: object) -> float | None:
        return _number_or_none(value)

    def _optional_vec3(value: object) -> tuple[float, float, float] | None:
        if isinstance(value, (str, bytes)) or not isinstance(value, Sequence) or len(value) != 3:
            return None
        parsed: list[float] = []
        for item in value:
            num = _number_or_none(item)
            if num is None:
                return None
            parsed.append(num)
        return (parsed[0], parsed[1], parsed[2])


DEFAULT_ADAPTIVE_DT_MIN = 1e-15


DEFAULT_ADAPTIVE_ATOL = 1e-6


def _validate_adaptive_snapshot(value: object) -> None:
    if value is None:
        return
    if not isinstance(value, dict):
        raise ValueError("adaptive timestep must be an object or null")
    unknown = set(value) - {
        "tolerance_mode", "atol", "rtol", "dt_initial", "dt_min", "dt_max",
        "safety", "growth_limit", "shrink_limit", "max_spin_rotation", "norm_tolerance",
    }
    if unknown:
        raise ValueError("adaptive timestep has unknown fields: " + ", ".join(sorted(unknown)))
    if "tolerance_mode" in value and value["tolerance_mode"] not in {"advanced", "max_error"}:
        raise ValueError("adaptive timestep has unknown tolerance_mode")
    for key, item in value.items():
        if key == "tolerance_mode" or item is None or item == "":
            continue
        number = _number_or_none(item)
        if isinstance(item, bool) or number is None or not math.isfinite(number):
            raise ValueError(f"adaptive timestep {key} must be a finite number or null")


def _advanced_policy_with_overrides(
    fallback: AdaptiveTimestep | None,
    overrides: dict[str, object],
) -> AdaptiveTimestep:
    nullable = {"dt_initial", "dt_max", "max_spin_rotation", "norm_tolerance"}
    defaults: dict[str, float | None] = {
        "atol": fallback.atol if fallback is not None else None,
        "rtol": fallback.rtol if fallback is not None else None,
        "dt_initial": fallback.dt_initial if fallback is not None else None,
        "dt_min": fallback.dt_min if fallback is not None else None,
        "dt_max": fallback.dt_max if fallback is not None else None,
        "safety": fallback.safety if fallback is not None else None,
        "growth_limit": fallback.growth_limit if fallback is not None else None,
        "shrink_limit": fallback.shrink_limit if fallback is not None else None,
        "max_spin_rotation": fallback.max_spin_rotation if fallback is not None else None,
        "norm_tolerance": fallback.norm_tolerance if fallback is not None else None,
    }
    merged = dict(defaults)
    for key in defaults:
        if key not in overrides:
            continue
        value = _number_or_none(overrides[key])
        if value is None and key not in nullable:
            raise ValueError(f"advanced adaptive override {key} cannot be cleared")
        merged[key] = value
    missing = [key for key in defaults if key not in nullable and merged[key] is None]
    if missing:
        raise ValueError(
            "advanced adaptive override requires " + ", ".join(sorted(missing))
        )
    return AdaptiveTimestep(
        atol=float(merged["atol"]),
        rtol=float(merged["rtol"]),
        dt_initial=merged["dt_initial"],
        dt_min=float(merged["dt_min"]),
        dt_max=merged["dt_max"],
        safety=float(merged["safety"]),
        growth_limit=float(merged["growth_limit"]),
        shrink_limit=float(merged["shrink_limit"]),
        max_spin_rotation=merged["max_spin_rotation"],
        norm_tolerance=merged["norm_tolerance"],
    )


def _max_error_policy_with_overrides(
    fallback: AdaptiveTimestep | None,
    overrides: dict[str, object],
) -> AdaptiveTimestep:
    def value(key: str, default: float | None, *, nullable: bool) -> float | None:
        if key not in overrides:
            return default
        resolved = _number_or_none(overrides[key])
        if resolved is None and not nullable:
            raise ValueError(f"convenience adaptive override {key} cannot be cleared")
        return resolved

    max_err_fallback = (
        fallback.atol
        if fallback is not None and fallback._tolerance_mode == "max_error"
        else None
    )
    max_err = value("max_err", max_err_fallback, nullable=False)
    if max_err is None:
        raise ValueError("convenience adaptive override requires max_err")
    return AdaptiveTimestep._from_max_error(
        max_err=max_err,
        dt_initial=value(
            "dt_initial", fallback.dt_initial if fallback is not None else None, nullable=True
        ),
        dt_min=value(
            "dt_min", fallback.dt_min if fallback is not None else 1e-15, nullable=False
        ),
        dt_max=value(
            "dt_max", fallback.dt_max if fallback is not None else None, nullable=True
        ),
    )


def _python_keyword_args(values: Mapping[str, object]) -> str:
    return ", ".join(f"{key}={_python_literal(value)}" for key, value in values.items())


def _python_literal(value: object) -> str:
    if isinstance(value, tuple):
        return "(" + ", ".join(_python_literal(item) for item in value) + ("," if len(value) == 1 else "") + ")"
    if isinstance(value, list):
        return "[" + ", ".join(_python_literal(item) for item in value) + "]"
    return repr(value)


def _render_execution_profile_call(
    profile: ExecutionProfile,
    layers: Sequence[ExecutionRequestLayer],
) -> str:
    profile_expr = f"fm.ExecutionProfile.from_ir({_python_literal(profile.to_ir())})"
    if not layers:
        return f"study.execution_profile({profile_expr})"
    layer_exprs = ", ".join(
        f"fm.ExecutionRequestLayer.from_ir({_python_literal(layer.to_ir())})"
        for layer in layers
    )
    return f"study.execution_profile({profile_expr}, layers=[{layer_exprs}])"


def _render_compute_resources_call(resources: ComputeResources) -> str:
    resources_expr = f"fm.ComputeResources.from_ir({_python_literal(resources.to_ir())})"
    return f"study.resources({resources_expr})"


def _is_vector3(value: object) -> bool:
    return isinstance(value, (list, tuple)) and len(value) == 3 and all(_finite_number(item) is not None for item in value)


def _positive_int(value: object) -> int | None:
    numeric = _finite_number(value)
    if numeric is None or numeric < 1 or int(numeric) != numeric:
        return None
    return int(numeric)


def _non_negative_int(value: object) -> int | None:
    numeric = _finite_number(value)
    if numeric is None or numeric < 0 or int(numeric) != numeric:
        return None
    return int(numeric)


def _render_header(script_path: Path, entrypoint_kind: str) -> list[str]:
    return [
        '"""Canonical Fullmag script generated from the model builder.',
        "",
        f"Source: {script_path.name}",
        f"Entrypoint: {entrypoint_kind}",
        '"""',
    ]


def _fdm_from_overrides(
    problem: Problem,
    overrides: dict[str, object],
) -> FDM | None:
    """Apply canonical SceneDocument FDM authoring to the exported script.

    The scene owns requested FDM policy while the loaded Problem remains the
    source of values that were not edited.  Keeping this merge here ensures a
    UI transaction reaches the public ``fm.fdm`` authoring call and therefore
    lowers through the same Python → ProblemIR path as a hand-written script.
    """
    base = problem.discretization.fdm if problem.discretization is not None else None
    raw = overrides.get("fdm")
    if not isinstance(raw, Mapping):
        return base if isinstance(base, FDM) else None

    if "default_cell" in raw:
        default_cell = _fdm_vector(raw.get("default_cell"), "fdm.default_cell", 3)
    else:
        default_cell = base.default_cell if isinstance(base, FDM) else None

    # ``per_object_grid`` is the scene-facing alias.  Keep accepting the
    # public ``per_magnet`` spelling and prefer it when both are present so a
    # legacy export remains deterministic.
    per_magnet_key = "per_magnet" if "per_magnet" in raw else "per_object_grid"
    if per_magnet_key in raw:
        raw_per_magnet = raw.get(per_magnet_key)
        per_magnet_label = f"fdm.{per_magnet_key}"
        if raw_per_magnet is None:
            per_magnet = None
        elif isinstance(raw_per_magnet, Mapping):
            per_magnet = {}
            for name, raw_grid in raw_per_magnet.items():
                if not isinstance(raw_grid, Mapping):
                    raise ValueError(f"{per_magnet_label}[{name!r}] must be an object")
                per_magnet[str(name)] = FDMGrid(
                    cell=_fdm_vector(
                        raw_grid.get("cell"),
                        f"{per_magnet_label}[{name!r}].cell",
                        3,
                    )
                )
        else:
            raise ValueError(f"{per_magnet_label} must be an object or null")
    else:
        per_magnet = base.per_magnet if isinstance(base, FDM) else None

    if "demag" in raw:
        raw_demag = raw.get("demag")
        if raw_demag is None:
            demag = None
        elif isinstance(raw_demag, Mapping):
            common_cells = _fdm_integer_vector(
                raw_demag.get("common_cells"), "fdm.demag.common_cells", 3
            )
            common_cells_xy = _fdm_integer_vector(
                raw_demag.get("common_cells_xy"), "fdm.demag.common_cells_xy", 2
            )
            common_cell_size = _fdm_vector(
                raw_demag.get("common_cell_size"),
                "fdm.demag.common_cell_size",
                3,
            )
            explain = raw_demag.get("explain", True)
            if not isinstance(explain, bool):
                raise ValueError("fdm.demag.explain must be boolean")
            demag = FDMDemag(
                strategy=str(raw_demag.get("strategy", "auto")),
                mode=str(raw_demag.get("mode", "auto")),
                fft_backend=str(raw_demag.get("fft_backend", "auto")),
                common_cells=common_cells,
                common_cells_xy=common_cells_xy,
                common_cell_size=common_cell_size,
                explain=explain,
            )
        else:
            raise ValueError("fdm.demag must be an object or null")
    else:
        demag = base.demag if isinstance(base, FDM) else None

    projection_policy = (
        raw.get("projection_policy")
        if "projection_policy" in raw
        else base.projection_policy if isinstance(base, FDM) else None
    )
    if projection_policy is not None and not isinstance(projection_policy, str):
        raise ValueError("fdm.projection_policy must be a string or null")

    boundary_correction = (
        raw.get("boundary_correction")
        if "boundary_correction" in raw
        else base.boundary_correction if isinstance(base, FDM) else None
    )
    if boundary_correction is not None and not isinstance(boundary_correction, str):
        raise ValueError("fdm.boundary_correction must be a string or null")
    boundary_phi_floor = (
        _fdm_number(raw.get("boundary_phi_floor"), "fdm.boundary_phi_floor")
        if "boundary_phi_floor" in raw
        else base.boundary_phi_floor if isinstance(base, FDM) else None
    )
    boundary_delta_min = (
        _fdm_number(raw.get("boundary_delta_min"), "fdm.boundary_delta_min")
        if "boundary_delta_min" in raw
        else base.boundary_delta_min if isinstance(base, FDM) else None
    )
    if default_cell is None and not per_magnet:
        raise ValueError("fdm requires default_cell or per_magnet grid specifications")
    return FDM(
        default_cell=default_cell,
        per_magnet=per_magnet,
        demag=demag,
        projection_policy=projection_policy,
        boundary_correction=boundary_correction,
        boundary_phi_floor=boundary_phi_floor,
        boundary_delta_min=boundary_delta_min,
    )


def _fdm_vector(value: object, label: str, length: int) -> tuple[float, ...] | None:
    if value is None:
        return None
    if not isinstance(value, (list, tuple)) or len(value) != length:
        raise ValueError(f"{label} must contain exactly {length} numbers or null")
    result = tuple(float(component) for component in value)
    if not all(math.isfinite(component) for component in result):
        raise ValueError(f"{label} must contain finite numbers")
    return result


def _uses_canonical_fdm_mesh_authoring(fdm: FDM) -> bool:
    demag = fdm.demag
    return (
        (fdm.default_cell is not None or bool(fdm.per_magnet))
        and fdm.boundary_correction in (None, "none")
        and fdm.boundary_phi_floor is None
        and fdm.boundary_delta_min is None
        and fdm.projection_policy is None
        and (
            demag is None
            or (
                demag.strategy == "auto"
                and demag.mode == "auto"
                and demag.common_cells is None
                and demag.common_cells_xy is None
            )
        )
    )


def _fdm_integer_vector(value: object, label: str, length: int) -> tuple[int, ...] | None:
    if value is None:
        return None
    if not isinstance(value, (list, tuple)) or len(value) != length:
        raise ValueError(f"{label} must contain exactly {length} integers or null")
    if any(
        isinstance(component, bool)
        or not isinstance(component, int)
        or component <= 0
        for component in value
    ):
        raise ValueError(f"{label} values must be positive integers")
    result = tuple(value)
    return result


def _fdm_number(value: object, label: str) -> float | None:
    if value is None:
        return None
    try:
        number = float(value)
    except (TypeError, ValueError) as error:
        raise ValueError(f"{label} must be a finite number or null") from error
    if not math.isfinite(number):
        raise ValueError(f"{label} must be a finite number or null")
    return number


def _render_execution_intent(
    metadata: Mapping[str, object] | None,
    *,
    overrides: Mapping[str, object],
    surface: str,
) -> list[str]:
    values = copy_execution_intent(metadata) if metadata is not None else {}
    values.update(validate_execution_intent_fields(overrides, context="execution intent override"))
    values = validate_execution_intent_fields(values, context="runtime_metadata")
    return [
        f"{_surface_call(surface, method)}({values[key]!r})"
        for key, method in (("interactive_session_requested", "interactive"), ("wait_for_solve", "wait_for_solve"))
        if key in values
    ]


def _render_runtime(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    runtime = problem.runtime
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    # Execution profile/layers are emitted at the top level of the overrides.
    # Presence of either key means the SceneDocument owns the declaration.
    profile_source: Mapping[str, object] = runtime_metadata
    profile_context = "runtime_metadata"
    if "execution_profile" in overrides or "execution_layers" in overrides:
        profile_source = {
            key: overrides[key]
            for key in ("execution_profile", "execution_layers")
            if key in overrides and overrides[key] is not None
        }
        profile_context = "overrides"
    profile, layers = _execution_profile_values(
        profile_source,
        context=profile_context,
    )
    runtime_override = _normalize_mapping(overrides.get("runtime_selection"))
    backend_value = _runtime_override_backend(runtime_override, runtime)
    device_spec = _runtime_override_device_spec(runtime_override, runtime)
    precision_value = _runtime_override_precision(runtime_override, runtime)
    requested_mode = overrides.get("requested_mode")
    override_mode = (
        requested_mode
        if isinstance(requested_mode, str)
        else runtime_override.get("mode") if runtime_override else None
    )
    execution_mode = (
        override_mode
        if isinstance(override_mode, str)
        and override_mode in {"strict", "extended", "hybrid"}
        else runtime.execution_mode.value
    )
    override_cpu_threads = runtime_override.get("cpu_threads") if runtime_override else None
    cpu_threads = (
        int(override_cpu_threads)
        if isinstance(override_cpu_threads, (int, float)) and not isinstance(override_cpu_threads, bool)
        else runtime.cpu_threads
    )
    if profile is not None:
        if surface != "study":
            raise ValueError("execution_profile requires the canonical study API surface")
        lines = [
            "# Execution profile",
            _render_execution_profile_call(profile, layers),
        ]
    else:
        lines = ["# Engine"]
        if surface == "flat" and problem.name != "fullmag_sim":
            lines.append(f"fm.name({_py_repr(problem.name)})")
        lines.append(
            f"{_surface_call(surface, 'engine')}({_py_repr(backend_value)})"
        )
        if execution_mode != "strict":
            lines.append(f"{_surface_call(surface, 'mode')}({_py_repr(execution_mode)})")

        if device_spec == "auto" and precision_value == "double":
            pass
        elif precision_value == "double":
            if device_spec == "cpu":
                lines.append(
                    f'{_surface_call(surface, "device")}("cpu", precision="double")'
                )
            else:
                lines.append(
                    f'{_surface_call(surface, "device")}({_py_repr(device_spec)}, precision="double")'
                )
        elif precision_value == "single":
            lines.append(
                f'{_surface_call(surface, "device")}({_py_repr(device_spec)}, precision="single")'
            )
        else:
            lines.append(f"{_surface_call(surface, 'device')}({_py_repr(device_spec)})")
        if cpu_threads is not None:
            lines.append(f"{_surface_call(surface, 'threads')}({cpu_threads})")
    # Presence is significant: null explicitly restores the canonical default.
    # Validate before rendering so an invalid edit cannot replace the source.
    parallel_policy = ParallelExecutionPolicy.from_ir(
        runtime_override["parallel_execution"]
        if runtime_override and "parallel_execution" in runtime_override
        else runtime.parallel_execution
    )
    parallel_policy.validate_for_runtime(
        *_parallel_execution_lane(
            profile_source,
            backend_value,
            device_spec.split(":", 1)[0],
        )
    )
    lines.append(
        f"{_surface_call(surface, 'parallel_execution')}({_python_keyword_args(parallel_policy.to_ir())})"
    )

    # Presence is significant: an explicit null clears loaded resources.
    if "compute_resources" in overrides:
        resources = (
            None
            if overrides["compute_resources"] is None
            else _compute_resources_values(overrides, context="overrides")
        )
    else:
        resources = _compute_resources_values(runtime_metadata, context="runtime_metadata")
    if resources is not None:
        if surface != "study":
            raise ValueError("compute_resources requires the canonical study API surface")
        lines.extend(
            ["# Compute resources", _render_compute_resources_call(resources)]
        )

    # PBC is part of the canonical physical problem, not an implicit backend
    # mesh option. Keep the authored axes and demag realization explicit in the
    # exported script so UI/Python round-trips cannot silently drop it.
    pbc = problem.pbc
    if "pbc" in overrides:
        # SceneDocument uses field presence to distinguish an explicit reset
        # from an absent override that should retain the loaded Problem value.
        from fullmag.runtime.script_builder.authoring_doc import (
            scene_pbc_from_ir as _scene_pbc_from_ir,
        )

        pbc = _scene_pbc_from_ir(overrides["pbc"])
    if pbc is not None:
        raw_axes = getattr(pbc, "axes", pbc)
        axes = tuple(bool(value) for value in raw_axes)
        if len(axes) != 3:
            raise ValueError("canonical rewrite requires exactly three PBC axes")
        pbc_kwargs = [
            f"{axis}=True"
            for axis, enabled in zip(("x", "y", "z"), axes)
            if enabled
        ]
        demag = str(getattr(pbc, "demag", "open") or "open")
        if demag != "open":
            pbc_kwargs.append(f"demag={_py_repr(demag)}")
        image_counts = getattr(pbc, "image_counts", None)
        if image_counts is not None:
            pbc_kwargs.append(f"images={_py_tuple3(tuple(image_counts))}")
        lines.append(f"{_surface_call(surface, 'pbc')}({', '.join(pbc_kwargs)})")

    demag_policy = _fem_demag_solver_policy_with_overrides(
        problem,
        overrides=overrides,
        runtime_override=runtime_override,
    )
    if demag_policy is not None:
        lines.append(_render_fem_demag_solver_call(demag_policy, surface=surface))

    fem = problem.discretization.fem if problem.discretization is not None else None
    geometry_order = runtime_override.get(
        "fem_geometry_order",
        overrides.get("fem_geometry_order", fem.geometry_order if fem is not None else None),
    )
    if geometry_order is not None:
        coordinate_map = validate_fem_geometry_order(geometry_order)
        lines.append(f"{_surface_call(surface, 'fem_geometry_order')}({coordinate_map!r})")

    magnetic_order = runtime_override.get(
        "fem_magnetization_order",
        overrides.get("fem_magnetization_order", fem.magnetization_order if fem is not None else None),
    )
    if magnetic_order is not None:
        order = validate_fem_magnetization_order(magnetic_order)
        lines.append(f"{_surface_call(surface, 'fem_magnetization_order')}({order})")

    p2_formulation = runtime_override.get(
        "fem_p2_formulation",
        overrides.get("fem_p2_formulation", fem.p2_formulation if fem is not None else None),
    )
    if p2_formulation is not None:
        formulation = validate_fem_p2_formulation(p2_formulation)
        lines.append(f"{_surface_call(surface, 'fem_p2_formulation')}({formulation!r})")

    bb_policy = _validate_fem_bb_preconditioner(
        runtime_override.get("fem_bb_preconditioner", overrides.get("fem_bb_preconditioner", _export_fem_bb_preconditioner(problem))))
    if bb_policy is not None:
        lines.append(f"{_surface_call(surface, 'fem_bb_preconditioner')}({bb_policy!r})")

    demag_accuracy_contract = _fem_demag_accuracy_contract_with_overrides(
        problem,
        overrides=overrides,
        runtime_override=runtime_override,
    )
    if demag_accuracy_contract is not None:
        lines.append(
            "fm.runtime_metadata('fem_demag_accuracy_contract', "
            f"{_py_literal(demag_accuracy_contract)})"
        )

    fdm = _fdm_from_overrides(problem, overrides)
    if isinstance(fdm, FDM):
        # ``study.objects.mesh.defaults(cell_size=...)`` cannot be combined with
        # FEM mesh controls in the same study, so a problem that carries both
        # grids keeps its FDM cell on ``study.fdm(default_cell=...)``.
        carries_fem_mesh_controls = not _is_pure_fdm_problem(problem) and bool(
            _render_mesh_kwargs(
                _study_global_mesh_config(problem, overrides), source_root=Path(".")
            )
        )
        canonical_mesh_authoring = (
            surface == "study"
            and not carries_fem_mesh_controls
            and _uses_canonical_fdm_mesh_authoring(fdm)
        )
        if canonical_mesh_authoring:
            if fdm.default_cell is not None:
                lines.append(
                    "study.objects.mesh.defaults("
                    f"cell_size={_py_lattice_tuple(fdm.default_cell)})"
                )
            if fdm.demag is not None and fdm.demag.common_cell_size is not None:
                lines.append(
                    "study.universe.mesh("
                    f"cell_size={_py_lattice_tuple(fdm.demag.common_cell_size)})"
                )
        has_extended_policy = (
            fdm.demag is not None
            or fdm.boundary_phi_floor is not None
            or fdm.boundary_delta_min is not None
            or fdm.projection_policy is not None
        )
        if canonical_mesh_authoring:
            pass
        elif fdm.per_magnet or has_extended_policy:
            fdm_kwargs: list[str] = []
            if fdm.default_cell is not None:
                fdm_kwargs.append(f"default_cell={_py_lattice_tuple(fdm.default_cell)}")
            if fdm.per_magnet:
                per_magnet = ", ".join(
                    f"{_py_repr(name)}: fm.FDMGrid(cell={_py_lattice_tuple(grid.cell)})"
                    for name, grid in sorted(fdm.per_magnet.items())
                )
                fdm_kwargs.append(f"per_magnet={{{per_magnet}}}")
            if isinstance(fdm.demag, FDMDemag):
                demag_kwargs = [
                    f"strategy={_py_repr(fdm.demag.strategy)}",
                    f"mode={_py_repr(fdm.demag.mode)}",
                    f"fft_backend={_py_repr(fdm.demag.fft_backend)}",
                    f"explain={fdm.demag.explain!r}",
                ]
                if fdm.demag.common_cells is not None:
                    demag_kwargs.append(f"common_cells={fdm.demag.common_cells!r}")
                if fdm.demag.common_cells_xy is not None:
                    demag_kwargs.append(
                        f"common_cells_xy={fdm.demag.common_cells_xy!r}"
                    )
                if fdm.demag.common_cell_size is not None:
                    demag_kwargs.append(
                        f"common_cell_size={fdm.demag.common_cell_size!r}"
                    )
                fdm_kwargs.append(f"demag=fm.FDMDemag({', '.join(demag_kwargs)})")
            if fdm.projection_policy is not None:
                fdm_kwargs.append(
                    f"projection_policy={_py_repr(fdm.projection_policy)}"
                )
            if fdm.boundary_correction is not None:
                fdm_kwargs.append(
                    f"boundary_correction={_py_repr(fdm.boundary_correction)}"
                )
            if fdm.boundary_phi_floor is not None:
                fdm_kwargs.append(
                    f"boundary_phi_floor={_py_number(fdm.boundary_phi_floor)}"
                )
            if fdm.boundary_delta_min is not None:
                fdm_kwargs.append(
                    f"boundary_delta_min={_py_number(fdm.boundary_delta_min)}"
                )
            lines.append(f"{_surface_call(surface, 'fdm')}({', '.join(fdm_kwargs)})")
        elif fdm.default_cell is not None:
            lines.append(
                f"{_surface_call(surface, 'cell')}{_py_lattice_tuple(fdm.default_cell)}"
            )
            if fdm.boundary_correction is not None:
                lines.append(
                    f"{_surface_call(surface, 'boundary_correction')}({_py_repr(fdm.boundary_correction)})"
                )

    output_storage = (
        overrides.get("output_storage")
        if "output_storage" in overrides
        else runtime_metadata.get("output_storage")
    )
    lines.extend(_render_output_storage(output_storage, surface=surface))
    if surface == "study":
        universe = _resolve_universe(problem, overrides=overrides)
        if universe is not None:
            universe_kwargs: list[str] = []
            mode = universe.get("mode")
            if isinstance(mode, str) and mode:
                universe_kwargs.append(f"mode={_py_repr(mode)}")
            size = _optional_vec3(universe.get("size"))
            if size is not None:
                universe_kwargs.append(f"size={_py_lattice_tuple(size)}")
            center = _optional_vec3(universe.get("center"))
            if center is not None:
                universe_kwargs.append(f"center={_py_lattice_tuple(center)}")
            padding = _optional_vec3(universe.get("padding"))
            if padding is not None:
                universe_kwargs.append(f"padding={_py_lattice_tuple(padding)}")
            airbox_hmax = universe.get("airbox_hmax")
            airbox_hmin = universe.get("airbox_hmin")
            airbox_growth_rate = universe.get("airbox_growth_rate")
            airbox_grading = universe.get("airbox_grading")
            lines.append(f"{_surface_call(surface, 'universe')}({', '.join(universe_kwargs)})")
            universe_mesh_kwargs: list[str] = []
            if airbox_hmax is not None:
                universe_mesh_kwargs.append(
                    f"maximum_element_size={format_compact_roundtrip(float(airbox_hmax))}"
                )  # type: ignore[arg-type]
            if airbox_hmin is not None:
                universe_mesh_kwargs.append(
                    f"minimum_element_size={format_compact_roundtrip(float(airbox_hmin))}"
                )  # type: ignore[arg-type]
            if airbox_growth_rate is not None:
                universe_mesh_kwargs.append(
                    f"growth_rate={format_compact_roundtrip(float(airbox_growth_rate))}"
                )  # type: ignore[arg-type]
            if isinstance(airbox_grading, str) and airbox_grading:
                universe_mesh_kwargs.append(f"grading={_py_repr(airbox_grading)}")
            for key, value in _universe_feature_refinement_kwargs(universe).items():
                universe_mesh_kwargs.append(f"{key}={_py_number(value)}")
            if universe_mesh_kwargs:
                lines.append(
                    f"{_surface_call(surface, 'universe')}.mesh({', '.join(universe_mesh_kwargs)})"
                )
    lines.extend(_render_execution_intent(runtime_metadata, overrides=overrides, surface=surface))
    visualization_hint = _normalize_mapping(runtime_metadata.get("visualization_hint"))
    scene_visualization_hint = overrides.get("visualization_hint")
    if scene_visualization_hint is not None:
        if not isinstance(scene_visualization_hint, Mapping):
            raise ValueError("SceneDocument.study.visualization_hint must be an object")
        merged_viz_hint = dict(visualization_hint)
        if "airbox" in scene_visualization_hint:
            merged_viz_hint["airbox"] = scene_visualization_hint["airbox"]
        else:
            merged_viz_hint.pop("airbox", None)
        if "material_constitutive" in scene_visualization_hint:
            merged_viz_hint["material_constitutive"] = scene_visualization_hint[
                "material_constitutive"
            ]
        else:
            merged_viz_hint.pop("material_constitutive", None)
        visualization_hint = merged_viz_hint
    if visualization_hint:
        active_qty = visualization_hint.get("active_quantity_id")
        if isinstance(active_qty, str) and active_qty.strip():
            lines.append(
                f"{_surface_call(surface, 'visualization')}(active_quantity_id={_py_repr(active_qty)})"
            )
        airbox_hint = visualization_hint.get("airbox")
        if airbox_hint is not None:
            airbox_kwargs = _render_airbox_visualization_hint_kwargs(airbox_hint)
            if airbox_kwargs and surface == "study":
                lines.append(f"study.airbox.visualization({airbox_kwargs})")
    adaptive_mesh = _normalize_mapping(runtime_metadata.get("adaptive_mesh"))
    if adaptive_mesh:
        kwargs: list[str] = []
        if adaptive_mesh.get("policy") is not None:
            kwargs.append(f"policy={_py_repr(str(adaptive_mesh.get('policy')))}")
        if adaptive_mesh.get("indicator") is not None:
            kwargs.append(f"indicator={_py_repr(str(adaptive_mesh.get('indicator')))}")
        if adaptive_mesh.get("target_quantity") is not None:
            kwargs.append(
                f"target_quantity={_py_repr(str(adaptive_mesh.get('target_quantity')))}"
            )
        if adaptive_mesh.get("convergence_metric") is not None:
            kwargs.append(
                f"convergence_metric={_py_repr(str(adaptive_mesh.get('convergence_metric')))}"
            )
        if adaptive_mesh.get("theta") is not None:
            kwargs.append(f"theta={_py_number(float(adaptive_mesh.get('theta')))}")  # type: ignore[arg-type]
        if adaptive_mesh.get("h_min") is not None:
            kwargs.append(f"h_min={_py_number(float(adaptive_mesh.get('h_min')))}")  # type: ignore[arg-type]
        if adaptive_mesh.get("h_max") is not None:
            kwargs.append(f"h_max={_py_number(float(adaptive_mesh.get('h_max')))}")  # type: ignore[arg-type]
        if adaptive_mesh.get("max_passes") is not None:
            kwargs.append(f"max_passes={int(adaptive_mesh.get('max_passes'))}")  # type: ignore[arg-type]
        if adaptive_mesh.get("error_tolerance") is not None:
            kwargs.append(
                f"error_tolerance={_py_number(float(adaptive_mesh.get('error_tolerance')))}"  # type: ignore[arg-type]
            )
        if adaptive_mesh.get("chunk_until_seconds") is not None:
            kwargs.append(
                f"chunk_until_seconds={_py_number(float(adaptive_mesh.get('chunk_until_seconds')))}"  # type: ignore[arg-type]
            )
        if adaptive_mesh.get("steps_per_pass") is not None:
            kwargs.append(f"steps_per_pass={int(adaptive_mesh.get('steps_per_pass'))}")  # type: ignore[arg-type]
        enabled = bool(adaptive_mesh.get("enabled", True))
        if kwargs:
            lines.append(f"{_surface_call(surface, 'adaptive_mesh')}({str(enabled)}, {', '.join(kwargs)})")
        elif enabled is not True:
            lines.append(f"{_surface_call(surface, 'adaptive_mesh')}({str(enabled)})")
    return lines


def _fem_demag_solver_policy_with_overrides(
    problem: Problem,
    *,
    overrides: Mapping[str, object],
    runtime_override: Mapping[str, object],
) -> FemLinearSolverPolicy | None:
    """Return the FEM demag policy requested by the scene, else the loaded one.

    The Rust SceneDocument adapter emits the policy inside
    ``runtime_selection``; the Python SceneDocument adapter emits it at the
    top level.  Key presence is authoritative: null clears a loaded policy.
    """
    if "fem_demag_solver_policy" in runtime_override:
        return _fem_demag_solver_policy_from_value(
            runtime_override["fem_demag_solver_policy"],
            context="overrides.runtime_selection.fem_demag_solver_policy",
        )
    if "fem_demag_solver_policy" in overrides:
        return _fem_demag_solver_policy_from_value(
            overrides["fem_demag_solver_policy"],
            context="overrides.fem_demag_solver_policy",
        )
    fem = problem.discretization.fem if problem.discretization is not None else None
    if isinstance(fem, FEM):
        return fem.demag_solver_policy
    return None


def _fem_demag_accuracy_contract_with_overrides(
    problem: Problem,
    *,
    overrides: Mapping[str, object],
    runtime_override: Mapping[str, object],
) -> dict[str, object] | None:
    """Return the explicit Scene override, else the loaded runtime contract."""

    if "fem_demag_accuracy_contract" in runtime_override:
        value = runtime_override["fem_demag_accuracy_contract"]
        context = "overrides.runtime_selection.fem_demag_accuracy_contract"
    elif "fem_demag_accuracy_contract" in overrides:
        value = overrides["fem_demag_accuracy_contract"]
        context = "overrides.fem_demag_accuracy_contract"
    else:
        return validate_authored_fem_demag_accuracy_contract(
            problem.runtime_metadata,
            context="runtime_metadata.fem_demag_accuracy_contract",
        )
    return validate_fem_demag_accuracy_contract(value, context=context)


def _render_fem_demag_solver_call(policy: FemLinearSolverPolicy, *, surface: str) -> str:
    return (
        f"{_surface_call(surface, 'fem_demag_solver')}("
        f"solver={_py_repr(policy.solver)}, "
        f"preconditioner={_py_repr(policy.preconditioner)}, "
        f"rtol={_py_number(policy.rtol)}, "
        f"atol={_py_literal(policy.atol)}, "
        f"max_iterations={policy.max_iterations}, "
        f"print_level={policy.print_level}, "
        f"gpu_strategy={_py_repr(policy.gpu_strategy)}"
        + (f", newton_workspace_bytes={policy.newton_workspace_bytes}" if policy.newton_workspace_bytes is not None else "")
        + ")"
    )


def _validate_fem_bb_preconditioner(value: object) -> str | None:
    if value is not None and (not isinstance(value, str) or value not in ("auto", "none", "exchange_mass")):
        raise ValueError("fem_bb_preconditioner must be auto, none, or exchange_mass")
    return value


def _render_airbox_visualization_hint_kwargs(hint: object) -> str:
    """Render only the validated public StudyAirboxVisualizationHandle fields."""
    if not isinstance(hint, Mapping):
        raise ValueError(
            "SceneDocument.study.visualization_hint.airbox must be an object"
        )

    supported = (
        "show",
        "mode",
        "active_quantity_id",
        "wireframe",
        "shaded",
        "bounds",
        "points",
        "opacity",
        "geometry_scope",
        "vector_density",
        "vector_length_scale",
        "vector_thickness",
        "vector_alpha",
        "vector_color_mode",
    )
    unknown = sorted(str(name) for name in set(hint) - set(supported))
    if unknown:
        names = ", ".join(unknown)
        raise ValueError(
            "SceneDocument.study.visualization_hint.airbox has unsupported fields: "
            f"{names}"
        )

    parts: list[str] = []
    for key in supported:
        if key not in hint or hint[key] is None:
            continue
        value = hint[key]
        if key in {"show", "wireframe", "shaded", "bounds", "points"}:
            if not isinstance(value, bool):
                raise ValueError(
                    f"SceneDocument.study.visualization_hint.airbox.{key} must be a boolean"
                )
            parts.append(f"{key}={value!r}")
        elif key == "mode":
            if not isinstance(value, str) or not value.strip():
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.mode must be a non-empty string"
                )
            parts.append(f"mode={_py_repr(value)}")
        elif key == "active_quantity_id":
            if not isinstance(value, str) or not value.strip():
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.active_quantity_id "
                    "must be a non-empty string"
                )
            parts.append(f"active_quantity_id={_py_repr(value)}")
        elif key == "opacity":
            numeric = _finite_number(value)
            if numeric is None or not 0.0 <= numeric <= 100.0:
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.opacity must be between 0 and 100"
                )
            parts.append(f"opacity={_py_number(numeric)}")
        elif key == "geometry_scope":
            if not isinstance(value, str) or value not in ("surface", "full"):
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.geometry_scope "
                    "must be 'surface' or 'full'"
                )
            parts.append(f"geometry_scope={_py_repr(value)}")
        elif key == "vector_density":
            density = _positive_int(value)
            if density is None:
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.vector_density "
                    "must be a positive integer"
                )
            parts.append(f"vector_density={density}")
        elif key in {"vector_length_scale", "vector_thickness", "vector_alpha"}:
            numeric = _finite_number(value)
            if numeric is None:
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox."
                    f"{key} must be a finite number"
                )
            parts.append(f"{key}={_py_number(numeric)}")
        elif key == "vector_color_mode":
            if not isinstance(value, str) or value not in (
                "orientation",
                "x",
                "y",
                "z",
                "magnitude",
                "monochrome",
            ):
                raise ValueError(
                    "SceneDocument.study.visualization_hint.airbox.vector_color_mode "
                    "is unsupported"
                )
            parts.append(f"vector_color_mode={_py_repr(value)}")
    return ", ".join(parts)


def _render_solver(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    solver_override = _normalize_mapping(overrides.get("solver"))
    if problem.study is None:
        return ["# Solver (not configured)"]
    dynamics = getattr(problem.study, "dynamics", None)
    if dynamics is None:
        return []
    return ["# Solver", _render_solver_call(dynamics, solver_override, surface=surface)]


def _render_solver_call(
    dynamics: LLG,
    solver_override: dict[str, object],
    *,
    surface: str,
) -> str:
    kwargs: list[str] = []
    integrator = _override_string(solver_override, "integrator", dynamics.integrator)
    if integrator and integrator != "auto":
        kwargs.append(f"integrator={_py_repr(integrator)}")

    fixed_timestep = _override_number(solver_override, "fixed_timestep", dynamics.fixed_timestep)
    demag_interval_s = _override_number(
        solver_override,
        "demag_interval_s",
        dynamics.field_refresh.demag_interval_s
        if dynamics.field_refresh is not None
        else None,
    )
    convenience_keys = {"dt_initial", "dt_min", "dt_max", "max_err"}
    has_fixed_override = (
        "fixed_timestep" in solver_override
        and _number_or_none(solver_override.get("fixed_timestep")) is not None
    )
    _validate_adaptive_snapshot(solver_override.get("adaptive_timestep"))
    has_advanced_override = isinstance(solver_override.get("adaptive_timestep"), dict)
    has_convenience_override = any(key in solver_override for key in convenience_keys)
    has_active_convenience_override = any(
        key in solver_override and _number_or_none(solver_override.get(key)) is not None
        for key in convenience_keys
    )
    if has_fixed_override and (
        has_advanced_override or has_active_convenience_override
    ):
        raise ValueError("solver override must resolve exactly one timestep policy")
    if has_advanced_override and has_active_convenience_override:
        raise ValueError("solver override must resolve exactly one timestep policy")

    resolved_adaptive = dynamics.adaptive_timestep
    resolved_fixed = fixed_timestep
    if has_fixed_override:
        resolved_adaptive = None
    elif has_advanced_override:
        captured_policy = solver_override["adaptive_timestep"]
        mode = captured_policy.get("tolerance_mode", "advanced")
        if mode == "max_error":
            max_error_overrides: dict[str, object] = {}
            if "atol" in captured_policy:
                max_error_overrides["max_err"] = captured_policy["atol"]
            elif "max_err" in captured_policy:
                max_error_overrides["max_err"] = captured_policy["max_err"]
            for key in ("dt_initial", "dt_max"):
                if key in captured_policy:
                    max_error_overrides[key] = captured_policy[key]
            if (
                "dt_min" in captured_policy
                and _number_or_none(captured_policy.get("dt_min")) is not None
            ):
                max_error_overrides["dt_min"] = captured_policy["dt_min"]
            candidate = _max_error_policy_with_overrides(
                dynamics.adaptive_timestep,
                max_error_overrides,
            )
            for adv_key in (
                "rtol",
                "safety",
                "growth_limit",
                "shrink_limit",
                "max_spin_rotation",
                "norm_tolerance",
            ):
                if adv_key not in captured_policy:
                    continue
                raw_val = captured_policy[adv_key]
                if raw_val is None or raw_val == "":
                    continue
                if _number_or_none(raw_val) != getattr(candidate, adv_key):
                    raise ValueError(
                        "max_error adaptive snapshot contains unrenderable advanced controls"
                    )
            resolved_adaptive = candidate
        elif mode == "advanced":
            resolved_adaptive = _advanced_policy_with_overrides(
                None if "tolerance_mode" in captured_policy else dynamics.adaptive_timestep,
                captured_policy,
            )
        else:
            raise ValueError("adaptive timestep has unknown tolerance_mode")
        resolved_fixed = None
    elif has_convenience_override:
        resolved_adaptive = _max_error_policy_with_overrides(
            dynamics.adaptive_timestep, solver_override
        )
        resolved_fixed = None
    elif "adaptive_timestep" in solver_override:
        resolved_adaptive = None

    if (
        resolved_adaptive is not None
        and integrator not in ADAPTIVE_INTEGRATORS
        and integrator != "auto"
    ):
        raise ValueError("adaptive timestep requires rk23, rk45, or auto")

    if resolved_adaptive is not None:
        if not _is_exact_max_err_policy(resolved_adaptive):
            kwargs.append(
                "adaptive_timestep=fm.AdaptiveTimestep("
                + ", ".join(
                    [
                        f"atol={_py_number(resolved_adaptive.atol)}",
                        f"rtol={_py_number(resolved_adaptive.rtol)}",
                        "dt_initial="
                        + (
                            "None"
                            if resolved_adaptive.dt_initial is None
                            else _py_number(resolved_adaptive.dt_initial)
                        ),
                        f"dt_min={_py_number(resolved_adaptive.dt_min)}",
                        "dt_max="
                        + (
                            "None"
                            if resolved_adaptive.dt_max is None
                            else _py_number(resolved_adaptive.dt_max)
                        ),
                        f"safety={_py_number(resolved_adaptive.safety)}",
                        f"growth_limit={_py_number(resolved_adaptive.growth_limit)}",
                        f"shrink_limit={_py_number(resolved_adaptive.shrink_limit)}",
                        "max_spin_rotation="
                        + (
                            "None"
                            if resolved_adaptive.max_spin_rotation is None
                            else _py_number(resolved_adaptive.max_spin_rotation)
                        ),
                        "norm_tolerance="
                        + (
                            "None"
                            if resolved_adaptive.norm_tolerance is None
                            else _py_number(resolved_adaptive.norm_tolerance)
                        ),
                    ]
                )
                + ")"
            )
        else:
            if resolved_adaptive.dt_initial is not None:
                kwargs.append(f"dt_initial={_py_number(resolved_adaptive.dt_initial)}")
            kwargs.append(f"dt_min={_py_number(resolved_adaptive.dt_min)}")
            if resolved_adaptive.dt_max is not None:
                kwargs.append(f"dt_max={_py_number(resolved_adaptive.dt_max)}")
            kwargs.append(f"max_err={_py_number(resolved_adaptive.atol)}")
    elif resolved_fixed is not None:
        kwargs.append(f"fix_dt={_py_number(resolved_fixed)}")
    if demag_interval_s is not None:
        kwargs.append(f"demag_interval_s={_py_number(demag_interval_s)}")

    if dynamics.gamma is not None and abs(dynamics.gamma - DEFAULT_GAMMA) > 1e-12:
        kwargs.append(f"gamma={_py_number(dynamics.gamma)}")

    if not kwargs:
        return f"{_surface_call(surface, 'solver')}()"
    return f"{_surface_call(surface, 'solver')}({', '.join(kwargs)})"


def _runtime_device_spec(runtime) -> str:
    device = runtime.device_target.value
    if device == "cpu":
        return "cpu"
    if device == "cuda":
        index = runtime.device_index if runtime.device_index is not None else 0
        return f"cuda:{index}"
    if device == "gpu":
        # SceneDocument and run-intent use the public ``gpu`` token.  An
        # explicitly indexed RuntimeSelection remains on the legacy CUDA
        # spelling because that is the only script syntax carrying an ordinal.
        if runtime.device_index is not None:
            return f"cuda:{runtime.device_index}"
        return "gpu"
    return device


_RUNTIME_OVERRIDE_BACKENDS = frozenset({"auto", "fdm", "fem", "hybrid"})


_RUNTIME_OVERRIDE_PRECISIONS = frozenset({"single", "double"})


_RUNTIME_OVERRIDE_DEVICE_RE = re.compile(r"^(auto|cpu|gpu|cuda)(:\d+)?$")


def _runtime_override_backend(runtime_override: Mapping[str, object], runtime) -> str:
    """Requested backend from the scene, preserving ``auto`` verbatim."""
    raw = runtime_override.get("backend")
    if raw is None:
        return runtime.backend_target.value
    value = str(raw).strip().lower()
    if value not in _RUNTIME_OVERRIDE_BACKENDS:
        raise ValueError(
            f"overrides.runtime_selection.backend must be one of "
            f"{sorted(_RUNTIME_OVERRIDE_BACKENDS)!r}, got {raw!r}"
        )
    return value


def _runtime_override_device_spec(runtime_override: Mapping[str, object], runtime) -> str:
    """Requested device spec from the scene, preserving ``auto`` verbatim.

    The SceneDocument uses the public ``gpu`` token without an ordinal; a
    loaded script that pinned ``cuda:N`` keeps its ordinal when the scene still
    requests a GPU.
    """
    loaded_spec = _runtime_device_spec(runtime)
    raw = runtime_override.get("device")
    if raw is None:
        return loaded_spec
    value = str(raw).strip().lower()
    if not _RUNTIME_OVERRIDE_DEVICE_RE.match(value):
        raise ValueError(
            "overrides.runtime_selection.device must be auto, cpu, gpu, cuda or cuda:N, "
            f"got {raw!r}"
        )
    if value in {"gpu", "cuda"} and loaded_spec.startswith("cuda:"):
        return loaded_spec
    if value == "cuda":
        return "cuda:0"
    return value


def _runtime_override_precision(runtime_override: Mapping[str, object], runtime) -> str:
    raw = runtime_override.get("precision")
    if raw is None:
        return runtime.execution_precision.value
    value = str(raw).strip().lower()
    if value not in _RUNTIME_OVERRIDE_PRECISIONS:
        raise ValueError(
            "overrides.runtime_selection.precision must be single or double, "
            f"got {raw!r}"
        )
    return value


def _render_study_binding(problem: Problem) -> list[str]:
    if problem.name != "fullmag_sim":
        return [f"study = fm.study({_py_repr(problem.name)})"]
    return ["study = fm.study()"]


def _render_parameters(problem: Problem, *, surface: str) -> list[str]:
    """Render the versioned authoring parameter library before lowering.

    The generated script uses the public ``parameter`` facade, preserving the
    same Python → ProblemIR boundary as a hand-authored script.  Expression
    payloads are reconstructed through the validated AST parser rather than
    emitting private implementation fields.
    """

    library = problem.parameters
    if library is None or not library.names:
        return []
    call = _surface_call(surface, "parameter")
    lines = ["# Authoring parameters"]
    for name in library.names:
        definition = library.definition(name)
        entry = definition.to_ir()
        expression = entry["expression"]
        kwargs: list[str] = []
        if "display_unit" in entry:
            kwargs.append(f"display_unit={_py_repr(str(entry['display_unit']))}")
        if "description" in entry:
            kwargs.append(f"description={_py_repr(str(entry['description']))}")
        suffix = ", " + ", ".join(kwargs) if kwargs else ""
        lines.append(
            f"{call}({_py_repr(name)}, "
            f"fm.ParameterExpression.from_ir({_py_parameter_literal(expression)}){suffix})"
        )
    return lines


def _surface_call(surface: str, name: str) -> str:
    root = "study" if surface == "study" else "fm"
    return f"{root}.{name}"


def _render_rotated_interfacial_dmi(
    problem: Problem,
    *,
    overrides: Mapping[str, object],
    surface: str,
) -> list[str]:
    term = _problem_rotated_interfacial_dmi_term(problem)
    if "rotated_interfacial_dmi" in overrides:
        value = _number_or_none(overrides.get("rotated_interfacial_dmi"))
    else:
        value = term.D if term is not None else None
    if "rotated_interfacial_dmi_object_ids" in overrides:
        object_ids: object = overrides.get("rotated_interfacial_dmi_object_ids")
    else:
        object_ids = term.object_ids if term is not None else None
    if value is None:
        if object_ids is not None:
            raise ValueError(
                "rotated_interfacial_dmi_object_ids requires a rotated_interfacial_dmi value"
            )
        return []
    if surface != "study":
        raise ValueError("rotated interfacial DMI requires the canonical study API surface")
    normalized = RotatedInterfacialDMI(D=value, object_ids=object_ids)
    if normalized.object_ids is not None:
        magnetic_object_ids = {
            magnet.object_id if magnet.object_id is not None else magnet.name
            for magnet in problem.magnets
        }
        unknown_object_ids = sorted(set(normalized.object_ids) - magnetic_object_ids)
        if unknown_object_ids:
            raise ValueError(
                "rotated_interfacial_dmi references unknown magnetic object_id(s): "
                + ", ".join(unknown_object_ids)
            )
    object_ids_arg = (
        f", object_ids={_py_literal(normalized.object_ids)}"
        if normalized.object_ids is not None
        else ""
    )
    return [
        "study.terms.add(fm.RotatedInterfacialDMI("
        f"D={_py_float_roundtrip(value)}{object_ids_arg}))"
    ]


def _override_external_field(value: object) -> tuple[float, float, float] | None:
    if isinstance(value, (list, tuple)) and len(value) == 3:
        try:
            return (float(value[0]), float(value[1]), float(value[2]))
        except (TypeError, ValueError):
            return None
    return None


def _override_bool(value: object, fallback: bool) -> bool:
    return value if isinstance(value, bool) else fallback


def _override_string(overrides: dict[str, object], key: str, fallback: str | None) -> str | None:
    value = overrides.get(key, fallback)
    if value is None:
        return fallback
    if isinstance(value, str) and value.strip():
        return value.strip()
    return fallback


def _override_number(overrides: dict[str, object], key: str, fallback: float | None) -> float | None:
    if key not in overrides:
        return fallback
    value = overrides.get(key)
    if value is None:
        return None
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            return float(stripped)
        except ValueError:
            return fallback
    return fallback


def _render_exchange(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    enabled = _override_bool(overrides.get("exchange_enabled"), _problem_has_exchange(problem))
    if enabled:
        return []
    return [
        "# Effective-field terms",
        f"{_surface_call(surface, 'disable_exchange')}()",
    ]


def _render_demag(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    enabled = _override_bool(overrides.get("demag_enabled"), _problem_has_demag(problem))
    realization = overrides.get("demag_realization", _problem_demag_realization(problem))
    explicit_realization = isinstance(realization, str) and realization.strip() not in {
        "",
        "auto",
    }
    air_box_policy = getattr(problem, "air_box_policy", None)
    robin_beta_mode = air_box_policy.robin_beta_mode if air_box_policy is not None else None
    robin_beta_factor = air_box_policy.robin_beta_factor if air_box_policy is not None else None
    has_robin_override = robin_beta_mode is not None or robin_beta_factor is not None
    if enabled and not explicit_realization and not has_robin_override:
        return []
    lines = ["# Outer boundary / demag"]
    if explicit_realization or has_robin_override:
        demag_args: list[str] = []
        if explicit_realization:
            demag_args.append(f"realization={_py_repr(realization)}")
        if robin_beta_mode is not None:
            demag_args.append(f"robin_beta_mode={_py_repr(robin_beta_mode)}")
        if robin_beta_factor is not None:
            demag_args.append(f"robin_beta_factor={_py_float_roundtrip(robin_beta_factor)}")
        lines.append(
            f"{_surface_call(surface, 'demag')}({', '.join(demag_args)})"
        )
    if not enabled:
        lines.append(f"{_surface_call(surface, 'disable_demag')}()")
    return lines


def _render_thermal_noise(
    problem: Problem, *, surface: str, overrides: Mapping[str, object] | None = None
) -> list[str]:
    config = (canonical_thermal_noise(overrides["thermal_noise"])
              if overrides is not None and "thermal_noise" in overrides
              else _export_thermal_noise(problem))
    if config is None:
        return []
    args = [f"temperature={_py_float_roundtrip(config['temperature'])}"]
    if "seed" in config:
        args.append(f"seed={int(config['seed'])}")
    return ["# Brown thermal noise", f"{_surface_call(surface, 'thermal_noise')}({', '.join(args)})"]


def _normalize_vec3(
    value: object,
    *,
    fallback: tuple[float, float, float],
) -> tuple[float, float, float]:
    parsed = _optional_vec3(value)
    return parsed if parsed is not None else fallback


def _py_tuple3(value: tuple[float, float, float]) -> str:
    return f"({_py_number(value[0])}, {_py_number(value[1])}, {_py_number(value[2])})"

def emit_runtime_solver(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
    *,
    defer_external_field: bool = False,
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for study header, engine, PBC, FDM, energy terms, and solver."""
    include_study_header = True
    if isinstance(doc_or_payload, AuthoringDoc):
        name = doc_or_payload.name
        intent = _normalize_mapping(doc_or_payload.execution_intent)
        runtime = _normalize_mapping(doc_or_payload.runtime)
        solver = _normalize_mapping(doc_or_payload.solver)
        fdm_cfg = doc_or_payload.mesh.get("fdm") if isinstance(doc_or_payload.mesh, Mapping) else None
    else:
        payload = _normalize_mapping(doc_or_payload)
        # A surgical insertion must preserve the existing builder and study name.
        include_study_header = payload.get("include_study_header") is not False
        name = str(payload.get("name") or payload.get("study_name") or "study")
        intent = _normalize_mapping(payload.get("execution_intent") or payload)
        runtime = _normalize_mapping(payload.get("runtime") or payload)
        solver = _normalize_mapping(payload.get("solver"))
        fdm_cfg = payload.get("fdm")

    root = "study" if surface == "study" else "fm"
    statements: list[StatementNode] = []

    if include_study_header and surface == "study":
        statements.append(
            AssignStmt(
                target="study",
                value=CallStmt(
                    callee="fm.study",
                    args=(name,),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.name", surface=surface),
                ),
                meta=StatementMeta(domain="runtime_solver", field_path="study.name", surface=surface),
            )
        )
    elif include_study_header and surface == "flat" and name and name != "fullmag_sim":
        statements.append(
            CallStmt(
                callee="fm.name",
                args=(name,),
                meta=StatementMeta(domain="runtime_solver", field_path="study.name", surface=surface),
            )
        )

    backend = str(intent.get("requested_backend") or intent.get("backend") or "auto")
    mode = str(intent.get("requested_mode") or intent.get("mode") or "strict")
    device = str(intent.get("requested_device") or intent.get("device") or "auto")
    precision_raw = intent.get("requested_precision") or intent.get("precision")
    precision = str(precision_raw) if isinstance(precision_raw, str) and precision_raw else "double"
    cpu_threads = intent.get("requested_cpu_threads", intent.get("cpu_threads"))

    if backend != "auto" or mode != "strict" or device != "auto" or precision != "double" or cpu_threads is not None:
        statements.append(
            CallStmt(
                callee=f"{root}.engine",
                args=(backend,),
                meta=StatementMeta(domain="runtime_solver", field_path="study.backend", surface=surface),
            )
        )
    if mode and mode != "strict":
        statements.append(
            CallStmt(
                callee=f"{root}.mode",
                args=(mode,),
                meta=StatementMeta(domain="runtime_solver", field_path="study.mode", surface=surface),
            )
        )
    if device != "auto" or precision != "double":
        device_kwargs: list[tuple[str, object]] = []
        if precision in {"single", "double"}:
            device_kwargs.append(("precision", precision))
        statements.append(
            CallStmt(
                callee=f"{root}.device",
                args=(device,),
                kwargs=tuple(device_kwargs),
                meta=StatementMeta(domain="runtime_solver", field_path="study.device", surface=surface),
            )
        )
    if isinstance(cpu_threads, int) and not isinstance(cpu_threads, bool) and cpu_threads > 0:
        statements.append(
            CallStmt(
                callee=f"{root}.threads",
                args=(cpu_threads,),
                meta=StatementMeta(domain="runtime_solver", field_path="study.cpu_threads", surface=surface),
            )
        )

    parallel_exec = intent.get("parallel_execution")
    if isinstance(parallel_exec, Mapping) and parallel_exec:
        statements.append(
            CallStmt(
                callee=f"{root}.parallel_execution",
                kwargs=tuple((str(k), v) for k, v in parallel_exec.items()),
                meta=StatementMeta(domain="runtime_solver", field_path="study.parallel_execution", surface=surface),
            )
        )

    raw_pbc = runtime.get("pbc")
    if raw_pbc is not None:
        if isinstance(raw_pbc, Mapping):
            raw_axes = raw_pbc.get("axes")
            if isinstance(raw_axes, Sequence) and not isinstance(raw_axes, (str, bytes)) and len(raw_axes) == 3:
                axes = tuple(a == "periodic" or a is True for a in raw_axes)
            else:
                axes = (False, False, False)
            demag_mode = str(raw_pbc.get("demag") or "open")
            image_counts = raw_pbc.get("image_counts")
        else:
            pbc_obj = scene_pbc_from_ir(raw_pbc)
            axes = tuple(bool(v) for v in pbc_obj.axes) if pbc_obj is not None else (False, False, False)
            demag_mode = str(getattr(pbc_obj, "demag", "open") or "open")
            image_counts = getattr(pbc_obj, "image_counts", None)
        pbc_kwargs: list[tuple[str, object]] = [
            (axis, True) for axis, enabled in zip(("x", "y", "z"), axes) if enabled
        ]
        if demag_mode != "open":
            pbc_kwargs.append(("demag", demag_mode))
        if isinstance(image_counts, Sequence) and not isinstance(image_counts, (str, bytes)) and len(image_counts) == 3:
            pbc_kwargs.append(("images", tuple(int(c) for c in image_counts)))
        if pbc_kwargs:
            statements.append(
                CallStmt(
                    callee=f"{root}.pbc",
                    kwargs=tuple(pbc_kwargs),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.pbc", surface=surface),
                )
            )

    fem_demag_policy = runtime.get("fem_demag_solver_policy")
    if isinstance(fem_demag_policy, Mapping) and fem_demag_policy:
        demag_policy_kwargs: list[tuple[str, object]] = []
        for key in ("solver", "preconditioner", "rtol", "atol", "max_iterations", "print_level", "gpu_strategy", "newton_workspace_bytes"):
            val = fem_demag_policy.get(key)
            if val is not None:
                demag_policy_kwargs.append((key, val))
        if demag_policy_kwargs:
            statements.append(
                CallStmt(
                    callee=f"{root}.fem_demag_solver",
                    kwargs=tuple(demag_policy_kwargs),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.fem_demag_solver_policy", surface=surface),
                )
            )

    geometry_order = runtime.get("fem_geometry_order")
    if geometry_order is not None:
        statements.append(
            CallStmt(
                callee=f"{root}.fem_geometry_order",
                args=(validate_fem_geometry_order(geometry_order),),
                meta=StatementMeta(domain="runtime_solver", field_path="study.fem_geometry_order", surface=surface),
            )
        )

    magnetic_order = runtime.get("fem_magnetization_order")
    if magnetic_order is not None:
        statements.append(
            CallStmt(
                callee=f"{root}.fem_magnetization_order",
                args=(validate_fem_magnetization_order(magnetic_order),),
                meta=StatementMeta(domain="runtime_solver", field_path="study.fem_magnetization_order", surface=surface),
            )
        )

    p2_formulation = runtime.get("fem_p2_formulation")
    if p2_formulation is not None:
        statements.append(
            CallStmt(
                callee=f"{root}.fem_p2_formulation",
                args=(validate_fem_p2_formulation(p2_formulation),),
                meta=StatementMeta(domain="runtime_solver", field_path="study.fem_p2_formulation", surface=surface),
            )
        )

    bb_policy = runtime.get("fem_bb_preconditioner")
    if isinstance(bb_policy, str) and bb_policy.strip():
        validated_bb = _validate_fem_bb_preconditioner(bb_policy)
        if validated_bb is not None:
            statements.append(
                CallStmt(
                    callee=f"{root}.fem_bb_preconditioner",
                    args=(validated_bb,),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.fem_bb_preconditioner", surface=surface),
                )
            )

    if isinstance(fdm_cfg, Mapping):
        fdm_kwargs: list[tuple[str, object]] = []
        default_cell = (
            fdm_cfg.get("default_cell")
            if fdm_cfg.get("default_cell") is not None
            else (
                fdm_cfg.get("cell_size_m")
                if fdm_cfg.get("cell_size_m") is not None
                else fdm_cfg.get("cell_size")
            )
        )
        if isinstance(default_cell, Sequence) and not isinstance(default_cell, (str, bytes)) and len(default_cell) == 3:
            fdm_kwargs.append(("default_cell", tuple(float(c) for c in default_cell)))
        raw_per_magnet = fdm_cfg.get("per_magnet") or fdm_cfg.get("per_object_grid")
        if isinstance(raw_per_magnet, Mapping) and raw_per_magnet:
            per_magnet_map: dict[str, object] = {}
            for m_name, raw_grid in sorted(raw_per_magnet.items()):
                grid = _normalize_mapping(raw_grid)
                cell = grid.get("cell") or grid.get("cell_size")
                if isinstance(cell, Sequence) and not isinstance(cell, (str, bytes)) and len(cell) == 3:
                    per_magnet_map[str(m_name)] = CallStmt(
                        callee="fm.FDMGrid",
                        kwargs=(("cell", tuple(float(c) for c in cell)),),
                        meta=StatementMeta(domain="runtime_solver", field_path="study.fdm", surface=surface),
                    )
            if per_magnet_map:
                fdm_kwargs.append(("per_magnet", per_magnet_map))
        raw_fdm_demag = fdm_cfg.get("demag")
        if isinstance(raw_fdm_demag, Mapping) and raw_fdm_demag:
            dm_kwargs: list[tuple[str, object]] = []
            for key in ("strategy", "mode", "fft_backend", "explain", "common_cells", "common_cells_xy", "common_cell_size"):
                if raw_fdm_demag.get(key) is not None:
                    dm_kwargs.append((key, raw_fdm_demag[key]))
            if dm_kwargs:
                fdm_kwargs.append(
                    (
                        "demag",
                        CallStmt(
                            callee="fm.FDMDemag",
                            kwargs=tuple(dm_kwargs),
                            meta=StatementMeta(domain="runtime_solver", field_path="study.fdm", surface=surface),
                        ),
                    )
                )
        bc = fdm_cfg.get("boundary_correction")
        if isinstance(bc, str) and bc.strip():
            fdm_kwargs.append(("boundary_correction", bc.strip()))
        phi_floor = _number_or_none(fdm_cfg.get("boundary_phi_floor"))
        if phi_floor is not None:
            fdm_kwargs.append(("boundary_phi_floor", phi_floor))
        delta_min = _number_or_none(fdm_cfg.get("boundary_delta_min"))
        if delta_min is not None:
            fdm_kwargs.append(("boundary_delta_min", delta_min))
        if fdm_kwargs:
            statements.append(
                CallStmt(
                    callee=f"{root}.fdm",
                    kwargs=tuple(fdm_kwargs),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.fdm", surface=surface),
                )
            )

    if runtime.get("exchange_enabled") is False:
        statements.append(
            CallStmt(
                callee=f"{root}.disable_exchange",
                meta=StatementMeta(domain="runtime_solver", field_path="study.exchange_enabled", surface=surface),
            )
        )
    demag_enabled = runtime.get("demag_enabled")
    demag_realization = runtime.get("demag_realization")
    if isinstance(demag_realization, str) and demag_realization.strip() and demag_realization != "auto":
        statements.append(
            CallStmt(
                callee=f"{root}.demag",
                kwargs=(("realization", demag_realization),),
                meta=StatementMeta(domain="runtime_solver", field_path="study.demag_realization", surface=surface),
            )
        )
    if demag_enabled is False:
        statements.append(
            CallStmt(
                callee=f"{root}.disable_demag",
                meta=StatementMeta(domain="runtime_solver", field_path="study.demag_enabled", surface=surface),
            )
        )

    raw_thermal = runtime.get("thermal_noise")
    if isinstance(raw_thermal, Mapping):
        temp = _number_or_none(raw_thermal.get("temperature"))
        if temp is not None:
            tn_kwargs: list[tuple[str, object]] = [("temperature", temp)]
            seed = raw_thermal.get("seed")
            if isinstance(seed, int) and not isinstance(seed, bool):
                tn_kwargs.append(("seed", seed))
            statements.append(
                CallStmt(
                    callee=f"{root}.thermal_noise",
                    kwargs=tuple(tn_kwargs),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.thermal_noise", surface=surface),
                )
            )

    ext_field = None if defer_external_field else runtime.get("external_field")
    if isinstance(ext_field, Sequence) and not isinstance(ext_field, (str, bytes)) and len(ext_field) == 3:
        vec = tuple(float(v) for v in ext_field)
        statements.append(
            CallStmt(
                callee=f"{root}.b_ext",
                args=vec,
                meta=StatementMeta(domain="runtime_solver", field_path="study.external_field", surface=surface),
            )
        )

    rot_dmi = _number_or_none(runtime.get("rotated_interfacial_dmi"))
    if rot_dmi is not None:
        if surface != "study":
            raise ValueError("rotated_interfacial_dmi requires the canonical study API surface")
        rot_kwargs: list[tuple[str, object]] = [("D", rot_dmi)]
        rot_ids = runtime.get("rotated_interfacial_dmi_object_ids")
        if isinstance(rot_ids, Sequence) and not isinstance(rot_ids, (str, bytes)) and rot_ids:
            rot_kwargs.append(("object_ids", tuple(str(i) for i in rot_ids)))
        statements.append(
            CallStmt(
                callee="study.terms.add",
                args=(
                    CallStmt(
                        callee="fm.RotatedInterfacialDMI",
                        kwargs=tuple(rot_kwargs),
                        meta=StatementMeta(domain="runtime_solver", surface=surface),
                    ),
                ),
                meta=StatementMeta(domain="runtime_solver", field_path="study.rotated_interfacial_dmi", surface=surface),
            )
        )

    if solver:
        solver_kwargs: list[tuple[str, object]] = []
        integrator = solver.get("integrator")
        if isinstance(integrator, str) and integrator:
            solver_kwargs.append(("integrator", integrator))
        fixed_dt = _number_or_none(solver.get("fixed_timestep"))
        if fixed_dt is not None:
            solver_kwargs.append(("fix_dt", fixed_dt))
        else:
            max_err = _number_or_none(solver.get("max_err"))
            if max_err is not None:
                solver_kwargs.append(("max_err", max_err))
            for key in ("dt_initial", "dt_min", "dt_max"):
                val = _number_or_none(solver.get(key))
                if val is not None:
                    solver_kwargs.append((key, val))
        gamma = _number_or_none(solver.get("gamma"))
        if gamma is not None:
            solver_kwargs.append(("gamma", gamma))
        demag_interval = _number_or_none(solver.get("demag_interval_s"))
        if demag_interval is not None:
            solver_kwargs.append(("demag_interval_s", demag_interval))
        if solver_kwargs:
            statements.append(
                CallStmt(
                    callee=f"{root}.solver",
                    kwargs=tuple(solver_kwargs),
                    meta=StatementMeta(domain="runtime_solver", field_path="study.solver", surface=surface),
                )
            )

    return statements


register_domain_emitter("runtime_solver", emit_runtime_solver)
