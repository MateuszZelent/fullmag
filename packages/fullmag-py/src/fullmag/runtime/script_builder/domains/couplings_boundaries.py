"""StatementIR emitter and canonical renderer for couplings, boundaries, and surface/region refs."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import keyword
import re
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc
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


def _py_parameter_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="parameter rewrite",
    )


def _py_tuple3(values: tuple[float, float, float]) -> str:
    return "(" + ", ".join(_py_number(value) for value in values) + ")"


def _normalize_mapping(value: object) -> dict[str, object]:
    return dict(value) if isinstance(value, Mapping) else {}


def _required_nonempty_string(
    entry: Mapping[str, object], key: str, *, context: str
) -> str:
    value = entry.get(key)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{context}.{key} must be a non-empty string")
    return value.strip()


def _render_region_ref_payload(raw: object, *, context: str = "region_ref") -> str:
    entry = _normalize_mapping(raw)
    object_id = _required_nonempty_string(entry, "object_id", context=context)
    region_id = entry.get("region_id")
    if region_id is not None:
        if not isinstance(region_id, str) or not region_id.strip():
            raise ValueError(f"{context}.region_id must be a non-empty string")
        return f"fm.RegionRef({_py_repr(object_id)}, region_id={_py_repr(region_id.strip())})"
    return f"fm.RegionRef({_py_repr(object_id)})"


def _optional_vec3(value: object) -> tuple[float, float, float] | None:
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence) or len(value) != 3:
        return None
    parsed: list[float] = []
    for item in value:
        if item is None or isinstance(item, bool):
            return None
        try:
            num = float(item)  # type: ignore[arg-type]
        except (TypeError, ValueError):
            return None
        if num != num or num in (float("inf"), float("-inf")):
            return None
        parsed.append(num)
    return (parsed[0], parsed[1], parsed[2])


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


def _render_surface_boundary(
    boundary: object,
    *,
    object_vars: Mapping[str, str] | None = None,
) -> str:
    payload = boundary.to_ir() if hasattr(boundary, "to_ir") else boundary
    if not isinstance(payload, Mapping):
        raise ValueError("surface boundary must render from a mapping payload")
    kind = payload.get("kind")
    if kind == "object_boundary":
        return "fm.SurfaceBoundary.object_boundary()"
    if kind == "region_boundary":
        return f"fm.SurfaceBoundary.region_boundary({_py_repr(str(payload.get('region_id') or ''))})"
    if kind == "named_surface":
        return f"fm.SurfaceBoundary.named({_py_repr(str(payload.get('surface_id') or ''))})"
    object_id = str(payload.get("object_id") or "")
    selector = str(payload.get("selector") or "")
    region_id = payload.get("region_id")
    resolved_vars = object_vars or {}
    if region_id is None and object_id in resolved_vars:
        return f"{resolved_vars[object_id]}.surface({_py_repr(selector)})"
    if region_id is not None:
        return (
            f"fm.SurfaceRef({_py_repr(object_id)}, {_py_repr(selector)}, "
            f"region_id={_py_repr(str(region_id))})"
        )
    return f"fm.SurfaceRef({_py_repr(object_id)}, {_py_repr(selector)})"


def _render_region_ref(
    ref: object,
    *,
    object_vars: Mapping[str, str] | None = None,
) -> str:
    payload = ref.to_ir() if hasattr(ref, "to_ir") else ref
    if not isinstance(payload, Mapping):
        raise ValueError("region reference must render from a mapping payload")
    object_id = str(payload.get("object_id") or "")
    region_id = payload.get("region_id")
    resolved_vars = object_vars or {}
    if region_id is None and object_id in resolved_vars:
        return resolved_vars[object_id]
    if region_id is not None:
        return f"fm.RegionRef({_py_repr(object_id)}, {_py_repr(str(region_id))})"
    return f"fm.RegionRef({_py_repr(object_id)})"


def _render_common_coupling_kwargs(coupling: object) -> list[str]:
    payload = _normalize_mapping(coupling)
    kwargs = [f"coupling_id={_py_repr(str(payload.get('coupling_id') or ''))}"]
    if payload.get("enabled") is False:
        kwargs.append("enabled=False")
    capability_policy = payload.get("capability_policy")
    if isinstance(capability_policy, str) and capability_policy != "require_runtime":
        kwargs.append(f"capability_policy={_py_repr(capability_policy)}")
    return kwargs


def _common_coupling_kwarg_pairs(coupling: object) -> list[tuple[str, object]]:
    payload = _normalize_mapping(coupling)
    pairs: list[tuple[str, object]] = [
        ("coupling_id", str(payload.get("coupling_id") or ""))
    ]
    if payload.get("enabled") is False:
        pairs.append(("enabled", False))
    capability_policy = payload.get("capability_policy")
    if isinstance(capability_policy, str) and capability_policy != "require_runtime":
        pairs.append(("capability_policy", capability_policy))
    return pairs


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
    object_expr = magnet_vars.get(
        object_name, f"fm.couplings.object({_py_repr(object_name)})"
    )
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


def _emit_coupling_statements(
    coupling_payloads: Sequence[Mapping[str, object]],
    *,
    magnet_vars: dict[str, str],
    object_ids: Mapping[str, str],
    region_vars: Mapping[tuple[str, str], str] | None = None,
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    if not coupling_payloads:
        return []
    statements: list[StatementNode] = [
        CommentBanner(
            text="Couplings",
            blank_before=True,
            meta=StatementMeta(domain="couplings_boundaries", surface=surface),
        )
    ]
    if surface == "study":
        root = "study.couplings"
    else:
        statements.append(
            AssignStmt(
                target="couplings",
                value=CallStmt(
                    callee="fm.couplings.registry",
                    meta=StatementMeta(domain="couplings_boundaries", surface=surface),
                ),
                meta=StatementMeta(domain="couplings_boundaries", surface=surface),
            )
        )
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
        binding = _normalize_mapping(params.get("binding"))
        volume = _normalize_mapping(binding.get("spacer"))
        if "thickness_map" in volume and (
            kind != "interlayer_exchange" or params.get("kind") != "interlayer_exchange_table"
        ):
            raise ValueError("thickness map requires a tabulated IEC law")
        coupling_id = str(coupling.get("coupling_id") or "") or None
        common = _common_coupling_kwarg_pairs(coupling)
        if kind == "exchange":
            kwargs: list[tuple[str, object]] = [
                ("mode", str(params.get("mode", "harmonic_mean"))),
            ]
            if params.get("scale") is not None:
                kwargs.append(("scale", RawExpr(_py_parameter_literal(params.get("scale")))))
            if params.get("inter_exchange") is not None:
                kwargs.append(
                    (
                        "inter_exchange",
                        RawExpr(_py_parameter_literal(params.get("inter_exchange"))),
                    )
                )
            kwargs.extend(common)
            statements.append(
                CallStmt(
                    callee=f"{root}.exchange",
                    args=(RawExpr(source_expr), RawExpr(target_expr)),
                    kwargs=tuple(kwargs),
                    meta=StatementMeta(
                        domain="couplings_boundaries",
                        entity_id=coupling_id,
                        field_path="couplings",
                        surface=surface,
                    ),
                )
            )
        elif kind == "rkky":
            kwargs = [("J1", RawExpr(_py_parameter_literal(params.get("j1")))), *common]
            statements.append(
                CallStmt(
                    callee=f"{root}.rkky",
                    args=(RawExpr(source_expr), RawExpr(target_expr)),
                    kwargs=tuple(kwargs),
                    meta=StatementMeta(
                        domain="couplings_boundaries",
                        entity_id=coupling_id,
                        field_path="couplings",
                        surface=surface,
                    ),
                )
            )
        elif kind == "interlayer_exchange":
            table = params.get("kind") == "interlayer_exchange_table"
            binding = _normalize_mapping(params.get("binding"))
            if table:
                if (set(params) != {"kind", "law", "binding"} or not binding
                        or binding.get("requested_kind") != "interlayer_exchange"):
                    raise ValueError("invalid tabulated IEC declaration")
                from fullmag.model.couplings import snapshot_table_binding

                law, binding = snapshot_table_binding(binding, params["law"])
                kwargs = [("law", RawExpr(_py_parameter_literal(law)))]
            else:
                if "law" in params:
                    raise ValueError("unexpected IEC law on constant coupling")
                kwargs = [("J1", RawExpr(_py_parameter_literal(params.get("j1"))))]
            method = "interlayer_exchange"
            if binding:
                if binding.get("version") != ("table_iec.v1" if table else "constant_iec.v1"):
                    raise ValueError("unsupported IEC binding version")
                method = str(binding.get("requested_kind"))
                if method == "rkky":
                    if params.get("j2") != 0.0:
                        raise ValueError("versioned RKKY requires zero J2")
                    kwargs.append(("execution", RawExpr(_py_repr("iec_v1"))))
                elif method != "interlayer_exchange" or not binding.get("spacer"):
                    raise ValueError("invalid constant IEC binding")
                if binding.get("spacer") is not None:
                    volume = _normalize_mapping(binding["spacer"])
                    for name, key in (("spacer", "object_id"), ("spacer_material", "material")):
                        value = _required_nonempty_string(volume, key, context="IEC spacer")
                        kwargs.append((name, RawExpr(_py_repr(value))))
                    if volume.get("thickness_m") is not None:
                        kwargs.append(("spacer_thickness_m", RawExpr(_py_parameter_literal(volume["thickness_m"]))))
                    if "thickness_map" in volume:
                        kwargs.append(("spacer_thickness_map", RawExpr(_py_parameter_literal(volume["thickness_map"]))))
            if method == "interlayer_exchange" and params.get("j2") is not None:
                kwargs.append(("J2", RawExpr(_py_parameter_literal(params.get("j2")))))
            kwargs.extend(common)
            statements.append(
                CallStmt(
                    callee=f"{root}.{method}",
                    args=(RawExpr(source_expr), RawExpr(target_expr)),
                    kwargs=tuple(kwargs),
                    meta=StatementMeta(
                        domain="couplings_boundaries",
                        entity_id=coupling_id,
                        field_path="couplings",
                        surface=surface,
                    ),
                )
            )
        else:
            raise ValueError(f"unsupported coupling kind {kind!r}")
    return statements


def _render_couplings(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    region_vars: Mapping[tuple[str, str], str] | None = None,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    from fullmag.runtime.script_builder.render import render_statement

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
        object_ids = {
            magnet.name: magnet.object_id or magnet.name for magnet in problem.magnets
        }
    stmts = _emit_coupling_statements(
        coupling_payloads,
        magnet_vars=magnet_vars,
        object_ids=object_ids,
        region_vars=region_vars,
        surface="study" if surface == "study" else "flat",
    )
    lines: list[str] = []
    for stmt in stmts:
        lines.extend(render_statement(stmt, style=DEFAULT_STYLE))
    return lines


def _emit_absorbing_boundary_statements(
    var_name: str,
    raw: object,
    *,
    entity_id: str | None = None,
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    if raw is None:
        return []
    if not isinstance(raw, Mapping):
        raise ValueError(f"{var_name}.absorbing_boundary must be an object")
    if "layers" in raw:
        if set(raw) != {"layers"} or not isinstance(raw["layers"], (list, tuple)):
            raise ValueError(f"{var_name}.absorbing_boundary requires a layers array")
        layer_dicts: list[dict[str, object]] = []
        try:
            from fullmag.model.absorbing_boundary import (
                AbsorbingBoundaryLayers,
                SpatialAbsorbingLayer,
            )

            collection = AbsorbingBoundaryLayers(
                tuple(SpatialAbsorbingLayer.from_ir(row) for row in raw["layers"])
            )
            layer_dicts = [layer.to_ir() for layer in collection.layers]
        except ModuleNotFoundError:
            for row in raw["layers"]:
                if not isinstance(row, Mapping):
                    raise ValueError(f"Invalid {var_name}.absorbing_boundary: layer must be a mapping")
                layer_dicts.append(dict(row))
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"Invalid {var_name}.absorbing_boundary: {error}") from error

        layer_calls: list[CallStmt] = []
        for layer_ir in layer_dicts:
            args = dict(layer_ir)
            geometry = dict(args.pop("geometry"))  # type: ignore[arg-type]
            kind = str(geometry.pop("kind"))
            geom_call = CallStmt(
                callee=f"fm.AbsorbingGeometry.{kind}",
                kwargs=tuple(geometry.items()),
                meta=StatementMeta(domain="couplings_boundaries", surface=surface),
            )
            layer_calls.append(
                CallStmt(
                    callee="fm.SpatialAbsorbingLayer",
                    kwargs=(*args.items(), ("geometry", geom_call)),
                    multiline=True,
                    meta=StatementMeta(domain="couplings_boundaries", surface=surface),
                )
            )
        return [
            CallStmt(
                callee=f"{var_name}.alpha.absorbing_boundary",
                kwargs=(("layers", layer_calls),),
                meta=StatementMeta(
                    domain="couplings_boundaries",
                    entity_id=entity_id,
                    field_path="absorbing_boundary",
                    surface=surface,
                ),
            )
        ]

    faces = raw.get("faces")
    if not isinstance(faces, (list, tuple)):
        raise ValueError(f"{var_name}.absorbing_boundary.faces must be an array")
    raw_total_width = raw["total_width_m"] if "total_width_m" in raw else raw.get("total_width")
    raw_ramp_width = raw["ramp_width_m"] if "ramp_width_m" in raw else raw.get("ramp_width")
    if raw_total_width is None or raw_ramp_width is None or "max_damping" not in raw:
        raise ValueError(
            f"Invalid {var_name}.absorbing_boundary: requires total_width_m, ramp_width_m, and max_damping"
        )
    try:
        from fullmag.model.absorbing_boundary import AbsorbingBoundaryLayer

        layer = AbsorbingBoundaryLayer(
            total_width_m=raw_total_width,
            ramp_width_m=raw_ramp_width,
            max_damping=raw["max_damping"],
            faces=tuple(faces),
            profile=raw.get("profile", "smootherstep"),
            frame=raw.get("frame", "object"),
            expression=raw.get("expression"),
        )
        total_width_m = float(layer.total_width_m)
        ramp_width_m = float(layer.ramp_width_m)
        max_damping = float(layer.max_damping)
        faces_tuple = tuple(layer.faces)
        profile = str(layer.profile)
        frame = str(layer.frame)
        expression = layer.expression
    except ModuleNotFoundError:
        try:
            total_width_m = float(raw_total_width)
            ramp_width_m = float(raw_ramp_width)
            max_damping = float(raw["max_damping"])
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"Invalid {var_name}.absorbing_boundary: {error}") from error
        faces_tuple = tuple(str(face) for face in faces)
        profile = str(raw.get("profile", "smootherstep"))
        frame = str(raw.get("frame", "object"))
        expression = raw.get("expression")
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError(f"Invalid {var_name}.absorbing_boundary: {error}") from error

    kwargs_pairs: list[tuple[str, object]] = [
        ("total_width", total_width_m),
        ("ramp_width", ramp_width_m),
        ("max_damping", max_damping),
        ("faces", faces_tuple),
        ("profile", profile),
        ("frame", frame),
    ]
    if expression is not None:
        kwargs_pairs.append(("expression", str(expression)))
    return [
        CallStmt(
            callee=f"{var_name}.alpha.absorbing_boundary",
            kwargs=tuple(kwargs_pairs),
            meta=StatementMeta(
                domain="couplings_boundaries",
                entity_id=entity_id,
                field_path="absorbing_boundary",
                surface=surface,
            ),
        )
    ]


def _render_absorbing_boundary(var_name: str, raw: object) -> list[str]:
    from fullmag.runtime.script_builder.render import render_statement

    stmts = _emit_absorbing_boundary_statements(var_name, raw)
    lines: list[str] = []
    for stmt in stmts:
        lines.extend(render_statement(stmt, style=DEFAULT_STYLE))
    return lines


def _safe_identifier(value: str) -> str:
    candidate = re.sub(r"[^a-zA-Z0-9_]+", "_", value).strip("_").lower()
    if not candidate:
        candidate = "region"
    if candidate[0].isdigit():
        candidate = f"r_{candidate}"
    if keyword.iskeyword(candidate):
        candidate = f"{candidate}_m"
    return candidate


def _unique_identifier(base: str, used: set[str]) -> str:
    candidate = _safe_identifier(base)
    if candidate not in used:
        used.add(candidate)
        return candidate
    suffix = 2
    while f"{candidate}_{suffix}" in used:
        suffix += 1
    unique = f"{candidate}_{suffix}"
    used.add(unique)
    return unique


def emit_couplings_boundaries(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
    *,
    include_object_absorbing_boundaries: bool = True,
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for couplings and absorbing boundaries."""
    statements: list[StatementNode] = []
    if isinstance(doc_or_payload, AuthoringDoc):
        used_vars: set[str] = set()
        magnet_vars: dict[str, str] = {}
        object_ids: dict[str, str] = {}
        var_by_obj_index: dict[int, str] = {}
        for idx, obj in enumerate(doc_or_payload.objects):
            obj_name = str(obj.get("name") or obj.get("id") or "body")
            obj_id = str(obj.get("id") or obj.get("object_id") or obj_name)
            var_name = _unique_identifier(obj_name, used_vars)
            var_by_obj_index[idx] = var_name
            if obj.get("name") or obj.get("id"):
                magnet_vars[obj_name] = var_name
                object_ids[obj_name] = obj_id
                if obj_id != obj_name:
                    magnet_vars.setdefault(obj_id, var_name)
                    object_ids.setdefault(obj_id, obj_id)
        statements.extend(
            _emit_coupling_statements(
                doc_or_payload.couplings,
                magnet_vars=magnet_vars,
                object_ids=object_ids,
                surface=surface,
            )
        )
        if include_object_absorbing_boundaries:
            for idx, obj in enumerate(doc_or_payload.objects):
                if obj.get("absorbing_boundary") is not None:
                    target_var = var_by_obj_index[idx]
                    oid = str(obj.get("id") or obj.get("object_id") or obj.get("name") or target_var)
                    statements.extend(
                        _emit_absorbing_boundary_statements(
                            target_var,
                            obj.get("absorbing_boundary"),
                            entity_id=oid,
                            surface=surface,
                        )
                    )
        return statements

    payload = _normalize_mapping(doc_or_payload)
    raw_magnet_vars = payload.get("magnet_vars")
    magnet_vars = (
        {str(k): str(v) for k, v in raw_magnet_vars.items()}
        if isinstance(raw_magnet_vars, Mapping)
        else {}
    )
    raw_object_ids = payload.get("object_ids")
    object_ids = (
        {str(k): str(v) for k, v in raw_object_ids.items()}
        if isinstance(raw_object_ids, Mapping)
        else {k: k for k in magnet_vars}
    )

    couplings_raw = payload.get("couplings")
    if isinstance(couplings_raw, Sequence) and not isinstance(couplings_raw, (str, bytes)):
        couplings_list = [dict(c) for c in couplings_raw if isinstance(c, Mapping)]
    elif payload.get("kind") in {"exchange", "rkky", "interlayer_exchange"}:
        couplings_list = [payload]
    else:
        couplings_list = []

    if couplings_list:
        from fullmag.runtime.script_builder.authoring_doc import (
            normalize_region_vars_mapping,
        )

        region_vars = normalize_region_vars_mapping(payload.get("region_vars"))
        statements.extend(
            _emit_coupling_statements(
                couplings_list,
                magnet_vars=magnet_vars,
                object_ids=object_ids,
                region_vars=region_vars or None,
                surface=surface,
            )
        )

    absorbing_list = payload.get("absorbing_boundaries")
    if isinstance(absorbing_list, Sequence) and not isinstance(absorbing_list, (str, bytes)):
        for entry in absorbing_list:
            if not isinstance(entry, Mapping):
                continue
            target_var = str(entry.get("target") or entry.get("var_name") or "body")
            spec = (
                entry["absorbing_boundary"]
                if isinstance(entry.get("absorbing_boundary"), Mapping)
                else {k: v for k, v in entry.items() if k not in {"target", "var_name", "entity_id"}}
            )
            statements.extend(
                _emit_absorbing_boundary_statements(
                    target_var,
                    spec,
                    entity_id=str(entry.get("entity_id") or target_var),
                    surface=surface,
                )
            )
    elif isinstance(payload.get("absorbing_boundary"), Mapping):
        target_var = str(payload.get("target") or payload.get("var_name") or "body")
        statements.extend(
            _emit_absorbing_boundary_statements(
                target_var,
                payload["absorbing_boundary"],
                entity_id=str(payload.get("entity_id") or target_var),
                surface=surface,
            )
        )
    return statements


register_domain_emitter("couplings_boundaries", emit_couplings_boundaries)

__all__ = [
    "_render_absorbing_boundary",
    "_render_common_coupling_kwargs",
    "_render_coupling_endpoint_expr",
    "_render_couplings",
    "_render_region_ref",
    "_render_region_ref_payload",
    "_render_surface_boundary",
    "_render_surface_ref_payload",
    "_required_nonempty_string",
    "emit_couplings_boundaries",
]
