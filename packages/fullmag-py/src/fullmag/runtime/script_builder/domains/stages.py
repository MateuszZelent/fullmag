"""StatementIR emitter and canonical renderer for all study stages and multi-stage sequencing."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
import math
from pathlib import Path
from typing import TYPE_CHECKING, cast

from fullmag.runtime.static_field_probe import stage_probe_quantity
from fullmag.runtime.script_builder.bloch_basis import render_bloch_basis
from fullmag.runtime.script_builder.authoring_doc import (
    AuthoringDoc,
    frequency_workspace_bytes,
    normalize_adaptive_timestep_fields,
    normalize_region_vars_mapping,
)
from fullmag.runtime.script_builder.domains.antennas_fields import (
    _ANTENNA_SCENE_COLLECTIONS,
    _MaskAntennaRenderer,
    _render_add_mask_field_drive_lines,
    _render_antenna_field_solve_definition_expr,
    _render_antenna_projection_expr,
    _render_antenna_spectrum_request_expr,
    _render_regional_field_drive_expr,
    _render_regional_field_drive_payload_expr,
    _render_solved_antenna_drive_expr,
    _render_update_mask_field_drive_line,
)
from fullmag.runtime.script_builder.domains.geometry_materials import (
    _magnet_variable_names,
    _render_initial_magnetization,
    _render_study_magnetization_initializer,
    _safe_identifier,
    _scene_float_sequence,
    _unique_identifier,
)
from fullmag.runtime.script_builder.authoring_doc import normalize_stage_mechanics_fields
from fullmag.runtime.script_builder.domains.mechanics import (
    _render_equilibrium_mechanics_expr,
)
from fullmag.runtime.script_builder.domains.outputs_monitors import (
    _apply_autosave_output_action,
    _emit_scene_sampling_outputs,
    _has_scene_stage_content,
    _py_sampling_period,
    _reject_unrendered_scene_nested_fields,
    _render_outputs,
    _render_scene_relax_table_autosave_suffix,
    _render_scene_sampling_outputs,
    _render_scene_stage_autosave_suffix,
    _render_stage_autosave,
    _render_table_autosave_policy,
    _requested_sampling_period_from_ir,
    _stage_autosave_with_override,
    _sync_stage_output_snapshot,
    _table_autosave_from_override,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _advanced_policy_with_overrides,
    _max_error_policy_with_overrides,
    _non_negative_int,
    _override_external_field,
    _override_number,
    _override_string,
    _positive_int,
    _py_lattice_tuple,
    _py_tuple3,
    _python_keyword_args,
    _python_literal,
    _render_execution_intent,
    _render_solver_call,
    _surface_call,
    _validate_adaptive_snapshot,
)
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    AssignStmt,
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    MethodChainStmt,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    WithStmt,
    format_float_roundtrip,
    format_literal,
    format_number,
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem
    from fullmag.runtime.loader import LoadedStage

try:
    from fullmag.runtime.script_builder.extractors import (
        _finite_number,
        _has_captured_uniform_field,
        _material_dmi_mirror_matches,
        _normalize_mapping,
        _number_or_none,
        _problem_external_field,
        _run_damping,
        _spin_wave_bc_payload,
        _staged_mask_payloads,
        _study_table_autosave,
        _text_value,
        _with_run_damping,
    )
    from fullmag.init.magnetization import SampledMagnetization, UniformMagnetization
    from fullmag.model.antenna import RegionalFieldDrive
    from fullmag.model.dynamics import AdaptiveTimestep
    from fullmag.model.eigen import serialize_k_sampling
    from fullmag.model.energy import (
        BulkDMI,
        CubicAnisotropy,
        Demag,
        Exchange,
        InterfacialDMI,
        Magnetoelastic,
        OerstedCylinder,
        OerstedField,
        RotatedInterfacialDMI,
        ThermalNoise,
        UniaxialAnisotropy,
        Zeeman,
    )
    from fullmag.runtime.execution_intent import (
        EXECUTION_INTENT_KEYS,
        validate_execution_intent_fields,
    )
    from fullmag.model.study import (
        AntennaFieldSolve,
        BiasCurrentSweep,
        DispersiveNep,
        Eigenmodes,
        FieldOnly,
        FiniteKResponseAnalysis,
        FloquetStability,
        FrequencyResponse,
        Hysteresis,
        IvSweep,
        NonlinearAutoOscillator,
        NonlinearDispersion,
        NonlinearFrequencyResponse,
        Relaxation,
        RfFrequencySweep,
        TableAutosave,
        TimeEvolution,
    )
except ModuleNotFoundError:
    EXECUTION_INTENT_KEYS = frozenset({"interactive_session_requested", "wait_for_solve"})

    def validate_execution_intent_fields(
        source: Mapping[str, object], *, context: str = "stage"
    ) -> dict[str, bool]:
        result: dict[str, bool] = {}
        for key in EXECUTION_INTENT_KEYS:
            if key in source:
                val = source[key]
                if not isinstance(val, bool):
                    raise ValueError(f"{context}.{key} must be a bool")
                result[key] = val
        return result
    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _number_or_none(value: object) -> float | None:
        if value is None or isinstance(value, bool):
            return None
        if isinstance(value, (int, float)):
            num = float(value)
            return num if math.isfinite(num) else None
        if isinstance(value, str) and value.strip():
            try:
                num = float(value.strip())
            except ValueError:
                return None
            return num if math.isfinite(num) else None
        return None

    def _finite_number(value: object) -> float | None:
        return _number_or_none(value)

    def _text_value(value: object) -> str:
        return value.strip() if isinstance(value, str) else ""

    def _spin_wave_bc_payload(value: object) -> object:
        return value

    def serialize_k_sampling(value: object) -> object:
        return value if isinstance(value, Mapping) else None


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_float_roundtrip(value: float) -> str:
    return format_float_roundtrip(value)


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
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
                elif node_kind == "sweep":
                    continue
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
                        if pipeline.get("version") not in {"study_pipeline.v2", "study_pipeline.v3"} or not physical:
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


def _spectral_mechanics_args(
    study: Eigenmodes | FrequencyResponse, override: Mapping[str, object], prefix: str,
) -> list[str]:
    def key(name: str) -> str:
        return f"{prefix}_{name}" if f"{prefix}_{name}" in override else name

    enabled_key = key("include_mechanics")
    enabled = override.get(enabled_key, study.include_mechanics)
    args = [f"include_mechanics={enabled!r}"] if enabled_key in override or enabled else []
    if not enabled:
        return args
    state_key = key("equilibrium_mechanics")
    state = override.get(state_key)
    if state_key not in override and study.equilibrium_mechanics is not None:
        state = study.equilibrium_mechanics.to_ir()
    if state is not None:
        if not isinstance(state, Mapping):
            raise ValueError(f"{state_key} must be an object or None")
        args.append(f"equilibrium_mechanics={_render_equilibrium_mechanics_expr(state)}")
    elif state_key in override:
        args.append("equilibrium_mechanics=None")
    damping_key = key("mechanical_damping_policy")
    damping = override.get(damping_key, study.mechanical_damping_policy)
    if damping is not None:
        if not isinstance(damping, str) or damping not in ("ignore", "include"):
            raise ValueError(f"{damping_key} must be 'ignore', 'include' or None")
        args.append(f"mechanical_damping_policy={_py_repr(damping)}")
    elif damping_key in override:
        args.append("mechanical_damping_policy=None")
    return args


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
    stage_level_constraints: Sequence[Mapping[str, object]] = (),
    selections_by_id: Mapping[str, Mapping[str, object]] | None = None,
    base_dynamics=None,
    base_global_solver_call: str | None = None,
) -> list[str]:
    stage_overrides = overrides.get("stages")
    extra_scene_stages = [
        dict(st)
        for st in (
            stage_overrides[len(stages):]
            if isinstance(stage_overrides, list)
            else ()
        )
        if isinstance(st, Mapping) and st.get("enabled") is not False
    ]
    if not stages and not extra_scene_stages:
        return []
    if mask_renderer is None:
        mask_renderer = _MaskAntennaRenderer(
            reserved_names={"study", "fm", *magnet_vars.values(), *region_vars.values()},
            source_root=source_root,
        )
    solver_override = _normalize_mapping(overrides.get("solver"))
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
    base_dynamics_signature: dict[str, object] | None = (
        base_dynamics.to_ir() if base_dynamics is not None else None
    )
    reset_solver_call = f"{_surface_call(surface, 'solver')}()"
    active_solver_call: str | None = base_global_solver_call
    active_field = initial_field

    def _emit_solver_transition(target_call: str) -> None:
        nonlocal active_solver_call
        if target_call == active_solver_call:
            return
        # Switching away from an earlier non-default `solver(...)` call to
        # another call that omits fields (e.g. clearing `fix_dt` or
        # `integrator`) requires a clean reset `solver()` first because
        # omitted kwargs in `world.solver(...)` inherit prior state.
        if (
            active_solver_call is not None
            and active_solver_call != reset_solver_call
            and target_call != reset_solver_call
        ):
            lines.append(reset_solver_call)
        lines.append(target_call)
        active_solver_call = target_call

    active_response: dict[str, object] | None = None
    for index, stage in enumerate(stages):
        stage_override = normalize_stage_mechanics_fields(
            _stage_override_for(stage_overrides, index=index, stage=stage)
        )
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
                            "thermal_sample_period_s", "thermal_warmup_s",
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
                active_response = _run_spin_wave_response(stage.action.get("request"))
                lines.append(f"study.stages.fft_response({', '.join(call_parts)})")
                continue
            continue
        if stage.problem.study is None:
            continue
        study = stage.problem.study
        active_field = _render_external_field_change(
            lines, active_field, stage_fields.get(index, base_field), surface,
        )
        if isinstance(study, IvSweep):
            if not is_study_surface:
                raise ValueError("canonical iv_sweep rewrite requires the study API surface")
            stage_ir = study.to_ir()
            lines.extend(_render_scene_sampling_outputs(
                stage_override.get("sampling", stage_ir.get("sampling")), magnet_vars
            ))
            lines.append(
                f"study.stages.add_iv_sweep({', '.join(_render_iv_sweep_payload_args(stage_ir, stage_id=stage.stage_id))})"
            )
            continue
        if isinstance(study, BiasCurrentSweep):
            if not is_study_surface:
                raise ValueError("canonical bias_current_sweep rewrite requires the study API surface")
            stage_ir = study.to_ir()
            lines.extend(_render_scene_sampling_outputs(
                stage_override.get("sampling", stage_ir.get("sampling")), magnet_vars
            ))
            lines.append(
                f"study.stages.add_bias_current_sweep({', '.join(_render_bias_current_sweep_payload_args(stage_ir, stage_id=stage.stage_id))})"
            )
            continue
        if isinstance(study, RfFrequencySweep):
            if not is_study_surface:
                raise ValueError("canonical rf_frequency_sweep rewrite requires the study API surface")
            stage_ir = study.to_ir()
            lines.extend(_render_scene_sampling_outputs(
                stage_override.get("sampling", stage_ir.get("sampling")), magnet_vars
            ))
            lines.append(
                f"study.stages.add_rf_frequency_sweep({', '.join(_render_rf_frequency_sweep_payload_args(stage_ir, stage_id=stage.stage_id))})"
            )
            continue
        if isinstance(study, (FieldOnly, AntennaFieldSolve)):
            continue
        # `Relaxation` stages carry their own stage-local solver/dt/adaptive
        # kwargs directly on `add_relax(...)` / `relax(...)`, so they must NEVER
        # mutate the global `study.solver(...)` state before or after the stage.
        if not isinstance(study, Relaxation):
            stage_dynamics = stage.problem.study.dynamics
            if stage_dynamics is not None:
                dynamics_signature = stage_dynamics.to_ir()
                stage_had_distinct_script_solver = (
                    base_dynamics_signature != dynamics_signature
                )
                timestep_policy_keys = (
                    "fixed_timestep",
                    "adaptive_timestep",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                )
                stage_solver_keys = (
                    "integrator",
                    "fixed_timestep",
                    "demag_interval_s",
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

                def _apply_stage_solver_policy(
                    base_map: dict[str, object],
                ) -> dict[str, object]:
                    merged = dict(base_map)
                    has_any_stage_timestep_policy = (
                        has_stage_fixed_policy
                        or has_stage_adaptive_policy
                        or has_stage_convenience_policy
                    )
                    # A stage policy replaces the inherited study policy as one
                    # choice. Keep conflicting stage-authored choices intact so
                    # _render_solver_call still rejects them as ambiguous.
                    if has_stage_fixed_policy and not (
                        has_stage_adaptive_policy or has_stage_convenience_policy
                    ):
                        for key in timestep_policy_keys:
                            if key != "fixed_timestep":
                                merged.pop(key, None)
                    elif has_stage_adaptive_policy and not (
                        has_stage_fixed_policy or has_stage_convenience_policy
                    ):
                        for key in timestep_policy_keys:
                            if key != "adaptive_timestep":
                                merged.pop(key, None)
                    elif has_stage_convenience_policy and not (
                        has_stage_fixed_policy or has_stage_adaptive_policy
                    ):
                        for key in timestep_policy_keys:
                            if key not in {"dt_initial", "dt_min", "dt_max", "max_err"}:
                                merged.pop(key, None)
                    for key in stage_solver_keys:
                        if key not in stage_override:
                            continue
                        # Omit competing `None` keys when another timestep policy
                        # was selected on the stage (e.g. `SceneDocument` projects
                        # both `fixed_timestep: null` and `adaptive_timestep: {...}`),
                        # and omit null timestep placeholders when no stage-local
                        # timestep policy was authored so plain inheriting stages
                        # (like `add_run`) retain the study's global timestep policy.
                        if stage_override[key] is None and (
                            (not has_any_stage_timestep_policy and key in timestep_policy_keys)
                            or (has_stage_fixed_policy and key in timestep_policy_keys and key != "fixed_timestep")
                            or (has_stage_adaptive_policy and key in timestep_policy_keys and key != "adaptive_timestep")
                            or (has_stage_convenience_policy and key in timestep_policy_keys and key not in {"dt_initial", "dt_min", "dt_max", "max_err"})
                        ):
                            continue
                        merged[key] = stage_override[key]
                    return merged

                has_any_stage_solver_key = any(
                    key in stage_override for key in stage_solver_keys
                )
                stage_override_modifies_dynamics = False
                if has_any_stage_solver_key:
                    loaded_stage_call = _render_solver_call(
                        stage_dynamics, {}, surface=surface
                    )
                    stage_only_override = _apply_stage_solver_policy({})
                    overridden_stage_call = _render_solver_call(
                        stage_dynamics, stage_only_override, surface=surface
                    )
                    stage_override_modifies_dynamics = (
                        overridden_stage_call != loaded_stage_call
                    )

                if (
                    not stage_had_distinct_script_solver
                    and not stage_override_modifies_dynamics
                ):
                    target_solver_call = base_global_solver_call
                else:
                    stage_solver_override = _apply_stage_solver_policy(solver_override)
                    target_solver_call = _render_solver_call(
                        stage_dynamics,
                        stage_solver_override,
                        surface=surface,
                    )

                if target_solver_call is not None:
                    _emit_solver_transition(target_solver_call)
                elif (
                    active_solver_call is not None
                    and active_solver_call != reset_solver_call
                ):
                    _emit_solver_transition(reset_solver_call)
            elif (
                isinstance(study, Hysteresis)
                and active_solver_call is not None
                and active_solver_call != reset_solver_call
            ):
                _emit_solver_transition(reset_solver_call)

        if isinstance(study, Hysteresis):
            if not is_study_surface:
                raise ValueError("canonical hysteresis rewrite requires the study API surface")
            sampling = study.to_ir().get("sampling")
            if stage_override and stage_override.get("kind") in (None, "hysteresis"):
                merged_payload: dict[str, object] = dict(study.to_ir())
                for ov_key, ov_val in stage_override.items():
                    if ov_key in ("kind", "entrypoint_kind", "stage_id", "id", "enabled"):
                        continue
                    if ov_val is None:
                        merged_payload.pop(ov_key, None)
                    else:
                        merged_payload[ov_key] = ov_val
                sampling = merged_payload.get("sampling")
                h_args = _render_hysteresis_payload_args(
                    _normalize_hysteresis_stage_torque_tolerance(merged_payload)
                )
            else:
                h_args = _render_hysteresis_stage_args(study)
            if stage.stage_id is not None:
                h_args.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            lines.extend(_render_scene_sampling_outputs(sampling, magnet_vars))
            lines.append(f"study.stages.add_hysteresis_sweep({', '.join(h_args)})")
            continue

        if isinstance(study, NonlinearAutoOscillator):
            _validate_orbit_regime_fields(stage_override, regime="auto_oscillator")
            study_ir = study.to_ir()
            auto = stage_override.get(
                "auto_oscillator", study_ir["auto_oscillator"]
            )
            if not isinstance(auto, Mapping):
                raise ValueError(
                    "canonical rewrite received an invalid auto_oscillator block"
                )
            allowed_auto_fields = {
                "current_density_a_per_m2",
                "power_balance_rtol",
                "second_current_density_a_per_m2",
                "second_seed_angle_rad",
                "second_frequency_seed_rad_s",
                "continuation",
            }
            unsupported_auto_fields = set(auto) - allowed_auto_fields
            if unsupported_auto_fields:
                raise ValueError(
                    "auto_oscillator contains unsupported field(s): "
                    + ", ".join(sorted(str(key) for key in unsupported_auto_fields))
                )
            authored_method = _override_string(stage_override, "method", "hbm_s2")
            authored_regime = _override_string(
                stage_override, "regime", "auto_oscillator"
            )
            if authored_method != "hbm_s2" or authored_regime != "auto_oscillator":
                raise ValueError(
                    "canonical rewrite nonlinear auto-oscillator requires "
                    "method='hbm_s2' and regime='auto_oscillator'"
                )
            seed_angle = _override_number(
                stage_override, "seed_angle_rad", study.seed_angle_rad
            )
            frequency_seed = _override_number(
                stage_override, "frequency_seed_rad_s", study.frequency_seed_rad_s
            )
            current = _override_number(auto, "current_density_a_per_m2", None)
            power_rtol = _override_number(
                auto, "power_balance_rtol", study.power_balance_rtol
            )
            if None in (seed_angle, frequency_seed, current, power_rtol):
                raise ValueError(
                    "canonical rewrite received incomplete auto-oscillator inputs"
                )
            call_parts = [
                f"seed_angle_rad={_py_float_roundtrip(seed_angle)}",
                f"frequency_seed_rad_s={_py_float_roundtrip(frequency_seed)}",
                f"current_density_a_per_m2={_py_float_roundtrip(current)}",
                f"power_balance_rtol={_py_float_roundtrip(power_rtol)}",
            ]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            for key in (
                "second_current_density_a_per_m2",
                "second_seed_angle_rad",
                "second_frequency_seed_rad_s",
            ):
                if auto.get(key) is not None:
                    number = _override_number(auto, key, None)
                    if number is None:
                        raise ValueError(
                            f"canonical rewrite received invalid auto_oscillator {key}"
                        )
                    call_parts.append(f"{key}={_py_float_roundtrip(number)}")
            continuation = auto.get("continuation")
            if continuation is not None:
                if not isinstance(continuation, Mapping):
                    raise ValueError(
                        "canonical rewrite received invalid auto-oscillator PALC policy"
                    )
                call_parts.append(
                    "continuation=fm.PalcContinuationPolicy(**"
                    + format_literal(
                        dict(continuation),
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context="auto-oscillator PALC continuation",
                    )
                    + ")"
                )
            harmonics = _override_int(stage_override, "harmonics", study.harmonics)
            if harmonics is None:
                raise ValueError(
                    "canonical rewrite received invalid auto-oscillator harmonics"
                )
            if harmonics != 8:
                call_parts.append(f"harmonics={harmonics}")
            for key, fallback in (
                ("phase_samples", study.phase_samples),
                ("validation_samples", study.validation_samples),
            ):
                value = _override_int(stage_override, key, fallback)
                if value is not None:
                    call_parts.append(f"{key}={value}")
            output_count = _override_int(
                stage_override, "output_phase_count", study.output_phase_count
            )
            if output_count is None:
                raise ValueError(
                    "canonical rewrite received invalid auto-oscillator output_phase_count"
                )
            if output_count != 64:
                call_parts.append(f"output_phase_count={output_count}")
            residual_rtol = _override_number(
                stage_override, "llg_residual_rtol", study.llg_residual_rtol
            )
            if residual_rtol is None:
                raise ValueError(
                    "canonical rewrite received invalid auto-oscillator llg_residual_rtol"
                )
            if residual_rtol != 1e-8:
                call_parts.append(
                    f"llg_residual_rtol={_py_float_roundtrip(residual_rtol)}"
                )
            lines.append(
                "study.stages.add_nonlinear_auto_oscillator("
                + ", ".join(call_parts)
                + ")"
            )
            continue

        if isinstance(study, NonlinearDispersion):
            _validate_orbit_regime_fields(stage_override, regime="conservative_nnm")
            waveguide = stage_override.get("waveguide", study.waveguide)
            expected_method = "tw_bloch_s2" if waveguide is not None else "hbm_s2"
            authored_method = _override_string(
                stage_override, "method", expected_method
            )
            authored_regime = _override_string(
                stage_override, "regime", "conservative_nnm"
            )
            if authored_method != expected_method or authored_regime != "conservative_nnm":
                raise ValueError(
                    "canonical rewrite nonlinear dispersion method/regime do not match its waveguide"
                )
            seed_angle = _override_number(
                stage_override, "seed_angle_rad", study.seed_angle_rad
            )
            frequency_seed = _override_number(
                stage_override,
                "frequency_seed_rad_s",
                study.frequency_seed_rad_s,
            )
            if seed_angle is None or frequency_seed is None:
                raise ValueError("canonical rewrite received invalid nonlinear dispersion seeds")
            call_parts = [
                f"seed_angle_rad={_py_float_roundtrip(seed_angle)}",
                f"frequency_seed_rad_s={_py_float_roundtrip(frequency_seed)}",
            ]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            action_target = _override_number(
                stage_override,
                "action_target_j_s",
                study.action_target_j_s,
            )
            if action_target is not None:
                call_parts.append(
                    f"action_target_j_s={_py_float_roundtrip(action_target)}"
                )
            harmonics = _override_int(stage_override, "harmonics", study.harmonics)
            if harmonics is None:
                raise ValueError("canonical rewrite received invalid nonlinear dispersion harmonics")
            if harmonics != 8:
                call_parts.append(f"harmonics={harmonics}")
            for key, value in (
                ("phase_samples", study.phase_samples),
                ("validation_samples", study.validation_samples),
            ):
                resolved = _override_int(stage_override, key, value)
                if resolved is not None:
                    call_parts.append(f"{key}={resolved}")
            output_phase_count = _override_int(
                stage_override,
                "output_phase_count",
                study.output_phase_count,
            )
            if output_phase_count is None:
                raise ValueError("canonical rewrite received invalid nonlinear dispersion output_phase_count")
            if output_phase_count != 64:
                call_parts.append(f"output_phase_count={output_phase_count}")
            residual_rtol = _override_number(
                stage_override,
                "llg_residual_rtol",
                study.llg_residual_rtol,
            )
            if residual_rtol is None:
                raise ValueError("canonical rewrite received invalid nonlinear dispersion llg_residual_rtol")
            if residual_rtol != 1e-8:
                call_parts.append(
                    f"llg_residual_rtol={_py_float_roundtrip(residual_rtol)}"
                )
            if waveguide is not None:
                if not isinstance(waveguide, Mapping):
                    raise ValueError("canonical rewrite received an invalid nonlinear waveguide request")
                call_parts.append(
                    "waveguide="
                    + format_literal(
                        waveguide,
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context="nonlinear waveguide request",
                    )
                )
            lines.append(f"study.stages.add_nonlinear_dispersion({', '.join(call_parts)})")
            continue
        if isinstance(study, NonlinearFrequencyResponse):
            _validate_orbit_regime_fields(stage_override, regime="driven_frc")
            study_ir = study.to_ir()
            raw_response = stage_override.get("driven_response", study_ir["driven_response"])
            if not isinstance(raw_response, Mapping):
                raise ValueError("canonical rewrite received an invalid driven_response")
            if _override_string(stage_override, "method", "hbm_s2") != "hbm_s2":
                raise ValueError("canonical rewrite nonlinear frequency response requires method='hbm_s2'")
            if _override_string(stage_override, "regime", "driven_frc") != "driven_frc":
                raise ValueError("canonical rewrite nonlinear frequency response requires regime='driven_frc'")
            call_parts = ["method='hbm_s2'"]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            for key in ("frequency_start_hz", "frequency_stop_hz", "excitation_phase_rad"):
                fallback = raw_response.get(key)
                number = _override_number({key: fallback}, key, None)
                if number is None:
                    raise ValueError(
                        f"canonical rewrite received invalid nonlinear frequency response {key}"
                    )
                call_parts.append(f"{key}={_py_float_roundtrip(number)}")
            for key in (
                "excitation_field_a_per_m",
                "excitation_quadrature_field_a_per_m",
            ):
                vector = raw_response.get(key)
                if key == "excitation_quadrature_field_a_per_m" and vector is None:
                    vector = (0.0, 0.0, 0.0)
                if not isinstance(vector, (list, tuple)) or len(vector) != 3:
                    raise ValueError(
                        f"canonical rewrite received invalid nonlinear frequency response {key}"
                    )
                call_parts.append(
                    f"{key}="
                    + format_literal(
                        vector,
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context=key,
                    )
                )
            continuation = raw_response.get("continuation")
            if not isinstance(continuation, Mapping):
                raise ValueError("canonical rewrite received an invalid PALC continuation")
            call_parts.append(
                "continuation=fm.PalcContinuationPolicy(**"
                + format_literal(
                    dict(continuation),
                    style=DEFAULT_STYLE,
                    float_mode="roundtrip",
                    allow_none=False,
                    context="PALC continuation",
                )
                + ")"
            )
            harmonics = _override_int(stage_override, "harmonics", study.harmonics)
            if harmonics is None:
                raise ValueError("canonical rewrite received invalid nonlinear frequency response harmonics")
            if harmonics != 5:
                call_parts.append(f"harmonics={harmonics}")
            for key, value in (
                ("phase_samples", study.phase_samples),
                ("validation_samples", study.validation_samples),
            ):
                resolved = _override_int(stage_override, key, value)
                if resolved is not None:
                    call_parts.append(f"{key}={resolved}")
            output_phase_count = _override_int(
                stage_override,
                "output_phase_count",
                study.output_phase_count,
            )
            if output_phase_count is None:
                raise ValueError("canonical rewrite received invalid nonlinear frequency response output_phase_count")
            if output_phase_count != 64:
                call_parts.append(f"output_phase_count={output_phase_count}")
            residual_rtol = _override_number(
                stage_override,
                "llg_residual_rtol",
                study.llg_residual_rtol,
            )
            if residual_rtol is None:
                raise ValueError("canonical rewrite received invalid nonlinear frequency response llg_residual_rtol")
            if residual_rtol != 1e-8:
                call_parts.append(f"llg_residual_rtol={_py_float_roundtrip(residual_rtol)}")
            lines.append(
                "study.stages.add_nonlinear_frequency_response("
                + ", ".join(call_parts)
                + ")"
            )
            continue
        if isinstance(study, FloquetStability):
            expected_orbit_method = study.orbit_method or "hbm_s2"
            authored_orbit_method = _override_string(
                stage_override, "orbit_method", expected_orbit_method
            )
            if authored_orbit_method != expected_orbit_method:
                raise ValueError(
                    "canonical rewrite Floquet orbit_method does not match its source stage"
                )
            orbit_stage_id = _override_string(
                stage_override, "orbit_stage_id", study.orbit_stage_id
            )
            if not orbit_stage_id:
                raise ValueError("canonical rewrite received invalid Floquet orbit_stage_id")
            call_parts = [f"orbit_stage_id={_py_repr(orbit_stage_id)}"]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            selector = stage_override.get("arc_step_selector", study.arc_step_selector)
            if isinstance(selector, tuple):
                selector = list(selector)
            if selector != "last":
                call_parts.append(
                    "arc_step_selector="
                    + format_literal(
                        selector,
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context="Floquet arc step selector",
                    )
                )
            q_grid = stage_override.get(
                "modulation_q_grid",
                [list(vector) for vector in study.modulation_q_grid],
            )
            if q_grid != [[0.0, 0.0, 0.0]]:
                call_parts.append(
                    "modulation_q_grid="
                    + format_literal(
                        q_grid,
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context="Floquet modulation q grid",
                    )
                )
            for key, fallback, default in (
                # The builder default depends on the referenced orbit.
                ("hill_harmonics", study.hill_harmonics, None),
                ("num_exponents", study.num_exponents, 12),
            ):
                value = _override_int(stage_override, key, fallback)
                if value is None:
                    raise ValueError(f"canonical rewrite received invalid Floquet {key}")
                if value != default:
                    call_parts.append(f"{key}={value}")
            tolerance = _override_number(
                stage_override,
                "goldstone_multiplier_tol",
                study.goldstone_multiplier_tol,
            )
            if tolerance is None:
                raise ValueError("canonical rewrite received invalid goldstone_multiplier_tol")
            if tolerance != 1e-6:
                call_parts.append(
                    f"goldstone_multiplier_tol={_py_float_roundtrip(tolerance)}"
                )
            lines.append(
                f"study.stages.add_floquet_stability({', '.join(call_parts)})"
            )
            continue
        if isinstance(study, DispersiveNep):
            frequency_min = _override_number(
                stage_override, "frequency_min_hz", study.frequency_min_hz
            )
            frequency_max = _override_number(
                stage_override, "frequency_max_hz", study.frequency_max_hz
            )
            if frequency_min is None or frequency_max is None:
                raise ValueError("canonical rewrite received invalid Dispersive NEP frequency window")
            call_parts = [
                f"frequency_min_hz={_py_float_roundtrip(frequency_min)}",
                f"frequency_max_hz={_py_float_roundtrip(frequency_max)}",
            ]
            if stage.stage_id is not None:
                call_parts.insert(0, f"stage_id={_py_repr(stage.stage_id)}")
            equilibrium_source = _override_string(
                stage_override, "equilibrium_source", study.equilibrium_source
            ) or study.equilibrium_source
            if equilibrium_source != "relax":
                call_parts.append(f"equilibrium_source={_py_repr(equilibrium_source)}")
            k_vector = stage_override.get("k_vector", list(study.k_vector))
            if k_vector != [0.0, 0.0, 0.0] and k_vector != (0.0, 0.0, 0.0):
                call_parts.append(
                    "k_vector="
                    + format_literal(
                        k_vector,
                        style=DEFAULT_STYLE,
                        float_mode="roundtrip",
                        allow_none=False,
                        context="Dispersive NEP k vector",
                    )
                )
            provider = _override_string(stage_override, "provider", study.provider) or study.provider
            if provider != "finite_elastic_slab":
                call_parts.append(f"provider={_py_repr(provider)}")
            engine = _override_string(stage_override, "engine", study.engine) or study.engine
            if engine != "auto":
                call_parts.append(f"engine={_py_repr(engine)}")
            for key, fallback, default in (
                ("max_candidates", study.max_candidates, 24),
            ):
                value = _override_int(stage_override, key, fallback)
                if value is None:
                    raise ValueError(f"canonical rewrite received invalid Dispersive NEP {key}")
                if value != default:
                    call_parts.append(f"{key}={value}")
            for key, fallback, default in (
                ("backward_error_tol", study.backward_error_tol, 1e-8),
                ("min_magnetic_participation", study.min_magnetic_participation, 1e-8),
            ):
                value = _override_number(stage_override, key, fallback)
                if value is None:
                    raise ValueError(f"canonical rewrite received invalid Dispersive NEP {key}")
                if value != default:
                    call_parts.append(f"{key}={_py_float_roundtrip(value)}")
            equilibrium_mechanics = stage_override.get(
                "equilibrium_mechanics",
                stage.problem.equilibrium_mechanical_state.to_ir()
                if stage.problem.equilibrium_mechanical_state is not None
                else None,
            )
            if equilibrium_mechanics is not None:
                if not isinstance(equilibrium_mechanics, Mapping):
                    raise ValueError("canonical rewrite received invalid NEP equilibrium_mechanics")
                call_parts.append(
                    "equilibrium_mechanics="
                    + _render_equilibrium_mechanics_expr(equilibrium_mechanics)
                )
            lines.append(f"study.stages.add_dispersive_nep({', '.join(call_parts)})")
            continue
        if isinstance(study, Eigenmodes):
            raw_count = stage_override.get("eigen_count")
            if raw_count in (None, ""):
                count = study.count
            else:
                count = _positive_int(raw_count)
                if count is None:
                    raise ValueError("canonical rewrite received an invalid eigen_count")
            target = _override_string(stage_override, "eigen_target", study.target) or study.target
            default_operator = study.method or study.operator
            operator = _override_string(stage_override, "eigen_operator", default_operator) or default_operator
            include_demag_ov = stage_override.get("eigen_include_demag")
            include_demag = bool(include_demag_ov) if isinstance(include_demag_ov, bool) else study.include_demag
            equilibrium_source = _override_string(stage_override, "eigen_equilibrium_source", study.equilibrium_source) or study.equilibrium_source
            normalization = _override_string(stage_override, "eigen_normalization", study.normalization) or study.normalization
            eigen_damping_key = next(
                (key for key in ("eigen_damping_policy", "damping_policy") if key in stage_override),
                None,
            )
            damping_policy = (
                _text_value(stage_override[eigen_damping_key])
                if eigen_damping_key is not None and stage_override[eigen_damping_key] is not None
                else study.damping_policy
            )
            if not damping_policy:
                raise ValueError("eigen_damping_policy must be a non-empty string")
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
            if operator == "bdmm":
                call_parts.extend(["method='bdmm'", "operator='full_2x2'",
                                   f"basis={render_bloch_basis(stage_override, study.basis)}"])
            elif operator != "linearized_llg":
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
            tracking_raw = (
                stage_override.get("mode_tracking")
                if isinstance(stage_override.get("mode_tracking"), Mapping)
                else (study.mode_tracking.to_ir() if study.mode_tracking is not None else None)
            )
            if isinstance(tracking_raw, Mapping):
                from fullmag.runtime.script_builder.render import render_expression

                tracking_call = _render_mode_tracking_call(
                    tracking_raw,
                    meta=StatementMeta(domain="stages", surface="study" if is_study_surface else "flat"),
                )
                tracking_src = "".join(
                    render_expression(tracking_call, style=DEFAULT_STYLE, indent_level=0)
                )
                call_parts.append(f"mode_tracking={tracking_src}")
            call_parts.extend(_spectral_mechanics_args(study, stage_override, "eigen"))
            if is_study_surface:
                lines.append(f"study.stages.add_eigenmodes({', '.join(call_parts)})")
            else:
                lines.append(f"{_surface_call(surface, 'eigenmodes')}({', '.join(call_parts)})")
            continue
        if isinstance(study, FrequencyResponse):
            frequency_values = ", ".join(_py_number(float(freq)) for freq in study.frequencies_hz)
            call_parts = [f"frequencies_hz=[{frequency_values}]"]
            if is_study_surface and stage.stage_id is not None:
                call_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
            if study.excitation_field_au_per_m != (0.0, 0.0, 1.0):
                call_parts.append(
                    f"excitation_field_au_per_m={_py_tuple3(study.excitation_field_au_per_m)}"
                )
            if abs(study.excitation_phase_rad) > 1e-15:
                call_parts.append(f"excitation_phase_rad={_py_number(study.excitation_phase_rad)}")
            if study.excitation_spatial_profile is not None:
                sp = study.excitation_spatial_profile
                if getattr(sp, "kind", None) == "gaussian_spot":
                    sp_parts = [
                        f"center_m={_py_tuple3(sp.center_m)}",
                        f"sigma_m={_py_number(sp.sigma_m)}",
                    ]
                    if getattr(sp, "k_src_rad_per_m", (0.0, 0.0, 0.0)) != (0.0, 0.0, 0.0):
                        sp_parts.append(f"k_src_rad_per_m={_py_tuple3(sp.k_src_rad_per_m)}")
                    if getattr(sp, "region_id", None) is not None:
                        sp_parts.append(f"region_id={_py_repr(sp.region_id)}")
                    call_parts.append(
                        f"excitation_spatial_profile=fm.SpatialRfProfile.gaussian_spot({', '.join(sp_parts)})"
                    )
                elif getattr(sp, "kind", None) == "uniform":
                    call_parts.append("excitation_spatial_profile=fm.SpatialRfProfile.uniform()")
            call_parts.append(f"include_demag={study.include_demag!r}")
            equilibrium_source = _override_string(stage_override, "frequency_equilibrium_source", study.equilibrium_source) or study.equilibrium_source
            equilibrium_artifact = _override_string(stage_override, "frequency_equilibrium_artifact", study.equilibrium_artifact)
            if equilibrium_source != "provided":
                call_parts.append(f"equilibrium_source={_py_repr(equilibrium_source)}")
            if equilibrium_artifact is not None:
                call_parts.append(f"equilibrium_artifact={_py_repr(equilibrium_artifact)}")
            if study.normalization != "unit_l2":
                call_parts.append(f"normalization={_py_repr(study.normalization)}")
            frequency_damping_key = next(
                (key for key in ("frequency_damping_policy", "damping_policy") if key in stage_override),
                None,
            )
            frequency_damping = (
                _text_value(stage_override[frequency_damping_key])
                if frequency_damping_key is not None and stage_override[frequency_damping_key] is not None
                else study.damping_policy
            )
            if not frequency_damping:
                raise ValueError("frequency_damping_policy must be a non-empty string")
            if frequency_damping_key is not None or frequency_damping != "ignore":
                call_parts.append(f"damping_policy={_py_repr(frequency_damping)}")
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
                if study.solver_policy.preconditioner_workspace_bytes is not None:
                    call_parts.append(
                        f"solver_preconditioner_workspace_bytes={study.solver_policy.preconditioner_workspace_bytes}"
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
            call_parts.extend(_spectral_mechanics_args(study, stage_override, "frequency"))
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
            relax_mechanics = stage_override.get("mechanics", study.mechanics)
            relax_elastic_rtol = _override_number(stage_override, "elastic_rtol", study.elastic_rtol)
            relax_mech_solver = _override_string(
                stage_override, "mechanical_solver", study.mechanical_solver
            ) or study.mechanical_solver
            relax_mechanical_layout = (
                None
                if "mechanical_layout" in stage_override
                and stage_override["mechanical_layout"] is None
                else _override_string(
                    stage_override, "mechanical_layout", study.mechanical_layout
                )
            )
            if relax_mechanics is not None:
                call_parts.append(f"mechanics={_py_repr(relax_mechanics)}")
                if relax_elastic_rtol is not None and relax_elastic_rtol != 1e-10:
                    call_parts.append(f"elastic_rtol={_py_float_roundtrip(relax_elastic_rtol)}")
            if relax_mech_solver != "auto":
                call_parts.append(f"mechanical_solver={_py_repr(relax_mech_solver)}")
            if relax_mechanical_layout is not None:
                call_parts.append(
                    f"mechanical_layout={_py_repr(relax_mechanical_layout)}"
                )
            relax_kin = stage_override.get("kinematics", study.kinematics)
            if relax_kin is not None:
                call_parts.append(f"kinematics={_py_repr(relax_kin)}")
            relax_nmax = stage_override.get("newton_max_iterations", study.newton_max_iterations)
            if relax_nmax is not None:
                call_parts.append(f"newton_max_iterations={int(relax_nmax)}")
            relax_nrtol = _override_number(stage_override, "newton_rtol", study.newton_rtol)
            if relax_nrtol is not None:
                call_parts.append(f"newton_rtol={_py_float_roundtrip(relax_nrtol)}")
            relax_natol = _override_number(stage_override, "newton_atol", study.newton_atol)
            if relax_natol is not None:
                call_parts.append(f"newton_atol={_py_float_roundtrip(relax_natol)}")
            relax_lsteps = stage_override.get("load_steps", study.load_steps)
            if relax_lsteps is not None:
                call_parts.append(f"load_steps={int(relax_lsteps)}")
            if is_study_surface:
                if stage_level_constraints or isinstance(stage_override.get("constraints"), list):
                    from fullmag.runtime.script_builder.render import render_expression

                    relax_constraints = _stage_constraints_for(
                        stage_override,
                        stage_id=stage.stage_id,
                        stage_level_constraints=stage_level_constraints,
                        selections_by_id=selections_by_id,
                        meta=StatementMeta(
                            domain="stages",
                            stage_id=stage.stage_id,
                            surface="study",
                        ),
                    )
                    if relax_constraints:
                        rendered_constraints = ", ".join(
                            "\n".join(render_expression(expr, style=DEFAULT_STYLE))
                            for expr in relax_constraints
                        )
                        call_parts.append(f"constraints=[{rendered_constraints}]")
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
        if "static_field_probe" in stage.problem.runtime_metadata:
            quantity = stage_probe_quantity({
                "kind": "run",
                "until_seconds": until_seconds,
                "static_field_probe": stage.problem.runtime_metadata["static_field_probe"],
            })
            probe_parts = [f"quantity={_py_repr(quantity)}"]
            if stage.stage_id is not None:
                probe_parts.append(f"stage_id={_py_repr(stage.stage_id)}")
            method = "stages.add_static_probe" if stage.stage_id is not None else "static_probe"
            lines.append(f"study.{method}({', '.join(probe_parts)})")
            continue
        response = _run_spin_wave_response(stage.problem.runtime_metadata.get("spin_wave_response"))
        if response is not None and response != active_response:
            call = _surface_call(surface, "runtime_metadata")
            lines.append(f"{call}('spin_wave_response', {_python_literal(response)})")
            active_response = response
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
            run_mechanics = stage_override.get("mechanics", study.mechanics)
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
            run_mechanical_layout = (
                None
                if "mechanical_layout" in stage_override
                and stage_override["mechanical_layout"] is None
                else _override_string(
                    stage_override, "mechanical_layout", study.mechanical_layout
                )
            )
            run_rho_inf = _override_number(stage_override, "rho_inf", study.rho_inf)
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
            if run_mechanical_layout is not None:
                run_parts.append(
                    f"mechanical_layout={_py_repr(run_mechanical_layout)}"
                )
            if run_rho_inf is not None:
                run_parts.append(f"rho_inf={_py_float_roundtrip(run_rho_inf)}")
            run_kin = stage_override.get("kinematics", study.kinematics)
            if run_kin is not None:
                run_parts.append(f"kinematics={_py_repr(run_kin)}")
            run_nmax = stage_override.get("newton_max_iterations", study.newton_max_iterations)
            if run_nmax is not None:
                run_parts.append(f"newton_max_iterations={int(run_nmax)}")
            run_nrtol = _override_number(stage_override, "newton_rtol", study.newton_rtol)
            if run_nrtol is not None:
                run_parts.append(f"newton_rtol={_py_float_roundtrip(run_nrtol)}")
            run_natol = _override_number(stage_override, "newton_atol", study.newton_atol)
            if run_natol is not None:
                run_parts.append(f"newton_atol={_py_float_roundtrip(run_natol)}")
            run_lsteps = stage_override.get("load_steps", study.load_steps)
            if run_lsteps is not None:
                run_parts.append(f"load_steps={int(run_lsteps)}")
            if stage_level_constraints or isinstance(stage_override.get("constraints"), list):
                from fullmag.runtime.script_builder.render import render_expression

                run_constraints = _stage_constraints_for(
                    stage_override,
                    stage_id=stage.stage_id,
                    stage_level_constraints=stage_level_constraints,
                    selections_by_id=selections_by_id,
                    meta=StatementMeta(
                        domain="stages",
                        stage_id=stage.stage_id,
                        surface="study",
                    ),
                )
                if run_constraints:
                    rendered_constraints = ", ".join(
                        "\n".join(render_expression(expr, style=DEFAULT_STYLE))
                        for expr in run_constraints
                    )
                    run_parts.append(f"constraints=[{rendered_constraints}]")
            run_call = f"study.stages.add_run({', '.join(run_parts)})"
            run_autosave = _stage_autosave_with_override(stage_override, stage.autosave)
            if run_autosave is not None:
                run_call += _render_stage_autosave(run_autosave)
        else:
            run_call = f"{_surface_call(surface, 'run')}({_py_number(until_seconds)})"
        lines.extend(_with_run_damping(
            [run_call], _run_damping(stage, base_damping), magnet_vars_by_id
        ))
    for offset, extra_stage in enumerate(extra_scene_stages):
        if not is_study_surface:
            raise ValueError(
                "canonical rewrite appending stages requires the study API surface"
            )
        lines.extend(
            _render_scene_stage_bootstrap(
                extra_stage,
                index=len(stages) + offset,
                solver=solver_override,
                magnet_vars=magnet_vars,
                mask_renderer=mask_renderer,
                source_preparation_assets=source_preparation_assets,
            )
        )
    _render_external_field_change(lines, active_field, base_field, surface)
    if base_global_solver_call is not None:
        _emit_solver_transition(base_global_solver_call)
    return lines


def _normalize_hysteresis_stage_torque_tolerance(
    stage: Mapping[str, object],
) -> dict[str, object]:
    """Fold stage-level torque_tolerance / hysteresis_torque_tolerance into settle_pipeline."""
    stage_copy: dict[str, object] = dict(stage)
    stage_torque_tol = _finite_number(
        stage_copy.get("torque_tolerance", stage_copy.get("hysteresis_torque_tolerance"))
    )
    if stage_torque_tol is None or stage_torque_tol <= 0.0:
        return stage_copy
    raw_pipeline = stage_copy.get("settle_pipeline")
    if not isinstance(raw_pipeline, Mapping) or not raw_pipeline:
        stage_copy["settle_pipeline"] = {
            "kind": "sequence",
            "steps": [
                {
                    "kind": "relax",
                    "method": "llg_overdamped",
                    "alpha": 1.0,
                    "torque_tolerance": stage_torque_tol,
                    "max_steps": 10000,
                    "on_non_convergence": "continue_with_warning",
                }
            ],
        }
        return stage_copy
    pipeline_copy = dict(raw_pipeline)
    if isinstance(pipeline_copy.get("steps"), list):
        patched_steps = []
        for step in pipeline_copy["steps"]:
            if (
                isinstance(step, Mapping)
                and step.get("kind") in ("relax", "minimize")
                and step.get("torque_tolerance") is None
            ):
                patched_steps.append({**step, "torque_tolerance": stage_torque_tol})
            else:
                patched_steps.append(step)
        pipeline_copy["steps"] = patched_steps
    if isinstance(pipeline_copy.get("default"), Mapping):
        raw_default = pipeline_copy["default"]
        if (
            raw_default.get("kind") in ("relax", "minimize")
            and raw_default.get("torque_tolerance") is None
        ):
            pipeline_copy["default"] = {
                **raw_default,
                "torque_tolerance": stage_torque_tol,
            }
        elif isinstance(raw_default.get("steps"), list):
            patched_default_steps = []
            for step in raw_default["steps"]:
                if (
                    isinstance(step, Mapping)
                    and step.get("kind") in ("relax", "minimize")
                    and step.get("torque_tolerance") is None
                ):
                    patched_default_steps.append({**step, "torque_tolerance": stage_torque_tol})
                else:
                    patched_default_steps.append(step)
            pipeline_copy["default"] = {**raw_default, "steps": patched_default_steps}
    stage_copy["settle_pipeline"] = pipeline_copy
    return stage_copy


def _render_hysteresis_stage_args(study: Hysteresis) -> list[str]:
    return _render_hysteresis_payload_args(study.to_ir())


def _render_hysteresis_payload_args(payload: Mapping[str, object]) -> list[str]:
    args: list[str] = []
    for key in ("field_min_mT", "field_max_mT", "field_step_mT"):
        if payload.get(key) is not None:
            args.append(f"{key}={_py_number(float(payload[key]))}")
    if payload.get("field_values_mT") is not None:
        args.append(f"field_values_mT={_py_literal(payload['field_values_mT'])}")
    if payload.get("direction") is not None:
        args.append(f"direction={_py_literal(payload['direction'])}")
    if payload.get("orientation") is not None:
        args.append(f"orientation={_render_hysteresis_orientation(payload['orientation'])}")
    args.append(
        f"measurement_axis={_render_hysteresis_measurement_axis(payload.get('measurement_axis', 'field_axis'))}"
    )
    if payload.get("angular_family") is not None:
        args.append(f"angular_family={_render_hysteresis_angular_family(payload['angular_family'])}")
    args.append(f"initial_protocol={_py_repr(str(payload.get('initial_protocol') or 'positive_saturation'))}")
    if payload.get("initial_state_ref") not in (None, ""):
        args.append(f"initial_state_ref={_py_repr(str(payload['initial_state_ref']))}")
    if payload.get("saturation") is not None:
        args.append(f"saturation={_render_hysteresis_saturation(payload['saturation'])}")
    args.append(f"branch_mode={_py_repr(str(payload.get('branch_mode') or 'major_loop'))}")
    if payload.get("settle_pipeline") is not None:
        args.append(f"settle_pipeline={_render_hysteresis_settle_pipeline(payload['settle_pipeline'])}")
    if payload.get("storage") is not None:
        args.append(f"storage={_render_hysteresis_storage(payload['storage'])}")
    if payload.get("field_schedule") is not None:
        args.append(f"field_schedule={_render_hysteresis_field_schedule(payload['field_schedule'])}")
    if payload.get("schedule_refinements") is not None:
        args.append(
            f"schedule_refinements={_render_hysteresis_field_windows(payload['schedule_refinements'])}"
        )
    if payload.get("adaptive_refinement") is not None:
        args.append(
            f"adaptive_refinement={_render_hysteresis_adaptive_refinement(payload['adaptive_refinement'])}"
        )
    if payload.get("auto_field_schedule") is not None:
        args.append(
            f"auto_field_schedule={_render_hysteresis_auto_field_schedule(payload['auto_field_schedule'])}"
        )
    if payload.get("minor_loops") is not None:
        args.append(f"minor_loops={_render_hysteresis_minor_loops(payload['minor_loops'])}")
    if payload.get("record_electrical") is True:
        args.append("record_electrical=True")
    if payload.get("per_layer_magnetization") is True:
        args.append("per_layer_magnetization=True")
    if payload.get("dc_bias_current") not in (None, 0.0):
        args.append(f"dc_bias_current={_py_number(float(payload['dc_bias_current']))}")
    if payload.get("circuit_id") not in (None, ""):
        args.append(f"circuit_id={_py_repr(str(payload['circuit_id']))}")
    if payload.get("bias_field_mT") is not None:
        bias = tuple(float(component) for component in payload["bias_field_mT"])  # type: ignore[union-attr]
        args.append(f"bias_field_mT={_py_literal(bias)}")
    if payload.get("supervisor") is not None:
        args.append(f"supervisor={_render_hysteresis_supervisor(payload['supervisor'])}")
    return args


def _iv_sweep_kwargs_items(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[tuple[str, object]]:
    items: list[tuple[str, object]] = [
        ("mode", str(payload.get("mode") or "voltage")),
        ("schedule", [float(v) for v in (payload.get("schedule") or [])]),  # type: ignore[union-attr]
    ]
    if payload.get("circuit_id") is not None:
        items.append(("circuit_id", str(payload["circuit_id"])))
    if payload.get("settle_policy") is not None:
        items.append(("settle_policy", str(payload["settle_policy"])))
    if payload.get("stop_on_breakdown_ratio") is not None:
        items.append(("stop_on_breakdown_ratio", float(payload["stop_on_breakdown_ratio"])))
    if isinstance(payload.get("record_per_layer_magnetization"), bool):
        items.append(("record_per_layer_magnetization", bool(payload["record_per_layer_magnetization"])))
    if stage_id is not None:
        items.append(("stage_id", stage_id))
    return items


def _bias_current_sweep_kwargs_items(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[tuple[str, object]]:
    items: list[tuple[str, object]] = [
        ("currents_a", [float(v) for v in (payload.get("currents_a") or [])]),  # type: ignore[union-attr]
    ]
    if payload.get("transient_discard_s") is not None:
        items.append(("transient_discard_s", float(payload["transient_discard_s"])))
    if payload.get("window_duration_s") is not None:
        items.append(("window_duration_s", float(payload["window_duration_s"])))
    if payload.get("circuit_id") is not None:
        items.append(("circuit_id", str(payload["circuit_id"])))
    if isinstance(payload.get("record_psd"), bool):
        items.append(("record_psd", bool(payload["record_psd"])))
    if isinstance(payload.get("record_vortex_core"), bool):
        items.append(("record_vortex_core", bool(payload["record_vortex_core"])))
    if stage_id is not None:
        items.append(("stage_id", stage_id))
    return items


def _rf_frequency_sweep_kwargs_items(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[tuple[str, object]]:
    raw_power = payload.get("rf_power_dbm", -20.0)
    power_val: object = (
        [float(v) for v in raw_power]
        if isinstance(raw_power, Sequence) and not isinstance(raw_power, (str, bytes))
        else float(raw_power)  # type: ignore[arg-type]
    )
    items: list[tuple[str, object]] = [
        ("frequencies_hz", [float(v) for v in (payload.get("frequencies_hz") or [])]),  # type: ignore[union-attr]
        ("rf_power_dbm", power_val),
    ]
    if payload.get("circuit_id") is not None:
        items.append(("circuit_id", str(payload["circuit_id"])))
    raw_fv = payload.get("field_vector_T")
    if isinstance(raw_fv, Sequence) and not isinstance(raw_fv, (str, bytes)) and len(raw_fv) == 3:
        items.append(("field_vector_T", tuple(float(c) for c in raw_fv)))
    raw_fs = payload.get("field_schedule_t")
    if isinstance(raw_fs, Sequence) and not isinstance(raw_fs, (str, bytes)):
        items.append(
            ("field_schedule_t", [tuple(float(c) for c in v) for v in raw_fs])  # type: ignore[union-attr]
        )
    if payload.get("dc_bias_current") not in (None, 0.0):
        items.append(("dc_bias_current", float(payload["dc_bias_current"])))
    if payload.get("transient_cycles") is not None:
        items.append(("transient_cycles", int(payload["transient_cycles"])))
    if payload.get("average_cycles") is not None:
        items.append(("average_cycles", int(payload["average_cycles"])))
    if isinstance(payload.get("lockin_demodulation"), bool):
        items.append(("lockin_demodulation", bool(payload["lockin_demodulation"])))
    if isinstance(payload.get("record_spatial_fft_snapshots"), bool):
        items.append(
            ("record_spatial_fft_snapshots", bool(payload["record_spatial_fft_snapshots"]))
        )
    if stage_id is not None:
        items.append(("stage_id", stage_id))
    return items


def _render_iv_sweep_payload_args(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[str]:
    return [f"{k}={_py_literal(v)}" for k, v in _iv_sweep_kwargs_items(payload, stage_id=stage_id)]


def _render_bias_current_sweep_payload_args(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[str]:
    return [
        f"{k}={_py_literal(v)}"
        for k, v in _bias_current_sweep_kwargs_items(payload, stage_id=stage_id)
    ]


def _render_rf_frequency_sweep_payload_args(
    payload: Mapping[str, object], *, stage_id: str | None = None
) -> list[str]:
    return [
        f"{k}={_py_literal(v)}"
        for k, v in _rf_frequency_sweep_kwargs_items(payload, stage_id=stage_id)
    ]


def _render_hysteresis_orientation(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = str(payload.get("kind") or "")
    if kind == "preset":
        return f"fm.FieldOrientation.preset({_py_repr(str(payload.get('preset_name') or ''))})"
    if kind == "sample":
        theta_val = payload.get("theta_deg", payload.get("theta", 0.0))
        phi_val = payload.get("phi_deg", payload.get("phi", 0.0))
        return (
            "fm.FieldOrientation.sample("
            f"theta_deg={_py_number(float(theta_val))}, "
            f"phi_deg={_py_number(float(phi_val))})"
        )
    if kind in ("global", "global_vector"):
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


def _render_hysteresis_auto_field_schedule(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"mode={_py_repr(str(payload.get('mode', 'physics_and_probe')))}",
        f"auto_min={_py_literal(bool(payload.get('auto_min', True)))}",
        f"auto_max={_py_literal(bool(payload.get('auto_max', True)))}",
        f"auto_step={_py_literal(bool(payload.get('auto_step', True)))}",
        f"margin_factor={_py_number(float(payload.get('margin_factor', 1.25)))}",
        f"target_points_per_branch={int(payload.get('target_points_per_branch', 21))}",
        f"enable_adaptive_refinement={_py_literal(bool(payload.get('enable_adaptive_refinement', True)))}",
        f"adaptive_min_step_ratio={_py_number(float(payload.get('adaptive_min_step_ratio', 0.1)))}",
        f"angular_policy={_py_repr(str(payload.get('angular_policy', 'per_variant')))}",
    ]
    if payload.get("max_probe_field_mT") is not None:
        kwargs.append(
            f"max_probe_field_mT={_py_number(float(payload['max_probe_field_mT']))}"
        )
    return "fm.AutoFieldSchedule(" + ", ".join(kwargs) + ")"


def _render_hysteresis_adaptive_field_step(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"enable_shrink={_py_literal(bool(payload.get('enable_shrink', True)))}",
        f"enable_grow={_py_literal(bool(payload.get('enable_grow', True)))}",
    ]
    if payload.get("min_step_mT") is not None:
        kwargs.append(f"min_step_mT={_py_number(float(payload['min_step_mT']))}")
    if payload.get("max_step_mT") is not None:
        kwargs.append(f"max_step_mT={_py_number(float(payload['max_step_mT']))}")
    kwargs.extend([
        f"max_dm={_py_number(float(payload.get('max_dm', 0.06)))}",
        f"max_angle_deg={_py_number(float(payload.get('max_angle_deg', 15.0)))}",
        f"max_structural_energy_jump_rel={_py_number(float(payload.get('max_structural_energy_jump_rel', 0.10)))}",
        f"flat_dm={_py_number(float(payload.get('flat_dm', 0.004)))}",
        f"flat_chi_per_mT={_py_number(float(payload.get('flat_chi_per_mT', 0.001)))}",
        f"flat_streak={int(payload.get('flat_streak', 3))}",
        f"grow_factor={_py_number(float(payload.get('grow_factor', 1.6)))}",
        f"shrink_factor={_py_number(float(payload.get('shrink_factor', 0.5)))}",
        f"rollback_depth={int(payload.get('rollback_depth', 2))}",
    ])
    preserved = payload.get("preserve_exact_fields_mT")
    if preserved is not None:
        preserved_tuple = tuple(float(v) for v in preserved)  # type: ignore[union-attr]
        kwargs.append(f"preserve_exact_fields_mT={_py_literal(preserved_tuple)}")
    return "fm.AdaptiveFieldStep(" + ", ".join(kwargs) + ")"


def _render_hysteresis_saddle_probe(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"policy={_py_repr(str(payload.get('policy', 'auto')))}",
        f"angle_rad={_py_number(float(payload.get('angle_rad', 0.02)))}",
        f"include_low_k_modes={_py_literal(bool(payload.get('include_low_k_modes', True)))}",
        f"min_energy_drop_rel={_py_number(float(payload.get('min_energy_drop_rel', 1e-6)))}",
        f"min_energy_drop_abs_j={_py_number(float(payload.get('min_energy_drop_abs_j', 1e-22)))}",
        f"probe_every_n_locked={int(payload.get('probe_every_n_locked', 2))}",
        f"seed={int(payload.get('seed', 1337))}",
    ]
    return "fm.SaddleProbe(" + ", ".join(kwargs) + ")"


def _render_hysteresis_thermal_kick(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"policy={_py_repr(str(payload.get('policy', 'auto')))}",
        f"temperature_K={_py_number(float(payload.get('temperature_K', 150.0)))}",
        f"duration_s={_py_number(float(payload.get('duration_s', 50e-12)))}",
        f"timestep_s={_py_number(float(payload.get('timestep_s', 1e-13)))}",
        f"quench_to_zero_K={_py_literal(bool(payload.get('quench_to_zero_K', True)))}",
        f"seed={int(payload.get('seed', 271828))}",
    ]
    return "fm.ThermalKickPolicy(" + ", ".join(kwargs) + ")"


def _render_hysteresis_isothermal(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"temperature_K={_py_number(float(payload['temperature_K']))}",
        f"dwell_time_s={_py_number(float(payload.get('dwell_time_s', 500e-12)))}",
        f"average_window_s={_py_number(float(payload.get('average_window_s', 100e-12)))}",
        f"timestep_s={_py_number(float(payload.get('timestep_s', 1e-13)))}",
        f"seed={int(payload.get('seed', 42))}",
    ]
    return "fm.IsothermalPolicy(" + ", ".join(kwargs) + ")"


def _render_hysteresis_grains_preset(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"grain_size_m={_py_number(float(payload.get('grain_size_m', 25e-9)))}",
        f"seed={int(payload.get('seed', 1337))}",
        f"ms_std_rel={_py_number(float(payload.get('ms_std_rel', 0.03)))}",
        f"ku1_std_rel={_py_number(float(payload.get('ku1_std_rel', 0.05)))}",
        f"axis_distribution={_py_repr(str(payload.get('axis_distribution', 'cone')))}",
        f"cone_angle_rad={_py_number(float(payload.get('cone_angle_rad', 0.05)))}",
        f"gb_exchange_scale={_py_number(float(payload.get('gb_exchange_scale', 1.0)))}",
    ]
    if payload.get("object_ids") is not None:
        ids = tuple(str(oid) for oid in payload["object_ids"])  # type: ignore[union-attr]
        kwargs.append(f"object_ids={_py_literal(ids)}")
    return "fm.GrainsPreset(" + ", ".join(kwargs) + ")"


def _render_hysteresis_nucleation_spot(value: object) -> str:
    payload = _normalize_mapping(value)
    pos = tuple(float(c) for c in payload.get("position_frac", (0.25, 0.25, 0.5)))  # type: ignore[union-attr]
    kwargs = [
        f"position_frac={_py_literal(pos)}",
        f"radius_m={_py_number(float(payload.get('radius_m', 20e-9)))}",
        f"parameter={_py_repr(str(payload.get('parameter', 'auto')))}",
        f"scale={_py_number(float(payload.get('scale', 0.85)))}",
    ]
    if payload.get("object_id") is not None:
        kwargs.append(f"object_id={_py_repr(str(payload['object_id']))}")
    return "fm.NucleationSpot(" + ", ".join(kwargs) + ")"


def _render_hysteresis_supervisor_budget(value: object) -> str:
    payload = _normalize_mapping(value)
    kwargs = [
        f"max_rollbacks_per_branch={int(payload.get('max_rollbacks_per_branch', 40))}",
        f"max_probes_per_branch={int(payload.get('max_probes_per_branch', 16))}",
        f"max_points_per_branch={int(payload.get('max_points_per_branch', 500))}",
        f"max_restarts={int(payload.get('max_restarts', 1))}",
    ]
    return "fm.SupervisorBudget(" + ", ".join(kwargs) + ")"


def _render_hysteresis_supervisor(value: object) -> str:
    from fullmag.model.study import HysteresisSupervisor

    sup = (
        value
        if isinstance(value, HysteresisSupervisor)
        else HysteresisSupervisor.from_ir(value)  # type: ignore[arg-type]
    )
    if sup == HysteresisSupervisor.off():
        return "fm.HysteresisSupervisor.off()"
    if sup == HysteresisSupervisor.conservative():
        return "fm.HysteresisSupervisor.conservative()"
    if sup == HysteresisSupervisor.auto():
        return "fm.HysteresisSupervisor.auto()"
    if sup == HysteresisSupervisor.pbc_realistic():
        return "fm.HysteresisSupervisor.pbc_realistic()"

    payload = sup.to_ir()
    kwargs = [f"mode={_py_repr(str(payload['mode']))}"]
    if payload.get("adaptive_step") is not None:
        kwargs.append(
            f"adaptive_step={_render_hysteresis_adaptive_field_step(payload['adaptive_step'])}"
        )
    if payload.get("solver_escalation") is not None:
        kwargs.append(f"solver_escalation={_py_repr(str(payload['solver_escalation']))}")
    if payload.get("perturbation_probe") is not None:
        kwargs.append(
            f"perturbation_probe={_render_hysteresis_saddle_probe(payload['perturbation_probe'])}"
        )
    if payload.get("thermal_kick") is not None:
        kwargs.append(
            f"thermal_kick={_render_hysteresis_thermal_kick(payload['thermal_kick'])}"
        )
    if payload.get("isothermal") is not None:
        kwargs.append(
            f"isothermal={_render_hysteresis_isothermal(payload['isothermal'])}"
        )
    if payload.get("grains_policy") is not None:
        kwargs.append(f"grains_policy={_py_repr(str(payload['grains_policy']))}")
    if payload.get("grains_preset") is not None:
        kwargs.append(
            f"grains_preset={_render_hysteresis_grains_preset(payload['grains_preset'])}"
        )
    if payload.get("nucleation_spot_policy") is not None:
        kwargs.append(
            f"nucleation_spot_policy={_py_repr(str(payload['nucleation_spot_policy']))}"
        )
    if payload.get("nucleation_spot") is not None:
        kwargs.append(
            f"nucleation_spot={_render_hysteresis_nucleation_spot(payload['nucleation_spot'])}"
        )
    if payload.get("budget") is not None:
        kwargs.append(
            f"budget={_render_hysteresis_supervisor_budget(payload['budget'])}"
        )
    return "fm.HysteresisSupervisor(" + ", ".join(kwargs) + ")"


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
    if "steps" in payload and "kind" not in payload:
        wrapped_steps = payload.get("steps")
        if isinstance(wrapped_steps, list) and wrapped_steps:
            payload = _normalize_mapping(wrapped_steps[0])
    kind = str(payload.get("kind") or "")
    class_spec = {
        "relax": (
            "RelaxStep",
            (
                "method", "alpha", "torque_tolerance", "max_steps",
                "applies_to", "stop_criteria", "timestep_s",
                "max_pseudotime_s", "max_physical_time_s",
                "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
            ),
        ),
        "minimize": (
            "MinimizeStep",
            (
                "method", "torque_tolerance", "energy_tolerance", "max_steps",
                "applies_to", "stop_criteria", "timestep_s",
                "max_pseudotime_s", "max_physical_time_s",
                "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
            ),
        ),
        "dynamics_settle": (
            "DynamicsSettleStep",
            (
                "method", "damping", "max_steps",
                "applies_to", "stop_criteria", "timestep_s",
                "max_pseudotime_s", "max_physical_time_s",
                "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
            ),
        ),
        "dynamics": (
            "DynamicsSettleStep",
            (
                "method", "damping", "max_steps",
                "applies_to", "stop_criteria", "timestep_s",
                "max_pseudotime_s", "max_physical_time_s",
                "on_non_convergence", "retry_timestep_scale", "retry_max_attempts",
            ),
        ),
    }.get(kind)
    if class_spec is None:
        raise ValueError(f"unsupported hysteresis settle step kind {kind!r}")
    class_name, allowed_keys = class_spec
    if class_name == "DynamicsSettleStep" and payload.get("damping") is None and payload.get("alpha") is not None:
        payload = {**payload, "damping": payload["alpha"]}
    args: list[str] = []
    for key in allowed_keys:
        if key not in payload:
            continue
        value = payload[key]
        if value is None:
            continue
        if isinstance(value, str):
            args.append(f"{key}={_py_repr(value)}")
        elif isinstance(value, bool):
            args.append(f"{key}={_py_literal(value)}")
        elif isinstance(value, int):
            args.append(f"{key}={value}")
        elif isinstance(value, float):
            args.append(f"{key}={_py_number(value)}")
        else:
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


def _validate_orbit_regime_fields(stage: Mapping[str, object], *, regime: str) -> None:
    """Reject contradictory inputs before either script export can discard them."""
    if regime == "driven_frc":
        excluded = (
            "seed_angle_rad", "frequency_seed_rad_s", "action_target_j_s",
            "waveguide", "auto_oscillator",
        )
    elif regime == "auto_oscillator":
        excluded = ("action_target_j_s", "waveguide", "driven_response")
    else:
        excluded = ("driven_response", "auto_oscillator")
    for key in excluded:
        if stage.get(key) not in (None, ""):
            raise ValueError(f"{regime} does not accept nonlinear_dispersion field '{key}'")
    response = stage.get("driven_response")
    if regime == "driven_frc" and isinstance(response, Mapping):
        unsupported = set(response) - {
            "frequency_start_hz", "frequency_stop_hz", "excitation_field_a_per_m",
            "excitation_quadrature_field_a_per_m", "excitation_phase_rad", "continuation",
        }
        if unsupported:
            raise ValueError(
                "driven_response contains unsupported field(s): "
                + ", ".join(sorted(str(key) for key in unsupported))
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
        elif isinstance(stage.problem.study, Hysteresis):
            expected_kind = "hysteresis"
        elif isinstance(
            stage.problem.study,
            (NonlinearAutoOscillator, NonlinearDispersion, NonlinearFrequencyResponse),
        ):
            expected_kind = "nonlinear_dispersion"
        elif isinstance(stage.problem.study, FloquetStability):
            expected_kind = "floquet_stability"
        elif isinstance(stage.problem.study, DispersiveNep):
            expected_kind = "dispersive_nep"
        else:
            expected_kind = "run"
    override_kind = override.get("kind")
    if isinstance(override_kind, str) and override_kind and override_kind != expected_kind:
        return {}
    if expected_kind in {"nonlinear_dispersion", "floquet_stability", "dispersive_nep"}:
        for key in (
            "harmonics", "phase_samples", "validation_samples", "output_phase_count",
            "hill_harmonics", "num_exponents", "max_candidates",
        ):
            value = override.get(key)
            if value not in (None, "") and (isinstance(value, bool) or _positive_int(value) is None):
                raise ValueError(f"canonical rewrite received invalid {expected_kind} {key}")
    return override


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
        f"fm.KPoint({_py_repr(label)}, {_py_lattice_tuple(vector)})"
        for label, vector in points
    )
    return (
        f"fm.KPath(points=[{rendered_points}], "
        f"samples_per_segment={samples!r}"
        f"{', closed=True' if closed else ''})"
    )


def _render_spatial_rf_profile_expr(raw: Mapping[str, object]) -> str | None:
    kind = str(raw.get("kind") or "").strip().lower()
    if kind == "uniform":
        return "fm.SpatialRfProfile.uniform()"
    if kind == "gaussian_spot":
        center = raw.get("center_m")
        sigma = raw.get("sigma_m")
        if (
            not isinstance(center, Sequence)
            or isinstance(center, (str, bytes))
            or len(center) != 3
            or sigma is None
        ):
            return None
        sp_parts = [
            f"center_m={_py_tuple3(tuple(float(c) for c in center))}",
            f"sigma_m={_py_number(float(sigma))}",
        ]
        k_src = raw.get("k_src_rad_per_m")
        if (
            isinstance(k_src, Sequence)
            and not isinstance(k_src, (str, bytes))
            and len(k_src) == 3
        ):
            k_tuple = tuple(float(c) for c in k_src)
            if k_tuple != (0.0, 0.0, 0.0):
                sp_parts.append(f"k_src_rad_per_m={_py_tuple3(k_tuple)}")
        region_id = raw.get("region_id")
        if isinstance(region_id, str) and region_id.strip():
            sp_parts.append(f"region_id={_py_repr(region_id.strip())}")
        return f"fm.SpatialRfProfile.gaussian_spot({', '.join(sp_parts)})"
    return None


def _render_k_sampling_expr(value: object | None) -> str | None:
    if value is None:
        return None
    if isinstance(value, Mapping):
        payload: dict[str, object] | None = dict(value)
    else:
        try:
            raw_payload = serialize_k_sampling(value)
        except ValueError:
            return None
        payload = dict(raw_payload) if isinstance(raw_payload, Mapping) else None
    if payload is None:
        return None
    if payload.get("kind") == "single":
        k_vector = payload.get("k_vector")
        if not isinstance(k_vector, (list, tuple)) or len(k_vector) != 3:
            return None
        return _py_lattice_tuple(k_vector)
    if payload.get("kind") == "path":
        points = payload.get("points")
        samples = payload.get("samples_per_segment")
        if not isinstance(points, (list, tuple)) or not isinstance(samples, (list, tuple)):
            return None
        rendered_points: list[str] = []
        for point in points:
            if not isinstance(point, Mapping):
                return None
            k_vector = point.get("k_vector")
            if not isinstance(k_vector, (list, tuple)) or len(k_vector) != 3:
                return None
            rendered_points.append(
                f"fm.KPoint({_py_literal(point.get('label'))}, {_py_lattice_tuple(k_vector)})"
            )
        args = [
            f"points=[{', '.join(rendered_points)}]",
            f"samples_per_segment={list(samples)!r}",
        ]
        if payload.get("closed") is True:
            args.append("closed=True")
        return f"fm.KPath({', '.join(args)})"
    return None


def _py_bias_field_sweep_samples_literal(samples: Sequence[Sequence[float]]) -> str:
    return "[" + ", ".join(
        "(" + ", ".join(format_float_roundtrip(component) for component in sample) + ")"
        for sample in samples
    ) + "]"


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
        "mechanical_interfaces": [iface.to_ir() for iface in problem.mechanical_interfaces],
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


def _validate_energy_terms(
    problem: Problem,
    *,
    overrides: Mapping[str, object] | None = None,
) -> None:
    exchange_count = 0
    demag_count = 0
    zeeman_count = 0
    interfacial_dmi_count = 0
    bulk_dmi_count = 0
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
            interfacial_dmi_count += 1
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
            bulk_dmi_count += 1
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
    if (interfacial_dmi_count or bulk_dmi_count) and rotated_dmi_count:
        raise ValueError(
            "canonical flat-script rewrite does not support mixed conventional and rotated DMI terms"
        )
    if (
        zeeman_count > 1
        or interfacial_dmi_count > 1
        or bulk_dmi_count > 1
        or rotated_dmi_count > 1
    ):
        raise ValueError(
            "canonical flat-script rewrite does not yet support multiple Zeeman or DMI terms"
        )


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


def _render_stage_autosave_dict_suffix(autosave: Mapping[str, object]) -> CallStmt | None:
    """Build a `.autosave(fm.StageAutosave(...))` MethodChain CallStmt from a plain dict."""
    parts: list[tuple[str, object]] = []
    target = str(autosave.get("target") or "main")
    if target != "main":
        parts.append(("target", target))
    layout = str(autosave.get("layout") or "continuous")
    if layout != "continuous":
        parts.append(("layout", layout))
    fmt = str(autosave.get("format") or "zarr")
    if fmt != "zarr":
        parts.append(("format", fmt))
    raw_table = autosave.get("table")
    if isinstance(raw_table, Mapping):
        t_parts: list[tuple[str, object]] = []
        if isinstance(raw_table.get("every_steps"), int) and not isinstance(raw_table.get("every_steps"), bool):
            t_parts.append(("every_steps", raw_table["every_steps"]))
        else:
            sp = _requested_sampling_period_from_ir(raw_table, "sample_period_s")
            if sp is not None:
                t_parts.append(("t_sampl", sp))
        if isinstance(raw_table.get("quantities"), list):
            t_parts.append(("quantities", list(raw_table["quantities"])))
        if isinstance(raw_table.get("expressions"), list) and raw_table["expressions"]:
            t_parts.append(("expressions", list(raw_table["expressions"])))
        if str(raw_table.get("table_id") or "default") != "default":
            t_parts.append(("table_id", str(raw_table["table_id"])))
        if t_parts:
            parts.append(
                (
                    "table",
                    CallStmt(
                        callee="fm.TableAutosave",
                        kwargs=tuple(t_parts),
                        meta=StatementMeta(domain="stages"),
                    ),
                )
            )
    raw_fields = autosave.get("fields")
    if isinstance(raw_fields, list) and raw_fields:
        field_calls: list[CallStmt] = []
        for rf in raw_fields:
            if not isinstance(rf, Mapping):
                continue
            qty = str(rf.get("quantity") or "")
            if qty == "magnetization":
                qty = "m"
            es = _positive_int(rf.get("every_steps"))
            ev = _requested_sampling_period_from_ir(rf, "every_seconds")
            if not qty or (es is None and ev is None):
                continue
            cadence_kw = ("every_steps", es) if es is not None else ("every", ev)
            field_calls.append(
                CallStmt(
                    callee="fm.FieldAutosave",
                    args=(qty,),
                    kwargs=(cadence_kw,),
                    meta=StatementMeta(domain="stages"),
                )
            )
        if field_calls:
            parts.append(("fields", field_calls))
    if not parts:
        return None
    return CallStmt(
        callee="autosave",
        args=(
            CallStmt(
                callee="fm.StageAutosave",
                kwargs=tuple(parts),
                meta=StatementMeta(domain="stages"),
            ),
        ),
        meta=StatementMeta(domain="stages"),
    )


_TIMESTEP_POLICY_SOLVER_KEYS: frozenset[str] = frozenset(
    {"fixed_timestep", "adaptive_timestep", "max_err", "dt_initial", "dt_min", "dt_max"}
)
_ADAPTIVE_CAPABLE_INTEGRATORS: frozenset[str] = frozenset({"auto", "rk23", "rk45"})


def _normalize_solver_dict(solver: object) -> dict[str, object]:
    if not isinstance(solver, Mapping):
        return {}
    normalized: dict[str, object] = {}
    integrator = solver.get("integrator")
    if isinstance(integrator, str) and integrator.strip():
        normalized["integrator"] = integrator.strip()
    fixed_dt = _number_or_none(solver.get("fixed_timestep", solver.get("fix_dt", solver.get("dt"))))
    adaptive = solver.get("adaptive_timestep")
    if fixed_dt is not None:
        normalized["fixed_timestep"] = fixed_dt
    elif isinstance(adaptive, Mapping) and adaptive:
        if adaptive.get("_restore_default") is True:
            normalized["adaptive_timestep"] = {"_restore_default": True}
        else:
            norm_adapt: dict[str, object] = dict(
                normalize_adaptive_timestep_fields(
                    adaptive, context="stage.solver.adaptive_timestep"
                )
            )
            mode = adaptive.get("tolerance_mode")
            if isinstance(mode, str) and mode.strip():
                norm_adapt["tolerance_mode"] = mode.strip()
            if norm_adapt:
                if (
                    mode == "max_error"
                    and "atol" in norm_adapt
                    and norm_adapt.get("rtol", 0.0) == 0.0
                    and norm_adapt.get("safety", 0.9) == 0.9
                    and norm_adapt.get("growth_limit", 2.0) == 2.0
                    and norm_adapt.get("shrink_limit", 0.2) == 0.2
                    and "max_spin_rotation" not in norm_adapt
                    and "norm_tolerance" not in norm_adapt
                ):
                    normalized["max_err"] = norm_adapt["atol"]
                    for key in ("dt_initial", "dt_min", "dt_max"):
                        if key in norm_adapt:
                            normalized[key] = norm_adapt[key]
                else:
                    normalized["adaptive_timestep"] = norm_adapt
    else:
        max_err = _number_or_none(solver.get("max_err", solver.get("max_error")))
        if max_err is not None:
            normalized["max_err"] = max_err
        for key in ("dt_initial", "dt_min", "dt_max"):
            val = _number_or_none(solver.get(key))
            if val is not None:
                normalized[key] = val
    gamma = _number_or_none(solver.get("gamma"))
    if gamma is not None:
        normalized["gamma"] = gamma
    g_val = _number_or_none(solver.get("g"))
    if g_val is not None:
        normalized["g"] = g_val
    demag_interval = _number_or_none(solver.get("demag_interval_s"))
    if demag_interval is not None:
        normalized["demag_interval_s"] = demag_interval
    return normalized


def _solver_signature(solver: Mapping[str, object]) -> str | None:
    if not solver:
        return None
    return repr(sorted(solver.items()))


def _solver_transition_dict(
    active_solver: Mapping[str, object],
    desired_solver: Mapping[str, object],
) -> dict[str, object] | None:
    """Build the minimal solver dict needed to transition from ``active_solver`` to ``desired_solver``.

    Handles transitions back to an empty/default ``base_solver`` after a stage set
    a local ``fixed_timestep`` or ``integrator``, emitting an explicit
    ``integrator="auto", adaptive_timestep=fm.AdaptiveTimestep()`` restoration so
    ``fix_dt`` never leaks into subsequent stages.
    """
    if _solver_signature(desired_solver) == _solver_signature(active_solver):
        return None
    effective = dict(desired_solver)
    active_had_integrator = "integrator" in active_solver
    if active_had_integrator and "integrator" not in effective:
        effective["integrator"] = "auto"
    active_had_policy = any(k in active_solver for k in _TIMESTEP_POLICY_SOLVER_KEYS)
    desired_has_policy = any(k in effective for k in _TIMESTEP_POLICY_SOLVER_KEYS)
    if active_had_policy and not desired_has_policy:
        effective_integrator = str(effective.get("integrator") or "auto")
        if effective_integrator in _ADAPTIVE_CAPABLE_INTEGRATORS:
            effective["adaptive_timestep"] = {"_restore_default": True}
    return effective or None


def _render_stage_solver_dict(
    solver: Mapping[str, object],
    *,
    root: str,
    meta: StatementMeta,
) -> CallStmt | None:
    normalized = _normalize_solver_dict(solver)
    if not normalized:
        return None
    kwargs: list[tuple[str, object]] = []
    if "integrator" in normalized:
        kwargs.append(("integrator", normalized["integrator"]))
    if "fixed_timestep" in normalized:
        kwargs.append(("fix_dt", normalized["fixed_timestep"]))
    elif isinstance(normalized.get("adaptive_timestep"), Mapping):
        adaptive = normalized["adaptive_timestep"]
        if adaptive.get("_restore_default") is True:
            kwargs.append(
                (
                    "adaptive_timestep",
                    CallStmt(callee="fm.AdaptiveTimestep", meta=meta),
                )
            )
        else:
            mode = adaptive.get("tolerance_mode")
            norm_nums = normalize_adaptive_timestep_fields(
                adaptive, context="stage.solver.adaptive_timestep"
            )
            if mode == "max_error":
                atol = norm_nums.get("atol")
                if atol is not None:
                    kwargs.append(("max_err", atol))
                for key in ("dt_initial", "dt_min", "dt_max"):
                    val = norm_nums.get(key)
                    if val is not None:
                        kwargs.append((key, val))
            else:
                adapt_kw = tuple(norm_nums.items())
                if adapt_kw:
                    kwargs.append(
                        (
                            "adaptive_timestep",
                            CallStmt(callee="fm.AdaptiveTimestep", kwargs=adapt_kw, meta=meta),
                        )
                    )
    else:
        for key in ("max_err", "dt_initial", "dt_min", "dt_max"):
            if key in normalized:
                kwargs.append((key, normalized[key]))
    for key in ("gamma", "g", "demag_interval_s"):
        if key in normalized:
            kwargs.append((key, normalized[key]))
    if not kwargs:
        return None
    return CallStmt(callee=f"{root}.solver", kwargs=tuple(kwargs), meta=meta)


def _stage_constraints_for(
    stage: Mapping[str, object],
    *,
    stage_id: str | None,
    stage_level_constraints: Sequence[Mapping[str, object]],
    meta: StatementMeta,
    selections_by_id: Mapping[str, Mapping[str, object]] | None = None,
) -> list[CallStmt]:
    from .outputs_monitors import _render_frozen_spins_expr, _unwrap_frozen_spins_stage_ids

    matched: list[CallStmt] = []
    seen_ids: set[str] = set()
    raw_local = stage.get("constraints")
    if isinstance(raw_local, Sequence) and not isinstance(raw_local, (str, bytes)):
        for entry in raw_local:
            if isinstance(entry, Mapping):
                cid = str(entry.get("id") or "")
                if cid:
                    seen_ids.add(cid)
                matched.append(
                    _render_frozen_spins_expr(
                        entry,
                        meta=meta,
                        include_stage_ids=False,
                        selections_by_id=selections_by_id,
                    )
                )
    for entry in stage_level_constraints:
        cid = str(entry.get("id") or "")
        if cid and cid in seen_ids:
            continue
        act_stage_ids = _unwrap_frozen_spins_stage_ids(entry)
        if act_stage_ids is None or (stage_id is not None and stage_id in act_stage_ids):
            if cid:
                seen_ids.add(cid)
            matched.append(
                _render_frozen_spins_expr(
                    entry,
                    meta=meta,
                    include_stage_ids=False,
                    selections_by_id=selections_by_id,
                )
            )
    return matched


def _study_pipeline_contains_sweep(pipeline: object) -> bool:
    if not isinstance(pipeline, Mapping):
        return False
    nodes = pipeline.get("nodes")
    if not isinstance(nodes, list):
        return False
    for node in nodes:
        if not isinstance(node, Mapping):
            continue
        if node.get("node_kind") == "sweep":
            return True
        if node.get("node_kind") == "group" and _study_pipeline_contains_sweep(
            {"nodes": node.get("children")}
        ):
            return True
    return False


def _render_mode_tracking_call(
    raw: Mapping[str, object],
    *,
    meta: StatementMeta,
) -> CallStmt:
    from fullmag.model.sweep import (
        ParametricModeTracking,
        is_parametric_mode_tracking_ir,
    )

    if is_parametric_mode_tracking_ir(raw):
        tracking = ParametricModeTracking.from_ir(raw)
        kwargs: list[tuple[str, object]] = []
        if tracking.method != "overlap_hungarian":
            kwargs.append(("method", tracking.method))
        if tracking.track_axes != ("k",):
            kwargs.append(("track_axes", tracking.track_axes))
        if tracking.overlap_floor != 0.55:
            kwargs.append(("overlap_floor", tracking.overlap_floor))
        if tracking.switching_threshold != 0.35:
            kwargs.append(("switching_threshold", tracking.switching_threshold))
        if tracking.antiparallel_eps != 1e-6:
            kwargs.append(("antiparallel_eps", tracking.antiparallel_eps))
        if tracking.frequency_window_hz is not None:
            kwargs.append(("frequency_window_hz", tracking.frequency_window_hz))
        if tracking.max_branch_gap != 1:
            kwargs.append(("max_branch_gap", tracking.max_branch_gap))
        if not tracking.plaquette_holonomy_check:
            kwargs.append(("plaquette_holonomy_check", False))
        return CallStmt(callee="fm.ParametricModeTracking", kwargs=tuple(kwargs), meta=meta)

    kwargs = []
    method = str(raw.get("method", "overlap_hungarian"))
    if method != "overlap_hungarian":
        kwargs.append(("method", method))
    if raw.get("frequency_window_hz") is not None:
        kwargs.append(("frequency_window_hz", float(raw["frequency_window_hz"])))  # type: ignore[arg-type]
    overlap = float(raw.get("overlap_floor", 0.50))  # type: ignore[arg-type]
    if overlap != 0.50:
        kwargs.append(("overlap_floor", overlap))
    gap = int(raw.get("max_branch_gap", 1))  # type: ignore[arg-type]
    if gap != 1:
        kwargs.append(("max_branch_gap", gap))
    return CallStmt(callee="fm.ModeTracking", kwargs=tuple(kwargs), meta=meta)


def _render_sweep_axis_call(
    axis_raw: Mapping[str, object],
    *,
    meta: StatementMeta,
) -> CallStmt:
    from fullmag.model.sweep import (
        ExplicitListGenerator,
        LinspaceGenerator,
        LogspaceGenerator,
        SweepAxis,
        SymmetricLoopGenerator,
        try_si_to_display_roundtrip,
    )

    axis = SweepAxis.from_ir(axis_raw)
    gen = axis.generator
    display_unit = axis.display_unit
    use_display = False
    gen_expr: object

    if display_unit is not None:
        if isinstance(gen, LinspaceGenerator):
            d_start = try_si_to_display_roundtrip(
                gen.start, display_unit, expected_si_unit=axis.si_unit
            )
            d_stop = try_si_to_display_roundtrip(
                gen.stop, display_unit, expected_si_unit=axis.si_unit
            )
            if d_start is not None and d_stop is not None:
                use_display = True
                gen_expr = CallStmt("fm.linspace", args=(d_start, d_stop, gen.count), meta=meta)
        elif isinstance(gen, LogspaceGenerator):
            d_start = try_si_to_display_roundtrip(
                gen.start, display_unit, expected_si_unit=axis.si_unit
            )
            d_stop = try_si_to_display_roundtrip(
                gen.stop, display_unit, expected_si_unit=axis.si_unit
            )
            if d_start is not None and d_stop is not None:
                use_display = True
                gen_expr = CallStmt("fm.logspace", args=(d_start, d_stop, gen.count), meta=meta)
        elif isinstance(gen, SymmetricLoopGenerator):
            d_peak = try_si_to_display_roundtrip(
                gen.peak, display_unit, expected_si_unit=axis.si_unit
            )
            if d_peak is not None:
                use_display = True
                gen_expr = CallStmt(
                    "fm.symmetric_loop", args=(d_peak, gen.points_per_branch), meta=meta
                )
        elif isinstance(gen, ExplicitListGenerator):
            converted = [
                try_si_to_display_roundtrip(v, display_unit, expected_si_unit=axis.si_unit)
                for v in gen.values
            ]
            if all(item is not None for item in converted):
                use_display = True
                gen_expr = [float(item) for item in converted if item is not None]

    if not use_display:
        if isinstance(gen, LinspaceGenerator):
            gen_expr = CallStmt("fm.linspace", args=(gen.start, gen.stop, gen.count), meta=meta)
        elif isinstance(gen, LogspaceGenerator):
            gen_expr = CallStmt("fm.logspace", args=(gen.start, gen.stop, gen.count), meta=meta)
        elif isinstance(gen, SymmetricLoopGenerator):
            gen_expr = CallStmt(
                "fm.symmetric_loop", args=(gen.peak, gen.points_per_branch), meta=meta
            )
        else:
            gen_expr = list(gen.values)

    kwargs: list[tuple[str, object]] = []
    if use_display and display_unit is not None:
        kwargs.append(("unit", display_unit))
    else:
        if axis.si_unit != "1":
            kwargs.append(("unit", axis.si_unit))
        if display_unit is not None:
            kwargs.append(("display_unit", display_unit))
    if axis.target_path is not None:
        kwargs.append(("target_path", axis.target_path))
    if axis.expression is not None:
        kwargs.append(("expression", axis.expression))
    return CallStmt(
        callee="fm.SweepAxis",
        args=(axis.name, gen_expr),
        kwargs=tuple(kwargs),
        meta=meta,
    )


def _render_field_retention_call(
    raw: Mapping[str, object],
    *,
    meta: StatementMeta,
) -> CallStmt | None:
    from fullmag.model.sweep import FieldRetention

    ret = FieldRetention.from_ir(raw)
    if ret == FieldRetention.all():
        return None
    eq_kw: tuple[tuple[str, object], ...] = (
        () if ret.store_equilibrium_m else (("store_equilibrium_m", False),)
    )
    if ret.policy == "all":
        return CallStmt("fm.FieldRetention.all", kwargs=eq_kw, meta=meta)
    if ret.policy == "top_modes":
        return CallStmt("fm.FieldRetention.top_modes", args=(ret.top_k,), kwargs=eq_kw, meta=meta)
    if ret.policy == "stride":
        return CallStmt("fm.FieldRetention.stride", args=(ret.stride,), kwargs=eq_kw, meta=meta)
    return CallStmt("fm.FieldRetention.spectrum_only", kwargs=eq_kw, meta=meta)


def _render_port_carry_rule_call(
    rule: object,
    *,
    meta: StatementMeta,
) -> CallStmt:
    kwargs: list[tuple[str, object]] = [
        ("from_stage_id", rule.from_stage_id),  # type: ignore[attr-defined]
        ("to_stage_id", rule.to_stage_id),  # type: ignore[attr-defined]
    ]
    if rule.from_port != "final_state":  # type: ignore[attr-defined]
        kwargs.append(("from_port", rule.from_port))  # type: ignore[attr-defined]
    if rule.to_port != "initial_state":  # type: ignore[attr-defined]
        kwargs.append(("to_port", rule.to_port))  # type: ignore[attr-defined]
    return CallStmt("fm.PortCarryRule", kwargs=tuple(kwargs), meta=meta)


def _render_state_policy_value(
    policy_raw: Mapping[str, object],
    children: Sequence[Mapping[str, object]],
    *,
    meta: StatementMeta,
) -> object:
    from fullmag.model.sweep import (
        SweepInitialStateSeed,
        SweepStatePolicy,
        infer_pipelined_continuation_split,
    )

    policy = SweepStatePolicy.from_ir(policy_raw)
    if policy.kind == "independent":
        if policy.seed == SweepInitialStateSeed.authored_initial_state():
            return "independent"
        assert policy.seed is not None
        seed_call = CallStmt(
            "fm.SweepInitialStateSeed.pinned_artifact",
            args=(policy.seed.artifact_id, policy.seed.content_sha256),
            meta=meta,
        )
        return CallStmt(
            "fm.SweepStatePolicy.independent",
            kwargs=(("seed", seed_call),),
            meta=meta,
        )
    if policy.kind == "continuation":
        if not policy.carry_ports and policy.rollback_supervisor is None:
            return "continuation"
        kwargs: list[tuple[str, object]] = []
        if policy.carry_ports:
            kwargs.append(
                (
                    "carry_ports",
                    [_render_port_carry_rule_call(r, meta=meta) for r in policy.carry_ports],
                )
            )
        if policy.rollback_supervisor is not None:
            kwargs.append(("rollback_supervisor", policy.rollback_supervisor))
        return CallStmt("fm.SweepStatePolicy.continuation", kwargs=tuple(kwargs), meta=meta)

    # pipelined_continuation
    inferred_match = False
    if policy.rollback_supervisor is None:
        try:
            inferred_prefix, inferred_ports = infer_pipelined_continuation_split(children)
            if (
                policy.sequential_prefix_until_stage_id == inferred_prefix
                and policy.carry_ports == inferred_ports
            ):
                inferred_match = True
        except ValueError:
            inferred_match = False
    if inferred_match:
        return "pipelined_continuation"
    kwargs = [("sequential_prefix_until_stage_id", policy.sequential_prefix_until_stage_id)]
    if policy.carry_ports:
        kwargs.append(
            (
                "carry_ports",
                [_render_port_carry_rule_call(r, meta=meta) for r in policy.carry_ports],
            )
        )
    if policy.rollback_supervisor is not None:
        kwargs.append(("rollback_supervisor", policy.rollback_supervisor))
    return CallStmt("fm.SweepStatePolicy.pipelined_continuation", kwargs=tuple(kwargs), meta=meta)


def _render_adaptive_bisection_call(
    raw: Mapping[str, object],
    *,
    meta: StatementMeta,
) -> CallStmt:
    from fullmag.model.sweep import AdaptiveBisectionPolicy

    policy = AdaptiveBisectionPolicy.from_ir(raw)
    kwargs: list[tuple[str, object]] = [("enabled", policy.enabled)]
    if policy.max_depth != 3:
        kwargs.append(("max_depth", policy.max_depth))
    if policy.max_additional_cases != 16:
        kwargs.append(("max_additional_cases", policy.max_additional_cases))
    if policy.min_step_si is not None:
        kwargs.append(("min_step_si", policy.min_step_si))
    if policy.overlap_trigger_threshold != 0.75:
        kwargs.append(("overlap_trigger_threshold", policy.overlap_trigger_threshold))
    if policy.equilibrium_jump_trigger != 0.15:
        kwargs.append(("equilibrium_jump_trigger", policy.equilibrium_jump_trigger))
    if policy.soft_mode_frequency_hz is not None:
        kwargs.append(("soft_mode_frequency_hz", policy.soft_mode_frequency_hz))
    if not policy.holonomy_trigger:
        kwargs.append(("holonomy_trigger", False))
    return CallStmt("fm.AdaptiveBisectionPolicy", kwargs=tuple(kwargs), meta=meta)


def _render_compute_routing_call(
    raw: Mapping[str, object],
    *,
    meta: StatementMeta,
) -> CallStmt:
    from fullmag.model.sweep import SweepComputeRouting

    routing = SweepComputeRouting.from_ir(raw)
    kwargs: list[tuple[str, object]] = []
    if routing.default != "local":
        kwargs.append(("default", routing.default))
    if routing.stage_kind_routes:
        kwargs.append(("stage_kind_routes", dict(routing.stage_kind_routes)))
    if routing.max_workers is not None:
        kwargs.append(("max_workers", routing.max_workers))
    return CallStmt("fm.SweepComputeRouting", kwargs=tuple(kwargs), meta=meta)


def _render_set_field_call(
    node: Mapping[str, object],
    *,
    axis_scopes: Mapping[str, tuple[str, str | None]],
    used_node_ids: set[str],
    meta: StatementMeta,
) -> CallStmt:
    from fullmag.model.sweep import (
        display_unit_is_tesla_like,
        try_si_to_display_roundtrip,
    )

    if "set_field" not in used_node_ids:
        expected_default_id = "set_field"
    else:
        seq_idx = 2
        while f"set_field_{seq_idx}" in used_node_ids:
            seq_idx += 1
        expected_default_id = f"set_field_{seq_idx}"
    node_id = str(node.get("id") or "")
    stage_id_kw: tuple[tuple[str, object], ...] = (
        () if not node_id or node_id == expected_default_id else (("stage_id", node_id),)
    )
    used_node_ids.add(node_id or expected_default_id)
    payload = node.get("payload")
    if not isinstance(payload, Mapping):
        raise ValueError("set_field pipeline node requires payload")

    def _ref_expr(token: str) -> RawExpr:
        axis_name = token[4:]
        if axis_name not in axis_scopes:
            raise ValueError(f"set_field references unknown sweep axis {token!r}")
        scope_var, _ = axis_scopes[axis_name]
        return RawExpr(f"{scope_var}.{axis_name}")

    if "h_ext_spherical_si_expr" in payload:
        sph = payload["h_ext_spherical_si_expr"]
        if not isinstance(sph, Mapping):
            raise ValueError("set_field.h_ext_spherical_si_expr must be an object")
        raw_mag = sph["magnitude_a_per_m"]
        raw_theta = sph["theta_rad"]
        raw_phi = sph["phi_rad"]

        exact_b_ext = True
        if isinstance(raw_mag, str) and raw_mag.startswith("$sw."):
            mag_b_arg: object = _ref_expr(raw_mag)
            mag_h_arg: object = mag_b_arg
        else:
            mag_si = float(raw_mag)  # type: ignore[arg-type]
            mag_h_arg = mag_si
            mag_disp = try_si_to_display_roundtrip(
                mag_si, "T", expected_si_unit="A/m", clean_only=True
            )
            if mag_disp is None:
                exact_b_ext = False
                mag_b_arg = mag_si
            else:
                mag_b_arg = mag_disp

        if isinstance(raw_theta, str) and raw_theta.startswith("$sw."):
            theta_b_arg: object = _ref_expr(raw_theta)
            theta_h_arg: object = theta_b_arg
        else:
            t_si = float(raw_theta)  # type: ignore[arg-type]
            theta_h_arg = t_si
            t_disp = try_si_to_display_roundtrip(
                t_si, "deg", expected_si_unit="rad", clean_only=True
            )
            if t_disp is None:
                exact_b_ext = False
                theta_b_arg = t_si
            else:
                theta_b_arg = t_disp

        if isinstance(raw_phi, str) and raw_phi.startswith("$sw."):
            phi_b_arg: object = _ref_expr(raw_phi)
            phi_h_arg: object = phi_b_arg
        else:
            p_si = float(raw_phi)  # type: ignore[arg-type]
            phi_h_arg = p_si
            p_disp = try_si_to_display_roundtrip(
                p_si, "deg", expected_si_unit="rad", clean_only=True
            )
            if p_disp is None:
                exact_b_ext = False
                phi_b_arg = p_si
            else:
                phi_b_arg = p_disp

        if exact_b_ext:
            return CallStmt(
                callee="study.b_ext",
                args=(mag_b_arg,),
                kwargs=(("theta", theta_b_arg), ("phi", phi_b_arg), *stage_id_kw),
                meta=meta,
            )
        return CallStmt(
            callee="study.h_ext",
            args=(mag_h_arg,),
            kwargs=(("theta_rad", theta_h_arg), ("phi_rad", phi_h_arg), *stage_id_kw),
            meta=meta,
        )

    expr = payload.get("h_ext_a_per_m_expr")
    if not isinstance(expr, Sequence) or isinstance(expr, (str, bytes)) or len(expr) != 3:
        raise ValueError("set_field payload requires 3-element h_ext_a_per_m_expr")

    prefer_tesla = False
    for item in expr:
        if isinstance(item, str) and item.startswith("$sw."):
            axis_name = item[4:]
            if axis_name in axis_scopes and display_unit_is_tesla_like(axis_scopes[axis_name][1]):
                prefer_tesla = True

    if prefer_tesla:
        tesla_args: list[object] = []
        exact_all = True
        for item in expr:
            if isinstance(item, str) and item.startswith("$sw."):
                tesla_args.append(_ref_expr(item))
            else:
                val_si = float(item)  # type: ignore[arg-type]
                val_t = try_si_to_display_roundtrip(val_si, "T", expected_si_unit="A/m")
                if val_t is None:
                    exact_all = False
                    break
                tesla_args.append(val_t)
        if exact_all:
            return CallStmt(
                callee="study.b_ext",
                args=tuple(tesla_args),
                kwargs=stage_id_kw,
                meta=meta,
            )

    si_args: list[object] = []
    for item in expr:
        if isinstance(item, str) and item.startswith("$sw."):
            si_args.append(_ref_expr(item))
        else:
            si_args.append(float(item))  # type: ignore[arg-type]
    return CallStmt(
        callee="study.h_ext",
        args=tuple(si_args),
        kwargs=stage_id_kw,
        meta=meta,
    )


def _choose_sweep_scope_var(depth: int, reserved: set[str]) -> str:
    candidate = "sw" if depth == 0 else f"sw_{depth}"
    if candidate not in reserved:
        return candidate
    fallback = "sw_loop" if depth == 0 else f"sw_loop_{depth}"
    if fallback not in reserved:
        return fallback
    idx = 1
    while f"sw_loop_{idx}" in reserved:
        idx += 1
    return f"sw_loop_{idx}"


def _emit_study_pipeline_tree(
    pipeline: Mapping[str, object],
    *,
    surface: SurfaceKind = "study",
    base_solver: Mapping[str, object] | None = None,
    base_field: list[float] | None = None,
    magnet_vars: Mapping[str, str] | None = None,
    magnet_vars_by_id: Mapping[str, str] | None = None,
    region_vars: Mapping[tuple[str, str], str] | None = None,
    base_alpha_by_id: Mapping[str, float] | None = None,
    source_root: Path | None = None,
    source_preparation_assets=None,
    stage_level_constraints: Sequence[Mapping[str, object]] = (),
    selections_by_id: Mapping[str, Mapping[str, object]] | None = None,
) -> list[StatementNode]:
    """Emit typed StatementIR nodes (including ``WithStmt``) for a ``study_pipeline.v3`` tree."""
    nodes = pipeline.get("nodes")
    if not isinstance(nodes, list):
        raise ValueError("study_pipeline.nodes must be a list")

    effective_solver = _normalize_solver_dict(base_solver)
    used_node_ids: set[str] = set()
    base_reserved_vars: set[str] = (
        set((magnet_vars or {}).values())
        | set((magnet_vars_by_id or {}).values())
        | set((region_vars or {}).values())
        | {"fm", "study"}
    )
    serialized_selections = [
        {"id": str(sid), "expression": dict(expr)}
        for sid, expr in (selections_by_id or {}).items()
    ]
    serialized_stage_constraints = [
        dict(entry) for entry in stage_level_constraints if isinstance(entry, Mapping)
    ]

    def _emit_children(
        raw_nodes: Sequence[object],
        *,
        depth: int,
        axis_scopes: dict[str, tuple[str, str | None]],
        reserved_vars: set[str],
        inside_sweep: bool,
    ) -> list[StatementNode]:
        out: list[StatementNode] = []
        for node in raw_nodes:
            if not isinstance(node, Mapping):
                raise ValueError("study_pipeline nodes must be objects")
            node_kind = node.get("node_kind")
            if node_kind == "macro":
                if node.get("enabled", True) is not False:
                    raise ValueError(
                        "scene_document_macro_requires_shared_study_pipeline_materializer: "
                        "render the SceneDocument through the shared execution pipeline"
                    )
                continue
            if node_kind == "group":
                if node.get("enabled", True) is not False:
                    out.extend(
                        _emit_children(
                            node.get("children") or [],  # type: ignore[arg-type]
                            depth=depth,
                            axis_scopes=axis_scopes,
                            reserved_vars=reserved_vars,
                            inside_sweep=inside_sweep,
                        )
                    )
                continue
            if node_kind == "sweep":
                sweep_id = str(node["id"])
                used_node_ids.add(sweep_id)
                sweep_meta = StatementMeta(
                    domain="stages",
                    stage_id=sweep_id,
                    field_path="study_pipeline",
                    surface="study",
                )
                as_name = _choose_sweep_scope_var(depth, reserved_vars)
                axes_raw = node.get("axes") or []
                axis_calls = [
                    _render_sweep_axis_call(ax, meta=sweep_meta)
                    for ax in axes_raw  # type: ignore[union-attr]
                    if isinstance(ax, Mapping)
                ]
                children_raw = [
                    child
                    for child in (node.get("children") or [])  # type: ignore[union-attr]
                    if isinstance(child, Mapping)
                ]
                sweep_kwargs: list[tuple[str, object]] = [("axes", axis_calls)]
                combinator = str(node.get("combinator", "product"))
                if combinator != "product":
                    sweep_kwargs.append(("combinator", combinator))
                policy_val = _render_state_policy_value(
                    node["state_policy"],  # type: ignore[arg-type]
                    children_raw,
                    meta=sweep_meta,
                )
                sweep_kwargs.append(("state_policy", policy_val))
                if node.get("field_retention") is not None:
                    ret_call = _render_field_retention_call(
                        node["field_retention"],  # type: ignore[arg-type]
                        meta=sweep_meta,
                    )
                    if ret_call is not None:
                        sweep_kwargs.append(("field_retention", ret_call))
                if node.get("adaptive_bisection") is not None:
                    sweep_kwargs.append(
                        (
                            "adaptive_bisection",
                            _render_adaptive_bisection_call(
                                node["adaptive_bisection"],  # type: ignore[arg-type]
                                meta=sweep_meta,
                            ),
                        )
                    )
                if node.get("compute_routing") is not None:
                    sweep_kwargs.append(
                        (
                            "compute_routing",
                            _render_compute_routing_call(
                                node["compute_routing"],  # type: ignore[arg-type]
                                meta=sweep_meta,
                            ),
                        )
                    )
                label = str(node.get("label") or sweep_id)
                if label != sweep_id:
                    sweep_kwargs.append(("label", label))
                if node.get("enabled", True) is False:
                    sweep_kwargs.append(("enabled", False))
                if node.get("notes") is not None:
                    sweep_kwargs.append(("notes", str(node["notes"])))
                if node.get("source") not in (None, "script_imported"):
                    sweep_kwargs.append(("source", str(node["source"])))
                if node.get("invalidation_scope") is not None:
                    sweep_kwargs.append(("invalidation_scope", str(node["invalidation_scope"])))

                sweep_call = CallStmt(
                    callee="study.sweep",
                    args=(sweep_id,),
                    kwargs=tuple(sweep_kwargs),
                    multiline=True,
                    meta=sweep_meta,
                )
                child_scopes = dict(axis_scopes)
                for ax in axes_raw:  # type: ignore[union-attr]
                    if isinstance(ax, Mapping) and isinstance(ax.get("name"), str):
                        child_scopes[ax["name"]] = (
                            as_name,
                            ax.get("display_unit") if isinstance(ax.get("display_unit"), str) else None,
                        )
                body_stmts = _emit_children(
                    children_raw,
                    depth=depth + 1,
                    axis_scopes=child_scopes,
                    reserved_vars=reserved_vars | {as_name},
                    inside_sweep=True,
                )
                out.append(
                    WithStmt(
                        context_expr=sweep_call,
                        as_name=as_name,
                        body=tuple(body_stmts),
                        meta=sweep_meta,
                    )
                )
                continue
            if node_kind == "primitive":
                if node.get("enabled", True) is False:
                    continue
                stage_kind = str(node.get("stage_kind") or "")
                stage_id = str(node.get("id") or "")
                stage_meta = StatementMeta(
                    domain="stages",
                    stage_id=stage_id or None,
                    field_path=f"stages.{stage_kind}",
                    surface="study",
                )
                if stage_kind == "set_field":
                    out.append(
                        _render_set_field_call(
                            node,
                            axis_scopes=axis_scopes,
                            used_node_ids=used_node_ids,
                            meta=stage_meta,
                        )
                    )
                    continue
                if stage_id:
                    used_node_ids.add(stage_id)
                payload = dict(node.get("payload") or {})  # type: ignore[arg-type]
                payload["kind"] = stage_kind
                if stage_id and stage_kind != "change_device":
                    payload.setdefault("stage_id", stage_id)
                child_payload: dict[str, object] = {
                    "stages": [payload],
                    "base_solver": effective_solver,
                    "base_field": None if inside_sweep else base_field,
                    "magnet_vars": dict(magnet_vars or {}),
                    "magnet_vars_by_id": dict(magnet_vars_by_id or {}),
                    "region_vars": dict(region_vars or {}),
                    "base_alpha_by_id": dict(base_alpha_by_id or {}),
                    "source_root": str(source_root) if source_root is not None else ".",
                    "source_preparation_assets": source_preparation_assets,
                    "selections": serialized_selections,
                    "magnetization_constraints": serialized_stage_constraints,
                }
                emitted = emit_stages(child_payload, surface="study")
                for stmt in emitted:
                    if isinstance(stmt, CommentBanner) and stmt.text in {"Stages", "Run"}:
                        continue
                    out.append(stmt)
                continue
            raise ValueError(f"unsupported study_pipeline node_kind {node_kind!r}")
        return out

    body = _emit_children(
        nodes,
        depth=0,
        axis_scopes={},
        reserved_vars=base_reserved_vars,
        inside_sweep=False,
    )
    if not body:
        return []
    header_meta = StatementMeta(domain="stages", field_path="stages", surface="study")
    return [CommentBanner(text="Stages", blank_before=True, meta=header_meta), *body]


def emit_stages(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for ordered multi-stage workflows (Review Focus #5)."""
    base_field: list[float] | None = None
    base_solver: dict[str, object] = {}
    magnet_vars: dict[str, str] = {}
    magnet_vars_by_id: dict[str, str] = {}
    base_alpha_by_id: dict[str, float] = {}
    region_vars: dict[tuple[str, str], str] = {}
    stage_level_constraints: list[dict[str, object]] = []
    selections_by_id: dict[str, dict[str, object]] = {}
    source_root = Path(".")
    source_preparation_assets = None

    if isinstance(doc_or_payload, AuthoringDoc):
        stages = list(doc_or_payload.stages)
        raw_bf = doc_or_payload.runtime.get("external_field")
        base_field = _parse_stage_external_field(raw_bf) if raw_bf is not None else None
        base_solver = _normalize_solver_dict(doc_or_payload.solver)
        raw_sels = doc_or_payload.outputs.get("selections")
        if isinstance(raw_sels, Sequence) and not isinstance(raw_sels, (str, bytes)):
            for sel in raw_sels:
                if (
                    isinstance(sel, Mapping)
                    and isinstance(sel.get("id"), str)
                    and isinstance(sel.get("expression"), Mapping)
                ):
                    selections_by_id[str(sel["id"])] = dict(sel["expression"])  # type: ignore[arg-type]
        materials_map = doc_or_payload.materials if isinstance(doc_or_payload.materials, Mapping) else {}
        used_vars: set[str] = set()
        for obj in doc_or_payload.objects:
            obj_name = str(obj.get("name") or obj.get("id") or "body")
            obj_id = str(obj.get("id") or obj.get("object_id") or obj_name)
            var_name = _unique_identifier(_safe_identifier(obj_name), used_vars)
            used_vars.add(var_name)
            magnet_vars[obj_name] = var_name
            magnet_vars_by_id[obj_id] = var_name
            mat = obj.get("material")
            mat_props: Mapping[str, object] | None = mat if isinstance(mat, Mapping) else None
            if mat_props is None:
                mat_ref = obj.get("material_ref")
                if isinstance(mat_ref, str) and mat_ref in materials_map:
                    ref_entry = materials_map[mat_ref]
                    if isinstance(ref_entry, Mapping):
                        props = ref_entry.get("properties")
                        mat_props = props if isinstance(props, Mapping) else ref_entry
            if isinstance(mat_props, Mapping):
                a_val = _number_or_none(mat_props.get("alpha"))
                if a_val is not None:
                    base_alpha_by_id[obj_id] = a_val
            raw_regs = obj.get("regions") if obj.get("regions") is not None else obj.get("object_regions")
            if isinstance(raw_regs, Sequence) and not isinstance(raw_regs, (str, bytes)):
                for reg in raw_regs:
                    if not isinstance(reg, Mapping):
                        continue
                    rid = str(reg.get("region_id") or reg.get("id") or "")
                    rname = str(reg.get("name") or (rid.rsplit(":", 1)[-1] if rid else "region"))
                    rvar = _unique_identifier(f"{var_name}_{_safe_identifier(rname)}", used_vars)
                    used_vars.add(rvar)
                    if rid:
                        region_vars[(obj_id, rid)] = rvar
        raw_constraints = doc_or_payload.outputs.get("magnetization_constraints")
        if isinstance(raw_constraints, Sequence) and not isinstance(raw_constraints, (str, bytes)):
            from .outputs_monitors import (
                _constraint_capable_stage_ids,
                _pipeline_constraint_capable_stage_ids,
                _unwrap_frozen_spins_stage_ids,
            )

            emitted_stage_ids = _constraint_capable_stage_ids(stages)
            if isinstance(doc_or_payload.metadata, Mapping):
                emitted_stage_ids |= _pipeline_constraint_capable_stage_ids(
                    doc_or_payload.metadata.get("study_pipeline")
                )
            for entry in raw_constraints:
                if not isinstance(entry, Mapping):
                    continue
                if str(entry.get("kind") or "frozen_spins").strip().lower() != "frozen_spins":
                    continue
                if isinstance(entry.get("region_var"), str) and str(entry["region_var"]).strip():
                    continue
                sel = entry.get("selector")
                if (
                    isinstance(sel, Mapping)
                    and sel.get("kind") == "in_region"
                    and (str(sel.get("object_id") or ""), str(sel.get("region_id") or "")) in region_vars
                ):
                    continue
                if (
                    entry.get("object_id")
                    and entry.get("region_id")
                    and (str(entry["object_id"]), str(entry["region_id"])) in region_vars
                ):
                    continue
                act_stage_ids = _unwrap_frozen_spins_stage_ids(entry)
                if (
                    act_stage_ids is None
                    or not act_stage_ids
                    or not all(sid in emitted_stage_ids for sid in act_stage_ids)
                ):
                    # Handled by emit_outputs_monitors via study.add(fm.FrozenSpins(...))
                    # so all_stages and non-constraint-stage constraints are preserved verbatim.
                    continue
                stage_level_constraints.append(dict(entry))
    else:
        payload = _normalize_mapping(doc_or_payload)
        raw_stages = payload.get("stages")
        stages = [dict(s) for s in raw_stages if isinstance(s, Mapping)] if isinstance(raw_stages, Sequence) and not isinstance(raw_stages, (str, bytes)) else []
        raw_bf = payload.get("base_field", payload.get("external_field"))
        base_field = _parse_stage_external_field(raw_bf) if raw_bf is not None else None
        base_solver = _normalize_solver_dict(payload.get("base_solver", payload.get("solver")))
        raw_mv = payload.get("magnet_vars")
        if isinstance(raw_mv, Mapping):
            magnet_vars = {str(k): str(v) for k, v in raw_mv.items()}
        raw_mvid = payload.get("magnet_vars_by_id")
        if isinstance(raw_mvid, Mapping):
            magnet_vars_by_id = {str(k): str(v) for k, v in raw_mvid.items()}
        else:
            magnet_vars_by_id = dict(magnet_vars)
        region_vars = normalize_region_vars_mapping(payload.get("region_vars"))
        raw_sels = payload.get("selections")
        if isinstance(raw_sels, Sequence) and not isinstance(raw_sels, (str, bytes)):
            for sel in raw_sels:
                if (
                    isinstance(sel, Mapping)
                    and isinstance(sel.get("id"), str)
                    and isinstance(sel.get("expression"), Mapping)
                ):
                    selections_by_id[str(sel["id"])] = dict(sel["expression"])  # type: ignore[arg-type]
        raw_p_constraints = payload.get("magnetization_constraints")
        if isinstance(raw_p_constraints, Sequence) and not isinstance(raw_p_constraints, (str, bytes)):
            for entry in raw_p_constraints:
                if isinstance(entry, Mapping):
                    stage_level_constraints.append(dict(entry))
        raw_alpha = payload.get("base_alpha_by_id")
        if isinstance(raw_alpha, Mapping):
            for k, v in raw_alpha.items():
                num = _number_or_none(v)
                if num is not None:
                    base_alpha_by_id[str(k)] = num
        raw_root = payload.get("source_root")
        if isinstance(raw_root, (str, Path)) and str(raw_root).strip():
            source_root = Path(raw_root)
        source_preparation_assets = payload.get("source_preparation_assets")

    pipeline_meta = (
        doc_or_payload.metadata.get("study_pipeline")
        if isinstance(doc_or_payload, AuthoringDoc) and isinstance(doc_or_payload.metadata, Mapping)
        else (
            doc_or_payload.get("study_pipeline")
            if isinstance(doc_or_payload, Mapping)
            else None
        )
    )
    if _study_pipeline_contains_sweep(pipeline_meta):
        return _emit_study_pipeline_tree(
            pipeline_meta,  # type: ignore[arg-type]
            surface="study",
            base_solver=base_solver,
            base_field=base_field,
            magnet_vars=magnet_vars,
            magnet_vars_by_id=magnet_vars_by_id,
            region_vars=region_vars,
            base_alpha_by_id=base_alpha_by_id,
            source_root=source_root,
            source_preparation_assets=source_preparation_assets,
            stage_level_constraints=stage_level_constraints,
            selections_by_id=selections_by_id,
        )

    if not stages:
        return []

    is_study = surface == "study"
    root = "study" if is_study else "fm"
    enabled = _enabled_scene_stages(stages)
    if not enabled:
        return []

    header_meta = StatementMeta(domain="stages", field_path="stages", surface=surface)
    statements: list[StatementNode] = [
        CommentBanner(text="Stages" if is_study else "Run", blank_before=True, meta=header_meta)
    ]

    if not isinstance(doc_or_payload, AuthoringDoc) and is_study and stage_level_constraints:
        from .outputs_monitors import _render_frozen_spins_expr, _unwrap_frozen_spins_stage_ids

        remaining_stage_constraints: list[dict[str, object]] = []
        for entry in stage_level_constraints:
            if _unwrap_frozen_spins_stage_ids(entry) is None:
                c_meta = StatementMeta(
                    domain="stages",
                    entity_id=str(entry.get("id") or "") or None,
                    field_path="outputs.magnetization_constraints",
                    surface=surface,
                )
                statements.append(
                    CallStmt(
                        callee="study.add",
                        args=(
                            _render_frozen_spins_expr(
                                entry,
                                meta=c_meta,
                                include_stage_ids=False,
                                selections_by_id=selections_by_id,
                            ),
                        ),
                        meta=c_meta,
                    )
                )
            else:
                remaining_stage_constraints.append(entry)
        stage_level_constraints = remaining_stage_constraints

    defer_base_field = any(
        isinstance(st, Mapping) and "external_field" in st and st["external_field"] is None
        for st in enabled
    )
    active_field: list[float] | None = None if defer_base_field else base_field
    active_solver: dict[str, object] = dict(base_solver)

    for index, raw_stage in enumerate(enabled):
        stage = normalize_stage_mechanics_fields(raw_stage)
        kind = str(stage.get("kind") or "relax").strip().lower()
        if kind == "relaxation":
            kind = "relax"
        elif kind == "time_evolution":
            kind = "run"
        stage_id_raw = stage.get("stage_id") or stage.get("id")
        stage_id = str(stage_id_raw) if isinstance(stage_id_raw, str) and stage_id_raw.strip() else None
        meta = StatementMeta(domain="stages", stage_id=stage_id, field_path=f"stages[{index}]", surface=surface)

        # 1. Stage-local magnetization reassignments BEFORE stage execution
        raw_assignments = stage.get("magnetization_assignments")
        assignments_list: list[Mapping[str, object]] = []
        if isinstance(raw_assignments, Mapping) and isinstance(raw_assignments.get("assignments"), list):
            assignments_list = [a for a in raw_assignments["assignments"] if isinstance(a, Mapping)]
        elif isinstance(raw_assignments, list):
            assignments_list = [a for a in raw_assignments if isinstance(a, Mapping)]
        for assignment in assignments_list:
            oid = str(assignment.get("object_id") or "")
            rid = assignment.get("region_id")
            init_val = assignment.get("initializer")
            rendered_assign = _render_study_magnetization_assignment(
                oid,
                str(rid) if isinstance(rid, str) else None,
                dict(init_val) if isinstance(init_val, Mapping) else None,
                magnet_vars=magnet_vars_by_id,
                region_vars=region_vars,
            )
            if " = " in rendered_assign:
                lhs, _, rhs = rendered_assign.partition(" = ")
                statements.append(AssignStmt(target=lhs, value=RawExpr(rhs), meta=meta))
            else:
                statements.append(CallStmt(callee=rendered_assign.rstrip("()"), meta=meta))

        is_physical = kind in {
            "relax",
            "run",
            "minimize",
            "eigenmodes",
            "frequency_response",
            "hysteresis",
            "iv_sweep",
            "bias_current_sweep",
            "rf_frequency_sweep",
        }

        # 2. Stage-local external field transition BEFORE physical stages
        if is_physical:
            desired_field = (
                _parse_stage_external_field(stage["external_field"])
                if "external_field" in stage
                else base_field
            )
            if active_field != desired_field:
                if desired_field is None:
                    raise ValueError("canonical Python DSL cannot clear the external field after it has been set")
                statements.append(
                    CallStmt(
                        callee=f"{root}.b_ext",
                        args=tuple(desired_field),
                        meta=StatementMeta(domain="stages", stage_id=stage_id, field_path="external_field", surface=surface),
                    )
                )
                active_field = desired_field

        # 3. Stage-local solver transition BEFORE physical stages (restores base_solver if omitted)
        if is_physical:
            raw_stage_solver = stage.get("solver")
            if isinstance(raw_stage_solver, Mapping) and raw_stage_solver:
                stage_solver_part = _normalize_solver_dict(raw_stage_solver)
                desired_solver = (
                    stage_solver_part
                    if any(k in stage_solver_part for k in _TIMESTEP_POLICY_SOLVER_KEYS)
                    else {**base_solver, **stage_solver_part}
                )
            elif kind != "relax" and any(
                stage.get(k) is not None
                for k in ("integrator", "fixed_timestep", "adaptive_timestep", "dt_initial", "dt_min", "dt_max", "max_err", "gamma", "g", "demag_interval_s")
            ):
                stage_solver_part = _normalize_solver_dict(stage)
                desired_solver = (
                    stage_solver_part
                    if any(k in stage_solver_part for k in _TIMESTEP_POLICY_SOLVER_KEYS)
                    else {**base_solver, **stage_solver_part}
                )
            else:
                desired_solver = base_solver
            transition_solver = _solver_transition_dict(active_solver, desired_solver)
            if transition_solver is not None:
                solver_stmt = _render_stage_solver_dict(transition_solver, root=root, meta=meta)
                if solver_stmt is not None:
                    statements.append(solver_stmt)
                active_solver = dict(desired_solver)

        # 4. Stage actions (study surface)
        if kind == "antenna_field_solve":
            if not is_study:
                raise ValueError("antenna_field_solve action requires the study API surface")
            definition = _normalize_mapping(stage.get("definition"))
            if not definition:
                raise ValueError("antenna_field_solve action requires its definition")
            statements.append(
                CallStmt(
                    callee="study.stages.add_antenna_field_solve",
                    kwargs=(
                        ("id", str(definition["id"])),
                        ("definition", RawExpr(_render_antenna_field_solve_definition_expr(definition, source_preparation_assets=source_preparation_assets))),
                    ),
                    meta=meta,
                )
            )
            continue
        if kind == "antenna_source_spectrum":
            if not is_study:
                raise ValueError("antenna_source_spectrum action requires the study API surface")
            req = _normalize_mapping(stage.get("request"))
            statements.append(
                CallStmt(
                    callee="study.add_antenna_spectrum_request",
                    kwargs=(("request", RawExpr(_render_antenna_spectrum_request_expr(req))),),
                    meta=meta,
                )
            )
            continue
        if kind == "add_solved_antenna_drive":
            if not is_study:
                raise ValueError("add_solved_antenna_drive requires the study API surface")
            proj = _normalize_mapping(stage.get("projection"))
            drv = _normalize_mapping(stage.get("drive"))
            statements.append(
                CallStmt(
                    callee="study.add_solved_antenna_drive",
                    kwargs=(
                        ("drive", RawExpr(_render_solved_antenna_drive_expr(drv))),
                        ("projection", RawExpr(_render_antenna_projection_expr(proj))),
                    ),
                    meta=meta,
                )
            )
            continue
        if kind == "save_state":
            if not is_study:
                continue
            artifact_name = str(stage.get("artifact_name") or "state_snapshot")
            spec_kwargs: list[tuple[str, object]] = [("artifact_name", artifact_name)]
            for key in ("format", "dataset"):
                val = _text_value(stage.get(key))
                if val:
                    spec_kwargs.append((key, val))
            add_kwargs: list[tuple[str, object]] = [("stage_id", stage_id)] if stage_id is not None else []
            statements.append(
                CallStmt(
                    callee="study.stages.add_stage",
                    args=(CallStmt(callee="fm.save_state_stage", kwargs=tuple(spec_kwargs), meta=meta),),
                    kwargs=tuple(add_kwargs),
                    meta=meta,
                )
            )
            continue
        if kind == "load_state":
            if not is_study:
                raise ValueError("load_state action requires the study API surface")
            ls_kwargs: list[tuple[str, object]] = []
            for key in ("artifact_name", "state_path", "format", "dataset"):
                val = _text_value(stage.get(key))
                if val:
                    ls_kwargs.append((key, val))
            if stage.get("sample_index") is not None:
                ls_kwargs.append(("sample_index", int(stage["sample_index"])))  # type: ignore[arg-type]
            if stage_id is not None:
                ls_kwargs.append(("stage_id", stage_id))
            statements.append(CallStmt(callee="study.stages.add_load_state", kwargs=tuple(ls_kwargs), meta=meta))
            continue
        if kind == "set_transport_current":
            if not is_study:
                raise ValueError("set_transport_current action requires the study API surface")
            tc_kwargs: list[tuple[str, object]] = [
                ("module_id", str(stage["module_id"])),
                ("terminal_outward_current_density_Apm2", dict(stage["terminal_outward_current_density_Apm2"])),  # type: ignore[arg-type]
            ]
            if stage_id is not None:
                tc_kwargs.append(("stage_id", stage_id))
            statements.append(CallStmt(callee="study.stages.set_transport_current", kwargs=tuple(tc_kwargs), meta=meta))
            continue
        if kind == "set_spin_torque_enabled":
            if not is_study:
                raise ValueError("set_spin_torque_enabled action requires the study API surface")
            st_kwargs: list[tuple[str, object]] = [
                ("module_id", str(stage["module_id"])),
                ("enabled", bool(stage["enabled"])),
            ]
            if stage_id is not None:
                st_kwargs.append(("stage_id", stage_id))
            statements.append(CallStmt(callee="study.stages.set_spin_torque_enabled", kwargs=tuple(st_kwargs), meta=meta))
            continue
        if kind == "change_device":
            if is_study:
                statements.append(
                    CallStmt(
                        callee="study.stages.change_device",
                        args=(_text_value(stage.get("device")) or "auto",),
                        meta=meta,
                    )
                )
            continue
        if kind == "remove_field_drive":
            if not is_study:
                raise ValueError("remove_field_drive action requires the study API surface")
            rm_kwargs = (("stage_id", stage_id),) if stage_id is not None else ()
            statements.append(
                CallStmt(
                    callee="study.stages.remove_field_drive",
                    args=(str(stage["drive_id"]),),
                    kwargs=rm_kwargs,
                    meta=meta,
                )
            )
            continue
        if kind == "add_field_drive":
            if not is_study:
                raise ValueError("add_field_drive action requires the study API surface")
            drv = _normalize_mapping(stage.get("drive"))
            add_kwargs = (("stage_id", stage_id),) if stage_id is not None else ()
            statements.append(
                CallStmt(
                    callee="study.stages.add_field_drive",
                    args=(RawExpr(_render_regional_field_drive_payload_expr(drv)),),
                    kwargs=add_kwargs,
                    meta=meta,
                )
            )
            continue
        if kind == "table_autosave":
            if not is_study:
                raise ValueError("table_autosave action requires the study API surface")
            ta_args: list[object] = []
            ta_kwargs: list[tuple[str, object]] = []
            if bool(stage.get("enabled", True)):
                tbl = _normalize_mapping(stage.get("table_autosave"))
                sp = _requested_sampling_period_from_ir(tbl, "sample_period_s")
                if sp is not None:
                    ta_args.append(sp)
                if isinstance(tbl.get("quantities"), list):
                    ta_kwargs.append(("quantities", list(tbl["quantities"])))
            else:
                ta_kwargs.append(("enabled", False))
            if stage_id is not None:
                ta_kwargs.append(("stage_id", stage_id))
            statements.append(CallStmt(callee="study.stages.tableautosave", args=tuple(ta_args), kwargs=tuple(ta_kwargs), meta=meta))
            continue
        if kind == "autosave":
            if not is_study:
                raise ValueError("autosave action requires the study API surface")
            au_args: list[object] = []
            au_kwargs: list[tuple[str, object]] = []
            if bool(stage.get("enabled", True)):
                out_map = _normalize_mapping(stage.get("output"))
                qname = _text_value(out_map.get("name")) or _text_value(stage.get("quantity"))
                ev = _requested_sampling_period_from_ir(out_map, "every_seconds")
                if qname:
                    au_args.append(qname)
                if ev is not None:
                    au_kwargs.append(("every", ev))
            else:
                if _text_value(stage.get("quantity")):
                    au_args.append(_text_value(stage.get("quantity")))
                au_kwargs.append(("enabled", False))
            if stage_id is not None:
                au_kwargs.append(("stage_id", stage_id))
            statements.append(CallStmt(callee="study.stages.autosave", args=tuple(au_args), kwargs=tuple(au_kwargs), meta=meta))
            continue

        # 5. Physical stages
        if kind == "hysteresis":
            if not is_study:
                raise ValueError("canonical hysteresis rewrite requires the study API surface")
            stage_for_emit = _normalize_hysteresis_stage_torque_tolerance(stage)
            h_args = _render_hysteresis_payload_args(stage_for_emit)
            statements.extend(
                _emit_scene_sampling_outputs(
                    stage.get("sampling"),
                    magnet_vars,
                    stage_kind=kind,
                    meta=meta,
                )
            )
            statements.append(
                CallStmt(
                    callee="study.stages.add_hysteresis_sweep",
                    args=(RawExpr(", ".join(h_args)),) if h_args else (),
                    meta=meta,
                )
            )
            continue
        if kind == "iv_sweep":
            if not is_study:
                raise ValueError("canonical iv_sweep rewrite requires the study API surface")
            statements.extend(
                _emit_scene_sampling_outputs(
                    stage.get("sampling"),
                    magnet_vars,
                    stage_kind=kind,
                    meta=meta,
                )
            )
            statements.append(
                CallStmt(
                    callee="study.stages.add_iv_sweep",
                    kwargs=tuple(_iv_sweep_kwargs_items(stage, stage_id=stage_id)),
                    meta=meta,
                )
            )
            continue
        if kind == "bias_current_sweep":
            if not is_study:
                raise ValueError("canonical bias_current_sweep rewrite requires the study API surface")
            statements.extend(
                _emit_scene_sampling_outputs(
                    stage.get("sampling"),
                    magnet_vars,
                    stage_kind=kind,
                    meta=meta,
                )
            )
            statements.append(
                CallStmt(
                    callee="study.stages.add_bias_current_sweep",
                    kwargs=tuple(_bias_current_sweep_kwargs_items(stage, stage_id=stage_id)),
                    meta=meta,
                )
            )
            continue
        if kind == "rf_frequency_sweep":
            if not is_study:
                raise ValueError("canonical rf_frequency_sweep rewrite requires the study API surface")
            statements.extend(
                _emit_scene_sampling_outputs(
                    stage.get("sampling"),
                    magnet_vars,
                    stage_kind=kind,
                    meta=meta,
                )
            )
            statements.append(
                CallStmt(
                    callee="study.stages.add_rf_frequency_sweep",
                    kwargs=tuple(_rf_frequency_sweep_kwargs_items(stage, stage_id=stage_id)),
                    meta=meta,
                )
            )
            continue

        if kind == "eigenmodes":
            e_kwargs: list[tuple[str, object]] = []
            if is_study and stage_id is not None:
                e_kwargs.append(("stage_id", stage_id))
            e_kwargs.append(("count", int(stage.get("count", stage.get("eigen_count", 10)))))
            e_kwargs.append(("target", str(stage.get("target") or stage.get("eigen_target") or "lowest")))
            for target_k, source_keys in (
                ("target_frequency", ("target_frequency", "eigen_target_frequency")),
                ("frequency_min", ("frequency_min", "eigen_frequency_min")),
                ("frequency_max", ("frequency_max", "eigen_frequency_max")),
            ):
                for sk in source_keys:
                    val = _number_or_none(stage.get(sk))
                    if val is not None:
                        e_kwargs.append((target_k, val))
                        break
            op = stage.get("operator") or stage.get("eigen_operator")
            if op == "bdmm":
                e_kwargs.extend([("method", "bdmm"), ("operator", "full_2x2"),
                                 ("basis", RawExpr(render_bloch_basis(stage)))])
            elif op not in (None, "linearized_llg"):
                e_kwargs.append(("operator", str(op)))
            inc_demag = stage.get("include_demag", stage.get("eigen_include_demag"))
            if isinstance(inc_demag, bool):
                e_kwargs.append(("include_demag", inc_demag))
            for key, alias in (
                ("equilibrium_source", "eigen_equilibrium_source"),
                ("equilibrium_artifact", "eigen_equilibrium_artifact"),
                ("normalization", "eigen_normalization"),
                ("damping_policy", "eigen_damping_policy"),
                ("magnetostatic_bc", "eigen_magnetostatic_bc"),
            ):
                val = stage.get(key) if stage.get(key) is not None else stage.get(alias)
                if val not in (None, ""):
                    e_kwargs.append((key, str(val)))
            raw_kvec = stage.get("k_vector") if stage.get("k_vector") is not None else stage.get("eigen_k_vector")
            if isinstance(raw_kvec, Sequence) and not isinstance(raw_kvec, (str, bytes)) and len(raw_kvec) == 3:
                e_kwargs.append(("k_vector", tuple(float(c) for c in raw_kvec)))
            elif isinstance(raw_kvec, str) and raw_kvec.strip():
                parts = [p.strip() for p in raw_kvec.split(",")]
                if len(parts) == 3:
                    e_kwargs.append(("k_vector", tuple(float(c) for c in parts)))
            raw_ksamp = stage.get("k_sampling")
            if raw_ksamp is not None:
                ks_expr = _render_k_sampling_expr(raw_ksamp)
                if ks_expr is not None:
                    e_kwargs.append(("k_sampling", RawExpr(ks_expr)))
            elif stage.get("eigen_k_path") not in (None, ""):
                kp_expr = _render_stage_k_path_expr(stage["eigen_k_path"])
                if kp_expr is not None:
                    e_kwargs.append(("k_sampling", RawExpr(kp_expr)))
            raw_sweep = stage.get("bias_field_sweep") or stage.get("eigen_bias_field_sweep")
            if isinstance(raw_sweep, Mapping) and raw_sweep:
                samples = raw_sweep.get("samples_a_per_m") or raw_sweep.get("samples")
                if samples:
                    sweep_parts = [f"samples_a_per_m={_py_bias_field_sweep_samples_literal(samples)}"]
                    if raw_sweep.get("equilibrium_policy") is not None:
                        sweep_parts.append(f"equilibrium_policy={_py_repr(str(raw_sweep['equilibrium_policy']))}")
                    if raw_sweep.get("continuation_seed") is not None:
                        sweep_parts.append(f"continuation_seed={_py_repr(str(raw_sweep['continuation_seed']))}")
                    e_kwargs.append(("bias_field_sweep", RawExpr(f"fm.BiasFieldSweep({', '.join(sweep_parts)})")))
            raw_tracking = stage.get("mode_tracking")
            if isinstance(raw_tracking, Mapping) and raw_tracking:
                e_kwargs.append(("mode_tracking", _render_mode_tracking_call(raw_tracking, meta=meta)))
            raw_bc = (
                stage.get("bc")
                if stage.get("bc") is not None
                else (stage.get("eigen_spin_wave_bc_config") or stage.get("eigen_spin_wave_bc"))
            )
            if raw_bc not in (None, "", "free"):
                e_kwargs.append(("bc", RawExpr(_render_spin_wave_bc_expr(raw_bc))))
            for tk, sks in (
                ("solver_rtol", ("solver_rtol", "eigen_solver_rtol", "eigen_solver_residual_tolerance")),
                ("solver_max_outer_iterations", ("solver_max_outer_iterations", "eigen_solver_max_outer_iterations")),
                ("solver_max_linear_iterations", ("solver_max_linear_iterations", "eigen_solver_max_linear_iterations")),
            ):
                for sk in sks:
                    raw_sv = stage.get(sk)
                    if raw_sv is not None:
                        val = _number_or_none(raw_sv) if tk == "solver_rtol" else _positive_int(raw_sv)
                        if val is not None:
                            e_kwargs.append((tk, val))
                            break
            if stage.get("include_mechanics") is True or stage.get("eigen_include_mechanics") is True:
                e_kwargs.append(("include_mechanics", True))
            eq_mech = stage.get("equilibrium_mechanics") or stage.get("eigen_equilibrium_mechanics")
            if isinstance(eq_mech, Mapping):
                e_kwargs.append(("equilibrium_mechanics", RawExpr(_render_equilibrium_mechanics_expr(eq_mech))))
            mech_damp = _text_value(stage.get("mechanical_damping_policy") or stage.get("eigen_mechanical_damping_policy"))
            if mech_damp:
                e_kwargs.append(("mechanical_damping_policy", mech_damp))
            callee = "study.stages.add_eigenmodes" if is_study else "fm.eigenmodes"
            statements.append(CallStmt(callee=callee, kwargs=tuple(e_kwargs), meta=meta))
            continue

        if kind == "frequency_response":
            raw_freqs = (
                stage.get("frequencies_hz")
                if stage.get("frequencies_hz") not in (None, "", [])
                else stage.get("frequency_values_hz")
            )
            freqs = list(_scene_float_sequence(raw_freqs) or ())
            fr_kwargs: list[tuple[str, object]] = []
            if is_study and stage_id is not None:
                fr_kwargs.append(("stage_id", stage_id))
            fr_kwargs.append(("frequencies_hz", freqs))
            exc_raw = (
                stage.get("excitation_field_au_per_m")
                if stage.get("excitation_field_au_per_m") not in (None, "")
                else stage.get("frequency_excitation_field_au_per_m")
            )
            exc = _scene_float_sequence(exc_raw, count=3)
            if exc is not None:
                fr_kwargs.append(("excitation_field_au_per_m", tuple(float(c) for c in exc)))
            exc_phase_raw = (
                stage.get("excitation_phase_rad")
                if stage.get("excitation_phase_rad") not in (None, "")
                else stage.get("frequency_excitation_phase_rad")
            )
            exc_phase = _number_or_none(exc_phase_raw)
            if exc_phase is not None:
                fr_kwargs.append(("excitation_phase_rad", exc_phase))
            raw_spatial_profile = (
                stage.get("excitation_spatial_profile")
                if stage.get("excitation_spatial_profile") is not None
                else stage.get("frequency_excitation_spatial_profile")
            )
            if isinstance(raw_spatial_profile, Mapping):
                sp_expr = _render_spatial_rf_profile_expr(raw_spatial_profile)
                if sp_expr is not None:
                    fr_kwargs.append(("excitation_spatial_profile", RawExpr(sp_expr)))
            obs = _text_value(stage.get("observable") or stage.get("frequency_observable"))
            if obs:
                fr_kwargs.append(("observable", obs))
            inc_demag = (
                stage.get("include_demag")
                if isinstance(stage.get("include_demag"), bool)
                else stage.get("frequency_include_demag")
            )
            if isinstance(inc_demag, bool):
                fr_kwargs.append(("include_demag", inc_demag))
            for key, alias in (
                ("equilibrium_source", "frequency_equilibrium_source"),
                ("equilibrium_artifact", "frequency_equilibrium_artifact"),
                ("normalization", "frequency_normalization"),
                ("damping_policy", "frequency_damping_policy"),
                ("magnetostatic_bc", "frequency_magnetostatic_bc"),
                ("solver_method", "frequency_solver_method"),
                ("solver_preconditioner", "frequency_solver_preconditioner"),
            ):
                val = stage.get(key) if stage.get(key) not in (None, "") else stage.get(alias)
                if val not in (None, ""):
                    fr_kwargs.append((key, str(val)))
            workspace = frequency_workspace_bytes(stage)
            if workspace is not None:
                fr_kwargs.append(("solver_preconditioner_workspace_bytes", workspace))
            fr_rtol_raw = (
                stage.get("solver_rtol")
                if stage.get("solver_rtol") not in (None, "")
                else stage.get("frequency_solver_rtol")
            )
            fr_rtol = _number_or_none(fr_rtol_raw)
            if fr_rtol is not None:
                fr_kwargs.append(("solver_rtol", fr_rtol))
            fr_max_raw = (
                stage.get("solver_max_iterations")
                if stage.get("solver_max_iterations") not in (None, "")
                else stage.get("frequency_solver_max_iterations")
            )
            fr_max_iter = _positive_int(fr_max_raw)
            if fr_max_iter is not None:
                fr_kwargs.append(("solver_max_iterations", fr_max_iter))
            fr_restart_raw = (
                stage.get("solver_restart_iterations")
                if stage.get("solver_restart_iterations") not in (None, "")
                else stage.get("frequency_solver_restart_iterations")
            )
            fr_restart = _positive_int(fr_restart_raw)
            if fr_restart is not None:
                fr_kwargs.append(("solver_restart_iterations", fr_restart))
            raw_kvec = (
                stage.get("k_vector")
                if stage.get("k_vector") not in (None, "")
                else stage.get("frequency_k_vector")
            )
            parsed_kvec = _scene_float_sequence(raw_kvec, count=3)
            if parsed_kvec is not None:
                fr_kwargs.append(("k_vector", tuple(float(c) for c in parsed_kvec)))
            raw_ksamp = (
                stage.get("k_sampling")
                if stage.get("k_sampling") is not None
                else stage.get("frequency_k_sampling")
            )
            if raw_ksamp is not None:
                if isinstance(raw_ksamp, Mapping) and raw_ksamp.get("kind") == "single":
                    ks_single = _scene_float_sequence(raw_ksamp.get("k_vector"), count=3)
                    if ks_single is not None and parsed_kvec is None:
                        fr_kwargs.append(("k_vector", tuple(float(c) for c in ks_single)))
                else:
                    ks_expr = _render_k_sampling_expr(raw_ksamp)
                    if ks_expr is not None:
                        fr_kwargs.append(("k_sampling", RawExpr(ks_expr)))
            elif stage.get("frequency_k_path") not in (None, ""):
                kp_expr = _render_stage_k_path_expr(stage["frequency_k_path"])
                if kp_expr is not None:
                    fr_kwargs.append(("k_sampling", RawExpr(kp_expr)))
            raw_bc = (
                stage.get("frequency_spin_wave_bc_config")
                if isinstance(stage.get("frequency_spin_wave_bc_config"), Mapping)
                else (
                    stage.get("bc")
                    if stage.get("bc") not in (None, "")
                    else stage.get("frequency_spin_wave_bc")
                )
            )
            if raw_bc not in (None, "", "free"):
                fr_kwargs.append(("bc", RawExpr(_render_spin_wave_bc_expr(raw_bc))))
            if stage.get("include_mechanics") is True or stage.get("frequency_include_mechanics") is True:
                fr_kwargs.append(("include_mechanics", True))
            eq_mech = stage.get("equilibrium_mechanics") or stage.get("frequency_equilibrium_mechanics")
            if isinstance(eq_mech, Mapping):
                fr_kwargs.append(("equilibrium_mechanics", RawExpr(_render_equilibrium_mechanics_expr(eq_mech))))
            mech_damp = _text_value(stage.get("mechanical_damping_policy") or stage.get("frequency_mechanical_damping_policy"))
            if mech_damp:
                fr_kwargs.append(("mechanical_damping_policy", mech_damp))
            callee = "study.stages.add_frequency_response" if is_study else "fm.frequency_response"
            statements.append(CallStmt(callee=callee, kwargs=tuple(fr_kwargs), meta=meta))
            continue

        if kind == "minimize":
            m_kwargs: list[tuple[str, object]] = []
            if is_study and stage_id is not None:
                m_kwargs.append(("stage_id", stage_id))
            if stage.get("method") is not None:
                m_kwargs.append(("method", str(stage["method"])))
            tol = _number_or_none(stage.get("torque_tolerance", stage.get("tol")))
            if tol is not None:
                m_kwargs.append(("tolA", tol))
            max_steps = _positive_int(stage.get("max_steps"))
            if max_steps is not None:
                m_kwargs.append(("max_steps", max_steps))
            e_tol = _number_or_none(stage.get("energy_tolerance"))
            if e_tol is not None:
                m_kwargs.append(("energy_tolerance", e_tol))
            if is_study:
                m_constraints = _stage_constraints_for(
                    stage,
                    stage_id=stage_id,
                    stage_level_constraints=stage_level_constraints,
                    selections_by_id=selections_by_id,
                    meta=meta,
                )
                if m_constraints:
                    m_kwargs.append(("constraints", m_constraints))
            callee = "study.stages.add_minimize" if is_study else "fm.minimize"
            statements.append(CallStmt(callee=callee, kwargs=tuple(m_kwargs), meta=meta))
            continue

        if kind == "relax":
            r_kwargs: list[tuple[str, object]] = []
            if is_study and stage_id is not None:
                r_kwargs.append(("stage_id", stage_id))
            algorithm = str(stage.get("algorithm") or stage.get("relax_algorithm") or "llg_overdamped")
            r_kwargs.append(("algorithm", algorithm))
            raw_stop = stage.get("stop")
            if isinstance(raw_stop, Mapping) and raw_stop:
                stop_kw: list[tuple[str, object]] = []
                for sk in ("torque_tolerance_apm", "energy_tolerance_j", "max_steps", "max_relaxation_time_s"):
                    if raw_stop.get(sk) is not None:
                        stop_kw.append((sk, raw_stop[sk]))
                if stop_kw:
                    r_kwargs.append(("stop", CallStmt(callee="fm.RelaxStop", kwargs=tuple(stop_kw), meta=meta)))
            else:
                tol = _number_or_none(stage.get("torque_tolerance_apm", stage.get("torque_tolerance", stage.get("tol"))))
                if tol is not None:
                    r_kwargs.append(("tolA", tol))
                max_steps = _positive_int(stage.get("max_steps"))
                if max_steps is not None:
                    r_kwargs.append(("max_steps", max_steps))
                e_tol = _number_or_none(stage.get("energy_tolerance_j", stage.get("energy_tolerance")))
                if e_tol is not None:
                    r_kwargs.append(("energy_tolerance", e_tol))
                max_rt = _number_or_none(
                    stage.get("max_relaxation_time_s", stage.get("max_physical_time_s", stage.get("max_pseudotime_s")))
                )
                if max_rt is not None:
                    r_kwargs.append(("max_relaxation_time_s", max_rt))
            relax_alpha = _number_or_none(stage.get("relax_alpha"))
            if relax_alpha is not None:
                r_kwargs.append(("relax_alpha", relax_alpha))
            r_solver = stage.get("integrator") or (stage.get("solver") if isinstance(stage.get("solver"), str) else None)
            if isinstance(r_solver, str) and r_solver.strip() and r_solver != "auto":
                r_kwargs.append(("solver", r_solver.strip()))
            r_dt = _number_or_none(stage.get("fixed_timestep", stage.get("dt")))
            if r_dt is not None:
                r_kwargs.append(("dt", r_dt))
            else:
                r_adapt = stage.get("adaptive_timestep")
                if isinstance(r_adapt, Mapping) and r_adapt and is_study:
                    a_kw = tuple(
                        normalize_adaptive_timestep_fields(
                            r_adapt, context="stage.relax.adaptive_timestep"
                        ).items()
                    )
                    if a_kw:
                        r_kwargs.append(("adaptive_timestep", CallStmt(callee="fm.AdaptiveTimestep", kwargs=a_kw, meta=meta)))
                else:
                    r_max_err = _number_or_none(stage.get("max_error", stage.get("max_err")))
                    if r_max_err is not None:
                        r_kwargs.append(("max_error", r_max_err))
                    for k in ("dt_initial", "dt_min", "dt_max"):
                        if k == "dt_initial" and not is_study:
                            continue
                        val = _number_or_none(stage.get(k))
                        if val is not None:
                            r_kwargs.append((k, val))
            r_demag_iv = _number_or_none(stage.get("demag_interval_s"))
            if r_demag_iv is None and isinstance(stage.get("field_refresh"), Mapping):
                r_demag_iv = _number_or_none(stage["field_refresh"].get("demag_interval_s"))  # type: ignore[index]
            if r_demag_iv is not None:
                r_kwargs.append(
                    ("field_refresh", CallStmt(callee="fm.FieldRefreshPolicy", kwargs=(("demag_interval_s", r_demag_iv),), meta=meta))
                )
            mechanics = stage.get("mechanics")
            if isinstance(mechanics, str) and mechanics:
                r_kwargs.append(("mechanics", mechanics))
            r_el_rtol = _number_or_none(stage.get("elastic_rtol"))
            if r_el_rtol is not None and is_study:
                r_kwargs.append(("elastic_rtol", r_el_rtol))
            r_mech_solver = _text_value(stage.get("mechanical_solver"))
            if r_mech_solver and r_mech_solver != "auto" and is_study:
                r_kwargs.append(("mechanical_solver", r_mech_solver))
            r_mechanical_layout = _text_value(stage.get("mechanical_layout"))
            if r_mechanical_layout and is_study:
                r_kwargs.append(("mechanical_layout", r_mechanical_layout))
            if is_study:
                r_kin = _text_value(stage.get("kinematics"))
                if r_kin:
                    r_kwargs.append(("kinematics", r_kin))
                r_nmax = _positive_int(stage.get("newton_max_iterations"))
                if r_nmax is not None:
                    r_kwargs.append(("newton_max_iterations", r_nmax))
                r_nrtol = _number_or_none(stage.get("newton_rtol"))
                if r_nrtol is not None:
                    r_kwargs.append(("newton_rtol", r_nrtol))
                r_natol = _number_or_none(stage.get("newton_atol"))
                if r_natol is not None:
                    r_kwargs.append(("newton_atol", r_natol))
                r_lsteps = _positive_int(stage.get("load_steps"))
                if r_lsteps is not None:
                    r_kwargs.append(("load_steps", r_lsteps))
            if is_study:
                r_constraints = _stage_constraints_for(
                    stage,
                    stage_id=stage_id,
                    stage_level_constraints=stage_level_constraints,
                    selections_by_id=selections_by_id,
                    meta=meta,
                )
                if r_constraints:
                    r_kwargs.append(("constraints", r_constraints))
            base_call = CallStmt(
                callee="study.stages.add_relax" if is_study else "fm.relax",
                kwargs=tuple(r_kwargs),
                meta=meta,
            )
            chain_calls: list[CallStmt] = []
            if is_study:
                raw_tbl = stage.get("table_autosave")
                if isinstance(raw_tbl, Mapping):
                    es = _positive_int(raw_tbl.get("every_steps"))
                    if es is not None:
                        t_kw: list[tuple[str, object]] = [("every_steps", es)]
                        if isinstance(raw_tbl.get("quantities"), list):
                            t_kw.append(("quantities", list(raw_tbl["quantities"])))
                        if str(raw_tbl.get("table_id") or "default") != "default":
                            t_kw.append(("table_id", str(raw_tbl["table_id"])))
                        chain_calls.append(CallStmt(callee="tableautosave", kwargs=tuple(t_kw), meta=meta))
                raw_au = stage.get("autosave")
                if isinstance(raw_au, Mapping):
                    au_call = _render_stage_autosave_dict_suffix(raw_au)
                    if au_call is not None:
                        chain_calls.append(au_call)
            if chain_calls:
                statements.append(MethodChainStmt(base=base_call, calls=tuple(chain_calls), meta=meta))
            else:
                statements.append(base_call)
            continue

        probe = stage_probe_quantity(stage)
        if probe is not None:
            probe_args = [("quantity", probe)]
            if stage_id is not None:
                probe_args.append(("stage_id", stage_id))
            statements.append(CallStmt(
                callee="study.stages.add_static_probe", kwargs=tuple(probe_args), meta=meta,
            ))
            continue

        # Default: run (time evolution)
        response = _run_spin_wave_response(stage.get("spin_wave_response"))
        if response is not None:
            statements.append(CallStmt(
                callee="study.runtime_metadata" if is_study else "fm.runtime_metadata",
                args=("spin_wave_response", response),
                meta=meta,
            ))
        until = _number_or_none(stage.get("until_seconds", stage.get("until")))
        if until is None:
            raise ValueError("run stage requires finite until_seconds")
        damping_overrides = stage.get("gilbert_damping_by_object")
        damping_restore: list[tuple[str, float]] = []
        if isinstance(damping_overrides, Mapping):
            for oid, raw_alpha in damping_overrides.items():
                var_name = magnet_vars_by_id.get(str(oid))
                alpha_val = _number_or_none(raw_alpha)
                if var_name is not None and alpha_val is not None:
                    statements.append(AssignStmt(target=f"{var_name}.alpha", value=alpha_val, meta=meta))
                    if str(oid) in base_alpha_by_id:
                        damping_restore.append((var_name, base_alpha_by_id[str(oid)]))

        if is_study:
            run_kwargs: list[tuple[str, object]] = []
            if stage_id is not None:
                run_kwargs.append(("stage_id", stage_id))
            run_kwargs.append(("until", until))
            mechanics = stage.get("mechanics")
            if isinstance(mechanics, str) and mechanics:
                run_kwargs.append(("mechanics", mechanics))
            mech_scheme = _text_value(stage.get("mechanical_scheme"))
            if mech_scheme and mech_scheme != "auto":
                run_kwargs.append(("mechanical_scheme", mech_scheme))
            mech_solver = _text_value(stage.get("mechanical_solver"))
            if mech_solver and mech_solver != "auto":
                run_kwargs.append(("mechanical_solver", mech_solver))
            mechanical_layout = _text_value(stage.get("mechanical_layout"))
            if mechanical_layout:
                run_kwargs.append(("mechanical_layout", mechanical_layout))
            rho_inf = _number_or_none(stage.get("rho_inf"))
            if rho_inf is not None:
                run_kwargs.append(("rho_inf", rho_inf))
            el_rtol = _number_or_none(stage.get("elastic_rtol"))
            if el_rtol is not None and mechanics == "quasistatic":
                run_kwargs.append(("elastic_rtol", el_rtol))
            mech_dt = _number_or_none(stage.get("mechanical_dt"))
            if mech_dt is not None:
                run_kwargs.append(("mechanical_dt", mech_dt))
            run_kin = _text_value(stage.get("kinematics"))
            if run_kin:
                run_kwargs.append(("kinematics", run_kin))
            run_nmax = _positive_int(stage.get("newton_max_iterations"))
            if run_nmax is not None:
                run_kwargs.append(("newton_max_iterations", run_nmax))
            run_nrtol = _number_or_none(stage.get("newton_rtol"))
            if run_nrtol is not None:
                run_kwargs.append(("newton_rtol", run_nrtol))
            run_natol = _number_or_none(stage.get("newton_atol"))
            if run_natol is not None:
                run_kwargs.append(("newton_atol", run_natol))
            run_lsteps = _positive_int(stage.get("load_steps"))
            if run_lsteps is not None:
                run_kwargs.append(("load_steps", run_lsteps))
            run_constraints = _stage_constraints_for(
                stage,
                stage_id=stage_id,
                stage_level_constraints=stage_level_constraints,
                selections_by_id=selections_by_id,
                meta=meta,
            )
            if run_constraints:
                run_kwargs.append(("constraints", run_constraints))
            base_call = CallStmt(callee="study.stages.add_run", kwargs=tuple(run_kwargs), meta=meta)
            chain_calls = []
            raw_au = stage.get("autosave")
            if isinstance(raw_au, Mapping):
                au_call = _render_stage_autosave_dict_suffix(raw_au)
                if au_call is not None:
                    chain_calls.append(au_call)
            if chain_calls:
                statements.append(MethodChainStmt(base=base_call, calls=tuple(chain_calls), meta=meta))
            else:
                statements.append(base_call)
        else:
            statements.append(CallStmt(callee="fm.run", args=(until,), meta=meta))

        for var_name, orig_alpha in damping_restore:
            statements.append(AssignStmt(target=f"{var_name}.alpha", value=orig_alpha, meta=meta))

    # Restore base_field at the end of the sequence if any stage mutated b_ext
    if active_field != base_field and base_field is not None:
        statements.append(
            CallStmt(
                callee=f"{root}.b_ext",
                args=tuple(base_field),
                meta=StatementMeta(domain="stages", field_path="external_field", surface=surface),
            )
        )

    # Restore base_solver at the end of the sequence if any stage mutated solver
    end_transition = _solver_transition_dict(active_solver, base_solver)
    if end_transition is not None:
        restore_stmt = _render_stage_solver_dict(
            end_transition,
            root=root,
            meta=StatementMeta(domain="stages", field_path="solver", surface=surface),
        )
        if restore_stmt is not None:
            statements.append(restore_stmt)

    return statements


class _RawExpression:
    """Python source that ``_python_literal`` must emit verbatim."""

    def __init__(self, source: str) -> None:
        self._source = source

    def __repr__(self) -> str:
        return self._source


def _run_spin_wave_response(raw: object) -> dict[str, object] | None:
    """A Run may carry FFT settings even without an explicit FFT action."""
    if raw is None:
        return None
    if not isinstance(raw, Mapping):
        raise ValueError("Run spin_wave_response must be an object")
    from fullmag.model.study import FiniteKResponseAnalysis, GammaResponseAnalysis

    args = dict(raw)
    schema = "spin_wave_response.request.v1"
    if args.pop("schema_version", schema) != schema:
        raise ValueError("Unsupported Run spin_wave_response schema_version")
    analysis = args.pop("analysis", "gamma")
    try:
        if analysis == "gamma":
            return GammaResponseAnalysis(**args).to_runtime_metadata()
        if analysis == "finite_k":
            return FiniteKResponseAnalysis(**args).to_runtime_metadata()
    except TypeError as exc:
        raise ValueError("Invalid Run spin_wave_response fields") from exc
    raise ValueError(f"Unsupported Run spin_wave_response analysis '{analysis}'")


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
        and not (value is False and key.startswith(("eigen_", "frequency_")))
        and not (key == "enabled" and value is True)
    )
    if unsupported:
        names = ", ".join(unsupported)
        raise ValueError(f"scene_document_{kind}_stage_unrendered_fields: {names}")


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
                "adaptive_timestep=fm.AdaptiveTimestep(" + ", ".join(adaptive_args) + ")"
            )
        else:
            raise ValueError(
                f"SceneDocument adaptive_timestep mode {mode!r} is unsupported"
            )
    return args


def _render_scene_solver_call(source: Mapping[str, object]) -> str | None:
    args = _scene_solver_keyword_args(source)
    return f"study.solver({', '.join(args)})" if args else None


def _without_default_hysteresis_sampling(
    stage: Mapping[str, object],
) -> Mapping[str, object]:
    """Drop ``sampling`` when it is exactly what ``add_hysteresis_sweep`` adds itself."""
    sampling = stage.get("sampling")
    default_outputs = [
        {"kind": "field", "name": "m", "every_seconds": 1e-12},
        {"kind": "scalar", "name": "E_total", "every_seconds": 1e-12},
    ]
    if (
        isinstance(sampling, Mapping)
        and sampling.get("outputs") == default_outputs
        and all(
            key == "outputs" or not _has_scene_stage_content(value)
            for key, value in sampling.items()
        )
    ):
        return {key: value for key, value in stage.items() if key != "sampling"}
    return stage


def _scene_relax_uses_llg(stage: Mapping[str, object]) -> bool:
    return (
        stage.get("algorithm") or stage.get("relax_algorithm") or "llg_overdamped"
    ) == "llg_overdamped"


def _relax_stage_timestep_kwargs(
    stage: Mapping[str, object], solver: object
) -> dict[str, object]:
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
                    "growth_limit", "shrink_limit", "max_spin_rotation", "norm_tolerance",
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
    nested_interval = (
        _finite_number(refresh.get("demag_interval_s"))
        if isinstance(refresh, Mapping)
        else None
    )
    demag_interval = _finite_number(stage.get("demag_interval_s"))
    if (
        nested_interval is not None
        and demag_interval is not None
        and nested_interval != demag_interval
    ):
        raise ValueError("Relax demag_interval_s conflicts with field_refresh")
    if demag_interval is None:
        demag_interval = nested_interval
    if demag_interval is not None:
        kwargs["field_refresh"] = _RawExpression(
            f"fm.FieldRefreshPolicy(demag_interval_s={_py_number(demag_interval)})"
        )
    kwargs.update(
        _relax_stage_timestep_kwargs(stage, solver if _scene_relax_uses_llg(stage) else {})
    )
    relax_mechanics = _text_value(stage.get("mechanics"))
    if relax_mechanics:
        kwargs["mechanics"] = relax_mechanics
    relax_elastic_rtol = _finite_number(stage.get("elastic_rtol"))
    if relax_elastic_rtol is not None:
        kwargs["elastic_rtol"] = relax_elastic_rtol
    relax_mech_solver = _text_value(stage.get("mechanical_solver"))
    if relax_mech_solver and relax_mech_solver != "auto":
        kwargs["mechanical_solver"] = relax_mech_solver
    relax_mechanical_layout = _text_value(stage.get("mechanical_layout"))
    if relax_mechanical_layout:
        kwargs["mechanical_layout"] = relax_mechanical_layout
    relax_kin = _text_value(stage.get("kinematics"))
    if relax_kin:
        kwargs["kinematics"] = relax_kin
    relax_nmax = _positive_int(stage.get("newton_max_iterations"))
    if relax_nmax is not None:
        kwargs["newton_max_iterations"] = relax_nmax
    relax_nrtol = _finite_number(stage.get("newton_rtol"))
    if relax_nrtol is not None:
        kwargs["newton_rtol"] = relax_nrtol
    relax_natol = _finite_number(stage.get("newton_atol"))
    if relax_natol is not None:
        kwargs["newton_atol"] = relax_natol
    relax_lsteps = _positive_int(stage.get("load_steps"))
    if relax_lsteps is not None:
        kwargs["load_steps"] = relax_lsteps
    return kwargs


def _render_scene_stage_bootstrap(
    stage: Mapping[str, object],
    *,
    index: int,
    solver: object,
    magnet_vars: dict[str, str],
    mask_renderer: "_MaskAntennaRenderer | None" = None,
    source_preparation_assets=None,
) -> list[str]:
    """Compatibility helper retained until Plan D retires direct test imports."""
    stage = normalize_stage_mechanics_fields(stage)
    kind = str(stage.get("kind") or "relax").strip().lower()
    stage_id_value = stage.get("stage_id")
    stage_id = (
        stage_id_value.strip()
        if isinstance(stage_id_value, str) and stage_id_value.strip()
        else None
    )
    stage_id_arg = {"stage_id": stage_id} if stage_id is not None else {}

    if kind == "antenna_field_solve":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"definition", "port_mode_ids"}
        )
        definition = stage["definition"]
        return [
            f"study.stages.add_antenna_field_solve(id={_py_literal(definition['id'])}, "  # type: ignore[index]
            f"definition={_render_antenna_field_solve_definition_expr(definition, source_preparation_assets=source_preparation_assets)})"  # type: ignore[arg-type]
        ]
    if kind == "antenna_source_spectrum":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"request"})
        return [
            f"study.add_antenna_spectrum_request(request={_render_antenna_spectrum_request_expr(stage['request'])})"  # type: ignore[arg-type]
        ]
    if kind == "add_solved_antenna_drive":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"drive", "projection"}
        )
        return [
            f"study.add_solved_antenna_drive(drive={_render_solved_antenna_drive_expr(stage['drive'])}, "  # type: ignore[arg-type]
            f"projection={_render_antenna_projection_expr(stage['projection'])})"  # type: ignore[arg-type]
        ]

    if kind == "relax":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds", "algorithm", "relax_algorithm", "torque_tolerance",
                "torque_tolerance_apm", "tol", "energy_tolerance", "energy_tolerance_j",
                "max_steps", "max_relaxation_time_s", "max_pseudotime_s",
                "max_physical_time_s", "relax_alpha", "integrator", "solver",
                "fixed_timestep", "dt", "adaptive_timestep", "dt_initial", "dt_min",
                "dt_max", "max_err", "max_error", "demag_interval_s", "field_refresh",
                "gamma", "g", "autosave", "table_autosave", "mechanics",
                "elastic_rtol", "mechanical_solver", "mechanical_layout", "kinematics",
                "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps",
            },
        )
        kwargs = _scene_relax_stage_kwargs(stage, solver=solver)
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
        call = f"study.stages.add_relax({_python_keyword_args(kwargs)})"
        call += _render_scene_relax_table_autosave_suffix(
            stage.get("table_autosave"), kind=kind, index=index
        )
        call += _render_scene_stage_autosave_suffix(stage.get("autosave"))
        return [call]

    if kind == "run":
        probe = stage_probe_quantity(stage)
        if probe is not None:
            args = _python_keyword_args({"quantity": probe, **stage_id_arg})
            return [f"study.stages.add_static_probe({args})"]
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "until_seconds", "integrator", "fixed_timestep", "adaptive_timestep",
                "dt_initial", "dt_min", "dt_max", "max_err", "demag_interval_s",
                "spin_wave_response",
                "gamma", "g", "autosave", "sampling", "mechanics",
                "mechanical_scheme", "mechanical_solver", "mechanical_layout", "rho_inf", "elastic_rtol", "mechanical_dt",
                "kinematics", "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps",
            },
        )
        until_seconds = _finite_number(stage.get("until_seconds"))
        if until_seconds is None or until_seconds <= 0.0:
            raise ValueError(
                f"SceneDocument stages[{index}] run requires positive until_seconds"
            )
        solver_call = _render_scene_solver_call(stage)
        solver_lines = [solver_call] if solver_call is not None else []
        kwargs = {"until": until_seconds, **stage_id_arg}
        run_mechanics = _text_value(stage.get("mechanics"))
        if run_mechanics:
            kwargs["mechanics"] = run_mechanics
        run_mech_scheme = _text_value(stage.get("mechanical_scheme"))
        if run_mech_scheme and run_mech_scheme != "auto":
            kwargs["mechanical_scheme"] = run_mech_scheme
        run_mech_solver = _text_value(stage.get("mechanical_solver"))
        if run_mech_solver and run_mech_solver != "auto":
            kwargs["mechanical_solver"] = run_mech_solver
        run_mechanical_layout = _text_value(stage.get("mechanical_layout"))
        if run_mechanical_layout:
            kwargs["mechanical_layout"] = run_mechanical_layout
        run_rho_inf = _finite_number(stage.get("rho_inf"))
        if run_rho_inf is not None:
            kwargs["rho_inf"] = run_rho_inf
        run_elastic_rtol = _finite_number(stage.get("elastic_rtol"))
        if run_elastic_rtol is not None and run_mechanics == "quasistatic":
            kwargs["elastic_rtol"] = run_elastic_rtol
        run_mech_dt = _finite_number(stage.get("mechanical_dt"))
        if run_mech_dt is not None:
            kwargs["mechanical_dt"] = run_mech_dt
        run_kin = _text_value(stage.get("kinematics"))
        if run_kin:
            kwargs["kinematics"] = run_kin
        run_nmax = _positive_int(stage.get("newton_max_iterations"))
        if run_nmax is not None:
            kwargs["newton_max_iterations"] = run_nmax
        run_nrtol = _finite_number(stage.get("newton_rtol"))
        if run_nrtol is not None:
            kwargs["newton_rtol"] = run_nrtol
        run_natol = _finite_number(stage.get("newton_atol"))
        if run_natol is not None:
            kwargs["newton_atol"] = run_natol
        run_lsteps = _positive_int(stage.get("load_steps"))
        if run_lsteps is not None:
            kwargs["load_steps"] = run_lsteps
        response = _run_spin_wave_response(stage.get("spin_wave_response"))
        if response is not None:
            solver_lines.append(f"study.runtime_metadata('spin_wave_response', {_python_literal(response)})")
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
                "algorithm", "relax_algorithm", "torque_tolerance", "energy_tolerance",
                "max_steps", "max_relaxation_time_s", "integrator", "fixed_timestep",
                "adaptive_timestep", "dt_initial", "dt_min", "dt_max", "max_err",
                "demag_interval_s", "gamma", "g", "autosave", "table_autosave",
                "mechanics", "elastic_rtol", "mechanical_solver", "mechanical_layout", "kinematics",
                "newton_max_iterations", "newton_rtol", "newton_atol", "load_steps",
            },
        )
        kwargs = _scene_relax_stage_kwargs(stage, solver=solver)
        kwargs["algorithm"] = "projected_gradient_bb"
        if stage_id is not None:
            kwargs["stage_id"] = stage_id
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
                "integrator", "fixed_timestep", "demag_interval_s", "gamma", "g",
                "eigen_count", "eigen_solver_rtol", "eigen_solver_residual_tolerance",
                "eigen_solver_max_outer_iterations", "max_outer_iterations",
                "eigen_solver_max_linear_iterations", "max_linear_iterations",
                "eigen_target", "eigen_target_frequency", "eigen_frequency_min",
                "eigen_frequency_max", "eigen_operator", "eigen_include_demag",
                "bdmm_harmonics", "bdmm_thickness_modes",
                "eigen_equilibrium_source", "eigen_equilibrium_artifact",
                "eigen_normalization", "eigen_damping_policy", "eigen_k_vector",
                "eigen_k_path", "eigen_spin_wave_bc", "eigen_spin_wave_bc_config",
                "eigen_magnetostatic_bc", "eigen_bias_field_sweep",
                "eigen_include_mechanics", "eigen_equilibrium_mechanics",
                "eigen_mechanical_damping_policy",
            },
        )
        raw_count = stage.get("eigen_count")
        count = 10 if raw_count in (None, "") else _positive_int(raw_count)
        if count is None:
            raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid eigen_count.")
        kwargs = {
            "count": count,
            "target": _text_value(stage.get("eigen_target")) or "lowest",
            "operator": _text_value(stage.get("eigen_operator")) or "linearized_llg",
            "include_demag": stage.get("eigen_include_demag", True),
            "equilibrium_source": _text_value(stage.get("eigen_equilibrium_source")) or "relax",
            "normalization": _text_value(stage.get("eigen_normalization")) or "unit_l2",
            "damping_policy": _text_value(stage.get("eigen_damping_policy")) or "ignore",
            "magnetostatic_bc": _text_value(stage.get("eigen_magnetostatic_bc")) or "open",
        }
        for target, source in (
            ("target_frequency", "eigen_target_frequency"),
            ("frequency_min", "eigen_frequency_min"),
            ("frequency_max", "eigen_frequency_max"),
        ):
            value = _finite_number(stage.get(source))
            if stage.get(source) not in (None, ""):
                if value is None:
                    raise ValueError(
                        f"SceneDocument eigenmodes stage {index} has invalid {source}."
                    )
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
        for field, key, aliases in (
            ("solver_rtol", "eigen_solver_rtol", ("eigen_solver_residual_tolerance",)),
            ("solver_max_outer_iterations", "eigen_solver_max_outer_iterations", ("max_outer_iterations",)),
            ("solver_max_linear_iterations", "eigen_solver_max_linear_iterations", ("max_linear_iterations",)),
        ):
            raw_value = stage.get(key)
            if raw_value in (None, ""):
                for alias in aliases:
                    raw_value = stage.get(alias)
                    if raw_value not in (None, ""):
                        break
            if raw_value in (None, ""):
                continue
            value = _finite_number(raw_value) if field == "solver_rtol" else _positive_int(raw_value)
            if value is None:
                raise ValueError(f"SceneDocument eigenmodes stage {index} has invalid {key}.")
            kwargs[field] = value
        raw_vector = stage.get("eigen_k_vector")
        if isinstance(raw_vector, str):
            raw_vector = (
                [item.strip() for item in raw_vector.split(",")]
                if raw_vector.strip()
                else None
            )
        k_vector = _scene_float_sequence(raw_vector, count=3)
        if raw_vector not in (None, "") and k_vector is None:
            raise ValueError(
                f"SceneDocument eigenmodes stage {index} has invalid eigen_k_vector."
            )
        if k_vector is not None:
            kwargs["k_vector"] = k_vector
        if stage.get("eigen_bias_field_sweep") not in (None, "", {}, []):
            raise ValueError(
                "SceneDocument eigenmodes bias_field_sweep requires the typed canonical renderer"
            )
        raw_k_path = stage.get("eigen_k_path")
        if raw_k_path not in (None, "") and k_vector is not None:
            raise ValueError(
                f"SceneDocument eigenmodes stage {index} cannot set both eigen_k_path and eigen_k_vector."
            )
        rendered_k_path = (
            _render_stage_k_path_expr(str(raw_k_path))
            if raw_k_path not in (None, "")
            else None
        )
        if raw_k_path not in (None, "") and rendered_k_path is None:
            raise ValueError("SceneDocument eigenmodes k_path is invalid")
        is_bdmm = kwargs["operator"] == "bdmm"
        if is_bdmm:
            kwargs.update(operator="full_2x2", method="bdmm")
        call_parts = [f"{key}={_python_literal(value)}" for key, value in kwargs.items()]
        if is_bdmm:
            call_parts.append(f"basis={render_bloch_basis(stage)}")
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
                f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})",
            ]
        return [*solver_lines, f"study.stages.add_stage({spec})"]

    if kind == "frequency_response":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "integrator", "fixed_timestep", "demag_interval_s", "gamma", "g",
                "calculation_mode", "frequency_calculation_mode",
                "frequency_values_hz", "frequencies_hz",
                "frequency_excitation_field_au_per_m", "excitation_field_au_per_m",
                "frequency_excitation_phase_rad", "excitation_phase_rad",
                "frequency_excitation_spatial_profile", "excitation_spatial_profile",
                "frequency_solver_rtol", "solver_rtol",
                "frequency_include_demag", "include_demag",
                "frequency_observable", "observable",
                "frequency_equilibrium_source", "equilibrium_source",
                "frequency_equilibrium_artifact", "equilibrium_artifact",
                "frequency_normalization", "normalization",
                "frequency_damping_policy", "damping_policy",
                "frequency_magnetostatic_bc", "magnetostatic_bc",
                "frequency_solver_method", "solver_method",
                "frequency_solver_preconditioner", "solver_preconditioner",
                "frequency_solver_preconditioner_workspace_bytes", "solver_preconditioner_workspace_bytes",
                "frequency_solver_max_iterations", "solver_max_iterations",
                "frequency_solver_restart_iterations", "solver_restart_iterations",
                "frequency_k_vector", "k_vector",
                "frequency_k_sampling", "k_sampling",
                "frequency_k_path", "k_path",
                "frequency_spin_wave_bc_config", "spin_wave_bc_config",
                "frequency_spin_wave_bc", "spin_wave_bc", "bc",
                "frequency_include_mechanics", "include_mechanics",
                "frequency_equilibrium_mechanics", "equilibrium_mechanics",
                "frequency_mechanical_damping_policy", "mechanical_damping_policy",
            },
        )
        raw_calc_mode = stage.get("frequency_calculation_mode") or stage.get("calculation_mode")
        if raw_calc_mode == "response_map":
            raise ValueError(
                "SceneDocument frequency_response calculation_mode='response_map' (2D/3D k-grid) is not supported yet"
            )
        frequencies = _scene_float_sequence(
            stage.get("frequency_values_hz") or stage.get("frequencies_hz")
        )
        if not frequencies:
            raise ValueError(
                f"SceneDocument stages[{index}] frequency_response requires frequencies"
            )
        kwargs = {"frequencies_hz": frequencies}
        excitation = _scene_float_sequence(
            stage.get("frequency_excitation_field_au_per_m")
            if stage.get("frequency_excitation_field_au_per_m") is not None
            else stage.get("excitation_field_au_per_m"),
            count=3,
        )
        if excitation is not None:
            kwargs["excitation_field_au_per_m"] = excitation
        raw_spatial_profile = (
            stage.get("frequency_excitation_spatial_profile")
            if stage.get("frequency_excitation_spatial_profile") is not None
            else stage.get("excitation_spatial_profile")
        )
        if isinstance(raw_spatial_profile, Mapping):
            sp_expr = _render_spatial_rf_profile_expr(raw_spatial_profile)
            if sp_expr is not None:
                kwargs["excitation_spatial_profile"] = _RawExpression(sp_expr)
        for target, source, alias in (
            ("excitation_phase_rad", "frequency_excitation_phase_rad", "excitation_phase_rad"),
            ("solver_rtol", "frequency_solver_rtol", "solver_rtol"),
        ):
            raw_num = stage.get(source) if stage.get(source) not in (None, "") else stage.get(alias)
            value = _finite_number(raw_num)
            if value is not None:
                kwargs[target] = value
        for target, source, alias in (
            ("include_demag", "frequency_include_demag", "include_demag"),
            ("observable", "frequency_observable", "observable"),
            ("equilibrium_source", "frequency_equilibrium_source", "equilibrium_source"),
            ("equilibrium_artifact", "frequency_equilibrium_artifact", "equilibrium_artifact"),
            ("normalization", "frequency_normalization", "normalization"),
            ("damping_policy", "frequency_damping_policy", "damping_policy"),
            ("magnetostatic_bc", "frequency_magnetostatic_bc", "magnetostatic_bc"),
            ("solver_method", "frequency_solver_method", "solver_method"),
            ("solver_preconditioner", "frequency_solver_preconditioner", "solver_preconditioner"),
        ):
            value = stage.get(source) if stage.get(source) not in (None, "") else stage.get(alias)
            if value not in (None, ""):
                kwargs[target] = value
        if stage.get("frequency_include_mechanics") is True or stage.get("include_mechanics") is True:
            kwargs["include_mechanics"] = True
        freq_mech_damp = _text_value(
            stage.get("frequency_mechanical_damping_policy")
            or stage.get("mechanical_damping_policy")
        )
        if freq_mech_damp:
            kwargs["mechanical_damping_policy"] = freq_mech_damp
        freq_eq_mech = (
            stage.get("frequency_equilibrium_mechanics")
            if isinstance(stage.get("frequency_equilibrium_mechanics"), Mapping)
            else stage.get("equilibrium_mechanics")
        )
        if isinstance(freq_eq_mech, Mapping):
            kwargs["equilibrium_mechanics"] = _RawExpression(
                _render_equilibrium_mechanics_expr(freq_eq_mech)
            )
        workspace = frequency_workspace_bytes(stage)
        if workspace is not None:
            kwargs["solver_preconditioner_workspace_bytes"] = workspace
        max_iterations = _positive_int(
            stage.get("frequency_solver_max_iterations")
            if stage.get("frequency_solver_max_iterations") not in (None, "")
            else stage.get("solver_max_iterations")
        )
        if max_iterations is not None:
            kwargs["solver_max_iterations"] = max_iterations
        restart_iterations = _positive_int(
            stage.get("frequency_solver_restart_iterations")
            if stage.get("frequency_solver_restart_iterations") not in (None, "")
            else stage.get("solver_restart_iterations")
        )
        if restart_iterations is not None:
            kwargs["solver_restart_iterations"] = restart_iterations
        k_vector = _scene_float_sequence(
            stage.get("frequency_k_vector")
            if stage.get("frequency_k_vector") not in (None, "")
            else stage.get("k_vector"),
            count=3,
        )
        if k_vector is not None:
            kwargs["k_vector"] = k_vector
        raw_ksampling = (
            stage.get("frequency_k_sampling")
            if stage.get("frequency_k_sampling") is not None
            else stage.get("k_sampling")
        )
        if isinstance(raw_ksampling, Mapping):
            ks_kind = raw_ksampling.get("kind")
            if ks_kind == "single":
                ks_single = _scene_float_sequence(raw_ksampling.get("k_vector"), count=3)
                if ks_single is not None and "k_vector" not in kwargs:
                    kwargs["k_vector"] = ks_single
            else:
                raise ValueError(
                    f"SceneDocument frequency_response k_sampling kind={ks_kind!r} is not supported"
                )
        raw_k_path = (
            stage.get("frequency_k_path")
            if stage.get("frequency_k_path") not in (None, "")
            else stage.get("k_path")
        )
        rendered_k_path = (
            _render_stage_k_path_expr(str(raw_k_path))
            if raw_k_path not in (None, "")
            else None
        )
        if raw_k_path not in (None, "") and rendered_k_path is None:
            raise ValueError("SceneDocument frequency_response k_path is invalid")
        call_parts = [f"{key}={_python_literal(value)}" for key, value in kwargs.items()]
        if rendered_k_path is not None:
            call_parts.append(f"k_sampling={rendered_k_path}")
        raw_bc_cfg = (
            stage.get("frequency_spin_wave_bc_config")
            if isinstance(stage.get("frequency_spin_wave_bc_config"), Mapping)
            else stage.get("spin_wave_bc_config")
        )
        raw_sw_bc = (
            stage.get("frequency_spin_wave_bc")
            if stage.get("frequency_spin_wave_bc") not in (None, "")
            else stage.get("spin_wave_bc")
        )
        bc = (
            dict(raw_bc_cfg)
            if isinstance(raw_bc_cfg, Mapping)
            else (raw_sw_bc if raw_sw_bc not in (None, "") else stage.get("bc"))
        )
        if isinstance(bc, dict) and isinstance(raw_sw_bc, str) and raw_sw_bc:
            bc.setdefault("kind", raw_sw_bc)
        if isinstance(bc, (str, Mapping)) and bc:
            call_parts.append(f"bc={_render_spin_wave_bc_expr(bc)}")
        spec = f"fm.frequency_response_stage({', '.join(call_parts)})"
        solver_call = _render_scene_solver_call(stage)
        solver_lines = [solver_call] if solver_call is not None else []
        if stage_id is not None:
            return [
                *solver_lines,
                f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})",
            ]
        return [*solver_lines, f"study.stages.add_stage({spec})"]

    if kind == "hysteresis":
        _reject_unrendered_scene_stage_fields(
            _without_default_hysteresis_sampling(stage),
            kind=kind,
            rendered_fields={
                "field_unit_provenance", "integrator", "fixed_timestep",
                "adaptive_timestep", "demag_interval_s", "gamma", "g",
                "field_min_mT", "field_max_mT",
                "field_step_mT", "field_values_mT", "direction", "measurement_axis",
                "initial_protocol", "initial_state_ref", "branch_mode", "orientation",
                "angular_family", "saturation", "settle_pipeline", "storage",
                "field_schedule", "schedule_refinements", "adaptive_refinement",
                "auto_field_schedule",
                "minor_loops", "record_electrical", "per_layer_magnetization",
                "dc_bias_current", "circuit_id", "bias_field_mT",
                "supervisor", "sampling",
                "torque_tolerance", "hysteresis_torque_tolerance",
            },
        )
        stage_for_render = _normalize_hysteresis_stage_torque_tolerance(stage)
        kwargs = {}
        for key in ("field_min_mT", "field_max_mT", "field_step_mT"):
            value = _finite_number(stage_for_render.get(key))
            if value is not None:
                kwargs[key] = value
        field_values = _scene_float_sequence(stage_for_render.get("field_values_mT"))
        if field_values:
            kwargs["field_values_mT"] = field_values
        direction = _scene_float_sequence(stage_for_render.get("direction"), count=3)
        if direction is not None:
            kwargs["direction"] = direction
        for key, default in (
            ("measurement_axis", "field_axis"),
            ("initial_protocol", "positive_saturation"),
            ("initial_state_ref", None),
            ("branch_mode", "major_loop"),
        ):
            value = stage_for_render.get(key, default)
            if value not in (None, ""):
                kwargs[key] = value
        if stage_for_render.get("record_electrical") is True:
            kwargs["record_electrical"] = True
        if stage_for_render.get("per_layer_magnetization") is True:
            kwargs["per_layer_magnetization"] = True
        dc_bias = _finite_number(stage_for_render.get("dc_bias_current"))
        if dc_bias is not None and dc_bias != 0.0:
            kwargs["dc_bias_current"] = dc_bias
        if stage_for_render.get("circuit_id") not in (None, ""):
            kwargs["circuit_id"] = str(stage_for_render["circuit_id"])
        bias_field = _scene_float_sequence(stage_for_render.get("bias_field_mT"), count=3)
        if bias_field is not None:
            kwargs["bias_field_mT"] = bias_field
        unsupported = (
            "orientation", "angular_family", "saturation", "settle_pipeline",
            "storage", "field_schedule", "schedule_refinements",
            "adaptive_refinement", "auto_field_schedule", "minor_loops",
            "supervisor",
        )
        hysteresis_args = _python_keyword_args(kwargs)
        if any(stage_for_render.get(key) not in (None, "", [], {}) for key in unsupported):
            hysteresis_args = ", ".join(_render_hysteresis_payload_args(stage_for_render))
        if stage_id is not None:
            hysteresis_args = f"stage_id={_python_literal(stage_id)}, {hysteresis_args}"
        solver_call = _render_scene_solver_call(stage_for_render)
        return [
            *([solver_call] if solver_call is not None else []),
            *_render_scene_sampling_outputs(stage.get("sampling"), magnet_vars),
            f"study.stages.add_hysteresis_sweep({hysteresis_args})",
        ]

    if kind == "iv_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "mode", "schedule", "circuit_id",
                "settle_policy", "stop_on_breakdown_ratio",
                "record_per_layer_magnetization", "sampling",
            },
        )
        solver_call = _render_scene_solver_call(stage)
        iv_args = ", ".join(_render_iv_sweep_payload_args(stage, stage_id=stage_id))
        return [
            *([solver_call] if solver_call is not None else []),
            *_render_scene_sampling_outputs(stage.get("sampling"), magnet_vars),
            f"study.stages.add_iv_sweep({iv_args})",
        ]

    if kind == "bias_current_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "currents_a", "transient_discard_s",
                "window_duration_s", "circuit_id", "record_psd",
                "record_vortex_core", "sampling",
            },
        )
        solver_call = _render_scene_solver_call(stage)
        bc_args = ", ".join(_render_bias_current_sweep_payload_args(stage, stage_id=stage_id))
        return [
            *([solver_call] if solver_call is not None else []),
            *_render_scene_sampling_outputs(stage.get("sampling"), magnet_vars),
            f"study.stages.add_bias_current_sweep({bc_args})",
        ]

    if kind == "rf_frequency_sweep":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={
                "schema_version", "frequencies_hz", "rf_power_dbm",
                "circuit_id", "field_vector_T", "field_schedule_t",
                "dc_bias_current", "transient_cycles", "average_cycles",
                "lockin_demodulation", "record_spatial_fft_snapshots", "sampling",
            },
        )
        solver_call = _render_scene_solver_call(stage)
        rf_args = ", ".join(_render_rf_frequency_sweep_payload_args(stage, stage_id=stage_id))
        return [
            *([solver_call] if solver_call is not None else []),
            *_render_scene_sampling_outputs(stage.get("sampling"), magnet_vars),
            f"study.stages.add_rf_frequency_sweep({rf_args})",
        ]

    if kind == "save_state":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"artifact_name", "format", "dataset"}
        )
        kwargs = {}
        artifact_name = stage.get("artifact_name")
        if isinstance(artifact_name, str) and artifact_name.strip():
            kwargs["artifact_name"] = artifact_name
        for key in ("format", "dataset"):
            value = stage.get(key)
            if isinstance(value, str) and value.strip():
                kwargs[key] = value
        spec = f"fm.save_state_stage({_python_keyword_args(kwargs)})"
        if stage_id is not None:
            return [f"study.stages.add_stage({spec}, stage_id={_python_literal(stage_id)})"]
        return [f"study.stages.add_stage({spec})"]

    if kind == "load_state":
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"artifact_name", "state_path", "format", "dataset", "sample_index"},
        )
        kwargs = dict(stage_id_arg)
        for key in ("artifact_name", "state_path", "format", "dataset"):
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
            rendered_fields={"module_id", "terminal_outward_current_density_Apm2"},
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
            stage, kind=kind, rendered_fields={"module_id", "enabled"}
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
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive"})
        drive = stage.get("drive")
        if not isinstance(drive, Mapping):
            raise ValueError(f"SceneDocument stages[{index}] add_field_drive requires drive")
        expression = _render_regional_field_drive_payload_expr(dict(drive))
        stage_id_arg_text = f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        return [f"study.stages.add_field_drive({expression}{stage_id_arg_text})"]

    if kind in {"add_mask_field_drive", "update_mask_field_drive"}:
        if mask_renderer is None:
            raise ValueError(
                f"SceneDocument stages[{index}] {kind} needs the mask antenna renderer"
            )
        if kind == "add_mask_field_drive":
            _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive"})
            if not isinstance(stage.get("drive"), Mapping):
                raise ValueError(
                    f"SceneDocument stages[{index}] add_mask_field_drive requires drive"
                )
            return _render_add_mask_field_drive_lines(
                mask_renderer, dict(stage["drive"]), stage_id  # type: ignore[arg-type]
            )
        _reject_unrendered_scene_stage_fields(
            stage,
            kind=kind,
            rendered_fields={"drive_id", "term", "mask_parameters", "time_parameters"},
        )
        return [_render_update_mask_field_drive_line(mask_renderer, stage, stage_id)]

    if kind == "remove_field_drive":
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"drive_id"})
        drive_id = _text_value(stage.get("drive_id"))
        if not drive_id:
            raise ValueError(f"SceneDocument stages[{index}] remove_field_drive requires drive_id")
        if mask_renderer is not None:
            mask_renderer.remove(drive_id)
        stage_id_arg_text = f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        return [f"study.stages.remove_field_drive({_python_literal(drive_id)}{stage_id_arg_text})"]

    if kind == "table_autosave":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"enabled", "table_autosave"}
        )
        enabled = stage.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ValueError("SceneDocument table_autosave enabled must be boolean")
        if enabled:
            table = stage.get("table_autosave")
            if not isinstance(table, Mapping):
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires settings")
            _reject_unrendered_scene_nested_fields(
                table,
                context="table_autosave",
                rendered_fields={
                    "kind", "table_id", "every_steps", "sample_period_s",
                    "sample_period_policy", "resolved_sample_period_s", "quantities",
                },
            )
            if table.get("table_id", "default") != "default":
                raise ValueError(
                    "SceneDocument table_autosave custom table_id is not represented by the public scene DSL"
                )
            every_steps = _positive_int(table.get("every_steps"))
            period = _requested_sampling_period_from_ir(dict(table), "sample_period_s")
            call_parts = []
            if every_steps is not None:
                call_parts.append(f"every_steps={every_steps}")
            elif period is not None:
                call_parts.append(_py_sampling_period(period))
            else:
                raise ValueError(f"SceneDocument stages[{index}] table_autosave requires cadence")
            quantities = table.get("quantities")
            if isinstance(quantities, list):
                call_parts.append(f"quantities={_python_literal(quantities)}")
            if stage_id is not None:
                call_parts.append(f"stage_id={_python_literal(stage_id)}")
            return [f"study.stages.tableautosave({', '.join(call_parts)})"]
        stage_id_arg_text = f", stage_id={_python_literal(stage_id)}" if stage_id is not None else ""
        return [f"study.stages.tableautosave(enabled=False{stage_id_arg_text})"]

    if kind == "autosave":
        _reject_unrendered_scene_stage_fields(
            stage, kind=kind, rendered_fields={"enabled", "quantity", "output"}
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
                    "kind", "name", "every_seconds", "every_steps",
                    "sample_period_s", "sample_period_policy", "resolved_sample_period_s",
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
            stage, kind=kind, rendered_fields={"enabled", "request"}
        )
        enabled = stage.get("enabled", True)
        if not isinstance(enabled, bool):
            raise ValueError("SceneDocument fft_response enabled must be boolean")
        parts = []
        if enabled:
            request = stage.get("request")
            if request is not None and not isinstance(request, Mapping):
                raise ValueError("SceneDocument fft_response request must be an object")
            request_map = request if isinstance(request, Mapping) else {}
            analysis = request_map.get("analysis", "gamma")
            if analysis == "finite_k":
                allowed = {
                    "schema_version", "analysis", "response_component",
                    "probe_count", "analysis_x_min_m", "analysis_x_max_m",
                    "thermal_sample_period_s", "thermal_warmup_s",
                }
                _reject_unrendered_scene_nested_fields(
                    request_map, context="fft_response_request", rendered_fields=allowed
                )
                if request_map.get("schema_version", "spin_wave_response.request.v1") != "spin_wave_response.request.v1":
                    raise ValueError("unsupported finite-k request schema_version")
                model = FiniteKResponseAnalysis(
                    **{key: value for key, value in request_map.items() if key not in {"schema_version", "analysis"}}  # type: ignore[arg-type]
                )
                args = [
                    f"{key}={_python_literal(value)}"
                    for key, value in model.to_runtime_metadata().items()
                    if key not in {"schema_version", "analysis"}
                ]
                parts.append(f"fm.FiniteKResponseAnalysis({', '.join(args)})")
            elif analysis == "gamma":
                _reject_unrendered_scene_nested_fields(
                    request_map,
                    context="fft_response_request",
                    rendered_fields={
                        "schema_version", "analysis", "response_component",
                        "weighting", "detrend", "window", "susceptibility_floor_fraction",
                    },
                )
                if request_map.get("weighting", "Ms_times_lumped_volume") != "Ms_times_lumped_volume":
                    raise ValueError(
                        "SceneDocument fft_response weighting is not represented by the public scene DSL"
                    )
                parts.append(_python_literal(str(request_map.get("response_component") or "my")))
                for key, default in (("detrend", "linear"), ("window", "hann")):
                    value = request_map.get(key, default)
                    if value != default:
                        parts.append(f"{key}={_python_literal(value)}")
                floor = _finite_number(request_map.get("susceptibility_floor_fraction"))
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
        _reject_unrendered_scene_stage_fields(stage, kind=kind, rendered_fields={"device"})
        if stage_id is not None:
            raise ValueError(
                "SceneDocument change_device stage IDs cannot be replayed by the public DSL"
            )
        device = _text_value(stage.get("device")) or "auto"
        return [f"study.stages.change_device({_python_literal(device)})"]

    raise ValueError(
        f"SceneDocument stage kind {kind!r} cannot be captured by the canonical scene renderer"
    )


register_domain_emitter("stages", emit_stages)

__all__ = sorted([
    "emit_stages",
    "_reject_unrendered_scene_stage_fields",
    "_render_scene_stage_bootstrap",
    "_without_default_hysteresis_sampling",
    "_study_magnetization_assignments",
    "_render_study_magnetization_assignment",
    "_scene_antenna_stage_sequence",
    "_enabled_scene_stages",
    "_rendered_external_field",
    "_pipeline_external_fields",
    "_external_field_stage_overrides",
    "_parse_stage_external_field",
    "_render_external_field_call",
    "_render_external_field_change",
    "_render_relax_adaptive_policy_args",
    "_render_stages",
    "_render_hysteresis_stage_args",
    "_render_hysteresis_payload_args",
    "_render_hysteresis_orientation",
    "_render_hysteresis_adaptive_refinement",
    "_render_hysteresis_supervisor",
    "_render_hysteresis_angular_family",
    "_render_hysteresis_angular_variant",
    "_render_hysteresis_measurement_axis",
    "_render_hysteresis_saturation",
    "_render_hysteresis_storage",
    "_render_hysteresis_settle_pipeline",
    "_render_hysteresis_settle_branch",
    "_render_hysteresis_settle_step",
    "_render_hysteresis_field_schedule",
    "_render_hysteresis_field_segment",
    "_render_hysteresis_field_windows",
    "_render_hysteresis_field_window",
    "_render_hysteresis_minor_loops",
    "_render_hysteresis_minor_loop",
    "_stage_override_for",
    "_override_int",
    "_render_stage_k_path_expr",
    "_render_k_sampling_expr",
    "_py_bias_field_sweep_samples_literal",
    "_render_spin_wave_bc_expr",
    "_validate_stage_compatibility",
    "_stage_signature",
    "_stage_current_module_signatures",
    "_geometry_signature",
    "_material_signature",
    "_validate_energy_terms",
    "_builder_source_kind"
])
