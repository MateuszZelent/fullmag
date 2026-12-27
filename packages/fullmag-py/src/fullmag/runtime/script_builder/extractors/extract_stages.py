"""Study pipeline, stage draft, and adaptive-timestep extractors."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
import math
from typing import cast

from fullmag.model.antenna import RegionalFieldDrive
from fullmag.model.dynamics import AdaptiveTimestep, DEFAULT_GAMMA
from fullmag.model.eigen import KPath, serialize_k_sampling
from fullmag.model.outputs import SaveDispersion
from fullmag.model.study import (
    BiasCurrentSweep,
    DispersiveNep,
    Eigenmodes,
    FloquetStability,
    FrequencyResponse,
    Hysteresis,
    IvSweep,
    NonlinearAutoOscillator,
    NonlinearDispersion,
    NonlinearFrequencyResponse,
    Relaxation,
    RfFrequencySweep,
    TimeEvolution,
)
from fullmag.runtime.execution_intent import copy_execution_intent
from fullmag.runtime.loader import LoadedProblem, LoadedStage
from fullmag.model.problem import Problem
from fullmag.runtime.script_builder.extractors.extract_physics import (
    _normalize_mapping,
    _object_damping,
    _problem_external_field,
    _run_damping,
    _text_number,
    _text_value,
)
from fullmag.runtime.script_builder.statement_ir import format_compact_roundtrip


def _builder_base_problem(loaded: LoadedProblem) -> Problem:
    return loaded.pipeline_base_problem(loaded.workspace_problem or loaded.problem)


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
            f"{label}:{','.join(format_compact_roundtrip(float(component)) for component in k_vector)}"
        )
    rendered_samples = ",".join(str(int(sample)) for sample in samples)
    options = [f"samples={rendered_samples}"]
    if payload.get("closed") is True:
        options.append("closed=true")
    return f"{'; '.join(rendered_points)} | {'; '.join(options)}"


def _has_dispersion_path(study: Eigenmodes) -> bool:
    """Whether an Eigenmodes stage explicitly requests non-Gamma dispersion."""
    path = study.k_sampling
    return (
        isinstance(path, KPath)
        and any(point.k != (0.0, 0.0, 0.0) for point in path.points)
        and any(isinstance(output, SaveDispersion) for output in study.outputs)
    )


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
    if isinstance(loaded.study_pipeline, dict):
        return copy.deepcopy(loaded.study_pipeline)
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
        "dispersive_nep",
        "floquet_stability",
        "nonlinear_dispersion",
        "save_state",
        "load_state",
        "set_field",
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
        "iv_sweep",
        "bias_current_sweep",
        "rf_frequency_sweep",
    }:
        return kind
    entrypoint = str(stage_draft.get("entrypoint_kind") or "").strip().lower()
    if kind == "nonlinear_dispersion" or entrypoint in {
        "nonlinear_dispersion",
        "flat_nonlinear_dispersion",
    }:
        return "nonlinear_dispersion"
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
    if "static_field_probe" in stage_draft:
        return f"Static field probe {index + 1}"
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
        "bias_current_sweep": "Bias Current Sweep",
        "change_device": "Change Device",
        "eigenmodes": "Eigenmodes",
        "floquet_stability": "Floquet Stability",
        "dispersive_nep": "Dispersive NEP",
        "export": "Export",
        "fft_response": "FFT Response",
        "frequency_response": "Frequency Response",
        "nonlinear_dispersion": "Nonlinear Dispersion",
        "hysteresis": "Hysteresis",
        "iv_sweep": "I-V Sweep",
        "load_state": "Load State",
        "relax": "Relax",
        "remove_field_drive": "Remove Antenna",
        "rf_frequency_sweep": "RF Frequency Sweep",
        "run": "Run",
        "save_state": "Save State",
        "set_field": "Set External Field",
        "set_spin_torque_enabled": "Set Spin Torque",
        "set_transport_current": "Set Transport Current",
        "table_autosave": "Table Autosave",
    }.get(stage_kind, stage_kind.replace("_", " ").title())
    if stage_kind == "nonlinear_dispersion" and stage_draft.get("regime") == "driven_frc":
        kind_label = "Nonlinear Frequency Response"
    elif stage_kind == "nonlinear_dispersion" and stage_draft.get("regime") == "auto_oscillator":
        kind_label = "Nonlinear Auto Oscillator"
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
        payload = {
            **study.to_ir(),
            "entrypoint_kind": stage.entrypoint_kind,
        }
        payload.pop("dynamics", None)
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
                }
            )
            if not math.isclose(study.dynamics.gamma, DEFAULT_GAMMA):
                payload["gamma"] = _text_number(study.dynamics.gamma)
        return payload
    if isinstance(study, (IvSweep, BiasCurrentSweep, RfFrequencySweep)):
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
        if study.mechanical_layout is not None:
            payload["mechanical_layout"] = study.mechanical_layout
        if study.kinematics is not None:
            payload["kinematics"] = study.kinematics
        if study.newton_max_iterations is not None:
            payload["newton_max_iterations"] = study.newton_max_iterations
        if study.newton_rtol is not None:
            payload["newton_rtol"] = study.newton_rtol
        if study.newton_atol is not None:
            payload["newton_atol"] = study.newton_atol
        if study.load_steps is not None:
            payload["load_steps"] = study.load_steps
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
    if isinstance(study, NonlinearAutoOscillator):
        study_ir = study.to_ir()
        payload = {
            "kind": "nonlinear_dispersion",
            "entrypoint_kind": stage.entrypoint_kind,
            "method": "hbm_s2",
            "regime": "auto_oscillator",
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            "seed_angle_rad": study.seed_angle_rad,
            "frequency_seed_rad_s": study.frequency_seed_rad_s,
            "auto_oscillator": copy.deepcopy(study_ir["auto_oscillator"]),
            "harmonics": study.harmonics,
            "output_phase_count": study.output_phase_count,
            "llg_residual_rtol": study.llg_residual_rtol,
        }
        if study.phase_samples is not None:
            payload["phase_samples"] = study.phase_samples
        if study.validation_samples is not None:
            payload["validation_samples"] = study.validation_samples
        if dynamics.adaptive_timestep is not None:
            payload["adaptive_timestep"] = _stage_adaptive_timestep_draft(
                dynamics.adaptive_timestep
            )
        return payload
    if isinstance(study, NonlinearDispersion):
        payload: dict[str, object] = {
            "kind": "nonlinear_dispersion",
            "entrypoint_kind": stage.entrypoint_kind,
            "method": "tw_bloch_s2" if study.waveguide is not None else "hbm_s2",
            "regime": "conservative_nnm",
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            "seed_angle_rad": study.seed_angle_rad,
            "frequency_seed_rad_s": study.frequency_seed_rad_s,
            "harmonics": study.harmonics,
            "output_phase_count": study.output_phase_count,
            "llg_residual_rtol": study.llg_residual_rtol,
        }
        if study.waveguide is not None:
            payload["waveguide"] = study.waveguide
        if study.action_target_j_s is not None:
            payload["action_target_j_s"] = study.action_target_j_s
        if study.phase_samples is not None:
            payload["phase_samples"] = study.phase_samples
        if study.validation_samples is not None:
            payload["validation_samples"] = study.validation_samples
        if dynamics.adaptive_timestep is not None:
            payload["adaptive_timestep"] = _stage_adaptive_timestep_draft(
                dynamics.adaptive_timestep
            )
        return payload
    if isinstance(study, NonlinearFrequencyResponse):
        study_ir = study.to_ir()
        payload = {
            "kind": "nonlinear_dispersion",
            "entrypoint_kind": stage.entrypoint_kind,
            "method": "hbm_s2",
            "regime": "driven_frc",
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            "driven_response": copy.deepcopy(study_ir["driven_response"]),
            "harmonics": study.harmonics,
            "output_phase_count": study.output_phase_count,
            "llg_residual_rtol": study.llg_residual_rtol,
        }
        if study.phase_samples is not None:
            payload["phase_samples"] = study.phase_samples
        if study.validation_samples is not None:
            payload["validation_samples"] = study.validation_samples
        if dynamics.adaptive_timestep is not None:
            payload["adaptive_timestep"] = _stage_adaptive_timestep_draft(
                dynamics.adaptive_timestep
            )
        return payload
    if isinstance(study, FloquetStability):
        study_ir = study.to_ir()
        payload = {
            "kind": "floquet_stability",
            "entrypoint_kind": stage.entrypoint_kind,
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "until_seconds": "",
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            **{
                key: copy.deepcopy(study_ir[key])
                for key in (
                    "orbit_stage_id",
                    "arc_step_selector",
                    "modulation_q_grid",
                    "hill_harmonics",
                    "num_exponents",
                    "goldstone_multiplier_tol",
                )
            },
        }
        if study_ir.get("orbit_method") in ("hbm_s2", "tw_bloch_s2"):
            payload["orbit_method"] = study_ir["orbit_method"]
        if dynamics.adaptive_timestep is not None:
            payload["adaptive_timestep"] = _stage_adaptive_timestep_draft(
                dynamics.adaptive_timestep
            )
        return payload
    if isinstance(study, DispersiveNep):
        study_ir = study.to_ir()
        payload = {
            "kind": "dispersive_nep",
            "entrypoint_kind": stage.entrypoint_kind,
            "integrator": dynamics.integrator,
            "fixed_timestep": _text_number(dynamics.fixed_timestep),
            "until_seconds": "",
            "relax_algorithm": "",
            "torque_tolerance": "",
            "energy_tolerance": "",
            "max_steps": "",
            **{
                key: copy.deepcopy(study_ir[key])
                for key in (
                    "equilibrium_source",
                    "frequency_min_hz",
                    "frequency_max_hz",
                    "k_vector",
                    "provider",
                    "engine",
                    "max_candidates",
                    "backward_error_tol",
                    "min_magnetic_participation",
                )
            },
        }
        if dynamics.adaptive_timestep is not None:
            payload["adaptive_timestep"] = _stage_adaptive_timestep_draft(
                dynamics.adaptive_timestep
            )
        equilibrium_mechanics = stage.problem.equilibrium_mechanical_state
        if equilibrium_mechanics is not None:
            payload["equilibrium_mechanics"] = equilibrium_mechanics.to_ir()
        return payload
    if isinstance(study, Eigenmodes):
        solver_policy = study.solver_policy
        payload = {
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
            "eigen_operator": study.method or study.operator,
            **(
                {"bdmm_harmonics": study.basis.harmonics,
                 "bdmm_thickness_modes": study.basis.thickness_modes}
                if study.basis is not None else {}
            ),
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
        if study.mode_tracking is not None:
            payload["mode_tracking"] = study.mode_tracking.to_ir()
        if _has_dispersion_path(study):
            # The pipeline materializer uses this existing authoring field to
            # restore the canonical dispersion output when the workspace IR
            # only carries the spectrum output.
            payload["eigen_calculation_mode"] = "dispersion_modal"
        return payload
    if isinstance(study, FrequencyResponse):
        from fullmag.model.outputs import SaveResponse

        extracted_observable = next(
            (out.observable for out in study.outputs if isinstance(out, SaveResponse)),
            "",
        )
        extracted_k_vec = study.k_vector
        if extracted_k_vec is None and study.k_sampling is not None:
            ks_ir = (
                study.k_sampling.to_ir()
                if hasattr(study.k_sampling, "to_ir")
                else study.k_sampling
            )
            if isinstance(ks_ir, Mapping) and ks_ir.get("kind") == "single":
                kv = ks_ir.get("k_vector")
                if isinstance(kv, Sequence) and len(kv) == 3:
                    extracted_k_vec = (float(kv[0]), float(kv[1]), float(kv[2]))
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
            **(
                {"frequency_excitation_spatial_profile": study.excitation_spatial_profile.to_ir()}
                if study.excitation_spatial_profile is not None
                else {}
            ),
            **(
                {"frequency_observable": extracted_observable}
                if extracted_observable
                else {}
            ),
            "frequency_include_demag": study.include_demag,
            "frequency_equilibrium_source": study.equilibrium_source,
            "frequency_equilibrium_artifact": _text_value(study.equilibrium_artifact),
            "frequency_normalization": study.normalization,
            "frequency_damping_policy": study.damping_policy,
            "frequency_k_vector": ",".join(str(component) for component in extracted_k_vec) if extracted_k_vec is not None else "",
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
            **(
                {"frequency_solver_preconditioner_workspace_bytes": study.solver_policy.preconditioner_workspace_bytes}
                if study.solver_policy is not None and study.solver_policy.preconditioner_workspace_bytes is not None
                else {}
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
    if "static_field_probe" in stage.problem.runtime_metadata:
        payload["static_field_probe"] = copy.deepcopy(stage.problem.runtime_metadata["static_field_probe"])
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
    if study.mechanical_layout is not None:
        payload["mechanical_layout"] = study.mechanical_layout
    if study.rho_inf is not None:
        payload["rho_inf"] = study.rho_inf
    if study.mechanical_dt is not None:
        payload["mechanical_dt"] = study.mechanical_dt
    if study.kinematics is not None:
        payload["kinematics"] = study.kinematics
    if study.newton_max_iterations is not None:
        payload["newton_max_iterations"] = study.newton_max_iterations
    if study.newton_rtol is not None:
        payload["newton_rtol"] = study.newton_rtol
    if study.newton_atol is not None:
        payload["newton_atol"] = study.newton_atol
    if study.load_steps is not None:
        payload["load_steps"] = study.load_steps
    return payload
