from __future__ import annotations

import copy
import math
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

from fullmag.runtime.execution_intent import validate_execution_intent_fields
from fullmag.runtime.material_assets import (
    canonical_material_assets,
    material_assets_from_scene,
    reconcile_material_assets,
    restore_inactive_material_dmi,
)
from fullmag.runtime.thermal_noise_authoring import canonical_thermal_noise
from fullmag.runtime.imported_geometry_assets import imported_geometry_source_asset_fields
from fullmag.model.geometry import RigidTransform
from fullmag.model.discretization import (
    validate_fem_geometry_order,
    validate_fem_magnetization_order,
    validate_fem_p2_formulation,
)
from fullmag.model.study import _MAX_FEM_EIGEN_SOLVER_ITERATIONS
from fullmag.model.compute_resources import ComputeResources
from fullmag.model.output_storage import OutputStorage
from fullmag.model.execution_profile import ExecutionProfile, ExecutionRequestLayer, _parallel_execution_lane
from fullmag.runtime.fem_demag_accuracy import validate_fem_demag_accuracy_contract
from fullmag.runtime.output_storage_lowering import (
    configure_scene_stage_autosaves,
    configure_study_pipeline_autosaves,
)
from fullmag.model.current_transport import (
    ExternalLeadCurrentSource,
    ExternalLeadPreparation,
    TerminalLeadExtension,
    _CURRENT_SOURCE_MAX_ITEMS,
    CurrentSourceInterfacePair,
    CurrentSourceOuterTerminal,
    CurrentSourceTerminalObservation,
    CurrentSourceDrive,
    ConservativeCurrentBoundaryFace,
    ConservativeCurrentClosedGeometry,
    ConservativeCurrentExternalLead,
    ConservativeCurrentIdentity,
    ConservativeCurrentLeadInterfacePair,
    ConservativeCurrentPins,
    ConservativeCurrentSourceCut,
    ConservativeCurrentSourceCutFacePair,
    ConservativeCurrentView,
    ImpressedPotentialJump,
    ChargeInsulating,
    ChargePotentialGauge,
    ChargeSolverPolicy,
    ChargeTransportMaterial,
    ChargeTransportMaterialAssignment,
    CurrentTransport,
    NormalCurrentElectrode,
    EquipotentialCurrentTerminal,
    StructuredCurrentClosure,
    StructuredCurrentSourceCut,
    StructuredCutPlane,
    VoltageElectrode,
)
from fullmag.model.energy import (
    Constant as OerstedConstant,
    OerstedCylinder,
    OerstedField,
    PiecewiseLinear as OerstedPiecewiseLinear,
    Pulse as OerstedPulse,
    RotatedInterfacialDMI,
    SincPulse as OerstedSincPulse,
    Sinusoidal as OerstedSinusoidal,
)
from fullmag.model.spin_torque import (
    ConstantEnvelope,
    PiecewiseLinearEnvelope,
    PrescribedSpinOrbitTorque,
    PulseEnvelope,
    RegionRef,
    SignedScalarDrive,
    SincEnvelope,
    SinusoidalEnvelope,
    SlonczewskiSTT,
    TimeExpression,
    TabulatedEnvelope,
    TimeEnvelopePoint,
    VectorCurrentDrive,
    ZhangLiSTT,
)
from fullmag.model.spin_transport import (
    DriftDiffusionSpinTorque as CanonicalDriftDiffusionSpinTorque,
    SurfaceRef,
)
from fullmag.model.problem import FdmPbc, ParallelExecutionPolicy
from fullmag.runtime.script_builder.authoring_doc import (
    INTERACTION_ORDER as _INTERACTION_ORDER,
    canonical_material_constitutive_hint,
    decode_conservative_current_source as _decode_conservative_current_source,
    decode_external_lead_preparation as _decode_external_lead_preparation,
    default_interaction_params as _default_interaction_params,
    ensure_physics_stack as _ensure_physics_stack,
    frequency_workspace_bytes,
    normalize_axis3 as _normalize_axis3,
    normalize_interaction_entry as _normalize_interaction_entry,
    normalize_unit_axis3 as _normalize_unit_axis3,
    scene_pbc_from_ir as _scene_pbc_from_ir,
    scene_pbc_to_ir as _scene_pbc_to_ir,
    validate_dmi_scope_exclusivity as _validate_dmi_scope_exclusivity,
    validate_fem_domain_mesh_reference,
    validate_physics_stack_compatibility,
    validate_rotated_dmi_exchange_requirement as _validate_rotated_dmi_exchange_requirement,
    validated_rotated_dmi_object_ids as _validated_rotated_dmi_object_ids,
)


_SCENE_CURRENT_MODULE_FIELDS = frozenset(
    {
        "kind",
        "name",
        "solver",
        "air_box_factor",
        "antenna_kind",
        "antenna_params",
        "drive",
    }
)
_SCENE_CURRENT_DRIVE_FIELDS = frozenset(
    {"current_a", "frequency_hz", "phase_rad", "waveform"}
)
_SCENE_EXCITATION_ANALYSIS_FIELDS = frozenset(
    {"source", "method", "propagation_axis", "k_max_rad_per_m", "samples"}
)
_CURRENT_TRANSPORT_FIELDS = frozenset(
    {
        "kind",
        "name",
        "model",
        "current_density",
        "solve_region",
        "conductivity_s_per_m",
        "coupling",
        "domain",
        "materials",
        "boundaries",
        "gauge",
        "solver",
        "time_envelope",
        "conservative_current_view",
        "conservative_current_source",
        "external_lead_preparation",
        "structured_current_closure",
    }
)


def _fem_order_fields(source: Mapping[str, object]) -> dict[str, int | str]:
    result: dict[str, int | str] = {}
    if (value := source.get("fem_magnetization_order")) is not None:
        result["fem_magnetization_order"] = validate_fem_magnetization_order(value)
    if (value := source.get("fem_p2_formulation")) is not None:
        result["fem_p2_formulation"] = validate_fem_p2_formulation(value)
    if (geometry := source.get("fem_geometry_order")) is not None:
        result["fem_geometry_order"] = validate_fem_geometry_order(geometry)
    return result


def _material_id(name: str) -> str:
    return f"mat:{name}"


def _magnetization_id(name: str) -> str:
    return f"mag:{name}"


def _zero_vec3() -> list[float]:
    return [0.0, 0.0, 0.0]


def _one_vec3() -> list[float]:
    return [1.0, 1.0, 1.0]


def _identity_quat() -> list[float]:
    return [0.0, 0.0, 0.0, 1.0]


def _default_mapping() -> dict[str, object]:
    return {
        "space": "object",
        "projection": "object_local",
        "clamp_mode": "none",
    }


def _default_texture_transform() -> dict[str, object]:
    return {
        "translation": _zero_vec3(),
        "rotation_quat": _identity_quat(),
        "scale": _one_vec3(),
        "pivot": _zero_vec3(),
        "rotate_vectors": True,
    }


def _copy_present_collection(
    source: dict[str, Any],
    destination: dict[str, Any],
    key: str,
) -> None:
    if key not in source:
        return
    value = source[key]
    if not isinstance(value, list):
        raise ValueError(f"{key} must be a list when present")
    destination[key] = list(value)


def _mapping(value: object, context: str) -> dict[str, object]:
    if not isinstance(value, Mapping):
        raise ValueError(f"{context} must be an object")
    return dict(value)


def _execution_profile_fields(
    source: Mapping[str, object],
    context: str,
) -> dict[str, object]:
    has_profile = "execution_profile" in source
    raw_layers = source.get("execution_layers", [])
    if not isinstance(raw_layers, list):
        raise ValueError(f"{context}.execution_layers must be a list")
    if not has_profile:
        if raw_layers:
            raise ValueError(f"{context}.execution_layers requires execution_profile")
        return {}

    profile = ExecutionProfile.from_ir(source["execution_profile"])
    layers = [ExecutionRequestLayer.from_ir(layer) for layer in raw_layers]
    result: dict[str, object] = {"execution_profile": profile.to_ir()}
    if layers:
        result["execution_layers"] = [layer.to_ir() for layer in layers]
    return result


def _compute_resources_fields(
    source: Mapping[str, object],
    context: str,
) -> dict[str, object]:
    if "compute_resources" not in source:
        return {}
    if not isinstance(source["compute_resources"], Mapping):
        raise ValueError(f"{context}.compute_resources must be an object")
    resources = ComputeResources.from_ir(source["compute_resources"])
    return {"compute_resources": resources.to_ir()}


def _reject_unknown_fields(
    entry: Mapping[str, object], supported_fields: frozenset[str], context: str
) -> None:
    unknown_fields = set(entry) - supported_fields
    if unknown_fields:
        names = ", ".join(sorted(str(name) for name in unknown_fields))
        raise ValueError(f"{context} has unsupported fields: {names}")


def _finite_number(value: object, context: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{context} must be a finite number")
    result = float(value)
    if not math.isfinite(result):
        raise ValueError(f"{context} must be a finite number")
    return result


def _positive_integer(value: object, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
        raise ValueError(f"{context} must be a positive integer")
    return value


def _vec3(value: object, context: str, *, nonzero: bool = False) -> tuple[float, float, float]:
    if isinstance(value, (str, bytes)) or not isinstance(value, Sequence) or len(value) != 3:
        raise ValueError(f"{context} must be a three-component vector")
    result = tuple(_finite_number(component, f"{context}[{index}]") for index, component in enumerate(value))
    if nonzero and math.hypot(*result) <= 1e-12:
        raise ValueError(f"{context} must be nonzero")
    return result  # type: ignore[return-value]


def _nonempty_string(value: object, context: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{context} must be a non-empty string")
    return value.strip()


def _region_ref(value: object, context: str) -> RegionRef:
    entry = _mapping(value, context)
    _reject_unknown_fields(entry, frozenset({"object_id", "region_id"}), context)
    object_id = _nonempty_string(entry.get("object_id"), f"{context}.object_id")
    region_id = entry.get("region_id")
    if region_id is not None:
        region_id = _nonempty_string(region_id, f"{context}.region_id")
    return RegionRef(object_id, region_id)


def _decode_current_transport(value: object) -> CurrentTransport:
    entry = _mapping(value, "current_transport")
    if entry.get("kind") != "current_transport":
        raise ValueError(f"unsupported current transport kind {entry.get('kind')!r}")
    _reject_unknown_fields(entry, _CURRENT_TRANSPORT_FIELDS, "current_transport")
    current_density = entry.get("current_density")
    domain_value = entry.get("domain", [])
    materials_value = entry.get("materials", [])
    boundaries_value = entry.get("boundaries", [])
    if not isinstance(domain_value, list):
        raise ValueError("current_transport.domain must be a list")
    if not isinstance(materials_value, list):
        raise ValueError("current_transport.materials must be a list")
    if not isinstance(boundaries_value, list):
        raise ValueError("current_transport.boundaries must be a list")
    domain = [
        _region_ref(region, f"current_transport.domain[{index}]")
        for index, region in enumerate(domain_value)
    ]
    materials: list[ChargeTransportMaterialAssignment] = []
    for index, raw_assignment in enumerate(materials_value):
        assignment_context = f"current_transport.materials[{index}]"
        assignment = _mapping(raw_assignment, assignment_context)
        _reject_unknown_fields(
            assignment, frozenset({"region", "material"}), assignment_context
        )
        material_context = f"{assignment_context}.material"
        material = _mapping(
            assignment.get("material"),
            material_context,
        )
        _reject_unknown_fields(
            material,
            frozenset(
                {
                    "sigma_Spm",
                    "sigma_parallel_Spm",
                    "sigma_perpendicular_Spm",
                    "sigma_AHE_Spm",
                }
            ),
            material_context,
        )
        materials.append(
            ChargeTransportMaterialAssignment(
                _region_ref(
                    assignment.get("region"),
                    f"current_transport.materials[{index}].region",
                ),
                ChargeTransportMaterial(
                    _finite_number(
                        material.get("sigma_Spm"),
                        f"current_transport.materials[{index}].material.sigma_Spm",
                    ),
                    sigma_parallel_Spm=(
                        _finite_number(
                            material.get("sigma_parallel_Spm"),
                            f"current_transport.materials[{index}].material.sigma_parallel_Spm",
                        )
                        if material.get("sigma_parallel_Spm") is not None
                        else None
                    ),
                    sigma_perpendicular_Spm=(
                        _finite_number(
                            material.get("sigma_perpendicular_Spm"),
                            f"current_transport.materials[{index}].material.sigma_perpendicular_Spm",
                        )
                        if material.get("sigma_perpendicular_Spm") is not None
                        else None
                    ),
                    sigma_AHE_Spm=(
                        _finite_number(
                            material.get("sigma_AHE_Spm"),
                            f"current_transport.materials[{index}].material.sigma_AHE_Spm",
                        )
                        if material.get("sigma_AHE_Spm") is not None
                        else None
                    ),
                ),
            )
        )

    boundaries = []
    for index, raw_boundary in enumerate(boundaries_value):
        boundary_context = f"current_transport.boundaries[{index}]"
        boundary = _mapping(raw_boundary, boundary_context)
        surfaces_value = boundary.get("surfaces")
        if not isinstance(surfaces_value, list):
            raise ValueError(f"{boundary_context}.surfaces must be a list")
        surfaces = []
        for surface_index, raw_surface in enumerate(surfaces_value):
            surface_context = f"{boundary_context}.surfaces[{surface_index}]"
            surface = _mapping(
                raw_surface,
                surface_context,
            )
            _reject_unknown_fields(
                surface,
                frozenset({"object_id", "surface_id", "orientation"}),
                surface_context,
            )
            surfaces.append(
                SurfaceRef(
                    _nonempty_string(
                        surface.get("object_id"),
                        f"current_transport.boundaries[{index}].surfaces[{surface_index}].object_id",
                    ),
                    _nonempty_string(
                        surface.get("surface_id"),
                        f"current_transport.boundaries[{index}].surfaces[{surface_index}].surface_id",
                    ),
                    _vec3(
                        surface.get("orientation"),
                        f"current_transport.boundaries[{index}].surfaces[{surface_index}].orientation",
                        nonzero=True,
                    ),
                )
            )
        kind = boundary.get("kind")
        boundary_fields = (
            {
                "equipotential_current_terminal": frozenset(
                    {"id", "kind", "surfaces"}
                ),
                "voltage_electrode": frozenset(
                    {"id", "kind", "surfaces", "potential_V"}
                ),
                "normal_current_electrode": frozenset(
                    {"id", "kind", "surfaces", "outward_current_density_Apm2"}
                ),
                "insulating": frozenset({"id", "kind", "surfaces"}),
            }.get(kind)
            if isinstance(kind, str)
            else None
        )
        if boundary_fields is None:
            raise ValueError(f"unsupported charge boundary kind {kind!r}")
        _reject_unknown_fields(boundary, boundary_fields, boundary_context)
        boundary_id = _nonempty_string(boundary.get("id"), f"{boundary_context}.id")
        if kind == "equipotential_current_terminal":
            boundaries.append(EquipotentialCurrentTerminal(boundary_id, surfaces))
        elif kind == "voltage_electrode":
            boundaries.append(
                VoltageElectrode(
                    boundary_id,
                    surfaces,
                    potential_V=_finite_number(
                        boundary.get("potential_V"),
                        f"current_transport.boundaries[{index}].potential_V",
                    ),
                )
            )
        elif kind == "normal_current_electrode":
            boundaries.append(
                NormalCurrentElectrode(
                    boundary_id,
                    surfaces,
                    outward_current_density_Apm2=_finite_number(
                        boundary.get("outward_current_density_Apm2"),
                        f"current_transport.boundaries[{index}].outward_current_density_Apm2",
                    ),
                )
            )
        elif kind == "insulating":
            boundaries.append(ChargeInsulating(boundary_id, surfaces))
        else:
            raise ValueError(f"unsupported charge boundary kind {kind!r}")

    gauge_value = entry.get("gauge")
    solver_value = entry.get("solver")
    solver = None
    if solver_value is not None:
        solver_entry = _mapping(solver_value, "current_transport.solver")
        _reject_unknown_fields(
            solver_entry,
            frozenset(
                {"engine", "linear", "physical_residual_version", "operator_version"}
            ),
            "current_transport.solver",
        )
        linear = _mapping(solver_entry.get("linear"), "current_transport.solver.linear")
        _reject_unknown_fields(
            linear,
            frozenset({"relative_tolerance", "absolute_tolerance", "max_iterations"}),
            "current_transport.solver.linear",
        )
        solver = ChargeSolverPolicy(
            engine=_nonempty_string(solver_entry.get("engine"), "current_transport.solver.engine"),
            relative_tolerance=_finite_number(
                linear.get("relative_tolerance"),
                "current_transport.solver.linear.relative_tolerance",
            ),
            absolute_tolerance=_finite_number(
                linear.get("absolute_tolerance"),
                "current_transport.solver.linear.absolute_tolerance",
            ),
            max_iterations=_positive_integer(
                linear.get("max_iterations"),
                "current_transport.solver.linear.max_iterations",
            ),
            physical_residual_version=_nonempty_string(
                solver_entry.get("physical_residual_version"),
                "current_transport.solver.physical_residual_version",
            ),
            operator_version=_nonempty_string(
                solver_entry.get("operator_version"),
                "current_transport.solver.operator_version",
            ),
        )
    conservative_view_value = entry.get("conservative_current_view")
    structured_closure_value = entry.get("structured_current_closure")
    return CurrentTransport(
        name=_nonempty_string(entry.get("name"), "current_transport.name"),
        model=_nonempty_string(entry.get("model", "prescribed_density"), "current_transport.model"),
        current_density=(
            _vec3(current_density, "current_transport.current_density")
            if current_density is not None
            else None
        ),
        solve_region=(
            _nonempty_string(entry["solve_region"], "current_transport.solve_region")
            if entry.get("solve_region") is not None
            else None
        ),
        conductivity_s_per_m=(
            _finite_number(entry["conductivity_s_per_m"], "current_transport.conductivity_s_per_m")
            if entry.get("conductivity_s_per_m") is not None
            else None
        ),
        coupling=_nonempty_string(
            entry.get("coupling", "one_way"), "current_transport.coupling"
        ),
        domain=domain,
        materials=materials,
        boundaries=boundaries,
        gauge=(
            ChargePotentialGauge(
                _nonempty_string(gauge_value, "current_transport.gauge")
            )
            if gauge_value is not None
            else None
        ),
        solver=solver,
        time_envelope=(
            _decode_sot_envelope(
                entry["time_envelope"], context="current_transport.time_envelope"
            )
            if entry.get("time_envelope") is not None
            else None
        ),
        conservative_current_view=(
            _decode_conservative_current_view(conservative_view_value)
            if conservative_view_value is not None
            else None
        ),
        conservative_current_source=(
            _decode_conservative_current_source(entry["conservative_current_source"])
            if entry.get("conservative_current_source") is not None
            else None
        ),
        external_lead_preparation=(
            _decode_external_lead_preparation(entry["external_lead_preparation"])
            if entry.get("external_lead_preparation") is not None
            else None
        ),
        structured_current_closure=(
            _decode_structured_current_closure(structured_closure_value)
            if structured_closure_value is not None
            else None
        ),
    )


def _decode_structured_current_closure(value: object) -> StructuredCurrentClosure:
    entry = _mapping(value, "current_transport.structured_current_closure")
    root_context = "current_transport.structured_current_closure"
    _reject_unknown_fields(
        entry,
        frozenset({"schema_version", "closure_id", "kind", "source_cuts"}),
        root_context,
    )
    cuts_value = entry.get("source_cuts")
    if not isinstance(cuts_value, list):
        raise ValueError(f"{root_context}.source_cuts must be a list")
    cuts: list[StructuredCurrentSourceCut] = []
    for index, raw_cut in enumerate(cuts_value):
        context = f"{root_context}.source_cuts[{index}]"
        cut = _mapping(raw_cut, context)
        _reject_unknown_fields(
            cut,
            frozenset({"source_cut_id", "circuit_id", "region", "plane", "drive"}),
            context,
        )
        plane_context = f"{context}.plane"
        plane = _mapping(cut.get("plane"), plane_context)
        _reject_unknown_fields(
            plane, frozenset({"axis", "offset_m", "normal", "coordinate_frame"}), plane_context
        )
        drive_context = f"{context}.drive"
        drive = _mapping(cut.get("drive"), drive_context)
        _reject_unknown_fields(
            drive,
            frozenset({"schema_version", "kind", "drive_id", "potential_jump_V"}),
            drive_context,
        )
        if drive.get("kind") != "impressed_potential_jump":
            raise ValueError(f"{drive_context}.kind must be 'impressed_potential_jump'")
        cuts.append(
            StructuredCurrentSourceCut(
                source_cut_id=_nonempty_string(
                    cut.get("source_cut_id"), f"{context}.source_cut_id"
                ),
                circuit_id=_nonempty_string(
                    cut.get("circuit_id"), f"{context}.circuit_id"
                ),
                region=_region_ref(cut.get("region"), f"{context}.region"),
                plane=StructuredCutPlane(
                    coordinate_frame=plane.get("coordinate_frame", "world"),
                    axis=_nonempty_string(plane.get("axis"), f"{context}.plane.axis"),
                    offset_m=_finite_number(
                        plane.get("offset_m"), f"{context}.plane.offset_m"
                    ),
                    normal=_nonempty_string(
                        plane.get("normal"), f"{context}.plane.normal"
                    ),
                ),
                drive=ImpressedPotentialJump(
                    drive_id=_nonempty_string(
                        drive.get("drive_id"), f"{drive_context}.drive_id"
                    ),
                    potential_jump_V=_finite_number(
                        drive.get("potential_jump_V"),
                        f"{drive_context}.potential_jump_V",
                    ),
                    schema_version=_nonempty_string(
                        drive.get("schema_version"),
                        f"{drive_context}.schema_version",
                    ),
                ),
            )
        )
    return StructuredCurrentClosure(
        closure_id=_nonempty_string(
            entry.get("closure_id"),
            f"{root_context}.closure_id",
        ),
        source_cuts=cuts,
        schema_version=_nonempty_string(
            entry.get("schema_version"),
            f"{root_context}.schema_version",
        ),
        kind=_nonempty_string(
            entry.get("kind"),
            f"{root_context}.kind",
        ),
    )


def _decode_conservative_current_view(value: object) -> ConservativeCurrentView:
    entry = _mapping(value, "current_transport.conservative_current_view")
    root_context = "current_transport.conservative_current_view"
    _reject_unknown_fields(
        entry,
        frozenset(
            {
                "stable_vertex_ids",
                "boundary_faces",
                "identity",
                "pins",
                "closure",
                "algebraic_relative_tolerance",
                "physical_relative_gate",
                "physical_absolute_gate_a",
                "reference_mpi_gather_broadcast",
            }
        ),
        root_context,
    )
    stable_ids = entry.get("stable_vertex_ids")
    if not isinstance(stable_ids, list):
        raise ValueError("current_transport.conservative_current_view.stable_vertex_ids must be a list")

    boundary_value = entry.get("boundary_faces")
    if not isinstance(boundary_value, list):
        raise ValueError("current_transport.conservative_current_view.boundary_faces must be a list")
    boundary_faces = []
    for index, raw_face in enumerate(boundary_value):
        face_context = f"{root_context}.boundary_faces[{index}]"
        face = _mapping(raw_face, face_context)
        _reject_unknown_fields(
            face,
            frozenset({"face_vertex_ids", "role", "circuit_id"}),
            face_context,
        )
        face_ids = face.get("face_vertex_ids")
        if not isinstance(face_ids, list):
            raise ValueError(f"current_transport.conservative_current_view.boundary_faces[{index}].face_vertex_ids must be a list")
        boundary_faces.append(
            ConservativeCurrentBoundaryFace(
                face_ids,
                _nonempty_string(face.get("role"), f"current_transport.conservative_current_view.boundary_faces[{index}].role"),
                circuit_id=(
                    _nonempty_string(face.get("circuit_id"), f"current_transport.conservative_current_view.boundary_faces[{index}].circuit_id")
                    if face.get("circuit_id") is not None
                    else None
                ),
            )
        )

    identity_context = f"{root_context}.identity"
    identity_value = _mapping(entry.get("identity"), identity_context)
    _reject_unknown_fields(
        identity_value,
        frozenset(
            {
                "source_module_id",
                "source_state_revision",
                "source_field_digest",
                "conductivity_digest",
                "mesh_revision",
                "topology_revision",
                "geometry_digest",
                "envelope_revision",
                "envelope_digest",
                "evaluated_envelope_multiplier",
                "evaluation_time_s",
                "stage_identity",
            }
        ),
        identity_context,
    )
    identity = ConservativeCurrentIdentity(
        source_module_id=_nonempty_string(identity_value.get("source_module_id"), "conservative_current_view.identity.source_module_id"),
        source_state_revision=_nonempty_string(identity_value.get("source_state_revision"), "conservative_current_view.identity.source_state_revision"),
        source_field_digest=_nonempty_string(identity_value.get("source_field_digest"), "conservative_current_view.identity.source_field_digest"),
        conductivity_digest=_nonempty_string(identity_value.get("conductivity_digest"), "conservative_current_view.identity.conductivity_digest"),
        mesh_revision=_nonempty_string(identity_value.get("mesh_revision"), "conservative_current_view.identity.mesh_revision"),
        topology_revision=_nonempty_string(identity_value.get("topology_revision"), "conservative_current_view.identity.topology_revision"),
        geometry_digest=_nonempty_string(identity_value.get("geometry_digest"), "conservative_current_view.identity.geometry_digest"),
        envelope_revision=_nonempty_string(identity_value.get("envelope_revision"), "conservative_current_view.identity.envelope_revision"),
        envelope_digest=_nonempty_string(identity_value.get("envelope_digest"), "conservative_current_view.identity.envelope_digest"),
        evaluated_envelope_multiplier=_finite_number(identity_value.get("evaluated_envelope_multiplier"), "conservative_current_view.identity.evaluated_envelope_multiplier"),
        evaluation_time_s=_finite_number(identity_value.get("evaluation_time_s"), "conservative_current_view.identity.evaluation_time_s"),
        stage_identity=_positive_integer(identity_value.get("stage_identity"), "conservative_current_view.identity.stage_identity"),
    )

    pins_context = f"{root_context}.pins"
    pins_value = _mapping(entry.get("pins"), pins_context)
    _reject_unknown_fields(
        pins_value,
        frozenset(
            {
                "required_source_state_revision",
                "required_source_field_digest",
                "required_mesh_revision",
                "required_topology_revision",
            }
        ),
        pins_context,
    )
    pins = ConservativeCurrentPins(
        required_source_state_revision=_nonempty_string(pins_value.get("required_source_state_revision"), "conservative_current_view.pins.required_source_state_revision"),
        required_source_field_digest=_nonempty_string(pins_value.get("required_source_field_digest"), "conservative_current_view.pins.required_source_field_digest"),
        required_mesh_revision=_nonempty_string(pins_value.get("required_mesh_revision"), "conservative_current_view.pins.required_mesh_revision"),
        required_topology_revision=_nonempty_string(pins_value.get("required_topology_revision"), "conservative_current_view.pins.required_topology_revision"),
    )

    closure_context = f"{root_context}.closure"
    closure_value = _mapping(entry.get("closure"), closure_context)
    if closure_value.get("kind") == "external_lead":
        _reject_unknown_fields(
            closure_value,
            frozenset(
                {
                    "kind",
                    "operator_version",
                    "revision",
                    "digest",
                    "drive_id",
                    "outer_electrode_potential_drop_v",
                    "lead_mesh",
                    "lead_conductivity_spm_per_element",
                    "lead_stable_vertex_ids",
                    "interface_pairs",
                    "minus_outer_electrode_face_vertex_ids",
                    "plus_outer_electrode_face_vertex_ids",
                    "lead_conductivity_digest",
                }
            ),
            closure_context,
        )
        lead_mesh = _mapping(
            closure_value.get("lead_mesh"),
            "conservative_current_view.closure.lead_mesh",
        )
        conductivity = closure_value.get("lead_conductivity_spm_per_element")
        stable_lead_ids = closure_value.get("lead_stable_vertex_ids")
        interface_value = closure_value.get("interface_pairs")
        minus_value = closure_value.get("minus_outer_electrode_face_vertex_ids")
        plus_value = closure_value.get("plus_outer_electrode_face_vertex_ids")
        if not isinstance(conductivity, list):
            raise ValueError("external lead conductivity must be a list")
        if not isinstance(stable_lead_ids, list):
            raise ValueError("external lead stable_vertex_ids must be a list")
        if not isinstance(interface_value, list):
            raise ValueError("external lead interface_pairs must be a list")
        if not isinstance(minus_value, list) or not isinstance(plus_value, list):
            raise ValueError("external lead outer electrode faces must be lists")
        interface_pairs = []
        for index, raw_pair in enumerate(interface_value):
            pair = raw_pair if isinstance(raw_pair, list) else None
            if pair is None or len(pair) != 2 or not isinstance(pair[0], list) or not isinstance(pair[1], list):
                raise ValueError(
                    f"external lead interface_pairs[{index}] must contain two face ID lists"
                )
            interface_pairs.append(ConservativeCurrentLeadInterfacePair(pair[0], pair[1]))
        closure = ConservativeCurrentExternalLead(
            operator_version=_nonempty_string(
                closure_value.get("operator_version"),
                "conservative_current_view.closure.operator_version",
            ),
            revision=_nonempty_string(
                closure_value.get("revision"),
                "conservative_current_view.closure.revision",
            ),
            digest=_nonempty_string(
                closure_value.get("digest"),
                "conservative_current_view.closure.digest",
            ),
            drive_id=_nonempty_string(
                closure_value.get("drive_id"),
                "conservative_current_view.closure.drive_id",
            ),
            outer_electrode_potential_drop_v=_finite_number(
                closure_value.get("outer_electrode_potential_drop_v"),
                "conservative_current_view.closure.outer_electrode_potential_drop_v",
            ),
            lead_mesh=lead_mesh,
            lead_conductivity_spm_per_element=conductivity,
            lead_stable_vertex_ids=stable_lead_ids,
            interface_pairs=interface_pairs,
            minus_outer_electrode_face_vertex_ids=minus_value,
            plus_outer_electrode_face_vertex_ids=plus_value,
            lead_conductivity_digest=_nonempty_string(
                closure_value.get("lead_conductivity_digest"),
                "conservative_current_view.closure.lead_conductivity_digest",
            ),
        )
        reference_mpi = entry.get("reference_mpi_gather_broadcast", False)
        if not isinstance(reference_mpi, bool):
            raise ValueError("conservative_current_view.reference_mpi_gather_broadcast must be boolean")
        return ConservativeCurrentView(
            stable_vertex_ids=stable_ids,
            boundary_faces=boundary_faces,
            identity=identity,
            pins=pins,
            closure=closure,
            algebraic_relative_tolerance=_finite_number(entry.get("algebraic_relative_tolerance"), "conservative_current_view.algebraic_relative_tolerance"),
            physical_relative_gate=_finite_number(entry.get("physical_relative_gate"), "conservative_current_view.physical_relative_gate"),
            physical_absolute_gate_a=_finite_number(entry.get("physical_absolute_gate_a"), "conservative_current_view.physical_absolute_gate_a"),
            reference_mpi_gather_broadcast=reference_mpi,
        )
    if closure_value.get("kind") != "closed_geometry":
        raise ValueError(
            "current_transport.conservative_current_view currently supports only closed_geometry closure"
        )
    _reject_unknown_fields(
        closure_value,
        frozenset({"kind", "operator_version", "revision", "digest", "source_cuts"}),
        closure_context,
    )
    source_cuts_value = closure_value.get("source_cuts")
    if not isinstance(source_cuts_value, list):
        raise ValueError("conservative_current_view.closure.source_cuts must be a list")
    source_cuts = []
    for index, raw_cut in enumerate(source_cuts_value):
        cut_context = f"{closure_context}.source_cuts[{index}]"
        cut = _mapping(raw_cut, cut_context)
        _reject_unknown_fields(
            cut,
            frozenset({"id", "translation_m", "potential_drop_v", "face_pairs"}),
            cut_context,
        )
        pairs_value = cut.get("face_pairs")
        if not isinstance(pairs_value, list):
            raise ValueError(f"{cut_context}.face_pairs must be a list")
        pairs = []
        for pair_index, raw_pair in enumerate(pairs_value):
            pair_context = f"{cut_context}.face_pairs[{pair_index}]"
            pair = _mapping(raw_pair, pair_context)
            _reject_unknown_fields(
                pair,
                frozenset({"minus_face_vertex_ids", "plus_face_vertex_ids"}),
                pair_context,
            )
            minus = pair.get("minus_face_vertex_ids")
            plus = pair.get("plus_face_vertex_ids")
            if not isinstance(minus, list) or not isinstance(plus, list):
                raise ValueError("source-cut face-pair vertex IDs must be lists")
            pairs.append(ConservativeCurrentSourceCutFacePair(minus, plus))
        source_cuts.append(
            ConservativeCurrentSourceCut(
                _nonempty_string(cut.get("id"), f"conservative_current_view.closure.source_cuts[{index}].id"),
                _vec3(cut.get("translation_m"), f"conservative_current_view.closure.source_cuts[{index}].translation_m"),
                _finite_number(cut.get("potential_drop_v"), f"conservative_current_view.closure.source_cuts[{index}].potential_drop_v"),
                pairs,
                closure_operator_version=closure_value.get("operator_version", "fem_closed_current_geometry.v1"),
            )
        )
    closure = ConservativeCurrentClosedGeometry(
        _nonempty_string(closure_value.get("operator_version"), "conservative_current_view.closure.operator_version"),
        _nonempty_string(closure_value.get("revision"), "conservative_current_view.closure.revision"),
        _nonempty_string(closure_value.get("digest"), "conservative_current_view.closure.digest"),
        source_cuts,
    )
    reference_mpi = entry.get("reference_mpi_gather_broadcast", False)
    if not isinstance(reference_mpi, bool):
        raise ValueError("conservative_current_view.reference_mpi_gather_broadcast must be boolean")
    return ConservativeCurrentView(
        stable_vertex_ids=stable_ids,
        boundary_faces=boundary_faces,
        identity=identity,
        pins=pins,
        closure=closure,
        algebraic_relative_tolerance=_finite_number(entry.get("algebraic_relative_tolerance"), "conservative_current_view.algebraic_relative_tolerance"),
        physical_relative_gate=_finite_number(entry.get("physical_relative_gate"), "conservative_current_view.physical_relative_gate"),
        physical_absolute_gate_a=_finite_number(entry.get("physical_absolute_gate_a"), "conservative_current_view.physical_absolute_gate_a"),
        reference_mpi_gather_broadcast=reference_mpi,
    )


def _decode_sot_envelope(
    value: object, *, context: str = "prescribed_sot.drive.envelope"
) -> object:
    entry = _mapping(value, context)
    kind = entry.get("kind")
    if kind == "constant":
        _reject_unknown_fields(entry, frozenset({"kind", "value"}), context)
        return ConstantEnvelope(_finite_number(entry.get("value"), f"{context}.value"))
    if kind == "sinusoidal":
        _reject_unknown_fields(
            entry,
            frozenset({"kind", "amplitude", "frequency_hz", "phase_rad", "offset"}),
            context,
        )
        return SinusoidalEnvelope(
            _finite_number(entry.get("amplitude"), f"{context}.amplitude"),
            _finite_number(entry.get("frequency_hz"), f"{context}.frequency_hz"),
            phase_rad=_finite_number(entry.get("phase_rad"), f"{context}.phase_rad"),
            offset=_finite_number(entry.get("offset"), f"{context}.offset"),
        )
    if kind == "pulse":
        _reject_unknown_fields(
            entry, frozenset({"kind", "amplitude", "t_on_s", "t_off_s"}), context
        )
        return PulseEnvelope(
            _finite_number(entry.get("amplitude"), f"{context}.amplitude"),
            _finite_number(entry.get("t_on_s"), f"{context}.t_on_s"),
            _finite_number(entry.get("t_off_s"), f"{context}.t_off_s"),
        )
    if kind == "piecewise_linear":
        _reject_unknown_fields(entry, frozenset({"kind", "points"}), context)
        points = entry.get("points")
        if not isinstance(points, list):
            raise ValueError(f"{context}.points must be a list")
        decoded_points = []
        for index, point in enumerate(points):
            point_context = f"{context}.points[{index}]"
            point_entry = _mapping(point, point_context)
            _reject_unknown_fields(
                point_entry, frozenset({"time_s", "value"}), point_context
            )
            decoded_points.append(
                TimeEnvelopePoint(
                    _finite_number(point_entry.get("time_s"), f"{point_context}.time_s"),
                    _finite_number(point_entry.get("value"), f"{point_context}.value"),
                )
            )
        return PiecewiseLinearEnvelope(decoded_points)
    if kind == "sinc":
        _reject_unknown_fields(
            entry,
            frozenset({"kind", "amplitude", "center_s", "bandwidth_hz", "offset"}),
            context,
        )
        return SincEnvelope(
            _finite_number(entry.get("amplitude"), f"{context}.amplitude"),
            center_s=_finite_number(entry.get("center_s"), f"{context}.center_s"),
            bandwidth_hz=_finite_number(entry.get("bandwidth_hz"), f"{context}.bandwidth_hz"),
            offset=_finite_number(entry.get("offset"), f"{context}.offset"),
        )
    if kind == "tabulated":
        _reject_unknown_fields(
            entry,
            frozenset(
                {"kind", "artifact_ref", "interpolation", "extrapolation", "bandwidth_hz"}
            ),
            context,
        )
        bandwidth = entry.get("bandwidth_hz")
        return TabulatedEnvelope(
            _nonempty_string(entry.get("artifact_ref"), f"{context}.artifact_ref"),
            interpolation=_nonempty_string(entry.get("interpolation"), f"{context}.interpolation"),
            extrapolation=_nonempty_string(entry.get("extrapolation"), f"{context}.extrapolation"),
            bandwidth_hz=(
                _finite_number(bandwidth, f"{context}.bandwidth_hz") if bandwidth is not None else None
            ),
        )
    raise ValueError(f"unsupported prescribed SOT envelope kind {kind!r}")


def _decode_prescribed_sot(entry: dict[str, object]) -> PrescribedSpinOrbitTorque:
    if entry.get("schema_version") != "prescribed_sot.v1":
        raise ValueError("unsupported prescribed SOT schema_version")
    formula = entry.get("formula_version")
    module_id = _nonempty_string(entry.get("id"), "prescribed_sot.id")
    drive = _mapping(entry.get("drive"), "prescribed_sot.drive")
    if formula == "prescribed_sot.legacy_fullmag.v0":
        prefix = "legacy_prescribed_sot_"
        if not module_id.startswith(prefix) or not module_id[len(prefix):].isdigit():
            raise ValueError("legacy prescribed SOT id must encode module_index")
        kind = drive.get("kind")
        kwargs: dict[str, object] = {}
        if kind == "legacy_scalar_magnitude":
            kwargs["raw_charge_current_density_Apm2"] = _finite_number(
                drive.get("raw_charge_current_density_Apm2"), "prescribed_sot.drive.raw_charge_current_density_Apm2"
            )
        elif kind == "legacy_current_source_norm":
            kwargs["current_source_id"] = _nonempty_string(
                drive.get("current_source_id"), "prescribed_sot.drive.current_source_id"
            )
        else:
            raise ValueError(f"unsupported legacy prescribed SOT drive kind {kind!r}")
        return PrescribedSpinOrbitTorque.from_legacy_v0(
            module_index=int(module_id[len(prefix):]),
            target=None,
            raw_spin_polarization=_vec3(entry.get("raw_spin_polarization"), "prescribed_sot.raw_spin_polarization"),
            xi_dl=_finite_number(entry.get("xi_dl"), "prescribed_sot.xi_dl"),
            xi_fl=_finite_number(entry.get("xi_fl"), "prescribed_sot.xi_fl"),
            free_layer_thickness_m=_finite_number(entry.get("free_layer_thickness_m"), "prescribed_sot.free_layer_thickness_m"),
            compatibility_origin=_mapping(entry.get("compatibility_origin"), "prescribed_sot.compatibility_origin"),
            **kwargs,  # type: ignore[arg-type]
        )
    if formula != "prescribed_sot.fullmag.v1":
        raise ValueError(f"unsupported prescribed SOT formula_version {formula!r}")
    drive_kind = drive.get("kind")
    if drive_kind == "signed_scalar":
        envelope = drive.get("envelope")
        decoded_drive = SignedScalarDrive(
            _finite_number(drive.get("current_density_Apm2"), "prescribed_sot.drive.current_density_Apm2"),
            _vec3(drive.get("sigma_hat"), "prescribed_sot.drive.sigma_hat", nonzero=True),
            _decode_sot_envelope(envelope) if envelope is not None else None,  # type: ignore[arg-type]
        )
    elif drive_kind == "vector_current_source":
        decoded_drive = VectorCurrentDrive(
            _nonempty_string(drive.get("current_source_id"), "prescribed_sot.drive.current_source_id"),
            _vec3(drive.get("drive_direction"), "prescribed_sot.drive.drive_direction", nonzero=True),
            _vec3(drive.get("interface_normal"), "prescribed_sot.drive.interface_normal", nonzero=True),
        )
    else:
        raise ValueError(f"unsupported prescribed SOT drive kind {drive_kind!r}")
    return PrescribedSpinOrbitTorque(
        module_id,
        _region_ref(entry.get("target"), "prescribed_sot.target"),
        decoded_drive,
        xi_dl=_finite_number(entry.get("xi_dl"), "prescribed_sot.xi_dl"),
        xi_fl=_finite_number(entry.get("xi_fl"), "prescribed_sot.xi_fl"),
        free_layer_thickness_m=_finite_number(entry.get("free_layer_thickness_m"), "prescribed_sot.free_layer_thickness_m"),
    )


def _decode_spin_torque(value: object) -> object:
    entry = _mapping(value, "spin_torque")
    kind = entry.get("kind")
    if kind == "drift_diffusion_spin_torque":
        if entry.get("schema_version") != "drift_diffusion_spin_torque.v1":
            raise ValueError("unsupported drift-diffusion spin-torque schema_version")
        if entry.get("formula_version") != "transport_torque_angular_momentum.fullmag.v1":
            raise ValueError("unsupported drift-diffusion spin-torque formula_version")
        return CanonicalDriftDiffusionSpinTorque(
            id=_nonempty_string(entry.get("id"), "drift_diffusion_spin_torque.id"),
            solve_id=_nonempty_string(
                entry.get("solve_id"), "drift_diffusion_spin_torque.solve_id"
            ),
            target=_region_ref(entry.get("target"), "drift_diffusion_spin_torque.target"),
        )
    if kind == "prescribed_sot":
        return _decode_prescribed_sot(entry)
    if kind not in {"slonczewski", "zhang_li"}:
        raise ValueError(f"unsupported spin torque kind {kind!r}")
    density = entry.get("current_density")
    source = entry.get("current_source")
    binding: dict[str, object]
    if (density is None) == (source is None):
        raise ValueError(f"{kind} requires exactly one current binding")
    binding = (
        {"current_density": _vec3(density, f"{kind}.current_density")}
        if density is not None
        else {"current_source": _nonempty_string(source, f"{kind}.current_source")}
    )
    if kind == "zhang_li":
        formula = entry.get("formula_version", "zhang_li.legacy_fullmag.v0")
        common: dict[str, object] = {**binding}
        if formula in {
            "zhang_li.fullmag.v1",
            "zhang_li.fullmag.v2",
            "zhang_li.mumax3.v1",
        }:
            required_operator = (
                "zl_mumax3_central_v1"
                if formula == "zhang_li.mumax3.v1"
                else "zl_central_reference_v1"
            )
            if entry.get("schema_version") != "zhang_li_torque.v1":
                raise ValueError("canonical Zhang-Li schema_version must be zhang_li_torque.v1")
            if entry.get("operator_version") != required_operator:
                raise ValueError(f"canonical Zhang-Li requires {required_operator}")
            common.update(
                id=_nonempty_string(entry.get("id"), "zhang_li.id"),
                target=_region_ref(entry.get("target"), "zhang_li.target"),
                lande_g=_finite_number(entry.get("lande_g"), "zhang_li.lande_g"),
                operator_version=required_operator,
                formula_version=formula,
            )
        elif formula != "zhang_li.legacy_fullmag.v0":
            raise ValueError(f"unsupported Zhang-Li formula_version {formula!r}")
        return ZhangLiSTT(
            degree=_finite_number(entry.get("degree"), "zhang_li.degree"),
            beta=_finite_number(entry.get("beta"), "zhang_li.beta"),
            **common,  # type: ignore[arg-type]
        )
    if kind == "slonczewski":
        formula = entry.get("formula_version", "slonczewski.legacy_fullmag.v0")
        common: dict[str, object] = {
            **binding,
            "spin_polarization": _vec3(entry.get("spin_polarization"), "slonczewski.spin_polarization", nonzero=formula in {"slonczewski.fullmag.v2", "slonczewski.fullmag.v1"}),
            "degree": _finite_number(entry.get("degree"), "slonczewski.degree"),
            "lambda_asymmetry": _finite_number(entry.get("lambda_asymmetry"), "slonczewski.lambda_asymmetry"),
            "epsilon_prime": _finite_number(entry.get("epsilon_prime"), "slonczewski.epsilon_prime"),
        }
        if "time_expression" in entry:
            common["time_expression"] = TimeExpression.from_ir(entry["time_expression"])
        thickness = entry.get("free_layer_thickness_m")
        if thickness is not None:
            common["free_layer_thickness_m"] = _finite_number(thickness, "slonczewski.free_layer_thickness_m")
        if formula == "slonczewski.fullmag.v2":
            if entry.get("schema_version") != "slonczewski_torque.v1" or entry.get("realization") != {
                "kind": "thin_layer_homogenized",
                "realization_version": "slonczewski_thin_layer_homogenized.v1",
            }:
                raise ValueError("unsupported canonical Slonczewski realization")
            return SlonczewskiSTT(
                id=_nonempty_string(entry.get("id"), "slonczewski.id"),
                target=_region_ref(entry.get("target"), "slonczewski.target"),
                stack_normal=_vec3(entry.get("stack_normal"), "slonczewski.stack_normal", nonzero=True),
                **common,  # type: ignore[arg-type]
            )
        if formula == "slonczewski.fullmag.v1":
            raise ValueError("slonczewski.fullmag.v1 is read-only provenance; use slonczewski.fullmag.v2")
        if formula != "slonczewski.legacy_fullmag.v0":
            raise ValueError(f"unsupported Slonczewski formula_version {formula!r}")
        return SlonczewskiSTT(
            fixed_layer_position=_nonempty_string(entry.get("fixed_layer_position", "top"), "slonczewski.fixed_layer_position"),
            **common,  # type: ignore[arg-type]
        )
    raise ValueError(f"unsupported spin torque kind {kind!r}")


def _decode_oersted_time_dependence(value: object) -> object:
    entry = _mapping(value, "oersted_field.time_dependence")
    kind = entry.get("kind")
    if kind == "constant":
        return OerstedConstant()
    if kind == "sinusoidal":
        return OerstedSinusoidal(
            _finite_number(entry.get("frequency_hz"), "time_dependence.frequency_hz"),
            phase_rad=_finite_number(entry.get("phase_rad"), "time_dependence.phase_rad"),
            offset=_finite_number(entry.get("offset"), "time_dependence.offset"),
        )
    if kind == "pulse":
        return OerstedPulse(
            _finite_number(entry.get("t_on"), "time_dependence.t_on"),
            _finite_number(entry.get("t_off"), "time_dependence.t_off"),
        )
    if kind == "piecewise_linear":
        points = entry.get("points")
        if not isinstance(points, list):
            raise ValueError("time_dependence.points must be a list")
        decoded_points = []
        for index, point in enumerate(points):
            if not isinstance(point, (list, tuple)) or len(point) != 2:
                raise ValueError(f"time_dependence.points[{index}] must be a pair")
            decoded_points.append([
                _finite_number(point[0], f"time_dependence.points[{index}][0]"),
                _finite_number(point[1], f"time_dependence.points[{index}][1]"),
            ])
        return OerstedPiecewiseLinear(decoded_points)
    if kind == "sinc_pulse":
        return OerstedSincPulse(
            _finite_number(entry.get("cutoff_hz"), "time_dependence.cutoff_hz"),
            t0=_finite_number(entry.get("t0"), "time_dependence.t0"),
            amplitude=_finite_number(entry.get("amplitude"), "time_dependence.amplitude"),
        )
    raise ValueError(f"unsupported Oersted time-dependence kind {kind!r}")


def _decode_oersted_field(value: object) -> OerstedCylinder | OerstedField:
    entry = _mapping(value, "oersted_field")
    kind = entry.get("kind")
    if kind == "oersted_field":
        source = _nonempty_string(entry.get("source"), "oersted_field.source")
        realization_raw = entry.get("realization")
        return OerstedField(
            source=source,
            model=_nonempty_string(entry.get("model"), "oersted_field.model"),
            id=_nonempty_string(entry.get("id", f"oersted:{source}"), "oersted_field.id"),
            realization=(
                _nonempty_string(realization_raw, "oersted_field.realization")
                if realization_raw is not None
                else None
            ),
        )
    if kind == "oersted_cylinder":
        time_dependence = entry.get("time_dependence")
        return OerstedCylinder(
            current=_finite_number(entry.get("current"), "oersted_cylinder.current"),
            radius=_finite_number(entry.get("radius"), "oersted_cylinder.radius"),
            center=_vec3(entry.get("center"), "oersted_cylinder.center"),
            axis=_vec3(entry.get("axis"), "oersted_cylinder.axis", nonzero=True),
            time_dependence=(
                _decode_oersted_time_dependence(time_dependence) if time_dependence is not None else None
            ),  # type: ignore[arg-type]
            id=_nonempty_string(entry.get("id", "oersted:cylinder"), "oersted_cylinder.id"),
        )
    raise ValueError(f"unsupported Oersted field kind {kind!r}")


def _canonical_current_transports(values: object) -> list[dict[str, object]]:
    if not isinstance(values, list):
        raise ValueError("current_transports must be a list")
    return [_decode_current_transport(value).to_ir() for value in values]


def _canonical_spin_transports(values: object, *, scene_ids: bool) -> list[dict[str, object]]:
    """Preserve the validated ProblemIR payload for UI round-trip."""
    if not isinstance(values, list):
        raise ValueError("spin_transports must be a list")
    result: list[dict[str, object]] = []
    for index, value in enumerate(values):
        entry = _mapping(copy.deepcopy(value), f"spin_transports[{index}]")
        if entry.get("schema_version") != "spin_transport.v1":
            raise ValueError("spin transport schema_version must be spin_transport.v1")
        for key in ("id", "current_source_id"):
            if not isinstance(entry.get(key), str) or not str(entry[key]).strip():
                raise ValueError(f"spin_transports[{index}].{key} must be a non-empty string")
        for key in ("domain", "materials"):
            if not isinstance(entry.get(key), list) or not entry[key]:
                raise ValueError(f"spin_transports[{index}].{key} must be a non-empty list")
        canonical = entry
        if scene_ids and "id" not in canonical:
            canonical = {"id": f"spin-transport:{index}", **canonical}
        result.append(canonical)
    return result


def _canonical_spin_torques(values: object, *, scene_ids: bool) -> list[dict[str, object]]:
    if not isinstance(values, list):
        raise ValueError("spin_torques must be a list")
    result: list[dict[str, object]] = []
    for index, value in enumerate(values):
        entry = _mapping(copy.deepcopy(value), f"spin_torques[{index}]")
        kind = entry.get("kind")
        formula = entry.get("formula_version")
        if (
            (
                kind == "zhang_li"
                and formula not in {
                    "zhang_li.fullmag.v1",
                    "zhang_li.fullmag.v2",
                    "zhang_li.mumax3.v1",
                }
            )
            or (
                kind == "slonczewski"
                and formula not in {"slonczewski.fullmag.v2", "slonczewski.fullmag.v1"}
            )
        ):
            entry.pop("id", None)
        module = _decode_spin_torque(entry)
        canonical = module.to_ir_module()  # type: ignore[attr-defined]
        if scene_ids and "id" not in canonical:
            canonical = {"id": f"spin-torque:{index}", **canonical}
        result.append(canonical)
    return result


def _canonical_oersted_fields(values: object, *, scene_ids: bool) -> list[dict[str, object]]:
    if not isinstance(values, list):
        raise ValueError("oersted_fields must be a list")
    result = []
    for index, value in enumerate(values):
        canonical = _decode_oersted_field(copy.deepcopy(value)).to_ir()
        result.append({"id": f"oersted-field:{index}", **canonical} if scene_ids else canonical)
    return result


def _stage_relax_algorithm(stage: dict[str, Any]) -> object:
    has_canonical = "algorithm" in stage
    has_legacy = "relax_algorithm" in stage
    if has_canonical and has_legacy:
        raise ValueError(
            "stage must not contain both 'algorithm' and legacy 'relax_algorithm'"
        )
    if has_canonical:
        return stage.get("algorithm")
    return stage.get("relax_algorithm")


def _canonical_scene_stage(raw_stage: object) -> object:
    if not isinstance(raw_stage, dict):
        return raw_stage
    stage = dict(raw_stage)
    algorithm = _stage_relax_algorithm(stage)
    had_algorithm = "algorithm" in stage or "relax_algorithm" in stage
    stage.pop("relax_algorithm", None)
    if had_algorithm:
        stage["algorithm"] = algorithm
    if isinstance(stage.get("adaptive_timestep"), dict):
        stage["adaptive_timestep"] = {
            key: value
            for key, value in stage["adaptive_timestep"].items()
            if value is not None
        }
    return stage


def _validate_stage_execution_intent(stages: object, pipeline: object) -> None:
    for index, stage in enumerate(stages if isinstance(stages, list) else []):
        if isinstance(stage, Mapping):
            validate_execution_intent_fields(stage, context=f"study.stages[{index}]")

    def visit(nodes: object) -> None:
        for node in nodes if isinstance(nodes, list) else []:
            if isinstance(node, Mapping):
                payload = node.get("payload")
                if isinstance(payload, Mapping):
                    validate_execution_intent_fields(payload, context="study.study_pipeline.payload")
                visit(node.get("children"))
    if isinstance(pipeline, Mapping):
        visit(pipeline.get("nodes"))


def _scene_field_drives(builder: Mapping[str, object]) -> dict[str, object]:
    """Regional drives and mask antennas of the builder (mask list omitted when empty)."""
    state: dict[str, object] = {"drives": copy.deepcopy(builder.get("field_drives") or [])}
    mask_drives = builder.get("mask_field_drives") or []
    if mask_drives:
        state["mask_drives"] = copy.deepcopy(mask_drives)
    return state


def build_scene_document_from_builder(builder: dict[str, Any]) -> dict[str, Any]:
    execution_intent = validate_execution_intent_fields(builder, context="builder")
    _validate_stage_execution_intent(builder.get("stages"), builder.get("study_pipeline"))
    geometries = builder.get("geometries") or []
    rotated_dmi_object_ids = _validated_rotated_dmi_object_ids(
        builder.get("rotated_interfacial_dmi_object_ids"),
        builder.get("rotated_interfacial_dmi"),
        geometries,
    )
    objects: list[dict[str, Any]] = []
    material_metadata = None
    if builder.get("material_assets") is not None:
        metadata = canonical_material_assets(builder["material_assets"])
        if metadata.get("inactive_dmi"):
            geometries = copy.deepcopy(geometries)
            restore_inactive_material_dmi(metadata, geometries)
        material_metadata = reconcile_material_assets(
            metadata,
            geometries,
            elasticity_modules=builder.get("elasticity_modules"),
            magnetoelastic_modules=builder.get("magnetoelastic_modules"),
        )
    materials: list[dict[str, Any]] = material_metadata["materials"] if material_metadata is not None else []
    material_assignments = material_metadata["assignments"] if material_metadata is not None else {}
    object_ids = material_metadata["object_ids"] if material_metadata is not None else {}
    magnetization_assets: list[dict[str, Any]] = []
    hidden_object_ids = set(builder.get("hidden_scene_object_ids") or [])
    raw_object_notes = builder.get("scene_object_notes")
    object_notes: dict[str, str] = (
        {
            str(obj_id): str(note)
            for obj_id, note in raw_object_notes.items()
            if isinstance(note, str) and note != ""
        }
        if isinstance(raw_object_notes, Mapping)
        else {}
    )

    for geometry in geometries:
        name = str(geometry.get("name", "object"))
        object_id = str(geometry.get("object_id") or object_ids.get(name) or name)
        geometry_params = dict(geometry.get("geometry_params") or {})
        translation = geometry_params.pop("translation", geometry_params.pop("translate", [0, 0, 0]))
        role = str(geometry.get("role") or "magnet")
        is_auxiliary = role != "magnet"
        magnetization = dict(geometry.get("magnetization") or {})
        mag_kind = str(magnetization.get("kind", "uniform"))
        if mag_kind == "file" and (
            magnetization.get("dataset") is not None or magnetization.get("sample_index") is not None
        ):
            mag_kind = "sampled"

        material_properties = dict(geometry.get("material") or {})
        object_regions = list(geometry.get("object_regions") or [])
        allocated_region_ids = list(geometry.get("allocated_region_ids") or [])
        for region in object_regions:
            if isinstance(region, dict):
                region_id = region.get("region_id") or region.get("id")
                if isinstance(region_id, str) and region_id not in allocated_region_ids:
                    allocated_region_ids.append(region_id)
        physics_stack = _ensure_physics_stack(
            geometry.get("physics_stack"),
            material_dind=material_properties.get("Dind"),
            material_dbulk=material_properties.get("Dbulk"),
        )

        objects.append(
            {
                "id": object_id,
                "name": name,
                "role": role,
                "geometry": {
                    **({"geometry_name": geometry["geometry_name"]} if "geometry_name" in geometry else {}),
                    **imported_geometry_source_asset_fields(geometry),
                    "geometry_kind": str(geometry.get("geometry_kind", "")),
                    "geometry_params": geometry_params,
                    "bounds_min": geometry.get("bounds_min"),
                    "bounds_max": geometry.get("bounds_max"),
                },
                "transform": {
                    "translation": translation if isinstance(translation, list) else [0, 0, 0],
                    "rotation_quat": _identity_quat(),
                    "scale": _one_vec3(),
                    "pivot": _zero_vec3(),
                },
                "material_ref": (
                    material_assignments.get(object_id, "")
                    if role == "solid"
                    else ("" if is_auxiliary else material_assignments.get(object_id, _material_id(name)))
                ),
                "region_name": geometry.get("region_name"),
                "magnetization_ref": None if is_auxiliary else _magnetization_id(name),
                "physics_stack": [] if is_auxiliary else physics_stack,
                "object_mesh": geometry.get("mesh"),
                "mesh_override": geometry.get("mesh"),
                "regions": object_regions,
                "absorbing_boundary": geometry.get("absorbing_boundary"),
                "allocated_region_ids": allocated_region_ids,
                "material_parameter_fields": geometry.get("material_parameter_fields") or [],
                "voronoi_fields": geometry.get("voronoi_fields") or [],
                "visualization_hint": geometry.get("visualization_hint") or {},
                **({"notes": object_notes[object_id]} if object_id in object_notes else {}),
                "visible": object_id not in hidden_object_ids,
                "locked": False,
                "tags": [f"role:{role}"] if is_auxiliary else [],
            }
        )
        if is_auxiliary:
            continue
        if material_metadata is None:
            materials.append(
                {
                    "id": _material_id(name),
                    "name": f"{name} material",
                    "properties": material_properties,
                }
            )
        magnetization_assets.append(
            {
                "id": _magnetization_id(name),
                "name": f"{name} magnetization",
                "kind": mag_kind,
                "value": magnetization.get("value"),
                "seed": magnetization.get("seed"),
                "source_path": magnetization.get("source_path"),
                "source_format": magnetization.get("source_format"),
                "dataset": magnetization.get("dataset"),
                "sample_index": magnetization.get("sample_index"),
                "mapping": dict(magnetization.get("mapping") or _default_mapping()),
                "texture_transform": dict(
                    magnetization.get("texture_transform") or _default_texture_transform()
                ),
                "preset_kind": magnetization.get("preset_kind"),
                "preset_params": magnetization.get("preset_params"),
                "preset_version": magnetization.get("preset_version"),
                "ui_label": magnetization.get("ui_label"),
            }
        )

    _validate_dmi_scope_exclusivity(
        objects,
        builder.get("rotated_interfacial_dmi"),
    )
    _validate_rotated_dmi_exchange_requirement(
        builder.get("rotated_interfacial_dmi"),
        builder.get("exchange_enabled", True),
        pbc=builder.get("pbc"),
    )

    raw_current_modules = builder.get("current_modules") or []
    if not isinstance(raw_current_modules, list):
        raise ValueError("current_modules must be a list")
    current_transport_entries: list[object] = []
    legacy_current_modules: list[object] = []
    for module in raw_current_modules:
        if isinstance(module, Mapping) and module.get("kind") == "current_transport":
            current_transport_entries.append(module)
        else:
            legacy_current_modules.append(copy.deepcopy(module))

    requested_backend = str(
        builder.get("requested_backend") or builder.get("backend") or "auto"
    )
    requested_device = str(builder.get("requested_device") or "auto")
    requested_precision = str(
        builder.get("requested_precision")
        or builder.get("execution_precision")
        or "double"
    )
    parallel_execution_policy = ParallelExecutionPolicy.from_ir(
        builder.get("parallel_execution")
    )
    parallel_execution_policy.validate_for_runtime(
        *_parallel_execution_lane(builder, requested_backend, requested_device)
    )
    parallel_execution = parallel_execution_policy.to_ir()

    solver = copy.deepcopy(builder.get("solver") or {})
    # SceneDocument represents an unauthored integrator as an empty string.
    # Field-only studies must not acquire a default magnetic integrator.
    if "integrator" in solver and solver["integrator"] is None:
        solver["integrator"] = ""

    document = {
        "version": "scene.v2",
        "revision": int(builder.get("revision", 0)),
        "scene": {
            "id": "scene",
            "name": str(builder.get("study_name") or "Scene"),
            "source_of_truth": "repo_head",
            "authoring_schema": "mesh-first-fem.v1",
        },
        "universe": builder.get("universe"),
        "objects": objects,
        "materials": materials,
        "magnetization_assets": magnetization_assets,
        "current_modules": {
            "modules": legacy_current_modules,
            "excitation_analysis": builder.get("excitation_analysis"),
        },
        "current_transports": _canonical_current_transports(current_transport_entries),
        "couplings": builder.get("couplings") or [],
        "field_drives": _scene_field_drives(builder),
        "monitors": {
            "planar": copy.deepcopy(builder.get("planar_monitors") or []),
            **({"textures": copy.deepcopy(builder["texture_monitors"])}
               if builder.get("texture_monitors") else {}),
        },
        "study": {
            "backend": builder.get("backend"),
            "requested_backend": requested_backend,
            "requested_device": requested_device,
            "requested_precision": requested_precision,
            "requested_mode": builder.get("requested_mode", "strict"),
            "requested_cpu_threads": builder.get("cpu_threads"),
            "parallel_execution": copy.deepcopy(parallel_execution),
            "fem_demag_solver_policy": builder.get("fem_demag_solver_policy"),
            **_fem_order_fields(builder),
            "fem_bb_preconditioner": builder.get("fem_bb_preconditioner"),
            "fem_demag_accuracy_contract": validate_fem_demag_accuracy_contract(
                builder.get("fem_demag_accuracy_contract"),
                context="builder.fem_demag_accuracy_contract",
            ),
            "exchange_enabled": bool(builder.get("exchange_enabled", True)),
            "demag_enabled": bool(builder.get("demag_enabled", True)),
            "demag_realization": builder.get("demag_realization"),
            "external_field": builder.get("external_field"),
            "rotated_interfacial_dmi": builder.get("rotated_interfacial_dmi"),
            "solver": solver,
            "universe_mesh": builder.get("universe"),
            **({"automatic_mesh": copy.deepcopy(builder["automatic_mesh"])} if builder.get("automatic_mesh") else {}),
            "shared_domain_mesh": builder.get("mesh") or {},
            "mesh_defaults": builder.get("mesh") or {},
            "stages": [
                _canonical_scene_stage(stage)
                for stage in configure_scene_stage_autosaves(
                    builder.get("stages") or [],
                    builder.get("output_storage"),
                    table_autosave=builder.get("table_autosave"),
                )
            ],
            "study_pipeline": configure_study_pipeline_autosaves(
                builder.get("study_pipeline"),
                builder.get("output_storage"),
                table_autosave=builder.get("table_autosave"),
            ),
            "table_autosave": builder.get("table_autosave"),
            "output_storage": builder.get("output_storage"),
            "initial_state": builder.get("initial_state"),
        },
        "outputs": {"items": []},
        "editor": {
            "selected_object_id": None,
            "gizmo_mode": None,
            "transform_space": None,
            "selected_entity_id": None,
            "focused_entity_id": None,
            "object_view_mode": "context",
            "air_mesh_visible": True,
            "air_mesh_opacity": 28.0,
            "mesh_entity_view_state": {},
            "active_transform_scope": None,
        },
    }
    document["study"].update(execution_intent)
    if rotated_dmi_object_ids is not None:
        document["study"]["rotated_interfacial_dmi_object_ids"] = rotated_dmi_object_ids
    if "shared_domain_mesh_source" in builder:
        from fullmag.runtime.domain_mesh_source import validate_scene_domain_marker_owners
        document["study"]["shared_domain_mesh_source"] = validate_scene_domain_marker_owners(
            builder["shared_domain_mesh_source"], document["objects"]
        )
    if builder.get("fem_domain_mesh") is not None:
        fem_domain_mesh = validate_fem_domain_mesh_reference(
            builder["fem_domain_mesh"], context="builder.fem_domain_mesh"
        )
        if requested_backend.strip().lower() == "fdm":
            raise ValueError("fem_domain_mesh requires the FEM backend")
        document["study"]["fem_domain_mesh"] = fem_domain_mesh
    if "thermal_noise" in builder:
        document["study"]["thermal_noise"] = canonical_thermal_noise(builder["thermal_noise"])
    if "pbc" in builder:
        document["study"]["pbc"] = _scene_pbc_to_ir(builder["pbc"])
    for collection in (
        "selections",
        "magnetization_constraints",
        "antenna_port_modes",
        "antenna_field_solve_stages",
        "antenna_target_projections",
        "solved_antenna_drives",
        "antenna_spectrum_requests",
    ):
        if collection in builder:
            value = builder[collection]
            if not isinstance(value, list):
                raise ValueError(f"{collection} must be a list when present")
            document[collection] = copy.deepcopy(value)
    for collection in (
        "elasticity_modules",
        "magnetoelastic_modules",
        "piezoelectric_modules",
        "electric_bcs",
        "acoustic_drives",
        "mechanical_bcs",
        "mechanical_interfaces",
        "mechanical_loads",
        "tunnel_barriers",
        "exchange_bias_interfaces",
        "interfacial_anisotropies",
        "external_circuits",
    ):
        if collection in builder:
            value = builder[collection]
            if not isinstance(value, list):
                raise ValueError(f"{collection} must be a list when present")
            if value or collection == "mechanical_loads":
                document[collection] = copy.deepcopy(value)
    if "fdm" in builder:
        document["study"]["fdm"] = copy.deepcopy(builder.get("fdm"))
    document["study"].update(_execution_profile_fields(builder, "builder"))
    document["study"].update(_compute_resources_fields(builder, "builder"))
    visualization_hint = builder.get("visualization_hint")
    if isinstance(visualization_hint, Mapping):
        study_viz_hint: dict[str, Any] = {}
        airbox_hint = visualization_hint.get("airbox")
        if airbox_hint is not None:
            study_viz_hint["airbox"] = copy.deepcopy(airbox_hint)
        material_constitutive_hint = visualization_hint.get("material_constitutive")
        if material_constitutive_hint is not None:
            canonical_mc = canonical_material_constitutive_hint(
                material_constitutive_hint,
                context="builder.visualization_hint.material_constitutive",
            )
            if canonical_mc:
                study_viz_hint["material_constitutive"] = canonical_mc
        if study_viz_hint:
            document["study"]["visualization_hint"] = study_viz_hint
    if "spin_torques" in builder:
        document["spin_torques"] = _canonical_spin_torques(
            builder["spin_torques"], scene_ids=True
        )
    if "spin_transports" in builder:
        document["spin_transports"] = _canonical_spin_transports(
            builder["spin_transports"], scene_ids=True
        )
    if "oersted_terms" in builder:
        document["oersted_fields"] = _canonical_oersted_fields(
            builder["oersted_terms"], scene_ids=True
        )
    return document


def _fdm_default_cell_from_grid_shape(
    grid_shape: object,
    geometry_entries: Sequence[Mapping[str, Any]],
    *,
    source_root: str | Path | None = None,
) -> tuple[float, float, float]:
    if (
        isinstance(grid_shape, (str, bytes))
        or not isinstance(grid_shape, Sequence)
        or len(grid_shape) != 3
    ):
        raise ValueError("SceneDocument.study.fdm.grid_shape must contain three positive integers.")
    counts: list[int] = []
    for value in grid_shape:
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ValueError("SceneDocument.study.fdm.grid_shape must contain three positive integers.")
        count = int(value)
        if count <= 0 or float(value) != count:
            raise ValueError("SceneDocument.study.fdm.grid_shape must contain three positive integers.")
        counts.append(count)

    from fullmag.model.domain_frame import geometry_bounds
    from fullmag.runtime.script_builder.authoring_doc import build_shape_from_scene_object

    root = Path(source_root).resolve() if source_root is not None else Path.cwd().resolve()

    def bounds_vector(value: object) -> tuple[float, float, float] | None:
        if (
            isinstance(value, (str, bytes))
            or not isinstance(value, Sequence)
            or len(value) != 3
            or any(isinstance(component, bool) or not isinstance(component, (int, float))
                   for component in value)
        ):
            return None
        result = tuple(float(component) for component in value)
        return result if all(math.isfinite(component) for component in result) else None

    magnetic_bounds: list[
        tuple[tuple[float, float, float], tuple[float, float, float]]
    ] = []
    for entry in geometry_entries:
        if entry.get("role", "magnet") != "magnet":
            continue
        object_name = entry.get("name") or entry.get("object_id") or "magnetic object"
        bounds_min = bounds_vector(entry.get("bounds_min"))
        bounds_max = bounds_vector(entry.get("bounds_max"))
        if bounds_min is not None and bounds_max is not None and all(
            bounds_min[axis] <= bounds_max[axis] for axis in range(3)
        ):
            # SceneDocument object bounds are the server's post-boolean realization.
            magnetic_bounds.append((bounds_min, bounds_max))
            continue
        try:
            shape = build_shape_from_scene_object(entry, source_root=root)
            shape_bounds = geometry_bounds(shape, source_root=root)
        except Exception as exc:
            raise ValueError(
                f"FDM cell-count sizing needs measurable bounds for '{object_name}'."
            ) from exc
        if shape_bounds[0] is None or shape_bounds[1] is None:
            raise ValueError(
                f"FDM cell-count sizing needs measurable bounds for '{object_name}'."
            )
        magnetic_bounds.append((shape_bounds[0], shape_bounds[1]))

    if not magnetic_bounds:
        raise ValueError("FDM cell-count sizing needs at least one bounded magnetic object.")
    bounds_min = tuple(min(bounds[0][axis] for bounds in magnetic_bounds) for axis in range(3))
    bounds_max = tuple(max(bounds[1][axis] for bounds in magnetic_bounds) for axis in range(3))
    extent = tuple(bounds_max[axis] - bounds_min[axis] for axis in range(3))
    if any(not math.isfinite(value) or value <= 0.0 for value in extent):
        raise ValueError("FDM cell-count sizing needs positive magnetic bounds along x, y, and z.")
    return tuple(extent[axis] / counts[axis] for axis in range(3))  # type: ignore[return-value]


def build_builder_from_scene_document(
    scene: dict[str, Any], *, source_root: str | Path | None = None
) -> dict[str, Any]:
    raw_study = scene.get("study")
    materials = {
        str(material.get("id", "")): dict(material.get("properties") or {})
        for material in (scene.get("materials") or [])
    }
    rotated_dmi_object_ids = validate_physics_stack_compatibility(
        scene.get("objects"),
        rotated_interfacial_dmi=raw_study.get("rotated_interfacial_dmi")
        if isinstance(raw_study, Mapping)
        else None,
        rotated_interfacial_dmi_object_ids=raw_study.get(
            "rotated_interfacial_dmi_object_ids"
        )
        if isinstance(raw_study, Mapping)
        else None,
        exchange_enabled=raw_study.get("exchange_enabled", True)
        if isinstance(raw_study, Mapping)
        else True,
        pbc=raw_study.get("pbc") if isinstance(raw_study, Mapping) else None,
        materials=materials,
    )
    magnetization_assets = {
        str(asset.get("id", "")): dict(asset)
        for asset in (scene.get("magnetization_assets") or [])
    }
    geometries: list[dict[str, Any]] = []

    object_ids: set[str] = set()
    geometry_names: set[str] = set()
    geometry_keys: set[str] = set()
    magnetic_aliases = {
        str(obj.get("name") or "").strip() or str(obj.get("id") or "")
        for obj in scene.get("objects") or []
        if obj.get("role", "magnet") == "magnet"
    }
    for obj in scene.get("objects") or []:
        role = str(obj.get("role", "magnet"))
        if role not in {"magnet", "geometry", "conductor", "electrode", "antenna", "solid"}:
            raise ValueError(f"unsupported scene presentation type '{role}'")
        object_id = obj.get("id")
        if not isinstance(object_id, str):
            raise ValueError("immutable object ID must be a string")
        if not object_id or object_id.strip() != object_id:
            raise ValueError("immutable object ID must be nonempty without surrounding whitespace")
        raw_name = obj.get("name", "")
        if not isinstance(raw_name, str):
            raise ValueError("geometry name must be a string")
        name = raw_name.strip() or object_id
        is_auxiliary = role != "magnet"
        raw_geometry_key = (obj.get("geometry") or {}).get("geometry_name")
        if raw_geometry_key is not None and (
            not isinstance(raw_geometry_key, str) or not raw_geometry_key
            or raw_geometry_key.strip() != raw_geometry_key
        ):
            raise ValueError("geometry_name must be nonempty without surrounding whitespace")
        geometry_key = raw_geometry_key or (name if is_auxiliary else name + "_geom")
        if geometry_key in geometry_keys:
            raise ValueError(f"duplicate geometry key {geometry_key!r}")
        geometry_keys.add(geometry_key)
        if object_id in object_ids:
            raise ValueError(f"duplicate immutable object ID '{object_id}'")
        if name in geometry_names:
            raise ValueError(f"ambiguous geometry name '{name}'")
        if is_auxiliary and object_id in magnetic_aliases:
            raise ValueError("auxiliary ID conflicts with a magnetic name alias")
        object_ids.add(object_id)
        geometry_names.add(name)
        material_ref = str(obj.get("material_ref") or "")
        if not is_auxiliary and (not material_ref or material_ref not in materials):
            raise ValueError(
                f"object '{obj.get('id') or obj.get('name') or ''}' references missing material '{material_ref}'"
            )
        magnetization_ref = str(obj.get("magnetization_ref") or "")
        if not is_auxiliary and (
            not magnetization_ref or magnetization_ref not in magnetization_assets
        ):
            raise ValueError(
                f"object '{obj.get('id') or obj.get('name') or ''}' references missing magnetization asset '{magnetization_ref}'"
            )
        geometry = dict(obj.get("geometry") or {})
        geometry_params = dict(geometry.get("geometry_params") or {})
        transform = dict(obj.get("transform") or {})
        if geometry.get("geometry_kind") in {
            "MicrostripAntennaLayout",
            "CPWAntennaLayout",
            "MeanderAntennaLayout",
            "InductiveLoopLayout",
            "PiecewisePath3DLayout",
        }:
            geometry_params = _compose_antenna_owner_transform(geometry_params, transform, object_id)
        else:
            translation = _owner_frame_translation(transform, object_id)
            if any(abs(value) > 0 for value in translation):
                geometry_params["translation"] = list(translation)

        magnetization_asset = magnetization_assets.get(magnetization_ref, {})
        magnetization = {
            "kind": str(magnetization_asset.get("kind", "uniform")),
            "value": magnetization_asset.get("value"),
            "seed": magnetization_asset.get("seed"),
            "source_path": magnetization_asset.get("source_path"),
            "source_format": magnetization_asset.get("source_format"),
            "dataset": magnetization_asset.get("dataset"),
            "sample_index": magnetization_asset.get("sample_index"),
            "mapping": dict(magnetization_asset.get("mapping") or _default_mapping()),
            "texture_transform": dict(
                magnetization_asset.get("texture_transform") or _default_texture_transform()
            ),
            "preset_kind": magnetization_asset.get("preset_kind"),
            "preset_params": magnetization_asset.get("preset_params"),
            "preset_version": magnetization_asset.get("preset_version"),
            "ui_label": magnetization_asset.get("ui_label"),
        }
        if (
            not is_auxiliary
            and magnetization["kind"] in {"file", "sampled", "sampled_field"}
            and (
                not isinstance(magnetization["source_path"], str)
                or not magnetization["source_path"].strip()
            )
        ):
            raise ValueError(
                "scene_document_sampled_magnetization_missing_source_path: "
                f"object '{object_id}' requires a source path"
            )
        material_properties = materials.get(material_ref, {})
        physics_stack = _ensure_physics_stack(
            obj.get("physics_stack"),
            material_dind=material_properties.get("Dind"),
            material_dbulk=material_properties.get("Dbulk"),
        )

        entry: dict[str, Any] = {
            "object_id": object_id,
            "name": name,
            "role": role,
            "region_name": obj.get("region_name"),
            **({"geometry_name": geometry["geometry_name"]} if "geometry_name" in geometry else {}),
            **imported_geometry_source_asset_fields(geometry),
            "geometry_kind": str(geometry.get("geometry_kind", "")),
            "geometry_params": geometry_params,
            "bounds_min": geometry.get("bounds_min"),
            "bounds_max": geometry.get("bounds_max"),
            "mesh": obj.get("object_mesh", obj.get("mesh_override")),
            "absorbing_boundary": obj.get("absorbing_boundary"),
            "object_regions": obj.get("regions") or [],
            "allocated_region_ids": obj.get("allocated_region_ids") or [],
            "material_parameter_fields": obj.get("material_parameter_fields") or [],
            "voronoi_fields": obj.get("voronoi_fields") or [],
            "visualization_hint": obj.get("visualization_hint") or {},
        }
        if not is_auxiliary:
            # Per-object DSL edits may fork a shared scene material.
            entry["material"] = dict(material_properties)
            entry["magnetization"] = magnetization
            entry["physics_stack"] = physics_stack
        elif role == "solid" and material_ref and material_ref in materials:
            entry["material"] = dict(material_properties)
        geometries.append(entry)

    study = dict(scene.get("study") or {})
    if study.get("mesh_interfaces"):
        from fullmag.meshing._local_rules import with_interface_fields
        policies = with_interface_fields(
            {g["object_id"]: g.get("mesh") for g in geometries if g["role"] == "magnet"},
            study["mesh_interfaces"],
        )
        for geometry in geometries:
            if geometry["object_id"] in policies:
                geometry["mesh"] = policies[geometry["object_id"]]
    execution_intent = validate_execution_intent_fields(study, context="SceneDocument.study")
    _validate_stage_execution_intent(study.get("stages"), study.get("study_pipeline"))
    output_storage = study.get("output_storage")
    if output_storage is not None:
        if not isinstance(output_storage, Mapping):
            raise ValueError("SceneDocument.study.output_storage must be an object")
        study["output_storage"] = OutputStorage.from_ir(output_storage).to_ir()
        study["stages"] = configure_scene_stage_autosaves(
            study.get("stages") or [],
            study["output_storage"],
            table_autosave=study.get("table_autosave"),
        )
        study["study_pipeline"] = configure_study_pipeline_autosaves(
            study.get("study_pipeline"),
            study["output_storage"],
            table_autosave=study.get("table_autosave"),
        )
    current_modules_value = scene.get("current_modules", {})
    if not isinstance(current_modules_value, Mapping):
        raise ValueError("SceneDocument.current_modules must be an object")
    current_modules = dict(current_modules_value)
    unknown_current_module_fields = set(current_modules) - {
        "modules",
        "excitation_analysis",
    }
    if unknown_current_module_fields:
        names = ", ".join(sorted(str(name) for name in unknown_current_module_fields))
        raise ValueError(
            f"SceneDocument.current_modules has unsupported fields: {names}"
        )
    legacy_modules = current_modules.get("modules", [])
    if not isinstance(legacy_modules, list):
        raise ValueError("SceneDocument.current_modules.modules must be a list")
    for index, module in enumerate(legacy_modules):
        if not isinstance(module, Mapping):
            raise ValueError(
                f"SceneDocument.current_modules.modules[{index}] must be an object"
            )
        if module.get("kind") == "current_transport":
            # Compatibility input is checked by the canonical transport decoder below.
            continue
        unknown_module_fields = set(module) - _SCENE_CURRENT_MODULE_FIELDS
        if unknown_module_fields:
            names = ", ".join(sorted(str(name) for name in unknown_module_fields))
            raise ValueError(
                "SceneDocument.current_modules.modules["
                f"{index}] has unsupported fields: {names}"
            )
        if "drive" not in module:
            continue
        drive = module["drive"]
        if not isinstance(drive, Mapping):
            raise ValueError(
                f"SceneDocument.current_modules.modules[{index}].drive must be an object"
            )
        unknown_drive_fields = set(drive) - _SCENE_CURRENT_DRIVE_FIELDS
        if unknown_drive_fields:
            names = ", ".join(sorted(str(name) for name in unknown_drive_fields))
            raise ValueError(
                "SceneDocument.current_modules.modules["
                f"{index}].drive has unsupported fields: {names}"
            )
        if "current_a" not in drive:
            raise ValueError(
                "SceneDocument.current_modules.modules["
                f"{index}].drive is missing required field: current_a"
            )
    excitation_analysis = current_modules.get("excitation_analysis")
    if excitation_analysis is not None:
        if not isinstance(excitation_analysis, Mapping):
            raise ValueError(
                "SceneDocument.current_modules.excitation_analysis must be an object"
            )
        unknown_excitation_fields = (
            set(excitation_analysis) - _SCENE_EXCITATION_ANALYSIS_FIELDS
        )
        if unknown_excitation_fields:
            names = ", ".join(sorted(str(name) for name in unknown_excitation_fields))
            raise ValueError(
                "SceneDocument.current_modules.excitation_analysis has unsupported fields: "
                f"{names}"
            )
        missing_excitation_fields = {
            "source",
            "method",
            "propagation_axis",
            "samples",
        } - set(excitation_analysis)
        if missing_excitation_fields:
            names = ", ".join(sorted(missing_excitation_fields))
            raise ValueError(
                "SceneDocument.current_modules.excitation_analysis is missing "
                "required fields: "
                f"{names}"
            )
    migrated_transports = [
        module
        for module in legacy_modules
        if isinstance(module, Mapping) and module.get("kind") == "current_transport"
    ]
    antenna_modules = [
        copy.deepcopy(module)
        for module in legacy_modules
        if not (isinstance(module, Mapping) and module.get("kind") == "current_transport")
    ]
    if "current_transports" in scene:
        transports = _canonical_current_transports(scene["current_transports"])
        if migrated_transports:
            transports.extend(_canonical_current_transports(migrated_transports))
    else:
        transports = _canonical_current_transports(migrated_transports)
    transport_names = [str(entry["name"]) for entry in transports]
    if len(transport_names) != len(set(transport_names)):
        raise ValueError("current_transports contains duplicate names")
    parallel_execution_policy = ParallelExecutionPolicy.from_ir(
        study.get("parallel_execution")
    )
    parallel_execution_policy.validate_for_runtime(
        *_parallel_execution_lane(study, study.get("requested_backend", "auto"), study.get("requested_device", "auto"))
    )
    builder = {
        "revision": int(scene.get("revision", 0)),
        "study_name": (
            (scene.get("scene") or {}).get("name")
            if isinstance(scene.get("scene"), Mapping)
            else None
        ),
        "backend": study.get("backend") or study.get("requested_backend"),
        "requested_backend": study.get("requested_backend", "auto"),
        "requested_device": study.get("requested_device", "auto"),
        "requested_precision": study.get("requested_precision", "double"),
        "requested_mode": study.get("requested_mode", "strict"),
        "cpu_threads": study.get("requested_cpu_threads"),
        "parallel_execution": parallel_execution_policy.to_ir(),
        **_execution_profile_fields(study, "SceneDocument.study"),
        **_compute_resources_fields(study, "SceneDocument.study"),
        "fem_demag_solver_policy": study.get("fem_demag_solver_policy"),
        **_fem_order_fields(study),
        "fem_bb_preconditioner": study.get("fem_bb_preconditioner"),
        "fem_demag_accuracy_contract": validate_fem_demag_accuracy_contract(
            study.get("fem_demag_accuracy_contract"),
            context="SceneDocument.study.fem_demag_accuracy_contract",
        ),
        "exchange_enabled": bool(study.get("exchange_enabled", True)),
        "demag_enabled": bool(study.get("demag_enabled", True)),
        "demag_realization": study.get("demag_realization"),
        "external_field": study.get("external_field"),
        "rotated_interfacial_dmi": study.get("rotated_interfacial_dmi"),
        "rotated_interfacial_dmi_object_ids": rotated_dmi_object_ids,
        "solver": study.get("solver") or {},
        "mesh": study.get("shared_domain_mesh") or study.get("mesh_defaults") or {},
        "universe": study.get("universe_mesh") or scene.get("universe"),
        **({"automatic_mesh": copy.deepcopy(study["automatic_mesh"])} if study.get("automatic_mesh") else {}),
        "stages": study.get("stages") or [],
        "study_pipeline": study.get("study_pipeline"),
        "table_autosave": study.get("table_autosave"),
        "output_storage": study.get("output_storage"),
        "initial_state": study.get("initial_state"),
        "geometries": geometries,
        "hidden_scene_object_ids": sorted(
            obj["id"] for obj in scene.get("objects") or [] if obj.get("visible") is False
        ),
        "scene_object_notes": {
            str(obj["id"]): str(obj["notes"])
            for obj in sorted(
                (
                    entry
                    for entry in (scene.get("objects") or [])
                    if isinstance(entry, Mapping)
                    and entry.get("id")
                    and isinstance(entry.get("notes"), str)
                    and entry.get("notes") != ""
                ),
                key=lambda entry: str(entry["id"]),
            )
        },
        "material_assets": material_assets_from_scene(scene) if materials else None,
        "couplings": scene.get("couplings") or [],
        "current_modules": [*antenna_modules, *transports],
        "excitation_analysis": excitation_analysis,
    }
    builder.update(execution_intent)
    defaults = study.get("mesh_defaults")
    mesh = builder["mesh"]
    if isinstance(defaults, Mapping) and isinstance(mesh, Mapping):
        if not mesh.get("source") and defaults.get("source"):
            mesh = {**mesh, "source": defaults["source"]}
            builder["mesh"] = mesh
        if not mesh.get("periodic_pair_ids") and defaults.get("periodic_pair_ids"):
            builder["mesh"] = {**mesh, "periodic_pair_ids": defaults["periodic_pair_ids"]}
    if "shared_domain_mesh_source" in study:
        from fullmag.runtime.domain_mesh_source import validate_scene_domain_marker_owners
        source = validate_scene_domain_marker_owners(study["shared_domain_mesh_source"], scene.get("objects") or [])
        if source["kind"] == "explicit" and builder.get("requested_backend", builder.get("backend")) == "fdm":
            raise ValueError("shared_domain_mesh_source requires FEM")
        builder["shared_domain_mesh_source"] = source
    fem_domain_mesh = study.get("fem_domain_mesh")
    if fem_domain_mesh is not None:
        builder["fem_domain_mesh"] = validate_fem_domain_mesh_reference(
            fem_domain_mesh
        )
        if any(
            str(value).strip().lower() == "fdm"
            for value in (builder.get("requested_backend"), builder.get("backend"))
            if value is not None
        ):
            raise ValueError("fem_domain_mesh requires the FEM backend")
    if "thermal_noise" in study:
        builder["thermal_noise"] = canonical_thermal_noise(study["thermal_noise"])
    if "pbc" in study:
        builder["pbc"] = _scene_pbc_to_ir(study["pbc"])
    if "fdm" in study:
        raw_fdm = study.get("fdm")
        if isinstance(raw_fdm, Mapping):
            fdm = copy.deepcopy(dict(raw_fdm))
            requested_grid_shape = fdm.pop("grid_shape", None)
            if requested_grid_shape is not None:
                fdm["default_cell"] = list(
                    _fdm_default_cell_from_grid_shape(
                        requested_grid_shape, geometries, source_root=source_root
                    )
                )
            builder["fdm"] = fdm
        else:
            builder["fdm"] = copy.deepcopy(raw_fdm)
    if "visualization_hint" in study and study["visualization_hint"] is not None:
        raw_viz_hint = study["visualization_hint"]
        if not isinstance(raw_viz_hint, Mapping):
            raise ValueError(
                "SceneDocument.study.visualization_hint must be an object"
            )
        unsupported_viz_fields = sorted(
            str(name)
            for name in set(raw_viz_hint) - {"airbox", "material_constitutive"}
        )
        if unsupported_viz_fields:
            names = ", ".join(unsupported_viz_fields)
            raise ValueError(
                "SceneDocument.study.visualization_hint has unsupported fields: "
                f"{names}"
            )
        builder_viz_hint: dict[str, Any] = {}
        if raw_viz_hint.get("airbox") is not None:
            builder_viz_hint["airbox"] = copy.deepcopy(raw_viz_hint["airbox"])
        if raw_viz_hint.get("material_constitutive") is not None:
            canonical_mc = canonical_material_constitutive_hint(
                raw_viz_hint["material_constitutive"],
                context="SceneDocument.study.visualization_hint.material_constitutive",
            )
            if canonical_mc:
                builder_viz_hint["material_constitutive"] = canonical_mc
        if builder_viz_hint:
            builder["visualization_hint"] = builder_viz_hint
    if "field_drives" in scene:
        field_drives = scene["field_drives"]
        if not isinstance(field_drives, Mapping):
            raise ValueError("SceneDocument.field_drives must be an object")
        unknown_field_drive_fields = set(field_drives) - {"drives", "mask_drives"}
        if unknown_field_drive_fields:
            names = ", ".join(
                sorted(str(name) for name in unknown_field_drive_fields)
            )
            raise ValueError(
                f"SceneDocument.field_drives has unsupported fields: {names}"
            )
        drives = field_drives.get("drives", [])
        if not isinstance(drives, list):
            raise ValueError("SceneDocument.field_drives.drives must be a list")
        for index, drive in enumerate(drives):
            if not isinstance(drive, Mapping):
                raise ValueError(
                    "SceneDocument.field_drives.drives["
                    f"{index}] must be an object"
                )
        builder["field_drives"] = copy.deepcopy(drives)
        mask_drives = field_drives.get("mask_drives", [])
        if not isinstance(mask_drives, list) or any(
            not isinstance(drive, Mapping) for drive in mask_drives
        ):
            raise ValueError("SceneDocument.field_drives.mask_drives must be a list of objects")
        builder["mask_field_drives"] = copy.deepcopy(mask_drives)
    if "monitors" in scene:
        monitors = scene["monitors"]
        if not isinstance(monitors, Mapping):
            raise ValueError("SceneDocument.monitors must be an object")
        unknown_monitor_fields = set(monitors) - {"planar", "textures"}
        if unknown_monitor_fields:
            names = ", ".join(sorted(str(name) for name in unknown_monitor_fields))
            raise ValueError(
                f"SceneDocument.monitors has unsupported fields: {names}"
            )
        planar = monitors.get("planar", [])
        if not isinstance(planar, list):
            raise ValueError("SceneDocument.monitors.planar must be a list")
        for index, monitor in enumerate(planar):
            if not isinstance(monitor, Mapping):
                raise ValueError(
                    f"SceneDocument.monitors.planar[{index}] must be an object"
                )
        builder["planar_monitors"] = copy.deepcopy(planar)
        textures = monitors.get("textures", [])
        if not isinstance(textures, list) or any(
            not isinstance(monitor, Mapping) for monitor in textures
        ):
            raise ValueError("SceneDocument.monitors.textures must be a list of objects")
        from fullmag.model.texture_monitor import TextureMonitor
        # Validate before carrying the payload back to the Python DSL.
        for monitor in textures:
            TextureMonitor.from_ir(monitor)
        builder["texture_monitors"] = copy.deepcopy(textures)
    if "spin_torques" in scene:
        builder["spin_torques"] = _canonical_spin_torques(
            scene["spin_torques"], scene_ids=False
        )
    if "spin_transports" in scene:
        builder["spin_transports"] = _canonical_spin_transports(
            scene["spin_transports"], scene_ids=False
        )
    if "oersted_fields" in scene:
        builder["oersted_terms"] = _canonical_oersted_fields(
            scene["oersted_fields"], scene_ids=False
        )
    elif "oersted_terms" in scene:
        builder["oersted_terms"] = _canonical_oersted_fields(
            scene["oersted_terms"], scene_ids=False
        )
    for collection in (
        "selections",
        "magnetization_constraints",
        "antenna_port_modes",
        "antenna_field_solve_stages",
        "antenna_target_projections",
        "solved_antenna_drives",
        "antenna_spectrum_requests",
        "elasticity_modules",
        "magnetoelastic_modules",
        "piezoelectric_modules",
        "electric_bcs",
        "acoustic_drives",
        "mechanical_bcs",
        "mechanical_interfaces",
        "mechanical_loads",
        "tunnel_barriers",
        "exchange_bias_interfaces",
        "interfacial_anisotropies",
        "external_circuits",
    ):
        if collection in scene:
            value = scene[collection]
            if not isinstance(value, list):
                raise ValueError(f"{collection} must be a list when present")
            builder[collection] = copy.deepcopy(value)
            if collection == "antenna_field_solve_stages":
                for stage in builder[collection]:
                    if isinstance(stage, dict):
                        for key in ("conservative_current_view_ref", "retained_current_source"):
                            if stage.get(key) is None:
                                stage.pop(key, None)
    return builder


def _compose_antenna_owner_transform(params: dict[str, object], transform: Mapping[str, object],
                                     object_id: str) -> dict[str, object]:
    """Lower the scene owner and the antenna's authored local rigid frame once."""
    def vector(key: str, default: tuple[float, ...]) -> tuple[float, ...]:
        raw = transform.get(key, default)
        if isinstance(raw, (str, bytes)) or not isinstance(raw, Sequence) or len(raw) != len(default):
            raise ValueError(f"objects.{object_id}.transform.{key} has invalid components")
        return tuple(_finite_number(value, f"objects.{object_id}.transform.{key}") for value in raw)

    translation = vector("translation", (0.0, 0.0, 0.0))
    quaternion = vector("rotation_quat", (0.0, 0.0, 0.0, 1.0))
    if vector("scale", (1.0, 1.0, 1.0)) != (1.0, 1.0, 1.0):
        raise ValueError("antenna owner transform requires unit scale for the public RigidTransform")
    if vector("pivot", (0.0, 0.0, 0.0)) != (0.0, 0.0, 0.0):
        raise ValueError("antenna owner transform with nonzero pivot is not supported")
    norm = math.hypot(*quaternion)
    if norm == 0.0 or not math.isfinite(norm):
        raise ValueError("antenna owner rotation requires a finite nonzero quaternion")
    x, y, z, w = (value / norm for value in quaternion)
    rotation = ((1-2*(y*y+z*z), 2*(x*y-z*w), 2*(x*z+y*w)),
                (2*(x*y+z*w), 1-2*(x*x+z*z), 2*(y*z-x*w)),
                (2*(x*z-y*w), 2*(y*z+x*w), 1-2*(x*x+y*y)))
    if rotation == RigidTransform.identity().rotation_matrix and translation == (0.0, 0.0, 0.0):
        return params
    inner = RigidTransform.from_ir(params.get("transform", RigidTransform.identity().to_ir()))
    composed = RigidTransform(
        rotation_matrix=tuple(tuple(sum(rotation[row][k] * inner.rotation_matrix[k][column]
                                        for k in range(3)) for column in range(3)) for row in range(3)),
        translation_m=tuple(sum(rotation[row][k] * inner.translation_m[k] for k in range(3))
                            + translation[row] for row in range(3)),
    )
    return dict(params, transform=composed.to_ir())


def _owner_frame_translation(
    transform: Mapping[str, object], object_id: str
) -> tuple[float, float, float]:
    def vector(
        key: str,
        default: Sequence[float],
    ) -> tuple[float, ...]:
        raw = transform.get(key, default)
        if (
            isinstance(raw, (str, bytes))
            or not isinstance(raw, Sequence)
            or len(raw) != len(default)
        ):
            raise ValueError(
                f"objects.{object_id}.transform.{key} must have {len(default)} components"
            )
        return tuple(
            _finite_number(component, f"objects.{object_id}.transform.{key}[{index}]")
            for index, component in enumerate(raw)
        )

    rotation = vector("rotation_quat", (0.0, 0.0, 0.0, 1.0))
    scale = vector("scale", (1.0, 1.0, 1.0))
    epsilon = math.ulp(1.0)
    has_rotation = any(
        abs(value - expected) > epsilon
        for value, expected in zip(rotation, (0, 0, 0, 1))
    )
    has_scale = any(abs(value - 1.0) > epsilon for value in scale)
    if has_rotation or has_scale:
        raise ValueError(
            "owner_transform_rotation_scale_unsupported: "
            f"object '{object_id}' uses rotation or scale that is not represented "
            "by the canonical FDM owner-frame lowering"
        )

    translation = vector("translation", (0.0, 0.0, 0.0))
    return translation[0], translation[1], translation[2]


def builder_overrides_from_scene_document(
    scene: dict[str, Any], *, source_root: str | Path | None = None
) -> dict[str, Any]:
    builder = build_builder_from_scene_document(scene, source_root=source_root)
    solver = dict(builder.get("solver") or {})
    advanced_adaptive = solver.get("adaptive_timestep")
    advanced_adaptive_override = None
    if isinstance(advanced_adaptive, dict):
        advanced_adaptive_override = {
            key: _number_or_none(advanced_adaptive.get(key))
            for key in (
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
            if key in advanced_adaptive
        }
    solver_override: dict[str, Any] = {}
    if "integrator" in solver:
        solver_override["integrator"] = solver.get("integrator") or None
    for key in ("fixed_timestep", "dt_initial", "dt_min", "dt_max", "max_err"):
        if key not in solver:
            continue
        raw_value = solver.get(key)
        # The Rust builder adapter serializes unset text fields as empty strings;
        # those are absence, while an explicit JSON null remains a deliberate
        # clear request and must stay visible to the override validator.
        if isinstance(raw_value, str) and not raw_value.strip():
            continue
        solver_override[key] = _number_or_none(raw_value)
    if "adaptive_timestep" in solver:
        solver_override["adaptive_timestep"] = advanced_adaptive_override
    solver_override["relax"] = {
        "algorithm": solver.get("relax_algorithm") or None,
        "torque_tolerance": _number_or_none(solver.get("torque_tolerance")),
        "energy_tolerance": _number_or_none(solver.get("energy_tolerance")),
        "max_steps": _int_or_none(solver.get("max_relax_steps")),
    }
    mesh = dict(builder.get("mesh") or {})
    parallel_execution_policy = ParallelExecutionPolicy.from_ir(
        builder.get("parallel_execution")
    )
    parallel_execution_policy.validate_for_runtime(
        *_parallel_execution_lane(builder, builder.get("backend") or builder.get("requested_backend") or "auto", builder.get("requested_device") or "auto")
    )
    parallel_execution = parallel_execution_policy.to_ir()
    overrides = {
        "runtime_selection": {
            "cpu_threads": _int_or_none(builder.get("cpu_threads")),
            "device": builder.get("requested_device", "auto"),
            "precision": builder.get("requested_precision", "double"),
            "parallel_execution": parallel_execution,
        },
        **_fem_order_fields(builder),
        "fem_bb_preconditioner": builder.get("fem_bb_preconditioner"),
        "fem_demag_solver_policy": (
            dict(builder.get("fem_demag_solver_policy"))
            if isinstance(builder.get("fem_demag_solver_policy"), dict)
            else None
        ),
        "fem_demag_accuracy_contract": validate_fem_demag_accuracy_contract(
            builder.get("fem_demag_accuracy_contract"),
            context="builder.fem_demag_accuracy_contract",
        ),
        "exchange_enabled": bool(builder.get("exchange_enabled", True)),
        "demag_enabled": bool(builder.get("demag_enabled", True)),
        "demag_realization": builder.get("demag_realization"),
        "external_field": (
            [float(value) for value in builder.get("external_field")]
            if isinstance(builder.get("external_field"), list)
            and len(builder.get("external_field")) == 3
            else None
        ),
        "rotated_interfacial_dmi": builder.get("rotated_interfacial_dmi"),
        "rotated_interfacial_dmi_object_ids": builder.get(
            "rotated_interfacial_dmi_object_ids"
        ),
        "solver": solver_override,
        "mesh": {
            "algorithm_2d": mesh.get("algorithm_2d"),
            "algorithm_3d": mesh.get("algorithm_3d"),
            "hmax": _number_or_auto(mesh.get("maximum_element_size") or mesh.get("hmax")),
            "hmin": _number_or_none(mesh.get("minimum_element_size") or mesh.get("hmin")),
            "maximum_element_size": _number_or_auto(mesh.get("maximum_element_size") or mesh.get("hmax")),
            "minimum_element_size": _number_or_none(mesh.get("minimum_element_size") or mesh.get("hmin")),
            "order": _int_or_none(mesh.get("order")),
            "calibrate_for": mesh.get("calibrate_for") or None,
            "size_preset": mesh.get("size_preset") or None,
            "size_factor": mesh.get("size_factor"),
            "size_from_curvature": mesh.get("size_from_curvature"),
            "curvature_factor": _number_or_none(mesh.get("curvature_factor")),
            "growth_rate": _number_or_none(
                mesh.get("maximum_element_growth_rate") or mesh.get("growth_rate")
            ),
            "maximum_element_growth_rate": _number_or_none(
                mesh.get("maximum_element_growth_rate") or mesh.get("growth_rate")
            ),
            "narrow_regions": mesh.get("narrow_regions"),
            "narrow_region_resolution": _number_or_none(mesh.get("narrow_region_resolution")),
            "resolved_size_from_curvature": _int_or_none(mesh.get("resolved_size_from_curvature")),
            "resolved_narrow_regions": _int_or_none(mesh.get("resolved_narrow_regions")),
            "resolved_growth_rate": _number_or_none(mesh.get("resolved_growth_rate")),
            "smoothing_steps": mesh.get("smoothing_steps"),
            "optimize": mesh.get("optimize") or None,
            "optimize_iterations": mesh.get("optimize_iterations"),
            "compute_quality": mesh.get("compute_quality"),
            "per_element_quality": mesh.get("per_element_quality"),
            "adaptive_mesh": None
            if not mesh.get("adaptive_enabled")
            else {
                "enabled": True,
                "policy": mesh.get("adaptive_policy"),
                "indicator": mesh.get("adaptive_indicator"),
                "target_quantity": mesh.get("adaptive_target_quantity"),
                "convergence_metric": mesh.get("adaptive_convergence_metric"),
                "theta": mesh.get("adaptive_theta"),
                "h_min": _number_or_none(mesh.get("adaptive_h_min")),
                "h_max": _number_or_none(mesh.get("adaptive_h_max")),
                "max_passes": mesh.get("adaptive_max_passes"),
                "error_tolerance": _number_or_none(mesh.get("adaptive_error_tolerance")),
            },
        },
        "universe": builder.get("universe"),
        "stages": [
            {
                **validate_execution_intent_fields(stage, context="SceneDocument.study.stages"),
                "kind": stage.get("kind"),
                "entrypoint_kind": stage.get("entrypoint_kind"),
                "integrator": stage.get("integrator") or stage.get("solver") or None,
                "fixed_timestep": _number_or_none(stage.get("fixed_timestep", stage.get("dt"))),
                **(
                    {
                        "adaptive_timestep": _stage_adaptive_timestep_override(
                            stage.get("adaptive_timestep")
                        )
                    }
                    if "adaptive_timestep" in stage
                    else {}
                ),
                "until_seconds": _number_or_none(stage.get("until_seconds")),
                "autosave": copy.deepcopy(stage.get("autosave")),
                "relax_algorithm": _stage_relax_algorithm(stage) or None,
                "torque_tolerance": _number_or_none(
                    stage.get("torque_tolerance_apm", stage.get("torque_tolerance", stage.get("tol")))
                ),
                "energy_tolerance": _number_or_none(stage.get("energy_tolerance_j", stage.get("energy_tolerance"))),
                "relax_alpha": _number_or_none(stage.get("relax_alpha")),
                "max_steps": _int_or_none(stage.get("max_steps")),
                "eigen_count": _eigen_count_override(stage),
                "eigen_target": stage.get("eigen_target") or None,
                "eigen_operator": stage.get("eigen_operator") or None,
                **({key: stage[key] for key in ("bdmm_harmonics", "bdmm_thickness_modes")
                    if key in stage} if stage.get("eigen_operator") == "bdmm" else {}),
                "eigen_include_demag": (
                    bool(stage.get("eigen_include_demag"))
                    if isinstance(stage.get("eigen_include_demag"), bool)
                    else None
                ),
                "eigen_equilibrium_source": stage.get("eigen_equilibrium_source") or stage.get("equilibrium_source") or None,
                "eigen_equilibrium_artifact": stage.get("eigen_equilibrium_artifact") or stage.get("equilibrium_artifact") or None,
                "frequency_equilibrium_source": stage.get("frequency_equilibrium_source") or stage.get("equilibrium_source") or None,
                "frequency_equilibrium_artifact": stage.get("frequency_equilibrium_artifact") or stage.get("equilibrium_artifact") or None,
                "frequency_values_hz": (
                    copy.deepcopy(stage.get("frequency_values_hz"))
                    if stage.get("frequency_values_hz") not in (None, "")
                    else copy.deepcopy(stage.get("frequencies_hz"))
                ),
                "frequency_excitation_field_au_per_m": (
                    copy.deepcopy(stage.get("frequency_excitation_field_au_per_m"))
                    if stage.get("frequency_excitation_field_au_per_m") not in (None, "")
                    else copy.deepcopy(stage.get("excitation_field_au_per_m"))
                ),
                "frequency_excitation_phase_rad": _number_or_none(
                    stage.get("frequency_excitation_phase_rad")
                    if stage.get("frequency_excitation_phase_rad") not in (None, "")
                    else stage.get("excitation_phase_rad")
                ),
                "frequency_excitation_spatial_profile": (
                    copy.deepcopy(stage.get("frequency_excitation_spatial_profile"))
                    if isinstance(stage.get("frequency_excitation_spatial_profile"), dict)
                    else (
                        copy.deepcopy(stage.get("excitation_spatial_profile"))
                        if isinstance(stage.get("excitation_spatial_profile"), dict)
                        else None
                    )
                ),
                "frequency_include_demag": (
                    bool(stage.get("frequency_include_demag"))
                    if isinstance(stage.get("frequency_include_demag"), bool)
                    else (
                        bool(stage.get("include_demag"))
                        if isinstance(stage.get("include_demag"), bool)
                        else None
                    )
                ),
                "frequency_observable": stage.get("frequency_observable") or stage.get("observable") or None,
                "frequency_normalization": stage.get("frequency_normalization") or stage.get("normalization") or None,
                "frequency_magnetostatic_bc": stage.get("frequency_magnetostatic_bc") or stage.get("magnetostatic_bc") or None,
                "frequency_solver_method": stage.get("frequency_solver_method") or stage.get("solver_method") or None,
                "frequency_solver_preconditioner": stage.get("frequency_solver_preconditioner") or stage.get("solver_preconditioner") or None,
                **(
                    {"frequency_solver_preconditioner_workspace_bytes": budget}
                    if (budget := frequency_workspace_bytes(stage)) is not None
                    else {}
                ),
                "frequency_solver_rtol": _number_or_none(
                    stage.get("frequency_solver_rtol")
                    if stage.get("frequency_solver_rtol") not in (None, "")
                    else stage.get("solver_rtol")
                ),
                "frequency_solver_max_iterations": _int_or_none(
                    stage.get("frequency_solver_max_iterations")
                    if stage.get("frequency_solver_max_iterations") not in (None, "")
                    else stage.get("solver_max_iterations")
                ),
                "frequency_solver_restart_iterations": _int_or_none(
                    stage.get("frequency_solver_restart_iterations")
                    if stage.get("frequency_solver_restart_iterations") not in (None, "")
                    else stage.get("solver_restart_iterations")
                ),
                "frequency_k_vector": (
                    copy.deepcopy(stage.get("frequency_k_vector"))
                    if stage.get("frequency_k_vector") not in (None, "")
                    else copy.deepcopy(stage.get("k_vector"))
                ),
                "frequency_k_sampling": (
                    copy.deepcopy(stage.get("frequency_k_sampling"))
                    if isinstance(stage.get("frequency_k_sampling"), dict)
                    else (
                        copy.deepcopy(stage.get("k_sampling"))
                        if isinstance(stage.get("k_sampling"), dict)
                        else None
                    )
                ),
                "frequency_k_path": stage.get("frequency_k_path") or stage.get("k_path") or None,
                "frequency_spin_wave_bc": (
                    stage.get("frequency_spin_wave_bc")
                    or stage.get("spin_wave_bc")
                    or (stage.get("bc") if isinstance(stage.get("bc"), str) else None)
                    or None
                ),
                "frequency_spin_wave_bc_config": (
                    copy.deepcopy(stage.get("frequency_spin_wave_bc_config"))
                    if isinstance(stage.get("frequency_spin_wave_bc_config"), dict)
                    else (
                        copy.deepcopy(stage.get("spin_wave_bc_config"))
                        if isinstance(stage.get("spin_wave_bc_config"), dict)
                        else (
                            copy.deepcopy(stage.get("bc"))
                            if isinstance(stage.get("bc"), dict)
                            else None
                        )
                    )
                ),
                "frequency_calculation_mode": stage.get("frequency_calculation_mode") or stage.get("calculation_mode") or None,
                "eigen_normalization": stage.get("eigen_normalization") or None,
                "eigen_target_frequency": _number_or_none(stage.get("eigen_target_frequency")),
                "eigen_frequency_min": _number_or_none(stage.get("eigen_frequency_min")),
                "eigen_frequency_max": _number_or_none(stage.get("eigen_frequency_max")),
                "eigen_damping_policy": stage.get("eigen_damping_policy") or None,
                "eigen_k_vector": stage.get("eigen_k_vector") or None,
                "eigen_k_path": stage.get("eigen_k_path") or None,
                "eigen_spin_wave_bc": stage.get("eigen_spin_wave_bc") or None,
                "eigen_spin_wave_bc_config": (
                    dict(stage.get("eigen_spin_wave_bc_config"))
                    if isinstance(stage.get("eigen_spin_wave_bc_config"), dict)
                    else None
                ),
                "eigen_magnetostatic_bc": stage.get("eigen_magnetostatic_bc") or None,
                "eigen_solver_rtol": _eigen_solver_rtol_or_none(
                    stage.get("eigen_solver_rtol")
                    if stage.get("eigen_solver_rtol") not in (None, "")
                    else stage.get("eigen_solver_residual_tolerance"),
                    "SceneDocument.study.stages.eigen_solver_rtol",
                ),
                "eigen_solver_max_outer_iterations": _positive_fem_eigen_iterations_or_none(
                    stage.get("eigen_solver_max_outer_iterations"),
                    "SceneDocument.study.stages.eigen_solver_max_outer_iterations",
                ),
                "eigen_solver_max_linear_iterations": _positive_fem_eigen_iterations_or_none(
                    stage.get("eigen_solver_max_linear_iterations"),
                    "SceneDocument.study.stages.eigen_solver_max_linear_iterations",
                ),
                **{
                    key: copy.deepcopy(stage[key])
                    for key in (
                        "mechanics", "elastic_rtol", "mechanical_solver", "mechanical_scheme",
                        "mechanical_dt", "mechanical_layout", "rho_inf", "kinematics",
                        "newton_max_iterations", "newton_rtol",
                        "newton_atol", "load_steps", "include_mechanics", "equilibrium_mechanics",
                        "mechanical_damping_policy", "eigen_include_mechanics",
                        "eigen_equilibrium_mechanics", "eigen_mechanical_damping_policy",
                        "frequency_include_mechanics", "frequency_equilibrium_mechanics",
                        "frequency_mechanical_damping_policy", "frequency_damping_policy",
                        "damping_policy",
                        "stage_id", "enabled",
                        "field_min_mT", "field_max_mT", "field_step_mT", "field_values_mT",
                        "field_unit_provenance", "direction", "orientation",
                        "measurement_axis", "angular_family", "initial_protocol",
                        "initial_state_ref", "saturation", "branch_mode",
                        "settle_pipeline", "storage", "field_schedule",
                        "schedule_refinements", "adaptive_refinement",
                        "auto_field_schedule", "minor_loops", "record_electrical",
                        "per_layer_magnetization", "dc_bias_current", "circuit_id",
                        "bias_field_mT", "supervisor", "hysteresis_torque_tolerance",
                        "mode_tracking",
                    )
                    if key in stage
                },
            }
            for stage in (builder.get("stages") or [])
        ],
        "study_pipeline": builder.get("study_pipeline"),
        "table_autosave": builder.get("table_autosave"),
        "output_storage": builder.get("output_storage"),
        "initial_state": builder.get("initial_state"),
        "geometries": builder.get("geometries") or [],
        "hidden_scene_object_ids": builder["hidden_scene_object_ids"],
        "scene_object_notes": dict(builder.get("scene_object_notes") or {}),
        "material_assets": builder.get("material_assets"),
        "couplings": builder.get("couplings") or [],
        "field_drives": builder.get("field_drives") or [],
        "mask_field_drives": builder.get("mask_field_drives") or [],
        "planar_monitors": builder.get("planar_monitors") or [],
        "texture_monitors": builder.get("texture_monitors") or [],
        "current_modules": builder.get("current_modules") or [],
        "excitation_analysis": builder.get("excitation_analysis"),
    }
    if "shared_domain_mesh_source" in builder:
        overrides["shared_domain_mesh_source"] = copy.deepcopy(builder["shared_domain_mesh_source"])
    mesh_override = overrides["mesh"]
    if mesh.get("build_requested") is True and not builder.get("fem_domain_mesh"):
        mesh_override["build_requested"] = True
    for key in (
        "source",
        "domain_mesh_mode",
        "domain_mesh_source",
        "domain_region_markers",
        "domain_object_region_markers",
    ):
        if key in mesh and mesh[key] is not None:
            mesh_override[key] = copy.deepcopy(mesh[key])
    if builder.get("fem_domain_mesh") is not None:
        overrides["fem_domain_mesh"] = copy.deepcopy(builder["fem_domain_mesh"])
    raw_study = scene.get("study")
    if isinstance(raw_study, Mapping) and "thermal_noise" in raw_study:
        overrides["thermal_noise"] = canonical_thermal_noise(raw_study["thermal_noise"])
    if isinstance(raw_study, Mapping) and "visualization_hint" in raw_study:
        visualization_hint = raw_study.get("visualization_hint")
        if visualization_hint is not None:
            if not isinstance(visualization_hint, Mapping):
                raise ValueError(
                    "SceneDocument.study.visualization_hint must be an object"
                )
            unsupported_visualization_fields = sorted(
                str(name)
                for name in set(visualization_hint) - {"airbox", "material_constitutive"}
            )
            if unsupported_visualization_fields:
                names = ", ".join(unsupported_visualization_fields)
                raise ValueError(
                    "SceneDocument.study.visualization_hint has unsupported fields: "
                    f"{names}"
                )
            if "visualization_hint" in builder:
                overrides["visualization_hint"] = copy.deepcopy(
                    builder["visualization_hint"]
                )
            else:
                overrides["visualization_hint"] = {}
    if isinstance(raw_study, Mapping) and "pbc" in raw_study:
        # Missing is no override; explicit null intentionally clears PBC.
        overrides["pbc"] = copy.deepcopy(builder["pbc"])
    _copy_present_collection(builder, overrides, "selections")
    _copy_present_collection(builder, overrides, "magnetization_constraints")
    _copy_present_collection(builder, overrides, "spin_torques")
    _copy_present_collection(builder, overrides, "spin_transports")
    _copy_present_collection(builder, overrides, "oersted_terms")
    _copy_present_collection(builder, overrides, "field_drives")
    _copy_present_collection(builder, overrides, "mask_field_drives")
    _copy_present_collection(builder, overrides, "antenna_port_modes")
    _copy_present_collection(builder, overrides, "antenna_field_solve_stages")
    _copy_present_collection(builder, overrides, "antenna_target_projections")
    _copy_present_collection(builder, overrides, "solved_antenna_drives")
    _copy_present_collection(builder, overrides, "antenna_spectrum_requests")
    _copy_present_collection(builder, overrides, "elasticity_modules")
    _copy_present_collection(builder, overrides, "magnetoelastic_modules")
    _copy_present_collection(builder, overrides, "piezoelectric_modules")
    _copy_present_collection(builder, overrides, "electric_bcs")
    _copy_present_collection(builder, overrides, "acoustic_drives")
    _copy_present_collection(builder, overrides, "mechanical_bcs")
    _copy_present_collection(builder, overrides, "mechanical_interfaces")
    _copy_present_collection(builder, overrides, "mechanical_loads")
    _copy_present_collection(builder, overrides, "tunnel_barriers")
    _copy_present_collection(builder, overrides, "exchange_bias_interfaces")
    _copy_present_collection(builder, overrides, "interfacial_anisotropies")
    _copy_present_collection(builder, overrides, "external_circuits")
    if "fdm" in builder:
        fdm = copy.deepcopy(builder.get("fdm"))
        if isinstance(fdm, dict):
            aliases: dict[str, str] = {}
            for geometry in builder.get("geometries") or []:
                if not isinstance(geometry, dict):
                    continue
                name = geometry.get("name") or geometry.get("object_id") or geometry.get("id")
                if name is None:
                    continue
                for alias in (
                    geometry.get("object_id"),
                    geometry.get("id"),
                    geometry.get("region_name"),
                ):
                    if alias is not None:
                        aliases[str(alias)] = str(name)
            for grid_key in ("per_magnet", "per_object_grid"):
                raw_grid = fdm.get(grid_key)
                if isinstance(raw_grid, dict):
                    fdm[grid_key] = {
                        aliases.get(str(key), str(key)): value
                        for key, value in raw_grid.items()
                    }
        overrides["fdm"] = fdm
    overrides.update(validate_execution_intent_fields(builder, context="SceneDocument.study"))
    overrides.update(_execution_profile_fields(builder, "SceneDocument.study"))
    overrides.update(_compute_resources_fields(builder, "SceneDocument.study"))
    return overrides


def _stage_adaptive_timestep_override(value: Any) -> dict[str, Any] | None:
    if not isinstance(value, dict):
        return None
    override = {
        key: _number_or_none(value.get(key))
        for key in (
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
        if key in value
    }
    if "tolerance_mode" in value:
        override["tolerance_mode"] = value.get("tolerance_mode")
    return override


def _number_or_none(value: Any) -> float | str | None:
    if value is None:
        return None
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        if stripped.lower() == "auto":
            return "auto"
        try:
            return float(stripped)
        except ValueError:
            return None
    if isinstance(value, (int, float)):
        return float(value)
    return None


def _number_or_auto(value: Any) -> float | str | None:
    return _number_or_none(value)


def _positive_integer_or_none(value: object, context: str) -> int | None:
    if value is None:
        return None
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            value = int(stripped)
        except ValueError as error:
            raise ValueError(f"{context} must be a positive integer") from error
    return _positive_integer(value, context)


def _positive_fem_eigen_iterations_or_none(value: object, context: str) -> int | None:
    if value is None or (isinstance(value, str) and value == ""):
        return None
    if isinstance(value, str):
        try:
            value = int(value)
        except ValueError as error:
            raise ValueError(f"{context} must be a positive integer") from error
    result = _positive_integer(value, context)
    if result > _MAX_FEM_EIGEN_SOLVER_ITERATIONS:
        raise ValueError(
            f"{context} must fit the native signed iteration limit "
            f"(<= {_MAX_FEM_EIGEN_SOLVER_ITERATIONS})"
        )
    return result


def _eigen_solver_rtol_or_none(value: object, context: str) -> float | None:
    if value is None or (isinstance(value, str) and value == ""):
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float, str)):
        raise ValueError(f"{context} must be a finite positive number")
    try:
        result = float(value)
    except (OverflowError, TypeError, ValueError) as error:
        raise ValueError(f"{context} must be a finite positive number") from error
    if not math.isfinite(result) or result <= 0.0:
        raise ValueError(f"{context} must be a finite positive number")
    return result


def _int_or_none(value: Any) -> int | None:
    if value is None:
        return None
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            return int(stripped)
        except ValueError:
            return None
    if isinstance(value, (int, float)):
        return int(value)
    return None


def _eigen_count_override(stage: Mapping[str, Any]) -> int | None:
    value = stage.get("eigen_count")
    if value is None or (isinstance(value, str) and not value.strip()):
        return None
    if isinstance(value, bool):
        raise ValueError("eigen_count must be a positive integer")
    try:
        numeric = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError("eigen_count must be a positive integer") from exc
    if not math.isfinite(numeric) or numeric < 1 or int(numeric) != numeric:
        raise ValueError("eigen_count must be a positive integer")
    return int(numeric)
