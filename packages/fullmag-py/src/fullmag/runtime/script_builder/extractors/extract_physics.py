"""Physics, materials, interactions, transport, and output draft extractors."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
import math
from typing import cast

from fullmag.model.antenna import (
    AntennaFieldSource,
    CPWAntenna,
    MicrostripAntenna,
)
from fullmag.model.current_transport import CurrentTransport
from fullmag.model.discretization import FDM, FEM, FemLinearSolverPolicy
from fullmag.model.energy import (
    BulkDMI,
    Demag,
    Exchange,
    InterfacialDMI,
    RotatedInterfacialDMI,
    ThermalNoise,
    Zeeman,
)
from fullmag.model.output_storage import OutputStorage
from fullmag.model.outputs import Snapshot
from fullmag.model.problem import Problem
from fullmag.model.spin_transport import SpinDriftDiffusion
from fullmag.model.structure import Ferromagnet
from fullmag.model.study import (
    AntennaFieldSolve,
    DispersiveNep,
    Eigenmodes,
    FieldOnly,
    FloquetStability,
    FrequencyResponse,
    Hysteresis,
    NonlinearAutoOscillator,
    NonlinearDispersion,
    NonlinearFrequencyResponse,
    Relaxation,
    TableAutosave,
    TimeEvolution,
)
from fullmag.runtime.loader import LoadedStage
from fullmag.runtime.script_builder.statement_ir import (
    format_float_roundtrip,
    format_number,
)
from fullmag.runtime.thermal_noise_authoring import canonical_thermal_noise


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_float_roundtrip(value: float) -> str:
    return format_float_roundtrip(value)


def _normalize_mapping(value: object) -> dict[str, object]:
    return dict(value) if isinstance(value, dict) else {}


def _number_or_none(value: object) -> float | None:
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            return float(stripped)
        except ValueError:
            return None
    return None


def _optional_vec3(value: object) -> tuple[float, float, float] | None:
    if isinstance(value, (list, tuple)) and len(value) == 3:
        try:
            return (float(value[0]), float(value[1]), float(value[2]))
        except (TypeError, ValueError):
            return None
    return None


def _normalize_unit_vec3(
    raw: object,
    *,
    field: str,
    fallback: tuple[float, float, float],
) -> list[float]:
    if raw is None:
        vec = list(fallback)
    elif isinstance(raw, (list, tuple)) and len(raw) == 3:
        vec = []
        for idx, item in enumerate(raw):
            if isinstance(item, bool) or not isinstance(item, (int, float)):
                raise ValueError(f"{field}[{idx}] must be a finite number")
            val = float(item)
            if not math.isfinite(val):
                raise ValueError(f"{field}[{idx}] must be finite")
            vec.append(val)
    else:
        raise ValueError(f"{field} must be a 3-element numeric vector")
    norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
    if norm <= 1e-12:
        raise ValueError(f"{field} must have nonzero norm")
    return [vec[0] / norm, vec[1] / norm, vec[2] / norm]


def _finite_number(value: object) -> float | None:
    if isinstance(value, bool):
        return None
    try:
        numeric = float(value) if value is not None and value != "" else None
    except (TypeError, ValueError):
        return None
    return numeric if numeric is not None and math.isfinite(numeric) else None


def _text_number(value: float | None) -> str:
    return "" if value is None else _py_number(value)


def _text_value(value: object) -> str:
    if value is None:
        return ""
    text = str(value).strip()
    return text


def _export_current_module_entry(module: object) -> dict[str, object]:
    if isinstance(module, CurrentTransport):
        return copy.deepcopy(module.to_ir())
    if not isinstance(module, AntennaFieldSource):
        raise ValueError(f"unsupported current module kind: {type(module).__name__}")
    if module.model == "prescribed_zeeman_mask":
        entry: dict[str, object] = {
            "kind": "antenna_field_source",
            "name": module.name,
            "model": module.model,
            "object": str(module.object),
            "B": float(module.B if module.B is not None else 0.0),
            "direction": list(module.direction),
            "spatial_profile": module.spatial_profile or {"kind": "uniform"},
        }
        if module.waveform is not None:
            entry["waveform"] = module.waveform.to_ir()
        return entry
    antenna = module.antenna
    antenna_kind = type(antenna).__name__
    if isinstance(antenna, MicrostripAntenna):
        antenna_params = {
            "width": antenna.width,
            "thickness": antenna.thickness,
            "height_above_magnet": antenna.height_above_magnet,
            "preview_length": antenna.preview_length,
            "center_x": antenna.center_x,
            "center_y": antenna.center_y,
        }
    elif isinstance(antenna, CPWAntenna):
        antenna_params = {
            "signal_width": antenna.signal_width,
            "gap": antenna.gap,
            "ground_width": antenna.ground_width,
            "thickness": antenna.thickness,
            "height_above_magnet": antenna.height_above_magnet,
            "preview_length": antenna.preview_length,
            "center_x": antenna.center_x,
            "center_y": antenna.center_y,
        }
    else:
        raise ValueError(f"unsupported antenna kind: {type(antenna).__name__}")

    drive = {
        "current_a": module.drive.current_a,
        "frequency_hz": module.drive.frequency_hz,
        "phase_rad": module.drive.phase_rad,
        "waveform": module.drive.waveform.to_ir() if module.drive.waveform is not None else None,
    }
    return {
        "kind": "antenna_field_source",
        "name": module.name,
        "solver": module.solver,
        "air_box_factor": module.air_box_factor,
        "antenna_kind": antenna_kind,
        "antenna_params": antenna_params,
        "drive": drive,
    }


def _export_excitation_analysis(problem: Problem) -> dict[str, object] | None:
    analysis = problem.excitation_analysis
    if analysis is None:
        return None
    return analysis.to_ir()


def _export_spin_transport_entry(
    problem: Problem,
    module: SpinDriftDiffusion,
) -> dict[str, object]:
    """Export a spin-transport solve with its source-owned coupling."""
    source = next(
        (
            candidate
            for candidate in problem.current_modules
            if isinstance(candidate, CurrentTransport)
            and candidate.name == module.current_source_id
        ),
        None,
    )
    coupling = source.coupling if isinstance(source, CurrentTransport) else None
    return copy.deepcopy(module.to_ir(coupling=coupling))


def _export_spin_torque_entry(module: object) -> dict[str, object]:
    """Export a spin-torque module as a JSON-serialisable builder draft entry."""
    if hasattr(module, "to_ir_module"):
        return module.to_ir_module()
    raise ValueError(f"unsupported spin torque module kind: {type(module).__name__}")


def _study_outputs(
    study: FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | FloquetStability | DispersiveNep | NonlinearAutoOscillator | NonlinearDispersion | NonlinearFrequencyResponse | FrequencyResponse | Hysteresis | None,
) -> Sequence[object]:
    return tuple(getattr(study, "outputs", ())) if study is not None else ()


def _study_table_autosave(
    study: FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | FloquetStability | DispersiveNep | NonlinearAutoOscillator | NonlinearDispersion | NonlinearFrequencyResponse | FrequencyResponse | Hysteresis | None,
) -> TableAutosave | None:
    table_autosave = getattr(study, "_table_autosave", None)
    return table_autosave if isinstance(table_autosave, TableAutosave) else None


def _export_table_autosave(problem: Problem) -> dict[str, object] | None:
    if problem.study is None:
        return None
    table_autosave = _study_table_autosave(problem.study)
    return table_autosave.to_ir() if table_autosave is not None else None


def _export_output_storage(problem: Problem) -> dict[str, object] | None:
    raw = _normalize_mapping(problem.runtime_metadata).get("output_storage")
    return OutputStorage.from_ir(raw).to_ir() if raw is not None else None


def _magnet_dmi(
    problem: Problem,
    magnet: Ferromagnet,
    parameter: str,
    term_type: type[InterfacialDMI] | type[BulkDMI],
) -> float | None:
    material_value = getattr(magnet.material, parameter)
    for term in problem.energy:
        if not isinstance(term, term_type):
            continue
        if term.D == 0 and material_value is None and magnet.object_id is not None:
            metadata = problem.runtime_metadata.get("material_assets")
            inactive = metadata.get("inactive_dmi") if isinstance(metadata, Mapping) else None
            keys = inactive.get(magnet.object_id) if isinstance(inactive, Mapping) else None
            # The flat DSL promotes an authored local zero into a global term.
            # Its mirror must not reactivate a dormant coefficient on another object.
            if isinstance(keys, list) and parameter in keys and _material_dmi_mirror_matches(
                problem, parameter=parameter, explicit_value=term.D,
            ):
                return None
        return term.D
    return material_value


def _magnet_interfacial_dmi_normal(problem: Problem) -> list[float] | None:
    from fullmag.model.structure import MaterialParameterField

    for term in problem.energy:
        if (
            isinstance(term, InterfacialDMI)
            and term.interface_normal is not None
            and not isinstance(term.interface_normal, MaterialParameterField)
        ):
            return _normalize_unit_vec3(
                list(term.interface_normal),
                field="interfacial_dmi.interface_normal",
                fallback=(0.0, 0.0, 1.0),
            )
    return None


def _magnet_interfacial_dmi_normal_field(problem: Problem) -> dict[str, object] | None:
    from fullmag.model.structure import MaterialParameterField

    for term in problem.energy:
        if isinstance(term, InterfacialDMI) and isinstance(
            term.interface_normal, MaterialParameterField
        ):
            payload = dict(term.interface_normal.to_ir())
            if term.interface_normal.values is not None:
                payload["values"] = list(term.interface_normal.values)
            return payload
    return None


def _material_dmi_mirror_matches(
    problem: Problem,
    *,
    parameter: str,
    explicit_value: float,
) -> bool:
    """Return whether one explicit DMI term mirrors every material value.

    The legacy flat API promotes a material ``Dind``/``Dbulk`` assignment to
    one energy term while retaining the material coefficient.  Canonical
    rendering can preserve that representation only when all referenced
    magnets carry the same scalar value as the explicit term; otherwise the
    explicit-first renderer would silently overwrite a per-magnet value.
    """
    values = [
        getattr(magnet.material, parameter)
        for magnet in problem.magnets
        if getattr(magnet.material, parameter) is not None
    ]
    return bool(values) and all(value == explicit_value for value in values)


def _snapshot_quantity_string(snapshot: Snapshot) -> str:
    if snapshot.component == "3D":
        return snapshot.field
    if snapshot.field == "m":
        return f"m{snapshot.component}"
    return f"{snapshot.field}_{snapshot.component}"


def _problem_demag_realization(problem: Problem) -> str | None:
    for term in problem.energy:
        if isinstance(term, Demag):
            return term.realization
    authored = _normalize_mapping(problem.runtime_metadata).get(
        "authored_demag_realization"
    )
    return str(authored) if isinstance(authored, str) and authored.strip() else None


def _problem_has_exchange(problem: Problem) -> bool:
    return any(isinstance(term, Exchange) for term in problem.energy)


def _problem_has_demag(problem: Problem) -> bool:
    return any(isinstance(term, Demag) for term in problem.energy)


def _problem_external_field(problem: Problem) -> list[float] | None:
    for term in problem.energy:
        if isinstance(term, Zeeman):
            return [float(term.B[0]), float(term.B[1]), float(term.B[2])]
    return None


def _problem_rotated_interfacial_dmi_term(
    problem: Problem,
) -> RotatedInterfacialDMI | None:
    for term in problem.energy:
        if isinstance(term, RotatedInterfacialDMI):
            return term
    return None


def _problem_rotated_interfacial_dmi(problem: Problem) -> float | None:
    term = _problem_rotated_interfacial_dmi_term(problem)
    return term.D if term is not None else None


def _problem_rotated_interfacial_dmi_object_ids(
    problem: Problem,
) -> list[str] | None:
    term = _problem_rotated_interfacial_dmi_term(problem)
    if term is None or term.object_ids is None:
        return None
    return list(term.object_ids)


def _export_demag_realization(problem: Problem) -> str | None:
    realization = _problem_demag_realization(problem)
    if (
        problem.runtime.backend_target.value == "fdm"
        and isinstance(realization, str)
        and realization.strip().lower() == "auto"
    ):
        # FDM demag strategy lives under ``study.fdm.demag``; the FEM-style
        # ``auto`` realization default must not be exported for an FDM lane.
        return None
    return str(realization) if isinstance(realization, str) and realization.strip() else None


def _export_fdm(problem: Problem) -> dict[str, object] | None:
    fdm = problem.discretization.fdm if problem.discretization is not None else None
    if not isinstance(fdm, FDM):
        return None
    payload: dict[str, object] = {
        "default_cell": list(fdm.default_cell) if fdm.default_cell is not None else None,
        "per_magnet": (
            {
                name: {"cell": list(grid.cell)}
                for name, grid in sorted((fdm.per_magnet or {}).items())
            }
            if fdm.per_magnet
            else None
        ),
        "boundary_correction": fdm.boundary_correction,
        "boundary_phi_floor": fdm.boundary_phi_floor,
        "boundary_delta_min": fdm.boundary_delta_min,
        "projection_policy": fdm.projection_policy,
    }
    if fdm.demag is not None:
        payload["demag"] = {
            "strategy": fdm.demag.strategy,
            "mode": fdm.demag.mode,
            "fft_backend": fdm.demag.fft_backend,
            "common_cells": list(fdm.demag.common_cells)
            if fdm.demag.common_cells is not None
            else None,
            "common_cells_xy": list(fdm.demag.common_cells_xy)
            if fdm.demag.common_cells_xy is not None
            else None,
            "common_cell_size": list(fdm.demag.common_cell_size)
            if fdm.demag.common_cell_size is not None
            else None,
            "explain": fdm.demag.explain,
        }
    else:
        payload["demag"] = None
    return payload


def _export_thermal_noise(problem: Problem) -> dict[str, object] | None:
    terms = [term for term in problem.energy if isinstance(term, ThermalNoise)]
    if not terms:
        return None
    if len(terms) != 1:
        raise ValueError("canonical flat-script rewrite requires at most one ThermalNoise term")
    term = terms[0]
    config: dict[str, object] = {"temperature": term.temperature}
    if term.seed is not None:
        config["seed"] = str(term.seed)
    return canonical_thermal_noise(config)


def _object_damping(problem: Problem) -> dict[str, float]:
    return {m.object_id or m.name: m.material.alpha for m in problem.magnets}


def _run_damping(stage: LoadedStage, base: Mapping[str, float]) -> dict[str, float]:
    if stage.action is not None or not isinstance(stage.problem.study, TimeEvolution):
        return {}
    return {key: value for key, value in _object_damping(stage.problem).items()
            if key in base and base[key] != value}


def _with_run_damping(
    calls: list[str], damping: object, handles: Mapping[str, str]
) -> list[str]:
    if not isinstance(damping, Mapping):
        raise ValueError("gilbert_damping_by_object must be a mapping")
    setters, restores = [], []
    for object_id, alpha in damping.items():
        if object_id not in handles:
            raise ValueError(f"unknown magnetic object in run damping: {object_id!r}")
        if type(alpha) not in (float, int) or not math.isfinite(alpha) or alpha < 0:
            raise ValueError("run Gilbert damping must be finite and non-negative")
        handle = handles[object_id]
        saved = f"_{handle}_alpha_before_run"
        setters.extend([f"{saved} = {handle}.alpha.value", f"{handle}.alpha = {_py_float_roundtrip(alpha)}"])
        restores.append(f"{handle}.alpha = {saved}")
    return [*setters, *calls, *restores]


def _export_fem_demag_solver_policy(problem: Problem) -> dict[str, object] | None:
    fem = problem.discretization.fem if problem.discretization is not None else None
    if not isinstance(fem, FEM) or fem.demag_solver_policy is None:
        return None
    policy: FemLinearSolverPolicy = fem.demag_solver_policy
    payload: dict[str, object] = {
        "solver": policy.solver,
        "preconditioner": policy.preconditioner,
        "rtol": policy.rtol,
        "max_iterations": policy.max_iterations,
        "print_level": policy.print_level,
        "gpu_strategy": policy.gpu_strategy,
    }
    if policy.atol is not None:
        payload["atol"] = policy.atol
    return payload


def _fem_demag_solver_policy_from_value(
    value: object,
    *,
    context: str,
) -> FemLinearSolverPolicy | None:
    if value is None:
        return None
    if not isinstance(value, Mapping):
        raise ValueError(f"{context} must be an object or null")
    allowed = {
        "solver",
        "preconditioner",
        "rtol",
        "atol",
        "max_iterations",
        "print_level",
        "gpu_strategy",
    }
    unknown = sorted(str(key) for key in value if key not in allowed)
    if unknown:
        raise ValueError(f"{context} has unsupported keys: {', '.join(unknown)}")
    kwargs: dict[str, object] = {}
    for key in ("solver", "preconditioner", "gpu_strategy"):
        if value.get(key) is not None:
            kwargs[key] = str(value[key])
    for key in ("rtol", "atol"):
        if value.get(key) is not None:
            kwargs[key] = float(cast(float, value[key]))
    for key in ("max_iterations", "print_level"):
        if value.get(key) is not None:
            raw = value[key]
            if isinstance(raw, bool) or not isinstance(raw, (int, float)) or int(raw) != raw:
                raise ValueError(f"{context}.{key} must be an integer")
            kwargs[key] = int(raw)
    return FemLinearSolverPolicy(**kwargs)  # type: ignore[arg-type]


def _export_fem_bb_preconditioner(problem: Problem) -> str | None:
    fem = problem.discretization.fem if problem.discretization is not None else None
    return fem.gpu_bb_preconditioner if isinstance(fem, FEM) else None
