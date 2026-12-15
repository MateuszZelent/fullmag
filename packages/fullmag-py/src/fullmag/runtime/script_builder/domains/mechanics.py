"""StatementIR emitter and canonical renderer for mechanics, magnetoelasticity, BCs, and acoustic drives."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import keyword
import re
from typing import TYPE_CHECKING, Any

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
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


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


def _normalize_mapping(value: object) -> dict[str, object]:
    return dict(value) if isinstance(value, Mapping) else {}


def _strict_bool(payload: Mapping[str, object], key: str, default: bool) -> bool:
    if key not in payload:
        return default
    value = payload[key]
    if type(value) is not bool:
        raise ValueError(f"{key} must be a boolean in canonical export")
    return value


def _safe_identifier(value: str) -> str:
    candidate = re.sub(r"[^a-zA-Z0-9_]+", "_", value).strip("_").lower()
    if not candidate:
        candidate = "region"
    if candidate[0].isdigit():
        candidate = f"r_{candidate}"
    if keyword.iskeyword(candidate):
        candidate = f"{candidate}_m"
    return candidate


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
    try:
        from fullmag.model.absorbing_boundary import SpatialAbsorbingLayer

        layer = SpatialAbsorbingLayer.from_ir(raw)
        args = layer.to_ir()
    except ModuleNotFoundError:
        args = dict(raw)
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
    if _strict_bool(payload, "thermal_bath_enabled", False):
        parts.append("thermal_bath=True")
    kinematics = str(payload.get("kinematics") or "small_strain").strip().lower()
    if kinematics != "small_strain":
        parts.append(f"kinematics={_py_repr(kinematics)}")
    constitutive = str(
        payload.get("constitutive_model") or "saint_venant_kirchhoff"
    ).strip().lower()
    if constitutive != "saint_venant_kirchhoff":
        parts.append(f"constitutive_model={_py_repr(constitutive)}")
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
    include_rotation = _strict_bool(payload, "include_lattice_rotation", True)
    include_shape_rotation = _strict_bool(payload, "include_shape_rotation", False)
    include_barnett = _strict_bool(payload, "include_barnett_gyromagnetic", False)
    if not include_rotation:
        parts.append("include_rotation=False")
    if include_shape_rotation:
        parts.append("include_shape_rotation=True")
    shape_normal = payload.get("shape_normal")
    if isinstance(shape_normal, Sequence) and len(shape_normal) == 3:
        sn = (float(shape_normal[0]), float(shape_normal[1]), float(shape_normal[2]))
        if abs(sn[0]) > 1.0e-15 or abs(sn[1]) > 1.0e-15 or abs(sn[2] - 1.0) > 1.0e-15:
            parts.append(f"shape_normal={_render_vec3_exact(sn)}")
    if include_barnett:
        parts.append("include_barnett_field=True")
    ref = str(payload.get("anisotropy_reference") or "stress_free")
    if ref != "stress_free":
        parts.append(f"anisotropy_reference={_py_repr(ref)}")
    return f"fm.MagnetoelasticCoupling({', '.join(parts)})"


def _render_piezoelectricity_expr(payload: Mapping[str, object]) -> str:
    e_rows = payload.get("e_voigt_c_per_m2") or []
    e_rendered = "(" + ", ".join(
        "(" + ", ".join(_py_float_roundtrip(float(v)) for v in row) + ")"  # type: ignore[union-attr]
        for row in e_rows  # type: ignore[union-attr]
    ) + ")"
    eps_upper = payload.get("epsilon_s_upper_f_per_m") or []
    eps_rendered = "(" + ", ".join(_py_float_roundtrip(float(v)) for v in eps_upper) + ")"  # type: ignore[union-attr]
    parts = [f"e_voigt={e_rendered}", f"epsilon_s={eps_rendered}"]
    rho_free = float(payload.get("free_charge_density_c_per_m3", 0.0))  # type: ignore[arg-type]
    if rho_free != 0.0:
        parts.append(f"free_charge_density={_py_float_roundtrip(rho_free)}")
    rot = payload.get("crystal_rotation_so3")
    if isinstance(rot, Sequence) and len(rot) == 3:
        rows = ", ".join(
            "(" + ", ".join(_py_float_roundtrip(float(v)) for v in row) + ")"
            for row in rot
        )
        parts.append(f"crystal_axes=fm.CrystalOrientation.from_matrix(({rows}))")
    return f"fm.Piezoelectricity({', '.join(parts)})"


def _render_electric_bc_expr(bc: Mapping[str, object]) -> str:
    kind = str(bc.get("kind") or "").strip().lower()
    surface = _py_repr(str(bc.get("surface") or ""))
    if kind in {"grounded", "open_circuit"}:
        return f"fm.ElectricBoundary.{kind}({surface})"
    if kind == "dirichlet_potential":
        parts = [surface, f"voltage_v={_py_float_roundtrip(float(bc['voltage_v']))}"]  # type: ignore[arg-type]
        phasor = bc.get("voltage_phasor_v")
        if isinstance(phasor, Sequence) and len(phasor) == 2:
            parts.append(
                f"voltage_phasor_v=({_py_float_roundtrip(float(phasor[0]))}, {_py_float_roundtrip(float(phasor[1]))})"
            )
        env = bc.get("envelope")
        if isinstance(env, Mapping):
            parts.append(f"envelope={_render_time_envelope_expr(env)}")
        return f"fm.ElectricBoundary.dirichlet({', '.join(parts)})"
    if kind == "floating_electrode":
        parts = [
            surface,
            f"electrode_id={_py_repr(str(bc['electrode_id']))}",
            f"total_charge_c={_py_float_roundtrip(float(bc.get('total_charge_c', 0.0)))}",  # type: ignore[arg-type]
        ]
        return f"fm.ElectricBoundary.floating_electrode({', '.join(parts)})"
    if kind == "idt_voltage_drive":
        parts = [
            f"drive_id={_py_repr(str(bc['drive_id']))}",
            f"object_id={_py_repr(str(bc['object_id']))}",
            f"surface={surface}",
            f"center_m={_render_vec3_exact(bc['center_m'])}",  # type: ignore[arg-type]
            f"direction={_render_vec3_exact(bc['direction'])}",  # type: ignore[arg-type]
            f"pitch_m={_py_float_roundtrip(float(bc['pitch_m']))}",  # type: ignore[arg-type]
            f"finger_pairs={int(bc['finger_pairs'])}",  # type: ignore[arg-type]
            f"metallization_ratio={_py_float_roundtrip(float(bc.get('metallization_ratio', 0.5)))}",  # type: ignore[arg-type]
            f"aperture_m={_py_float_roundtrip(float(bc['aperture_m']))}",  # type: ignore[arg-type]
            f"voltage_amplitude_v={_py_float_roundtrip(float(bc['voltage_amplitude_v']))}",  # type: ignore[arg-type]
            f"frequency_hz={_py_float_roundtrip(float(bc['frequency_hz']))}",  # type: ignore[arg-type]
            f"phase_rad={_py_float_roundtrip(float(bc.get('phase_rad', 0.0)))}",  # type: ignore[arg-type]
            f"bipolar={bool(bc.get('bipolar', True))!r}",
        ]
        phasor = bc.get("voltage_phasor_v")
        if isinstance(phasor, Sequence) and len(phasor) == 2:
            parts.append(
                f"voltage_phasor_v=({_py_float_roundtrip(float(phasor[0]))}, {_py_float_roundtrip(float(phasor[1]))})"
            )
        env = bc.get("envelope")
        if isinstance(env, Mapping):
            parts.append(f"envelope={_render_time_envelope_expr(env)}")
        return f"fm.ElectricBoundary.idt_voltage({', '.join(parts)})"
    raise ValueError(f"unsupported electric_bc kind {kind!r} in canonical export")


def _render_vec3_exact(values: Sequence[object]) -> str:
    return (
        "("
        + ", ".join(_py_float_roundtrip(float(values[i])) for i in range(3))
        + ")"
    )


def _render_schoenberg_interface_expr(payload: Mapping[str, object]) -> str:
    kind = str(payload.get("kind") or "schoenberg_linear_slip").strip().lower()
    if kind != "schoenberg_linear_slip":
        raise ValueError(f"unsupported mechanical_interface kind {kind!r} in canonical export")
    parts = [
        f"id={_py_repr(str(payload['id']))}",
        f"object_a={_py_repr(str(payload['object_a']))}",
        f"object_b={_py_repr(str(payload['object_b']))}",
        f"k_n={_py_float_roundtrip(float(payload['k_n_pa_per_m']))}",
        f"k_t1={_py_float_roundtrip(float(payload['k_t1_pa_per_m']))}",
        f"k_t2={_py_float_roundtrip(float(payload['k_t2_pa_per_m']))}",
    ]
    d_n = float(payload.get("d_n_pa_s_per_m", 0.0) or 0.0)
    d_t1 = float(payload.get("d_t1_pa_s_per_m", 0.0) or 0.0)
    d_t2 = float(payload.get("d_t2_pa_s_per_m", 0.0) or 0.0)
    if d_n != 0.0:
        parts.append(f"d_n={_py_float_roundtrip(d_n)}")
    if d_t1 != 0.0:
        parts.append(f"d_t1={_py_float_roundtrip(d_t1)}")
    if d_t2 != 0.0:
        parts.append(f"d_t2={_py_float_roundtrip(d_t2)}")
    normal = payload.get("normal")
    if isinstance(normal, Sequence) and len(normal) == 3:
        parts.append(f"normal={_render_vec3_exact(normal)}")
    tangent_axis = payload.get("tangent_axis")
    if isinstance(tangent_axis, Sequence) and len(tangent_axis) == 3:
        parts.append(f"tangent_axis={_render_vec3_exact(tangent_axis)}")
    return f"fm.SchoenbergInterface({', '.join(parts)})"


def _render_mechanical_load_expr(payload: Mapping[str, object]) -> str:
    from fullmag.model.mechanics import MechanicalLoad

    load = MechanicalLoad.from_scene(payload)
    ir = load.to_ir()
    kind = str(ir["kind"])
    field = {"body_force": "f", "prescribed_strain": "strain", "prescribed_stress": "stress"}[kind]
    values = ir[field]
    assert isinstance(values, list)
    rendered_values = ", ".join(_py_float_roundtrip(float(value)) for value in values)
    return (
        f"fm.MechanicalLoad(kind={_py_repr(kind)}, "
        f"{field}=({rendered_values}))"
    )


def _emit_mechanics_payload_statements(
    *,
    elasticity_modules: Sequence[object],
    magnetoelastic_modules: Sequence[object],
    acoustic_drives: Sequence[object],
    mechanical_bcs: Sequence[object],
    mechanical_interfaces: Sequence[object] = (),
    mechanical_loads: Sequence[object] = (),
    piezoelectric_modules: Sequence[object] = (),
    electric_bcs: Sequence[object] = (),
    vars_by_object_id: Mapping[str, str],
    magnet_vars_by_object_id: Mapping[str, str] | None = None,
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    statements: list[StatementNode] = []
    allowed_mel_vars = (
        magnet_vars_by_object_id
        if magnet_vars_by_object_id is not None
        else vars_by_object_id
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
        statements.append(
            AssignStmt(
                target=f"{var}.elasticity",
                value=RawExpr(_render_elasticity_expr(mod)),
                meta=StatementMeta(
                    domain="mechanics",
                    entity_id=oid,
                    field_path="elasticity",
                    surface=surface,
                ),
            )
        )
        abl = mod.get("absorbing_boundary")
        if isinstance(abl, Mapping):
            statements.append(
                CallStmt(
                    callee=f"{var}.elasticity.absorbing_boundary",
                    args=(RawExpr(_render_spatial_absorbing_layer_single_expr(abl)),),
                    meta=StatementMeta(
                        domain="mechanics",
                        entity_id=oid,
                        field_path="elasticity.absorbing_boundary",
                        surface=surface,
                    ),
                )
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
        statements.append(
            AssignStmt(
                target=f"{var}.magnetoelastic",
                value=RawExpr(_render_magnetoelastic_expr(mel)),
                meta=StatementMeta(
                    domain="mechanics",
                    entity_id=oid,
                    field_path="magnetoelastic",
                    surface=surface,
                ),
            )
        )

    for raw_piezo in piezoelectric_modules:
        piezo = _normalize_mapping(raw_piezo)
        oid = str(piezo.get("object_id") or "")
        var = vars_by_object_id.get(oid)
        if var is None:
            raise ValueError(
                f"piezoelectric module references unknown or non-mechanical object_id {oid!r}"
            )
        statements.append(
            AssignStmt(
                target=f"{var}.piezoelectricity",
                value=RawExpr(_render_piezoelectricity_expr(piezo)),
                meta=StatementMeta(
                    domain="mechanics",
                    entity_id=oid,
                    field_path="piezoelectricity",
                    surface=surface,
                ),
            )
        )

    for raw_ebc in electric_bcs:
        ebc = _normalize_mapping(raw_ebc)
        statements.append(
            CallStmt(
                callee="study.add_electric_bc",
                args=(RawExpr(_render_electric_bc_expr(ebc)),),
                meta=StatementMeta(
                    domain="mechanics",
                    field_path="electric_bcs",
                    surface=surface,
                ),
            )
        )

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
            bc_surface = str(bc.get("surface") or "")
            owner_var = None
            owner_id: str | None = None
            face_name = bc_surface
            if ":" in bc_surface:
                prefix, suffix = bc_surface.split(":", 1)
                if prefix in vars_by_object_id:
                    owner_id = prefix
                    owner_var = vars_by_object_id[prefix]
                    face_name = suffix
            if owner_var is not None:
                kwargs: list[tuple[str, object]] = [("faces", (face_name,))]
                if kind == "prescribed_displacement":
                    kwargs.append(("u", tuple(float(bc["u"][i]) for i in range(3))))  # type: ignore[index]
                elif kind == "prescribed_traction":
                    kwargs.append(("t", tuple(float(bc["t"][i]) for i in range(3))))  # type: ignore[index]
                statements.append(
                    CallStmt(
                        callee=f"{owner_var}.mechanical_bc.{kind}",
                        kwargs=tuple(kwargs),
                        meta=StatementMeta(
                            domain="mechanics",
                            entity_id=owner_id,
                            field_path=f"mechanical_bc.{kind}",
                            surface=surface,
                        ),
                    )
                )
            else:
                bc_kwargs: list[tuple[str, object]] = []
                if kind == "prescribed_displacement":
                    bc_kwargs.append(("u", tuple(float(bc["u"][i]) for i in range(3))))  # type: ignore[index]
                elif kind == "prescribed_traction":
                    bc_kwargs.append(("t", tuple(float(bc["t"][i]) for i in range(3))))  # type: ignore[index]
                statements.append(
                    CallStmt(
                        callee="study.add_mechanical_bc",
                        args=(
                            CallStmt(
                                callee="fm.MechanicalBoundaryCondition",
                                args=(kind, bc_surface),
                                kwargs=tuple(bc_kwargs),
                                meta=StatementMeta(domain="mechanics", surface=surface),
                            ),
                        ),
                        meta=StatementMeta(
                            domain="mechanics",
                            field_path=f"mechanical_bc.{kind}",
                            surface=surface,
                        ),
                    )
                )
        elif kind == "periodic":
            statements.append(
                CallStmt(
                    callee="study.add_mechanical_bc",
                    args=(
                        CallStmt(
                            callee="fm.MechanicalBoundaryCondition",
                            args=("periodic",),
                            kwargs=(("pair_id", str(bc["pair_id"])),),
                            meta=StatementMeta(domain="mechanics", surface=surface),
                        ),
                    ),
                    meta=StatementMeta(
                        domain="mechanics",
                        field_path="mechanical_bc.periodic",
                        surface=surface,
                    ),
                )
            )
        elif kind == "ade_cfs_pml":
            raw_faces = [str(f) for f in (bc.get("faces") or [])]
            owners = {
                f.split(":", 1)[0]
                for f in raw_faces
                if ":" in f and f.split(":", 1)[0] in vars_by_object_id
            }
            if len(owners) == 1 and all(
                f.startswith(f"{next(iter(owners))}:") for f in raw_faces
            ):
                owner_id = next(iter(owners))
                owner_var = vars_by_object_id[owner_id]
                stripped = tuple(f.split(":", 1)[1] for f in raw_faces)
                statements.append(
                    CallStmt(
                        callee=f"{owner_var}.mechanical_bc.ade_cfs_pml",
                        kwargs=(
                            ("faces", stripped),
                            ("width_m", float(bc["width_m"])),
                            ("target_reflection", float(bc["target_reflection"])),
                            ("f0_hz", float(bc["f0_hz"])),
                        ),
                        meta=StatementMeta(
                            domain="mechanics",
                            entity_id=owner_id,
                            field_path="mechanical_bc.ade_cfs_pml",
                            surface=surface,
                        ),
                    )
                )
            else:
                statements.append(
                    CallStmt(
                        callee="study.add_mechanical_bc",
                        args=(
                            CallStmt(
                                callee="fm.MechanicalBoundaryCondition",
                                args=("ade_cfs_pml",),
                                kwargs=(
                                    ("faces", tuple(raw_faces)),
                                    ("width_m", float(bc["width_m"])),
                                    ("target_reflection", float(bc["target_reflection"])),
                                    ("f0_hz", float(bc["f0_hz"])),
                                ),
                                meta=StatementMeta(domain="mechanics", surface=surface),
                            ),
                        ),
                        meta=StatementMeta(
                            domain="mechanics",
                            field_path="mechanical_bc.ade_cfs_pml",
                            surface=surface,
                        ),
                    )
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
        drive_id = str(drive["drive_id"])
        if kind == "idt_surface_traction":
            kwargs_list: list[tuple[str, object]] = [
                ("drive_id", drive_id),
                ("target", RawExpr(target_var)),
                ("surface", str(drive["surface"])),
                ("center_m", tuple(float(drive["center_m"][i]) for i in range(3))),  # type: ignore[index]
                ("direction", tuple(float(drive["direction"][i]) for i in range(3))),  # type: ignore[index]
                ("pitch_m", float(drive["pitch_m"])),
                ("finger_pairs", int(drive["finger_pairs"])),
                ("metallization_ratio", float(drive.get("metallization_ratio", 0.5))),
                ("aperture_m", float(drive["aperture_m"])),
                (
                    "traction_amplitude_pa",
                    tuple(float(drive["traction_amplitude_pa"][i]) for i in range(3)),  # type: ignore[index]
                ),
                ("frequency_hz", float(drive["frequency_hz"])),
                ("phase_rad", float(drive.get("phase_rad", 0.0))),
            ]
            env = drive.get("envelope")
            if isinstance(env, Mapping):
                kwargs_list.append(("envelope", RawExpr(_render_time_envelope_expr(env))))
            statements.append(
                CallStmt(
                    callee="study.acoustic_drives.add_idt",
                    kwargs=tuple(kwargs_list),
                    meta=StatementMeta(
                        domain="mechanics",
                        entity_id=drive_id,
                        field_path="acoustic_drives",
                        surface=surface,
                    ),
                )
            )
        elif kind == "picosecond_laser_strain":
            spot_radius = (
                float(drive["spot_radius_m"])
                if drive.get("spot_radius_m") is not None
                else None
            )
            statements.append(
                CallStmt(
                    callee="study.acoustic_drives.add_picosecond_strain",
                    kwargs=(
                        ("drive_id", drive_id),
                        ("target", RawExpr(target_var)),
                        ("surface", str(drive["surface"])),
                        ("sigma_peak_pa", float(drive["sigma_peak_pa"])),
                        ("absorption_depth_m", float(drive["absorption_depth_m"])),
                        ("spot_radius_m", spot_radius),
                        ("t0_s", float(drive["t0_s"])),
                        ("tau_rise_s", float(drive["tau_rise_s"])),
                        ("tau_cool_s", float(drive["tau_cool_s"])),
                    ),
                    meta=StatementMeta(
                        domain="mechanics",
                        entity_id=drive_id,
                        field_path="acoustic_drives",
                        surface=surface,
                    ),
                )
            )
        elif kind == "harmonic_surface_traction":
            phasor = tuple(
                (float(pair[0]), float(pair[1]))
                for pair in drive["traction_phasor_pa"]  # type: ignore[union-attr]
            )
            statements.append(
                CallStmt(
                    callee="study.acoustic_drives.add_harmonic_traction",
                    kwargs=(
                        ("drive_id", drive_id),
                        ("target", RawExpr(target_var)),
                        ("surface", str(drive["surface"])),
                        ("traction_phasor_pa", phasor),
                    ),
                    meta=StatementMeta(
                        domain="mechanics",
                        entity_id=drive_id,
                        field_path="acoustic_drives",
                        surface=surface,
                    ),
                )
            )
        else:
            raise ValueError(f"unsupported acoustic drive kind {kind!r} in canonical export")

    for raw_iface in mechanical_interfaces:
        iface = _normalize_mapping(raw_iface)
        iface_id = str(iface.get("id") or "")
        statements.append(
            CallStmt(
                callee="study.add_mechanical_interface",
                args=(RawExpr(_render_schoenberg_interface_expr(iface)),),
                meta=StatementMeta(
                    domain="mechanics",
                    entity_id=iface_id or None,
                    field_path="mechanical_interfaces",
                    surface=surface,
                ),
            )
        )
    for raw_load in mechanical_loads:
        load = _normalize_mapping(raw_load)
        kind = str(load.get("kind") or "")
        statements.append(
            CallStmt(
                callee="study.add",
                args=(RawExpr(_render_mechanical_load_expr(load)),),
                meta=StatementMeta(
                    domain="mechanics",
                    entity_id=kind or None,
                    field_path="mechanical_loads",
                    surface=surface,
                ),
            )
        )
    return statements


def _render_mechanics_payload_lines(
    *,
    elasticity_modules: Sequence[object],
    magnetoelastic_modules: Sequence[object],
    acoustic_drives: Sequence[object],
    mechanical_bcs: Sequence[object],
    mechanical_interfaces: Sequence[object] = (),
    mechanical_loads: Sequence[object] = (),
    piezoelectric_modules: Sequence[object] = (),
    electric_bcs: Sequence[object] = (),
    vars_by_object_id: Mapping[str, str],
    magnet_vars_by_object_id: Mapping[str, str] | None = None,
) -> list[str]:
    from fullmag.runtime.script_builder.render import render_statement

    stmts = _emit_mechanics_payload_statements(
        elasticity_modules=elasticity_modules,
        magnetoelastic_modules=magnetoelastic_modules,
        acoustic_drives=acoustic_drives,
        mechanical_bcs=mechanical_bcs,
        mechanical_interfaces=mechanical_interfaces,
        mechanical_loads=mechanical_loads,
        piezoelectric_modules=piezoelectric_modules,
        electric_bcs=electric_bcs,
        vars_by_object_id=vars_by_object_id,
        magnet_vars_by_object_id=magnet_vars_by_object_id,
        surface="study",
    )
    lines: list[str] = []
    for stmt in stmts:
        lines.extend(render_statement(stmt, style=DEFAULT_STYLE))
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
    mechanical_interfaces = (
        overrides["mechanical_interfaces"]
        if isinstance(overrides.get("mechanical_interfaces"), list)
        else [iface.to_ir() for iface in problem.mechanical_interfaces]
    )
    mechanical_loads = (
        overrides["mechanical_loads"]
        if isinstance(overrides.get("mechanical_loads"), list)
        else [load.to_ir() for load in problem.mechanical_loads]
    )
    piezoelectric_modules = (
        overrides["piezoelectric_modules"]
        if isinstance(overrides.get("piezoelectric_modules"), list)
        else [module.to_ir() for module in problem.piezoelectric_modules]
    )
    electric_bcs = (
        overrides["electric_bcs"]
        if isinstance(overrides.get("electric_bcs"), list)
        else [bc.to_ir() for bc in problem.electric_bcs]
    )
    if not (
        elasticity_modules
        or magnetoelastic_modules
        or piezoelectric_modules
        or electric_bcs
        or acoustic_drives
        or mechanical_bcs
        or mechanical_interfaces
        or mechanical_loads
    ):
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
        mechanical_interfaces=mechanical_interfaces,  # type: ignore[arg-type]
        mechanical_loads=mechanical_loads,  # type: ignore[arg-type]
        piezoelectric_modules=piezoelectric_modules,  # type: ignore[arg-type]
        electric_bcs=electric_bcs,  # type: ignore[arg-type]
        vars_by_object_id=vars_by_object_id,
        magnet_vars_by_object_id=magnet_vars_by_object_id,
    )
    return ["# Mechanics & Acoustic Drives", *body] if body else []


def emit_mechanics(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for elasticity, magnetoelasticity, BCs, and acoustic drives."""
    if isinstance(doc_or_payload, AuthoringDoc):
        mech = doc_or_payload.mechanics
        elasticity_modules = mech.get("elasticity_modules") or []
        magnetoelastic_modules = mech.get("magnetoelastic_modules") or []
        piezoelectric_modules = mech.get("piezoelectric_modules") or []
        electric_bcs = mech.get("electric_bcs") or []
        acoustic_drives = mech.get("acoustic_drives") or []
        mechanical_bcs = mech.get("mechanical_bcs") or []
        mechanical_interfaces = mech.get("mechanical_interfaces") or []
        mechanical_loads = mech.get("mechanical_loads") or []
        vars_by_object_id: dict[str, str] = {}
        magnet_vars_by_object_id: dict[str, str] = {}
        for obj in doc_or_payload.objects:
            role = str(obj.get("role") or "magnet").lower()
            if role not in {"magnet", "solid"}:
                continue
            oid = str(obj.get("id") or obj.get("object_id") or obj.get("name") or "")
            var_name = _safe_identifier(str(obj.get("name") or oid or "body"))
            if oid:
                vars_by_object_id[oid] = var_name
                if role == "magnet":
                    magnet_vars_by_object_id[oid] = var_name
    else:
        payload = _normalize_mapping(doc_or_payload)
        mech_nested = (
            payload.get("mechanics")
            if isinstance(payload.get("mechanics"), Mapping)
            else payload
        )
        elasticity_modules = list(mech_nested.get("elasticity_modules") or [])  # type: ignore[union-attr]
        magnetoelastic_modules = list(mech_nested.get("magnetoelastic_modules") or [])  # type: ignore[union-attr]
        piezoelectric_modules = list(mech_nested.get("piezoelectric_modules") or [])  # type: ignore[union-attr]
        electric_bcs = list(mech_nested.get("electric_bcs") or [])  # type: ignore[union-attr]
        acoustic_drives = list(mech_nested.get("acoustic_drives") or [])  # type: ignore[union-attr]
        mechanical_bcs = list(mech_nested.get("mechanical_bcs") or [])  # type: ignore[union-attr]
        mechanical_interfaces = list(mech_nested.get("mechanical_interfaces") or [])  # type: ignore[union-attr]
        mechanical_loads = list(mech_nested.get("mechanical_loads") or [])  # type: ignore[union-attr]
        raw_vars = payload.get("vars_by_object_id")
        vars_by_object_id = (
            {str(k): str(v) for k, v in raw_vars.items()}
            if isinstance(raw_vars, Mapping)
            else {}
        )
        raw_mag_vars = payload.get("magnet_vars_by_object_id")
        magnet_vars_by_object_id = (
            {str(k): str(v) for k, v in raw_mag_vars.items()}
            if isinstance(raw_mag_vars, Mapping)
            else dict(vars_by_object_id)
        )
        if not vars_by_object_id:
            for item in (*elasticity_modules, *magnetoelastic_modules, *acoustic_drives):
                if isinstance(item, Mapping) and item.get("object_id"):
                    oid = str(item["object_id"])
                    vars_by_object_id.setdefault(oid, _safe_identifier(oid))
                    magnet_vars_by_object_id.setdefault(oid, _safe_identifier(oid))

    if not (
        elasticity_modules
        or magnetoelastic_modules
        or piezoelectric_modules
        or electric_bcs
        or acoustic_drives
        or mechanical_bcs
        or mechanical_interfaces
        or mechanical_loads
    ):
        return []
    if surface != "study":
        raise ValueError("multidomain mechanics authoring requires the canonical study API surface")

    body = _emit_mechanics_payload_statements(
        elasticity_modules=elasticity_modules,
        magnetoelastic_modules=magnetoelastic_modules,
        acoustic_drives=acoustic_drives,
        mechanical_bcs=mechanical_bcs,
        mechanical_interfaces=mechanical_interfaces,
        mechanical_loads=mechanical_loads,
        piezoelectric_modules=piezoelectric_modules,
        electric_bcs=electric_bcs,
        vars_by_object_id=vars_by_object_id,
        magnet_vars_by_object_id=magnet_vars_by_object_id,
        surface=surface,
    )
    if not body:
        return []
    return [
        CommentBanner(
            text="Mechanics & Acoustic Drives",
            blank_before=True,
            meta=StatementMeta(domain="mechanics", surface=surface),
        ),
        *body,
    ]


register_domain_emitter("mechanics", emit_mechanics)

__all__ = [
    "_render_elasticity_expr",
    "_render_equilibrium_mechanics_expr",
    "_render_magnetoelastic_expr",
    "_render_mechanical_damping_expr",
    "_render_mechanics_modules_and_drives",
    "_render_mechanics_payload_lines",
    "_render_spatial_absorbing_layer_single_expr",
    "_render_time_envelope_expr",
    "_render_vec3_exact",
    "emit_mechanics",
]
