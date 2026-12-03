from __future__ import annotations

import copy
import json
import keyword
import math
import re
import tempfile
from pathlib import Path
from typing import Mapping, Sequence, cast

from fullmag.runtime.execution_intent import (
    EXECUTION_INTENT_KEYS, copy_execution_intent, validate_execution_intent_fields,
)
from fullmag.runtime.thermal_noise_authoring import canonical_thermal_noise

from fullmag._validation import (
    AUTO_SINC_NYQUIST_GUARD_FACTOR,
    SamplingPeriod,
    normalize_sampling_period,
)
from fullmag.init.magnetization import (
    RandomMagnetization,
    SampledMagnetization,
    UniformMagnetization,
)
from fullmag.init.textures import PresetTexture
from fullmag.init.state_io import infer_magnetization_state_format
from fullmag.model.absorbing_boundary import AbsorbingBoundaryLayer, AbsorbingBoundaryLayers, SpatialAbsorbingLayer
from fullmag.model.antenna import (
    ANTENNA_PORT_MODE_SCHEMA_VERSION,
    AntennaSourceCutRt0,
    AntennaFieldSource,
    CPWAntenna,
    DriveActivation,
    FieldTarget,
    GaussianPlaneWaveFieldProfile,
    GeometryMaskFieldProfile,
    MicrostripAntenna,
    RegionalFieldDrive,
    RfDrive,
    SincFieldProfile,
    SpinWaveExcitationAnalysis,
    UniformFieldProfile,
)
from fullmag.model.current_transport import CurrentTransport
from fullmag.model.discretization import FDM, FDMGrid, FEM, FDMDemag, FemLinearSolverPolicy
from fullmag.model.spin_torque import (
    DriftDiffusionSpinTorque as LegacyDriftDiffusionSpinTorque,
    InterfaceCppSTT,
    PrescribedSpinOrbitTorque,
    SlonczewskiSTT,
    TimeExpression,
    SpinOrbitTorque,
    ZhangLiSTT,
)
from fullmag.model.spin_transport import (
    DriftDiffusionSpinTorque as CanonicalDriftDiffusionSpinTorque,
    SpinDriftDiffusion,
)
from fullmag.model.domain_frame import build_domain_frame, geometry_bounds as shared_geometry_bounds
from fullmag.model.dynamics import (
    ADAPTIVE_INTEGRATORS,
    AdaptiveTimestep,
    DEFAULT_GAMMA,
    LLG,
)
from fullmag.model.energy import BulkDMI, Constant, CubicAnisotropy, Demag, Exchange, InterfacialDMI, Magnetoelastic, OerstedField, OerstedCylinder, PiecewiseLinear, Pulse, RotatedInterfacialDMI, SincPulse, Sinusoidal, ThermalNoise, UniaxialAnisotropy, Zeeman
from fullmag.model.eigen import serialize_k_sampling
from fullmag.model.geometry import (
    ANTENNA_LAYOUT_TYPES,
    CPWAntennaLayout,
    ArchWaveguide,
    Array3D,
    ArrayAxisSpec,
    Box,
    Cone,
    Cylinder,
    Difference,
    Ellipse,
    Ellipsoid,
    ImportedGeometry,
    InductiveLoopLayout,
    Intersection,
    MeanderAntennaLayout,
    MicrostripAntennaLayout,
    Path3DWaypoint,
    PiecewisePath3DLayout,
    PolygonPrism,
    SinWaveguide,
    SlicePlane,
    Torus,
    Transform,
    Translate,
    Union,
    Xor,
    quaternion_from_euler_xyz_deg,
)
from fullmag.model.output_storage import OutputStorage
from fullmag.model.execution_profile import ExecutionProfile, ExecutionRequestLayer, _parallel_execution_lane
from fullmag.model.compute_resources import ComputeResources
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
from fullmag.model.problem import FdmPbc, ParallelExecutionPolicy, Problem
from fullmag.model.structure import Ferromagnet
from fullmag.model.study import (
    AntennaFieldSolve,
    DEFAULT_RELAXATION_MAX_STEPS,
    DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM,
    DEFAULT_TABLE_AUTOSAVE_QUANTITIES,
    Eigenmodes,
    FieldAutosave,
    FieldOnly,
    FiniteKResponseAnalysis,
    FrequencyResponse,
    Hysteresis,
    RelaxStop,
    Relaxation,
    StageAutosave,
    TableAutosave,
    TimeEvolution,
)
from fullmag.runtime.fem_demag_accuracy import (
    validate_authored_fem_demag_accuracy_contract,
    validate_fem_demag_accuracy_contract,
)
from fullmag.runtime.loader import LoadedProblem, LoadedStage, load_problem_from_script


DEFAULT_ADAPTIVE_DT_MIN = 1e-15
DEFAULT_ADAPTIVE_ATOL = 1e-6


class PinnedFemMeshSourceOutsideRoot(ValueError):
    """A pinned domain mesh cannot be carried by this source script."""


def _is_exact_max_err_policy(policy: AdaptiveTimestep) -> bool:
    return (
        policy._tolerance_mode == "max_error"
        and policy.rtol == 0.0
        and policy.safety == 0.9
        and policy.growth_limit == 2.0
        and policy.shrink_limit == 0.2
        and policy.max_spin_rotation is None
        and policy.norm_tolerance is None
    )


def _adaptive_timestep_draft(policy: AdaptiveTimestep | None) -> dict[str, object] | None:
    if policy is None or _is_exact_max_err_policy(policy):
        return None
    return {
        "atol": _text_number(policy.atol),
        "rtol": _text_number(policy.rtol),
        "dt_initial": _text_number(policy.dt_initial),
        "dt_min": _text_number(policy.dt_min),
        "dt_max": _text_number(policy.dt_max),
        "safety": _text_number(policy.safety),
        "growth_limit": _text_number(policy.growth_limit),
        "shrink_limit": _text_number(policy.shrink_limit),
        "max_spin_rotation": _text_number(policy.max_spin_rotation),
        "norm_tolerance": _text_number(policy.norm_tolerance),
    }


def _stage_adaptive_timestep_draft(
    policy: AdaptiveTimestep | None,
) -> dict[str, object] | None:
    if policy is None:
        return None
    return {
        "tolerance_mode": policy._tolerance_mode,
        "atol": _text_number(policy.atol),
        "rtol": _text_number(policy.rtol),
        "dt_initial": _text_number(policy.dt_initial),
        "dt_min": _text_number(policy.dt_min),
        "dt_max": _text_number(policy.dt_max),
        "safety": _text_number(policy.safety),
        "growth_limit": _text_number(policy.growth_limit),
        "shrink_limit": _text_number(policy.shrink_limit),
        "max_spin_rotation": _text_number(policy.max_spin_rotation),
        "norm_tolerance": _text_number(policy.norm_tolerance),
    }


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


def _builder_base_problem(loaded: LoadedProblem) -> Problem:
    return loaded.pipeline_base_problem(loaded.workspace_problem or loaded.problem)


def export_builder_draft(
    loaded: LoadedProblem,
    *,
    replay_initial_magnetization: bool = True,
) -> dict[str, object]:
    base_problem = loaded.pipeline_base_problem(
        loaded.workspace_problem or loaded.problem,
        replay_initial_magnetization=replay_initial_magnetization,
    )
    authored_problem = loaded.workspace_problem or loaded.problem
    base_damping = _object_damping(base_problem)
    base_field = _problem_external_field(base_problem)
    relax_stage = _first_relax_stage(loaded)
    source_root = loaded.source_path.parent
    base_dynamics = getattr(base_problem.study, "dynamics", None)
    adaptive_policy = (
        base_dynamics.adaptive_timestep if base_dynamics is not None else None
    )
    exact_max_err = (
        adaptive_policy is not None and _is_exact_max_err_policy(adaptive_policy)
    )
    pbc = base_problem.pbc
    if isinstance(pbc, FdmPbc):
        pbc_ir = pbc.to_ir()
    elif pbc is None:
        pbc_ir = None
    else:
        pbc_ir = FdmPbc(tuple(bool(value) for value in pbc)).to_ir()

    draft = {
        **copy_execution_intent(authored_problem.runtime_metadata),
        "revision": 1,
        "study_name": base_problem.name,
        "backend": base_problem.runtime.backend_target.value,
        "requested_backend": base_problem.runtime.backend_target.value,
        "requested_device": base_problem.runtime.device_target.value,
        "requested_precision": base_problem.runtime.execution_precision.value,
        "requested_mode": base_problem.runtime.execution_mode.value,
        "cpu_threads": base_problem.runtime.cpu_threads,
        "parallel_execution": base_problem.runtime.parallel_execution.to_ir(),
        "pbc": pbc_ir,
        "fem_demag_solver_policy": _export_fem_demag_solver_policy(base_problem),
        "fem_bb_preconditioner": _export_fem_bb_preconditioner(base_problem),
        "fem_demag_accuracy_contract": validate_authored_fem_demag_accuracy_contract(
            base_problem.runtime_metadata,
            context="runtime_metadata.fem_demag_accuracy_contract",
        ),
        "exchange_enabled": _problem_has_exchange(base_problem),
        "demag_enabled": _problem_has_demag(base_problem),
        "demag_realization": _export_demag_realization(base_problem),
        "external_field": _problem_external_field(base_problem),
        "thermal_noise": _export_thermal_noise(base_problem),
        "rotated_interfacial_dmi": _problem_rotated_interfacial_dmi(base_problem),
        "rotated_interfacial_dmi_object_ids": (
            _problem_rotated_interfacial_dmi_object_ids(base_problem)
        ),
        "solver": {
            "integrator": base_dynamics.integrator if base_dynamics is not None else None,
            "fixed_timestep": _text_number(base_dynamics.fixed_timestep) if base_dynamics is not None else None,
            "dt_initial": _text_number(
                adaptive_policy.dt_initial
                if exact_max_err
                else None
            ),
            "dt_min": _text_number(
                adaptive_policy.dt_min
                if exact_max_err
                else None
            ),
            "dt_max": _text_number(
                adaptive_policy.dt_max
                if exact_max_err
                else None
            ),
            "max_err": _text_number(
                adaptive_policy.atol
                if exact_max_err
                else None
            ),
            "adaptive_timestep": _adaptive_timestep_draft(adaptive_policy),
            "demag_interval_s": _text_number(
                base_dynamics.field_refresh.demag_interval_s
                if base_dynamics is not None and base_dynamics.field_refresh is not None
                else None
            ),
            "gamma": _text_number(
                base_dynamics.gamma
                if base_dynamics is not None
                and base_dynamics.gamma is not None
                and abs(base_dynamics.gamma - DEFAULT_GAMMA) > 1e-12
                else None
            ),
            "relax_algorithm": relax_stage.algorithm if relax_stage is not None else "llg_overdamped",
            "torque_tolerance": _text_number(
                relax_stage.torque_tolerance
                if relax_stage is not None
                else DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM
            ),
            "energy_tolerance": _text_number(
                relax_stage.energy_tolerance if relax_stage is not None else None
            ),
            "max_relax_steps": str(
                relax_stage.max_steps
                if relax_stage is not None
                else DEFAULT_RELAXATION_MAX_STEPS
            ),
            "max_relaxation_time_s": _text_number(
                relax_stage.stop.max_relaxation_time_s
                if relax_stage is not None
                else None
            ),
        },
        "mesh": _export_global_mesh_state(base_problem),
        "universe": _export_universe(base_problem),
        "domain_frame": _export_domain_frame(base_problem, source_root=source_root),
        "stages": [
            _export_stage_draft_with_identity(stage, base_damping, base_field)
            for stage in _builder_stage_sequence(loaded)
        ],
        "study_pipeline": export_study_pipeline_document(loaded),
        "table_autosave": _export_table_autosave(base_problem),
        "output_storage": _export_output_storage(base_problem),
        "initial_state": _export_initial_state(base_problem),
        "geometries": [
            *[
                _export_geometry_entry(magnet, base_problem, source_root=source_root)
                for magnet in base_problem.magnets
            ],
            *[
                _export_auxiliary_geometry_entry(
                    geometry,
                    base_problem,
                    source_root=source_root,
                )
                for geometry in base_problem.auxiliary_geometries
            ],
        ],
        "couplings": [coupling.to_ir() for coupling in base_problem.couplings],
        "current_modules": [
            _export_current_module_entry(module) for module in base_problem.current_modules
        ],
        "antenna_port_modes": [
            mode.to_ir() for mode in base_problem.antenna_port_modes
        ],
        "antenna_field_solve_stages": [
            stage.to_ir(source_root=source_root) for stage in authored_problem.antenna_field_solve_stages
        ],
        "antenna_target_projections": [
            projection.to_ir() for projection in authored_problem.antenna_target_projections
        ],
        "solved_antenna_drives": [
            drive.to_ir() for drive in authored_problem.solved_antenna_drives
        ],
        "antenna_spectrum_requests": [
            request.to_ir() for request in authored_problem.antenna_spectrum_requests
        ],
        "spin_transports": [
            _export_spin_transport_entry(base_problem, module)
            for module in base_problem.spin_transports
        ],
        "field_drives": [drive.to_ir() for drive in base_problem.field_drives],
        "mask_field_drives": [antenna.to_ir() for antenna in base_problem.mask_field_drives],
        "planar_monitors": [monitor.to_ir() for monitor in base_problem.monitors],
        "spin_torques": [
            _export_spin_torque_entry(module) for module in base_problem.spin_torques
        ],
        "oersted_terms": [
            term.to_ir()
            for term in base_problem.energy
            if isinstance(term, (OerstedCylinder, OerstedField))
        ],
        "excitation_analysis": _export_excitation_analysis(base_problem),
    }
    if base_problem.elasticity_modules:
        draft["elasticity_modules"] = [
            module.to_ir() for module in base_problem.elasticity_modules
        ]
    if base_problem.magnetoelastic_modules:
        elasticity_by_object = {
            module.object_id: module.elasticity
            for module in base_problem.elasticity_modules
        }
        draft["magnetoelastic_modules"] = [
            module.to_ir(elasticity=elasticity_by_object.get(module.object_id))
            for module in base_problem.magnetoelastic_modules
        ]
    if base_problem.acoustic_drives:
        draft["acoustic_drives"] = [
            drive.to_ir() for drive in base_problem.acoustic_drives
        ]
    if base_problem.mechanical_bcs:
        draft["mechanical_bcs"] = [
            bc.to_ir() for bc in base_problem.mechanical_bcs
        ]
    hidden_object_ids = authored_problem.runtime_metadata.get("hidden_scene_object_ids")
    if hidden_object_ids:
        draft["hidden_scene_object_ids"] = hidden_object_ids
    from fullmag.runtime.domain_mesh_source import source_from_problem
    shared_source = source_from_problem(base_problem)
    if shared_source is not None:
        draft["shared_domain_mesh_source"] = shared_source
    material_metadata = base_problem.runtime_metadata.get("material_assets")
    if material_metadata is not None:
        from fullmag.runtime.material_assets import (
            canonical_material_assets,
            reconcile_material_assets,
            restore_inactive_material_dmi,
        )

        material_metadata = canonical_material_assets(material_metadata)
        for magnet in base_problem.magnets:
            if magnet.object_id is None:
                # The DSL's default ID remains its name, but a newly authored
                # geometry without an explicit ID cannot inherit an old asset.
                material_metadata["assignments"].pop(magnet.name, None)
                material_metadata.get("inactive_dmi", {}).pop(magnet.name, None)
                material_metadata.get("active_dmi_without_coefficient", {}).pop(magnet.name, None)
        restore_inactive_material_dmi(material_metadata, draft["geometries"])
        draft["material_assets"] = reconcile_material_assets(
            material_metadata,
            draft["geometries"],
            elasticity_modules=draft.get("elasticity_modules"),
            magnetoelastic_modules=draft.get("magnetoelastic_modules"),
        )
    fem_domain_mesh = _export_fem_domain_mesh_reference(
        base_problem,
        source_root=source_root,
    )
    if fem_domain_mesh is not None:
        draft["fem_domain_mesh"] = fem_domain_mesh
    fdm_draft = _export_fdm(base_problem)
    if fdm_draft is not None:
        draft["fdm"] = fdm_draft
    solver_draft = draft["solver"]
    if base_dynamics is None or base_dynamics.fixed_timestep is None:
        solver_draft.pop("fixed_timestep", None)
    if not solver_draft.get("gamma"):
        solver_draft.pop("gamma", None)
    if not exact_max_err:
        for key in ("dt_initial", "dt_min", "dt_max", "max_err"):
            solver_draft.pop(key, None)
    if adaptive_policy is None or exact_max_err:
        solver_draft.pop("adaptive_timestep", None)
    profile, layers = _execution_profile_values(
        _normalize_mapping(base_problem.runtime_metadata),
        context="runtime_metadata",
    )
    if profile is not None:
        draft["execution_profile"] = profile.to_ir()
        if layers:
            draft["execution_layers"] = [layer.to_ir() for layer in layers]
    resources = _compute_resources_values(
        _normalize_mapping(base_problem.runtime_metadata),
        context="runtime_metadata",
    )
    if resources is not None:
        draft["compute_resources"] = resources.to_ir()
    runtime_meta = _normalize_mapping(base_problem.runtime_metadata)
    visualization_hint = _normalize_mapping(runtime_meta.get("visualization_hint"))
    draft_viz_hint: dict[str, object] = {}
    airbox_hint = visualization_hint.get("airbox")
    if airbox_hint is not None:
        draft_viz_hint["airbox"] = copy.deepcopy(airbox_hint)
    material_constitutive_hint = runtime_meta.get(
        "material_constitutive",
        visualization_hint.get("material_constitutive"),
    )
    if material_constitutive_hint is not None:
        from fullmag.runtime.scene_document import canonical_material_constitutive_hint

        canonical_mc = canonical_material_constitutive_hint(
            material_constitutive_hint,
            context="runtime_metadata.material_constitutive",
        )
        if canonical_mc:
            draft_viz_hint["material_constitutive"] = canonical_mc
    if draft_viz_hint:
        draft["visualization_hint"] = draft_viz_hint
    if authored_problem.selections:
        draft["selections"] = [selection.to_ir() for selection in authored_problem.selections]
    constraints = authored_problem._collect_magnetization_constraints()
    if constraints:
        draft["magnetization_constraints"] = [
            constraint.to_ir(selections=authored_problem.selections)
            for constraint in constraints
        ]
    return draft


def rewrite_loaded_problem_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
    write: bool = False,
    output_path: Path | None = None,
) -> dict[str, object]:
    """Render the canonical script and optionally persist it.

    ``write`` replaces the loaded source file in place and is only meant for
    scripts Fullmag itself manages.  ``output_path`` writes the canonical copy
    to a different file and never touches the loaded source, which is how a
    user-owned script is exported.  The two options are mutually exclusive.
    """
    if write and output_path is not None:
        raise ValueError("write and output_path are mutually exclusive")
    rendered = render_loaded_problem_as_script(loaded, overrides=overrides)
    script_path = loaded.source_path
    target_path = script_path if write else output_path

    if target_path is not None:
        target_path.parent.mkdir(parents=True, exist_ok=True)
        temp_path = target_path.with_name(f"{target_path.name}.fullmag.tmp")
        temp_path.write_text(rendered, encoding="utf-8")
        temp_path.replace(target_path)

    persisted = target_path is not None
    return {
        "script_path": str(target_path if target_path is not None else script_path),
        "source_kind": _builder_source_kind(loaded.entrypoint_kind),
        "entrypoint_kind": loaded.entrypoint_kind,
        "written": persisted,
        "bytes_written": len(rendered.encode("utf-8")) if persisted else 0,
        **({"rendered_source": rendered} if not persisted else {}),
    }


def render_loaded_problem_as_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
    source_preparation_assets=None,
) -> str:
    source_preparation_assets = source_preparation_assets if source_preparation_assets is not None else _source_preparation_capture_records(loaded)
    overrides = _normalize_mapping(overrides)
    actual_stages = loaded.stages
    stages = actual_stages or (
        ()
        if loaded.entrypoint_kind == "flat_workspace"
        else (
            LoadedStage(
                problem=loaded.problem,
                entrypoint_kind=loaded.entrypoint_kind,
                default_until_seconds=loaded.default_until_seconds,
            ),
        )
    )

    base_problem = _builder_base_problem(loaded)
    base_field = _problem_external_field(base_problem)
    rendered_field, explicit_field_override = _rendered_external_field(base_field, overrides)
    _validate_stage_compatibility(
        actual_stages, base_field=base_field, explicit_field_override=explicit_field_override,
    )
    surface = _script_api_surface(base_problem, overrides=overrides)
    if any(getattr(loaded.antenna_inventory, name) for name in _ANTENNA_SCENE_COLLECTIONS[1:]):
        surface = "study"
    mask_payloads = _mask_field_drive_payloads(base_problem, overrides)
    staged_mask_payloads = _staged_mask_payloads([stage.action for stage in stages])
    if mask_payloads or staged_mask_payloads:
        surface = "study"
    magnet_vars = _magnet_variable_names(base_problem, overrides=overrides)
    lines: list[str] = []
    source_root = loaded.source_path.parent

    lines.extend(_render_header(loaded.source_path, loaded.entrypoint_kind))
    lines.append("")
    lines.append("import fullmag as fm")
    lines.extend(_mask_library_imports([*mask_payloads, *staged_mask_payloads]))
    math_names = sorted(
        set(_mask_math_names([*mask_payloads, *staged_mask_payloads]))
        | _field_function_math_names(
            _material_field_function_payloads(base_problem, overrides.get("geometries"))
        )
    )
    if math_names:
        lines.append(f"from math import {', '.join(math_names)}")
    lines.append("")
    if surface == "study":
        lines.extend(_render_study_binding(base_problem))
        lines.append("")

    parameter_lines = _render_parameters(base_problem, surface=surface)
    if parameter_lines:
        lines.extend(parameter_lines)
        lines.append("")

    lines.extend(_render_runtime(base_problem, overrides=overrides, surface=surface))
    lines.append("")
    _validate_energy_terms(base_problem, overrides=overrides)
    lines.extend(
        _render_geometry_and_materials(
            base_problem,
            magnet_vars,
            source_root=source_root,
            overrides=overrides,
            surface=surface,
        )
    )
    rotated_dmi_lines = _render_rotated_interfacial_dmi(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if rotated_dmi_lines:
        lines.append("")
        lines.extend(rotated_dmi_lines)
    field_function_names: set[str] = set()
    region_owned_lines, region_vars = _render_region_owned_authoring(
        base_problem,
        magnet_vars,
        source_root=source_root,
        overrides=overrides,
        function_names=field_function_names,
    )
    if region_owned_lines:
        lines.append("")
        lines.extend(region_owned_lines)
    mechanics_lines = _render_mechanics_modules_and_drives(
        base_problem,
        magnet_vars,
        overrides=overrides,
        surface=surface,
    )
    if mechanics_lines:
        lines.append("")
        lines.extend(mechanics_lines)
    geom_viz_lines = _render_geometry_visualization_hints(
        base_problem, magnet_vars, base_problem.runtime_metadata
    )
    if geom_viz_lines:
        lines.extend(geom_viz_lines)

    stage_fields = _external_field_stage_overrides(
        stages, base_field, overrides.get("study_pipeline"), explicit_field_override,
    )
    initial_field = None if None in stage_fields.values() else rendered_field
    if initial_field is not None:
        lines.extend(["", "# External field", _render_external_field_call(initial_field, surface)])

    current_module_lines = _render_current_modules(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if current_module_lines:
        lines.append("")
        lines.extend(current_module_lines)

    antenna_port_lines = _render_antenna_port_modes(
        base_problem, surface=surface, overrides=overrides
    )
    if antenna_port_lines:
        lines.append("")
        lines.extend(antenna_port_lines)

    spin_transport_lines = _render_spin_transports(
        base_problem, surface=surface, overrides=overrides
    )
    if spin_transport_lines:
        lines.append("")
        lines.extend(spin_transport_lines)

    field_drive_lines = _render_field_drives(
        base_problem,
        surface=surface,
        overrides=overrides,
    )
    if field_drive_lines:
        lines.append("")
        lines.extend(field_drive_lines)

    mask_renderer = _MaskAntennaRenderer(
        reserved_names={
            "study", "fm", *magnet_vars.values(), *region_vars.values(), *field_function_names
        },
        source_root=source_root,
    )
    mask_lines = _render_mask_field_drives(mask_payloads, mask_renderer)
    if mask_lines:
        lines.append("")
        lines.extend(mask_lines)

    oersted_lines = _render_oersted_terms(
        base_problem, overrides=overrides, surface=surface
    )
    if oersted_lines:
        lines.append("")
        lines.extend(oersted_lines)

    spin_torque_lines = _render_spin_torques(
        base_problem, surface=surface, overrides=overrides
    )
    if spin_torque_lines:
        lines.append("")
        lines.extend(spin_torque_lines)

    exchange_lines = _render_exchange(base_problem, overrides=overrides, surface=surface)
    if exchange_lines:
        lines.append("")
        lines.extend(exchange_lines)

    coupling_lines = _render_couplings(
        base_problem,
        magnet_vars,
        region_vars=region_vars,
        overrides=overrides,
        surface=surface,
    )
    if coupling_lines:
        lines.append("")
        lines.extend(coupling_lines)

    monitor_lines = _render_planar_monitors(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if monitor_lines:
        lines.append("")
        lines.extend(monitor_lines)

    demag_lines = _render_demag(base_problem, overrides=overrides, surface=surface)
    if demag_lines:
        lines.append("")
        lines.extend(demag_lines)

    thermal_lines = _render_thermal_noise(base_problem, surface=surface, overrides=overrides)
    if thermal_lines:
        lines.append("")
        lines.extend(thermal_lines)

    mesh_lines = _render_mesh_workflow(
        base_problem,
        magnet_vars,
        source_root=source_root,
        overrides=overrides,
        surface=surface,
    )
    if mesh_lines:
        lines.append("")
        lines.extend(mesh_lines)

    lines.append("")
    lines.extend(_render_solver(base_problem, overrides=overrides, surface=surface))

    output_lines = _render_outputs(base_problem, magnet_vars, surface=surface)
    if output_lines:
        lines.append("")
        lines.extend(output_lines)

    table_autosave_lines = _render_table_autosave(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if table_autosave_lines:
        lines.append("")
        lines.extend(table_autosave_lines)

    excitation_lines = _render_excitation_analysis(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if excitation_lines:
        lines.append("")
        lines.extend(excitation_lines)

    magnet_names = {m.object_id or m.name: m.name for m in base_problem.magnets}
    if isinstance(overrides.get("geometries"), list):
        magnet_names = {
            obj.get("object_id") or obj["name"]: obj["name"]
            for obj in overrides["geometries"]
            if isinstance(obj, dict) and obj.get("name") and (obj.get("role") or "magnet") == "magnet"
        }
    stage_lines = _render_stages(
        stages,
        overrides=overrides,
        surface=surface,
        magnet_vars=magnet_vars,
        initial_outputs=_study_outputs(base_problem.study),
        initial_table=_study_table_autosave(base_problem.study),
        base_damping=_object_damping(base_problem),
        stage_fields=stage_fields,
        base_field=rendered_field,
        initial_field=initial_field,
        magnet_names=magnet_names,
        region_vars=region_vars,
        source_root=source_root,
        mask_renderer=mask_renderer,
        source_preparation_assets=source_preparation_assets,
    )
    if stage_lines:
        lines.append("")
        lines.extend(stage_lines)

    authored_problem = loaded.workspace_problem or loaded.problem
    declaration_lines = _render_antenna_inventory_declarations(
        {
            collection: [(item.to_ir(source_root=source_root) if collection == "antenna_field_solve_stages" else item.to_ir()) for item in getattr(authored_problem, collection)]
            for collection in _ANTENNA_SCENE_COLLECTIONS[1:]
        },
        [stage.action for stage in stages if isinstance(stage.action, dict)],
        source_preparation_assets=source_preparation_assets,
    )
    if declaration_lines:
        lines.append("")
        lines.extend(declaration_lines)

    authored_pipeline = overrides.get("study_pipeline", base_problem.runtime_metadata.get("study_pipeline"))
    if authored_pipeline is not None:
        lines.append(f"fm.runtime_metadata('study_pipeline', {_py_literal(authored_pipeline)})")

    lines.extend(_render_execution_intent(authored_problem.runtime_metadata, overrides=overrides, surface=surface))
    material_metadata = overrides.get("material_assets", base_problem.runtime_metadata.get("material_assets"))
    if material_metadata is not None:
        from fullmag.runtime.material_assets import canonical_material_assets

        lines.append(
            f"fm.runtime_metadata('material_assets', {_py_literal(canonical_material_assets(material_metadata))})"
        )

    base_runtime_meta = _normalize_mapping(base_problem.runtime_metadata)
    base_viz_hint = _normalize_mapping(base_runtime_meta.get("visualization_hint"))
    scene_viz_override = overrides.get("visualization_hint")
    if scene_viz_override is not None:
        if not isinstance(scene_viz_override, Mapping):
            raise ValueError("SceneDocument.study.visualization_hint must be an object")
        material_constitutive_meta = scene_viz_override.get("material_constitutive")
    else:
        material_constitutive_meta = base_runtime_meta.get(
            "material_constitutive",
            base_viz_hint.get("material_constitutive"),
        )
    if material_constitutive_meta is not None:
        from fullmag.runtime.scene_document import canonical_material_constitutive_hint

        canonical_mc = canonical_material_constitutive_hint(
            material_constitutive_meta,
            context="SceneDocument.study.visualization_hint.material_constitutive",
        )
        if canonical_mc:
            lines.append(
                f"fm.runtime_metadata('material_constitutive', {_py_literal(canonical_mc)})"
            )

    hidden_object_ids = overrides.get(
        "hidden_scene_object_ids", authored_problem.runtime_metadata.get("hidden_scene_object_ids")
    )
    if hidden_object_ids:
        lines.append(f"fm.runtime_metadata('hidden_scene_object_ids', {_py_literal(hidden_object_ids)})")

    normalized = "\n".join(lines).rstrip() + "\n"
    return normalized


def render_loaded_problem_as_flat_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
) -> str:
    return render_loaded_problem_as_script(loaded, overrides=overrides)


def render_scene_document_as_script(
    scene_document: Mapping[str, object],
    *,
    include_authored_stages: bool = True,
    include_legacy_relax_stages: bool = True,
    _source_root: str | Path | None = None,
    source_preparation_assets=None,
) -> str:
    """Render a canonical Python script directly from a SceneDocument.

    The scene is first validated through the existing SceneDocument → builder
    adapter.  A small, deterministic capture script supplies the typed
    ``Problem`` required by the established renderer; all authored values are
    then applied through the same builder overrides used by script-backed UI
    export.  No user script or placeholder magnet is required.
    """
    from fullmag.runtime.scene_document import (
        build_builder_from_scene_document,
        builder_overrides_from_scene_document,
    )

    scene = dict(scene_document)
    if include_authored_stages:
        study = scene.get("study")
        if isinstance(study, Mapping) and study.get("study_pipeline") is None:
            pipeline = _flat_pipeline_for_stage_magnetization(study)
            if pipeline is not None:
                scene["study"] = {**study, "study_pipeline": pipeline}
    builder = build_builder_from_scene_document(scene)
    if include_authored_stages and _scene_pipeline_contains_macro(
        builder.get("study_pipeline")
    ):
        raise ValueError(
            "scene_document_macro_requires_shared_study_pipeline_materializer: "
            "render the SceneDocument through the shared execution pipeline"
        )
    bootstrap = _render_scene_document_bootstrap(
        builder,
        include_authored_stages=include_authored_stages,
        include_legacy_relax_stages=include_legacy_relax_stages,
        source_preparation_assets=source_preparation_assets,
    )
    scene_for_render = copy.deepcopy(scene)
    if include_authored_stages:
        study_for_render = scene_for_render.get("study")
        if isinstance(study_for_render, dict):
            # Use the same ordered pipeline materialization as bootstrap;
            # its flat stage mirror may predate edits to nested stage payloads.
            study_for_render["stages"] = _enabled_scene_stages(
                _scene_antenna_stage_sequence(builder)
            )
    _inherit_scene_stage_timestep(scene_for_render, builder)
    with tempfile.TemporaryDirectory(prefix="fullmag-scene-export-") as temporary:
        script_path = Path(temporary) / "scene_document.py"
        script_path.write_text(bootstrap, encoding="utf-8")
        if source_preparation_assets:
            roots = {_source_preparation_from_capture({"asset_id": key, "content_sha256": record["sha256"]}, source_preparation_assets)[1]
                     for key, record in source_preparation_assets.items()}
            if len(roots) != 1:
                raise ValueError("source preparation export requires one observed source closure")
            script_path = next(iter(roots)) / "scene_document.py"
            loaded = load_problem_from_script(script_path, lightweight_assets=True, source_bytes=bootstrap.encode("utf-8"))
        else:
            loaded = load_problem_from_script(script_path, lightweight_assets=True)
        for collection in _ANTENNA_SCENE_COLLECTIONS:
            if collection in builder:
                actual = [(item.to_ir(source_root=script_path.parent) if collection == "antenna_field_solve_stages" else item.to_ir()) for item in getattr(
                    loaded.workspace_problem or loaded.problem, collection
                )]
                if actual != builder[collection]:
                    raise ValueError(f"{collection} did not round-trip through the public antenna DSL")
        overrides = builder_overrides_from_scene_document(scene_for_render)
        persisted_mesh = overrides.get("fem_domain_mesh")
        if _source_root is not None and isinstance(persisted_mesh, Mapping):
            stable_root = Path(_source_root).resolve()
            resolved_mesh = (stable_root / str(persisted_mesh["source"])).resolve()
            try:
                resolved_mesh.relative_to(stable_root)
            except ValueError as exc:
                raise ValueError(
                    "SceneDocument.study.fem_domain_mesh.source must resolve beneath source_root"
                ) from exc
            overrides["fem_domain_mesh"] = {
                **dict(persisted_mesh),
                "source": resolved_mesh.as_posix(),
            }
        _omit_scene_mesh_editor_defaults(overrides)
        return render_loaded_problem_as_script(
            loaded,
            overrides=overrides,
            source_preparation_assets=source_preparation_assets,
        )


def _flat_pipeline_for_stage_magnetization(study: Mapping[str, object]) -> dict[str, object] | None:
    stages = study.get("stages")
    if not isinstance(stages, list) or not any(
        isinstance(stage, Mapping) and any(
            key in stage for key in ("magnetization_assignments", "stage_magnetization_assignments")
        )
        for stage in stages
    ):
        return None
    nodes = []
    for index, stage in enumerate(stages):
        if not isinstance(stage, Mapping) or stage.get("kind") not in {"run", "relax"}:
            raise ValueError("stage magnetization assignments require an ordered physical Study")
        payload = dict(stage)
        identifier = payload.get("stage_id")
        if not isinstance(identifier, str) or not identifier.strip():
            identifier = f"scene-stage-{index}"
        payload["stage_id"] = identifier
        nodes.append({
            "id": identifier,
            "label": payload.pop("label", None) or stage["kind"],
            "source": payload.pop("source", None) or "script_imported",
            "notes": payload.pop("notes", None),
            "enabled": payload.pop("enabled", True),
            "node_kind": "primitive",
            "stage_kind": stage["kind"],
            "payload": payload,
        })
    return {"version": "study_pipeline.v2", "nodes": nodes}


def _scene_pipeline_contains_macro(pipeline: object) -> bool:
    if not isinstance(pipeline, Mapping):
        return False
    nodes = pipeline.get("nodes")
    if not isinstance(nodes, list):
        return False
    for node in nodes:
        if not isinstance(node, Mapping):
            continue
        # Disabled nodes remain authoring provenance, not executable macros.
        # Match the shared materializer's group and leaf activation boundary.
        if node.get("enabled", True) is False:
            continue
        if node.get("node_kind") == "macro":
            return True
        if node.get("node_kind") == "group" and _scene_pipeline_contains_macro(
            {"nodes": node.get("children")}
        ):
            return True
    return False


def _has_scene_stage_content(value: object) -> bool:
    if value is None:
        return False
    if isinstance(value, bool):
        # The builder stage serializes every flag, so a stage of another kind
        # carries `false` for flags it never authored (e.g. eigen_include_demag
        # on a run stage). Only an enabled flag is content to render.
        return value
    if isinstance(value, str):
        return bool(value.strip())
    if isinstance(value, Mapping):
        return any(_has_scene_stage_content(item) for item in value.values())
    if isinstance(value, (list, tuple)):
        return any(_has_scene_stage_content(item) for item in value)
    return True


def _reject_unrendered_scene_stage_fields(
    stage: Mapping[str, object],
    *,
    kind: str,
    rendered_fields: set[str],
) -> None:
    validate_execution_intent_fields(stage, context=f"SceneDocument {kind} stage")
    common_fields = {"kind", "entrypoint_kind", "stage_id", *EXECUTION_INTENT_KEYS}
    unsupported = sorted(
        key
        for key, value in stage.items()
        if key not in common_fields | rendered_fields
        and _has_scene_stage_content(value)
        # The typed stage state serializes unset eigenmode/frequency flags as
        # ``false`` on every stage kind, and active stages as ``enabled: true``;
        # neither changes the rendered stage semantics.
        and not (value is False and key.startswith(("eigen_", "frequency_")))
        and not (key == "enabled" and value is True)
    )
    if unsupported:
        names = ", ".join(unsupported)
        raise ValueError(
            f"scene_document_{kind}_stage_unrendered_fields: {names}"
        )


def _reject_unrendered_scene_nested_fields(
    value: object,
    *,
    context: str,
    rendered_fields: set[str],
) -> None:
    if not isinstance(value, Mapping):
        return
    unsupported = sorted(
        key
        for key, item in value.items()
        if key not in rendered_fields and _has_scene_stage_content(item)
    )
    if unsupported:
        names = ", ".join(unsupported)
        raise ValueError(f"scene_document_{context}_unrendered_fields: {names}")


def _scene_solver_keyword_args(source: Mapping[str, object]) -> list[str]:
    _validate_adaptive_snapshot(source.get("adaptive_timestep"))
    args: list[str] = []
    integrator = source.get("integrator")
    if isinstance(integrator, str) and integrator.strip():
        args.append(f"integrator={_python_literal(integrator)}")
    for source_key, target_key in (
        ("fixed_timestep", "fix_dt"),
        ("dt_initial", "dt_initial"),
        ("dt_min", "dt_min"),
        ("dt_max", "dt_max"),
        ("max_err", "max_err"),
        ("max_error", "max_error"),
        ("demag_interval_s", "demag_interval_s"),
        ("gamma", "gamma"),
        ("g", "g"),
    ):
        value = _finite_number(source.get(source_key))
        if value is not None:
            args.append(f"{target_key}={_python_literal(value)}")
    adaptive = source.get("adaptive_timestep")
    if isinstance(adaptive, Mapping) and adaptive:
        mode = adaptive.get("tolerance_mode")
        if mode == "max_error":
            max_err = _finite_number(adaptive.get("atol"))
            if max_err is None:
                raise ValueError("SceneDocument adaptive_timestep max_error requires atol")
            args.append(f"max_err={_python_literal(max_err)}")
            for key in ("dt_initial", "dt_min", "dt_max"):
                number = _finite_number(adaptive.get(key))
                if number is not None:
                    args.append(f"{key}={_python_literal(number)}")
        elif mode in {None, "advanced"}:
            fields = (
                "atol",
                "rtol",
                "dt_initial",
                "dt_min",
                "dt_max",
                "safety",
                "growth_limit",
                "shrink_limit",
                "max_spin_rotation",
                "norm_tolerance",
            )
            adaptive_args = [
                f"{key}={_python_literal(adaptive[key])}"
                for key in fields
                if key in adaptive
            ]
            if not adaptive_args:
                raise ValueError("SceneDocument adaptive_timestep is empty")
            args.append(
                "adaptive_timestep=fm.AdaptiveTimestep("
                + ", ".join(adaptive_args)
                + ")"
            )
        else:
            raise ValueError(
                f"SceneDocument adaptive_timestep mode {mode!r} is unsupported"
            )
    return args


def _render_scene_solver_call(source: Mapping[str, object]) -> str | None:
    args = _scene_solver_keyword_args(source)
    return f"study.solver({', '.join(args)})" if args else None


def _scene_stage_autosave(value: object) -> StageAutosave | None:
    if value is None:
        return None
    if not isinstance(value, Mapping):
        raise ValueError("SceneDocument stage autosave must be an object")
    _reject_unrendered_scene_nested_fields(
        value,
        context="stage_autosave",
        rendered_fields={"kind", "target", "layout", "format", "table", "fields"},
    )
    table = _table_autosave_from_override(value.get("table"))
    raw_fields = value.get("fields", [])
    if not isinstance(raw_fields, list):
        raise ValueError("SceneDocument stage autosave fields must be a list")
    fields: list[FieldAutosave] = []
    for index, raw_field in enumerate(raw_fields):
        if not isinstance(raw_field, Mapping):
            raise ValueError(
                f"SceneDocument stage autosave fields[{index}] must be an object"
            )
        _reject_unrendered_scene_nested_fields(
            raw_field,
            context="stage_autosave_field",
            rendered_fields={
                "kind",
                "quantity",
                "every_steps",
                "every_seconds",
                "sample_period_s",
                "sample_period_policy",
                "resolved_sample_period_s",
            },
        )
        quantity = _text_value(raw_field.get("quantity"))
        if quantity == "magnetization":
            quantity = "m"
        every_steps = _positive_int(raw_field.get("every_steps"))
        every = _requested_sampling_period_from_ir(
            dict(raw_field), "every_seconds"
        )
        if not quantity or (every_steps is None) == (every is None):
            raise ValueError(
                f"SceneDocument stage autosave fields[{index}] has invalid quantity or cadence"
            )
        fields.append(FieldAutosave(quantity, every=every, every_steps=every_steps))
    if table is None and not fields:
        raise ValueError("SceneDocument stage autosave requires table or field policies")
    policy = StageAutosave(
        target=str(value.get("target") or "main"),
        layout=str(value.get("layout") or "continuous"),
        format=str(value.get("format") or "zarr"),
        table=table,
        fields=fields,
    )
    return policy


def _render_scene_stage_autosave_suffix(value: object) -> str:
    policy = _scene_stage_autosave(value)
    return _render_stage_autosave(policy) if policy is not None else ""


def _render_scene_relax_table_autosave_suffix(
    value: object,
    *,
    kind: str,
    index: int,
) -> str:
    if value is None:
        return ""
    if not isinstance(value, Mapping):
        raise ValueError(
            f"SceneDocument stages[{index}] {kind} table_autosave must be an object"
        )
    rendered_fields = {"kind", "table_id", "every_steps", "quantities", "expressions"}
    unsupported = sorted(set(value) - rendered_fields)
    if unsupported:
        names = ", ".join(str(name) for name in unsupported)
        raise ValueError(
            f"scene_document_{kind}_table_autosave_unrendered_fields: {names}"
        )
    if "kind" in value and value["kind"] != "table_autosave":
        raise ValueError(
            f"SceneDocument stages[{index}] {kind} table_autosave kind is unsupported"
        )
    expressions = value.get("expressions")
    if expressions not in (None, []):
        raise ValueError(
            f"SceneDocument stages[{index}] {kind} table_autosave expressions "
            "are not represented by the public relax-stage DSL"
        )
    every_steps = _positive_int(value.get("every_steps"))
    if every_steps is None:
        raise ValueError(
            f"SceneDocument stages[{index}] {kind} table_autosave requires positive every_steps"
        )
    parts = [f"every_steps={every_steps}"]
    quantities = value.get("quantities")
    if quantities is not None:
        if (not isinstance(quantities, list) or not quantities
                or any(not isinstance(quantity, str) for quantity in quantities)):
            raise ValueError(
                f"SceneDocument stages[{index}] {kind} table_autosave quantities are invalid"
            )
        parts.append(f"quantities={_python_literal(quantities)}")
    table_id = value.get("table_id", "default")
    if not isinstance(table_id, str) or not table_id.strip():
        raise ValueError(
            f"SceneDocument stages[{index}] {kind} table_autosave table_id is invalid"
        )
    if table_id != "default":
        parts.append(f"table_id={_python_literal(table_id)}")
    return f".tableautosave({', '.join(parts)})"


def _omit_scene_mesh_editor_defaults(overrides: dict[str, object]) -> None:
    """Keep typed SceneDocument defaults from becoming explicit DSL settings.

    A normal script-builder export must retain an authored ``True`` or default
    algorithm value. This filter applies only to the SceneDocument bootstrap,
    where those values come from editor state and were never authored by the
    source DSL.
    """
    defaults: dict[str, object] = {
        "algorithm_2d": 6,
        "algorithm_3d": 1,
        "compute_quality": True,
        "per_element_quality": True,
        # Editor-state values that equal the DSL constructor defaults of
        # ``MeshDefaults`` (world.py). Writing them out would count as
        # explicit FEM mesh controls and make an FDM ``cell_size`` unloadable.
        "size_factor": 1.0,
        "size_from_curvature": 0,
        "narrow_regions": 0,
        "smoothing_steps": 1,
        "optimize_iterations": 1,
    }

    preserve_pinned_object_algorithm = isinstance(
        overrides.get("fem_domain_mesh"), Mapping
    )

    def omit(config: object, *, preserve_algorithm_3d: bool = False) -> None:
        if not isinstance(config, dict):
            return
        for key, default in defaults.items():
            if preserve_algorithm_3d and key == "algorithm_3d":
                continue
            value = config.get(key)
            if isinstance(value, bool) != isinstance(default, bool):
                continue
            if isinstance(value, (bool, int, float)) and value == default:
                config[key] = None

    omit(overrides.get("mesh"))
    geometries = overrides.get("geometries")
    if isinstance(geometries, list):
        for geometry in geometries:
            if isinstance(geometry, dict):
                omit(
                    geometry.get("mesh"),
                    preserve_algorithm_3d=preserve_pinned_object_algorithm,
                )


def _inherit_scene_stage_timestep(
    scene: dict[str, object], builder: Mapping[str, object]
) -> None:
    """Keep a valid global fixed step when 0.3 stages omit a duplicate field."""
    solver = builder.get("solver")
    if not isinstance(solver, Mapping):
        return
    fixed_timestep = solver.get("fixed_timestep")
    if _finite_number(fixed_timestep) is None:
        return
    study = scene.get("study")
    if not isinstance(study, dict) or not isinstance(study.get("stages"), list):
        return
    for stage in study["stages"]:
        if (isinstance(stage, dict) and str(stage.get("kind") or "relax") == "relax"
                and _scene_relax_uses_llg(stage)):
            stage.setdefault("fixed_timestep", fixed_timestep)


def _render_scene_document_bootstrap(
    builder: Mapping[str, object],
    *,
    include_authored_stages: bool = False,
    include_legacy_relax_stages: bool = True,
    source_preparation_assets=None,
) -> str:
    """Build a minimal capture script that realizes the scene's typed objects."""
    profile, layers = _execution_profile_values(builder, context="builder")
    resources = _compute_resources_values(builder, context="builder")
    backend = str(builder.get("backend") or builder.get("requested_backend") or "auto")
    mode = str(builder.get("requested_mode") or "strict")
    device = str(builder.get("requested_device") or "auto")
    precision = str(
        builder.get("requested_precision")
        or builder.get("execution_precision")
        or "double"
    )
    staged_mask_payloads = (
        _staged_mask_payloads(builder.get("stages") or []) if include_authored_stages else []
    )
    # Whole-study antennas exist before the stages, which may update or remove them.
    whole_study_mask_payloads = [
        dict(payload)
        for payload in (builder.get("mask_field_drives") or [])
        if include_authored_stages and isinstance(payload, Mapping)
    ]
    math_names = sorted(
        set(_mask_math_names([*whole_study_mask_payloads, *staged_mask_payloads]))
        | _field_function_math_names(
            _material_field_function_payloads(None, builder.get("geometries"))
        )
    )
    lines = [
        "import fullmag as fm",
        *_mask_library_imports([*whole_study_mask_payloads, *staged_mask_payloads]),
        *([f"from math import {', '.join(math_names)}"] if math_names else []),
        "",
        f"study = fm.study({_python_literal(str(builder.get('study_name') or 'scene_document'))})",
    ]
    if profile is not None:
        lines.append(_render_execution_profile_call(profile, layers))
    else:
        lines.extend(
            [
                f"study.engine({_python_literal(backend)})",
                f"study.mode({_python_literal(mode)})",
            ]
        )
        if device != "auto" or precision != "double":
            lines.append(
                f"study.device({_python_literal(device)}, precision={_python_literal(precision)})"
            )
        cpu_threads = _positive_int(builder.get("cpu_threads"))
        if cpu_threads is not None:
            lines.append(f"study.threads({cpu_threads})")
    parallel_policy = builder.get("parallel_execution")
    if isinstance(parallel_policy, Mapping):
        lines.append(f"study.parallel_execution({_python_keyword_args(dict(parallel_policy))})")
    if resources is not None:
        lines.append(_render_compute_resources_call(resources))
    demag_policy = _fem_demag_solver_policy_from_value(
        builder.get("fem_demag_solver_policy"),
        context="builder.fem_demag_solver_policy",
    )
    if demag_policy is not None:
        lines.append(_render_fem_demag_solver_call(demag_policy, surface="study"))
    lines.extend(_render_execution_intent({}, overrides=builder, surface="study"))
    bb_policy = _validate_fem_bb_preconditioner(builder.get("fem_bb_preconditioner"))
    if bb_policy is not None:
        lines.append(f"study.fem_bb_preconditioner({bb_policy!r})")
    lines.extend(_render_output_storage(builder.get("output_storage"), surface="study"))
    if "shared_domain_mesh_source" in builder:
        from fullmag.runtime.domain_mesh_source import normalize_shared_domain_mesh_source
        source = normalize_shared_domain_mesh_source(builder["shared_domain_mesh_source"])
        if source["kind"] == "explicit":
            config = {"domain_mesh_source": source["source"], "domain_region_markers": source["region_markers"],
                      "domain_marker_owners": source["marker_owners"]}
            if "object_region_markers" in source:
                config["domain_object_region_markers"] = source["object_region_markers"]
            lines.append(_render_domain_mesh_call("study", config, source_root=Path.cwd()))


    solver = builder.get("solver")
    if isinstance(solver, Mapping):
        solver_call = _render_scene_solver_call(solver)
        if solver_call is not None:
            lines.append(solver_call)

    objects = builder.get("geometries")
    if not isinstance(objects, list) or not objects:
        raise ValueError("SceneDocument export requires at least one geometry object.")
    object_names_by_id: dict[str, str] = {}
    for raw_object in objects:
        if not isinstance(raw_object, Mapping):
            continue
        object_id = raw_object.get("object_id") or raw_object.get("id")
        name = raw_object.get("name") or object_id
        if name is not None:
            for alias in (
                object_id,
                raw_object.get("id"),
                raw_object.get("region_name"),
            ):
                if alias is not None:
                    object_names_by_id[str(alias)] = str(name)

    fdm = builder.get("fdm")
    if isinstance(fdm, Mapping):
        fdm_line = _render_fdm_bootstrap(fdm, object_names_by_id=object_names_by_id)
        if fdm_line:
            lines.append(fdm_line)
    fdm_per_magnet = (
        fdm.get("per_magnet") or fdm.get("per_object_grid")
        if isinstance(fdm, Mapping)
        else None
    )

    handles: list[str] = []
    snapshot_handles: dict[str, str] = {}
    snapshot_handles_by_id: dict[str, str] = {}
    mechanics_handles_by_id: dict[str, str] = {}
    for index, raw_object in enumerate(objects):
        if not isinstance(raw_object, Mapping):
            raise ValueError(f"SceneDocument geometry {index} must be an object.")
        role = str(raw_object.get("role") or "magnet").lower()
        key = raw_object.get("geometry_name")
        key_arg = f", geometry_name={_python_literal(key)}" if key is not None else ""
        if role != "magnet":
            name = str(raw_object.get("name") or raw_object.get("id") or f"object_{index}")
            object_id = str(raw_object.get("object_id") or raw_object.get("id") or name)
            auxiliary = f"auxiliary_{index}"
            shape = _render_shape_expression(raw_object)
            if role == "antenna":
                lines.append(
                    f"{auxiliary} = study.antenna_object({shape}, "
                    f"name={_python_literal(name)}, object_id={_python_literal(object_id)}{key_arg})"
                )
            elif role == "solid":
                lines.append(
                    f"{auxiliary} = study.solid({shape}, "
                    f"name={_python_literal(name)}, object_id={_python_literal(object_id)}{key_arg})"
                )
                mechanics_handles_by_id[object_id] = auxiliary
            else:
                lines.append(
                    f"{auxiliary} = study.geometry_object({shape}, "
                    f"name={_python_literal(name)}, type={_python_literal(role)}, "
                    f"object_id={_python_literal(object_id)}{key_arg})"
                )
            mesh = raw_object.get("mesh")
            if isinstance(mesh, Mapping):
                lines.extend(_render_object_id_mesh_workflow(object_id, dict(mesh), source_root=Path.cwd()))
            continue
        name = str(raw_object.get("name") or raw_object.get("id") or f"object_{index}")
        object_id = str(raw_object.get("object_id") or raw_object.get("id") or name)
        handle = f"object_{index}"
        shape = _render_shape_expression(raw_object)
        lines.append(
            f"{handle} = study.geometry({shape}, name={_python_literal(name)}, "
            f"object_id={_python_literal(object_id)}{key_arg})"
        )
        handles.append(handle)
        snapshot_handles[name] = handle
        snapshot_handles_by_id[object_id] = handle
        mechanics_handles_by_id[object_id] = handle
        material = raw_object.get("material")
        physics_stack = raw_object.get("physics_stack")
        explicit_dmi_kinds = (
            {
                str(entry.get("kind"))
                for entry in physics_stack
                if isinstance(entry, Mapping)
                and entry.get("enabled", True) is not False
                and str(entry.get("kind")) in {"interfacial_dmi", "bulk_dmi"}
            }
            if isinstance(physics_stack, list)
            else set()
        )
        inactive_dmi_kinds = {
            str(entry.get("kind")) for entry in (physics_stack or [])
            if isinstance(entry, Mapping) and entry.get("enabled") is False
        }
        if isinstance(material, Mapping):
            for key in ("Ms", "Aex", "alpha", "Dind", "Dbulk", "Ku1", "Ku2", "Kc1", "Kc2", "Kc3"):
                if (key == "Dind" and "interfacial_dmi" in inactive_dmi_kinds
                        or key == "Dbulk" and "bulk_dmi" in inactive_dmi_kinds):
                    continue
                value = _finite_number(material.get(key))
                if value is not None:
                    if (
                        key == "Dind"
                        and value == 0.0
                        and "interfacial_dmi" not in explicit_dmi_kinds
                    ):
                        continue
                    if (
                        key == "Dbulk"
                        and value == 0.0
                        and "bulk_dmi" not in explicit_dmi_kinds
                    ):
                        continue
                    lines.append(f"{handle}.{key} = {_python_literal(value)}")
            anis_u = material.get("anisU") or material.get("anis_u")
            if isinstance(anis_u, (list, tuple)) and len(anis_u) == 3:
                lines.append(f"{handle}.anisU = {_python_literal(tuple(anis_u))}")
            anis_c1 = material.get("anisC1") or material.get("anis_c1")
            if isinstance(anis_c1, (list, tuple)) and len(anis_c1) == 3:
                lines.append(f"{handle}.anisC1 = {_python_literal(tuple(anis_c1))}")
            anis_c2 = material.get("anisC2") or material.get("anis_c2")
            if isinstance(anis_c2, (list, tuple)) and len(anis_c2) == 3:
                lines.append(f"{handle}.anisC2 = {_python_literal(tuple(anis_c2))}")
        # Match the final renderer before stage capture validates the Problem.
        # Explicit object anisotropy is already authored physics, not a fallback.
        normalized_stack = _ensure_geometry_physics_stack(
            physics_stack,
            material_dind=material.get("Dind") if isinstance(material, Mapping) else None,
            material_dbulk=material.get("Dbulk") if isinstance(material, Mapping) else None,
        )
        dmi_normal = _physics_stack_dmi_interface_normal(normalized_stack)
        if (
            _physics_stack_dmi_value(normalized_stack) is not None
            and dmi_normal is not None
            and not _is_default_z_normal(dmi_normal)
        ):
            lines.append(
                f"{handle}.dmi_interface_normal = {_python_literal(tuple(dmi_normal))}"
            )
        uniaxial = _physics_stack_uniaxial_params(normalized_stack)
        if uniaxial is not None:
            lines.append(f"{handle}.Ku1 = {_python_literal(uniaxial['ku1'])}")
            if uniaxial["ku2"] != 0.0:
                lines.append(f"{handle}.Ku2 = {_python_literal(uniaxial['ku2'])}")
            lines.append(f"{handle}.anisU = {_python_literal(tuple(uniaxial['axis']))}")
        cubic = _physics_stack_cubic_params(normalized_stack)
        if cubic is not None:
            lines.append(f"{handle}.Kc1 = {_python_literal(cubic['kc1'])}")
            lines.append(f"{handle}.Kc2 = {_python_literal(cubic['kc2'])}")
            lines.append(f"{handle}.Kc3 = {_python_literal(cubic['kc3'])}")
            lines.append(f"{handle}.anisC1 = {_python_literal(tuple(cubic['axis1']))}")
            lines.append(f"{handle}.anisC2 = {_python_literal(tuple(cubic['axis2']))}")
        magnetization = raw_object.get("magnetization")
        if isinstance(magnetization, Mapping):
            texture_expression = _render_texture_expression(magnetization)
            if texture_expression is not None:
                lines.append(f"{handle}.m = {texture_expression}")
        absorbing_boundary = raw_object.get("absorbing_boundary")
        if absorbing_boundary is not None:
            lines.extend(_render_absorbing_boundary(handle, absorbing_boundary))
        mesh = raw_object.get("mesh")
        if isinstance(mesh, Mapping):
            mesh_kwargs = _render_scene_mesh_kwargs(mesh)
            if mesh_kwargs:
                lines.append(f"{handle}.mesh({_python_keyword_args(mesh_kwargs)})")
        elif isinstance(fdm_per_magnet, Mapping):
            raw_grid = fdm_per_magnet.get(name) or fdm_per_magnet.get(object_id)
            if isinstance(raw_grid, Mapping) and _is_vector3(raw_grid.get("cell")):
                lines.append(
                    f"{handle}.mesh(cell_size={_python_literal(tuple(raw_grid['cell']))})"
                )

    # Non-magnetic objects remain valid for explicit field-only stages.
    # Run/Relax validation continues to require magnetic objects on import.

    if builder.get("exchange_enabled") is False:
        lines.append("study.disable_exchange()")
    demag_enabled = builder.get("demag_enabled")
    realization = builder.get("demag_realization")
    explicit_demag_realization = (
        isinstance(realization, str) and bool(realization.strip())
    )
    if explicit_demag_realization:
        lines.append(f"study.demag(realization={_python_literal(realization)})")
    if demag_enabled is False:
        lines.append("study.disable_demag()")

    thermal_noise = canonical_thermal_noise(builder.get("thermal_noise"))
    if thermal_noise is not None:
        args = [f"temperature={_py_float_roundtrip(thermal_noise['temperature'])}"]
        if "seed" in thermal_noise:
            args.append(f"seed={int(thermal_noise['seed'])}")
        lines.append(f"study.thermal_noise({', '.join(args)})")

    raw_stages = builder.get("stages") or []
    authored_stages = []
    if include_authored_stages:
        if not isinstance(raw_stages, list):
            raise ValueError("SceneDocument stages must be a list")
        authored_stages = _scene_antenna_stage_sequence(builder)
    enabled_stages = cast(list[dict[str, object]], _enabled_scene_stages(authored_stages))
    external_field = builder.get("external_field")
    base_field = None
    if isinstance(external_field, (list, tuple)) and len(external_field) == 3:
        values = [_finite_number(value) for value in external_field]
        if all(value is not None for value in values):
            base_field = cast(list[float], values)
    defer_base_field = any(
        "external_field" in stage and stage["external_field"] is None
        for stage in enabled_stages
    )
    active_field = None if defer_base_field else base_field
    if active_field is not None:
        lines.append("fm.b_ext(" + ", ".join(_python_literal(value) for value in active_field) + ")")

    universe = builder.get("universe")
    if isinstance(universe, Mapping):
        universe_kwargs = _render_universe_kwargs(universe)
        if universe_kwargs:
            lines.append(f"study.universe({_python_keyword_args(universe_kwargs)})")
    mesh = builder.get("mesh")
    if isinstance(mesh, Mapping) and backend.lower() == "fem":
        object_mesh_kwargs = _render_scene_mesh_kwargs(mesh)
        if object_mesh_kwargs:
            lines.append(
                "study.objects.mesh.defaults("
                f"{_python_keyword_args(object_mesh_kwargs)})"
            )
    universe_mesh = universe if isinstance(universe, Mapping) else None
    if universe_mesh is not None:
        universe_mesh_kwargs = _render_universe_mesh_kwargs(universe_mesh, backend=backend)
        if universe_mesh_kwargs:
            lines.append(f"study.universe.mesh({_python_keyword_args(universe_mesh_kwargs)})")

    for module in builder.get("current_modules") or []:
        lines.append(_render_current_module_override(module, surface="study"))
    for mode in builder.get("antenna_port_modes") or []:
        lines.append(_render_antenna_port_mode_payload_line(mode))
    lines.extend(
        _render_mechanics_payload_lines(
            elasticity_modules=builder.get("elasticity_modules") or (),
            magnetoelastic_modules=builder.get("magnetoelastic_modules") or (),
            acoustic_drives=builder.get("acoustic_drives") or (),
            mechanical_bcs=builder.get("mechanical_bcs") or (),
            vars_by_object_id=mechanics_handles_by_id,
            magnet_vars_by_object_id=snapshot_handles_by_id,
        )
    )

    active_execution_intent = validate_execution_intent_fields(builder, context="builder")
    # Region references are also used by object-scoped damping, even before a stage is added.
    field_function_names: set[str] = set()
    region_lines, region_vars = _render_region_owned_authoring_from_override(
        objects,
        magnet_vars=snapshot_handles,
        source_root=Path.cwd(),
        function_names=field_function_names,
    )
    lines.extend(region_lines)
    if include_authored_stages:
        if any(stage.get("kind") == "set_spin_torque_enabled" for stage in authored_stages):
            for torque in builder.get("spin_torques") or []:
                lines.append(f"study.spin_torque({_render_spin_torque_override(torque)})")
        mask_renderer = _MaskAntennaRenderer(
            reserved_names={
                "study",
                "fm",
                *snapshot_handles.values(),
                *region_vars.values(),
                *field_function_names,
            },
            source_root=Path.cwd(),
        )
        lines.extend(_render_mask_field_drives(whole_study_mask_payloads, mask_renderer))
        for index, stage in enumerate(enabled_stages):
            active_execution_intent.update(validate_execution_intent_fields(stage, context="SceneDocument stage"))
            lines.extend(_render_execution_intent(None, overrides=active_execution_intent, surface="study"))
            payload = dict(stage)
            kind = payload.get("kind")
            if "external_field" in payload and kind not in {"relax", "run"}:
                raise ValueError("stage external_field requires Run or Relax")
            if kind in {"relax", "run", "minimize", "eigenmodes", "frequency_response", "hysteresis"}:
                field = _parse_stage_external_field(payload.pop("external_field", base_field))
                active_field = _render_external_field_change(lines, active_field, field, "legacy")
            batch = payload.pop("magnetization_assignments", None)
            # The canonical pipeline metadata owns these stage-local resets.
            # Rendering a setter would also change all later Python captures.
            payload.pop("stage_magnetization_assignments", None)
            if batch is not None:
                for assignment in batch["assignments"]:
                    lines.append(_render_study_magnetization_assignment(
                        assignment["object_id"], assignment["region_id"], assignment["initializer"],
                        magnet_vars=snapshot_handles_by_id, region_vars=region_vars,
                    ))
            damping = payload.pop("gilbert_damping_by_object", {})
            if damping and payload.get("kind") != "run":
                raise ValueError("gilbert_damping_by_object requires a run stage")
            stage_lines = _render_scene_stage_bootstrap(
                payload, index=index, solver=solver, magnet_vars=snapshot_handles,
                mask_renderer=mask_renderer, source_preparation_assets=source_preparation_assets,
            )
            lines.extend(_with_run_damping(stage_lines, damping, snapshot_handles_by_id))
        _render_external_field_change(lines, active_field, base_field, "legacy")
    elif include_legacy_relax_stages:
        for stage in raw_stages:
            if not isinstance(stage, Mapping) or str(stage.get("kind") or "relax") != "relax":
                continue
            active_execution_intent.update(validate_execution_intent_fields(stage, context="SceneDocument stage"))
            lines.extend(_render_execution_intent(None, overrides=active_execution_intent, surface="study"))
            kwargs = _scene_relax_stage_kwargs(stage, solver=solver)
            lines.append(f"study.stages.add_relax({_python_keyword_args(kwargs)})")

    lines.extend(_render_antenna_inventory_declarations(builder, authored_stages, source_preparation_assets=source_preparation_assets))
    lines.extend(_render_execution_intent({}, overrides=builder, surface="study"))
    lines.append("")
    return "\n".join(lines) + "\n"


_ANTENNA_SCENE_COLLECTIONS = (
    "antenna_port_modes", "antenna_field_solve_stages", "antenna_target_projections",
    "solved_antenna_drives", "antenna_spectrum_requests",
)


def _study_magnetization_assignments(value: object) -> list[dict[str, object]]:
    batch = _normalize_mapping(value)
    assignments = batch.get("assignments")
    if (
        set(batch) != {"schema_version", "assignments"}
        or batch["schema_version"] != "fullmag.magnetization-assignments.v1"
        or not isinstance(assignments, list)
        or not assignments
    ):
        raise ValueError("invalid study magnetization assignment batch")
    for assignment in assignments:
        if (
            not isinstance(assignment, dict)
            or set(assignment) != {"object_id", "region_id", "initializer"}
            or not isinstance(assignment["object_id"], str)
            or not assignment["object_id"].strip()
            or (assignment["region_id"] is not None
                and (not isinstance(assignment["region_id"], str) or not assignment["region_id"].strip()))
            or (assignment["initializer"] is not None and not isinstance(assignment["initializer"], dict))
        ):
            raise ValueError("invalid study magnetization assignment")
    return assignments


def _render_study_magnetization_assignment(
    object_id: str,
    region_id: str | None,
    initializer: dict[str, object] | None,
    *,
    magnet_vars: Mapping[str, str],
    region_vars: Mapping[tuple[str, str], str],
) -> str:
    magnet_var = magnet_vars.get(object_id)
    if magnet_var is None:
        raise ValueError(f"unknown magnetization assignment object {object_id!r}")
    if region_id is None and initializer is None:
        return f"{magnet_var}.m.clear()"
    target = f"{magnet_var}.m"
    if region_id is not None:
        region_var = region_vars.get((object_id, region_id))
        if region_var is None:
            raise ValueError(f"unknown magnetization assignment region {object_id!r}/{region_id!r}")
        target = f"{region_var}.texture"
    expression = "None" if initializer is None else _render_study_magnetization_initializer(initializer)
    return f"{target} = {expression}"


def _render_study_magnetization_initializer(initializer: dict[str, object]) -> str:
    kind = initializer.get("kind")
    if kind == "uniform":
        expression = f"fm.init.UniformMagnetization({_py_literal(initializer['value'])})"
    elif kind in {"random", "random_seeded"}:
        expression = f"fm.init.RandomMagnetization({_py_literal(initializer['seed'])})"
    elif kind == "sampled_field":
        expression = f"fm.init.SampledMagnetization({_py_literal(initializer['values'])})"
    elif kind == "preset_texture":
        expression = _render_preset_texture_expr(
            str(initializer["preset_kind"]), _normalize_mapping(initializer.get("preset_params")),
            mapping=_normalize_mapping(initializer.get("mapping")),
            transform=_normalize_mapping(initializer.get("texture_transform")),
            preset_version=int(initializer["preset_version"]),
            ui_label=initializer.get("ui_label"),
            preview_proxy=initializer.get("preview_proxy"),
        )
    else:
        raise ValueError(f"unsupported study magnetization initializer {kind!r}")
    return expression


def _scene_antenna_stage_sequence(builder: Mapping[str, object]) -> list[dict[str, object]]:
    """Bind ordered authored actions to their canonical collection inventory."""
    inventory: dict[str, dict[str, dict[str, object]]] = {}
    for collection in _ANTENNA_SCENE_COLLECTIONS:
        entries = builder.get(collection, [])
        if not isinstance(entries, list):
            raise ValueError(f"{collection} must be a list")
        indexed: dict[str, dict[str, object]] = {}
        for entry in entries:
            if not isinstance(entry, dict) or not isinstance(entry.get("id"), str) or not entry["id"].strip():
                raise ValueError(f"{collection} requires objects with nonempty ids")
            if entry["id"] in indexed:
                raise ValueError(f"duplicate {collection} id {entry['id']!r}")
            indexed[entry["id"]] = entry
        inventory[collection] = indexed
    stages = builder.get("stages") or []
    pipeline = builder.get("study_pipeline")
    if isinstance(pipeline, Mapping):
        stages = []
        pending_assignments: list[dict[str, object]] = []

        def visit(nodes: object) -> None:
            if not isinstance(nodes, list):
                raise ValueError("study_pipeline.nodes/children must be a list")
            for node in nodes:
                if not isinstance(node, Mapping):
                    raise ValueError("study_pipeline nodes must be objects")
                enabled = node.get("enabled", True)
                if not isinstance(enabled, bool):
                    raise ValueError("study_pipeline node enabled must be a boolean")
                node_kind = node.get("node_kind")
                if node_kind == "group":
                    if enabled:
                        visit(node.get("children", []))
                elif node_kind == "primitive":
                    payload = node.get("payload")
                    if not isinstance(payload, Mapping):
                        if not enabled:
                            continue
                        raise ValueError("primitive pipeline node requires payload")
                    stage = dict(payload)
                    physical = node.get("stage_kind") in {"run", "relax"}
                    for key in ("magnetization_assignments", "stage_magnetization_assignments"):
                        if key not in stage:
                            continue
                        if pipeline.get("version") != "study_pipeline.v2" or not physical:
                            raise ValueError("magnetization assignments require a v2 Run or Relax node")
                        assignments = _study_magnetization_assignments(stage[key])
                        if key == "magnetization_assignments":
                            pending_assignments.extend(assignments)
                            del stage[key]
                    if not enabled:
                        continue
                    if "external_field" in stage and (not physical or node.get("source") != "script_imported"):
                        raise ValueError("stage external_field requires a script-imported Run or Relax")
                    if physical and pending_assignments:
                        stage["magnetization_assignments"] = {
                            "schema_version": "fullmag.magnetization-assignments.v1",
                            "assignments": pending_assignments.copy(),
                        }
                        pending_assignments.clear()
                    stage["kind"] = node["stage_kind"]
                    stage.setdefault("stage_id", node["id"])
                    stages.append(stage)
                elif enabled:
                    raise ValueError("scene pipeline requires the shared study pipeline materializer")
        visit(pipeline.get("nodes"))
    consumed = {collection: set() for collection in _ANTENNA_SCENE_COLLECTIONS}
    def bind(stage: dict[str, object], field: str, collection: str, identifier: object) -> dict[str, object]:
        embedded = stage.get(field)
        if isinstance(embedded, Mapping):
            identifier = embedded.get("id")
        item = inventory[collection].get(identifier) if isinstance(identifier, str) else None
        if item is None:
            raise ValueError(f"dangling {collection} reference {identifier!r}")
        if embedded is not None and embedded != item:
            raise ValueError(f"conflicting {collection} payload {identifier!r}")
        if identifier in consumed[collection] and collection != "antenna_target_projections":
            raise ValueError(f"duplicate {collection} action {identifier!r}")
        consumed[collection].add(identifier)
        stage[field] = item
        return item
    result = []
    for raw_stage in stages:
        if not isinstance(raw_stage, Mapping):
            raise ValueError("scene stages must be objects")
        stage = dict(raw_stage)
        kind = stage.get("kind")
        if kind == "antenna_field_solve":
            definition = bind(stage, "definition", "antenna_field_solve_stages", stage.get("stage_id"))
            if "port_mode_ids" in stage and stage["port_mode_ids"] != definition["port_mode_ids"]:
                raise ValueError("conflicting antenna solve port_mode_ids")
        elif kind == "antenna_source_spectrum":
            bind(stage, "request", "antenna_spectrum_requests", stage.get("stage_id"))
        elif kind == "add_solved_antenna_drive":
            drive = bind(stage, "drive", "solved_antenna_drives", stage.get("stage_id"))
            bind(stage, "projection", "antenna_target_projections", drive["projection_ref"])
        result.append(stage)
    return result


def _render_antenna_inventory_declarations(
    inventory: Mapping[str, object], actions: Sequence[object], *, source_preparation_assets=None
) -> list[str]:
    used = {collection: set() for collection in _ANTENNA_SCENE_COLLECTIONS[1:]}
    for action in actions:
        if not isinstance(action, Mapping):
            continue
        kind = action.get("kind")
        bindings = {
            "antenna_field_solve": (("antenna_field_solve_stages", "definition"),),
            "antenna_source_spectrum": (("antenna_spectrum_requests", "request"),),
            "add_solved_antenna_drive": (
                ("solved_antenna_drives", "drive"),
                ("antenna_target_projections", "projection"),
            ),
        }.get(kind, ())
        for collection, field in bindings:
            payload = action.get(field)
            if isinstance(payload, Mapping):
                used[collection].add(payload.get("id"))
    renderers = {
        "antenna_field_solve_stages": (
            "declare_antenna_field_solve", "definition", _render_antenna_field_solve_definition_expr
        ),
        "antenna_target_projections": (
            "declare_antenna_target_projection", "projection", _render_antenna_projection_expr
        ),
        "solved_antenna_drives": (
            "declare_solved_antenna_drive", "drive", _render_solved_antenna_drive_expr
        ),
        "antenna_spectrum_requests": (
            "declare_antenna_spectrum_request", "request", _render_antenna_spectrum_request_expr
        ),
    }
    lines = []
    for collection, (method, parameter, render) in renderers.items():
        for entry in inventory.get(collection, []) or []:
            if not isinstance(entry, dict):
                raise ValueError(f"{collection} declarations must be objects")
            if entry.get("id") not in used[collection]:
                expression = render(entry, source_preparation_assets=source_preparation_assets) if collection == "antenna_field_solve_stages" else render(entry)
                lines.append(f"study.{method}({parameter}={expression})")
    return lines


def _relax_stage_timestep_kwargs(
    stage: Mapping[str, object], solver: object
) -> dict[str, object]:
    """Express the stage's own timestep policy in ``add_relax`` keywords.

    The stage wins over the study-level solver. Exactly one policy is emitted
    (fixed step, ``max_err`` convenience, or an advanced ``AdaptiveTimestep``),
    never a fixed step next to adaptive controls.
    """
    solver_map = solver if isinstance(solver, Mapping) else {}
    result: dict[str, object] = {}
    integrator = stage.get("integrator") or stage.get("solver")
    if (
        isinstance(integrator, str)
        and integrator.strip()
        and integrator != "auto"
        and integrator != solver_map.get("integrator")
    ):
        result["solver"] = integrator
    for source in (stage, solver_map):
        fixed = _finite_number(source.get("fixed_timestep"))
        if fixed is None:
            fixed = _finite_number(source.get("dt"))
        if fixed is not None:
            result["dt"] = fixed
            return result
        advanced = source.get("adaptive_timestep")
        if isinstance(advanced, Mapping):
            mode = advanced.get("tolerance_mode")
            numbers = {
                key: _finite_number(advanced.get(key))
                for key in (
                    "atol", "rtol", "dt_initial", "dt_min", "dt_max", "safety",
                    "growth_limit", "shrink_limit", "max_spin_rotation",
                    "norm_tolerance",
                )
            }
            if mode == "max_error" and numbers["atol"] is not None:
                result["max_err"] = numbers["atol"]
                for key in ("dt_initial", "dt_min", "dt_max"):
                    if numbers[key] is not None:
                        result[key] = numbers[key]
            elif numbers["atol"] is not None and numbers["rtol"] is not None:
                result["adaptive_timestep"] = _RawExpression(
                    "fm.AdaptiveTimestep("
                    + ", ".join(
                        f"{key}={_python_literal(value)}"
                        for key, value in numbers.items()
                        if value is not None
                    )
                    + ")"
                )
            else:
                continue
            return result
        max_err = _finite_number(source.get("max_err"))
        if max_err is None:
            max_err = _finite_number(source.get("max_error"))
        if max_err is not None:
            result["max_err"] = max_err
            for key in ("dt_initial", "dt_min", "dt_max"):
                value = _finite_number(source.get(key))
                if value is not None:
                    result[key] = value
            return result
    return result


def _enabled_scene_stages(stages: list[object]) -> list[object]:
    enabled: list[object] = []
    for index, stage in enumerate(stages):
        if not isinstance(stage, Mapping):
            raise ValueError(f"SceneDocument stages[{index}] must be an object")
        flag = stage.get("enabled", True)
        if not isinstance(flag, bool):
            raise ValueError(
                f"SceneDocument stages[{index}].enabled must be a boolean"
            )
        # For these commands the flag is the value being assigned. Their
        # pipeline node has its own enable flag, checked during traversal.
        if flag or stage.get("kind") in {
            "set_spin_torque_enabled", "table_autosave", "autosave", "fft_response",
        }:
            enabled.append(stage)
    return enabled


def _render_scene_stage_bootstrap(
    stage: Mapping[str, object],
    *,
    index: int,
    solver: object,
    magnet_vars: dict[str, str],
    mask_renderer: "_MaskAntennaRenderer | None" = None,
    source_preparation_assets=None,
) -> list[str]:
    """Capture SceneDocument stage intent through the public DSL for final rendering."""
    kind = str(stage.get("kind") or "relax").strip().lower()
    stage_id_value = stage.get("stage_id")
    stage_id = (
        stage_id_value.strip()
        if isinstance(stage_id_value, str) and stage_id_value.strip()
        else None
    )
    stage_id_arg = {"stage_id": stage_id} if stage_id is not None else {}

    if kind == "antenna_field_solve":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"definition", "port_mode_ids"})
        definition = stage["definition"]
        return [f"study.stages.add_antenna_field_solve(id={_py_literal(definition['id'])}, definition={_render_antenna_field_solve_definition_expr(definition, source_preparation_assets=source_preparation_assets)})"]
    if kind == "antenna_source_spectrum":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"request"})
        return [f"study.add_antenna_spectrum_request(request={_render_antenna_spectrum_request_expr(stage['request'])})"]
    if kind == "add_solved_antenna_drive":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive", "projection"})
        return [f"study.add_solved_antenna_drive(drive={_render_solved_antenna_drive_expr(stage['drive'])}, projection={_render_antenna_projection_expr(stage['projection'])})"]

    if kind == "relax":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds",
                "algorithm",
                "relax_algorithm",
                "torque_tolerance",
                "torque_tolerance_apm",
                "tol",
                "energy_tolerance",
                "energy_tolerance_j",
                "max_steps",
                "max_relaxation_time_s",
                "max_pseudotime_s",
                "max_physical_time_s",
                "relax_alpha",
                "integrator",
                "solver",
                "fixed_timestep",
                "dt",
                "adaptive_timestep",
                "dt_initial",
                "dt_min",
                "dt_max",
                "max_err",
                "max_error",
                "demag_interval_s",
                "field_refresh",
                "gamma",
                "g",
                "autosave",
                "table_autosave",
                "mechanics",
                "elastic_rtol",
                "mechanical_solver",
            },
        )
        kwargs = _scene_relax_stage_kwargs(stage, solver=solver)
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        # The stage's own timestep policy travels on ``add_relax`` itself
        # (``_relax_stage_timestep_kwargs``); a separate ``study.solver`` call
        # would also rewrite the study-level dynamics the script never set.
        call = f"study.stages.add_relax({_python_keyword_args(kwargs)})"
        call += _render_scene_relax_table_autosave_suffix(
            stage.get("table_autosave"), kind=kind, index=index
        )
        call += _render_scene_stage_autosave_suffix(stage.get("autosave"))
        return [call]

    if kind == "run":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds",
                "integrator",
                "fixed_timestep",
                "adaptive_timestep",
                "dt_initial",
                "dt_min",
                "dt_max",
                "max_err",
                "demag_interval_s",
                "gamma",
                "g",
                "autosave",
                "sampling",
                "mechanics",
                "mechanical_scheme",
                "mechanical_solver",
                "elastic_rtol",
                "mechanical_dt",
            },
        )
        until_seconds = _finite_number(stage.get("until_seconds"))
        if until_seconds is None or until_seconds <= 0.0:
            raise ValueError(
                f"SceneDocument stages[{index}] run requires positive until_seconds"
            )
        solver_call = _render_scene_solver_call(stage)
        solver_lines = [solver_call] if solver_call is not None else []
        kwargs: dict[str, object] = {"until": until_seconds, **stage_id_arg}
        run_mechanics = _text_value(stage.get("mechanics"))
        if run_mechanics:
            kwargs["mechanics"] = run_mechanics
        run_mech_scheme = _text_value(stage.get("mechanical_scheme"))
        if run_mech_scheme and run_mech_scheme != "auto":
            kwargs["mechanical_scheme"] = run_mech_scheme
        run_mech_solver = _text_value(stage.get("mechanical_solver"))
        if run_mech_solver and run_mech_solver != "auto":
            kwargs["mechanical_solver"] = run_mech_solver
        run_elastic_rtol = _finite_number(stage.get("elastic_rtol"))
        if run_elastic_rtol is not None and run_mechanics == "quasistatic":
            kwargs["elastic_rtol"] = run_elastic_rtol
        run_mech_dt = _finite_number(stage.get("mechanical_dt"))
        if run_mech_dt is not None:
            kwargs["mechanical_dt"] = run_mech_dt
        run_call = f"study.stages.add_run({_python_keyword_args(kwargs)})"
        run_call += _render_scene_stage_autosave_suffix(stage.get("autosave"))
        return [
            *solver_lines,
            *_render_scene_sampling_outputs(stage.get("sampling"), magnet_vars),
            run_call,
        ]

    if kind == "minimize":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "algorithm",
                "relax_algorithm",
                "torque_tolerance",
                "energy_tolerance",
                "max_steps",
                "max_relaxation_time_s",
                "integrator",
                "fixed_timestep",
                "adaptive_timestep",
                "dt_initial",
                "dt_min",
                "dt_max",
                "max_err",
                "demag_interval_s",
                "gamma",
                "g",
                "autosave",
                "table_autosave",
                "mechanics",
                "elastic_rtol",
                "mechanical_solver",
            },
        )
        kwargs = _scene_relax_stage_kwargs(stage, solver=solver)
        kwargs["algorithm"] = "projected_gradient_bb"
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        # The stage's own timestep policy travels on ``add_relax`` itself
        # (``_relax_stage_timestep_kwargs``); a separate ``study.solver`` call
        # would also rewrite the study-level dynamics the script never set.
        call = f"study.stages.add_relax({_python_keyword_args(kwargs)})"
        call += _render_scene_relax_table_autosave_suffix(
            stage.get("table_autosave"), kind=kind, index=index
        )
        call += _render_scene_stage_autosave_suffix(stage.get("autosave"))
        return [call]

    if kind == "eigenmodes":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator",
                "fixed_timestep",
                "demag_interval_s",
                "gamma",
                "g",
                "eigen_count",
                "eigen_solver_rtol",
                "eigen_solver_residual_tolerance",
                "eigen_solver_max_outer_iterations",
                "max_outer_iterations",
                "eigen_solver_max_linear_iterations",
                "max_linear_iterations",
                "eigen_target",
                "eigen_target_frequency",
                "eigen_frequency_min",
                "eigen_frequency_max",
                "eigen_operator",
                "eigen_include_demag",
                "eigen_equilibrium_source",
                "eigen_equilibrium_artifact",
                "eigen_normalization",
                "eigen_damping_policy",
                "eigen_k_vector",
                "eigen_k_path",
                "eigen_spin_wave_bc",
                "eigen_spin_wave_bc_config",
                "eigen_magnetostatic_bc",
                "eigen_bias_field_sweep",
                "eigen_include_mechanics",
                "eigen_equilibrium_mechanics",
                "eigen_mechanical_damping_policy",
            },
        )
        raw_count = stage.get("eigen_count")
        count = 10 if raw_count in (None, "") else _positive_int(raw_count)
        if count is None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid eigen_count.")
        kwargs: dict[str, object] = {}
        values: tuple[tuple[str, object], ...] = (
            ("count", count),
            ("target", _text_value(stage.get("eigen_target")) or "lowest"),
            ("operator", _text_value(stage.get("eigen_operator")) or "linearized_llg"),
            ("include_demag", stage.get("eigen_include_demag", True)),
            ("equilibrium_source", _text_value(stage.get("eigen_equilibrium_source")) or "relax"),
            ("normalization", _text_value(stage.get("eigen_normalization")) or "unit_l2"),
            ("damping_policy", _text_value(stage.get("eigen_damping_policy")) or "ignore"),
            ("magnetostatic_bc", _text_value(stage.get("eigen_magnetostatic_bc")) or "open"),
        )
        for key, value in values:
            kwargs[key] = value
        optional_numbers = (
            ("target_frequency", "eigen_target_frequency"),
            ("frequency_min", "eigen_frequency_min"),
            ("frequency_max", "eigen_frequency_max"),
        )
        for target, source in optional_numbers:
            value = _finite_number(stage.get(source))
            if stage.get(source) not in (None, ""):
                if value is None:
                    raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid {source}.")
                kwargs[target] = value
        equilibrium_artifact = _text_value(stage.get("eigen_equilibrium_artifact"))
        if equilibrium_artifact:
            kwargs["equilibrium_artifact"] = equilibrium_artifact
        if stage.get("eigen_include_mechanics") is True:
            kwargs["include_mechanics"] = True
        eigen_mech_damp = _text_value(stage.get("eigen_mechanical_damping_policy"))
        if eigen_mech_damp:
            kwargs["mechanical_damping_policy"] = eigen_mech_damp
        eigen_eq_mech = stage.get("eigen_equilibrium_mechanics")
        if isinstance(eigen_eq_mech, Mapping):
            kwargs["equilibrium_mechanics"] = _RawExpression(
                _render_equilibrium_mechanics_expr(eigen_eq_mech)
            )
        solver_fields = (
            ("solver_rtol", "eigen_solver_rtol", ("eigen_solver_residual_tolerance",)),
            (
                "solver_max_outer_iterations",
                "eigen_solver_max_outer_iterations",
                ("max_outer_iterations",),
            ),
            (
                "solver_max_linear_iterations",
                "eigen_solver_max_linear_iterations",
                ("max_linear_iterations",),
            ),
        )
        for field, key, aliases in solver_fields:
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                for alias in aliases:
                    raw_value = stage.get(alias)
                    if raw_value not in (None, ""):
                        break
            if raw_value in (None, ""):
                continue
            value = (
                _finite_number(raw_value)
                if field == "solver_rtol"
                else _positive_int(raw_value)
            )
            if value is None:
                raise ValueError(
                    f"SceneDocument eigenmodes stage {index} has invalid {key}."
                )
            kwargs[field] = value

        raw_vector = stage.get("eigen_k_vector")
        if isinstance(raw_vector, str):
            raw_vector = [item.strip() for item in raw_vector.split(",")] if raw_vector.strip() else None
        k_vector = _scene_float_sequence(raw_vector, count=3)
        if raw_vector not in (None, "") and k_vector is None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid eigen_k_vector.")
        if k_vector is not None:
            kwargs["k_vector"] = k_vector
        if stage.get("eigen_bias_field_sweep") not in (None, "", {}, []):
            raise ValueError(
                "SceneDocument eigenmodes bias_field_sweep requires the typed canonical renderer"
            )
        raw_k_path = stage.get("eigen_k_path")
        if raw_k_path not in (None, "") and k_vector is not None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} cannot set both eigen_k_path and eigen_k_vector.")
        rendered_k_path = (
            _render_stage_k_path_expr(raw_k_path)
            if raw_k_path not in (None, "")
            else None
        )
        if raw_k_path not in (None, "") and rendered_k_path is None:
            raise ValueError("SceneDocument eigenmodes k_path is invalid")
        call_parts = [
            f"{key}={_python_literal(value)}" for key, value in kwargs.items()
        ]
        if rendered_k_path is not None:
            call_parts.append(f"k_sampling={rendered_k_path}")
        raw_bc = stage.get("eigen_spin_wave_bc_config")
        bc = dict(raw_bc) if isinstance(raw_bc, Mapping) else stage.get("eigen_spin_wave_bc")
        if isinstance(bc, dict) and isinstance(stage.get("eigen_spin_wave_bc"), str):
            bc["kind"] = stage["eigen_spin_wave_bc"]
        if isinstance(bc, (str, Mapping)) and bc:
            call_parts.append(f"bc={_render_spin_wave_bc_expr(bc)}")
        spec = f"fm.eigenmodes_stage({', '.join(call_parts)})"
        solver_call = _render_scene_solver_call(stage)
        solver_lines = [solver_call] if solver_call is not None else []
        if stage_id is not None:
            return [
                *solver_lines,
                f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})"
            ]
        return [*solver_lines, f"study.stages.add_stage({spec})"]

    if kind == "frequency_response":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator",
                "fixed_timestep",
                "demag_interval_s",
                "gamma",
                "g",
                "frequency_values_hz",
                "frequencies_hz",
                "frequency_excitation_field_au_per_m",
                "frequency_excitation_phase_rad",
                "frequency_solver_rtol",
                "frequency_include_demag",
                "frequency_observable",
                "frequency_equilibrium_source",
                "frequency_equilibrium_artifact",
                "frequency_normalization",
                "frequency_damping_policy",
                "frequency_magnetostatic_bc",
                "frequency_solver_method",
                "frequency_solver_preconditioner",
                "frequency_solver_max_iterations",
                "frequency_solver_restart_iterations",
                "frequency_k_vector",
                "frequency_k_path",
                "frequency_spin_wave_bc_config",
                "frequency_spin_wave_bc",
                "frequency_include_mechanics",
                "frequency_equilibrium_mechanics",
                "frequency_mechanical_damping_policy",
            },
        )
        frequencies = _scene_float_sequence(
            stage.get("frequency_values_hz") or stage.get("frequencies_hz")
        )
        if not frequencies:
            raise ValueError(
                f"SceneDocument stages[{index}] frequency_response requires frequencies"
            )
        kwargs: dict[str, object] = {"frequencies_hz": frequencies}
        excitation = _scene_float_sequence(
            stage.get("frequency_excitation_field_au_per_m"), count=3
        )
        if excitation is not None:
            kwargs["excitation_field_au_per_m"] = excitation
        for target, source in (
            ("excitation_phase_rad", "frequency_excitation_phase_rad"),
            ("solver_rtol", "frequency_solver_rtol"),
        ):
            value = _finite_number(stage.get(source))
            if value is not None:
                kwargs[target] = value
        for target, source in (
            ("include_demag", "frequency_include_demag"),
            ("observable", "frequency_observable"),
            ("equilibrium_source", "frequency_equilibrium_source"),
            ("equilibrium_artifact", "frequency_equilibrium_artifact"),
            ("normalization", "frequency_normalization"),
            ("damping_policy", "frequency_damping_policy"),
            ("magnetostatic_bc", "frequency_magnetostatic_bc"),
            ("solver_method", "frequency_solver_method"),
            ("solver_preconditioner", "frequency_solver_preconditioner"),
        ):
            value = stage.get(source)
            if value not in (None, ""):
                kwargs[target] = value
        if stage.get("frequency_include_mechanics") is True:
            kwargs["include_mechanics"] = True
        freq_mech_damp = _text_value(stage.get("frequency_mechanical_damping_policy"))
        if freq_mech_damp:
            kwargs["mechanical_damping_policy"] = freq_mech_damp
        freq_eq_mech = stage.get("frequency_equilibrium_mechanics")
        if isinstance(freq_eq_mech, Mapping):
            kwargs["equilibrium_mechanics"] = _RawExpression(
                _render_equilibrium_mechanics_expr(freq_eq_mech)
            )
        max_iterations = _positive_int(stage.get("frequency_solver_max_iterations"))
        if max_iterations is not None:
            kwargs["solver_max_iterations"] = max_iterations
        restart_iterations = _positive_int(stage.get("frequency_solver_restart_iterations"))
        if restart_iterations is not None:
            kwargs["solver_restart_iterations"] = restart_iterations
        k_vector = _scene_float_sequence(stage.get("frequency_k_vector"), count=3)
        if k_vector is not None:
            kwargs["k_vector"] = k_vector
        raw_k_path = stage.get("frequency_k_path")
        rendered_k_path = (
            _render_stage_k_path_expr(raw_k_path)
            if raw_k_path not in (None, "")
            else None
        )
        if raw_k_path not in (None, "") and rendered_k_path is None:
            raise ValueError("SceneDocument frequency_response k_path is invalid")
        call_parts = [
            f"{key}={_python_literal(value)}" for key, value in kwargs.items()
        ]
        if rendered_k_path is not None:
            call_parts.append(f"k_sampling={rendered_k_path}")
        bc = stage.get("frequency_spin_wave_bc_config") or stage.get("frequency_spin_wave_bc")
        if isinstance(bc, (str, Mapping)) and bc:
            call_parts.append(f"bc={_render_spin_wave_bc_expr(bc)}")
        spec = f"fm.frequency_response_stage({', '.join(call_parts)})"
        solver_call = _render_scene_solver_call(stage)
        solver_lines = [solver_call] if solver_call is not None else []
        if stage_id is not None:
            return [
                *solver_lines,
                f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})"
            ]
        return [*solver_lines, f"study.stages.add_stage({spec})"]

    if kind == "hysteresis":
        _reject_unrendered_scene_stage_fields(
            _without_default_hysteresis_sampling(stage),
            kind=kind,
            rendered_fields={
                # Derived from field_values_mT by the DSL; not an authored input.
                "field_unit_provenance",
                "integrator",
                "fixed_timestep",
                "demag_interval_s",
                "gamma",
                "g",
                "field_min_mT",
                "field_max_mT",
                "field_step_mT",
                "field_values_mT",
                "direction",
                "measurement_axis",
                "initial_protocol",
                "initial_state_ref",
                "branch_mode",
                "orientation",
                "angular_family",
                "saturation",
                "settle_pipeline",
                "storage",
                "field_schedule",
                "schedule_refinements",
                "adaptive_refinement",
                "minor_loops",
            },
        )
        kwargs: dict[str, object] = {}
        for key in ("field_min_mT", "field_max_mT", "field_step_mT"):
            value = _finite_number(stage.get(key))
            if value is not None:
                kwargs[key] = value
        field_values = _scene_float_sequence(stage.get("field_values_mT"))
        if field_values:
            kwargs["field_values_mT"] = field_values
        direction = _scene_float_sequence(stage.get("direction"), count=3)
        if direction is not None:
            kwargs["direction"] = direction
        for key, default in (
            ("measurement_axis", "field_axis"),
            ("initial_protocol", "positive_saturation"),
            ("initial_state_ref", None),
            ("branch_mode", "major_loop"),
        ):
            value = stage.get(key, default)
            if value not in (None, ""):
                kwargs[key] = value
        unsupported = (
            "orientation",
            "angular_family",
            "saturation",
            "settle_pipeline",
            "storage",
            "field_schedule",
            "schedule_refinements",
            "adaptive_refinement",
            "minor_loops",
        )
        hysteresis_args = _python_keyword_args(kwargs)
        if any(stage.get(key) not in (None, "", [], {}) for key in unsupported):
            # Advanced policies are typed objects; the payload renderer builds
            # them from the exported hysteresis IR so the stage is not lost.
            hysteresis_args = ", ".join(_render_hysteresis_payload_args(stage))
        # The current public hysteresis builder allocates IDs internally. A
        # custom ID cannot be faithfully replayed through that public API.
        if stage_id is not None and not stage_id.startswith("hysteresis-"):
            raise ValueError(
                "SceneDocument hysteresis stage IDs must use the public generated form"
            )
        solver_call = _render_scene_solver_call(stage)
        return [
            *([solver_call] if solver_call is not None else []),
            f"study.stages.add_hysteresis_sweep({hysteresis_args})",
        ]

    if kind == "save_state":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"artifact_name", "format", "dataset"},
        )
        kwargs: dict[str, object] = {}
        artifact_name = stage.get("artifact_name")
        if isinstance(artifact_name, str) and artifact_name.strip():
            kwargs["artifact_name"] = artifact_name
        for key in ("format", "dataset"):
            value = stage.get(key)
            if isinstance(value, str) and value.strip():
                kwargs[key] = value
        spec = f"fm.save_state_stage({_python_keyword_args(kwargs)})"
        if stage_id is not None:
            return [
                f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})"
            ]
        return [f"study.stages.add_stage({spec})"]

    if kind == "load_state":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "artifact_name",
                "state_path",
                "format",
                "dataset",
                "sample_index",
            },
        )
        kwargs = dict(stage_id_arg)
        artifact_name = stage.get("artifact_name")
        state_path = stage.get("state_path")
        if isinstance(artifact_name, str) and artifact_name.strip():
            kwargs["artifact_name"] = artifact_name
        if isinstance(state_path, str) and state_path.strip():
            kwargs["state_path"] = state_path
        for key in ("format", "dataset"):
            value = stage.get(key)
            if isinstance(value, str) and value.strip():
                kwargs[key] = value
        sample_index = _non_negative_int(stage.get("sample_index"))
        if sample_index is not None:
            kwargs["sample_index"] = sample_index
        return [f"study.stages.add_load_state({_python_keyword_args(kwargs)})"]

    if kind == "set_transport_current":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "module_id",
                "terminal_outward_current_density_Apm2",
            },
        )
        module_id = _text_value(stage.get("module_id"))
        values = stage.get("terminal_outward_current_density_Apm2")
        if not module_id or not isinstance(values, Mapping):
            raise ValueError(
                f"SceneDocument stages[{index}] set_transport_current requires a module and current map"
            )
        kwargs = {
            "module_id": module_id,
            "terminal_outward_current_density_Apm2": dict(values),
            **stage_id_arg,
        }
        return [f"study.stages.set_transport_current({_python_keyword_args(kwargs)})"]

    if kind == "set_spin_torque_enabled":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"module_id", "enabled"},
        )
        module_id = _text_value(stage.get("module_id"))
        enabled = stage.get("enabled")
        if not module_id or not isinstance(enabled, bool):
            raise ValueError(
                f"SceneDocument stages[{index}] set_spin_torque_enabled requires module_id and bool enabled"
            )
        kwargs = {"module_id": module_id, "enabled": enabled, **stage_id_arg}
        return [f"study.stages.set_spin_torque_enabled({_python_keyword_args(kwargs)})"]

    if kind == "add_field_drive":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"drive"},
        )
        drive = stage.get("drive")
        if not isinstance(drive, Mapping):
            raise ValueError(f"SceneDocument stages[{index}] add_field_drive requires drive")
        expression = _render_regional_field_drive_payload_expr(dict(drive))
        stage_id_arg_text = (
            f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        )
        return [f"study.stages.add_field_drive({expression}{stage_id_arg_text})"]

    if kind in {"add_mask_field_drive", "update_mask_field_drive"}:
        if mask_renderer is None:
            raise ValueError(f"SceneDocument stages[{index}] {kind} needs the mask antenna renderer")
        if kind == "add_mask_field_drive":
            _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive"})
            if not isinstance(stage.get("drive"), Mapping):
                raise ValueError(f"SceneDocument stages[{index}] add_mask_field_drive requires drive")
            return _render_add_mask_field_drive_lines(
                mask_renderer, dict(stage["drive"]), stage_id
            )
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"drive_id", "term", "mask_parameters", "time_parameters"},
        )
        return [_render_update_mask_field_drive_line(mask_renderer, stage, stage_id)]

    if kind == "remove_field_drive":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"drive_id"},
        )
        drive_id = _text_value(stage.get("drive_id"))
        if not drive_id:
            raise ValueError(f"SceneDocument stages[{index}] remove_field_drive requires drive_id")
        if mask_renderer is not None:
            mask_renderer.remove(drive_id)
        stage_id_arg_text = (
            f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        )
        return [
            f"study.stages.remove_field_drive({_python_literal(drive_id)}{stage_id_arg_text})"
        ]

    if kind == "table_autosave":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"enabled", "table_autosave"},
        )
        enabled = stage.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ValueError("SceneDocument table_autosave enabled must be boolean")
        kwargs = {"enabled": enabled, **stage_id_arg}
        if enabled:
            table = stage.get("table_autosave")
            if not isinstance(table, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires settings")
            _reject_unrendered_scene_nested_fields(
                table,
                context="table_autosave",
                rendered_fields={
                    "kind",
                    "table_id",
                    "every_steps",
                    "sample_period_s",
                    "sample_period_policy",
                    "resolved_sample_period_s",
                    "quantities",
                },
            )
            if table.get("table_id", "default") != "default":
                raise ValueError(
                    "SceneDocument table_autosave custom table_id is not represented by the public scene DSL"
                )
            every_steps = _positive_int(table.get("every_steps"))
            period = _requested_sampling_period_from_ir(dict(table), "sample_period_s")
            call: list[str] = []
            if every_steps is not None:
                call.append(f"every_steps={every_steps}")
            elif period is not None:
                call.append(_py_sampling_period(period))
            else:
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires cadence")
            quantities = table.get("quantities")
            if isinstance(quantities, list):
                call.append(f"quantities={_python_literal(quantities)}")
            if stage_id is not None:
                call.append(f"stage_id={_python_literal(stage_id)}")
            return [f"study.stages.tableautosave({', '.join(call)})"]
        stage_id_arg_text = (
            f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        )
        return [f"study.stages.tableautosave(enabled=False{stage_id_arg_text})"]

    if kind == "autosave":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"enabled", "quantity", "output"},
        )
        enabled = stage.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ValueError("SceneDocument autosave enabled must be boolean")
        quantity = _text_value(stage.get("quantity"))
        parts: list[str] = []
        if enabled:
            output = stage.get("output")
            if not isinstance(output, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] autosave requires output")
            _reject_unrendered_scene_nested_fields(
                output,
                context="autosave_output",
                rendered_fields={
                    "kind",
                    "name",
                    "every_seconds",
                    "every_steps",
                    "sample_period_s",
                    "sample_period_policy",
                    "resolved_sample_period_s",
                },
            )
            output_name = _text_value(output.get("name")) or quantity
            every = _requested_sampling_period_from_ir(dict(output), "every_seconds")
            if not output_name or every is None:
                raise ValueError(f"SceneDocument stages[{index}] autosave requires name and cadence")
            parts.extend([_python_literal(output_name), f"every={_py_sampling_period(every)}"])
        else:
            if quantity:
                parts.append(_python_literal(quantity))
            parts.append("enabled=False")
        if stage_id is not None:
            parts.append(f"stage_id={_python_literal(stage_id)}")
        return [f"study.stages.autosave({', '.join(parts)})"]

    if kind == "fft_response":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"enabled", "request"},
        )
        enabled = stage.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ValueError("SceneDocument fft_response enabled must be boolean")
        parts: list[str] = []
        if enabled:
            request = stage.get("request")
            if request is not None and not isinstance(request, Mapping):
                raise ValueError("SceneDocument fft_response request must be an object")
            request = request if isinstance(request, Mapping) else {}
            analysis = request.get("analysis", "gamma")
            if analysis == "finite_k":
                allowed = {
                    "schema_version", "analysis", "response_component",
                    "probe_count", "analysis_x_min_m", "analysis_x_max_m",
                }
                _reject_unrendered_scene_nested_fields(
                    request, context="fft_response_request", rendered_fields=allowed,
                )
                if request.get("schema_version", "spin_wave_response.request.v1") != "spin_wave_response.request.v1":
                    raise ValueError("unsupported finite-k request schema_version")
                model = FiniteKResponseAnalysis(
                    **{key: value for key, value in request.items() if key not in {"schema_version", "analysis"}}
                )
                args = [
                    f"{key}={_python_literal(value)}"
                    for key, value in model.to_runtime_metadata().items()
                    if key not in {"schema_version", "analysis"}
                ]
                parts.append(f"fm.FiniteKResponseAnalysis({', '.join(args)})")
            elif analysis == "gamma":
                _reject_unrendered_scene_nested_fields(
                    request,
                    context="fft_response_request",
                    rendered_fields={
                        "schema_version",
                        "analysis",
                        "response_component",
                        "weighting",
                        "detrend",
                        "window",
                        "susceptibility_floor_fraction",
                    },
                )
                if request.get("weighting", "Ms_times_lumped_volume") != "Ms_times_lumped_volume":
                    raise ValueError(
                        "SceneDocument fft_response weighting is not represented by the public scene DSL"
                    )
                parts.append(_python_literal(str(request.get("response_component") or "my")))
                for key, default in (("detrend", "linear"), ("window", "hann")):
                    value = request.get(key, default)
                    if value != default:
                        parts.append(f"{key}={_python_literal(value)}")
                floor = _finite_number(request.get("susceptibility_floor_fraction"))
                if floor is not None and floor != 1e-6:
                    parts.append(f"susceptibility_floor_fraction={_python_literal(floor)}")
            else:
                raise ValueError(f"unsupported FFT response analysis '{analysis}'")
        else:
            parts.append("enabled=False")
        if stage_id is not None:
            parts.append(f"stage_id={_python_literal(stage_id)}")
        return [f"study.stages.fft_response({', '.join(parts)})"]

    if kind == "change_device":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"device"},
        )
        if stage_id is not None:
            raise ValueError(
                "SceneDocument change_device stage IDs cannot be replayed by the public DSL"
            )
        device = _text_value(stage.get("device")) or "auto"
        return [f"study.stages.change_device({_python_literal(device)})"]

    raise ValueError(
        f"SceneDocument stage kind {kind!r} cannot be captured by the canonical scene renderer"
    )


def _without_default_hysteresis_sampling(
    stage: Mapping[str, object],
) -> Mapping[str, object]:
    """Drop ``sampling`` when it is exactly what ``add_hysteresis_sweep`` adds itself."""
    sampling = stage.get("sampling")
    default_outputs = [
        {"kind": "field", "name": "m", "every_seconds": 1e-12},
        {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
    ]
    if isinstance(sampling, Mapping) and sampling.get("outputs") == default_outputs and all(
        key == "outputs" or not _has_scene_stage_content(value)
        for key, value in sampling.items()
    ):
        return {key: value for key, value in stage.items() if key != "sampling"}
    return stage


def _scene_relax_uses_llg(stage: Mapping[str, object]) -> bool:
    return (stage.get("algorithm") or stage.get("relax_algorithm") or "llg_overdamped") == "llg_overdamped"


def _scene_relax_stage_kwargs(
    stage: Mapping[str, object],
    *,
    solver: object,
) -> dict[str, object]:
    kwargs: dict[str, object] = {}
    stage_id = stage.get("stage_id")
    if isinstance(stage_id, str) and stage_id.strip():
        kwargs["stage_id"] = stage_id
    algorithm = stage.get("algorithm") or stage.get("relax_algorithm")
    if isinstance(algorithm, str) and algorithm.strip():
        kwargs["algorithm"] = algorithm
    tolerance = _finite_number(stage.get("torque_tolerance_apm"))
    if tolerance is None:
        tolerance = _finite_number(stage.get("torque_tolerance"))
    if tolerance is None:
        tolerance = _finite_number(stage.get("tol"))
    if tolerance is not None:
        kwargs["tolA"] = tolerance
    energy_tolerance = _finite_number(stage.get("energy_tolerance_j"))
    if energy_tolerance is None:
        energy_tolerance = _finite_number(stage.get("energy_tolerance"))
    if energy_tolerance is not None:
        kwargs["energy_tolerance"] = energy_tolerance
    max_steps = _positive_int(stage.get("max_steps"))
    if max_steps is not None:
        kwargs["max_steps"] = max_steps
    max_relaxation_time_s = _finite_number(stage.get("max_relaxation_time_s"))
    if max_relaxation_time_s is None:
        max_relaxation_time_s = _finite_number(stage.get("max_physical_time_s"))
    if max_relaxation_time_s is None:
        max_relaxation_time_s = _finite_number(stage.get("max_pseudotime_s"))
    if max_relaxation_time_s is not None:
        kwargs["max_relaxation_time_s"] = max_relaxation_time_s
    relax_alpha = _finite_number(stage.get("relax_alpha"))
    if relax_alpha is not None:
        kwargs["relax_alpha"] = relax_alpha
    refresh = stage.get("field_refresh")
    if refresh is not None and (
        not isinstance(refresh, Mapping) or set(refresh) - {"demag_interval_s"}
    ):
        raise ValueError("Relax field_refresh supports only demag_interval_s")
    nested_interval = _finite_number(refresh.get("demag_interval_s")) if isinstance(refresh, Mapping) else None
    demag_interval = _finite_number(stage.get("demag_interval_s"))
    if nested_interval is not None and demag_interval is not None and nested_interval != demag_interval:
        raise ValueError("Relax demag_interval_s conflicts with field_refresh")
    if demag_interval is None:
        demag_interval = nested_interval
    if demag_interval is not None:
        kwargs["field_refresh"] = _RawExpression(
            f"fm.FieldRefreshPolicy(demag_interval_s={_py_number(demag_interval)})"
        )
    # Global integration settings apply to LLG, not to direct minimization.
    # Explicit stage controls still reach the public DSL's strict validator.
    kwargs.update(_relax_stage_timestep_kwargs(stage, solver if _scene_relax_uses_llg(stage) else {}))
    relax_mechanics = _text_value(stage.get("mechanics"))
    if relax_mechanics:
        kwargs["mechanics"] = relax_mechanics
    relax_elastic_rtol = _finite_number(stage.get("elastic_rtol"))
    if relax_elastic_rtol is not None:
        kwargs["elastic_rtol"] = relax_elastic_rtol
    relax_mech_solver = _text_value(stage.get("mechanical_solver"))
    if relax_mech_solver and relax_mech_solver != "auto":
        kwargs["mechanical_solver"] = relax_mech_solver
    return kwargs


def _scene_float_sequence(
    value: object,
    *,
    count: int | None = None,
) -> tuple[float, ...] | None:
    if isinstance(value, str):
        parts: Sequence[object] = value.split(",")
    elif isinstance(value, (list, tuple)):
        parts = value
    else:
        return None
    if count is not None and len(parts) != count:
        return None
    normalized: list[float] = []
    for part in parts:
        number = _finite_number(part)
        if number is None:
            return None
        normalized.append(number)
    return tuple(normalized) if normalized else None


def _normalize_csg_op(raw_kind: str, params: Mapping[str, object]) -> str | None:
    kind = raw_kind.strip().lower()
    if kind in {"union", "difference", "intersection", "xor"}:
        return kind
    if kind == "csg":
        raw_op = str(params.get("op") or params.get("operation") or "").strip().lower()
        return {
            "union": "union",
            "difference": "difference",
            "subtract": "difference",
            "intersection": "intersection",
            "intersect": "intersection",
            "xor": "xor",
        }.get(raw_op)
    return None


def _render_transform_dict_suffix(
    expr: str,
    transform: Mapping[str, object],
    *,
    name: str | None = None,
) -> str:
    """Append fluent ``.translate(...)`` / ``.rotate(...)`` / ``.scale(...)`` / ``.transform(...)``."""
    raw_t = transform.get("translation")
    if raw_t is None:
        raw_t = transform.get("translate")
    if raw_t is None:
        raw_t = transform.get("offset")
    if raw_t is None:
        raw_t = transform.get("by")
    translation = (
        _scene_float_sequence(raw_t, count=3)
        if raw_t is not None
        else (0.0, 0.0, 0.0)
    )
    if translation is None:
        raise ValueError("Transform translation must contain three finite coordinates.")

    raw_q = transform.get("rotation_quat")
    if raw_q is not None:
        rotation_quat = _scene_float_sequence(raw_q, count=4)
        if rotation_quat is None:
            raise ValueError("Transform rotation_quat must contain four finite components.")
    elif transform.get("euler_xyz_deg") is not None:
        euler = _scene_float_sequence(transform.get("euler_xyz_deg"), count=3)
        if euler is None:
            raise ValueError("Transform euler_xyz_deg must contain three finite angles.")
        rotation_quat = quaternion_from_euler_xyz_deg(euler)
    else:
        rotation_quat = (0.0, 0.0, 0.0, 1.0)

    raw_s = transform.get("scale")
    scale = (
        _scene_float_sequence(raw_s, count=3)
        if raw_s is not None
        else (1.0, 1.0, 1.0)
    )
    if scale is None:
        raise ValueError("Transform scale must contain three finite components.")

    raw_p = transform.get("pivot")
    pivot = (
        _scene_float_sequence(raw_p, count=3)
        if raw_p is not None
        else (0.0, 0.0, 0.0)
    )
    if pivot is None:
        raise ValueError("Transform pivot must contain three finite coordinates.")

    has_t = any(v != 0.0 for v in translation)
    has_q = any(abs(a - b) > 1e-15 for a, b in zip(rotation_quat, (0.0, 0.0, 0.0, 1.0)))
    has_s = any(abs(v - 1.0) > 1e-15 for v in scale)
    has_p = any(v != 0.0 for v in pivot)

    if name is None and not (has_t or has_q or has_s or has_p):
        return expr

    def _vec3(vals: tuple[float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])})"
        )

    def _vec4(vals: tuple[float, float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])}, "
            f"{_py_float_roundtrip(vals[3])})"
        )

    name_kw = f", name={_py_repr(name)}" if name is not None else ""
    if name is None and has_t and not (has_q or has_s or has_p):
        return f"{expr}.translate({_vec3(translation)})"
    if has_q and not (has_t or has_s):
        pivot_kw = f", pivot={_vec3(pivot)}" if has_p else ""
        return f"{expr}.rotate(quat={_vec4(rotation_quat)}{pivot_kw}{name_kw})"
    if has_s and not (has_t or has_q):
        pivot_kw = f", pivot={_vec3(pivot)}" if has_p else ""
        return f"{expr}.scale({_vec3(scale)}{pivot_kw}{name_kw})"

    kwargs: list[str] = []
    if has_t:
        kwargs.append(f"translation={_vec3(translation)}")
    if has_q:
        kwargs.append(f"rotation_quat={_vec4(rotation_quat)}")
    if has_s:
        kwargs.append(f"scale={_vec3(scale)}")
    if has_p:
        kwargs.append(f"pivot={_vec3(pivot)}")
    if name is not None:
        kwargs.append(f"name={_py_repr(name)}")
    return f"{expr}.transform({', '.join(kwargs)})"


def _render_polygon_vertices_literal(raw_vertices: object, *, context: str) -> str:
    if isinstance(raw_vertices, (str, bytes)) or not isinstance(raw_vertices, Sequence) or len(raw_vertices) < 3:
        raise ValueError(f"{context} requires at least 3 2D vertices.")
    rendered: list[str] = []
    for idx, pt in enumerate(raw_vertices):
        pair = _scene_float_sequence(pt, count=2)
        if pair is None:
            raise ValueError(f"{context} vertices_xy[{idx}] must contain two finite numbers.")
        rendered.append(f"({_py_float_roundtrip(pair[0])}, {_py_float_roundtrip(pair[1])})")
    return "[" + ", ".join(rendered) + "]"


def _render_translate_suffix(
    expr: str,
    offset: tuple[float, float, float],
    *,
    name: str | None = None,
) -> str:
    offset_args = ", ".join(_py_float_roundtrip(value) for value in offset)
    if name is not None:
        return f"fm.Translate({expr}, ({offset_args}), name={_py_repr(name)})"
    return f"{expr}.translate(({offset_args}))"


def _translate_geometry_offsets(
    params: Mapping[str, object],
) -> tuple[
    tuple[float, float, float],
    tuple[float, float, float] | None,
] | None:
    """Decode a Translate node and its separate SceneObject translation.

    Older scene documents moved the Translate node's displacement into the
    object's ``translation`` field. Keep accepting that shape when no explicit
    node displacement is present. New canonical ``by`` values take precedence,
    while ``translation`` remains the independent owner transform.
    """
    node_key = next(
        (
            key
            for key in ("offset", "by", "translate", "translation")
            if params.get(key) is not None
        ),
        None,
    )
    if node_key is None:
        return None
    node_offset = _scene_float_sequence(params.get(node_key), count=3)
    if node_offset is None:
        return None

    owner_offset = None
    if node_key != "translation" and params.get("translation") is not None:
        owner_offset = _scene_float_sequence(params.get("translation"), count=3)
        if owner_offset is None:
            return None
    return node_offset, owner_offset


def _fold_fluent_csg(op: str, operand_exprs: list[str], *, name: str | None = None) -> str:
    method = {
        "union": "union",
        "difference": "subtract",
        "intersection": "intersect",
        "xor": "xor",
    }[op]
    acc = operand_exprs[0]
    for index, rhs in enumerate(operand_exprs[1:], start=1):
        name_kw = f", name={_py_repr(name)}" if name is not None and index == len(operand_exprs) - 1 else ""
        acc = f"{acc}.{method}({rhs}{name_kw})"
    return acc


def _render_array3d_suffix(
    child_expr: str,
    raw_axes: object,
    *,
    merge_overlapping: bool = False,
    name: str | None = None,
) -> str:
    if isinstance(raw_axes, (str, bytes)) or not isinstance(raw_axes, Sequence) or len(raw_axes) != 3:
        raise ValueError("Array3D requires exactly 3 axis specifications (x, y, z).")
    default_names = ("x", "y", "z")
    parsed: dict[str, ArrayAxisSpec] = {}
    for idx, raw_ax in enumerate(raw_axes):
        if isinstance(raw_ax, ArrayAxisSpec):
            spec = raw_ax
        elif isinstance(raw_ax, Mapping):
            spec = ArrayAxisSpec.from_ir(raw_ax, default_axis=default_names[idx])  # type: ignore[arg-type]
        else:
            raise ValueError(f"Array3D axes[{idx}] must be an ArrayAxisSpec or mapping.")
        parsed[spec.axis] = spec
    if set(parsed.keys()) != {"x", "y", "z"}:
        raise ValueError("Array3D axes must cover 'x', 'y', and 'z'.")
    ax_x, ax_y, ax_z = parsed["x"], parsed["y"], parsed["z"]
    ordered = (ax_x, ax_y, ax_z)

    def _vec3_lit(vals: tuple[float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])})"
        )

    kwargs: list[str] = []
    for n_key, d_key, ax in (("nx", "dx", ax_x), ("ny", "dy", ax_y), ("nz", "dz", ax_z)):
        eff = ax.effective_count()
        if eff > 1:
            kwargs.append(f"{n_key}={eff}")
        if ax.pitch_m != 0.0 or (eff > 1 and ax.spacing_mode == "lattice_step"):
            kwargs.append(f"{d_key}={_py_float_roundtrip(ax.pitch_m)}")

    dirs = tuple(ax.direction for ax in ordered)
    if any(d != "positive" for d in dirs):
        kwargs.append(f"direction=({_py_repr(dirs[0])}, {_py_repr(dirs[1])}, {_py_repr(dirs[2])})")

    modes = tuple(ax.spacing_mode for ax in ordered)
    if any(m != "lattice_step" for m in modes):
        kwargs.append(f"spacing_mode=({_py_repr(modes[0])}, {_py_repr(modes[1])}, {_py_repr(modes[2])})")

    gaps = tuple(ax.gap_m for ax in ordered)
    if any(g != 0.0 for g in gaps):
        kwargs.append(f"gap={_vec3_lit(gaps)}")

    rels = tuple(ax.relative_factor for ax in ordered)
    if any(r != 1.0 for r in rels):
        kwargs.append(f"relative_factor={_vec3_lit(rels)}")

    extras = tuple(ax.step_translation_extra_m for ax in ordered)
    if any(any(c != 0.0 for c in vec) for vec in extras):
        kwargs.append(
            f"extra_step=({_vec3_lit(extras[0])}, {_vec3_lit(extras[1])}, {_vec3_lit(extras[2])})"
        )

    rots = tuple(ax.step_rotation_euler_deg for ax in ordered)
    if any(any(c != 0.0 for c in vec) for vec in rots):
        kwargs.append(
            f"step_rot_deg=({_vec3_lit(rots[0])}, {_vec3_lit(rots[1])}, {_vec3_lit(rots[2])})"
        )

    scales = tuple(ax.step_scale_factor for ax in ordered)
    if any(any(c != 1.0 for c in vec) for vec in scales):
        kwargs.append(
            f"step_scale=({_vec3_lit(scales[0])}, {_vec3_lit(scales[1])}, {_vec3_lit(scales[2])})"
        )

    if merge_overlapping:
        kwargs.append("merge=True")
    if name is not None:
        kwargs.append(f"name={_py_repr(name)}")

    return f"{child_expr}.array_3d({', '.join(kwargs)})"


def _render_shape_expression(entry: Mapping[str, object]) -> str:
    raw_kind = str(entry.get("geometry_kind") or entry.get("kind") or "").strip()
    kind = raw_kind.lower()
    object_label = str(entry.get("name") or entry.get("object_id") or "").strip()
    params = entry.get("geometry_params")
    params = params if isinstance(params, Mapping) else {}
    name = params.get("name")
    explicit_name = name if isinstance(name, str) and name else None
    name_kw = f", name={_py_repr(explicit_name)}" if explicit_name is not None else ""
    csg_op = _normalize_csg_op(raw_kind, params)

    if kind == "box":
        size = params.get("size") if params.get("size") is not None else params.get("dimensions")
        if _is_vector3(size):
            size_tuple = tuple(float(value) for value in size)
        else:
            scalar = _finite_number(size)
            if scalar is None:
                raise ValueError("Box geometry requires three positive size values.")
            size_tuple = (scalar, scalar, scalar)
        expression = (
            f"fm.Box(size=({_py_float_roundtrip(size_tuple[0])}, "
            f"{_py_float_roundtrip(size_tuple[1])}, "
            f"{_py_float_roundtrip(size_tuple[2])}))"
        )
    elif kind == "cylinder":
        radius = _finite_number(params.get("radius"))
        height = _finite_number(params.get("height"))
        if radius is None or height is None:
            raise ValueError("Cylinder geometry requires finite radius and height.")
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError("Cylinder geometry axis must contain three finite coordinates.")
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, "
                    f"{_py_float_roundtrip(axis[2])})"
                )
        expression = (
            f"fm.Cylinder(radius={_py_float_roundtrip(radius)}, "
            f"height={_py_float_roundtrip(height)}{axis_kw})"
        )
    elif kind in {"sphere", "ellipsoid"}:
        radii = _scene_float_sequence(params.get("radii"), count=3)
        if kind == "sphere" and radii is None:
            radius = _finite_number(params.get("radius"))
            if radius is not None:
                radii = (radius, radius, radius)
            else:
                radii = _scene_float_sequence(
                    (params.get("rx"), params.get("ry"), params.get("rz")), count=3
                )
        elif radii is None:
            radii = _scene_float_sequence(
                (params.get("rx"), params.get("ry"), params.get("rz")), count=3
            )
        if radii is None:
            raise ValueError(
                "Sphere geometry requires a finite radius."
                if kind == "sphere"
                else "Ellipsoid geometry requires three finite radii."
            )
        if kind == "sphere" and len(set(radii)) == 1:
            expression = f"fm.Sphere({_py_float_roundtrip(radii[0])})"
        else:
            expression = (
                f"fm.Ellipsoid({_py_float_roundtrip(radii[0])}, "
                f"{_py_float_roundtrip(radii[1])}, "
                f"{_py_float_roundtrip(radii[2])})"
            )
    elif kind == "ellipse":
        radii = _scene_float_sequence(params.get("radii"), count=2)
        if radii is None:
            radii = _scene_float_sequence((params.get("rx"), params.get("ry")), count=2)
        height = _finite_number(params.get("height"))
        if radii is None or height is None:
            raise ValueError("Ellipse geometry requires finite radii and height.")
        expression = (
            f"fm.Ellipse({_py_float_roundtrip(radii[0])}, "
            f"{_py_float_roundtrip(radii[1])}, "
            f"{_py_float_roundtrip(height)})"
        )
    elif kind == "cone":
        radius_bottom = _finite_number(params.get("radius_bottom"))
        radius_top = _finite_number(params.get("radius_top", 0.0))
        height = _finite_number(
            params.get("height") if params.get("height") is not None else params.get("length")
        )
        if radius_bottom is None or radius_top is None or height is None:
            raise ValueError("Cone geometry requires finite radius_bottom, radius_top, and height.")
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError("Cone geometry axis must contain three finite coordinates.")
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
                )
        expression = (
            f"fm.Cone(radius_bottom={_py_float_roundtrip(radius_bottom)}, "
            f"radius_top={_py_float_roundtrip(radius_top)}, "
            f"height={_py_float_roundtrip(height)}{axis_kw})"
        )
    elif kind == "torus":
        major_radius = _finite_number(params.get("major_radius"))
        minor_radius = _finite_number(params.get("minor_radius"))
        if major_radius is None or minor_radius is None:
            raise ValueError("Torus geometry requires finite major_radius and minor_radius.")
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError("Torus geometry axis must contain three finite coordinates.")
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
                )
        expression = (
            f"fm.Torus(major_radius={_py_float_roundtrip(major_radius)}, "
            f"minor_radius={_py_float_roundtrip(minor_radius)}{axis_kw})"
        )
    elif kind in {"polygonprism", "polygon_prism"}:
        verts_lit = _render_polygon_vertices_literal(
            params.get("vertices_xy"), context="PolygonPrism geometry"
        )
        thickness = _finite_number(params.get("thickness"))
        if thickness is None:
            raise ValueError("PolygonPrism geometry requires finite thickness.")
        expression = (
            f"fm.PolygonPrism(vertices_xy={verts_lit}, "
            f"thickness={_py_float_roundtrip(thickness)})"
        )
    elif kind in {"archwaveguide", "arch_waveguide"}:
        values = [
            _finite_number(params.get(key))
            for key in ("length", "width", "height", "arch_height")
        ]
        if any(value is None for value in values):
            raise ValueError("ArchWaveguide geometry requires finite dimensions.")
        z0_raw = params.get("z0")
        z0_kw = ""
        if z0_raw is not None:
            z0 = _finite_number(z0_raw)
            if z0 is None:
                raise ValueError("ArchWaveguide geometry requires finite z0.")
            if z0 != 0.0:
                z0_kw = f", z0={_py_float_roundtrip(z0)}"
        expression = (
            f"fm.ArchWaveguide({_py_float_roundtrip(values[0])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[1])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[2])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[3])}{z0_kw})"  # type: ignore[arg-type]
        )
    elif kind in {"sinwaveguide", "sin_waveguide"}:
        values = [
            _finite_number(params.get(key))
            for key in ("length", "width", "height", "period", "amplitude")
        ]
        if any(value is None for value in values):
            raise ValueError("SinWaveguide geometry requires finite dimensions.")
        optional_kwargs: list[str] = []
        for opt_key in ("phase", "z0"):
            raw_opt = params.get(opt_key)
            if raw_opt is not None:
                opt_val = _finite_number(raw_opt)
                if opt_val is None:
                    raise ValueError(f"SinWaveguide geometry requires finite {opt_key}.")
                if opt_val != 0.0:
                    optional_kwargs.append(f"{opt_key}={_py_float_roundtrip(opt_val)}")
        opt_suffix = f", {', '.join(optional_kwargs)}" if optional_kwargs else ""
        expression = (
            f"fm.SinWaveguide({_py_float_roundtrip(values[0])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[1])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[2])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[3])}, "  # type: ignore[arg-type]
            f"{_py_float_roundtrip(values[4])}{opt_suffix})"  # type: ignore[arg-type]
        )
    elif kind in {
        "cpw",
        "cpwantennalayout",
        "cpw_antenna_layout",
        "microstrip",
        "microstripantennalayout",
        "microstrip_antenna_layout",
        "meander",
        "meanderantennalayout",
        "meander_antenna_layout",
        "inductive_loop",
        "inductivelooplayout",
        "inductive_loop_layout",
        "piecewise_3d_path",
        "piecewisepath3dlayout",
        "piecewise_path_3d_layout",
    }:
        expression = _render_antenna_layout_expr(
            str(params.get("kind") or raw_kind),
            params,
            name=str(explicit_name or entry.get("geometry_name") or entry.get("name") or "antenna"),
        )
    elif kind in {"importedgeometry", "imported_geometry"}:
        source = params.get("source")
        if not isinstance(source, str) or not source:
            raise ValueError("ImportedGeometry requires a source path.")
        kwargs = {"source": source}
        for key in ("scale", "units", "volume", "name"):
            if params.get(key) is not None:
                kwargs[key] = params[key]
        expression = f"fm.ImportedGeometry({_python_keyword_args(kwargs)})"
    elif kind == "translate":
        base = params.get("child") if isinstance(params.get("child"), Mapping) else params.get("base")
        offsets = _translate_geometry_offsets(params)
        if not isinstance(base, Mapping) or offsets is None:
            raise ValueError("Translate geometry requires a child/base and three finite coordinates.")
        node_offset, owner_offset = offsets
        expression = _render_translate_suffix(
            _render_shape_expression(base), node_offset, name=explicit_name
        )
        if owner_offset is not None and any(value != 0.0 for value in owner_offset):
            expression = _render_translate_suffix(expression, owner_offset)
        return expression
    elif kind == "transform":
        child = params.get("child") if isinstance(params.get("child"), Mapping) else params.get("base")
        if not isinstance(child, Mapping):
            raise ValueError("Transform geometry requires a 'child' geometry.")
        transform_payload = (
            params["transform"]
            if isinstance(params.get("transform"), Mapping)
            else params
        )
        return _render_transform_dict_suffix(
            f"({_render_shape_expression(child)})",
            transform_payload,
            name=explicit_name,
        )
    elif kind in {"sliceplane", "slice_plane"}:
        child = params.get("child") if isinstance(params.get("child"), Mapping) else params.get("base")
        raw_origin = (
            params.get("plane_origin_m")
            if params.get("plane_origin_m") is not None
            else params.get("plane_origin")
        )
        origin = _scene_float_sequence(raw_origin, count=3) if raw_origin is not None else (0.0, 0.0, 0.0)
        normal = _scene_float_sequence(params.get("plane_normal"), count=3)
        keep_side = str(params.get("keep_side") or "positive").strip().lower()
        if not isinstance(child, Mapping) or origin is None or normal is None:
            raise ValueError("SlicePlane geometry requires child, plane_origin, and plane_normal.")
        expression = (
            f"({_render_shape_expression(child)}).slice_plane("
            f"origin=({_py_float_roundtrip(origin[0])}, {_py_float_roundtrip(origin[1])}, {_py_float_roundtrip(origin[2])}), "
            f"normal=({_py_float_roundtrip(normal[0])}, {_py_float_roundtrip(normal[1])}, {_py_float_roundtrip(normal[2])}), "
            f"keep={_py_repr(keep_side)}{name_kw})"
        )
    elif kind in {"array3d", "array_3d"}:
        child = params.get("child") if isinstance(params.get("child"), Mapping) else params.get("base")
        if not isinstance(child, Mapping):
            raise ValueError("Array3D geometry requires a 'child' geometry.")
        child_expr = _render_shape_expression(child)
        child_transform = params.get("child_transform")
        if isinstance(child_transform, Mapping):
            child_expr = _render_transform_dict_suffix(child_expr, child_transform)
        expression = _render_array3d_suffix(
            child_expr,
            params.get("axes"),
            merge_overlapping=bool(params.get("merge_overlapping", False)),
            name=explicit_name,
        )
    elif csg_op is not None:
        raw_operands = params.get("operands")
        if isinstance(raw_operands, list):
            active_exprs: list[str] = []
            for raw_operand in raw_operands:
                if not isinstance(raw_operand, Mapping):
                    raise ValueError(f"{raw_kind} operand must be a mapping.")
                if raw_operand.get("enabled", True) is False:
                    continue
                op_geom = raw_operand.get("geometry") if isinstance(raw_operand.get("geometry"), Mapping) else raw_operand
                op_expr = _render_shape_expression(op_geom)
                op_transform = raw_operand.get("transform")
                if isinstance(op_transform, Mapping):
                    op_expr = _render_transform_dict_suffix(op_expr, op_transform)
                active_exprs.append(op_expr)
            if not active_exprs:
                raise ValueError(f"{raw_kind} geometry requires at least one enabled operand.")
            expression = _fold_fluent_csg(csg_op, active_exprs, name=explicit_name)
        else:
            if csg_op == "difference":
                operand_keys = ("base", "tool")
            elif csg_op == "xor":
                operand_keys = ("left", "right") if "left" in params or "right" in params else ("a", "b")
            else:
                operand_keys = ("a", "b")
            rendered_operands: list[str] = []
            for operand in operand_keys:
                child = params.get(operand)
                if not isinstance(child, Mapping):
                    raise ValueError(f"{raw_kind} geometry requires a '{operand}' operand.")
                rendered_operands.append(_render_shape_expression(child))
            expression = _fold_fluent_csg(csg_op, rendered_operands, name=explicit_name)
    else:
        if object_label:
            raise ValueError(
                f"SceneDocument export does not support geometry kind '{raw_kind}' for object '{object_label}'."
            )
        raise ValueError(f"SceneDocument export does not support geometry kind '{raw_kind}'.")
    if explicit_name is not None and kind in {
        "box", "cylinder", "sphere", "ellipsoid", "ellipse", "cone", "torus",
        "polygonprism", "polygon_prism", "archwaveguide", "arch_waveguide",
        "sinwaveguide", "sin_waveguide",
    }:
        expression = f"{expression[:-1]}{name_kw})"
    raw_translation = params.get("translation")
    if raw_translation is None:
        raw_translation = params.get("translate")
    if raw_translation is None:
        raw_translation = params.get("by")
    translation = _scene_float_sequence(raw_translation, count=3)
    if translation is not None and any(value != 0.0 for value in translation):
        expression += (
            f".translate(({_py_float_roundtrip(translation[0])}, "
            f"{_py_float_roundtrip(translation[1])}, "
            f"{_py_float_roundtrip(translation[2])}))"
        )
    return expression


def _render_texture_expression(magnetization: Mapping[str, object]) -> str | None:
    kind = str(magnetization.get("kind") or "").lower()
    preset_kind = str(magnetization.get("preset_kind") or "").lower()
    params = magnetization.get("preset_params")
    params = dict(params) if isinstance(params, Mapping) else {}
    if kind in {"sampled_field", "sampled"}:
        return None
    if preset_kind == "uniform":
        direction = params.get("direction")
        if not _is_vector3(direction):
            raise ValueError("Uniform magnetization requires a three-component direction.")
        return f"fm.texture.uniform({_python_literal(tuple(direction))})"
    if preset_kind in {"random", "random_seeded"}:
        seed = _non_negative_int(params.get("seed"))
        if seed is None:
            raise ValueError("Random magnetization requires a non-negative integer seed.")
        return f"fm.texture.random({seed})"
    if preset_kind:
        kwargs = {str(key): value for key, value in params.items()}
        return f"fm.texture.{preset_kind}({_python_keyword_args(kwargs)})"
    value = magnetization.get("value")
    if _is_vector3(value):
        return f"fm.texture.uniform({_python_literal(tuple(value))})"
    return None


def _render_fdm_bootstrap(
    fdm: Mapping[str, object],
    *,
    object_names_by_id: Mapping[str, str] | None = None,
) -> str:
    kwargs: dict[str, object] = {}
    default_cell = fdm.get("default_cell")
    if _is_vector3(default_cell):
        kwargs["default_cell"] = tuple(default_cell)
    per_magnet = fdm.get("per_magnet") or fdm.get("per_object_grid")
    if isinstance(per_magnet, Mapping):
        entries: list[str] = []
        for name, raw_grid in per_magnet.items():
            if isinstance(raw_grid, Mapping) and _is_vector3(raw_grid.get("cell")):
                rendered_name = (object_names_by_id or {}).get(str(name), str(name))
                entries.append(
                    f"{_python_literal(rendered_name)}: fm.FDMGrid(cell={_python_literal(tuple(raw_grid['cell']))})"
                )
        if entries:
            kwargs["per_magnet"] = "{" + ", ".join(entries) + "}"
    demag = fdm.get("demag")
    if isinstance(demag, Mapping):
        demag_kwargs = [
            f"strategy={_python_literal(demag.get('strategy', 'auto'))}",
            f"mode={_python_literal(demag.get('mode', 'auto'))}",
            f"explain={_python_literal(demag.get('explain', True))}",
        ]
        fft_backend = demag.get("fft_backend")
        if fft_backend is not None:
            demag_kwargs.append(f"fft_backend={_python_literal(fft_backend)}")
        for key in ("common_cells", "common_cells_xy", "common_cell_size"):
            value = demag.get(key)
            if value is not None:
                if not isinstance(value, (list, tuple)):
                    raise ValueError(f"fdm.demag.{key} must be a vector when present")
                demag_kwargs.append(f"{key}={_python_literal(tuple(value))}")
        kwargs["demag"] = _RawExpression(
            f"fm.FDMDemag({', '.join(demag_kwargs)})"
        )
    supported_keys = {"default_cell", "per_magnet", "per_object_grid"}
    if any(
        key not in supported_keys and fdm.get(key) not in (None, "", [], {})
        for key in fdm
    ):
        if not kwargs:
            return ""
        rendered = ", ".join(
            f"{key}={value}"
            if isinstance(value, str) and value.startswith("{")
            else f"{key}={_python_literal(value)}"
            for key, value in kwargs.items()
        )
        return f"study.fdm({rendered})"
    if _is_vector3(default_cell):
        return f"study.objects.mesh.defaults(cell_size={_python_literal(tuple(default_cell))})"
    return ""


def _render_scene_mesh_kwargs(mesh: Mapping[str, object]) -> dict[str, object]:
    allowed = {
        "cell_size",
        "maximum_element_size",
        "minimum_element_size",
        "order",
        "compute_quality",
        "per_element_quality",
        "growth_rate",
        "maximum_element_growth_rate",
    }
    result: dict[str, object] = {}
    for key in allowed:
        value = mesh.get(key)
        if key == "cell_size" and _is_vector3(value):
            result[key] = tuple(value)
        elif key in {"maximum_element_size", "minimum_element_size"}:
            numeric = _finite_number(value)
            if numeric is not None:
                result[key] = numeric
        elif key == "order":
            integer = _positive_int(value)
            if integer is not None:
                result[key] = integer
        elif key in {"compute_quality", "per_element_quality"} and isinstance(value, bool):
            result[key] = value
    return result


def _render_universe_kwargs(universe: Mapping[str, object]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key in ("mode", "center"):
        value = universe.get(key)
        if isinstance(value, str) and value.strip():
            result[key] = value
        elif key == "center" and _is_vector3(value):
            result[key] = tuple(value)
    padding = universe.get("padding")
    if _is_vector3(padding):
        result["padding"] = tuple(padding)
    size = universe.get("size")
    if _is_vector3(size):
        result["size"] = tuple(size)
    return result


def _render_universe_mesh_kwargs(mesh: Mapping[str, object], *, backend: str) -> dict[str, object]:
    if backend.lower() == "fdm":
        cell_size = mesh.get("cell_size") or mesh.get("common_cell_size")
        return {"cell_size": tuple(cell_size)} if _is_vector3(cell_size) else {}
    result: dict[str, object] = {}
    for key in ("maximum_element_size", "minimum_element_size", "growth_rate"):
        numeric = _finite_number(mesh.get(key))
        if numeric is not None:
            result[key] = numeric
    result.update(_universe_feature_refinement_kwargs(mesh))
    return result


def _universe_feature_refinement_kwargs(universe: Mapping[str, object]) -> dict[str, float]:
    """Air curvature / narrow-gap controls of note 0107 as ``study.universe.mesh`` kwargs."""
    result: dict[str, float] = {}
    for key in ("curvature_factor", "narrow_region_resolution"):
        numeric = _finite_number(universe.get(f"airbox_{key}"))
        if numeric is None:
            numeric = _finite_number(universe.get(key))
        if numeric is not None:
            result[key] = numeric
    return result


def _python_keyword_args(values: Mapping[str, object]) -> str:
    return ", ".join(f"{key}={_python_literal(value)}" for key, value in values.items())


class _RawExpression:
    """Python source that ``_python_literal`` must emit verbatim."""

    def __init__(self, source: str) -> None:
        self._source = source

    def __repr__(self) -> str:
        return self._source


def _python_literal(value: object) -> str:
    if isinstance(value, tuple):
        return "(" + ", ".join(_python_literal(item) for item in value) + ("," if len(value) == 1 else "") + ")"
    if isinstance(value, list):
        return "[" + ", ".join(_python_literal(item) for item in value) + "]"
    return repr(value)


def _execution_profile_values(
    source: Mapping[str, object],
    *,
    context: str,
) -> tuple[ExecutionProfile | None, list[ExecutionRequestLayer]]:
    if "execution_profile" not in source:
        if "execution_layers" not in source:
            return None, []
        layers = source["execution_layers"]
        if not isinstance(layers, list):
            raise ValueError(f"{context}.execution_layers must be a list")
        if layers:
            raise ValueError(f"{context}.execution_layers requires execution_profile")
        return None, []

    profile = ExecutionProfile.from_ir(source["execution_profile"])
    raw_layers = source.get("execution_layers", [])
    if not isinstance(raw_layers, list):
        raise ValueError(f"{context}.execution_layers must be a list")
    return profile, [ExecutionRequestLayer.from_ir(layer) for layer in raw_layers]


def _compute_resources_values(
    source: Mapping[str, object],
    *,
    context: str,
) -> ComputeResources | None:
    if "compute_resources" not in source:
        return None
    value = source["compute_resources"]
    if not isinstance(value, Mapping):
        raise ValueError(f"{context}.compute_resources must be an object")
    return ComputeResources.from_ir(value)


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


def _finite_number(value: object) -> float | None:
    if isinstance(value, bool):
        return None
    try:
        numeric = float(value) if value is not None and value != "" else None
    except (TypeError, ValueError):
        return None
    return numeric if numeric is not None and math.isfinite(numeric) else None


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


def _first_relax_stage(loaded: LoadedProblem) -> Relaxation | None:
    for stage in loaded.stages:
        if isinstance(stage.problem.study, Relaxation):
            return stage.problem.study
    if isinstance(loaded.problem.study, Relaxation):
        return loaded.problem.study
    return None


def _builder_stage_sequence(loaded: LoadedProblem) -> tuple[LoadedStage, ...]:
    if loaded.stages:
        return loaded.stages
    if loaded.entrypoint_kind == "flat_workspace":
        return ()
    return (
        LoadedStage(
            problem=loaded.problem,
            entrypoint_kind=loaded.entrypoint_kind,
            default_until_seconds=loaded.default_until_seconds,
        ),
    )


def export_study_pipeline_document(loaded: LoadedProblem) -> dict[str, object] | None:
    authored = loaded.problem.runtime_metadata.get("study_pipeline")
    if isinstance(authored, dict):
        return copy.deepcopy(authored)
    stages = _builder_stage_sequence(loaded)
    if not stages:
        return None
    base_problem = _builder_base_problem(loaded)
    base_damping = _object_damping(base_problem)
    base_field = _problem_external_field(base_problem)
    return {
        "version": (
            "study_pipeline.v2"
            if any(stage.magnetization_assignments for stage in stages)
            else "study_pipeline.v1"
        ),
        "nodes": [
            _export_study_pipeline_node(stage, index=index, base_damping=base_damping, base_field=base_field)
            for index, stage in enumerate(stages)
        ],
    }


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


def _has_captured_uniform_field(stage: LoadedStage) -> bool:
    return stage.action is None and isinstance(stage.problem.study, (TimeEvolution, Relaxation))


def _export_stage_draft_with_identity(
    stage: LoadedStage, base_damping: Mapping[str, float], base_field: list[float] | None,
) -> dict[str, object]:
    payload = _export_stage_draft(stage)
    payload.update(copy_execution_intent(stage.problem.runtime_metadata))
    if _has_captured_uniform_field(stage):
        field = _problem_external_field(stage.problem)
        if field != base_field:
            payload["external_field"] = field
    damping = _run_damping(stage, base_damping)
    if damping:
        payload["gilbert_damping_by_object"] = damping
    if stage.stage_id is not None:
        payload["stage_id"] = stage.stage_id
    if stage.output_every_seconds is not None:
        payload["output_every_seconds"] = stage.output_every_seconds
    if stage.table_autosave is not None:
        payload["table_autosave"] = stage.table_autosave.to_ir()
    if stage.magnetization_assignments:
        payload["magnetization_assignments"] = {
            "schema_version": "fullmag.magnetization-assignments.v1",
            "assignments": [
                {
                    "object_id": assignment.object_id,
                    "region_id": assignment.region_id,
                    "initializer": (
                        assignment.initializer.to_ir()
                        if assignment.initializer is not None else None
                    ),
                }
                for assignment in stage.magnetization_assignments
            ],
        }
    return payload


def _export_study_pipeline_node(
    stage: LoadedStage, *, index: int, base_damping: Mapping[str, float],
    base_field: list[float] | None,
) -> dict[str, object]:
    draft = _export_stage_draft_with_identity(stage, base_damping, base_field)
    stage_kind = _infer_pipeline_stage_kind(draft)
    if stage_kind == "antenna_field_solve":
        definition = cast(dict[str, object], draft["definition"])
        # The executor resolves the definition from the canonical problem model.
        draft = {
            **copy_execution_intent(stage.problem.runtime_metadata),
            "kind": "antenna_field_solve",
            "entrypoint_kind": stage.entrypoint_kind,
            "stage_id": definition["id"],
            "port_mode_ids": copy.deepcopy(definition["port_mode_ids"]),
        }
    return {
        "id": stage.stage_id or f"stage_{index + 1}_{stage_kind}",
        "label": _study_pipeline_stage_label(draft, stage_kind=stage_kind, index=index),
        "enabled": True,
        "source": "script_imported",
        "node_kind": "primitive",
        "stage_kind": stage_kind,
        "payload": draft,
    }


def _infer_pipeline_stage_kind(stage_draft: dict[str, object]) -> str:
    kind = str(stage_draft.get("kind") or "").strip().lower()
    if kind in {
        "save_state",
        "load_state",
        "set_transport_current",
        "set_spin_torque_enabled",
        "export",
        "change_device",
        "add_field_drive",
        "add_mask_field_drive",
        "update_mask_field_drive",
        "antenna_field_solve",
        "antenna_source_spectrum",
        "add_solved_antenna_drive",
        "remove_field_drive",
        "table_autosave",
        "autosave",
        "fft_response",
    }:
        return kind
    entrypoint = str(stage_draft.get("entrypoint_kind") or "").strip().lower()
    if entrypoint == "relax" or "relax" in kind:
        return "relax"
    if entrypoint == "frequency_response" or "frequency_response" in kind:
        return "frequency_response"
    if entrypoint == "eigenmodes" or "eigen" in kind:
        return "eigenmodes"
    if entrypoint == "flat_hysteresis" or "hysteresis" in kind:
        return "hysteresis"
    if entrypoint == "run" or "run" in kind:
        return "run"
    return "run"


def _study_pipeline_stage_label(
    stage_draft: dict[str, object],
    *,
    stage_kind: str,
    index: int,
) -> str:
    original_kind = str(stage_draft.get("kind") or "").strip()
    if original_kind and original_kind.lower() != stage_kind:
        return f"Imported {index + 1} · {original_kind}"
    kind_label = {
        "add_field_drive": "Add Antenna",
        "add_mask_field_drive": "Add Antenna",
        "update_mask_field_drive": "Update Antenna",
        "antenna_field_solve": "Antenna Field Solve",
        "antenna_source_spectrum": "Antenna Source Spectrum",
        "add_solved_antenna_drive": "Add Solved Antenna Drive",
        "autosave": "Autosave",
        "change_device": "Change Device",
        "eigenmodes": "Eigenmodes",
        "export": "Export",
        "fft_response": "FFT Response",
        "frequency_response": "Frequency Response",
        "hysteresis": "Hysteresis",
        "load_state": "Load State",
        "relax": "Relax",
        "remove_field_drive": "Remove Antenna",
        "run": "Run",
        "save_state": "Save State",
        "set_spin_torque_enabled": "Set Spin Torque",
        "set_transport_current": "Set Transport Current",
        "table_autosave": "Table Autosave",
    }.get(stage_kind, stage_kind.replace("_", " ").title())
    return f"{kind_label} {index + 1}"


def _export_stage_draft(stage: LoadedStage) -> dict[str, object]:
    action = stage.action if isinstance(stage.action, dict) else None
    if action is not None:
        action_kind = str(action.get("kind") or "").strip().lower()
        if action_kind == "save_state":
            return {
                "kind": "save_state",
                "entrypoint_kind": stage.entrypoint_kind,
                "artifact_name": str(action.get("artifact_name") or "state_snapshot"),
                "format": _text_value(action.get("format")),
                "dataset": _text_value(action.get("dataset")),
            }
        if action_kind == "load_state":
            return {
                "kind": "load_state",
                "entrypoint_kind": stage.entrypoint_kind,
                "artifact_name": _text_value(action.get("artifact_name")),
                "state_path": _text_value(action.get("state_path")),
                "format": _text_value(action.get("format")),
                "dataset": _text_value(action.get("dataset")),
                "sample_index": _text_value(action.get("sample_index")),
            }
        if action_kind == "set_transport_current":
            module_id = _text_value(action.get("module_id"))
            values = action.get("terminal_outward_current_density_Apm2")
            if not module_id or not isinstance(values, dict):
                raise TypeError(
                    "set_transport_current action requires module_id and terminal current mapping"
                )
            return {
                "kind": "set_transport_current",
                "entrypoint_kind": stage.entrypoint_kind,
                "module_id": module_id,
                "terminal_outward_current_density_Apm2": copy.deepcopy(values),
            }
        if action_kind == "set_spin_torque_enabled":
            module_id = _text_value(action.get("module_id"))
            enabled = action.get("enabled")
            if not module_id or not isinstance(enabled, bool):
                raise TypeError(
                    "set_spin_torque_enabled action requires module_id and bool enabled"
                )
            return {
                "kind": "set_spin_torque_enabled",
                "entrypoint_kind": stage.entrypoint_kind,
                "module_id": module_id,
                "enabled": enabled,
            }
        if action_kind == "export":
            return {
                "kind": "export",
                "entrypoint_kind": stage.entrypoint_kind,
                "artifact_name": _text_value(action.get("artifact_name")),
                "quantity": _text_value(action.get("quantity")) or "magnetization",
                "format": _text_value(action.get("format")) or "json",
                "dataset": _text_value(action.get("dataset")),
            }
        if action_kind == "change_device":
            return {
                "kind": "change_device",
                "entrypoint_kind": stage.entrypoint_kind,
                "device": _text_value(action.get("device")) or "auto",
            }
        if action_kind == "add_field_drive":
            drive = action.get("drive")
            if isinstance(drive, RegionalFieldDrive):
                drive_payload: object = drive.to_ir()
            elif isinstance(drive, dict):
                drive_payload = drive
            else:
                raise TypeError("add_field_drive action requires a RegionalFieldDrive")
            return {
                "kind": "add_field_drive",
                "entrypoint_kind": stage.entrypoint_kind,
                "drive": drive_payload,
            }
        if action_kind == "add_mask_field_drive":
            return {
                "kind": "add_mask_field_drive",
                "entrypoint_kind": stage.entrypoint_kind,
                "drive": copy.deepcopy(_staged_mask_payloads([action])[0]),
            }
        if action_kind == "update_mask_field_drive":
            drive_id = _text_value(action.get("drive_id"))
            if not drive_id:
                raise TypeError("update_mask_field_drive action requires drive_id")
            return {
                "kind": "update_mask_field_drive",
                "entrypoint_kind": stage.entrypoint_kind,
                "drive_id": drive_id,
                "term": action.get("term"),
                "mask_parameters": dict(_normalize_mapping(action.get("mask_parameters"))),
                "time_parameters": dict(_normalize_mapping(action.get("time_parameters"))),
            }
        if action_kind == "antenna_field_solve":
            definition = action.get("definition")
            if not isinstance(definition, dict):
                raise TypeError(
                    "antenna_field_solve action requires a serialized field-solve definition"
                )
            return {
                "kind": "antenna_field_solve",
                "entrypoint_kind": stage.entrypoint_kind,
                "definition": copy.deepcopy(definition),
            }
        if action_kind == "antenna_source_spectrum":
            request = action.get("request")
            if not isinstance(request, dict):
                raise TypeError("antenna_source_spectrum action requires a serialized request")
            return {
                "kind": "antenna_source_spectrum",
                "entrypoint_kind": stage.entrypoint_kind,
                "request": copy.deepcopy(request),
            }
        if action_kind == "add_solved_antenna_drive":
            projection = action.get("projection")
            drive = action.get("drive")
            if not isinstance(projection, dict) or not isinstance(drive, dict):
                raise TypeError("add_solved_antenna_drive requires projection and drive")
            return {
                "kind": "add_solved_antenna_drive",
                "entrypoint_kind": stage.entrypoint_kind,
                "projection": copy.deepcopy(projection),
                "drive": copy.deepcopy(drive),
            }
        if action_kind == "remove_field_drive":
            drive_id = _text_value(action.get("drive_id"))
            if not drive_id:
                raise TypeError("remove_field_drive action requires drive_id")
            return {
                "kind": "remove_field_drive",
                "entrypoint_kind": stage.entrypoint_kind,
                "drive_id": drive_id,
            }
        if action_kind == "table_autosave":
            return {
                "kind": "table_autosave",
                "entrypoint_kind": stage.entrypoint_kind,
                "enabled": bool(action.get("enabled", True)),
                "table_autosave": copy.deepcopy(action.get("table_autosave")),
            }
        if action_kind == "autosave":
            return {
                "kind": "autosave",
                "entrypoint_kind": stage.entrypoint_kind,
                "enabled": bool(action.get("enabled", True)),
                "quantity": _text_value(action.get("quantity")),
                "output": copy.deepcopy(action.get("output")),
            }
        if action_kind == "fft_response":
            return {
                "kind": "fft_response",
                "entrypoint_kind": stage.entrypoint_kind,
                "enabled": bool(action.get("enabled", True)),
                "request": copy.deepcopy(action.get("request")),
            }

    study = stage.problem.study
    if study is None:
        return {"kind": "unknown", "entrypoint_kind": stage.entrypoint_kind}
    if isinstance(study, Hysteresis):
        return {
            **study.to_ir(),
            "entrypoint_kind": stage.entrypoint_kind,
        }
    if isinstance(study, Relaxation):
        payload = {
            "kind": "relax",
            "entrypoint_kind": stage.entrypoint_kind,
            "until_seconds": "",
            "relax_algorithm": study.algorithm,
            "torque_tolerance": _text_number(study.torque_tolerance),
            "energy_tolerance": _text_number(study.energy_tolerance),
            "max_steps": str(study.max_steps) if study.max_steps is not None else "",
        }
        if stage.table_autosave is not None:
            payload["table_autosave"] = stage.table_autosave.to_ir()
        if stage.autosave is not None:
            payload["autosave"] = stage.autosave.to_ir()
        if study.mechanics is not None:
            payload["mechanics"] = study.mechanics
            payload["elastic_rtol"] = study.elastic_rtol
        if study.mechanical_solver != "auto":
            payload["mechanical_solver"] = study.mechanical_solver
        if study.dynamics is not None:
            payload.update(
                {
                    "integrator": study.dynamics.integrator,
                    "fixed_timestep": _text_number(study.dynamics.fixed_timestep),
                    "adaptive_timestep": _stage_adaptive_timestep_draft(
                        study.dynamics.adaptive_timestep
                    ),
                    "demag_interval_s": _text_number(
                        study.dynamics.field_refresh.demag_interval_s
                        if study.dynamics.field_refresh is not None
                        else None
                    ),
                    "max_relaxation_time_s": _text_number(
                        study.stop.max_relaxation_time_s
                    ),
                }
            )
        return payload
    dynamics = study.dynamics
    if isinstance(study, Eigenmodes):
        solver_policy = study.solver_policy
        return {
            "kind": "eigenmodes",
            "entrypoint_kind": stage.entrypoint_kind,
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "until_seconds": "",
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            "eigen_count": str(study.count),
            "eigen_target": study.target,
            "eigen_target_frequency": _text_number(study.target_frequency),
            "eigen_frequency_min": _text_number(study.frequency_min),
            "eigen_frequency_max": _text_number(study.frequency_max),
            "eigen_operator": study.operator,
            "eigen_include_demag": study.include_demag,
            "eigen_equilibrium_source": study.equilibrium_source,
            "eigen_equilibrium_artifact": _text_value(study.equilibrium_artifact),
            "eigen_normalization": study.normalization,
            "eigen_damping_policy": study.damping_policy,
            "eigen_k_vector": ",".join(str(component) for component in study.k_vector) if study.k_vector is not None else "",
            "eigen_k_path": _text_k_path(study.k_sampling),
            "eigen_spin_wave_bc": _spin_wave_bc_kind(study.spin_wave_bc),
            "eigen_spin_wave_bc_config": _spin_wave_bc_config(study.spin_wave_bc),
            "eigen_magnetostatic_bc": study.magnetostatic_bc,
            "eigen_solver_rtol": _text_number(
                solver_policy.residual_tolerance if solver_policy is not None else None
            ),
            "eigen_solver_max_outer_iterations": (
                str(solver_policy.max_outer_iterations)
                if solver_policy is not None
                and solver_policy.max_outer_iterations is not None
                else ""
            ),
            "eigen_solver_max_linear_iterations": (
                str(solver_policy.max_linear_iterations)
                if solver_policy is not None
                and solver_policy.max_linear_iterations is not None
                else ""
            ),
            **(
                {"eigen_include_mechanics": True}
                if study.include_mechanics
                else {}
            ),
            **(
                {"eigen_equilibrium_mechanics": study.equilibrium_mechanics.to_ir()}
                if study.equilibrium_mechanics is not None
                else {}
            ),
            **(
                {"eigen_mechanical_damping_policy": study.mechanical_damping_policy}
                if study.mechanical_damping_policy is not None
                else {}
            ),
        }
    if isinstance(study, FrequencyResponse):
        return {
            "kind": "frequency_response",
            "entrypoint_kind": stage.entrypoint_kind,
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "until_seconds": "",
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            "frequency_values_hz": ",".join(str(freq) for freq in study.frequencies_hz),
            "frequency_excitation_field_au_per_m": ",".join(str(component) for component in study.excitation_field_au_per_m),
            "frequency_excitation_phase_rad": _text_number(study.excitation_phase_rad),
            "frequency_include_demag": study.include_demag,
            "frequency_equilibrium_source": study.equilibrium_source,
            "frequency_equilibrium_artifact": _text_value(study.equilibrium_artifact),
            "frequency_normalization": study.normalization,
            "frequency_damping_policy": study.damping_policy,
            "frequency_k_vector": ",".join(str(component) for component in study.k_vector) if study.k_vector is not None else "",
            "frequency_spin_wave_bc": _spin_wave_bc_kind(study.spin_wave_bc),
            "frequency_spin_wave_bc_config": _spin_wave_bc_config(study.spin_wave_bc),
            "frequency_magnetostatic_bc": study.magnetostatic_bc,
            "frequency_solver_method": (
                study.solver_policy.method
                if study.solver_policy is not None
                and study.solver_policy.method is not None
                else ""
            ),
            "frequency_solver_preconditioner": (
                study.solver_policy.preconditioner
                if study.solver_policy is not None
                and study.solver_policy.preconditioner is not None
                else ""
            ),
            "frequency_solver_rtol": _text_number(
                study.solver_policy.rtol if study.solver_policy is not None else None
            ),
            "frequency_solver_max_iterations": (
                str(study.solver_policy.max_iterations)
                if study.solver_policy is not None
                and study.solver_policy.max_iterations is not None
                else ""
            ),
            "frequency_solver_restart_iterations": (
                str(study.solver_policy.restart_iterations)
                if study.solver_policy is not None
                and study.solver_policy.restart_iterations is not None
                else ""
            ),
            **(
                {"frequency_include_mechanics": True}
                if study.include_mechanics
                else {}
            ),
            **(
                {"frequency_equilibrium_mechanics": study.equilibrium_mechanics.to_ir()}
                if study.equilibrium_mechanics is not None
                else {}
            ),
            **(
                {"frequency_mechanical_damping_policy": study.mechanical_damping_policy}
                if study.mechanical_damping_policy is not None
                else {}
            ),
        }
    payload = {
        "kind": "run",
        "entrypoint_kind": stage.entrypoint_kind,
        "integrator": dynamics.integrator,
        "fixed_timestep": _text_number(dynamics.fixed_timestep),
        "adaptive_timestep": (
            dynamics.adaptive_timestep.to_ir()
            if dynamics.adaptive_timestep is not None else None
        ),
        "demag_interval_s": _text_number(
            dynamics.field_refresh.demag_interval_s
            if dynamics.field_refresh is not None
            else None
        ),
        "until_seconds": _text_number(stage.default_until_seconds),
        "relax_algorithm": "",
        "torque_tolerance": "",
        "energy_tolerance": "",
        "max_steps": "",
        "sampling": study.to_ir()["sampling"],
        "spin_wave_response": _normalize_mapping(
            stage.problem.runtime_metadata.get("spin_wave_response")
        )
        or None,
    }
    if stage.autosave is not None:
        payload["autosave"] = stage.autosave.to_ir()
    if study.mechanics is not None:
        payload["mechanics"] = study.mechanics
        if study.mechanics == "quasistatic":
            payload["elastic_rtol"] = study.elastic_rtol
    if study.mechanical_scheme != "auto":
        payload["mechanical_scheme"] = study.mechanical_scheme
    if study.mechanical_solver != "auto":
        payload["mechanical_solver"] = study.mechanical_solver
    if study.mechanical_dt is not None:
        payload["mechanical_dt"] = study.mechanical_dt
    return payload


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
        from fullmag.runtime.scene_document import _scene_pbc_from_ir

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
                    f"cell_size={_py_tuple3(fdm.default_cell)})"
                )
            if fdm.demag is not None and fdm.demag.common_cell_size is not None:
                lines.append(
                    "study.universe.mesh("
                    f"cell_size={_py_tuple3(fdm.demag.common_cell_size)})"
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
                fdm_kwargs.append(f"default_cell={_py_tuple3(fdm.default_cell)}")
            if fdm.per_magnet:
                per_magnet = ", ".join(
                    f"{_py_repr(name)}: fm.FDMGrid(cell={_py_tuple3(grid.cell)})"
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
                f"{_surface_call(surface, 'cell')}({_py_number(fdm.default_cell[0])}, {_py_number(fdm.default_cell[1])}, {_py_number(fdm.default_cell[2])})"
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
                universe_kwargs.append(f"size={_py_tuple3(size)}")
            center = _optional_vec3(universe.get("center"))
            if center is not None:
                universe_kwargs.append(f"center={_py_tuple3(center)}")
            padding = _optional_vec3(universe.get("padding"))
            if padding is not None:
                universe_kwargs.append(f"padding={_py_tuple3(padding)}")
            airbox_hmax = universe.get("airbox_hmax")
            airbox_hmin = universe.get("airbox_hmin")
            airbox_growth_rate = universe.get("airbox_growth_rate")
            airbox_grading = universe.get("airbox_grading")
            lines.append(f"{_surface_call(surface, 'universe')}({', '.join(universe_kwargs)})")
            universe_mesh_kwargs: list[str] = []
            if airbox_hmax is not None:
                universe_mesh_kwargs.append(
                    f"maximum_element_size={_py_number(float(airbox_hmax))}"
                )  # type: ignore[arg-type]
            if airbox_hmin is not None:
                universe_mesh_kwargs.append(
                    f"minimum_element_size={_py_number(float(airbox_hmin))}"
                )  # type: ignore[arg-type]
            if airbox_growth_rate is not None:
                universe_mesh_kwargs.append(
                    f"growth_rate={_py_number(float(airbox_growth_rate))}"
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
        f"gpu_strategy={_py_repr(policy.gpu_strategy)})"
    )


def _validate_fem_bb_preconditioner(value: object) -> str | None:
    if value is not None and (not isinstance(value, str) or value not in ("auto", "none", "exchange_mass")):
        raise ValueError("fem_bb_preconditioner must be auto, none, or exchange_mass")
    return value


def _export_fem_bb_preconditioner(problem: Problem) -> str | None:
    fem = problem.discretization.fem if problem.discretization is not None else None
    return fem.gpu_bb_preconditioner if isinstance(fem, FEM) else None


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


def _render_visualization_hint_kwargs(hint: dict[str, object]) -> str:
    """Render kwargs string for a visualization hint dict."""
    parts: list[str] = []
    if "show" in hint:
        parts.append(f"show={_py_literal(hint['show'])}")
    if "mode" in hint and isinstance(hint["mode"], str) and hint["mode"].strip():
        parts.append(f"mode={_py_repr(hint['mode'])}")
    if (
        "active_quantity_id" in hint
        and isinstance(hint["active_quantity_id"], str)
        and hint["active_quantity_id"].strip()
    ):
        parts.append(
            f"active_quantity_id={_py_repr(hint['active_quantity_id'])}"
        )
    return ", ".join(parts)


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


def _render_geometry_visualization_hints(
    problem: "Problem",
    magnet_vars: dict[str, str],
    runtime_metadata: dict[str, object],
) -> list[str]:
    """Render per-geometry and airbox visualization hints after geometry block."""
    lines: list[str] = []
    visualization_hint = _normalize_mapping(runtime_metadata.get("visualization_hint"))
    if not visualization_hint:
        return lines
    geometry_hints = _normalize_mapping(visualization_hint.get("geometry_hints"))
    if not geometry_hints:
        return lines
    for geom_name, raw_hint in geometry_hints.items():
        hint = _normalize_mapping(raw_hint)
        if not hint:
            continue
        var_name = magnet_vars.get(geom_name)
        if not var_name:
            continue
        kwargs_str = _render_visualization_hint_kwargs(hint)
        if kwargs_str:
            lines.append(f"{var_name}.visualization({kwargs_str})")
    return lines


def _render_geometry_and_materials(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        fdm = _fdm_from_overrides(problem, overrides)
        return _render_geometries_from_override(
            geometries_override,
            magnet_vars=magnet_vars,
            source_root=source_root,
            overrides=overrides,
            surface=surface,
            fdm=fdm,
        )

    initial_state_override = _normalize_mapping(overrides.get("initial_state"))
    fdm = _fdm_from_overrides(problem, overrides)
    canonical_fdm = (
        surface == "study"
        and isinstance(fdm, FDM)
        and _uses_canonical_fdm_mesh_authoring(fdm)
    )
    lines = ["# Geometry & Material"]
    for magnet in problem.magnets:
        var_name = magnet_vars[magnet.name]
        object_id_arg = (
            f", object_id={_py_repr(magnet.object_id)}"
            if magnet.object_id is not None
            else ""
        )
        geometry_key = magnet.geometry.geometry_name
        geometry_key_arg = (
            f", geometry_name={_py_repr(geometry_key)}"
            if geometry_key != f"{magnet.name}_geom"
            else ""
        )
        lines.append(
            f"{var_name} = {_surface_call(surface, 'geometry')}({_render_geometry_expr(magnet.geometry, magnet_name=magnet.name, source_root=source_root)}, name={_py_repr(magnet.name)}{object_id_arg}{geometry_key_arg})"
        )
        if canonical_fdm and fdm is not None and fdm.per_magnet:
            grid = fdm.per_magnet.get(magnet.name)
            if grid is not None:
                lines.append(f"{var_name}.mesh(cell_size={_py_tuple3(grid.cell)})")
        if magnet.region is not None and magnet.region.name != magnet.name:
            lines.append(f"{var_name}.region_name = {_py_repr(magnet.region.name)}")
        lines.append(f"{var_name}.Ms = {_py_float_roundtrip(magnet.material.Ms)}")
        lines.append(f"{var_name}.Aex = {_py_float_roundtrip(magnet.material.A)}")
        lines.append(f"{var_name}.alpha = {_py_float_roundtrip(magnet.material.alpha)}")
        lines.extend(
            _render_absorbing_boundary(
                var_name,
                magnet.absorbing_boundary.to_ir()
                if magnet.absorbing_boundary is not None
                else None,
            )
        )
        if magnet.material.Ku1 is not None:
            lines.append(f"{var_name}.Ku1 = {_py_float_roundtrip(magnet.material.Ku1)}")
        if magnet.material.Ku2 is not None:
            lines.append(f"{var_name}.Ku2 = {_py_float_roundtrip(magnet.material.Ku2)}")
        if magnet.material.anisU is not None:
            lines.append(
                f"{var_name}.anisU = ({_py_float_roundtrip(magnet.material.anisU[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisU[1])}, {_py_float_roundtrip(magnet.material.anisU[2])})"
            )
        if magnet.material.Kc1 is not None:
            lines.append(f"{var_name}.Kc1 = {_py_float_roundtrip(magnet.material.Kc1)}")
        if magnet.material.Kc2 is not None:
            lines.append(f"{var_name}.Kc2 = {_py_float_roundtrip(magnet.material.Kc2)}")
        if magnet.material.Kc3 is not None:
            lines.append(f"{var_name}.Kc3 = {_py_float_roundtrip(magnet.material.Kc3)}")
        if magnet.material.anisC1 is not None:
            lines.append(
                f"{var_name}.anisC1 = ({_py_float_roundtrip(magnet.material.anisC1[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisC1[1])}, {_py_float_roundtrip(magnet.material.anisC1[2])})"
            )
        if magnet.material.anisC2 is not None:
            lines.append(
                f"{var_name}.anisC2 = ({_py_float_roundtrip(magnet.material.anisC2[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisC2[1])}, {_py_float_roundtrip(magnet.material.anisC2[2])})"
            )
        rendered_initial_override = _render_initial_state_override(
            initial_state_override,
            magnet_name=magnet.name,
            magnet_var=var_name,
            source_root=source_root,
        )
        if rendered_initial_override is not None:
            lines.extend(rendered_initial_override)
        elif magnet.m0 is not None:
            rendered_initial = _render_initial_magnetization(
                magnet.m0,
                magnet_var=var_name,
                source_root=source_root,
            )
            if isinstance(rendered_initial, list):
                lines.extend(rendered_initial)
            else:
                lines.append(rendered_initial)
        dmi = _magnet_dmi(problem, magnet, "Dind", InterfacialDMI)
        if dmi is not None:
            lines.append(f"{var_name}.Dind = {_py_float_roundtrip(dmi)}")
            dmi_normal = _magnet_interfacial_dmi_normal(problem)
            if dmi_normal is not None and not _is_default_z_normal(dmi_normal):
                lines.append(
                    f"{var_name}.dmi_interface_normal = ({_py_float_roundtrip(dmi_normal[0])}, "
                    f"{_py_float_roundtrip(dmi_normal[1])}, {_py_float_roundtrip(dmi_normal[2])})"
                )
        bulk_dmi = _magnet_dmi(problem, magnet, "Dbulk", BulkDMI)
        if bulk_dmi is not None:
            lines.append(f"{var_name}.Dbulk = {_py_float_roundtrip(bulk_dmi)}")
        lines.append("")
    for geometry in problem.auxiliary_geometries:
        role = problem.auxiliary_geometry_roles.get(geometry.geometry_name, "antenna")
        object_id = problem.auxiliary_geometry_object_ids.get(
            geometry.geometry_name, geometry.geometry_name
        )
        if role == "antenna":
            constructor = "antenna_object"
            type_suffix = ""
        elif role == "solid":
            constructor = "solid"
            type_suffix = ""
        else:
            constructor = "geometry_object"
            type_suffix = f", type={_py_repr(role)}"
        lines.append(
            f"{_safe_identifier(geometry.geometry_name)} = {_surface_call(surface, constructor)}({_render_geometry_expr(geometry, magnet_name=geometry.geometry_name, source_root=source_root)}, name={_py_repr(problem.auxiliary_geometry_names.get(geometry.geometry_name, geometry.geometry_name))}{type_suffix}, object_id={_py_repr(object_id)}, geometry_name={_py_repr(geometry.geometry_name)})"
        )
        lines.append("")
    if lines[-1] == "":
        lines.pop()
    return lines


def _render_region_owned_authoring(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    function_names: set[str] | None = None,
) -> tuple[list[str], dict[tuple[str, str], str]]:
    """Regions and material fields. The names of the ``def`` lines written for
    field functions are added to ``function_names``."""
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        return _render_region_owned_authoring_from_override(
            geometries_override,
            magnet_vars=magnet_vars,
            source_root=source_root,
            function_names=function_names,
        )

    lines: list[str] = []
    region_vars: dict[tuple[str, str], str] = {}
    functions = _FieldFunctionRenderer(set(magnet_vars.values()))
    for magnet in problem.magnets:
        magnet_var = magnet_vars[magnet.name]
        live_region_ids = {
            region.region_id for region in magnet.object_regions if region.region_id
        }
        for region_id in magnet.allocated_region_ids:
            if region_id not in live_region_ids:
                lines.append(f"{magnet_var}.regions.reserve_id({_py_repr(region_id)})")
        for index, region in enumerate(magnet.object_regions):
            region_var = _safe_identifier(f"{magnet.name}_{region.name}_region")
            if region_var in region_vars.values():
                region_var = f"{region_var}_{index}"
            region_vars[(magnet.object_id or magnet.name, region.region_id)] = region_var
            kwargs = [
                _py_repr(region.name),
                _render_region_shape_expr_from_payload(region.to_ir()["shape"], region_name=region.name, source_root=source_root),
            ]
            optional_kwargs: list[str] = []
            optional_kwargs.append(f"region_id={_py_repr(region.region_id)}")
            if region.frame != "object":
                optional_kwargs.append(f"frame={_py_repr(region.frame)}")
            if not region.enabled:
                optional_kwargs.append("enabled=False")
            if region.priority:
                optional_kwargs.append(f"priority={int(region.priority)}")
            if region.realization_policy != "inherit":
                optional_kwargs.append(
                    f"realization_policy={_py_repr(region.realization_policy)}"
                )
            call_args = ", ".join([*kwargs, *optional_kwargs])
            lines.append(f"{region_var} = {magnet_var}.add_region({call_args})")
            transition = getattr(region, "material_transition_spec", None)
            if transition is not None:
                transition_kwargs = _render_material_transition_kwargs(transition.to_ir())
                if transition_kwargs:
                    lines.append(
                        f"{region_var}.material_transition({', '.join(transition_kwargs)})"
                    )
            for override in region.material_overrides or []:
                field_expr = _render_material_parameter_field_expr(override.value, functions)
                lines.append(
                    f"{region_var}.set_material({_py_repr(override.parameter)}, {field_expr}, "
                    f"priority={int(override.priority)}, "
                    f"conflict_policy={_py_repr(override.conflict_policy)})"
                )
            if region.mesh_policy:
                mesh_kwargs = _render_region_mesh_policy_kwargs(region.mesh_policy)
                if mesh_kwargs:
                    lines.append(f"{region_var}.mesh({', '.join(mesh_kwargs)})")
            if region.texture_override is not None:
                texture_expr = _render_initial_magnetization_expr(
                    region.texture_override.initial_magnetization,
                    source_root=source_root,
                )
                lines.append(f"{region_var}.texture = {texture_expr}")
    for magnet in problem.magnets:
        magnet_var = magnet_vars[magnet.name]
        for assignment in magnet.material_parameter_fields:
            field_expr = _render_material_parameter_field_expr(assignment.value, functions)
            if _is_object_alpha_function(
                assignment.to_ir(), magnet_name=magnet.name
            ):
                lines.append(f"{magnet_var}.alpha = {field_expr}")
                continue
            kwargs = [
                _py_repr(assignment.parameter),
                field_expr,
                f"assignment_id={_py_repr(assignment.assignment_id)}",
            ]
            if assignment.region_id is not None:
                region_ref = region_vars.get((magnet.object_id or magnet.name, assignment.region_id))
                if region_ref is not None:
                    kwargs.append(f"region={region_ref}")
                else:
                    kwargs.append(f"region={_py_repr(assignment.region_id)}")
            if assignment.priority:
                kwargs.append(f"priority={int(assignment.priority)}")
            if assignment.conflict_policy != "error":
                kwargs.append(f"conflict_policy={_py_repr(assignment.conflict_policy)}")
            lines.append(f"{magnet_var}.set_material_field({', '.join(kwargs)})")
    return _region_owned_section(lines, functions, function_names), region_vars


def _region_owned_section(
    lines: list[str], functions: _FieldFunctionRenderer, function_names: set[str] | None
) -> list[str]:
    if function_names is not None:
        function_names.update(functions.names())
    if lines:
        return ["# Object-owned regions and material fields", *functions.def_lines, *lines]
    return []


def _is_object_alpha_function(assignment: Mapping[str, object], *, magnet_name: str) -> bool:
    """A function alpha set as ``film.alpha = fm.fields.function(...)``: the
    whole object, the assignment id of that setter, default priority and policy."""
    value = assignment.get("value")
    payload = value.to_ir() if hasattr(value, "to_ir") else value
    return (
        isinstance(payload, Mapping)
        and payload.get("kind") == "function"
        and str(assignment.get("parameter")).lower() == "alpha"
        and assignment.get("assignment_id") == f"{magnet_name}:object:alpha"
        and assignment.get("region_id") is None
        and not assignment.get("priority")
        and assignment.get("conflict_policy", "error") == "error"
    )


def _render_region_owned_authoring_from_override(
    geometries: list[object],
    *,
    magnet_vars: dict[str, str],
    source_root: Path,
    function_names: set[str] | None = None,
) -> tuple[list[str], dict[tuple[str, str], str]]:
    lines: list[str] = []
    region_vars: dict[tuple[str, str], str] = {}
    functions = _FieldFunctionRenderer(set(magnet_vars.values()))
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        magnet_name = str(g.get("name", ""))
        magnet_var = magnet_vars.get(magnet_name, "body")
        raw_regions = g.get("object_regions")
        object_regions = raw_regions if isinstance(raw_regions, list) else []
        live_region_ids = {
            str(region.get("region_id"))
            for region in object_regions
            if isinstance(region, dict) and region.get("region_id")
        }
        allocated_region_ids = g.get("allocated_region_ids")
        if isinstance(allocated_region_ids, list):
            for raw_region_id in allocated_region_ids:
                region_id = str(raw_region_id)
                if region_id not in live_region_ids:
                    lines.append(f"{magnet_var}.regions.reserve_id({_py_repr(region_id)})")
        for index, raw_region in enumerate(object_regions):
            region = _normalize_mapping(raw_region)
            region_id = str(region.get("region_id") or region.get("id") or "")
            if not region_id:
                continue
            region_name = str(region.get("name") or region_id.rsplit(":", 1)[-1])
            region_var = _safe_identifier(f"{magnet_name}_{region_name}_region")
            if region_var in region_vars.values():
                region_var = f"{region_var}_{index}"
            object_id = str(g.get("object_id") or g.get("id") or magnet_name)
            region_vars[(object_id, region_id)] = region_var
            kwargs = [
                _py_repr(region_name),
                _render_region_shape_expr_from_payload(
                    region.get("shape"),
                    region_name=region_name,
                    source_root=source_root,
                ),
            ]
            optional_kwargs = [f"region_id={_py_repr(region_id)}"]
            frame = region.get("frame")
            if isinstance(frame, str) and frame != "object":
                optional_kwargs.append(f"frame={_py_repr(frame)}")
            if region.get("enabled") is False:
                optional_kwargs.append("enabled=False")
            priority = region.get("priority")
            if priority:
                optional_kwargs.append(f"priority={int(priority)}")
            realization_policy = region.get("realization_policy")
            if isinstance(realization_policy, str) and realization_policy != "inherit":
                optional_kwargs.append(
                    f"realization_policy={_py_repr(realization_policy)}"
                )
            call_args = ", ".join([*kwargs, *optional_kwargs])
            lines.append(f"{region_var} = {magnet_var}.add_region({call_args})")
            transition = _normalize_mapping(region.get("material_transition"))
            if transition:
                transition_kwargs = _render_material_transition_kwargs(transition)
                if transition_kwargs:
                    lines.append(
                        f"{region_var}.material_transition({', '.join(transition_kwargs)})"
                    )
            material_overrides = region.get("material_overrides")
            if isinstance(material_overrides, list):
                for raw_override in material_overrides:
                    override = _normalize_mapping(raw_override)
                    field_expr = _render_material_parameter_field_expr(
                        override.get("value"), functions
                    )
                    lines.append(
                        f"{region_var}.set_material({_py_repr(str(override.get('parameter')))}, {field_expr}, "
                        f"priority={int(override.get('priority', 0))}, "
                        f"conflict_policy={_py_repr(str(override.get('conflict_policy', 'error')))})"
                    )
            mesh_policy = _normalize_mapping(region.get("mesh_policy"))
            if mesh_policy:
                mesh_kwargs = _render_region_mesh_policy_kwargs(mesh_policy)
                if mesh_kwargs:
                    lines.append(f"{region_var}.mesh({', '.join(mesh_kwargs)})")
            texture_override = _normalize_mapping(region.get("texture_override"))
            texture = texture_override.get("initial_magnetization")
            if isinstance(texture, dict):
                texture_expr = _render_initial_magnetization_expr_from_payload(
                    texture,
                    source_root=source_root,
                )
                if texture_expr is not None:
                    lines.append(f"{region_var}.texture = {texture_expr}")
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        magnet_name = str(g.get("name", ""))
        magnet_var = magnet_vars.get(magnet_name, "body")
        object_id = str(g.get("object_id") or g.get("id") or magnet_name)
        raw_assignments = g.get("material_parameter_fields")
        assignments = raw_assignments if isinstance(raw_assignments, list) else []
        for raw_assignment in assignments:
            assignment = _normalize_mapping(raw_assignment)
            field_expr = _render_material_parameter_field_expr(assignment.get("value"), functions)
            if _is_object_alpha_function(assignment, magnet_name=magnet_name):
                lines.append(f"{magnet_var}.alpha = {field_expr}")
                continue
            kwargs = [
                _py_repr(str(assignment.get("parameter"))),
                field_expr,
                f"assignment_id={_py_repr(str(assignment.get('assignment_id')))}",
            ]
            region_id = assignment.get("region_id")
            if isinstance(region_id, str) and region_id:
                region_ref = region_vars.get((object_id, region_id))
                if region_ref is not None:
                    kwargs.append(f"region={region_ref}")
                else:
                    kwargs.append(f"region={_py_repr(region_id)}")
            priority = assignment.get("priority")
            if priority:
                kwargs.append(f"priority={int(priority)}")
            conflict_policy = assignment.get("conflict_policy")
            if isinstance(conflict_policy, str) and conflict_policy != "error":
                kwargs.append(f"conflict_policy={_py_repr(conflict_policy)}")
            lines.append(f"{magnet_var}.set_material_field({', '.join(kwargs)})")
    return _region_owned_section(lines, functions, function_names), region_vars


def _render_region_shape_expr_from_payload(
    raw_shape: object,
    *,
    region_name: str,
    source_root: Path,
) -> str:
    shape = _normalize_mapping(raw_shape)
    kind = str(shape.get("kind") or "")
    if kind == "box":
        params = {"size": shape.get("size"), "translation": shape.get("center")}
        return _render_geometry_expr_from_override(
            "Box",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "cylinder":
        params = {
            "radius": shape.get("radius"),
            "height": shape.get("height"),
            "translation": shape.get("center"),
            "axis": shape.get("axis"),
        }
        return _render_geometry_expr_from_override(
            "Cylinder",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "sphere":
        radius = shape.get("radius")
        params = {"rx": radius, "ry": radius, "rz": radius, "translation": shape.get("center")}
        return _render_geometry_expr_from_override(
            "Ellipsoid",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "csg":
        # The public region API accepts the canonical shape IR dictionary.
        # Preserve its complete expression; a bounding box changes support.
        return _py_literal(shape)
    raise ValueError(f"unsupported object region shape kind {kind!r} in canonical export")


def _render_initial_magnetization_expr_from_payload(
    payload: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    kind = str(payload.get("kind") or "")
    if kind in {"preset_texture", "sampled_field"}:
        return _render_study_magnetization_initializer(payload)
    if kind == "uniform":
        value = payload.get("value")
        if isinstance(value, list) and len(value) == 3:
            return (
                "fm.texture.uniform("
                f"{_py_number(float(value[0]))}, "
                f"{_py_number(float(value[1]))}, "
                f"{_py_number(float(value[2]))})"
            )
    if kind == "random":
        seed = payload.get("seed")
        return f"fm.texture.random(seed={int(seed) if seed is not None else 1})"
    if kind in {"file", "sampled"}:
        source_path = payload.get("source_path")
        if isinstance(source_path, str) and source_path:
            return f"fm.texture.loadfile({_py_repr(_relativize_path(source_path, source_root))})"
    return None


def _render_region_mesh_policy_kwargs(mesh_policy: dict[str, object]) -> list[str]:
    keys = [
        "maximum_element_size",
        "minimum_element_size",
        "transition_distance",
        "order",
    ]
    kwargs: list[str] = []
    for key in keys:
        value = mesh_policy.get(key)
        if value is not None:
            kwargs.append(f"{key}={_py_literal(value)}")
    return kwargs


def _render_material_transition_kwargs(transition: dict[str, object]) -> list[str]:
    kind = str(transition.get("kind") or "")
    kwargs: list[str] = []
    if kind and kind != "mesh_relative":
        kwargs.append(f"kind={_py_repr(kind)}")
    if transition.get("cells") is not None:
        kwargs.append(f"cells={int(transition['cells'])}")
    if transition.get("width") is not None:
        kwargs.append(f"width={_py_parameter_literal(transition['width'])}")
    scope = transition.get("scope")
    if isinstance(scope, str) and scope != "boundary" and kind != "sharp":
        kwargs.append(f"scope={_py_repr(scope)}")
    return kwargs


def _render_material_parameter_field_expr(
    value: object, functions: "_FieldFunctionRenderer | None" = None
) -> str:
    payload = value.to_ir() if hasattr(value, "to_ir") else value
    if not isinstance(payload, dict):
        raise ValueError("material parameter field must render from a dict payload")
    kind = payload.get("kind")
    if kind == "function":
        if functions is None:
            raise ValueError("a function material field needs the field-function renderer")
        return functions.call(payload)
    if kind == "constant":
        args = [_py_parameter_literal(payload.get("value"))]
        unit = payload.get("unit")
        if unit is not None:
            args.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.constant({', '.join(args)})"
    if kind == "linear":
        kwargs = [
            f"base={_py_parameter_literal(payload.get('base'))}",
            f"gradient={_py_parameter_literal(payload.get('gradient'))}",
        ]
        frame = payload.get("frame")
        if frame not in (None, "object"):
            kwargs.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            kwargs.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.linear({', '.join(kwargs)})"
    if kind == "radial":
        kwargs = [
            f"center={_py_parameter_literal(payload.get('center'))}",
            f"radius={_py_parameter_literal(payload.get('radius'))}",
            f"inside={_py_parameter_literal(payload.get('inside'))}",
            f"outside={_py_parameter_literal(payload.get('outside'))}",
        ]
        frame = payload.get("frame")
        if frame not in (None, "object"):
            kwargs.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            kwargs.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.radial({', '.join(kwargs)})"
    if kind == "sampled":
        return (
            "fm.fields.sampled("
            f"asset_id={_py_repr(str(payload.get('asset_id')))}, "
            f"component_count={int(payload.get('component_count', 1))}, "
            f"location={_py_repr(str(payload.get('location')))}, "
            f"unit={_py_repr(str(payload.get('unit')))}"
            ")"
        )
    raise ValueError(f"unsupported material parameter field kind {kind!r}")


class _FieldFunctionRenderer:
    """Renders ``fm.fields.function`` calls of one script section.

    A field written as an equation string (``FunctionIR.name`` absent, no
    locals) is written back as a string; a field written as a ``def`` gets one
    ``def`` per distinct function, collected in ``def_lines`` for the start of
    the section, and a call by name.
    """

    def __init__(self, taken: set[str]) -> None:
        self._taken = (
            set(taken)
            | set(_MASK_MATH_NAMES)
            | {"abs", "min", "max", "heaviside", "x", "y", "z", "t", "study", "fm"}
        )
        self._defs: dict[str, str] = {}
        self.def_lines: list[str] = []

    def names(self) -> set[str]:
        return set(self._defs.values())

    def call(self, payload: Mapping[str, object]) -> str:
        function = _normalize_mapping(payload.get("function"))
        if _field_function_is_text(function):
            arguments = [_py_repr(str(function["outputs"][0]))]
        else:
            arguments = [self._def_name(function)]
        # Exact literals: a parameter must survive the round trip bit for bit.
        arguments.extend(
            f"{item['name']}={_py_float_roundtrip(float(item['value']))}"
            for item in function.get("parameters") or []
        )
        frame = payload.get("frame")
        if frame not in (None, "object"):
            arguments.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            arguments.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.function({', '.join(arguments)})"

    def _def_name(self, function: Mapping[str, object]) -> str:
        body_key = json.dumps(
            {key: function.get(key) for key in ("name", "locals", "outputs")}
            | {"parameters": [item["name"] for item in function.get("parameters") or []]},
            sort_keys=True,
        )
        name = self._defs.get(body_key)
        if name is None:
            name = _unique_identifier(str(function.get("name") or "material_field"), self._taken)
            self._defs[body_key] = name
            self.def_lines.extend(_render_mask_function_def("field", name, function))
            self.def_lines.extend(["", ""])
        return name


def _field_function_is_text(function: Mapping[str, object]) -> bool:
    """An equation string: no function name, no locals, one output."""
    return (
        function.get("name") is None
        and not function.get("locals")
        and len(function.get("outputs") or ()) == 1
    )


def _material_field_function_payloads(
    problem: Problem | None, geometries: object
) -> list[dict[str, object]]:
    """``function`` material fields of a script: the builder's geometries replace
    the problem's magnets, as in ``_render_region_owned_authoring``."""
    values: list[object] = []
    if isinstance(geometries, list):
        for raw_geometry in geometries:
            geometry = _normalize_mapping(raw_geometry)
            for raw_region in geometry.get("object_regions") or []:
                for raw_override in _normalize_mapping(raw_region).get("material_overrides") or []:
                    values.append(_normalize_mapping(raw_override).get("value"))
            for raw_assignment in geometry.get("material_parameter_fields") or []:
                values.append(_normalize_mapping(raw_assignment).get("value"))
    elif problem is not None:
        for magnet in problem.magnets:
            for region in magnet.object_regions:
                values.extend(override.value for override in region.material_overrides or [])
            values.extend(assignment.value for assignment in magnet.material_parameter_fields)
    payloads = [value.to_ir() if hasattr(value, "to_ir") else value for value in values]
    return [
        payload
        for payload in payloads
        if isinstance(payload, dict) and payload.get("kind") == "function"
    ]


def _field_function_math_names(payloads: Sequence[Mapping[str, object]]) -> set[str]:
    """``math`` names read by the ``def`` bodies of field functions; equation
    strings are not executed and need no import."""
    used: set[str] = set()
    for payload in payloads:
        function = _normalize_mapping(payload.get("function"))
        if _field_function_is_text(function):
            continue
        texts = [str(local["expression"]) for local in function.get("locals") or []]
        texts.extend(str(output) for output in function.get("outputs") or [])
        for text in texts:
            used.update(_IDENTIFIER_TOKEN.findall(text))
    return {name for name in _MASK_MATH_NAMES if name in used}


def _render_couplings(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    region_vars: Mapping[tuple[str, str], str] | None = None,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    couplings_override = overrides.get("couplings")
    if isinstance(couplings_override, list):
        coupling_payloads = [
            _normalize_mapping(coupling)
            for coupling in couplings_override
            if isinstance(coupling, dict)
        ]
    else:
        coupling_payloads = [coupling.to_ir() for coupling in problem.couplings]
    if not coupling_payloads:
        return []
    geometries = overrides.get("geometries")
    if isinstance(geometries, list):
        object_ids = {}
        for geometry in geometries:
            payload = _normalize_mapping(geometry)
            name = str(payload.get("name", ""))
            object_ids[name] = str(payload.get("object_id") or payload.get("id") or name)
    else:
        object_ids = {magnet.name: magnet.object_id or magnet.name for magnet in problem.magnets}
    root = "study.couplings" if surface == "study" else "fm.couplings.registry()"
    lines = ["# Couplings"]
    if surface != "study":
        lines.append("couplings = fm.couplings.registry()")
        root = "couplings"
    for coupling in coupling_payloads:
        source_expr = _render_coupling_endpoint_expr(
            coupling.get("source"),
            magnet_vars,
            object_ids=object_ids,
            region_vars=region_vars,
        )
        target_expr = _render_coupling_endpoint_expr(
            coupling.get("target"),
            magnet_vars,
            object_ids=object_ids,
            region_vars=region_vars,
        )
        params = _normalize_mapping(coupling.get("parameters"))
        kind = str(coupling.get("kind") or params.get("kind") or "")
        if kind == "exchange":
            kwargs = [
                source_expr,
                target_expr,
                f"mode={_py_repr(str(params.get('mode', 'harmonic_mean')))}",
            ]
            if params.get("scale") is not None:
                kwargs.append(f"scale={_py_parameter_literal(params.get('scale'))}")
            if params.get("inter_exchange") is not None:
                kwargs.append(f"inter_exchange={_py_parameter_literal(params.get('inter_exchange'))}")
            kwargs.extend(_render_common_coupling_kwargs(coupling))
            lines.append(f"{root}.exchange({', '.join(kwargs)})")
        elif kind == "rkky":
            kwargs = [
                source_expr,
                target_expr,
                f"J1={_py_parameter_literal(params.get('j1'))}",
                *_render_common_coupling_kwargs(coupling),
            ]
            lines.append(f"{root}.rkky({', '.join(kwargs)})")
        elif kind == "interlayer_exchange":
            kwargs = [
                source_expr,
                target_expr,
                f"J1={_py_parameter_literal(params.get('j1'))}",
            ]
            if params.get("j2") is not None:
                kwargs.append(f"J2={_py_parameter_literal(params.get('j2'))}")
            kwargs.extend(_render_common_coupling_kwargs(coupling))
            lines.append(f"{root}.interlayer_exchange({', '.join(kwargs)})")
        else:
            raise ValueError(f"unsupported coupling kind {kind!r}")
    return lines


def _render_common_coupling_kwargs(coupling: object) -> list[str]:
    payload = _normalize_mapping(coupling)
    kwargs = [f"coupling_id={_py_repr(str(payload.get('coupling_id') or ''))}"]
    if payload.get("enabled") is False:
        kwargs.append("enabled=False")
    capability_policy = payload.get("capability_policy")
    if isinstance(capability_policy, str) and capability_policy != "require_runtime":
        kwargs.append(f"capability_policy={_py_repr(capability_policy)}")
    return kwargs


def _render_coupling_endpoint_expr(
    endpoint: object,
    magnet_vars: dict[str, str],
    *,
    object_ids: Mapping[str, str],
    region_vars: Mapping[tuple[str, str], str] | None = None,
) -> str:
    payload = endpoint.to_ir() if hasattr(endpoint, "to_ir") else endpoint
    if not isinstance(payload, dict):
        raise ValueError("coupling endpoint must render from a dict payload")
    kind = payload.get("kind")
    object_name = str(payload.get("object"))
    object_expr = magnet_vars.get(object_name, f"fm.couplings.object({_py_repr(object_name)})")
    if kind == "object":
        return object_expr
    if kind == "surface":
        selector = str(payload.get("selector"))
        if object_name in magnet_vars:
            return f"{object_expr}.surface({_py_repr(selector)})"
        return f"fm.couplings.surface({_py_repr(object_name)}, {_py_repr(selector)})"
    if kind == "region":
        region_id = str(payload.get("region_id"))
        object_id = object_ids.get(object_name, object_name)
        region_expr = (region_vars or {}).get((object_id, region_id))
        if region_expr is not None:
            return region_expr
        return f"fm.couplings.region({_py_repr(object_name)}, {_py_repr(region_id)})"
    raise ValueError(f"unsupported coupling endpoint kind {kind!r}")


def _render_geometries_from_override(
    geometries: list[object],
    *,
    magnet_vars: dict[str, str],
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
    fdm: FDM | None,
) -> list[str]:
    initial_state_override = _normalize_mapping(overrides.get("initial_state"))
    lines = ["# Geometry & Material"]
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        name = str(g.get("name", ""))
        role = str(g.get("role") or "magnet")
        var_name = magnet_vars.get(name, _safe_identifier(name or "body"))

        kind = str(g.get("geometry_kind", "Box"))
        params = _normalize_mapping(g.get("geometry_params"))
        expr = _render_geometry_expr_from_override(
            kind,
            params,
            name=name,
            source_root=source_root,
        )

        object_id = g.get("object_id")
        object_id_arg = (
            f", object_id={_py_repr(object_id)}"
            if isinstance(object_id, str) and object_id
            else ""
        )
        geometry_key = g.get("geometry_name")
        if geometry_key is not None:
            object_id_arg += f", geometry_name={_py_repr(geometry_key)}"
        if role != "magnet":
            if role == "antenna":
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'antenna_object')}({expr}, name={_py_repr(name)}{object_id_arg})"
                )
            elif role == "solid":
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'solid')}({expr}, name={_py_repr(name)}{object_id_arg})"
                )
            else:
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'geometry_object')}({expr}, "
                    f"name={_py_repr(name)}, type={_py_repr(role)}{object_id_arg})"
                )
            lines.append("")
            continue

        lines.append(
            f"{var_name} = {_surface_call(surface, 'geometry')}({expr}, name={_py_repr(name)}{object_id_arg})"
        )
        if (
            surface == "study"
            and isinstance(fdm, FDM)
            and _uses_canonical_fdm_mesh_authoring(fdm)
            and isinstance(fdm.per_magnet, Mapping)
        ):
            grid = fdm.per_magnet.get(name)
            if isinstance(grid, FDMGrid):
                lines.append(f"{var_name}.mesh(cell_size={_py_tuple3(grid.cell)})")
        region_name = g.get("region_name")
        if isinstance(region_name, str) and region_name and region_name != name:
            lines.append(f"{var_name}.region_name = {_py_repr(region_name)}")

        mat = _normalize_mapping(g.get("material"))
        lines.append(f"{var_name}.Ms = {_py_float_roundtrip(float(str(mat.get('Ms', 800000))))}")
        lines.append(f"{var_name}.Aex = {_py_float_roundtrip(float(str(mat.get('Aex', 1.3e-11))))}")
        lines.append(f"{var_name}.alpha = {_py_float_roundtrip(float(str(mat.get('alpha', 0.02))))}")
        lines.extend(_render_absorbing_boundary(var_name, g.get("absorbing_boundary")))
        physics_stack = _ensure_geometry_physics_stack(
            g.get("physics_stack"),
            material_dind=mat.get("Dind"),
            material_dbulk=mat.get("Dbulk"),
        )
        dmi = _physics_stack_dmi_value(physics_stack)
        if dmi is not None:
            lines.append(f"{var_name}.Dind = {_py_float_roundtrip(dmi)}")
            dmi_normal = _physics_stack_dmi_interface_normal(physics_stack)
            if dmi_normal is not None and not _is_default_z_normal(dmi_normal):
                lines.append(
                    f"{var_name}.dmi_interface_normal = ({_py_float_roundtrip(dmi_normal[0])}, "
                    f"{_py_float_roundtrip(dmi_normal[1])}, {_py_float_roundtrip(dmi_normal[2])})"
                )
        bulk_dmi = _physics_stack_bulk_dmi_value(physics_stack)
        if bulk_dmi is not None:
            lines.append(f"{var_name}.Dbulk = {_py_float_roundtrip(bulk_dmi)}")
        uniaxial = _physics_stack_uniaxial_params(physics_stack)
        if uniaxial is not None:
            ku1_val = uniaxial["ku1"]  # type: ignore[index]
            ku2_val = uniaxial["ku2"]  # type: ignore[index]
            lines.append(f"{var_name}.Ku1 = {_py_float_roundtrip(ku1_val)}")  # type: ignore[arg-type]
            if ku2_val != 0.0:
                lines.append(f"{var_name}.Ku2 = {_py_float_roundtrip(ku2_val)}")  # type: ignore[arg-type]
            axis = uniaxial["axis"]  # type: ignore[index]
            axis0 = axis[0]  # type: ignore[index]
            axis1 = axis[1]  # type: ignore[index]
            axis2 = axis[2]  # type: ignore[index]
            lines.append(
                f"{var_name}.anisU = ({_py_float_roundtrip(axis0)}, {_py_float_roundtrip(axis1)}, {_py_float_roundtrip(axis2)})"
            )
        cubic = _physics_stack_cubic_params(physics_stack)
        if cubic is not None:
            kc1_val = cubic["kc1"]  # type: ignore[index]
            kc2_val = cubic["kc2"]  # type: ignore[index]
            kc3_val = cubic["kc3"]  # type: ignore[index]
            axis1 = cubic["axis1"]  # type: ignore[index]
            axis2 = cubic["axis2"]  # type: ignore[index]
            lines.append(f"{var_name}.Kc1 = {_py_float_roundtrip(kc1_val)}")  # type: ignore[arg-type]
            lines.append(f"{var_name}.Kc2 = {_py_float_roundtrip(kc2_val)}")  # type: ignore[arg-type]
            lines.append(f"{var_name}.Kc3 = {_py_float_roundtrip(kc3_val)}")  # type: ignore[arg-type]
            lines.append(
                f"{var_name}.anisC1 = ({_py_float_roundtrip(axis1[0])}, {_py_float_roundtrip(axis1[1])}, {_py_float_roundtrip(axis1[2])})"
            )
            lines.append(
                f"{var_name}.anisC2 = ({_py_float_roundtrip(axis2[0])}, {_py_float_roundtrip(axis2[1])}, {_py_float_roundtrip(axis2[2])})"
            )

        rendered_initial_override = _render_initial_state_override(
            initial_state_override,
            magnet_name=name,
            magnet_var=var_name,
            source_root=source_root,
        )
        if rendered_initial_override is not None:
            lines.extend(rendered_initial_override)
        else:
            mag = _normalize_mapping(g.get("magnetization"))
            mag_kind = str(mag.get("kind", "uniform"))
            if mag_kind == "uniform":
                val = mag.get("value")
                if isinstance(val, list) and len(val) == 3:
                    lines.append(f"{var_name}.m = fm.texture.uniform({_py_number(float(val[0]))}, {_py_number(float(val[1]))}, {_py_number(float(val[2]))})")
            elif mag_kind == "random":
                seed = mag.get("seed")
                lines.append(f"{var_name}.m = fm.texture.random(seed={int(str(seed)) if seed is not None else 1})")
            elif mag_kind in {"file", "sampled", "sampled_field"}:
                src = str(mag.get("source_path", ""))
                if src:
                    kwargs = []
                    if mag.get("source_format") and mag.get("source_format") != "json":
                        kwargs.append(f"format={_py_repr(mag.get('source_format'))}")  # type: ignore[arg-type]
                    if mag.get("dataset"): kwargs.append(f"dataset={_py_repr(mag.get('dataset'))}")  # type: ignore[arg-type]
                    if mag.get("sample_index") not in {None, -1, ""}:
                        kwargs.append(f"sample={int(str(mag.get('sample_index')))}")
                    suffix = f", {', '.join(kwargs)}" if kwargs else ""
                    lines.append(f"{var_name}.m.loadfile({_py_repr(_relativize_path(src, source_root))}{suffix})")
            elif mag_kind == "preset_texture":
                preset_kind = mag.get("preset_kind")
                preset_params = mag.get("preset_params")
                if isinstance(preset_kind, str) and isinstance(preset_params, dict):
                    preset_expr = _render_preset_texture_expr(
                        preset_kind,
                        preset_params,
                        mapping=mag.get("mapping") if isinstance(mag.get("mapping"), dict) else None,
                        transform=mag.get("texture_transform") if isinstance(mag.get("texture_transform"), dict) else None,
                        preset_version=_positive_int(mag.get("preset_version")) or 2,
                        ui_label=mag.get("ui_label") if isinstance(mag.get("ui_label"), str) else None,
                    )
                    lines.append(f"{var_name}.m = {preset_expr}")
        
        lines.append("")

    if lines and lines[-1] == "":
        lines.pop()
    return lines


def _render_absorbing_boundary(var_name: str, raw: object) -> list[str]:
    if raw is None:
        return []
    if not isinstance(raw, Mapping):
        raise ValueError(f"{var_name}.absorbing_boundary must be an object")
    if "layers" in raw:
        if set(raw) != {"layers"} or not isinstance(raw["layers"], (list, tuple)):
            raise ValueError(f"{var_name}.absorbing_boundary requires a layers array")
        try:
            collection = AbsorbingBoundaryLayers(tuple(SpatialAbsorbingLayer.from_ir(row) for row in raw["layers"]))
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"Invalid {var_name}.absorbing_boundary: {error}") from error
        lines = [f"{var_name}.alpha.absorbing_boundary(layers=["]
        for layer in collection.layers:
            args = layer.to_ir()
            geometry = args.pop("geometry")
            kind = geometry.pop("kind")
            geometry_args = ", ".join(f"{key}={value!r}" for key, value in geometry.items())
            lines.append("    fm.SpatialAbsorbingLayer(")
            lines.extend(f"        {key}={value!r}," for key, value in args.items())
            lines.append(f"        geometry=fm.AbsorbingGeometry.{kind}({geometry_args}),")
            lines.append("    ),")
        lines.append("])")
        return lines
    faces = raw.get("faces")
    if not isinstance(faces, (list, tuple)):
        raise ValueError(f"{var_name}.absorbing_boundary.faces must be an array")
    try:
        layer = AbsorbingBoundaryLayer(
            total_width_m=raw["total_width_m"],
            ramp_width_m=raw["ramp_width_m"],
            max_damping=raw["max_damping"],
            faces=tuple(faces),
            profile=raw.get("profile", "smootherstep"),
            frame=raw.get("frame", "object"),
            expression=raw.get("expression"),
        )
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError(f"Invalid {var_name}.absorbing_boundary: {error}") from error
    face_expr = "(" + ", ".join(_py_repr(face) for face in layer.faces)
    face_expr += ",)" if len(layer.faces) == 1 else ")"
    expression = f", expression={_py_repr(layer.expression)}" if layer.expression is not None else ""
    return [
        f"{var_name}.alpha.absorbing_boundary("
        f"total_width={_py_float_roundtrip(layer.total_width_m)}, "
        f"ramp_width={_py_float_roundtrip(layer.ramp_width_m)}, "
        f"max_damping={_py_float_roundtrip(layer.max_damping)}, "
        f"faces={face_expr}, profile={_py_repr(layer.profile)}, "
        f"frame={_py_repr(layer.frame)}{expression})"
    ]


_GEOMETRY_INTERACTION_ORDER = (
    "exchange",
    "demag",
    "interfacial_dmi",
    "rotated_interfacial_dmi",
    "bulk_dmi",
    "uniaxial_anisotropy",
    "cubic_anisotropy",
)


def _is_default_z_normal(normal: Sequence[float]) -> bool:
    return (
        len(normal) == 3
        and abs(float(normal[0])) <= 1e-12
        and abs(float(normal[1])) <= 1e-12
        and abs(float(normal[2]) - 1.0) <= 1e-12
    )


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


def _normalize_geometry_interaction_entry(
    raw: object,
    *,
    material_dind: object,
    material_dbulk: object,
) -> dict[str, object] | None:
    if not isinstance(raw, dict):
        return None
    kind = str(raw.get("kind") or "").strip()
    if kind not in _GEOMETRY_INTERACTION_ORDER:
        return None
    if kind == "rotated_interfacial_dmi":
        raise ValueError(
            "rotated_interfacial_dmi is study-scoped and cannot appear in object physics_stack"
        )
    if kind in {"exchange", "demag"}:
        return {"kind": kind, "enabled": bool(raw.get("enabled", True)), "params": None}
    params = dict(raw.get("params")) if isinstance(raw.get("params"), dict) else {}  # type: ignore[arg-type]
    if kind == "interfacial_dmi":
        dind = _number_or_none(params.get("dind"))
        if dind is None:
            dind = _number_or_none(material_dind)
        params["dind"] = dind if dind is not None else 1e-3
        params["interface_normal"] = _normalize_unit_vec3(
            params.get("interface_normal"),
            field="interfacial_dmi.interface_normal",
            fallback=(0.0, 0.0, 1.0),
        )
    elif kind == "bulk_dmi":
        dbulk = _number_or_none(params.get("dbulk"))
        if dbulk is None:
            dbulk = _number_or_none(material_dbulk)
        params["dbulk"] = dbulk if dbulk is not None else 1e-3
    elif kind == "uniaxial_anisotropy":
        ku1 = _number_or_none(params.get("ku1"))
        ku2 = _number_or_none(params.get("ku2"))
        params["ku1"] = ku1 if ku1 is not None else 0.0
        params["ku2"] = ku2 if ku2 is not None else 0.0
        params["axis"] = _normalize_vec3(params.get("axis"), fallback=(0.0, 0.0, 1.0))
    elif kind == "cubic_anisotropy":
        kc1 = _number_or_none(params.get("kc1"))
        kc2 = _number_or_none(params.get("kc2"))
        kc3 = _number_or_none(params.get("kc3"))
        axis1 = _normalize_unit_vec3(
            params.get("axis1"),
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            params.get("axis2"),
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        dot = axis1[0] * axis2[0] + axis1[1] * axis2[1] + axis1[2] * axis2[2]
        if abs(dot) >= 1e-6:
            raise ValueError(
                "cubic_anisotropy axis1 and axis2 must be orthogonal "
                "(|c1·c2| / (||c1|| ||c2||) < 1e-6)"
            )
        params["kc1"] = kc1 if kc1 is not None else 0.0
        params["kc2"] = kc2 if kc2 is not None else 0.0
        params["kc3"] = kc3 if kc3 is not None else 0.0
        params["axis1"] = axis1
        params["axis2"] = axis2
    return {
        "kind": kind,
        "enabled": bool(raw.get("enabled", True)),
        "params": params,
    }


def _ensure_geometry_physics_stack(
    raw: object,
    *,
    material_dind: object,
    material_dbulk: object,
) -> list[dict[str, object]]:
    by_kind: dict[str, dict[str, object]] = {}
    if isinstance(raw, list):
        for entry in raw:
            normalized = _normalize_geometry_interaction_entry(
                entry,
                material_dind=material_dind,
                material_dbulk=material_dbulk,
            )
            if normalized is not None:
                by_kind[str(normalized["kind"])] = normalized
    for required in ("exchange", "demag"):
        if required not in by_kind:
            by_kind[required] = {"kind": required, "enabled": True, "params": None}
    material_dind_value = _number_or_none(material_dind)
    material_dbulk_value = _number_or_none(material_dbulk)
    if material_dind_value not in (None, 0.0) and "interfacial_dmi" not in by_kind:
        by_kind["interfacial_dmi"] = _normalize_geometry_interaction_entry(
            {"kind": "interfacial_dmi", "enabled": True, "params": None},
            material_dind=material_dind,
            material_dbulk=None,
        ) or {"kind": "interfacial_dmi", "enabled": True, "params": {"dind": 1e-3}}
    if material_dbulk_value not in (None, 0.0) and "bulk_dmi" not in by_kind:
        by_kind["bulk_dmi"] = _normalize_geometry_interaction_entry(
            {"kind": "bulk_dmi", "enabled": True, "params": None},
            material_dind=None,
            material_dbulk=material_dbulk,
        ) or {"kind": "bulk_dmi", "enabled": True, "params": {"dbulk": 1e-3}}
    ordered: list[dict[str, object]] = []
    for kind in _GEOMETRY_INTERACTION_ORDER:
        entry = by_kind.get(kind)
        if entry is not None:
            ordered.append(entry)
    return ordered


def _physics_stack_dmi_value(stack: list[dict[str, object]]) -> float | None:
    for entry in stack:
        if entry.get("kind") != "interfacial_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        return _number_or_none(params.get("dind"))
    return None


def _physics_stack_dmi_interface_normal(
    stack: list[dict[str, object]],
) -> list[float] | None:
    for entry in stack:
        if entry.get("kind") != "interfacial_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        if params.get("interface_normal") is None:
            return [0.0, 0.0, 1.0]
        return _normalize_unit_vec3(
            params.get("interface_normal"),
            field="interfacial_dmi.interface_normal",
            fallback=(0.0, 0.0, 1.0),
        )
    return None


def _physics_stack_bulk_dmi_value(stack: list[dict[str, object]]) -> float | None:
    for entry in stack:
        if entry.get("kind") != "bulk_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        return _number_or_none(params.get("dbulk"))
    return None


def _physics_stack_uniaxial_params(
    stack: list[dict[str, object]],
) -> dict[str, object] | None:
    for entry in stack:
        if entry.get("kind") != "uniaxial_anisotropy":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        ku1 = _number_or_none(params.get("ku1"))
        ku2 = _number_or_none(params.get("ku2"))
        axis = _normalize_vec3(params.get("axis"), fallback=(0.0, 0.0, 1.0))
        return {
            "ku1": ku1 if ku1 is not None else 0.0,
            "ku2": ku2 if ku2 is not None else 0.0,
            "axis": axis,
        }
    return None


def _physics_stack_cubic_params(
    stack: list[dict[str, object]],
) -> dict[str, object] | None:
    for entry in stack:
        if entry.get("kind") != "cubic_anisotropy":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        kc1 = _number_or_none(params.get("kc1"))
        kc2 = _number_or_none(params.get("kc2"))
        kc3 = _number_or_none(params.get("kc3"))
        axis1 = _normalize_unit_vec3(
            params.get("axis1"),
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            params.get("axis2"),
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        return {
            "kc1": kc1 if kc1 is not None else 0.0,
            "kc2": kc2 if kc2 is not None else 0.0,
            "kc3": kc3 if kc3 is not None else 0.0,
            "axis1": axis1,
            "axis2": axis2,
        }
    return None


def _rendered_external_field(
    base_field: list[float] | None, overrides: Mapping[str, object],
) -> tuple[list[float] | None, bool]:
    explicit_override = _override_external_field(overrides.get("external_field"))
    if explicit_override is not None:
        return list(explicit_override), True
    if "external_field" in overrides and overrides["external_field"] is None:
        return None, True
    return base_field, False


def _pipeline_external_fields(nodes: object) -> dict[str, list[float] | None]:
    fields = {}
    if not isinstance(nodes, list):
        return fields
    for node in nodes:
        if not isinstance(node, Mapping) or not node.get("enabled", True):
            continue
        if node.get("node_kind") == "group":
            fields.update(_pipeline_external_fields(node.get("children")))
        elif node.get("node_kind") == "primitive":
            payload = node.get("payload")
            if not isinstance(payload, Mapping) or "external_field" not in payload:
                continue
            if node.get("source") != "script_imported" or node.get("stage_kind") not in {"run", "relax"}:
                raise ValueError("stage external_field requires a script-imported Run or Relax")
            stage_id = payload.get("stage_id", node.get("id"))
            if isinstance(stage_id, str):
                fields[stage_id] = _parse_stage_external_field(payload["external_field"])
    return fields


def _external_field_stage_overrides(
    stages: Sequence[LoadedStage], base_field: list[float] | None,
    pipeline: object, explicit_field_override: bool,
) -> dict[int, list[float] | None]:
    if isinstance(pipeline, Mapping):
        fields = _pipeline_external_fields(pipeline.get("nodes"))
        result = {}
        for index, stage in enumerate(stages):
            if _has_captured_uniform_field(stage):
                kind = "relax" if isinstance(stage.problem.study, Relaxation) else "run"
                stage_id = stage.stage_id or f"stage_{index + 1}_{kind}"
                if stage_id in fields:
                    result[index] = fields[stage_id]
        return result
    if explicit_field_override:
        return {}
    return {
        index: field
        for index, stage in enumerate(stages)
        if _has_captured_uniform_field(stage)
        and (field := _problem_external_field(stage.problem)) != base_field
    }


def _parse_stage_external_field(value: object) -> list[float] | None:
    if value is None:
        return None
    if (
        not isinstance(value, (list, tuple))
        or len(value) != 3
        or any(type(component) not in (float, int) or not math.isfinite(component) for component in value)
    ):
        raise ValueError("stage external_field must be a 3-component finite vector in tesla")
    return [float(component) for component in value]


def _render_external_field_call(field: list[float], surface: str) -> str:
    values = ", ".join(_py_float_roundtrip(component) for component in field)
    return f"{_surface_call(surface, 'b_ext')}({values})"


def _render_external_field_change(
    lines: list[str], active: list[float] | None, field: list[float] | None, surface: str,
) -> list[float] | None:
    if active != field:
        if field is None:
            raise ValueError("canonical Python DSL cannot clear the external field after it has been set")
        lines.append(_render_external_field_call(field, surface))
    return field


def _render_region_ref_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    object_id = str(entry.get("object_id") or "")
    if not object_id:
        raise ValueError("current transport region reference requires object_id")
    args = [_py_repr(object_id)]
    region_id = entry.get("region_id")
    if isinstance(region_id, str) and region_id.strip():
        args.append(f"region_id={_py_repr(region_id.strip())}")
    return f"fm.RegionRef({', '.join(args)})"


def _render_surface_ref_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    object_id = str(entry.get("object_id") or "")
    surface_id = str(entry.get("surface_id") or "")
    orientation = _optional_vec3(entry.get("orientation"))
    if not object_id or not surface_id or orientation is None:
        raise ValueError("current transport surface reference is incomplete")
    return (
        "fm.SurfaceRef("
        f"{_py_repr(object_id)}, {_py_repr(surface_id)}, "
        f"orientation={_py_tuple3(orientation)})"
    )


def _render_charge_material_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    sigma = _number_or_none(entry.get("sigma_Spm"))
    if sigma is None:
        raise ValueError("current transport material requires sigma_Spm")
    kwargs = [f"sigma_Spm={_py_number(sigma)}"]
    for key in ("sigma_parallel_Spm", "sigma_perpendicular_Spm", "sigma_AHE_Spm"):
        value = _number_or_none(entry.get(key))
        if value is not None:
            kwargs.append(f"{key}={_py_number(value)}")
    return f"fm.ChargeTransportMaterial({', '.join(kwargs)})"


def _render_charge_boundary_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    kind = str(entry.get("kind") or "")
    boundary_id = str(entry.get("id") or "")
    surfaces = entry.get("surfaces")
    if not boundary_id or not isinstance(surfaces, list) or not surfaces:
        raise ValueError("current transport boundary is incomplete")
    surfaces_expr = "[" + ", ".join(_render_surface_ref_payload(item) for item in surfaces) + "]"
    if kind == "equipotential_current_terminal":
        return f"fm.EquipotentialCurrentTerminal({_py_repr(boundary_id)}, {surfaces_expr})"
    if kind == "voltage_electrode":
        potential = _number_or_none(entry.get("potential_V"))
        if potential is None:
            raise ValueError("voltage electrode requires potential_V")
        return (
            f"fm.VoltageElectrode({_py_repr(boundary_id)}, {surfaces_expr}, "
            f"potential_V={_py_number(potential)})"
        )
    if kind == "normal_current_electrode":
        current = _number_or_none(entry.get("outward_current_density_Apm2"))
        if current is None:
            raise ValueError("normal current electrode requires outward_current_density_Apm2")
        return (
            f"fm.NormalCurrentElectrode({_py_repr(boundary_id)}, {surfaces_expr}, "
            f"outward_current_density_Apm2={_py_number(current)})"
        )
    if kind == "insulating":
        return f"fm.ChargeInsulating({_py_repr(boundary_id)}, {surfaces_expr})"
    raise ValueError(f"unsupported current transport boundary kind {kind!r}")


def _render_charge_solver_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    kwargs: list[str] = []
    engine = entry.get("engine")
    if isinstance(engine, str) and engine:
        kwargs.append(f"engine={_py_repr(engine)}")
    linear = _normalize_mapping(entry.get("linear"))
    for key in ("relative_tolerance", "absolute_tolerance"):
        value = _number_or_none(linear.get(key))
        if value is not None:
            kwargs.append(f"{key}={_py_number(value)}")
    max_iterations = linear.get("max_iterations")
    if isinstance(max_iterations, int):
        kwargs.append(f"max_iterations={max_iterations}")
    for key in ("physical_residual_version", "operator_version"):
        value = entry.get(key)
        if isinstance(value, str) and value:
            kwargs.append(f"{key}={_py_repr(value)}")
    return f"fm.ChargeSolverPolicy({', '.join(kwargs)})"


def _render_spin_material_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    required = (
        "sigma_s_Spm",
        "polarization_p",
        "theta_sh",
        "lambda_sf_m",
    )
    kwargs: list[str] = []
    for key in required:
        value = _number_or_none(entry.get(key))
        if value is None:
            raise ValueError(f"spin transport material requires {key}")
        kwargs.append(f"{key}={_py_number(value)}")
    for key in ("lambda_j_m", "lambda_phi_m"):
        value = _number_or_none(entry.get(key))
        if value is not None:
            kwargs.append(f"{key}={_py_number(value)}")
    for key in ("spin_capacitance_As_per_V_m3", "density_of_states_per_spin_Jinv_m3"):
        value = _number_or_none(entry.get(key))
        if value is not None:
            kwargs.append(f"{key}={_py_number(value)}")
    formula = entry.get("capacitance_formula_version")
    if isinstance(formula, str) and formula:
        kwargs.append(f"capacitance_formula_version={_py_repr(formula)}")
    return f"fm.SpinTransportMaterial({', '.join(kwargs)})"


def _render_spin_material_assignment_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    return (
        "fm.SpinTransportMaterialAssignment("
        f"{_render_region_ref_payload(entry.get('region'))}, "
        f"{_render_spin_material_payload(entry.get('material'))})"
    )


def _render_spin_interface_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    kind = str(entry.get("kind") or "")
    interface_id = str(entry.get("id") or "")
    if not interface_id:
        raise ValueError("spin transport interface requires id")
    if kind == "transparent":
        normal = _optional_vec3(entry.get("normal_a_to_b"))
        if normal is None:
            raise ValueError("transparent spin interface requires normal_a_to_b")
        return (
            "fm.TransparentSpinInterface("
            f"id={_py_repr(interface_id)}, "
            f"side_a={_render_region_ref_payload(entry.get('side_a'))}, "
            f"side_b={_render_region_ref_payload(entry.get('side_b'))}, "
            f"normal_a_to_b={_py_tuple3(normal)})"
        )
    if kind != "mixing_conductance":
        raise ValueError(f"unsupported spin transport interface kind {kind!r}")
    normal = _optional_vec3(entry.get("normal_to_ferromagnet"))
    if normal is None:
        raise ValueError("mixing-conductance interface requires normal_to_ferromagnet")
    kwargs = [
        f"id={_py_repr(interface_id)}",
        f"normal_to_ferromagnet={_py_tuple3(normal)}",
        f"normal_side={_render_region_ref_payload(entry.get('normal_side'))}",
        f"ferromagnet_side={_render_region_ref_payload(entry.get('ferromagnet_side'))}",
    ]
    normal_surface = entry.get("normal_surface")
    ferromagnet_surface = entry.get("ferromagnet_surface")
    if (normal_surface is None) != (ferromagnet_surface is None):
        raise ValueError("mixing-conductance interface requires both explicit surfaces or neither")
    if normal_surface is not None:
        kwargs.append(f"normal_surface={_render_surface_ref_payload(normal_surface)}")
        kwargs.append(
            f"ferromagnet_surface={_render_surface_ref_payload(ferromagnet_surface)}"
        )
    for key in ("g_up_Spm2", "g_down_Spm2", "g_r_Spm2", "g_i_Spm2"):
        value = _number_or_none(entry.get(key))
        if value is None:
            raise ValueError(f"mixing-conductance interface requires {key}")
        kwargs.append(f"{key}={_py_number(value)}")
    sml = entry.get("spin_memory_loss")
    if isinstance(sml, Mapping):
        sml_entry = _normalize_mapping(sml)
        sml_kwargs: list[str] = []
        for key in ("g_n_Spm2", "g_f_Spm2", "g_lattice_Spm2"):
            value = _number_or_none(sml_entry.get(key))
            if value is None:
                raise ValueError(f"spin-memory-loss reservoir requires {key}")
            sml_kwargs.append(f"{key}={_py_number(value)}")
        formula = sml_entry.get("formula_version")
        if isinstance(formula, str) and formula:
            sml_kwargs.append(f"formula_version={_py_repr(formula)}")
        kwargs.append(
            "spin_memory_loss=fm.SpinMemoryLossReservoir("
            + ", ".join(sml_kwargs)
            + ")"
        )
    return f"fm.MixingConductanceSpinInterface({', '.join(kwargs)})"


def _render_spin_boundary_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    kind = str(entry.get("kind") or "")
    boundary_id = str(entry.get("id") or "")
    surfaces = entry.get("surfaces")
    if not boundary_id or not isinstance(surfaces, list) or not surfaces:
        raise ValueError("spin transport boundary is incomplete")
    surfaces_expr = "[" + ", ".join(_render_surface_ref_payload(item) for item in surfaces) + "]"
    if kind == "spin_insulating":
        return f"fm.SpinInsulating({_py_repr(boundary_id)}, {surfaces_expr})"
    if kind == "homogeneous_spin_potential_gradient":
        return f"fm.HomogeneousSpinPotentialGradient({_py_repr(boundary_id)}, {surfaces_expr})"
    if kind == "spin_sink":
        return f"fm.SpinSink({_py_repr(boundary_id)}, {surfaces_expr})"
    if kind == "specified_spin_potential":
        value = _optional_vec3(entry.get("spin_potential_V"))
        if value is None:
            raise ValueError("specified spin potential requires spin_potential_V")
        return (
            f"fm.SpecifiedSpinPotential({_py_repr(boundary_id)}, {surfaces_expr}, "
            f"{_py_tuple3(value)})"
        )
    if kind == "specified_spin_flux":
        value = _optional_vec3(entry.get("normal_spin_flux_Apm2"))
        if value is None:
            raise ValueError("specified spin flux requires normal_spin_flux_Apm2")
        return (
            f"fm.SpecifiedSpinFlux({_py_repr(boundary_id)}, {surfaces_expr}, "
            f"{_py_tuple3(value)})"
        )
    raise ValueError(f"unsupported spin transport boundary kind {kind!r}")


def _render_periodic_spin_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    boundary_id = str(entry.get("id") or "")
    translation = _optional_vec3(entry.get("translation_m"))
    if not boundary_id or translation is None:
        raise ValueError("periodic spin boundary is incomplete")
    return (
        "fm.PeriodicSpin("
        f"{_py_repr(boundary_id)}, "
        f"minus_surface={_render_surface_ref_payload(entry.get('minus_surface'))}, "
        f"plus_surface={_render_surface_ref_payload(entry.get('plus_surface'))}, "
        f"translation_m={_py_tuple3(translation)})"
    )


def _render_spin_solver_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    linear = _normalize_mapping(entry.get("linear"))
    kwargs: list[str] = []
    for key in ("engine", "operator_version", "default_external_boundary"):
        value = entry.get(key)
        if isinstance(value, str) and value:
            kwargs.append(f"{key}={_py_repr(value)}")
    for key in ("relative_tolerance", "absolute_tolerance"):
        value = _number_or_none(linear.get(key))
        if value is not None:
            kwargs.append(f"{key}={_py_number(value)}")
    max_iterations = linear.get("max_iterations")
    if isinstance(max_iterations, int):
        kwargs.append(f"max_iterations={max_iterations}")
    nonlinear = entry.get("reciprocal_nonlinear")
    if isinstance(nonlinear, Mapping):
        nonlinear_entry = _normalize_mapping(nonlinear)
        nonlinear_kwargs: list[str] = []
        for key in ("gmres_restart", "max_picard_iterations"):
            value = nonlinear_entry.get(key)
            if isinstance(value, int):
                nonlinear_kwargs.append(f"{key}={value}")
        for key in ("relative_update_tolerance", "eta_transport"):
            value = _number_or_none(nonlinear_entry.get(key))
            if value is not None:
                nonlinear_kwargs.append(f"{key}={_py_number(value)}")
        kwargs.append(
            "reciprocal_nonlinear=fm.ReciprocalNonlinearSolverPolicy("
            + ", ".join(nonlinear_kwargs)
            + ")"
        )
    return f"fm.SpinSolverPolicy({', '.join(kwargs)})"


def _render_transport_execution_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    kwargs: list[str] = []
    for key in ("discretization", "device", "precision", "execution_mode"):
        value = entry.get(key)
        if isinstance(value, str) and value:
            kwargs.append(f"{key}={_py_repr(value)}")
    return f"fm.TransportExecution({', '.join(kwargs)})"


def _render_spin_transport_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    module_id = str(entry.get("id") or "")
    source_id = str(entry.get("current_source_id") or "")
    domain = entry.get("domain")
    materials = entry.get("materials")
    if not module_id or not source_id or not isinstance(domain, list) or not domain:
        raise ValueError("spin transport requires id, current_source_id, and domain")
    if not isinstance(materials, list) or not materials:
        raise ValueError("spin transport requires materials")
    kwargs = [
        f"id={_py_repr(module_id)}",
        f"current_source_id={_py_repr(source_id)}",
        "domain=[" + ", ".join(_render_region_ref_payload(item) for item in domain) + "]",
        "materials=["
        + ", ".join(_render_spin_material_assignment_payload(item) for item in materials)
        + "]",
    ]
    interfaces = entry.get("interfaces")
    if isinstance(interfaces, list) and interfaces:
        kwargs.append(
            "interfaces=[" + ", ".join(_render_spin_interface_payload(item) for item in interfaces) + "]"
        )
    boundaries = entry.get("boundaries")
    if isinstance(boundaries, list) and boundaries:
        rendered_boundaries = []
        for item in boundaries:
            item_map = _normalize_mapping(item)
            if item_map.get("kind") == "periodic_spin":
                rendered_boundaries.append(_render_periodic_spin_payload(item))
            else:
                rendered_boundaries.append(_render_spin_boundary_payload(item))
        kwargs.append("boundaries=[" + ", ".join(rendered_boundaries) + "]")
    solver = entry.get("solver")
    if isinstance(solver, Mapping):
        kwargs.append(f"solver={_render_spin_solver_payload(solver)}")
    requested_execution = entry.get("requested_execution")
    if isinstance(requested_execution, Mapping):
        kwargs.append(
            f"requested_execution={_render_transport_execution_payload(requested_execution)}"
        )
    mode = entry.get("mode")
    if isinstance(mode, str) and mode != "steady":
        kwargs.append(f"mode={_py_repr(mode)}")
    return f"fm.SpinDriftDiffusion({', '.join(kwargs)})"


def _render_spin_transports(
    problem: Problem,
    *,
    surface: str,
    overrides: dict[str, object] | None = None,
) -> list[str]:
    resolved_overrides = overrides or {}
    if "spin_transports" in resolved_overrides:
        override_modules = resolved_overrides["spin_transports"]
        if not isinstance(override_modules, list):
            raise ValueError("spin_transports override must be a list")
        modules: Sequence[object] = override_modules
    else:
        modules = problem.spin_transports
    if not modules:
        return []
    lines = ["# Spin transport"]
    for module in modules:
        if isinstance(module, SpinDriftDiffusion):
            payload = _export_spin_transport_entry(problem, module)
        elif isinstance(module, Mapping):
            payload = dict(module)
        else:
            raise ValueError(
                "canonical flat-script rewrite does not yet support spin transport "
                f"{type(module).__name__}"
            )
        lines.append(_render_spin_transport_payload(payload))
    register = _surface_call(surface, "spin_transport")
    return [lines[0], *(f"{register}({expression})" for expression in lines[1:])]


def _render_int_triplet(value: object, context: str) -> str:
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence) or len(value) != 3:
        raise ValueError(f"{context} must contain three integer values")
    values = tuple(value)
    if any(isinstance(item, bool) or not isinstance(item, int) for item in values):
        raise ValueError(f"{context} must contain three integer values")
    return "(" + ", ".join(str(item) for item in values) + ")"


def _render_conservative_current_view_payload(payload: object) -> str:
    entry = _normalize_mapping(payload)
    stable_ids = entry.get("stable_vertex_ids")
    if not isinstance(stable_ids, list) or not stable_ids:
        raise ValueError("conservative current view stable_vertex_ids is incomplete")
    stable_expr = "[" + ", ".join(str(item) for item in stable_ids) + "]"

    boundary_value = entry.get("boundary_faces")
    if not isinstance(boundary_value, list) or not boundary_value:
        raise ValueError("conservative current view boundary_faces is incomplete")
    boundary_exprs = []
    for raw_face in boundary_value:
        face = _normalize_mapping(raw_face)
        face_ids = _render_int_triplet(face.get("face_vertex_ids"), "boundary face_vertex_ids")
        role = face.get("role")
        if not isinstance(role, str) or not role.strip():
            raise ValueError("conservative current view boundary role is incomplete")
        kwargs = [f"role={_py_repr(role)}"]
        circuit = face.get("circuit_id")
        if circuit is not None:
            kwargs.append(f"circuit_id={_py_repr(str(circuit))}")
        boundary_exprs.append(
            "fm.ConservativeCurrentBoundaryFace("
            f"{face_ids}, {', '.join(kwargs)})"
        )

    identity = _normalize_mapping(entry.get("identity"))
    identity_fields = (
        "source_module_id",
        "source_state_revision",
        "source_field_digest",
        "conductivity_digest",
        "mesh_revision",
        "topology_revision",
        "geometry_digest",
        "envelope_revision",
        "envelope_digest",
    )
    identity_kwargs = [
        f"{field}={_py_repr(str(identity.get(field) or ''))}" for field in identity_fields
    ]
    identity_kwargs.extend(
        [
            f"evaluated_envelope_multiplier={_py_number(_number_or_none(identity.get('evaluated_envelope_multiplier')) or 0.0)}",
            f"evaluation_time_s={_py_number(_number_or_none(identity.get('evaluation_time_s')) or 0.0)}",
            f"stage_identity={int(identity.get('stage_identity') or 0)}",
        ]
    )
    identity_expr = f"fm.ConservativeCurrentIdentity({', '.join(identity_kwargs)})"

    pins = _normalize_mapping(entry.get("pins"))
    pin_fields = (
        "required_source_state_revision",
        "required_source_field_digest",
        "required_mesh_revision",
        "required_topology_revision",
    )
    pins_expr = "fm.ConservativeCurrentPins(" + ", ".join(
        f"{field}={_py_repr(str(pins.get(field) or ''))}" for field in pin_fields
    ) + ")"

    closure = _normalize_mapping(entry.get("closure"))
    if closure.get("kind") == "external_lead":
        interface_value = closure.get("interface_pairs")
        minus_faces = closure.get("minus_outer_electrode_face_vertex_ids")
        plus_faces = closure.get("plus_outer_electrode_face_vertex_ids")
        conductivity = closure.get("lead_conductivity_spm_per_element")
        stable_lead_ids = closure.get("lead_stable_vertex_ids")
        lead_mesh = closure.get("lead_mesh")
        if (
            not isinstance(interface_value, list)
            or not interface_value
            or not isinstance(minus_faces, list)
            or not minus_faces
            or not isinstance(plus_faces, list)
            or not plus_faces
            or not isinstance(conductivity, list)
            or not isinstance(stable_lead_ids, list)
            or not isinstance(lead_mesh, Mapping)
        ):
            raise ValueError("conservative current external-lead closure is incomplete")
        pair_exprs = []
        for raw_pair in interface_value:
            if not isinstance(raw_pair, list) or len(raw_pair) != 2:
                raise ValueError("external-lead interface_pairs must contain two faces")
            pair_exprs.append(
                "fm.ConservativeCurrentLeadInterfacePair("
                f"{_py_literal(raw_pair[0])}, {_py_literal(raw_pair[1])})"
            )
        closure_expr = (
            "fm.ConservativeCurrentExternalLead("
            f"operator_version={_py_repr(str(closure.get('operator_version') or ''))}, "
            f"revision={_py_repr(str(closure.get('revision') or ''))}, "
            f"digest={_py_repr(str(closure.get('digest') or ''))}, "
            f"drive_id={_py_repr(str(closure.get('drive_id') or ''))}, "
            "outer_electrode_potential_drop_v="
            f"{_py_number(_number_or_none(closure.get('outer_electrode_potential_drop_v')) or 0.0)}, "
            f"lead_mesh={_py_literal(dict(lead_mesh))}, "
            f"lead_conductivity_spm_per_element={_py_literal(conductivity)}, "
            f"lead_stable_vertex_ids={_py_literal(stable_lead_ids)}, "
            f"interface_pairs=[{', '.join(pair_exprs)}], "
            f"minus_outer_electrode_face_vertex_ids={_py_literal(minus_faces)}, "
            f"plus_outer_electrode_face_vertex_ids={_py_literal(plus_faces)}, "
            f"lead_conductivity_digest={_py_repr(str(closure.get('lead_conductivity_digest') or ''))})"
        )
    elif closure.get("kind") == "closed_geometry":
        cuts = closure.get("source_cuts")
        if not isinstance(cuts, list) or not cuts:
            raise ValueError("conservative current view source_cuts is incomplete")
        cut_exprs = []
        for raw_cut in cuts:
            cut = _normalize_mapping(raw_cut)
            pairs = cut.get("face_pairs")
            if not isinstance(pairs, list) or not pairs:
                raise ValueError("conservative current view source-cut face_pairs is incomplete")
            pair_exprs = []
            for raw_pair in pairs:
                pair = _normalize_mapping(raw_pair)
                pair_exprs.append(
                    "fm.ConservativeCurrentSourceCutFacePair("
                    f"{_render_int_triplet(pair.get('minus_face_vertex_ids'), 'minus face IDs')}, "
                    f"{_render_int_triplet(pair.get('plus_face_vertex_ids'), 'plus face IDs')})"
                )
            cut_exprs.append(
                "fm.ConservativeCurrentSourceCut("
                f"{_py_repr(str(cut.get('id') or ''))}, "
                f"{_py_tuple3(_optional_vec3(cut.get('translation_m')) or (0.0, 0.0, 0.0))}, "
                f"{_py_number(_number_or_none(cut.get('potential_drop_v')) or 0.0)}, "
                f"[{', '.join(pair_exprs)}], "
                f"closure_operator_version={_py_repr(str(closure.get('operator_version') or 'fem_closed_current_geometry.v1'))})"
            )
        closure_expr = (
            "fm.ConservativeCurrentClosedGeometry("
            f"{_py_repr(str(closure.get('operator_version') or ''))}, "
            f"{_py_repr(str(closure.get('revision') or ''))}, "
            f"{_py_repr(str(closure.get('digest') or ''))}, "
            f"[{', '.join(cut_exprs)}])"
        )
    else:
        raise ValueError("canonical script export supports only known current closures")
    view_kwargs = [
        f"stable_vertex_ids={stable_expr}",
        f"boundary_faces=[{', '.join(boundary_exprs)}]",
        f"identity={identity_expr}",
        f"pins={pins_expr}",
        f"closure={closure_expr}",
        f"algebraic_relative_tolerance={_py_number(_number_or_none(entry.get('algebraic_relative_tolerance')) or 0.0)}",
        f"physical_relative_gate={_py_number(_number_or_none(entry.get('physical_relative_gate')) or 0.0)}",
        f"physical_absolute_gate_a={_py_number(_number_or_none(entry.get('physical_absolute_gate_a')) or 0.0)}",
    ]
    if bool(entry.get("reference_mpi_gather_broadcast", False)):
        view_kwargs.append("reference_mpi_gather_broadcast=True")
    return f"fm.ConservativeCurrentView({', '.join(view_kwargs)})"


def _render_conservative_current_source_payload(payload: object) -> str:
    from fullmag.runtime.scene_document import _decode_conservative_current_source

    source = _decode_conservative_current_source(payload).to_ir()
    groups = {
        "interface_pairs": "CurrentSourceInterfacePair",
        "outer_terminals": "CurrentSourceOuterTerminal",
        "terminal_observations": "CurrentSourceTerminalObservation",
        "drives": "CurrentSourceDrive",
    }
    kwargs = []
    for key, value in source.items():
        if key == "kind":
            continue
        if key in groups:
            items = [f"fm.{groups[key]}(" + ", ".join(f"{k}={v!r}" for k, v in item.items()) + ")" for item in value]
            kwargs.append(f"{key}=[" + ", ".join(items) + "]")
        else:
            kwargs.append(f"{key}={value!r}")
    return "fm.ExternalLeadCurrentSource(" + ", ".join(kwargs) + ")"


def _render_external_lead_preparation_payload(payload: object) -> str:
    from fullmag.runtime.scene_document import _decode_external_lead_preparation

    intent = _decode_external_lead_preparation(payload).to_ir()
    extensions = [
        "fm.TerminalLeadExtension(" + ", ".join(f"{key}={value!r}" for key, value in extension.items()) + ")"
        for extension in intent["extensions"]
    ]
    drives = [
        "fm.CurrentSourceDrive(" + ", ".join(f"{key}={value!r}" for key, value in drive.items()) + ")"
        for drive in intent["drives"]
    ]
    return (
        f"fm.ExternalLeadPreparation(revision={intent['revision']!r}, "
        f"extensions=[{', '.join(extensions)}], drives=[{', '.join(drives)}], "
        f"schema_version={intent['schema_version']!r})"
    )


def _render_current_transport_payload(payload: object, *, surface: str) -> str:
    entry = _normalize_mapping(payload)
    kwargs = [f"name={_py_repr(str(entry.get('name') or 'transport'))}"]
    model = str(entry.get("model") or "prescribed_density")
    if model != "prescribed_density":
        kwargs.append(f"model={_py_repr(model)}")
    coupling = str(entry.get("coupling") or "one_way")
    if coupling != "one_way":
        kwargs.append(f"coupling={_py_repr(coupling)}")
    current_density = _optional_vec3(entry.get("current_density"))
    if current_density is not None:
        kwargs.append(f"current_density={_py_tuple3(current_density)}")
    solve_region = entry.get("solve_region")
    if isinstance(solve_region, str) and solve_region.strip():
        kwargs.append(f"solve_region={_py_repr(solve_region.strip())}")
    conductivity = _number_or_none(entry.get("conductivity_s_per_m"))
    if conductivity is not None:
        kwargs.append(f"conductivity_s_per_m={_py_number(conductivity)}")
    domain = entry.get("domain")
    if isinstance(domain, list) and domain:
        kwargs.append(
            "domain=[" + ", ".join(_render_region_ref_payload(item) for item in domain) + "]"
        )
    materials = entry.get("materials")
    if isinstance(materials, list) and materials:
        assignments: list[str] = []
        for item in materials:
            assignment = _normalize_mapping(item)
            assignments.append(
                "fm.ChargeTransportMaterialAssignment("
                f"{_render_region_ref_payload(assignment.get('region'))}, "
                f"{_render_charge_material_payload(assignment.get('material'))})"
            )
        kwargs.append("materials=[" + ", ".join(assignments) + "]")
    boundaries = entry.get("boundaries")
    if isinstance(boundaries, list) and boundaries:
        kwargs.append(
            "boundaries=["
            + ", ".join(_render_charge_boundary_payload(item) for item in boundaries)
            + "]"
        )
    gauge = entry.get("gauge")
    if isinstance(gauge, str) and gauge:
        kwargs.append(f"gauge=fm.ChargePotentialGauge({_py_repr(gauge)})")
    solver = entry.get("solver")
    if isinstance(solver, Mapping):
        kwargs.append(f"solver={_render_charge_solver_payload(solver)}")
    time_envelope = entry.get("time_envelope")
    if isinstance(time_envelope, Mapping):
        kwargs.append("time_envelope=" + _render_sot_envelope(time_envelope))
    conservative_view = entry.get("conservative_current_view")
    if entry.get("conservative_current_source") is not None:
        kwargs.append("conservative_current_source=" + _render_conservative_current_source_payload(entry["conservative_current_source"]))
    if entry.get("external_lead_preparation") is not None:
        kwargs.append("external_lead_preparation=" + _render_external_lead_preparation_payload(entry["external_lead_preparation"]))
    if isinstance(conservative_view, Mapping):
        kwargs.append(
            "conservative_current_view="
            + _render_conservative_current_view_payload(conservative_view)
        )
    structured_closure = entry.get("structured_current_closure")
    if isinstance(structured_closure, Mapping):
        cuts = structured_closure.get("source_cuts")
        if (
            structured_closure.get("kind") != "closed_geometry"
            or not isinstance(cuts, list)
            or not cuts
        ):
            raise ValueError("structured current closure must be closed_geometry with source cuts")
        cut_exprs: list[str] = []
        for raw_cut in cuts:
            cut = _normalize_mapping(raw_cut)
            plane = _normalize_mapping(cut.get("plane"))
            drive = _normalize_mapping(cut.get("drive"))
            cut_exprs.append(
                "fm.StructuredCurrentSourceCut("
                f"source_cut_id={_py_repr(str(cut.get('source_cut_id') or ''))}, "
                f"circuit_id={_py_repr(str(cut.get('circuit_id') or ''))}, "
                f"region={_render_region_ref_payload(cut.get('region'))}, "
                "plane=fm.StructuredCutPlane("
                f"axis={_py_repr(str(plane.get('axis') or ''))}, "
                f"offset_m={_py_number(_number_or_none(plane.get('offset_m')) or 0.0)}, "
                f"normal={_py_repr(str(plane.get('normal') or ''))}, "
                f"coordinate_frame={_py_repr(str(plane.get('coordinate_frame') or 'world'))}), "
                "drive=fm.ImpressedPotentialJump("
                f"drive_id={_py_repr(str(drive.get('drive_id') or ''))}, "
                "potential_jump_V="
                f"{_py_number(_number_or_none(drive.get('potential_jump_V')) or 0.0)}))"
            )
        kwargs.append(
            "structured_current_closure=fm.StructuredCurrentClosure("
            f"closure_id={_py_repr(str(structured_closure.get('closure_id') or ''))}, "
            f"source_cuts=[{', '.join(cut_exprs)}], "
            f"schema_version={_py_repr(str(structured_closure.get('schema_version') or 'structured_current_closure.v1'))})"
        )
    return f"{_surface_call(surface, 'current_transport')}({', '.join(kwargs)})"


def _render_current_modules(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    override_modules = overrides.get("current_modules")
    if isinstance(override_modules, list):
        modules = override_modules
    else:
        modules = list(problem.current_modules)
    if not modules:
        return []
    lines = ["# Current modules"]
    for module in modules:
        if isinstance(module, AntennaFieldSource):
            if module.model == "prescribed_zeeman_mask":
                kwargs = [
                    f"name={_py_repr(module.name)}",
                    'model="prescribed_zeeman_mask"',
                    f"object={_py_repr(str(module.object))}",
                    f"B={_py_number(float(module.B if module.B is not None else 0.0))}",
                    f"direction={_py_tuple3(module.direction)}",
                ]
                if module.waveform is not None:
                    kwargs.append(
                        f"waveform={_render_time_dependence_expr(module.waveform)}"
                    )
                lines.append(
                    f"{_surface_call(surface, 'antenna_field_source')}({', '.join(kwargs)})"
                )
                continue
            kwargs = [
                f"name={_py_repr(module.name)}",
                f"antenna={_render_antenna_expr(module.antenna)}",
                f"drive={_render_drive_expr(module.drive)}",
            ]
            if module.solver != "mqs_2p5d_az":
                kwargs.append(f"solver={_py_repr(module.solver)}")
            if abs(module.air_box_factor - 12.0) > 1e-12:
                kwargs.append(f"air_box_factor={_py_number(module.air_box_factor)}")
            lines.append(f"{_surface_call(surface, 'antenna_field_source')}({', '.join(kwargs)})")
            continue
        if isinstance(module, CurrentTransport):
            lines.append(_render_current_transport_payload(module.to_ir(), surface=surface))
            continue
        if isinstance(module, dict):
            lines.append(_render_current_module_override(module, surface=surface))
            continue
        raise ValueError(
            f"canonical flat-script rewrite does not yet support current module {type(module).__name__}"
        )
    return lines


def _render_field_target_expr(target: FieldTarget) -> str:
    if target.kind == "global":
        return "fm.FieldTarget.global_domain()"
    if target.kind == "object":
        return f"fm.FieldTarget.object({_py_repr(target.object_id)})"
    return (
        "fm.FieldTarget.region("
        f"{_py_repr(target.object_id)}, {_py_repr(target.region_id)})"
    )


def _render_source_cut_normalization(value: object) -> str:
    if not isinstance(value, Mapping) or set(value) != {"kind", "source_cut_ref", "orientation"} or value["kind"] != "source_cut_rt0":
        raise ValueError("unsupported antenna source-cut normalization payload")
    normalization = AntennaSourceCutRt0(value["source_cut_ref"], value["orientation"])
    return (f"fm.AntennaSourceCutRt0(source_cut_ref={_py_repr(normalization.source_cut_ref)}, "
            f"orientation={_py_repr(normalization.orientation)})")


def _render_antenna_port_mode_payload_line(mode: object) -> str:
    if not isinstance(mode, Mapping):
        raise ValueError("antenna_port_modes must contain objects")
    kwargs = dict(mode)
    schema = kwargs.pop("schema_version", None)
    if schema not in {ANTENNA_PORT_MODE_SCHEMA_VERSION, "antenna_port_mode.v3"}:
        raise ValueError("unsupported antenna port mode schema_version")
    normalization = kwargs.pop("normalization", None)
    normalization_expr = ""
    if schema == "antenna_port_mode.v3":
        kwargs["schema_version"] = schema
        normalization_expr = f", normalization={_render_source_cut_normalization(normalization)}"
    elif normalization is not None:
        raise ValueError("antenna port mode v2 cannot use source-cut normalization")
    branches = kwargs.pop("branches", None)
    if not isinstance(branches, list):
        raise ValueError("antenna port mode branches must be a list")
    expression = "[" + ", ".join(f"fm.AntennaPortBranch(**{_py_literal(branch)})" for branch in branches) + "]"
    return f"study.add_antenna_port_mode(port_mode=fm.AntennaPortMode(**{_py_literal(kwargs)}, branches={expression}{normalization_expr}))"


def _render_antenna_port_modes(
    problem: Problem,
    *,
    surface: str,
    overrides: Mapping[str, object] | None = None,
) -> list[str]:
    override_payload = overrides or {}
    if "antenna_port_modes" in override_payload:
        # Presence is authoritative: the scene owns the complete inventory.
        raw_modes = override_payload["antenna_port_modes"]
        if raw_modes is None:
            raw_modes = []
        if not isinstance(raw_modes, list):
            raise ValueError("antenna_port_modes override must be a list")
        if not raw_modes:
            return []
        if surface != "study":
            raise ValueError("antenna port modes require the study API surface")
        return ["# Antenna port modes"] + [
            _render_antenna_port_mode_payload_line(mode) for mode in raw_modes
        ]
    if not problem.antenna_port_modes:
        return []
    if surface != "study":
        raise ValueError("antenna port modes require the study API surface")
    lines = ["# Antenna port modes"]
    for mode in problem.antenna_port_modes:
        branches = ", ".join(
            "fm.AntennaPortBranch("
            f"id={_py_repr(branch.id)}, "
            f"inlet_terminal_ref={_py_repr(branch.inlet_terminal_ref)}, "
            f"outlet_terminal_ref={_py_repr(branch.outlet_terminal_ref)}, "
            f"signed_weight={_py_number(branch.signed_weight)})"
            for branch in mode.branches
        )
        normalization_expr = (f", schema_version={_py_repr(mode.schema_version)}, "
                              f"normalization={_render_source_cut_normalization(mode.normalization.to_ir())}"
                              if mode.normalization is not None else "")
        lines.append(
            "study.add_antenna_port_mode(port_mode=fm.AntennaPortMode("
            f"id={_py_repr(mode.id)}, "
            f"source_object_id={_py_repr(mode.source_object_id)}, "
            f"current_transport_id={_py_repr(mode.current_transport_id)}, "
            f"branches=({branches},), "
            f"normalization_current_a={_py_number(mode.normalization_current_a)}{normalization_expr}))"
        )
    return lines


def _render_field_target_payload_expr(value: object) -> str:
    target = _normalize_mapping(value)
    if target.get("kind") not in {"global", "object", "region"}:
        raise ValueError("antenna target must have a supported kind")
    if set(target) - {"kind", "object_id", "region_id"}:
        raise ValueError("antenna target contains unsupported fields")
    return f"fm.FieldTarget(**{_py_literal(target)})"


def _source_preparation_capture_records(loaded: LoadedProblem) -> dict[str, dict[str, object]]:
    records = {}
    root = loaded.source_path.parent
    problems = [loaded.problem, loaded.workspace_problem, *(stage.problem for stage in loaded.stages)]
    for problem in problems:
        if problem is None:
            continue
        for stage in problem.antenna_field_solve_stages:
            asset = stage.retained_source_preparation
            if asset is not None:
                path = asset.resolved_source(root)
                reference = asset.to_ir(source_root=root)
                records[reference["asset_id"]] = {"asset_id": reference["asset_id"],
                    "relative_path": "source/" + path.relative_to(root).as_posix(),
                    "absolute_path": str(path), "sha256": asset.content_sha256}
    return records


def _source_preparation_from_capture(reference, records):
    import hashlib
    from fullmag.model.antenna import AntennaSourcePreparationAsset
    from fullmag.runtime.antenna_source_preparation import MAX_ASSET_BYTES
    if not isinstance(reference, dict) or set(reference) != {"asset_id", "content_sha256"}:
        raise ValueError("source preparation export requires an exact immutable asset reference")
    record = (records or {}).get(reference["asset_id"])
    if not isinstance(record, Mapping):
        raise ValueError("source preparation export requires its immutable input closure")
    relative = record.get("relative_path")
    if (not isinstance(relative, str) or not relative.startswith("source/")
            or any(part in {"", ".", ".."} for part in relative.split("/"))
            or record.get("asset_id") != reference["asset_id"]
            or record.get("sha256") != reference["content_sha256"]
            or "script-file-" + hashlib.sha256(relative.encode()).hexdigest() != reference["asset_id"]):
        raise ValueError("source preparation export closure identity differs")
    source = record.get("absolute_path")
    if not isinstance(source, str):
        raise ValueError("source preparation export requires a resolved input path")
    path = Path(source)
    suffix = Path(relative.removeprefix("source/"))
    root = path
    for _ in suffix.parts:
        root = root.parent
    asset = AntennaSourcePreparationAsset(path, reference["content_sha256"])
    if asset.to_ir(source_root=root) != reference or path.relative_to(root).as_posix() != suffix.as_posix():
        raise ValueError("source preparation export path differs from immutable closure")
    with path.open("rb") as handle:
        data = handle.read(MAX_ASSET_BYTES + 1)
    if not data or len(data) > MAX_ASSET_BYTES or hashlib.sha256(data).hexdigest() != asset.content_sha256:
        raise ValueError("source preparation export bytes differ from immutable closure")
    return asset, root


def _render_antenna_field_solve_definition_expr(definition: dict[str, object], *, source_preparation_assets=None) -> str:
    scalar_fields = (
        "id", "source_object_id", "current_transport_id", "port_mode_ids",
        "model", "oersted_realization", "conductor_mesh_policy", "solver_policy",
    )
    args = [f"{field}={_py_literal(definition[field])}" for field in scalar_fields]
    if definition.get("surface_field_policy") is not None:
        args.append("surface_field_policy=fm.AntennaSurfaceFieldPolicy(**"
                    + _py_literal(_normalize_mapping(definition["surface_field_policy"])) + ")")
    if definition.get("retained_current_source") is not None:
        args.append("retained_current_source=fm.AntennaRetainedCurrentSource(**"
                    + _py_literal(_normalize_mapping(definition["retained_current_source"])) + ")")
    if definition.get("retained_source_preparation") is not None:
        asset, _ = _source_preparation_from_capture(definition["retained_source_preparation"], source_preparation_assets)
        args.append("retained_source_preparation=fm.AntennaSourcePreparationAsset("
                    f"source={_py_literal(str(asset.source))}, content_sha256={_py_literal(asset.content_sha256)})")
    if definition.get("conservative_current_view_ref") is not None:
        args.append(
            "conservative_current_view_ref="
            + _py_literal(definition["conservative_current_view_ref"])
        )
    args.append(
        "field_sampling_domain="
        + _render_field_target_payload_expr(definition["field_sampling_domain"])
    )
    targets = definition.get("target_refs")
    outputs = definition.get("outputs")
    if not isinstance(targets, list) or not isinstance(outputs, list):
        raise ValueError("antenna solve definition requires target_refs and outputs")
    args.append(
        "target_refs=["
        + ", ".join(_render_field_target_payload_expr(target) for target in targets)
        + "]"
    )
    args.append(
        "outputs=["
        + ", ".join(
            f"fm.AntennaNamedOutput(**{_py_literal(_normalize_mapping(output))})"
            for output in outputs
        )
        + "]"
    )
    return f"fm.AntennaFieldSolveStage({', '.join(args)})"


def _render_antenna_solution_ref_expr(value: object) -> str:
    reference = _normalize_mapping(value)
    kind = reference.get("kind")
    if kind == "stage_output":
        return (
            "fm.AntennaStageOutputRef("
            f"stage_id={_py_literal(reference['stage_id'])}, "
            f"output_id={_py_literal(reference['output_id'])})"
        )
    if kind in {None, "resolved_asset"}:
        args = ", ".join(
            f"{field}={_py_literal(reference[field])}"
            for field in ("stage_id", "output_id", "asset_id", "content_digest")
        )
        return f"fm.AntennaFieldSolutionRef({args})"
    raise ValueError(f"unsupported antenna solution reference kind: {kind}")


def _render_antenna_spectrum_request_expr(request: dict[str, object]) -> str:
    args = [
        f"id={_py_literal(request['id'])}",
        f"solution_ref={_render_antenna_solution_ref_expr(request['solution_ref'])}",
        f"target={_render_field_target_payload_expr(request['target'])}",
        f"sampling_plane=fm.AntennaSpectrumSamplingPlane(**{_py_literal(_normalize_mapping(request['sampling_plane']))})",
    ]
    for field in ("transform", "window", "normalization", "component", "output_id"):
        args.append(f"{field}={_py_literal(request[field])}")
    if "nonuniform_k_grid" in request:
        args.append(
            "nonuniform_k_grid=fm.AntennaSpectrumKGrid(**"
            + _py_literal(_normalize_mapping(request["nonuniform_k_grid"]))
            + ")"
        )
    for field in ("port_mode_id", "mode_basis_ref"):
        if field in request:
            args.append(f"{field}={_py_literal(request[field])}")
    if "equilibrium_ref" in request:
        reference = request["equilibrium_ref"]
        if isinstance(reference, dict):
            kind = reference.get("kind")
            if kind == "stage_output":
                allowed = {"kind", "stage_id", "output_id"}
                constructor = "EquilibriumStageOutputRef"
            elif kind == "artifact":
                allowed = {"kind", "asset_id", "equilibrium_id", "content_digest"}
                constructor = "EquilibriumArtifactRef"
            else:
                raise ValueError("unknown equilibrium reference kind")
            if set(reference) != allowed:
                raise ValueError("equilibrium reference has missing or unknown fields")
            arguments = ", ".join(f"{key}={_py_literal(reference[key])}" for key in reference if key != "kind")
            args.append(f"equilibrium_ref=fm.{constructor}({arguments})")
        else:
            args.append(f"equilibrium_ref={_py_literal(reference)}")
    return f"fm.AntennaSpectrumRequest({', '.join(args)})"


def _render_antenna_projection_expr(projection: dict[str, object]) -> str:
    return (
        "fm.AntennaTargetProjection("
        f"id={_py_literal(projection['id'])}, "
        f"solution={_render_antenna_solution_ref_expr(projection['solution'])}, "
        f"target={_render_field_target_payload_expr(projection['target'])}, "
        f"output_id={_py_literal(projection['output_id'])})"
    )


def _render_solved_antenna_drive_expr(drive: dict[str, object]) -> str:
    args = [
        f"{field}={_py_literal(drive[field])}"
        for field in ("id", "name", "projection_ref", "port_mode_id", "peak_current_a", "time_origin")
    ]
    args.append(f"waveform={_render_waveform_override(_normalize_mapping(drive['waveform']))}")
    activation = _normalize_mapping(drive.get("activation"))
    if activation.get("kind") == "all_time_evolution":
        args.append("activation=fm.DriveActivation.all_time_evolution()")
    elif activation.get("kind") == "stage_ids":
        args.append(
            "activation=fm.DriveActivation.stage_ids("
            + _py_literal(activation["stage_ids"])
            + ")"
        )
    else:
        raise ValueError("unsupported solved antenna drive activation")
    if "bandwidth_declaration" in drive:
        bandwidth = _normalize_mapping(drive["bandwidth_declaration"])
        args.append(
            "bandwidth_declaration=fm.AntennaWaveformBandwidthDeclaration("
            f"f_max_hz={_py_literal(bandwidth['f_max_hz'])})"
        )
    return f"fm.SolvedAntennaDrive({', '.join(args)})"


def _render_spatial_profile_expr(profile: object) -> str:
    if isinstance(profile, UniformFieldProfile):
        return "fm.UniformFieldProfile()"
    if isinstance(profile, SincFieldProfile):
        kwargs = [
            f"axis={_py_tuple3(profile.axis)}",
            f"period_m={_py_number(profile.period_m)}",
        ]
        if abs(profile.center_m) > 0.0:
            kwargs.append(f"center_m={_py_number(profile.center_m)}")
        if profile.width_m is not None:
            kwargs.append(f"width_m={_py_number(profile.width_m)}")
        if profile.window != "none":
            kwargs.append(f"window={_py_repr(profile.window)}")
        return f"fm.SincFieldProfile({', '.join(kwargs)})"
    if isinstance(profile, GaussianPlaneWaveFieldProfile):
        kwargs = [
            f"center_x_m={_py_number(profile.center_x_m)}",
            f"center_y_m={_py_number(profile.center_y_m)}",
            f"carrier_origin_x_m={_py_number(profile.carrier_origin_x_m)}",
            f"sigma_x_m={_py_number(profile.sigma_x_m)}",
            f"sigma_y_m={_py_number(profile.sigma_y_m)}",
            f"wavelength_m={_py_number(profile.wavelength_m)}",
        ]
        if abs(profile.carrier_phase_rad) > 0.0:
            kwargs.append(f"carrier_phase_rad={_py_number(profile.carrier_phase_rad)}")
        return f"fm.GaussianPlaneWaveFieldProfile({', '.join(kwargs)})"
    if isinstance(profile, GeometryMaskFieldProfile):
        return (
            "fm.GeometryMaskFieldProfile("
            f"object_id={_py_repr(profile.object_id)}, "
            f"envelope={_render_spatial_profile_expr(profile.envelope)})"
        )
    raise TypeError(f"unsupported field profile {type(profile).__name__}")


def _render_drive_activation_expr(activation: DriveActivation) -> str:
    if activation.kind == "all_time_evolution":
        return "fm.DriveActivation.all_time_evolution()"
    return f"fm.DriveActivation.stage_ids({_py_literal(list(activation.stage_ids_value))})"


def _render_regional_field_drive_expr(drive: RegionalFieldDrive) -> str:
    kwargs = [
        f"id={_py_repr(drive.id)}",
        f"name={_py_repr(drive.name)}",
        f"target={_render_field_target_expr(drive.target)}",
        f"amplitude_B_T={_py_number(drive.amplitude_B_T)}",
        f"direction={_py_tuple3(drive.direction)}",
        f"spatial_profile={_render_spatial_profile_expr(drive.spatial_profile)}",
        f"waveform={_render_time_dependence_expr(drive.waveform)}",
        f"time_origin={_py_repr(drive.time_origin)}",
        f"activation={_render_drive_activation_expr(drive.activation)}",
    ]
    if not drive.enabled:
        kwargs.append("enabled=False")
    if drive.migration is not None:
        kwargs.append(f"migration={_py_literal(drive.migration)}")
    return f"fm.RegionalFieldDrive({', '.join(kwargs)})"


def _render_regional_field_drive_payload_expr(drive: dict[str, object]) -> str:
    target = _normalize_mapping(drive.get("target"))
    target_kind = str(target.get("kind") or "")
    if target_kind == "global":
        target_expr = "fm.FieldTarget.global_domain()"
    elif target_kind == "object":
        target_expr = f"fm.FieldTarget.object({_py_repr(str(target.get('object_id') or ''))})"
    elif target_kind == "region":
        target_expr = (
            "fm.FieldTarget.region("
            f"{_py_repr(str(target.get('object_id') or ''))}, "
            f"{_py_repr(str(target.get('region_id') or ''))})"
        )
    else:
        raise ValueError(f"unsupported field target kind: {target_kind}")

    profile = _normalize_mapping(drive.get("spatial_profile"))
    profile_kind = str(profile.get("kind") or "")
    if profile_kind == "uniform":
        profile_expr = "fm.UniformFieldProfile()"
    elif profile_kind == "sinc":
        profile_args = [
            f"axis={_py_literal(profile.get('axis'))}",
            f"period_m={_py_number(float(profile.get('period_m', 0.0)))}",
        ]
        if abs(float(profile.get("center_m", 0.0))) > 0.0:
            profile_args.append(f"center_m={_py_number(float(profile['center_m']))}")
        if profile.get("width_m") is not None:
            profile_args.append(f"width_m={_py_number(float(profile['width_m']))}")
        if profile.get("window") not in (None, "none"):
            profile_args.append(f"window={_py_repr(str(profile['window']))}")
        profile_expr = f"fm.SincFieldProfile({', '.join(profile_args)})"
    elif profile_kind == "geometry_mask":
        envelope = _normalize_mapping(profile.get("envelope"))
        profile_expr = (
            "fm.GeometryMaskFieldProfile("
            f"object_id={_py_repr(str(profile.get('object_id') or ''))}, "
            f"envelope={_render_field_profile_payload_expr(envelope)})"
        )
    elif profile_kind == "gaussian_plane_wave":
        profile_args = [
            f"center_x_m={_py_number(float(profile.get('center_x_m', 0.0)))}",
            f"center_y_m={_py_number(float(profile.get('center_y_m', 0.0)))}",
            f"carrier_origin_x_m={_py_number(float(profile.get('carrier_origin_x_m', 0.0)))}",
            f"sigma_x_m={_py_number(float(profile.get('sigma_x_m', 0.0)))}",
            f"sigma_y_m={_py_number(float(profile.get('sigma_y_m', 0.0)))}",
            f"wavelength_m={_py_number(float(profile.get('wavelength_m', 0.0)))}",
        ]
        if abs(float(profile.get("carrier_phase_rad", 0.0))) > 0.0:
            profile_args.append(
                f"carrier_phase_rad={_py_number(float(profile['carrier_phase_rad']))}"
            )
        profile_expr = f"fm.GaussianPlaneWaveFieldProfile({', '.join(profile_args)})"
    else:
        raise ValueError(f"unsupported field profile kind: {profile_kind}")

    activation = _normalize_mapping(drive.get("activation"))
    activation_kind = str(activation.get("kind") or "all_time_evolution")
    if activation_kind == "all_time_evolution":
        activation_expr = "fm.DriveActivation.all_time_evolution()"
    elif activation_kind == "stage_ids":
        activation_expr = (
            "fm.DriveActivation.stage_ids("
            f"{_py_literal(activation.get('stage_ids') or [])})"
        )
    else:
        raise ValueError(f"unsupported drive activation kind: {activation_kind}")

    waveform = _normalize_mapping(drive.get("waveform"))
    kwargs = [
        f"id={_py_repr(str(drive.get('id') or ''))}",
        f"name={_py_repr(str(drive.get('name') or ''))}",
        f"target={target_expr}",
        f"amplitude_B_T={_py_number(float(drive.get('amplitude_B_T', 0.0)))}",
        f"direction={_py_literal(drive.get('direction'))}",
        f"spatial_profile={profile_expr}",
        f"waveform={_render_waveform_override(waveform)}",
        f"time_origin={_py_repr(str(drive.get('time_origin') or 'stage_local'))}",
        f"activation={activation_expr}",
    ]
    if drive.get("enabled") is False:
        kwargs.append("enabled=False")
    migration = drive.get("migration")
    if isinstance(migration, dict):
        kwargs.append(f"migration={_py_literal(migration)}")
    return f"fm.RegionalFieldDrive({', '.join(kwargs)})"


def _render_field_profile_payload_expr(profile: dict[str, object]) -> str:
    kind = str(profile.get("kind") or "")
    if kind == "uniform":
        return "fm.UniformFieldProfile()"
    if kind == "sinc":
        args = [
            f"axis={_py_literal(profile.get('axis'))}",
            f"period_m={_py_number(float(profile.get('period_m', 0.0)))}",
        ]
        if abs(float(profile.get("center_m", 0.0))) > 0.0:
            args.append(f"center_m={_py_number(float(profile['center_m']))}")
        if profile.get("width_m") is not None:
            args.append(f"width_m={_py_number(float(profile['width_m']))}")
        if profile.get("window") not in (None, "none"):
            args.append(f"window={_py_repr(str(profile['window']))}")
        return f"fm.SincFieldProfile({', '.join(args)})"
    if kind == "gaussian_plane_wave":
        args = [
            f"center_x_m={_py_number(float(profile.get('center_x_m', 0.0)))}",
            f"center_y_m={_py_number(float(profile.get('center_y_m', 0.0)))}",
            f"carrier_origin_x_m={_py_number(float(profile.get('carrier_origin_x_m', 0.0)))}",
            f"sigma_x_m={_py_number(float(profile.get('sigma_x_m', 0.0)))}",
            f"sigma_y_m={_py_number(float(profile.get('sigma_y_m', 0.0)))}",
            f"wavelength_m={_py_number(float(profile.get('wavelength_m', 0.0)))}",
        ]
        if abs(float(profile.get("carrier_phase_rad", 0.0))) > 0.0:
            args.append(
                f"carrier_phase_rad={_py_number(float(profile['carrier_phase_rad']))}"
            )
        return f"fm.GaussianPlaneWaveFieldProfile({', '.join(args)})"
    raise ValueError(f"unsupported field profile kind: {kind}")


def _render_field_drives(
    problem: Problem,
    *,
    surface: str,
    overrides: Mapping[str, object] | None = None,
) -> list[str]:
    override_payload = overrides or {}
    if "field_drives" in override_payload:
        raw_drives = override_payload["field_drives"]
        if not isinstance(raw_drives, list):
            raise ValueError("field_drives override must be a list")
        if any(not isinstance(drive, Mapping) for drive in raw_drives):
            raise ValueError("each field_drives override entry must be an object")
        expressions = [
            _render_regional_field_drive_payload_expr(dict(drive))
            for drive in raw_drives
        ]
    else:
        expressions = [
            _render_regional_field_drive_expr(drive) for drive in problem.field_drives
        ]
    if not expressions:
        return []
    lines = ["# Regional field drives"]
    for expression in expressions:
        if surface == "study":
            lines.append(f"study.field_drives.add({expression})")
        else:
            lines.append(f"fm.field_drive({expression})")
    return lines


_MASK_MATH_NAMES = (
    "pi", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
    "sinh", "cosh", "tanh", "exp", "log", "sqrt",
)
_IDENTIFIER_TOKEN = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def _mask_field_drive_payloads(
    problem: Problem,
    overrides: Mapping[str, object] | None,
) -> list[dict[str, object]]:
    """Mask antennas of the script: the builder's list replaces the loaded one."""
    override_payload = overrides or {}
    if "mask_field_drives" in override_payload:
        raw = override_payload["mask_field_drives"]
        if not isinstance(raw, list) or any(not isinstance(item, Mapping) for item in raw):
            raise ValueError("mask_field_drives override must be a list of objects")
        return [copy.deepcopy(dict(item)) for item in raw]
    return [antenna.to_ir() for antenna in problem.mask_field_drives]


def _canonical_function_ir(value: object) -> tuple[object, ...] | None:
    """Equations and values of a ``FunctionIR``, independent of how its JSON was written.

    Legacy ``^`` is read as ``**``, so a stored ready-antenna term still matches its rebuild.
    """
    function = _normalize_mapping(value)
    if not function:
        return None
    return (
        str(function.get("expression_version") or ""),
        str(function.get("name") or ""),
        tuple((str(item["name"]), float(item["value"])) for item in function.get("parameters") or []),
        tuple(
            (str(item["name"]), _field_expr_as_python(str(item["expression"])))
            for item in function.get("locals") or []
        ),
        tuple(_field_expr_as_python(str(output)) for output in function.get("outputs") or []),
    )


def _library_call_reproduces(origin: Mapping[str, object], run: Sequence[Mapping[str, object]]) -> bool:
    """Calling the ready antenna again with the stored arguments gives exactly these terms."""
    from fullmag.antennas import rebuild
    from fullmag.model.mask_function import MaskFunction

    arguments = _normalize_mapping(origin.get("arguments"))
    for position, term in enumerate(run):
        other = _normalize_mapping(term.get("origin"))
        if (
            other.get("function") != origin.get("function")
            or _normalize_mapping(other.get("arguments")) != arguments
            or other.get("output_index") != position
        ):
            return False
    try:
        pairs = rebuild(str(origin.get("function")), arguments)
    except (TypeError, ValueError):
        return False
    if len(pairs) != len(run):
        return False
    for (field, drive), term in zip(pairs, run):
        mask = _normalize_mapping(term.get("mask"))
        if not isinstance(field, MaskFunction) or mask.get("kind") != "function":
            return False
        if _canonical_function_ir(field.to_ir()) != _canonical_function_ir(mask.get("function")):
            return False
        expected_time = None if drive is None else _canonical_function_ir(drive.to_ir())
        if expected_time != _canonical_function_ir(term.get("time")):
            return False
    return True


def _library_call_runs(payload: Mapping[str, object]) -> dict[int, tuple[int, dict[str, object]]]:
    """Terms exported as one ready-antenna call: first term index -> (term count, origin).

    A run is a block of consecutive terms of one call (``origin.call_index``) with
    output indices 0..n-1. It is exported as the call only when the call rebuilds
    the same equations and values; otherwise (for example after an Update) its
    terms are exported as functions, so the exported script never changes a term.
    """
    terms = [_normalize_mapping(term) for term in payload.get("terms") or []]
    runs: dict[int, tuple[int, dict[str, object]]] = {}
    index = 0
    while index < len(terms):
        origin = _normalize_mapping(terms[index].get("origin"))
        if not origin:
            index += 1
            continue
        end = index + 1
        while end < len(terms) and (
            _normalize_mapping(terms[end].get("origin")).get("call_index") == origin.get("call_index")
        ):
            end += 1
        if _library_call_reproduces(origin, terms[index:end]):
            runs[index] = (end - index, origin)
        index = end
    return runs


def _mask_library_imports(payloads: Sequence[Mapping[str, object]]) -> list[str]:
    """``from <module> import <ready antenna>`` lines for the calls the script repeats."""
    modules: dict[str, set[str]] = {}
    for payload in payloads:
        for _, origin in _library_call_runs(payload).values():
            module, name = str(origin["function"]).rsplit(".", 1)
            modules.setdefault(module, set()).add(name)
    return [f"from {module} import {', '.join(sorted(names))}" for module, names in sorted(modules.items())]


def _mask_functions(payload: Mapping[str, object]) -> list[tuple[str, Mapping[str, object]]]:
    functions: list[tuple[str, Mapping[str, object]]] = []
    library_terms = {
        position
        for start, (count, _) in _library_call_runs(payload).items()
        for position in range(start, start + count)
    }
    for index, term in enumerate(payload.get("terms") or []):
        if index in library_terms:
            continue
        mask = _normalize_mapping(_normalize_mapping(term).get("mask"))
        if mask.get("kind") == "function":
            functions.append(("mask", _normalize_mapping(mask.get("function"))))
        time = _normalize_mapping(term).get("time")
        if time is not None:
            functions.append(("time", _normalize_mapping(time)))
    return functions


def _field_expr_as_python(text: str) -> str:
    """``field_expr.v1`` text is a Python expression; ``^`` is the legacy spelling of ``**``.

    Equations stored before ``**`` became canonical use ``^``; both are the same
    operator with the same precedence, so the replacement is exact.
    """
    return text.replace("^", "**")


def _mask_math_names(payloads: Sequence[Mapping[str, object]]) -> list[str]:
    used: set[str] = set()
    for payload in payloads:
        for _, function in _mask_functions(payload):
            texts = [str(local["expression"]) for local in function.get("locals") or []]
            texts.extend(str(output) for output in function.get("outputs") or [])
            for text in texts:
                used.update(_IDENTIFIER_TOKEN.findall(text))
    return sorted(name for name in _MASK_MATH_NAMES if name in used)


def _unique_identifier(base: str, taken: set[str]) -> str:
    candidate = re.sub(r"[^A-Za-z0-9_]", "_", base) or "antenna"
    if candidate[0].isdigit() or keyword.iskeyword(candidate):
        candidate = f"antenna_{candidate}"
    name = candidate
    suffix = 2
    while name in taken:
        name = f"{candidate}_{suffix}"
        suffix += 1
    taken.add(name)
    return name


def _render_mask_function_def(kind: str, name: str, function: Mapping[str, object]) -> list[str]:
    """``def`` of a mask (``x, y, z`` -> tuple), time (``t``) or field
    (``x, y, z`` -> number) function."""
    variables = ["x", "y", "z"] if kind in ("mask", "field") else ["t"]
    parameters = [str(item["name"]) for item in function.get("parameters") or []]
    lines = [f"def {name}({', '.join([*variables, *parameters])}):"]
    for local in function.get("locals") or []:
        lines.append(f"    {local['name']} = {_field_expr_as_python(str(local['expression']))}")
    outputs = [_field_expr_as_python(str(output)) for output in function.get("outputs") or []]
    if kind == "mask":
        lines.append(f"    return ({', '.join(outputs)})")
    else:
        lines.append(f"    return {outputs[0]}")
    return lines


def _render_mask_function_call(kind: str, name: str, function: Mapping[str, object]) -> str:
    # Exact literals: a mask parameter must survive the round trip bit for bit.
    values = [
        f"{item['name']}={_py_float_roundtrip(float(item['value']))}"
        for item in function.get("parameters") or []
    ]
    return f"fm.{kind}({', '.join([name, *values])})"


def _render_vector_mask_expr(mask: Mapping[str, object]) -> str:
    """An array mask written by a loop: the script carries its data (sha256 checked)."""
    def triple(key: str) -> str:
        return "(" + ", ".join(_py_float_roundtrip(float(value)) for value in mask[key]) + ")"

    size = ", ".join(str(int(value)) for value in mask["size"])
    return (
        "fm.VectorMask.from_data("
        f"encoding={_py_repr(str(mask['encoding']))}, "
        f"sha256={_py_repr(str(mask['sha256']))}, "
        f"size=({size}), cell={triple('cell_m')}, origin={triple('origin_m')}, "
        f"data={_py_repr(str(mask['data']))})"
    )


def _render_mask_activation_expr(value: object) -> str:
    activation = _normalize_mapping(value)
    if not activation or activation.get("kind") == "all_time_evolution":
        return "fm.DriveActivation.all_time_evolution()"
    if activation.get("kind") == "stage_ids":
        return f"fm.DriveActivation.stage_ids({_py_literal(list(activation.get('stage_ids') or []))})"
    raise ValueError(f"unsupported mask antenna activation {activation!r}")


def _mask_parameter_updates(
    before: Mapping[str, object], after: Mapping[str, object]
) -> list[str] | None:
    """``.with_parameters(...)`` calls turning antenna ``before`` into ``after``.

    ``None`` when the two differ in anything but parameter values, or when the
    ready-antenna ``origin`` of a term does not follow ``with_parameters`` (it
    keeps the origin of an unchanged term and drops that of a changed one).
    """

    def values(function: object) -> dict[str, float]:
        if not isinstance(function, Mapping):
            return {}
        return {
            str(item["name"]): float(item["value"])
            for item in function.get("parameters") or []
            if isinstance(item, Mapping) and "name" in item and "value" in item
        }

    def skeleton(value: object) -> object:
        if isinstance(value, Mapping):
            return {
                key: (
                    [{"name": item.get("name")} if isinstance(item, Mapping) else item for item in item_value]
                    if key == "parameters" and isinstance(item_value, list)
                    else skeleton(item_value)
                )
                for key, item_value in value.items()
                if key not in {"origin", "source"}
            }
        if isinstance(value, list):
            return [skeleton(item) for item in value]
        return value

    if skeleton(before) != skeleton(after):
        return None
    calls: list[str] = []
    old_terms = list(before.get("terms") or [])
    new_terms = list(after.get("terms") or [])
    for index, (old, new) in enumerate(zip(old_terms, new_terms)):
        parts = []
        for part, argument in (("mask", "mask_parameters"), ("time", "time_parameters")):
            old_function, new_function = old.get(part), new.get(part)
            if part == "mask":
                old_function = (old_function or {}).get("function")
                new_function = (new_function or {}).get("function")
            changed = {
                name: value
                for name, value in values(new_function).items()
                if values(old_function).get(name) != value
            }
            if changed:
                rendered = ", ".join(
                    f"{_py_repr(name)}: {_py_float_roundtrip(value)}" for name, value in changed.items()
                )
                parts.append(f"{argument}={{{rendered}}}")
        if parts:
            calls.append(f".with_parameters(term={index}, {', '.join(parts)})")
            if new.get("origin") is not None:
                return None
        elif new.get("origin") != old.get("origin"):
            return None
    return calls


class _MaskAntennaRenderer:
    """Renders the mask antennas of one script; functions and variables are shared."""

    def __init__(self, *, reserved_names: set[str], source_root: Path) -> None:
        self._taken = (
            set(reserved_names)
            | set(_MASK_MATH_NAMES)
            | {"abs", "min", "max", "x", "y", "z", "t"}
        )
        from fullmag.antennas import READY_ANTENNAS

        self._taken |= {name.rsplit(".", 1)[-1] for name in READY_ANTENNAS}
        self._defs: dict[tuple[str, str], str] = {}
        # Every definition emitted for an id, in order: definition key -> variable.
        self._emitted: dict[str, dict[str, str]] = {}
        # The definition an id currently has; Update stages use its variable.
        self._active: dict[str, str] = {}
        # Ids removed by a stage: their next Add may carry another definition.
        self._removed: set[str] = set()
        self._source_root = source_root
        self._loop_names: tuple[str, str, str] | None = None

    def variable(self, drive_id: str) -> str | None:
        key = self._active.get(drive_id)
        return None if key is None else self._emitted[drive_id][key]

    def remove(self, drive_id: str) -> None:
        """A stage removed the antenna ``drive_id``."""
        if drive_id in self._active:
            self._removed.add(drive_id)

    def define(self, payload: Mapping[str, object]) -> tuple[str, list[str]]:
        """The antenna's variable and the lines that create it (none when already created).

        An id removed by a stage may be added again with another definition. A
        definition emitted before keeps its variable, so
        ``Add(a) -> Remove -> Add(a.with_parameters(...)) -> Remove -> Add(a)``
        adds ``a`` again. A new definition that differs only in parameter values
        becomes ``a_2 = a.with_parameters(...)``. Later Update stages use the
        variable of the definition added last.
        """
        drive_id = str(payload["id"])
        key = json.dumps(payload, sort_keys=True)
        emitted = self._emitted.get(drive_id)
        if emitted is not None:
            if drive_id not in self._removed and self._active[drive_id] != key:
                raise ValueError(
                    f"mask antenna {drive_id!r} is added with two different definitions; "
                    "give the changed antenna its own id, or remove it before adding "
                    "it again with new parameter values"
                )
            if key in emitted:
                variable, lines = emitted[key], []
            else:
                variable, lines = self._parameter_copy(drive_id, emitted, key)
            self._removed.discard(drive_id)
            self._active[drive_id] = key
            return variable, lines
        variable = _unique_identifier(drive_id, self._taken)
        self._emitted[drive_id] = {key: variable}
        self._active[drive_id] = key
        def_lines: list[str] = []
        position = [float(value) for value in payload.get("position_m") or (0.0, 0.0, 0.0)]
        arguments = [
            _render_field_target_payload_expr(payload.get("target")),
            _render_region_shape_expr_from_payload(
                payload.get("shape"), region_name=f"{drive_id}_support", source_root=self._source_root
            ),
            f"position=({', '.join(_py_float_roundtrip(value) for value in position)})",
            f"frame={_py_repr(str(payload.get('frame') or 'local'))}",
            f"time_origin={_py_repr(str(payload.get('time_origin') or 'stage_local'))}",
        ]
        activation = _normalize_mapping(payload.get("activation"))
        if activation and activation.get("kind") != "all_time_evolution":
            arguments.append(f"activation={_render_mask_activation_expr(activation)}")
        arguments.append(f"name={_py_repr(str(payload.get('name') or drive_id))}")
        arguments.append(f"id={_py_repr(drive_id)}")
        lines = [f"{variable} = study.add_simpleantenna.arbitrary_mask("]
        lines.extend(f"    {argument}," for argument in arguments)
        lines.append(")")
        terms = [_normalize_mapping(term) for term in payload.get("terms") or []]
        runs = _library_call_runs(payload)
        for index, term in enumerate(terms):
            if index in runs:
                count, origin = runs[index]
                names = [terms[position].get("name") for position in range(index, index + count)]
                lines.extend(self._library_call_lines(variable, origin, names))
            if any(start <= index < start + count for start, (count, _) in runs.items()):
                continue
            calls = []
            for kind in ("mask", "time"):
                if kind == "mask":
                    mask = _normalize_mapping(term.get("mask"))
                    if mask.get("kind") == "sampled":
                        calls.append(_render_vector_mask_expr(mask))
                        continue
                    function = _normalize_mapping(mask.get("function"))
                elif term.get("time") is None:
                    continue
                else:
                    function = _normalize_mapping(term.get("time"))
                name = self._function_name(kind, function, f"{variable}_{kind}_{index}", def_lines)
                calls.append(_render_mask_function_call(kind, name, function))
            if term.get("name") is not None:
                calls.append(f"name={_py_repr(str(term['name']))}")
            lines.append(f"{variable}.add({', '.join(calls)})")
        if payload.get("enabled") is False:
            lines.append(f"{variable}.enabled = False")
        return variable, [*def_lines, *lines]

    def _parameter_copy(
        self, drive_id: str, emitted: dict[str, str], key: str
    ) -> tuple[str, list[str]]:
        """``<id>_2 = <earlier variable>.with_parameters(...)`` for a new definition.

        The first definition emitted for the id that differs only in parameter
        values is the base; the original script usually derives its copies from
        the antenna it created.
        """
        after = json.loads(key)
        for base_key, base_variable in emitted.items():
            calls = _mask_parameter_updates(json.loads(base_key), after)
            if calls is not None:
                # A frozen copy, as ``antenna.with_parameters(...)`` in the original script.
                variable = _unique_identifier(drive_id, self._taken)
                emitted[key] = variable
                return variable, [f"{variable} = {base_variable}{''.join(calls)}"]
        raise ValueError(
            f"mask antenna {drive_id!r} is added again with a definition that cannot be "
            "written as with_parameters(...) of an earlier one: only parameter values may "
            "differ, a changed term has no ready-antenna origin and an unchanged term keeps "
            "it; give the changed antenna its own id"
        )

    def _library_call_lines(
        self,
        variable: str,
        origin: Mapping[str, object],
        names: Sequence[object],
    ) -> list[str]:
        """``for field, drive in <ready antenna>(...): antenna.add(field, drive)``."""
        from fullmag.antennas import READY_ANTENNAS

        if self._loop_names is None:
            self._loop_names = (
                _unique_identifier("field", self._taken),
                _unique_identifier("drive", self._taken),
                _unique_identifier("term_name", self._taken),
            )
        field, drive, term_name = self._loop_names
        function = str(origin["function"])
        order = [argument.name for argument in READY_ANTENNAS[function].arguments]
        arguments = _normalize_mapping(origin.get("arguments"))
        call = [
            f"{function.rsplit('.', 1)[-1]}(",
            *(
                f"    {name}={_py_float_roundtrip(float(arguments[name]))},"
                for name in sorted(arguments, key=order.index)
            ),
            ")",
        ]
        if len(names) == 1 or all(name is None for name in names):
            named = "" if names[0] is None or len(names) != 1 else f", name={_py_repr(str(names[0]))}"
            return [
                f"for {field}, {drive} in {call[0]}",
                *call[1:-1],
                "):",
                f"    {variable}.add({field}, {drive}{named})",
            ]
        literal = ", ".join("None" if name is None else _py_repr(str(name)) for name in names)
        return [
            f"for ({field}, {drive}), {term_name} in zip(",
            *(f"    {line}" for line in call),
            f"    ({literal}),",
            "):",
            f"    {variable}.add({field}, {drive}, name={term_name})",
        ]

    def _function_name(
        self,
        kind: str,
        function: Mapping[str, object],
        fallback: str,
        def_lines: list[str],
    ) -> str:
        # One def per function: the same name and the same equations. Two functions
        # with equal bodies but different names stay two defs, so their names
        # survive the round trip.
        body_key = json.dumps(
            {key: function.get(key) for key in ("name", "locals", "outputs")}
            | {"parameters": [item["name"] for item in function.get("parameters") or []]},
            sort_keys=True,
        )
        name = self._defs.get((kind, body_key))
        if name is None:
            name = _unique_identifier(str(function.get("name") or fallback), self._taken)
            self._defs[(kind, body_key)] = name
            def_lines.extend(_render_mask_function_def(kind, name, function))
            def_lines.extend(["", ""])
        return name


def _staged_mask_payloads(actions: Sequence[object]) -> list[dict[str, object]]:
    """Antennas introduced by add_mask_field_drive stage actions."""
    payloads: list[dict[str, object]] = []
    for action in actions:
        if not isinstance(action, Mapping) or action.get("kind") != "add_mask_field_drive":
            continue
        drive = action.get("drive")
        payload = drive.to_ir() if hasattr(drive, "to_ir") else drive
        if not isinstance(payload, Mapping):
            raise TypeError("add_mask_field_drive action requires a mask antenna")
        payloads.append(dict(payload))
    return payloads


def _render_add_mask_field_drive_lines(
    renderer: "_MaskAntennaRenderer",
    payload: Mapping[str, object],
    stage_id: str | None,
) -> list[str]:
    variable, definition = renderer.define(payload)
    call = variable if stage_id is None else f"{variable}, stage_id={_py_repr(stage_id)}"
    return [*definition, f"study.stages.add_field_drive({call})"]


def _render_update_mask_field_drive_line(
    renderer: "_MaskAntennaRenderer",
    action: Mapping[str, object],
    stage_id: str | None,
) -> str:
    drive_id = _text_value(action.get("drive_id"))
    if not drive_id:
        raise ValueError("update_mask_field_drive action requires drive_id")
    parts = [renderer.variable(drive_id) or _py_repr(drive_id)]
    for key in ("mask_parameters", "time_parameters"):
        values = _normalize_mapping(action.get(key))
        if values:
            rendered = ", ".join(
                f"{_py_repr(str(name))}: {_py_float_roundtrip(float(value))}"
                for name, value in values.items()
            )
            parts.append(f"{key}={{{rendered}}}")
    term = action.get("term")
    if term is not None:
        parts.append(f"term={_py_repr(term) if isinstance(term, str) else int(term)}")
    if stage_id is not None:
        parts.append(f"stage_id={_py_repr(stage_id)}")
    return f"study.stages.update_field_drive({', '.join(parts)})"


def _render_mask_field_drives(
    payloads: Sequence[Mapping[str, object]],
    renderer: _MaskAntennaRenderer,
) -> list[str]:
    """Whole-study mask antennas: definitions, then ``study.field_drives.add``."""
    if not payloads:
        return []
    lines = ["# Mask antennas (hand-written masks, ADR 0081)"]
    for payload in payloads:
        variable, definition = renderer.define(payload)
        lines.extend(definition)
        lines.append(f"study.field_drives.add({variable})")
        lines.append("")
    while lines and lines[-1] == "":
        lines.pop()
    return lines


def _render_planar_monitors(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    override = overrides.get("planar_monitors")
    if isinstance(override, list):
        payloads = [
            _normalize_mapping(item)
            for item in override
            if isinstance(item, dict)
        ]
    else:
        payloads = [monitor.to_ir() for monitor in problem.monitors]
    if not payloads:
        return []
    if surface != "study":
        raise ValueError("canonical planar monitor rewrite requires the study API surface")

    lines = ["# Planar monitors"]
    for payload in payloads:
        lines.append(
            "study.monitors.add_planar("
            f"monitor_id={_py_repr(str(payload.get('id', '')))}, "
            f"name={_py_repr(str(payload.get('name', '')))}, "
            f"target={_render_monitor_target(payload.get('target'))}, "
            f"frame={_render_planar_frame(payload.get('frame'))}, "
            f"operator={_render_planar_operator(payload.get('operator'))}"
            ")"
        )
    return lines


def _render_monitor_target(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = payload.get("kind")
    if kind == "magnetic_domain":
        return "fm.MonitorTarget.magnetic_domain()"
    if kind == "domain":
        return "fm.MonitorTarget.domain()"
    if kind == "object":
        return f"fm.MonitorTarget.object({_py_repr(str(payload.get('object_id', '')))})"
    if kind == "region":
        return (
            "fm.MonitorTarget.region("
            f"{_py_repr(str(payload.get('object_id', '')))}, "
            f"{_py_repr(str(payload.get('region_id', '')))}"
            ")"
        )
    raise ValueError(f"unsupported planar monitor target kind {kind!r}")


def _render_planar_extent(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = payload.get("kind")
    if kind == "explicit":
        return (
            "fm.PlanarExtent.explicit("
            f"u=({_py_repr(payload.get('u_min_m'))}, {_py_repr(payload.get('u_max_m'))}), "
            f"v=({_py_repr(payload.get('v_min_m'))}, {_py_repr(payload.get('v_max_m'))})"
            ")"
        )
    if kind in {"target_bounds", "magnetic_domain", "universe"}:
        return (
            f"fm.PlanarExtent.{kind}("
            f"padding={_py_repr(payload.get('padding_m', 0.0))}"
            ")"
        )
    raise ValueError(f"unsupported planar extent kind {kind!r}")


def _render_planar_frame(value: object) -> str:
    payload = _normalize_mapping(value)
    extent = _render_planar_extent(payload.get("extent"))
    preset = payload.get("preset")
    origin = payload.get("origin_m")
    if preset in {"xy", "xz", "yz"} and isinstance(origin, list) and len(origin) == 3:
        position_index = {"xy": 2, "xz": 1, "yz": 0}[str(preset)]
        return (
            f"fm.PlanarFrame.{preset}("
            f"position={_py_repr(origin[position_index])}, extent={extent}"
            ")"
        )
    return (
        "fm.PlanarFrame("
        f"origin={_py_repr(payload.get('origin_m'))}, "
        f"normal={_py_repr(payload.get('normal'))}, "
        f"u_axis={_py_repr(payload.get('u_axis'))}, "
        f"extent={extent}"
        ")"
    )


def _render_surface_boundary(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = payload.get("kind")
    if kind == "object_boundary":
        return "fm.SurfaceBoundary.object_boundary()"
    if kind == "region_boundary":
        return (
            "fm.SurfaceBoundary.region_boundary("
            f"{_py_repr(str(payload.get('region_id', '')))}"
            ")"
        )
    if kind == "named_surface":
        return (
            "fm.SurfaceBoundary.named("
            f"{_py_repr(str(payload.get('surface_id', '')))}"
            ")"
        )
    raise ValueError(f"unsupported surface boundary kind {kind!r}")


def _render_planar_operator(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = payload.get("kind")
    if kind == "plane_sample":
        return "fm.PlaneSample()"
    if kind == "slab_average":
        return f"fm.SlabAverage(thickness={_py_repr(payload.get('thickness_m'))})"
    if kind == "depth_projection":
        return (
            "fm.DepthProjection("
            f"reduction={_py_repr(payload.get('reduction'))}, "
            f"empty_policy={_py_repr(payload.get('empty_policy'))}"
            ")"
        )
    if kind == "surface_projection":
        return (
            "fm.SurfaceProjection("
            f"boundary={_render_surface_boundary(payload.get('boundary'))}, "
            f"visibility_policy={_py_repr(payload.get('visibility_policy'))}"
            ")"
        )
    raise ValueError(f"unsupported planar operator kind {kind!r}")


def _render_spin_torques(
    problem: Problem,
    *,
    surface: str,
    overrides: dict[str, object] | None = None,
) -> list[str]:
    """Render the spin_torques list as canonical script lines."""
    resolved_overrides = overrides or {}
    if "spin_torques" in resolved_overrides:
        override_modules = resolved_overrides["spin_torques"]
        if not isinstance(override_modules, list):
            raise ValueError("spin_torques override must be a list")
        modules: Sequence[object] = override_modules
    else:
        modules = problem.spin_torques
    if not modules:
        return []
    lines = ["# Spin torques"]
    for module in modules:
        if isinstance(module, dict):
            lines.append(_render_spin_torque_override(module))
            continue
        if isinstance(module, PrescribedSpinOrbitTorque):
            lines.append(_render_prescribed_sot_entry(module.to_ir_module()))
            continue
        if isinstance(module, SlonczewskiSTT):
            kwargs = []
            if module.formula_version == "slonczewski.fullmag.v2":
                assert module.id is not None and module.target is not None
                assert module.stack_normal is not None
                kwargs.append(f"id={_py_repr(module.id)}")
                kwargs.append(
                    "target=fm.RegionRef("
                    f"object_id={_py_repr(module.target.object_id)}, "
                    f"region_id={'None' if module.target.region_id is None else _py_repr(module.target.region_id)})"
                )
                kwargs.append(f"stack_normal={_py_tuple3(module.stack_normal)}")
                if module.interface_id is not None:
                    kwargs.append(f"interface_id={_py_repr(module.interface_id)}")
            if module.current_density is not None:
                kwargs.append(f"current_density={_py_tuple3(module.current_density)}")
            if module.current_source is not None:
                kwargs.append(f"current_source={_py_repr(module.current_source)}")
            kwargs.append(f"spin_polarization={_py_tuple3(module.spin_polarization)}")
            if module.degree != 0.4:
                kwargs.append(f"degree={_py_number(module.degree)}")
            if module.lambda_asymmetry != 1.0:
                kwargs.append(f"lambda_asymmetry={_py_number(module.lambda_asymmetry)}")
            if module.epsilon_prime != 0.0:
                kwargs.append(f"epsilon_prime={_py_number(module.epsilon_prime)}")
            if module.free_layer_thickness_m is not None:
                kwargs.append(f"free_layer_thickness_m={_py_number(module.free_layer_thickness_m)}")
            if module.formula_version == "slonczewski.legacy_fullmag.v0" and module.fixed_layer_position is not None:
                kwargs.append(f"fixed_layer_position={_py_repr(module.fixed_layer_position)}")
            if module.time_expression is not None:
                kwargs.append(f"time_expression={_render_time_expression(module.time_expression)}")
            lines.append(f"fm.SlonczewskiSTT({', '.join(kwargs)})")
            continue
        if isinstance(module, ZhangLiSTT):
            kwargs = []
            if module.current_density is not None:
                kwargs.append(f"current_density={_py_tuple3(module.current_density)}")
            if module.current_source is not None:
                kwargs.append(f"current_source={_py_repr(module.current_source)}")
            if module.degree != 0.4:
                kwargs.append(f"degree={_py_number(module.degree)}")
            if module.beta != 0.0:
                kwargs.append(f"beta={_py_number(module.beta)}")
            if module.formula_version in {"zhang_li.fullmag.v1", "zhang_li.mumax3.v1"}:
                assert module.id is not None and module.target is not None
                assert module.lande_g is not None
                kwargs.append(f"id={_py_repr(module.id)}")
                kwargs.append(
                    "target=fm.RegionRef("
                    f"object_id={_py_repr(module.target.object_id)}, "
                    f"region_id={'None' if module.target.region_id is None else _py_repr(module.target.region_id)})"
                )
                kwargs.append(f"lande_g={_py_number(module.lande_g)}")
                if module.formula_version == "zhang_li.mumax3.v1":
                    kwargs.append(
                        f"operator_version={_py_repr(module.operator_version or 'zl_mumax3_central_v1')}"
                    )
            lines.append(f"fm.ZhangLiSTT({', '.join(kwargs)})")
            continue
        if isinstance(module, InterfaceCppSTT):
            kwargs = []
            if module.current_density is not None:
                kwargs.append(f"current_density={_py_tuple3(module.current_density)}")
            if module.current_source is not None:
                kwargs.append(f"current_source={_py_repr(module.current_source)}")
            kwargs.append(f"spin_polarization={_py_tuple3(module.spin_polarization)}")
            kwargs.append(f"interface_normal={_py_tuple3(module.interface_normal)}")
            if module.degree != 0.4:
                kwargs.append(f"degree={_py_number(module.degree)}")
            if module.lambda_asymmetry != 1.0:
                kwargs.append(f"lambda_asymmetry={_py_number(module.lambda_asymmetry)}")
            if module.epsilon_prime != 0.0:
                kwargs.append(f"epsilon_prime={_py_number(module.epsilon_prime)}")
            lines.append(f"fm.InterfaceCppSTT({', '.join(kwargs)})")
            continue
        if isinstance(module, CanonicalDriftDiffusionSpinTorque):
            lines.append(
                "fm.DriftDiffusionSpinTorque("
                f"id={_py_repr(module.id)}, "
                f"solve_id={_py_repr(module.solve_id)}, "
                f"target={_render_region_ref_payload(module.target.to_ir())})"
            )
            continue
        if isinstance(module, LegacyDriftDiffusionSpinTorque):
            kwargs = []
            if module.current_density is not None:
                kwargs.append(f"current_density={_py_tuple3(module.current_density)}")
            if module.current_source is not None:
                kwargs.append(f"current_source={_py_repr(module.current_source)}")
            kwargs.append(f"spin_polarization={_py_tuple3(module.spin_polarization)}")
            if module.degree != 0.4:
                kwargs.append(f"degree={_py_number(module.degree)}")
            if module.beta != 0.0:
                kwargs.append(f"beta={_py_number(module.beta)}")
            kwargs.append(f"spin_diffusion_length_m={_py_number(module.spin_diffusion_length_m)}")
            lines.append(f"fm.DriftDiffusionSpinTorque({', '.join(kwargs)})")
            continue
        if isinstance(module, SpinOrbitTorque):
            lines.append(_render_prescribed_sot_entry(module.to_ir_module()))
            continue
        raise ValueError(
            f"canonical flat-script rewrite does not yet support spin torque {type(module).__name__}"
        )
    register = _surface_call(surface, "spin_torque")
    return [lines[0], *(f"{register}({expression})" for expression in lines[1:])]


def _required_entry(entry: Mapping[str, object], key: str, *, context: str) -> object:
    if key not in entry:
        raise ValueError(f"{context} entry is missing required field {key!r}")
    return entry[key]


def _required_roundtrip_number(
    entry: Mapping[str, object], key: str, *, context: str
) -> str:
    value = _required_entry(entry, key, context=context)
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{context}.{key} must be a finite number")
    candidate = float(value)
    if not math.isfinite(candidate):
        raise ValueError(f"{context}.{key} must be a finite number")
    return repr(value)


def _roundtrip_literal(value: object, *, context: str) -> str:
    if isinstance(value, bool):
        return "True" if value else "False"
    if isinstance(value, (int, float)):
        if not math.isfinite(float(value)):
            raise ValueError(f"{context} must contain only finite numbers")
        return repr(value)
    if isinstance(value, str):
        return _py_repr(value)
    if isinstance(value, (list, tuple)):
        opening, closing = ("[", "]") if isinstance(value, list) else ("(", ")")
        return opening + ", ".join(
            _roundtrip_literal(item, context=context) for item in value
        ) + closing
    if isinstance(value, dict):
        return "{" + ", ".join(
            f"{_py_repr(str(key))}: {_roundtrip_literal(item, context=context)}"
            for key, item in sorted(value.items())
        ) + "}"
    raise ValueError(f"{context} contains unsupported value {type(value).__name__}")


def _required_nonempty_string(
    entry: Mapping[str, object], key: str, *, context: str
) -> str:
    value = _required_entry(entry, key, context=context)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{context}.{key} must be a non-empty string")
    return value


def _reject_unexpected_fields(
    entry: Mapping[str, object], allowed: set[str], *, context: str
) -> None:
    unexpected = sorted(set(entry) - allowed)
    if unexpected:
        raise ValueError(f"{context} has unsupported fields {unexpected!r}")


def _required_mapping(entry: Mapping[str, object], key: str, *, context: str) -> Mapping[str, object]:
    value = _required_entry(entry, key, context=context)
    if not isinstance(value, dict):
        raise ValueError(f"{context}.{key} must be an object")
    return value


def _required_vec3(entry: Mapping[str, object], key: str, *, context: str) -> Sequence[object]:
    value = _required_entry(entry, key, context=context)
    if not isinstance(value, (list, tuple)) or len(value) != 3:
        raise ValueError(f"{context}.{key} must be a three-component vector")
    for index, component in enumerate(value):
        if isinstance(component, bool) or not isinstance(component, (int, float)):
            raise ValueError(f"{context}.{key}[{index}] must be a finite number")
        if not math.isfinite(float(component)):
            raise ValueError(f"{context}.{key}[{index}] must be a finite number")
    return value


def _render_region_ref(entry: Mapping[str, object]) -> str:
    object_id = _required_nonempty_string(
        entry, "object_id", context="prescribed_sot.target"
    )
    kwargs = [_py_repr(object_id)]
    if "region_id" in entry:
        region_id = entry["region_id"]
        if not isinstance(region_id, str) or not region_id.strip():
            raise ValueError("prescribed_sot.target.region_id must be a non-empty string")
        kwargs.append(_py_repr(region_id))
    return f"fm.RegionRef({', '.join(kwargs)})"


def _render_time_expression(expression: TimeExpression) -> str:
    return (
        f"fm.TimeExpression({_py_repr(expression.source)}, "
        f"constants={_roundtrip_literal(dict(expression.constants), context='time_expression.constants')}, "
        f"event_times_s={_roundtrip_literal(list(expression.event_times_s), context='time_expression.event_times_s')})"
    )


def _render_sot_envelope(entry: Mapping[str, object]) -> str:
    kind = _required_entry(entry, "kind", context="prescribed_sot.drive.envelope")
    context = f"prescribed_sot.drive.envelope[{kind}]"
    allowed_by_kind = {
        "constant": {"kind", "value"},
        "sinusoidal": {"kind", "amplitude", "frequency_hz", "phase_rad", "offset"},
        "pulse": {"kind", "amplitude", "t_on_s", "t_off_s"},
        "piecewise_linear": {"kind", "points"},
        "sinc": {"kind", "amplitude", "center_s", "bandwidth_hz", "offset"},
        "tabulated": {
            "kind", "artifact_ref", "interpolation", "extrapolation", "bandwidth_hz",
        },
    }
    allowed = allowed_by_kind.get(str(kind))
    if allowed is None:
        raise ValueError(f"unsupported prescribed SOT envelope kind {kind!r}")
    _reject_unexpected_fields(entry, allowed, context=context)
    if kind == "constant":
        return f"fm.ConstantEnvelope({_required_roundtrip_number(entry, 'value', context=context)})"
    if kind == "sinusoidal":
        return (
            "fm.SinusoidalEnvelope("
            f"{_required_roundtrip_number(entry, 'amplitude', context=context)}, "
            f"{_required_roundtrip_number(entry, 'frequency_hz', context=context)}, "
            f"phase_rad={_required_roundtrip_number(entry, 'phase_rad', context=context)}, "
            f"offset={_required_roundtrip_number(entry, 'offset', context=context)})"
        )
    if kind == "pulse":
        return (
            "fm.PulseEnvelope("
            f"{_required_roundtrip_number(entry, 'amplitude', context=context)}, "
            f"{_required_roundtrip_number(entry, 't_on_s', context=context)}, "
            f"{_required_roundtrip_number(entry, 't_off_s', context=context)})"
        )
    if kind == "piecewise_linear":
        points = _required_entry(entry, "points", context=context)
        if not isinstance(points, list):
            raise ValueError(f"{context}.points must be a list")
        rendered_points: list[str] = []
        for index, point in enumerate(points):
            if not isinstance(point, dict):
                raise ValueError(f"{context}.points[{index}] must be an object")
            rendered_points.append(
                "fm.TimeEnvelopePoint("
                f"{_required_roundtrip_number(point, 'time_s', context=f'{context}.points[{index}]')}, "
                f"{_required_roundtrip_number(point, 'value', context=f'{context}.points[{index}]')})"
            )
        return f"fm.PiecewiseLinearEnvelope([{', '.join(rendered_points)}])"
    if kind == "sinc":
        return (
            "fm.SincEnvelope("
            f"{_required_roundtrip_number(entry, 'amplitude', context=context)}, "
            f"center_s={_required_roundtrip_number(entry, 'center_s', context=context)}, "
            f"bandwidth_hz={_required_roundtrip_number(entry, 'bandwidth_hz', context=context)}, "
            f"offset={_required_roundtrip_number(entry, 'offset', context=context)})"
        )
    if kind == "tabulated":
        kwargs = [
            _py_repr(_required_nonempty_string(entry, "artifact_ref", context=context)),
            f"interpolation={_py_repr(_required_nonempty_string(entry, 'interpolation', context=context))}",
            f"extrapolation={_py_repr(_required_nonempty_string(entry, 'extrapolation', context=context))}",
        ]
        if "bandwidth_hz" in entry:
            kwargs.append(
                f"bandwidth_hz={_required_roundtrip_number(entry, 'bandwidth_hz', context=context)}"
            )
        return f"fm.TabulatedEnvelope({', '.join(kwargs)})"
    raise ValueError(f"unsupported prescribed SOT envelope kind {kind!r}")


def _render_prescribed_sot_drive(entry: Mapping[str, object]) -> str:
    kind = _required_entry(entry, "kind", context="prescribed_sot.drive")
    if kind == "signed_scalar":
        _reject_unexpected_fields(
            entry,
            {"kind", "current_density_Apm2", "sigma_hat", "envelope"},
            context="prescribed_sot.drive[signed_scalar]",
        )
        kwargs = [
            _required_roundtrip_number(
                entry, "current_density_Apm2", context="prescribed_sot.drive"
            ),
            _roundtrip_literal(
                list(_required_vec3(entry, "sigma_hat", context="prescribed_sot.drive")),
                context="prescribed_sot.drive.sigma_hat",
            ),
        ]
        if "envelope" in entry:
            envelope = entry["envelope"]
            if not isinstance(envelope, dict):
                raise ValueError("prescribed_sot.drive.envelope must be an object")
            kwargs.append(_render_sot_envelope(envelope))
        return f"fm.SignedScalarDrive({', '.join(kwargs)})"
    if kind == "vector_current_source":
        _reject_unexpected_fields(
            entry,
            {"kind", "current_source_id", "drive_direction", "interface_normal"},
            context="prescribed_sot.drive[vector_current_source]",
        )
        return (
            "fm.VectorCurrentDrive("
            f"{_py_repr(_required_nonempty_string(entry, 'current_source_id', context='prescribed_sot.drive'))}, "
            f"{_roundtrip_literal(list(_required_vec3(entry, 'drive_direction', context='prescribed_sot.drive')), context='prescribed_sot.drive.drive_direction')}, "
            f"{_roundtrip_literal(list(_required_vec3(entry, 'interface_normal', context='prescribed_sot.drive')), context='prescribed_sot.drive.interface_normal')})"
        )
    raise ValueError(f"unsupported prescribed SOT drive kind {kind!r}")


def _render_prescribed_sot_entry(entry: Mapping[str, object]) -> str:
    if _required_entry(entry, "kind", context="prescribed_sot") != "prescribed_sot":
        raise ValueError("unsupported prescribed SOT kind")
    if _required_entry(entry, "schema_version", context="prescribed_sot") != "prescribed_sot.v1":
        raise ValueError("unsupported prescribed SOT schema_version")
    formula = _required_entry(entry, "formula_version", context="prescribed_sot")
    module_id = _required_entry(entry, "id", context="prescribed_sot")
    if not isinstance(module_id, str) or not module_id.strip():
        raise ValueError("prescribed_sot.id must be a non-empty string")
    if formula == "prescribed_sot.fullmag.v1":
        _reject_unexpected_fields(
            entry,
            {
                "kind", "schema_version", "id", "target", "formula_version",
                "drive", "xi_dl", "xi_fl", "free_layer_thickness_m",
            },
            context="prescribed_sot",
        )
        target = _required_mapping(entry, "target", context="prescribed_sot")
        drive = _required_mapping(entry, "drive", context="prescribed_sot")
        return (
            "fm.PrescribedSpinOrbitTorque("
            f"{_py_repr(module_id)}, {_render_region_ref(target)}, {_render_prescribed_sot_drive(drive)}, "
            f"xi_dl={_required_roundtrip_number(entry, 'xi_dl', context='prescribed_sot')}, "
            f"xi_fl={_required_roundtrip_number(entry, 'xi_fl', context='prescribed_sot')}, "
            "free_layer_thickness_m="
            f"{_required_roundtrip_number(entry, 'free_layer_thickness_m', context='prescribed_sot')})"
        )
    if formula != "prescribed_sot.legacy_fullmag.v0":
        raise ValueError(f"unsupported prescribed SOT formula_version {formula!r}")
    _reject_unexpected_fields(
        entry,
        {
            "kind", "schema_version", "id", "target", "formula_version", "drive",
            "raw_spin_polarization", "xi_dl", "xi_fl", "free_layer_thickness_m",
            "compatibility_origin",
        },
        context="legacy prescribed_sot",
    )
    prefix = "legacy_prescribed_sot_"
    if not module_id.startswith(prefix) or not module_id[len(prefix):].isdigit():
        raise ValueError("legacy prescribed SOT id must encode its module_index")
    if _required_entry(entry, "target", context="prescribed_sot") is not None:
        raise ValueError("legacy prescribed SOT target must be explicitly null")
    drive = _required_mapping(entry, "drive", context="prescribed_sot")
    drive_kind = _required_entry(drive, "kind", context="prescribed_sot.drive")
    drive_kwarg: str
    if drive_kind == "legacy_scalar_magnitude":
        _reject_unexpected_fields(
            drive,
            {"kind", "raw_charge_current_density_Apm2"},
            context="legacy prescribed_sot.drive",
        )
        drive_kwarg = (
            "raw_charge_current_density_Apm2="
            f"{_required_roundtrip_number(drive, 'raw_charge_current_density_Apm2', context='prescribed_sot.drive')}"
        )
    elif drive_kind == "legacy_current_source_norm":
        _reject_unexpected_fields(
            drive,
            {"kind", "current_source_id"},
            context="legacy prescribed_sot.drive",
        )
        drive_kwarg = (
            "current_source_id="
            f"{_py_repr(_required_nonempty_string(drive, 'current_source_id', context='prescribed_sot.drive'))}"
        )
    else:
        raise ValueError(f"unsupported legacy prescribed SOT drive kind {drive_kind!r}")
    origin = _required_mapping(entry, "compatibility_origin", context="prescribed_sot")
    return (
        "fm.PrescribedSpinOrbitTorque.from_legacy_v0("
        f"module_index={int(module_id[len(prefix):])}, target=None, {drive_kwarg}, "
        "raw_spin_polarization="
        f"{_roundtrip_literal(list(_required_vec3(entry, 'raw_spin_polarization', context='prescribed_sot')), context='prescribed_sot.raw_spin_polarization')}, "
        f"xi_dl={_required_roundtrip_number(entry, 'xi_dl', context='prescribed_sot')}, "
        f"xi_fl={_required_roundtrip_number(entry, 'xi_fl', context='prescribed_sot')}, "
        "free_layer_thickness_m="
        f"{_required_roundtrip_number(entry, 'free_layer_thickness_m', context='prescribed_sot')}, "
        f"compatibility_origin={_roundtrip_literal(dict(origin), context='prescribed_sot.compatibility_origin')})"
    )


def _render_spin_torque_override(entry: Mapping[str, object]) -> str:
    kind = _required_entry(entry, "kind", context="spin_torque")
    if kind == "prescribed_sot":
        return _render_prescribed_sot_entry(entry)
    if kind == "drift_diffusion_spin_torque":
        _reject_unexpected_fields(
            entry,
            {"kind", "schema_version", "id", "solve_id", "target", "formula_version"},
            context="drift_diffusion_spin_torque",
        )
        if entry.get("schema_version") != "drift_diffusion_spin_torque.v1":
            raise ValueError("unsupported drift-diffusion spin-torque schema_version")
        if entry.get("formula_version") != "transport_torque_angular_momentum.fullmag.v1":
            raise ValueError("unsupported drift-diffusion spin-torque formula_version")
        module_id = _required_nonempty_string(
            entry, "id", context="drift_diffusion_spin_torque"
        )
        solve_id = _required_nonempty_string(
            entry, "solve_id", context="drift_diffusion_spin_torque"
        )
        target = _required_mapping(entry, "target", context="drift_diffusion_spin_torque")
        return (
            "fm.DriftDiffusionSpinTorque("
            f"id={_py_repr(module_id)}, solve_id={_py_repr(solve_id)}, "
            f"target={_render_region_ref_payload(target)})"
        )
    constructors = {
        "slonczewski": "SlonczewskiSTT",
        "zhang_li": "ZhangLiSTT",
        "interface_cpp": "InterfaceCppSTT",
        "drift_diffusion": "DriftDiffusionSpinTorque",
    }
    constructor = constructors.get(str(kind))
    if constructor is None:
        raise ValueError(f"unsupported spin torque kind {kind!r}")
    fields_by_kind = {
        "slonczewski": {
            "kind", "current_density", "current_source", "spin_polarization", "degree",
            "lambda_asymmetry", "epsilon_prime", "free_layer_thickness_m",
            "fixed_layer_position", "formula_version", "schema_version", "id", "target",
            "stack_normal", "realization", "time_expression",
        },
        "zhang_li": {
            "kind", "schema_version", "id", "target", "formula_version",
            "operator_version", "current_density", "current_source", "degree", "beta", "lande_g",
        },
        "interface_cpp": {
            "kind", "current_density", "current_source", "spin_polarization",
            "interface_normal", "degree", "lambda_asymmetry", "epsilon_prime",
        },
        "drift_diffusion": {
            "kind", "current_density", "current_source", "spin_polarization", "degree",
            "beta", "spin_diffusion_length_m",
        },
    }
    _reject_unexpected_fields(entry, fields_by_kind[str(kind)], context=str(kind))
    kwargs: list[str] = []
    has_density = "current_density" in entry
    has_source = "current_source" in entry
    if has_density == has_source:
        raise ValueError(f"{kind} requires exactly one of current_density or current_source")
    if has_density:
        kwargs.append(
            f"current_density={_roundtrip_literal(list(_required_vec3(entry, 'current_density', context=str(kind))), context=f'{kind}.current_density')}"
        )
    elif has_source:
        kwargs.append(
            f"current_source={_py_repr(_required_nonempty_string(entry, 'current_source', context=str(kind)))}"
        )
    else:
        raise ValueError(f"{kind} requires current_density or current_source")
    required_by_kind = {
        "slonczewski": ("spin_polarization", "degree", "lambda_asymmetry", "epsilon_prime"),
        "zhang_li": ("degree", "beta"),
        "interface_cpp": ("spin_polarization", "interface_normal", "degree", "lambda_asymmetry", "epsilon_prime"),
        "drift_diffusion": ("spin_polarization", "degree", "beta", "spin_diffusion_length_m"),
    }
    for field in required_by_kind[str(kind)]:
        value = _required_entry(entry, field, context=str(kind))
        if field in {"spin_polarization", "interface_normal"}:
            value = list(_required_vec3(entry, field, context=str(kind)))
            kwargs.append(
                f"{field}={_roundtrip_literal(value, context=f'{kind}.{field}')}"
            )
        else:
            kwargs.append(
                f"{field}={_required_roundtrip_number(entry, field, context=str(kind))}"
            )
    if kind == "slonczewski":
        if "time_expression" in entry:
            expression = TimeExpression.from_ir(entry["time_expression"])
            kwargs.append(f"time_expression={_render_time_expression(expression)}")
        formula_version = entry.get("formula_version", "slonczewski.legacy_fullmag.v0")
        if formula_version == "slonczewski.fullmag.v2":
            if _required_entry(entry, "schema_version", context=str(kind)) != "slonczewski_torque.v1":
                raise ValueError("canonical slonczewski schema_version must be slonczewski_torque.v1")
            kwargs.append(f"id={_py_repr(_required_nonempty_string(entry, 'id', context=str(kind)))}")
            target = _required_entry(entry, "target", context=str(kind))
            if not isinstance(target, Mapping):
                raise ValueError("slonczewski target must be an object")
            object_id = _required_nonempty_string(target, "object_id", context="slonczewski.target")
            region_id = target.get("region_id")
            if region_id is not None and not isinstance(region_id, str):
                raise ValueError("slonczewski target region_id must be a string")
            kwargs.append(
                "target=fm.RegionRef("
                f"object_id={_py_repr(object_id)}, region_id={'None' if region_id is None else _py_repr(region_id)})"
            )
            kwargs.append(
                "stack_normal="
                f"{_roundtrip_literal(list(_required_vec3(entry, 'stack_normal', context=str(kind))), context='slonczewski.stack_normal')}"
            )
            realization = _required_entry(entry, "realization", context=str(kind))
            if not isinstance(realization, Mapping):
                raise ValueError("canonical slonczewski realization must be an object")
            realization_kind = realization.get("kind")
            if realization_kind == "thin_layer_homogenized":
                if realization.get("realization_version") != "slonczewski_thin_layer_homogenized.v1":
                    raise ValueError("canonical slonczewski requires thin-layer realization v1")
            elif realization_kind == "interface_flux":
                if realization.get("realization_version") != "slonczewski_interface_flux.v1":
                    raise ValueError("canonical slonczewski requires interface-flux realization v1")
                kwargs.append(
                    "interface_id="
                    f"{_py_repr(_required_nonempty_string(realization, 'interface_id', context='slonczewski.realization'))}"
                )
            else:
                raise ValueError(f"unsupported canonical slonczewski realization {realization_kind!r}")
            if "fixed_layer_position" in entry:
                raise ValueError("canonical slonczewski must not contain fixed_layer_position")
        elif formula_version == "slonczewski.fullmag.v1":
            raise ValueError("slonczewski.fullmag.v1 is read-only provenance; use slonczewski.fullmag.v2")
        elif formula_version != "slonczewski.legacy_fullmag.v0":
            raise ValueError(f"unsupported slonczewski formula_version {formula_version!r}")
        if "free_layer_thickness_m" in entry:
            kwargs.append(
                "free_layer_thickness_m="
                f"{_required_roundtrip_number(entry, 'free_layer_thickness_m', context=str(kind))}"
            )
        if formula_version == "slonczewski.legacy_fullmag.v0" and "fixed_layer_position" in entry:
            kwargs.append(
                f"fixed_layer_position={_py_repr(_required_nonempty_string(entry, 'fixed_layer_position', context=str(kind)))}"
            )
    if kind == "zhang_li":
        formula_version = entry.get("formula_version", "zhang_li.legacy_fullmag.v0")
        if formula_version in {"zhang_li.fullmag.v1", "zhang_li.mumax3.v1"}:
            if _required_entry(entry, "schema_version", context=str(kind)) != "zhang_li_torque.v1":
                raise ValueError("canonical zhang_li schema_version must be zhang_li_torque.v1")
            required_operator = (
                "zl_mumax3_central_v1"
                if formula_version == "zhang_li.mumax3.v1"
                else "zl_central_reference_v1"
            )
            if _required_entry(entry, "operator_version", context=str(kind)) != required_operator:
                raise ValueError(f"canonical zhang_li requires {required_operator}")
            kwargs.append(f"id={_py_repr(_required_nonempty_string(entry, 'id', context=str(kind)))}")
            target = _required_entry(entry, "target", context=str(kind))
            if not isinstance(target, Mapping):
                raise ValueError("zhang_li target must be an object")
            object_id = _required_nonempty_string(target, "object_id", context="zhang_li.target")
            region_id = target.get("region_id")
            if region_id is not None and not isinstance(region_id, str):
                raise ValueError("zhang_li target region_id must be a string")
            kwargs.append(
                "target=fm.RegionRef("
                f"object_id={_py_repr(object_id)}, region_id={'None' if region_id is None else _py_repr(region_id)})"
            )
            kwargs.append(
                f"lande_g={_required_roundtrip_number(entry, 'lande_g', context=str(kind))}"
            )
            if formula_version == "zhang_li.mumax3.v1":
                kwargs.append("operator_version=\"zl_mumax3_central_v1\"")
        elif formula_version != "zhang_li.legacy_fullmag.v0":
            raise ValueError(f"unsupported zhang_li formula_version {formula_version!r}")
    return f"fm.{constructor}({', '.join(kwargs)})"


def _render_oersted_time_dependence(entry: Mapping[str, object]) -> str:
    kind = _required_entry(entry, "kind", context="oersted_cylinder.time_dependence")
    context = f"oersted_cylinder.time_dependence[{kind}]"
    allowed_by_kind = {
        "constant": {"kind"},
        "sinusoidal": {"kind", "frequency_hz", "phase_rad", "offset"},
        "pulse": {"kind", "t_on", "t_off"},
        "piecewise_linear": {"kind", "points"},
        "sinc_pulse": {"kind", "cutoff_hz", "t0", "amplitude"},
    }
    allowed = allowed_by_kind.get(str(kind))
    if allowed is None:
        raise ValueError(f"unsupported Oersted time-dependence kind {kind!r}")
    _reject_unexpected_fields(entry, allowed, context=context)
    if kind == "constant":
        return "fm.model.Constant()"
    if kind == "sinusoidal":
        return (
            "fm.Sinusoidal("
            f"{_required_roundtrip_number(entry, 'frequency_hz', context=context)}, "
            f"phase_rad={_required_roundtrip_number(entry, 'phase_rad', context=context)}, "
            f"offset={_required_roundtrip_number(entry, 'offset', context=context)})"
        )
    if kind == "pulse":
        return (
            "fm.model.Pulse("
            f"{_required_roundtrip_number(entry, 't_on', context=context)}, "
            f"{_required_roundtrip_number(entry, 't_off', context=context)})"
        )
    if kind == "piecewise_linear":
        points = _required_entry(entry, "points", context=context)
        if not isinstance(points, list):
            raise ValueError(f"{context}.points must be a list")
        rendered_points: list[list[object]] = []
        for index, point in enumerate(points):
            if not isinstance(point, (list, tuple)) or len(point) != 2:
                raise ValueError(f"{context}.points[{index}] must contain time and value")
            for component in point:
                if (
                    isinstance(component, bool)
                    or not isinstance(component, (int, float))
                    or not math.isfinite(float(component))
                ):
                    raise ValueError(
                        f"{context}.points[{index}] must contain finite numbers"
                    )
            rendered_points.append([point[0], point[1]])
        return f"fm.PiecewiseLinear({_roundtrip_literal(rendered_points, context=context)})"
    if kind == "sinc_pulse":
        return (
            "fm.SincPulse("
            f"{_required_roundtrip_number(entry, 'cutoff_hz', context=context)}, "
            f"t0={_required_roundtrip_number(entry, 't0', context=context)}, "
            f"amplitude={_required_roundtrip_number(entry, 'amplitude', context=context)})"
        )
    raise ValueError(f"unsupported Oersted time-dependence kind {kind!r}")


def _render_oersted_entry(entry: Mapping[str, object]) -> str:
    kind = _required_entry(entry, "kind", context="oersted")
    if kind == "oersted_field":
        _reject_unexpected_fields(
            entry,
            {"kind", "id", "model", "source"},
            context="oersted_field",
        )
        model = _required_entry(entry, "model", context="oersted_field")
        if model != "from_current_solution":
            raise ValueError(f"unsupported OerstedField model {model!r}")
        source = _required_nonempty_string(entry, "source", context="oersted_field")
        module_id = _required_nonempty_string(entry, "id", context="oersted_field")
        return f"fm.OerstedField(source={_py_repr(source)}, model={_py_repr(model)}, id={_py_repr(module_id)})"
    if kind != "oersted_cylinder":
        raise ValueError(f"unsupported Oersted term kind {kind!r}")
    _reject_unexpected_fields(
        entry,
        {"kind", "id", "current", "radius", "center", "axis", "time_dependence"},
        context="oersted_cylinder",
    )
    kwargs = [
        f"current={_required_roundtrip_number(entry, 'current', context='oersted_cylinder')}",
        f"radius={_required_roundtrip_number(entry, 'radius', context='oersted_cylinder')}",
        "center="
        f"{_roundtrip_literal(list(_required_vec3(entry, 'center', context='oersted_cylinder')), context='oersted_cylinder.center')}",
        "axis="
        f"{_roundtrip_literal(list(_required_vec3(entry, 'axis', context='oersted_cylinder')), context='oersted_cylinder.axis')}",
        f"id={_py_repr(_required_nonempty_string(entry, 'id', context='oersted_cylinder'))}",
    ]
    if "time_dependence" in entry:
        time_dependence = entry["time_dependence"]
        if not isinstance(time_dependence, dict):
            raise ValueError("oersted_cylinder.time_dependence must be an object")
        kwargs.append(
            f"time_dependence={_render_oersted_time_dependence(time_dependence)}"
        )
    return f"fm.OerstedCylinder({', '.join(kwargs)})"


def _render_oersted_terms(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str = "flat",
) -> list[str]:
    if "oersted_terms" in overrides:
        override_terms = overrides["oersted_terms"]
        if not isinstance(override_terms, list):
            raise ValueError("oersted_terms override must be a list")
        terms: Sequence[object] = override_terms
    else:
        terms = tuple(
            term
            for term in problem.energy
            if isinstance(term, (OerstedCylinder, OerstedField))
        )
    if not terms:
        return []
    lines = ["# Oersted terms"]
    for term in terms:
        if isinstance(term, (OerstedCylinder, OerstedField)):
            lines.append(_render_oersted_entry(term.to_ir()))
            continue
        if isinstance(term, dict):
            lines.append(_render_oersted_entry(term))
            continue
        raise ValueError(f"unsupported Oersted term {type(term).__name__}")
    register = _surface_call(surface, "oersted")
    return [lines[0], *(f"{register}({expression})" for expression in lines[1:])]


def _render_excitation_analysis(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    analysis_override = overrides.get("excitation_analysis")
    analysis = analysis_override if isinstance(analysis_override, dict) else problem.excitation_analysis
    if analysis is None:
        return []
    if not isinstance(analysis, SpinWaveExcitationAnalysis):
        if isinstance(analysis, dict):
            return ["# Excitation analysis", _render_excitation_analysis_override(analysis, surface=surface)]
        raise ValueError(
            "canonical flat-script rewrite does not yet support non-antenna excitation analyses"
        )
    kwargs = [
        f"source={_py_repr(analysis.source)}",
        f"method={_py_repr(analysis.method)}",
        f"propagation_axis={_py_literal(list(analysis.propagation_axis))}",
        f"samples={analysis.samples}",
    ]
    if analysis.k_max_rad_per_m is not None:
        kwargs.append(f"k_max_rad_per_m={_py_number(analysis.k_max_rad_per_m)}")
    return ["# Excitation analysis", f"{_surface_call(surface, 'spin_wave_excitation')}({', '.join(kwargs)})"]


def _mesh_mode(value: object) -> str:
    return str(value) if isinstance(value, str) and value in {"inherit", "custom"} else "inherit"


def _render_mesh_size_literal(value: object) -> str | None:
    if isinstance(value, (int, float)):
        return _py_number(float(value))
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        if stripped == "auto":
            return _py_repr("auto")
        try:
            return _py_number(float(stripped))
        except ValueError:
            return None
    return None


def _render_mesh_kwargs(mesh_config: dict[str, object], *, source_root: Path) -> list[str]:
    kwargs: list[str] = []

    rendered_hmax = _render_mesh_size_literal(
        mesh_config.get("maximum_element_size")
        if mesh_config.get("maximum_element_size") is not None
        else mesh_config.get("hmax")
    )
    if rendered_hmax is not None:
        kwargs.append(f"maximum_element_size={rendered_hmax}")

    hmin_value = _number_or_none(
        mesh_config.get("minimum_element_size")
        if mesh_config.get("minimum_element_size") is not None
        else mesh_config.get("hmin")
    )
    if hmin_value is not None:
        kwargs.append(f"minimum_element_size={_py_number(hmin_value)}")

    order_value = mesh_config.get("order")
    if isinstance(order_value, (int, float)):
        kwargs.append(f"order={int(order_value)}")

    source_value = mesh_config.get("source")
    if isinstance(source_value, str) and source_value.strip():
        kwargs.append(f"source={_py_repr(_relativize_path(source_value, source_root))}")

    calibrate_for_value = mesh_config.get("calibrate_for")
    if isinstance(calibrate_for_value, str) and calibrate_for_value.strip():
        kwargs.append(f"calibrate_for={_py_repr(calibrate_for_value)}")

    size_preset_value = mesh_config.get("size_preset")
    if isinstance(size_preset_value, str) and size_preset_value.strip():
        kwargs.append(f"size_preset={_py_repr(size_preset_value)}")

    for key in (
        "algorithm_2d",
        "algorithm_3d",
        "size_factor",
        "size_from_curvature",
        "smoothing_steps",
        "optimize_iterations",
    ):
        if mesh_config.get(key) is not None:
            kwargs.append(f"{key}={_py_literal(mesh_config[key])}")

    curvature_factor_value = _number_or_none(mesh_config.get("curvature_factor"))
    if curvature_factor_value is not None:
        kwargs.append(f"curvature_factor={_py_number(curvature_factor_value)}")

    growth_rate_value = _number_or_none(
        mesh_config.get("maximum_element_growth_rate")
        if mesh_config.get("maximum_element_growth_rate") is not None
        else mesh_config.get("growth_rate")
    )
    if growth_rate_value is not None:
        kwargs.append(f"maximum_element_growth_rate={_py_number(growth_rate_value)}")

    narrow_regions_value = mesh_config.get("narrow_regions")
    if isinstance(narrow_regions_value, (int, float)):
        kwargs.append(f"narrow_regions={int(narrow_regions_value)}")

    narrow_region_resolution_value = _number_or_none(mesh_config.get("narrow_region_resolution"))
    if narrow_region_resolution_value is not None:
        kwargs.append(
            f"narrow_region_resolution={_py_number(narrow_region_resolution_value)}"
        )

    interface_hmax_value = _number_or_none(mesh_config.get("interface_hmax"))
    if interface_hmax_value is not None:
        kwargs.append(
            f"interface_maximum_element_size={_py_number(interface_hmax_value)}"
        )

    interface_thickness_value = _number_or_none(mesh_config.get("interface_thickness"))
    if interface_thickness_value is not None:
        kwargs.append(f"interface_thickness={_py_number(interface_thickness_value)}")

    transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("transition_distance")
    )
    if transition_distance_value is not None:
        kwargs.append(f"transition_distance={transition_distance_value}")

    transition_growth_value = _number_or_none(mesh_config.get("transition_growth"))
    if transition_growth_value is not None:
        kwargs.append(f"transition_growth={_py_number(transition_growth_value)}")

    edge_hmax_value = _number_or_none(
        mesh_config.get("edge_maximum_element_size")
        if mesh_config.get("edge_maximum_element_size") is not None
        else mesh_config.get("edge_hmax")
    )
    if edge_hmax_value is not None:
        kwargs.append(f"edge_maximum_element_size={_py_number(edge_hmax_value)}")

    edge_thickness_value = _number_or_none(mesh_config.get("edge_thickness"))
    if edge_thickness_value is not None:
        kwargs.append(f"edge_thickness={_py_number(edge_thickness_value)}")

    edge_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("edge_transition_distance")
    )
    if edge_transition_distance_value is not None:
        kwargs.append(
            f"edge_transition_distance={edge_transition_distance_value}"
        )

    corner_hmax_value = _number_or_none(
        mesh_config.get("corner_maximum_element_size")
        if mesh_config.get("corner_maximum_element_size") is not None
        else mesh_config.get("corner_hmax")
    )
    if corner_hmax_value is not None:
        kwargs.append(f"corner_maximum_element_size={_py_number(corner_hmax_value)}")

    corner_extent_value = _number_or_none(mesh_config.get("corner_extent"))
    if corner_extent_value is not None:
        kwargs.append(f"corner_extent={_py_number(corner_extent_value)}")

    corner_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("corner_transition_distance")
    )
    if corner_transition_distance_value is not None:
        kwargs.append(
            f"corner_transition_distance={corner_transition_distance_value}"
        )

    boundary_layer_count_value = mesh_config.get("boundary_layer_count")
    if isinstance(boundary_layer_count_value, (int, float)):
        kwargs.append(f"boundary_layer_count={int(boundary_layer_count_value)}")

    boundary_layer_thickness_value = _number_or_none(
        mesh_config.get("boundary_layer_thickness")
    )
    if boundary_layer_thickness_value is not None:
        kwargs.append(
            f"boundary_layer_thickness={_py_number(boundary_layer_thickness_value)}"
        )

    boundary_layer_stretching_value = _number_or_none(
        mesh_config.get("boundary_layer_stretching")
    )
    if boundary_layer_stretching_value is not None:
        kwargs.append(
            f"boundary_layer_stretching={_py_number(boundary_layer_stretching_value)}"
        )

    for key in (
        "boundary_layer_target_surface_tags",
        "boundary_layer_target_curve_tags",
        "boundary_layer_target_surface_selectors",
        "boundary_layer_target_curve_selectors",
    ):
        value = mesh_config.get(key)
        if isinstance(value, list) and value:
            if key.endswith("_tags"):
                kwargs.append(f"{key}={_py_literal([int(tag) for tag in value])}")
            else:
                kwargs.append(f"{key}={_py_literal(value)}")

    if mesh_config.get("optimize") is not None:
        kwargs.append(f"optimize={_py_repr(str(mesh_config['optimize']))}")
    if mesh_config.get("compute_quality") is not None:
        kwargs.append(f"compute_quality={_py_literal(bool(mesh_config['compute_quality']))}")
    if mesh_config.get("per_element_quality") is not None:
        kwargs.append(
            f"per_element_quality={_py_literal(bool(mesh_config['per_element_quality']))}"
        )

    # Swept / through-thickness parameters
    mesh_strategy_value = mesh_config.get("mesh_strategy")
    if isinstance(mesh_strategy_value, str) and mesh_strategy_value.strip():
        kwargs.append(f"mesh_strategy={_py_repr(mesh_strategy_value)}")

    through_thickness_elements_value = mesh_config.get("through_thickness_elements")
    if isinstance(through_thickness_elements_value, (int, float)):
        kwargs.append(f"through_thickness_elements={int(through_thickness_elements_value)}")

    through_thickness_distribution_value = mesh_config.get("through_thickness_distribution")
    if isinstance(through_thickness_distribution_value, str) and through_thickness_distribution_value.strip():
        kwargs.append(f"through_thickness_distribution={_py_repr(through_thickness_distribution_value)}")

    through_thickness_element_ratio_value = _number_or_none(mesh_config.get("through_thickness_element_ratio"))
    if through_thickness_element_ratio_value is not None:
        kwargs.append(f"through_thickness_element_ratio={_py_number(through_thickness_element_ratio_value)}")

    if mesh_config.get("through_thickness_symmetric"):
        kwargs.append("through_thickness_symmetric=True")

    sweep_face_meshing_value = mesh_config.get("sweep_face_meshing")
    if isinstance(sweep_face_meshing_value, str) and sweep_face_meshing_value.strip():
        kwargs.append(f"sweep_face_meshing={_py_repr(sweep_face_meshing_value)}")

    for key in (
        "topology",
        "sweep_direction",
        "element_family",
        "transition_policy",
    ):
        value = mesh_config.get(key)
        if isinstance(value, str) and value.strip():
            kwargs.append(f"{key}={_py_repr(value)}")

    exact_layer_count = mesh_config.get("exact_layer_count")
    if isinstance(exact_layer_count, bool):
        kwargs.append(f"exact_layer_count={_py_literal(exact_layer_count)}")

    periodic_pair_ids = mesh_config.get("periodic_pair_ids")
    if isinstance(periodic_pair_ids, list) and periodic_pair_ids:
        kwargs.append(f"periodic_pair_ids={_py_literal(periodic_pair_ids)}")

    return kwargs


def _render_thin_film_mesh_kwargs(mesh_config: dict[str, object]) -> list[str] | None:
    strategy = mesh_config.get("mesh_strategy")
    topology = mesh_config.get("topology")
    legacy_tetrahedral = isinstance(strategy, str) and strategy.strip() == "thin_film_tetrahedral"
    prismatic = (
        isinstance(strategy, str)
        and strategy.strip() == "swept_prism"
        and topology == "prismatic"
    )
    if not legacy_tetrahedral and not prismatic:
        return None

    distribution = mesh_config.get("through_thickness_distribution")
    if isinstance(distribution, str) and distribution.strip() not in {"", "fixed"}:
        return None
    face_meshing = mesh_config.get("sweep_face_meshing")
    if isinstance(face_meshing, str) and face_meshing.strip() not in {"", "triangular"}:
        return None
    if prismatic and (
        mesh_config.get("sweep_direction") != "auto"
        or mesh_config.get("element_family") != "prism"
        or mesh_config.get("transition_policy") not in {"pyramid_to_tetrahedra", "pure_prism"}
        or not isinstance(mesh_config.get("exact_layer_count"), bool)
        or mesh_config.get("through_thickness_element_ratio") is not None
        or mesh_config.get("through_thickness_symmetric") is True
        or mesh_config.get("order") != 1
    ):
        return None

    kwargs: list[str] = []
    rendered_hmax = _render_mesh_size_literal(
        mesh_config.get("maximum_element_size")
        if mesh_config.get("maximum_element_size") is not None
        else mesh_config.get("hmax")
    )
    if rendered_hmax is not None:
        kwargs.append(f"maximum_element_size={rendered_hmax}")

    hmin_value = _number_or_none(
        mesh_config.get("minimum_element_size")
        if mesh_config.get("minimum_element_size") is not None
        else mesh_config.get("hmin")
    )
    if hmin_value is not None:
        kwargs.append(f"minimum_element_size={_py_number(hmin_value)}")

    order_value = mesh_config.get("order")
    if isinstance(order_value, (int, float)):
        kwargs.append(f"order={int(order_value)}")

    curvature_factor_value = _number_or_none(mesh_config.get("curvature_factor"))
    if curvature_factor_value is not None:
        kwargs.append(f"curvature_factor={_py_number(curvature_factor_value)}")

    narrow_region_resolution_value = _number_or_none(
        mesh_config.get("narrow_region_resolution")
    )
    if narrow_region_resolution_value is not None:
        kwargs.append(
            f"narrow_region_resolution={_py_number(narrow_region_resolution_value)}"
        )

    interface_hmax_value = _number_or_none(mesh_config.get("interface_hmax"))
    if interface_hmax_value is not None:
        kwargs.append(
            f"interface_maximum_element_size={_py_number(interface_hmax_value)}"
        )

    interface_thickness_value = _number_or_none(mesh_config.get("interface_thickness"))
    if interface_thickness_value is not None:
        kwargs.append(f"interface_thickness={_py_number(interface_thickness_value)}")

    transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("transition_distance")
    )
    if transition_distance_value is not None:
        kwargs.append(f"transition_distance={transition_distance_value}")

    edge_hmax_value = _number_or_none(
        mesh_config.get("edge_maximum_element_size")
        if mesh_config.get("edge_maximum_element_size") is not None
        else mesh_config.get("edge_hmax")
    )
    if edge_hmax_value is not None:
        kwargs.append(f"edge_maximum_element_size={_py_number(edge_hmax_value)}")

    edge_thickness_value = _number_or_none(mesh_config.get("edge_thickness"))
    if edge_thickness_value is not None:
        kwargs.append(f"edge_thickness={_py_number(edge_thickness_value)}")

    edge_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("edge_transition_distance")
    )
    if edge_transition_distance_value is not None:
        kwargs.append(
            f"edge_transition_distance={edge_transition_distance_value}"
        )

    corner_hmax_value = _number_or_none(
        mesh_config.get("corner_maximum_element_size")
        if mesh_config.get("corner_maximum_element_size") is not None
        else mesh_config.get("corner_hmax")
    )
    if corner_hmax_value is not None:
        kwargs.append(f"corner_maximum_element_size={_py_number(corner_hmax_value)}")

    corner_extent_value = _number_or_none(mesh_config.get("corner_extent"))
    if corner_extent_value is not None:
        kwargs.append(f"corner_extent={_py_number(corner_extent_value)}")

    corner_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("corner_transition_distance")
    )
    if corner_transition_distance_value is not None:
        kwargs.append(
            f"corner_transition_distance={corner_transition_distance_value}"
        )

    layers_value = mesh_config.get("through_thickness_elements")
    if layers_value is not None:
        kwargs.append(
            f"layers={_render_element_layer_count(layers_value, context='thin-film layers')}"
        )

    if prismatic:
        kwargs.append('topology="prismatic"')
        transition = mesh_config.get("transition_policy")
        if isinstance(transition, str) and transition.strip():
            kwargs.append(f"transition={_py_repr(transition)}")
        exact_layers = mesh_config.get("exact_layer_count")
        if isinstance(exact_layers, bool):
            kwargs.append(f"exact_layers={_py_literal(exact_layers)}")

    return kwargs


def _render_swept_mesh_kwargs(mesh_config: dict[str, object]) -> list[str] | None:
    strategy = mesh_config.get("mesh_strategy")
    if strategy not in {"swept_prism", "swept_hex"} or mesh_config.get("topology") is not None:
        return None

    kwargs: list[str] = []
    elements = mesh_config.get("through_thickness_elements")
    if elements is not None:
        kwargs.append(
            f"elements={_render_element_layer_count(elements, context='swept elements')}"
        )
    distribution = mesh_config.get("through_thickness_distribution")
    if isinstance(distribution, str) and distribution.strip():
        kwargs.append(f"distribution={_py_repr(distribution)}")
    element_ratio = _number_or_none(mesh_config.get("through_thickness_element_ratio"))
    if element_ratio is not None:
        kwargs.append(f"element_ratio={_py_number(element_ratio)}")
    if mesh_config.get("through_thickness_symmetric") is True:
        kwargs.append("symmetric=True")
    face_meshing = mesh_config.get("sweep_face_meshing")
    if isinstance(face_meshing, str) and face_meshing.strip():
        kwargs.append(f"face_meshing={_py_repr(face_meshing)}")
    sweep_direction = mesh_config.get("sweep_direction")
    if isinstance(sweep_direction, str) and sweep_direction.strip():
        kwargs.append(f"sweep_direction={_py_repr(sweep_direction)}")
    transition = mesh_config.get("transition_policy")
    if isinstance(transition, str) and transition.strip():
        kwargs.append(f"transition={_py_repr(transition)}")
    exact_layers = mesh_config.get("exact_layer_count")
    if isinstance(exact_layers, bool):
        kwargs.append(f"exact_layers={_py_literal(exact_layers)}")
    return kwargs


def _render_element_layer_count(value: object, *, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{context} must be an integer element-layer count")
    if value < 1:
        raise ValueError(f"{context} must be >= 1")
    return value


def _render_geometry_mesh_call(
    target_var: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    thin_film_kwargs = _render_thin_film_mesh_kwargs(mesh_config)
    if thin_film_kwargs is not None:
        base_config = dict(mesh_config)
        for key in (
            "hmax",
            "maximum_element_size",
            "hmin",
            "minimum_element_size",
            "order",
            "curvature_factor",
            "narrow_region_resolution",
            "interface_hmax",
            "interface_thickness",
            "transition_distance",
            "edge_hmax",
            "edge_maximum_element_size",
            "edge_thickness",
            "edge_transition_distance",
            "corner_hmax",
            "corner_maximum_element_size",
            "corner_extent",
            "corner_transition_distance",
            "mesh_strategy",
            "through_thickness_elements",
            "through_thickness_distribution",
            "through_thickness_element_ratio",
            "through_thickness_symmetric",
            "sweep_face_meshing",
            "topology",
            "sweep_direction",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        ):
            base_config.pop(key, None)
        base_kwargs = _render_mesh_kwargs(base_config, source_root=source_root)
        target = (
            f"{target_var}.mesh({', '.join(base_kwargs)})"
            if base_kwargs
            else f"{target_var}.mesh"
        )
        return f"{target}.thin_film({', '.join(thin_film_kwargs)})"
    swept_kwargs = _render_swept_mesh_kwargs(mesh_config)
    if swept_kwargs is not None:
        base_config = dict(mesh_config)
        for key in (
            "mesh_strategy",
            "through_thickness_elements",
            "through_thickness_distribution",
            "through_thickness_element_ratio",
            "through_thickness_symmetric",
            "sweep_face_meshing",
            "sweep_direction",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        ):
            base_config.pop(key, None)
        base_kwargs = _render_mesh_kwargs(base_config, source_root=source_root)
        target = (
            f"{target_var}.mesh({', '.join(base_kwargs)})"
            if base_kwargs
            else f"{target_var}.mesh"
        )
        return f"{target}.swept({', '.join(swept_kwargs)})"
    kwargs = _render_mesh_kwargs(mesh_config, source_root=source_root)
    if kwargs:
        return f"{target_var}.mesh({', '.join(kwargs)})"
    return None


def _render_mesh_size_fields(target_var: str, mesh_config: dict[str, object]) -> list[str]:
    size_fields = mesh_config.get("size_fields")
    if not isinstance(size_fields, list):
        return []
    lines: list[str] = []
    for field in size_fields:
        field_map = _normalize_mapping(field)
        kind = field_map.get("kind")
        params = _normalize_mapping(field_map.get("params"))
        if not isinstance(kind, str) or not params:
            continue
        rendered_params = ", ".join(
            f"{key}={_py_literal(value)}" for key, value in sorted(params.items())
        )
        lines.append(f"{target_var}.mesh.size_field({_py_repr(kind)}, {rendered_params})")
    return lines


def _render_mesh_operations(target_var: str, mesh_config: dict[str, object]) -> list[str]:
    operations = mesh_config.get("operations")
    if not isinstance(operations, list):
        return []
    lines: list[str] = []
    for raw_operation in operations:
        operation = _normalize_mapping(raw_operation)
        kind = operation.get("kind")
        params = _normalize_mapping(operation.get("params"))
        if kind == "optimize":
            method = params.get("method")
            iterations = int(params.get("iterations", 1)) if isinstance(params.get("iterations"), (int, float)) else 1  # type: ignore[arg-type]
            kwargs: list[str] = []
            if isinstance(method, str) and method != "default":
                kwargs.append(f"method={_py_repr(method)}")
            if iterations != 1:
                kwargs.append(f"iterations={iterations}")
            suffix = f"({', '.join(kwargs)})" if kwargs else "()"
            lines.append(f"{target_var}.mesh.optimize{suffix}")
        elif kind == "refine":
            steps = int(params.get("steps", 1)) if isinstance(params.get("steps"), (int, float)) else 1  # type: ignore[arg-type]
            if steps == 1:
                lines.append(f"{target_var}.mesh.refine()")
            else:
                lines.append(f"{target_var}.mesh.refine(steps={steps})")
        elif kind == "smooth":
            iterations = int(params.get("iterations", 1)) if isinstance(params.get("iterations"), (int, float)) else 1  # type: ignore[arg-type]
            if iterations == 1:
                lines.append(f"{target_var}.mesh.smooth()")
            else:
                lines.append(f"{target_var}.mesh.smooth(iterations={iterations})")
        elif kind == "swept":
            swept_kwargs: list[str] = []
            elements = params.get("through_thickness_elements")
            if isinstance(elements, (int, float)):
                swept_kwargs.append(f"elements={int(elements)}")
            distribution = params.get("through_thickness_distribution")
            if isinstance(distribution, str) and distribution != "fixed":
                swept_kwargs.append(f"distribution={_py_repr(distribution)}")
            element_ratio = _number_or_none(params.get("through_thickness_element_ratio"))
            if element_ratio is not None and element_ratio != 1.0:
                swept_kwargs.append(f"element_ratio={_py_number(element_ratio)}")
            if params.get("through_thickness_symmetric"):
                swept_kwargs.append("symmetric=True")
            face_meshing = params.get("sweep_face_meshing")
            if isinstance(face_meshing, str) and face_meshing != "triangular":
                swept_kwargs.append(f"face_meshing={_py_repr(face_meshing)}")
            suffix = f"({', '.join(swept_kwargs)})" if swept_kwargs else "()"
            lines.append(f"{target_var}.mesh.swept{suffix}")
    return lines


def _study_global_mesh_config(problem: Problem, overrides: dict[str, object]) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    mesh_options = _normalize_mapping(mesh_workflow.get("mesh_options"))
    default_mesh = _normalize_mapping(mesh_workflow.get("default_mesh"))
    mesh_override = _normalize_mapping(overrides.get("mesh"))
    fem = problem.discretization.fem if problem.discretization is not None else None

    config: dict[str, object]
    if "default_mesh" in mesh_workflow:
        config = dict(default_mesh)
        for key, value in mesh_options.items():
            if value is not None:
                config[key] = value
        if mesh_workflow.get("build_target") is not None:
            config["build_target"] = mesh_workflow.get("build_target")
        if mesh_workflow.get("domain_mesh_mode") is not None:
            config["domain_mesh_mode"] = mesh_workflow.get("domain_mesh_mode")
        if mesh_workflow.get("domain_mesh_source") is not None:
            config["domain_mesh_source"] = mesh_workflow.get("domain_mesh_source")
        if mesh_workflow.get("frozen_magnetic_submesh_source") is not None:
            config["frozen_magnetic_submesh_source"] = mesh_workflow.get(
                "frozen_magnetic_submesh_source"
            )
        if mesh_workflow.get("domain_region_markers") is not None:
            config["domain_region_markers"] = mesh_workflow.get("domain_region_markers")
        if mesh_workflow.get("domain_object_region_markers") is not None:
            config["domain_object_region_markers"] = mesh_workflow.get(
                "domain_object_region_markers"
            )
    else:
        config = dict(mesh_options)
        fem_info = _normalize_mapping(mesh_workflow.get("fem"))
        base_hmax = fem_info.get("hmax")
        if base_hmax is None and isinstance(fem, FEM):
            base_hmax = fem.hmax
        if base_hmax is not None:
            config["hmax"] = base_hmax
        base_order = fem_info.get("order")
        if base_order is None and isinstance(fem, FEM):
            base_order = fem.order
        if base_order is not None:
            config["order"] = base_order
        base_source = fem_info.get("mesh")
        if base_source is None and isinstance(fem, FEM):
            base_source = fem.mesh
        if base_source:
            config["source"] = base_source
        if mesh_workflow:
            config["build_requested"] = bool(mesh_workflow.get("build_requested", True))
            if mesh_workflow.get("build_target") is not None:
                config["build_target"] = mesh_workflow.get("build_target")
            if mesh_workflow.get("domain_mesh_mode") is not None:
                config["domain_mesh_mode"] = mesh_workflow.get("domain_mesh_mode")
            if mesh_workflow.get("domain_mesh_source") is not None:
                config["domain_mesh_source"] = mesh_workflow.get("domain_mesh_source")
            if mesh_workflow.get("frozen_magnetic_submesh_source") is not None:
                config["frozen_magnetic_submesh_source"] = mesh_workflow.get(
                    "frozen_magnetic_submesh_source"
                )
            if mesh_workflow.get("domain_region_markers") is not None:
                config["domain_region_markers"] = mesh_workflow.get("domain_region_markers")
            if mesh_workflow.get("domain_object_region_markers") is not None:
                config["domain_object_region_markers"] = mesh_workflow.get(
                    "domain_object_region_markers"
                )

    if mesh_override:
        for key, value in mesh_override.items():
            if key == "adaptive_mesh":
                continue
            if key == "order" and value is None:
                # A missing scene order is not an authored reset; keep the
                # loaded FEM element order instead of dropping it.
                continue
            config[key] = value

    if mesh_workflow.get("domain_marker_owners") is not None:
        config["domain_marker_owners"] = copy.deepcopy(mesh_workflow["domain_marker_owners"])
    if "shared_domain_mesh_source" in overrides:
        from fullmag.runtime.domain_mesh_source import normalize_shared_domain_mesh_source
        source = normalize_shared_domain_mesh_source(overrides["shared_domain_mesh_source"])
        for key in ("domain_mesh_source", "domain_region_markers", "domain_object_region_markers", "domain_marker_owners"):
            config.pop(key, None)
        config["domain_mesh_mode"] = source["kind"]
        if source["kind"] == "explicit":
            config["build_target"] = "domain"
            config["domain_mesh_source"] = source["source"]
            config["domain_region_markers"] = source["region_markers"]
            config["domain_marker_owners"] = source["marker_owners"]
            if "object_region_markers" in source:
                config["domain_object_region_markers"] = source["object_region_markers"]
    return config


def _study_geometry_mesh_configs(
    problem: Problem,
    overrides: dict[str, object],
) -> list[tuple[str, dict[str, object]]]:
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        items: list[tuple[str, dict[str, object]]] = []
        for raw_geometry in geometries_override:
            geometry = _normalize_mapping(raw_geometry)
            name = geometry.get("name")
            if not isinstance(name, str) or not name.strip():
                continue
            items.append((name, _normalize_mapping(geometry.get("mesh"))))
        return items
    return [
        (magnet.name, _normalize_mapping(_export_geometry_mesh_entry(magnet.name, problem)))
        for magnet in problem.magnets
    ] + [
        (geometry.geometry_name, _normalize_mapping(_export_geometry_mesh_entry(geometry.geometry_name, problem)))
        for geometry in problem.auxiliary_geometries
    ]


def _mesh_entry_requests_build(mesh_config: Mapping[str, object]) -> bool:
    return bool(mesh_config.get("build_requested", False))


def _mesh_entry_requires_explicit_render(mesh_config: Mapping[str, object]) -> bool:
    return _mesh_mode(mesh_config.get("mode")) == "custom" or _mesh_entry_requests_build(mesh_config)


def _render_object_id_mesh_workflow(
    object_id: str, mesh_config: dict[str, object], *, source_root: Path,
) -> list[str]:
    target = f"study.objects.mesh.by_id({_py_repr(object_id)})"
    call = _render_geometry_mesh_call(target, mesh_config, source_root=source_root)
    lines = [call] if call is not None else []
    lines.extend(_render_mesh_size_fields(target, mesh_config))
    lines.extend(_render_mesh_operations(target, mesh_config))
    if _mesh_entry_requests_build(mesh_config):
        lines.append(f"{target}.mesh.build()")
    return [line.replace(f"{target}.mesh", target) for line in lines]


def _render_study_mesh_workflow(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
) -> list[str]:
    if _is_pure_fdm_problem(problem):
        return []
    lines: list[str] = []

    global_mesh = _study_global_mesh_config(problem, overrides)
    global_kwargs = _render_mesh_kwargs(global_mesh, source_root=source_root)
    global_build_requested = bool(global_mesh.get("build_requested", False))
    if global_kwargs:
        lines.append(f"study.objects.mesh.defaults({', '.join(global_kwargs)})")

    for magnet_name, mesh_config in _study_geometry_mesh_configs(problem, overrides):
        if not _mesh_entry_requires_explicit_render(mesh_config):
            continue
        target_var = magnet_vars.get(magnet_name)
        geometries_override = overrides.get("geometries")
        geometry_override = next((
            geometry for geometry in geometries_override
            if isinstance(geometry, Mapping) and geometry.get("name") == magnet_name
        ), {}) if isinstance(geometries_override, list) else {}
        is_auxiliary = geometry_override.get("role", "magnet") != "magnet"
        if is_auxiliary or magnet_name in problem.auxiliary_geometry_object_ids or target_var is None:
            object_id = str(geometry_override.get("object_id") or
                            problem.auxiliary_geometry_object_ids.get(magnet_name, magnet_name))
            lines.extend(_render_object_id_mesh_workflow(object_id, mesh_config, source_root=source_root))
            continue
        mesh_call = _render_geometry_mesh_call(
            target_var,
            mesh_config,
            source_root=source_root,
        )
        if mesh_call is not None:
            lines.append(mesh_call)
        lines.extend(_render_mesh_size_fields(target_var, mesh_config))
        lines.extend(_render_mesh_operations(target_var, mesh_config))
        if _mesh_entry_requests_build(mesh_config):
            lines.append(f"{target_var}.mesh.build()")

    frozen_submesh_call = _render_frozen_magnetic_submesh_call(
        "study",
        global_mesh,
        source_root=source_root,
    )
    if frozen_submesh_call:
        lines.append(frozen_submesh_call)
    explicit_domain_mesh_call = _render_domain_mesh_call("study", global_mesh, source_root=source_root)
    if explicit_domain_mesh_call:
        lines.append(explicit_domain_mesh_call)
    elif global_build_requested:
        lines.append(_mesh_build_call("study", global_mesh))

    persisted_mesh = overrides.get("fem_domain_mesh")
    if isinstance(persisted_mesh, Mapping):
        source = str(persisted_mesh["source"])
        source_path = Path(source)
        if source_path.is_absolute():
            source_expression = _python_literal(source)
        else:
            lines.append("from pathlib import Path")
            source_expression = (
                f"(Path(__file__).resolve().parent / {_py_repr(source)})"
            )
        lines.append(
            "study.mesh.load("
            f"{source_expression}, "
            f"expected_sha256={_py_repr(str(persisted_mesh['sha256']))}, "
            f"build_requested={_python_literal(persisted_mesh['build_requested'])}"
            ")"
        )

    if not lines:
        return []
    return ["# Mesh", *lines]


def _render_mesh_workflow(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    if _is_pure_fdm_problem(problem):
        return []
    if surface == "study":
        return _render_study_mesh_workflow(
            problem,
            magnet_vars,
            source_root=source_root,
            overrides=overrides,
        )

    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    fem = problem.discretization.fem if problem.discretization is not None else None
    if not isinstance(fem, FEM) and not mesh_workflow:
        return []

    geometry_mesh_configs = _study_geometry_mesh_configs(problem, overrides)
    explicit_geometry_mesh_configs = [
        (magnet_name, mesh_config)
        for magnet_name, mesh_config in geometry_mesh_configs
        if _mesh_entry_requires_explicit_render(mesh_config)
    ]
    lines: list[str] = []

    if explicit_geometry_mesh_configs:
        geometry_build_requested = False
        for magnet_name, mesh_config in explicit_geometry_mesh_configs:
            target_var = magnet_vars.get(magnet_name)
            if target_var is None:
                continue
            mesh_call = _render_geometry_mesh_call(
                target_var,
                mesh_config,
                source_root=source_root,
            )
            if mesh_call is not None:
                lines.append(mesh_call)
            lines.extend(_render_mesh_size_fields(target_var, mesh_config))
            lines.extend(_render_mesh_operations(target_var, mesh_config))
            build_requested = _mesh_entry_requests_build(mesh_config)
            geometry_build_requested = geometry_build_requested or build_requested
            if build_requested:
                lines.append(f"{target_var}.mesh.build()")

        global_mesh = _study_global_mesh_config(problem, overrides)
        frozen_submesh_call = _render_frozen_magnetic_submesh_call(
            surface,
            global_mesh,
            source_root=source_root,
        )
        if frozen_submesh_call:
            lines.append(frozen_submesh_call)
        explicit_domain_mesh_call = _render_domain_mesh_call(surface, global_mesh, source_root=source_root)
        if explicit_domain_mesh_call and not geometry_build_requested:
            lines.append(explicit_domain_mesh_call)
        elif bool(global_mesh.get("build_requested", True)) and not geometry_build_requested:
            lines.append(_mesh_build_call(surface, global_mesh))
    else:
        global_mesh = _study_global_mesh_config(problem, overrides)
        kwargs = _render_mesh_kwargs(global_mesh, source_root=source_root)
        if kwargs:
            lines.append(f"{_surface_call(surface, 'mesh')}({', '.join(kwargs)})")
        elif isinstance(fem, FEM):
            lines.append(
                f"{_surface_call(surface, 'mesh')}(maximum_element_size={_py_number(fem.hmax)}, order={fem.order})"
            )

        frozen_submesh_call = _render_frozen_magnetic_submesh_call(
            surface,
            global_mesh,
            source_root=source_root,
        )
        if frozen_submesh_call:
            lines.append(frozen_submesh_call)
        explicit_domain_mesh_call = _render_domain_mesh_call(surface, global_mesh, source_root=source_root)
        if explicit_domain_mesh_call:
            lines.append(explicit_domain_mesh_call)
        elif bool(global_mesh.get("build_requested", True)):
            lines.append(_mesh_build_call(surface, global_mesh))

    if not lines:
        return []
    return ["# Mesh", *lines]


def _mesh_build_call(surface: str, mesh_config: dict[str, object]) -> str:
    build_target = mesh_config.get("build_target")
    build_fn = "build_domain_mesh" if build_target == "domain" else "build_mesh"
    return f"{_surface_call(surface, build_fn)}()"


def _render_frozen_magnetic_submesh_call(
    surface: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    raw_source = _normalize_mapping(mesh_config.get("frozen_magnetic_submesh_source"))
    source_value = raw_source.get("mesh_source")
    if not isinstance(source_value, str) or not source_value.strip():
        return None
    raw_markers = raw_source.get("region_markers")
    if not isinstance(raw_markers, list) or not raw_markers:
        return None
    rendered_markers = {}
    for raw_entry in raw_markers:
        entry = _normalize_mapping(raw_entry)
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        if not isinstance(marker, (int, float)):
            continue
        rendered_markers[geometry_name] = int(marker)
    if not rendered_markers:
        return None
    kwargs = [
        f"source={_py_repr(_relativize_path(source_value, source_root))}",
        f"region_markers={_py_literal(rendered_markers)}",
    ]
    air_mesh_source = raw_source.get("air_mesh_source")
    if isinstance(air_mesh_source, str) and air_mesh_source.strip():
        kwargs.append(
            f"air_mesh_source={_py_repr(_relativize_path(air_mesh_source, source_root))}"
        )
    return f"{_surface_call(surface, 'frozen_magnetic_submesh')}({', '.join(kwargs)})"


def _render_domain_mesh_call(
    surface: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    source_value = mesh_config.get("domain_mesh_source")
    if not isinstance(source_value, str) or not source_value.strip():
        return None
    raw_markers = mesh_config.get("domain_region_markers")
    if not isinstance(raw_markers, list):
        return None
    rendered_markers = {}
    for raw_entry in raw_markers:
        entry = _normalize_mapping(raw_entry)
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        if not isinstance(marker, (int, float)):
            continue
        rendered_markers[geometry_name] = int(marker)
    if raw_markers and not rendered_markers:
        return None
    kwargs = [
        f"source={_py_repr(_relativize_path(source_value, source_root))}",
        f"region_markers={_py_literal(rendered_markers if raw_markers else [])}",
    ]
    raw_object_region_markers = mesh_config.get("domain_object_region_markers")
    if isinstance(raw_object_region_markers, list):
        rendered_object_region_markers = {}
        for raw_entry in raw_object_region_markers:
            entry = _normalize_mapping(raw_entry)
            geometry_name = entry.get("geometry_name")
            marker = entry.get("marker")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                continue
            if not isinstance(marker, (int, float)):
                continue
            rendered_object_region_markers[geometry_name] = int(marker)
        if rendered_object_region_markers or not raw_object_region_markers:
            kwargs.append(
                f"object_region_markers={_py_literal(rendered_object_region_markers if raw_object_region_markers else [])}"
            )
    if "domain_marker_owners" in mesh_config:
        owners = []
        for owner in mesh_config["domain_marker_owners"]:
            target = owner["target"]
            target_args = f"object_id={_py_repr(target['object_id'])}"
            if "region_id" in target:
                target_args += f", region_id={_py_repr(target['region_id'])}"
            fields = ", ".join(f"{_py_repr(key)}: {_py_literal(owner[key])}"
                               for key in ("table", "geometry_name", "marker"))
            owners.append("{" + fields + f", 'target': fm.RegionRef({target_args})" + "}")
        kwargs.append("marker_owners=[" + ", ".join(owners) + "]")
    return f"{_surface_call(surface, 'domain_mesh')}({', '.join(kwargs)})"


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


def _render_scene_sampling_outputs(value: object, magnet_vars: dict[str, str]) -> list[str]:
    if value is None:
        return []
    if not isinstance(value, Mapping):
        raise ValueError("SceneDocument run sampling must be an object")
    _reject_unrendered_scene_nested_fields(value, context="run_sampling", rendered_fields={"outputs", "table_autosave"})
    table_lines: list[str] = ["study.tableautosave(enabled=False)"]
    raw_table = value.get("table_autosave")
    if raw_table is not None:
        if not isinstance(raw_table, Mapping):
            raise ValueError("SceneDocument run table_autosave must be an object")
        _reject_unrendered_scene_nested_fields(raw_table, context="run_table_autosave", rendered_fields={
            "kind", "table_id", "every_steps", "quantities", "expressions", "sample_period_s",
            "sample_period_policy", "resolved_sample_period_s", "requested_policy",
        })
        if "every_steps" in raw_table and (
            type(raw_table["every_steps"]) is not int or raw_table["every_steps"] <= 0
        ):
            raise ValueError("SceneDocument run table_autosave requires positive every_steps")
        for key in ("quantities", "expressions"):
            if key in raw_table and not isinstance(raw_table[key], list):
                raise ValueError(f"SceneDocument run table_autosave {key} must be a list")
        if "table_id" in raw_table and (not isinstance(raw_table["table_id"], str) or not raw_table["table_id"].strip()):
            raise ValueError("SceneDocument run table_autosave table_id must be a nonempty string")
        table = _table_autosave_from_override(dict(raw_table))
        if table is None:
            raise ValueError("SceneDocument run table_autosave requires a supported kind and cadence")
        table_lines = _render_table_autosave_policy(table, surface="study")
    raw_outputs = value.get("outputs", [])
    if not isinstance(raw_outputs, list):
        raise ValueError("SceneDocument run sampling outputs must be a list")
    outputs: list[object] = []
    for raw in raw_outputs:
        if not isinstance(raw, Mapping):
            raise ValueError("SceneDocument run sampling outputs must contain objects")
        kind = raw.get("kind")
        fields = {"kind", "name", "every_seconds", "sample_period_policy", "resolved_sample_period_s", "requested_policy"}
        if kind == "snapshot":
            fields = {"kind", "field", "component", "layer", "every_seconds"}
        _reject_unrendered_scene_nested_fields(raw, context="run_sampling_output", rendered_fields=fields)
        every = _requested_sampling_period_from_ir(raw, "every_seconds")
        if every is None:
            raise ValueError("SceneDocument run sampling output requires cadence")
        if kind in {"field", "field_auto", "field_resolved_auto"}:
            outputs.append(SaveField(field=raw.get("name"), every=every))
        elif kind in {"scalar", "scalar_auto", "scalar_resolved_auto"}:
            outputs.append(SaveScalar(scalar=raw.get("name"), every=every))
        elif kind == "snapshot":
            layer = raw.get("layer")
            if layer is not None and layer not in magnet_vars:
                raise ValueError("SceneDocument run snapshot references an unknown layer")
            outputs.append(Snapshot(field=raw.get("field"), component=raw.get("component"), every=every, layer=layer))
        else:
            raise ValueError(f"SceneDocument run sampling output kind {kind!r} is unsupported")
    return ["study.clear_outputs()", *_render_output_specs(outputs, magnet_vars, surface="study"), *table_lines]


def _render_outputs(problem: Problem, magnet_vars: dict[str, str], *, surface: str) -> list[str]:
    if problem.study is None:
        return []
    return _render_output_specs(_study_outputs(problem.study), magnet_vars, surface=surface)


def _render_output_specs(outputs: Sequence[object], magnet_vars: dict[str, str], *, surface: str) -> list[str]:
    if not outputs:
        return []
    statements = _render_output_statements(outputs, magnet_vars, surface=surface)
    return ["# Outputs", *statements] if statements else []


def _render_output_statements(
    outputs: Sequence[object],
    magnet_vars: dict[str, str],
    *,
    surface: str,
) -> list[str]:
    lines: list[str] = []
    for output in outputs:
        if isinstance(output, SaveField):
            lines.append(
                f"{_surface_call(surface, 'save')}({_py_repr(output.field)}, every={_py_sampling_period(output.every)})"
            )
            continue
        if isinstance(output, SaveScalar):
            lines.append(
                f"{_surface_call(surface, 'save')}({_py_repr(output.scalar)}, every={_py_sampling_period(output.every)})"
            )
            continue
        if isinstance(output, Snapshot):
            quantity = _snapshot_quantity_string(output)
            if output.layer is not None and output.layer in magnet_vars:
                lines.append(
                    f"{_surface_call(surface, 'snapshot')}({magnet_vars[output.layer]}, {_py_repr(quantity)}, every={_py_number(output.every)})"
                )
            else:
                lines.append(
                    f"{_surface_call(surface, 'snapshot')}({_py_repr(quantity)}, every={_py_number(output.every)})"
                )
            continue
        if isinstance(output, SaveSpectrum):
            kwargs: list[str] = []
            if output.quantity != "eigenfrequency":
                kwargs.append(f"spectrum_quantity={_py_repr(output.quantity)}")
            if output.scope != "per_sample":
                kwargs.append(f"spectrum_scope={_py_repr(output.scope)}")
            suffix = f", {', '.join(kwargs)}" if kwargs else ""
            lines.append(f"{_surface_call(surface, 'save')}(\"spectrum\"{suffix})")
            continue
        if isinstance(output, SaveMode):
            kwargs: list[str] = []
            if output.all_modes:
                kwargs.append("all_modes=True")
            if output.field != "mode":
                kwargs.append(f"field={_py_repr(output.field)}")
            if output.indices:
                kwargs.append(f"indices={_py_literal(list(output.indices))}")
            if output.branches:
                kwargs.append(f"branches={_py_literal(list(output.branches))}")
            if output.sample_indices:
                kwargs.append(
                    f"sample_indices={_py_literal(list(output.sample_indices))}"
                )
            if output.sample_labels:
                kwargs.append(
                    f"sample_labels={_py_literal(list(output.sample_labels))}"
                )
            lines.append(
                f"{_surface_call(surface, 'save')}(\"mode\", {', '.join(kwargs)})"
            )
            continue
        if isinstance(output, SaveDispersion):
            kwargs = []
            if output.name != "dispersion":
                kwargs.append(f"name={_py_repr(output.name)}")
            if not output.include_branch_table:
                kwargs.append("include_branch_table=False")
            suffix = f", {', '.join(kwargs)}" if kwargs else ""
            lines.append(f"{_surface_call(surface, 'save')}(\"dispersion\"{suffix})")
            continue
        if isinstance(output, SaveEigenDiagnostics):
            kwargs = []
            for name, value, default in (
                ("include_tracking", output.include_tracking, True),
                ("include_residuals", output.include_residuals, True),
                ("include_overlaps", output.include_overlaps, True),
                ("include_tangent_leakage", output.include_tangent_leakage, True),
                ("include_orthogonality", output.include_orthogonality, True),
            ):
                if value != default:
                    kwargs.append(f"{name}={_py_literal(value)}")
            suffix = f", {', '.join(kwargs)}" if kwargs else ""
            lines.append(f"{_surface_call(surface, 'save')}(\"diagnostics\"{suffix})")
            continue
        if isinstance(output, SaveResponse):
            lines.append(
                f"{_surface_call(surface, 'save_response')}({_py_repr(output.observable)})"
            )
            continue
        raise ValueError(f"unsupported output type: {type(output).__name__}")
    return lines


def _output_family(output: object) -> str | None:
    if isinstance(output, (SaveSpectrum, SaveMode, SaveDispersion, SaveEigenDiagnostics)):
        return "eigen"
    if isinstance(output, SaveResponse):
        return "response"
    if isinstance(output, (SaveField, SaveScalar, Snapshot)):
        return "time"
    return None


def _stage_output_families(study: object) -> frozenset[str]:
    if isinstance(study, Eigenmodes):
        return frozenset(("eigen",))
    if isinstance(study, FrequencyResponse):
        return frozenset(("eigen", "response"))
    if isinstance(study, (Hysteresis, Relaxation, TimeEvolution)):
        return frozenset(("time",))
    return frozenset()


def _sync_stage_output_snapshot(
    active_outputs: Sequence[object],
    stage: LoadedStage,
    magnet_vars: dict[str, str],
    *,
    surface: str,
) -> tuple[list[str], list[object]]:
    """Reconcile only the output families captured by this immutable stage."""
    study = stage.problem.study
    if study is None or surface != "study":
        return [], list(active_outputs)

    families = _stage_output_families(study)
    if not families:
        return [], list(active_outputs)

    desired = list(_study_outputs(study))
    active = list(active_outputs)
    current = [output for output in active if _output_family(output) in families]
    is_prefix = len(current) <= len(desired) and current == desired[: len(current)]
    if is_prefix:
        missing = desired[len(current) :]
        statements = _render_output_statements(
            missing,
            magnet_vars,
            surface=surface,
        )
        return statements, [*active, *missing]

    # A stage snapshot can reflect a clear or replacement that happened after
    # an earlier stage. Rebuild the output state at this boundary, retaining
    # other families already known to be active while replacing this stage's
    # own family with its exact captured selectors.
    retained = [output for output in active if _output_family(output) not in families]
    restored = [*retained, *desired]
    statements = [f"{_surface_call(surface, 'clear_outputs')}()"]
    statements.extend(
        _render_output_statements(restored, magnet_vars, surface=surface)
    )
    return statements, restored


def _periodic_output_name(output: object) -> str | None:
    if isinstance(output, SaveField):
        return output.field
    if isinstance(output, SaveScalar):
        return output.scalar
    return None


def _apply_autosave_output_action(
    active_outputs: Sequence[object],
    *,
    enabled: bool,
    quantity: str | None,
    output_name: str | None = None,
    output_kind: object = None,
    every: SamplingPeriod | None = None,
) -> list[object]:
    active = list(active_outputs)
    if not enabled:
        if quantity is None:
            return []
        return [output for output in active if _periodic_output_name(output) != quantity]

    if output_name is None or every is None:
        raise ValueError("enabled autosave output requires a name and sampling cadence")
    if output_kind in {"field", "field_auto", "field_resolved_auto"}:
        replacement: object = SaveField(field=output_name, every=every)
    elif output_kind in {"scalar", "scalar_auto", "scalar_resolved_auto"}:
        replacement = SaveScalar(scalar=output_name, every=every)
    else:
        raise ValueError(f"unsupported autosave output kind: {output_kind!r}")
    return [
        output for output in active if _periodic_output_name(output) != output_name
    ] + [replacement]


def _render_table_autosave(
    problem: Problem,
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    if problem.study is None:
        return []
    table_autosave = _table_autosave_from_override(
        overrides.get("table_autosave"),
    ) or _study_table_autosave(problem.study)
    if table_autosave is None:
        return []
    return _render_table_autosave_policy(table_autosave, surface=surface)


def _render_table_autosave_policy(table_autosave: TableAutosave, *, surface: str) -> list[str]:

    kwargs = (
        [f"every_steps={table_autosave.every_steps}"]
        if table_autosave.every_steps is not None
        else [f"{_py_sampling_period(table_autosave.t_sampl)}"]
    )
    quantities = tuple(table_autosave.quantities or DEFAULT_TABLE_AUTOSAVE_QUANTITIES)
    if quantities != DEFAULT_TABLE_AUTOSAVE_QUANTITIES:
        kwargs.append(f"quantities={_py_literal(list(quantities))}")
    if table_autosave.table_id != "default":
        kwargs.append(f"table_id={_py_literal(table_autosave.table_id)}")
    lines = [
        "# Table autosave",
        f"{_surface_call(surface, 'tableautosave')}({', '.join(kwargs)})",
    ]
    lines.extend(
        f"{_surface_call(surface, 'tableadd')}({_py_repr(expression)})"
        for expression in table_autosave.expressions
    )
    return lines


def _table_autosave_from_override(value: object) -> TableAutosave | None:
    if not isinstance(value, dict):
        return None
    if value.get("kind") not in {None, "table_autosave"}:
        return None
    every_steps = value.get("every_steps")
    if isinstance(every_steps, bool) or not isinstance(every_steps, int):
        every_steps = None
    sample_period = _requested_sampling_period_from_ir(value, "sample_period_s")
    if sample_period is None and every_steps is None:
        return None
    quantities = value.get("quantities")
    expressions = value.get("expressions")
    return TableAutosave(
        t_sampl=sample_period,
        every_steps=every_steps,
        quantities=quantities if isinstance(quantities, list) else None,
        expressions=expressions if isinstance(expressions, list) else (),
        table_id=str(value.get("table_id") or "default"),
    )


def _render_relax_adaptive_policy_args(policy: AdaptiveTimestep) -> list[str]:
    if policy._tolerance_mode == "max_error":
        args: list[str] = []
        if policy.dt_initial is not None:
            args.append(f"dt_initial={_py_number(policy.dt_initial)}")
        args.extend(
            [
                f"max_err={_py_number(policy.atol)}",
                f"dt_min={_py_number(policy.dt_min)}",
            ]
        )
        if policy.dt_max is not None:
            args.append(f"dt_max={_py_number(policy.dt_max)}")
        return args

    adaptive_parts = [
        f"atol={_py_number(policy.atol)}",
        f"rtol={_py_number(policy.rtol)}",
        "dt_initial="
        + ("None" if policy.dt_initial is None else _py_number(policy.dt_initial)),
        f"dt_min={_py_number(policy.dt_min)}",
        "dt_max=" + ("None" if policy.dt_max is None else _py_number(policy.dt_max)),
        f"safety={_py_number(policy.safety)}",
        f"growth_limit={_py_number(policy.growth_limit)}",
        f"shrink_limit={_py_number(policy.shrink_limit)}",
    ]
    if policy.max_spin_rotation is not None:
        adaptive_parts.append(
            f"max_spin_rotation={_py_number(policy.max_spin_rotation)}"
        )
    if policy.norm_tolerance is not None:
        adaptive_parts.append(f"norm_tolerance={_py_number(policy.norm_tolerance)}")
    return [
        "adaptive_timestep=fm.AdaptiveTimestep("
        + ", ".join(adaptive_parts)
        + ")"
    ]


def _render_stages(
    stages: Sequence[LoadedStage],
    *,
    overrides: dict[str, object],
    surface: str,
    magnet_vars: dict[str, str],
    initial_outputs: Sequence[object],
    initial_table: TableAutosave | None,
    base_damping: Mapping[str, float],
    stage_fields: Mapping[int, list[float] | None],
    base_field: list[float] | None,
    initial_field: list[float] | None,
    magnet_names: dict[str, str],
    region_vars: dict[tuple[str, str], str],
    source_root: Path,
    mask_renderer: "_MaskAntennaRenderer | None" = None,
    source_preparation_assets=None,
) -> list[str]:
    if not stages:
        return []
    if mask_renderer is None:
        mask_renderer = _MaskAntennaRenderer(
            reserved_names={"study", "fm", *magnet_vars.values(), *region_vars.values()},
            source_root=source_root,
        )
    solver_override = _normalize_mapping(overrides.get("solver"))
    stage_overrides = overrides.get("stages")
    is_study_surface = surface == "study"
    active_outputs = list(initial_outputs)
    table_override = _table_autosave_from_override(overrides.get("table_autosave"))
    inherits_table = True
    lines = ["# Stages" if is_study_surface else "# Run"]
    magnet_vars_by_id = {
        object_id: magnet_vars[name]
        for object_id, name in magnet_names.items()
        if name in magnet_vars
    }
    previous_dynamics_signature: dict[str, object] | None = None
    active_field = initial_field
    for index, stage in enumerate(stages):
        stage_override = _stage_override_for(stage_overrides, index=index, stage=stage)
        lines.extend(_render_execution_intent(stage.problem.runtime_metadata, overrides=stage_override, surface=surface))
        for assignment in stage.magnetization_assignments:
            initializer = assignment.initializer
            if isinstance(initializer, SampledMagnetization) and initializer.source_path and assignment.region_id is None:
                magnet_var = magnet_vars[magnet_names[assignment.object_id]]
                rendered = _render_initial_magnetization(
                    initializer, magnet_var=magnet_var, source_root=source_root
                )
                lines.extend(rendered if isinstance(rendered, list) else [rendered])
                continue
            lines.append(_render_study_magnetization_assignment(
                assignment.object_id, assignment.region_id,
                initializer.to_ir() if initializer is not None else None,
                magnet_vars=magnet_vars_by_id, region_vars=region_vars,
            ))
        if is_study_surface and stage.problem.study is not None:
            output_lines, active_outputs = _sync_stage_output_snapshot(
                active_outputs,
                stage,
                magnet_vars,
                surface=surface,
            )
            lines.extend(output_lines)
        if stage.action is not None:
            action_kind = str(stage.action.get("kind") if isinstance(stage.action, dict) else "").strip().lower()
            if action_kind == "table_autosave":
                inherits_table = False
            if action_kind == "antenna_field_solve":
                if not is_study_surface:
                    raise ValueError("antenna_field_solve action requires the study API surface")
                definition = _normalize_mapping(stage.action.get("definition"))
                if not definition:
                    raise ValueError("antenna_field_solve action requires its definition")
                lines.append(
                    "study.stages.add_antenna_field_solve("
                    f"id={_py_literal(definition['id'])}, "
                    f"definition={_render_antenna_field_solve_definition_expr(definition, source_preparation_assets=source_preparation_assets)})"
                )
                continue
            if action_kind == "antenna_source_spectrum":
                if not is_study_surface:
                    raise ValueError("antenna_source_spectrum action requires the study API surface")
                request = _normalize_mapping(stage.action.get("request"))
                if not request:
                    raise ValueError("antenna_source_spectrum action requires its request")
                lines.append(
                    "study.add_antenna_spectrum_request("
                    f"request={_render_antenna_spectrum_request_expr(request)})"
                )
                continue
            if action_kind == "add_solved_antenna_drive":
                if not is_study_surface:
                    raise ValueError("add_solved_antenna_drive requires the study API surface")
                projection = _normalize_mapping(stage.action.get("projection"))
                drive = _normalize_mapping(stage.action.get("drive"))
                if not projection or not drive:
                    raise ValueError("add_solved_antenna_drive requires projection and drive")
                lines.append(
                    "study.add_solved_antenna_drive("
                    f"drive={_render_solved_antenna_drive_expr(drive)}, "
                    f"projection={_render_antenna_projection_expr(projection)})"
                )
                continue
            if action_kind == "save_state":
                artifact_name = str(stage.action.get("artifact_name") or "state_snapshot")
                call_parts = [f"artifact_name={_py_repr(artifact_name)}"]
                action_format = _text_value(stage.action.get("format"))
                action_dataset = _text_value(stage.action.get("dataset"))
                if action_format:
                    call_parts.append(f"format={_py_repr(action_format)}")
                if action_dataset:
                    call_parts.append(f"dataset={_py_repr(action_dataset)}")
                if is_study_surface:
                    stage_spec = f"fm.save_state_stage({', '.join(call_parts)})"
                    stage_id_arg = (
                        f", stage_id={_py_repr(stage.stage_id)}"
                        if stage.stage_id is not None
                        else ""
                    )
                    lines.append(
                        f"study.stages.add_stage({stage_spec}{stage_id_arg})"
                    )
                continue
            if action_kind == "load_state":
                if not is_study_surface:
                    raise ValueError("load_state action requires the study API surface")
                call_parts = []
                artifact_name = _text_value(stage.action.get("artifact_name"))
                state_path = _text_value(stage.action.get("state_path"))
                if artifact_name:
                    call_parts.append(f"artifact_name={_py_repr(artifact_name)}")
                if state_path:
                    call_parts.append(f"state_path={_py_repr(state_path)}")
                for key in ("format", "dataset"):
                    value = _text_value(stage.action.get(key))
                    if value:
                        call_parts.append(f"{key}={_py_repr(value)}")
                sample_index = stage.action.get("sample_index")
                if sample_index is not None:
                    call_parts.append(f"sample_index={int(sample_index)}")
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.add_load_state({', '.join(call_parts)})")
                continue
            if action_kind == "set_transport_current":
                if not is_study_surface:
                    raise ValueError(
                        "set_transport_current action requires the study API surface"
                    )
                module_id = _text_value(stage.action.get("module_id"))
                values = stage.action.get("terminal_outward_current_density_Apm2")
                if not module_id or not isinstance(values, dict):
                    raise ValueError(
                        "set_transport_current action requires module_id and terminal current mapping"
                    )
                call_parts = [
                    f"module_id={_py_repr(module_id)}",
                    "terminal_outward_current_density_Apm2=" + _py_literal(values),
                ]
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(
                    f"study.stages.set_transport_current({', '.join(call_parts)})"
                )
                continue
            if action_kind == "set_spin_torque_enabled":
                if not is_study_surface:
                    raise ValueError(
                        "set_spin_torque_enabled action requires the study API surface"
                    )
                module_id = _text_value(stage.action.get("module_id"))
                enabled = stage.action.get("enabled")
                if not module_id or not isinstance(enabled, bool):
                    raise ValueError(
                        "set_spin_torque_enabled action requires module_id and bool enabled"
                    )
                call_parts = [
                    f"module_id={_py_repr(module_id)}",
                    f"enabled={enabled!r}",
                ]
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(
                    f"study.stages.set_spin_torque_enabled({', '.join(call_parts)})"
                )
                continue
            if action_kind == "change_device":
                action_device = _text_value(stage.action.get("device")) or "auto"
                if is_study_surface:
                    lines.append(f"study.stages.change_device({_py_repr(action_device)})")
                continue
            if action_kind == "add_field_drive":
                drive = stage.action.get("drive")
                if isinstance(drive, RegionalFieldDrive):
                    drive_expr = _render_regional_field_drive_expr(drive)
                elif isinstance(drive, dict):
                    drive_expr = _render_regional_field_drive_payload_expr(drive)
                else:
                    raise TypeError("add_field_drive action requires a RegionalFieldDrive")
                if not is_study_surface:
                    raise ValueError("add_field_drive action requires the study API surface")
                call_parts = [drive_expr]
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.add_field_drive({', '.join(call_parts)})")
                continue
            if action_kind == "add_mask_field_drive":
                if not is_study_surface:
                    raise ValueError("add_mask_field_drive action requires the study API surface")
                lines.extend(
                    _render_add_mask_field_drive_lines(
                        mask_renderer,
                        _staged_mask_payloads([stage.action])[0],
                        stage.stage_id,
                    )
                )
                continue
            if action_kind == "update_mask_field_drive":
                if not is_study_surface:
                    raise ValueError("update_mask_field_drive action requires the study API surface")
                lines.append(
                    _render_update_mask_field_drive_line(mask_renderer, stage.action, stage.stage_id)
                )
                continue
            if action_kind == "remove_field_drive":
                if not is_study_surface:
                    raise ValueError("remove_field_drive action requires the study API surface")
                drive_id = _text_value(stage.action.get("drive_id"))
                if not drive_id:
                    raise ValueError("remove_field_drive action requires drive_id")
                mask_renderer.remove(drive_id)
                call_parts = [_py_repr(drive_id)]
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.remove_field_drive({', '.join(call_parts)})")
                continue
            if action_kind == "table_autosave":
                if not is_study_surface:
                    raise ValueError("table_autosave action requires the study API surface")
                call_parts: list[str] = []
                if bool(stage.action.get("enabled", True)):
                    table = _normalize_mapping(stage.action.get("table_autosave"))
                    sample_period = _requested_sampling_period_from_ir(table, "sample_period_s")
                    if sample_period is None:
                        raise ValueError("enabled table_autosave action requires a sampling cadence")
                    call_parts.append(_py_sampling_period(sample_period))
                    quantities = table.get("quantities")
                    if isinstance(quantities, list):
                        call_parts.append(f"quantities={_py_literal(quantities)}")
                else:
                    call_parts.append("enabled=False")
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.tableautosave({', '.join(call_parts)})")
                continue
            if action_kind == "autosave":
                if not is_study_surface:
                    raise ValueError("autosave action requires the study API surface")
                call_parts = []
                enabled = bool(stage.action.get("enabled", True))
                quantity = _text_value(stage.action.get("quantity")) or None
                output_name = None
                output_kind = None
                every = None
                if enabled:
                    output = _normalize_mapping(stage.action.get("output"))
                    output_name = _text_value(output.get("name")) or quantity
                    output_kind = output.get("kind")
                    every = _requested_sampling_period_from_ir(output, "every_seconds")
                    if not output_name or every is None:
                        raise ValueError("enabled autosave action requires output name and cadence")
                    call_parts.extend(
                        [
                            _py_repr(output_name),
                            f"every={_py_sampling_period(every)}",
                        ]
                    )
                else:
                    if quantity:
                        call_parts.append(_py_repr(quantity))
                    call_parts.append("enabled=False")
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.autosave({', '.join(call_parts)})")
                active_outputs = _apply_autosave_output_action(
                    active_outputs,
                    enabled=enabled,
                    quantity=quantity,
                    output_name=output_name,
                    output_kind=output_kind,
                    every=every,
                )
                continue
            if action_kind == "fft_response":
                if not is_study_surface:
                    raise ValueError("fft_response action requires the study API surface")
                call_parts = []
                if bool(stage.action.get("enabled", True)):
                    request = _normalize_mapping(stage.action.get("request"))
                    analysis = request.get("analysis", "gamma")
                    if analysis == "finite_k":
                        allowed = {
                            "schema_version", "analysis", "response_component",
                            "probe_count", "analysis_x_min_m", "analysis_x_max_m",
                        }
                        if set(request) - allowed:
                            raise ValueError("unsupported finite-k request keys cannot be exported losslessly")
                        if request.get("schema_version", "spin_wave_response.request.v1") != "spin_wave_response.request.v1":
                            raise ValueError("unsupported finite-k request schema_version")
                        model = FiniteKResponseAnalysis(
                            **{key: value for key, value in request.items() if key not in {"schema_version", "analysis"}}
                        )
                        args = [
                            f"{key}={_py_literal(value)}"
                            for key, value in model.to_runtime_metadata().items()
                            if key not in {"schema_version", "analysis"}
                        ]
                        call_parts.append(f"fm.FiniteKResponseAnalysis({', '.join(args)})")
                    elif analysis == "gamma":
                        call_parts.append(
                            _py_repr(str(request.get("response_component") or "my"))
                        )
                        detrend = str(request.get("detrend") or "linear")
                        window = str(request.get("window") or "hann")
                        floor = float(request.get("susceptibility_floor_fraction", 1e-6))
                        if detrend != "linear":
                            call_parts.append(f"detrend={_py_repr(detrend)}")
                        if window != "hann":
                            call_parts.append(f"window={_py_repr(window)}")
                        if floor != 1e-6:
                            call_parts.append(
                                f"susceptibility_floor_fraction={_py_number(floor)}"
                            )
                    else:
                        raise ValueError(f"unsupported FFT response analysis '{analysis}'")
                else:
                    call_parts.append("enabled=False")
                if stage.stage_id is not None:
                    call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
                lines.append(f"study.stages.fft_response({', '.join(call_parts)})")
                continue
            continue
        if stage.problem.study is None:
            continue
        study = stage.problem.study
        active_field = _render_external_field_change(
            lines, active_field, stage_fields.get(index, base_field), surface,
        )
        if isinstance(study, Hysteresis):
            if not is_study_surface:
                raise ValueError("canonical hysteresis rewrite requires the study API surface")
            lines.append(
                f"study.stages.add_hysteresis_sweep({', '.join(_render_hysteresis_stage_args(study))})"
            )
            continue
        if isinstance(study, (FieldOnly, AntennaFieldSolve)):
            continue
        stage_dynamics = stage.problem.study.dynamics
        dynamics_signature = (
            stage_dynamics.to_ir() if stage_dynamics is not None else None
        )
        if (previous_dynamics_signature is not None and dynamics_signature != previous_dynamics_signature) or (
            isinstance(study, TimeEvolution) and "adaptive_timestep" in stage_override
        ):
            if stage_dynamics is not None:
                stage_solver_override = dict(solver_override)
                timestep_policy_keys = (
                    "fixed_timestep",
                    "adaptive_timestep",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                )
                has_stage_fixed_policy = (
                    _number_or_none(stage_override.get("fixed_timestep"))
                    is not None
                )
                has_stage_adaptive_policy = isinstance(
                    stage_override.get("adaptive_timestep"), dict
                )
                has_stage_convenience_policy = any(
                    _number_or_none(stage_override.get(key)) is not None
                    for key in ("dt_initial", "dt_min", "dt_max", "max_err")
                )
                # A stage policy replaces the inherited study policy as one
                # choice. Keep conflicting stage-authored choices intact so
                # _render_solver_call still rejects them as ambiguous.
                if has_stage_fixed_policy and not (
                    has_stage_adaptive_policy or has_stage_convenience_policy
                ):
                    for key in timestep_policy_keys:
                        if key != "fixed_timestep":
                            stage_solver_override.pop(key, None)
                elif has_stage_adaptive_policy and not (
                    has_stage_fixed_policy or has_stage_convenience_policy
                ):
                    for key in timestep_policy_keys:
                        if key != "adaptive_timestep":
                            stage_solver_override.pop(key, None)
                elif has_stage_convenience_policy and not (
                    has_stage_fixed_policy or has_stage_adaptive_policy
                ):
                    for key in timestep_policy_keys:
                        if key not in {"dt_initial", "dt_min", "dt_max", "max_err"}:
                            stage_solver_override.pop(key, None)
                elif "adaptive_timestep" in stage_override and stage_override["adaptive_timestep"] is None:
                    for key in timestep_policy_keys:
                        stage_solver_override.pop(key, None)
                for key in (
                    "integrator",
                    "fixed_timestep",
                    "demag_interval_s",
                    "adaptive_timestep",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                ):
                    if key in stage_override:
                        stage_solver_override[key] = stage_override[key]
                lines.append(
                    _render_solver_call(
                        stage_dynamics,
                        stage_solver_override,
                        surface=surface,
                    )
                )
        previous_dynamics_signature = dynamics_signature

        if isinstance(study, Eigenmodes):
            raw_count = stage_override.get("eigen_count")
            if raw_count in (None, ""):
                count = study.count
            else:
                count = _positive_int(raw_count)
                if count is None:
                    raise ValueError("canonical rewrite received an invalid eigen_count")
            target = _override_string(stage_override, "eigen_target", study.target) or study.target
            operator = _override_string(stage_override, "eigen_operator", study.operator) or study.operator
            include_demag_ov = stage_override.get("eigen_include_demag")
            include_demag = bool(include_demag_ov) if isinstance(include_demag_ov, bool) else study.include_demag
            equilibrium_source = _override_string(stage_override, "eigen_equilibrium_source", study.equilibrium_source) or study.equilibrium_source
            normalization = _override_string(stage_override, "eigen_normalization", study.normalization) or study.normalization
            damping_policy = _override_string(stage_override, "eigen_damping_policy", study.damping_policy) or study.damping_policy
            call_parts = [
                f"count={count}",
                f"target={_py_repr(target)}",
            ]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            target_frequency = _override_number(stage_override, "eigen_target_frequency", study.target_frequency)
            if target_frequency is not None:
                call_parts.append(f"target_frequency={_py_number(target_frequency)}")
            frequency_min = _override_number(stage_override, "eigen_frequency_min", study.frequency_min)
            if frequency_min is not None:
                call_parts.append(f"frequency_min={_py_number(frequency_min)}")
            frequency_max = _override_number(stage_override, "eigen_frequency_max", study.frequency_max)
            if frequency_max is not None:
                call_parts.append(f"frequency_max={_py_number(frequency_max)}")
            if operator != "linearized_llg":
                call_parts.append(f"operator={_py_repr(operator)}")
            call_parts.append(f"include_demag={include_demag!r}")
            call_parts.append(f"equilibrium_source={_py_repr(equilibrium_source)}")
            equilibrium_artifact = _override_string(stage_override, "eigen_equilibrium_artifact", study.equilibrium_artifact)
            if equilibrium_artifact is not None:
                call_parts.append(f"equilibrium_artifact={_py_repr(equilibrium_artifact)}")
            call_parts.append(f"normalization={_py_repr(normalization)}")
            call_parts.append(f"damping_policy={_py_repr(damping_policy)}")
            spin_wave_bc_config = stage_override.get("eigen_spin_wave_bc_config")
            if isinstance(spin_wave_bc_config, dict):
                spin_wave_bc = dict(spin_wave_bc_config)
                spin_wave_bc_kind = _override_string(
                    stage_override,
                    "eigen_spin_wave_bc",
                    spin_wave_bc.get("kind"),
                )
                if spin_wave_bc_kind:
                    spin_wave_bc["kind"] = spin_wave_bc_kind
            else:
                spin_wave_bc = (
                    _override_string(stage_override, "eigen_spin_wave_bc", None)
                    or study.spin_wave_bc
                )
            if spin_wave_bc != "free":
                call_parts.append(f"bc={_render_spin_wave_bc_expr(spin_wave_bc)}")
            magnetostatic_bc = _override_string(
                stage_override, "eigen_magnetostatic_bc", study.magnetostatic_bc
            ) or study.magnetostatic_bc
            if magnetostatic_bc != "open":
                call_parts.append(f"magnetostatic_bc={_py_repr(magnetostatic_bc)}")
            solver_policy = study.solver_policy
            solver_rtol = _override_number(
                stage_override,
                "eigen_solver_rtol",
                solver_policy.residual_tolerance if solver_policy is not None else None,
            )
            if solver_rtol is not None:
                call_parts.append(f"solver_rtol={_py_number(solver_rtol)}")
            solver_max_outer_iterations = _override_int(
                stage_override,
                "eigen_solver_max_outer_iterations",
                solver_policy.max_outer_iterations if solver_policy is not None else None,
            )
            if solver_max_outer_iterations is not None:
                call_parts.append(
                    f"solver_max_outer_iterations={solver_max_outer_iterations}"
                )
            solver_max_linear_iterations = _override_int(
                stage_override,
                "eigen_solver_max_linear_iterations",
                solver_policy.max_linear_iterations if solver_policy is not None else None,
            )
            if solver_max_linear_iterations is not None:
                call_parts.append(
                    f"solver_max_linear_iterations={solver_max_linear_iterations}"
                )
            k_path_raw = _override_string(stage_override, "eigen_k_path", None)
            k_path_expr = _render_stage_k_path_expr(
                k_path_raw
            )
            if k_path_raw is not None and k_path_raw.strip() and k_path_expr is None:
                raise ValueError("canonical rewrite received an invalid eigen_k_path")
            k_vector_raw = _override_string(stage_override, "eigen_k_vector", None)
            if k_path_expr is not None and k_vector_raw is not None and k_vector_raw.strip():
                raise ValueError(
                    "canonical rewrite cannot set both eigen_k_path and eigen_k_vector"
                )
            if k_path_expr is not None:
                call_parts.append(f"k_sampling={k_path_expr}")
            elif k_vector_raw is not None and k_vector_raw.strip():
                components = [component.strip() for component in k_vector_raw.split(",")]
                if len(components) != 3:
                    raise ValueError("canonical rewrite received an invalid eigen_k_vector")
                try:
                    parsed = tuple(float(component) for component in components)
                except ValueError as exc:
                    raise ValueError(
                        "canonical rewrite received an invalid eigen_k_vector"
                    ) from exc
                if not all(math.isfinite(component) for component in parsed):
                    raise ValueError("canonical rewrite received an invalid eigen_k_vector")
                call_parts.append(f"k_vector={parsed!r}")
            elif study.k_vector is not None:
                call_parts.append(f"k_vector={study.k_vector!r}")
            elif study.k_sampling is not None:
                k_sampling_expr = _render_k_sampling_expr(study.k_sampling)
                if k_sampling_expr is not None:
                    call_parts.append(f"k_sampling={k_sampling_expr}")
            if study.bias_field_sweep is not None:
                sweep = study.bias_field_sweep
                call_parts.append(
                    "bias_field_sweep=fm.BiasFieldSweep("
                    f"samples_a_per_m={_py_bias_field_sweep_samples_literal(sweep.samples_a_per_m)}, "
                    f"equilibrium_policy={_py_repr(sweep.equilibrium_policy)}, "
                    f"continuation_seed={_py_repr(sweep.continuation_seed)})"
                )
            eigen_include_mech_ov = stage_override.get("eigen_include_mechanics")
            eigen_include_mech = (
                bool(eigen_include_mech_ov)
                if isinstance(eigen_include_mech_ov, bool)
                else study.include_mechanics
            )
            if eigen_include_mech:
                call_parts.append("include_mechanics=True")
            eigen_eq_mech_ov = stage_override.get("eigen_equilibrium_mechanics")
            eigen_eq_mech = (
                eigen_eq_mech_ov
                if isinstance(eigen_eq_mech_ov, Mapping)
                else (
                    study.equilibrium_mechanics.to_ir()
                    if study.equilibrium_mechanics is not None
                    else None
                )
            )
            if isinstance(eigen_eq_mech, Mapping):
                call_parts.append(
                    f"equilibrium_mechanics={_render_equilibrium_mechanics_expr(eigen_eq_mech)}"
                )
            eigen_mech_damp = _override_string(
                stage_override,
                "eigen_mechanical_damping_policy",
                study.mechanical_damping_policy,
            )
            if eigen_mech_damp is not None:
                call_parts.append(f"mechanical_damping_policy={_py_repr(eigen_mech_damp)}")
            if is_study_surface:
                lines.append(f"study.stages.add_eigenmodes({', '.join(call_parts)})")
            else:
                lines.append(f"{_surface_call(surface, 'eigenmodes')}({', '.join(call_parts)})")
            continue
        if isinstance(study, FrequencyResponse):
            frequency_values = ", ".join(_py_number(float(freq)) for freq in study.frequencies_hz)
            call_parts = [f"frequencies_hz=[{frequency_values}]"]
            if study.excitation_field_au_per_m != (0.0, 0.0, 1.0):
                call_parts.append(
                    f"excitation_field_au_per_m={_py_tuple3(study.excitation_field_au_per_m)}"
                )
            if abs(study.excitation_phase_rad) > 1e-15:
                call_parts.append(f"excitation_phase_rad={_py_number(study.excitation_phase_rad)}")
            call_parts.append(f"include_demag={study.include_demag!r}")
            equilibrium_source = _override_string(stage_override, "frequency_equilibrium_source", study.equilibrium_source) or study.equilibrium_source
            equilibrium_artifact = _override_string(stage_override, "frequency_equilibrium_artifact", study.equilibrium_artifact)
            if equilibrium_source != "provided":
                call_parts.append(f"equilibrium_source={_py_repr(equilibrium_source)}")
            if equilibrium_artifact is not None:
                call_parts.append(f"equilibrium_artifact={_py_repr(equilibrium_artifact)}")
            if study.normalization != "unit_l2":
                call_parts.append(f"normalization={_py_repr(study.normalization)}")
            if study.damping_policy != "ignore":
                call_parts.append(f"damping_policy={_py_repr(study.damping_policy)}")
            if study.spin_wave_bc != "free":
                call_parts.append(f"bc={_render_spin_wave_bc_expr(study.spin_wave_bc)}")
            if study.magnetostatic_bc != "open":
                call_parts.append(f"magnetostatic_bc={_py_repr(study.magnetostatic_bc)}")
            if study.solver_policy is not None:
                if study.solver_policy.method is not None:
                    call_parts.append(
                        f"solver_method={_py_repr(study.solver_policy.method)}"
                    )
                if study.solver_policy.preconditioner is not None:
                    call_parts.append(
                        f"solver_preconditioner={_py_repr(study.solver_policy.preconditioner)}"
                    )
                if study.solver_policy.max_iterations is not None:
                    call_parts.append(
                        f"solver_max_iterations={study.solver_policy.max_iterations}"
                    )
                if study.solver_policy.restart_iterations is not None:
                    call_parts.append(
                        f"solver_restart_iterations={study.solver_policy.restart_iterations}"
                    )
                if study.solver_policy.rtol is not None:
                    call_parts.append(f"solver_rtol={_py_number(study.solver_policy.rtol)}")
            if study.k_vector is not None:
                call_parts.append(f"k_vector={study.k_vector!r}")
            freq_include_mech_ov = stage_override.get("frequency_include_mechanics")
            freq_include_mech = (
                bool(freq_include_mech_ov)
                if isinstance(freq_include_mech_ov, bool)
                else study.include_mechanics
            )
            if freq_include_mech:
                call_parts.append("include_mechanics=True")
            freq_eq_mech_ov = stage_override.get("frequency_equilibrium_mechanics")
            freq_eq_mech = (
                freq_eq_mech_ov
                if isinstance(freq_eq_mech_ov, Mapping)
                else (
                    study.equilibrium_mechanics.to_ir()
                    if study.equilibrium_mechanics is not None
                    else None
                )
            )
            if isinstance(freq_eq_mech, Mapping):
                call_parts.append(
                    f"equilibrium_mechanics={_render_equilibrium_mechanics_expr(freq_eq_mech)}"
                )
            freq_mech_damp = _override_string(
                stage_override,
                "frequency_mechanical_damping_policy",
                study.mechanical_damping_policy,
            )
            if freq_mech_damp is not None:
                call_parts.append(f"mechanical_damping_policy={_py_repr(freq_mech_damp)}")
            if is_study_surface:
                lines.append(f"study.stages.add_frequency_response({', '.join(call_parts)})")
            else:
                lines.append(f"{_surface_call(surface, 'frequency_response')}({', '.join(call_parts)})")
            continue

        if isinstance(study, Relaxation):
            relax_override = _normalize_mapping(solver_override.get("relax"))
            algorithm = (
                _override_string(stage_override, "relax_algorithm", None)
                or _override_string(relax_override, "algorithm", study.algorithm)
                or study.algorithm
            )
            relax_solver = _override_string(stage_override, "integrator", None)
            if study.dynamics is not None:
                relax_solver = relax_solver or study.dynamics.integrator
            relax_fixed_timestep = _override_number(
                stage_override,
                "fixed_timestep",
                study.dynamics.fixed_timestep if study.dynamics is not None else None,
            )
            has_stage_adaptive_override = "adaptive_timestep" in stage_override
            stage_adaptive_override = _normalize_mapping(
                stage_override.get("adaptive_timestep")
            )
            stage_adaptive_policy: AdaptiveTimestep | None = None
            if stage_adaptive_override:
                if stage_adaptive_override.get("tolerance_mode") == "max_error":
                    stage_adaptive_policy = _max_error_policy_with_overrides(
                        None,
                        {
                            "max_err": stage_adaptive_override.get("atol"),
                            "dt_initial": stage_adaptive_override.get("dt_initial"),
                            "dt_min": stage_adaptive_override.get("dt_min"),
                            "dt_max": stage_adaptive_override.get("dt_max"),
                        },
                    )
                else:
                    stage_adaptive_policy = _advanced_policy_with_overrides(
                        None, stage_adaptive_override
                    )
            if stage_adaptive_policy is not None:
                relax_fixed_timestep = None
            torque_tolerance = _override_number(
                stage_override,
                "torque_tolerance",
                _override_number(
                    relax_override,
                    "torque_tolerance",
                    study.torque_tolerance,
                ),
            )
            energy_tolerance = _override_number(
                stage_override,
                "energy_tolerance",
                _override_number(
                    relax_override,
                    "energy_tolerance",
                    study.energy_tolerance,
                ),
            )
            max_steps = _override_int(
                stage_override,
                "max_steps",
                _override_int(relax_override, "max_steps", study.max_steps),
            )
            max_relaxation_time_s = _override_number(
                stage_override,
                "max_relaxation_time_s",
                _override_number(
                    relax_override,
                    "max_relaxation_time_s",
                    study.stop.max_relaxation_time_s,
                ),
            )
            torque_tolerance_argument = (
                "tolA" if study.torque_tolerance_unit == "A/m" else "tolT"
            )
            torque_tolerance_value = (
                None
                if torque_tolerance is None
                else torque_tolerance
                if study.torque_tolerance_unit == "A/m"
                else torque_tolerance * 4.0e-7 * math.pi
            )
            call_parts = [f"algorithm={_py_repr(algorithm)}"]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            needs_stop_object = (
                torque_tolerance is None
                or max_steps is None
                or max_relaxation_time_s is not None
            )
            if needs_stop_object:
                if torque_tolerance is not None:
                    call_parts.append(
                        f"{torque_tolerance_argument}="
                        f"{_py_number(torque_tolerance_value)}"
                    )
                stop_parts: list[str] = []
                stop_parts.append(
                    "torque_tolerance_apm=None"
                    if torque_tolerance is None
                    else f"torque_tolerance_apm={_py_number(torque_tolerance)}"
                )
                if energy_tolerance is not None:
                    stop_parts.append(
                        f"energy_tolerance_j={_py_number(energy_tolerance)}"
                    )
                stop_parts.append(
                    "max_steps=None" if max_steps is None else f"max_steps={max_steps}"
                )
                if max_relaxation_time_s is not None:
                    stop_parts.append(
                        "max_relaxation_time_s="
                        f"{_py_number(max_relaxation_time_s)}"
                    )
                call_parts.append(f"stop=fm.RelaxStop({', '.join(stop_parts)})")
            else:
                call_parts.append(
                    f"{torque_tolerance_argument}="
                    f"{_py_number(torque_tolerance_value)}"
                )  # type: ignore[operator]
                call_parts.append(f"max_steps={max_steps}")
                if energy_tolerance is not None:
                    call_parts.append(
                        f"energy_tolerance={_py_number(energy_tolerance)}"
                    )
            if algorithm == "llg_overdamped":
                relax_alpha = _finite_number(stage_override.get("relax_alpha"))
                if relax_alpha is not None:
                    call_parts.append(f"relax_alpha={_py_number(relax_alpha)}")
                refresh = study.dynamics.field_refresh if study.dynamics is not None else None
                if refresh is not None and refresh.demag_interval_s is not None:
                    call_parts.append(
                        f"field_refresh=fm.FieldRefreshPolicy(demag_interval_s={_py_number(refresh.demag_interval_s)})"
                    )
                if relax_solver and relax_solver not in {"auto", "rk23"}:
                    call_parts.append(f"solver={_py_repr(relax_solver)}")
                if relax_fixed_timestep is not None:
                    call_parts.append(f"dt={_py_number(relax_fixed_timestep)}")
                if stage_adaptive_policy is not None:
                    call_parts.extend(
                        _render_relax_adaptive_policy_args(stage_adaptive_policy)
                    )
                elif (
                    not has_stage_adaptive_override
                    and relax_fixed_timestep is None
                    and study.dynamics is not None
                    and study.dynamics.adaptive_timestep is not None
                    and study.dynamics.adaptive_timestep._dt_min_explicit
                    and study.dynamics.adaptive_timestep.dt_max is not None
                ):
                    call_parts.extend(
                        _render_relax_adaptive_policy_args(
                            study.dynamics.adaptive_timestep
                        )
                    )
            relax_mechanics = _override_string(stage_override, "mechanics", study.mechanics) or study.mechanics
            relax_elastic_rtol = _override_number(stage_override, "elastic_rtol", study.elastic_rtol)
            relax_mech_solver = _override_string(
                stage_override, "mechanical_solver", study.mechanical_solver
            ) or study.mechanical_solver
            if relax_mechanics is not None:
                call_parts.append(f"mechanics={_py_repr(relax_mechanics)}")
                if relax_elastic_rtol is not None and relax_elastic_rtol != 1e-10:
                    call_parts.append(f"elastic_rtol={_py_float_roundtrip(relax_elastic_rtol)}")
            if relax_mech_solver != "auto":
                call_parts.append(f"mechanical_solver={_py_repr(relax_mech_solver)}")
            if is_study_surface:
                relax_call = f"study.stages.add_relax({', '.join(call_parts)})"
                if stage.table_autosave is not None:
                    table = stage.table_autosave
                    table_parts = [f"every_steps={table.every_steps}"]
                    if table.quantities is not None:
                        table_parts.append(
                            f"quantities={_py_literal(list(table.quantities))}"
                        )
                    if table.table_id != "default":
                        table_parts.append(f"table_id={_py_repr(table.table_id)}")
                    relax_call += f".tableautosave({', '.join(table_parts)})"
                relax_autosave = _stage_autosave_with_override(stage_override, stage.autosave)
                if relax_autosave is not None:
                    relax_call += _render_stage_autosave(relax_autosave)
                lines.append(relax_call)
            else:
                lines.append(f"{_surface_call(surface, 'relax')}({', '.join(call_parts)})")
            continue

        until_seconds = _override_number(
            stage_override,
            "until_seconds",
            stage.default_until_seconds,
        )
        if until_seconds is None:
            raise ValueError(
                "canonical rewrite requires DEFAULT_UNTIL for time-evolution scripts"
            )
        # Reproduce non-action sampling changes between Runs without inserting
        # configuration stages into the authored pipeline.
        stage_table = _study_table_autosave(study)
        inherits_table = inherits_table and stage_table == initial_table
        if inherits_table and table_override is not None:
            stage_table = table_override
        if stage_table is not None:
            lines.extend(_render_table_autosave_policy(stage_table, surface=surface))
        else:
            lines.append(f"{_surface_call(surface, 'tableautosave')}(enabled=False)")
        if not is_study_surface:
            lines.append(f"{_surface_call(surface, 'clear_outputs')}()")
            lines.extend(_render_outputs(stage.problem, _magnet_variable_names(stage.problem, overrides=overrides), surface=surface))
        if is_study_surface:
            run_parts: list[str] = []
            if stage.stage_id is not None:
                run_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
            run_parts.append(f"until={_py_number(until_seconds)}")
            run_mechanics = _override_string(stage_override, "mechanics", study.mechanics) or study.mechanics
            run_mech_scheme = (
                _override_string(stage_override, "mechanical_scheme", study.mechanical_scheme)
                or study.mechanical_scheme
            )
            run_mech_solver = (
                _override_string(stage_override, "mechanical_solver", study.mechanical_solver)
                or study.mechanical_solver
            )
            run_elastic_rtol = _override_number(stage_override, "elastic_rtol", study.elastic_rtol)
            run_mech_dt = _override_number(stage_override, "mechanical_dt", study.mechanical_dt)
            if run_mechanics is not None:
                run_parts.append(f"mechanics={_py_repr(run_mechanics)}")
                if run_mechanics == "quasistatic" and run_elastic_rtol is not None and run_elastic_rtol != 1e-10:
                    run_parts.append(f"elastic_rtol={_py_float_roundtrip(run_elastic_rtol)}")
            if run_mech_scheme != "auto":
                run_parts.append(f"mechanical_scheme={_py_repr(run_mech_scheme)}")
            if run_mech_solver != "auto":
                run_parts.append(f"mechanical_solver={_py_repr(run_mech_solver)}")
            if run_mech_dt is not None:
                run_parts.append(f"mechanical_dt={_py_float_roundtrip(run_mech_dt)}")
            run_call = f"study.stages.add_run({', '.join(run_parts)})"
            run_autosave = _stage_autosave_with_override(stage_override, stage.autosave)
            if run_autosave is not None:
                run_call += _render_stage_autosave(run_autosave)
        else:
            run_call = f"{_surface_call(surface, 'run')}({_py_number(until_seconds)})"
        lines.extend(_with_run_damping(
            [run_call], _run_damping(stage, base_damping), magnet_vars_by_id
        ))
    _render_external_field_change(lines, active_field, base_field, surface)
    return lines


def _stage_autosave_with_override(
    stage_override: Mapping[str, object],
    loaded: StageAutosave | None,
) -> StageAutosave | None:
    """Scene stage autosave wins when present; explicit null clears it."""
    if "autosave" in stage_override:
        return _scene_stage_autosave(stage_override["autosave"])
    return loaded


def _render_stage_autosave(policy: StageAutosave) -> str:
    parts: list[str] = []
    if policy.target != "main":
        parts.append(f"target={_py_repr(policy.target)}")
    if policy.layout != "continuous":
        parts.append(f"layout={_py_repr(policy.layout)}")
    if policy.format != "zarr":
        parts.append(f"format={_py_repr(policy.format)}")
    if policy.table is not None:
        parts.append(f"table={_render_stage_table_autosave(policy.table)}")
    if policy.fields:
        fields = ", ".join(
            _render_field_autosave(field_policy)
            for field_policy in policy.fields
        )
        parts.append(f"fields=[{fields}]")
    return f".autosave(fm.StageAutosave({', '.join(parts)}))"


def _render_stage_table_autosave(table: TableAutosave) -> str:
    parts: list[str] = []
    if table.every_steps is not None:
        parts.append(f"every_steps={table.every_steps}")
    else:
        parts.append(f"t_sampl={_py_sampling_period(table.t_sampl)}")
    if table.quantities is not None:
        parts.append(f"quantities={_py_literal(list(table.quantities))}")
    if table.expressions:
        parts.append(f"expressions={_py_literal(list(table.expressions))}")
    if table.table_id != "default":
        parts.append(f"table_id={_py_repr(table.table_id)}")
    return f"fm.TableAutosave({', '.join(parts)})"


def _render_field_autosave(field_policy: object) -> str:
    quantity = getattr(field_policy, "quantity")
    every_steps = getattr(field_policy, "every_steps")
    every = getattr(field_policy, "every")
    cadence = (
        f"every_steps={every_steps}"
        if every_steps is not None
        else f"every={_py_sampling_period(every)}"
    )
    return f"fm.FieldAutosave({_py_repr(quantity)}, {cadence})"


def _render_hysteresis_stage_args(study: Hysteresis) -> list[str]:
    return _render_hysteresis_payload_args(study.to_ir())


def _render_hysteresis_payload_args(payload: Mapping[str, object]) -> list[str]:
    args: list[str] = []
    for key in ("field_min_mT", "field_max_mT", "field_step_mT"):
        if key in payload:
            args.append(f"{key}={_py_number(float(payload[key]))}")
    if "field_values_mT" in payload:
        args.append(f"field_values_mT={_py_literal(payload['field_values_mT'])}")
    if "direction" in payload:
        args.append(f"direction={_py_literal(payload['direction'])}")
    if "orientation" in payload:
        args.append(f"orientation={_render_hysteresis_orientation(payload['orientation'])}")
    args.append(f"measurement_axis={_render_hysteresis_measurement_axis(payload['measurement_axis'])}")
    if "angular_family" in payload:
        args.append(f"angular_family={_render_hysteresis_angular_family(payload['angular_family'])}")
    args.append(f"initial_protocol={_py_repr(str(payload['initial_protocol']))}")
    if "initial_state_ref" in payload:
        args.append(f"initial_state_ref={_py_repr(str(payload['initial_state_ref']))}")
    if "saturation" in payload:
        args.append(f"saturation={_render_hysteresis_saturation(payload['saturation'])}")
    args.append(f"branch_mode={_py_repr(str(payload['branch_mode']))}")
    if "settle_pipeline" in payload:
        args.append(f"settle_pipeline={_render_hysteresis_settle_pipeline(payload['settle_pipeline'])}")
    if "storage" in payload:
        args.append(f"storage={_render_hysteresis_storage(payload['storage'])}")
    if "field_schedule" in payload:
        args.append(f"field_schedule={_render_hysteresis_field_schedule(payload['field_schedule'])}")
    if "schedule_refinements" in payload:
        args.append(
            f"schedule_refinements={_render_hysteresis_field_windows(payload['schedule_refinements'])}"
        )
    if "adaptive_refinement" in payload:
        args.append(
            f"adaptive_refinement={_render_hysteresis_adaptive_refinement(payload['adaptive_refinement'])}"
        )
    if "minor_loops" in payload:
        args.append(f"minor_loops={_render_hysteresis_minor_loops(payload['minor_loops'])}")
    return args


def _render_hysteresis_orientation(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = str(payload.get("kind") or "")
    if kind == "preset":
        return f"fm.FieldOrientation.preset({_py_repr(str(payload.get('preset_name') or ''))})"
    if kind == "sample":
        return (
            "fm.FieldOrientation.sample("
            f"theta_deg={_py_number(float(payload.get('theta', 0.0)))}, "
            f"phi_deg={_py_number(float(payload.get('phi', 0.0)))})"
        )
    if kind == "global":
        return f"fm.FieldOrientation.global_vector({_py_literal(payload.get('vector'))})"
    raise ValueError(f"unsupported hysteresis field orientation kind {kind!r}")


def _render_hysteresis_adaptive_refinement(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"enabled={_py_literal(bool(payload.get('enabled', True)))}",
        f"max_passes={int(payload.get('max_passes', 1))}",
        f"max_insertions_per_pass={int(payload.get('max_insertions_per_pass', 16))}",
        f"dm_dh_threshold_per_mT={_py_number(float(payload.get('dm_dh_threshold_per_mT', 0.02)))}",
        f"max_step_mT={_py_number(float(payload.get('max_step_mT', 5.0)))}",
        f"min_step_mT={_py_number(float(payload.get('min_step_mT', 0.1)))}",
        f"include_zero_crossings={_py_literal(bool(payload.get('include_zero_crossings', True)))}",
        f"include_high_susceptibility={_py_literal(bool(payload.get('include_high_susceptibility', True)))}",
        f"include_in_metrics={_py_literal(bool(payload.get('include_in_metrics', False)))}",
    ]
    return "fm.AdaptiveRefinement(" + ", ".join(kwargs) + ")"


def _render_hysteresis_angular_family(value: object) -> str:
    payload = _normalize_mapping(value)
    variants = payload.get("variants")
    if not isinstance(variants, list):
        raise ValueError("hysteresis angular_family variants must be a list")
    args = [
        "variants=[" + ", ".join(_render_hysteresis_angular_variant(variant) for variant in variants) + "]",
        f"family_id={_py_repr(str(payload.get('family_id') or 'angular_family'))}",
    ]
    if payload.get("label"):
        args.append(f"label={_py_repr(str(payload.get('label')))}")
    return "fm.HysteresisAngularFamily(" + ", ".join(args) + ")"


def _render_hysteresis_angular_variant(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"variant_id={_py_repr(str(payload.get('variant_id') or ''))}",
        f"orientation={_render_hysteresis_orientation(payload.get('orientation'))}",
    ]
    if payload.get("label"):
        args.append(f"label={_py_repr(str(payload.get('label')))}")
    if "measurement_axis" in payload:
        args.append(
            f"measurement_axis={_render_hysteresis_measurement_axis(payload['measurement_axis'])}"
        )
    return "fm.HysteresisAngularVariant(" + ", ".join(args) + ")"


def _render_hysteresis_measurement_axis(value: object) -> str:
    if isinstance(value, str):
        return _py_repr(value)
    if isinstance(value, Mapping):
        payload = dict(value)
        kind = payload.get("kind")
        if kind == "custom":
            return f"fm.MeasurementAxis.custom({_py_literal(payload.get('vector'))})"
    raise ValueError(f"unsupported hysteresis measurement axis {value!r}")


def _render_hysteresis_saturation(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"mode={_py_repr(str(payload.get('mode') or 'auto'))}",
        f"max_field_mT={_py_number(float(payload.get('max_field_mT', 300.0)))}",
        f"susceptibility_threshold={_py_number(float(payload.get('susceptibility_threshold', 1e-3)))}",
        f"transverse_threshold={_py_number(float(payload.get('transverse_threshold', 1e-2)))}",
        f"on_failure={_py_repr(str(payload.get('on_failure') or 'continue_with_warning'))}",
    ]
    return f"fm.SaturationProbe({', '.join(args)})"


def _render_hysteresis_storage(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"scalar_history={_py_literal(bool(payload.get('scalar_history', True)))}",
        f"magnetization={_py_repr(str(payload.get('magnetization') or 'selected'))}",
        f"every_n={int(payload.get('every_n', 5))}",
        f"key_events={_py_literal(bool(payload.get('key_events', True)))}",
        f"key_event_threshold_dm={_py_number(float(payload.get('key_event_threshold_dm', 0.02)))}",
    ]
    return f"fm.HysteresisStorage({', '.join(args)})"


def _render_hysteresis_settle_pipeline(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = str(payload.get("kind") or "")
    if kind == "sequence":
        steps = payload.get("steps")
        if not isinstance(steps, list):
            raise ValueError("hysteresis settle pipeline sequence requires steps")
        rendered = ", ".join(_render_hysteresis_settle_step(step) for step in steps)
        return f"fm.SettlePipeline([{rendered}])"
    if kind == "tree":
        default = _render_hysteresis_settle_step(payload.get("default"))
        branches = payload.get("branches")
        if not isinstance(branches, list):
            raise ValueError("hysteresis settle tree requires branches")
        rendered_branches = ", ".join(_render_hysteresis_settle_branch(branch) for branch in branches)
        return f"fm.SettleTree(default={default}, branches=[{rendered_branches}])"
    raise ValueError(f"unsupported hysteresis settle pipeline kind {kind!r}")


def _render_hysteresis_settle_branch(value: object) -> str:
    payload = _normalize_mapping(value)
    return (
        "fm.SettleBranch("
        f"when={_py_repr(str(payload.get('when') or ''))}, "
        f"run={_render_hysteresis_settle_step(payload.get('run'))})"
    )


def _render_hysteresis_settle_step(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = str(payload.get("kind") or "")
    class_name = {
        "relax": "RelaxStep",
        "minimize": "MinimizeStep",
        "dynamics_settle": "DynamicsSettleStep",
    }.get(kind)
    if class_name is None:
        raise ValueError(f"unsupported hysteresis settle step kind {kind!r}")
    args: list[str] = []
    for key in (
        "method",
        "alpha",
        "torque_tolerance",
        "energy_tolerance",
        "damping",
        "max_steps",
        "applies_to",
        "stop_criteria",
        "timestep_s",
        "max_pseudotime_s",
        "max_physical_time_s",
        "on_non_convergence",
        "retry_timestep_scale",
        "retry_max_attempts",
    ):
        if key not in payload:
            continue
        value = payload[key]
        if isinstance(value, str):
            args.append(f"{key}={_py_repr(value)}")
        elif isinstance(value, bool):
            args.append(f"{key}={_py_literal(value)}")
        elif isinstance(value, int):
            args.append(f"{key}={value}")
        elif isinstance(value, float):
            args.append(f"{key}={_py_number(value)}")
        elif value is not None:
            args.append(f"{key}={_py_literal(value)}")
    return f"fm.{class_name}({', '.join(args)})"


def _render_hysteresis_field_schedule(value: object) -> str:
    payload = _normalize_mapping(value)
    segments = payload.get("segments")
    if not isinstance(segments, list):
        raise ValueError("hysteresis field schedule requires segments")
    rendered = ", ".join(_render_hysteresis_field_segment(segment) for segment in segments)
    return f"fm.PiecewiseFieldSchedule.mT([{rendered}])"


def _render_hysteresis_field_segment(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"start={_py_number(float(payload.get('start', 0.0)))}",
        f"stop={_py_number(float(payload.get('stop', 0.0)))}",
        f"step={_py_number(float(payload.get('step', 0.0)))}",
        f"segment_id={_py_repr(str(payload.get('segment_id') or ''))}",
        f"label={_py_repr(str(payload.get('label') or ''))}",
        f"endpoint_policy={_py_repr(str(payload.get('endpoint_policy') or 'include_stop'))}",
        f"reason={_py_repr(str(payload.get('reason') or ''))}",
    ]
    return f"fm.FieldSegment({', '.join(args)})"


def _render_hysteresis_field_windows(value: object) -> str:
    if not isinstance(value, list):
        raise ValueError("hysteresis schedule_refinements must be a list")
    return "[" + ", ".join(_render_hysteresis_field_window(window) for window in value) + "]"


def _render_hysteresis_field_window(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"center_mT={_py_number(float(payload.get('center_mT', 0.0)))}",
        f"half_width_mT={_py_number(float(payload.get('half_width_mT', 0.0)))}",
        f"step_mT={_py_number(float(payload.get('step_mT', 0.0)))}",
        f"reason={_py_repr(str(payload.get('reason') or ''))}",
    ]
    if payload.get("priority") is not None:
        args.append(f"priority={int(payload['priority'])}")
    return f"fm.FieldWindow({', '.join(args)})"


def _render_hysteresis_minor_loops(value: object) -> str:
    if not isinstance(value, list):
        raise ValueError("hysteresis minor_loops must be a list")
    return "[" + ", ".join(_render_hysteresis_minor_loop(loop) for loop in value) + "]"


def _render_hysteresis_minor_loop(value: object) -> str:
    payload = _normalize_mapping(value)
    args = [
        f"reversal_mT={_py_number(float(payload.get('reversal_mT', 0.0)))}",
        f"return_mT={_py_number(float(payload.get('return_mT', 0.0)))}",
    ]
    intermediate_fields = payload.get("intermediate_fields_mT")
    if intermediate_fields:
        if not isinstance(intermediate_fields, list):
            raise ValueError("hysteresis minor loop intermediate_fields_mT must be a list")
        args.append(
            "intermediate_fields_mT=["
            + ", ".join(_py_number(float(field)) for field in intermediate_fields)
            + "]"
        )
    if payload.get("continuation_policy") not in (None, "branch_only"):
        args.append(f"continuation_policy={_py_repr(str(payload['continuation_policy']))}")
    return (
        "fm.MinorLoop("
        + ", ".join(args)
        + ")"
    )


def _stage_override_for(
    raw_stage_overrides: object,
    *,
    index: int,
    stage: LoadedStage,
) -> dict[str, object]:
    if not isinstance(raw_stage_overrides, list):
        return {}
    if index >= len(raw_stage_overrides):
        return {}
    override = _normalize_mapping(raw_stage_overrides[index])
    if not override:
        return {}
    if isinstance(stage.action, dict):
        action_kind = str(stage.action.get("kind") or "").strip().lower()
        if action_kind in {
            "save_state",
            "load_state",
            "set_transport_current",
            "set_spin_torque_enabled",
            "export",
            "change_device",
            "add_field_drive",
            "antenna_field_solve",
            "antenna_source_spectrum",
            "add_solved_antenna_drive",
            "remove_field_drive",
            "table_autosave",
            "autosave",
            "fft_response",
        }:
            expected_kind = action_kind
        else:
            expected_kind = "run"
    else:
        if isinstance(stage.problem.study, Relaxation):
            expected_kind = "relax"
        elif isinstance(stage.problem.study, Eigenmodes):
            expected_kind = "eigenmodes"
        elif isinstance(stage.problem.study, FrequencyResponse):
            expected_kind = "frequency_response"
        else:
            expected_kind = "run"
    override_kind = override.get("kind")
    if isinstance(override_kind, str) and override_kind and override_kind != expected_kind:
        return {}
    return override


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
        resolved_adaptive = _advanced_policy_with_overrides(
            None if "tolerance_mode" in captured_policy else dynamics.adaptive_timestep,
            captured_policy,
        )
        mode = captured_policy.get("tolerance_mode", "advanced")
        if mode == "max_error":
            candidate = AdaptiveTimestep._from_max_error(
                max_err=resolved_adaptive.atol, dt_initial=resolved_adaptive.dt_initial,
                dt_min=resolved_adaptive.dt_min, dt_max=resolved_adaptive.dt_max,
            )
            if candidate != resolved_adaptive:
                raise ValueError("max_error adaptive snapshot contains unrenderable advanced controls")
            resolved_adaptive = candidate
        elif mode != "advanced":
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


def _render_drive_expr(drive: RfDrive) -> str:
    kwargs = [f"current_a={_py_number(drive.current_a)}"]
    if drive.waveform is not None:
        kwargs.append(f"waveform={_render_time_dependence_expr(drive.waveform)}")
    elif drive.frequency_hz is not None:
        kwargs.append(f"frequency_hz={_py_number(drive.frequency_hz)}")
        if abs(drive.phase_rad) > 1e-15:
            kwargs.append(f"phase_rad={_py_number(drive.phase_rad)}")
    return f"fm.RfDrive({', '.join(kwargs)})"


def _render_time_dependence_expr(waveform: object) -> str:
    if isinstance(waveform, Constant):
        return "fm.Constant()"
    if isinstance(waveform, Sinusoidal):
        kwargs = [f"frequency_hz={_py_number(waveform.frequency_hz)}"]
        if abs(waveform.phase_rad) > 1e-15:
            kwargs.append(f"phase_rad={_py_number(waveform.phase_rad)}")
        if abs(waveform.offset) > 1e-15:
            kwargs.append(f"offset={_py_number(waveform.offset)}")
        return f"fm.Sinusoidal({', '.join(kwargs)})"
    if isinstance(waveform, Pulse):
        return (
            f"fm.Pulse(t_on={_py_number(waveform.t_on)}, "
            f"t_off={_py_number(waveform.t_off)})"
        )
    if isinstance(waveform, SincPulse):
        kwargs = [f"cutoff_hz={_py_number(waveform.cutoff_hz)}"]
        if abs(waveform.t0) > 1e-15:
            kwargs.append(f"t0={_py_number(waveform.t0)}")
        if abs(waveform.amplitude - 1.0) > 1e-15:
            kwargs.append(f"amplitude={_py_number(waveform.amplitude)}")
        return f"fm.SincPulse({', '.join(kwargs)})"
    if isinstance(waveform, PiecewiseLinear):
        return f"fm.PiecewiseLinear({_py_literal([list(point) for point in waveform.points])})"
    return f"fm.{type(waveform).__name__}()"


def _render_antenna_expr(antenna: object) -> str:
    if isinstance(antenna, MicrostripAntenna):
        return (
            "fm.MicrostripAntenna("
            f"width={_py_number(antenna.width)}, "
            f"thickness={_py_number(antenna.thickness)}, "
            f"height_above_magnet={_py_number(antenna.height_above_magnet)}, "
            f"preview_length={_py_number(antenna.preview_length)}, "
            f"center_x={_py_number(antenna.center_x)}, "
            f"center_y={_py_number(antenna.center_y)})"
        )
    if isinstance(antenna, CPWAntenna):
        return (
            "fm.CPWAntenna("
            f"signal_width={_py_number(antenna.signal_width)}, "
            f"gap={_py_number(antenna.gap)}, "
            f"ground_width={_py_number(antenna.ground_width)}, "
            f"thickness={_py_number(antenna.thickness)}, "
            f"height_above_magnet={_py_number(antenna.height_above_magnet)}, "
            f"preview_length={_py_number(antenna.preview_length)}, "
            f"center_x={_py_number(antenna.center_x)}, "
            f"center_y={_py_number(antenna.center_y)})"
        )
    raise ValueError(
        f"canonical flat-script rewrite does not yet support antenna kind {type(antenna).__name__}"
    )


def _render_current_module_override(module: dict[str, object], *, surface: str) -> str:
    kind = str(module.get("kind") or "antenna_field_source")
    if kind == "current_transport":
        return _render_current_transport_payload(module, surface=surface)

    model = str(module.get("model") or "mqs_2p5d_az")
    if model == "prescribed_zeeman_mask":
        kwargs = [
            f"name={_py_repr(str(module.get('name') or 'antenna'))}",
            'model="prescribed_zeeman_mask"',
            f"object={_py_repr(str(module.get('object') or 'antenna_object'))}",
            f"B={_py_number(float(module.get('B', 0.0)))}",  # type: ignore[arg-type]
        ]
        direction = _optional_vec3(module.get("direction"))
        if direction is not None:
            kwargs.append(f"direction={_py_tuple3(direction)}")
        waveform = module.get("waveform")
        if isinstance(waveform, dict):
            kwargs.append(f"waveform={_render_waveform_override(waveform)}")
        return f"{_surface_call(surface, 'antenna_field_source')}({', '.join(kwargs)})"

    antenna_kind = str(module.get("antenna_kind") or "")
    antenna_params = _normalize_mapping(module.get("antenna_params"))
    drive = _normalize_mapping(module.get("drive"))
    kwargs = [
        f"name={_py_repr(str(module.get('name') or 'antenna'))}",
        f"antenna={_render_antenna_override(antenna_kind, antenna_params)}",
        f"drive={_render_drive_override(drive)}",
    ]
    solver = str(module.get("solver") or "mqs_2p5d_az")
    if solver != "mqs_2p5d_az":
        kwargs.append(f"solver={_py_repr(solver)}")
    air_box_factor = module.get("air_box_factor")
    if air_box_factor is not None and abs(float(air_box_factor)) > 1e-12:  # type: ignore[arg-type]
        kwargs.append(f"air_box_factor={_py_number(float(air_box_factor))}")  # type: ignore[arg-type]
    return f"{_surface_call(surface, 'antenna_field_source')}({', '.join(kwargs)})"


def _render_antenna_override(kind: str, params: dict[str, object]) -> str:
    if kind == "MicrostripAntenna":
        return (
            "fm.MicrostripAntenna("
            f"width={_py_number(float(params.get('width', 1.0)))}, "
            f"thickness={_py_number(float(params.get('thickness', 1.0)))}, "
            f"height_above_magnet={_py_number(float(params.get('height_above_magnet', 0.0)))}, "
            f"preview_length={_py_number(float(params.get('preview_length', 1.0)))}, "
            f"center_x={_py_number(float(params.get('center_x', 0.0)))}, "
            f"center_y={_py_number(float(params.get('center_y', 0.0)))})"  # type: ignore[arg-type]
        )
    if kind == "CPWAntenna":
        return (
            "fm.CPWAntenna("
            f"signal_width={_py_number(float(params.get('signal_width', 1.0)))}, "
            f"gap={_py_number(float(params.get('gap', 1.0)))}, "
            f"ground_width={_py_number(float(params.get('ground_width', 1.0)))}, "
            f"thickness={_py_number(float(params.get('thickness', 1.0)))}, "
            f"height_above_magnet={_py_number(float(params.get('height_above_magnet', 0.0)))}, "
            f"preview_length={_py_number(float(params.get('preview_length', 1.0)))}, "
            f"center_x={_py_number(float(params.get('center_x', 0.0)))}, "
            f"center_y={_py_number(float(params.get('center_y', 0.0)))})"  # type: ignore[arg-type]
        )
    raise ValueError(f"unsupported antenna override kind: {kind}")


def _render_drive_override(drive: dict[str, object]) -> str:
    kwargs = [f"current_a={_py_number(float(drive.get('current_a', 0.0)))}"]  # type: ignore[arg-type]
    frequency_hz = drive.get("frequency_hz")
    if frequency_hz is not None:
        kwargs.append(f"frequency_hz={_py_number(float(frequency_hz))}")  # type: ignore[arg-type]
    phase_rad = drive.get("phase_rad")
    if phase_rad is not None and abs(float(phase_rad)) > 1e-15:  # type: ignore[arg-type]
        kwargs.append(f"phase_rad={_py_number(float(phase_rad))}")  # type: ignore[arg-type]
    waveform = drive.get("waveform")
    if isinstance(waveform, dict):
        kwargs.append(f"waveform={_render_waveform_override(waveform)}")
    return f"fm.RfDrive({', '.join(kwargs)})"


def _render_waveform_override(waveform: dict[str, object]) -> str:
    kind = str(waveform.get("kind") or "")
    if kind == "constant":
        return "fm.Constant()"
    if kind == "sinusoidal":
        kwargs = [f"frequency_hz={_py_number(float(waveform.get('frequency_hz', 0.0)))}"]  # type: ignore[arg-type]
        if abs(float(waveform.get("phase_rad", 0.0))) > 1e-15:
            kwargs.append(f"phase_rad={_py_number(float(waveform.get('phase_rad', 0.0)))}")
        if abs(float(waveform.get("offset", 0.0))) > 1e-15:
            kwargs.append(f"offset={_py_number(float(waveform.get('offset', 0.0)))}")
        return f"fm.Sinusoidal({', '.join(kwargs)})"
    if kind == "pulse":
        return (
            f"fm.Pulse(t_on={_py_number(float(waveform.get('t_on', 0.0)))}, "
            f"t_off={_py_number(float(waveform.get('t_off', 0.0)))})"
        )
    if kind == "sinc_pulse":
        kwargs = [f"cutoff_hz={_py_number(float(waveform.get('cutoff_hz', 0.0)))}"]  # type: ignore[arg-type]
        if abs(float(waveform.get("t0", 0.0))) > 1e-15:
            kwargs.append(f"t0={_py_number(float(waveform.get('t0', 0.0)))}")
        if abs(float(waveform.get("amplitude", 1.0)) - 1.0) > 1e-15:
            kwargs.append(f"amplitude={_py_number(float(waveform.get('amplitude', 1.0)))}")
        return f"fm.SincPulse({', '.join(kwargs)})"
    if kind == "piecewise_linear":
        return f"fm.PiecewiseLinear({_py_literal(waveform.get('points') or [])})"
    raise ValueError(f"unsupported waveform override kind: {kind}")


def _render_excitation_analysis_override(
    analysis: dict[str, object],
    *,
    surface: str,
) -> str:
    axis = analysis.get("propagation_axis")
    propagation_axis = axis if isinstance(axis, list) and len(axis) == 3 else [1.0, 0.0, 0.0]
    kwargs = [
        f"source={_py_repr(str(analysis.get('source') or 'antenna'))}",
        f"method={_py_repr(str(analysis.get('method') or 'source_k_profile'))}",
        f"propagation_axis={_py_literal(propagation_axis)}",
        f"samples={int(analysis.get('samples', 256))}",
    ]
    if analysis.get("k_max_rad_per_m") is not None:
        kwargs.append(f"k_max_rad_per_m={_py_number(float(analysis['k_max_rad_per_m']))}")
    return f"{_surface_call(surface, 'spin_wave_excitation')}({', '.join(kwargs)})"


def _render_antenna_transform_kwarg(params: Mapping[str, object]) -> str | None:
    transform = _normalize_mapping(params.get("transform"))
    rotation = transform.get("rotation_matrix")
    translation = transform.get("translation_m")
    identity_rotation = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))
    if rotation is not None or translation is not None:
        rotation_tuple = (
            tuple(tuple(float(component) for component in row) for row in rotation)
            if isinstance(rotation, list)
            else identity_rotation
        )
        translation_tuple = (
            tuple(float(component) for component in translation)
            if isinstance(translation, list)
            else (0.0, 0.0, 0.0)
        )
        if rotation_tuple != identity_rotation or any(component != 0.0 for component in translation_tuple):
            return (
                "transform=fm.RigidTransform("
                f"rotation_matrix={_python_literal(rotation_tuple)}, "
                f"translation_m={_python_literal(translation_tuple)})"
            )
    return None


def _render_antenna_layout_expr(
    kind: str,
    params: Mapping[str, object],
    *,
    name: str,
) -> str:
    normalized_kind = kind.lower()

    def number(key: str, *aliases: str) -> str:
        value = params.get(key)
        for alias in aliases:
            if value is None:
                value = params.get(alias)
        numeric = _finite_number(value)
        if numeric is None:
            raise ValueError(f"{kind} geometry requires finite {key}")
        return _py_float_roundtrip(numeric)

    conductor_ids = {
        entry.get("kind"): entry.get("id")
        for entry in params.get("conductors", [])
        if isinstance(entry, Mapping)
    }
    transform_kw = _render_antenna_transform_kwarg(params)

    if normalized_kind in {"meander", "meanderantennalayout", "meander_antenna_layout"}:
        kwargs = [
            f"name={_py_repr(name)}",
            f"length_m={number('length_m', 'length')}",
            f"signal_width_m={number('signal_width_m', 'width')}",
            f"thickness_m={number('thickness_m', 'thickness')}",
            f"conductivity_s_per_m={number('conductivity_s_per_m', 'conductivity')}",
            f"finger_count={int(str(params.get('finger_count', 4)))}",
            f"pitch_m={number('pitch_m', 'pitch')}",
        ]
        if params.get("bend_radius_m") not in {None, 0.0}:
            kwargs.append(f"bend_radius_m={number('bend_radius_m', 'bend_radius')}")
        if transform_kw is not None:
            kwargs.append(transform_kw)
        sig_id = params.get("signal_part_id", conductor_ids.get("signal"))
        if isinstance(sig_id, str) and sig_id and sig_id != "signal":
            kwargs.append(f"signal_part_id={_py_repr(sig_id)}")
        return f"fm.MeanderAntennaLayout({', '.join(kwargs)})"

    if normalized_kind in {"inductive_loop", "inductivelooplayout", "inductive_loop_layout"}:
        kwargs = [
            f"name={_py_repr(name)}",
            f"loop_shape={_py_repr(str(params.get('loop_shape', 'circular')))}",
            f"inner_radius_m={number('inner_radius_m', 'inner_radius')}",
            f"signal_width_m={number('signal_width_m', 'width')}",
            f"thickness_m={number('thickness_m', 'thickness')}",
            f"conductivity_s_per_m={number('conductivity_s_per_m', 'conductivity')}",
        ]
        if params.get("turns") not in {None, 1}:
            kwargs.append(f"turns={int(str(params['turns']))}")
        if params.get("bend_radius_m") not in {None, 0.0}:
            kwargs.append(f"bend_radius_m={number('bend_radius_m')}")
        if params.get("feed_gap_m") is not None:
            kwargs.append(f"feed_gap_m={number('feed_gap_m')}")
        if params.get("pitch_m") is not None:
            kwargs.append(f"pitch_m={number('pitch_m')}")
        if transform_kw is not None:
            kwargs.append(transform_kw)
        sig_id = params.get("signal_part_id", conductor_ids.get("signal"))
        if isinstance(sig_id, str) and sig_id and sig_id != "signal":
            kwargs.append(f"signal_part_id={_py_repr(sig_id)}")
        return f"fm.InductiveLoopLayout({', '.join(kwargs)})"

    if normalized_kind in {"piecewise_3d_path", "piecewisepath3dlayout", "piecewise_path_3d_layout"}:
        raw_waypoints = params.get("waypoints")
        if not isinstance(raw_waypoints, list) or len(raw_waypoints) < 2:
            raise ValueError(f"{kind} geometry requires at least two waypoints")
        wp_exprs: list[str] = []
        for raw_wp in raw_waypoints:
            wp = _normalize_mapping(raw_wp)
            wp_parts = [
                f"x_m={_py_float_roundtrip(float(wp.get('x_m', wp.get('x', 0.0))))}",
                f"y_m={_py_float_roundtrip(float(wp.get('y_m', wp.get('y', 0.0))))}",
                f"z_m={_py_float_roundtrip(float(wp.get('z_m', wp.get('z', 0.0))))}",
            ]
            if wp.get("width_m") is not None:
                wp_parts.append(f"width_m={_py_float_roundtrip(float(wp['width_m']))}")
            if wp.get("bend_radius_m") not in {None, 0.0}:
                wp_parts.append(f"bend_radius_m={_py_float_roundtrip(float(wp['bend_radius_m']))}")
            wp_exprs.append(f"fm.Path3DWaypoint({', '.join(wp_parts)})")
        kwargs = [
            f"name={_py_repr(name)}",
            "waypoints=(" + ", ".join(wp_exprs) + ",)",
            f"signal_width_m={number('signal_width_m', 'width')}",
            f"thickness_m={number('thickness_m', 'thickness')}",
            f"conductivity_s_per_m={number('conductivity_s_per_m', 'conductivity')}",
        ]
        if transform_kw is not None:
            kwargs.append(transform_kw)
        sig_id = params.get("signal_part_id", conductor_ids.get("signal"))
        if isinstance(sig_id, str) and sig_id and sig_id != "signal":
            kwargs.append(f"signal_part_id={_py_repr(sig_id)}")
        return f"fm.PiecewisePath3DLayout({', '.join(kwargs)})"

    if normalized_kind in {"cpw", "cpwantennalayout", "cpw_antenna_layout"}:
        constructor = "fm.CPWAntennaLayout"
        station_type = "fm.CPWWidthStation"
    elif normalized_kind in {
        "microstrip",
        "microstripantennalayout",
        "microstrip_antenna_layout",
    }:
        constructor = "fm.MicrostripAntennaLayout"
        station_type = "fm.MicrostripWidthStation"
    else:
        raise ValueError(f"unsupported antenna layout kind '{kind}'")

    def number_from(mapping: Mapping[str, object], key: str, *aliases: str) -> str:
        value = mapping.get(key)
        for alias in aliases:
            if value is None:
                value = mapping.get(alias)
        numeric = _finite_number(value)
        if numeric is None:
            raise ValueError(f"{kind} station requires finite {key}")
        return _py_float_roundtrip(numeric)

    raw_stations = params.get("stations")
    if not isinstance(raw_stations, list) or len(raw_stations) < 2:
        raise ValueError(f"{kind} geometry requires at least two stations")
    stations: list[str] = []
    for raw_station in raw_stations:
        station = _normalize_mapping(raw_station)
        if station_type == "fm.CPWWidthStation":
            stations.append(
                f"{station_type}(s={number_from(station, 's')}, "
                f"signal_width_m={number_from(station, 'signal_width_m', 'signal_width')}, "
                f"left_gap_m={number_from(station, 'left_gap_m', 'left_gap')}, "
                f"right_gap_m={number_from(station, 'right_gap_m', 'right_gap')}, "
                f"left_ground_width_m={number_from(station, 'left_ground_width_m', 'left_ground_width')}, "
                f"right_ground_width_m={number_from(station, 'right_ground_width_m', 'right_ground_width')})"
            )
        else:
            stations.append(
                f"{station_type}(s={number_from(station, 's')}, "
                f"signal_width_m={number_from(station, 'signal_width_m', 'signal_width')})"
            )

    kwargs = [
        f"name={_py_repr(name)}",
        f"length_m={number('length_m', 'length')}",
        f"thickness_m={number('thickness_m', 'thickness')}",
        f"conductivity_s_per_m={number('conductivity_s_per_m', 'conductivity')}",
        "stations=(" + ", ".join(stations) + ",)",
    ]
    if transform_kw is not None:
        kwargs.append(transform_kw)
    loop = params.get("loop")
    if isinstance(loop, Mapping) and loop.get("enabled") is True:
        kwargs.append("closed_loop=True")
        for key, value in loop.items():
            if key != "enabled":
                kwargs.append(f"{key}={_py_repr(value)}")
    if constructor == "fm.MicrostripAntennaLayout":
        kwargs.extend([
            f"return_width_m={number('return_width_m', 'return_width')}",
            f"return_offset_m={number('return_offset_m', 'return_gap_m')}",
        ])
        for key, default in (("signal_part_id", "signal"), ("return_part_id", "return")):
            value = params.get(key, conductor_ids.get(default))
            if isinstance(value, str) and value and value != default:
                kwargs.append(f"{key}={_py_repr(value)}")
    else:
        for key, default in (
            ("signal_part_id", "signal"),
            ("left_ground_part_id", "ground_left"),
            ("right_ground_part_id", "ground_right"),
        ):
            value = params.get(key, conductor_ids.get(default))
            if isinstance(value, str) and value and value != default:
                kwargs.append(f"{key}={_py_repr(value)}")
    return f"{constructor}({', '.join(kwargs)})"


def _extract_override_child_geometry(
    raw_child: object,
    *,
    parent_kind: str,
    operand_name: str,
    object_name: str,
) -> tuple[str, dict[str, object]]:
    child = _normalize_mapping(raw_child)
    child_kind = str(child.get("geometry_kind") or child.get("kind") or "").strip()
    if not child_kind:
        raise ValueError(
            f"{parent_kind} geometry for object {object_name!r} requires a valid "
            f"{operand_name!r} operand with geometry_kind"
        )
    if "geometry_params" in child:
        child_params = _normalize_mapping(child.get("geometry_params"))
    else:
        child_params = {
            key: value
            for key, value in child.items()
            if key not in {"geometry_kind", "kind"}
        }
    return child_kind, child_params


def _render_geometry_expr_from_override(
    kind: str,
    params: dict[str, object],
    *,
    name: str,
    source_root: Path,
) -> str:
    raw_kind = str(kind or "").strip()
    normalized_kind = raw_kind.lower()
    raw_name = params.get("name")
    explicit_name = raw_name if isinstance(raw_name, str) and raw_name else None
    name = explicit_name or name
    name_kw = f", name={_py_repr(explicit_name)}" if explicit_name is not None else ""

    if normalized_kind == "box":
        size = params.get("size") if params.get("size") is not None else params.get("dimensions")
        size_vec = _scene_float_sequence(size, count=3)
        if size_vec is not None:
            args = [_py_float_roundtrip(component) for component in size_vec]
        else:
            scalar_size = _finite_number(size)
            if scalar_size is None:
                raise ValueError(
                    f"Box geometry for object {name!r} requires three finite size values"
                )
            args = [_py_float_roundtrip(scalar_size)] * 3
        expr = f"fm.Box({', '.join(args)}, name={_py_repr(name)})"
    elif normalized_kind == "cylinder":
        radius = _finite_number(params.get("radius"))
        height = _finite_number(params.get("height"))
        if radius is None or height is None:
            raise ValueError(
                f"Cylinder geometry for object {name!r} requires finite radius and height"
            )
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError(
                    f"Cylinder geometry for object {name!r} requires a finite 3-vector axis"
                )
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
                )
        expr = (
            f"fm.Cylinder(radius={_py_float_roundtrip(radius)}, "
            f"height={_py_float_roundtrip(height)}, "
            f"name={_py_repr(name)}{axis_kw})"
        )
    elif normalized_kind == "sphere":
        radius = _finite_number(params.get("radius"))
        if radius is not None:
            expr = f"fm.Sphere({_py_float_roundtrip(radius)}, name={_py_repr(name)})"
        else:
            radii = _scene_float_sequence(params.get("radii"), count=3)
            if radii is None:
                radii = _scene_float_sequence(
                    (params.get("rx"), params.get("ry"), params.get("rz")), count=3
                )
            if radii is None:
                raise ValueError(
                    f"Sphere geometry for object {name!r} requires a finite radius"
                )
            if radii[0] == radii[1] == radii[2]:
                expr = f"fm.Sphere({_py_float_roundtrip(radii[0])}, name={_py_repr(name)})"
            else:
                expr = (
                    f"fm.Ellipsoid({_py_float_roundtrip(radii[0])}, "
                    f"{_py_float_roundtrip(radii[1])}, "
                    f"{_py_float_roundtrip(radii[2])}, "
                    f"name={_py_repr(name)})"
                )
    elif normalized_kind == "ellipsoid":
        radii = _scene_float_sequence(params.get("radii"), count=3)
        if radii is None:
            radii = _scene_float_sequence(
                (params.get("rx"), params.get("ry"), params.get("rz")), count=3
            )
        if radii is None:
            raise ValueError(
                f"Ellipsoid geometry for object {name!r} requires three finite radii"
            )
        expr = (
            f"fm.Ellipsoid({_py_float_roundtrip(radii[0])}, "
            f"{_py_float_roundtrip(radii[1])}, "
            f"{_py_float_roundtrip(radii[2])}, "
            f"name={_py_repr(name)})"
        )
    elif normalized_kind == "ellipse":
        radii = _scene_float_sequence(params.get("radii"), count=2)
        if radii is None:
            radii = _scene_float_sequence((params.get("rx"), params.get("ry")), count=2)
        height = _finite_number(params.get("height"))
        if radii is None or height is None:
            raise ValueError(
                f"Ellipse geometry for object {name!r} requires finite radii and height"
            )
        expr = (
            f"fm.Ellipse({_py_float_roundtrip(radii[0])}, "
            f"{_py_float_roundtrip(radii[1])}, "
            f"{_py_float_roundtrip(height)}, "
            f"name={_py_repr(name)})"
        )
    elif normalized_kind == "cone":
        radius_bottom = _finite_number(params.get("radius_bottom"))
        radius_top = _finite_number(params.get("radius_top", 0.0))
        height = _finite_number(
            params.get("height") if params.get("height") is not None else params.get("length")
        )
        if radius_bottom is None or radius_top is None or height is None:
            raise ValueError(
                f"Cone geometry for object {name!r} requires finite radius_bottom, radius_top, and height"
            )
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError(
                    f"Cone geometry for object {name!r} requires a finite 3-vector axis"
                )
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
                )
        expr = (
            f"fm.Cone(radius_bottom={_py_float_roundtrip(radius_bottom)}, "
            f"radius_top={_py_float_roundtrip(radius_top)}, "
            f"height={_py_float_roundtrip(height)}, "
            f"name={_py_repr(name)}{axis_kw})"
        )
    elif normalized_kind == "torus":
        major_radius = _finite_number(params.get("major_radius"))
        minor_radius = _finite_number(params.get("minor_radius"))
        if major_radius is None or minor_radius is None:
            raise ValueError(
                f"Torus geometry for object {name!r} requires finite major_radius and minor_radius"
            )
        axis_raw = params.get("axis")
        axis_kw = ""
        if axis_raw is not None:
            axis = _scene_float_sequence(axis_raw, count=3)
            if axis is None:
                raise ValueError(
                    f"Torus geometry for object {name!r} requires a finite 3-vector axis"
                )
            if axis != (0.0, 0.0, 1.0):
                axis_kw = (
                    f", axis=({_py_float_roundtrip(axis[0])}, "
                    f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
                )
        expr = (
            f"fm.Torus(major_radius={_py_float_roundtrip(major_radius)}, "
            f"minor_radius={_py_float_roundtrip(minor_radius)}, "
            f"name={_py_repr(name)}{axis_kw})"
        )
    elif normalized_kind in {"polygonprism", "polygon_prism"}:
        verts_lit = _render_polygon_vertices_literal(
            params.get("vertices_xy"),
            context=f"PolygonPrism geometry for object {name!r}",
        )
        thickness = _finite_number(params.get("thickness"))
        if thickness is None:
            raise ValueError(
                f"PolygonPrism geometry for object {name!r} requires finite thickness"
            )
        expr = (
            f"fm.PolygonPrism(vertices_xy={verts_lit}, "
            f"thickness={_py_float_roundtrip(thickness)}, "
            f"name={_py_repr(name)})"
        )
    elif normalized_kind in {"archwaveguide", "arch_waveguide"}:
        length = _finite_number(params.get("length"))
        width = _finite_number(params.get("width"))
        height = _finite_number(params.get("height"))
        arch_height = _finite_number(params.get("arch_height"))
        z0 = _finite_number(params.get("z0", 0.0))
        if (
            length is None
            or width is None
            or height is None
            or arch_height is None
            or z0 is None
        ):
            raise ValueError(
                f"ArchWaveguide geometry for object {name!r} requires finite dimensions"
            )
        expr = (
            f"fm.ArchWaveguide(length={_py_float_roundtrip(length)}, "
            f"width={_py_float_roundtrip(width)}, "
            f"height={_py_float_roundtrip(height)}, "
            f"arch_height={_py_float_roundtrip(arch_height)}, "
            f"z0={_py_float_roundtrip(z0)}, "
            f"name={_py_repr(name)})"
        )
    elif normalized_kind in {"sinwaveguide", "sin_waveguide"}:
        length = _finite_number(params.get("length"))
        width = _finite_number(params.get("width"))
        height = _finite_number(params.get("height"))
        period = _finite_number(params.get("period"))
        amplitude = _finite_number(params.get("amplitude"))
        phase = _finite_number(params.get("phase", 0.0))
        z0 = _finite_number(params.get("z0", 0.0))
        if (
            length is None
            or width is None
            or height is None
            or period is None
            or amplitude is None
            or phase is None
            or z0 is None
        ):
            raise ValueError(
                f"SinWaveguide geometry for object {name!r} requires finite dimensions"
            )
        expr = (
            f"fm.SinWaveguide(length={_py_float_roundtrip(length)}, "
            f"width={_py_float_roundtrip(width)}, "
            f"height={_py_float_roundtrip(height)}, "
            f"period={_py_float_roundtrip(period)}, "
            f"amplitude={_py_float_roundtrip(amplitude)}, "
            f"phase={_py_float_roundtrip(phase)}, "
            f"z0={_py_float_roundtrip(z0)}, "
            f"name={_py_repr(name)})"
        )
    elif normalized_kind in {"importedgeometry", "imported_geometry"}:
        source = str(params.get("source", ""))
        kwargs = [
            f"source={_py_repr(_relativize_path(source, source_root))}",
            f"name={_py_repr(name)}",
        ]
        scale = params.get("scale")
        scale_vec = _scene_float_sequence(scale, count=3)
        if scale_vec is not None:
            kwargs.append(
                f"scale=({_py_float_roundtrip(scale_vec[0])}, "
                f"{_py_float_roundtrip(scale_vec[1])}, {_py_float_roundtrip(scale_vec[2])})"
            )
        else:
            scalar_scale = _finite_number(scale)
            if scalar_scale is not None and scalar_scale != 1.0:
                kwargs.append(f"scale={_py_float_roundtrip(scalar_scale)}")
        units = params.get("units")
        if isinstance(units, str):
            kwargs.append(f"units={_py_repr(units)}")
        volume = params.get("volume")
        if isinstance(volume, str) and volume and volume != "full":
            kwargs.append(f"volume={_py_repr(volume)}")
        expr = f"fm.ImportedGeometry({', '.join(kwargs)})"
    elif normalized_kind in {
        "cpwantennalayout",
        "cpw",
        "cpw_antenna_layout",
        "microstripantennalayout",
        "microstrip",
        "microstrip_antenna_layout",
        "meanderantennalayout",
        "meander",
        "meander_antenna_layout",
        "inductivelooplayout",
        "inductive_loop",
        "inductive_loop_layout",
        "piecewisepath3dlayout",
        "piecewise_3d_path",
        "piecewise_path_3d_layout",
    }:
        expr = _render_antenna_layout_expr(raw_kind, params, name=name)
    elif normalized_kind == "translate":
        raw_base = params.get("child") if params.get("child") is not None else params.get("base")
        base_kind, base_params = _extract_override_child_geometry(
            raw_base,
            parent_kind="Translate",
            operand_name="child" if params.get("child") is not None else "base",
            object_name=name,
        )
        base_expr = _render_geometry_expr_from_override(
            base_kind,
            base_params,
            name=name,
            source_root=source_root,
        )
        offsets = _translate_geometry_offsets(params)
        if offsets is None:
            raise ValueError(f"Translate geometry for object {name!r} requires three finite coordinates")
        node_offset, owner_offset = offsets
        expression = _render_translate_suffix(base_expr, node_offset, name=explicit_name)
        if owner_offset is not None and any(value != 0.0 for value in owner_offset):
            expression = _render_translate_suffix(expression, owner_offset)
        return expression
    elif normalized_kind == "transform":
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        child_kind, child_params = _extract_override_child_geometry(
            raw_child,
            parent_kind="Transform",
            operand_name="child",
            object_name=name,
        )
        child_expr = _render_geometry_expr_from_override(
            child_kind,
            child_params,
            name=name,
            source_root=source_root,
        )
        transform_payload = (
            params["transform"]
            if isinstance(params.get("transform"), Mapping)
            else params
        )
        return _render_transform_dict_suffix(child_expr, transform_payload, name=explicit_name)
    elif normalized_kind in {"sliceplane", "slice_plane"}:
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        child_kind, child_params = _extract_override_child_geometry(
            raw_child,
            parent_kind="SlicePlane",
            operand_name="child",
            object_name=name,
        )
        child_expr = _render_geometry_expr_from_override(
            child_kind,
            child_params,
            name=name,
            source_root=source_root,
        )
        raw_origin = (
            params.get("plane_origin_m")
            if params.get("plane_origin_m") is not None
            else params.get("plane_origin")
        )
        origin = (
            _scene_float_sequence(raw_origin, count=3)
            if raw_origin is not None
            else (0.0, 0.0, 0.0)
        )
        normal = _scene_float_sequence(params.get("plane_normal"), count=3)
        keep_side = str(params.get("keep_side") or "positive").strip().lower()
        if origin is None or normal is None:
            raise ValueError(
                f"SlicePlane geometry for object {name!r} requires finite plane_origin and plane_normal"
            )
        expr = (
            f"{child_expr}.slice_plane("
            f"origin=({_py_float_roundtrip(origin[0])}, {_py_float_roundtrip(origin[1])}, {_py_float_roundtrip(origin[2])}), "
            f"normal=({_py_float_roundtrip(normal[0])}, {_py_float_roundtrip(normal[1])}, {_py_float_roundtrip(normal[2])}), "
            f"keep={_py_repr(keep_side)}{name_kw})"
        )
    elif normalized_kind in {"array3d", "array_3d"}:
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        child_kind, child_params = _extract_override_child_geometry(
            raw_child,
            parent_kind="Array3D",
            operand_name="child",
            object_name=name,
        )
        child_expr = _render_geometry_expr_from_override(
            child_kind,
            child_params,
            name=f"{name}_cell",
            source_root=source_root,
        )
        child_transform = params.get("child_transform")
        if isinstance(child_transform, Mapping):
            child_expr = _render_transform_dict_suffix(child_expr, child_transform)
        expr = _render_array3d_suffix(
            child_expr,
            params.get("axes"),
            merge_overlapping=bool(params.get("merge_overlapping", False)),
            name=explicit_name,
        )
    elif _normalize_csg_op(raw_kind, params) is not None:
        csg_op = _normalize_csg_op(raw_kind, params)
        assert csg_op is not None
        raw_operands = params.get("operands")
        if isinstance(raw_operands, list):
            active_exprs: list[str] = []
            for idx, raw_operand in enumerate(raw_operands):
                if not isinstance(raw_operand, Mapping):
                    raise ValueError(
                        f"{raw_kind} geometry for object {name!r} operand[{idx}] must be a mapping"
                    )
                if raw_operand.get("enabled", True) is False:
                    continue
                op_source = (
                    raw_operand.get("geometry")
                    if isinstance(raw_operand.get("geometry"), Mapping)
                    else raw_operand
                )
                op_label = str(
                    raw_operand.get("operand_id")
                    or raw_operand.get("label")
                    or f"{name}_op{idx}"
                )
                op_kind, op_params = _extract_override_child_geometry(
                    op_source,
                    parent_kind=raw_kind,
                    operand_name=f"operands[{idx}]",
                    object_name=name,
                )
                op_expr = _render_geometry_expr_from_override(
                    op_kind,
                    op_params,
                    name=op_label,
                    source_root=source_root,
                )
                op_transform = raw_operand.get("transform")
                if isinstance(op_transform, Mapping):
                    op_expr = _render_transform_dict_suffix(op_expr, op_transform)
                active_exprs.append(op_expr)
            if not active_exprs:
                raise ValueError(
                    f"{raw_kind} geometry for object {name!r} requires at least one enabled operand"
                )
            expr = _fold_fluent_csg(csg_op, active_exprs, name=explicit_name)
        else:
            if csg_op == "difference":
                left_operand, right_operand = "base", "tool"
            elif csg_op == "xor":
                left_operand, right_operand = (
                    ("left", "right")
                    if "left" in params or "right" in params
                    else ("a", "b")
                )
            else:
                left_operand, right_operand = "a", "b"
            left_kind, left_params = _extract_override_child_geometry(
                params.get(left_operand),
                parent_kind=raw_kind,
                operand_name=left_operand,
                object_name=name,
            )
            right_kind, right_params = _extract_override_child_geometry(
                params.get(right_operand),
                parent_kind=raw_kind,
                operand_name=right_operand,
                object_name=name,
            )
            left_expr = _render_geometry_expr_from_override(
                left_kind,
                left_params,
                name=f"{name}_{'lhs' if csg_op != 'difference' else 'base'}",
                source_root=source_root,
            )
            right_expr = _render_geometry_expr_from_override(
                right_kind,
                right_params,
                name=f"{name}_{'rhs' if csg_op != 'difference' else 'tool'}",
                source_root=source_root,
            )
            expr = _fold_fluent_csg(csg_op, [left_expr, right_expr], name=explicit_name)
    else:
        raise ValueError(
            f"unsupported geometry kind {raw_kind!r} for object {name!r}"
        )

    raw_translation = params.get("translation")
    if raw_translation is None:
        raw_translation = params.get("translate")
    if raw_translation is None:
        raw_translation = params.get("offset")
    if raw_translation is None:
        raw_translation = params.get("by")
    translation = _scene_float_sequence(raw_translation, count=3)
    if translation is not None and any(value != 0.0 for value in translation):
        expr = (
            f"{expr}.translate(({_py_float_roundtrip(translation[0])}, "
            f"{_py_float_roundtrip(translation[1])}, "
            f"{_py_float_roundtrip(translation[2])}))"
        )
    return expr


def _render_geometry_expr(geometry: object, *, magnet_name: str, source_root: Path) -> str:
    if isinstance(geometry, ANTENNA_LAYOUT_TYPES):
        return _render_antenna_layout_expr(
            type(geometry).__name__,
            {key: value for key, value in geometry.to_ir().items() if key not in {"name", "kind"}},
            name=geometry.geometry_name,
        )
    if isinstance(geometry, ImportedGeometry):
        kwargs = [f"source={_py_repr(_relativize_path(geometry.source, source_root))}"]
        if geometry.scale != 1.0:
            kwargs.append(f"scale={_py_literal(geometry.scale)}")
        if geometry.volume != "full":
            kwargs.append(f"volume={_py_repr(geometry.volume)}")
        default_name = Path(geometry.source).stem
        if geometry.name is not None and geometry.name not in {default_name, f"{magnet_name}_geom"}:
            kwargs.append(f"name={_py_repr(geometry.name)}")
        return f"fm.ImportedGeometry({', '.join(kwargs)})"
    if isinstance(geometry, Box):
        args = ", ".join(_py_number(value) for value in geometry.size)
        if geometry.name in {"box", f"{magnet_name}_geom"}:
            return f"fm.Box({args})"
        return f"fm.Box({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Cylinder):
        args = f"radius={_py_number(geometry.radius)}, height={_py_number(geometry.height)}"
        if geometry.axis != (0.0, 0.0, 1.0):
            args = f"{args}, axis={_py_tuple3(geometry.axis)}"
        if geometry.name in {"cylinder", f"{magnet_name}_geom"}:
            return f"fm.Cylinder({args})"
        return f"fm.Cylinder({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, ArchWaveguide):
        args = (
            f"length={_py_number(geometry.length)}, width={_py_number(geometry.width)}, "
            f"height={_py_number(geometry.height)}, arch_height={_py_number(geometry.arch_height)}, "
            f"z0={_py_number(geometry.z0)}"
        )
        if geometry.name in {"arch_waveguide", f"{magnet_name}_geom"}:
            return f"fm.ArchWaveguide({args})"
        return f"fm.ArchWaveguide({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, SinWaveguide):
        args = (
            f"length={_py_number(geometry.length)}, width={_py_number(geometry.width)}, "
            f"height={_py_number(geometry.height)}, period={_py_number(geometry.period)}, "
            f"amplitude={_py_number(geometry.amplitude)}, phase={_py_number(geometry.phase)}, "
            f"z0={_py_number(geometry.z0)}"
        )
        if geometry.name in {"sin_waveguide", f"{magnet_name}_geom"}:
            return f"fm.SinWaveguide({args})"
        return f"fm.SinWaveguide({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Ellipsoid):
        args = f"{_py_number(geometry.rx)}, {_py_number(geometry.ry)}, {_py_number(geometry.rz)}"
        if geometry.name in {"ellipsoid", f"{magnet_name}_geom"}:
            return f"fm.Ellipsoid({args})"
        return f"fm.Ellipsoid({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Ellipse):
        args = f"{_py_number(geometry.rx)}, {_py_number(geometry.ry)}, {_py_number(geometry.height)}"
        if geometry.name in {"ellipse", f"{magnet_name}_geom"}:
            return f"fm.Ellipse({args})"
        return f"fm.Ellipse({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Cone):
        args = (
            f"radius_bottom={_py_float_roundtrip(geometry.radius_bottom)}, "
            f"radius_top={_py_float_roundtrip(geometry.radius_top)}, "
            f"height={_py_float_roundtrip(geometry.height)}"
        )
        if geometry.axis != (0.0, 0.0, 1.0):
            args = (
                f"{args}, axis=({_py_float_roundtrip(geometry.axis[0])}, "
                f"{_py_float_roundtrip(geometry.axis[1])}, {_py_float_roundtrip(geometry.axis[2])})"
            )
        if geometry.name in {"cone", f"{magnet_name}_geom"}:
            return f"fm.Cone({args})"
        return f"fm.Cone({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Torus):
        args = (
            f"major_radius={_py_float_roundtrip(geometry.major_radius)}, "
            f"minor_radius={_py_float_roundtrip(geometry.minor_radius)}"
        )
        if geometry.axis != (0.0, 0.0, 1.0):
            args = (
                f"{args}, axis=({_py_float_roundtrip(geometry.axis[0])}, "
                f"{_py_float_roundtrip(geometry.axis[1])}, {_py_float_roundtrip(geometry.axis[2])})"
            )
        if geometry.name in {"torus", f"{magnet_name}_geom"}:
            return f"fm.Torus({args})"
        return f"fm.Torus({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, PolygonPrism):
        verts = "[" + ", ".join(
            f"({_py_float_roundtrip(x)}, {_py_float_roundtrip(y)})"
            for x, y in geometry.vertices_xy
        ) + "]"
        args = f"vertices_xy={verts}, thickness={_py_float_roundtrip(geometry.thickness)}"
        if geometry.name in {"polygon_prism", f"{magnet_name}_geom"}:
            return f"fm.PolygonPrism({args})"
        return f"fm.PolygonPrism({args}, name={_py_repr(geometry.name)})"
    if isinstance(geometry, Difference):
        base = _render_geometry_expr(geometry.base, magnet_name=magnet_name, source_root=source_root)
        tool = _render_geometry_expr(geometry.tool, magnet_name=magnet_name, source_root=source_root)
        name_kw = f", name={_py_repr(geometry.name)}" if geometry.name != "difference" else ""
        return f"{base}.subtract({tool}{name_kw})"
    if isinstance(geometry, Union):
        a = _render_geometry_expr(geometry.a, magnet_name=magnet_name, source_root=source_root)
        b = _render_geometry_expr(geometry.b, magnet_name=magnet_name, source_root=source_root)
        name_kw = f", name={_py_repr(geometry.name)}" if geometry.name != "union" else ""
        return f"{a}.union({b}{name_kw})"
    if isinstance(geometry, Intersection):
        a = _render_geometry_expr(geometry.a, magnet_name=magnet_name, source_root=source_root)
        b = _render_geometry_expr(geometry.b, magnet_name=magnet_name, source_root=source_root)
        name_kw = f", name={_py_repr(geometry.name)}" if geometry.name != "intersection" else ""
        return f"{a}.intersect({b}{name_kw})"
    if isinstance(geometry, Xor):
        left = _render_geometry_expr(geometry.left, magnet_name=magnet_name, source_root=source_root)
        right = _render_geometry_expr(geometry.right, magnet_name=magnet_name, source_root=source_root)
        name_kw = f", name={_py_repr(geometry.name)}" if geometry.name != "xor" else ""
        return f"{left}.xor({right}{name_kw})"
    if isinstance(geometry, Translate):
        base = _render_geometry_expr(geometry.geometry, magnet_name=magnet_name, source_root=source_root)
        return _render_translate_suffix(base, geometry.offset, name=geometry.name)
    if isinstance(geometry, Transform):
        child = _render_geometry_expr(geometry.child, magnet_name=magnet_name, source_root=source_root)
        return _render_transform_dict_suffix(
            child,
            {
                "translation": list(geometry.translation),
                "rotation_quat": list(geometry.rotation_quat),
                "scale": list(geometry.scale),
                "pivot": list(geometry.pivot),
            },
            name=geometry.name,
        )
    if isinstance(geometry, SlicePlane):
        child = _render_geometry_expr(geometry.child, magnet_name=magnet_name, source_root=source_root)
        o = geometry.plane_origin
        n = geometry.plane_normal
        name_kw = f", name={_py_repr(geometry.name)}" if geometry.name is not None else ""
        return (
            f"{child}.slice_plane("
            f"origin=({_py_float_roundtrip(o[0])}, {_py_float_roundtrip(o[1])}, {_py_float_roundtrip(o[2])}), "
            f"normal=({_py_float_roundtrip(n[0])}, {_py_float_roundtrip(n[1])}, {_py_float_roundtrip(n[2])}), "
            f"keep={_py_repr(geometry.keep_side)}{name_kw})"
        )
    if isinstance(geometry, Array3D):
        child = _render_geometry_expr(geometry.child, magnet_name=magnet_name, source_root=source_root)
        return _render_array3d_suffix(
            child,
            geometry.axes,
            merge_overlapping=geometry.merge_overlapping,
            name=geometry.name,
        )
    raise ValueError(f"unsupported geometry kind for canonical rewrite: {type(geometry).__name__}")


def _render_initial_magnetization(
    initializer: object,
    *,
    magnet_var: str,
    source_root: Path,
) -> str | list[str]:
    if isinstance(initializer, SampledMagnetization):
        if initializer.source_path:
            kwargs = []
            if initializer.source_format and initializer.source_format != "json":
                kwargs.append(f"format={_py_repr(initializer.source_format)}")
            if initializer.dataset and initializer.dataset != "values":
                kwargs.append(f"dataset={_py_repr(initializer.dataset)}")
            if initializer.sample_index not in {None, -1}:
                kwargs.append(f"sample={initializer.sample_index}")
            rendered_path = _py_repr(_relativize_path(initializer.source_path, source_root))
            suffix = f", {', '.join(kwargs)}" if kwargs else ""
            return [f"{magnet_var}.m.loadfile({rendered_path}{suffix})"]
        raise ValueError(
            "canonical flat-script rewrite requires sampled-field initial magnetization to come from loadfile(...)"
        )
    return f"{magnet_var}.m = {_render_initial_magnetization_expr(initializer, source_root=source_root)}"


def _render_initial_magnetization_expr(
    initializer: object,
    *,
    source_root: Path,
) -> str:
    if isinstance(initializer, UniformMagnetization):
        return f"fm.texture.uniform({_py_number(initializer.value[0])}, {_py_number(initializer.value[1])}, {_py_number(initializer.value[2])})"
    if isinstance(initializer, RandomMagnetization):
        return f"fm.texture.random(seed={initializer.seed})"
    if isinstance(initializer, PresetTexture):
        preset_expr = _render_preset_texture_expr(
            initializer.preset_kind,
            initializer.params,
            mapping=initializer.mapping.to_ir(),
            transform=initializer.transform.to_ir(),
            preset_version=initializer.preset_version,
            ui_label=initializer.ui_label,
            preview_proxy=initializer.preview_proxy,
        )
        return preset_expr
    raise ValueError(
        f"unsupported initial magnetization kind for canonical rewrite: {type(initializer).__name__}"
    )


def _render_initial_state_override(
    override: dict[str, object],
    *,
    magnet_name: str,
    magnet_var: str,
    source_root: Path,
) -> list[str] | None:
    if not override:
        return None
    override_path = override.get("source_path")
    if not isinstance(override_path, str) or not override_path.strip():
        return None
    target_magnet = override.get("magnet_name")
    if isinstance(target_magnet, str) and target_magnet.strip() and target_magnet != magnet_name:
        return None

    kwargs = []
    override_format = override.get("format")
    if isinstance(override_format, str) and override_format.strip() and override_format != "json":
        kwargs.append(f"format={_py_repr(override_format)}")
    override_dataset = override.get("dataset")
    if isinstance(override_dataset, str) and override_dataset.strip() and override_dataset != "values":
        kwargs.append(f"dataset={_py_repr(override_dataset)}")
    override_sample = override.get("sample_index")
    if isinstance(override_sample, int) and override_sample >= 0:
        kwargs.append(f"sample={override_sample}")

    rendered_path = _py_repr(_relativize_path(override_path, source_root))
    suffix = f", {', '.join(kwargs)}" if kwargs else ""
    return [f"{magnet_var}.m.loadfile({rendered_path}{suffix})"]


def _export_initial_state(problem: Problem) -> dict[str, object] | None:
    if len(problem.magnets) != 1:
        return None
    magnet = problem.magnets[0]
    if not isinstance(magnet.m0, SampledMagnetization) or not magnet.m0.source_path:
        return None

    return {
        "magnet_name": magnet.name,
        "source_path": str(Path(magnet.m0.source_path).resolve()),
        "format": magnet.m0.source_format
        or infer_magnetization_state_format(magnet.m0.source_path),
        "dataset": magnet.m0.dataset,
        "sample_index": magnet.m0.sample_index,
    }


def _export_fem_domain_mesh_reference(
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    raw_reference = runtime_metadata.get("fem_domain_mesh")
    if raw_reference is None:
        return None
    if not isinstance(raw_reference, Mapping):
        raise ValueError("runtime_metadata.fem_domain_mesh must be an object")
    if set(raw_reference) != {"source", "sha256", "build_requested"}:
        raise ValueError(
            "runtime_metadata.fem_domain_mesh requires source, sha256, and build_requested"
        )

    raw_source = raw_reference.get("source")
    if not isinstance(raw_source, str) or not raw_source.strip():
        raise ValueError("runtime_metadata.fem_domain_mesh.source must be a path")
    source = Path(raw_source).expanduser()
    if not source.is_absolute():
        source = source_root / source
    resolved_source = source.resolve()
    if resolved_source.suffix != ".fullmag-mesh":
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.source must name a .fullmag-mesh artifact"
        )
    try:
        relative_source = resolved_source.relative_to(source_root.resolve())
    except ValueError as exc:
        raise PinnedFemMeshSourceOutsideRoot(
            "Pinned FEM domain mesh must resolve beneath the source script's directory"
        ) from exc

    digest = raw_reference.get("sha256")
    if not isinstance(digest, str) or re.fullmatch(r"[0-9a-f]{64}", digest) is None:
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.sha256 must be 64 lowercase hexadecimal characters"
        )
    build_requested = raw_reference.get("build_requested")
    if not isinstance(build_requested, bool):
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.build_requested must be a bool"
        )
    return {
        "source": relative_source.as_posix(),
        "sha256": digest,
        "build_requested": build_requested,
    }


def _export_global_mesh_state(problem: Problem) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    adaptive_mesh = _normalize_mapping(runtime_metadata.get("adaptive_mesh"))
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    mesh_options = _normalize_mapping(mesh_workflow.get("mesh_options"))
    default_mesh = _normalize_mapping(mesh_workflow.get("default_mesh"))
    fem = problem.discretization.fem if problem.discretization is not None else None

    use_declared_defaults = _script_api_surface(problem) == "study" and "default_mesh" in mesh_workflow
    declared_hmax = default_mesh.get("hmax") if use_declared_defaults else (
        fem.hmax if isinstance(fem, FEM) else None
    )
    declared_order = default_mesh.get("order") if use_declared_defaults else None
    if not use_declared_defaults and declared_order is None and isinstance(fem, FEM):
        declared_order = fem.order

    mesh_state = {
        "algorithm_2d": int(mesh_options.get("algorithm_2d", 6)),
        "algorithm_3d": int(mesh_options.get("algorithm_3d", 1)),
        "hmax": _text_mesh_size(declared_hmax),
        "hmin": _text_number(_number_or_none(mesh_options.get("hmin"))),
        "order": int(declared_order) if isinstance(declared_order, (int, float)) else None,
        "maximum_element_size": _text_mesh_size(declared_hmax),
        "minimum_element_size": _text_number(_number_or_none(mesh_options.get("hmin"))),
        "calibrate_for": str(mesh_options.get("calibrate_for", "") or ""),
        "size_preset": str(mesh_options.get("size_preset", "") or ""),
        "size_factor": float(mesh_options.get("size_factor", 1.0)),
        "size_from_curvature": int(mesh_options.get("size_from_curvature", 0)),
        "curvature_factor": _text_number(_number_or_none(mesh_options.get("curvature_factor"))),
        "growth_rate": _text_number(_number_or_none(mesh_options.get("growth_rate"))),
        "maximum_element_growth_rate": _text_number(_number_or_none(mesh_options.get("growth_rate"))),
        "narrow_regions": int(mesh_options.get("narrow_regions", 0)),
        "narrow_region_resolution": _text_number(
            _number_or_none(mesh_options.get("narrow_region_resolution"))
        ),
        "interface_hmax": _text_number(_number_or_none(mesh_options.get("interface_hmax"))),
        "interface_maximum_element_size": _text_number(
            _number_or_none(mesh_options.get("interface_hmax"))
        ),
        "interface_thickness": _text_number(
            _number_or_none(mesh_options.get("interface_thickness"))
        ),
        "transition_distance": _text_transition_distance(
            mesh_options.get("transition_distance")
        ),
        "transition_growth": _text_number(
            _number_or_none(mesh_options.get("transition_growth"))
        ),
        "edge_maximum_element_size": _text_number(_number_or_none(mesh_options.get("edge_hmax"))),
        "edge_thickness": _text_number(_number_or_none(mesh_options.get("edge_thickness"))),
        "edge_transition_distance": _text_transition_distance(
            mesh_options.get("edge_transition_distance")
        ),
        "corner_maximum_element_size": _text_number(_number_or_none(mesh_options.get("corner_hmax"))),
        "corner_extent": _text_number(_number_or_none(mesh_options.get("corner_extent"))),
        "corner_transition_distance": _text_transition_distance(
            mesh_options.get("corner_transition_distance")
        ),
        "boundary_layer_count": (
            int(mesh_options.get("boundary_layer_count"))
            if isinstance(mesh_options.get("boundary_layer_count"), (int, float))
            else None
        ),
        "boundary_layer_thickness": _text_number(
            _number_or_none(mesh_options.get("boundary_layer_thickness"))
        ),
        "boundary_layer_stretching": _number_or_none(
            mesh_options.get("boundary_layer_stretching")
        ),
        "boundary_layer_target_surface_tags": (
            list(mesh_options.get("boundary_layer_target_surface_tags"))
            if isinstance(mesh_options.get("boundary_layer_target_surface_tags"), list)
            else []
        ),
        "boundary_layer_target_curve_tags": (
            list(mesh_options.get("boundary_layer_target_curve_tags"))
            if isinstance(mesh_options.get("boundary_layer_target_curve_tags"), list)
            else []
        ),
        "boundary_layer_target_surface_selectors": (
            list(mesh_options.get("boundary_layer_target_surface_selectors"))
            if isinstance(mesh_options.get("boundary_layer_target_surface_selectors"), list)
            else []
        ),
        "boundary_layer_target_curve_selectors": (
            list(mesh_options.get("boundary_layer_target_curve_selectors"))
            if isinstance(mesh_options.get("boundary_layer_target_curve_selectors"), list)
            else []
        ),
        "resolved_size_from_curvature": (
            int(mesh_options.get("resolved_size_from_curvature"))
            if isinstance(mesh_options.get("resolved_size_from_curvature"), (int, float))
            else None
        ),
        "resolved_narrow_regions": (
            int(mesh_options.get("resolved_narrow_regions"))
            if isinstance(mesh_options.get("resolved_narrow_regions"), (int, float))
            else None
        ),
        "resolved_growth_rate": _text_number(_number_or_none(mesh_options.get("resolved_growth_rate"))),
        "smoothing_steps": int(mesh_options.get("smoothing_steps", 1)),
        "optimize": str(mesh_options.get("optimize", "") or ""),
        "optimize_iterations": int(mesh_options.get("optimize_iterations", 1)),
        "compute_quality": bool(mesh_options.get("compute_quality", True)),
        "per_element_quality": bool(mesh_options.get("per_element_quality", True)),
        "adaptive_enabled": bool(adaptive_mesh.get("enabled", False)),
        "adaptive_policy": str(adaptive_mesh.get("policy", "auto") or "auto"),
        "adaptive_indicator": str(adaptive_mesh.get("indicator", "geometric_only") or "geometric_only"),
        "adaptive_target_quantity": str(adaptive_mesh.get("target_quantity", "auto") or "auto"),
        "adaptive_convergence_metric": str(
            adaptive_mesh.get("convergence_metric", "energy_delta") or "energy_delta"
        ),
        "adaptive_theta": (
            float(adaptive_mesh.get("theta"))
            if isinstance(adaptive_mesh.get("theta"), (int, float))
            else 0.3
        ),
        "adaptive_h_min": _text_number(_number_or_none(adaptive_mesh.get("h_min"))),
        "adaptive_h_max": _text_number(_number_or_none(adaptive_mesh.get("h_max"))),
        "adaptive_max_passes": (
            int(adaptive_mesh.get("max_passes"))
            if isinstance(adaptive_mesh.get("max_passes"), (int, float))
            else 2
        ),
        "adaptive_error_tolerance": _text_number(
            _number_or_none(adaptive_mesh.get("error_tolerance"))
        ),
    }
    for key in ("algorithm_2d", "algorithm_3d", "compute_quality", "per_element_quality"):
        if key not in mesh_options:
            mesh_state.pop(key, None)
    for key in (
        "domain_mesh_mode",
        "domain_mesh_source",
        "domain_region_markers",
        "domain_object_region_markers",
    ):
        value = mesh_workflow.get(key)
        if value is not None:
            mesh_state[key] = value
    return mesh_state


def _is_pure_fdm_problem(problem: Problem) -> bool:
    discretization = problem.discretization
    runtime_backend = getattr(
        problem.runtime.backend_target,
        "value",
        problem.runtime.backend_target,
    )
    return (
        runtime_backend == "fdm"
        and (discretization is None or discretization.fem is None)
    )


def _mesh_workflow_per_geometry_entry(problem: Problem, magnet_name: str) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    raw_entries = mesh_workflow.get("per_geometry")
    if not isinstance(raw_entries, list):
        return {}
    for raw_entry in raw_entries:
        entry = _normalize_mapping(raw_entry)
        if entry.get("geometry") == magnet_name:
            return entry
    return {}


def _export_geometry_mesh_entry(magnet_name: str, problem: Problem) -> dict[str, object] | None:
    fem = problem.discretization.fem if problem.discretization is not None else None
    mesh_entry = _mesh_workflow_per_geometry_entry(problem, magnet_name)
    if mesh_entry:
        mode = mesh_entry.get("mode")
        resolved_mode = str(mode) if isinstance(mode, str) and mode in {"inherit", "custom"} else "inherit"
        return {
            "mode": resolved_mode,
            "hmax": _text_mesh_size(mesh_entry.get("hmax")),
            "hmin": _text_number(_number_or_none(mesh_entry.get("hmin"))),
            "maximum_element_size": _text_mesh_size(mesh_entry.get("hmax")),
            "minimum_element_size": _text_number(_number_or_none(mesh_entry.get("hmin"))),
            "calibrate_for": str(mesh_entry.get("calibrate_for")) if isinstance(mesh_entry.get("calibrate_for"), str) else None,
            "size_preset": str(mesh_entry.get("size_preset")) if isinstance(mesh_entry.get("size_preset"), str) else None,
            "mesh_strategy": str(mesh_entry["mesh_strategy"]) if isinstance(mesh_entry.get("mesh_strategy"), str) else None,
            "order": int(mesh_entry["order"]) if isinstance(mesh_entry.get("order"), (int, float)) else None,
            "through_thickness_elements": int(mesh_entry["through_thickness_elements"]) if isinstance(mesh_entry.get("through_thickness_elements"), (int, float)) else None,
            "through_thickness_distribution": str(mesh_entry["through_thickness_distribution"]) if isinstance(mesh_entry.get("through_thickness_distribution"), str) else None,
            "through_thickness_element_ratio": _number_or_none(
                mesh_entry.get("through_thickness_element_ratio")
            ),
            "through_thickness_symmetric": bool(mesh_entry["through_thickness_symmetric"]) if isinstance(mesh_entry.get("through_thickness_symmetric"), bool) else None,
            "sweep_face_meshing": str(mesh_entry["sweep_face_meshing"]) if isinstance(mesh_entry.get("sweep_face_meshing"), str) else None,
            "topology": str(mesh_entry["topology"]) if isinstance(mesh_entry.get("topology"), str) else None,
            "sweep_direction": str(mesh_entry["sweep_direction"]) if isinstance(mesh_entry.get("sweep_direction"), str) else None,
            "element_family": str(mesh_entry["element_family"]) if isinstance(mesh_entry.get("element_family"), str) else None,
            "transition_policy": str(mesh_entry["transition_policy"]) if isinstance(mesh_entry.get("transition_policy"), str) else None,
            "exact_layer_count": bool(mesh_entry["exact_layer_count"]) if isinstance(mesh_entry.get("exact_layer_count"), bool) else None,
            "source": str(mesh_entry["source"]) if isinstance(mesh_entry.get("source"), str) else None,
            "algorithm_2d": int(mesh_entry["algorithm_2d"]) if isinstance(mesh_entry.get("algorithm_2d"), (int, float)) else None,
            "algorithm_3d": int(mesh_entry["algorithm_3d"]) if isinstance(mesh_entry.get("algorithm_3d"), (int, float)) else None,
            "size_factor": float(mesh_entry["size_factor"]) if isinstance(mesh_entry.get("size_factor"), (int, float)) else None,
            "size_from_curvature": int(mesh_entry["size_from_curvature"]) if isinstance(mesh_entry.get("size_from_curvature"), (int, float)) else None,
            "curvature_factor": _text_number(_number_or_none(mesh_entry.get("curvature_factor"))),
            "growth_rate": _text_number(_number_or_none(mesh_entry.get("growth_rate"))),
            "maximum_element_growth_rate": _text_number(_number_or_none(mesh_entry.get("growth_rate"))),
            "narrow_regions": int(mesh_entry["narrow_regions"]) if isinstance(mesh_entry.get("narrow_regions"), (int, float)) else None,
            "narrow_region_resolution": _text_number(
                _number_or_none(mesh_entry.get("narrow_region_resolution"))
            ),
            "interface_hmax": _text_number(_number_or_none(mesh_entry.get("interface_hmax"))),
            "interface_maximum_element_size": _text_number(
                _number_or_none(mesh_entry.get("interface_hmax"))
            ),
            "interface_thickness": _text_number(
                _number_or_none(mesh_entry.get("interface_thickness"))
            ),
            "transition_distance": _text_transition_distance(
                mesh_entry.get("transition_distance")
            ),
            "transition_growth": _number_or_none(mesh_entry.get("transition_growth")),
            "edge_maximum_element_size": _text_number(_number_or_none(mesh_entry.get("edge_hmax"))),
            "edge_thickness": _text_number(_number_or_none(mesh_entry.get("edge_thickness"))),
            "edge_transition_distance": _text_transition_distance(
                mesh_entry.get("edge_transition_distance")
            ),
            "corner_maximum_element_size": _text_number(_number_or_none(mesh_entry.get("corner_hmax"))),
            "corner_extent": _text_number(_number_or_none(mesh_entry.get("corner_extent"))),
            "corner_transition_distance": _text_transition_distance(
                mesh_entry.get("corner_transition_distance")
            ),
            "boundary_layer_count": (
                int(mesh_entry["boundary_layer_count"])
                if isinstance(mesh_entry.get("boundary_layer_count"), (int, float))
                else None
            ),
            "boundary_layer_thickness": _text_number(
                _number_or_none(mesh_entry.get("boundary_layer_thickness"))
            ),
            "boundary_layer_stretching": _number_or_none(
                mesh_entry.get("boundary_layer_stretching")
            ),
            "boundary_layer_target_surface_tags": (
                list(mesh_entry.get("boundary_layer_target_surface_tags"))
                if isinstance(mesh_entry.get("boundary_layer_target_surface_tags"), list)
                else []
            ),
            "boundary_layer_target_curve_tags": (
                list(mesh_entry.get("boundary_layer_target_curve_tags"))
                if isinstance(mesh_entry.get("boundary_layer_target_curve_tags"), list)
                else []
            ),
            "boundary_layer_target_surface_selectors": (
                list(mesh_entry.get("boundary_layer_target_surface_selectors"))
                if isinstance(mesh_entry.get("boundary_layer_target_surface_selectors"), list)
                else []
            ),
            "boundary_layer_target_curve_selectors": (
                list(mesh_entry.get("boundary_layer_target_curve_selectors"))
                if isinstance(mesh_entry.get("boundary_layer_target_curve_selectors"), list)
                else []
            ),
            "resolved_size_from_curvature": (
                int(mesh_entry["resolved_size_from_curvature"])
                if isinstance(mesh_entry.get("resolved_size_from_curvature"), (int, float))
                else None
            ),
            "resolved_narrow_regions": (
                int(mesh_entry["resolved_narrow_regions"])
                if isinstance(mesh_entry.get("resolved_narrow_regions"), (int, float))
                else None
            ),
            "resolved_growth_rate": _text_number(_number_or_none(mesh_entry.get("resolved_growth_rate"))),
            "smoothing_steps": int(mesh_entry["smoothing_steps"]) if isinstance(mesh_entry.get("smoothing_steps"), (int, float)) else None,
            "optimize": str(mesh_entry["optimize"]) if isinstance(mesh_entry.get("optimize"), str) else None,
            "optimize_iterations": int(mesh_entry["optimize_iterations"]) if isinstance(mesh_entry.get("optimize_iterations"), (int, float)) else None,
            "compute_quality": bool(mesh_entry["compute_quality"]) if isinstance(mesh_entry.get("compute_quality"), bool) else None,
            "per_element_quality": bool(mesh_entry["per_element_quality"]) if isinstance(mesh_entry.get("per_element_quality"), bool) else None,
            "size_fields": list(mesh_entry.get("size_fields")) if isinstance(mesh_entry.get("size_fields"), list) else [],
            "operations": list(mesh_entry.get("operations")) if isinstance(mesh_entry.get("operations"), list) else [],
            "build_requested": bool(mesh_entry.get("build_requested", False)),
        }
    if isinstance(fem, FEM):
        return {
            "mode": "inherit",
            "hmax": "",
            "hmin": "",
            "maximum_element_size": "",
            "minimum_element_size": "",
            "calibrate_for": None,
            "size_preset": None,
            "mesh_strategy": None,
            "order": None,
            "through_thickness_elements": None,
            "through_thickness_distribution": None,
            "through_thickness_element_ratio": None,
            "through_thickness_symmetric": None,
            "sweep_face_meshing": None,
            "topology": None,
            "sweep_direction": None,
            "element_family": None,
            "transition_policy": None,
            "exact_layer_count": None,
            "source": None,
            "algorithm_2d": None,
            "algorithm_3d": None,
            "size_factor": None,
            "size_from_curvature": None,
            "curvature_factor": "",
            "growth_rate": "",
            "maximum_element_growth_rate": "",
            "narrow_regions": None,
            "narrow_region_resolution": "",
            "interface_hmax": "",
            "interface_maximum_element_size": "",
            "interface_thickness": "",
            "transition_distance": "",
            "transition_growth": None,
            "edge_maximum_element_size": "",
            "edge_thickness": "",
            "edge_transition_distance": "",
            "corner_maximum_element_size": "",
            "corner_extent": "",
            "corner_transition_distance": "",
            "boundary_layer_count": None,
            "boundary_layer_thickness": "",
            "boundary_layer_stretching": None,
            "boundary_layer_target_surface_tags": [],
            "boundary_layer_target_curve_tags": [],
            "boundary_layer_target_surface_selectors": [],
            "boundary_layer_target_curve_selectors": [],
            "resolved_size_from_curvature": None,
            "resolved_narrow_regions": None,
            "resolved_growth_rate": "",
            "smoothing_steps": None,
            "optimize": None,
            "optimize_iterations": None,
            "compute_quality": None,
            "per_element_quality": None,
            "size_fields": [],
            "operations": [],
            "build_requested": False,
        }
    return None


def _export_geometry_entry(
    magnet: Ferromagnet,
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object]:
    """Serialize one magnet into a geometry entry for the builder draft."""
    geom = magnet.geometry
    mat = magnet.material

    # --- Geometry kind + params ---
    geometry_kind, geometry_params = _export_geometry_kind_params(
        geom, registration_name=f"{magnet.name}_geom",
    )
    bounds_min, bounds_max = _geometry_bounds(geom, source_root=source_root)

    # --- Material ---
    material: dict[str, object] = {
        "Ms": mat.Ms if mat.Ms is not None else None,
        "Aex": mat.A if mat.A is not None else None,
        "alpha": mat.alpha,
        "Dind": None,
        "Dbulk": None,
    }
    dmi_val = _magnet_dmi(problem, magnet, "Dind", InterfacialDMI)
    if dmi_val is not None:
        material["Dind"] = dmi_val
    bulk_dmi_val = _magnet_dmi(problem, magnet, "Dbulk", BulkDMI)
    if bulk_dmi_val is not None:
        material["Dbulk"] = bulk_dmi_val
    physics_stack: list[dict[str, object]] = [
        {"kind": "exchange", "enabled": _problem_has_exchange(problem), "params": None},
        {"kind": "demag", "enabled": _problem_has_demag(problem), "params": None},
    ]
    if dmi_val is not None:
        dmi_normal = _magnet_interfacial_dmi_normal(problem)
        physics_stack.append(
            {
                "kind": "interfacial_dmi",
                "enabled": True,
                "params": {
                    "dind": dmi_val,
                    "interface_normal": (
                        list(dmi_normal) if dmi_normal is not None else [0.0, 0.0, 1.0]
                    ),
                },
            }
        )
    if bulk_dmi_val is not None:
        physics_stack.append(
            {
                "kind": "bulk_dmi",
                "enabled": True,
                "params": {"dbulk": bulk_dmi_val},
            }
        )
    if mat.Ku1 is not None or mat.Ku2 is not None or mat.anisU is not None:
        physics_stack.append(
            {
                "kind": "uniaxial_anisotropy",
                "enabled": True,
                "params": {
                    "ku1": mat.Ku1 if mat.Ku1 is not None else 0.0,
                    "ku2": mat.Ku2 if mat.Ku2 is not None else 0.0,
                    "axis": (
                        [float(mat.anisU[0]), float(mat.anisU[1]), float(mat.anisU[2])]
                        if mat.anisU is not None
                        else [0.0, 0.0, 1.0]
                    ),
                },
            }
        )
    if any(
        value is not None
        for value in (mat.Kc1, mat.Kc2, mat.Kc3, mat.anisC1, mat.anisC2)
    ):
        axis1 = _normalize_unit_vec3(
            list(mat.anisC1) if mat.anisC1 is not None else None,
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            list(mat.anisC2) if mat.anisC2 is not None else None,
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        physics_stack.append(
            {
                "kind": "cubic_anisotropy",
                "enabled": True,
                "params": {
                    "kc1": mat.Kc1 if mat.Kc1 is not None else 0.0,
                    "kc2": mat.Kc2 if mat.Kc2 is not None else 0.0,
                    "kc3": mat.Kc3 if mat.Kc3 is not None else 0.0,
                    "axis1": axis1,
                    "axis2": axis2,
                },
            }
        )

    # --- Magnetization ---
    magnetization: dict[str, object] = {
        "kind": "uniform",
        "value": [1, 0, 0],
        "seed": None,
        "source_path": None,
        "mapping": None,
        "texture_transform": None,
        "preset_kind": None,
        "preset_params": None,
        "preset_version": None,
        "ui_label": None,
    }
    if magnet.m0 is not None:
        if isinstance(magnet.m0, UniformMagnetization):
            magnetization = {"kind": "uniform", "value": list(magnet.m0.value), "seed": None, "source_path": None}
        elif isinstance(magnet.m0, RandomMagnetization):
            magnetization = {"kind": "random", "value": None, "seed": magnet.m0.seed, "source_path": None}
        elif isinstance(magnet.m0, SampledMagnetization):
            magnetization = {
                "kind": "sampled",
                "value": None,
                "seed": None,
                "source_path": magnet.m0.source_path,
                "source_format": magnet.m0.source_format,
                "dataset": magnet.m0.dataset,
                "sample_index": magnet.m0.sample_index,
            }
        elif isinstance(magnet.m0, PresetTexture):
            magnetization = {
                "kind": "preset_texture",
                "value": None,
                "seed": None,
                "source_path": None,
                "mapping": magnet.m0.mapping.to_ir(),
                "texture_transform": magnet.m0.transform.to_ir(),
                "preset_kind": magnet.m0.preset_kind,
                "preset_params": dict(magnet.m0.params),
                "preset_version": magnet.m0.preset_version,
                "ui_label": magnet.m0.ui_label,
            }

    # --- Per-geometry mesh ---
    mesh_key = (geom.geometry_name if _mesh_workflow_per_geometry_entry(problem, geom.geometry_name)
                else magnet.name)
    per_mesh = _export_geometry_mesh_entry(mesh_key, problem)

    return {
        "name": magnet.name,
        "geometry_name": geom.geometry_name,
        "object_id": magnet.object_id or magnet.name,
        "region_name": magnet.region_name,
        "geometry_kind": geometry_kind,
        "geometry_params": geometry_params,
        "bounds_min": list(bounds_min) if bounds_min is not None else None,
        "bounds_max": list(bounds_max) if bounds_max is not None else None,
        "material": material,
        "magnetization": magnetization,
        "physics_stack": physics_stack,
        "mesh": per_mesh,
        "object_regions": [region.to_ir() for region in magnet.object_regions],
        "allocated_region_ids": list(magnet.allocated_region_ids),
        "material_parameter_fields": [
            assignment.to_ir() for assignment in magnet.material_parameter_fields
        ],
        "absorbing_boundary": magnet.absorbing_boundary.to_ir()
        if magnet.absorbing_boundary is not None
        else None,
    }


def _export_auxiliary_geometry_entry(
    geometry: object,
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object]:
    geometry_kind, geometry_params = _export_geometry_kind_params(geometry)
    bounds_min, bounds_max = _geometry_bounds(geometry, source_root=source_root)
    name = str(getattr(geometry, "geometry_name", getattr(geometry, "name", "object")))
    visualization_hint = _normalize_mapping(
        _normalize_mapping(problem.runtime_metadata).get("visualization_hint")
    )
    geometry_hints = _normalize_mapping(visualization_hint.get("geometry_hints"))
    hint = _normalize_mapping(geometry_hints.get(name))
    return {
        "name": problem.auxiliary_geometry_names.get(name, name),
        "geometry_name": name,
        "object_id": problem.auxiliary_geometry_object_ids.get(name, name),
        "role": str(
            problem.auxiliary_geometry_roles.get(name)
            or hint.get("role")
            or "geometry"
        ),
        "geometry_kind": geometry_kind,
        "geometry_params": geometry_params,
        "bounds_min": list(bounds_min) if bounds_min is not None else None,
        "bounds_max": list(bounds_max) if bounds_max is not None else None,
        "mesh": _export_geometry_mesh_entry(name, problem),
        "visualization_hint": hint,
    }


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


def _export_geometry_kind_params(
    geom: object, *, registration_name: str | None = None,
) -> tuple[str, dict[str, object]]:
    """Keep anonymous top-level translations in the scene object's transform."""
    flatten_translation = False
    if isinstance(geom, Translate) and geom.name in (None, registration_name):
        flatten_translation = True
        child = geom.geometry
        while isinstance(child, Translate):
            if child.name is not None:
                flatten_translation = False
                break
            child = child.geometry
    descriptor = _export_geometry_descriptor(geom, flatten_translation=flatten_translation)
    return str(descriptor["geometry_kind"]), _normalize_mapping(descriptor["geometry_params"])


def _export_geometry_descriptor(
    geom: object,
    *,
    flatten_translation: bool,
) -> dict[str, object]:
    descriptor = _export_geometry_descriptor_without_name(geom, flatten_translation=flatten_translation)
    name = getattr(geom, "name", None)
    if name is not None and not (flatten_translation and isinstance(geom, Translate)):
        descriptor["geometry_params"] = {**_normalize_mapping(descriptor["geometry_params"]), "name": name}
    return descriptor


def _export_geometry_descriptor_without_name(
    geom: object,
    *,
    flatten_translation: bool,
) -> dict[str, object]:
    if isinstance(geom, ANTENNA_LAYOUT_TYPES):
        payload = dict(geom.to_ir())
        payload.pop("name", None)
        payload.pop("kind", None)
        return {
            "geometry_kind": type(geom).__name__,
            "geometry_params": payload,
        }
    if isinstance(geom, ImportedGeometry):
        return {
            "geometry_kind": "ImportedGeometry",
            "geometry_params": {
                "source": geom.source,
                "scale": geom.scale,
                "volume": geom.volume,
                "name": geom.geometry_name,
            },
        }
    if isinstance(geom, Box):
        return {"geometry_kind": "Box", "geometry_params": {"size": list(geom.size)}}
    if isinstance(geom, Cylinder):
        params: dict[str, object] = {"radius": geom.radius, "height": geom.height}
        if geom.axis != (0.0, 0.0, 1.0):
            params["axis"] = list(geom.axis)
        return {
            "geometry_kind": "Cylinder",
            "geometry_params": params,
        }
    if isinstance(geom, Ellipsoid):
        return {
            "geometry_kind": "Ellipsoid",
            "geometry_params": {"rx": geom.rx, "ry": geom.ry, "rz": geom.rz},
        }
    if isinstance(geom, Ellipse):
        return {
            "geometry_kind": "Ellipse",
            "geometry_params": {"rx": geom.rx, "ry": geom.ry, "height": geom.height},
        }
    if isinstance(geom, Cone):
        params_cone: dict[str, object] = {
            "radius_bottom": geom.radius_bottom,
            "radius_top": geom.radius_top,
            "height": geom.height,
        }
        if geom.axis != (0.0, 0.0, 1.0):
            params_cone["axis"] = list(geom.axis)
        return {"geometry_kind": "Cone", "geometry_params": params_cone}
    if isinstance(geom, Torus):
        params_torus: dict[str, object] = {
            "major_radius": geom.major_radius,
            "minor_radius": geom.minor_radius,
        }
        if geom.axis != (0.0, 0.0, 1.0):
            params_torus["axis"] = list(geom.axis)
        return {"geometry_kind": "Torus", "geometry_params": params_torus}
    if isinstance(geom, PolygonPrism):
        return {
            "geometry_kind": "PolygonPrism",
            "geometry_params": {
                "vertices_xy": [[x, y] for x, y in geom.vertices_xy],
                "thickness": geom.thickness,
            },
        }
    if isinstance(geom, ArchWaveguide):
        return {
            "geometry_kind": "ArchWaveguide",
            "geometry_params": {
                "length": geom.length,
                "width": geom.width,
                "height": geom.height,
                "arch_height": geom.arch_height,
                "z0": geom.z0,
            },
        }
    if isinstance(geom, SinWaveguide):
        return {
            "geometry_kind": "SinWaveguide",
            "geometry_params": {
                "length": geom.length,
                "width": geom.width,
                "height": geom.height,
                "period": geom.period,
                "amplitude": geom.amplitude,
                "phase": geom.phase,
                "z0": geom.z0,
            },
        }
    if isinstance(geom, Translate):
        if flatten_translation:
            base = _export_geometry_descriptor(geom.geometry, flatten_translation=True)
            base_params = _normalize_mapping(base["geometry_params"])
            existing = base_params.get("translation")
            if isinstance(existing, (list, tuple)) and len(existing) == 3:
                composed_translation = [
                    float(existing[idx]) + float(geom.offset[idx]) for idx in range(3)
                ]
            else:
                composed_translation = [float(component) for component in geom.offset]
            return {
                "geometry_kind": str(base["geometry_kind"]),
                "geometry_params": {
                    **base_params,
                    "translation": composed_translation,
                },
            }
        return {
            "geometry_kind": "Translate",
            "geometry_params": {
                "base": _export_geometry_descriptor(geom.geometry, flatten_translation=False),
                "by": list(geom.offset),
            },
        }
    if isinstance(geom, Difference):
        return {
            "geometry_kind": "Difference",
            "geometry_params": {
                "base": _export_geometry_descriptor(geom.base, flatten_translation=False),
                "tool": _export_geometry_descriptor(geom.tool, flatten_translation=False),
            },
        }
    if isinstance(geom, Union):
        return {
            "geometry_kind": "Union",
            "geometry_params": {
                "a": _export_geometry_descriptor(geom.a, flatten_translation=False),
                "b": _export_geometry_descriptor(geom.b, flatten_translation=False),
            },
        }
    if isinstance(geom, Intersection):
        return {
            "geometry_kind": "Intersection",
            "geometry_params": {
                "a": _export_geometry_descriptor(geom.a, flatten_translation=False),
                "b": _export_geometry_descriptor(geom.b, flatten_translation=False),
            },
        }
    if isinstance(geom, Xor):
        return {
            "geometry_kind": "Xor",
            "geometry_params": {
                "left": _export_geometry_descriptor(geom.left, flatten_translation=False),
                "right": _export_geometry_descriptor(geom.right, flatten_translation=False),
            },
        }
    if isinstance(geom, Transform):
        return {
            "geometry_kind": "Transform",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "transform": {
                    "translation": list(geom.translation),
                    "rotation_quat": list(geom.rotation_quat),
                    "scale": list(geom.scale),
                    "pivot": list(geom.pivot),
                },
            },
        }
    if isinstance(geom, SlicePlane):
        return {
            "geometry_kind": "SlicePlane",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "plane_origin_m": list(geom.plane_origin),
                "plane_normal": list(geom.plane_normal),
                "keep_side": geom.keep_side,
            },
        }
    if isinstance(geom, Array3D):
        return {
            "geometry_kind": "Array3D",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "axes": [ax.to_ir() for ax in geom.axes],
                "merge_overlapping": geom.merge_overlapping,
            },
        }
    return {"geometry_kind": type(geom).__name__, "geometry_params": {}}


def _geometry_bounds(
    geom: object,
    *,
    source_root: Path | None = None,
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    return shared_geometry_bounds(geom, source_root=source_root)


def _combine_bounds_union(
    left: tuple[tuple[float, float, float] | None, tuple[float, float, float] | None],
    right: tuple[tuple[float, float, float] | None, tuple[float, float, float] | None],
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    left_min, left_max = left
    right_min, right_max = right
    if left_min is None or left_max is None:
        return right
    if right_min is None or right_max is None:
        return left
    return (
        tuple(min(left_min[i], right_min[i]) for i in range(3)),
        tuple(max(left_max[i], right_max[i]) for i in range(3)),
    )


def _normalize_bounds_pair(
    bounds_min: tuple[float, float, float],
    bounds_max: tuple[float, float, float],
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    normalized_min = tuple(min(bounds_min[i], bounds_max[i]) for i in range(3))
    normalized_max = tuple(max(bounds_min[i], bounds_max[i]) for i in range(3))
    if any(normalized_max[i] - normalized_min[i] <= 0 for i in range(3)):
        return None, None
    return normalized_min, normalized_max


def _study_outputs(
    study: FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | FrequencyResponse | Hysteresis | None,
) -> Sequence[object]:
    return tuple(study.outputs) if study is not None else ()


def _study_table_autosave(
    study: FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | FrequencyResponse | Hysteresis | None,
) -> TableAutosave | None:
    table_autosave = getattr(study, "_table_autosave", None)
    return table_autosave if isinstance(table_autosave, TableAutosave) else None


def _export_table_autosave(problem: Problem) -> dict[str, object] | None:
    if problem.study is None:
        return None
    table_autosave = _study_table_autosave(problem.study)
    return table_autosave.to_ir() if table_autosave is not None else None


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
    for term in problem.energy:
        if isinstance(term, InterfacialDMI) and term.interface_normal is not None:
            return _normalize_unit_vec3(
                list(term.interface_normal),
                field="interfacial_dmi.interface_normal",
                fallback=(0.0, 0.0, 1.0),
            )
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


def _magnet_variable_names(
    problem: Problem,
    overrides: dict[str, object] | None = None,
) -> dict[str, str]:
    geometries_override = (overrides or {}).get("geometries")
    if isinstance(geometries_override, list):
        if len(geometries_override) == 1:
            name = _normalize_mapping(geometries_override[0]).get("name")
            return {str(name): "body"} if name else {}
        return {
            str(_normalize_mapping(g).get("name")): f"body_{i}"
            for i, g in enumerate(geometries_override, 1)
        }

    used: set[str] = set()
    mapping: dict[str, str] = {}
    for magnet in problem.magnets:
        base = re.sub(r"[^a-zA-Z0-9_]+", "_", magnet.name).strip("_").lower() or "body"
        if base[0].isdigit():
            base = f"m_{base}"
        candidate = base
        suffix = 2
        while candidate in used:
            candidate = f"{base}_{suffix}"
            suffix += 1
        used.add(candidate)
        mapping[magnet.name] = candidate
    return mapping


def _safe_identifier(value: str) -> str:
    candidate = re.sub(r"[^a-zA-Z0-9_]+", "_", value).strip("_").lower()
    if not candidate:
        candidate = "region"
    if candidate[0].isdigit():
        candidate = f"r_{candidate}"
    return candidate


def _script_api_surface(
    problem: Problem,
    *,
    overrides: dict[str, object] | None = None,
) -> str:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    surface = runtime_metadata.get("script_api_surface")
    overrides = overrides or {}
    if "execution_profile" in runtime_metadata:
        return "study"
    if "compute_resources" in runtime_metadata:
        return "study"
    if runtime_metadata.get("output_storage") is not None or overrides.get("output_storage") is not None:
        return "study"
    couplings_override = (overrides or {}).get("couplings")
    monitors_override = (overrides or {}).get("planar_monitors")
    rotated_dmi_override = (overrides or {}).get("rotated_interfacial_dmi")
    # Rotated interfacial DMI is a study-level term in the public API.  A
    # legacy ``fm.Problem``/``problem`` entry point can still author it
    # directly, so promote that flat source to the canonical study surface
    # instead of rendering an invalid ``fm.terms`` call (or dropping it).
    has_rotated_dmi = any(
        isinstance(term, RotatedInterfacialDMI) for term in problem.energy
    ) or _number_or_none(rotated_dmi_override) is not None or (
        overrides.get("rotated_interfacial_dmi_object_ids") is not None
    )
    if problem.couplings or (
        isinstance(couplings_override, list) and len(couplings_override) > 0
    ) or problem.monitors or (
        isinstance(monitors_override, list) and len(monitors_override) > 0
    ) or has_rotated_dmi:
        return "study"
    has_mechanics_dsl = (
        bool(problem.elasticity_modules)
        or bool(problem.magnetoelastic_modules)
        or bool(problem.acoustic_drives)
        or bool(problem.mechanical_bcs)
        or any(role == "solid" for role in problem.auxiliary_geometry_roles.values())
        or any(
            isinstance(overrides.get(key), list) and len(overrides[key]) > 0  # type: ignore[arg-type]
            for key in ("elasticity_modules", "magnetoelastic_modules", "acoustic_drives", "mechanical_bcs")
        )
        or (
            isinstance(overrides.get("geometries"), list)
            and any(
                isinstance(entry, Mapping) and str(entry.get("role") or "").lower() == "solid"
                for entry in overrides["geometries"]  # type: ignore[union-attr]
            )
        )
    )
    if has_mechanics_dsl:
        return "study"
    return "study" if surface == "study" else "flat"


def _render_output_storage(value: object, *, surface: str) -> list[str]:
    if value is None:
        return []
    if surface != "study":
        raise ValueError("output_storage requires the canonical study API surface")
    if not isinstance(value, Mapping):
        raise ValueError("output_storage must be an object")
    storage = OutputStorage.from_ir(value)
    wire = storage.to_ir()
    defaults = {
        "output_dir": None,
        "temp_dir": None,
        "data_format": "zarr",
        "cleanup": "on_success",
        "existing_output": "timestamp",
    }
    kwargs = [
        f"{key}={_py_repr(value)}"
        for key, default in defaults.items()
        if (value := wire[key]) != default
    ]
    return [f"study.storage({', '.join(kwargs)})"]


def _export_output_storage(problem: Problem) -> dict[str, object] | None:
    raw = _normalize_mapping(problem.runtime_metadata).get("output_storage")
    return OutputStorage.from_ir(raw).to_ir() if raw is not None else None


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
    if enabled and not explicit_realization:
        return []
    lines = ["# Outer boundary / demag"]
    if explicit_realization:
        lines.append(
            f"{_surface_call(surface, 'demag')}(realization={_py_repr(realization)})"
        )
    if not enabled:
        lines.append(f"{_surface_call(surface, 'disable_demag')}()")
    return lines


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


def _resolve_universe(
    problem: Problem,
    *,
    overrides: dict[str, object],
) -> dict[str, object] | None:
    override_universe = _normalize_mapping(overrides.get("universe"))
    if override_universe:
        return override_universe
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    universe = _normalize_mapping(domain_frame.get("declared_universe"))
    if not universe:
        universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    return universe or None


def _export_universe(problem: Problem) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    universe = _normalize_mapping(domain_frame.get("declared_universe"))
    if not universe:
        universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    if not universe:
        return None
    mode = universe.get("mode")
    size = _optional_vec3(universe.get("size"))
    center = _optional_vec3(universe.get("center"))
    padding = _optional_vec3(universe.get("padding"))
    airbox_hmax = universe.get("airbox_hmax")
    airbox_hmin = universe.get("airbox_hmin")
    airbox_growth_rate = universe.get("airbox_growth_rate")
    airbox_grading = universe.get("airbox_grading")
    return {
        "mode": str(mode) if isinstance(mode, str) else "auto",
        "size": list(size) if size is not None else None,
        "center": list(center) if center is not None else None,
        "padding": list(padding) if padding is not None else None,
        "airbox_hmax": float(airbox_hmax) if airbox_hmax is not None else None,
        "airbox_hmin": float(airbox_hmin) if airbox_hmin is not None else None,
        "maximum_element_size": float(airbox_hmax) if airbox_hmax is not None else None,
        "minimum_element_size": float(airbox_hmin) if airbox_hmin is not None else None,
        "airbox_growth_rate": (
            float(airbox_growth_rate) if airbox_growth_rate is not None else None
        ),
        "airbox_grading": str(airbox_grading) if isinstance(airbox_grading, str) else None,
        **{
            f"airbox_{key}": value
            for key, value in _universe_feature_refinement_kwargs(universe).items()
        },
    }


def _export_domain_frame(
    problem: Problem,
    *,
    source_root: Path | None,
) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    if domain_frame:
        return domain_frame
    universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    return build_domain_frame(
        geometries=[
            *(magnet.geometry for magnet in problem.magnets),
            *problem.auxiliary_geometries,
        ],
        source_root=source_root,
        study_universe=universe or None,
    )


def _optional_vec3(value: object) -> tuple[float, float, float] | None:
    if isinstance(value, (list, tuple)) and len(value) == 3:
        try:
            return (float(value[0]), float(value[1]), float(value[2]))
        except (TypeError, ValueError):
            return None
    return None


def _normalize_vec3(
    value: object,
    *,
    fallback: tuple[float, float, float],
) -> tuple[float, float, float]:
    parsed = _optional_vec3(value)
    return parsed if parsed is not None else fallback


def _py_tuple3(value: tuple[float, float, float]) -> str:
    return f"({_py_number(value[0])}, {_py_number(value[1])}, {_py_number(value[2])})"


def _normalize_mapping(value: object) -> dict[str, object]:
    return dict(value) if isinstance(value, dict) else {}


def _requested_sampling_period_from_ir(
    value: Mapping[str, object],
    numeric_key: str,
) -> SamplingPeriod | None:
    kind = value.get("kind")
    resolved_auto_kind = kind in {"field_resolved_auto", "scalar_resolved_auto"}
    requested_policy = value.get("requested_policy")
    if resolved_auto_kind:
        if requested_policy is None:
            raise ValueError("resolved automatic sampling output requires requested_policy")
        _validate_auto_sinc_sampling_policy_ir(requested_policy)
        if numeric_key not in value:
            raise ValueError("resolved automatic sampling output requires a resolved cadence")
        normalize_sampling_period(value[numeric_key], numeric_key)
        return "auto"
    if requested_policy is not None:
        raise ValueError("requested_policy is only valid for resolved automatic outputs")

    policy_value = value.get("sample_period_policy")
    if policy_value is not None:
        _validate_auto_sinc_sampling_policy_ir(policy_value)
        if value.get(numeric_key) is not None:
            raise ValueError("automatic sampling intent must not contain an explicit cadence")
        return "auto"

    if numeric_key not in value:
        return None
    return normalize_sampling_period(value[numeric_key], numeric_key)


def _validate_auto_sinc_sampling_policy_ir(value: object) -> None:
    policy = _normalize_mapping(value)
    guard = policy.get("nyquist_guard_factor")
    if (
        policy.get("kind") != "auto_sinc_cutoff"
        or isinstance(guard, bool)
        or not isinstance(guard, (int, float))
        or float(guard) != AUTO_SINC_NYQUIST_GUARD_FACTOR
    ):
        raise ValueError("unsupported automatic sampling period policy")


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


def _override_int(overrides: dict[str, object], key: str, fallback: int | None) -> int | None:
    if key not in overrides:
        return fallback
    value = overrides.get(key)
    if value is None:
        return None
    if isinstance(value, (int, float)):
        return int(value)
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            return int(float(stripped))
        except ValueError:
            return fallback
    return fallback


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


def _text_number(value: float | None) -> str:
    return "" if value is None else _py_number(value)


def _text_transition_distance(value: object) -> str:
    numeric = _number_or_none(value)
    if numeric is not None:
        return _py_number(numeric)
    if isinstance(value, str):
        return value.strip()
    return ""


def _text_value(value: object) -> str:
    if value is None:
        return ""
    text = str(value).strip()
    return text


def _render_stage_k_path_expr(value: str | None) -> str | None:
    if value is None:
        return None
    raw = value.strip()
    if not raw:
        return None
    point_part, _, option_part = raw.partition("|")
    points: list[tuple[str, tuple[float, float, float]]] = []
    for item in point_part.split(";"):
        entry = item.strip()
        if not entry:
            continue
        label, sep, vector_text = entry.partition(":")
        if not sep:
            label = f"k{len(points)}"
            vector_text = entry
        components = [part.strip() for part in vector_text.split(",")]
        if len(components) != 3:
            return None
        try:
            vector = tuple(float(component) for component in components)
        except ValueError:
            return None
        points.append((label.strip() or f"k{len(points)}", vector))  # type: ignore[arg-type]
    if len(points) < 2:
        return None

    samples: list[int] = []
    closed = False
    for option in option_part.split(";"):
        key, sep, option_value = option.strip().partition("=")
        option_key = key.strip().lower()
        if sep and option_key in {"samples", "samples_per_segment"}:
            try:
                samples = [max(1, int(part.strip())) for part in option_value.split(",") if part.strip()]
            except ValueError:
                return None
        elif sep and option_key == "closed":
            closed_value = option_value.strip().lower()
            if closed_value in {"1", "true", "yes"}:
                closed = True
            elif closed_value not in {"0", "false", "no"}:
                return None
    segment_count = len(points) if closed else len(points) - 1
    if not samples:
        samples = [41] * segment_count
    elif len(samples) == 1 and segment_count > 1:
        samples = samples * segment_count
    elif len(samples) != segment_count:
        return None

    rendered_points = ", ".join(
        f"fm.KPoint({_py_repr(label)}, {_py_tuple3(vector)})"
        for label, vector in points
    )
    return (
        f"fm.KPath(points=[{rendered_points}], "
        f"samples_per_segment={samples!r}"
        f"{', closed=True' if closed else ''})"
    )


def _text_k_path(value: object | None) -> str:
    if value is None:
        return ""
    try:
        payload = serialize_k_sampling(value)
    except ValueError:
        return ""
    if payload is None or payload.get("kind") != "path":
        return ""
    points = payload.get("points")
    samples = payload.get("samples_per_segment")
    if not isinstance(points, list) or not isinstance(samples, list):
        return ""
    rendered_points: list[str] = []
    for point in points:
        if not isinstance(point, dict):
            return ""
        k_vector = point.get("k_vector")
        if not isinstance(k_vector, list) or len(k_vector) != 3:
            return ""
        label = str(point.get("label") or "")
        rendered_points.append(
            f"{label}:{','.join(_py_number(float(component)) for component in k_vector)}"
        )
    rendered_samples = ",".join(str(int(sample)) for sample in samples)
    options = [f"samples={rendered_samples}"]
    if payload.get("closed") is True:
        options.append("closed=true")
    return f"{'; '.join(rendered_points)} | {'; '.join(options)}"


def _render_k_sampling_expr(value: object | None) -> str | None:
    if value is None:
        return None
    try:
        payload = serialize_k_sampling(value)
    except ValueError:
        return None
    if payload is None:
        return None
    if payload.get("kind") == "single":
        k_vector = payload.get("k_vector")
        if not isinstance(k_vector, list) or len(k_vector) != 3:
            return None
        return _py_tuple3(k_vector)
    if payload.get("kind") == "path":
        points = payload.get("points")
        samples = payload.get("samples_per_segment")
        if not isinstance(points, list) or not isinstance(samples, list):
            return None
        rendered_points: list[str] = []
        for point in points:
            if not isinstance(point, dict):
                return None
            k_vector = point.get("k_vector")
            if not isinstance(k_vector, list) or len(k_vector) != 3:
                return None
            rendered_points.append(
                f"fm.KPoint({_py_literal(point.get('label'))}, {_py_tuple3(k_vector)})"
            )
        args = [
            f"points=[{', '.join(rendered_points)}]",
            f"samples_per_segment={samples!r}",
        ]
        if payload.get("closed") is True:
            args.append("closed=True")
        return f"fm.KPath({', '.join(args)})"
    return None


def _text_mesh_size(value: object) -> str:
    rendered = _render_mesh_size_literal(value)
    if rendered is None:
        return ""
    if rendered.startswith('"') and rendered.endswith('"'):
        return rendered[1:-1]
    return rendered


def _py_transition_distance_literal(value: object) -> str | None:
    numeric = _number_or_none(value)
    if numeric is not None:
        return _py_number(numeric)
    if isinstance(value, str) and value.strip():
        return _py_repr(value.strip())
    return None


def _py_repr(value: str) -> str:
    return json.dumps(value)


def _py_number(value: float) -> str:
    return format(float(value), ".12g")


def _py_float_roundtrip(value: float) -> str:
    """Render a float as a Python literal that preserves its IEEE-754 value."""
    return repr(float(value))


def _py_bias_field_sweep_samples_literal(samples: Sequence[Sequence[float]]) -> str:
    return "[" + ", ".join(
        "(" + ", ".join(repr(float(component)) for component in sample) + ")"
        for sample in samples
    ) + "]"


def _py_sampling_period(value: SamplingPeriod) -> str:
    return _py_repr("auto") if value == "auto" else _py_number(value)


def _py_literal(value: object) -> str:
    if isinstance(value, bool):
        return "True" if value else "False"
    if isinstance(value, (int, float)):
        return _py_number(float(value))
    if isinstance(value, str):
        return _py_repr(value)
    if isinstance(value, tuple):
        return (
            "("
            + ", ".join(_py_literal(item) for item in value)
            + ("," if len(value) == 1 else "")
            + ")"
        )
    if isinstance(value, list):
        return "[" + ", ".join(_py_literal(item) for item in value) + "]"
    if isinstance(value, dict):
        items = ", ".join(f"{_py_repr(str(key))}: {_py_literal(item)}" for key, item in sorted(value.items()))
        return "{" + items + "}"
    if value is None:
        return "None"
    raise ValueError(f"unsupported literal for canonical rewrite: {type(value).__name__}")


def _py_parameter_literal(value: object) -> str:
    """Render parameter IR with exact float repr for identity round-trips."""

    if isinstance(value, bool):
        return "True" if value else "False"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, str):
        return _py_repr(value)
    if isinstance(value, tuple):
        return "(" + ", ".join(_py_parameter_literal(item) for item in value) + ")"
    if isinstance(value, list):
        return "[" + ", ".join(_py_parameter_literal(item) for item in value) + "]"
    if isinstance(value, dict):
        items = ", ".join(
            f"{_py_repr(str(key))}: {_py_parameter_literal(item)}"
            for key, item in sorted(value.items())
        )
        return "{" + items + "}"
    if value is None:
        return "None"
    raise ValueError(
        f"unsupported literal for parameter rewrite: {type(value).__name__}"
    )


def _spin_wave_bc_payload(value: object) -> str | dict[str, object]:
    if hasattr(value, "to_ir"):
        value = value.to_ir()
    if isinstance(value, str):
        return value
    if isinstance(value, dict):
        return dict(value)
    raise ValueError(f"unsupported spin-wave boundary condition: {type(value).__name__}")


def _spin_wave_bc_kind(value: object) -> str:
    payload = _spin_wave_bc_payload(value)
    if isinstance(payload, str):
        return payload
    return str(payload.get("kind", ""))


def _spin_wave_bc_config(value: object) -> dict[str, object] | None:
    payload = _spin_wave_bc_payload(value)
    if isinstance(payload, dict):
        return payload
    return None


def _render_spin_wave_bc_expr(value: object) -> str:
    payload = _spin_wave_bc_payload(value)
    if isinstance(payload, str):
        return _py_repr(payload)
    pair_ids = payload.get("pair_ids")
    if payload.get("kind") == "periodic" and isinstance(pair_ids, list):
        return f"fm.PeriodicBC({_py_literal(pair_ids)})"
    if payload.get("kind") == "floquet" and isinstance(pair_ids, list):
        args = [_py_literal(pair_ids)]
        phase_convention = payload.get("phase_convention")
        if phase_convention not in {None, "exp_minus_i_k_dot_delta_r"}:
            args.append(f"phase_convention={_py_repr(str(phase_convention))}")
        return f"fm.FloquetBC({', '.join(args)})"
    return _py_literal(payload)


_DEFAULT_TEXTURE_MAPPING = {
    "space": "object",
    "projection": "object_local",
    "clamp_mode": "none",
}

_DEFAULT_TEXTURE_TRANSFORM = {
    "translation": [0.0, 0.0, 0.0],
    "rotation_quat": [0.0, 0.0, 0.0, 1.0],
    "scale": [1.0, 1.0, 1.0],
    "pivot": [0.0, 0.0, 0.0],
    "rotate_vectors": True,
}

_DEFAULT_TEXTURE_PREVIEW_PROXY = {
    "uniform": "none",
    "random": "none",
    "random_seeded": "none",
    "vortex": "disc",
    "antivortex": "disc",
    "vortex_wall": "box",
    "bloch_skyrmion": "disc",
    "neel_skyrmion": "disc",
    "antiskyrmion": "disc",
    "skyrmionium": "disc",
    "bimeron": "disc",
    "hopfion": "sphere",
    "hopfion_compact_support": "torus",
    "domain_wall": "box",
    "two_domain": "box",
    "helical": "box",
    "conical": "box",
    "skyrmion_lattice": "disc",
    "spiral": "box",
    "bloch_point": "sphere",
    "artificial_spin_ice": "box",
}


def _render_vector_literal(values: Sequence[object]) -> str:
    return f"({', '.join(_py_number(float(value)) for value in values)})"


def _render_texture_factory_call(
    preset_kind: str,
    params: Mapping[str, object],
) -> str | None:
    if preset_kind == "uniform":
        direction = params.get("direction")
        if isinstance(direction, list) and len(direction) == 3:
            return f"fm.texture.uniform{_render_vector_literal(direction)}"
        return "fm.texture.uniform((1.0, 0.0, 0.0))"
    if preset_kind in {"random", "random_seeded"}:
        seed = params.get("seed")
        return f"fm.texture.random(seed={int(str(seed)) if seed is not None else 1})"
    if preset_kind in {"vortex", "antivortex"}:
        kwargs = [
            f"circulation={int(str(params.get('circulation', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', 1)))}",
        ]
        if params.get("core_radius") is not None:
            kwargs.append(f"core_radius={_py_number(float(params['core_radius']))}")
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.{preset_kind}({', '.join(kwargs)})"
    if preset_kind in {"bloch_skyrmion", "neel_skyrmion"}:
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.{preset_kind}({', '.join(kwargs)})"
    if preset_kind == "bimeron":
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"vorticity={int(str(params.get('vorticity', 1)))}",
            f"helicity_rad={_py_number(float(params.get('helicity_rad', 0.0)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.bimeron({', '.join(kwargs)})"
    if preset_kind == "domain_wall":
        width = params.get("width")
        if width is None:
            return None
        kwargs = [
            f"width={_py_number(float(width))}",
            f"kind={_py_repr(str(params.get('kind', 'neel')))}",
            f"center_offset={_py_number(float(params.get('center_offset', 0.0)))}",
            f"normal_axis={_py_repr(str(params.get('normal_axis', 'x')))}",
        ]
        left = params.get("left")
        right = params.get("right")
        if isinstance(left, list) and len(left) == 3:
            kwargs.append(f"left={_render_vector_literal(left)}")
        if isinstance(right, list) and len(right) == 3:
            kwargs.append(f"right={_render_vector_literal(right)}")
        wall_direction = params.get("wall_center_direction")
        if isinstance(wall_direction, list) and len(wall_direction) == 3:
            kwargs.append(f"wall_center_direction={_render_vector_literal(wall_direction)}")
        return f"fm.texture.domain_wall({', '.join(kwargs)})"
    if preset_kind == "two_domain":
        left = params.get("left")
        right = params.get("right")
        wall = params.get("wall")
        if not (
            isinstance(left, list) and len(left) == 3
            and isinstance(right, list) and len(right) == 3
            and isinstance(wall, list) and len(wall) == 3
        ):
            return None
        kwargs = [
            f"left={_render_vector_literal(left)}",
            f"right={_render_vector_literal(right)}",
            f"wall={_render_vector_literal(wall)}",
            f"normal_axis={_py_repr(str(params.get('normal_axis', 'x')))}",
        ]
        sharp = params.get("sharp")
        wall_width = params.get("wall_width")
        if sharp is not None:
            kwargs.append(f"sharp={_py_literal(sharp)}")
        elif wall_width is not None:
            kwargs.append("sharp=False")
        if wall_width is not None:
            kwargs.append(f"wall_width={_py_number(float(wall_width))}")
        return f"fm.texture.two_domain({', '.join(kwargs)})"
    if preset_kind == "helical":
        wavevector = params.get("wavevector")
        if not (isinstance(wavevector, list) and len(wavevector) == 3):
            return None
        kwargs = [f"wavevector={_render_vector_literal(wavevector)}"]
        for key, default in (("e1", [1.0, 0.0, 0.0]), ("e2", [0.0, 1.0, 0.0])):
            value = params.get(key)
            if isinstance(value, list) and len(value) == 3 and value != default:
                kwargs.append(f"{key}={_render_vector_literal(value)}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={_py_number(float(params['phase_rad']))}")
        return f"fm.texture.helical({', '.join(kwargs)})"
    if preset_kind == "conical":
        wavevector = params.get("wavevector")
        if not (isinstance(wavevector, list) and len(wavevector) == 3):
            return None
        kwargs = [f"wavevector={_render_vector_literal(wavevector)}"]
        cone_axis = params.get("cone_axis")
        if isinstance(cone_axis, list) and len(cone_axis) == 3 and cone_axis != [0.0, 0.0, 1.0]:
            kwargs.append(f"cone_axis={_render_vector_literal(cone_axis)}")
        if params.get("cone_angle_rad") not in {None, 0.7853981633974483}:
            kwargs.append(f"cone_angle_rad={_py_number(float(params['cone_angle_rad']))}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={_py_number(float(params['phase_rad']))}")
        return f"fm.texture.conical({', '.join(kwargs)})"
    if preset_kind == "antiskyrmion":
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.antiskyrmion({', '.join(kwargs)})"
    if preset_kind == "skyrmionium":
        inner_radius = params.get("inner_radius")
        outer_radius = params.get("outer_radius")
        wall_width = params.get("wall_width")
        if inner_radius is None or outer_radius is None or wall_width is None:
            return None
        kwargs = [
            f"inner_radius={_py_number(float(inner_radius))}",
            f"outer_radius={_py_number(float(outer_radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"kind={_py_repr(str(params.get('kind', 'neel')))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.skyrmionium({', '.join(kwargs)})"
    if preset_kind == "vortex_wall":
        wall_half_width = params.get("wall_half_width")
        if wall_half_width is None:
            return None
        kwargs = [
            f"wall_half_width={_py_number(float(wall_half_width))}",
            f"left_mx={_py_number(float(params.get('left_mx', 1.0)))}",
            f"right_mx={_py_number(float(params.get('right_mx', -1.0)))}",
        ]
        if params.get("circulation") is not None:
            kwargs.append(f"circulation={int(str(params['circulation']))}")
        kwargs.append(f"core_polarity={int(str(params.get('core_polarity', 1)))}")
        kwargs.append(f"core_radius={_py_number(float(params.get('core_radius', 1.0e-9)))}")
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.vortex_wall({', '.join(kwargs)})"
    if preset_kind == "hopfion":
        radius = params.get("radius")
        if radius is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"hopf_charge={int(str(params.get('hopf_charge', 1)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
            f"axial_scale={_py_number(float(params.get('axial_scale', 1.0)))}",
            f"phase_rad={_py_number(float(params.get('phase_rad', 0.0)))}",
        ]
        return f"fm.texture.hopfion({', '.join(kwargs)})"
    if preset_kind == "hopfion_compact_support":
        major_radius = params.get("major_radius")
        minor_radius = params.get("minor_radius")
        if major_radius is None or minor_radius is None:
            return None
        kwargs = [
            f"major_radius={_py_number(float(major_radius))}",
            f"minor_radius={_py_number(float(minor_radius))}",
        ]
        return f"fm.texture.hopfion_compact_support({', '.join(kwargs)})"
    if preset_kind == "skyrmion_lattice":
        lattice_constant = params.get("lattice_constant")
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if lattice_constant is None or radius is None or wall_width is None:
            return None
        kwargs = [
            f"lattice_constant={_py_number(float(lattice_constant))}",
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"lattice={_py_repr(str(params.get('lattice', 'hexagonal')))}",
            f"kind={_py_repr(str(params.get('kind', 'bloch')))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.skyrmion_lattice({', '.join(kwargs)})"
    if preset_kind == "spiral":
        wavelength = params.get("wavelength")
        if wavelength is None:
            return None
        kwargs = [
            f"wavelength={_py_number(float(wavelength))}",
            f"spiral_kind={_py_repr(str(params.get('spiral_kind', 'cycloidal')))}",
        ]
        propagation_axis = params.get("propagation_axis")
        if isinstance(propagation_axis, list) and len(propagation_axis) == 3:
            kwargs.append(f"propagation_axis={_render_vector_literal(propagation_axis)}")
        spin_plane_normal = params.get("spin_plane_normal")
        if isinstance(spin_plane_normal, list) and len(spin_plane_normal) == 3:
            kwargs.append(f"spin_plane_normal={_render_vector_literal(spin_plane_normal)}")
        kwargs.append(f"chirality={int(str(params.get('chirality', 1)))}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={_py_number(float(params['phase_rad']))}")
        return f"fm.texture.spiral({', '.join(kwargs)})"
    if preset_kind == "bloch_point":
        kwargs = [
            f"bp_kind={_py_repr(str(params.get('bp_kind', 'circulating')))}",
            f"polarity={int(str(params.get('polarity', 1)))}",
            f"twist_rad={_py_number(float(params.get('twist_rad', math.pi / 2.0)))}",
            f"core_radius={_py_number(float(params.get('core_radius', 1.0e-9)))}",
        ]
        return f"fm.texture.bloch_point({', '.join(kwargs)})"
    if preset_kind == "artificial_spin_ice":
        pitch = params.get("pitch")
        if pitch is None:
            return None
        kwargs = [
            f"pitch={_py_number(float(pitch))}",
            f"lattice={_py_repr(str(params.get('lattice', 'square')))}",
            f"vertex_state={_py_repr(str(params.get('vertex_state', 'type_i_ground')))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.artificial_spin_ice({', '.join(kwargs)})"
    return None


def _quat_to_euler_xyz_deg_exact(quat: Sequence[object]) -> tuple[float, float, float] | None:
    if len(quat) != 4:
        return None
    qx, qy, qz, qw = (float(quat[0]), float(quat[1]), float(quat[2]), float(quat[3]))
    norm = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if not math.isfinite(norm) or norm <= 1e-14:
        return None
    qx, qy, qz, qw = qx / norm, qy / norm, qz / norm, qw / norm
    sinp = 2.0 * (qw * qy - qz * qx)
    sinp_clamped = max(-1.0, min(1.0, sinp))
    ry = math.asin(sinp_clamped)
    if abs(abs(sinp_clamped) - 1.0) < 1e-9:
        rx = 0.0
        rz = math.atan2(-2.0 * (qx * qy - qw * qz), 1.0 - 2.0 * (qx * qx + qz * qz))
    else:
        rx = math.atan2(2.0 * (qw * qx + qy * qz), 1.0 - 2.0 * (qx * qx + qy * qy))
        rz = math.atan2(2.0 * (qw * qz + qx * qy), 1.0 - 2.0 * (qy * qy + qz * qz))
    # Verify exact roundtrip under extrinsic XYZ (q = qz * qy * qx)
    cx, sx = math.cos(0.5 * rx), math.sin(0.5 * rx)
    cy, sy = math.cos(0.5 * ry), math.sin(0.5 * ry)
    cz, sz = math.cos(0.5 * rz), math.sin(0.5 * rz)
    rqx = sx * cy * cz - cx * sy * sz
    rqy = cx * sy * cz + sx * cy * sz
    rqz = cx * cy * sz - sx * sy * cz
    rqw = cx * cy * cz + sx * sy * sz
    dot_q = abs(qx * rqx + qy * rqy + qz * rqz + qw * rqw)
    if dot_q < 1.0 - 1e-11:
        return None
    return (math.degrees(rx), math.degrees(ry), math.degrees(rz))


def _render_preset_texture_expr(
    preset_kind: str,
    params: Mapping[str, object],
    *,
    mapping: Mapping[str, object] | None = None,
    transform: Mapping[str, object] | None = None,
    preset_version: int = 2,
    ui_label: str | None = None,
    preview_proxy: str | None = None,
) -> str:
    normalized_mapping: dict[str, Any] = {
        "space": str((mapping or {}).get("space", "object")),
        "projection": str((mapping or {}).get("projection", "object_local")),
        "clamp_mode": str((mapping or {}).get("clamp_mode", "none")),
    }
    if mapping and mapping.get("tile_period") is not None:
        normalized_mapping["tile_period"] = [float(v) for v in mapping["tile_period"]]
    if mapping and mapping.get("background_vector") is not None:
        normalized_mapping["background_vector"] = [float(v) for v in mapping["background_vector"]]
    if mapping and mapping.get("axis_extent_mode") is not None:
        extent_mode = str(mapping["axis_extent_mode"]).strip().lower()
        if extent_mode and extent_mode != "uniform":
            normalized_mapping["axis_extent_mode"] = extent_mode
    if mapping and mapping.get("axis_thickness_m") is not None:
        normalized_mapping["axis_thickness_m"] = float(mapping["axis_thickness_m"])

    normalized_transform = {
        "translation": [float(v) for v in (transform or {}).get("translation", (0.0, 0.0, 0.0))],
        "rotation_quat": [float(v) for v in (transform or {}).get("rotation_quat", (0.0, 0.0, 0.0, 1.0))],
        "scale": [float(v) for v in (transform or {}).get("scale", (1.0, 1.0, 1.0))],
        "pivot": [float(v) for v in (transform or {}).get("pivot", (0.0, 0.0, 0.0))],
        "rotate_vectors": bool((transform or {}).get("rotate_vectors", True)),
    }
    factory_expr = _render_texture_factory_call(preset_kind, params)
    if (
        factory_expr is not None
        and preset_version == 2
        and ui_label is None
        and normalized_transform["rotate_vectors"] is True
        and preview_proxy in {None, _DEFAULT_TEXTURE_PREVIEW_PROXY.get(preset_kind)}
    ):
        euler_deg = _quat_to_euler_xyz_deg_exact(normalized_transform["rotation_quat"])
        if euler_deg is not None:
            expr = factory_expr
            tx, ty, tz = normalized_transform["translation"]
            if any(abs(v) > 1e-18 for v in (tx, ty, tz)):
                expr += f".translate({_py_number(tx)}, {_py_number(ty)}, {_py_number(tz)})"
            rx_deg, ry_deg, rz_deg = euler_deg
            if abs(rx_deg) > 1e-9:
                expr += f".rotate_x_deg({_py_number(rx_deg)})"
            if abs(ry_deg) > 1e-9:
                expr += f".rotate_y_deg({_py_number(ry_deg)})"
            if abs(rz_deg) > 1e-9:
                expr += f".rotate_z_deg({_py_number(rz_deg)})"
            sx, sy, sz = normalized_transform["scale"]
            if any(abs(v - 1.0) > 1e-12 for v in (sx, sy, sz)):
                expr += f".scale({_py_number(sx)}, {_py_number(sy)}, {_py_number(sz)})"
            px, py, pz = normalized_transform["pivot"]
            if any(abs(v) > 1e-18 for v in (px, py, pz)):
                expr += f".with_pivot({_render_vector_literal((px, py, pz))})"
            mapping_kwargs: list[str] = []
            if normalized_mapping["space"] != "object":
                mapping_kwargs.append(f"space={_py_repr(normalized_mapping['space'])}")
            if normalized_mapping["projection"] != "object_local":
                mapping_kwargs.append(f"projection={_py_repr(normalized_mapping['projection'])}")
            if normalized_mapping["clamp_mode"] != "none":
                mapping_kwargs.append(f"clamp_mode={_py_repr(normalized_mapping['clamp_mode'])}")
            if "tile_period" in normalized_mapping:
                mapping_kwargs.append(
                    f"tile_period={_render_vector_literal(normalized_mapping['tile_period'])}"
                )
            if "background_vector" in normalized_mapping:
                mapping_kwargs.append(
                    f"background_vector={_render_vector_literal(normalized_mapping['background_vector'])}"
                )
            if "axis_extent_mode" in normalized_mapping:
                mapping_kwargs.append(
                    f"axis_extent_mode={_py_repr(normalized_mapping['axis_extent_mode'])}"
                )
            if "axis_thickness_m" in normalized_mapping:
                mapping_kwargs.append(
                    f"axis_thickness_m={_py_number(normalized_mapping['axis_thickness_m'])}"
                )
            if mapping_kwargs:
                expr += f".with_mapping({', '.join(mapping_kwargs)})"
            return expr

    mapping_parts = [
        f"space={_py_repr(normalized_mapping['space'])}",
        f"projection={_py_repr(normalized_mapping['projection'])}",
        f"clamp_mode={_py_repr(normalized_mapping['clamp_mode'])}",
    ]
    if "tile_period" in normalized_mapping:
        mapping_parts.append(
            f"tile_period={_render_vector_literal(normalized_mapping['tile_period'])}"
        )
    if "background_vector" in normalized_mapping:
        mapping_parts.append(
            f"background_vector={_render_vector_literal(normalized_mapping['background_vector'])}"
        )
    if "axis_extent_mode" in normalized_mapping:
        mapping_parts.append(
            f"axis_extent_mode={_py_repr(normalized_mapping['axis_extent_mode'])}"
        )
    if "axis_thickness_m" in normalized_mapping:
        mapping_parts.append(
            f"axis_thickness_m={_py_number(normalized_mapping['axis_thickness_m'])}"
        )
    mapping_expr = f"fm.TextureMapping({', '.join(mapping_parts)})"

    transform_parts = [
        f"translation={_py_literal(tuple(normalized_transform['translation']))}",
        f"rotation_quat={_py_literal(tuple(normalized_transform['rotation_quat']))}",
        f"scale={_py_literal(tuple(normalized_transform['scale']))}",
        f"pivot={_py_literal(tuple(normalized_transform['pivot']))}",
    ]
    if normalized_transform["rotate_vectors"] is False:
        transform_parts.append("rotate_vectors=False")
    transform_expr = f"fm.TextureTransform3D({', '.join(transform_parts)})"
    return (
        "fm.PresetTexture("
        f"preset_version={preset_version}, "
        f"preset_kind={_py_repr(preset_kind)}, "
        f"params={_py_literal(dict(params))}, "
        f"mapping={mapping_expr}, "
        f"transform={transform_expr}, "
        f"ui_label={_py_repr(ui_label) if ui_label is not None else 'None'}, "
        f"preview_proxy={_py_repr(preview_proxy) if preview_proxy is not None else 'None'})"
    )


def _validate_stage_compatibility(
    stages: Sequence[LoadedStage], *, base_field: list[float] | None,
    explicit_field_override: bool,
) -> None:
    solver_stages = [stage for stage in stages if stage.action is None]
    if len(solver_stages) <= 1:
        return
    if not explicit_field_override and any(
        not _has_captured_uniform_field(stage) and _problem_external_field(stage.problem) != base_field
        for stage in solver_stages
    ):
        raise ValueError("canonical rewrite supports stage-local external fields only for Run or Relax")
    baseline = _stage_signature(solver_stages[0].problem, ignore_uniform_field=True)
    for stage in solver_stages[1:]:
        signature = _stage_signature(stage.problem, ignore_uniform_field=True)
        if stage.magnetization_assignments:
            names = {
                magnet.object_id or magnet.name: magnet.name for magnet in stage.problem.magnets
            }
            magnetization_by_name = {
                names[assignment.object_id]: (
                    assignment.initializer or UniformMagnetization((1, 0, 0))
                ).to_ir()
                for assignment in stage.magnetization_assignments
                if assignment.region_id is None
            }
            baseline = {
                **baseline,
                "magnets": [
                    {**magnet, "initial_magnetization": magnetization_by_name[magnet["name"]]}
                    if magnet["name"] in magnetization_by_name else magnet
                    for magnet in cast(list[dict[str, object]], baseline["magnets"])
                ],
            }
        if signature != baseline:
            raise ValueError(
                "canonical rewrite does not yet support stage-local geometry or material mutations"
            )


def _stage_signature(problem: Problem, *, ignore_uniform_field: bool = False) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    elasticity_by_object = {
        module.object_id: module.elasticity
        for module in problem.elasticity_modules
    }
    return {
        "name": problem.name,
        "runtime": problem.runtime.to_runtime_metadata(),
        "geometries": [
            *[_geometry_signature(magnet.geometry) for magnet in problem.magnets],
            *[_geometry_signature(geometry) for geometry in problem.auxiliary_geometries],
        ],
        "auxiliary_geometry_roles": dict(problem.auxiliary_geometry_roles),
        "auxiliary_geometry_names": dict(problem.auxiliary_geometry_names),
        "auxiliary_geometry_object_ids": {
            name: problem.auxiliary_geometry_object_ids.get(name, name)
            for name in problem.auxiliary_geometry_roles
        },
        "materials": [_material_signature(magnet) for magnet in problem.magnets],
        "magnets": [
            {
                "name": magnet.name,
                "geometry": magnet.geometry.geometry_name,
                "initial_magnetization": magnet.m0.to_ir() if magnet.m0 is not None else None,
            }
            for magnet in problem.magnets
        ],
        "energy_terms": [
            term.to_ir()
            for term in problem.energy
            if not (ignore_uniform_field and isinstance(term, Zeeman))
        ],
        "current_modules": _stage_current_module_signatures(problem),
        "spin_torque_modules": [module.to_ir_module() for module in problem.spin_torques],
        "elasticity_modules": [module.to_ir() for module in problem.elasticity_modules],
        "magnetoelastic_modules": [
            module.to_ir(elasticity=elasticity_by_object.get(module.object_id))
            for module in problem.magnetoelastic_modules
        ],
        "acoustic_drives": [drive.to_ir() for drive in problem.acoustic_drives],
        "mechanical_bcs": [bc.to_ir() for bc in problem.mechanical_bcs],
        "excitation_analysis": problem.excitation_analysis.to_ir()
        if problem.excitation_analysis is not None
        else None,
        "discretization": problem.discretization.to_ir() if problem.discretization else None,
        "mesh_workflow": runtime_metadata.get("mesh_workflow"),
        "output_storage": runtime_metadata.get("output_storage"),
        "domain_frame": runtime_metadata.get("domain_frame"),
        "study_universe": runtime_metadata.get("study_universe"),
    }


def _stage_current_module_signatures(problem: Problem) -> list[dict[str, object]]:
    """Compare transport structure while ignoring declared stage drive values.

    ``study.stages.set_transport_current`` is an explicit workflow action.  Its
    boundary values therefore belong to the stage action stream, not to the
    immutable geometry/material signature used by canonical script rewriting.
    """
    signatures: list[dict[str, object]] = []
    for module in problem.current_modules:
        payload = copy.deepcopy(module.to_ir())
        if payload.get("model") in {"ohmic_poisson", "magnetoresistive_poisson"}:
            boundaries = payload.get("boundaries")
            if isinstance(boundaries, list):
                for boundary in boundaries:
                    if isinstance(boundary, dict) and "outward_current_density_Apm2" in boundary:
                        boundary["outward_current_density_Apm2"] = "<stage-current>"
        signatures.append(payload)
    return signatures


def _geometry_signature(geometry: object) -> dict[str, object]:
    if hasattr(geometry, "to_ir"):
        return geometry.to_ir()
    raise ValueError(f"unsupported geometry signature kind: {type(geometry).__name__}")


def _material_signature(magnet) -> dict[str, object]:
    material = dict(magnet.material.to_ir())
    # Flat relax stages temporarily rewrite damping to the relaxation alpha, but
    # the canonical script still expresses that as fm.relax(...), not as a
    # stage-local material mutation. Ignore alpha here so ordinary relax->run
    # sequences remain rewriteable.
    material.pop("damping", None)
    return material


def _relativize_path(path_value: str, source_root: Path) -> str:
    path = Path(path_value)
    if not path.is_absolute():
        return path_value
    try:
        return str(path.relative_to(source_root))
    except ValueError:
        return path_value


def _validate_energy_terms(
    problem: Problem,
    *,
    overrides: Mapping[str, object] | None = None,
) -> None:
    exchange_count = 0
    demag_count = 0
    zeeman_count = 0
    conventional_dmi_count = 0
    rotated_dmi_count = 0
    rotated_override_present = overrides is not None and "rotated_interfacial_dmi" in overrides
    material_dind_present = False
    material_dbulk_present = False
    material_dmi_field_present = False
    for magnet in problem.magnets:
        material = magnet.material
        material_dind_present |= material.Dind is not None
        material_dbulk_present |= material.Dbulk is not None
        material_dmi_field_present |= (
            (material.Dind_field is not None and len(material.Dind_field) > 0)
            or (material.Dbulk_field is not None and len(material.Dbulk_field) > 0)
        )
    if material_dmi_field_present:
        raise ValueError(
            "canonical flat-script rewrite does not support spatial material DMI fields"
        )
    for term in problem.energy:
        if isinstance(term, Exchange):
            exchange_count += 1
            continue
        if isinstance(term, Zeeman):
            zeeman_count += 1
            continue
        if isinstance(term, InterfacialDMI):
            # Presence is part of the IR contract even when D=0.  Keep the
            # authored no-op, but reject a channel combination that the
            # planner would reject after this script is serialized.
            conventional_dmi_count += 1
            continue
        if isinstance(term, RotatedInterfacialDMI):
            # A rotated-DMI override replaces the authored term during
            # canonical rendering, so validate the effective term set rather
            # than counting the shadowed base value as well.
            if rotated_override_present:
                continue
            rotated_dmi_count += 1
            continue
        if isinstance(term, Demag):
            demag_count += 1
            if term.realization not in {
                None,
                "auto",
                "poisson_dirichlet",
                "poisson_robin",
                # Legacy aliases still accepted by Demag class:
                "poisson_airbox",
                "airbox_dirichlet",
                "airbox_robin",
            }:
                raise ValueError(
                    "canonical flat-script rewrite does not yet support explicit demag realizations"
                )
            continue
        if isinstance(term, BulkDMI):
            conventional_dmi_count += 1
            continue
        if isinstance(term, (OerstedCylinder, OerstedField, Magnetoelastic, UniaxialAnisotropy, CubicAnisotropy, ThermalNoise)):
            continue
        raise ValueError(
            f"canonical flat-script rewrite does not yet support energy term {type(term).__name__}"
        )
    if rotated_override_present:
        override_d = _number_or_none(overrides.get("rotated_interfacial_dmi"))
        if override_d is not None:
            rotated_dmi_count += 1
        effective_rotated_dmi_present = override_d is not None
    else:
        effective_rotated_dmi_present = rotated_dmi_count > 0
    if (material_dind_present or material_dbulk_present) and effective_rotated_dmi_present:
        raise ValueError(
            "canonical flat-script rewrite does not support mixed conventional and rotated DMI terms"
        )
    explicit_interfacial_terms = [
        term for term in problem.energy if isinstance(term, InterfacialDMI)
    ]
    explicit_bulk_terms = [term for term in problem.energy if isinstance(term, BulkDMI)]
    if (
        material_dind_present
        and explicit_interfacial_terms
        and not _material_dmi_mirror_matches(
            problem,
            parameter="Dind",
            explicit_value=explicit_interfacial_terms[0].D,
        )
    ):
        raise ValueError(
            "canonical flat-script rewrite does not support combining explicit and material interfacial DMI"
        )
    if (
        material_dbulk_present
        and explicit_bulk_terms
        and not _material_dmi_mirror_matches(
            problem,
            parameter="Dbulk",
            explicit_value=explicit_bulk_terms[0].D,
        )
    ):
        raise ValueError(
            "canonical flat-script rewrite does not support combining explicit and material bulk DMI"
        )
    if exchange_count > 1 or demag_count > 1:
        raise ValueError(
            "canonical flat-script rewrite currently supports at most one exchange term and one demag term"
        )
    if conventional_dmi_count and rotated_dmi_count:
        raise ValueError(
            "canonical flat-script rewrite does not support mixed conventional and rotated DMI terms"
        )
    if zeeman_count > 1 or conventional_dmi_count + rotated_dmi_count > 1:
        raise ValueError(
            "canonical flat-script rewrite does not yet support multiple Zeeman or DMI terms"
        )


def _render_equilibrium_mechanics_expr(raw: Mapping[str, object]) -> str:
    parts = [f"u0_tensor_id={_py_repr(str(raw['u0_tensor_id']))}"]
    if raw.get("eps0_tensor_id") is not None:
        parts.append(f"eps0_tensor_id={_py_repr(str(raw['eps0_tensor_id']))}")
    if raw.get("elastic_residual_norm") is not None:
        parts.append(
            f"elastic_residual_norm={_py_float_roundtrip(float(raw['elastic_residual_norm']))}"
        )
    if raw.get("u0_sha256") is not None:
        parts.append(f"u0_sha256={_py_repr(str(raw['u0_sha256']))}")
    return f"fm.EquilibriumMechanicalState({', '.join(parts)})"


def _render_time_envelope_expr(raw: Mapping[str, object]) -> str:
    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "constant":
        return f"fm.ConstantEnvelope(value={_py_float_roundtrip(float(raw['value']))})"
    if kind == "sinusoidal":
        return (
            "fm.SinusoidalEnvelope("
            f"amplitude={_py_float_roundtrip(float(raw['amplitude']))}, "
            f"frequency_hz={_py_float_roundtrip(float(raw['frequency_hz']))}, "
            f"phase_rad={_py_float_roundtrip(float(raw.get('phase_rad', 0.0)))}, "
            f"offset={_py_float_roundtrip(float(raw.get('offset', 0.0)))})"
        )
    if kind == "pulse":
        return (
            "fm.PulseEnvelope("
            f"amplitude={_py_float_roundtrip(float(raw['amplitude']))}, "
            f"t_on_s={_py_float_roundtrip(float(raw['t_on_s']))}, "
            f"t_off_s={_py_float_roundtrip(float(raw['t_off_s']))})"
        )
    if kind == "piecewise_linear":
        pts = raw.get("points") or []
        rendered_pts = ", ".join(
            f"fm.TimeEnvelopePoint(time_s={_py_float_roundtrip(float(pt['time_s']))}, "
            f"value={_py_float_roundtrip(float(pt['value']))})"
            for pt in pts
            if isinstance(pt, Mapping)
        )
        return f"fm.PiecewiseLinearEnvelope([{rendered_pts}])"
    if kind == "sinc":
        return (
            "fm.SincEnvelope("
            f"amplitude={_py_float_roundtrip(float(raw['amplitude']))}, "
            f"center_s={_py_float_roundtrip(float(raw.get('center_s', 0.0)))}, "
            f"bandwidth_hz={_py_float_roundtrip(float(raw['bandwidth_hz']))}, "
            f"offset={_py_float_roundtrip(float(raw.get('offset', 0.0)))})"
        )
    if kind == "tabulated":
        parts = [
            f"artifact_ref={_py_repr(str(raw['artifact_ref']))}",
            f"interpolation={_py_repr(str(raw.get('interpolation', 'linear')))}",
            f"extrapolation={_py_repr(str(raw.get('extrapolation', 'error')))}",
        ]
        if raw.get("bandwidth_hz") is not None:
            parts.append(f"bandwidth_hz={_py_float_roundtrip(float(raw['bandwidth_hz']))}")
        return f"fm.TabulatedEnvelope({', '.join(parts)})"
    raise ValueError(f"unsupported time envelope kind {kind!r} in canonical export")


def _render_spatial_absorbing_layer_single_expr(raw: Mapping[str, object]) -> str:
    layer = SpatialAbsorbingLayer.from_ir(raw)
    args = layer.to_ir()
    geometry = dict(args.pop("geometry"))  # type: ignore[arg-type]
    geom_kind = str(geometry.pop("kind"))

    def _exact_val(v: object) -> str:
        if isinstance(v, float) and not isinstance(v, bool):
            return _py_float_roundtrip(v)
        if isinstance(v, list):
            return "[" + ", ".join(_exact_val(item) for item in v) + "]"
        return _py_literal(v)

    geometry_args = ", ".join(f"{key}={_exact_val(value)}" for key, value in geometry.items())
    parts = [f"{key}={_exact_val(value)}" for key, value in args.items()]
    parts.append(f"geometry=fm.AbsorbingGeometry.{geom_kind}({geometry_args})")
    return f"fm.SpatialAbsorbingLayer({', '.join(parts)})"


def _render_mechanical_damping_expr(raw: Mapping[str, object] | None) -> str | None:
    if raw is None:
        return None
    kind = str(raw.get("kind") or "none").strip().lower()
    if kind == "none":
        return None
    if kind == "mass_proportional":
        return (
            "fm.MassProportionalDamping("
            f"eta_m_per_s={_py_float_roundtrip(float(raw['eta_m_per_s']))})"
        )
    if kind == "kelvin_voigt":
        visc = ", ".join(_py_float_roundtrip(float(v)) for v in raw["viscosity_voigt_pa_s"])  # type: ignore[index]
        return f"fm.KelvinVoigtDamping(viscosity_voigt_pa_s=[{visc}])"
    if kind == "rayleigh":
        return (
            "fm.RayleighDamping("
            f"alpha_r_per_s={_py_float_roundtrip(float(raw['alpha_r_per_s']))}, "
            f"beta_r_s={_py_float_roundtrip(float(raw['beta_r_s']))})"
        )
    if kind == "combined":
        visc = ", ".join(_py_float_roundtrip(float(v)) for v in raw["viscosity_voigt_pa_s"])  # type: ignore[index]
        return (
            "fm.CombinedMechanicalDamping("
            f"eta_m_per_s={_py_float_roundtrip(float(raw['eta_m_per_s']))}, "
            f"viscosity_voigt_pa_s=[{visc}])"
        )
    raise ValueError(f"unsupported mechanical damping kind {kind!r} in canonical export")


def _render_elasticity_expr(payload: Mapping[str, object]) -> str:
    stiffness = _normalize_mapping(payload.get("stiffness"))
    raw_sym = str(stiffness.get("symmetry") or "").strip().lower()
    sym_map = {
        "isotropic": "isotropic",
        "cubic": "cubic",
        "hexagonal": "hexagonal",
        "trigonal3m": "trigonal_3m",
        "trigonal_3m": "trigonal_3m",
        "tetragonal4mmm": "tetragonal_4mmm",
        "tetragonal_4mmm": "tetragonal_4mmm",
        "orthorhombic": "orthorhombic",
        "anisotropic_voigt21": "anisotropic",
        "anisotropic": "anisotropic",
    }
    sym = sym_map.get(raw_sym)
    if sym is None:
        raise ValueError(f"unsupported stiffness symmetry {raw_sym!r} in canonical export")
    parts = [
        f"symmetry={_py_repr(sym)}",
        f"rho={_py_float_roundtrip(float(payload['density_kg_m3']))}",
    ]
    if sym == "isotropic":
        # Emit exact Lame constants (C12=lambda_pa, C44=mu_pa) so IEEE-754
        # (lambda_pa, mu_pa) round-trips bit-for-bit without (E, nu) drift.
        parts.append(f"C12={_py_float_roundtrip(float(stiffness['lambda_pa']))}")
        parts.append(f"C44={_py_float_roundtrip(float(stiffness['mu_pa']))}")
    elif sym == "cubic":
        for py_key, ir_key in (("C11", "c11_pa"), ("C12", "c12_pa"), ("C44", "c44_pa")):
            parts.append(f"{py_key}={_py_float_roundtrip(float(stiffness[ir_key]))}")
    elif sym == "hexagonal":
        for py_key, ir_key in (
            ("C11", "c11_pa"),
            ("C12", "c12_pa"),
            ("C13", "c13_pa"),
            ("C33", "c33_pa"),
            ("C44", "c44_pa"),
        ):
            parts.append(f"{py_key}={_py_float_roundtrip(float(stiffness[ir_key]))}")
    elif sym == "trigonal_3m":
        for py_key, ir_key in (
            ("C11", "c11_pa"),
            ("C12", "c12_pa"),
            ("C13", "c13_pa"),
            ("C14", "c14_pa"),
            ("C33", "c33_pa"),
            ("C44", "c44_pa"),
        ):
            parts.append(f"{py_key}={_py_float_roundtrip(float(stiffness[ir_key]))}")
    elif sym == "tetragonal_4mmm":
        for py_key, ir_key in (
            ("C11", "c11_pa"),
            ("C12", "c12_pa"),
            ("C13", "c13_pa"),
            ("C33", "c33_pa"),
            ("C44", "c44_pa"),
            ("C66", "c66_pa"),
        ):
            parts.append(f"{py_key}={_py_float_roundtrip(float(stiffness[ir_key]))}")
    elif sym == "orthorhombic":
        for py_key, ir_key in (
            ("C11", "c11_pa"),
            ("C12", "c12_pa"),
            ("C13", "c13_pa"),
            ("C22", "c22_pa"),
            ("C23", "c23_pa"),
            ("C33", "c33_pa"),
            ("C44", "c44_pa"),
            ("C55", "c55_pa"),
            ("C66", "c66_pa"),
        ):
            parts.append(f"{py_key}={_py_float_roundtrip(float(stiffness[ir_key]))}")
    elif sym == "anisotropic":
        vals = ", ".join(_py_float_roundtrip(float(v)) for v in stiffness["upper_triangle_pa"])  # type: ignore[index]
        parts.append(f"voigt_21=[{vals}]")

    rot = payload.get("crystal_rotation_so3")
    if isinstance(rot, Sequence) and len(rot) == 3:
        rows = ", ".join(
            "(" + ", ".join(_py_float_roundtrip(float(v)) for v in row) + ")"
            for row in rot
        )
        parts.append(f"crystal_axes=fm.CrystalOrientation.from_matrix(({rows}))")

    damping_expr = _render_mechanical_damping_expr(
        payload.get("damping") if isinstance(payload.get("damping"), Mapping) else None
    )
    if damping_expr is not None:
        parts.append(f"damping={damping_expr}")
    if payload.get("thermal_bath_enabled") is True:
        parts.append("thermal_bath=True")
    return f"fm.Elasticity({', '.join(parts)})"


def _render_magnetoelastic_expr(payload: Mapping[str, object]) -> str:
    law = _normalize_mapping(payload.get("law"))
    kind = str(law.get("kind") or "").strip().lower()
    parts = [f"kind={_py_repr(kind)}"]
    if law.get("name"):
        parts.append(f"name={_py_repr(str(law['name']))}")
    if kind == "cubic":
        parts.append(f"B1={_py_float_roundtrip(float(law['b1']))}")
        parts.append(f"B2={_py_float_roundtrip(float(law['b2']))}")
    elif kind == "isotropic":
        parts.append(f"lambda_s={_py_float_roundtrip(float(law['lambda_s']))}")
    elif kind == "hexagonal":
        parts.append(f"B1={_py_float_roundtrip(float(law['b1_pa']))}")
        parts.append(f"B2={_py_float_roundtrip(float(law['b2_pa']))}")
        parts.append(f"B3={_py_float_roundtrip(float(law['b3_pa']))}")
        parts.append(f"B4={_py_float_roundtrip(float(law['b4_pa']))}")
    else:
        raise ValueError(f"unsupported magnetoelastic law kind {kind!r} in canonical export")
    if payload.get("include_lattice_rotation", True) is False:
        parts.append("include_rotation=False")
    if payload.get("include_shape_rotation") is True:
        parts.append("include_shape_rotation=True")
    if payload.get("include_barnett_gyromagnetic") is True:
        parts.append("include_barnett_field=True")
    ref = str(payload.get("anisotropy_reference") or "stress_free")
    if ref != "stress_free":
        parts.append(f"anisotropy_reference={_py_repr(ref)}")
    return f"fm.MagnetoelasticCoupling({', '.join(parts)})"


def _render_vec3_exact(values: Sequence[object]) -> str:
    return (
        "("
        + ", ".join(_py_float_roundtrip(float(values[i])) for i in range(3))
        + ")"
    )


def _render_mechanics_payload_lines(
    *,
    elasticity_modules: Sequence[object],
    magnetoelastic_modules: Sequence[object],
    acoustic_drives: Sequence[object],
    mechanical_bcs: Sequence[object],
    vars_by_object_id: Mapping[str, str],
    magnet_vars_by_object_id: Mapping[str, str] | None = None,
) -> list[str]:
    lines: list[str] = []
    allowed_mel_vars = (
        magnet_vars_by_object_id if magnet_vars_by_object_id is not None else vars_by_object_id
    )
    for raw_mod in elasticity_modules:
        mod = _normalize_mapping(raw_mod)
        oid = str(mod.get("object_id") or "")
        var = vars_by_object_id.get(oid)
        if var is None:
            raise ValueError(
                f"elasticity module references unknown or non-mechanical object_id {oid!r} "
                "(only magnet and solid handles support elasticity)"
            )
        lines.append(f"{var}.elasticity = {_render_elasticity_expr(mod)}")
        abl = mod.get("absorbing_boundary")
        if isinstance(abl, Mapping):
            lines.append(
                f"{var}.elasticity.absorbing_boundary("
                f"{_render_spatial_absorbing_layer_single_expr(abl)})"
            )

    for raw_mel in magnetoelastic_modules:
        mel = _normalize_mapping(raw_mel)
        oid = str(mel.get("object_id") or "")
        var = allowed_mel_vars.get(oid)
        if var is None:
            raise ValueError(
                f"magnetoelastic module targets non-magnetic or unknown object_id {oid!r} "
                "(only magnet handles support magnetoelastic coupling)"
            )
        lines.append(f"{var}.magnetoelastic = {_render_magnetoelastic_expr(mel)}")

    for raw_bc in mechanical_bcs:
        bc = _normalize_mapping(raw_bc)
        kind = str(bc.get("kind") or "").strip().lower()
        if kind in {
            "clamped",
            "traction_free",
            "prescribed_displacement",
            "prescribed_traction",
            "roller_symmetry",
            "lysmer_kuhlemeyer",
        }:
            surface = str(bc.get("surface") or "")
            owner_var = None
            face_name = surface
            if ":" in surface:
                prefix, suffix = surface.split(":", 1)
                if prefix in vars_by_object_id:
                    owner_var = vars_by_object_id[prefix]
                    face_name = suffix
            if owner_var is not None:
                kwargs = [f"faces=({_py_repr(face_name)},)"]
                if kind == "prescribed_displacement":
                    kwargs.append(f"u={_render_vec3_exact(bc['u'])}")  # type: ignore[arg-type]
                elif kind == "prescribed_traction":
                    kwargs.append(f"t={_render_vec3_exact(bc['t'])}")  # type: ignore[arg-type]
                lines.append(f"{owner_var}.mechanical_bc.{kind}({', '.join(kwargs)})")
            else:
                bc_args = [_py_repr(kind), _py_repr(surface)]
                if kind == "prescribed_displacement":
                    bc_args.append(f"u={_render_vec3_exact(bc['u'])}")  # type: ignore[arg-type]
                elif kind == "prescribed_traction":
                    bc_args.append(f"t={_render_vec3_exact(bc['t'])}")  # type: ignore[arg-type]
                lines.append(
                    f"study.add_mechanical_bc(fm.MechanicalBoundaryCondition({', '.join(bc_args)}))"
                )
        elif kind == "periodic":
            lines.append(
                f"study.add_mechanical_bc(fm.MechanicalBoundaryCondition("
                f"'periodic', pair_id={_py_repr(str(bc['pair_id']))}))"
            )
        elif kind == "ade_cfs_pml":
            raw_faces = [str(f) for f in (bc.get("faces") or [])]
            owners = {
                f.split(":", 1)[0]
                for f in raw_faces
                if ":" in f and f.split(":", 1)[0] in vars_by_object_id
            }
            if len(owners) == 1 and all(f.startswith(f"{next(iter(owners))}:") for f in raw_faces):
                owner_id = next(iter(owners))
                owner_var = vars_by_object_id[owner_id]
                stripped = tuple(f.split(":", 1)[1] for f in raw_faces)
                lines.append(
                    f"{owner_var}.mechanical_bc.ade_cfs_pml("
                    f"faces={_py_literal(stripped)}, "
                    f"width_m={_py_float_roundtrip(float(bc['width_m']))}, "
                    f"target_reflection={_py_float_roundtrip(float(bc['target_reflection']))}, "
                    f"f0_hz={_py_float_roundtrip(float(bc['f0_hz']))})"
                )
            else:
                lines.append(
                    "study.add_mechanical_bc(fm.MechanicalBoundaryCondition("
                    f"'ade_cfs_pml', faces={_py_literal(tuple(raw_faces))}, "
                    f"width_m={_py_float_roundtrip(float(bc['width_m']))}, "
                    f"target_reflection={_py_float_roundtrip(float(bc['target_reflection']))}, "
                    f"f0_hz={_py_float_roundtrip(float(bc['f0_hz']))}))"
                )
        else:
            raise ValueError(f"unsupported mechanical_bc kind {kind!r} in canonical export")

    for raw_drive in acoustic_drives:
        drive = _normalize_mapping(raw_drive)
        kind = str(drive.get("kind") or "").strip().lower()
        oid = str(drive.get("object_id") or "")
        target_var = vars_by_object_id.get(oid)
        if target_var is None:
            raise ValueError(
                f"acoustic drive {drive.get('drive_id')!r} targets unknown or non-mechanical "
                f"object_id {oid!r} (only magnet and solid handles support acoustic drives)"
            )
        target_arg = f"target={target_var}"
        if kind == "idt_surface_traction":
            parts = [
                f"drive_id={_py_repr(str(drive['drive_id']))}",
                target_arg,
                f"surface={_py_repr(str(drive['surface']))}",
                f"center_m={_render_vec3_exact(drive['center_m'])}",  # type: ignore[arg-type]
                f"direction={_render_vec3_exact(drive['direction'])}",  # type: ignore[arg-type]
                f"pitch_m={_py_float_roundtrip(float(drive['pitch_m']))}",
                f"finger_pairs={int(drive['finger_pairs'])}",
                f"metallization_ratio={_py_float_roundtrip(float(drive.get('metallization_ratio', 0.5)))}",
                f"aperture_m={_py_float_roundtrip(float(drive['aperture_m']))}",
                f"traction_amplitude_pa={_render_vec3_exact(drive['traction_amplitude_pa'])}",  # type: ignore[arg-type]
                f"frequency_hz={_py_float_roundtrip(float(drive['frequency_hz']))}",
                f"phase_rad={_py_float_roundtrip(float(drive.get('phase_rad', 0.0)))}",
            ]
            env = drive.get("envelope")
            if isinstance(env, Mapping):
                parts.append(f"envelope={_render_time_envelope_expr(env)}")
            lines.append(f"study.acoustic_drives.add_idt({', '.join(parts)})")
        elif kind == "picosecond_laser_strain":
            parts = [
                f"drive_id={_py_repr(str(drive['drive_id']))}",
                target_arg,
                f"surface={_py_repr(str(drive['surface']))}",
                f"sigma_peak_pa={_py_float_roundtrip(float(drive['sigma_peak_pa']))}",
                f"absorption_depth_m={_py_float_roundtrip(float(drive['absorption_depth_m']))}",
            ]
            if drive.get("spot_radius_m") is not None:
                parts.append(
                    f"spot_radius_m={_py_float_roundtrip(float(drive['spot_radius_m']))}"
                )
            else:
                parts.append("spot_radius_m=None")
            parts.extend(
                [
                    f"t0_s={_py_float_roundtrip(float(drive['t0_s']))}",
                    f"tau_rise_s={_py_float_roundtrip(float(drive['tau_rise_s']))}",
                    f"tau_cool_s={_py_float_roundtrip(float(drive['tau_cool_s']))}",
                ]
            )
            lines.append(f"study.acoustic_drives.add_picosecond_strain({', '.join(parts)})")
        elif kind == "harmonic_surface_traction":
            phasor = drive["traction_phasor_pa"]
            phasor_expr = (
                "("
                + ", ".join(
                    f"({_py_float_roundtrip(float(pair[0]))}, {_py_float_roundtrip(float(pair[1]))})"
                    for pair in phasor  # type: ignore[union-attr]
                )
                + ")"
            )
            lines.append(
                "study.acoustic_drives.add_harmonic_traction("
                f"drive_id={_py_repr(str(drive['drive_id']))}, "
                f"{target_arg}, "
                f"surface={_py_repr(str(drive['surface']))}, "
                f"traction_phasor_pa={phasor_expr})"
            )
        else:
            raise ValueError(f"unsupported acoustic drive kind {kind!r} in canonical export")
    return lines


def _render_mechanics_modules_and_drives(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    elasticity_modules = (
        overrides["elasticity_modules"]
        if isinstance(overrides.get("elasticity_modules"), list)
        else [module.to_ir() for module in problem.elasticity_modules]
    )
    if isinstance(overrides.get("magnetoelastic_modules"), list):
        magnetoelastic_modules = overrides["magnetoelastic_modules"]
    else:
        el_by_obj = {m.object_id: m.elasticity for m in problem.elasticity_modules}
        magnetoelastic_modules = [
            module.to_ir(elasticity=el_by_obj.get(module.object_id))
            for module in problem.magnetoelastic_modules
        ]
    acoustic_drives = (
        overrides["acoustic_drives"]
        if isinstance(overrides.get("acoustic_drives"), list)
        else [drive.to_ir() for drive in problem.acoustic_drives]
    )
    mechanical_bcs = (
        overrides["mechanical_bcs"]
        if isinstance(overrides.get("mechanical_bcs"), list)
        else [bc.to_ir() for bc in problem.mechanical_bcs]
    )
    if not (elasticity_modules or magnetoelastic_modules or acoustic_drives or mechanical_bcs):
        return []
    if surface != "study":
        raise ValueError("multidomain mechanics authoring requires the canonical study API surface")

    vars_by_object_id: dict[str, str] = {}
    magnet_vars_by_object_id: dict[str, str] = {}
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        for raw_geo in geometries_override:
            geo = _normalize_mapping(raw_geo)
            role = str(geo.get("role") or "magnet").lower()
            if role not in {"magnet", "solid"}:
                continue
            name = str(geo.get("name", ""))
            oid = str(geo.get("object_id") or geo.get("id") or name)
            var_name = magnet_vars.get(name, _safe_identifier(name or "body"))
            vars_by_object_id[oid] = var_name
            if role == "magnet":
                magnet_vars_by_object_id[oid] = var_name
    else:
        for magnet in problem.magnets:
            oid = magnet.object_id if magnet.object_id is not None else magnet.name
            vars_by_object_id[oid] = magnet_vars[magnet.name]
            magnet_vars_by_object_id[oid] = magnet_vars[magnet.name]
        for geometry in problem.auxiliary_geometries:
            gname = geometry.geometry_name
            if problem.auxiliary_geometry_roles.get(gname) != "solid":
                continue
            oid = problem.auxiliary_geometry_object_ids.get(gname, gname)
            vars_by_object_id[oid] = _safe_identifier(gname)

    body = _render_mechanics_payload_lines(
        elasticity_modules=elasticity_modules,  # type: ignore[arg-type]
        magnetoelastic_modules=magnetoelastic_modules,  # type: ignore[arg-type]
        acoustic_drives=acoustic_drives,  # type: ignore[arg-type]
        mechanical_bcs=mechanical_bcs,  # type: ignore[arg-type]
        vars_by_object_id=vars_by_object_id,
        magnet_vars_by_object_id=magnet_vars_by_object_id,
    )
    return ["# Mechanics & Acoustic Drives", *body] if body else []


def _builder_source_kind(entrypoint_kind: str) -> str:
    if entrypoint_kind.startswith("flat_"):
        return "flat_script"
    if entrypoint_kind == "build":
        return "build_function"
    if entrypoint_kind == "problem":
        return "problem_object"
    if entrypoint_kind.startswith("interactive_"):
        return "interactive_command"
    return "problem_model"
