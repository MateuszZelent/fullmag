"""StatementIR emitter and canonical renderer for output storage, sampling outputs, table autosave, planar monitors, and frozen spins."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import math
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import (
    AuthoringDoc,
    normalize_region_vars_mapping,
)
from fullmag.runtime.script_builder.domains.couplings_boundaries import (
    _render_surface_boundary,
)
from fullmag.runtime.script_builder.domains.geometry_materials import (
    _safe_identifier,
    _unique_identifier,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _positive_int,
    _python_literal,
    _surface_call,
)
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    format_literal,
    format_number,
    format_string,
)

if TYPE_CHECKING:
    from fullmag._validation import SamplingPeriod
    from fullmag.model.problem import Problem
    from fullmag.runtime.loader import LoadedStage

try:
    from fullmag.runtime.script_builder.extractors import (
        _normalize_mapping,
        _snapshot_quantity_string,
        _study_outputs,
        _study_table_autosave,
        _text_value,
    )
    from fullmag._validation import (
        AUTO_SINC_NYQUIST_GUARD_FACTOR,
        SamplingPeriod,
        normalize_sampling_period,
    )
    from fullmag.model.output_storage import OutputStorage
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
    from fullmag.model.texture_monitor import (
        TextureMonitor,
        TextureMonitorConfig,
        TextureSupportSpec,
    )
    from fullmag.model.study import (
        DEFAULT_TABLE_AUTOSAVE_QUANTITIES,
        Eigenmodes,
        FieldAutosave,
        FrequencyResponse,
        Hysteresis,
        Relaxation,
        StageAutosave,
        TableAutosave,
        TimeEvolution,
    )
except ModuleNotFoundError:
    AUTO_SINC_NYQUIST_GUARD_FACTOR = 4.0
    DEFAULT_TABLE_AUTOSAVE_QUANTITIES = ("t", "m_avg", "E_total")
    OutputStorage = None  # type: ignore[assignment]
    TextureMonitor = None  # type: ignore[assignment]
    TextureMonitorConfig = None  # type: ignore[assignment]
    TextureSupportSpec = None  # type: ignore[assignment]

    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _text_value(value: object) -> str:
        return value.strip() if isinstance(value, str) else ""

    def normalize_sampling_period(value: object, name: str = "every") -> object:
        if value == "auto":
            return "auto"
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ValueError(f"{name} must be a positive finite number or 'auto'")
        num = float(value)
        if not math.isfinite(num) or num <= 0.0:
            raise ValueError(f"{name} must be a positive finite number or 'auto'")
        return num


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
    )


def _has_scene_stage_content(value: object) -> bool:
    if value is None:
        return False
    if isinstance(value, bool):
        return value
    if isinstance(value, str):
        return bool(value.strip())
    if isinstance(value, Mapping):
        return any(_has_scene_stage_content(item) for item in value.values())
    if isinstance(value, (list, tuple)):
        return any(_has_scene_stage_content(item) for item in value)
    return True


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


def _render_texture_monitor_call(payload: Mapping[str, object]) -> str:
    support = _normalize_mapping(payload.get("support"))
    config = _normalize_mapping(payload.get("config"))
    if "texture_family" not in config and payload.get("texture_family") is not None:
        config["texture_family"] = payload["texture_family"]
    if "object_id" not in support and payload.get("object_id") is not None:
        support["object_id"] = payload["object_id"]

    kwargs: list[str] = []
    mon_id = payload.get("monitor_id", payload.get("id"))
    if isinstance(mon_id, str) and mon_id.strip():
        kwargs.append(f"monitor_id={_py_repr(mon_id)}")
    kwargs.append(f"name={_py_repr(str(payload.get('name', '')))}")
    if payload.get("stage_id") is not None:
        kwargs.append(f"stage_id={_py_repr(str(payload['stage_id']))}")
    else:
        kwargs.append("stage_id=None")
    kwargs.append(f"support={_py_literal(support)}")
    every_val = payload.get("every_s")
    if isinstance(every_val, (int, float)) and not isinstance(every_val, bool):
        kwargs.append(f"every_s={_py_number(float(every_val))}")
    storage_policy = str(payload.get("storage_policy", payload.get("storage", "replayable")))
    kwargs.append(f"storage={_py_repr(storage_policy)}")
    if config:
        kwargs.append(f"config={_py_literal(config)}")
    device = str(payload.get("analysis_device", "cpu"))
    kwargs.append(f"analysis_device={_py_repr(device)}")
    return f"study.monitors.add_textures({', '.join(kwargs)})"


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

    tex_override = overrides.get("texture_monitors")
    if isinstance(tex_override, list):
        texture_payloads = [
            _normalize_mapping(item)
            for item in tex_override
            if isinstance(item, Mapping)
        ]
    else:
        raw_meta_tex = (
            problem.runtime_metadata.get("texture_monitors")
            if isinstance(problem.runtime_metadata, Mapping)
            else None
        )
        texture_payloads = (
            [_normalize_mapping(item) for item in raw_meta_tex if isinstance(item, Mapping)]
            if isinstance(raw_meta_tex, list)
            else []
        )

    if not payloads and not texture_payloads:
        return []
    if surface != "study":
        raise ValueError("canonical planar monitor rewrite requires the study API surface")

    lines: list[str] = []
    if payloads:
        lines.append("# Planar monitors")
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
    if texture_payloads:
        if lines:
            lines.append("")
        lines.append("# Texture monitors")
        for tex_payload in texture_payloads:
            lines.append(_render_texture_monitor_call(tex_payload))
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
            f"u=({_py_literal(payload.get('u_min_m'))}, {_py_literal(payload.get('u_max_m'))}), "
            f"v=({_py_literal(payload.get('v_min_m'))}, {_py_literal(payload.get('v_max_m'))})"
            ")"
        )
    if kind in {"target_bounds", "magnetic_domain", "universe"}:
        return (
            f"fm.PlanarExtent.{kind}("
            f"padding={_py_literal(payload.get('padding_m', 0.0))}"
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
        pos_lit = format_literal(
            origin[position_index],
            style=DEFAULT_STYLE,
            float_mode="roundtrip",
            allow_none=True,
            context="planar frame",
        )
        return f"fm.PlanarFrame.{preset}(position={pos_lit}, extent={extent})"
    origin_lit = format_literal(
        payload.get("origin_m"),
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="planar frame",
    )
    normal_lit = format_literal(
        payload.get("normal"),
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="planar frame",
    )
    u_axis_lit = format_literal(
        payload.get("u_axis"),
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="planar frame",
    )
    return (
        "fm.PlanarFrame("
        f"origin={origin_lit}, "
        f"normal={normal_lit}, "
        f"u_axis={u_axis_lit}, "
        f"extent={extent}"
        ")"
    )


def _render_planar_operator(value: object) -> str:
    payload = _normalize_mapping(value)
    kind = payload.get("kind")
    if kind == "plane_sample":
        return "fm.PlaneSample()"
    if kind == "slab_average":
        return f"fm.SlabAverage(thickness={_py_literal(payload.get('thickness_m'))})"
    if kind == "depth_projection":
        return (
            "fm.DepthProjection("
            f"reduction={_py_literal(payload.get('reduction'))}, "
            f"empty_policy={_py_literal(payload.get('empty_policy'))}"
            ")"
        )
    if kind == "surface_projection":
        return (
            "fm.SurfaceProjection("
            f"boundary={_render_surface_boundary(payload.get('boundary'))}, "
            f"visibility_policy={_py_literal(payload.get('visibility_policy'))}"
            ")"
        )
    raise ValueError(f"unsupported planar operator kind {kind!r}")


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
        elif kind == "texture_monitor":
            fields = {
                "kind",
                "monitor_id",
                "name",
                "stage_id",
                "object_id",
                "support",
                "every_s",
                "storage_policy",
                "texture_family",
                "analysis_device",
                "config",
            }
        _reject_unrendered_scene_nested_fields(raw, context="run_sampling_output", rendered_fields=fields)
        if kind == "texture_monitor":
            if TextureMonitor is None:
                raise ValueError("TextureMonitor model unavailable")
            outputs.append(TextureMonitor.from_ir(raw))
            continue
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


def _emit_scene_sampling_outputs(
    value: object,
    magnet_vars: Mapping[str, str],
    *,
    stage_id: str | None,
    stage_kind: str,
    meta: StatementMeta,
) -> list[StatementNode]:
    """Emit typed builder calls for stage-local sampling before the stage is captured."""
    if value is None:
        return []
    if not isinstance(value, Mapping):
        raise ValueError(f"SceneDocument {stage_kind} sampling must be an object")

    # Keep one validator for the string and StatementIR renderers so unknown fields
    # or unsupported policies cannot be accepted by only one path.
    _render_scene_sampling_outputs(value, dict(magnet_vars))
    statements: list[StatementNode] = [
        CallStmt(callee="study.clear_outputs", meta=meta),
    ]
    raw_outputs = value.get("outputs", [])
    for raw in raw_outputs:
        if not isinstance(raw, Mapping):
            raise ValueError(f"SceneDocument {stage_kind} sampling outputs must contain objects")
        output_kind = raw.get("kind")
        if output_kind == "texture_monitor":
            monitor_id = raw.get("monitor_id", raw.get("id"))
            kwargs: list[tuple[str, object]] = []
            if isinstance(monitor_id, str) and monitor_id.strip():
                kwargs.append(("monitor_id", monitor_id))
            kwargs.append(("name", str(raw.get("name", ""))))
            kwargs.append(("stage_id", raw.get("stage_id")))
            kwargs.append(("support", _normalize_mapping(raw.get("support"))))
            if isinstance(raw.get("every_s"), (int, float)) and not isinstance(raw.get("every_s"), bool):
                kwargs.append(("every_s", raw["every_s"]))
            kwargs.append(("storage", str(raw.get("storage_policy", raw.get("storage", "replayable")))))
            config = _normalize_mapping(raw.get("config"))
            if config:
                kwargs.append(("config", config))
            kwargs.append(("analysis_device", str(raw.get("analysis_device", "cpu"))))
            statements.append(
                CallStmt(callee="study.monitors.add_textures", kwargs=tuple(kwargs), meta=meta)
            )
            continue
        every = _requested_sampling_period_from_ir(raw, "every_seconds")
        if every is None:
            raise ValueError(f"SceneDocument {stage_kind} sampling output requires cadence")
        if output_kind in {"field", "field_auto", "field_resolved_auto", "scalar", "scalar_auto", "scalar_resolved_auto"}:
            name = _text_value(raw.get("name"))
            if not name:
                raise ValueError(f"SceneDocument {stage_kind} sampling output requires name")
            statements.append(
                CallStmt(
                    callee="study.save",
                    args=(name,),
                    kwargs=(("every", every),),
                    meta=meta,
                )
            )
        elif output_kind == "snapshot":
            field_name = str(raw.get("field") or "m")
            component = raw.get("component")
            quantity = f"{field_name}_{component}" if component else field_name
            layer = raw.get("layer")
            if layer is not None and str(layer) not in magnet_vars:
                raise ValueError(f"SceneDocument {stage_kind} snapshot references an unknown layer")
            args: tuple[object, ...] = (
                (RawExpr(str(magnet_vars[str(layer)])), quantity)
                if layer is not None
                else (quantity,)
            )
            statements.append(
                CallStmt(
                    callee="study.snapshot",
                    args=args,
                    kwargs=(("every", every),),
                    meta=meta,
                )
            )
        else:
            raise ValueError(
                f"SceneDocument {stage_kind} sampling output kind {output_kind!r} is unsupported"
            )

    raw_table = value.get("table_autosave")
    if raw_table is None:
        statements.append(
            CallStmt(callee="study.tableautosave", kwargs=(("enabled", False),), meta=meta)
        )
    else:
        if not isinstance(raw_table, Mapping):
            raise ValueError(f"SceneDocument {stage_kind} table_autosave must be an object")
        statements.extend(_emit_table_autosave_from_mapping(raw_table, surface="study"))
    return statements


def _render_outputs(problem: Problem, magnet_vars: dict[str, str], *, surface: str) -> list[str]:
    if problem.study is None:
        return []
    has_top_texture_monitors = bool(
        isinstance(problem.runtime_metadata, Mapping)
        and problem.runtime_metadata.get("texture_monitors")
    )
    filtered_outputs = [
        output
        for output in _study_outputs(problem.study)
        if not (has_top_texture_monitors and TextureMonitor is not None and isinstance(output, TextureMonitor))
    ]
    return _render_output_specs(filtered_outputs, magnet_vars, surface=surface)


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
            if output.fourier_projection is not None:
                fp = output.fourier_projection
                fp_kwargs: list[str] = []
                if fp.k_grid_kind == "line":
                    fp_kwargs.append(f"direction={_py_literal(fp.direction)}")
                    fp_kwargs.append(f"k_min={_py_number(fp.k_min_rad_per_m)}")
                    fp_kwargs.append(f"k_max={_py_number(fp.k_max_rad_per_m)}")
                    fp_kwargs.append(f"count={fp.count}")
                    ctor = "fm.FourierProjection.line"
                elif fp.k_grid_kind == "plane":
                    fp_kwargs.append(f"e1={_py_literal(fp.e1)}")
                    fp_kwargs.append(f"e2={_py_literal(fp.e2)}")
                    fp_kwargs.append(f"k1_min={_py_number(fp.k1_min_rad_per_m)}")
                    fp_kwargs.append(f"k1_max={_py_number(fp.k1_max_rad_per_m)}")
                    fp_kwargs.append(f"n1={fp.n1}")
                    fp_kwargs.append(f"k2_min={_py_number(fp.k2_min_rad_per_m)}")
                    fp_kwargs.append(f"k2_max={_py_number(fp.k2_max_rad_per_m)}")
                    fp_kwargs.append(f"n2={fp.n2}")
                    if fp.origin_rad_per_m != (0.0, 0.0, 0.0):
                        fp_kwargs.append(f"origin={_py_literal(fp.origin_rad_per_m)}")
                    ctor = "fm.FourierProjection.plane"
                else:
                    fp_kwargs.append(
                        f"k_vectors={_py_literal(list(fp.k_vectors_rad_per_m))}"
                    )
                    ctor = "fm.FourierProjection.explicit"
                if fp.components != ("x", "y", "z"):
                    fp_kwargs.append(f"components={_py_literal(fp.components)}")
                if fp.weighting != "fem_volume":
                    fp_kwargs.append(f"weighting={_py_repr(fp.weighting)}")
                if fp.include_complex_amplitudes:
                    fp_kwargs.append("include_complex_amplitudes=True")
                if fp.observable is not None:
                    fp_kwargs.append(f"observable={_py_repr(fp.observable)}")
                if fp.normalization is not None:
                    fp_kwargs.append(f"normalization={_py_repr(fp.normalization)}")
                if fp.window is not None:
                    fp_kwargs.append(f"window={_py_repr(fp.window)}")
                if fp.region_id is not None:
                    fp_kwargs.append(f"region_id={_py_repr(fp.region_id)}")
                if fp.phase_origin_m is not None:
                    fp_kwargs.append(f"phase_origin_m={_py_literal(fp.phase_origin_m)}")
                kwargs.append(f"fourier_projection={ctor}({', '.join(fp_kwargs)})")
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
            if output.profile != "scientific":
                kwargs.append(f"profile={_py_repr(output.profile)}")
            if output.legacy_export:
                kwargs.append("legacy_export=True")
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
        if TextureMonitor is not None and isinstance(output, TextureMonitor):
            lines.append(_render_texture_monitor_call(output.to_ir()))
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

    desired = [
        output
        for output in _study_outputs(study)
        if _output_family(output) in families
    ]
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


def _render_output_storage(value: object, *, surface: str) -> list[str]:
    if value is None:
        return []
    if surface != "study":
        raise ValueError("output_storage requires the canonical study API surface")
    if not isinstance(value, Mapping):
        raise ValueError("output_storage must be an object")
    if OutputStorage is not None:
        storage = OutputStorage.from_ir(value)
        wire = storage.to_ir()
    else:
        raw_fmt = str(value.get('data_format') or 'zarr')
        wire = {
            'output_dir': value.get('output_dir'),
            'temp_dir': value.get('temp_dir'),
            'data_format': 'hdf5' if raw_fmt == 'h5' else raw_fmt,
            'cleanup': str(value.get('cleanup') or 'on_success'),
            'existing_output': str(value.get('existing_output') or 'timestamp'),
        }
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


def _py_sampling_period(value: SamplingPeriod) -> str:
    return _py_repr("auto") if value == "auto" else _py_number(value)


def _emit_table_autosave_from_mapping(
    raw: Mapping[str, object],
    *,
    surface: SurfaceKind,
) -> list[StatementNode]:
    if raw.get("kind") not in {None, "table_autosave"}:
        return []
    every_steps = raw.get("every_steps")
    if isinstance(every_steps, bool) or not isinstance(every_steps, int) or every_steps <= 0:
        every_steps = None
    sample_period = _requested_sampling_period_from_ir(raw, "sample_period_s")
    if sample_period is None and every_steps is None:
        return []
    meta = StatementMeta(domain="outputs_monitors", field_path="outputs.table_autosave", surface=surface)
    root = "study" if surface == "study" else "fm"
    args: list[object] = []
    kwargs: list[tuple[str, object]] = []
    if every_steps is not None:
        kwargs.append(("every_steps", every_steps))
    else:
        args.append(sample_period)
    quantities = raw.get("quantities")
    if isinstance(quantities, list) and tuple(quantities) != tuple(DEFAULT_TABLE_AUTOSAVE_QUANTITIES):
        kwargs.append(("quantities", list(quantities)))
    table_id = str(raw.get("table_id") or "default")
    if table_id != "default":
        kwargs.append(("table_id", table_id))
    stmts: list[StatementNode] = [
        CommentBanner(text="Table autosave", blank_before=True, meta=meta),
        CallStmt(callee=f"{root}.tableautosave", args=tuple(args), kwargs=tuple(kwargs), meta=meta),
    ]
    expressions = raw.get("expressions")
    if isinstance(expressions, list):
        for expr in expressions:
            stmts.append(CallStmt(callee=f"{root}.tableadd", args=(str(expr),), meta=meta))
    return stmts


def _unwrap_frozen_spins_reference(raw: object) -> object:
    if isinstance(raw, Mapping):
        kind = raw.get("kind")
        if kind in {"capture_current_at_activation", "initial_state"}:
            return str(kind)
        if kind == "explicit_field_asset":
            return {"kind": "explicit_field_asset", "asset_id": str(raw.get("asset_id") or "")}
    return raw


def _unwrap_frozen_spins_membership(raw: object) -> str | None:
    if isinstance(raw, Mapping):
        kind = raw.get("kind")
        return str(kind) if isinstance(kind, str) and kind.strip() else None
    if isinstance(raw, str) and raw.strip():
        return raw.strip()
    return None


def _unwrap_frozen_spins_stage_ids(entry: Mapping[str, object]) -> list[str] | None:
    raw_ids = entry.get("stage_ids")
    if isinstance(raw_ids, Sequence) and not isinstance(raw_ids, (str, bytes)) and raw_ids:
        return [str(s) for s in raw_ids]
    activation = entry.get("activation")
    if isinstance(activation, Mapping) and activation.get("kind") == "stage_ids":
        act_ids = activation.get("stage_ids")
        if isinstance(act_ids, Sequence) and not isinstance(act_ids, (str, bytes)) and act_ids:
            return [str(s) for s in act_ids]
    return None


def _resolve_selector_refs(
    selector: Mapping[str, object],
    selections_by_id: Mapping[str, Mapping[str, object]] | None,
    *,
    _seen: frozenset[str] = frozenset(),
) -> dict[str, object]:
    """Inline ``{"kind": "ref", "selection_id": ...}`` expressions when named selections are supplied."""
    if not selections_by_id:
        return dict(selector)
    if selector.get("kind") == "ref":
        sel_id = str(selector.get("selection_id") or "")
        if sel_id and sel_id in selections_by_id and sel_id not in _seen:
            return _resolve_selector_refs(
                selections_by_id[sel_id], selections_by_id, _seen=_seen | {sel_id}
            )
        return dict(selector)
    resolved = dict(selector)
    if isinstance(resolved.get("expression"), Mapping):
        resolved["expression"] = _resolve_selector_refs(
            resolved["expression"], selections_by_id, _seen=_seen  # type: ignore[arg-type]
        )
    if isinstance(resolved.get("expressions"), list):
        resolved["expressions"] = [
            _resolve_selector_refs(item, selections_by_id, _seen=_seen)
            if isinstance(item, Mapping)
            else item
            for item in resolved["expressions"]
        ]
    return resolved


def _render_frozen_spins_expr(
    entry: Mapping[str, object],
    *,
    meta: StatementMeta,
    include_stage_ids: bool = True,
    selections_by_id: Mapping[str, Mapping[str, object]] | None = None,
) -> CallStmt:
    """Build a ``fm.FrozenSpins(...)`` CallStmt for stage ``constraints=[...]``."""
    raw_selector = entry.get("selector")
    if not isinstance(raw_selector, Mapping):
        raise ValueError("FrozenSpins requires a selector mapping")
    selector = _resolve_selector_refs(raw_selector, selections_by_id)
    sel_kind = selector.get("kind")
    if sel_kind == "in_object" and isinstance(selector.get("object_id"), str):
        sel_expr: object = CallStmt(
            callee="fm.select.in_object",
            args=(str(selector["object_id"]),),
            meta=meta,
        )
    elif (
        sel_kind == "in_region"
        and isinstance(selector.get("object_id"), str)
        and isinstance(selector.get("region_id"), str)
    ):
        sel_expr = CallStmt(
            callee="fm.select.in_region",
            args=(str(selector["object_id"]), str(selector["region_id"])),
            meta=meta,
        )
    elif sel_kind == "all_magnetic":
        sel_expr = CallStmt(
            callee="fm.select.all_magnetic",
            args=(),
            meta=meta,
        )
    else:
        sel_expr = CallStmt(
            callee="fm.Selection.from_ir",
            args=(dict(selector),),
            meta=meta,
        )
    kwargs: list[tuple[str, object]] = [
        ("id", str(entry.get("id") or "frozen_spins")),
        ("selector", sel_expr),
    ]
    if entry.get("name") and entry.get("name") != entry.get("id"):
        kwargs.append(("name", str(entry["name"])))
    if entry.get("enabled") is False:
        kwargs.append(("enabled", False))
    ref = _unwrap_frozen_spins_reference(entry.get("reference"))
    if ref not in (None, "capture_current_at_activation"):
        kwargs.append(("reference", ref))
    membership = _unwrap_frozen_spins_membership(entry.get("membership"))
    if membership is not None:
        kwargs.append(("membership", membership))
    if include_stage_ids:
        stage_ids = _unwrap_frozen_spins_stage_ids(entry)
        if stage_ids:
            kwargs.append(("stage_ids", stage_ids))
    if entry.get("empty_selection") not in (None, "error"):
        kwargs.append(("empty_selection", str(entry["empty_selection"])))
    if entry.get("inactive_selection") not in (None, "warn_and_intersect"):
        kwargs.append(("inactive_selection", str(entry["inactive_selection"])))
    return CallStmt(callee="fm.FrozenSpins", kwargs=tuple(kwargs), meta=meta)


def _render_region_freeze_spins_lines(
    constraints: Sequence[Mapping[str, object]],
    *,
    region_vars: Mapping[tuple[str, str], str],
    surface: SurfaceKind = "study",
    study_constraints: Sequence[Mapping[str, object]] = (),
    selections_by_id: Mapping[str, Mapping[str, object]] | None = None,
) -> list[str]:
    """Render region-scoped ``{region_var}.freeze_spins(...)`` and study-level ``study.add(fm.FrozenSpins(...))`` statements."""
    from fullmag.runtime.script_builder.render import render_statement

    lines: list[str] = []
    for entry in constraints:
        if str(entry.get("kind") or "frozen_spins").strip().lower() != "frozen_spins":
            continue
        selector = entry.get("selector")
        target_reg_var: str | None = None
        if isinstance(selector, Mapping) and selector.get("kind") == "in_region":
            target_reg_var = region_vars.get(
                (str(selector.get("object_id") or ""), str(selector.get("region_id") or ""))
            )
        elif entry.get("object_id") and entry.get("region_id"):
            target_reg_var = region_vars.get(
                (str(entry["object_id"]), str(entry["region_id"]))
            )
        if target_reg_var is None:
            continue
        f_kwargs: list[tuple[str, object]] = []
        if entry.get("id"):
            f_kwargs.append(("id", str(entry["id"])))
        if entry.get("name"):
            f_kwargs.append(("name", str(entry["name"])))
        if entry.get("enabled") is False:
            f_kwargs.append(("enabled", False))
        ref = _unwrap_frozen_spins_reference(entry.get("reference"))
        if ref not in (None, "capture_current_at_activation"):
            f_kwargs.append(("reference", ref))
        membership = _unwrap_frozen_spins_membership(entry.get("membership"))
        if membership is not None:
            f_kwargs.append(("membership", membership))
        stage_ids = _unwrap_frozen_spins_stage_ids(entry)
        if stage_ids:
            f_kwargs.append(("stage_ids", stage_ids))
        if entry.get("empty_selection") not in (None, "error"):
            f_kwargs.append(("empty_selection", str(entry["empty_selection"])))
        if entry.get("inactive_selection") not in (None, "warn_and_intersect"):
            f_kwargs.append(("inactive_selection", str(entry["inactive_selection"])))
        stmt = CallStmt(
            callee=f"{target_reg_var}.freeze_spins",
            kwargs=tuple(f_kwargs),
            meta=StatementMeta(
                domain="outputs_monitors",
                entity_id=str(entry.get("id") or "") or None,
                field_path="outputs.magnetization_constraints",
                surface=surface,
            ),
        )
        lines.extend(render_statement(stmt, style=DEFAULT_STYLE))
    for entry in study_constraints:
        if str(entry.get("kind") or "frozen_spins").strip().lower() != "frozen_spins":
            continue
        if surface != "study":
            raise ValueError(
                "frozen_spins on whole-object or spatial selectors requires the study API surface "
                "or a declared ObjectRegion"
            )
        c_meta = StatementMeta(
            domain="outputs_monitors",
            entity_id=str(entry.get("id") or "") or None,
            field_path="outputs.magnetization_constraints",
            surface=surface,
        )
        act_stage_ids = _unwrap_frozen_spins_stage_ids(entry)
        frozen_expr = _render_frozen_spins_expr(
            entry,
            meta=c_meta,
            include_stage_ids=act_stage_ids is not None,
            selections_by_id=selections_by_id,
        )
        stmt = CallStmt(callee="study.add", args=(frozen_expr,), meta=c_meta)
        lines.extend(render_statement(stmt, style=DEFAULT_STYLE))
    if lines:
        return ["# Magnetization constraints", *lines]
    return []


_CONSTRAINT_CAPABLE_STAGE_KINDS = frozenset(
    {"relax", "relaxation", "run", "time_evolution", "minimize"}
)


def _constraint_capable_stage_ids(stages: Sequence[object]) -> set[str]:
    result: set[str] = set()
    for st in stages:
        if not isinstance(st, Mapping):
            continue
        if st.get("enabled", True) is False:
            continue
        kind = str(st.get("kind") or "").strip().lower()
        if kind not in _CONSTRAINT_CAPABLE_STAGE_KINDS:
            continue
        sid = str(st.get("stage_id") or st.get("id") or "").strip()
        if sid:
            result.add(sid)
    return result


def _pipeline_constraint_capable_stage_ids(pipeline: object) -> set[str]:
    """Collect constraint-capable stage IDs across a ``study_pipeline`` tree (including sweeps)."""
    if not isinstance(pipeline, Mapping):
        return set()
    result: set[str] = set()

    def _walk(nodes: object) -> None:
        if not isinstance(nodes, Sequence) or isinstance(nodes, (str, bytes, bytearray)):
            return
        for node in nodes:
            if not isinstance(node, Mapping) or node.get("enabled", True) is False:
                continue
            node_kind = node.get("node_kind")
            if node_kind in {"group", "sweep"}:
                _walk(node.get("children"))
            elif node_kind == "primitive":
                kind = str(node.get("stage_kind") or "").strip().lower()
                if kind not in _CONSTRAINT_CAPABLE_STAGE_KINDS:
                    continue
                payload = node.get("payload")
                sid = str(
                    (payload.get("stage_id") if isinstance(payload, Mapping) else None)
                    or node.get("id")
                    or ""
                ).strip()
                if sid:
                    result.add(sid)

    _walk(pipeline.get("nodes"))
    return result


def emit_outputs_monitors(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for output storage, save outputs, table autosave, planar monitors, and frozen spins."""
    object_vars_by_id: dict[str, str] = {}
    region_vars: dict[tuple[str, str], str] = {}
    constraint_stage_ids: set[str] = set()
    if isinstance(doc_or_payload, AuthoringDoc):
        out = _normalize_mapping(doc_or_payload.outputs)
        constraint_stage_ids = _constraint_capable_stage_ids(doc_or_payload.stages)
        if isinstance(doc_or_payload.metadata, Mapping):
            constraint_stage_ids |= _pipeline_constraint_capable_stage_ids(
                doc_or_payload.metadata.get("study_pipeline")
            )
        used_vars: set[str] = set()
        for obj in doc_or_payload.objects:
            obj_name = str(obj.get("name") or obj.get("id") or "body")
            obj_id = str(obj.get("id") or obj.get("object_id") or obj_name)
            var_name = _unique_identifier(_safe_identifier(obj_name), used_vars)
            used_vars.add(var_name)
            object_vars_by_id[obj_id] = var_name
            object_vars_by_id.setdefault(obj_name, var_name)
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
    else:
        payload = _normalize_mapping(doc_or_payload)
        out = payload["outputs"] if isinstance(payload.get("outputs"), Mapping) else payload
        region_vars = normalize_region_vars_mapping(payload.get("region_vars"))

    statements: list[StatementNode] = []
    root = "study" if surface == "study" else "fm"

    output_storage = out.get("output_storage")
    if isinstance(output_storage, Mapping):
        if surface != "study":
            raise ValueError("output_storage requires the canonical study API surface")
        storage_lines = _render_output_storage(output_storage, surface=surface)
        if storage_lines:
            inner = storage_lines[0][len("study.storage(") : -1].strip()
            statements.append(
                CallStmt(
                    callee="study.storage",
                    args=(RawExpr(inner),) if inner else (),
                    meta=StatementMeta(domain="outputs_monitors", field_path="outputs.output_storage", surface=surface),
                )
            )

    save_outputs = out.get("save_outputs")
    if isinstance(save_outputs, Mapping):
        save_outputs = save_outputs.get("outputs")
    if isinstance(save_outputs, Sequence) and not isinstance(save_outputs, (str, bytes)):
        out_stmts: list[StatementNode] = []
        out_meta = StatementMeta(domain="outputs_monitors", field_path="outputs.save_outputs", surface=surface)
        for item in save_outputs:
            if not isinstance(item, Mapping):
                continue
            kind = str(item.get("kind") or "")
            if kind in {"field", "field_auto", "field_resolved_auto", "scalar", "scalar_auto", "scalar_resolved_auto"}:
                name = str(item.get("name") or "")
                every = _requested_sampling_period_from_ir(item, "every_seconds")
                if name and every is not None:
                    out_stmts.append(
                        CallStmt(
                            callee=f"{root}.save",
                            args=(name,),
                            kwargs=(("every", every),),
                            meta=out_meta,
                        )
                    )
            elif kind == "snapshot":
                field_name = str(item.get("field") or "m")
                comp = item.get("component")
                qty = f"{field_name}_{comp}" if comp else field_name
                every = _requested_sampling_period_from_ir(item, "every_seconds")
                layer = item.get("layer")
                snap_args: tuple[object, ...] = (
                    (RawExpr(object_vars_by_id[str(layer)]), qty)
                    if layer is not None and str(layer) in object_vars_by_id
                    else (qty,)
                )
                if every is not None:
                    out_stmts.append(
                        CallStmt(
                            callee=f"{root}.snapshot",
                            args=snap_args,
                            kwargs=(("every", every),),
                            meta=out_meta,
                        )
                    )
            elif kind == "spectrum":
                out_stmts.append(CallStmt(callee=f"{root}.save", args=("spectrum",), meta=out_meta))
            elif kind == "response":
                obs = str(item.get("observable") or "susceptibility_tensor")
                out_stmts.append(CallStmt(callee=f"{root}.save_response", args=(obs,), meta=out_meta))
        if out_stmts:
            statements.append(CommentBanner(text="Outputs", blank_before=True, meta=out_meta))
            statements.extend(out_stmts)

    table_autosave = out.get("table_autosave")
    if isinstance(table_autosave, Mapping):
        statements.extend(_emit_table_autosave_from_mapping(table_autosave, surface=surface))

    raw_monitors = out.get("monitors") or out.get("planar_monitors")
    if isinstance(raw_monitors, Mapping):
        raw_monitors = raw_monitors.get("planar")
    if isinstance(raw_monitors, Sequence) and not isinstance(raw_monitors, (str, bytes)):
        monitors = [dict(m) for m in raw_monitors if isinstance(m, Mapping)]
        if monitors:
            if surface != "study":
                raise ValueError("canonical planar monitor rewrite requires the study API surface")
            mon_meta = StatementMeta(domain="outputs_monitors", field_path="outputs.monitors", surface=surface)
            statements.append(CommentBanner(text="Planar monitors", blank_before=True, meta=mon_meta))
            for monitor in monitors:
                statements.append(
                    CallStmt(
                        callee="study.monitors.add_planar",
                        kwargs=(
                            ("monitor_id", str(monitor.get("id", ""))),
                            ("name", str(monitor.get("name", ""))),
                            ("target", RawExpr(_render_monitor_target(monitor.get("target")))),
                            ("frame", RawExpr(_render_planar_frame(monitor.get("frame")))),
                            ("operator", RawExpr(_render_planar_operator(monitor.get("operator")))),
                        ),
                        meta=StatementMeta(
                            domain="outputs_monitors",
                            entity_id=str(monitor.get("id") or "") or None,
                            field_path="outputs.monitors",
                            surface=surface,
                        ),
                    )
                )

    raw_texture_monitors = out.get("texture_monitors")
    if isinstance(out.get("monitors"), Mapping) and raw_texture_monitors is None:
        raw_texture_monitors = out["monitors"].get("textures")  # type: ignore[index]
    if isinstance(raw_texture_monitors, Sequence) and not isinstance(
        raw_texture_monitors, (str, bytes)
    ):
        tex_monitors = [dict(m) for m in raw_texture_monitors if isinstance(m, Mapping)]
        if tex_monitors:
            if surface != "study":
                raise ValueError(
                    "canonical texture monitor rewrite requires the study API surface"
                )
            tex_meta = StatementMeta(
                domain="outputs_monitors",
                field_path="outputs.texture_monitors",
                surface=surface,
            )
            statements.append(
                CommentBanner(text="Texture monitors", blank_before=True, meta=tex_meta)
            )
            for tex_mon in tex_monitors:
                support_map = _normalize_mapping(tex_mon.get("support"))
                if "object_id" not in support_map and tex_mon.get("object_id") is not None:
                    support_map["object_id"] = tex_mon["object_id"]
                config_map = _normalize_mapping(tex_mon.get("config"))
                if (
                    "texture_family" not in config_map
                    and tex_mon.get("texture_family") is not None
                ):
                    config_map["texture_family"] = tex_mon["texture_family"]
                mon_id = tex_mon.get("monitor_id", tex_mon.get("id"))
                tex_kwargs: list[tuple[str, object]] = []
                if isinstance(mon_id, str) and mon_id.strip():
                    tex_kwargs.append(("monitor_id", mon_id))
                raw_every_ir = (
                    tex_mon.get("every_s")
                    if tex_mon.get("every_s") is not None
                    else tex_mon.get("every_seconds", 1e-12)
                )
                tex_kwargs.extend(
                    [
                        ("name", str(tex_mon.get("name", ""))),
                        ("stage_id", tex_mon.get("stage_id")),
                        ("support", support_map),
                        ("every_s", float(raw_every_ir)),
                        (
                            "storage",
                            str(
                                tex_mon.get(
                                    "storage_policy",
                                    tex_mon.get("storage", "replayable"),
                                )
                            ),
                        ),
                        ("config", config_map),
                        ("analysis_device", str(tex_mon.get("analysis_device", "cpu"))),
                    ]
                )
                statements.append(
                    CallStmt(
                        callee="study.monitors.add_textures",
                        kwargs=tuple(tex_kwargs),
                        meta=StatementMeta(
                            domain="outputs_monitors",
                            entity_id=str(mon_id or "") or None,
                            field_path="outputs.texture_monitors",
                            surface=surface,
                        ),
                    )
                )

    raw_constraints = out.get("magnetization_constraints")
    if isinstance(raw_constraints, Sequence) and not isinstance(raw_constraints, (str, bytes)):
        selections_by_id: dict[str, dict[str, object]] = {}
        raw_sels = out.get("selections")
        if isinstance(raw_sels, Sequence) and not isinstance(raw_sels, (str, bytes)):
            for sel in raw_sels:
                if (
                    isinstance(sel, Mapping)
                    and isinstance(sel.get("id"), str)
                    and isinstance(sel.get("expression"), Mapping)
                ):
                    selections_by_id[str(sel["id"])] = dict(sel["expression"])  # type: ignore[arg-type]
        constraints = [dict(c) for c in raw_constraints if isinstance(c, Mapping)]
        frozen_stmts: list[StatementNode] = []
        for entry in constraints:
            kind = str(entry.get("kind") or "frozen_spins").strip().lower()
            if kind != "frozen_spins":
                continue
            target_reg_var: str | None = None
            if isinstance(entry.get("region_var"), str) and str(entry["region_var"]).strip():
                target_reg_var = str(entry["region_var"]).strip()
            else:
                selector = entry.get("selector")
                if isinstance(selector, Mapping) and selector.get("kind") == "in_region":
                    sel_oid = str(selector.get("object_id") or "")
                    sel_rid = str(selector.get("region_id") or "")
                    target_reg_var = region_vars.get((sel_oid, sel_rid))
                elif entry.get("object_id") and entry.get("region_id"):
                    target_reg_var = region_vars.get(
                        (str(entry["object_id"]), str(entry["region_id"]))
                    )
            if target_reg_var is None:
                if surface != "study":
                    raise ValueError(
                        "frozen_spins on whole-object or spatial selectors requires the study API surface "
                        "or a declared ObjectRegion"
                    )
                stage_ids = _unwrap_frozen_spins_stage_ids(entry)
                if (
                    stage_ids is not None
                    and bool(stage_ids)
                    and all(sid in constraint_stage_ids for sid in stage_ids)
                ):
                    # Stage-scoped non-region FrozenSpins targeting emitted relax/run/minimize
                    # stages attach via stage constraints=[...].
                    continue
                c_meta = StatementMeta(
                    domain="outputs_monitors",
                    entity_id=str(entry.get("id") or "") or None,
                    field_path="outputs.magnetization_constraints",
                    surface=surface,
                )
                frozen_stmts.append(
                    CallStmt(
                        callee="study.add",
                        args=(
                            _render_frozen_spins_expr(
                                entry,
                                meta=c_meta,
                                include_stage_ids=stage_ids is not None,
                                selections_by_id=selections_by_id,
                            ),
                        ),
                        meta=c_meta,
                    )
                )
                continue
            f_kwargs: list[tuple[str, object]] = []
            if entry.get("id"):
                f_kwargs.append(("id", str(entry["id"])))
            if entry.get("name"):
                f_kwargs.append(("name", str(entry["name"])))
            if entry.get("enabled") is False:
                f_kwargs.append(("enabled", False))
            ref = _unwrap_frozen_spins_reference(entry.get("reference"))
            if ref not in (None, "capture_current_at_activation"):
                f_kwargs.append(("reference", ref))
            membership = _unwrap_frozen_spins_membership(entry.get("membership"))
            if membership is not None:
                f_kwargs.append(("membership", membership))
            stage_ids = _unwrap_frozen_spins_stage_ids(entry)
            if stage_ids:
                f_kwargs.append(("stage_ids", stage_ids))
            if entry.get("empty_selection") not in (None, "error"):
                f_kwargs.append(("empty_selection", str(entry["empty_selection"])))
            if entry.get("inactive_selection") not in (None, "warn_and_intersect"):
                f_kwargs.append(("inactive_selection", str(entry["inactive_selection"])))
            frozen_stmts.append(
                CallStmt(
                    callee=f"{target_reg_var}.freeze_spins",
                    kwargs=tuple(f_kwargs),
                    meta=StatementMeta(
                        domain="outputs_monitors",
                        entity_id=str(entry.get("id") or "") or None,
                        field_path="outputs.magnetization_constraints",
                        surface=surface,
                    ),
                )
            )
        if frozen_stmts:
            statements.append(
                CommentBanner(
                    text="Magnetization constraints",
                    blank_before=True,
                    meta=StatementMeta(domain="outputs_monitors", field_path="outputs.magnetization_constraints", surface=surface),
                )
            )
            statements.extend(frozen_stmts)

    return statements


register_domain_emitter("outputs_monitors", emit_outputs_monitors)

__all__ = sorted([
    "emit_outputs_monitors",
    "_has_scene_stage_content",
    "_reject_unrendered_scene_nested_fields",
    "_scene_stage_autosave",
    "_render_scene_stage_autosave_suffix",
    "_render_scene_relax_table_autosave_suffix",
    "_render_planar_monitors",
    "_render_monitor_target",
    "_render_planar_extent",
    "_render_planar_frame",
    "_render_planar_operator",
    "_render_scene_sampling_outputs",
    "_render_outputs",
    "_render_output_specs",
    "_render_output_statements",
    "_output_family",
    "_stage_output_families",
    "_sync_stage_output_snapshot",
    "_periodic_output_name",
    "_apply_autosave_output_action",
    "_render_table_autosave",
    "_render_table_autosave_policy",
    "_table_autosave_from_override",
    "_stage_autosave_with_override",
    "_render_stage_autosave",
    "_render_stage_table_autosave",
    "_render_field_autosave",
    "_render_output_storage",
    "_requested_sampling_period_from_ir",
    "_validate_auto_sinc_sampling_policy_ir",
    "_py_sampling_period"
])
