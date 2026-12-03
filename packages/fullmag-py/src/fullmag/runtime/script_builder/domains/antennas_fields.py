"""StatementIR emitter and canonical renderer for antennas, field drives, masks, and excitation analysis."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import copy
import json
import math
from pathlib import Path
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc
from fullmag.runtime.script_builder.domains.geometry_materials import (
    _IDENTIFIER_TOKEN,
    _render_region_shape_expr_from_payload,
    _unique_identifier,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _py_tuple3,
    _python_literal,
    _surface_call,
)
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    AssignStmt,
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    FuncDefStmt,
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
    from fullmag.runtime.loader import LoadedProblem
    from fullmag.model.problem import Problem

try:
    from fullmag.runtime.script_builder.extractors import (
        _finite_number,
        _normalize_mapping,
        _text_value,
    )
    from fullmag.model.antenna import (
        ANTENNA_PORT_MODE_SCHEMA_VERSION,
        AntennaSourceCutRt0,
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
    from fullmag.model.energy import (
        Constant,
        PiecewiseLinear,
        Pulse,
        SincPulse,
        Sinusoidal,
    )
except ModuleNotFoundError:
    ANTENNA_PORT_MODE_SCHEMA_VERSION = "antenna_port_mode.v2"

    class AntennaSourceCutRt0:  # type: ignore[no-redef]
        def __init__(self, source_cut_ref: object, orientation: object) -> None:
            self.source_cut_ref = str(source_cut_ref)
            self.orientation = str(orientation)

    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _finite_number(value: object) -> float | None:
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

    def _text_value(value: object) -> str:
        return value.strip() if isinstance(value, str) else ""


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


_ANTENNA_SCENE_COLLECTIONS = (
    "antenna_port_modes", "antenna_field_solve_stages", "antenna_target_projections",
    "solved_antenna_drives", "antenna_spectrum_requests",
)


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
            f"period_m={_py_float_roundtrip(profile.period_m)}",
        ]
        if abs(profile.center_m) > 0.0:
            kwargs.append(f"center_m={_py_float_roundtrip(profile.center_m)}")
        if profile.width_m is not None:
            kwargs.append(f"width_m={_py_float_roundtrip(profile.width_m)}")
        if profile.window != "none":
            kwargs.append(f"window={_py_repr(profile.window)}")
        return f"fm.SincFieldProfile({', '.join(kwargs)})"
    if isinstance(profile, GaussianPlaneWaveFieldProfile):
        kwargs = [
            f"center_x_m={_py_float_roundtrip(profile.center_x_m)}",
            f"center_y_m={_py_float_roundtrip(profile.center_y_m)}",
            f"carrier_origin_x_m={_py_float_roundtrip(profile.carrier_origin_x_m)}",
            f"sigma_x_m={_py_float_roundtrip(profile.sigma_x_m)}",
            f"sigma_y_m={_py_float_roundtrip(profile.sigma_y_m)}",
            f"wavelength_m={_py_float_roundtrip(profile.wavelength_m)}",
        ]
        if abs(profile.carrier_phase_rad) > 0.0:
            kwargs.append(f"carrier_phase_rad={_py_float_roundtrip(profile.carrier_phase_rad)}")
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
            f"period_m={_py_float_roundtrip(float(profile.get('period_m', 0.0)))}",
        ]
        if abs(float(profile.get("center_m", 0.0))) > 0.0:
            profile_args.append(f"center_m={_py_float_roundtrip(float(profile['center_m']))}")
        if profile.get("width_m") is not None:
            profile_args.append(f"width_m={_py_float_roundtrip(float(profile['width_m']))}")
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
            f"center_x_m={_py_float_roundtrip(float(profile.get('center_x_m', 0.0)))}",
            f"center_y_m={_py_float_roundtrip(float(profile.get('center_y_m', 0.0)))}",
            f"carrier_origin_x_m={_py_float_roundtrip(float(profile.get('carrier_origin_x_m', 0.0)))}",
            f"sigma_x_m={_py_float_roundtrip(float(profile.get('sigma_x_m', 0.0)))}",
            f"sigma_y_m={_py_float_roundtrip(float(profile.get('sigma_y_m', 0.0)))}",
            f"wavelength_m={_py_float_roundtrip(float(profile.get('wavelength_m', 0.0)))}",
        ]
        if abs(float(profile.get("carrier_phase_rad", 0.0))) > 0.0:
            profile_args.append(
                f"carrier_phase_rad={_py_float_roundtrip(float(profile['carrier_phase_rad']))}"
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
            f"period_m={_py_float_roundtrip(float(profile.get('period_m', 0.0)))}",
        ]
        if abs(float(profile.get("center_m", 0.0))) > 0.0:
            args.append(f"center_m={_py_float_roundtrip(float(profile['center_m']))}")
        if profile.get("width_m") is not None:
            args.append(f"width_m={_py_float_roundtrip(float(profile['width_m']))}")
        if profile.get("window") not in (None, "none"):
            args.append(f"window={_py_repr(str(profile['window']))}")
        return f"fm.SincFieldProfile({', '.join(args)})"
    if kind == "gaussian_plane_wave":
        args = [
            f"center_x_m={_py_float_roundtrip(float(profile.get('center_x_m', 0.0)))}",
            f"center_y_m={_py_float_roundtrip(float(profile.get('center_y_m', 0.0)))}",
            f"carrier_origin_x_m={_py_float_roundtrip(float(profile.get('carrier_origin_x_m', 0.0)))}",
            f"sigma_x_m={_py_float_roundtrip(float(profile.get('sigma_x_m', 0.0)))}",
            f"sigma_y_m={_py_float_roundtrip(float(profile.get('sigma_y_m', 0.0)))}",
            f"wavelength_m={_py_float_roundtrip(float(profile.get('wavelength_m', 0.0)))}",
        ]
        if abs(float(profile.get("carrier_phase_rad", 0.0))) > 0.0:
            args.append(
                f"carrier_phase_rad={_py_float_roundtrip(float(profile['carrier_phase_rad']))}"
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
    try:
        from fullmag.antennas import rebuild
        from fullmag.model.mask_function import MaskFunction
    except ModuleNotFoundError:
        return False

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
        try:
            from fullmag.antennas import READY_ANTENNAS
        except ModuleNotFoundError:
            READY_ANTENNAS = {}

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
        kwargs = [f"frequency_hz={_py_float_roundtrip(waveform.frequency_hz)}"]
        if abs(waveform.phase_rad) > 1e-15:
            kwargs.append(f"phase_rad={_py_float_roundtrip(waveform.phase_rad)}")
        if abs(waveform.offset) > 1e-15:
            kwargs.append(f"offset={_py_float_roundtrip(waveform.offset)}")
        return f"fm.Sinusoidal({', '.join(kwargs)})"
    if isinstance(waveform, Pulse):
        return (
            f"fm.Pulse(t_on={_py_float_roundtrip(waveform.t_on)}, "
            f"t_off={_py_float_roundtrip(waveform.t_off)})"
        )
    if isinstance(waveform, SincPulse):
        kwargs = [f"cutoff_hz={_py_float_roundtrip(waveform.cutoff_hz)}"]
        if abs(waveform.t0) > 1e-15:
            kwargs.append(f"t0={_py_float_roundtrip(waveform.t0)}")
        if abs(waveform.amplitude - 1.0) > 1e-15:
            kwargs.append(f"amplitude={_py_float_roundtrip(waveform.amplitude)}")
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
        kwargs = [f"frequency_hz={_py_float_roundtrip(float(waveform.get('frequency_hz', 0.0)))}"]  # type: ignore[arg-type]
        if abs(float(waveform.get("phase_rad", 0.0))) > 1e-15:
            kwargs.append(f"phase_rad={_py_float_roundtrip(float(waveform.get('phase_rad', 0.0)))}")
        if abs(float(waveform.get("offset", 0.0))) > 1e-15:
            kwargs.append(f"offset={_py_float_roundtrip(float(waveform.get('offset', 0.0)))}")
        return f"fm.Sinusoidal({', '.join(kwargs)})"
    if kind == "pulse":
        return (
            f"fm.Pulse(t_on={_py_float_roundtrip(float(waveform.get('t_on', 0.0)))}, "
            f"t_off={_py_float_roundtrip(float(waveform.get('t_off', 0.0)))})"
        )
    if kind == "sinc_pulse":
        kwargs = [f"cutoff_hz={_py_float_roundtrip(float(waveform.get('cutoff_hz', 0.0)))}"]  # type: ignore[arg-type]
        if abs(float(waveform.get("t0", 0.0))) > 1e-15:
            kwargs.append(f"t0={_py_float_roundtrip(float(waveform.get('t0', 0.0)))}")
        if abs(float(waveform.get("amplitude", 1.0)) - 1.0) > 1e-15:
            kwargs.append(f"amplitude={_py_float_roundtrip(float(waveform.get('amplitude', 1.0)))}")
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
                kwargs.append(f"{key}={_py_literal(value)}")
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


def _emit_mask_drive_statements(
    payloads: Sequence[Mapping[str, object]],
    *,
    source_root: Path,
    surface: SurfaceKind,
    reserved_names: set[str] | None = None,
) -> list[StatementNode]:
    if not payloads:
        return []
    if surface != "study":
        raise ValueError("mask field drives require the canonical study API surface")
    renderer = _MaskAntennaRenderer(
        reserved_names={"study", "fm", *(reserved_names or ())},
        source_root=source_root,
    )
    meta = StatementMeta(domain="antennas_fields", field_path="mask_field_drives", surface=surface)
    nodes: list[StatementNode] = [
        CommentBanner(text="Mask antennas (hand-written masks, ADR 0081)", blank_before=True, meta=meta)
    ]
    for payload in payloads:
        drive_id = str(payload.get("id") or "")
        item_meta = StatementMeta(
            domain="antennas_fields",
            entity_id=drive_id or None,
            field_path="mask_field_drives",
            surface=surface,
        )
        variable, definition_lines = renderer.define(payload)
        # Convert rendered def/assign/call blocks cleanly into StatementNodes
        i = 0
        while i < len(definition_lines):
            line = definition_lines[i]
            if not line.strip():
                i += 1
                continue
            if line.startswith("def "):
                header = line[len("def ") : -1]
                fn_name, _, params_raw = header.partition("(")
                params = tuple(p.strip() for p in params_raw[:-1].split(",") if p.strip())
                body_stmts: list[StatementNode] = []
                ret_expr: object = RawExpr("None")
                i += 1
                while i < len(definition_lines) and (
                    definition_lines[i].startswith("    ") or not definition_lines[i].strip()
                ):
                    bline = definition_lines[i].strip()
                    if not bline:
                        i += 1
                        continue
                    if bline.startswith("return "):
                        ret_expr = RawExpr(bline[len("return ") :])
                    elif " = " in bline:
                        lhs, _, rhs = bline.partition(" = ")
                        body_stmts.append(AssignStmt(target=lhs, value=RawExpr(rhs), meta=item_meta))
                    else:
                        body_stmts.append(CallStmt(callee=bline.rstrip("()"), meta=item_meta))
                    i += 1
                nodes.append(
                    FuncDefStmt(
                        name=fn_name,
                        params=params,
                        body=tuple(body_stmts),
                        return_expr=ret_expr,
                        meta=item_meta,
                    )
                )
                continue
            if line.startswith(f"{variable} = study.add_simpleantenna.arbitrary_mask("):
                inner_lines: list[str] = []
                i += 1
                while i < len(definition_lines):
                    cur = definition_lines[i]
                    i += 1
                    if cur == ")":
                        break
                    stripped_arg = cur.strip().rstrip(",")
                    if stripped_arg:
                        inner_lines.append(stripped_arg)
                call_args: list[object] = []
                call_kwargs: list[tuple[str, object]] = []
                for item in inner_lines:
                    if "=" in item:
                        k, _, v = item.partition("=")
                        key = k.strip()
                        if key.isidentifier():
                            call_kwargs.append((key, RawExpr(v.strip())))
                            continue
                    call_args.append(RawExpr(item))
                nodes.append(
                    AssignStmt(
                        target=variable,
                        value=CallStmt(
                            callee="study.add_simpleantenna.arbitrary_mask",
                            args=tuple(call_args),
                            kwargs=tuple(call_kwargs),
                            multiline=True,
                            meta=item_meta,
                        ),
                        meta=item_meta,
                    )
                )
                continue
            if line.startswith(f"{variable}.add(") and line.endswith(")"):
                inner = line[len(f"{variable}.add(") : -1]
                nodes.append(
                    CallStmt(
                        callee=f"{variable}.add",
                        args=(RawExpr(inner),) if inner else (),
                        meta=item_meta,
                    )
                )
                i += 1
                continue
            if line == f"{variable}.enabled = False":
                nodes.append(AssignStmt(target=f"{variable}.enabled", value=False, meta=item_meta))
                i += 1
                continue
            if " = " in line:
                lhs, _, rhs = line.partition(" = ")
                nodes.append(AssignStmt(target=lhs, value=RawExpr(rhs), meta=item_meta))
            else:
                nodes.append(CallStmt(callee=line, meta=item_meta))
            i += 1
        nodes.append(
            CallStmt(
                callee="study.field_drives.add",
                args=(RawExpr(variable),),
                meta=item_meta,
            )
        )
    return nodes


def emit_antennas_fields(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for antenna port modes, solves, drives, masks, and excitation analysis."""
    source_root = Path(".")
    source_preparation_assets = None
    reserved_names: set[str] = set()
    used_stage_actions: list[Mapping[str, object]] = []

    if isinstance(doc_or_payload, AuthoringDoc):
        ant = doc_or_payload.antennas
        port_modes = list(ant.get("port_modes") or [])
        field_solve_stages = list(ant.get("field_solve_stages") or [])
        target_projections = list(ant.get("target_projections") or [])
        solved_drives = list(ant.get("solved_drives") or [])
        spectrum_requests = list(ant.get("spectrum_requests") or [])
        field_drives = list(ant.get("field_drives") or [])
        mask_field_drives = list(ant.get("mask_field_drives") or [])
        excitation_analysis = list(ant.get("excitation_analysis") or [])
        used_stage_actions = [s for s in doc_or_payload.stages if isinstance(s, Mapping)]
    else:
        payload = _normalize_mapping(doc_or_payload)
        raw_root = payload.get("source_root")
        if isinstance(raw_root, (str, Path)) and str(raw_root).strip():
            source_root = Path(raw_root)
        source_preparation_assets = payload.get("source_preparation_assets")
        ant = (
            payload["antennas"]
            if isinstance(payload.get("antennas"), Mapping)
            else payload
        )
        port_modes = list(ant.get("port_modes") or ant.get("antenna_port_modes") or [])
        field_solve_stages = list(
            ant.get("field_solve_stages") or ant.get("antenna_field_solve_stages") or []
        )
        target_projections = list(
            ant.get("target_projections") or ant.get("antenna_target_projections") or []
        )
        solved_drives = list(ant.get("solved_drives") or ant.get("solved_antenna_drives") or [])
        spectrum_requests = list(
            ant.get("spectrum_requests") or ant.get("antenna_spectrum_requests") or []
        )
        field_drives = list(ant.get("field_drives") or [])
        mask_field_drives = list(ant.get("mask_field_drives") or [])
        raw_ex = ant.get("excitation_analysis")
        if isinstance(raw_ex, Mapping):
            excitation_analysis = [dict(raw_ex)]
        elif isinstance(raw_ex, Sequence) and not isinstance(raw_ex, (str, bytes)):
            excitation_analysis = [dict(item) for item in raw_ex if isinstance(item, Mapping)]
        else:
            excitation_analysis = []
        raw_actions = payload.get("stage_actions")
        if isinstance(raw_actions, Sequence) and not isinstance(raw_actions, (str, bytes)):
            used_stage_actions = [a for a in raw_actions if isinstance(a, Mapping)]

    statements: list[StatementNode] = []
    root = "study" if surface == "study" else "fm"

    if port_modes:
        if surface != "study":
            raise ValueError("antenna port modes require the study API surface")
        statements.append(
            CommentBanner(
                text="Antenna port modes",
                blank_before=True,
                meta=StatementMeta(domain="antennas_fields", field_path="antenna_port_modes", surface=surface),
            )
        )
        for mode in port_modes:
            line = _render_antenna_port_mode_payload_line(mode)
            prefix = "study.add_antenna_port_mode(port_mode="
            expr_src = line[len(prefix) : -1]
            statements.append(
                CallStmt(
                    callee="study.add_antenna_port_mode",
                    kwargs=(("port_mode", RawExpr(expr_src)),),
                    meta=StatementMeta(
                        domain="antennas_fields",
                        entity_id=str(mode.get("id") or "") or None if isinstance(mode, Mapping) else None,
                        field_path="antenna_port_modes",
                        surface=surface,
                    ),
                )
            )

    if field_drives:
        statements.append(
            CommentBanner(
                text="Regional field drives",
                blank_before=True,
                meta=StatementMeta(domain="antennas_fields", field_path="field_drives", surface=surface),
            )
        )
        callee = "study.field_drives.add" if surface == "study" else "fm.field_drive"
        for drive in field_drives:
            if not isinstance(drive, Mapping):
                raise ValueError("each field_drives entry must be an object")
            expr_src = _render_regional_field_drive_payload_expr(dict(drive))
            statements.append(
                CallStmt(
                    callee=callee,
                    args=(RawExpr(expr_src),),
                    meta=StatementMeta(
                        domain="antennas_fields",
                        entity_id=str(drive.get("id") or "") or None,
                        field_path="field_drives",
                        surface=surface,
                    ),
                )
            )

    if mask_field_drives:
        statements.extend(
            _emit_mask_drive_statements(
                mask_field_drives,
                source_root=source_root,
                surface=surface,
                reserved_names=reserved_names,
            )
        )

    if excitation_analysis:
        statements.append(
            CommentBanner(
                text="Excitation analysis",
                blank_before=True,
                meta=StatementMeta(domain="antennas_fields", field_path="excitation_analysis", surface=surface),
            )
        )
        for item in excitation_analysis:
            if not isinstance(item, Mapping):
                continue
            axis = item.get("propagation_axis")
            propagation_axis = list(axis) if isinstance(axis, (list, tuple)) and len(axis) == 3 else [1.0, 0.0, 0.0]
            ex_kwargs: list[tuple[str, object]] = [
                ("source", str(item.get("source") or "antenna")),
                ("method", str(item.get("method") or "source_k_profile")),
                ("propagation_axis", propagation_axis),
                ("samples", int(item.get("samples", 256))),
            ]
            if item.get("k_max_rad_per_m") is not None:
                ex_kwargs.append(("k_max_rad_per_m", float(item["k_max_rad_per_m"])))
            statements.append(
                CallStmt(
                    callee=f"{root}.spin_wave_excitation",
                    kwargs=tuple(ex_kwargs),
                    meta=StatementMeta(
                        domain="antennas_fields",
                        entity_id=str(item.get("source") or "") or None,
                        field_path="excitation_analysis",
                        surface=surface,
                    ),
                )
            )

    inventory = {
        "antenna_field_solve_stages": field_solve_stages,
        "antenna_target_projections": target_projections,
        "solved_antenna_drives": solved_drives,
        "antenna_spectrum_requests": spectrum_requests,
    }
    if any(inventory.values()):
        if surface != "study":
            raise ValueError("antenna inventory declarations require the study API surface")
        used = {collection: set() for collection in _ANTENNA_SCENE_COLLECTIONS[1:]}
        for action in used_stage_actions:
            kind = action.get("kind")
            bindings = {
                "antenna_field_solve": (("antenna_field_solve_stages", "definition"),),
                "antenna_source_spectrum": (("antenna_spectrum_requests", "request"),),
                "add_solved_antenna_drive": (
                    ("solved_antenna_drives", "drive"),
                    ("antenna_target_projections", "projection"),
                ),
            }.get(kind, ())
            for collection, fld in bindings:
                pl = action.get(fld)
                if isinstance(pl, Mapping) and pl.get("id"):
                    used[collection].add(pl.get("id"))
                elif isinstance(action.get("stage_id"), str):
                    used[collection].add(action.get("stage_id"))
        decl_spec = (
            ("antenna_field_solve_stages", "declare_antenna_field_solve", "definition", _render_antenna_field_solve_definition_expr),
            ("antenna_target_projections", "declare_antenna_target_projection", "projection", _render_antenna_projection_expr),
            ("solved_antenna_drives", "declare_solved_antenna_drive", "drive", _render_solved_antenna_drive_expr),
            ("antenna_spectrum_requests", "declare_antenna_spectrum_request", "request", _render_antenna_spectrum_request_expr),
        )
        for collection, method, parameter, renderer_fn in decl_spec:
            for entry in inventory[collection]:
                if not isinstance(entry, Mapping):
                    raise ValueError(f"{collection} declarations must be objects")
                entry_id = entry.get("id")
                if entry_id in used[collection]:
                    continue
                if collection == "antenna_field_solve_stages":
                    expr_src = renderer_fn(dict(entry), source_preparation_assets=source_preparation_assets)
                else:
                    expr_src = renderer_fn(dict(entry))
                statements.append(
                    CallStmt(
                        callee=f"study.{method}",
                        kwargs=((parameter, RawExpr(expr_src)),),
                        meta=StatementMeta(
                            domain="antennas_fields",
                            entity_id=str(entry_id) if entry_id else None,
                            field_path=collection,
                            surface=surface,
                        ),
                    )
                )

    return statements


register_domain_emitter("antennas_fields", emit_antennas_fields)

__all__ = sorted([
    "emit_antennas_fields",
    "_ANTENNA_SCENE_COLLECTIONS",
    "_render_antenna_inventory_declarations",
    "_render_field_target_expr",
    "_render_source_cut_normalization",
    "_render_antenna_port_mode_payload_line",
    "_render_antenna_port_modes",
    "_render_field_target_payload_expr",
    "_source_preparation_capture_records",
    "_source_preparation_from_capture",
    "_render_antenna_field_solve_definition_expr",
    "_render_antenna_solution_ref_expr",
    "_render_antenna_spectrum_request_expr",
    "_render_antenna_projection_expr",
    "_render_solved_antenna_drive_expr",
    "_render_spatial_profile_expr",
    "_render_drive_activation_expr",
    "_render_regional_field_drive_expr",
    "_render_regional_field_drive_payload_expr",
    "_render_field_profile_payload_expr",
    "_render_field_drives",
    "_MASK_MATH_NAMES",
    "_mask_field_drive_payloads",
    "_canonical_function_ir",
    "_library_call_reproduces",
    "_library_call_runs",
    "_mask_library_imports",
    "_mask_functions",
    "_field_expr_as_python",
    "_mask_math_names",
    "_render_mask_function_def",
    "_render_mask_function_call",
    "_render_vector_mask_expr",
    "_render_mask_activation_expr",
    "_mask_parameter_updates",
    "_MaskAntennaRenderer",
    "_render_add_mask_field_drive_lines",
    "_render_update_mask_field_drive_line",
    "_render_mask_field_drives",
    "_render_excitation_analysis",
    "_render_drive_expr",
    "_render_time_dependence_expr",
    "_render_antenna_expr",
    "_render_antenna_override",
    "_render_drive_override",
    "_render_waveform_override",
    "_render_excitation_analysis_override",
    "_render_antenna_transform_kwarg",
    "_render_antenna_layout_expr"
])
