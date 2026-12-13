"""StatementIR emitter and canonical renderer for charge transport, spin transport, spin torques, and Oersted terms."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import math
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc
from fullmag.runtime.script_builder.domains.antennas_fields import (
    _render_antenna_expr,
    _render_antenna_override,
    _render_drive_expr,
    _render_drive_override,
    _render_time_dependence_expr,
    _render_waveform_override,
)
from fullmag.runtime.script_builder.domains.couplings_boundaries import (
    _render_region_ref_payload,
    _render_surface_ref_payload,
    _required_nonempty_string,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _py_tuple3,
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
    from fullmag.model.problem import Problem

try:
    from fullmag.runtime.script_builder.extractors import (
        _export_spin_transport_entry,
        _normalize_mapping,
        _number_or_none,
        _optional_vec3,
    )
    from fullmag.model.antenna import AntennaFieldSource
    from fullmag.model.current_transport import CurrentTransport
    from fullmag.model.energy import OerstedCylinder, OerstedField
    from fullmag.model.spin_torque import (
        DriftDiffusionSpinTorque as LegacyDriftDiffusionSpinTorque,
        InterfaceCppSTT,
        PrescribedSpinOrbitTorque,
        SlonczewskiSTT,
        SpinOrbitTorque,
        TimeExpression,
        ZhangLiSTT,
    )
    from fullmag.model.spin_transport import (
        DriftDiffusionSpinTorque as CanonicalDriftDiffusionSpinTorque,
        SpinDriftDiffusion,
    )
except ModuleNotFoundError:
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
    from fullmag.runtime.script_builder.authoring_doc import (
        decode_conservative_current_source as _decode_conservative_current_source,
    )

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
    from fullmag.runtime.script_builder.authoring_doc import (
        decode_external_lead_preparation as _decode_external_lead_preparation,
    )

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
                kwargs.append(
                    f"stack_normal={_roundtrip_literal(module.stack_normal, context='slonczewski.stack_normal')}"
                )
                if module.interface_id is not None:
                    kwargs.append(f"interface_id={_py_repr(module.interface_id)}")
            if module.current_density is not None:
                # The DC stage uses J = j · n as its first continuation anchor.
                # Preserve both vectors at the same precision as that anchor.
                kwargs.append(
                    f"current_density={_roundtrip_literal(module.current_density, context='slonczewski.current_density')}"
                )
            if module.current_source is not None:
                kwargs.append(f"current_source={_py_repr(module.current_source)}")
            kwargs.append(
                f"spin_polarization={_roundtrip_literal(module.spin_polarization, context='slonczewski.spin_polarization')}"
            )
            if module.degree != 0.4:
                kwargs.append(f"degree={format_number(module.degree)}")
            if module.lambda_asymmetry != 1.0:
                kwargs.append(f"lambda_asymmetry={format_number(module.lambda_asymmetry)}")
            if module.epsilon_prime != 0.0:
                kwargs.append(f"epsilon_prime={format_number(module.epsilon_prime)}")
            if module.free_layer_thickness_m is not None:
                kwargs.append(f"free_layer_thickness_m={format_number(module.free_layer_thickness_m)}")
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
            if module.formula_version in {
                "zhang_li.fullmag.v1",
                "zhang_li.fullmag.v2",
                "zhang_li.mumax3.v1",
            }:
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
                elif module.formula_version == "zhang_li.fullmag.v2":
                    kwargs.append('formula_version="zhang_li.fullmag.v2"')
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
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=False,
        context=context,
    )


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
            f"{_py_repr(module_id)}, {_render_region_ref_payload(target, context='prescribed_sot.target')}, {_render_prescribed_sot_drive(drive)}, "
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
        if formula_version in {
            "zhang_li.fullmag.v1",
            "zhang_li.fullmag.v2",
            "zhang_li.mumax3.v1",
        }:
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
            elif formula_version == "zhang_li.fullmag.v2":
                kwargs.append("formula_version=\"zhang_li.fullmag.v2\"")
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
            {"kind", "id", "model", "source", "realization"},
            context="oersted_field",
        )
        model = _required_entry(entry, "model", context="oersted_field")
        if model != "from_current_solution":
            raise ValueError(f"unsupported OerstedField model {model!r}")
        source = _required_nonempty_string(entry, "source", context="oersted_field")
        module_id = _required_nonempty_string(entry, "id", context="oersted_field")
        realization = entry.get("realization")
        if realization is not None:
            realization_str = _required_nonempty_string(
                entry, "realization", context="oersted_field"
            )
            return (
                f"fm.OerstedField(source={_py_repr(source)}, model={_py_repr(model)}, "
                f"id={_py_repr(module_id)}, realization={_py_repr(realization_str)})"
            )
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


def _call_stmt_from_rendered_call(
    rendered_call: str,
    *,
    meta: StatementMeta,
) -> CallStmt:
    callee, sep, rest = rendered_call.partition("(")
    if not sep or not rest.endswith(")"):
        raise ValueError(f"expected rendered call expression, got {rendered_call!r}")
    inner = rest[:-1].strip()
    return CallStmt(
        callee=callee,
        args=(RawExpr(inner),) if inner else (),
        meta=meta,
    )


def emit_transport_spin(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for current modules/transports, spin transports, spin torques, and Oersted terms."""
    if isinstance(doc_or_payload, AuthoringDoc):
        tr = doc_or_payload.transports
        current_modules = list(tr.get("current_modules") or [])
        current_transports = list(tr.get("current_transports") or [])
        spin_transports = list(tr.get("spin_transports") or [])
        spin_torques = list(tr.get("spin_torques") or [])
        oersted_fields = list(tr.get("oersted_fields") or [])
    else:
        payload = _normalize_mapping(doc_or_payload)
        tr = payload["transports"] if isinstance(payload.get("transports"), Mapping) else payload
        current_modules = list(tr.get("current_modules") or [])
        current_transports = list(tr.get("current_transports") or [])
        spin_transports = list(tr.get("spin_transports") or [])
        spin_torques = list(tr.get("spin_torques") or [])
        oersted_fields = list(tr.get("oersted_fields") or tr.get("oersted_terms") or [])

    statements: list[StatementNode] = []
    root = "study" if surface == "study" else "fm"

    combined_current = [*current_modules, *current_transports]
    if combined_current:
        statements.append(
            CommentBanner(
                text="Current modules",
                blank_before=True,
                meta=StatementMeta(domain="transport_spin", field_path="current_modules", surface=surface),
            )
        )
        for entry in combined_current:
            if not isinstance(entry, Mapping):
                raise ValueError("current module entry must be an object")
            entry_dict = dict(entry)
            rendered = _render_current_module_override(entry_dict, surface=surface)
            statements.append(
                _call_stmt_from_rendered_call(
                    rendered,
                    meta=StatementMeta(
                        domain="transport_spin",
                        entity_id=str(entry_dict.get("name") or entry_dict.get("id") or "") or None,
                        field_path="current_modules",
                        surface=surface,
                    ),
                )
            )

    if spin_transports:
        statements.append(
            CommentBanner(
                text="Spin transport",
                blank_before=True,
                meta=StatementMeta(domain="transport_spin", field_path="spin_transports", surface=surface),
            )
        )
        for entry in spin_transports:
            if not isinstance(entry, Mapping):
                raise ValueError("spin transport entry must be an object")
            expr_src = _render_spin_transport_payload(entry)
            statements.append(
                CallStmt(
                    callee=f"{root}.spin_transport",
                    args=(RawExpr(expr_src),),
                    meta=StatementMeta(
                        domain="transport_spin",
                        entity_id=str(entry.get("id") or "") or None,
                        field_path="spin_transports",
                        surface=surface,
                    ),
                )
            )

    if oersted_fields:
        statements.append(
            CommentBanner(
                text="Oersted terms",
                blank_before=True,
                meta=StatementMeta(domain="transport_spin", field_path="oersted_fields", surface=surface),
            )
        )
        for entry in oersted_fields:
            if not isinstance(entry, Mapping):
                raise ValueError("Oersted term entry must be an object")
            expr_src = _render_oersted_entry(entry)
            statements.append(
                CallStmt(
                    callee=f"{root}.oersted",
                    args=(RawExpr(expr_src),),
                    meta=StatementMeta(
                        domain="transport_spin",
                        entity_id=str(entry.get("id") or "") or None,
                        field_path="oersted_fields",
                        surface=surface,
                    ),
                )
            )

    if spin_torques:
        statements.append(
            CommentBanner(
                text="Spin torques",
                blank_before=True,
                meta=StatementMeta(domain="transport_spin", field_path="spin_torques", surface=surface),
            )
        )
        for entry in spin_torques:
            if not isinstance(entry, Mapping):
                raise ValueError("spin torque entry must be an object")
            expr_src = _render_spin_torque_override(entry)
            statements.append(
                CallStmt(
                    callee=f"{root}.spin_torque",
                    args=(RawExpr(expr_src),),
                    meta=StatementMeta(
                        domain="transport_spin",
                        entity_id=str(entry.get("id") or "") or None,
                        field_path="spin_torques",
                        surface=surface,
                    ),
                )
            )

    return statements


register_domain_emitter("transport_spin", emit_transport_spin)

__all__ = sorted([
    "emit_transport_spin",
    "_render_charge_material_payload",
    "_render_charge_boundary_payload",
    "_render_charge_solver_payload",
    "_render_spin_material_payload",
    "_render_spin_material_assignment_payload",
    "_render_spin_interface_payload",
    "_render_spin_boundary_payload",
    "_render_periodic_spin_payload",
    "_render_spin_solver_payload",
    "_render_transport_execution_payload",
    "_render_spin_transport_payload",
    "_render_spin_transports",
    "_render_int_triplet",
    "_render_conservative_current_view_payload",
    "_render_conservative_current_source_payload",
    "_render_external_lead_preparation_payload",
    "_render_current_transport_payload",
    "_render_current_modules",
    "_render_current_module_override",
    "_render_spin_torques",
    "_required_entry",
    "_required_roundtrip_number",
    "_roundtrip_literal",
    "_reject_unexpected_fields",
    "_required_mapping",
    "_required_vec3",
    "_render_time_expression",
    "_render_sot_envelope",
    "_render_prescribed_sot_drive",
    "_render_prescribed_sot_entry",
    "_render_spin_torque_override",
    "_render_oersted_time_dependence",
    "_render_oersted_entry",
    "_render_oersted_terms"
])
