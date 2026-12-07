"""StatementIR emitter and canonical renderer for MTJ interfaces, barriers, and external circuits."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    DEFAULT_STYLE,
    CallStmt,
    CommentBanner,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    format_float_roundtrip,
    format_literal,
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_float(value: float) -> str:
    return format_float_roundtrip(value)


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="canonical MTJ rewrite",
    )


def _normalize_mapping(value: object) -> dict[str, object]:
    return dict(value) if isinstance(value, Mapping) else {}


def _render_surface_selector_expr(raw: object) -> str:
    payload = _normalize_mapping(raw)
    kind = str(payload.get("kind") or "").strip().lower()
    if kind == "box_face":
        return (
            "fm.SurfaceSelector("
            f"kind='box_face', object_id={_py_repr(str(payload['object_id']))}, "
            f"face={_py_repr(str(payload['face']))})"
        )
    if kind == "axial_cap":
        return (
            "fm.SurfaceSelector("
            f"kind='axial_cap', object_id={_py_repr(str(payload['object_id']))}, "
            f"cap={_py_repr(str(payload['cap']))})"
        )
    if kind == "interface_marker":
        normal = tuple(float(c) for c in (payload.get("normal") or (0.0, 0.0, 1.0)))  # type: ignore[union-attr]
        return (
            "fm.SurfaceSelector("
            f"kind='interface_marker', marker_name={_py_repr(str(payload['marker_name']))}, "
            f"minus_object_id={_py_repr(str(payload['minus_object_id']))}, "
            f"plus_object_id={_py_repr(str(payload['plus_object_id']))}, "
            f"normal=({', '.join(_py_float(c) for c in normal)}))"
        )
    if kind == "multilayer_face_pair":
        return (
            "fm.SurfaceSelector("
            f"kind='multilayer_face_pair', lower_object_id={_py_repr(str(payload['lower_object_id']))}, "
            f"upper_object_id={_py_repr(str(payload['upper_object_id']))}, "
            f"axis={_py_repr(str(payload['axis']))})"
        )
    raise ValueError(f"unsupported SurfaceSelector kind {kind!r}")


def _selector_single_target_id(selector: Mapping[str, object]) -> str:
    kind = str(selector.get("kind") or "").strip().lower()
    if kind in {"box_face", "axial_cap"}:
        return str(selector["object_id"])
    if kind == "interface_marker":
        return str(selector["minus_object_id"])
    if kind == "multilayer_face_pair":
        return str(selector["lower_object_id"])
    raise ValueError(f"unsupported SurfaceSelector kind {kind!r}")


def _selector_pair_sides(selector: Mapping[str, object]) -> tuple[str, str]:
    kind = str(selector.get("kind") or "").strip().lower()
    if kind == "interface_marker":
        return str(selector["minus_object_id"]), str(selector["plus_object_id"])
    if kind == "multilayer_face_pair":
        return str(selector["lower_object_id"]), str(selector["upper_object_id"])
    if kind in {"box_face", "axial_cap"}:
        oid = str(selector["object_id"])
        return oid, oid
    raise ValueError(f"unsupported SurfaceSelector kind {kind!r}")


def _render_tunnel_barrier_expr(raw: Mapping[str, object]) -> str:
    selector = _normalize_mapping(raw.get("surface_selector"))
    ref_side, free_side = _selector_pair_sides(selector)
    parts = [
        f"reference_side={_py_repr(ref_side)}",
        f"free_side={_py_repr(free_side)}",
        f"surface_selector={_render_surface_selector_expr(selector)}",
    ]
    if raw.get("ra_p") is not None:
        parts.append(f"ra_p={_py_float(float(raw['ra_p']))}")
        parts.append(f"tmr_0={_py_float(float(raw.get('tmr_0', 0.0)))}")
    else:
        parts.append(f"g_p={_py_float(float(raw['g_p']))}")
        parts.append(f"g_ap={_py_float(float(raw['g_ap']))}")
    if raw.get("v_half") is not None:
        parts.append(f"v_half={_py_float(float(raw['v_half']))}")
    for key in (
        "bdr_c1_p",
        "bdr_c2_p",
        "bdr_c1_ap",
        "bdr_c2_ap",
        "torkance_dl_a1",
        "torkance_dl_a2",
        "torkance_fl_b0",
        "torkance_fl_b1",
        "torkance_fl_b2",
    ):
        val = raw.get(key)
        if val is not None and float(val) != 0.0:
            parts.append(f"{key}={_py_float(float(val))}")
    if raw.get("v_breakdown") is not None:
        parts.append(f"v_breakdown={_py_float(float(raw['v_breakdown']))}")
    if raw.get("breakdown_policy"):
        parts.append(f"breakdown_policy={_py_repr(str(raw['breakdown_policy']))}")
    if raw.get("refresh_mode"):
        parts.append(f"refresh_mode={_py_repr(str(raw['refresh_mode']))}")
    if raw.get("refresh_epsilon_m") is not None:
        parts.append(f"refresh_epsilon_m={_py_float(float(raw['refresh_epsilon_m']))}")
    if raw.get("barrier_formulation"):
        parts.append(f"barrier_formulation={_py_repr(str(raw['barrier_formulation']))}")
    if raw.get("barrier_thickness_m") is not None:
        parts.append(f"barrier_thickness_m={_py_float(float(raw['barrier_thickness_m']))}")
    if raw.get("reaction_on_reference") is False:
        parts.append("reaction_on_reference=False")
    if raw.get("id") is not None:
        parts.append(f"id={_py_repr(str(raw['id']))}")
    if raw.get("enabled") is False:
        parts.append("enabled=False")
    return f"fm.TunnelBarrierInterface({', '.join(parts)})"


def _render_exchange_bias_expr(raw: Mapping[str, object]) -> str:
    selector = _normalize_mapping(raw.get("surface_selector"))
    target_id = _selector_single_target_id(selector)
    direction = tuple(float(c) for c in (raw.get("direction") or (0.0, 1.0, 0.0)))  # type: ignore[union-attr]
    parts = [
        f"target={_py_repr(target_id)}",
        f"J_eb={_py_float(float(raw['J_eb']))}",
        f"direction=({', '.join(_py_float(c) for c in direction)})",
        f"surface_selector={_render_surface_selector_expr(selector)}",
    ]
    if raw.get("K_rot") is not None and float(raw["K_rot"]) != 0.0:
        parts.append(f"K_rot={_py_float(float(raw['K_rot']))}")
    if raw.get("af_model") and str(raw["af_model"]) != "static_unidirectional":
        parts.append(f"af_model={_py_repr(str(raw['af_model']))}")
    for key in ("af_thickness_m", "af_anisotropy_Jpm3", "af_grain_size_m"):
        if raw.get(key) is not None:
            parts.append(f"{key}={_py_float(float(raw[key]))}")
    if raw.get("af_seed") is not None:
        parts.append(f"af_seed={int(raw['af_seed'])}")
    if raw.get("id") is not None:
        parts.append(f"id={_py_repr(str(raw['id']))}")
    if raw.get("enabled") is False:
        parts.append("enabled=False")
    return f"fm.ExchangeBiasInterface({', '.join(parts)})"


def _render_interfacial_anisotropy_expr(raw: Mapping[str, object]) -> str:
    selector = _normalize_mapping(raw.get("surface_selector"))
    target_id = _selector_single_target_id(selector)
    normal = tuple(float(c) for c in (raw.get("normal") or (0.0, 0.0, 1.0)))  # type: ignore[union-attr]
    parts = [
        f"target={_py_repr(target_id)}",
        f"K_s={_py_float(float(raw['K_s']))}",
        f"normal=({', '.join(_py_float(c) for c in normal)})",
        f"surface_selector={_render_surface_selector_expr(selector)}",
    ]
    if raw.get("vcma_xi") is not None and float(raw["vcma_xi"]) != 0.0:
        parts.append(f"vcma_xi={_py_float(float(raw['vcma_xi']))}")
    if raw.get("barrier_thickness") is not None:
        parts.append(f"barrier_thickness={_py_float(float(raw['barrier_thickness']))}")
    if raw.get("tunnel_barrier_id") is not None:
        parts.append(f"tunnel_barrier_id={_py_repr(str(raw['tunnel_barrier_id']))}")
    if raw.get("id") is not None:
        parts.append(f"id={_py_repr(str(raw['id']))}")
    if raw.get("enabled") is False:
        parts.append("enabled=False")
    return f"fm.InterfacialAnisotropy({', '.join(parts)})"


def _render_external_circuit_expr(raw: Mapping[str, object]) -> str:
    parts = [f"topology={_py_repr(str(raw['topology']))}"]
    bid = raw.get("tunnel_barrier_id")
    if isinstance(bid, str) and bid.strip():
        parts.append(f"tunnel_barrier_id={_py_repr(bid.strip())}")
    for key in ("top_terminal_id", "bottom_terminal_id"):
        if raw.get(key) is not None:
            parts.append(f"{key}={_py_repr(str(raw[key]))}")
    for key in ("z0", "r_series", "r_shunt", "c_pad", "l_field_line", "bias_tee_c", "bias_tee_l", "r_load"):
        if raw.get(key) is not None:
            parts.append(f"{key}={_py_float(float(raw[key]))}")
    dc_v = raw.get("dc_bias_voltage")
    if dc_v is not None:
        parts.append(f"dc_bias_voltage={_py_float(float(dc_v))}")
    elif raw.get("dc_bias_current") is not None and float(raw["dc_bias_current"]) != 0.0:
        parts.append(f"dc_bias_current={_py_float(float(raw['dc_bias_current']))}")
    if raw.get("dc_envelope") is not None:
        parts.append(f"dc_envelope={_py_literal(raw['dc_envelope'])}")
    if raw.get("rf_power_dbm") is not None:
        parts.append(f"rf_power_dbm={_py_float(float(raw['rf_power_dbm']))}")
    if raw.get("rf_frequency_hz") is not None:
        parts.append(f"rf_frequency_hz={_py_float(float(raw['rf_frequency_hz']))}")
    if raw.get("rf_phase_rad") is not None and float(raw["rf_phase_rad"]) != 0.0:
        parts.append(f"rf_phase_rad={_py_float(float(raw['rf_phase_rad']))}")
    if raw.get("field_line_drive") is not None:
        parts.append(f"field_line_drive={_py_literal(raw['field_line_drive'])}")
    if raw.get("id") is not None:
        parts.append(f"id={_py_repr(str(raw['id']))}")
    if raw.get("enabled") is False:
        parts.append("enabled=False")
    return f"fm.ExternalCircuit({', '.join(parts)})"


def _render_mtj_payload_lines(
    *,
    tunnel_barriers: Sequence[object],
    exchange_bias_interfaces: Sequence[object],
    interfacial_anisotropies: Sequence[object],
    external_circuits: Sequence[object],
    surface: str = "study",
) -> list[str]:
    if not (
        tunnel_barriers
        or exchange_bias_interfaces
        or interfacial_anisotropies
        or external_circuits
    ):
        return []
    if surface != "study":
        raise ValueError("MTJ interface/circuit authoring requires the canonical study API surface")
    lines = ["# MTJ interfaces & external circuits"]
    for item in tunnel_barriers:
        payload = item.to_ir() if hasattr(item, "to_ir") else _normalize_mapping(item)
        lines.append(f"study.add({_render_tunnel_barrier_expr(payload)})")
    for item in exchange_bias_interfaces:
        payload = item.to_ir() if hasattr(item, "to_ir") else _normalize_mapping(item)
        lines.append(f"study.add({_render_exchange_bias_expr(payload)})")
    for item in interfacial_anisotropies:
        payload = item.to_ir() if hasattr(item, "to_ir") else _normalize_mapping(item)
        lines.append(f"study.add({_render_interfacial_anisotropy_expr(payload)})")
    default_barrier_id = None
    if len(tunnel_barriers) == 1:
        first = tunnel_barriers[0]
        first_ir = first.to_ir() if hasattr(first, "to_ir") else _normalize_mapping(first)
        default_barrier_id = first_ir.get("id")  # type: ignore[assignment]
    for item in external_circuits:
        if hasattr(item, "to_ir"):
            payload = item.to_ir(default_tunnel_barrier_id=default_barrier_id)
        else:
            payload = _normalize_mapping(item)
        lines.append(f"study.add({_render_external_circuit_expr(payload)})")
    return lines


def _render_mtj_interfaces_and_circuits(
    problem: Problem,
    *,
    overrides: dict[str, object] | None = None,
    surface: str = "study",
) -> list[str]:
    resolved_overrides = overrides or {}
    tunnel_barriers = (
        resolved_overrides["tunnel_barriers"]
        if "tunnel_barriers" in resolved_overrides
        else list(problem.tunnel_barriers)
    )
    exchange_bias_interfaces = (
        resolved_overrides["exchange_bias_interfaces"]
        if "exchange_bias_interfaces" in resolved_overrides
        else list(problem.exchange_bias_interfaces)
    )
    interfacial_anisotropies = (
        resolved_overrides["interfacial_anisotropies"]
        if "interfacial_anisotropies" in resolved_overrides
        else list(problem.interfacial_anisotropies)
    )
    external_circuits = (
        resolved_overrides["external_circuits"]
        if "external_circuits" in resolved_overrides
        else list(problem.external_circuits)
    )
    return _render_mtj_payload_lines(
        tunnel_barriers=tunnel_barriers,  # type: ignore[arg-type]
        exchange_bias_interfaces=exchange_bias_interfaces,  # type: ignore[arg-type]
        interfacial_anisotropies=interfacial_anisotropies,  # type: ignore[arg-type]
        external_circuits=external_circuits,  # type: ignore[arg-type]
        surface=surface,
    )


def emit_mtj(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    if isinstance(doc_or_payload, AuthoringDoc):
        mtj = doc_or_payload.mtj
    else:
        payload = _normalize_mapping(doc_or_payload)
        mtj = _normalize_mapping(payload.get("mtj") or payload)
    tunnel_barriers = list(mtj.get("tunnel_barriers") or [])  # type: ignore[arg-type]
    exchange_bias_interfaces = list(mtj.get("exchange_bias_interfaces") or [])  # type: ignore[arg-type]
    interfacial_anisotropies = list(mtj.get("interfacial_anisotropies") or [])  # type: ignore[arg-type]
    external_circuits = list(mtj.get("external_circuits") or [])  # type: ignore[arg-type]
    if not (
        tunnel_barriers
        or exchange_bias_interfaces
        or interfacial_anisotropies
        or external_circuits
    ):
        return []
    if surface != "study":
        raise ValueError("MTJ interface/circuit authoring requires the canonical study API surface")

    meta = StatementMeta(domain="mtj", surface=surface)
    nodes: list[StatementNode] = [
        CommentBanner(
            text="MTJ interfaces & external circuits",
            blank_before=True,
            meta=meta,
        )
    ]
    for item in tunnel_barriers:
        nodes.append(
            CallStmt(
                callee="study.add",
                args=(RawExpr(_render_tunnel_barrier_expr(_normalize_mapping(item))),),
                meta=meta,
            )
        )
    for item in exchange_bias_interfaces:
        nodes.append(
            CallStmt(
                callee="study.add",
                args=(RawExpr(_render_exchange_bias_expr(_normalize_mapping(item))),),
                meta=meta,
            )
        )
    for item in interfacial_anisotropies:
        nodes.append(
            CallStmt(
                callee="study.add",
                args=(RawExpr(_render_interfacial_anisotropy_expr(_normalize_mapping(item))),),
                meta=meta,
            )
        )
    for item in external_circuits:
        nodes.append(
            CallStmt(
                callee="study.add",
                args=(RawExpr(_render_external_circuit_expr(_normalize_mapping(item))),),
                meta=meta,
            )
        )
    return nodes


register_domain_emitter("mtj", emit_mtj)

__all__ = [
    "_render_exchange_bias_expr",
    "_render_external_circuit_expr",
    "_render_interfacial_anisotropy_expr",
    "_render_mtj_interfaces_and_circuits",
    "_render_mtj_payload_lines",
    "_render_surface_selector_expr",
    "_render_tunnel_barrier_expr",
    "emit_mtj",
]
