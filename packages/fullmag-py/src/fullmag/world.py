"""Flat mumax-inspired scripting API.

Provides global-state convenience functions that build a ``Problem`` internally.
Advanced users and multi-magnet problems can still use the class-based API directly.

Usage::

    import fullmag as fm

    fm.engine("fdm")
    fm.device("cuda:0")
    fm.cell(5e-9, 5e-9, 10e-9)

    layer = fm.geometry(fm.Box(1000e-9, 1000e-9, 10e-9))
    layer.Ms    = 800e3
    layer.Aex   = 13e-12
    layer.alpha = 0.5
    layer.m     = fm.texture.uniform(1, 0, 0)

    fm.save("m", every=50e-12)
    fm.run(5e-10)

Multi-magnet example::

    py = fm.geometry(fm.Box(1000e-9, 1000e-9, 10e-9), name="py")
    py.Ms = 800e3; py.Aex = 13e-12; py.alpha = 0.5

    co = fm.geometry(fm.Box(1000e-9, 1000e-9, 5e-9).translate(0, 0, 7.5e-9), name="co")
    co.Ms = 1400e3; co.Aex = 30e-12; co.alpha = 0.02
"""

from __future__ import annotations

import copy
import functools
import json
import asyncio
import math
import os
import sys
import threading
import warnings
from contextlib import contextmanager
from dataclasses import dataclass, field, replace
from contextvars import ContextVar, Token
from pathlib import Path
from typing import Annotated, Any, Callable, Generic, Iterator, Literal, Mapping, Sequence, TypeVar, cast

from fullmag.runtime.static_field_probe import (
    B_FIELD_ALIASES as _B_ALIAS_TO_H,
    MU_0 as _MU_0,
    canonical_probe_quantity,
    read_static_field_average,
)
from fullmag._material_versions import PublishedMaterialVersion
from fullmag._progress import emit_progress
from fullmag._schema_meta import ParamMeta, inherit_doc
from fullmag.meshing._curved_operations import CURVED_OPERATIONS, normalize_operation as _normalize_curved_operation
from fullmag.meshing._gmsh_types import _NEUTRAL_OBJECT_MESH_CONTROLS, _is_default_mesh_control
from fullmag._validation import (
    SamplingPeriod,
    as_vector3,
    parse_integer,
    require_non_empty,
    require_non_negative,
    require_positive,
)
from fullmag.model.antenna import (
    AntennaFieldSolutionRef,
    AntennaFieldSolveStage,
    AntennaFieldSource,
    Antenna,
    AntennaStageOutputRef,
    AntennaTargetProjection,
    AntennaPortMode,
    AntennaSpectrumRequest,
    DriveActivation,
    FieldTarget,
    RegionalFieldDrive,
    RfDrive,
    SolvedAntennaDrive,
    SpinWaveExcitationAnalysis,
)
from fullmag.model.absorbing_boundary import AbsorbingBoundaryLayer, AbsorbingBoundaryLayers, SpatialAbsorbingLayer
from fullmag.model.mask_field_drive import MaskAntenna
from fullmag.model.vector_mask import VectorMask
from fullmag.model.antenna_inventory import AntennaAuthoringInventory
from fullmag.model.couplings import (
    CouplingEndpoint,
    CouplingRegistry,
    InterlayerExchangeCoupling,
)
from fullmag.model.circuit import ExternalCircuit
from fullmag.model.mtj import (
    ExchangeBiasInterface,
    InterfacialAnisotropy,
    SurfaceSelector,
    TunnelBarrierInterface,
)
from fullmag.model.constraints import FrozenSpins, merge_constraint_stage_ids
from fullmag.model.current_transport import (
    ChargeBoundary,
    ChargePotentialGauge,
    ChargeSolverPolicy,
    ChargeTransportMaterialAssignment,
    ConservativeCurrentView,
    ExternalLeadCurrentSource,
    ExternalLeadPreparation,
    NormalCurrentElectrode,
    StructuredCurrentClosure,
    CurrentTransport,
)
from fullmag.model.energy import (
    AirBoxPolicy,
    BulkDMI,
    Constant,
    Demag,
    DipolarTipField,
    Exchange,
    InterfacialDMI,
    RotatedInterfacialDMI,
    OerstedCylinder,
    OerstedField,
    TimeDependence,
    ThermalNoise,
    Zeeman,
)
from fullmag.model.spin_torque import (
    DriftDiffusionSpinTorque,
    InterfaceCppSTT,
    PrescribedSpinOrbitTorque,
    SlonczewskiSTT,
    SpinOrbitTorque,
    SpinTorqueModule,
    TimeEnvelope,
    ZhangLiSTT,
    RegionRef,
)
from fullmag.model.spin_transport import (
    DriftDiffusionSpinTorque as CanonicalDriftDiffusionSpinTorque,
    SpinDriftDiffusion,
)
from fullmag.model.dynamics import (
    ADAPTIVE_INTEGRATORS,
    INTEGRATOR_ALIASES,
    SUPPORTED_INTEGRATORS,
    AdaptiveTimestep,
    DEFAULT_GAMMA,
    FieldRefreshPolicy,
    LLBDynamics,
    LLG,
    MagneticDynamics,
)
from fullmag.model.mechanics import (
    AcousticDrive,
    CrystalOrientation,
    ElasticMaterial,
    Elasticity,
    ElectricBoundary,
    EquilibriumMechanicalState,
    HarmonicSurfaceTraction,
    IdtSurfaceTraction,
    KelvinVoigtDamping,
    MagnetoelasticCoupling,
    MagnetoelasticMaterial,
    MassProportionalDamping,
    MechanicalBoundaryCondition,
    MechanicalLoad,
    ObjectElasticityModule,
    ObjectMagnetoelasticModule,
    ObjectPiezoelectricModule,
    PicosecondLaserStrain,
    PiezoelectricMaterial,
    Piezoelectricity,
    RayleighDamping,
    SchoenbergInterface,
    coupling_to_catalog_properties,
    elasticity_to_catalog_properties,
)
from fullmag.model.outputs import FourierProjection, ModalStorageProfile, SaveEigenDiagnostics, SaveField, SaveScalar, SaveSpectrum, SaveMode, SaveDispersion, SaveResponse, Snapshot, parse_snapshot_quantity, validate_modal_storage_profile
from fullmag.model.planar_monitor import (
    PlanarMonitor,
    StudyMonitorRegistry,
)
from fullmag.model.texture_monitor import (
    TextureMonitor,
    TextureMonitorConfig,
    TextureSupportSpec,
)
from fullmag.model.output_storage import OutputStorage
from fullmag.model.compute_resources import ComputeResources
from fullmag.model.execution_profile import ExecutionProfile, ExecutionRequestLayer, _parallel_execution_lane
from fullmag.model.study import (
    DispersiveNep,
    FieldOnly,
    DEFAULT_RELAXATION_TORQUE_TOLERANCE_T,
    AdaptiveRefinement,
    AutoFieldSchedule,
    AdaptiveFieldStep,
    GrainsPreset,
    HysteresisSupervisor,
    IsothermalPolicy,
    NucleationSpot,
    SaddleProbe,
    SupervisorBudget,
    ThermalKickPolicy,
    Eigenmodes,
    FloquetStability,
    NonlinearDispersion,
    NonlinearAutoOscillator,
    NonlinearFrequencyResponse,
    _normalize_floquet_arc_step_selector,
    _normalize_floquet_modulation_q_grid,
    _normalize_optional_mechanical_layout,
    _normalize_optional_rho_inf,
    _validate_floquet_waveguide_q_grid,
    PalcContinuationPolicy,
    WaveguideOrbit,
    FieldOrientation,
    FieldWindow,
    HysteresisAngularFamily,
    FrequencyResponse,
    HysteresisStorage,
    MeasurementAxis,
    MinorLoop,
    PiecewiseFieldSchedule,
    FemEigenSolverPolicy,
    FrequencyResponseSolverPolicy,
    SpatialRfProfile,
    GammaResponseAnalysis,
    FiniteKResponseAnalysis,
    MechanicalLayoutLiteral,
    RelaxStop,
    Relaxation,
    SaturationProbe,
    SettlePipeline,
    SettleTree,
    StageAutosave,
    TableAutosave,
    TimeEvolution,
    AntennaFieldSolve,
    DEFAULT_RELAXATION_MAX_STEPS,
    DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM,
)
from fullmag.model.structure import (
    Ferromagnet,
    MagnetizationAssignment,
    Material,
    MaterialParameterAssignment,
    MaterialParameterField,
    ObjectRegion,
    Region,
    StrainThermodynamicLaw,
    Thermodynamics,
    VoronoiParameterField,
)
from fullmag.model.problem import (
    BackendTarget,
    build_geometry_assets_for_request,
    compute_coaxial_spacer_metadata,
    DeviceTarget,
    DiscretizationHints,
    ExecutionMode,
    ExecutionPrecision,
    FdmPbc,
    ParallelExecutionPolicy,
    Problem,
    resolve_geometry_sources,
    RuntimeSelection,
)
from fullmag.model.parameters import (
    ParameterDefinition,
    ParameterExpression,
    ParameterLibrary,
)
from fullmag.model.discretization import (
    validate_fem_magnetization_order,
    FemP2Formulation,
    validate_fem_p2_formulation,
    validate_fem_geometry_order,
    FDM,
    FDMGrid,
    FEM,
    FDMDemag,
    FemLinearSolverPolicy,
    _MESH_SIZE_PRESET_ALIASES,
)
from fullmag.model.geometry import Box, Translate
from fullmag.model.eigen import BiasFieldSweep, BlochBasis, ModeTracking, serialize_dispersion_validation, serialize_k0_kittel_validation
from fullmag.model.sweep import (
    AdaptiveBisectionPolicy,
    FieldRetention,
    MAX_SWEEP_NESTING_DEPTH,
    ParametricModeTracking,
    STUDY_PIPELINE_VERSION_V3,
    SweepAxis,
    SweepComputeRouting,
    SweepLoopSpec,
    SweepParamRef,
    SweepScope,
    SweepStatePolicy,
    infer_pipelined_continuation_split,
)

VISUALIZATION_MODE = ("surface", "vectors", "wireframe", "surface+edges", "points")
SURFACE_COLOR_SOURCE = (
    "solid",
    "orientation",
    "component_x",
    "component_y",
    "component_z",
    "magnitude",
    "colormap",
)
GEOMETRY_SCOPE = ("surface", "full")
VECTOR_DOMAIN = ("auto", "magnetic_only", "full_domain", "airbox_only")
VECTOR_COLOR_MODE = ("orientation", "x", "y", "z", "magnitude", "monochrome")
FIELD_COMPONENT = ("x", "y", "z", "magnitude")

VisualizationModeLiteral = Literal["surface", "vectors", "wireframe", "surface+edges", "points"]
SurfaceColorSourceLiteral = Literal[
    "solid",
    "orientation",
    "component_x",
    "component_y",
    "component_z",
    "magnitude",
    "colormap",
]
GeometryScopeLiteral = Literal["surface", "full"]
VectorDomainLiteral = Literal["auto", "magnetic_only", "full_domain", "airbox_only"]
VectorColorModeLiteral = Literal["orientation", "x", "y", "z", "magnitude", "monochrome"]
FieldComponentLiteral = Literal["x", "y", "z", "magnitude"]
IntegratorLiteral = Literal["heun", "rk4", "rk23", "rk45", "abm3", "coupled_imex_ark2", "auto"]
RelaxationAlgorithmLiteral = Literal[
    "llg_overdamped",
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
    "tangent_newton",
]

_MESH_SIZE_CALIBRATIONS = (
    "general_physics",
    "micromagnetics_static",
    "micromagnetics_relaxation",
    "micromagnetics_frequency_domain",
    "magnetostatics_dominated",
    "imported_surface_cleanup",
)
_MESH_SIZE_PRESETS = (
    "extremely_fine",
    "extra_fine",
    "finer",
    "fine",
    "normal",
    "coarse",
    "coarser",
    "extra_coarse",
    "extremely_coarse",
)

_MINIMIZE_METHOD_TO_ALGORITHM = {
    "bb": "projected_gradient_bb",
    "projected_gradient_bb": "projected_gradient_bb",
    "ncg": "nonlinear_cg",
    "nonlinear_cg": "nonlinear_cg",
}


def _normalize_mesh_calibration(value: str | None) -> str | None:
    if value is None:
        return None
    normalized = value.strip().lower().replace("-", "_").replace(" ", "_")
    if not normalized:
        return None
    if normalized not in _MESH_SIZE_CALIBRATIONS:
        raise ValueError(
            f"calibrate_for must be one of {_MESH_SIZE_CALIBRATIONS!r}, got {value!r}"
        )
    return normalized


def _normalize_mesh_preset(value: str | None) -> str | None:
    if value is None:
        return None
    normalized = value.strip().lower().replace("-", "_")
    if not normalized:
        return None
    normalized = _MESH_SIZE_PRESET_ALIASES.get(normalized, normalized)
    if normalized not in _MESH_SIZE_PRESETS:
        raise ValueError(f"size_preset must be one of {_MESH_SIZE_PRESETS!r}, got {value!r}")
    return normalized


def _coalesce_mesh_size_controls(
    *,
    hmax: float | str | None,
    hmin: float | None,
    maximum_element_size: float | str | None,
    minimum_element_size: float | None,
    growth_rate: float | None,
    maximum_element_growth_rate: float | None,
) -> tuple[float | str | None, float | None, float | None]:
    resolved_hmax = maximum_element_size if maximum_element_size is not None else hmax
    resolved_hmin = minimum_element_size if minimum_element_size is not None else hmin
    resolved_growth_rate = (
        maximum_element_growth_rate
        if maximum_element_growth_rate is not None
        else growth_rate
    )
    return resolved_hmax, resolved_hmin, resolved_growth_rate


def _positive_float_or_none(value: object) -> float | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        candidate = float(value)
    elif isinstance(value, str):
        stripped = value.strip()
        if not stripped or stripped == "auto":
            return None
        try:
            candidate = float(stripped)
        except ValueError:
            return None
    else:
        return None
    return candidate if math.isfinite(candidate) and candidate > 0.0 else None


def _mesh_api_migration_error(old: str, new: str) -> ValueError:
    return ValueError(
        f"{old} is no longer part of the canonical mesh DSL. Use {new}."
    )


def _validate_mesh_control_values(
    *,
    maximum_element_size: float | str | None,
    minimum_element_size: float | None,
    growth_rate: float | None,
    narrow_regions: int | None,
    context: str,
) -> None:
    if isinstance(maximum_element_size, str) and maximum_element_size != "auto":
        raise ValueError(
            f"{context}: maximum_element_size must be a positive float or \"auto\", "
            f"got {maximum_element_size!r}"
        )
    if isinstance(maximum_element_size, (int, float)):
        require_positive(float(maximum_element_size), f"{context}.maximum_element_size")
    if minimum_element_size is not None:
        require_positive(float(minimum_element_size), f"{context}.minimum_element_size")
    if isinstance(maximum_element_size, (int, float)) and minimum_element_size is not None:
        if float(minimum_element_size) > float(maximum_element_size):
            raise ValueError(
                f"{context}: minimum_element_size must be <= maximum_element_size"
            )
    if growth_rate is not None:
        rate = float(growth_rate)
        if not math.isfinite(rate) or rate <= 1.0:
            raise ValueError(
                f"{context}: maximum_element_growth_rate must be finite and greater than 1.0"
            )
        if rate > 2.5:
            raise ValueError(
                f"{context}: maximum_element_growth_rate={rate:g} is outside the "
                "supported practical range 1.0-2.5"
            )
    if narrow_regions is not None:
        if isinstance(narrow_regions, bool) or not isinstance(narrow_regions, int):
            raise ValueError(f"{context}: narrow_regions must be an integer >= 0")
        if narrow_regions < 0:
            raise ValueError(f"{context}: narrow_regions must be an integer >= 0")


# ---------------------------------------------------------------------------
# Magnet handle — returned by fm.geometry()
# ---------------------------------------------------------------------------

class RegionRegistry:
    """Owner-scoped authored region registry."""

    def __init__(self, owner: "MagnetHandle") -> None:
        self._owner = owner

    def __iter__(self):
        self._owner._assert_active_context()
        return iter(self._owner._object_regions)

    def __len__(self) -> int:
        self._owner._assert_active_context()
        return len(self._owner._object_regions)

    def __contains__(self, key: object) -> bool:
        self._owner._assert_active_context()
        try:
            self[key]  # type: ignore[index]
            return True
        except (KeyError, IndexError, TypeError):
            return False

    def __getitem__(self, key: int | str) -> ObjectRegion:
        self._owner._assert_active_context()
        if isinstance(key, int):
            return self._owner._object_regions[key]
        if not isinstance(key, str):
            raise TypeError("region registry key must be an index, name, or region_id")
        for region in self._owner._object_regions:
            if region.name == key or region.region_id == key:
                return region
        raise KeyError(key)

    def keys(self) -> tuple[str, ...]:
        self._owner._assert_active_context()
        return tuple(region.name for region in self._owner._object_regions)

    def values(self) -> tuple[ObjectRegion, ...]:
        self._owner._assert_active_context()
        return tuple(self._owner._object_regions)

    def items(self) -> tuple[tuple[str, ObjectRegion], ...]:
        self._owner._assert_active_context()
        return tuple((region.name, region) for region in self._owner._object_regions)

    def allocate_region_id(self, name: str) -> str:
        self._owner._assert_active_context()
        require_non_empty(name, "name")
        candidate = f"{self._owner._name}:r{self._owner._next_region_id_index}"
        while (
            candidate in self._owner._allocated_region_ids
            or any(region.region_id == candidate for region in self._owner._object_regions)
        ):
            self._owner._next_region_id_index += 1
            candidate = f"{self._owner._name}:r{self._owner._next_region_id_index}"
        self._owner._allocated_region_ids.append(candidate)
        self._owner._next_region_id_index += 1
        return candidate

    def reserve_region_id(self, region_id: str) -> str:
        self._owner._assert_active_context()
        region_id = require_non_empty(region_id, "region_id")
        if (
            region_id in self._owner._allocated_region_ids
            or any(region.region_id == region_id for region in self._owner._object_regions)
        ):
            raise ValueError(
                f"Magnet '{self._owner._name}' already has or had a region id {region_id!r}"
            )
        self._owner._allocated_region_ids.append(region_id)
        return region_id

    def reserve_id(self, region_id: str) -> str:
        """Reserve a region id without creating a region."""
        return self.reserve_region_id(region_id)


class StudyRegionRegistry:
    """Read-only flattened authored region registry for the active study."""

    def __iter__(self):
        return iter(self.values())

    def __len__(self) -> int:
        return sum(len(magnet._object_regions) for magnet in _state._magnets)

    def __contains__(self, key: object) -> bool:
        try:
            self[key]  # type: ignore[index]
            return True
        except (KeyError, IndexError, TypeError):
            return False

    def __getitem__(self, key: int | str) -> ObjectRegion:
        regions = self.values()
        if isinstance(key, int):
            return regions[key]
        if not isinstance(key, str):
            raise TypeError("study region registry key must be an index or flattened name")
        for magnet in _state._magnets:
            for region in magnet._object_regions:
                region_id = str(region.region_id)
                region_id_suffix = region_id.split(":", 1)[1] if ":" in region_id else region_id
                if key in {
                    f"{magnet._name}/{region.name}",
                    f"{magnet._name}/{region_id_suffix}",
                    region_id,
                }:
                    return region
        raise KeyError(key)

    def keys(self) -> tuple[str, ...]:
        return tuple(
            f"{magnet._name}/{region.name}"
            for magnet in _state._magnets
            for region in magnet._object_regions
        )

    def values(self) -> tuple[ObjectRegion, ...]:
        return tuple(
            region
            for magnet in _state._magnets
            for region in magnet._object_regions
        )

    def items(self) -> tuple[tuple[str, ObjectRegion], ...]:
        return tuple(zip(self.keys(), self.values()))

    def __setitem__(self, key: object, value: object) -> None:
        raise TypeError("study.regions is read-only; edit regions through the owner object")

    def __delitem__(self, key: object) -> None:
        raise TypeError("study.regions is read-only; edit regions through the owner object")


class AlphaControl:
    """Numeric-compatible damping handle with object-scoped modules."""

    __slots__ = ("_owner",)

    def __init__(self, owner: "MagnetHandle") -> None:
        self._owner = owner

    @property
    def value(self) -> float:
        self._owner._assert_active_context()
        return self._owner._alpha_value

    def absorbing_boundary(
        self,
        parameters: AbsorbingBoundaryLayer | None = None,
        *,
        layers: Sequence[SpatialAbsorbingLayer] | None = None,
        total_width: float | None = None,
        ramp_width: float | None = None,
        max_damping: float | None = None,
        faces: Sequence[str] | None = None,
        profile: str | None = None,
        frame: str | None = None,
        expression: str | None = None,
    ) -> AbsorbingBoundaryLayer | AbsorbingBoundaryLayers:
        self._owner._assert_active_context()
        if layers is not None:
            if any(value is not None for value in (
                parameters, total_width, ramp_width, max_damping, faces, profile, frame, expression
            )):
                raise TypeError("layers cannot be combined with single-layer parameters")
            collection = AbsorbingBoundaryLayers(tuple(layers))
            self._owner._absorbing_boundary = collection
            return collection
        if parameters is not None:
            if any(
                value is not None
                for value in (total_width, ramp_width, max_damping, faces, profile, frame, expression)
            ):
                raise TypeError("absorbing_boundary accepts either parameters or keyword values, not both")
            if not isinstance(parameters, AbsorbingBoundaryLayer):
                raise TypeError("parameters must be an AbsorbingBoundaryLayer instance")
            layer = parameters
        else:
            missing = [
                name
                for name, value in (
                    ("total_width", total_width),
                    ("ramp_width", ramp_width),
                    ("max_damping", max_damping),
                )
                if value is None
            ]
            if missing:
                raise TypeError(
                    "absorbing_boundary missing required parameter(s): " + ", ".join(missing)
                )
            layer = AbsorbingBoundaryLayer(
                total_width_m=total_width,
                ramp_width_m=ramp_width,
                max_damping=max_damping,
                faces=tuple(faces) if faces is not None else ("x+",),
                profile=profile or "smootherstep",
                frame=frame or "object",
                expression=expression,
            )
        self._owner._absorbing_boundary = layer
        return layer

    def __float__(self) -> float:
        self._owner._assert_active_context()
        return self.value

    def __repr__(self) -> str:
        self._owner._assert_active_context()
        return repr(self.value)

    def __str__(self) -> str:
        self._owner._assert_active_context()
        return str(self.value)

    def __eq__(self, other: object) -> bool:
        self._owner._assert_active_context()
        try:
            return self.value == float(other)  # type: ignore[arg-type]
        except (TypeError, ValueError):
            return False

    def __format__(self, spec: str) -> str:
        self._owner._assert_active_context()
        return format(self.value, spec)


class MechanicalBoundaryHandle:
    """Object-scoped mechanical boundary condition authoring facade."""

    __slots__ = ("_owner",)

    def __init__(self, owner: "MagnetHandle | SolidHandle") -> None:
        self._owner = owner

    def _owner_object_id(self) -> str:
        oid = getattr(self._owner, "_object_id", None)
        return oid if oid is not None else self._owner._name

    def _qualify_surface(self, face: str) -> str:
        cleaned = require_non_empty(str(face), "face").strip()
        if ":" in cleaned:
            return cleaned
        return f"{self._owner_object_id()}:{cleaned}"

    def _normalize_faces(self, faces: Sequence[str] | str) -> tuple[str, ...]:
        if isinstance(faces, str):
            raw = (faces,)
        else:
            raw = tuple(faces)
        if not raw:
            raise ValueError("faces must contain at least one boundary surface name")
        return tuple(self._qualify_surface(face) for face in raw)

    def _append(self, bcs: Sequence[MechanicalBoundaryCondition]) -> list[MechanicalBoundaryCondition]:
        self._owner._assert_active_context()
        result = list(bcs)
        _state._mechanical_bcs.extend(result)
        return result

    def clamped(self, faces: Sequence[str] | str) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [MechanicalBoundaryCondition("clamped", surface) for surface in self._normalize_faces(faces)]
        )

    def traction_free(self, faces: Sequence[str] | str) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [
                MechanicalBoundaryCondition("traction_free", surface)
                for surface in self._normalize_faces(faces)
            ]
        )

    def prescribed_displacement(
        self,
        faces: Sequence[str] | str,
        *,
        u: Sequence[float],
    ) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [
                MechanicalBoundaryCondition("prescribed_displacement", surface, u=u)
                for surface in self._normalize_faces(faces)
            ]
        )

    def prescribed_traction(
        self,
        faces: Sequence[str] | str,
        *,
        t: Sequence[float],
    ) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [
                MechanicalBoundaryCondition("prescribed_traction", surface, t=t)
                for surface in self._normalize_faces(faces)
            ]
        )

    def roller_symmetry(self, faces: Sequence[str] | str) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [
                MechanicalBoundaryCondition("roller_symmetry", surface)
                for surface in self._normalize_faces(faces)
            ]
        )

    def lysmer_kuhlemeyer(self, faces: Sequence[str] | str) -> list[MechanicalBoundaryCondition]:
        return self._append(
            [
                MechanicalBoundaryCondition("lysmer_kuhlemeyer", surface)
                for surface in self._normalize_faces(faces)
            ]
        )

    def periodic(self, *, pair_id: str) -> MechanicalBoundaryCondition:
        bc = MechanicalBoundaryCondition("periodic", pair_id=pair_id)
        self._append([bc])
        return bc

    def ade_cfs_pml(
        self,
        *,
        faces: Sequence[str],
        width_m: float,
        target_reflection: float,
        f0_hz: float,
    ) -> MechanicalBoundaryCondition:
        bc = MechanicalBoundaryCondition(
            "ade_cfs_pml",
            faces=self._normalize_faces(faces),
            width_m=width_m,
            target_reflection=target_reflection,
            f0_hz=f0_hz,
        )
        self._append([bc])
        return bc


class ElectricBoundaryHandle:
    """Object-scoped quasi-electrostatic / piezoelectric boundary authoring facade."""

    __slots__ = ("_owner",)

    def __init__(self, owner: "MagnetHandle | SolidHandle") -> None:
        self._owner = owner

    def _owner_object_id(self) -> str:
        oid = getattr(self._owner, "_object_id", None)
        return oid if oid is not None else self._owner._name

    def _qualify_surface(self, face: str) -> str:
        cleaned = require_non_empty(str(face), "face").strip()
        if ":" in cleaned:
            return cleaned
        return f"{self._owner_object_id()}:{cleaned}"

    def _normalize_faces(self, faces: Sequence[str] | str) -> tuple[str, ...]:
        raw = (faces,) if isinstance(faces, str) else tuple(faces)
        if not raw:
            raise ValueError("faces must contain at least one boundary surface name")
        return tuple(self._qualify_surface(face) for face in raw)

    def _append(self, bcs: Sequence[ElectricBoundary]) -> list[ElectricBoundary]:
        self._owner._assert_active_context()
        result = list(bcs)
        _state._electric_bcs.extend(result)
        return result

    def grounded(self, faces: Sequence[str] | str) -> list[ElectricBoundary]:
        """Ground one or more faces (short-circuit ``phi_e = 0``)."""
        return self._append(
            [ElectricBoundary.grounded(surface) for surface in self._normalize_faces(faces)]
        )

    def short_circuit(self, faces: Sequence[str] | str) -> list[ElectricBoundary]:
        """Alias for ``grounded(faces)`` (short-circuit ``phi_e = 0``)."""
        return self.grounded(faces)

    def open_circuit(self, faces: Sequence[str] | str) -> list[ElectricBoundary]:
        """Set electrically open-circuit insulating boundary (``D · n = 0``)."""
        return self._append(
            [ElectricBoundary.open_circuit(surface) for surface in self._normalize_faces(faces)]
        )

    def dirichlet(
        self,
        faces: Sequence[str] | str,
        *,
        voltage_v: float | None = None,
        voltage: float | None = None,
        phi_e: float | None = None,
        voltage_phasor_v: Sequence[float] | None = None,
        envelope: TimeEnvelope | None = None,
    ) -> list[ElectricBoundary]:
        """Apply a prescribed Dirichlet potential ``phi_e = V(t)`` on one or more faces."""
        return self._append(
            [
                ElectricBoundary.dirichlet(
                    surface,
                    voltage_v=voltage_v,
                    voltage=voltage,
                    phi_e=phi_e,
                    voltage_phasor_v=voltage_phasor_v,
                    envelope=envelope,
                )
                for surface in self._normalize_faces(faces)
            ]
        )

    def voltage(
        self,
        faces: Sequence[str] | str,
        voltage_v: float,
        *,
        voltage_phasor_v: Sequence[float] | None = None,
        envelope: TimeEnvelope | None = None,
    ) -> list[ElectricBoundary]:
        """Shorthand for ``dirichlet(faces, voltage_v=...)``."""
        return self.dirichlet(
            faces,
            voltage_v=voltage_v,
            voltage_phasor_v=voltage_phasor_v,
            envelope=envelope,
        )

    def floating_electrode(
        self,
        face: str,
        *,
        electrode_id: str,
        total_charge_c: float = 0.0,
    ) -> ElectricBoundary:
        """Attach a floating equipotential electrode with prescribed free charge ``Q_0`` [C]."""
        bc = ElectricBoundary.floating_electrode(
            self._qualify_surface(face),
            electrode_id=electrode_id,
            total_charge_c=total_charge_c,
        )
        self._append([bc])
        return bc

    def idt_voltage(
        self,
        *,
        drive_id: str,
        surface: str,
        center_m: Sequence[float],
        direction: Sequence[float],
        pitch_m: float,
        finger_pairs: int,
        aperture_m: float,
        voltage_amplitude_v: float,
        frequency_hz: float,
        metallization_ratio: float = 0.5,
        voltage_phasor_v: Sequence[float] | None = None,
        phase_rad: float = 0.0,
        bipolar: bool = True,
        envelope: TimeEnvelope | None = None,
    ) -> ElectricBoundary:
        """Attach an alternating-finger IDT electrode voltage drive to this object."""
        bc = ElectricBoundary.idt_voltage(
            drive_id=drive_id,
            object_id=self._owner_object_id(),
            surface=self._qualify_surface(surface),
            center_m=center_m,
            direction=direction,
            pitch_m=pitch_m,
            finger_pairs=finger_pairs,
            metallization_ratio=metallization_ratio,
            aperture_m=aperture_m,
            voltage_amplitude_v=voltage_amplitude_v,
            voltage_phasor_v=voltage_phasor_v,
            frequency_hz=frequency_hz,
            phase_rad=phase_rad,
            bipolar=bipolar,
            envelope=envelope,
        )
        self._append([bc])
        return bc


class SolidHandle:
    """Handle for a non-magnetic elastic solid domain (``Omega_NM``).

    Returned by ``study.solid(...)``. Supports ``.elasticity``, ``.mechanical_bc``,
    and ``.mesh``, and strictly rejects magnetic and magnetoelastic assignments.
    """

    _PUBLIC_ATTRIBUTES = frozenset({"mesh", "mechanical_bc", "electric_bc"})
    _FORBIDDEN_MAGNETIC_ATTRIBUTES = frozenset({
        "magnetoelastic",
        "Ms",
        "Aex",
        "alpha",
        "m",
        "Ku1",
        "Ku2",
        "anisU",
        "Kc1",
        "Kc2",
        "Kc3",
        "anisC1",
        "anisC2",
        "Dind",
        "Dbulk",
        "dmi_interface_normal",
    })

    def __init__(
        self,
        *,
        shape: object,
        name: str,
        object_id: str,
        geometry_name: str,
        mesh_owner: "_AuxiliaryMeshOwner",
    ) -> None:
        object.__setattr__(self, "_owner_state", _state.current())
        object.__setattr__(self, "_shape", shape)
        object.__setattr__(self, "_name", name)
        object.__setattr__(self, "_object_id", object_id)
        object.__setattr__(self, "_geometry_name", geometry_name)
        object.__setattr__(self, "_mesh_owner", mesh_owner)
        object.__setattr__(self, "_elasticity", None)
        object.__setattr__(self, "_piezoelectricity", None)
        object.__setattr__(self, "_material", None)
        object.__setattr__(self, "_material_version", None)
        object.__setattr__(self, "mesh", mesh_owner.mesh)
        object.__setattr__(self, "mechanical_bc", MechanicalBoundaryHandle(self))
        object.__setattr__(self, "electric_bc", ElectricBoundaryHandle(self))

    def _assert_active_context(self) -> None:
        if _state.current() is not self._owner_state:
            raise RuntimeError(
                f"solid handle '{self._name}' belongs to a different authoring context"
            )

    def __setattr__(self, name: str, value: object) -> None:
        if not name.startswith("_"):
            owner_state = self.__dict__.get("_owner_state")
            if owner_state is not None:
                self._assert_active_context()
            if name in self._FORBIDDEN_MAGNETIC_ATTRIBUTES:
                raise TypeError(
                    f"SolidHandle '{self._name}' represents a non-magnetic solid domain (Omega_NM) "
                    f"and cannot accept {name!r}; attach magnetic/magnetoelastic properties only to a MagnetHandle"
                )
            if name not in self._PUBLIC_ATTRIBUTES and not isinstance(
                getattr(type(self), name, None), property
            ):
                raise AttributeError(
                    f"SolidHandle does not support attribute {name!r}"
                )
        object.__setattr__(self, name, value)

    @property
    def name(self) -> str:
        self._assert_active_context()
        return self._name

    @property
    def object_id(self) -> str:
        self._assert_active_context()
        return self._object_id

    @property
    def geometry_name(self) -> str:
        self._assert_active_context()
        return self._geometry_name

    @property
    def elasticity(self) -> Elasticity | None:
        self._assert_active_context()
        return self._elasticity

    @elasticity.setter
    def elasticity(self, value: Elasticity | None) -> None:
        self._assert_active_context()
        if value is not None and not isinstance(value, Elasticity):
            raise TypeError("solid.elasticity must be an Elasticity instance or None")
        object.__setattr__(self, "_elasticity", value)

    @property
    def piezoelectricity(self) -> Piezoelectricity | None:
        """Return the piezoelectric constitutive specification attached to this solid."""
        self._assert_active_context()
        return self._piezoelectricity

    @piezoelectricity.setter
    def piezoelectricity(self, value: Piezoelectricity | None) -> None:
        self._assert_active_context()
        if value is not None and not isinstance(value, Piezoelectricity):
            raise TypeError("solid.piezoelectricity must be a Piezoelectricity instance or None")
        object.__setattr__(self, "_piezoelectricity", value)

    @property
    def material(self) -> ElasticMaterial | PiezoelectricMaterial | PublishedMaterialVersion | None:
        """Return the elastic/piezoelectric material or published elastic_solid version assigned to this solid."""
        self._assert_active_context()
        if self._material_version is not None:
            return self._material_version
        return self._material

    @material.setter
    def material(
        self,
        value: ElasticMaterial | PiezoelectricMaterial | PublishedMaterialVersion | None,
    ) -> None:
        self._assert_active_context()
        if value is None:
            object.__setattr__(self, "_material", None)
            object.__setattr__(self, "_material_version", None)
            return
        if isinstance(value, PiezoelectricMaterial):
            object.__setattr__(self, "_material", value)
            object.__setattr__(self, "_material_version", None)
            object.__setattr__(self, "_elasticity", value.to_elasticity())
            object.__setattr__(self, "_piezoelectricity", value.to_piezoelectricity())
            return
        if isinstance(value, ElasticMaterial):
            object.__setattr__(self, "_material", value)
            object.__setattr__(self, "_material_version", None)
            object.__setattr__(self, "_elasticity", value.to_elasticity())
            return
        if isinstance(value, PublishedMaterialVersion):
            if value.material_class != "elastic_solid":
                raise ValueError(
                    f"Cannot assign {value.material_class!r} material {value.display_name!r} to "
                    f"SolidHandle '{self._name}'; only elastic_solid materials are allowed on NonMagneticSolid"
                )
            object.__setattr__(self, "_material", value.to_material())
            object.__setattr__(self, "_material_version", value)
            object.__setattr__(self, "_elasticity", value.to_elasticity())
            return
        if isinstance(value, (Material, MagnetoelasticMaterial)):
            raise TypeError(
                f"Cannot assign {type(value).__name__} to SolidHandle '{self._name}'; "
                "only ElasticMaterial, PiezoelectricMaterial, or an elastic_solid PublishedMaterialVersion is allowed on a solid"
            )
        raise TypeError(
            "solid.material must be an ElasticMaterial, PiezoelectricMaterial, an elastic_solid PublishedMaterialVersion, or None"
        )

    def __repr__(self) -> str:
        return f"SolidHandle({self._name!r}, object_id={self._object_id!r})"


class StudyAcousticDriveRegistry:
    """Study-scoped registry for IDT, picosecond laser, and harmonic acoustic drives."""

    def _resolve_target_object_id(
        self,
        *,
        target: "MagnetHandle | SolidHandle | str | None",
        object_id: str | None,
        method: str,
    ) -> str:
        if target is not None and object_id is not None:
            raise TypeError(f"{method}() accepts either target or object_id, not both")
        if target is None and object_id is None:
            raise TypeError(f"{method}() requires target")
        if target is not None:
            if isinstance(target, MagnetHandle):
                target._assert_active_context()
                return target._object_id if target._object_id is not None else target._name
            if isinstance(target, SolidHandle):
                target._assert_active_context()
                return target._object_id
            if isinstance(target, str):
                resolved = require_non_empty(target, "target")
            else:
                raise TypeError(f"{method}(target=...) expects MagnetHandle or SolidHandle")
        else:
            resolved = require_non_empty(object_id, "object_id")
        known_ids = {
            *(m._object_id if m._object_id is not None else m._name for m in _state._magnets),
            *_state._auxiliary_geometry_object_ids.values(),
        }
        if resolved not in known_ids:
            raise ValueError(f"{method}() references unknown object_id {resolved!r}")
        return resolved

    def _register(self, drive: AcousticDrive) -> AcousticDrive:
        if any(existing.drive_id == drive.drive_id for existing in _state._acoustic_drives):
            raise ValueError(f"duplicate acoustic drive id {drive.drive_id!r}")
        _state._acoustic_drives.append(drive)
        return drive

    def add_idt(
        self,
        *,
        drive_id: str,
        target: "MagnetHandle | SolidHandle | str | None" = None,
        object_id: str | None = None,
        surface: str,
        center_m: Sequence[float] | None = None,
        center: Sequence[float] | None = None,
        direction: Sequence[float],
        pitch_m: float,
        finger_pairs: int,
        metallization_ratio: float = 0.5,
        aperture_m: float,
        traction_amplitude_pa: Sequence[float],
        frequency_hz: float,
        phase_rad: float = 0.0,
        envelope: TimeEnvelope | Mapping[str, object] | None = None,
    ) -> IdtSurfaceTraction:
        resolved_oid = self._resolve_target_object_id(
            target=target, object_id=object_id, method="add_idt"
        )
        if center_m is not None and center is not None:
            raise TypeError("add_idt() accepts either center_m or center, not both")
        resolved_center = center_m if center_m is not None else center
        if resolved_center is None:
            raise TypeError("add_idt() requires center_m")
        drive = IdtSurfaceTraction(
            drive_id=drive_id,
            object_id=resolved_oid,
            surface=surface,
            center_m=resolved_center,
            direction=direction,
            pitch_m=pitch_m,
            finger_pairs=finger_pairs,
            metallization_ratio=metallization_ratio,
            aperture_m=aperture_m,
            traction_amplitude_pa=traction_amplitude_pa,
            frequency_hz=frequency_hz,
            phase_rad=phase_rad,
            envelope=envelope,
        )
        self._register(drive)
        return drive

    def add_picosecond_strain(
        self,
        *,
        drive_id: str,
        target: "MagnetHandle | SolidHandle | str | None" = None,
        object_id: str | None = None,
        surface: str,
        sigma_peak_pa: float,
        absorption_depth_m: float,
        spot_radius_m: float | None = None,
        t0_s: float,
        tau_rise_s: float,
        tau_cool_s: float,
    ) -> PicosecondLaserStrain:
        resolved_oid = self._resolve_target_object_id(
            target=target, object_id=object_id, method="add_picosecond_strain"
        )
        drive = PicosecondLaserStrain(
            drive_id=drive_id,
            object_id=resolved_oid,
            surface=surface,
            sigma_peak_pa=sigma_peak_pa,
            absorption_depth_m=absorption_depth_m,
            spot_radius_m=spot_radius_m,
            t0_s=t0_s,
            tau_rise_s=tau_rise_s,
            tau_cool_s=tau_cool_s,
        )
        self._register(drive)
        return drive

    def add_harmonic_traction(
        self,
        *,
        drive_id: str,
        target: "MagnetHandle | SolidHandle | str | None" = None,
        object_id: str | None = None,
        surface: str,
        traction_phasor_pa: Sequence[Sequence[float]],
    ) -> HarmonicSurfaceTraction:
        resolved_oid = self._resolve_target_object_id(
            target=target, object_id=object_id, method="add_harmonic_traction"
        )
        drive = HarmonicSurfaceTraction(
            drive_id=drive_id,
            object_id=resolved_oid,
            surface=surface,
            traction_phasor_pa=traction_phasor_pa,
        )
        self._register(drive)
        return drive

    def __len__(self) -> int:
        return len(_state._acoustic_drives)

    def __iter__(self):
        return iter(_state._acoustic_drives)

    def __getitem__(self, index: int) -> AcousticDrive:
        return _state._acoustic_drives[index]


class StudyMechanicalInterfaceRegistry:
    """Study-scoped registry for compliant Schoenberg linear-slip acoustic interfaces."""

    def _resolve_object_id(self, target: object, field_name: str, method: str) -> str:
        if isinstance(target, MagnetHandle):
            target._assert_active_context()
            return target._object_id if target._object_id is not None else target._name
        if isinstance(target, SolidHandle):
            target._assert_active_context()
            return target._object_id
        if isinstance(target, str):
            resolved = require_non_empty(target, field_name)
        else:
            raise TypeError(
                f"{method}({field_name}=...) expects MagnetHandle, SolidHandle, or object ID string"
            )
        known_ids = {
            *(m._object_id if m._object_id is not None else m._name for m in _state._magnets),
            *_state._auxiliary_geometry_object_ids.values(),
        }
        if known_ids and resolved not in known_ids:
            raise ValueError(f"{method}() references unknown object_id {resolved!r}")
        return resolved

    def _register(self, iface: SchoenbergInterface) -> SchoenbergInterface:
        if not isinstance(iface, SchoenbergInterface):
            raise TypeError("mechanical interface must be a SchoenbergInterface instance")
        if any(existing.id == iface.id for existing in _state._mechanical_interfaces):
            raise ValueError(f"duplicate mechanical interface id {iface.id!r}")
        pair = (
            (iface.object_a, iface.object_b)
            if iface.object_a <= iface.object_b
            else (iface.object_b, iface.object_a)
        )
        for existing in _state._mechanical_interfaces:
            ep = (
                (existing.object_a, existing.object_b)
                if existing.object_a <= existing.object_b
                else (existing.object_b, existing.object_a)
            )
            if ep == pair:
                raise ValueError(
                    f"duplicate mechanical interface pair {pair!r} (already registered as {existing.id!r})"
                )
        _state._mechanical_interfaces.append(iface)
        return iface

    def add(self, interface: SchoenbergInterface) -> SchoenbergInterface:
        """Register a pre-built :class:`SchoenbergInterface`."""
        return self._register(interface)

    def add_schoenberg(
        self,
        id: str,
        object_a: "MagnetHandle | SolidHandle | str",
        object_b: "MagnetHandle | SolidHandle | str",
        *,
        k_n: float,
        k_t: float | None = None,
        k_t1: float | None = None,
        k_t2: float | None = None,
        d_n: float = 0.0,
        d_t: float | None = None,
        d_t1: float | None = None,
        d_t2: float | None = None,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        oid_a = self._resolve_object_id(object_a, "object_a", "add_schoenberg")
        oid_b = self._resolve_object_id(object_b, "object_b", "add_schoenberg")
        iface = SchoenbergInterface(
            id=id,
            object_a=oid_a,
            object_b=oid_b,
            k_n=k_n,
            k_t=k_t,
            k_t1=k_t1,
            k_t2=k_t2,
            d_n=d_n,
            d_t=d_t,
            d_t1=d_t1,
            d_t2=d_t2,
            normal=normal,
            tangent_axis=tangent_axis,
        )
        return self._register(iface)

    def add_from_compliance(
        self,
        id: str,
        object_a: "MagnetHandle | SolidHandle | str",
        object_b: "MagnetHandle | SolidHandle | str",
        *,
        z_n: float,
        z_t: float | None = None,
        z_t1: float | None = None,
        z_t2: float | None = None,
        d_n: float = 0.0,
        d_t: float | None = None,
        d_t1: float | None = None,
        d_t2: float | None = None,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        oid_a = self._resolve_object_id(object_a, "object_a", "add_from_compliance")
        oid_b = self._resolve_object_id(object_b, "object_b", "add_from_compliance")
        iface = SchoenbergInterface.from_compliance(
            id=id,
            object_a=oid_a,
            object_b=oid_b,
            z_n=z_n,
            z_t=z_t,
            z_t1=z_t1,
            z_t2=z_t2,
            d_n=d_n,
            d_t=d_t,
            d_t1=d_t1,
            d_t2=d_t2,
            normal=normal,
            tangent_axis=tangent_axis,
        )
        return self._register(iface)

    def add_from_thin_layer(
        self,
        id: str,
        object_a: "MagnetHandle | SolidHandle | str",
        object_b: "MagnetHandle | SolidHandle | str",
        *,
        thickness_m: float,
        E: float | None = None,
        nu: float | None = None,
        lam: float | None = None,
        mu: float | None = None,
        d_n: float = 0.0,
        d_t: float = 0.0,
        normal: Sequence[float] | None = None,
        tangent_axis: Sequence[float] | None = None,
    ) -> SchoenbergInterface:
        oid_a = self._resolve_object_id(object_a, "object_a", "add_from_thin_layer")
        oid_b = self._resolve_object_id(object_b, "object_b", "add_from_thin_layer")
        iface = SchoenbergInterface.from_thin_layer(
            id=id,
            object_a=oid_a,
            object_b=oid_b,
            thickness_m=thickness_m,
            E=E,
            nu=nu,
            lam=lam,
            mu=mu,
            d_n=d_n,
            d_t=d_t,
            normal=normal,
            tangent_axis=tangent_axis,
        )
        return self._register(iface)

    def __len__(self) -> int:
        return len(_state._mechanical_interfaces)

    def __iter__(self):
        return iter(_state._mechanical_interfaces)

    def __getitem__(self, index: int) -> SchoenbergInterface:
        return _state._mechanical_interfaces[index]


def add_mechanical_interface(interface: SchoenbergInterface) -> SchoenbergInterface:
    """Register a compliant Schoenberg linear-slip interface on the active study world."""
    return StudyMechanicalInterfaceRegistry().add(interface)


class MagnetHandle:
    """Per-magnet configuration handle.

    Returned by ``fm.geometry()``. Assign material properties directly::

        layer = fm.geometry(fm.Box(1e-6, 1e-6, 1e-8))
        layer.Ms    = 800e3
        layer.Aex   = 13e-12
        layer.alpha = 0.5
        layer.m     = fm.texture.uniform(1, 0, 0)
    """

    # Public state consumed by export, plus the dedicated control handles.
    # Unknown attributes must not appear to configure physics and then vanish.
    _PUBLIC_ATTRIBUTES = frozenset({
        "region_name", "Ms", "Aex", "A_perp", "Tc", "Tc_field", "Ku1", "Ku2", "anisU",
        "Kc1", "Kc2", "Kc3", "anisC1", "anisC2",
        "dmi_interface_normal",
        "mesh", "regions", "mechanical_bc", "electric_bc",
    })

    def __init__(
        self,
        shape: object,
        name: str = "body",
        *,
        object_id: str | None = None,
        geometry_name: str | None = None,
    ) -> None:
        object.__setattr__(self, "_owner_state", _state.current())
        self._shape = shape
        self._geometry_name = _validate_geometry_key(geometry_name)
        self._name = name
        self._object_id = (
            require_non_empty(object_id, "object_id") if object_id is not None else None
        )
        self.region_name: str | None = None
        self.Ms: float | None = None
        self.Aex: float | None = None
        self._alpha_value: float = 0.01
        self._alpha_control = AlphaControl(self)
        self._absorbing_boundary: AbsorbingBoundaryLayer | AbsorbingBoundaryLayers | None = None
        self._material_version: PublishedMaterialVersion | None = None
        self._material_object: Material | MagnetoelasticMaterial | None = None
        self._material_class: str = "ferromagnet"
        self._dind_value: float | MaterialParameterField | None = None
        self._dbulk_value: float | None = None
        self._a_perp_value: float | MaterialParameterField | None = None
        self._tc_value: float | None = None
        self._tc_field_value: float | MaterialParameterField | None = None
        self._active_material_dmi: set[str] = set()
        self.Ku1: float | None = None
        self.Ku2: float | None = None
        self._anis_u_value: tuple[float, float, float] | MaterialParameterField | None = None
        self.Kc1: float | None = None
        self.Kc2: float | None = None
        self.Kc3: float | None = None
        self.anisC1: tuple[float, float, float] | None = None
        self.anisC2: tuple[float, float, float] | None = None
        self.dmi_interface_normal: tuple[float, float, float] | MaterialParameterField | None = None
        self._m_value: Any = None
        self._m_proxy = MagnetizationHandle(self)
        self._field_states: dict[str, object] = {}
        self._mesh_spec = _MeshSpecState()
        self._fdm_cell_size: tuple[float, float, float] | None = None
        self._last_mesh_quality: object | None = None
        self.mesh = GeometryMeshHandle(self)
        self._visualization: dict[str, object] | None = None
        self._object_regions: list[ObjectRegion] = []
        self._allocated_region_ids: list[str] = []
        self._next_region_id_index = 1
        self._material_parameter_assignments: list[MaterialParameterAssignment] = []
        self._voronoi_fields: list[VoronoiParameterField] = []
        self.regions = RegionRegistry(self)
        self._elasticity: Elasticity | None = None
        self._magnetoelastic: MagnetoelasticCoupling | None = None
        self._piezoelectricity: Piezoelectricity | None = None
        self.mechanical_bc = MechanicalBoundaryHandle(self)
        self.electric_bc = ElectricBoundaryHandle(self)

    def __setattr__(self, name: str, value: object) -> None:
        """Fence public mutations to the context that created this handle."""
        if not name.startswith("_"):
            owner_state = self.__dict__.get("_owner_state")
            if owner_state is not None:
                self._assert_active_context()
            if name not in self._PUBLIC_ATTRIBUTES and not isinstance(
                getattr(type(self), name, None), property
            ):
                raise AttributeError(
                    f"MagnetHandle does not support attribute {name!r}; "
                    "use a supported handle property or an explicit Material configuration"
                )
        object.__setattr__(self, name, value)

    def _assert_active_context(self) -> None:
        if _state.current() is not self._owner_state:
            raise RuntimeError(
                f"magnet handle '{self._name}' belongs to a different authoring context"
            )

    def __repr__(self) -> str:
        return f"MagnetHandle({self._name!r}, Ms={self.Ms}, Aex={self.Aex}, m={self._m_value!r})"

    @property
    def object_id(self) -> str | None:
        self._assert_active_context()
        return self._object_id

    @property
    def material_fields(self) -> "MagnetMaterialFieldsProxy":
        self._assert_active_context()
        return MagnetMaterialFieldsProxy(self)

    @property
    def elasticity(self) -> Elasticity | None:
        self._assert_active_context()
        return self._elasticity

    @elasticity.setter
    def elasticity(self, value: Elasticity | None) -> None:
        self._assert_active_context()
        if value is not None and not isinstance(value, Elasticity):
            raise TypeError("magnet.elasticity must be an Elasticity instance or None")
        self._elasticity = value

    @property
    def magnetoelastic(self) -> MagnetoelasticCoupling | None:
        self._assert_active_context()
        return self._magnetoelastic

    @magnetoelastic.setter
    def magnetoelastic(self, value: MagnetoelasticCoupling | None) -> None:
        self._assert_active_context()
        if value is not None and not isinstance(value, MagnetoelasticCoupling):
            raise TypeError(
                "magnet.magnetoelastic must be a MagnetoelasticCoupling instance or None"
            )
        self._magnetoelastic = value

    @property
    def piezoelectricity(self) -> Piezoelectricity | None:
        """Return the piezoelectric constitutive specification attached to this magnet."""
        self._assert_active_context()
        return self._piezoelectricity

    @piezoelectricity.setter
    def piezoelectricity(self, value: Piezoelectricity | None) -> None:
        self._assert_active_context()
        if value is not None and not isinstance(value, Piezoelectricity):
            raise TypeError("magnet.piezoelectricity must be a Piezoelectricity instance or None")
        self._piezoelectricity = value

    @property
    def add_simpleantenna(self) -> "ScopedSimpleAntennaFactory":
        """Antennas that act on this magnet: ``magnet.add_simpleantenna.arbitrary_mask(...)``."""
        self._assert_active_context()
        return ScopedSimpleAntennaFactory(_mask_antenna_target(self))

    @property
    def m(self) -> "MagnetizationHandle":
        self._assert_active_context()
        return self._m_proxy

    @m.setter
    def m(self, value: Any) -> None:  # type: ignore[assignment]
        self._set_magnetization(value)

    def _set_magnetization(self, value: Any) -> None:
        self._assert_active_context()
        self._m_value = value
        _record_magnetization_assignment(self._object_id or self._name, None, value)

    @property
    def anisU(self) -> tuple[float, float, float] | MaterialParameterField | None:
        self._assert_active_context()
        return self._anis_u_value

    @anisU.setter
    def anisU(
        self,
        value: Sequence[float] | MaterialParameterField | None,
    ) -> None:
        self._assert_active_context()
        assignment_id = f"{self._name}:object:anisotropy_axis"
        if isinstance(value, MaterialParameterField):
            replacement = MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                parameter="AnisotropyAxis",
                value=value,
            )
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if assignment.assignment_id != assignment_id
            ] + [replacement]
            self._anis_u_value = value
            return
        self._material_parameter_assignments = [
            assignment
            for assignment in self._material_parameter_assignments
            if assignment.assignment_id != assignment_id
        ]
        self._anis_u_value = as_vector3(value, "anisU") if value is not None else None

    @property
    def alpha(self) -> AlphaControl:
        self._assert_active_context()
        return self._alpha_control

    @alpha.setter
    def alpha(self, value: float | MaterialParameterField) -> None:
        if isinstance(value, MaterialParameterField):
            # A field of the whole object, mumax3 style: ``film.alpha = fm.fields.function(...)``.
            # It replaces the field set this way before; a later number sets only
            # the base value, which the field overrides wherever it is defined.
            self._assert_active_context()
            assignment_id = f"{self._name}:object:alpha"
            replacement = MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                parameter="alpha",
                value=value,
            )
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if assignment.assignment_id != assignment_id
            ] + [replacement]
            return
        numeric = float(value)
        if not math.isfinite(numeric) or numeric < 0.0:
            raise ValueError("alpha must be finite and non-negative")
        self._alpha_value = numeric

    @property
    def material(self) -> PublishedMaterialVersion | Material | MagnetoelasticMaterial | None:
        """Return the published version or Material/MagnetoelasticMaterial last assigned to this magnet."""
        self._assert_active_context()
        if self._material_version is not None:
            return self._material_version
        return self._material_object

    @material.setter
    def material(self, value: Material | MagnetoelasticMaterial | PublishedMaterialVersion) -> None:
        self._assert_active_context()
        if isinstance(value, ElasticMaterial):
            raise TypeError(
                "Cannot assign an elastic_solid material to a magnetic body; "
                "use a NonMagneticSolid / study.solid()."
            )
        if isinstance(value, PublishedMaterialVersion):
            if value.material_class == "elastic_solid":
                raise ValueError(
                    "Cannot assign an elastic_solid material to a magnetic body; "
                    "use a NonMagneticSolid / study.solid()."
                )
            properties = value._source["properties"]
            self.Ms = properties["Ms"]
            self.Aex = properties["Aex"]
            self.alpha = properties["alpha"]
            # Copy DMI / vdW / Curie coefficients without changing explicitly authored activation.
            self._dind_value = properties.get("Dind")
            self._dbulk_value = properties.get("Dbulk")
            if properties.get("A_perp") is not None:
                self.A_perp = properties.get("A_perp")
            if properties.get("Tc") is not None:
                self.Tc = properties.get("Tc")
            self._material_version = value
            self._material_object = None
            self._material_class = value.material_class
            if value.material_class == "magnetoelastic":
                self._elasticity = value.to_elasticity()
                self._magnetoelastic = value.to_coupling()
            return
        if isinstance(value, MagnetoelasticMaterial):
            mag = value.to_magnetic_material()
            self.Ms = mag.Ms
            self.Aex = mag.A
            self.alpha = mag.alpha
            self.Ku1 = mag.Ku1
            self.Ku2 = mag.Ku2
            self.anisU = mag.anisU
            self.Kc1 = mag.Kc1
            self.Kc2 = mag.Kc2
            self.Kc3 = mag.Kc3
            self.anisC1 = mag.anisC1
            self.anisC2 = mag.anisC2
            if mag.Dind is not None:
                self.Dind = mag.Dind
            if mag.Dbulk is not None:
                self.Dbulk = mag.Dbulk
            self._elasticity = value.to_elasticity()
            self._magnetoelastic = value.to_coupling()
            self._material_version = None
            self._material_object = value
            self._material_class = "magnetoelastic"
            return
        if isinstance(value, Material):
            self.Ms = value.Ms
            self.Aex = value.A
            self.alpha = value.alpha
            self.Ku1 = value.Ku1
            self.Ku2 = value.Ku2
            self.anisU = value.anisU
            self.Kc1 = value.Kc1
            self.Kc2 = value.Kc2
            self.Kc3 = value.Kc3
            self.anisC1 = value.anisC1
            self.anisC2 = value.anisC2
            if value.Dind is not None:
                self.Dind = value.Dind
            if value.Dbulk is not None:
                self.Dbulk = value.Dbulk
            if value.A_perp is not None:
                self.A_perp = value.A_perp
            if value.Tc is not None:
                self.Tc = value.Tc
            if value.Tc_field is not None:
                self.Tc_field = value.Tc_field
            self._material_version = None
            self._material_object = value
            self._material_class = "ferromagnet"
            return
        raise TypeError(
            "material must be a Material, MagnetoelasticMaterial, or PublishedMaterialVersion "
            "selected through fm.materials"
        )

    @property
    def A_perp(self) -> float | MaterialParameterField | None:
        self._assert_active_context()
        return self._a_perp_value

    @A_perp.setter
    def A_perp(self, value: float | MaterialParameterField | None) -> None:
        self._assert_active_context()
        assignment_id = f"{self._name}:object:aex_perp"
        if isinstance(value, MaterialParameterField):
            replacement = MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                parameter="AexPerp",
                value=value,
            )
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if assignment.assignment_id != assignment_id
            ] + [replacement]
            self._a_perp_value = value
            return
        self._material_parameter_assignments = [
            assignment
            for assignment in self._material_parameter_assignments
            if assignment.assignment_id != assignment_id
        ]
        if value is None:
            self._a_perp_value = None
        else:
            self._a_perp_value = require_non_negative(float(value), "A_perp")

    @property
    def Tc(self) -> float | None:
        self._assert_active_context()
        return self._tc_value

    @Tc.setter
    def Tc(self, value: float | None) -> None:
        self._assert_active_context()
        if value is None:
            self._tc_value = None
        else:
            self._tc_value = require_positive(float(value), "Tc")

    @property
    def Tc_field(self) -> float | MaterialParameterField | None:
        self._assert_active_context()
        return self._tc_field_value

    @Tc_field.setter
    def Tc_field(self, value: float | MaterialParameterField | None) -> None:
        self._assert_active_context()
        assignment_id = f"{self._name}:object:tc"
        if isinstance(value, MaterialParameterField):
            replacement = MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                parameter="Tc",
                value=value,
            )
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if assignment.assignment_id != assignment_id
            ] + [replacement]
            self._tc_field_value = value
            return
        self._material_parameter_assignments = [
            assignment
            for assignment in self._material_parameter_assignments
            if assignment.assignment_id != assignment_id
        ]
        if value is None:
            self._tc_field_value = None
        else:
            numeric = require_positive(float(value), "Tc_field")
            self._tc_field_value = numeric
            self._tc_value = numeric

    @property
    def Dind(self) -> float | MaterialParameterField | None:
        return self._dind_value

    @Dind.setter
    def Dind(self, value: float | MaterialParameterField | None) -> None:
        assignment_id = f"{self._name}:object:dind"
        if isinstance(value, MaterialParameterField):
            self._assert_active_context()
            replacement = MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                parameter="Dind",
                value=value,
            )
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if assignment.assignment_id != assignment_id
            ] + [replacement]
            self._dind_value = value
            self._active_material_dmi.add("Dind")
            return
        self._material_parameter_assignments = [
            assignment
            for assignment in self._material_parameter_assignments
            if assignment.assignment_id != assignment_id
        ]
        self._dind_value = value
        if value is None:
            self._active_material_dmi.discard("Dind")
        else:
            self._active_material_dmi.add("Dind")

    @property
    def Dbulk(self) -> float | None:
        return self._dbulk_value

    @Dbulk.setter
    def Dbulk(self, value: float | None) -> None:
        self._dbulk_value = value
        if value is None:
            self._active_material_dmi.discard("Dbulk")
        else:
            self._active_material_dmi.add("Dbulk")

    def _dmi_coefficient(self, parameter: str) -> float | None:
        if parameter not in self._active_material_dmi:
            return None
        value = getattr(self, parameter)
        if isinstance(value, MaterialParameterField):
            return 0.0
        return value if value is not None else 0.0

    @property
    def dind(self) -> float | None:
        self._assert_active_context()
        return self.Dind

    @dind.setter
    def dind(self, value: float | None) -> None:
        self.Dind = value

    @property
    def dbulk(self) -> float | None:
        self._assert_active_context()
        return self.Dbulk

    @dbulk.setter
    def dbulk(self, value: float | None) -> None:
        self.Dbulk = value

    def _resolved_geometry(self) -> object:
        """Return geometry with a stable per-magnet geometry asset name."""
        self._assert_active_context()
        geom = self._shape
        if hasattr(geom, "name"):
            import copy

            geom = copy.copy(geom)
            object.__setattr__(geom, "name", self._geometry_name or f"{self._name}_geom")
        return geom

    def _to_ferromagnet(self) -> Ferromagnet:
        """Convert to class-based Ferromagnet."""
        self._assert_active_context()
        if self.Ms is None:
            raise ValueError(f"Magnet '{self._name}': Ms not set")
        if self.Aex is None:
            raise ValueError(f"Magnet '{self._name}': Aex not set")

        mat = Material(
            name=f"mat_{self._name}",
            Ms=self.Ms,
            A=self.Aex,
            alpha=self._alpha_value,
            Ku1=self.Ku1,
            Ku2=self.Ku2,
            anisU=(
                as_vector3(self._anis_u_value, "anisU")
                if self._anis_u_value is not None
                and not isinstance(self._anis_u_value, MaterialParameterField)
                else None
            ),
            Kc1=self.Kc1,
            Kc2=self.Kc2,
            Kc3=self.Kc3,
            anisC1=as_vector3(self.anisC1, "anisC1") if self.anisC1 is not None else None,
            anisC2=as_vector3(self.anisC2, "anisC2") if self.anisC2 is not None else None,
            Dind=self._dmi_coefficient("Dind"),
            Dbulk=self._dmi_coefficient("Dbulk"),
            A_perp=(
                self._a_perp_value
                if not isinstance(self._a_perp_value, MaterialParameterField)
                else None
            ),
            Tc=self._tc_value,
        )

        if self._m_value is None:
            from fullmag.init.magnetization import UniformMagnetization
            m0 = UniformMagnetization((1, 0, 0))
        else:
            m0 = self._m_value

        resolved_geometry = self._resolved_geometry()
        region_name = require_non_empty(self.region_name, "region_name") if self.region_name else None
        region = (
            Region(name=region_name, geometry=resolved_geometry)
            if region_name is not None
            else None
        )

        # Capture region data without retaining the editable DSL handles.
        object_regions = tuple(
            copy.deepcopy(
                replace(
                    region,
                    _delete_callback=None,
                    _context_guard=None,
                    _texture_assignment_callback=None,
                )
            )
            for region in self._object_regions
        )

        return Ferromagnet(
            name=self._name,
            geometry=resolved_geometry,
            material=mat,
            object_id=self._object_id or (self._name if self._material_version is not None else None),
            region=region,
            m0=m0,
            object_regions=object_regions,
            allocated_region_ids=tuple(self._allocated_region_ids),
            material_parameter_fields=tuple(self._material_parameter_assignments),
            voronoi_fields=tuple(self._voronoi_fields),
            absorbing_boundary=self._absorbing_boundary,
        )

    def add_region(
        self,
        name: str,
        shape: object,
        *,
        region_id: str | None = None,
        frame: str = "object",
        enabled: bool = True,
        priority: int = 0,
        realization_policy: str = "inherit",
    ) -> ObjectRegion:
        self._assert_active_context()
        if name in self.regions:
            raise ValueError(f"Magnet '{self._name}' already has a region named {name!r}")
        resolved_region_id = (
            self.regions.allocate_region_id(name)
            if region_id is None
            else self.regions.reserve_region_id(region_id)
        )
        region = ObjectRegion(
            owner_object=self._object_id if self._object_id is not None else self._name,
            name=name,
            shape=shape,
            region_id=resolved_region_id,
            frame=frame,
            enabled=enabled,
            priority=priority,
            realization_policy=realization_policy,
        )
        region._context_guard = self._assert_active_context
        region._delete_callback = lambda region_id=region.region_id: self.remove_region(region_id)
        region._simpleantenna_factory = lambda region=region: ScopedSimpleAntennaFactory(
            _mask_antenna_target(region)
        )
        region._texture_assignment_callback = _record_region_texture_assignment
        self._object_regions.append(region)
        return region

    def remove_region(self, region: ObjectRegion | str | int) -> ObjectRegion:
        self._assert_active_context()
        index, resolved = self._resolve_region_index(region)
        if isinstance(self._absorbing_boundary, AbsorbingBoundaryLayers):
            for layer in self._absorbing_boundary.layers:
                if resolved.region_id in layer.referenced_regions():
                    raise ValueError(f"region {resolved.region_id!r} is referenced by absorbing layer {layer.layer_id!r}")
        removed = self._object_regions.pop(index)
        removed._delete_callback = None
        removed._simpleantenna_factory = None
        removed._texture_assignment_callback = None
        self._material_parameter_assignments = [
            assignment
            for assignment in self._material_parameter_assignments
            if assignment.region_id != removed.region_id
        ]
        _state._couplings.remove_region_references(self._name, str(removed.region_id))
        return removed

    def rename_region(self, region: ObjectRegion | str | int, name: str) -> ObjectRegion:
        self._assert_active_context()
        _, resolved = self._resolve_region_index(region)
        new_name = require_non_empty(name, "name")
        if new_name != resolved.name and new_name in self.regions:
            raise ValueError(
                f"Magnet '{self._name}' already has a region named {new_name!r}"
            )
        resolved.name = new_name
        return resolved

    def reorder_region(self, region: ObjectRegion | str | int, index: int) -> ObjectRegion:
        self._assert_active_context()
        current_index, resolved = self._resolve_region_index(region)
        count = len(self._object_regions)
        target = int(index)
        if target < 0:
            target += count
        if target < 0 or target >= count:
            raise IndexError("region reorder index out of range")
        self._object_regions.pop(current_index)
        self._object_regions.insert(target, resolved)
        return resolved

    def _resolve_region_index(self, region: ObjectRegion | str | int) -> tuple[int, ObjectRegion]:
        self._assert_active_context()
        if isinstance(region, ObjectRegion):
            for index, candidate in enumerate(self._object_regions):
                if candidate is region:
                    return index, candidate
            raise KeyError(region.region_id)
        if isinstance(region, int):
            resolved = self._object_regions[region]
            return region, resolved
        if isinstance(region, str):
            for index, candidate in enumerate(self._object_regions):
                if candidate.name == region or candidate.region_id == region:
                    return index, candidate
            raise KeyError(region)
        raise TypeError("region must be an ObjectRegion, region name, region_id, or index")

    def set_material_field(
        self,
        parameter: str,
        value: float | tuple[float, float, float] | MaterialParameterField,
        *,
        assignment_id: str | None = None,
        region: ObjectRegion | str | None = None,
        unit: str | None = None,
        priority: int = 0,
        conflict_policy: str = "error",
    ) -> "MagnetHandle":
        self._assert_active_context()
        field = value if isinstance(value, MaterialParameterField) else MaterialParameterField.constant(value, unit=unit)
        if isinstance(region, ObjectRegion):
            region_id = region.region_id
        elif region is not None:
            region_key = require_non_empty(region, "region")
            region_id = self.regions[region_key].region_id if region_key in self.regions else region_key
        else:
            region_id = None
        if assignment_id is None:
            target = region_id.replace(":", "_") if region_id else "object"
            assignment_id = f"{self._name}:{target}:{parameter}"
        self._material_parameter_assignments.append(
            MaterialParameterAssignment(
                assignment_id=assignment_id,
                owner_object=self._object_id or self._name,
                region_id=region_id,
                parameter=parameter,
                value=field,
                priority=priority,
                conflict_policy=conflict_policy,
            )
        )
        return self

    def apply_realism(
        self,
        grains: GrainsPreset | None = None,
        nucleation_spot: NucleationSpot | None = None,
    ) -> "MagnetHandle":
        """Apply model-level polycrystalline Voronoi grains and/or a radial nucleation spot.

        Lowers directly to existing ``fm.fields.voronoi(...)`` and radial
        ``MaterialParameterField`` assignments (targeting ``Ku1`` when the
        magnet has ``Ku1 > 0``, else ``Ms``) without introducing duplicate
        physics engines.
        """
        self._assert_active_context()
        if grains is not None and not isinstance(grains, GrainsPreset):
            raise TypeError(
                f"apply_realism(grains=...) expects GrainsPreset or None, got {type(grains).__name__}"
            )
        if nucleation_spot is not None and not isinstance(nucleation_spot, NucleationSpot):
            raise TypeError(
                "apply_realism(nucleation_spot=...) expects NucleationSpot or None, "
                f"got {type(nucleation_spot).__name__}"
            )
        if grains is None and nucleation_spot is None:
            return self

        from fullmag import fields as fm_fields
        from fullmag.model.domain_frame import geometry_bounds

        target_names = {n for n in (self._object_id, self._name) if n}

        if grains is not None:
            if grains.object_ids is not None and not (target_names & set(grains.object_ids)):
                raise ValueError(
                    f"Magnet '{self._name}' is not included in GrainsPreset.object_ids={grains.object_ids!r}"
                )
            if grains.axis_distribution in ("cone", "cone_around_axis"):
                axis_dist = "cone_around_axis"
            elif grains.axis_distribution in ("in_plane", "uniform_in_plane"):
                axis_dist = "uniform_in_plane"
            else:
                axis_dist = grains.axis_distribution
            base_ku1 = float(self.Ku1) if self.Ku1 is not None else 0.0
            ku1_std = abs(base_ku1) * float(grains.ku1_std_rel)
            cone_angle_rad: float | None = None
            cone_axis: tuple[float, float, float] | None = None
            if axis_dist == "cone_around_axis":
                if float(grains.cone_angle_rad) > 0.0:
                    cone_angle_rad = float(grains.cone_angle_rad)
                if (
                    isinstance(self._anis_u_value, tuple)
                    and len(self._anis_u_value) == 3
                    and all(isinstance(c, (int, float)) for c in self._anis_u_value)
                ):
                    cone_axis = (
                        float(self._anis_u_value[0]),
                        float(self._anis_u_value[1]),
                        float(self._anis_u_value[2]),
                    )
                else:
                    cone_axis = (0.0, 0.0, 1.0)
            vf = fm_fields.voronoi(
                grain_size=grains.grain_size_m,
                seed=grains.seed,
                ms_std=grains.ms_std_rel,
                ku1_mean=base_ku1,
                ku1_std=ku1_std,
                axis_distribution=axis_dist,
                gb_exchange_scale=grains.gb_exchange_scale,
                cone_angle_rad=cone_angle_rad,
                cone_axis=cone_axis,
            )
            self.material_fields.add(vf)

        if nucleation_spot is not None:
            if nucleation_spot.object_id is not None and nucleation_spot.object_id not in target_names:
                raise ValueError(
                    f"Magnet '{self._name}' does not match NucleationSpot.object_id={nucleation_spot.object_id!r}"
                )
            base_ku1 = float(self.Ku1) if self.Ku1 is not None else 0.0
            if nucleation_spot.parameter == "auto":
                param_name = "Ku1" if base_ku1 > 0.0 else "Ms"
            elif nucleation_spot.parameter == "ku1":
                if base_ku1 <= 0.0:
                    raise ValueError(
                        f"Magnet '{self._name}': NucleationSpot(parameter='ku1') requires Ku1 > 0"
                    )
                param_name = "Ku1"
            else:
                param_name = "Ms"

            if param_name == "Ku1":
                outside_val = base_ku1
                inside_val = base_ku1 * float(nucleation_spot.scale)
                unit = "J/m^3"
            else:
                if self.Ms is None or float(self.Ms) <= 0.0:
                    raise ValueError(
                        f"Magnet '{self._name}': NucleationSpot targeting Ms requires Ms > 0"
                    )
                outside_val = float(self.Ms)
                inside_val = outside_val * float(nucleation_spot.scale)
                unit = "A/m"

            bmin, bmax = geometry_bounds(self._shape)
            if bmin is None or bmax is None:
                raise ValueError(
                    f"Magnet '{self._name}': geometry bounds unavailable for NucleationSpot placement"
                )
            center = (
                bmin[0] + float(nucleation_spot.position_frac[0]) * (bmax[0] - bmin[0]),
                bmin[1] + float(nucleation_spot.position_frac[1]) * (bmax[1] - bmin[1]),
                bmin[2] + float(nucleation_spot.position_frac[2]) * (bmax[2] - bmin[2]),
            )
            prefix = f"{self._name}:realism:nucleation_spot:"
            self._material_parameter_assignments = [
                assignment
                for assignment in self._material_parameter_assignments
                if not assignment.assignment_id.startswith(prefix)
            ]
            radial = fm_fields.radial(
                center=center,
                radius=nucleation_spot.radius_m,
                inside=inside_val,
                outside=outside_val,
                frame="world",
                unit=unit,
            )
            self.set_material_field(
                param_name,
                radial,
                assignment_id=f"{prefix}{param_name.lower()}",
            )

        return self

    def surface(self, selector: str) -> CouplingEndpoint:
        self._assert_active_context()
        return CouplingEndpoint.surface(self._name, selector)

    def visualization(
        self,
        *,
        show: bool = True,
        mode: Annotated[
            VisualizationModeLiteral | str | None,
            ParamMeta(choices_ref="VISUALIZATION_MODE"),
        ] = None,
        active_quantity_id: str | None = None,
        wireframe: bool | None = None,
        bounds: bool | None = None,
        points: bool | None = None,
        opacity: Annotated[
            float | None,
            ParamMeta(unit="%", min=0.0, max=100.0, control="slider"),
        ] = None,
        surface_color_source: Annotated[
            SurfaceColorSourceLiteral | None,
            ParamMeta(choices_ref="SURFACE_COLOR_SOURCE"),
        ] = None,
        geometry_scope: Annotated[
            GeometryScopeLiteral | None,
            ParamMeta(choices_ref="GEOMETRY_SCOPE"),
        ] = None,
        vector_density: Annotated[
            int | None,
            ParamMeta(min=1.0, control="integer"),
        ] = None,
        vector_domain: Annotated[
            VectorDomainLiteral | None,
            ParamMeta(choices_ref="VECTOR_DOMAIN"),
        ] = None,
        vector_length_scale: float | None = None,
        vector_thickness: float | None = None,
        vector_alpha: Annotated[
            float | None,
            ParamMeta(min=0.0, max=1.0, control="slider"),
        ] = None,
        vector_color_mode: Annotated[
            VectorColorModeLiteral | None,
            ParamMeta(choices_ref="VECTOR_COLOR_MODE"),
        ] = None,
        field_component: Annotated[
            FieldComponentLiteral | None,
            ParamMeta(choices_ref="FIELD_COMPONENT"),
        ] = None,
    ) -> "MagnetHandle":
        """Declare an initial viewport display hint for this geometry.

        Parameters
        ----------
        show:
            Whether the geometry should be visible when the session opens.
        mode:
            Display mode preset: ``"surface"``, ``"vectors"``, ``"wireframe"``,
            ``"surface+edges"``, ``"points"``.
        active_quantity_id:
            Per-object quantity to display.  ``None`` inherits the global quantity.
        wireframe:
            Wireframe layer on/off.
        bounds:
            Bounding-box frame on/off.
        points:
            Points layer on/off.
        opacity:
            Surface opacity, 0–100 %.
        surface_color_source:
            Surface coloring: ``"solid"``, ``"orientation"``, ``"component_x"``,
            ``"component_y"``, ``"component_z"``, ``"magnitude"``, ``"colormap"``.
        geometry_scope:
            Arrow/wireframe extent: ``"surface"`` or ``"full"``.
        vector_density:
            Vector glyph budget (every-N limit).
        vector_domain:
            Vector render domain: ``"auto"``, ``"magnetic_only"``,
            ``"full_domain"``, ``"airbox_only"``.
        vector_length_scale:
            Arrow length scale multiplier.
        vector_thickness:
            Arrow shaft thickness multiplier.
        vector_alpha:
            Arrow opacity, 0–1.
        vector_color_mode:
            Arrow coloring: ``"orientation"``, ``"x"``, ``"y"``, ``"z"``,
            ``"magnitude"``, ``"monochrome"``.
        field_component:
            Field component to display: ``"x"``, ``"y"``, ``"z"``, ``"magnitude"``.
        """
        self._assert_active_context()
        _VALID_SURFACE_COLOR_SOURCE = SURFACE_COLOR_SOURCE
        _VALID_GEOMETRY_SCOPE = GEOMETRY_SCOPE
        _VALID_VECTOR_DOMAIN = VECTOR_DOMAIN
        _VALID_VECTOR_COLOR_MODE = VECTOR_COLOR_MODE
        _VALID_FIELD_COMPONENT = FIELD_COMPONENT

        hint: dict[str, object] = {"show": bool(show)}
        if mode is not None:
            if not isinstance(mode, str) or not mode.strip():
                raise ValueError("visualization mode must be a non-empty string")
            hint["mode"] = mode
        if active_quantity_id is not None:
            if not isinstance(active_quantity_id, str):
                raise TypeError("active_quantity_id must be a string or None")
            if not active_quantity_id.strip():
                raise ValueError("active_quantity_id must not be empty")
            hint["active_quantity_id"] = active_quantity_id
        if wireframe is not None:
            hint["wireframe"] = bool(wireframe)
        if bounds is not None:
            hint["bounds"] = bool(bounds)
        if points is not None:
            hint["points"] = bool(points)
        if opacity is not None:
            opacity = float(opacity)
            if not 0.0 <= opacity <= 100.0:
                raise ValueError("opacity must be between 0 and 100")
            hint["opacity"] = opacity
        if surface_color_source is not None:
            if surface_color_source not in _VALID_SURFACE_COLOR_SOURCE:
                raise ValueError(
                    f"surface_color_source must be one of {sorted(_VALID_SURFACE_COLOR_SOURCE)}"
                )
            hint["surface_color_source"] = surface_color_source
        if geometry_scope is not None:
            if geometry_scope not in _VALID_GEOMETRY_SCOPE:
                raise ValueError(f"geometry_scope must be one of {sorted(_VALID_GEOMETRY_SCOPE)}")
            hint["geometry_scope"] = geometry_scope
        if vector_density is not None:
            vector_density = int(vector_density)
            if vector_density < 1:
                raise ValueError("vector_density must be a positive integer")
            hint["vector_density"] = vector_density
        if vector_domain is not None:
            if vector_domain not in _VALID_VECTOR_DOMAIN:
                raise ValueError(f"vector_domain must be one of {sorted(_VALID_VECTOR_DOMAIN)}")
            hint["vector_domain"] = vector_domain
        if vector_length_scale is not None:
            hint["vector_length_scale"] = float(vector_length_scale)
        if vector_thickness is not None:
            hint["vector_thickness"] = float(vector_thickness)
        if vector_alpha is not None:
            hint["vector_alpha"] = float(vector_alpha)
        if vector_color_mode is not None:
            if vector_color_mode not in _VALID_VECTOR_COLOR_MODE:
                raise ValueError(
                    f"vector_color_mode must be one of {sorted(_VALID_VECTOR_COLOR_MODE)}"
                )
            hint["vector_color_mode"] = vector_color_mode
        if field_component is not None:
            fc = field_component.lower()
            if fc not in _VALID_FIELD_COMPONENT:
                raise ValueError(f"field_component must be one of {sorted(_VALID_FIELD_COMPONENT)}")
            hint["field_component"] = fc
        self._visualization = hint
        _state._register_geometry_visualization_hint(self._name, hint)
        return self

    def load(
        self,
        path: str | Path,
        *,
        quantity: object = None,
        format: str = "auto",
        dataset: str | None = None,
        sample: int = -1,
        mode: str = "auto",
    ):
        self._assert_active_context()
        from fullmag.init import load_field_state

        quantity_id = _normalize_quantity_name(getattr(quantity, "name", quantity or "m"))
        if mode not in {"auto", "apply", "attach"}:
            raise ValueError("mode must be one of 'auto', 'apply', or 'attach'")
        state = load_field_state(path, format=format, dataset=dataset, sample=sample)
        if state.quantity_id != quantity_id:
            raise ValueError(
                f"field state contains quantity '{state.quantity_id}', expected '{quantity_id}'"
            )
        if mode in {"auto", "apply"} and quantity_id == "m":
            self._set_magnetization(state.as_sampled_magnetization())
        elif mode == "apply":
            raise ValueError(f"quantity '{quantity_id}' cannot be applied to object state")
        self._field_states[quantity_id] = state
        return state

    def save(
        self,
        path: str | Path,
        *,
        quantity: object = None,
        format: str = "auto",
        dataset: str | None = None,
        units: str | None = None,
    ) -> Path:
        self._assert_active_context()
        from fullmag.init import FieldState, SampledMagnetization, save_field_state

        quantity_id = _normalize_quantity_name(getattr(quantity, "name", quantity or "m"))
        value: object | None = self._field_states.get(quantity_id)
        if value is None and quantity_id == "m":
            value = self._m_value
        if value is None:
            raise ValueError(f"no field state is loaded for object '{self._name}' quantity '{quantity_id}'")
        if isinstance(value, FieldState):
            values = value
            units = units if units is not None else value.units
        elif isinstance(value, SampledMagnetization):
            values = value
        else:
            raise ValueError(
                f"object '{self._name}' quantity '{quantity_id}' is not an explicit sampled field state"
            )
        return save_field_state(
            path,
            values,
            quantity=quantity_id,
            target_kind="object",
            target_id=self._name,
            units=units,
            format=format,
            dataset=dataset,
        )


class MagnetMaterialFieldsProxy:
    """Authoring proxy for ``magnet.material_fields.add(...)``."""

    def __init__(self, owner: MagnetHandle) -> None:
        self._owner = owner

    def add(
        self,
        field_spec: VoronoiParameterField | MaterialParameterAssignment,
    ) -> MagnetHandle:
        self._owner._assert_active_context()
        if isinstance(field_spec, VoronoiParameterField):
            if self._owner._voronoi_fields:
                raise ValueError(
                    f"Magnet '{self._owner._name}' already has a voronoi_granular field"
                )
            self._owner._voronoi_fields.append(field_spec)
            return self._owner
        if isinstance(field_spec, MaterialParameterAssignment):
            self._owner._material_parameter_assignments.append(field_spec)
            return self._owner
        raise TypeError(
            "magnet.material_fields.add(...) expects a VoronoiParameterField "
            "or MaterialParameterAssignment"
        )

    def all(self) -> tuple[VoronoiParameterField | MaterialParameterAssignment, ...]:
        self._owner._assert_active_context()
        return tuple([*self._owner._voronoi_fields, *self._owner._material_parameter_assignments])


class MagnetizationHandle:
    """Mutable magnetization slot bound to one flat-script geometry."""

    def __init__(self, owner: MagnetHandle) -> None:
        self._owner = owner

    @property
    def value(self) -> Any:
        self._owner._assert_active_context()
        return self._owner._m_value

    @property
    def table_expression(self) -> str:
        """Stable object-scoped table expression used by ``study.tableadd``."""
        self._owner._assert_active_context()
        return f"{self._owner._name}.m"

    def get(self) -> Any:
        self._owner._assert_active_context()
        return self._owner._m_value

    def set(self, value: Any) -> Any:
        self._owner._assert_active_context()
        self._owner._set_magnetization(value)
        return value

    def clear(self) -> None:
        self._owner._assert_active_context()
        self._owner._set_magnetization(None)

    def loadfile(
        self,
        path: str | Path,
        *,
        format: str = "auto",
        dataset: str | None = None,
        sample: int = -1,
    ):
        self._owner._assert_active_context()
        from fullmag.init import load_magnetization

        state = load_magnetization(path, format=format, dataset=dataset, sample=sample)
        self._owner._set_magnetization(state)
        return state

    def savefile(
        self,
        path: str | Path,
        *,
        format: str = "auto",
        dataset: str = "values",
    ) -> Path:
        self._owner._assert_active_context()
        from fullmag.init import SampledMagnetization, save_magnetization

        value = self._owner._m_value
        if value is None:
            raise ValueError("magnetization slot is empty")
        if not isinstance(value, SampledMagnetization):
            raise ValueError(
                "savefile() requires explicit sampled magnetization data; "
                "save a simulation Result or load a sampled state first"
            )
        return save_magnetization(path, value, format=format, dataset=dataset)

    def __bool__(self) -> bool:
        self._owner._assert_active_context()
        return self._owner._m_value is not None

    def __repr__(self) -> str:
        self._owner._assert_active_context()
        return repr(self._owner._m_value)


@dataclass
class _MeshOperationSpec:
    kind: str
    params: dict[str, object] = field(default_factory=dict)


@dataclass
class _MeshSpecState:
    hmax: float | str | None = None
    hmin: float | None = None
    order: int | None = None
    source: str | None = None
    calibrate_for: str | None = None
    size_preset: str | None = None
    build_requested: bool = False
    operations: list[_MeshOperationSpec] = field(default_factory=list)
    # Algorithm
    algorithm_2d: int | None = None
    algorithm_3d: int | None = None
    # Optimization
    optimize_method: str | None = None
    optimize_iterations: int | None = None
    smoothing_steps: int | None = None
    # Size control
    size_factor: float | None = None
    size_from_curvature: int | None = None
    curvature_factor: float | None = None
    growth_rate: float | None = None
    narrow_regions: int | None = None
    narrow_region_resolution: float | None = None
    interface_hmax: float | None = None
    interface_thickness: float | None = None
    transition_distance: float | str | None = None
    transition_growth: float | None = None
    edge_hmax: float | None = None
    edge_thickness: float | None = None
    edge_transition_distance: float | str | None = None
    corner_hmax: float | None = None
    corner_extent: float | None = None
    corner_transition_distance: float | str | None = None
    boundary_layer_count: int | None = None
    boundary_layer_thickness: float | None = None
    boundary_layer_stretching: float | None = None
    boundary_layer_target_surface_tags: list[int] | None = None
    boundary_layer_target_curve_tags: list[int] | None = None
    boundary_layer_target_surface_selectors: list[dict[str, object]] | None = None
    boundary_layer_target_curve_selectors: list[dict[str, object]] | None = None
    size_fields: list[dict[str, object]] = field(default_factory=list)
    # Quality
    compute_quality: bool = False
    per_element_quality: bool = False
    compute_quality_configured: bool = False
    per_element_quality_configured: bool = False
    # Swept mesh / through-thickness control
    mesh_strategy: str | None = None
    through_thickness_elements: int | None = None
    through_thickness_distribution: str | None = None
    through_thickness_element_ratio: float | None = None
    through_thickness_symmetric: bool = False
    sweep_face_meshing: str | None = None
    topology: str | None = None
    sweep_direction: str | None = None
    element_family: str | None = None
    transition_policy: str | None = None
    exact_layer_count: bool | None = None
    periodic_pair_ids: list[str] = field(default_factory=list)

    def is_configured(self, *, preserve_neutral: bool = False) -> bool:
        return (
            self.hmax is not None
            or self.hmin is not None
            or self.order is not None
            or self.source is not None
            or self.calibrate_for is not None
            or self.size_preset is not None
            or self.algorithm_2d is not None
            or self.algorithm_3d is not None
            or self.optimize_method is not None
            or self.optimize_iterations not in (None, 1)
            or self.smoothing_steps not in (None, 1)
            or (self.size_factor is not None and not math.isclose(self.size_factor, 1.0))
            or self.size_from_curvature not in (None, 0)
            or self.curvature_factor is not None
            or self.growth_rate is not None
            or self.narrow_regions not in (None, 0)
            or (preserve_neutral and any(value is not None for value in (
                self.optimize_iterations, self.smoothing_steps, self.size_factor,
                self.size_from_curvature, self.narrow_regions,
            )))
            or self.narrow_region_resolution is not None
            or self.interface_hmax is not None
            or self.interface_thickness is not None
            or self.transition_distance is not None
            or self.transition_growth is not None
            or self.edge_hmax is not None
            or self.edge_thickness is not None
            or self.edge_transition_distance is not None
            or self.corner_hmax is not None
            or self.corner_extent is not None
            or self.corner_transition_distance is not None
            or self.boundary_layer_count is not None
            or self.boundary_layer_thickness is not None
            or self.boundary_layer_stretching is not None
            or self.boundary_layer_target_surface_tags is not None
            or self.boundary_layer_target_curve_tags is not None
            or self.boundary_layer_target_surface_selectors is not None
            or self.boundary_layer_target_curve_selectors is not None
            or self.compute_quality_configured
            or self.per_element_quality_configured
            or self.compute_quality
            or self.per_element_quality
            or bool(self.size_fields)
            or bool(self.operations)
            or self.mesh_strategy is not None
            or self.through_thickness_elements is not None
            or self.through_thickness_distribution is not None
            or self.through_thickness_element_ratio is not None
            or self.through_thickness_symmetric
            or self.sweep_face_meshing is not None
            or self.topology is not None
            or self.sweep_direction is not None
            or self.element_family is not None
            or self.transition_policy is not None
            or self.exact_layer_count is not None
            or bool(self.periodic_pair_ids)
        )


def _element_layer_count(value: object, *, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{context} must be an integer element-layer count")
    if value < 1:
        raise ValueError(f"{context} must be >= 1")
    return value


def _unwrap_translated_box(geometry: object) -> Box | None:
    current = geometry
    while isinstance(current, Translate):
        current = current.geometry
    return current if isinstance(current, Box) else None


def _validate_perimeter_refinement_spec(
    geometry: object,
    spec: _MeshSpecState,
    *,
    context: str,
) -> None:
    edge_pair_active = spec.edge_hmax is not None or spec.edge_thickness is not None
    corner_pair_active = spec.corner_hmax is not None or spec.corner_extent is not None

    if edge_pair_active and (spec.edge_hmax is None or spec.edge_thickness is None):
        raise ValueError(
            f"{context}: edge_maximum_element_size and edge_thickness must be set together"
        )
    if corner_pair_active and (spec.corner_hmax is None or spec.corner_extent is None):
        raise ValueError(
            f"{context}: corner_maximum_element_size and corner_extent must be set together"
        )
    if spec.edge_transition_distance is not None and not edge_pair_active:
        raise ValueError(
            f"{context}: edge_transition_distance requires edge_maximum_element_size and edge_thickness"
        )
    if spec.corner_transition_distance is not None and not corner_pair_active:
        raise ValueError(
            f"{context}: corner_transition_distance requires corner_maximum_element_size and corner_extent"
        )

    if not edge_pair_active and not corner_pair_active:
        return

    if (
        spec.corner_hmax is not None
        and spec.edge_hmax is not None
        and spec.corner_hmax > spec.edge_hmax
    ):
        raise ValueError(
            f"{context}: corner_maximum_element_size must be less than or equal to edge_maximum_element_size"
        )


    box = _unwrap_translated_box(geometry)
    if box is None:
        return

    sx, sy, sz = (float(value) for value in box.size)
    in_plane_dims = sorted((sx, sy, sz), reverse=True)[:2]
    min_in_plane_dim = min(in_plane_dims)
    half_min_in_plane_dim = 0.5 * min_in_plane_dim

    if spec.edge_thickness is not None and spec.edge_thickness >= half_min_in_plane_dim:
        raise ValueError(
            f"{context}: edge_thickness must be smaller than half of the smaller in-plane dimension"
        )
    if spec.corner_extent is not None and spec.corner_extent >= half_min_in_plane_dim:
        raise ValueError(
            f"{context}: corner_extent must be smaller than half of the smaller in-plane dimension"
        )


def _normalize_transition_distance_value(
    value: float | str,
    *,
    context: str,
    allow_zero: bool,
) -> float | str:
    if isinstance(value, str):
        normalized = value.strip().lower()
        if normalized in {"airbox_boundary", "airbox-boundary", "auto_boundary"}:
            return "airbox_boundary"
        raise ValueError(f"{context} must be a length in metres or 'airbox_boundary'")
    resolved = float(value)
    if resolved < 0.0 or (not allow_zero and resolved <= 0.0):
        qualifier = "non-negative" if allow_zero else "positive"
        raise ValueError(f"{context} must be {qualifier}")
    return resolved


def _clear_layered_mesh_intent(spec: _MeshSpecState) -> None:
    spec.mesh_strategy = None
    spec.through_thickness_elements = None
    spec.through_thickness_distribution = None
    spec.through_thickness_element_ratio = None
    spec.through_thickness_symmetric = False
    spec.sweep_face_meshing = None
    spec.topology = None
    spec.sweep_direction = None
    spec.element_family = None
    spec.transition_policy = None
    spec.exact_layer_count = None


def _validate_layered_mesh_spec(
    spec: _MeshSpecState,
    *,
    context: str,
    require_complete: bool,
) -> None:
    if spec.topology not in {None, "prismatic", "tetrahedral"}:
        raise ValueError(f"{context}.topology must be 'prismatic' or 'tetrahedral'")
    if spec.sweep_direction not in {None, "auto", "x", "y", "z"}:
        raise ValueError(f"{context}.sweep_direction must be 'auto', 'x', 'y', or 'z'")
    if spec.element_family not in {None, "prism", "hex"}:
        raise ValueError(f"{context}.element_family must be 'prism' or 'hex'")
    if spec.transition_policy not in {None, "pyramid_to_tetrahedra", "pure_prism", "reject"}:
        raise ValueError(
            f"{context}.transition_policy must be 'pyramid_to_tetrahedra', 'pure_prism', or 'reject'"
        )
    if spec.through_thickness_distribution not in {
        None,
        "fixed",
        "linear",
        "exponential",
    }:
        raise ValueError(
            f"{context}.through_thickness_distribution must be "
            "'fixed', 'linear', or 'exponential'"
        )
    if spec.exact_layer_count is not None and not isinstance(
        spec.exact_layer_count, bool
    ):
        raise TypeError(f"{context}.exact_layer_count must be bool")
    if spec.through_thickness_element_ratio is not None:
        ratio = spec.through_thickness_element_ratio
        if isinstance(ratio, bool) or not isinstance(ratio, (int, float)):
            raise TypeError(
                f"{context}.through_thickness_element_ratio must be a number"
            )
        if not math.isfinite(float(ratio)) or float(ratio) <= 0.0:
            raise ValueError(
                f"{context}.through_thickness_element_ratio must be finite and positive"
            )
    if not isinstance(spec.through_thickness_symmetric, bool):
        raise TypeError(f"{context}.through_thickness_symmetric must be bool")
    if spec.through_thickness_elements is not None:
        _element_layer_count(
            spec.through_thickness_elements,
            context=f"{context}.through_thickness_elements",
        )

    if (
        spec.exact_layer_count is True
        and spec.through_thickness_distribution not in {None, "fixed"}
    ):
        raise ValueError(f"{context} exact layer count requires fixed distribution")
    if (
        spec.exact_layer_count is True
        and spec.through_thickness_element_ratio is not None
        and not math.isclose(float(spec.through_thickness_element_ratio), 1.0)
    ):
        raise ValueError(f"{context} exact layer count rejects graded distribution")
    if spec.exact_layer_count is True and spec.through_thickness_symmetric:
        raise ValueError(f"{context} exact layer count rejects symmetric distribution")

    if spec.topology == "tetrahedral" and any(
        value is not None
        for value in (
            spec.sweep_direction,
            spec.element_family,
            spec.transition_policy,
            spec.exact_layer_count,
        )
    ):
        raise ValueError(f"{context} tetrahedral topology contradicts swept element intent")

    if spec.element_family == "prism" or spec.topology == "prismatic":
        if spec.order not in {None, 1}:
            raise ValueError(f"{context} prismatic topology supports order=1 only")
        if spec.element_family not in {None, "prism"}:
            raise ValueError(f"{context} prismatic topology requires element_family='prism'")
        if spec.sweep_face_meshing not in {None, "triangular"}:
            raise ValueError(f"{context} prism elements require triangular source faces")
        if spec.mesh_strategy not in {None, "swept_prism"}:
            raise ValueError(f"{context} prism elements require mesh_strategy='swept_prism'")
        if spec.exact_layer_count is False and _state._execution_mode != "extended":
            raise ValueError(f"{context} strict prismatic mesh requires exact_layer_count=True")
    if spec.topology == "prismatic" and spec.transition_policy not in {
        None,
        "pyramid_to_tetrahedra",
        "pure_prism",
    }:
        raise ValueError(
            f"{context} prismatic thin-film topology requires 'pyramid_to_tetrahedra' or 'pure_prism' transition"
        )
    if spec.element_family == "hex":
        if spec.mesh_strategy not in {None, "swept_hex"}:
            raise ValueError(f"{context} hex elements require mesh_strategy='swept_hex'")
        if spec.sweep_face_meshing not in {None, "quadrilateral"}:
            raise ValueError(f"{context} hex elements require quadrilateral source faces")
        if spec.transition_policy in {"pyramid_to_tetrahedra", "pure_prism"}:
            raise ValueError(f"{context} hex elements contradict {spec.transition_policy} transition")

    layered_strategy = spec.mesh_strategy in {"swept_prism", "swept_hex"}
    typed_layered_intent = spec.topology == "prismatic" or any(
        value is not None
        for value in (
            spec.sweep_direction,
            spec.element_family,
            spec.transition_policy,
            spec.exact_layer_count,
            spec.through_thickness_element_ratio,
        )
    ) or spec.through_thickness_symmetric
    if require_complete and (layered_strategy or typed_layered_intent):
        required = {
            "through_thickness_elements": spec.through_thickness_elements,
            "through_thickness_distribution": spec.through_thickness_distribution,
            "sweep_face_meshing": spec.sweep_face_meshing,
            "sweep_direction": spec.sweep_direction,
            "element_family": spec.element_family,
            "transition_policy": spec.transition_policy,
            "exact_layer_count": spec.exact_layer_count,
        }
        missing = [name for name, value in required.items() if value is None]
        if missing:
            raise ValueError(
                f"{context} layered mesh intent is incomplete: {', '.join(missing)}"
            )


def _normalize_int_tags(value: Sequence[int] | None, *, context: str) -> list[int] | None:
    if value is None:
        return None
    tags = [int(tag) for tag in value]
    if any(tag <= 0 for tag in tags):
        raise ValueError(f"{context} must contain positive integer tags")
    return tags


def _normalize_selector_list(
    value: Sequence[Mapping[str, object]] | None,
    *,
    context: str,
) -> list[dict[str, object]] | None:
    if value is None:
        return None
    selectors: list[dict[str, object]] = []
    for selector in value:
        if not isinstance(selector, Mapping):
            raise ValueError(f"{context} must contain selector dictionaries")
        selectors.append(dict(selector))
    return selectors


class _AuxiliaryMeshOwner:
    """Mesh state for an authored non-magnetic geometry."""

    def __init__(self, shape: object, name: str) -> None:
        self._owner_state = _state.current()
        self._shape = shape
        self._name = name
        self._mesh_spec = _MeshSpecState()
        self._last_mesh_quality: object | None = None
        self.mesh = GeometryMeshHandle(self)

    def _assert_active_context(self) -> None:
        if _state.current() is not self._owner_state:
            raise RuntimeError(
                f"geometry mesh handle '{self._name}' belongs to a different authoring context"
            )

    @property
    def _fdm_cell_size(self) -> None:
        return None

    @_fdm_cell_size.setter
    def _fdm_cell_size(self, value: object) -> None:
        raise ValueError("cell_size requires a magnetic object; auxiliary geometry uses FEM mesh controls")

    def _resolved_geometry(self) -> object:
        return self._shape


class GeometryMeshHandle:
    """Explicit mesh workflow API bound to one flat-script geometry/magnet.

    Usage::

        flower = fm.geometry(fm.ImportedGeometry(source="nanoflower.stl"))
        flower.mesh(maximum_element_size=5e-9, algorithm_3d=10, optimize="Netgen")
        flower.mesh.size_field("Ball", VIn=1e-9, VOut=5e-9, Radius=20e-9)
        flower.mesh.build()
        report = flower.mesh.quality()
    """

    def __init__(self, owner: MagnetHandle | _AuxiliaryMeshOwner) -> None:
        self._owner = owner

    def auto(self, enabled: bool, *, force: bool = False) -> "GeometryMeshHandle":
        """Request local FEM sizing, optionally replacing authored size limits."""
        self._owner._assert_active_context()
        if type(enabled) is not bool:
            raise TypeError("body.mesh.auto(enabled) requires a bool")
        if type(force) is not bool:
            raise TypeError("body.mesh.auto force requires a bool")
        if force and not enabled:
            raise ValueError("body.mesh.auto force requires enabled=True")
        if not isinstance(self._owner, MagnetHandle):
            raise ValueError("body.mesh.auto requires a magnetic FEM object")
        object_id = self._owner.object_id or self._owner._name
        if enabled:
            _state._automatic_mesh_objects[object_id] = force
        else:
            _state._automatic_mesh_objects.pop(object_id, None)
        return self

    def __call__(
        self,
        *,
        cell_size: Sequence[float] | None = None,
        hmax: float | str | None = None,
        hmin: float | None = None,
        maximum_element_size: float | str | None = None,
        minimum_element_size: float | None = None,
        order: int | None = None,
        source: str | None = None,
        calibrate_for: str | None = None,
        size_preset: str | None = None,
        algorithm_2d: int | None = None,
        algorithm_3d: int | None = None,
        optimize: str | None = None,
        optimize_iterations: int | None = None,
        smoothing_steps: int | None = None,
        size_factor: float | None = None,
        size_from_curvature: int | None = None,
        curvature_factor: float | None = None,
        growth_rate: float | None = None,
        maximum_element_growth_rate: float | None = None,
        narrow_regions: int | None = None,
        narrow_region_resolution: float | None = None,
        interface_maximum_element_size: float | None = None,
        interface_hmax: float | None = None,
        interface_thickness: float | None = None,
        transition_distance: float | str | None = None,
        transition_growth: float | None = None,
        edge_maximum_element_size: float | None = None,
        edge_hmax: float | None = None,
        edge_thickness: float | None = None,
        edge_transition_distance: float | str | None = None,
        corner_maximum_element_size: float | None = None,
        corner_hmax: float | None = None,
        corner_extent: float | None = None,
        corner_transition_distance: float | str | None = None,
        boundary_layer_count: int | None = None,
        boundary_layer_thickness: float | None = None,
        boundary_layer_stretching: float | None = None,
        boundary_layer_target_surface_tags: Sequence[int] | None = None,
        boundary_layer_target_curve_tags: Sequence[int] | None = None,
        boundary_layer_target_surface_selectors: Sequence[Mapping[str, object]] | None = None,
        boundary_layer_target_curve_selectors: Sequence[Mapping[str, object]] | None = None,
        compute_quality: bool | None = None,
        per_element_quality: bool | None = None,
        mesh_strategy: str | None = None,
        topology: Literal["tetrahedral", "prismatic"] | None = None,
        through_thickness_elements: int | None = None,
        through_thickness_distribution: Literal[
            "fixed", "linear", "exponential"
        ]
        | None = None,
        through_thickness_element_ratio: float | None = None,
        through_thickness_symmetric: bool | None = None,
        sweep_face_meshing: Literal["triangular", "quadrilateral"] | None = None,
        sweep_direction: Literal["auto", "x", "y", "z"] | None = None,
        element_family: Literal["prism", "hex"] | None = None,
        transition_policy: Literal[
            "pyramid_to_tetrahedra", "pure_prism", "reject"
        ]
        | None = None,
        exact_layer_count: bool | None = None,
    ) -> "GeometryMeshHandle":
        return self.configure(
            cell_size=cell_size,
            hmax=hmax, hmin=hmin,
            maximum_element_size=maximum_element_size,
            minimum_element_size=minimum_element_size,
            order=order, source=source,
            calibrate_for=calibrate_for, size_preset=size_preset,
            algorithm_2d=algorithm_2d, algorithm_3d=algorithm_3d,
            optimize=optimize, optimize_iterations=optimize_iterations,
            smoothing_steps=smoothing_steps, size_factor=size_factor,
            size_from_curvature=size_from_curvature,
            curvature_factor=curvature_factor,
            growth_rate=growth_rate,
            maximum_element_growth_rate=maximum_element_growth_rate,
            narrow_regions=narrow_regions,
            narrow_region_resolution=narrow_region_resolution,
            interface_maximum_element_size=interface_maximum_element_size,
            interface_hmax=interface_hmax,
            interface_thickness=interface_thickness,
            transition_distance=transition_distance,
            transition_growth=transition_growth,
            edge_maximum_element_size=edge_maximum_element_size,
            edge_hmax=edge_hmax,
            edge_thickness=edge_thickness,
            edge_transition_distance=edge_transition_distance,
            corner_maximum_element_size=corner_maximum_element_size,
            corner_hmax=corner_hmax,
            corner_extent=corner_extent,
            corner_transition_distance=corner_transition_distance,
            boundary_layer_count=boundary_layer_count,
            boundary_layer_thickness=boundary_layer_thickness,
            boundary_layer_stretching=boundary_layer_stretching,
            boundary_layer_target_surface_tags=boundary_layer_target_surface_tags,
            boundary_layer_target_curve_tags=boundary_layer_target_curve_tags,
            boundary_layer_target_surface_selectors=boundary_layer_target_surface_selectors,
            boundary_layer_target_curve_selectors=boundary_layer_target_curve_selectors,
            compute_quality=compute_quality,
            per_element_quality=per_element_quality,
            mesh_strategy=mesh_strategy,
            topology=topology,
            through_thickness_elements=through_thickness_elements,
            through_thickness_distribution=through_thickness_distribution,
            through_thickness_element_ratio=through_thickness_element_ratio,
            through_thickness_symmetric=through_thickness_symmetric,
            sweep_face_meshing=sweep_face_meshing,
            sweep_direction=sweep_direction,
            element_family=element_family,
            transition_policy=transition_policy,
            exact_layer_count=exact_layer_count,
        )

    def configure(
        self,
        *,
        cell_size: Annotated[Sequence[float] | None, ParamMeta(unit="m", min=0.0, exclusive_min=True)] = None,
        hmax: Annotated[float | str | None, ParamMeta(unit="m", min=0.0, exclusive_min=True, alias_of="maximum_element_size", group="hmax_alias")] = None,
        hmin: Annotated[float | None, ParamMeta(unit="m", min=0.0, exclusive_min=True, alias_of="minimum_element_size", group="hmin_alias")] = None,
        maximum_element_size: Annotated[float | str | None, ParamMeta(unit="m", min=0.0, exclusive_min=True, group="hmax_alias")] = None,
        minimum_element_size: Annotated[float | None, ParamMeta(unit="m", min=0.0, exclusive_min=True, group="hmin_alias")] = None,
        order: Annotated[int | None, ParamMeta(unit="1", min=1.0, control="integer")] = None,
        source: str | None = None,
        calibrate_for: str | None = None,
        size_preset: str | None = None,
        algorithm_2d: int | None = None,
        algorithm_3d: int | None = None,
        optimize: str | None = None,
        optimize_iterations: int | None = None,
        smoothing_steps: int | None = None,
        size_factor: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True)] = None,
        size_from_curvature: int | None = None,
        curvature_factor: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True)] = None,
        growth_rate: Annotated[float | None, ParamMeta(unit="1", min=1.0, alias_of="maximum_element_growth_rate", group="growth_rate_alias")] = None,
        maximum_element_growth_rate: Annotated[float | None, ParamMeta(unit="1", min=1.0, group="growth_rate_alias")] = None,
        narrow_regions: int | None = None,
        narrow_region_resolution: float | None = None,
        interface_maximum_element_size: float | None = None,
        interface_hmax: float | None = None,
        interface_thickness: float | None = None,
        transition_distance: float | str | None = None,
        transition_growth: float | None = None,
        edge_maximum_element_size: float | None = None,
        edge_hmax: float | None = None,
        edge_thickness: float | None = None,
        edge_transition_distance: float | str | None = None,
        corner_maximum_element_size: float | None = None,
        corner_hmax: float | None = None,
        corner_extent: float | None = None,
        corner_transition_distance: float | str | None = None,
        boundary_layer_count: int | None = None,
        boundary_layer_thickness: float | None = None,
        boundary_layer_stretching: float | None = None,
        boundary_layer_target_surface_tags: Sequence[int] | None = None,
        boundary_layer_target_curve_tags: Sequence[int] | None = None,
        boundary_layer_target_surface_selectors: Sequence[Mapping[str, object]] | None = None,
        boundary_layer_target_curve_selectors: Sequence[Mapping[str, object]] | None = None,
        compute_quality: bool | None = None,
        per_element_quality: bool | None = None,
        mesh_strategy: str | None = None,
        topology: Literal["tetrahedral", "prismatic"] | None = None,
        through_thickness_elements: int | None = None,
        through_thickness_distribution: Literal[
            "fixed", "linear", "exponential"
        ]
        | None = None,
        through_thickness_element_ratio: float | None = None,
        through_thickness_symmetric: bool | None = None,
        sweep_face_meshing: Literal["triangular", "quadrilateral"] | None = None,
        sweep_direction: Literal["auto", "x", "y", "z"] | None = None,
        element_family: Literal["prism", "hex"] | None = None,
        transition_policy: Literal[
            "pyramid_to_tetrahedra", "pure_prism", "reject"
        ]
        | None = None,
        exact_layer_count: bool | None = None,
    ) -> "GeometryMeshHandle":
        """Configure mesh generation parameters.

        Parameters
        ----------
        maximum_element_size : float, optional
            Maximum element size (SI metres). ``hmax`` remains accepted as a
            compatibility alias.
        minimum_element_size : float, optional
            Minimum element size (SI metres). ``hmin`` remains accepted as a
            compatibility alias.
        order : int, optional
            Mesh connectivity order. Use 1 for Tet4 and set the
            magnetic space separately with ``study.fem_magnetization_order()``.
        source : str, optional
            Path to external mesh file.
        calibrate_for : str, optional
            High-level calibration profile. Currently ``"general_physics"``.
        size_preset : str, optional
            COMSOL-like size preset: ``"coarse"``, ``"normal"``, ``"fine"``,
            ``"finer"``, or ``"extra_fine"``.
        algorithm_2d : int, optional
            Gmsh 2D meshing algorithm (1=MeshAdapt, 5=Delaunay, 6=Frontal).
        algorithm_3d : int, optional
            Gmsh 3D meshing algorithm (1=Delaunay, 4=Frontal, 7=MMG3D, 10=HXT).
        optimize : str, optional
            Post-mesh optimization: "Netgen", "HighOrder", "Laplace2D", etc.
        optimize_iterations : int, optional
            Number of optimization passes.
        smoothing_steps : int, optional
            Laplacian smoothing steps after meshing.
        size_factor : float, optional
            Global mesh size scaling factor.
        size_from_curvature : int, optional
            Points per 2π curvature (0 = disabled).
        curvature_factor : float, optional
            COMSOL-like curvature refinement factor. Lower values mean stronger
            curvature-based refinement when ``size_from_curvature`` is not set.
        growth_rate : float, optional
            Target growth ratio between neighboring elements (`Mesh.SmoothRatio`).
        narrow_regions : int, optional
            Minimum elements across narrow gaps (0 = disabled).
        narrow_region_resolution : float, optional
            COMSOL-like narrow-gap resolution strength. Higher values mean
            stronger refinement when ``narrow_regions`` is not set.
        compute_quality : bool, optional
            Extract SICN/gamma quality metrics after meshing.
        per_element_quality : bool, optional
            Include per-element quality arrays (for visualization).
        topology : str, optional
            Requested element topology: ``"prismatic"`` or ``"tetrahedral"``.
        sweep_direction : str, optional
            Swept-mesh direction: ``"auto"``, ``"x"``, ``"y"``, or ``"z"``.
        element_family : str, optional
            Swept volume family: ``"prism"`` or ``"hex"``.
        transition_policy : str, optional
            Shared-domain transition policy: ``"pyramid_to_tetrahedra"`` or
            ``"reject"``.
        exact_layer_count : bool, optional
            Require the requested through-thickness element count exactly.
        """
        self._owner._assert_active_context()
        if source is not None and (
            not isinstance(source, str) or not source.strip()
            or Path(source).suffix.lower() != ".npz"
        ):
            raise ValueError("per-object mesh source requires a non-empty MeshData NPZ path")

        spec = copy.deepcopy(self._owner._mesh_spec)
        if source is not None:
            spec.source = source
        if cell_size is not None:
            if any(
                value is not None
                for value in (hmax, hmin, maximum_element_size, minimum_element_size)
            ) or spec.is_configured():
                raise ValueError(
                    "cell_size cannot be combined with maximum_element_size, "
                    "minimum_element_size, hmax, hmin, or other FEM mesh controls"
                )
            vector = as_vector3(cell_size, f"{self._owner._name}.mesh.cell_size")
            for index, component in enumerate(vector):
                require_positive(component, f"{self._owner._name}.mesh.cell_size[{index}]")
            self._owner._fdm_cell_size = vector
            return self
        if self._owner._fdm_cell_size is not None:
            raise ValueError(
                "maximum_element_size and other FEM mesh controls cannot be combined "
                "with cell_size"
            )
        resolved_hmax, resolved_hmin, resolved_growth_rate = _coalesce_mesh_size_controls(
            hmax=hmax,
            hmin=hmin,
            maximum_element_size=maximum_element_size,
            minimum_element_size=minimum_element_size,
            growth_rate=growth_rate,
            maximum_element_growth_rate=maximum_element_growth_rate,
        )
        _validate_mesh_control_values(
            maximum_element_size=resolved_hmax,
            minimum_element_size=resolved_hmin,
            growth_rate=resolved_growth_rate,
            narrow_regions=narrow_regions,
            context=f"{self._owner._name}.mesh",
        )
        if resolved_hmax is not None:
            spec.hmax = resolved_hmax
        if resolved_hmin is not None:
            spec.hmin = resolved_hmin
        if order is not None:
            spec.order = order
        if spec.source is not None and spec.order not in {None, 1}:
            raise ValueError("explicit owner-bound MeshData source requires FEM P1")
        if calibrate_for is not None:
            spec.calibrate_for = _normalize_mesh_calibration(calibrate_for)
        if size_preset is not None:
            spec.size_preset = _normalize_mesh_preset(size_preset)
        if algorithm_2d is not None:
            spec.algorithm_2d = algorithm_2d
        if algorithm_3d is not None:
            spec.algorithm_3d = algorithm_3d
        if optimize is not None:
            spec.optimize_method = optimize
        if optimize_iterations is not None:
            spec.optimize_iterations = optimize_iterations
        if smoothing_steps is not None:
            spec.smoothing_steps = smoothing_steps
        if size_factor is not None:
            spec.size_factor = size_factor
        if size_from_curvature is not None:
            spec.size_from_curvature = size_from_curvature
        if curvature_factor is not None:
            spec.curvature_factor = float(curvature_factor)
        if resolved_growth_rate is not None:
            spec.growth_rate = resolved_growth_rate
        if narrow_regions is not None:
            spec.narrow_regions = narrow_regions
        if narrow_region_resolution is not None:
            spec.narrow_region_resolution = float(narrow_region_resolution)
        resolved_interface_maximum_element_size = (
            interface_maximum_element_size
            if interface_maximum_element_size is not None
            else interface_hmax
        )
        resolved_edge_maximum_element_size = (
            edge_maximum_element_size
            if edge_maximum_element_size is not None
            else edge_hmax
        )
        resolved_corner_maximum_element_size = (
            corner_maximum_element_size
            if corner_maximum_element_size is not None
            else corner_hmax
        )
        if resolved_interface_maximum_element_size is not None:
            require_positive(
                float(resolved_interface_maximum_element_size),
                f"{self._owner._name}.mesh.interface_maximum_element_size",
            )
            spec.interface_hmax = float(resolved_interface_maximum_element_size)
        if interface_thickness is not None:
            require_positive(float(interface_thickness), f"{self._owner._name}.mesh.interface_thickness")
            spec.interface_thickness = float(interface_thickness)
        if transition_distance is not None:
            spec.transition_distance = _normalize_transition_distance_value(
                transition_distance,
                context=f"{self._owner._name}.mesh.transition_distance",
                allow_zero=True,
            )
        if transition_growth is not None:
            require_positive(float(transition_growth), f"{self._owner._name}.mesh.transition_growth")
            spec.transition_growth = float(transition_growth)
        if resolved_edge_maximum_element_size is not None:
            require_positive(
                float(resolved_edge_maximum_element_size),
                f"{self._owner._name}.mesh.edge_maximum_element_size",
            )
            spec.edge_hmax = float(resolved_edge_maximum_element_size)
        if edge_thickness is not None:
            require_positive(float(edge_thickness), f"{self._owner._name}.mesh.edge_thickness")
            spec.edge_thickness = float(edge_thickness)
        if edge_transition_distance is not None:
            spec.edge_transition_distance = _normalize_transition_distance_value(
                edge_transition_distance,
                context=f"{self._owner._name}.mesh.edge_transition_distance",
                allow_zero=False,
            )
        if resolved_corner_maximum_element_size is not None:
            require_positive(
                float(resolved_corner_maximum_element_size),
                f"{self._owner._name}.mesh.corner_maximum_element_size",
            )
            spec.corner_hmax = float(resolved_corner_maximum_element_size)
        if corner_extent is not None:
            require_positive(float(corner_extent), f"{self._owner._name}.mesh.corner_extent")
            spec.corner_extent = float(corner_extent)
        if corner_transition_distance is not None:
            spec.corner_transition_distance = _normalize_transition_distance_value(
                corner_transition_distance,
                context=f"{self._owner._name}.mesh.corner_transition_distance",
                allow_zero=False,
            )
        if boundary_layer_count is not None:
            count = int(boundary_layer_count)
            if count < 1:
                raise ValueError(f"{self._owner._name}.mesh.boundary_layer_count must be >= 1")
            spec.boundary_layer_count = count
        if boundary_layer_thickness is not None:
            require_positive(
                float(boundary_layer_thickness),
                f"{self._owner._name}.mesh.boundary_layer_thickness",
            )
            spec.boundary_layer_thickness = float(boundary_layer_thickness)
        if boundary_layer_stretching is not None:
            require_positive(
                float(boundary_layer_stretching),
                f"{self._owner._name}.mesh.boundary_layer_stretching",
            )
            spec.boundary_layer_stretching = float(boundary_layer_stretching)
        if boundary_layer_target_surface_tags is not None:
            spec.boundary_layer_target_surface_tags = _normalize_int_tags(
                boundary_layer_target_surface_tags,
                context=f"{self._owner._name}.mesh.boundary_layer_target_surface_tags",
            )
        if boundary_layer_target_curve_tags is not None:
            spec.boundary_layer_target_curve_tags = _normalize_int_tags(
                boundary_layer_target_curve_tags,
                context=f"{self._owner._name}.mesh.boundary_layer_target_curve_tags",
            )
        if boundary_layer_target_surface_selectors is not None:
            spec.boundary_layer_target_surface_selectors = _normalize_selector_list(
                boundary_layer_target_surface_selectors,
                context=f"{self._owner._name}.mesh.boundary_layer_target_surface_selectors",
            )
        if boundary_layer_target_curve_selectors is not None:
            spec.boundary_layer_target_curve_selectors = _normalize_selector_list(
                boundary_layer_target_curve_selectors,
                context=f"{self._owner._name}.mesh.boundary_layer_target_curve_selectors",
            )
        if compute_quality is not None:
            spec.compute_quality = compute_quality
            spec.compute_quality_configured = True
        if per_element_quality is not None:
            spec.per_element_quality = per_element_quality
            spec.per_element_quality_configured = True
        if mesh_strategy is not None:
            spec.mesh_strategy = mesh_strategy
        if topology is not None:
            spec.topology = topology
        if through_thickness_elements is not None:
            spec.through_thickness_elements = through_thickness_elements
        if through_thickness_distribution is not None:
            spec.through_thickness_distribution = through_thickness_distribution
        if through_thickness_element_ratio is not None:
            spec.through_thickness_element_ratio = through_thickness_element_ratio
        if through_thickness_symmetric is not None:
            spec.through_thickness_symmetric = through_thickness_symmetric
        if sweep_face_meshing is not None:
            spec.sweep_face_meshing = sweep_face_meshing
        if sweep_direction is not None:
            spec.sweep_direction = sweep_direction
        if element_family is not None:
            spec.element_family = element_family
        if transition_policy is not None:
            spec.transition_policy = transition_policy
        if exact_layer_count is not None:
            spec.exact_layer_count = exact_layer_count
        _validate_perimeter_refinement_spec(
            self._owner._shape,
            spec,
            context=f"{self._owner._name}.mesh",
        )
        _validate_layered_mesh_spec(
            spec,
            context=f"{self._owner._name}.mesh",
            require_complete=True,
        )
        self._owner._mesh_spec = spec
        return self

    def algorithm(self, *, dim2: int | None = None, dim3: int | None = None) -> "GeometryMeshHandle":
        """Set meshing algorithms.

        Examples::

            flower.mesh.algorithm(dim3=10)  # HXT for 3D
            flower.mesh.algorithm(dim2=6, dim3=1)  # Frontal-Delaunay 2D, Delaunay 3D
        """
        self._owner._assert_active_context()
        if dim2 is not None:
            self._owner._mesh_spec.algorithm_2d = dim2
        if dim3 is not None:
            self._owner._mesh_spec.algorithm_3d = dim3
        return self

    def material_pairs(
        self, other: Material | MagnetoelasticMaterial | PublishedMaterialVersion, *,
        id: str, name: str, hmax: float, transition: float = 0.0, exclude: Sequence[str] = (),
    ) -> "GeometryMeshHandle":
        """Expand current whole-object material assignments into explicit interface rules.

        Local materials match by instance, catalog entries by family and version.
        Exclusions use immutable object IDs. An absent shared face never becomes a
        gap rule. All generated rules remain editable on this policy's owner.
        """
        from .meshing._local_rules import validate_rule

        self._owner._assert_active_context()
        material = getattr(self._owner, "material", None)
        if not isinstance(material, (Material, MagnetoelasticMaterial, PublishedMaterialVersion)):
            raise ValueError("material_pairs requires a magnetic owner with an assigned material")
        if not isinstance(other, (Material, MagnetoelasticMaterial, PublishedMaterialVersion)):
            raise ValueError("material_pairs requires an assigned second material")
        if not isinstance(id, str) or not id.strip() or not isinstance(name, str) or not name.strip():
            raise ValueError("material_pairs requires an ID and name")
        if isinstance(exclude, str) or not all(isinstance(item, str) and item for item in exclude):
            raise ValueError("exclude requires a sequence of object IDs")

        def matches(a, b):
            return a is b or (isinstance(a, PublishedMaterialVersion) and isinstance(b, PublishedMaterialVersion)
                              and (a.family, a.version) == (b.family, b.version))

        if matches(material, other):
            raise ValueError("material_pairs requires two distinct materials")
        groups = [
            {body.object_id or body._name for body in _state._magnets if matches(body.material, selected)}
            for selected in (material, other)
        ]
        omitted = set(exclude)
        if len(omitted) != len(exclude) or omitted - groups[0] - groups[1]:
            raise ValueError("exclude contains duplicate or unknown object IDs")
        first, second = (sorted(group - omitted) for group in groups)
        if not first or not second:
            raise ValueError("material_pairs requires at least one included object per material")
        if len(first) * len(second) > 4096:
            raise ValueError("material_pairs exceeds 4096 candidates, exclude objects or select individual pairs")
        used = {f["params"]["id"] for f in self._owner._mesh_spec.size_fields if f["kind"] == "LocalRule"}
        pending = []
        for a in first:
            for b in second:
                key = id + "/" + json.dumps([a, b], ensure_ascii=False, separators=(",", ":"))
                if key in used:
                    raise ValueError(f"duplicate material pair rule ID {key}")
                rule = dict(id=key, name=f"{name} · {a} / {b}", hmax=hmax, transition=transition,
                            enabled=True, frame="world",
                            target=dict(kind="pair", first_id=a, other_id=b, shared_only=True))
                validate_rule(rule)
                pending.append(rule)
        for rule in pending:
            self.local_rule(**rule)
        return self

    def local_rule(
        self, *, id: str, name: str, target: Mapping[str, object], hmax: float,
        transition: float = 0.0, frame: str = "object", enabled: bool = True,
        exclude: Sequence[str] = (), overrides: Mapping[str, float] | None = None,
        origin: Mapping[str, object] | None = None,
        field_origin: Mapping[str, object] | None = None,
    ) -> "GeometryMeshHandle":
        """Attach a version-independent FEM selection to this object (lengths in m).

        Crossing IDs such as L0:R1/L1:R1 follow layer and rod indices.
        A world-space box stays fixed when its owner moves.
        For CAD, use target={"kind": "cad", "level": "edge", "mode": "intersection",
        "angle_deg": 45., "include": [], "exclude": [], "scope": "both",
        "hmin": 0.5e-9, "thickness": 4e-9, "growth": 1.3}. Manual IDs are
        returned by mesh_diagnostics.cad_catalog. They are never OCC tag numbers.
        """
        params = dict(id=id, name=name, target=dict(target), hmax=hmax,
                      transition=transition, frame=frame, enabled=enabled)
        if exclude:
            params["exclude"] = list(exclude)
        if overrides:
            params["overrides"] = dict(overrides)
        if origin is not None:
            params["origin"] = dict(origin)
        if field_origin is not None:
            params["field_origin"] = dict(field_origin)
        return self.size_field("LocalRule", **params)

    def size_field(self, kind: str, **params: object) -> "GeometryMeshHandle":
        """Add a Gmsh mesh size field.

        Examples::

            flower.mesh.size_field("Ball",
                VIn=1e-9, VOut=5e-9,
                Radius=20e-9,
                XCenter=0, YCenter=0, ZCenter=0,
            )
            flower.mesh.size_field("Box", VIn=2e-9, VOut=5e-9,
                XMin=-50e-9, XMax=50e-9,
                YMin=-50e-9, YMax=50e-9,
                ZMin=-5e-9, ZMax=5e-9,
            )
        """
        self._owner._assert_active_context()
        if kind == "LocalRule":
            from .meshing._local_rules import bind_contact_state, validate_rule
            validate_rule(params)
            params = bind_contact_state(params, self._owner._shape)
            if _state._backend == "fdm":
                raise ValueError("local mesh rules require FEM, local FDM refinement is unavailable")
            if any(f["kind"] == kind and f["params"]["id"] == params["id"]
                   for f in self._owner._mesh_spec.size_fields):
                raise ValueError(f"duplicate local mesh rule ID {params['id']}")
        self._owner._mesh_spec.size_fields.append({"kind": kind, "params": json.loads(json.dumps(params, allow_nan=False))})
        return self

    def build(self) -> "GeometryMeshHandle":
        self._owner._assert_active_context()
        self._owner._mesh_spec.build_requested = True
        if _capture_binding.current().enabled:
            return self
        _build_explicit_mesh_assets(_include_mesh_ir=False)
        return self

    def optimize(self, method: str | None = None, iterations: int = 1) -> "GeometryMeshHandle":
        self._owner._assert_active_context()
        self._owner._mesh_spec.operations.append(
            _MeshOperationSpec(
                kind="optimize",
                params={"method": method or "default", "iterations": iterations},
            )
        )
        return self

    def refine(self, steps: int = 1) -> "GeometryMeshHandle":
        self._owner._assert_active_context()
        self._owner._mesh_spec.operations.append(
            _MeshOperationSpec(kind="refine", params={"steps": steps})
        )
        return self

    def _curved_operation(self, kind: str, **params: object) -> "GeometryMeshHandle":
        self._owner._assert_active_context()
        if not isinstance(self._owner, MagnetHandle):
            raise ValueError(f"body.mesh.{kind} requires a magnetic FEM object")
        if _state._domain_mesh_source is not None:
            raise ValueError(f"body.mesh.{kind} cannot be added to an imported domain mesh")
        if _state._backend == "fdm" or self._owner._fdm_cell_size is not None:
            raise ValueError(f"body.mesh.{kind} requires FEM and cannot use cell_size")
        self._owner._mesh_spec.operations.append(
            _MeshOperationSpec(kind=kind, params=_normalize_curved_operation(kind, params))
        )
        return self

    def woodpile_shell(
        self, *,
        cap_start: Annotated[float, ParamMeta(unit="m", min=0.0, exclusive_min=True)],
        cap_maximum_element_size: Annotated[float, ParamMeta(unit="m", min=0.0, exclusive_min=True)],
        transition_distance: Annotated[float, ParamMeta(unit="m", min=0.0, exclusive_min=True)],
        grading_half_size: Annotated[Sequence[float], ParamMeta(unit="m", min=0.0, exclusive_min=True)],
        interface_tolerance: Annotated[float, ParamMeta(unit="m", min=0.0)],
    ) -> "GeometryMeshHandle":
        """Set the quadratic shared-mesh profile for a magnetic woodpile shell.

        All lengths are in metres. The cap size applies from max(abs(x), abs(y))
        equal to cap_start outwards, with a transition towards the body interior.
        Grading into air starts outside the three world-centred half sizes.
        Interface tolerance limits displacement of quadratic interface nodes.
        """
        return self._curved_operation(
            "woodpile_shell", cap_start=cap_start, cap_maximum_element_size=cap_maximum_element_size,
            transition_distance=transition_distance, grading_half_size=grading_half_size,
            interface_tolerance=interface_tolerance,
        )

    def refine_region(
        self, *,
        splits: Annotated[int, ParamMeta(unit="1", min=1.0, control="integer")],
        outside_xy: Annotated[float | None, ParamMeta(unit="m", min=0.0, exclusive_min=True)] = None,
        bounds: Annotated[Sequence[Sequence[float]] | None, ParamMeta(unit="m")] = None,
        priority_ramp: Annotated[Sequence[float] | None, ParamMeta(unit="m", min=0.0)] = None,
    ) -> "GeometryMeshHandle":
        """Bisect shared tetrahedral edges in a world-space region at mesh build.

        Select edge midpoints outside a centred XY square of half-width outside_xy
        or inside inclusive (lower_xyz, upper_xyz) bounds. All lengths are in
        metres. A priority_ramp=(lo, hi) scales chord length by 1 to 1.25 as
        max(abs(x), abs(y)) increases from lo to hi. Calls run in authored order.
        """
        return self._curved_operation(
            "refine_region", splits=splits, outside_xy=outside_xy, bounds=bounds,
            priority_ramp=priority_ramp,
        )

    def smooth(self, iterations: int = 1) -> "GeometryMeshHandle":
        self._owner._assert_active_context()
        self._owner._mesh_spec.operations.append(
            _MeshOperationSpec(kind="smooth", params={"iterations": iterations})
        )
        return self

    def swept(
        self,
        elements: int = 6,
        distribution: Literal["fixed", "linear", "exponential"] = "fixed",
        element_ratio: float = 1.0,
        symmetric: bool = False,
        face_meshing: Literal["triangular", "quadrilateral"] = "triangular",
        sweep_direction: Literal["auto", "x", "y", "z"] = "auto",
        transition: Literal["pyramid_to_tetrahedra", "pure_prism", "reject"] | None = None,
        exact_layers: bool | None = None,
    ) -> "GeometryMeshHandle":
        """Configure swept (through-thickness) meshing for thin-film geometries.

        Parameters
        ----------
        elements : int
            Number of element layers through the thin dimension.
        distribution : str
            Layer height distribution: ``"fixed"``, ``"linear"``, or ``"exponential"``.
        element_ratio : float
            Ratio of last to first layer height for non-uniform distributions.
        symmetric : bool
            Mirror the distribution about the mid-plane.
        face_meshing : str
            Source face mesh type: ``"triangular"`` or ``"quadrilateral"``.
        sweep_direction : str
            ``"auto"`` or the explicit sweep axis ``"x"``, ``"y"``, or ``"z"``.
        transition : str, optional
            ``"pyramid_to_tetrahedra"`` for prism-to-tet shared-domain
            transition, or ``"reject"`` when no transition is permitted.
        exact_layers : bool, optional
            Require the realized mesh to preserve exactly ``elements`` layers.
        """
        self._owner._assert_active_context()
        layer_count = _element_layer_count(
            elements,
            context=f"{self._owner._name}.mesh.swept.elements",
        )
        if distribution not in {"fixed", "linear", "exponential"}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept.distribution must be "
                "'fixed', 'linear', or 'exponential'"
            )
        if face_meshing not in {"triangular", "quadrilateral"}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept.face_meshing must be "
                "'triangular' or 'quadrilateral'"
            )
        if sweep_direction not in {"auto", "x", "y", "z"}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept.sweep_direction must be "
                "'auto', 'x', 'y', or 'z'"
            )
        if exact_layers is not None and not isinstance(exact_layers, bool):
            raise TypeError(f"{self._owner._name}.mesh.swept.exact_layers must be bool")

        element_family = "prism" if face_meshing == "triangular" else "hex"
        resolved_transition = transition or (
            "pyramid_to_tetrahedra" if element_family == "prism" else "reject"
        )
        if resolved_transition not in {"pyramid_to_tetrahedra", "pure_prism", "reject"}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept.transition must be "
                "'pyramid_to_tetrahedra', 'pure_prism', or 'reject'"
            )
        if element_family == "hex" and resolved_transition in {"pyramid_to_tetrahedra", "pure_prism"}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept quadrilateral/hex meshing "
                f"contradicts transition={resolved_transition!r}"
            )
        resolved_exact_layers = True if exact_layers is None else exact_layers
        if (
            element_family == "prism"
            and not resolved_exact_layers
            and _state._execution_mode != "extended"
        ):
            raise ValueError(
                f"{self._owner._name}.mesh.swept prismatic strict intent "
                "requires exact_layers=True"
            )
        if resolved_exact_layers and distribution != "fixed":
            raise ValueError(
                f"{self._owner._name}.mesh.swept exact layers require distribution='fixed'"
            )
        if resolved_exact_layers and (not math.isclose(element_ratio, 1.0) or symmetric):
            raise ValueError(
                f"{self._owner._name}.mesh.swept fixed exact layers reject graded or symmetric distribution"
            )

        spec = copy.deepcopy(self._owner._mesh_spec)
        _clear_layered_mesh_intent(spec)
        if element_family == "prism" and spec.order not in {None, 1}:
            raise ValueError(
                f"{self._owner._name}.mesh.swept prismatic topology supports order=1 only"
            )
        spec.mesh_strategy = "swept_prism" if element_family == "prism" else "swept_hex"
        spec.through_thickness_elements = layer_count
        spec.through_thickness_distribution = distribution
        spec.through_thickness_element_ratio = element_ratio
        spec.through_thickness_symmetric = symmetric
        spec.sweep_face_meshing = face_meshing
        spec.topology = None
        spec.sweep_direction = sweep_direction
        spec.element_family = element_family
        spec.transition_policy = resolved_transition
        spec.exact_layer_count = resolved_exact_layers
        _validate_layered_mesh_spec(
            spec,
            context=f"{self._owner._name}.mesh.swept",
            require_complete=True,
        )
        self._owner._mesh_spec = spec
        return self

    def thin_film(
        self,
        *,
        hmax: float | str | None = None,
        hmin: float | None = None,
        maximum_element_size: float | str | None = None,
        minimum_element_size: float | None = None,
        order: int | None = None,
        curvature_factor: float | None = None,
        narrow_region_resolution: float | None = None,
        layers: int = 1,
        topology: Literal["tetrahedral", "prismatic"] | None = None,
        exact_layers: bool | None = None,
        transition: Literal["pyramid_to_tetrahedra", "pure_prism", "reject"] | None = None,
        interface_maximum_element_size: float | None = None,
        surface_maximum_element_size: float | None = None,
        interface_thickness: float | None = None,
        surface_thickness: float | None = None,
        transition_distance: float | str | None = None,
        surface_transition_distance: float | str | None = None,
        edge_maximum_element_size: float | None = None,
        edge_thickness: float | None = None,
        edge_transition_distance: float | str | None = None,
        corner_maximum_element_size: float | None = None,
        corner_extent: float | None = None,
        corner_transition_distance: float | str | None = None,
    ) -> "GeometryMeshHandle":
        """Configure explicit thin-film FEM mesh intent.

        Omitting ``topology`` preserves the legacy conforming tetrahedral
        preset. ``topology="prismatic"`` requests strict P1 prism layers with
        a pyramid-to-tetrahedra shared-domain transition.
        """
        self._owner._assert_active_context()
        layer_count = _element_layer_count(
            layers,
            context=f"{self._owner._name}.mesh.thin_film.layers",
        )
        if topology not in {None, "tetrahedral", "prismatic"}:
            raise ValueError(
                f"{self._owner._name}.mesh.thin_film.topology must be "
                "'tetrahedral' or 'prismatic'"
            )
        if exact_layers is not None and not isinstance(exact_layers, bool):
            raise TypeError(f"{self._owner._name}.mesh.thin_film.exact_layers must be bool")

        prismatic = topology == "prismatic"
        if prismatic:
            if order not in {None, 1}:
                raise ValueError(
                    f"{self._owner._name}.mesh.thin_film prismatic topology supports order=1 only"
                )
            if exact_layers is False and _state._execution_mode != "extended":
                raise ValueError(
                    f"{self._owner._name}.mesh.thin_film prismatic strict intent "
                    "requires exact_layers=True"
                )
            resolved_transition = transition or "pyramid_to_tetrahedra"
            if resolved_transition not in {"pyramid_to_tetrahedra", "pure_prism"}:
                raise ValueError(
                    f"{self._owner._name}.mesh.thin_film prismatic topology requires "
                    "transition='pyramid_to_tetrahedra' or transition='pure_prism'"
                )
        else:
            if exact_layers is not None or transition is not None:
                raise ValueError(
                    f"{self._owner._name}.mesh.thin_film exact_layers/transition "
                    "require topology='prismatic'"
                )
            resolved_transition = None

        spec = self._owner._mesh_spec
        resolved_hmax, resolved_hmin, _ = _coalesce_mesh_size_controls(
            hmax=hmax,
            hmin=hmin,
            maximum_element_size=maximum_element_size,
            minimum_element_size=minimum_element_size,
            growth_rate=None,
            maximum_element_growth_rate=None,
        )
        body_hmax = _positive_float_or_none(resolved_hmax) or _positive_float_or_none(spec.hmax)

        if prismatic:
            original_spec = self._owner._mesh_spec
            candidate = copy.deepcopy(original_spec)
            _clear_layered_mesh_intent(candidate)
            candidate.mesh_strategy = "swept_prism"
            candidate.through_thickness_elements = layer_count
            candidate.through_thickness_distribution = "fixed"
            candidate.through_thickness_symmetric = False
            candidate.sweep_face_meshing = "triangular"
            candidate.topology = "prismatic"
            candidate.sweep_direction = "auto"
            candidate.element_family = "prism"
            candidate.transition_policy = resolved_transition
            candidate.exact_layer_count = True if exact_layers is None else exact_layers
            self._owner._mesh_spec = candidate
            try:
                return self.configure(
                    maximum_element_size=resolved_hmax,
                    minimum_element_size=resolved_hmin,
                    order=1,
                    curvature_factor=curvature_factor,
                    narrow_region_resolution=narrow_region_resolution,
                    interface_maximum_element_size=(
                        surface_maximum_element_size
                        if surface_maximum_element_size is not None
                        else interface_maximum_element_size
                    ),
                    interface_thickness=(
                        surface_thickness
                        if surface_thickness is not None
                        else interface_thickness
                    ),
                    transition_distance=(
                        surface_transition_distance
                        if surface_transition_distance is not None
                        else transition_distance
                    ),
                    edge_maximum_element_size=edge_maximum_element_size,
                    edge_thickness=edge_thickness,
                    edge_transition_distance=edge_transition_distance,
                    corner_maximum_element_size=corner_maximum_element_size,
                    corner_extent=corner_extent,
                    corner_transition_distance=corner_transition_distance,
                    mesh_strategy="swept_prism",
                    through_thickness_elements=layer_count,
                    through_thickness_distribution="fixed",
                    sweep_face_meshing="triangular",
                )
            except Exception:
                self._owner._mesh_spec = original_spec
                raise

        thickness = None
        try:
            from fullmag.meshing._gmsh_swept import classify_sweepability

            thickness = classify_sweepability(self._owner._shape).thickness
        except Exception:
            thickness = None

        body_hmin = resolved_hmin if resolved_hmin is not None else spec.hmin
        if body_hmin is None and thickness is not None:
            body_hmin = float(thickness) / float(layer_count)

        surface_hmax = (
            surface_maximum_element_size
            if surface_maximum_element_size is not None
            else interface_maximum_element_size
        )
        if surface_hmax is None:
            surface_hmax = body_hmax
        surface_shell = surface_thickness if surface_thickness is not None else interface_thickness
        if surface_shell is None:
            surface_shell = _positive_float_or_none(surface_hmax) or body_hmin or thickness
        surface_transition = (
            surface_transition_distance
            if surface_transition_distance is not None
            else transition_distance
        )
        if surface_transition is None and _positive_float_or_none(surface_hmax) is not None:
            surface_transition = float(_positive_float_or_none(surface_hmax)) * 8.0

        edge_hmax = edge_maximum_element_size if edge_maximum_element_size is not None else body_hmin
        edge_shell = edge_thickness if edge_thickness is not None else surface_shell
        edge_transition = edge_transition_distance
        if edge_transition is None and surface_transition is not None:
            edge_transition = (
                surface_transition
                if isinstance(surface_transition, str)
                else float(surface_transition) * 0.5
            )
        if edge_hmax is None:
            edge_shell = None
            edge_transition = None

        corner_hmax = (
            corner_maximum_element_size
            if corner_maximum_element_size is not None
            else edge_hmax
        )
        resolved_corner_extent = corner_extent if corner_extent is not None else edge_shell
        resolved_corner_transition = (
            corner_transition_distance
            if corner_transition_distance is not None
            else edge_transition
        )
        if corner_hmax is None:
            resolved_corner_extent = None
            resolved_corner_transition = None

        validation_hmin = body_hmin
        if (
            isinstance(body_hmax, (int, float))
            and body_hmin is not None
            and body_hmin > float(body_hmax)
        ):
            # Preserve the legacy thin-film metadata contract: the inferred
            # through-thickness target may be larger than the in-plane hmax.
            validation_hmin = None

        original_spec = self._owner._mesh_spec
        candidate = copy.deepcopy(original_spec)
        _clear_layered_mesh_intent(candidate)
        candidate.mesh_strategy = "thin_film_tetrahedral"
        candidate.through_thickness_elements = layer_count
        candidate.through_thickness_distribution = "fixed"
        candidate.through_thickness_symmetric = False
        candidate.sweep_face_meshing = "triangular"
        self._owner._mesh_spec = candidate
        try:
            configured = self.configure(
                maximum_element_size=resolved_hmax,
                minimum_element_size=validation_hmin,
                order=order,
                curvature_factor=curvature_factor,
                narrow_region_resolution=narrow_region_resolution,
                interface_maximum_element_size=surface_hmax,
                interface_thickness=surface_shell,
                transition_distance=surface_transition,
                edge_maximum_element_size=edge_hmax,
                edge_thickness=edge_shell,
                edge_transition_distance=edge_transition,
                corner_maximum_element_size=corner_hmax,
                corner_extent=resolved_corner_extent,
                corner_transition_distance=resolved_corner_transition,
                mesh_strategy="thin_film_tetrahedral",
                through_thickness_elements=layer_count,
                through_thickness_distribution="fixed",
                sweep_face_meshing="triangular",
            )
        except Exception:
            self._owner._mesh_spec = original_spec
            raise
        spec = self._owner._mesh_spec
        if validation_hmin is None and body_hmin is not None:
            spec.hmin = body_hmin
        return configured

    def quality(self) -> object | None:
        """Return the last quality report if ``compute_quality`` was enabled.

        Returns the ``MeshQualityReport`` from the most recent ``build()`` call,
        or ``None`` if quality extraction was not requested.
        """
        self._owner._assert_active_context()
        return self._owner._last_mesh_quality


# ---------------------------------------------------------------------------
# Study-root builder metadata
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class StudyUniverseConfig:
    """Study-level world/domain box used by the emerging study builder."""

    mode: str = "auto"
    size: tuple[float, float, float] | None = None
    center: tuple[float, float, float] = (0.0, 0.0, 0.0)
    padding: tuple[float, float, float] = (0.0, 0.0, 0.0)
    airbox_hmax: float | None = None
    airbox_hmin: float | None = None
    airbox_growth_rate: float | None = None
    airbox_grading: str | None = None
    airbox_curvature_factor: float | None = None
    airbox_narrow_region_resolution: float | None = None

    def __post_init__(self) -> None:
        if self.mode not in {"auto", "manual"}:
            raise ValueError("universe mode must be 'auto' or 'manual'")
        if self.size is not None:
            normalized_size = as_vector3(self.size, "size")
            for index, component in enumerate(normalized_size):
                require_positive(component, f"size[{index}]")
            object.__setattr__(self, "size", normalized_size)
        object.__setattr__(self, "center", as_vector3(self.center, "center"))
        normalized_padding = as_vector3(self.padding, "padding")
        for index, component in enumerate(normalized_padding):
            require_non_negative(component, f"padding[{index}]")
        object.__setattr__(self, "padding", normalized_padding)
        if self.airbox_hmax is not None:
            object.__setattr__(self, "airbox_hmax", float(self.airbox_hmax))
            require_positive(self.airbox_hmax, "airbox_hmax")
        if self.airbox_hmin is not None:
            object.__setattr__(self, "airbox_hmin", float(self.airbox_hmin))
            require_positive(self.airbox_hmin, "airbox_hmin")
        if self.airbox_growth_rate is not None:
            object.__setattr__(self, "airbox_growth_rate", float(self.airbox_growth_rate))
            if (
                not math.isfinite(self.airbox_growth_rate)
                or self.airbox_growth_rate <= 1.0
            ):
                raise ValueError(
                    "airbox_growth_rate must be finite and greater than 1.0; "
                    "use None to disable geometric grading"
                )
        if self.airbox_grading is not None:
            normalized_grading = str(self.airbox_grading).strip().lower()
            if normalized_grading not in {"auto", "geometric", "linear"}:
                raise ValueError(
                    "airbox_grading must be one of 'auto', 'geometric', or 'linear'"
                )
            object.__setattr__(self, "airbox_grading", normalized_grading)
        # Note 0107: air feature controls relax toward the far-air maximum.
        for name in ("airbox_curvature_factor", "airbox_narrow_region_resolution"):
            value = getattr(self, name)
            if value is None:
                continue
            object.__setattr__(self, name, float(value))
            if not math.isfinite(getattr(self, name)) or getattr(self, name) <= 0.0:
                raise ValueError(f"{name} must be finite and greater than 0")
            if self.airbox_hmax is None:
                raise ValueError(
                    f"{name} requires the universe maximum_element_size"
                )
        # Validate that minimum_element_size <= maximum_element_size if both are set
        if self.airbox_hmin is not None and self.airbox_hmax is not None:
            if self.airbox_hmin > self.airbox_hmax:
                raise ValueError(
                    f"airbox minimum_element_size ({self.airbox_hmin}) cannot be greater than airbox maximum_element_size ({self.airbox_hmax})"
                )
        if self.mode == "manual" and self.size is None:
            raise ValueError("manual universe mode requires an explicit size")

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "mode": self.mode,
            "size": list(self.size) if self.size is not None else None,
            "center": list(self.center),
            "padding": list(self.padding),
            "airbox_hmax": self.airbox_hmax,
            "airbox_hmin": self.airbox_hmin,
            "airbox_growth_rate": self.airbox_growth_rate,
            "airbox_grading": self.airbox_grading,
        }
        # Emitted only when authored so existing IR bytes stay unchanged.
        if self.airbox_curvature_factor is not None:
            payload["airbox_curvature_factor"] = self.airbox_curvature_factor
        if self.airbox_narrow_region_resolution is not None:
            payload["airbox_narrow_region_resolution"] = self.airbox_narrow_region_resolution
        return payload


# ---------------------------------------------------------------------------
# Context-bound world state
# ---------------------------------------------------------------------------

@dataclass
class _WorldState:
    """Mutable accumulator for the flat API — one per script."""

    # Engine
    _backend: str = "auto"
    _device: str = "auto"
    _gpu_count: int = 0
    _device_index: int | None = None
    _precision: str | None = None
    _execution_mode: str | None = None
    _cpu_threads: int | None = None
    _parallel_execution: ParallelExecutionPolicy | None = None
    _boundary_correction: str | None = None  # "none" | "volume" | "full"

    # Grid
    _cell: tuple[float, float, float] | None = None
    _fdm: FDM | None = None
    _default_fdm_cell_size: tuple[float, float, float] | None = None
    _common_fdm_cell_size: tuple[float, float, float] | None = None
    _hmax: float | str | None = None
    _fem_order: int = 1
    _fem_magnetization_order: Literal[1, 2] | None = None
    _fem_p2_formulation: FemP2Formulation | None = None
    _fem_geometry_order: Literal["auto", "linear", "quadratic"] | None = None
    _mesh_source: str | None = None
    _fem_demag_solver_policy: FemLinearSolverPolicy | None = None
    _fem_bb_preconditioner: str | None = None
    _api_surface: str = "flat"
    _study_universe: StudyUniverseConfig | None = None
    _automatic_airbox: dict[str, float | int] | None = None
    _automatic_mesh_objects: dict[str, bool] = field(default_factory=dict)
    _domain_mesh_source: str | None = None
    _domain_region_markers: list[dict[str, object]] | None = None
    _domain_marker_owners: list[dict[str, object]] | None = None
    _domain_object_region_markers: list[dict[str, object]] | None = None
    _frozen_magnetic_submesh_source: dict[str, object] | None = None
    _extra_runtime_metadata: dict[str, object] = field(default_factory=dict)
    _legacy_execution_selection_calls: set[str] = field(default_factory=set)
    _exchange_enabled: bool = True
    _demag_enabled: bool = True
    _demag_realization: str | None = None
    _air_box_policy: AirBoxPolicy | None = None
    _thermal_noise: ThermalNoise | None = None
    _llb_dynamics: LLBDynamics | None = None
    _thermodynamics_scaling: StrainThermodynamicLaw | None = None
    _allow_zero_ms: bool = False
    _parameters: ParameterLibrary = field(default_factory=ParameterLibrary)

    # Magnets (ordered)
    _magnets: list[MagnetHandle] = field(default_factory=list)
    _solids: list[SolidHandle] = field(default_factory=list)
    _auxiliary_geometries: list[object] = field(default_factory=list)
    _auxiliary_mesh_owners: dict[str, _AuxiliaryMeshOwner] = field(default_factory=dict)
    _auxiliary_geometry_roles: dict[str, str] = field(default_factory=dict)
    _auxiliary_geometry_names: dict[str, str] = field(default_factory=dict)
    _auxiliary_geometry_object_ids: dict[str, str] = field(default_factory=dict)
    _acoustic_drives: list[AcousticDrive] = field(default_factory=list)
    _mechanical_bcs: list[MechanicalBoundaryCondition] = field(default_factory=list)
    _mechanical_interfaces: list[SchoenbergInterface] = field(default_factory=list)
    _mechanical_loads: list[MechanicalLoad] = field(default_factory=list)
    _electric_bcs: list[ElectricBoundary] = field(default_factory=list)
    _couplings: CouplingRegistry = field(default_factory=CouplingRegistry)
    _exchange_bias_interfaces: list[ExchangeBiasInterface] = field(default_factory=list)
    _interfacial_anisotropies: list[InterfacialAnisotropy] = field(default_factory=list)
    _tunnel_barriers: list[TunnelBarrierInterface] = field(default_factory=list)
    _external_circuits: list[ExternalCircuit] = field(default_factory=list)
    _loaded_field_states: dict[tuple[str, str, str], object] = field(default_factory=dict)

    # External field
    _b_ext: tuple[float, float, float] | None = None

    # Solver
    _fixed_timestep: float | None = None
    _adaptive_timestep_policy: AdaptiveTimestep | None = None
    _integrator: str | None = None
    _gamma: float | None = None
    _demag_interval_s: float | None = None
    _interactive: bool = False
    _wait_for_solve: bool = False
    _adaptive_mesh: dict[str, object] | None = None
    _visualization_hint: dict[str, object] | None = None
    _geometry_visualization_hints: dict[str, dict[str, object]] = field(default_factory=dict)

    # Periodic boundary conditions (per-axis)
    _pbc: FdmPbc | None = None

    # Outputs
    _outputs: list = field(default_factory=list)
    _outputs_explicit: bool = False
    _table_autosave: TableAutosave | None = None
    _current_modules: list[AntennaFieldSource | CurrentTransport] = field(default_factory=list)
    _antenna_port_modes: list[AntennaPortMode] = field(default_factory=list)
    _antenna_field_solve_stages: list[AntennaFieldSolveStage] = field(default_factory=list)
    _antenna_target_projections: list[AntennaTargetProjection] = field(default_factory=list)
    _solved_antenna_drives: list[SolvedAntennaDrive] = field(default_factory=list)
    _antenna_spectrum_requests: list[AntennaSpectrumRequest] = field(default_factory=list)
    _antenna_authoring_inventory: AntennaAuthoringInventory = field(
        default_factory=AntennaAuthoringInventory
    )
    _field_drives: list[RegionalFieldDrive] = field(default_factory=list)
    _mask_field_drives: list[MaskAntenna] = field(default_factory=list)
    # Antennas created with add_simpleantenna.arbitrary_mask(...), and the ids that
    # were added to the physics; the difference is reported at capture end.
    _created_mask_antennas: list[MaskAntenna] = field(default_factory=list)
    _added_mask_antenna_ids: set[str] = field(default_factory=set)
    _planar_monitors: list[PlanarMonitor] = field(default_factory=list)
    _texture_monitors: list[TextureMonitor] = field(default_factory=list)
    _spin_torques: list[SpinTorqueModule] = field(default_factory=list)
    _spin_torque_activation: dict[str, bool] = field(default_factory=dict)
    _spin_transports: list[SpinDriftDiffusion] = field(default_factory=list)
    _oersted_terms: list[OerstedCylinder | OerstedField] = field(default_factory=list)
    _explicit_energy_terms: list[RotatedInterfacialDMI | DipolarTipField] = field(default_factory=list)
    _excitation_analysis: SpinWaveExcitationAnalysis | None = None
    _last_result: Any | None = None
    _last_static_probe: tuple[Problem, tuple[float, float, float]] | None = None
    _last_step: Any | None = None

    def _register_geometry_visualization_hint(self, name: str, hint: dict[str, object]) -> None:
        previous = self._geometry_visualization_hints.get(name, {})
        self._geometry_visualization_hints[name] = {**previous, **hint}

    def _register_airbox_visualization_hint(self, hint: dict[str, object]) -> None:
        if self._visualization_hint is None:
            self._visualization_hint = {}
        previous = self._visualization_hint.get("airbox")
        if not isinstance(previous, dict):
            previous = {}
        self._visualization_hint["airbox"] = {**previous, **hint}

    # Problem name
    _name: str = "fullmag_sim"

    # Shared geometry/mesh asset cache for flat scripts.
    _geometry_asset_cache: dict[str, dict[str, object] | None] = field(default_factory=dict)
    _active_mesh_artifact: object | None = None
    _default_mesh_spec: _MeshSpecState = field(default_factory=_MeshSpecState)
    _script_source_root: Path | None = None
    _declared_stages: list[CapturedStage] = field(default_factory=list)
    _magnetization_constraints: list[FrozenSpins] = field(default_factory=list)
    _active_sweep_stack: list["_ActiveSweepFrame"] = field(default_factory=list)
    _pipeline_entries: list[tuple[str, Any]] = field(default_factory=list)
    _has_sweep_nodes: bool = False
    _used_pipeline_node_ids: set[str] = field(default_factory=set)

    # Live execution mode (ADR 0068): the fullmag.live session bound to this world.
    _live_session: Any | None = None
    _live_auto_attempted: bool = False
    # Actions issued in live mode, authored into scene.study.stages like captured stages.
    _live_stages: list[CapturedStage] = field(default_factory=list)


_RELAXATION_DEFAULT_TORQUE_TOLERANCE_APM = DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM
_RELAXATION_DEFAULT_TORQUE_TOLERANCE_T = DEFAULT_RELAXATION_TORQUE_TOLERANCE_T
_RELAX_UNSET = object()


class _DefaultRelaxationAlgorithm(str):
    """Keep the legacy DSL default while distinguishing an explicit LLG request."""


_DEFAULT_RELAX_ALGORITHM = _DefaultRelaxationAlgorithm("llg_overdamped")


def _resolve_relax_algorithm(algorithm: str) -> str:
    if algorithm is _DEFAULT_RELAX_ALGORITHM:
        return "tangent_newton" if _state._fem_p2_formulation == "lagrange_consistent" else "llg_overdamped"
    if _state._fem_p2_formulation == "lagrange_consistent" and algorithm != "tangent_newton":
        raise ValueError("lagrange_consistent requires algorithm='tangent_newton'")
    return algorithm


@dataclass
class _ActiveSweepFrame:
    sweep_id: str
    label: str
    axes: list[SweepAxis]
    combinator: str
    state_policy: SweepStatePolicy
    field_retention: FieldRetention
    adaptive_bisection: AdaptiveBisectionPolicy | None
    compute_routing: SweepComputeRouting | None
    invalidation_scope: str | None
    enabled: bool
    notes: str | None
    source: str | None
    saved_b_ext: tuple[float, float, float] | None
    saved_base_damping: dict[str, float] = field(default_factory=dict)
    saved_magnetization_constraints: list[FrozenSpins] = field(default_factory=list)
    saved_field_drives: list[Any] = field(default_factory=list)
    saved_mask_field_drives: list[Any] = field(default_factory=list)
    saved_table_autosave: TableAutosave | None = None
    saved_outputs: list[Any] = field(default_factory=list)
    saved_outputs_explicit: bool = False
    saved_texture_monitors: list[TextureMonitor] = field(default_factory=list)
    saved_extra_runtime_metadata: dict[str, Any] = field(default_factory=dict)
    saved_current_modules: list[Any] = field(default_factory=list)
    saved_spin_torque_activation: dict[str, bool] = field(default_factory=dict)
    saved_antenna_field_solve_stages: list[Any] = field(default_factory=list)
    saved_antenna_target_projections: list[Any] = field(default_factory=list)
    saved_solved_antenna_drives: list[Any] = field(default_factory=list)
    saved_antenna_spectrum_requests: list[Any] = field(default_factory=list)
    saved_magnet_states: list[tuple[Any, Any, float, list[tuple[Any, Any]]]] = field(
        default_factory=list
    )
    saved_has_physical_stage: bool = False
    saved_pending_m_assignments: list[MagnetizationAssignment] = field(default_factory=list)
    pilot_field_t: list[float] | None = None
    allocated_ids: list[str] = field(default_factory=list)
    children: list[tuple[str, Any]] = field(default_factory=list)


class _SweepContextManager:
    """Context manager returned by ``study.sweep(...)`` yielding a ``SweepScope``."""

    __slots__ = ("_frame_args", "_active_frame")

    def __init__(
        self,
        *,
        sweep_id: str,
        label: str,
        axes: list[SweepAxis],
        combinator: str,
        state_policy: SweepStatePolicy,
        field_retention: FieldRetention,
        adaptive_bisection: AdaptiveBisectionPolicy | None,
        compute_routing: SweepComputeRouting | None,
        invalidation_scope: str | None,
        enabled: bool,
        notes: str | None,
        source: str | None,
    ) -> None:
        self._frame_args = {
            "sweep_id": sweep_id,
            "label": label,
            "axes": axes,
            "combinator": combinator,
            "state_policy": state_policy,
            "field_retention": field_retention,
            "adaptive_bisection": adaptive_bisection,
            "compute_routing": compute_routing,
            "invalidation_scope": invalidation_scope,
            "enabled": enabled,
            "notes": notes,
            "source": source,
        }
        self._active_frame: _ActiveSweepFrame | None = None

    def __enter__(self) -> SweepScope:
        sweep_id = self._frame_args["sweep_id"]
        if len(_state._active_sweep_stack) + 1 > MAX_SWEEP_NESTING_DEPTH:
            raise ValueError(
                f"sweep {sweep_id!r} exceeds maximum allowed nesting depth of {MAX_SWEEP_NESTING_DEPTH}"
            )
        enclosing_axes = {
            axis.name
            for enclosing in _state._active_sweep_stack
            for axis in enclosing.axes
        }
        axes_copy = list(self._frame_args["axes"])
        for axis in axes_copy:
            if axis.name in enclosing_axes:
                raise ValueError(
                    f"sweep {sweep_id!r} declares duplicate axis name {axis.name!r} "
                    "already bound by an enclosing sweep"
                )
        if sweep_id in _state._used_pipeline_node_ids:
            raise ValueError(f"duplicate study pipeline node id {sweep_id!r}")
        _state._used_pipeline_node_ids.add(sweep_id)
        capture = _capture_binding.current()
        saved_magnet_states = [
            (
                magnet,
                magnet._m_value,
                magnet._alpha_value,
                [(region, region.texture_override) for region in magnet._object_regions],
            )
            for magnet in _state._magnets
        ]
        frame_kwargs = dict(self._frame_args)
        frame_kwargs["axes"] = axes_copy
        frame = _ActiveSweepFrame(
            **frame_kwargs,
            saved_b_ext=_state._b_ext,
            saved_base_damping=_current_base_damping_map(),
            saved_magnetization_constraints=list(_state._magnetization_constraints),
            saved_field_drives=list(_state._field_drives),
            saved_mask_field_drives=list(_state._mask_field_drives),
            saved_table_autosave=_state._table_autosave,
            saved_outputs=list(_state._outputs),
            saved_outputs_explicit=_state._outputs_explicit,
            saved_texture_monitors=list(_state._texture_monitors),
            saved_extra_runtime_metadata=copy.deepcopy(_state._extra_runtime_metadata),
            saved_current_modules=list(_state._current_modules),
            saved_spin_torque_activation=dict(_state._spin_torque_activation),
            saved_antenna_field_solve_stages=list(_state._antenna_field_solve_stages),
            saved_antenna_target_projections=list(_state._antenna_target_projections),
            saved_solved_antenna_drives=list(_state._solved_antenna_drives),
            saved_antenna_spectrum_requests=list(_state._antenna_spectrum_requests),
            saved_magnet_states=saved_magnet_states,
            saved_has_physical_stage=capture.has_physical_stage,
            saved_pending_m_assignments=list(capture.pending_magnetization_assignments),
            pilot_field_t=list(_state._b_ext) if _state._b_ext is not None else None,
            allocated_ids=[sweep_id],
        )
        if capture.enabled:
            capture.has_physical_stage = True
            capture.pending_magnetization_assignments.clear()
        self._active_frame = frame
        _state._active_sweep_stack.append(frame)
        refs = {
            axis.name: SweepParamRef(
                axis_name=axis.name,
                si_unit=axis.si_unit,
                display_unit=axis.display_unit,
                pilot_value_si=axis.values_si[0],
                sweep_id=sweep_id,
            )
            for axis in frame.axes
        }
        return SweepScope(sweep_id=sweep_id, refs=refs)

    @staticmethod
    def _restore_scoped_state(frame: _ActiveSweepFrame) -> None:
        _state._b_ext = frame.saved_b_ext
        _state._field_drives = frame.saved_field_drives
        _state._mask_field_drives = frame.saved_mask_field_drives
        _state._table_autosave = frame.saved_table_autosave
        _state._outputs = frame.saved_outputs
        _state._outputs_explicit = frame.saved_outputs_explicit
        _state._texture_monitors = frame.saved_texture_monitors
        _state._extra_runtime_metadata = frame.saved_extra_runtime_metadata
        _state._current_modules = frame.saved_current_modules
        _state._spin_torque_activation = frame.saved_spin_torque_activation
        _state._antenna_field_solve_stages = frame.saved_antenna_field_solve_stages
        _state._antenna_target_projections = frame.saved_antenna_target_projections
        _state._solved_antenna_drives = frame.saved_solved_antenna_drives
        _state._antenna_spectrum_requests = frame.saved_antenna_spectrum_requests
        for magnet, saved_m, saved_alpha, saved_regions in frame.saved_magnet_states:
            magnet._m_value = saved_m
            magnet._alpha_value = saved_alpha
            for region, saved_tex in saved_regions:
                region.texture_override = saved_tex
        capture = _capture_binding.current()
        capture.has_physical_stage = frame.saved_has_physical_stage
        capture.pending_magnetization_assignments = frame.saved_pending_m_assignments

    def __exit__(self, exc_type: object, exc: object, tb: object) -> Literal[False]:
        frame = self._active_frame
        self._active_frame = None
        if frame is not None:
            if _state._active_sweep_stack and _state._active_sweep_stack[-1] is frame:
                _state._active_sweep_stack.pop()
            elif frame in _state._active_sweep_stack:
                _state._active_sweep_stack.remove(frame)
            self._restore_scoped_state(frame)
        if exc_type is not None or frame is None:
            if frame is not None:
                _state._magnetization_constraints = frame.saved_magnetization_constraints
                for allocated in frame.allocated_ids:
                    _state._used_pipeline_node_ids.discard(allocated)
            return False

        try:
            child_nodes = _lower_sweep_frame_children(frame)
            policy = frame.state_policy
            if (
                policy.kind == "pipelined_continuation"
                and policy.sequential_prefix_until_stage_id is None
            ):
                prefix_id, default_ports = infer_pipelined_continuation_split(child_nodes)
                policy = SweepStatePolicy.pipelined_continuation(
                    sequential_prefix_until_stage_id=prefix_id,
                    carry_ports=policy.carry_ports or default_ports,
                    rollback_supervisor=policy.rollback_supervisor,
                )
            spec = SweepLoopSpec(
                id=frame.sweep_id,
                label=frame.label,
                axes=tuple(frame.axes),
                combinator=frame.combinator,
                state_policy=policy,
                field_retention=frame.field_retention,
                adaptive_bisection=frame.adaptive_bisection,
                compute_routing=frame.compute_routing,
                invalidation_scope=frame.invalidation_scope,
                enabled=frame.enabled,
                notes=frame.notes,
                source=frame.source,
                children=tuple(child_nodes),
            )
            node_ir = spec.to_ir()
        except Exception:
            _state._magnetization_constraints = frame.saved_magnetization_constraints
            for allocated in frame.allocated_ids:
                _state._used_pipeline_node_ids.discard(allocated)
            raise

        if _state._active_sweep_stack:
            parent = _state._active_sweep_stack[-1]
            parent.children.append(("sweep", node_ir))
            parent.allocated_ids.extend(frame.allocated_ids)
        else:
            _state._pipeline_entries.append(("sweep", node_ir))
            _state._has_sweep_nodes = True
        return False


def _allocate_pipeline_node_id(prefix: str, requested: str | None) -> str:
    used = _state._used_pipeline_node_ids | {
        stage.stage_id for stage in _state._declared_stages if stage.stage_id
    }
    if requested is not None:
        node_id = require_non_empty(requested, "stage_id")
        if node_id in used:
            raise ValueError(f"duplicate study pipeline node id {node_id!r}")
        _state._used_pipeline_node_ids.add(node_id)
        if _state._active_sweep_stack:
            _state._active_sweep_stack[-1].allocated_ids.append(node_id)
        return node_id
    if prefix == "set_field" and "set_field" not in used:
        _state._used_pipeline_node_ids.add("set_field")
        if _state._active_sweep_stack:
            _state._active_sweep_stack[-1].allocated_ids.append("set_field")
        return "set_field"
    index = 2 if prefix == "set_field" else 1
    while f"{prefix}_{index}" in used:
        index += 1
    allocated = f"{prefix}_{index}"
    _state._used_pipeline_node_ids.add(allocated)
    if _state._active_sweep_stack:
        _state._active_sweep_stack[-1].allocated_ids.append(allocated)
    return allocated


def _bind_sweep_axis_target_path(ref: SweepParamRef, target_path: str) -> None:
    for frame in reversed(_state._active_sweep_stack):
        if ref.sweep_id is not None and frame.sweep_id != ref.sweep_id:
            continue
        for idx, axis in enumerate(frame.axes):
            if axis.name == ref.axis_name:
                if axis.target_path is None:
                    frame.axes[idx] = axis.with_target_path(target_path)
                return
    raise ValueError(
        f"SweepParamRef {ref.token!r} must be used inside its active `with study.sweep(...) as sw:` block"
    )


def _current_base_damping_map() -> dict[str, float]:
    out: dict[str, float] = {}
    for magnet in _state._magnets:
        alpha = getattr(magnet, "_alpha_value", None)
        if isinstance(alpha, (int, float)) and not isinstance(alpha, bool):
            out[magnet._object_id or magnet._name] = float(alpha)
    return out


def _lower_captured_stage_to_pipeline_node(
    stage: CapturedStage,
    *,
    index: int,
    base_damping: Mapping[str, float],
    base_field: list[float] | None,
) -> dict[str, object]:
    from fullmag.runtime.loader import LoadedStage
    from fullmag.runtime.script_builder.extractors.extract_stages import (
        _export_study_pipeline_node,
    )

    loaded_stage = LoadedStage(
        problem=stage.problem,
        entrypoint_kind=stage.entrypoint_kind,
        default_until_seconds=stage.default_until_seconds,
        action=stage.action,
        stage_id=stage.stage_id,
        output_every_seconds=stage.output_every_seconds,
        table_autosave=stage.table_autosave,
        autosave=stage.autosave,
        magnetization_assignments=stage.magnetization_assignments,
    )
    return _export_study_pipeline_node(
        loaded_stage,
        index=index,
        base_damping=base_damping,
        base_field=base_field,
    )


def _lower_sweep_frame_children(frame: _ActiveSweepFrame) -> list[dict[str, object]]:
    base_damping = frame.saved_base_damping or _current_base_damping_map()
    nodes: list[dict[str, object]] = []
    for idx, entry in enumerate(frame.children):
        kind = entry[0]
        if kind == "set_field":
            _, node_id, label, payload = entry
            nodes.append(
                {
                    "node_kind": "primitive",
                    "id": node_id,
                    "label": label,
                    "enabled": True,
                    "source": "script_imported",
                    "stage_kind": "set_field",
                    "payload": copy.deepcopy(payload),
                }
            )
        elif kind == "stage":
            _, captured_stage, pilot_field_t = entry
            nodes.append(
                _lower_captured_stage_to_pipeline_node(
                    captured_stage,
                    index=idx,
                    base_damping=base_damping,
                    base_field=pilot_field_t,
                )
            )
        elif kind == "sweep":
            _, sweep_ir = entry
            nodes.append(copy.deepcopy(sweep_ir))
        else:
            raise ValueError(f"unsupported sweep child entry kind {kind!r}")
    return nodes


@dataclass(frozen=True, slots=True)
class CapturedStage:
    problem: Problem
    entrypoint_kind: str
    default_until_seconds: float | None = None
    action: dict[str, object] | None = None
    stage_id: str | None = None
    output_every_seconds: float | None = None
    table_autosave: TableAutosave | None = None
    autosave: StageAutosave | None = None
    magnetization_assignments: tuple[MagnetizationAssignment, ...] = ()


@dataclass
class _CaptureState:
    enabled: bool = False
    skip_geometry_assets: bool = False
    stages: list[CapturedStage] = field(default_factory=list)
    has_physical_stage: bool = False
    pending_magnetization_assignments: list[MagnetizationAssignment] = field(default_factory=list)


def _record_magnetization_assignment(object_id: str, region_id: str | None, initializer: Any) -> None:
    _state._last_static_probe = None
    capture = _capture_binding.current()
    if capture.enabled:
        if capture.has_physical_stage:
            capture.pending_magnetization_assignments.append(
                MagnetizationAssignment(object_id, region_id, copy.deepcopy(initializer))
            )
        return
    session = _state._live_session
    if session is not None and not session.closed:
        session.record_magnetization_assignment(
            MagnetizationAssignment(object_id, region_id, copy.deepcopy(initializer))
        )


def _record_region_texture_assignment(region: ObjectRegion) -> None:
    _record_magnetization_assignment(region.owner_object, region.region_id, region.texture)


def _capture_magnetization_assignments(stage: CapturedStage) -> CapturedStage:
    capture = _capture_binding.current()
    if not capture.enabled or stage.entrypoint_kind not in {"flat_run", "flat_relax"}:
        return stage
    capture.has_physical_stage = True
    if not capture.pending_magnetization_assignments:
        return stage
    captured = replace(
        stage, magnetization_assignments=tuple(capture.pending_magnetization_assignments)
    )
    capture.pending_magnetization_assignments.clear()
    return captured


_ContextValue = TypeVar("_ContextValue")


def _execution_owner() -> tuple[int, int | None]:
    """Return the thread/task owner of the active authoring context.

    ``ContextVar`` values are inherited by newly-created asyncio tasks.  A
    mutable ``_WorldState`` must not follow that inheritance by reference:
    otherwise two request tasks can append objects to the same flat script.
    The owner stamp lets the binding fork a fresh state at the first access in
    the child task while preserving normal single-task flat-script behavior.
    """

    try:
        task = asyncio.current_task()
    except RuntimeError:
        task = None
    return (threading.get_ident(), id(task) if task is not None else None)


@dataclass
class _ContextSlot(Generic[_ContextValue]):
    value: _ContextValue
    owner: tuple[int, int | None]


class _ContextBinding(Generic[_ContextValue]):
    """ContextVar binding that forks inherited mutable values by owner."""

    def __init__(self, name: str, factory: Callable[[], _ContextValue]) -> None:
        self._factory = factory
        self._var: ContextVar[_ContextSlot[_ContextValue] | None] = ContextVar(
            name,
            default=None,
        )

    def current(self) -> _ContextValue:
        slot = self._var.get()
        owner = _execution_owner()
        if slot is None or slot.owner != owner:
            slot = _ContextSlot(self._factory(), owner)
            self._var.set(slot)
        return slot.value

    def replace(self, value: _ContextValue) -> None:
        self._var.set(_ContextSlot(value, _execution_owner()))

    def bind(self, value: _ContextValue) -> Token[_ContextSlot[_ContextValue] | None]:
        return self._var.set(_ContextSlot(value, _execution_owner()))

    def reset(self, token: Token[_ContextSlot[_ContextValue] | None]) -> None:
        self._var.reset(token)


class _WorldStateBinding:
    """Attribute-compatible proxy preserving the legacy ``world._state`` name."""

    def __init__(self) -> None:
        self._binding = _ContextBinding("fullmag_world_state", _WorldState)

    def current(self) -> _WorldState:
        return self._binding.current()

    def replace(self, state: _WorldState | None = None) -> None:
        self._binding.replace(state if state is not None else _WorldState())

    def bind(self, state: _WorldState) -> Token[_ContextSlot[_WorldState] | None]:
        return self._binding.bind(state)

    def reset(self, token: Token[_ContextSlot[_WorldState] | None]) -> None:
        self._binding.reset(token)

    def __getattr__(self, name: str) -> object:
        return getattr(self.current(), name)

    def __setattr__(self, name: str, value: object) -> None:
        if name == "_binding":
            object.__setattr__(self, name, value)
            return
        setattr(self.current(), name, value)

    def __repr__(self) -> str:
        return repr(self.current())


_state = _WorldStateBinding()
_capture_binding = _ContextBinding("fullmag_capture_state", _CaptureState)


@contextmanager
def scoped_world_state(
    source_root: str | Path | None = None,
    *,
    lightweight_assets: bool = False,
) -> Iterator[_WorldState]:
    """Bind an isolated ``_WorldState`` and capture state with live hooks suspended.

    Restores the caller's ``_state``, ``_capture_binding``, and
    ``fullmag.live._hooks._depth`` ContextVars unconditionally inside
    ``try/finally`` even when materialization raises an exception.
    """
    from fullmag.live import _hooks as live_hooks

    resolved_root = Path(source_root).resolve() if source_root is not None else None
    isolated_state = _WorldState(_script_source_root=resolved_root)
    isolated_capture = _CaptureState(
        enabled=True,
        skip_geometry_assets=bool(lightweight_assets),
    )
    depth_token: Token[int] | None = None
    state_token: Token[_ContextSlot[_WorldState] | None] | None = None
    capture_token: Token[_ContextSlot[_CaptureState] | None] | None = None
    try:
        depth_token = live_hooks._depth.set(live_hooks._depth.get() + 1)
        state_token = _state.bind(isolated_state)
        capture_token = _capture_binding.bind(isolated_capture)
        yield isolated_state
    finally:
        if capture_token is not None:
            _capture_binding.reset(capture_token)
        if state_token is not None:
            _state.reset(state_token)
        if depth_token is not None:
            live_hooks._depth.reset(depth_token)


def _live_session_or_none() -> Any | None:
    """The fullmag.live session of this context, or ``None`` outside live mode (ADR 0068)."""
    if _capture_binding.current().enabled:
        return None
    from fullmag.live import active_session

    return active_session()


def _not_in_live_mode(hint: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Reject a DSL operation in live mode instead of silently running it locally."""

    def decorate(function: Callable[..., Any]) -> Callable[..., Any]:
        @functools.wraps(function)
        def wrapper(*args: Any, **kwargs: Any) -> Any:
            if _live_session_or_none() is not None:
                from fullmag.live import LiveModeError

                raise LiveModeError(f"fm.{function.__name__}() is not available in live mode: {hint}")
            return function(*args, **kwargs)

        return wrapper

    return decorate


def _drop_none_values(values: dict[str, Any]) -> dict[str, Any]:
    return {key: value for key, value in values.items() if value is not None}


class ExecutionContext:
    """Isolated authoring context for the compatible flat Python DSL.

    A context owns a fresh mutable world and capture state.  Entering a nested
    context binds it for the current thread/task; leaving it restores the
    previous binding even when the body raises.  The legacy module-level DSL
    continues to use the current context when no explicit block is needed.
    """

    def __init__(self) -> None:
        self._state = _WorldState()
        self._state_token: Token[_ContextSlot[_WorldState] | None] | None = None
        self._capture_token: Token[_ContextSlot[_CaptureState] | None] | None = None

    @property
    def state(self) -> _WorldState:
        """Return this context's owned mutable state for diagnostics."""

        return self._state

    def _assert_active(self) -> None:
        if _state.current() is not self._state:
            raise RuntimeError(
                "ExecutionContext materialization requires its active authoring context"
            )

    def materialize_problem(self, **kwargs: Any) -> Problem:
        """Build an immutable :class:`Problem` from this context's definition.

        Authoring calls only accumulate definition state.  This explicit
        boundary performs the existing lowering/validation step and remains
        bound to the context that owns the authored handles; it does not run a
        solver or invoke the mesh asset builder.
        """

        self._assert_active()
        return _build_problem(**kwargs)

    def __enter__(self) -> "ExecutionContext":
        if self._state_token is not None:
            raise RuntimeError("ExecutionContext cannot be entered twice concurrently")
        self._state_token = _state.bind(self._state)
        self._capture_token = _capture_binding.bind(_CaptureState())
        return self

    def __exit__(self, exc_type: object, exc_value: object, traceback: object) -> bool:
        if self._capture_token is None or self._state_token is None:
            raise RuntimeError("ExecutionContext exit without a matching enter")
        _capture_binding.reset(self._capture_token)
        _state.reset(self._state_token)
        self._capture_token = None
        self._state_token = None
        return False


def execution_context() -> ExecutionContext:
    """Create an isolated context for concurrent or nested authoring."""

    return ExecutionContext()


@dataclass(frozen=True, slots=True)
class RelaxStageSpec:
    tol: float = _RELAXATION_DEFAULT_TORQUE_TOLERANCE_APM
    tol_unit: str = "T"
    max_steps: int = DEFAULT_RELAXATION_MAX_STEPS
    algorithm: str = "llg_overdamped"
    energy_tolerance: float | None = None
    max_relaxation_time_s: float | None = None
    max_pseudotime_s: float | None = None
    max_physical_time_s: float | None = None
    relax_alpha: float | None = 1.0
    solver: str | None = None
    dt: float | Literal["auto"] | None = None
    max_error: float | None = None
    dt_min: float | None = None
    dt_max: float | None = None
    dt_initial: float | None = None
    max_err: float | None = None
    adaptive_timestep: AdaptiveTimestep | None = None
    field_refresh: FieldRefreshPolicy | None = None
    stop: RelaxStop | None = None
    mechanics: Literal["none", "prescribed_strain", "quasistatic"] | None = None
    elastic_rtol: float = 1e-10
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto"
    mechanical_layout: MechanicalLayoutLiteral | None = None
    kinematics: Literal["small_strain", "green_lagrange"] | None = None
    newton_max_iterations: int | None = None
    newton_rtol: float | None = None
    newton_atol: float | None = None
    load_steps: int | None = None


@dataclass(frozen=True, slots=True)
class RunStageSpec:
    until: float
    mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] | None = None
    mechanical_scheme: Literal[
        "auto",
        "verlet",
        "imex_z",
        "implicit_hht",
        "central_difference",
        "generalized_alpha",
    ] = "auto"
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto"
    mechanical_layout: MechanicalLayoutLiteral | None = None
    rho_inf: float | None = None
    elastic_rtol: float = 1e-10
    mechanical_dt: float | None = None
    kinematics: Literal["small_strain", "green_lagrange"] | None = None
    newton_max_iterations: int | None = None
    newton_rtol: float | None = None
    newton_atol: float | None = None
    load_steps: int | None = None


@dataclass(frozen=True, slots=True)
class EigenmodesStageSpec:
    method: str | None = None
    basis: BlochBasis | None = None
    count: int = 10
    target: str = "lowest"
    target_frequency: float | None = None
    frequency_min: float | None = None
    frequency_max: float | None = None
    operator: str = "linearized_llg"
    include_demag: bool | None = None
    equilibrium_source: str = "relax"
    equilibrium_artifact: str | None = None
    normalization: str = "unit_l2"
    damping_policy: str = "include"
    k_vector: tuple[float, float, float] | None = None
    k_sampling: object | None = None
    bias_field_sweep: BiasFieldSweep | None = None
    mode_tracking: ModeTracking | ParametricModeTracking | None = None
    bc: str | dict[str, object] = "free"
    magnetostatic_bc: str = "open"
    solver_policy: FemEigenSolverPolicy | None = None
    equilibrium_acceptance: str = "certified"
    include_mechanics: bool | None = None
    equilibrium_mechanics: EquilibriumMechanicalState | None = None
    mechanical_damping_policy: str | None = None


@dataclass(frozen=True, slots=True)
class NonlinearDispersionStageSpec:
    seed_angle_rad: float
    frequency_seed_rad_s: float
    action_target_j_s: float | None = None
    harmonics: int = 8
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8
    waveguide: WaveguideOrbit | Mapping[str, object] | None = None


@dataclass(frozen=True, slots=True)
class NonlinearFrequencyResponseStageSpec:
    frequency_start_hz: float
    frequency_stop_hz: float
    excitation_field_a_per_m: tuple[float, float, float]
    excitation_quadrature_field_a_per_m: tuple[float, float, float] | None = None
    excitation_phase_rad: float = 0.0
    continuation: PalcContinuationPolicy | Mapping[str, object] | None = None
    harmonics: int = 5
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8


@dataclass(frozen=True, slots=True)
class NonlinearAutoOscillatorStageSpec:
    seed_angle_rad: float
    frequency_seed_rad_s: float
    current_density_a_per_m2: float
    power_balance_rtol: float = 1e-6
    second_current_density_a_per_m2: float | None = None
    second_seed_angle_rad: float | None = None
    second_frequency_seed_rad_s: float | None = None
    continuation: PalcContinuationPolicy | Mapping[str, object] | None = None
    harmonics: int = 8
    phase_samples: int | None = None
    validation_samples: int | None = None
    output_phase_count: int = 64
    llg_residual_rtol: float = 1e-8


@dataclass(frozen=True, slots=True)
class FloquetStabilityStageSpec:
    orbit_stage_id: str
    orbit_method: Literal["hbm_s2", "tw_bloch_s2"]
    arc_step_selector: Literal["last", "all"] | Sequence[int] = "last"
    modulation_q_grid: Sequence[Sequence[float]] = ((0.0, 0.0, 0.0),)
    hill_harmonics: int = 5
    num_exponents: int = 12
    goldstone_multiplier_tol: float = 1e-6


@dataclass(frozen=True, slots=True)
class DispersiveNepStageSpec:
    frequency_min_hz: float
    frequency_max_hz: float
    equilibrium_source: Literal["provided", "relax"] = "relax"
    k_vector: Sequence[float] = (0.0, 0.0, 0.0)
    provider: Literal["finite_elastic_slab"] = "finite_elastic_slab"
    engine: Literal["auto", "slepc_real_eps_rational"] = "auto"
    max_candidates: int = 24
    backward_error_tol: float = 1e-8
    min_magnetic_participation: float = 1e-8
    equilibrium_mechanics: EquilibriumMechanicalState | None = None


@dataclass(frozen=True, slots=True)
class FrequencyResponseStageSpec:
    frequencies_hz: Sequence[float]
    excitation_field_au_per_m: tuple[float, float, float] | None = None
    excitation_phase_rad: float = 0.0
    observable: str | None = None
    include_demag: bool | None = None
    equilibrium_source: str = "provided"
    equilibrium_artifact: str | None = None
    normalization: str = "unit_l2"
    damping_policy: str = "include"
    k_vector: tuple[float, float, float] | None = None
    k_sampling: object | None = None
    bc: str | dict[str, object] = "free"
    magnetostatic_bc: str = "open"
    solver_policy: FrequencyResponseSolverPolicy | None = None
    include_mechanics: bool | None = None
    equilibrium_mechanics: EquilibriumMechanicalState | None = None
    mechanical_damping_policy: str | None = None
    excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None
    excitation_field_t: tuple[float, float, float] | None = None


@dataclass(frozen=True, slots=True)
class SaveStateStageSpec:
    artifact_name: str = "state_snapshot"
    format: str | None = None
    dataset: str | None = None


_MU_B = 9.274_010_078_3e-24
_HBAR = 1.054_571_817e-34


_SCALAR_QUANTITY_ATTRS: Mapping[str, str] = {
    "E_ex": "e_ex",
    "E_demag": "e_demag",
    "E_ext": "e_ext",
    "E_ani": "e_ani",
    "E_dmi": "e_dmi",
    "E_rotated_dmi": "e_rotated_dmi",
    "E_total": "e_total",
    "mx": "mx",
    "my": "my",
    "mz": "mz",
    "max_dm_dt": "max_dm_dt",
    "max_h_eff": "max_h_eff",
    "max_h_demag": "max_h_demag",
    "max_torque_Apm": "max_torque_Apm",
    "max_torque_T": "max_torque_T",
}
_VECTOR_QUANTITIES = {
    "m",
    "H_ex",
    "H_demag",
    "H_ext",
    "H_ant",
    "H_eff",
    "H_ani",
    "H_dmi",
    "H_rotated_dmi",
    "H_mel",
    "H_ani_cubic",
    "H_dmi_bulk",
    "H_oe",
    "H_therm",
    # Second wave (QB-17)
    "dm_dt",
    "torque_stt",
    "torque_sot",
    # Legacy B-field aliases
    "B_exch",
    "B_demag",
    "B_ext",
    "B_eff",
}
_VECTOR_COMPONENTS = {"x": 0, "y": 1, "z": 2, "0": 0, "1": 1, "2": 2}


def _normalize_quantity_name(quantity: str) -> str:
    key = str(quantity).strip()
    lowered = key.lower()
    for candidate in _SCALAR_QUANTITY_ATTRS:
        if candidate.lower() == lowered:
            return candidate
    for candidate in _VECTOR_QUANTITIES:
        if candidate.lower() == lowered:
            return candidate
    raise ValueError(f"Unsupported quantity {quantity!r}")


def _latest_result():
    live = _live_session_or_none()
    if live is not None:
        return live.latest_result()
    if _state._last_result is None:
        raise RuntimeError("No simulation result available yet. Run fm.run() or fm.relax() first.")
    return _state._last_result


def _latest_step():
    live = _live_session_or_none()
    if live is not None:
        return live.latest_step()
    if _state._last_step is None:
        raise RuntimeError("No step statistics available yet. Run fm.run() or fm.relax() first.")
    return _state._last_step


def _resolve_region_key(region: str | int) -> str:
    if isinstance(region, int):
        if region < 0:
            raise ValueError("region index must be non-negative")
        if region < len(_state._magnets):
            return _state._magnets[region]._name
        return str(region)
    if not isinstance(region, str) or not region.strip():
        raise ValueError("region must be a non-empty string or non-negative integer")
    return region


def _safe_step_value(step: object, attr: str, default: float = float("nan")) -> float:
    value = getattr(step, attr, default)
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def _coerce_scalar_quantity_value(quantity_name: str, *, region: str | int | None = None) -> float:
    attr = _SCALAR_QUANTITY_ATTRS[quantity_name]
    if region is None:
        return _safe_step_value(_latest_step(), attr)
    region_key = _resolve_region_key(region)
    step = _latest_step()
    per_object = getattr(step, "per_object_scalars", None)
    if not isinstance(per_object, Mapping):
        raise RuntimeError(
            f"Quantity {quantity_name} for region={region_key!r} is not available in this backend/result."
        )
    region_map = per_object.get(region_key)
    if not isinstance(region_map, Mapping):
        available = ", ".join(sorted(str(name) for name in per_object.keys()))
        hint = f" Available regions: {available}." if available else ""
        raise RuntimeError(f"Region {region_key!r} is not available in this result.{hint}")
    if attr in region_map:
        return float(region_map[attr])
    if quantity_name in region_map:
        return float(region_map[quantity_name])
    raise RuntimeError(f"Region {region_key!r} does not provide quantity {quantity_name!r}.")


def _coerce_vector_component_index(component: str | int) -> int:
    key = str(component).lower().strip()
    if key not in _VECTOR_COMPONENTS:
        raise ValueError("component must be one of 'x', 'y', 'z', 0, 1, 2")
    return _VECTOR_COMPONENTS[key]


def _vector_average_from_last_step(quantity_name: str) -> tuple[float, float, float]:
    if quantity_name in _B_ALIAS_TO_H:
        h_avg = _vector_average_from_last_step(_B_ALIAS_TO_H[quantity_name])
        return (_MU_0 * h_avg[0], _MU_0 * h_avg[1], _MU_0 * h_avg[2])
    if quantity_name == "m":
        step = _latest_step()
        return (
            _safe_step_value(step, "mx"),
            _safe_step_value(step, "my"),
            _safe_step_value(step, "mz"),
        )
    probe = _state._last_static_probe
    if probe is not None and not _capture_binding.current().enabled:
        problem, average = probe
        if problem.runtime_metadata["static_field_probe"] == {"quantity": quantity_name}:
            if problem == _static_probe_stage(quantity_name).problem:
                return average
            _state._last_static_probe = None
    raise RuntimeError(
        f"No current magnetic-volume average for {quantity_name}. "
        "Execute study.static_probe(quantity=...) first."
    )


def _vector_get_from_last_result(quantity_name: str) -> object:
    if quantity_name in _B_ALIAS_TO_H:
        h_values = _vector_get_from_last_result(_B_ALIAS_TO_H[quantity_name])
        converted: list[list[float]] = []
        for vec in h_values:
            converted.append([
                _MU_0 * float(vec[0]),
                _MU_0 * float(vec[1]),
                _MU_0 * float(vec[2]),
            ])
        return converted
    result = _latest_result()
    if quantity_name == "m":
        final_m = getattr(result, "final_magnetization", None)
        if final_m is None:
            raise RuntimeError("Latest result does not contain final_magnetization.")
        return final_m
    raise RuntimeError(
        f"{quantity_name}.get() is not available yet. Field snapshots are not present in runtime Result."
    )


def _record_result(result: object) -> None:
    _state._last_static_probe = None
    _state._last_result = result
    steps = getattr(result, "steps", None)
    if steps:
        _state._last_step = steps[-1]
    else:
        _state._last_step = None


def _set_magnetization_continuation_from_result(result: object) -> None:
    final_m = getattr(result, "final_magnetization", None)
    if final_m is None:
        raise RuntimeError("run_while continuation requires final_magnetization in the runtime Result.")
    if len(_state._magnets) != 1:
        raise RuntimeError("run_while currently supports continuation only for scripts with exactly one magnet.")
    from fullmag.init import SampledMagnetization

    _state._magnets[0].m = SampledMagnetization(final_m)


def _resolve_flat_relax_stop(
    *,
    stop: RelaxStop | None,
    tol: object,
    tolA: object,
    tolT: object,
    energy_tolerance: object,
    max_steps: object,
    max_relaxation_time_s: object,
    max_pseudotime_s: object,
    max_physical_time_s: object,
) -> tuple[
    RelaxStop | None,
    float | None,
    float | None,
    int | None,
    float | None,
    str,
]:
    if tol is not _RELAX_UNSET:
        raise ValueError("tol has been removed; use tolT or tolA")
    if tolA is not _RELAX_UNSET and tolT is not _RELAX_UNSET:
        raise ValueError("provide only one of tolT or tolA")
    if (_state._fem_p2_formulation == "lagrange_consistent" and stop is None
            and tolA is _RELAX_UNSET and tolT is _RELAX_UNSET):
        tolA = 1e-3
    if tolA is _RELAX_UNSET:
        tol_tesla = (
            _RELAXATION_DEFAULT_TORQUE_TOLERANCE_T
            if tolT is _RELAX_UNSET
            else float(tolT)
        )
        if not math.isfinite(tol_tesla) or tol_tesla <= 0.0:
            raise ValueError("tolT must be finite and positive")
        resolved_tol = tol_tesla / _MU_0
        authored_tol = tolT
        authored_tol_unit = "T"
    else:
        resolved_tol = float(tolA)
        if not math.isfinite(resolved_tol) or resolved_tol <= 0.0:
            raise ValueError("tolA must be finite and positive")
        authored_tol = tolA
        authored_tol_unit = "A/m"
    resolved_energy = (
        None
        if energy_tolerance is _RELAX_UNSET or energy_tolerance is None
        else float(energy_tolerance)
    )
    resolved_max_steps = (
        DEFAULT_RELAXATION_MAX_STEPS
        if max_steps is _RELAX_UNSET
        else RelaxStop(max_steps=cast(int | None, max_steps)).max_steps
    )
    time_values = {
        "max_relaxation_time_s": max_relaxation_time_s,
        "max_pseudotime_s": max_pseudotime_s,
        "max_physical_time_s": max_physical_time_s,
    }
    if stop is None:
        resolved_stop = RelaxStop(
            torque_tolerance_apm=resolved_tol,
            energy_tolerance_j=resolved_energy,
            max_steps=resolved_max_steps,
            **{
                name: value
                for name, value in time_values.items()
                if value is not _RELAX_UNSET
            },
        )
    else:
        scalar_values = (
            ("torque_tolerance", authored_tol, resolved_tol, stop.torque_tolerance_apm),
            (
                "energy_tolerance",
                energy_tolerance,
                resolved_energy,
                stop.energy_tolerance_j,
            ),
            ("max_steps", max_steps, resolved_max_steps, stop.max_steps),
        )
        for name, authored, candidate, canonical in scalar_values:
            if authored is not _RELAX_UNSET and candidate != canonical:
                raise ValueError(f"{name} conflicts with stop")
        for name, authored in time_values.items():
            if authored is _RELAX_UNSET:
                continue
            candidate = None if authored is None else float(authored)
            if candidate != stop.max_relaxation_time_s:
                raise ValueError(f"{name} conflicts with stop.max_relaxation_time_s")
        resolved_stop = stop
    return (
        resolved_stop,
        resolved_stop.torque_tolerance_apm,
        resolved_stop.energy_tolerance_j,
        resolved_stop.max_steps,
        resolved_stop.max_relaxation_time_s,
        authored_tol_unit,
    )


@_not_in_live_mode('declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly')
def relax_stage(
    *,
    tol: object = _RELAX_UNSET,
    tolA: object = _RELAX_UNSET,
    tolT: object = _RELAX_UNSET,
    max_steps: object = _RELAX_UNSET,
    algorithm: str = _DEFAULT_RELAX_ALGORITHM,
    energy_tolerance: object = _RELAX_UNSET,
    max_relaxation_time_s: object = _RELAX_UNSET,
    max_pseudotime_s: object = _RELAX_UNSET,
    max_physical_time_s: object = _RELAX_UNSET,
    relax_alpha: object = _RELAX_UNSET,
    solver: str | None = None,
    dt: float | Literal["auto"] | None = None,
    max_error: float | None = None,
    dt_min: float | None = None,
    dt_max: float | None = None,
    dt_initial: float | None = None,
    max_err: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    field_refresh: FieldRefreshPolicy | None = None,
    stop: RelaxStop | None = None,
    mechanics: Literal["none", "prescribed_strain", "quasistatic"] | None = None,
    elastic_rtol: float = 1e-10,
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
    mechanical_layout: MechanicalLayoutLiteral | None = None,
    kinematics: Literal["small_strain", "green_lagrange"] | None = None,
    newton_max_iterations: int | None = None,
    newton_rtol: float | None = None,
    newton_atol: float | None = None,
    load_steps: int | None = None,
) -> RelaxStageSpec:
    (
        resolved_stop,
        tol,
        energy_tolerance,
        max_steps,
        max_relaxation_time_s,
        tol_unit,
    ) = _resolve_flat_relax_stop(
        stop=stop,
        tol=tol,
        tolA=tolA,
        tolT=tolT,
        energy_tolerance=energy_tolerance,
        max_steps=max_steps,
        max_relaxation_time_s=max_relaxation_time_s,
        max_pseudotime_s=max_pseudotime_s,
        max_physical_time_s=max_physical_time_s,
    )
    algorithm = _resolve_relax_algorithm(algorithm)
    resolved_relax_alpha = (
        1.0
        if relax_alpha is _RELAX_UNSET and algorithm == "llg_overdamped"
        else None if relax_alpha is _RELAX_UNSET or relax_alpha is None
        else float(relax_alpha)
    )
    if (
        algorithm != "llg_overdamped"
        and resolved_stop.max_relaxation_time_s is not None
    ):
        raise ValueError(
            "max_relaxation_time_s is valid only for algorithm='llg_overdamped'"
        )
    _build_relax_llg_dynamics(
        algorithm=algorithm,
        solver=solver,
        dt=dt,
        max_error=max_error,
        dt_min=dt_min,
        dt_max=dt_max,
        dt_initial=dt_initial,
        max_err=max_err,
        adaptive_timestep=adaptive_timestep,
        field_refresh=field_refresh,
        relax_alpha=resolved_relax_alpha,
        require_explicit_timestep=True,
    )
    return RelaxStageSpec(
        tol=tol,
        max_steps=max_steps,
        algorithm=algorithm,
        energy_tolerance=energy_tolerance,
        max_relaxation_time_s=max_relaxation_time_s,
        max_pseudotime_s=None,
        max_physical_time_s=None,
        relax_alpha=resolved_relax_alpha,
        solver=solver,
        dt=dt,
        max_error=max_error,
        dt_min=dt_min,
        dt_max=dt_max,
        dt_initial=dt_initial,
        max_err=max_err,
        adaptive_timestep=adaptive_timestep,
        field_refresh=field_refresh,
        stop=resolved_stop,
        tol_unit=tol_unit,
        mechanics=mechanics,
        elastic_rtol=elastic_rtol,
        mechanical_solver=mechanical_solver,
        mechanical_layout=_normalize_optional_mechanical_layout(mechanical_layout),
        kinematics=kinematics,
        newton_max_iterations=newton_max_iterations,
        newton_rtol=newton_rtol,
        newton_atol=newton_atol,
        load_steps=load_steps,
    )


@_not_in_live_mode('declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly')
def run_stage(
    until: float,
    *,
    mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] | None = None,
    mechanical_scheme: Literal[
        "auto",
        "verlet",
        "imex_z",
        "implicit_hht",
        "central_difference",
        "generalized_alpha",
    ] = "auto",
    mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
    elastic_rtol: float = 1e-10,
    mechanical_dt: float | None = None,
    mechanical_layout: MechanicalLayoutLiteral | None = None,
    rho_inf: Annotated[
        float | None,
        ParamMeta(unit="1", min=0.0, max=1.0, control="scientific_number"),
    ] = None,
    kinematics: Literal["small_strain", "green_lagrange"] | None = None,
    newton_max_iterations: int | None = None,
    newton_rtol: float | None = None,
    newton_atol: float | None = None,
    load_steps: int | None = None,
) -> RunStageSpec:
    if until <= 0.0:
        raise ValueError("run_stage(until) requires a positive stop time")
    normalized_rho_inf = _normalize_optional_rho_inf(rho_inf)
    normalized_mechanical_layout = _normalize_optional_mechanical_layout(mechanical_layout)
    return RunStageSpec(
        until=until,
        mechanics=mechanics,
        mechanical_scheme=mechanical_scheme,
        mechanical_solver=mechanical_solver,
        elastic_rtol=elastic_rtol,
        mechanical_dt=mechanical_dt,
        mechanical_layout=normalized_mechanical_layout,
        rho_inf=normalized_rho_inf,
        kinematics=kinematics,
        newton_max_iterations=newton_max_iterations,
        newton_rtol=newton_rtol,
        newton_atol=newton_atol,
        load_steps=load_steps,
    )


@_not_in_live_mode('declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly')
def eigenmodes_stage(
    *,
    method: str | None = None,
    basis: BlochBasis | None = None,
    count: int = 10,
    target: str = "lowest",
    target_frequency: float | None = None,
    frequency_min: float | None = None,
    frequency_max: float | None = None,
    operator: str = "linearized_llg",
    include_demag: bool | None = None,
    equilibrium_source: str = "relax",
    equilibrium_artifact: str | None = None,
    normalization: str = "unit_l2",
    damping_policy: str = "ignore",
    k_vector: tuple[float, float, float] | None = None,
    k_sampling: object | None = None,
    bias_field_sweep: BiasFieldSweep | None = None,
    mode_tracking: ModeTracking | ParametricModeTracking | None = None,
    bc: str | dict[str, object] = "free",
    magnetostatic_bc: str = "open",
    solver_rtol: float | None = None,
    solver_max_outer_iterations: int | None = None,
    solver_max_linear_iterations: int | None = None,
    equilibrium_acceptance: str = "certified",
    include_mechanics: bool | None = None,
    equilibrium_mechanics: EquilibriumMechanicalState | None = None,
    mechanical_damping_policy: str | None = None,
) -> EigenmodesStageSpec:
    solver_policy = _fem_eigen_solver_policy(
        solver_rtol=solver_rtol,
        solver_max_outer_iterations=solver_max_outer_iterations,
        solver_max_linear_iterations=solver_max_linear_iterations,
    )
    return EigenmodesStageSpec(
        method=method,
        basis=basis,
        count=count,
        target=target,
        target_frequency=target_frequency,
        frequency_min=frequency_min,
        frequency_max=frequency_max,
        operator=operator,
        include_demag=include_demag,
        equilibrium_source=equilibrium_source,
        equilibrium_artifact=equilibrium_artifact,
        normalization=normalization,
        damping_policy=damping_policy,
        k_vector=k_vector,
        k_sampling=k_sampling,
        bias_field_sweep=bias_field_sweep,
        mode_tracking=mode_tracking,
        bc=bc,
        magnetostatic_bc=magnetostatic_bc,
        solver_policy=solver_policy,
        equilibrium_acceptance=equilibrium_acceptance,
        include_mechanics=include_mechanics,
        equilibrium_mechanics=equilibrium_mechanics,
        mechanical_damping_policy=mechanical_damping_policy,
    )


@_not_in_live_mode('declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly')
def frequency_response_stage(
    *,
    frequencies_hz: Sequence[float],
    excitation_field_au_per_m: tuple[float, float, float] | None = None,
    excitation_phase_rad: float = 0.0,
    excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None,
    excitation_field_t: tuple[float, float, float] | None = None,
    observable: str | None = None,
    include_demag: bool | None = None,
    equilibrium_source: str = "provided",
    equilibrium_artifact: str | None = None,
    normalization: str = "unit_l2",
    damping_policy: str = "include",
    k_vector: tuple[float, float, float] | None = None,
    k_sampling: object | None = None,
    bc: str | dict[str, object] = "free",
    magnetostatic_bc: str = "open",
    solver_method: str | None = None,
    solver_preconditioner: str | None = None,
    solver_preconditioner_workspace_bytes: int | None = None,
    solver_rtol: float | None = None,
    solver_max_iterations: int | None = None,
    solver_restart_iterations: int | None = None,
    MAX_ITERATIONS: int | None = None,
    include_mechanics: bool | None = None,
    equilibrium_mechanics: EquilibriumMechanicalState | None = None,
    mechanical_damping_policy: str | None = None,
) -> FrequencyResponseStageSpec:
    solver_policy = _frequency_response_solver_policy(
        solver_method=solver_method,
        solver_preconditioner=solver_preconditioner,
        solver_preconditioner_workspace_bytes=solver_preconditioner_workspace_bytes,
        solver_rtol=solver_rtol,
        solver_max_iterations=solver_max_iterations,
        solver_restart_iterations=solver_restart_iterations,
        MAX_ITERATIONS=MAX_ITERATIONS,
    )
    return FrequencyResponseStageSpec(
        frequencies_hz=frequencies_hz,
        excitation_field_au_per_m=excitation_field_au_per_m,
        excitation_phase_rad=excitation_phase_rad,
        excitation_spatial_profile=excitation_spatial_profile,
        excitation_field_t=excitation_field_t,
        observable=observable,
        include_demag=include_demag,
        equilibrium_source=equilibrium_source,
        equilibrium_artifact=equilibrium_artifact,
        normalization=normalization,
        damping_policy=damping_policy,
        k_vector=k_vector,
        k_sampling=k_sampling,
        bc=bc,
        magnetostatic_bc=magnetostatic_bc,
        solver_policy=solver_policy,
        include_mechanics=include_mechanics,
        equilibrium_mechanics=equilibrium_mechanics,
        mechanical_damping_policy=mechanical_damping_policy,
    )


def _frequency_response_solver_policy(
    *,
    solver_method: str | None,
    solver_preconditioner: str | None,
    solver_preconditioner_workspace_bytes: int | None,
    solver_rtol: float | None,
    solver_max_iterations: int | None,
    solver_restart_iterations: int | None,
    MAX_ITERATIONS: int | None,
) -> FrequencyResponseSolverPolicy | None:
    if _state._fem_p2_formulation == "lagrange_consistent":
        if solver_method not in (None, "lagrange_direct_fp32"):
            raise ValueError("lagrange_consistent requires solver_method='lagrange_direct_fp32'")
        solver_method = "lagrange_direct_fp32"
    if MAX_ITERATIONS is not None:
        if solver_max_iterations is not None and solver_max_iterations != MAX_ITERATIONS:
            raise ValueError(
                "MAX_ITERATIONS conflicts with solver_max_iterations; use solver_max_iterations"
            )
        solver_max_iterations = MAX_ITERATIONS
    if (
        solver_method is None
        and solver_preconditioner is None
        and solver_preconditioner_workspace_bytes is None
        and solver_rtol is None
        and solver_max_iterations is None
        and solver_restart_iterations is None
    ):
        return None
    return FrequencyResponseSolverPolicy(
        method=solver_method,
        preconditioner=solver_preconditioner,
        preconditioner_workspace_bytes=solver_preconditioner_workspace_bytes,
        rtol=solver_rtol,
        max_iterations=solver_max_iterations,
        restart_iterations=solver_restart_iterations,
    )


def _fem_eigen_solver_policy(
    *,
    solver_rtol: float | None,
    solver_max_outer_iterations: int | None,
    solver_max_linear_iterations: int | None,
) -> FemEigenSolverPolicy | None:
    if (
        solver_rtol is None
        and solver_max_outer_iterations is None
        and solver_max_linear_iterations is None
    ):
        return None
    return FemEigenSolverPolicy(
        residual_tolerance=solver_rtol,
        max_outer_iterations=solver_max_outer_iterations,
        max_linear_iterations=solver_max_linear_iterations,
    )


@_not_in_live_mode('declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly')
def save_state_stage(
    *,
    artifact_name: str = "state_snapshot",
    format: str | None = None,
    dataset: str | None = None,
) -> SaveStateStageSpec:
    return SaveStateStageSpec(
        artifact_name=require_non_empty(artifact_name, "artifact_name"),
        format=str(format) if format is not None else None,
        dataset=str(dataset) if dataset is not None else None,
    )


def _normalize_stage_device(device: str) -> str:
    normalized = str(device).strip().lower()
    if normalized in {"cpu", "gpu", "cuda", "auto"}:
        return normalized
    if normalized.startswith("cuda:"):
        index = normalized.split(":", 1)[1]
        if index.isdigit():
            return normalized
    raise ValueError("change_device(device) requires 'cpu', 'gpu', 'cuda', 'cuda:<index>', or 'auto'")


def _relax_problem_from_spec(spec: RelaxStageSpec) -> Problem:
    relax_dynamics = _build_relax_llg_dynamics(
        algorithm=spec.algorithm,
        solver=spec.solver,
        dt=spec.dt,
        max_error=spec.max_error,
        dt_min=spec.dt_min,
        dt_max=spec.dt_max,
        dt_initial=spec.dt_initial,
        max_err=spec.max_err,
        adaptive_timestep=spec.adaptive_timestep,
        field_refresh=spec.field_refresh,
        relax_alpha=spec.relax_alpha,
        require_explicit_timestep=True,
    )
    problem = _build_problem(
        study_kind="relaxation",
        relax_algorithm=spec.algorithm,
        relax_torque_tolerance=spec.tol,
        relax_torque_tolerance_unit=spec.tol_unit,
        relax_energy_tolerance=spec.energy_tolerance,
        relax_max_steps=spec.max_steps,
        relax_max_relaxation_time_s=spec.max_relaxation_time_s,
        relax_max_pseudotime_s=spec.max_pseudotime_s,
        relax_max_physical_time_s=spec.max_physical_time_s,
        relax_stop=spec.stop,
        relax_dynamics=relax_dynamics,
        relax_mechanics=spec.mechanics,
        relax_elastic_rtol=spec.elastic_rtol,
        relax_mechanical_solver=spec.mechanical_solver,
        relax_mechanical_layout=spec.mechanical_layout,
        relax_kinematics=spec.kinematics,
        relax_newton_max_iterations=spec.newton_max_iterations,
        relax_newton_rtol=spec.newton_rtol,
        relax_newton_atol=spec.newton_atol,
        relax_load_steps=spec.load_steps,
    )
    if spec.algorithm != "llg_overdamped" or spec.relax_alpha is None:
        return problem

    import dataclasses

    new_magnets = [
        dataclasses.replace(
            magnet,
            material=dataclasses.replace(magnet.material, alpha=spec.relax_alpha),
        )
        for magnet in problem.magnets
    ]
    return dataclasses.replace(problem, magnets=new_magnets)


def _notify_provenance_stage_committed(
    stage_id: str | None,
    *,
    fallback_kind: str,
) -> None:
    """Bind pending inter-stage provenance events onto ``stage:<id>`` when recording."""
    from .live._hooks import _provenance_recorder

    recorder = _provenance_recorder.get()
    if recorder is None:
        return
    resolved = stage_id or recorder.allocate_fallback_stage_id(fallback_kind)
    recorder.commit_stage(resolved)


def _static_probe_stage(quantity: str, stage_id: str | None = None) -> CapturedStage:
    field_name = canonical_probe_quantity(quantity)
    if not _state._magnets:
        raise ValueError("static field probes require a magnetic object")
    return CapturedStage(
        problem=_build_problem(study_kind="time_evolution", static_probe_quantity=field_name),
        entrypoint_kind="flat_run",
        default_until_seconds=0.0,
        stage_id=stage_id,
    )


def _capture_stage(
    stage_spec: object,
    *,
    stage_id: str | None = None,
) -> CapturedStage:
    from .live._hooks import _provenance_recorder

    recorder = _provenance_recorder.get()
    if recorder is not None and stage_id:
        with recorder.stage_scope(stage_id):
            return _capture_stage(stage_spec, stage_id=None)
    if isinstance(stage_spec, RelaxStageSpec):
        return CapturedStage(
            problem=_relax_problem_from_spec(stage_spec),
            entrypoint_kind="flat_relax",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, RunStageSpec):
        _require_magnets_for_run()
        problem = _build_problem(
            study_kind="time_evolution",
            run_mechanics=stage_spec.mechanics,
            run_mechanical_scheme=stage_spec.mechanical_scheme,
            run_mechanical_solver=stage_spec.mechanical_solver,
            run_mechanical_layout=stage_spec.mechanical_layout,
            run_elastic_rtol=stage_spec.elastic_rtol,
            run_mechanical_dt=stage_spec.mechanical_dt,
            run_rho_inf=stage_spec.rho_inf,
            run_kinematics=stage_spec.kinematics,
            run_newton_max_iterations=stage_spec.newton_max_iterations,
            run_newton_rtol=stage_spec.newton_rtol,
            run_newton_atol=stage_spec.newton_atol,
            run_load_steps=stage_spec.load_steps,
        )
        if not isinstance(problem.study, TimeEvolution):
            raise TypeError("run stage requires a time-evolution study")
        return CapturedStage(
            problem=problem,
            entrypoint_kind="flat_run",
            default_until_seconds=stage_spec.until,
        )
    if isinstance(stage_spec, EigenmodesStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="eigenmodes",
                eigen_method=stage_spec.method,
                eigen_basis=stage_spec.basis,
                eigen_count=stage_spec.count,
                eigen_target=stage_spec.target,
                eigen_target_frequency=stage_spec.target_frequency,
                eigen_frequency_min=stage_spec.frequency_min,
                eigen_frequency_max=stage_spec.frequency_max,
                eigen_operator=stage_spec.operator,
                eigen_include_demag=stage_spec.include_demag,
                eigen_equilibrium_source=stage_spec.equilibrium_source,
                eigen_equilibrium_artifact=stage_spec.equilibrium_artifact,
                eigen_normalization=stage_spec.normalization,
                eigen_damping_policy=stage_spec.damping_policy,
                eigen_k_vector=stage_spec.k_vector,
                eigen_k_sampling=stage_spec.k_sampling,
                eigen_bias_field_sweep=stage_spec.bias_field_sweep,
                eigen_mode_tracking=stage_spec.mode_tracking,
                eigen_spin_wave_bc=stage_spec.bc,
                eigen_magnetostatic_bc=stage_spec.magnetostatic_bc,
                eigen_solver_policy=stage_spec.solver_policy,
                eigen_equilibrium_acceptance=stage_spec.equilibrium_acceptance,
                eigen_include_mechanics=stage_spec.include_mechanics,
                eigen_equilibrium_mechanics=stage_spec.equilibrium_mechanics,
                eigen_mechanical_damping_policy=stage_spec.mechanical_damping_policy,
            ),
            entrypoint_kind="flat_eigenmodes",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, NonlinearDispersionStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="nonlinear_dispersion",
                nonlinear_dispersion_spec=stage_spec,
            ),
            entrypoint_kind="flat_nonlinear_dispersion",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, NonlinearFrequencyResponseStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="nonlinear_dispersion",
                nonlinear_frequency_response_spec=stage_spec,
            ),
            entrypoint_kind="flat_nonlinear_frequency_response",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, NonlinearAutoOscillatorStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="nonlinear_dispersion",
                nonlinear_auto_oscillator_spec=stage_spec,
            ),
            entrypoint_kind="flat_nonlinear_auto_oscillator",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, FloquetStabilityStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="floquet_stability",
                floquet_stability_spec=stage_spec,
            ),
            entrypoint_kind="flat_floquet_stability",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, DispersiveNepStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="dispersive_nep",
                dispersive_nep_spec=stage_spec,
            ),
            entrypoint_kind="flat_dispersive_nep",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, FrequencyResponseStageSpec):
        return CapturedStage(
            problem=_build_problem(
                study_kind="frequency_response",
                frequency_frequencies_hz=stage_spec.frequencies_hz,
                frequency_excitation_field_au_per_m=stage_spec.excitation_field_au_per_m,
                frequency_excitation_phase_rad=stage_spec.excitation_phase_rad,
                frequency_excitation_spatial_profile=stage_spec.excitation_spatial_profile,
                frequency_excitation_field_t=stage_spec.excitation_field_t,
                frequency_observable=stage_spec.observable,
                frequency_include_demag=stage_spec.include_demag,
                frequency_equilibrium_source=stage_spec.equilibrium_source,
                frequency_equilibrium_artifact=stage_spec.equilibrium_artifact,
                frequency_normalization=stage_spec.normalization,
                frequency_damping_policy=stage_spec.damping_policy,
                frequency_k_vector=stage_spec.k_vector,
                frequency_k_sampling=stage_spec.k_sampling,
                frequency_spin_wave_bc=stage_spec.bc,
                frequency_magnetostatic_bc=stage_spec.magnetostatic_bc,
                frequency_solver_policy=stage_spec.solver_policy,
                frequency_include_mechanics=stage_spec.include_mechanics,
                frequency_equilibrium_mechanics=stage_spec.equilibrium_mechanics,
                frequency_mechanical_damping_policy=stage_spec.mechanical_damping_policy,
            ),
            entrypoint_kind="flat_frequency_response",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, SaveStateStageSpec):
        previous_stage = _state._declared_stages[-1] if _state._declared_stages else None
        return CapturedStage(
            # A save-state action is a post-stage boundary.  Preserve the
            # preceding solver IR so FEM planning does not reinterpret the
            # synthetic action as a fresh default time-evolution problem.
            problem=previous_stage.problem if previous_stage is not None else _build_problem(),
            entrypoint_kind="flat_save_state",
            default_until_seconds=None,
            action={
                "kind": "save_state",
                "artifact_name": stage_spec.artifact_name,
                "format": stage_spec.format,
                "dataset": stage_spec.dataset,
            },
        )
    from fullmag.model.study import (
        BiasCurrentSweep,
        Hysteresis,
        IvSweep,
        RfFrequencySweep,
    )
    if isinstance(stage_spec, Hysteresis):
        return CapturedStage(
            problem=_build_problem(study_kind="hysteresis", hysteresis_spec=stage_spec),
            entrypoint_kind="flat_hysteresis",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, IvSweep):
        return CapturedStage(
            problem=_build_problem(study_kind="iv_sweep", mtj_stage_spec=stage_spec),
            entrypoint_kind="flat_iv_sweep",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, BiasCurrentSweep):
        return CapturedStage(
            problem=_build_problem(study_kind="bias_current_sweep", mtj_stage_spec=stage_spec),
            entrypoint_kind="flat_bias_current_sweep",
            default_until_seconds=None,
        )
    if isinstance(stage_spec, RfFrequencySweep):
        return CapturedStage(
            problem=_build_problem(study_kind="rf_frequency_sweep", mtj_stage_spec=stage_spec),
            entrypoint_kind="flat_rf_frequency_sweep",
            default_until_seconds=None,
        )
    raise TypeError(
        "study.stages.add_stage(...) expects fm.relax_stage(...), fm.run_stage(...), fm.eigenmodes_stage(...), fm.frequency_response_stage(...), fm.save_state_stage(...), fm.Hysteresis(...), fm.IvSweep(...), fm.BiasCurrentSweep(...), or fm.RfFrequencySweep(...)"
    )


class QuantityCondition:
    """Lazy boolean expression over runtime quantities."""

    def __init__(self, left: object, op: str, right: object) -> None:
        self._left = left
        self._op = op
        self._right = right

    def evaluate(self) -> bool:
        left = _resolve_condition_operand(self._left)
        right = _resolve_condition_operand(self._right)
        if self._op == "<":
            return left < right
        if self._op == "<=":
            return left <= right
        if self._op == ">":
            return left > right
        if self._op == ">=":
            return left >= right
        if self._op == "==":
            return left == right
        if self._op == "!=":
            return left != right
        raise ValueError(f"Unsupported condition operator: {self._op}")

    def __bool__(self) -> bool:
        return self.evaluate()

    def __repr__(self) -> str:
        return f"QuantityCondition({self._left!r} {self._op} {self._right!r})"


def _resolve_condition_operand(value: object) -> float:
    if isinstance(value, QuantityHandle):
        return float(value)
    if isinstance(value, QuantityRegionView):
        return float(value)
    if isinstance(value, QuantityComponentHandle):
        return float(value)
    return float(value)


class _ComparableQuantityMixin:
    def _condition(self, op: str, other: object) -> QuantityCondition:
        return QuantityCondition(self, op, other)

    def __lt__(self, other: object) -> QuantityCondition:
        return self._condition("<", other)

    def __le__(self, other: object) -> QuantityCondition:
        return self._condition("<=", other)

    def __gt__(self, other: object) -> QuantityCondition:
        return self._condition(">", other)

    def __ge__(self, other: object) -> QuantityCondition:
        return self._condition(">=", other)

    def __eq__(self, other: object) -> QuantityCondition:  # type: ignore[override]
        return self._condition("==", other)

    def __ne__(self, other: object) -> QuantityCondition:  # type: ignore[override]
        return self._condition("!=", other)


class QuantityHandle(_ComparableQuantityMixin):
    """MuMax-style runtime quantity handle (scalar or vector)."""

    def __init__(
        self,
        quantity_name: str,
        *,
        kind: str,
        region: str | int | None = None,
        component: str | int | None = None,
    ) -> None:
        normalized_name = _normalize_quantity_name(quantity_name)
        if kind not in {"scalar", "vector"}:
            raise ValueError("quantity kind must be 'scalar' or 'vector'")
        self._name = normalized_name
        self._kind = kind
        self._region = region
        self._component = component

    @property
    def name(self) -> str:
        return self._name

    @property
    def table_expression(self) -> str:
        expression = self._name
        if self._region is not None:
            expression = f"{expression}.region({self._region})"
        if self._component is not None:
            expression = f"{expression}.{self._component}"
        return expression

    def get(self) -> object:
        if self._kind == "scalar":
            return _coerce_scalar_quantity_value(self._name, region=self._region)
        if self._component is not None:
            idx = _coerce_vector_component_index(self._component)
            vector = self.average()
            return float(vector[idx])
        return _vector_get_from_last_result(self._name)

    def Get(self) -> object:
        return self.get()

    def average(self) -> tuple[float, float, float]:
        if self._kind != "vector":
            raise TypeError(f"{self._name}.average() is only valid for vector quantities.")
        vector = _vector_average_from_last_step(self._name)
        if self._component is not None:
            idx = _coerce_vector_component_index(self._component)
            return (float(vector[idx]), 0.0, 0.0)
        return vector

    def Average(self) -> tuple[float, float, float]:
        return self.average()

    def region(self, name_or_index: str | int) -> "QuantityRegionView":
        return QuantityRegionView(self, name_or_index)

    def Region(self, name_or_index: str | int) -> "QuantityRegionView":
        return self.region(name_or_index)

    def comp(self, component: str | int) -> "QuantityComponentHandle":
        return QuantityComponentHandle(self, component)

    def Comp(self, component: str | int) -> "QuantityComponentHandle":
        return self.comp(component)

    def __float__(self) -> float:
        value = self.get()
        if isinstance(value, (tuple, list)):
            raise TypeError(f"{self._name} is vector-valued. Use .average(), .comp(), or .get().")
        return float(value)

    def __repr__(self) -> str:
        try:
            if self._kind == "scalar":
                value = self.get()
                return f"{self._name}={float(value):.6e}"
            if self._component is not None:
                value = self.get()
                return f"{self._name}[{self._component}]={float(value):.6e}"
            avg = self.average()
            return (
                f"{self._name}.avg=({avg[0]:.6e}, {avg[1]:.6e}, {avg[2]:.6e})"
            )
        except Exception as exc:
            return f"{self._name}(<unavailable: {exc}>)"

    __str__ = __repr__


class QuantityRegionView(_ComparableQuantityMixin):
    def __init__(self, handle: QuantityHandle, region: str | int) -> None:
        self._handle = QuantityHandle(
            handle.name,
            kind=handle._kind,
            region=region,
            component=handle._component,
        )
        self._region = region

    def get(self) -> object:
        return self._handle.get()

    def Get(self) -> object:
        return self.get()

    def average(self) -> tuple[float, float, float]:
        return self._handle.average()

    def Average(self) -> tuple[float, float, float]:
        return self.average()

    def comp(self, component: str | int) -> "QuantityComponentHandle":
        return QuantityComponentHandle(self._handle, component)

    def Comp(self, component: str | int) -> "QuantityComponentHandle":
        return self.comp(component)

    def __float__(self) -> float:
        return float(self._handle)

    def __repr__(self) -> str:
        return f"{self._handle.name}.region({self._region!r}) -> {self.get()!r}"

    __str__ = __repr__


class QuantityComponentHandle(_ComparableQuantityMixin):
    def __init__(self, handle: QuantityHandle, component: str | int) -> None:
        self._handle = QuantityHandle(
            handle.name,
            kind=handle._kind,
            region=handle._region,
            component=component,
        )
        self._component = component

    def get(self) -> float:
        value = self._handle.get()
        return float(value)

    def Get(self) -> float:
        return self.get()

    def __float__(self) -> float:
        return self.get()

    def __repr__(self) -> str:
        return f"{self._handle.name}.comp({self._component!r})={self.get():.6e}"

    __str__ = __repr__


@dataclass(frozen=True, slots=True)
class RunWhileConfig:
    chunk_time: float
    max_time: float | None = None
    max_steps: int | None = None
    relax: bool = False

    def __post_init__(self) -> None:
        require_positive(self.chunk_time, "chunk_time")
        if self.max_time is None and self.max_steps is None:
            raise ValueError("RunWhile requires max_time or max_steps as a safety guard.")
        if self.max_time is not None:
            require_positive(self.max_time, "max_time")
        if self.max_steps is not None and self.max_steps <= 0:
            raise ValueError("max_steps must be a positive integer")


E_ex = QuantityHandle("E_ex", kind="scalar")
E_demag = QuantityHandle("E_demag", kind="scalar")
E_ext = QuantityHandle("E_ext", kind="scalar")
E_ani = QuantityHandle("E_ani", kind="scalar")
E_dmi = QuantityHandle("E_dmi", kind="scalar")
E_rotated_dmi = QuantityHandle("E_rotated_dmi", kind="scalar")
E_total = QuantityHandle("E_total", kind="scalar")
mx = QuantityHandle("mx", kind="scalar")
my = QuantityHandle("my", kind="scalar")
mz = QuantityHandle("mz", kind="scalar")
max_dm_dt = QuantityHandle("max_dm_dt", kind="scalar")
max_h_eff = QuantityHandle("max_h_eff", kind="scalar")
max_h_demag = QuantityHandle("max_h_demag", kind="scalar")
max_torque_Apm = QuantityHandle("max_torque_Apm", kind="scalar")
max_torque_T = QuantityHandle("max_torque_T", kind="scalar")

m = QuantityHandle("m", kind="vector")
H_ex = QuantityHandle("H_ex", kind="vector")
H_demag = QuantityHandle("H_demag", kind="vector")
H_ext = QuantityHandle("H_ext", kind="vector")
H_eff = QuantityHandle("H_eff", kind="vector")

B_exch = QuantityHandle("B_exch", kind="vector")
B_demag = QuantityHandle("B_demag", kind="vector")
B_ext = QuantityHandle("B_ext", kind="vector")
B_eff = QuantityHandle("B_eff", kind="vector")


def _gamma_from_g_factor(g_factor: float) -> float:
    return _MU_0 * g_factor * (_MU_B / _HBAR)


def _estimate_auto_hmax() -> float:
    """Estimate optimal maximum element size from the exchange length of registered magnets.

    Uses ``l_ex = sqrt(2A / (mu0 * Ms^2))`` — the fundamental length scale
    below which exchange dominates.  Returns ``min(l_ex)`` across all magnets
    that have both ``Ms`` and ``Aex`` set.
    """
    l_ex_values: list[float] = []
    for handle in _state._magnets:
        if handle.Ms is not None and handle.Aex is not None and handle.Ms > 0:
            l_ex = math.sqrt(2.0 * handle.Aex / (_MU_0 * handle.Ms ** 2))
            l_ex_values.append(l_ex)
    if l_ex_values:
        chosen = min(l_ex_values)
        emit_progress(
            f"maximum_element_size='auto': exchange length(s) {[f'{v*1e9:.2f} nm' for v in l_ex_values]}, "
            f"using maximum_element_size = {chosen*1e9:.2f} nm"
        )
        return chosen
    raise ValueError(
        "maximum_element_size='auto' requires at least one magnetic geometry with explicit Ms and Aex. "
        "Fullmag no longer applies an implicit fallback mesh size."
    )


def _normalize_domain_region_marker_table(
    region_markers: Any,
    *,
    label: str,
    allow_empty: bool = False,
) -> list[dict[str, object]]:
    if isinstance(region_markers, dict):
        items = region_markers.items()
    elif isinstance(region_markers, (list, tuple)):
        normalized_items: list[tuple[str, int]] = []
        for entry in region_markers:
            if isinstance(entry, dict):
                geometry_name = entry.get("geometry_name")
                marker = entry.get("marker")
            elif isinstance(entry, (list, tuple)) and len(entry) == 2:
                geometry_name, marker = entry
            else:
                raise TypeError(
                    f"{label} entries must be {{'geometry_name': ..., 'marker': ...}} mappings "
                    "or (geometry_name, marker) pairs"
                )
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                raise ValueError(f"{label} geometry_name must be a non-empty string")
            if not isinstance(marker, int) or marker <= 0:
                raise ValueError(f"{label} marker must be a positive int")
            normalized_items.append((geometry_name, marker))
        items = normalized_items
    else:
        raise TypeError(
            f"{label} must be a mapping, list of mappings, or list of (geometry_name, marker) pairs"
        )

    normalized: list[dict[str, object]] = []
    seen_geometry_names: set[str] = set()
    seen_markers: set[int] = set()
    for geometry_name, marker in items:
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            raise ValueError(f"{label} geometry_name must be a non-empty string")
        if not isinstance(marker, int) or marker <= 0:
            raise ValueError(f"{label} marker must be a positive int")
        if geometry_name in seen_geometry_names:
            raise ValueError(f"{label} duplicates geometry_name {geometry_name!r}")
        if marker in seen_markers:
            raise ValueError(f"{label} duplicates marker {marker}")
        seen_geometry_names.add(geometry_name)
        seen_markers.add(marker)
        normalized.append({"geometry_name": geometry_name, "marker": marker})
    if not normalized and not allow_empty:
        raise ValueError(f"{label} must not be empty")
    return normalized


def _normalize_domain_region_markers(
    region_markers: Any,
) -> list[dict[str, object]]:
    return _normalize_domain_region_marker_table(region_markers, label="region_markers")


def reset() -> None:
    """Reset world state to defaults (useful between scripts).

    A live session survives the reset; the next complete world replaces the
    session's scene (the counterpart of Boris ``ns.default()``).
    """
    session = _state._live_session
    _state.replace()
    if session is not None and not getattr(session, "closed", True) and not _capture_binding.current().enabled:
        _state._live_session = session
        _state._live_auto_attempted = True
        session.reset_authored_world(_state.current())


def begin_script_capture(source_root: str | Path | None = None) -> None:
    """Enable loader capture mode for flat scripts."""
    reset()
    _state._script_source_root = Path(source_root).resolve() if source_root is not None else None
    capture = _capture_binding.current()
    capture.enabled = True
    capture.skip_geometry_assets = False
    capture.stages.clear()


def set_script_capture_lightweight_assets(enabled: bool) -> None:
    _capture_binding.current().skip_geometry_assets = bool(enabled)


def _warn_unused_mask_antennas() -> None:
    for antenna in _state._created_mask_antennas:
        if antenna.id not in _state._added_mask_antenna_ids:
            warnings.warn(
                f"antenna {antenna.id!r} was created with add_simpleantenna.arbitrary_mask(...) "
                "but never added; use study.stages.add_field_drive(antenna) or "
                "study.field_drives.add(antenna)",
                UserWarning,
                stacklevel=3,
            )


def finish_script_capture() -> list[CapturedStage]:
    """Return captured flat-script execution data and clear capture mode."""
    _warn_unused_mask_antennas()
    try:
        if sys.exc_info()[0] is None:
            _validate_all_texture_monitors_bound()
        captured = list(_capture_binding.current().stages)
    finally:
        _capture_binding.replace(_CaptureState())
        reset()
    return captured


def capture_executed_stages() -> list[CapturedStage]:
    """Read executed stages without ending capture or resetting authoring state."""
    return list(_capture_binding.current().stages)


def capture_workspace_problem() -> Problem | None:
    """Materialize the current flat-script world without requiring run()/relax()."""
    has_antenna_stage = bool(
        _state._declared_stages
        and _state._declared_stages[-1].entrypoint_kind == "flat_antenna_field_solve"
    )
    if not _capture_binding.current().enabled or not (
        _state._magnets or _state._auxiliary_geometries or has_antenna_stage
    ):
        return None
    is_elastic_only_workspace = (
        not _state._magnets
        and any(solid._elasticity is not None for solid in _state._solids)
    )
    if is_elastic_only_workspace:
        return _build_problem(run_mechanics="elastodynamics")
    return _build_problem()


def capture_declared_stages() -> list[CapturedStage]:
    if not _capture_binding.current().enabled:
        return []
    _validate_all_texture_monitors_bound()
    return list(_state._declared_stages)


def capture_study_pipeline_document(
    base_problem: Problem | None = None,
) -> dict[str, object] | None:
    """Build canonical ``study_pipeline.v3`` when the script authored any ``study.sweep`` loop."""
    if not _capture_binding.current().enabled or not _state._has_sweep_nodes:
        return None
    from fullmag.runtime.script_builder.extractors.extract_physics import (
        _object_damping,
        _problem_external_field,
    )

    base_damping = (
        _object_damping(base_problem)
        if base_problem is not None
        else _current_base_damping_map()
    )
    base_field = (
        _problem_external_field(base_problem)
        if base_problem is not None
        else (list(_state._b_ext) if _state._b_ext is not None else None)
    )
    nodes: list[dict[str, object]] = []
    for idx, entry in enumerate(_state._pipeline_entries):
        kind, value = entry
        if kind == "sweep":
            nodes.append(copy.deepcopy(value))
        elif kind == "stage":
            nodes.append(
                _lower_captured_stage_to_pipeline_node(
                    value,
                    index=idx,
                    base_damping=base_damping,
                    base_field=base_field,
                )
            )
    return {
        "version": STUDY_PIPELINE_VERSION_V3,
        "nodes": nodes,
    }


def capture_antenna_authoring_inventory() -> AntennaAuthoringInventory:
    """Capture immutable declarations without adding them to solver snapshots."""
    return _state._antenna_authoring_inventory


class RelaxStageBuilder:
    """Configuration handle for one declared relaxation stage."""

    def __init__(self, stage_id: str) -> None:
        self._stage_id = stage_id

    def autosave(self, policy: StageAutosave) -> "RelaxStageBuilder":
        _attach_stage_autosave(self._stage_id, "relax", policy)
        return self

    def tableautosave(
        self,
        *,
        every_steps: int,
        quantities: Sequence[str] | None = None,
        table_id: str = "default",
    ) -> "RelaxStageBuilder":
        configured = TableAutosave(
            every_steps=every_steps,
            quantities=quantities,
            table_id=table_id,
        )
        for index, stage in enumerate(_state._declared_stages):
            if stage.stage_id != self._stage_id:
                continue
            if stage.entrypoint_kind != "flat_relax":
                raise ValueError(
                    f"stage {self._stage_id!r} is not a relaxation stage"
                )
            if stage.table_autosave is not None:
                raise ValueError(
                    f"relax stage {self._stage_id!r} already has table autosave configured"
                )
            updated = replace(
                stage,
                table_autosave=configured,
            )
            _state._declared_stages[index] = updated
            for p_idx, entry in enumerate(_state._pipeline_entries):
                if entry[0] == "stage" and entry[1].stage_id == self._stage_id:
                    _state._pipeline_entries[p_idx] = ("stage", updated)
                    break
            return self
        if _state._active_sweep_stack:
            frame = _state._active_sweep_stack[-1]
            for index, entry in enumerate(frame.children):
                if entry[0] != "stage" or entry[1].stage_id != self._stage_id:
                    continue
                stage = entry[1]
                if stage.entrypoint_kind != "flat_relax":
                    raise ValueError(
                        f"stage {self._stage_id!r} is not a relaxation stage"
                    )
                if stage.table_autosave is not None:
                    raise ValueError(
                        f"relax stage {self._stage_id!r} already has table autosave configured"
                    )
                frame.children[index] = ("stage", replace(stage, table_autosave=configured), entry[2])
                return self
        raise ValueError(f"relax stage {self._stage_id!r} is no longer declared")


class RunStageBuilder:
    """Configuration handle for one declared physical-time stage."""

    def __init__(self, stage_id: str) -> None:
        self._stage_id = stage_id

    def autosave(self, policy: StageAutosave) -> "RunStageBuilder":
        _attach_stage_autosave(self._stage_id, "run", policy)
        return self


def _attach_stage_autosave(
    stage_id: str,
    stage_kind: str,
    policy: StageAutosave,
) -> None:
    if not isinstance(policy, StageAutosave):
        raise TypeError("autosave policy must be StageAutosave")
    _validate_stage_autosave_clock(stage_kind, policy)
    if not _state._magnets and any(solid._elasticity is not None for solid in _state._solids):
        _allowed_fields = {
            "u",
            "u_dot",
            "eps",
            "sigma",
            "eden_el",
            "eden_kin_el",
            "gl_strain",
            "pk1_stress",
            "pk2_stress",
            "omega_rot",
            "pressure",
            "omega_lat_dot",
            "phi_e",
            "e_field",
            "d_field",
        }
        _allowed_scalars = {
            "E_el",
            "E_kin_el",
            "E_elec",
            "H_piezo",
            "E_total",
            "e_el",
            "e_kin_el",
            "e_elec",
            "h_piezo",
            "e_total",
            "elastic_residual_norm",
            "gauss_residual_norm",
            "time",
            "t",
            "step",
            "dt",
            "solver_dt",
        }
        if policy.table is not None:
            for q in (*(policy.table.quantities or ()), *policy.table.extra_quantities):
                if q not in _allowed_scalars:
                    raise ValueError(
                        f"elastic_only forbids magnetic stage_autosave.table quantity {q!r}"
                    )
        for fld in policy.fields:
            if fld.quantity not in _allowed_fields:
                raise ValueError(
                    f"elastic_only forbids magnetic stage_autosave field {fld.quantity!r}"
                )
    expected_entrypoint = f"flat_{stage_kind}"
    for index, stage in enumerate(_state._declared_stages):
        if stage.stage_id != stage_id:
            continue
        if stage.entrypoint_kind != expected_entrypoint:
            raise ValueError(f"stage {stage_id!r} is not a {stage_kind} stage")
        if stage.autosave is not None:
            raise ValueError(
                f"{stage_kind} stage {stage_id!r} already has autosave configured"
            )
        updated = replace(stage, autosave=policy)
        _state._declared_stages[index] = updated
        for p_idx, entry in enumerate(_state._pipeline_entries):
            if entry[0] == "stage" and entry[1].stage_id == stage_id:
                _state._pipeline_entries[p_idx] = ("stage", updated)
                break
        return
    if _state._active_sweep_stack:
        frame = _state._active_sweep_stack[-1]
        for index, entry in enumerate(frame.children):
            if entry[0] != "stage" or entry[1].stage_id != stage_id:
                continue
            stage = entry[1]
            if stage.entrypoint_kind != expected_entrypoint:
                raise ValueError(f"stage {stage_id!r} is not a {stage_kind} stage")
            if stage.autosave is not None:
                raise ValueError(
                    f"{stage_kind} stage {stage_id!r} already has autosave configured"
                )
            frame.children[index] = ("stage", replace(stage, autosave=policy), entry[2])
            return
    raise ValueError(f"{stage_kind} stage {stage_id!r} is no longer declared")


def _validate_stage_autosave_clock(stage_kind: str, policy: StageAutosave) -> None:
    cadences = [
        *((policy.table,) if policy.table is not None else ()),
        *policy.fields,
    ]
    if stage_kind == "relax":
        if any(cadence.every_steps is None for cadence in cadences):
            raise ValueError("relax stage autosave requires accepted-step cadence")
        return
    if any(cadence.every_steps is not None for cadence in cadences):
        raise ValueError("run stage autosave requires physical-time cadence")


def _declared_magnetic_object_ids() -> set[str]:
    ids: set[str] = set()
    for handle in _state._magnets:
        ids.add(handle._name)
        if handle._object_id:
            ids.add(handle._object_id)
    return ids


def _validate_texture_monitor_target(monitor: TextureMonitor) -> None:
    if monitor.object_id is None:
        return
    if monitor.object_id not in _declared_magnetic_object_ids():
        raise ValueError(
            f"TextureMonitor {monitor.name!r} targets unknown magnetic object {monitor.object_id!r}"
        )
    if monitor.support.region_id is not None:
        target_handles = [
            h
            for h in _state._magnets
            if monitor.object_id in {h._name, h._object_id}
        ]
        found_region = any(
            monitor.support.region_id in {reg.name, reg.region_id}
            for h in target_handles
            for reg in h._object_regions
        )
        if not found_region:
            raise ValueError(
                f"TextureMonitor {monitor.name!r} targets unknown region {monitor.support.region_id!r} on object {monitor.object_id!r}"
            )


def _sync_stage_with_texture_monitors(
    stage: CapturedStage,
    all_monitors: Sequence[TextureMonitor],
) -> CapturedStage:
    updated_meta = dict(stage.problem.runtime_metadata)
    if all_monitors:
        updated_meta["texture_monitors"] = [m.to_ir() for m in all_monitors]
    updated_problem = replace(stage.problem, runtime_metadata=updated_meta)
    if stage.action is None and isinstance(updated_problem.study, TimeEvolution):
        existing_ids = {
            getattr(out, "id", None)
            for out in updated_problem.study.outputs
            if isinstance(out, TextureMonitor)
        }
        matching = [
            m
            for m in all_monitors
            if (m.stage_id is None or m.stage_id == stage.stage_id)
            and m.id not in existing_ids
        ]
        if matching:
            te = updated_problem.study
            updated_problem = replace(
                updated_problem,
                study=TimeEvolution(
                    dynamics=te.dynamics,
                    outputs=(*te.outputs, *matching),
                    constraints=te.constraints,
                    table_autosave=te._table_autosave,
                    mechanics=te.mechanics,
                    mechanical_scheme=te.mechanical_scheme,
                    mechanical_solver=te.mechanical_solver,
                    elastic_rtol=te.elastic_rtol,
                    mechanical_dt=te.mechanical_dt,
                    kinematics=te.kinematics,
                    newton_max_iterations=te.newton_max_iterations,
                    newton_rtol=te.newton_rtol,
                    newton_atol=te.newton_atol,
                    load_steps=te.load_steps,
                    mechanical_layout=te.mechanical_layout,
                    rho_inf=te.rho_inf,
                ),
            )
    return replace(stage, problem=updated_problem)


def _register_study_texture_monitor(monitor: TextureMonitor) -> TextureMonitor:
    _validate_texture_monitor_target(monitor)
    if monitor.object_id is not None:
        # The DSL accepts names as aliases. Persist immutable object and region
        # identities so the scene and native runner resolve the same target.
        handles = list(_state._magnets)
        target = next((h for h in handles if h.object_id == monitor.object_id), None)
        if target is None:
            target = next((h for h in handles if h._name == monitor.object_id), None)
        if target is not None:
            region_id = monitor.support.region_id
            if region_id is not None:
                region = next(
                    (r for r in target._object_regions if r.region_id == region_id), None
                )
                if region is None:
                    region = next(
                        (r for r in target._object_regions if r.name == region_id), None
                    )
                if region is not None:
                    region_id = region.region_id or region.name
            canonical_id = target.object_id or target._name
            monitor = replace(
                monitor,
                object_id=canonical_id,
                support=replace(monitor.support, object_id=canonical_id, region_id=region_id),
            )
    for stage in _visible_authored_stages():
        if monitor.stage_id is not None and stage.stage_id == monitor.stage_id:
            if stage.action is not None or not isinstance(
                stage.problem.study, TimeEvolution
            ):
                raise ValueError(
                    f"TextureMonitor {monitor.name!r} cannot attach to non-time-evolution stage {monitor.stage_id!r} ({stage.entrypoint_kind})"
                )
    next_monitors = [*_state._texture_monitors, monitor]
    for idx, stage in enumerate(_state._declared_stages):
        updated = _sync_stage_with_texture_monitors(stage, next_monitors)
        _state._declared_stages[idx] = updated
        for p_idx, entry in enumerate(_state._pipeline_entries):
            if entry[0] == "stage" and entry[1].stage_id == stage.stage_id:
                _state._pipeline_entries[p_idx] = ("stage", updated)
                break
    for frame in _state._active_sweep_stack:
        for idx, entry in enumerate(frame.children):
            if entry[0] == "stage":
                frame.children[idx] = (
                    "stage",
                    _sync_stage_with_texture_monitors(entry[1], next_monitors),
                    entry[2],
                )
    return monitor


def _validate_all_texture_monitors_bound() -> None:
    if not _state._texture_monitors:
        return
    all_stages = [
        *_visible_authored_stages(),
        *(
            _capture_binding.current().stages
            if _capture_binding.current().enabled
            else ()
        ),
    ]
    valid_time_ids = {
        st.stage_id
        for st in all_stages
        if st.stage_id
        and st.action is None
        and isinstance(st.problem.study, TimeEvolution)
    }
    all_ids = {st.stage_id for st in all_stages if st.stage_id}
    for mon in _state._texture_monitors:
        _validate_texture_monitor_target(mon)
        if mon.stage_id is not None:
            if mon.stage_id in all_ids and mon.stage_id not in valid_time_ids:
                raise ValueError(
                    f"TextureMonitor {mon.name!r} targets incompatible non-time-evolution stage {mon.stage_id!r}"
                )
            if all_stages and mon.stage_id not in valid_time_ids:
                raise ValueError(
                    f"TextureMonitor {mon.name!r} references undeclared stage_id {mon.stage_id!r}"
                )


def _commit_pipeline_stage(
    captured_stage: CapturedStage,
    *,
    merged_constraints: list[FrozenSpins] | None = None,
    notify_provenance: bool = False,
) -> CapturedStage:
    if _state._texture_monitors:
        for mon in _state._texture_monitors:
            _validate_texture_monitor_target(mon)
            if mon.stage_id is not None and mon.stage_id == captured_stage.stage_id:
                if captured_stage.action is not None or not isinstance(
                    captured_stage.problem.study, TimeEvolution
                ):
                    raise ValueError(
                        f"TextureMonitor {mon.name!r} cannot attach to non-time-evolution stage {captured_stage.stage_id!r} ({captured_stage.entrypoint_kind})"
                    )
        captured_stage = _sync_stage_with_texture_monitors(
            captured_stage, _state._texture_monitors
        )
    if merged_constraints is not None:
        _state._magnetization_constraints = merged_constraints
    committed = _capture_magnetization_assignments(captured_stage)
    if committed.stage_id:
        _state._used_pipeline_node_ids.add(committed.stage_id)
    if _state._active_sweep_stack:
        frame = _state._active_sweep_stack[-1]
        if committed.stage_id:
            frame.allocated_ids.append(committed.stage_id)
        frame.children.append(
            (
                "stage",
                committed,
                list(frame.pilot_field_t) if frame.pilot_field_t is not None else None,
            )
        )
    else:
        _state._declared_stages.append(committed)
        _state._pipeline_entries.append(("stage", committed))
    if notify_provenance:
        _notify_provenance_stage_committed(
            captured_stage.stage_id,
            fallback_kind=captured_stage.entrypoint_kind.removeprefix("flat_"),
        )
    return committed


def _visible_authored_stages() -> list[CapturedStage]:
    visible: list[CapturedStage] = list(_state._declared_stages)
    for frame in _state._active_sweep_stack:
        for entry in frame.children:
            if entry[0] == "stage":
                visible.append(entry[1])
    return visible


class StudyStagesBuilder:
    """Declarative stage authoring facade for the flat study builder."""

    def _allocate_stage_id(self, kind: str, requested: str | None) -> str:
        existing = {
            stage.stage_id for stage in _state._declared_stages if stage.stage_id
        } | _state._used_pipeline_node_ids
        if requested is not None:
            stage_id = require_non_empty(requested, "stage_id")
            if stage_id in existing:
                raise ValueError(f"duplicate stage_id {stage_id!r}")
            return stage_id
        index = 1
        while f"{kind}-{index}" in existing:
            index += 1
        return f"{kind}-{index}"

    def _merge_constraints(
        self, constraints: Sequence[FrozenSpins], stage_id: str
    ) -> list[FrozenSpins]:
        if isinstance(constraints, (str, bytes)) or not isinstance(
            constraints, Sequence
        ):
            raise TypeError("constraints must be a sequence of FrozenSpins")
        merged_constraints = list(_state._magnetization_constraints)
        for constraint in constraints:
            if not isinstance(constraint, FrozenSpins):
                raise TypeError("constraints must contain FrozenSpins objects")
            existing_index = next(
                (
                    index
                    for index, existing in enumerate(merged_constraints)
                    if existing.id == constraint.id
                ),
                None,
            )
            existing = (
                merged_constraints[existing_index]
                if existing_index is not None
                else None
            )
            merged = merge_constraint_stage_ids(existing, constraint, stage_id)
            if existing_index is None:
                merged_constraints.append(merged)
            else:
                merged_constraints[existing_index] = merged
        return merged_constraints

    def _capture_with_constraints(
        self,
        captured_stage: CapturedStage,
        constraints: Sequence[FrozenSpins],
        stage_id: str,
    ) -> tuple[CapturedStage, list[FrozenSpins]]:
        merged_constraints = self._merge_constraints(constraints, stage_id)
        captured_stage = self._capture_with_merged_constraints(
            captured_stage, constraints, merged_constraints
        )
        return captured_stage, merged_constraints

    @staticmethod
    def _capture_with_merged_constraints(
        captured_stage: CapturedStage,
        constraints: Sequence[FrozenSpins],
        merged_constraints: Sequence[FrozenSpins],
    ) -> CapturedStage:
        if constraints:
            captured_stage = replace(
                captured_stage,
                problem=replace(
                    captured_stage.problem,
                    magnetization_constraints=tuple(merged_constraints),
                ),
            )
        return captured_stage

    @staticmethod
    def _commit_stage(
        captured_stage: CapturedStage,
        merged_constraints: list[FrozenSpins],
    ) -> None:
        _commit_pipeline_stage(
            captured_stage,
            merged_constraints=merged_constraints,
            notify_provenance=True,
        )

    def add_stage(
        self,
        stage_spec: object,
        *,
        stage_id: str | None = None,
        output_every: float | None = None,
        id_kind: str | None = None,
        constraints: Sequence[FrozenSpins] = (),
    ) -> "StudyStagesBuilder":
        captured_stage = _capture_stage(stage_spec)
        kind = id_kind or captured_stage.entrypoint_kind.removeprefix("flat_")
        resolved_id = self._allocate_stage_id(kind, stage_id)
        if output_every is not None:
            require_positive(output_every, "output_every")
        captured_stage, merged_constraints = self._capture_with_constraints(
            captured_stage, constraints, resolved_id
        )
        captured_stage = replace(
            captured_stage,
            stage_id=resolved_id,
            output_every_seconds=output_every,
        )
        self._commit_stage(captured_stage, merged_constraints)
        if _state._interactive:
            _state._wait_for_solve = True
        return self

    def add_relax(
        self,
        *,
        stage_id: str | None = None,
        tol: Annotated[object, ParamMeta(unit="A/m", group="tolerance_controls")] = _RELAX_UNSET,
        tolA: Annotated[object, ParamMeta(unit="A/m", alias_of="tolT", group="tolerance_alias")] = _RELAX_UNSET,
        tolT: Annotated[object, ParamMeta(unit="T", group="tolerance_alias")] = _RELAX_UNSET,
        max_steps: Annotated[object, ParamMeta(unit="1", min=1.0, control="integer")] = _RELAX_UNSET,
        algorithm: Annotated[
            RelaxationAlgorithmLiteral | str,
            ParamMeta(choices_ref="SUPPORTED_RELAXATION_ALGORITHMS"),
        ] = _DEFAULT_RELAX_ALGORITHM,
        energy_tolerance: Annotated[object, ParamMeta(unit="J", min=0.0, group="tolerance_controls")] = _RELAX_UNSET,
        max_relaxation_time_s: Annotated[object, ParamMeta(unit="s", min=0.0, exclusive_min=True)] = _RELAX_UNSET,
        max_pseudotime_s: Annotated[object, ParamMeta(unit="s", min=0.0, exclusive_min=True)] = _RELAX_UNSET,
        max_physical_time_s: Annotated[object, ParamMeta(unit="s", min=0.0, exclusive_min=True)] = _RELAX_UNSET,
        relax_alpha: Annotated[object, ParamMeta(unit="1", min=0.0, exclusive_min=True)] = _RELAX_UNSET,
        solver: Annotated[IntegratorLiteral | str | None, ParamMeta(choices_ref="SUPPORTED_INTEGRATORS")] = None,
        dt: Annotated[float | Literal["auto"] | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, group="timestep_mode")] = None,
        max_error: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True, alias_of="max_err", group="timestep_mode")] = None,
        dt_min: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, group="timestep_mode")] = None,
        dt_max: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, group="timestep_mode")] = None,
        dt_initial: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, group="timestep_mode")] = None,
        max_err: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True, group="timestep_mode")] = None,
        adaptive_timestep: Annotated[AdaptiveTimestep | None, ParamMeta(group="timestep_mode")] = None,
        field_refresh: FieldRefreshPolicy | None = None,
        stop: Annotated[RelaxStop | None, ParamMeta(group="tolerance_controls")] = None,
        constraints: Sequence[FrozenSpins] = (),
        mechanics: Annotated[
            Literal["none", "prescribed_strain", "quasistatic"] | None,
            ParamMeta(choices_ref="SUPPORTED_RELAX_MECHANICS"),
        ] = None,
        elastic_rtol: Annotated[float, ParamMeta(unit="1", min=0.0, exclusive_min=True)] = 1e-10,
        mechanical_solver: Annotated[
            Literal["auto", "direct", "iterative"],
            ParamMeta(choices_ref="SUPPORTED_MECHANICAL_SOLVERS"),
        ] = "auto",
        mechanical_layout: Annotated[
            MechanicalLayoutLiteral | None,
            ParamMeta(choices_ref="SUPPORTED_MECHANICAL_LAYOUTS"),
        ] = None,
        kinematics: Literal["small_strain", "green_lagrange"] | None = None,
        newton_max_iterations: int | None = None,
        newton_rtol: float | None = None,
        newton_atol: float | None = None,
        load_steps: int | None = None,
    ) -> RelaxStageBuilder:
        resolved_id = self._allocate_stage_id("relax", stage_id)
        is_elastic_only = (
            not _state._magnets
            and any(solid._elasticity is not None for solid in _state._solids)
        )
        resolved_algorithm = algorithm
        resolved_mechanics = mechanics
        if is_elastic_only:
            if resolved_mechanics is None:
                resolved_mechanics = "quasistatic"
            if (
                resolved_algorithm == "llg_overdamped"
                and solver is None
                and dt is None
                and max_error is None
                and max_err is None
                and adaptive_timestep is None
            ):
                resolved_algorithm = "projected_gradient_bb"
        captured_stage = _capture_stage(
            relax_stage(
                tol=tol,
                tolA=tolA,
                tolT=tolT,
                max_steps=max_steps,
                algorithm=resolved_algorithm,
                energy_tolerance=energy_tolerance,
                max_relaxation_time_s=max_relaxation_time_s,
                max_pseudotime_s=max_pseudotime_s,
                max_physical_time_s=max_physical_time_s,
                relax_alpha=relax_alpha,
                solver=solver,
                dt=dt,
                max_error=max_error,
                dt_min=dt_min,
                dt_max=dt_max,
                dt_initial=dt_initial,
                max_err=max_err,
                adaptive_timestep=adaptive_timestep,
                field_refresh=field_refresh,
                stop=stop,
                mechanics=resolved_mechanics,
                elastic_rtol=elastic_rtol,
                mechanical_solver=mechanical_solver,
                mechanical_layout=mechanical_layout,
                kinematics=kinematics,
                newton_max_iterations=newton_max_iterations,
                newton_rtol=newton_rtol,
                newton_atol=newton_atol,
                load_steps=load_steps,
            )
        )
        captured_stage, merged_constraints = self._capture_with_constraints(
            captured_stage, constraints, resolved_id
        )
        self._commit_stage(
            replace(captured_stage, stage_id=resolved_id), merged_constraints
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return RelaxStageBuilder(resolved_id)

    def add_static_probe(self, *, quantity: str, stage_id: str | None = None) -> None:
        """Declare a magnetic-volume field average at the stage origin without advancing time."""
        resolved_id = self._allocate_stage_id("probe", stage_id)
        self._commit_stage(
            _static_probe_stage(quantity, resolved_id), list(_state._magnetization_constraints)
        )
        if _state._interactive:
            _state._wait_for_solve = True

    def add_run(
        self,
        until: float | None = None,
        *,
        stage_id: str | None = None,
        **legacy_run_configuration: object,
    ) -> RunStageBuilder:
        if until is None:
            raise TypeError("add_run() requires until")
        constraints = legacy_run_configuration.pop("constraints", ())
        mechanics = legacy_run_configuration.pop("mechanics", None)
        mechanical_scheme = legacy_run_configuration.pop("mechanical_scheme", "auto")
        mechanical_solver = legacy_run_configuration.pop("mechanical_solver", "auto")
        elastic_rtol = legacy_run_configuration.pop("elastic_rtol", 1e-10)
        mechanical_dt = legacy_run_configuration.pop("mechanical_dt", None)
        mechanical_layout = legacy_run_configuration.pop("mechanical_layout", None)
        rho_inf = legacy_run_configuration.pop("rho_inf", None)
        kinematics = legacy_run_configuration.pop("kinematics", None)
        newton_max_iterations = legacy_run_configuration.pop("newton_max_iterations", None)
        newton_rtol = legacy_run_configuration.pop("newton_rtol", None)
        newton_atol = legacy_run_configuration.pop("newton_atol", None)
        load_steps = legacy_run_configuration.pop("load_steps", None)
        stage_spec = run_stage(
            until,
            mechanics=mechanics,  # type: ignore[arg-type]
            mechanical_scheme=mechanical_scheme,  # type: ignore[arg-type]
            mechanical_solver=mechanical_solver,  # type: ignore[arg-type]
            elastic_rtol=elastic_rtol,  # type: ignore[arg-type]
            mechanical_dt=mechanical_dt,  # type: ignore[arg-type]
            mechanical_layout=mechanical_layout,  # type: ignore[arg-type]
            rho_inf=rho_inf,  # type: ignore[arg-type]
            kinematics=kinematics,  # type: ignore[arg-type]
            newton_max_iterations=newton_max_iterations,  # type: ignore[arg-type]
            newton_rtol=newton_rtol,  # type: ignore[arg-type]
            newton_atol=newton_atol,  # type: ignore[arg-type]
            load_steps=load_steps,  # type: ignore[arg-type]
        )
        resolved_id = self._allocate_stage_id("run", stage_id)
        merged_constraints = self._merge_constraints(constraints, resolved_id)
        captured_stage = self._capture_with_merged_constraints(
            _capture_stage(stage_spec), constraints, merged_constraints
        )
        if legacy_run_configuration:
            self._expand_legacy_run_configuration(legacy_run_configuration)
            captured_stage = self._capture_with_merged_constraints(
                _capture_stage(stage_spec), constraints, merged_constraints
            )
        self._commit_stage(
            replace(captured_stage, stage_id=resolved_id), merged_constraints
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return RunStageBuilder(resolved_id)

    def _expand_legacy_run_configuration(
        self,
        configuration: Mapping[str, object],
    ) -> None:
        allowed = {
            "output_every",
            "outputs",
            "spin_wave_response",
            "table_autosave",
        }
        unsupported = sorted(set(configuration) - allowed)
        if unsupported:
            joined = ", ".join(unsupported)
            raise TypeError(f"add_run() got unsupported legacy keyword(s): {joined}")

        table_autosave = configuration.get("table_autosave")
        if not (
            table_autosave is None
            or table_autosave is False
            or isinstance(table_autosave, TableAutosave)
        ):
            raise TypeError(
                "legacy table_autosave must be TableAutosave, False, or None"
            )

        outputs = configuration.get("outputs")
        if outputs is not None:
            if isinstance(outputs, (str, bytes)) or not isinstance(outputs, Sequence):
                raise TypeError("legacy outputs must be a sequence of SaveField/SaveScalar")
            if any(not isinstance(output, (SaveField, SaveScalar)) for output in outputs):
                raise TypeError(
                    "legacy Run outputs support SaveField and SaveScalar; "
                    "configure snapshots independently"
                )

        spin_wave_response = configuration.get("spin_wave_response")
        if not (
            spin_wave_response is None
            or spin_wave_response is False
            or isinstance(spin_wave_response, GammaResponseAnalysis)
        ):
            raise TypeError(
                "legacy spin_wave_response must be GammaResponseAnalysis, False, or None"
            )

        output_every = configuration.get("output_every")
        if output_every is not None:
            require_positive(float(output_every), "output_every")

        warnings.warn(
            "Run-local sampling and FFT arguments are deprecated; Fullmag expanded "
            "them into visible Table autosave, Autosave, and FFT response stages.",
            DeprecationWarning,
            stacklevel=3,
        )
        if output_every is not None:
            warnings.warn(
                "legacy output_every had no independent runtime sampling contract and "
                "is ignored; use explicit Table autosave or Autosave stages",
                DeprecationWarning,
                stacklevel=3,
            )

        if table_autosave is False:
            self._append_table_autosave_action(None, enabled=False, stage_id=None)
        elif isinstance(table_autosave, TableAutosave):
            self._append_table_autosave_action(
                table_autosave,
                enabled=True,
                stage_id=None,
            )

        if outputs is not None:
            self.autosave(enabled=False)
            for output in outputs:
                self._append_autosave_output_action(output, stage_id=None)

        if spin_wave_response is False:
            self.fft_response(enabled=False)
        elif isinstance(spin_wave_response, GammaResponseAnalysis):
            self.fft_response(
                spin_wave_response.response_component,
                detrend=spin_wave_response.detrend,
                window=spin_wave_response.window,
                susceptibility_floor_fraction=(
                    spin_wave_response.susceptibility_floor_fraction
                ),
            )

    def add_field_drive(
        self,
        drive: RegionalFieldDrive | MaskAntenna,
        *,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Add a regional field drive or a mask antenna after all preceding stages."""
        if isinstance(drive, MaskAntenna):
            resolved_id = self._allocate_stage_id("add-field-drive", stage_id)
            problem_before_action = _build_problem()
            StudyFieldDriveRegistry().add(drive)
            _commit_pipeline_stage(
                CapturedStage(
                    problem=problem_before_action,
                    entrypoint_kind="flat_add_mask_field_drive",
                    default_until_seconds=None,
                    action={"kind": "add_mask_field_drive", "drive": drive.to_ir()},
                    stage_id=resolved_id,
                )
            )
            if _state._interactive:
                _state._wait_for_solve = True
            return self
        if not isinstance(drive, RegionalFieldDrive):
            raise TypeError("add_field_drive() requires a RegionalFieldDrive or a mask antenna")
        resolved_id = self._allocate_stage_id("add-field-drive", stage_id)
        problem_before_action = _build_problem()
        StudyFieldDriveRegistry().add(drive)
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_add_field_drive",
                default_until_seconds=None,
                action={"kind": "add_field_drive", "drive": drive.to_ir()},
                stage_id=resolved_id,
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return self

    def add_antenna_field_solve(
        self,
        *,
        id: str,
        definition: AntennaFieldSolveStage,
    ) -> AntennaStageOutputRef:
        """Declare a static antenna-field precompute and return its symbolic output."""
        stage_id = require_non_empty(id, "id")
        if not isinstance(definition, AntennaFieldSolveStage):
            raise TypeError("definition must be an AntennaFieldSolveStage")
        if stage_id in _state._used_pipeline_node_ids or any(
            stage.stage_id == stage_id
            for stage in _state._declared_stages
            if stage.stage_id is not None
        ):
            raise ValueError(f"duplicate stage_id {stage_id!r}")
        if any(stage.id == stage_id for stage in _state._antenna_field_solve_stages):
            raise ValueError(f"duplicate antenna field solve id {stage_id!r}")
        normalized_definition = replace(definition, id=stage_id)
        declared_definition = next((
            item for item in _state._antenna_authoring_inventory.antenna_field_solve_stages
            if item.id == stage_id
        ), None)
        if declared_definition is not None and declared_definition != normalized_definition:
            raise ValueError(f"conflicting antenna field solve declaration {stage_id!r}")
        basis_outputs = [
            output
            for output in normalized_definition.outputs
            if output.quantity == "H_ant_basis"
        ]
        if len(basis_outputs) != 1:
            raise ValueError(
                "antenna field solve requires exactly one H_ant_basis output"
            )
        closed_loop = any(
            module.name == normalized_definition.current_transport_id
            and module.structured_current_closure is not None
            and module.structured_current_closure.schema_version == "structured_current_closure.v2"
            for module in _state._current_modules
        )
        problem_before_action = _build_problem(
            study_kind=("field_only" if normalized_definition.retained_source_preparation is not None
                        else "time_evolution" if closed_loop else "antenna_field_solve")
        )
        if normalized_definition.retained_source_preparation is not None:
            # The input-only source is needed while materializing this action's
            # own snapshot, before its later execution transition is applied.
            problem_before_action = replace(problem_before_action,
                antenna_field_solve_stages=(*problem_before_action.antenna_field_solve_stages, normalized_definition))
        _state._antenna_field_solve_stages.append(normalized_definition)
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_antenna_field_solve",
                action={
                    "kind": "antenna_field_solve",
                    "definition": normalized_definition.to_ir(source_root=_mesh_source_root()),
                },
                stage_id=stage_id,
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return AntennaStageOutputRef(stage_id=stage_id, output_id=basis_outputs[0].id)

    def remove_field_drive(
        self,
        drive_id: str,
        *,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Remove one persistent field drive or mask antenna from subsequent stages."""
        if not isinstance(drive_id, str):
            raise TypeError("remove_field_drive() drive_id must be a string")
        if not drive_id.strip():
            raise ValueError("remove_field_drive() drive_id must be non-empty")
        matching = [
            index
            for index, drive in enumerate(_state._field_drives)
            if drive.id == drive_id
        ]
        matching_masks = [
            index
            for index, antenna in enumerate(_state._mask_field_drives)
            if antenna.id == drive_id
        ]
        if not matching and not matching_masks:
            raise ValueError(f"field drive id '{drive_id}' does not exist")
        resolved_id = self._allocate_stage_id("remove-field-drive", stage_id)
        problem_before_action = _build_problem()
        if matching:
            del _state._field_drives[matching[0]]
        else:
            del _state._mask_field_drives[matching_masks[0]]
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_remove_field_drive",
                default_until_seconds=None,
                action={"kind": "remove_field_drive", "drive_id": drive_id},
                stage_id=resolved_id,
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return self

    def update_field_drive(
        self,
        drive: MaskAntenna | str,
        *,
        mask_parameters: Mapping[str, float] | None = None,
        time_parameters: Mapping[str, float] | None = None,
        term: str | int | None = None,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Change parameter values of an active mask antenna for subsequent stages.

        ``term`` (a name given in ``antenna.add(..., name=...)`` or an index)
        selects the term; it may be omitted for an antenna with one term. The
        antenna's own definition is not changed: after ``remove_field_drive``,
        ``add_field_drive(antenna)`` installs its base values again.
        """
        if isinstance(drive, MaskAntenna):
            drive_id = drive.id
        elif isinstance(drive, str) and drive.strip():
            drive_id = drive
        else:
            raise TypeError("update_field_drive() needs a mask antenna or its id")
        index = next(
            (
                position
                for position, active in enumerate(_state._mask_field_drives)
                if active.id == drive_id
            ),
            None,
        )
        if index is None:
            if any(existing.id == drive_id for existing in _state._field_drives):
                raise ValueError(
                    f"mask_update_invalid: field drive {drive_id!r} is not a mask antenna; "
                    "update_field_drive() changes mask antennas only"
                )
            raise ValueError(
                f"mask_update_invalid: antenna {drive_id!r} is not active at this point; "
                "add it with study.stages.add_field_drive(antenna) first"
            )
        patched = _state._mask_field_drives[index].with_parameters(
            term=term,
            mask_parameters=mask_parameters,
            time_parameters=time_parameters,
        )
        resolved_id = self._allocate_stage_id("update-field-drive", stage_id)
        problem_before_action = _build_problem()
        _state._mask_field_drives[index] = patched
        action: dict[str, object] = {"kind": "update_mask_field_drive", "drive_id": drive_id}
        if term is not None:
            action["term"] = term
        if mask_parameters:
            action["mask_parameters"] = {
                name: float(value) for name, value in mask_parameters.items()
            }
        if time_parameters:
            action["time_parameters"] = {
                name: float(value) for name, value in time_parameters.items()
            }
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_update_mask_field_drive",
                default_until_seconds=None,
                action=action,
                stage_id=resolved_id,
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return self

    def tableautosave(
        self,
        t_sampling: SamplingPeriod | None = None,
        quantities: Sequence[str] | None = None,
        *,
        every_steps: int | None = None,
        enabled: bool = True,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Enable or disable the scalar table clock for subsequent stages."""
        if every_steps is not None:
            warnings.warn(
                "Persistent study.stages.tableautosave() is deprecated for relaxation; "
                "use study.stages.add_relax(...).tableautosave(...) to bind accepted-step "
                "sampling to one relaxation stage.",
                DeprecationWarning,
                stacklevel=2,
            )
        configured: TableAutosave | None
        if enabled:
            configured = TableAutosave(
                t_sampl=t_sampling,
                every_steps=every_steps,
                quantities=quantities,
            )
        else:
            configured = None
        return self._append_table_autosave_action(
            configured,
            enabled=enabled,
            stage_id=stage_id,
        )

    def _append_table_autosave_action(
        self,
        configured: TableAutosave | None,
        *,
        enabled: bool,
        stage_id: str | None,
    ) -> "StudyStagesBuilder":
        self._append_configuration_action(
            problem=_build_problem(),
            entrypoint_kind="flat_table_autosave",
            stage_id=self._allocate_stage_id("table-autosave", stage_id),
            action={
                "kind": "table_autosave",
                "enabled": bool(enabled),
                "table_autosave": configured.to_ir() if configured else None,
            },
        )
        _state._table_autosave = configured if enabled else None
        return self

    def autosave(
        self,
        quantity: str | StageAutosave | None = None,
        every: SamplingPeriod | None = None,
        *,
        enabled: bool = True,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Enable, replace, or disable periodic output for subsequent stages."""
        if isinstance(quantity, StageAutosave):
            if _state._active_sweep_stack:
                frame = _state._active_sweep_stack[-1]
                for index in range(len(frame.children) - 1, -1, -1):
                    entry = frame.children[index]
                    if entry[0] == "stage":
                        frame.children[index] = (
                            "stage",
                            replace(entry[1], autosave=quantity),
                            entry[2],
                        )
                        return self
                raise ValueError(
                    "autosave(StageAutosave(...)) requires a previously declared stage"
                )
            if not _state._declared_stages:
                raise ValueError("autosave(StageAutosave(...)) requires a previously declared stage")
            last_stage = _state._declared_stages[-1]
            idx = len(_state._declared_stages) - 1
            updated = replace(last_stage, autosave=quantity)
            _state._declared_stages[idx] = updated
            for p_idx in range(len(_state._pipeline_entries) - 1, -1, -1):
                entry = _state._pipeline_entries[p_idx]
                if entry[0] == "stage" and entry[1] is last_stage:
                    _state._pipeline_entries[p_idx] = ("stage", updated)
                    break
            return self
        output: SaveField | SaveScalar | None = None
        if enabled:
            if quantity is None:
                raise TypeError("autosave() requires quantity when enabled=True")
            if every is None:
                raise TypeError("autosave() requires every when enabled=True")
            output = _periodic_output(quantity, every)
            return self._append_autosave_output_action(output, stage_id=stage_id)
        resolved_id = self._allocate_stage_id("autosave", stage_id)
        problem_before_action = _build_problem()
        if quantity is None:
            _state._outputs.clear()
            _state._outputs_explicit = True
        else:
            _state._outputs = [
                candidate
                for candidate in _state._outputs
                if _periodic_output_name(candidate) != quantity
            ]
            _state._outputs_explicit = True
        self._append_configuration_action(
            problem=problem_before_action,
            entrypoint_kind="flat_autosave",
            stage_id=resolved_id,
            action={
                "kind": "autosave",
                "enabled": bool(enabled),
                "quantity": quantity,
                "output": output.to_ir() if output else None,
            },
        )
        return self

    def _append_autosave_output_action(
        self,
        output: SaveField | SaveScalar,
        *,
        stage_id: str | None,
    ) -> "StudyStagesBuilder":
        quantity = _periodic_output_name(output)
        if quantity is None:
            raise TypeError("autosave output must be SaveField or SaveScalar")
        problem_before_action = _build_problem()
        _state._outputs = [
            candidate
            for candidate in _state._outputs
            if _periodic_output_name(candidate) != quantity
        ]
        _state._outputs.append(output)
        _state._outputs_explicit = True
        self._append_configuration_action(
            problem=problem_before_action,
            entrypoint_kind="flat_autosave",
            stage_id=self._allocate_stage_id("autosave", stage_id),
            action={
                "kind": "autosave",
                "enabled": True,
                "quantity": quantity,
                "output": output.to_ir(),
            },
        )
        return self

    def fft_response(
        self,
        response_component: str | FiniteKResponseAnalysis = "my",
        *,
        enabled: bool = True,
        detrend: str = "linear",
        window: str = "hann",
        susceptibility_floor_fraction: float = 1e-6,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Configure Gamma or typed finite-k response analysis for subsequent stages."""
        resolved_id = self._allocate_stage_id("fft-response", stage_id)
        problem_before_action = _build_problem()
        request: dict[str, object] | None
        if enabled:
            if isinstance(response_component, FiniteKResponseAnalysis):
                if detrend != "linear" or window != "hann" or susceptibility_floor_fraction != 1e-6:
                    raise ValueError("finite-k analysis does not accept Gamma preprocessing options")
                request = response_component.to_runtime_metadata()
            else:
                request = GammaResponseAnalysis(
                    response_component=response_component,
                    detrend=detrend,
                    window=window,
                    susceptibility_floor_fraction=susceptibility_floor_fraction,
                ).to_runtime_metadata()
            _state._extra_runtime_metadata["spin_wave_response"] = request
        else:
            request = None
            _state._extra_runtime_metadata.pop("spin_wave_response", None)
        self._append_configuration_action(
            problem=problem_before_action,
            entrypoint_kind="flat_fft_response",
            stage_id=resolved_id,
            action={
                "kind": "fft_response",
                "enabled": bool(enabled),
                "request": copy.deepcopy(request),
            },
        )
        return self

    def _append_configuration_action(
        self,
        *,
        problem: Problem,
        entrypoint_kind: str,
        stage_id: str,
        action: dict[str, object],
    ) -> None:
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem,
                entrypoint_kind=entrypoint_kind,
                default_until_seconds=None,
                action=action,
                stage_id=stage_id,
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True

    def add_minimize(
        self,
        *,
        stage_id: str | None = None,
        method: str = "bb",
        tol: object = _RELAX_UNSET,
        tolA: object = _RELAX_UNSET,
        tolT: object = _RELAX_UNSET,
        max_steps: int = 50_000,
        energy_tolerance: float | None = None,
        constraints: Sequence[FrozenSpins] = (),
    ) -> "StudyStagesBuilder":
        return self.add_stage(
            relax_stage(
                tol=tol,
                tolA=tolA,
                tolT=tolT,
                max_steps=max_steps,
                algorithm=_resolve_minimize_algorithm(method),
                energy_tolerance=energy_tolerance,
                relax_alpha=None,
            ),
            stage_id=stage_id,
            id_kind="minimize",
            constraints=constraints,
        )

    def add_eigenmodes(
        self,
        *,
        stage_id: str | None = None,
        method: str | None = None,
        basis: BlochBasis | None = None,
        count: int = 10,
        target: str = "lowest",
        target_frequency: float | None = None,
        frequency_min: float | None = None,
        frequency_max: float | None = None,
        operator: str = "linearized_llg",
        include_demag: bool | None = None,
        equilibrium_source: str = "relax",
        equilibrium_artifact: str | None = None,
        normalization: str = "unit_l2",
        damping_policy: str = "ignore",
        k_vector: tuple[float, float, float] | None = None,
        k_sampling: object | None = None,
        bias_field_sweep: BiasFieldSweep | None = None,
        mode_tracking: ModeTracking | ParametricModeTracking | None = None,
        bc: str | dict[str, object] = "free",
        magnetostatic_bc: str = "open",
        solver_rtol: float | None = None,
        solver_max_outer_iterations: int | None = None,
        solver_max_linear_iterations: int | None = None,
        equilibrium_acceptance: str = "certified",
        include_mechanics: bool | None = None,
        equilibrium_mechanics: EquilibriumMechanicalState | None = None,
        mechanical_damping_policy: str | None = None,
    ) -> "StudyStagesBuilder":
        return self.add_stage(
            eigenmodes_stage(
                method=method,
                basis=basis,
                count=count,
                target=target,
                target_frequency=target_frequency,
                frequency_min=frequency_min,
                frequency_max=frequency_max,
                operator=operator,
                include_demag=include_demag,
                equilibrium_source=equilibrium_source,
                equilibrium_artifact=equilibrium_artifact,
                normalization=normalization,
                damping_policy=damping_policy,
                k_vector=k_vector,
                k_sampling=k_sampling,
                bias_field_sweep=bias_field_sweep,
                mode_tracking=mode_tracking,
                bc=bc,
                magnetostatic_bc=magnetostatic_bc,
                solver_rtol=solver_rtol,
                solver_max_outer_iterations=solver_max_outer_iterations,
                solver_max_linear_iterations=solver_max_linear_iterations,
                equilibrium_acceptance=equilibrium_acceptance,
                include_mechanics=include_mechanics,
                equilibrium_mechanics=equilibrium_mechanics,
                mechanical_damping_policy=mechanical_damping_policy,
            ),
            stage_id=stage_id,
            id_kind="eigenmodes",
        )

    @_not_in_live_mode("declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly")
    def add_nonlinear_dispersion(
        self,
        *,
        stage_id: str | None = None,
        seed_angle_rad: Annotated[
            float,
            ParamMeta(unit="rad", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        frequency_seed_rad_s: Annotated[
            float,
            ParamMeta(unit="rad/s", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        action_target_j_s: Annotated[
            float | None,
            ParamMeta(unit="J*s", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = None,
        harmonics: Annotated[int, ParamMeta(unit="1", min=1.0, control="integer")] = 8,
        phase_samples: Annotated[
            int | None,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = None,
        validation_samples: Annotated[
            int | None,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = None,
        output_phase_count: Annotated[
            int,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = 64,
        llg_residual_rtol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = 1e-8,
        waveguide: Annotated[
            WaveguideOrbit | Mapping[str, object] | None,
            ParamMeta(control="expression"),
        ] = None,
    ) -> "StudyStagesBuilder":
        """Add a conservative nonlinear periodic-orbit stage.

        ``seed_angle_rad`` is the finite initial cone angle around the scene's
        magnetization direction. ``frequency_seed_rad_s`` is the positive angular-
        frequency seed. Optional phase counts control projection and independent
        validation sampling. ``action_target_j_s`` is the total action target for
        full 3D HBM; when ``waveguide`` is supplied, set its per-length
        ``action_target_j_s_per_m`` field instead.
        """
        return self.add_stage(
            NonlinearDispersionStageSpec(
                seed_angle_rad=seed_angle_rad,
                frequency_seed_rad_s=frequency_seed_rad_s,
                action_target_j_s=action_target_j_s,
                harmonics=harmonics,
                phase_samples=phase_samples,
                validation_samples=validation_samples,
                output_phase_count=output_phase_count,
                llg_residual_rtol=llg_residual_rtol,
                waveguide=waveguide,
            ),
            stage_id=stage_id,
            id_kind="nonlinear_dispersion",
        )

    @_not_in_live_mode("declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly")
    def add_nonlinear_frequency_response(
        self,
        *,
        stage_id: str | None = None,
        method: Annotated[Literal["hbm_s2"], ParamMeta(control="select")] = "hbm_s2",
        frequency_start_hz: Annotated[
            float,
            ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        frequency_stop_hz: Annotated[
            float,
            ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        excitation_field_a_per_m: Annotated[
            tuple[float, float, float], ParamMeta(unit="A/m", control="expression")
        ],
        excitation_quadrature_field_a_per_m: Annotated[
            tuple[float, float, float] | None,
            ParamMeta(unit="A/m", control="expression"),
        ] = None,
        excitation_phase_rad: Annotated[
            float, ParamMeta(unit="rad", control="scientific_number")
        ] = 0.0,
        continuation: Annotated[
            PalcContinuationPolicy | Mapping[str, object] | None,
            ParamMeta(control="expression"),
        ] = None,
        harmonics: Annotated[int, ParamMeta(unit="1", min=1.0, control="integer")] = 5,
        phase_samples: Annotated[
            int | None,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = None,
        validation_samples: Annotated[
            int | None,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = None,
        output_phase_count: Annotated[
            int,
            ParamMeta(unit="1", min=1.0, control="integer"),
        ] = 64,
        llg_residual_rtol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = 1e-8,
    ) -> "StudyStagesBuilder":
        """Add a forced nonlinear periodic-response stage.

        The cosine and quadrature vectors define the driven field
        ``h_cos*cos(2*pi*f*t + phase) + h_sin*sin(2*pi*f*t + phase)``.
        The scene magnetization, including a state handed off by a preceding
        stage, supplies the solver's initial reference state.
        """
        if method != "hbm_s2":
            raise ValueError(
                "nonlinear frequency response currently requires method='hbm_s2'"
            )
        return self.add_stage(
            NonlinearFrequencyResponseStageSpec(
                frequency_start_hz=frequency_start_hz,
                frequency_stop_hz=frequency_stop_hz,
                excitation_field_a_per_m=excitation_field_a_per_m,
                excitation_quadrature_field_a_per_m=excitation_quadrature_field_a_per_m,
                excitation_phase_rad=excitation_phase_rad,
                continuation=continuation,
                harmonics=harmonics,
                phase_samples=phase_samples,
                validation_samples=validation_samples,
                output_phase_count=output_phase_count,
                llg_residual_rtol=llg_residual_rtol,
            ),
            stage_id=stage_id,
            id_kind="nonlinear_frequency_response",
        )

    @_not_in_live_mode("declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly")
    def add_nonlinear_auto_oscillator(
        self,
        *,
        stage_id: str | None = None,
        seed_angle_rad: Annotated[
            float,
            ParamMeta(unit="rad", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        frequency_seed_rad_s: Annotated[
            float,
            ParamMeta(unit="rad/s", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        current_density_a_per_m2: Annotated[
            float, ParamMeta(unit="A/m^2", control="scientific_number")
        ],
        power_balance_rtol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = 1e-6,
        second_current_density_a_per_m2: Annotated[
            float | None, ParamMeta(unit="A/m^2", control="scientific_number")
        ] = None,
        second_seed_angle_rad: Annotated[
            float | None,
            ParamMeta(unit="rad", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = None,
        second_frequency_seed_rad_s: Annotated[
            float | None,
            ParamMeta(unit="rad/s", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = None,
        continuation: Annotated[
            PalcContinuationPolicy | Mapping[str, object] | None,
            ParamMeta(control="expression"),
        ] = None,
        harmonics: Annotated[int, ParamMeta(unit="1", min=1.0, control="integer")] = 8,
        phase_samples: Annotated[
            int | None, ParamMeta(unit="1", min=1.0, control="integer")
        ] = None,
        validation_samples: Annotated[
            int | None, ParamMeta(unit="1", min=1.0, control="integer")
        ] = None,
        output_phase_count: Annotated[
            int, ParamMeta(unit="1", min=1.0, control="integer")
        ] = 64,
        llg_residual_rtol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number"),
        ] = 1e-8,
    ) -> "StudyStagesBuilder":
        """Add a current-driven autonomous limit-cycle stage.

        The seed angle and angular frequency initialize the first orbit solve;
        angular frequency is an unknown, not a continuation target. Omitting all
        four second-anchor/PALC fields requests one point. Supplying all four
        requests two anchors followed by exactly ``continuation.max_steps``
        accepted PALC corrections.
        """
        return self.add_stage(
            NonlinearAutoOscillatorStageSpec(
                seed_angle_rad=seed_angle_rad,
                frequency_seed_rad_s=frequency_seed_rad_s,
                current_density_a_per_m2=current_density_a_per_m2,
                power_balance_rtol=power_balance_rtol,
                second_current_density_a_per_m2=second_current_density_a_per_m2,
                second_seed_angle_rad=second_seed_angle_rad,
                second_frequency_seed_rad_s=second_frequency_seed_rad_s,
                continuation=continuation,
                harmonics=harmonics,
                phase_samples=phase_samples,
                validation_samples=validation_samples,
                output_phase_count=output_phase_count,
                llg_residual_rtol=llg_residual_rtol,
            ),
            stage_id=stage_id,
            id_kind="nonlinear_auto_oscillator",
        )

    @_not_in_live_mode("declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly")
    def add_floquet_stability(
        self,
        *,
        orbit_stage_id: Annotated[str, ParamMeta(control="select")],
        stage_id: str | None = None,
        arc_step_selector: Annotated[
            Literal["last", "all"] | Sequence[int],
            ParamMeta(unit="1", control="expression"),
        ] = "last",
        modulation_q_grid: Annotated[
            Sequence[Sequence[float]],
            ParamMeta(unit="rad/m", control="expression"),
        ] = ((0.0, 0.0, 0.0),),
        hill_harmonics: Annotated[
            int | None,
            ParamMeta(unit="1", min=1.0, max=31.0, control="integer"),
        ] = None,
        num_exponents: Annotated[
            int,
            ParamMeta(unit="1", min=1.0, max=256.0, control="integer"),
        ] = 12,
        goldstone_multiplier_tol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, max=1e-2, control="scientific_number"),
        ] = 1e-6,
    ) -> "StudyStagesBuilder":
        """Add Floquet stability analysis for an earlier nonlinear orbit stage.

        ``orbit_stage_id`` must name an earlier conservative 2A, forced 2B, or
        autonomous 2C periodic-orbit stage in this study. A 2C source supports
        one Q=0 sector only. ``arc_step_selector`` chooses saved continuation
        points and ``modulation_q_grid`` lists rad/m sectors.
        An omitted Hill order covers the orbit harmonics and uses order five
        when the saved phases resolve it and the orbit order permits it.
        """
        normalized_orbit_stage_id = require_non_empty(orbit_stage_id, "orbit_stage_id")
        orbit_stage = next(
            (
                stage
                for stage in _visible_authored_stages()
                if stage.stage_id == normalized_orbit_stage_id
            ),
            None,
        )
        if orbit_stage is None:
            raise ValueError(
                "orbit_stage_id must reference a previously authored stage in this study"
            )
        if not isinstance(
            orbit_stage.problem.study,
            (NonlinearAutoOscillator, NonlinearDispersion, NonlinearFrequencyResponse),
        ):
            raise ValueError(
                "orbit_stage_id must reference a nonlinear periodic-orbit stage (Tier 2A, 2B, or 2C)"
            )
        orbit_study = orbit_stage.problem.study
        orbit_method = (
            "tw_bloch_s2"
            if isinstance(orbit_study, NonlinearDispersion) and orbit_study.waveguide is not None
            else "hbm_s2"
        )
        q_grid = _normalize_floquet_modulation_q_grid(modulation_q_grid)
        has_nonzero_q = any(value != 0.0 for vector in q_grid for value in vector)
        is_driven_hbm_source = isinstance(orbit_study, NonlinearFrequencyResponse)
        if isinstance(orbit_study, NonlinearAutoOscillator):
            if has_nonzero_q or len(q_grid) != 1:
                raise ValueError("auto-oscillator Floquet requires exactly one Q=0 sector")
            arc_step_selector = _normalize_floquet_arc_step_selector(arc_step_selector)
            if not isinstance(arc_step_selector, str):
                continuation = orbit_study.continuation
                assert continuation is None or isinstance(continuation, PalcContinuationPolicy)
                point_count = 1 if continuation is None else 2 + continuation.max_steps
                if arc_step_selector[-1] >= point_count:
                    raise ValueError(
                        f"arc_step_selector index {arc_step_selector[-1]} is "
                        f"outside the source point range 0..{point_count}"
                    )
        if has_nonzero_q and orbit_method != "tw_bloch_s2" and not is_driven_hbm_source:
            raise ValueError(
                "nonzero modulation_q_grid requires a tw_bloch_s2 or driven hbm_s2 source orbit"
            )
        if orbit_method == "hbm_s2" and not is_driven_hbm_source and len(q_grid) != 1:
            raise ValueError("conservative HBM Floquet requires a single Q=0 sector")
        if orbit_method == "tw_bloch_s2":
            assert isinstance(orbit_study, NonlinearDispersion)
            assert isinstance(orbit_study.waveguide, Mapping)
            _validate_floquet_waveguide_q_grid(q_grid, orbit_study.waveguide)
        saved_phases = orbit_study.output_phase_count
        if hill_harmonics is None:
            hill_harmonics = min(max(5, orbit_study.harmonics), (saved_phases - 1) // 2)
        else:
            hill_harmonics = parse_integer(hill_harmonics, "hill_harmonics", minimum=1)
            assert hill_harmonics is not None
        if hill_harmonics < orbit_study.harmonics:
            raise ValueError("hill_harmonics must cover the source orbit harmonics")
        if not 2 * hill_harmonics + 1 <= saved_phases <= 128:
            raise ValueError(
                "Floquet source output_phase_count must be between 2*hill_harmonics+1 and 128"
            )
        return self.add_stage(
            FloquetStabilityStageSpec(
                orbit_stage_id=normalized_orbit_stage_id,
                orbit_method=orbit_method,
                arc_step_selector=arc_step_selector,
                modulation_q_grid=q_grid,
                hill_harmonics=hill_harmonics,
                num_exponents=num_exponents,
                goldstone_multiplier_tol=goldstone_multiplier_tol,
            ),
            stage_id=stage_id,
            id_kind="floquet_stability",
        )

    @_not_in_live_mode("declared stages belong to `fullmag script.py`; in live mode call fm.relax()/fm.run() directly")
    def add_dispersive_nep(
        self,
        *,
        frequency_min_hz: Annotated[
            float,
            ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        frequency_max_hz: Annotated[
            float,
            ParamMeta(unit="Hz", min=0.0, exclusive_min=True, control="scientific_number"),
        ],
        stage_id: str | None = None,
        equilibrium_source: Annotated[
            Literal["provided", "relax"],
            ParamMeta(control="select"),
        ] = "relax",
        k_vector: Annotated[
            Sequence[float], ParamMeta(unit="rad/m", control="expression")
        ] = (0.0, 0.0, 0.0),
        provider: Annotated[
            Literal["finite_elastic_slab"], ParamMeta(control="select")
        ] = "finite_elastic_slab",
        engine: Annotated[
            Literal["auto", "slepc_real_eps_rational"], ParamMeta(control="select")
        ] = "auto",
        max_candidates: Annotated[
            int,
            ParamMeta(unit="1", min=1.0, max=256.0, control="integer"),
        ] = 24,
        backward_error_tol: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, max=1e-3, control="scientific_number"),
        ] = 1e-8,
        min_magnetic_participation: Annotated[
            float,
            ParamMeta(unit="1", min=0.0, exclusive_min=True, max=1.0, control="scientific_number"),
        ] = 1e-8,
        equilibrium_mechanics: Annotated[
            EquilibriumMechanicalState | None,
            ParamMeta(control="expression"),
        ] = None,
    ) -> "StudyStagesBuilder":
        """Add the finite-elastic-slab dispersive NEP over a positive Hz window.

        The problem's magnetoelastic modules, mechanical boundary conditions,
        dynamics and initial state supply the physical model. With
        ``equilibrium_source='relax'``, author a preceding completed Relax
        stage; a provided state is checked for static magnetic equilibrium.
        """
        if equilibrium_mechanics is not None and not isinstance(
            equilibrium_mechanics, EquilibriumMechanicalState
        ):
            raise TypeError("equilibrium_mechanics must be an EquilibriumMechanicalState or None")
        if equilibrium_source == "provided" and (
            equilibrium_mechanics is None or equilibrium_mechanics.u0_sha256 is None
        ):
            raise ValueError(
                "equilibrium_mechanics.u0_sha256 is required when equilibrium_source='provided'"
            )
        if equilibrium_source == "relax" and equilibrium_mechanics is not None:
            raise ValueError("equilibrium_mechanics is only valid with equilibrium_source='provided'")
        if equilibrium_source == "relax" and not any(
            isinstance(stage.problem.study, Relaxation)
            for stage in _visible_authored_stages()
        ):
            raise ValueError(
                "equilibrium_source='relax' requires a previously authored relaxation stage in this study"
            )
        return self.add_stage(
            DispersiveNepStageSpec(
                frequency_min_hz=frequency_min_hz,
                frequency_max_hz=frequency_max_hz,
                equilibrium_source=equilibrium_source,
                k_vector=k_vector,
                provider=provider,
                engine=engine,
                max_candidates=max_candidates,
                backward_error_tol=backward_error_tol,
                min_magnetic_participation=min_magnetic_participation,
                equilibrium_mechanics=equilibrium_mechanics,
            ),
            stage_id=stage_id,
            id_kind="dispersive_nep",
        )

    def add_frequency_response(
        self,
        *,
        frequencies_hz: Sequence[float],
        stage_id: str | None = None,
        excitation_field_au_per_m: tuple[float, float, float] | None = None,
        excitation_phase_rad: float = 0.0,
        excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None,
        excitation_field_t: tuple[float, float, float] | None = None,
        observable: str | None = None,
        include_demag: bool | None = None,
        equilibrium_source: str = "provided",
        equilibrium_artifact: str | None = None,
        normalization: str = "unit_l2",
        damping_policy: str = "include",
        k_vector: tuple[float, float, float] | None = None,
        k_sampling: object | None = None,
        bc: str | dict[str, object] = "free",
        magnetostatic_bc: str = "open",
        solver_method: str | None = None,
        solver_preconditioner: str | None = None,
        solver_preconditioner_workspace_bytes: int | None = None,
        solver_rtol: float | None = None,
        solver_max_iterations: int | None = None,
        solver_restart_iterations: int | None = None,
        MAX_ITERATIONS: int | None = None,
        include_mechanics: bool | None = None,
        equilibrium_mechanics: EquilibriumMechanicalState | None = None,
        mechanical_damping_policy: str | None = None,
    ) -> "StudyStagesBuilder":
        return self.add_stage(
            frequency_response_stage(
                frequencies_hz=frequencies_hz,
                excitation_field_au_per_m=excitation_field_au_per_m,
                excitation_phase_rad=excitation_phase_rad,
                excitation_spatial_profile=excitation_spatial_profile,
                excitation_field_t=excitation_field_t,
                observable=observable,
                include_demag=include_demag,
                equilibrium_source=equilibrium_source,
                equilibrium_artifact=equilibrium_artifact,
                normalization=normalization,
                damping_policy=damping_policy,
                k_vector=k_vector,
                k_sampling=k_sampling,
                bc=bc,
                magnetostatic_bc=magnetostatic_bc,
                solver_method=solver_method,
                solver_preconditioner=solver_preconditioner,
                solver_preconditioner_workspace_bytes=solver_preconditioner_workspace_bytes,
                solver_rtol=solver_rtol,
                solver_max_iterations=solver_max_iterations,
                solver_restart_iterations=solver_restart_iterations,
                MAX_ITERATIONS=MAX_ITERATIONS,
                include_mechanics=include_mechanics,
                equilibrium_mechanics=equilibrium_mechanics,
                mechanical_damping_policy=mechanical_damping_policy,
            ),
            **(
                {"stage_id": stage_id}
                if stage_id is not None
                else {}
            ),
        )

    def add_frequency_response_stage(self, **kwargs: object) -> "StudyStagesBuilder":
        return self.add_frequency_response(**kwargs)

    def add_save_state(
        self,
        *,
        artifact_name: str = "state_snapshot",
        format: str | None = None,
        dataset: str | None = None,
    ) -> "StudyStagesBuilder":
        return self.add_stage(
            save_state_stage(
                artifact_name=artifact_name,
                format=format,
                dataset=dataset,
            )
        )

    def add_load_state(
        self,
        *,
        artifact_name: str | None = None,
        state_path: str | Path | None = None,
        format: str | None = None,
        dataset: str | None = None,
        sample_index: int | None = None,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Restore magnetization from one named stage artifact or explicit path."""
        if (artifact_name is None) == (state_path is None):
            raise ValueError(
                "add_load_state() requires exactly one of artifact_name or state_path"
            )
        normalized_artifact = (
            require_non_empty(artifact_name, "artifact_name")
            if artifact_name is not None
            else None
        )
        normalized_path = str(state_path) if state_path is not None else None
        if normalized_path is not None and not normalized_path.strip():
            raise ValueError("state_path must be non-empty")
        if sample_index is not None and (
            isinstance(sample_index, bool) or not isinstance(sample_index, int)
        ):
            raise TypeError("sample_index must be an int or None")
        self._append_configuration_action(
            problem=_build_problem(),
            entrypoint_kind="flat_load_state",
            stage_id=self._allocate_stage_id("load-state", stage_id),
            action={
                "kind": "load_state",
                "artifact_name": normalized_artifact,
                "state_path": normalized_path,
                "format": str(format) if format is not None else None,
                "dataset": str(dataset) if dataset is not None else None,
                "sample_index": sample_index,
            },
        )
        return self

    def set_transport_current(
        self,
        *,
        module_id: str,
        terminal_outward_current_density_Apm2: Mapping[str, float],
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Set every normal-current electrode of one solved-current module."""
        normalized_module_id = require_non_empty(module_id, "module_id")
        if not isinstance(terminal_outward_current_density_Apm2, Mapping):
            raise TypeError(
                "terminal_outward_current_density_Apm2 must be a boundary-id mapping"
            )
        values: dict[str, float] = {}
        for boundary_id, value in terminal_outward_current_density_Apm2.items():
            if not isinstance(boundary_id, str) or not boundary_id.strip():
                raise ValueError("transport-current boundary ids must be non-empty strings")
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise TypeError(
                    "transport-current density values must be real numbers in A/m^2"
                )
            normalized_value = float(value)
            if not math.isfinite(normalized_value):
                raise ValueError("transport-current density values must be finite")
            values[boundary_id] = normalized_value
        if not values:
            raise ValueError(
                "terminal_outward_current_density_Apm2 must not be empty"
            )

        matching = [
            (index, module)
            for index, module in enumerate(_state._current_modules)
            if isinstance(module, CurrentTransport) and module.name == normalized_module_id
        ]
        if len(matching) != 1:
            raise ValueError(
                f"transport module id '{normalized_module_id}' must identify exactly one CurrentTransport"
            )
        module_index, module = matching[0]
        electrode_ids = {
            boundary.id
            for boundary in module.boundaries
            if isinstance(boundary, NormalCurrentElectrode)
        }
        supplied_ids = set(values)
        if supplied_ids != electrode_ids:
            missing = sorted(electrode_ids - supplied_ids)
            unexpected = sorted(supplied_ids - electrode_ids)
            raise ValueError(
                "terminal_outward_current_density_Apm2 must cover exactly the module's "
                f"normal-current electrodes; missing={missing}, unexpected={unexpected}"
            )

        problem_before_action = _build_problem()
        boundaries = tuple(
            NormalCurrentElectrode(
                boundary.id,
                boundary.surfaces,
                outward_current_density_Apm2=values[boundary.id],
            )
            if isinstance(boundary, NormalCurrentElectrode)
            else boundary
            for boundary in module.boundaries
        )
        _state._current_modules[module_index] = replace(module, boundaries=boundaries)
        self._append_configuration_action(
            problem=problem_before_action,
            entrypoint_kind="flat_set_transport_current",
            stage_id=self._allocate_stage_id("set-transport-current", stage_id),
            action={
                "kind": "set_transport_current",
                "module_id": normalized_module_id,
                "terminal_outward_current_density_Apm2": values,
            },
        )
        return self

    def set_spin_torque_enabled(
        self,
        *,
        module_id: str,
        enabled: bool,
        stage_id: str | None = None,
    ) -> "StudyStagesBuilder":
        """Enable or disable one existing spin-torque module for later stages."""
        normalized_module_id = require_non_empty(module_id, "module_id")
        if not isinstance(enabled, bool):
            raise TypeError("enabled must be a bool")
        matching = []
        for module in _state._spin_torques:
            payload = module.to_ir_module()
            candidate_id = payload.get("id") or payload.get("name")
            if candidate_id == normalized_module_id:
                matching.append(module)
        if len(matching) != 1:
            raise ValueError(
                f"spin torque module id '{normalized_module_id}' must identify exactly one module"
            )
        self._append_configuration_action(
            problem=_build_problem(),
            entrypoint_kind="flat_set_spin_torque_enabled",
            stage_id=self._allocate_stage_id("set-spin-torque-enabled", stage_id),
            action={
                "kind": "set_spin_torque_enabled",
                "module_id": normalized_module_id,
                "enabled": enabled,
            },
        )
        _state._spin_torque_activation[normalized_module_id] = enabled
        return self

    def change_device(self, device: str) -> "StudyStagesBuilder":
        if "execution_profile" in _state._extra_runtime_metadata:
            raise ValueError(
                "execution_profile_change_device_stage_conflict: use per-step profile "
                "references in StudyPlan instead of change_device stages"
            )
        normalized = _normalize_stage_device(device)
        _commit_pipeline_stage(
            CapturedStage(
                problem=_build_problem(),
                entrypoint_kind="flat_change_device",
                default_until_seconds=None,
                action={
                    "kind": "change_device",
                    "device": normalized,
                },
            )
        )
        if _state._interactive:
            _state._wait_for_solve = True
        return self

    def add_hysteresis_sweep(
        self,
        *,
        stage_id: str | None = None,
        field_min_mT: float | Literal["auto"] | None = None,
        field_max_mT: float | Literal["auto"] | None = None,
        field_step_mT: float | Literal["auto"] | None = None,
        field_values_mT: Sequence[float] | None = None,
        direction: tuple[float, float, float] | None = None,
        orientation: FieldOrientation | None = None,
        measurement_axis: str | MeasurementAxis = "field_axis",
        angular_family: HysteresisAngularFamily | None = None,
        initial_protocol: str = "positive_saturation",
        initial_state_ref: str | None = None,
        saturation: SaturationProbe | None = None,
        branch_mode: str = "major_loop",
        settle_pipeline: SettlePipeline | SettleTree | None = None,
        storage: HysteresisStorage | None = None,
        field_schedule: PiecewiseFieldSchedule | None = None,
        schedule_refinements: Sequence[FieldWindow] | None = None,
        adaptive_refinement: AdaptiveRefinement | None = None,
        auto_field_schedule: AutoFieldSchedule | None = None,
        minor_loops: Sequence[MinorLoop] | None = None,
        record_electrical: bool = False,
        per_layer_magnetization: bool = False,
        dc_bias_current: float = 0.0,
        circuit_id: str | None = None,
        bias_field_mT: tuple[float, float, float] | None = None,
        supervisor: str | HysteresisSupervisor | None = None,
    ) -> "StudyStagesBuilder":
        """Add a canonical hysteresis sweep stage.

        The stage applies ``H_i = H_bias + h_i u_H`` at every point. Any earlier
        ``study.b_ext(...)`` is ignored during the sweep itself (remaining active
        for preceding and following non-hysteresis stages); pass
        ``bias_field_mT=(bx, by, bz)`` in mT to apply an explicit constant offset.
        Pass ``field_min_mT="auto"``, ``field_max_mT="auto"``,
        ``field_step_mT="auto"``, or ``auto_field_schedule=fm.AutoFieldSchedule(...)``
        to estimate bounds and step from model physics and optional runtime
        saturation bracketing. Pass ``supervisor="off" | "conservative" | "auto" |
        "pbc_realistic"`` or ``fm.HysteresisSupervisor(...)`` to enable online
        verification, adaptive field stepping, rollback, and saddle-point escape.
        Solver settings configured via ``study.solver(...)`` before this stage
        are inherited for damped LLG / dynamics settle steps.
        """
        from fullmag.model.study import Hysteresis
        s = _state
        # The loop itself is the stage result; fields need an explicit request.
        outputs = list(s._outputs)
        resolved_circuit_id = circuit_id
        if resolved_circuit_id is None and (record_electrical or dc_bias_current != 0.0):
            if len(s._external_circuits) == 1:
                resolved_circuit_id = s._external_circuits[0].id
        stage = Hysteresis(
            outputs=outputs,
            field_min_mT=field_min_mT,
            field_max_mT=field_max_mT,
            field_step_mT=field_step_mT,
            field_values_mT=field_values_mT,
            direction=direction,
            orientation=orientation,
            measurement_axis=measurement_axis,
            angular_family=angular_family,
            initial_protocol=initial_protocol,
            initial_state_ref=initial_state_ref,
            saturation=saturation,
            branch_mode=branch_mode,
            settle_pipeline=settle_pipeline,
            storage=storage,
            field_schedule=field_schedule,
            schedule_refinements=schedule_refinements,
            adaptive_refinement=adaptive_refinement,
            auto_field_schedule=auto_field_schedule,
            minor_loops=minor_loops,
            record_electrical=record_electrical,
            per_layer_magnetization=per_layer_magnetization,
            dc_bias_current=dc_bias_current,
            circuit_id=resolved_circuit_id,
            bias_field_mT=bias_field_mT,
            supervisor=supervisor,
            _table_autosave=s._table_autosave,
        )
        return self.add_stage(stage, stage_id=stage_id)

    def add_iv_sweep(
        self,
        *,
        stage_id: str | None = None,
        mode: str = "voltage",
        schedule: Sequence[float],
        circuit_id: str | None = None,
        settle_policy: str = "damped_llg_steady_state",
        stop_on_breakdown_ratio: float = 1.0,
        record_per_layer_magnetization: bool = True,
    ) -> "StudyStagesBuilder":
        """Add an MTJ I(V) / R(I) quasistatic bias sweep stage."""
        from fullmag.model.study import IvSweep

        s = _state
        resolved_cid = circuit_id
        if resolved_cid is None and len(s._external_circuits) == 1:
            resolved_cid = s._external_circuits[0].id
        stage = IvSweep(
            mode=mode,
            schedule=schedule,
            circuit_id=resolved_cid,
            settle_policy=settle_policy,
            stop_on_breakdown_ratio=stop_on_breakdown_ratio,
            record_per_layer_magnetization=record_per_layer_magnetization,
            outputs=tuple(s._outputs),
            _table_autosave=s._table_autosave,
        )
        return self.add_stage(stage, stage_id=stage_id)

    def add_bias_current_sweep(
        self,
        *,
        stage_id: str | None = None,
        currents_a: Sequence[float],
        circuit_id: str | None = None,
        transient_discard_s: float = 5.0e-9,
        window_duration_s: float = 10.0e-9,
        record_psd: bool = True,
        record_vortex_core: bool = True,
    ) -> "StudyStagesBuilder":
        """Add an MTJ DC bias-current sweep stage."""
        from fullmag.model.study import BiasCurrentSweep

        s = _state
        resolved_cid = circuit_id
        if resolved_cid is None and len(s._external_circuits) == 1:
            resolved_cid = s._external_circuits[0].id
        stage = BiasCurrentSweep(
            currents_a=currents_a,
            transient_discard_s=transient_discard_s,
            window_duration_s=window_duration_s,
            circuit_id=resolved_cid,
            record_psd=record_psd,
            record_vortex_core=record_vortex_core,
            outputs=tuple(s._outputs),
            _table_autosave=s._table_autosave,
        )
        return self.add_stage(stage, stage_id=stage_id)

    def add_rf_frequency_sweep(
        self,
        *,
        stage_id: str | None = None,
        frequencies_hz: Sequence[float],
        rf_power_dbm: float | Sequence[float] = -20.0,
        circuit_id: str | None = None,
        field_vector_T: tuple[float, float, float] | None = None,
        field_schedule_t: Sequence[tuple[float, float, float]] | None = None,
        dc_bias_current: float = 0.0,
        transient_cycles: int = 10,
        average_cycles: int = 10,
        lockin_demodulation: bool = True,
        record_spatial_fft_snapshots: bool = False,
    ) -> "StudyStagesBuilder":
        """Add an MTJ time-domain RF spin-diode frequency sweep stage."""
        from fullmag.model.study import RfFrequencySweep

        s = _state
        resolved_cid = circuit_id
        if resolved_cid is None and len(s._external_circuits) == 1:
            resolved_cid = s._external_circuits[0].id
        stage = RfFrequencySweep(
            frequencies_hz=frequencies_hz,
            rf_power_dbm=rf_power_dbm,
            circuit_id=resolved_cid,
            field_vector_T=field_vector_T,
            field_schedule_t=field_schedule_t,
            dc_bias_current=dc_bias_current,
            transient_cycles=transient_cycles,
            average_cycles=average_cycles,
            lockin_demodulation=lockin_demodulation,
            record_spatial_fft_snapshots=record_spatial_fft_snapshots,
            outputs=tuple(s._outputs),
            _table_autosave=s._table_autosave,
        )
        return self.add_stage(stage, stage_id=stage_id)

    def add_hysteresis_branch(
        self,
        *,
        field_values_t: Sequence[float],
        timestep: float | AdaptiveTimestep,
        direction: Sequence[float] = (0.0, 0.0, 1.0),
        settle: RelaxStop | None = None,
        save_state: bool = False,
    ) -> "StudyStagesBuilder":
        """Add a branch sweep with an explicit fixed or adaptive settle policy."""
        values = [float(value) for value in field_values_t]
        if not values:
            raise ValueError("field_values_t must not be empty")

        axis = as_vector3(direction, "direction")
        axis_norm = math.sqrt(axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2])
        if axis_norm <= 0.0:
            raise ValueError("direction must not be the zero vector")
        direction_unit = (
            axis[0] / axis_norm,
            axis[1] / axis_norm,
            axis[2] / axis_norm,
        )

        settle_stop = settle if settle is not None else RelaxStop()
        previous_b_ext = _state._b_ext
        try:
            for point_index, magnitude_t in enumerate(values):
                b_ext(
                    magnitude_t * direction_unit[0],
                    magnitude_t * direction_unit[1],
                    magnitude_t * direction_unit[2],
                )
                if isinstance(timestep, AdaptiveTimestep):
                    self.add_relax(
                        algorithm="llg_overdamped",
                        adaptive_timestep=timestep,
                        stop=settle_stop,
                    )
                else:
                    self.add_relax(
                        algorithm="llg_overdamped",
                        dt=timestep,
                        stop=settle_stop,
                    )
                if save_state:
                    self.add_save_state(
                        artifact_name=f"hysteresis_branch_point_{point_index + 1:03d}"
                    )
        finally:
            _state._b_ext = previous_b_ext
        return self


def _configure_study_universe(
    *,
    mode: str | None = None,
    size: Sequence[float] | None = None,
    center: Sequence[float] | None = None,
    padding: Sequence[float] | None = None,
    airbox_hmax: float | None = None,
    airbox_hmin: float | None = None,
    airbox_growth_rate: float | None = None,
    airbox_grading: str | None = None,
    airbox_curvature_factor: float | None = None,
    airbox_narrow_region_resolution: float | None = None,
) -> StudyUniverseConfig:
    current = _state._study_universe or StudyUniverseConfig()
    universe = StudyUniverseConfig(
        mode=current.mode if mode is None else mode,
        size=current.size if size is None else as_vector3(size, "size"),
        center=current.center if center is None else as_vector3(center, "center"),
        padding=current.padding if padding is None else as_vector3(padding, "padding"),
        airbox_hmax=current.airbox_hmax if airbox_hmax is None else float(airbox_hmax),
        airbox_hmin=current.airbox_hmin if airbox_hmin is None else float(airbox_hmin),
        airbox_growth_rate=(
            current.airbox_growth_rate
            if airbox_growth_rate is None
            else float(airbox_growth_rate)
        ),
        airbox_grading=current.airbox_grading if airbox_grading is None else str(airbox_grading),
        airbox_curvature_factor=(
            current.airbox_curvature_factor
            if airbox_curvature_factor is None
            else float(airbox_curvature_factor)
        ),
        airbox_narrow_region_resolution=(
            current.airbox_narrow_region_resolution
            if airbox_narrow_region_resolution is None
            else float(airbox_narrow_region_resolution)
        ),
    )
    _state._study_universe = universe
    return universe


class StudyAirboxVisualizationHandle:
    """Viewport display hint for the airbox / universe domain.

    Accessed as ``study.airbox.visualization(...)``::

        study.airbox.visualization(show=True, mode="vectors")
    """

    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner

    def __call__(
        self,
        *,
        show: bool = True,
        mode: str | None = None,
        active_quantity_id: str | None = None,
        wireframe: bool | None = None,
        shaded: bool | None = None,
        bounds: bool | None = None,
        points: bool | None = None,
        opacity: float | None = None,
        geometry_scope: str | None = None,
        vector_density: int | None = None,
        vector_length_scale: float | None = None,
        vector_thickness: float | None = None,
        vector_alpha: float | None = None,
        vector_color_mode: str | None = None,
    ) -> "StudyBuilder":
        """Declare an initial viewport display hint for the airbox.

        Parameters
        ----------
        show:
            Whether the airbox should be visible when the session opens.
        mode:
            Display mode preset: ``"vectors"``, ``"surface"``, ``"wireframe"``,
            ``"surface+edges"``.  ``None`` leaves the control room at its own default.
        active_quantity_id:
            Per-airbox quantity.  ``None`` inherits the study/global quantity.
        wireframe:
            Wireframe layer on/off.
        shaded:
            Shaded surface layer on/off.
        bounds:
            Bounding-box frame on/off.
        points:
            Points layer on/off.
        opacity:
            Airbox opacity, 0–100 %.
        geometry_scope:
            Arrow/wireframe extent: ``"surface"`` or ``"full"``.
        vector_density:
            Vector glyph budget (every-N limit).
        vector_length_scale:
            Arrow length scale multiplier.
        vector_thickness:
            Arrow shaft thickness multiplier.
        vector_alpha:
            Arrow opacity, 0–1.
        vector_color_mode:
            Arrow coloring: ``"orientation"``, ``"x"``, ``"y"``, ``"z"``,
            ``"magnitude"``, ``"monochrome"``.
        """
        _VALID_GEOMETRY_SCOPE = {"surface", "full"}
        _VALID_VECTOR_COLOR_MODE = {"orientation", "x", "y", "z", "magnitude", "monochrome"}

        hint: dict[str, object] = {"show": bool(show)}
        if mode is not None:
            if not isinstance(mode, str) or not mode.strip():
                raise ValueError("visualization mode must be a non-empty string")
            hint["mode"] = mode
        if active_quantity_id is not None:
            if not isinstance(active_quantity_id, str):
                raise TypeError("active_quantity_id must be a string or None")
            if not active_quantity_id.strip():
                raise ValueError("active_quantity_id must not be empty")
            hint["active_quantity_id"] = active_quantity_id
        if wireframe is not None:
            hint["wireframe"] = bool(wireframe)
        if shaded is not None:
            hint["shaded"] = bool(shaded)
        if bounds is not None:
            hint["bounds"] = bool(bounds)
        if points is not None:
            hint["points"] = bool(points)
        if opacity is not None:
            opacity = float(opacity)
            if not 0.0 <= opacity <= 100.0:
                raise ValueError("opacity must be between 0 and 100")
            hint["opacity"] = opacity
        if geometry_scope is not None:
            if geometry_scope not in _VALID_GEOMETRY_SCOPE:
                raise ValueError(f"geometry_scope must be one of {sorted(_VALID_GEOMETRY_SCOPE)}")
            hint["geometry_scope"] = geometry_scope
        if vector_density is not None:
            vector_density = int(vector_density)
            if vector_density < 1:
                raise ValueError("vector_density must be a positive integer")
            hint["vector_density"] = vector_density
        if vector_length_scale is not None:
            hint["vector_length_scale"] = float(vector_length_scale)
        if vector_thickness is not None:
            hint["vector_thickness"] = float(vector_thickness)
        if vector_alpha is not None:
            hint["vector_alpha"] = float(vector_alpha)
        if vector_color_mode is not None:
            if vector_color_mode not in _VALID_VECTOR_COLOR_MODE:
                raise ValueError(
                    f"vector_color_mode must be one of {sorted(_VALID_VECTOR_COLOR_MODE)}"
                )
            hint["vector_color_mode"] = vector_color_mode
        _state._register_airbox_visualization_hint(hint)
        return self._owner


class StudyAirboxHandle:
    """Facade for airbox/universe configuration sub-handles.

    Accessed as ``study.airbox``::

        study.airbox.visualization(show=True, mode="vectors")
    """

    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner
        self.visualization = StudyAirboxVisualizationHandle(owner)
        self._owner_state = _state.current()

    def auto(
        self,
        enabled: bool,
        *,
        force: bool = False,
        field_atol: float | None = None,
        field_rtol: float | None = None,
        max_dofs: int | None = None,
    ) -> "StudyBuilder":
        """Request a FEM Poisson domain and local mesh sizes during preparation.

        field_atol is in A/m, field_rtol is dimensionless, and max_dofs
        is a positive bound on potential degrees of freedom. Force lets
        preparation choose new air size targets and grading.
        """
        if self._owner_state is not _state.current():
            raise RuntimeError("airbox handle belongs to a different authoring context")
        if type(enabled) is not bool:
            raise TypeError("study.airbox.auto(enabled) requires a bool")
        if type(force) is not bool:
            raise TypeError("study.airbox.auto force requires a bool")
        if force and not enabled:
            raise ValueError("study.airbox.auto force requires enabled=True")
        options: dict[str, float | int] = {"force": True} if force else {}
        for name, value in (("field_atol", field_atol), ("field_rtol", field_rtol)):
            if value is None:
                continue
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise TypeError(f"study.airbox.auto {name} must be a number")
            normalized = float(value)
            if not math.isfinite(normalized) or normalized < 0 or (name == "field_atol" and normalized == 0):
                raise ValueError(f"study.airbox.auto {name} is outside its finite tolerance range")
            options[name] = normalized
        if max_dofs is not None:
            if type(max_dofs) is not int or not 1 <= max_dofs <= 2**53 - 1:
                raise ValueError("study.airbox.auto max_dofs must be a positive safe integer")
            options["max_dofs"] = max_dofs
        if not enabled and options:
            raise ValueError("study.airbox.auto tolerances require enabled=True")
        _state._automatic_airbox = options if enabled else None
        return self._owner

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        raise ValueError(
            "study.airbox(...) is no longer part of the canonical API. "
            "Use study.universe(...) or study.universe.mesh(...) instead."
        )

    def load(
        self,
        path: str | Path,
        *,
        quantity: object,
        format: str = "auto",
        dataset: str | None = None,
        sample: int = -1,
        mode: str = "attach",
    ):
        from fullmag.init import load_field_state

        if mode not in {"auto", "attach"}:
            raise ValueError("airbox field states can only be loaded with mode='attach' or mode='auto'")
        quantity_id = _normalize_quantity_name(getattr(quantity, "name", quantity))
        state = load_field_state(path, format=format, dataset=dataset, sample=sample)
        if state.quantity_id != quantity_id:
            raise ValueError(
                f"field state contains quantity '{state.quantity_id}', expected '{quantity_id}'"
            )
        _state._loaded_field_states[("airbox", "airbox", quantity_id)] = state
        return state

    def save(
        self,
        path: str | Path,
        *,
        quantity: object,
        format: str = "auto",
        dataset: str | None = None,
        units: str | None = None,
    ) -> Path:
        from fullmag.init import FieldState, save_field_state

        quantity_id = _normalize_quantity_name(getattr(quantity, "name", quantity))
        value = _state._loaded_field_states.get(("airbox", "airbox", quantity_id))
        if value is None:
            raise ValueError(f"no field state is loaded for airbox quantity '{quantity_id}'")
        if not isinstance(value, FieldState):
            raise ValueError(f"airbox quantity '{quantity_id}' is not an explicit field state")
        return save_field_state(
            path,
            value,
            quantity=quantity_id,
            target_kind="airbox",
            target_id="airbox",
            units=units if units is not None else value.units,
            format=format,
            dataset=dataset,
        )


class StudyUniverseHandle:
    """Callable study-domain facade with a separate airbox/domain mesh scope."""

    _MESH_KWARGS = {
        "airbox_hmax",
        "airbox_hmin",
        "airbox_growth_rate",
        "airbox_grading",
        "maximum_element_size",
        "minimum_element_size",
    }

    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner

    def __call__(
        self,
        *,
        mode: str | None = None,
        size: Sequence[float] | None = None,
        center: Sequence[float] | None = None,
        padding: Sequence[float] | None = None,
        **mesh_kwargs: object,
    ) -> "StudyBuilder":
        invalid = sorted(key for key in mesh_kwargs if key in self._MESH_KWARGS)
        if invalid:
            joined = ", ".join(invalid)
            raise _mesh_api_migration_error(
                f"study.universe(..., {joined}=...)",
                "study.universe(...); study.universe.mesh(...)",
            )
        if mesh_kwargs:
            joined = ", ".join(sorted(mesh_kwargs))
            raise TypeError(f"study.universe() got unexpected keyword argument(s): {joined}")
        _configure_study_universe(mode=mode, size=size, center=center, padding=padding)
        return self._owner

    def mesh(
        self,
        *,
        cell_size: Sequence[float] | None = None,
        hmax: float | None = None,
        hmin: float | None = None,
        maximum_element_size: float | None = None,
        minimum_element_size: float | None = None,
        growth_rate: float | None = None,
        maximum_element_growth_rate: float | None = None,
        grading: str | None = None,
        curvature_factor: float | None = None,
        narrow_region_resolution: float | None = None,
    ) -> "StudyBuilder":
        resolved_hmax = maximum_element_size if maximum_element_size is not None else hmax
        resolved_hmin = minimum_element_size if minimum_element_size is not None else hmin
        resolved_growth_rate = (
            maximum_element_growth_rate
            if maximum_element_growth_rate is not None
            else growth_rate
        )
        if cell_size is not None and any(
            value is not None
            for value in (
                hmax,
                hmin,
                maximum_element_size,
                minimum_element_size,
                growth_rate,
                maximum_element_growth_rate,
                grading,
                curvature_factor,
                narrow_region_resolution,
            )
        ):
            raise ValueError(
                "cell_size cannot be combined with maximum_element_size, "
                "minimum_element_size, growth_rate, grading, curvature_factor, "
                "or narrow_region_resolution"
            )
        if cell_size is not None:
            vector = as_vector3(cell_size, "study.universe.mesh.cell_size")
            for index, component in enumerate(vector):
                require_positive(component, f"study.universe.mesh.cell_size[{index}]")
            _state._common_fdm_cell_size = vector
            return self._owner
        if _state._common_fdm_cell_size is not None:
            raise ValueError(
                "maximum_element_size and other FEM universe mesh controls cannot be "
                "combined with cell_size"
            )
        _validate_mesh_control_values(
            maximum_element_size=resolved_hmax,
            minimum_element_size=resolved_hmin,
            growth_rate=resolved_growth_rate,
            narrow_regions=None,
            context="study.universe.mesh",
        )
        _configure_study_universe(
            airbox_hmax=resolved_hmax,
            airbox_hmin=resolved_hmin,
            airbox_growth_rate=resolved_growth_rate,
            airbox_grading=grading,
            airbox_curvature_factor=curvature_factor,
            airbox_narrow_region_resolution=narrow_region_resolution,
        )
        return self._owner


class StudyObjectsMeshDefaultsHandle:
    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner

    def __call__(self, **kwargs: object) -> "StudyBuilder":
        _configure_object_mesh_defaults(**kwargs)
        return self._owner


class StudyObjectsMeshHandle:
    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner_state = _state.current()
        self.defaults = StudyObjectsMeshDefaultsHandle(owner)

    def by_id(self, object_id: str) -> GeometryMeshHandle:
        """Select an existing object's mesh by its exact immutable identity."""
        if _state.current() is not self._owner_state:
            raise RuntimeError("mesh registry belongs to a different authoring context")
        if not isinstance(object_id, str):
            raise TypeError("object_id must be a string")
        if not object_id.strip():
            raise ValueError("object_id must be non-empty")
        matches = [
            handle.mesh for handle in _state._magnets
            if (handle.object_id or handle._name) == object_id
        ]
        matches.extend(
            _state._auxiliary_mesh_owners[name].mesh
            for name, identity in _state._auxiliary_geometry_object_ids.items()
            if identity == object_id
        )
        if len(matches) != 1:
            raise ValueError(f"object_id {object_id!r} is unknown or ambiguous")
        matches[0]._owner._assert_active_context()
        return matches[0]


class StudyObjectsHandle:
    def __init__(self, owner: "StudyBuilder") -> None:
        self.mesh = StudyObjectsMeshHandle(owner)


@dataclass(frozen=True, slots=True)
class MeshPersistenceResult:
    action: str
    path: Path
    topology_fingerprint: str
    authoring_fingerprint: str
    mismatch_reasons: tuple[str, ...] = ()


class StudyMeshHandle:
    """Persistence and interchange facade for the study's realized FEM mesh."""

    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner

    def __call__(self, *args: object, **kwargs: object) -> None:
        raise _mesh_api_migration_error(
            "study.mesh(...)",
            "study.objects.mesh.defaults(...) or body.mesh(...)",
        )

    def _current_artifact(self):
        from fullmag.meshing.persistence import (
            MeshArtifact,
            mesh_authoring_fingerprint,
            mesh_data_from_ir,
            mesh_inputs_match,
        )

        active = _state._active_mesh_artifact
        current_authoring = _current_mesh_authoring_document()
        if isinstance(active, MeshArtifact):
            if mesh_inputs_match(active.authoring_document, current_authoring):
                return active
            _clear_bound_mesh_artifact()
        assets = _build_explicit_mesh_assets()
        domain = (assets or {}).get("fem_domain_mesh_asset")
        if not isinstance(domain, Mapping) or not isinstance(domain.get("mesh"), Mapping):
            raise ValueError("study.mesh requires a realized shared-domain FEM mesh")
        mesh_ir = domain["mesh"]
        mesh = mesh_data_from_ir(mesh_ir)
        boundary_map = _boundary_semantic_map(mesh)
        certificate = mesh.mixed_layer_topology_certificate
        pure_prism_certificate = mesh.pure_prism_topology_certificate
        artifact = MeshArtifact(
            mesh=mesh,
            mesh_name=str(mesh_ir.get("mesh_name", "study_domain")),
            authoring_document=current_authoring,
            authoring_fingerprint=mesh_authoring_fingerprint(current_authoring),
            topology_fingerprint=(
                certificate.topology_fingerprint
                if certificate is not None
                else (
                    str(pure_prism_certificate["topology_fingerprint"])
                    if pure_prism_certificate is not None
                    else mesh.topology_fingerprint_v3()
                )
            ),
            region_markers=[dict(entry) for entry in domain.get("region_markers", [])],
            object_region_markers=[
                dict(entry) for entry in domain.get("object_region_markers", [])
            ],
            boundary_map=boundary_map,
            build_report=(
                dict(domain["build_report"])
                if isinstance(domain.get("build_report"), Mapping)
                else None
            ),
            provenance={"origin": "generated"},
        )
        # Keep the realized typed artifact bound to the current study.  The
        # asset cache stores a large JSON CSR payload; without this binding the
        # next ``study.mesh.save()`` call converts that payload back into NumPy
        # arrays, only to serialize it again immediately.  The authoring
        # fingerprint is part of the reuse guard above, so changing any mesh
        # input invalidates this in-memory artifact before it can be reused.
        _state._active_mesh_artifact = artifact
        return artifact

    def save(self, path: str | Path) -> Path:
        from fullmag.meshing.persistence import save_mesh_artifact

        artifact = self._current_artifact()
        saved = save_mesh_artifact(
            path,
            mesh=artifact.mesh,
            mesh_name=artifact.mesh_name,
            authoring_document=_current_mesh_authoring_document(),
            region_markers=artifact.region_markers,
            object_region_markers=artifact.object_region_markers,
            boundary_map=artifact.boundary_map,
            build_report=artifact.build_report,
            provenance=artifact.provenance,
        )
        return saved

    @staticmethod
    def _load_archive(path: str | Path, authoring: Mapping[str, object], expected_sha256: str | None = None):
        from fullmag.meshing.persistence import load_mesh_artifact

        # A shell may reuse only a generated native archive. Pin the exact
        # audited bytes for subsequent lowering even on the first local load.
        shell = bool(_curved_mesh_owners())
        artifact = load_mesh_artifact(
            path, expected_authoring_document=authoring, expected_sha256=expected_sha256,
            _include_source_sha256=shell or expected_sha256 is not None,
        )
        if shell:
            from fullmag.meshing._shell_archive import validate_shell_result

            validate_shell_result(artifact)
        return artifact

    def load(
        self,
        path: str | Path,
        *,
        expected_sha256: str | None = None,
        build_requested: bool | None = None,
    ) -> MeshPersistenceResult:
        if build_requested is not None:
            if not isinstance(build_requested, bool):
                raise TypeError("build_requested must be a bool when provided")
        previous_build_requested = _state._default_mesh_spec.build_requested
        if build_requested is not None:
            _state._default_mesh_spec.build_requested = build_requested
        try:
            expected_authoring_document = _current_mesh_authoring_document()
        finally:
            _state._default_mesh_spec.build_requested = previous_build_requested
        artifact = self._load_archive(path, expected_authoring_document, expected_sha256)
        if build_requested is not None:
            _state._default_mesh_spec.build_requested = build_requested
        _bind_mesh_artifact(artifact, Path(path))
        return MeshPersistenceResult(
            action="loaded",
            path=Path(path),
            topology_fingerprint=artifact.topology_fingerprint,
            authoring_fingerprint=artifact.authoring_fingerprint,
        )

    def save_or_load(
        self,
        path: str | Path,
    ) -> MeshPersistenceResult:
        from fullmag.meshing.persistence import MeshConfigurationMismatch

        target = Path(path)
        differences: tuple[str, ...] = ()
        if target.exists():
            try:
                artifact = self._load_archive(target, _current_mesh_authoring_document())
            except MeshConfigurationMismatch as exc:
                differences = exc.differences
                _clear_bound_mesh_artifact()
            else:
                _bind_mesh_artifact(artifact, target)
                return MeshPersistenceResult(
                    action="loaded",
                    path=target,
                    topology_fingerprint=artifact.topology_fingerprint,
                    authoring_fingerprint=artifact.authoring_fingerprint,
                )
        self.save(target)
        artifact = self._load_archive(target, _current_mesh_authoring_document())
        _bind_mesh_artifact(artifact, target)
        return MeshPersistenceResult(
            action="saved",
            path=target,
            topology_fingerprint=artifact.topology_fingerprint,
            authoring_fingerprint=artifact.authoring_fingerprint,
            mismatch_reasons=differences,
        )

    def export(self, path: str | Path, *, format: str = "auto") -> Path:
        from fullmag.meshing.persistence import export_comsol_mesh, export_gmsh_mesh

        target = Path(path)
        resolved_format = (
            "comsol" if target.suffix.lower() == ".mphtxt" else "gmsh"
        ) if format == "auto" else format
        if resolved_format == "comsol":
            return export_comsol_mesh(self._current_artifact(), target)
        if resolved_format == "gmsh":
            return export_gmsh_mesh(self._current_artifact(), target)
        raise ValueError(
            "study.mesh.export() supports format='auto', 'comsol', or 'gmsh'"
        )

    def import_(
        self,
        path: str | Path,
        *,
        region_map: Mapping[str, int] | None = None,
        boundary_map: Mapping[str, int] | None = None,
        region_entity_map: Mapping[int, int] | None = None,
        boundary_entity_map: Mapping[int, int] | None = None,
        coordinate_unit: str | None = None,
    ) -> MeshPersistenceResult:
        from fullmag.meshing.persistence import (
            import_comsol_mesh,
            import_gmsh_mesh,
            mesh_authoring_fingerprint,
        )

        if _curved_mesh_owners():
            raise ValueError("woodpile_shell cannot be combined with a mesh import")
        source = Path(path)
        importer = (
            import_comsol_mesh
            if source.suffix.lower() == ".mphtxt"
            else import_gmsh_mesh
        )
        import_kwargs: dict[str, object] = {
            "region_map": region_map,
            "boundary_map": boundary_map,
            "coordinate_unit": coordinate_unit,
        }
        if importer is import_comsol_mesh:
            import_kwargs.update(
                region_entity_map=region_entity_map,
                boundary_entity_map=boundary_entity_map,
            )
        elif region_entity_map is not None or boundary_entity_map is not None:
            raise ValueError(
                "region_entity_map and boundary_entity_map are COMSOL .mphtxt options"
            )
        artifact = importer(source, **import_kwargs)
        authoring_document = _current_mesh_authoring_document()
        bound_artifact = replace(
            artifact,
            authoring_document=authoring_document,
            authoring_fingerprint=mesh_authoring_fingerprint(authoring_document),
        )
        _bind_mesh_artifact(bound_artifact, source)
        return MeshPersistenceResult(
            action="imported",
            path=source,
            topology_fingerprint=bound_artifact.topology_fingerprint,
            authoring_fingerprint=bound_artifact.authoring_fingerprint,
        )


class StudyCouplingsHandle:
    def __init__(self, owner: "StudyBuilder") -> None:
        self._owner = owner

    def exchange(
        self,
        source: object,
        target: object,
        *,
        mode: str = "harmonic_mean",
        scale: float | None = None,
        inter_exchange: float | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> "StudyBuilder":
        _state._couplings.exchange(
            source,
            target,
            mode=mode,
            scale=scale,
            inter_exchange=inter_exchange,
            coupling_id=coupling_id,
            enabled=enabled,
            capability_policy=capability_policy,
        )
        return self._owner

    def rkky(
        self,
        source: object,
        target: object,
        *,
        J1: float,
        execution: str | None = None,
        spacer: str | None = None,
        spacer_material: str | None = None,
        spacer_thickness_m: float | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> "StudyBuilder":
        _state._couplings.rkky(
            source,
            target,
            J1=J1,
            execution=execution,
            spacer=spacer,
            spacer_material=spacer_material,
            spacer_thickness_m=spacer_thickness_m,
            coupling_id=coupling_id,
            enabled=enabled,
            capability_policy=capability_policy,
        )
        return self._owner

    def interlayer_exchange(
        self,
        source: object,
        target: object,
        *,
        J1: float | None = None,
        J2: float | None = None,
        law: dict[str, object] | None = None,
        surface_selector: object | None = None,
        spacer: str | None = None,
        spacer_material: str | None = None,
        spacer_thickness_m: float | None = None,
        spacer_thickness_map: dict[str, object] | None = None,
        coupling_id: str | None = None,
        enabled: bool = True,
        capability_policy: str = "require_runtime",
    ) -> "StudyBuilder":
        _state._couplings.interlayer_exchange(
            source,
            target,
            J1=J1,
            J2=J2,
            law=law,
            surface_selector=surface_selector,
            spacer=spacer,
            spacer_material=spacer_material,
            spacer_thickness_m=spacer_thickness_m,
            spacer_thickness_map=spacer_thickness_map,
            coupling_id=coupling_id,
            enabled=enabled,
            capability_policy=capability_policy,
        )
        return self._owner


class StudyFieldDriveRegistry:
    """Typed authoring registry for prescribed magnetic-field drives."""

    def add(self, drive: RegionalFieldDrive | MaskAntenna) -> RegionalFieldDrive | MaskAntenna:
        if isinstance(drive, MaskAntenna):
            if any(existing.id == drive.id for existing in _state._field_drives) or any(
                existing.id == drive.id for existing in _state._mask_field_drives
            ):
                raise ValueError(f"duplicate field drive id {drive.id!r}")
            drive._freeze()
            _state._mask_field_drives.append(drive)
            _state._added_mask_antenna_ids.add(drive.id)
            return drive
        if not isinstance(drive, RegionalFieldDrive):
            raise TypeError("study.field_drives.add() requires RegionalFieldDrive or a mask antenna")
        if any(existing.id == drive.id for existing in _state._field_drives) or any(
            existing.id == drive.id for existing in _state._mask_field_drives
        ):
            raise ValueError(f"duplicate field drive id {drive.id!r}")
        if any(existing.name == drive.name for existing in _state._field_drives):
            raise ValueError(f"duplicate field drive name {drive.name!r}")
        _state._field_drives.append(drive)
        return drive

    def items(self) -> tuple[RegionalFieldDrive, ...]:
        return tuple(_state._field_drives)


_SCOPED_TARGET_UNSET = object()


def _mask_antenna_target(target: object) -> FieldTarget:
    """FieldTarget of a magnet, a region of a magnet, ``"global"`` or a magnet name."""
    if isinstance(target, FieldTarget):
        return target
    if isinstance(target, MagnetHandle):
        return FieldTarget.object(
            target._object_id if target._object_id is not None else target._name
        )
    if isinstance(target, ObjectRegion):
        return FieldTarget.region(target.owner_object, str(target.region_id))
    if isinstance(target, str):
        text = require_non_empty(target, "target")
        return FieldTarget.global_domain() if text == "global" else FieldTarget.object(text)
    raise TypeError(
        "target must be a magnet returned by study.geometry(...), a region from "
        "magnet.add_region(...), 'global' or a magnet name"
    )


def _create_mask_antenna(
    target: FieldTarget,
    shape: object,
    position: Sequence[float],
    *,
    frame: str,
    time_origin: str,
    activation: DriveActivation | None,
    name: str | None,
    id: str | None,
) -> MaskAntenna:
    used = {antenna.id for antenna in _state._created_mask_antennas}
    used |= {drive.id for drive in _state._field_drives}
    if name is not None:
        # Names identify antennas and drives in the Control Room and its API,
        # which refuse a second drive with the same name.
        taken_names = {antenna.name for antenna in _state._created_mask_antennas}
        taken_names |= {drive.name for drive in _state._field_drives}
        if name in taken_names:
            raise ValueError(
                f"duplicate antenna name {name!r}; give each antenna its own name"
            )
    if id is None:
        base = "antenna" if name is None else "_".join(name.lower().split()) or "antenna"
        id = base
        suffix = 2
        while id in used:
            id = f"{base}_{suffix}"
            suffix += 1
    elif id in used:
        raise ValueError(f"duplicate antenna id {id!r}")
    antenna = MaskAntenna(
        id=id,
        target=target,
        shape=shape,
        position=position,
        frame=frame,
        time_origin=time_origin,
        activation=activation,
        name=name,
    )
    _state._created_mask_antennas.append(antenna)
    return antenna


class StudySimpleAntennaFactory:
    """``study.add_simpleantenna``: prescribed antennas written by hand."""

    def arbitrary_mask(
        self,
        target: object,
        shape: object,
        position: Sequence[float] = (0.0, 0.0, 0.0),
        *,
        frame: str = "local",
        time_origin: str = "stage_local",
        activation: DriveActivation | None = None,
        name: str | None = None,
        id: str | None = None,
    ) -> MaskAntenna:
        """Create a mask antenna on ``target``; add terms with ``antenna.add(...)``.

        ``target`` is a magnet, a region of a magnet or ``"global"``. Creating
        the antenna only authors it. It acts from the pipeline point of
        ``study.stages.add_field_drive(antenna)`` or, for the whole study, after
        ``study.field_drives.add(antenna)``.
        """
        return _create_mask_antenna(
            _mask_antenna_target(target),
            shape,
            position,
            frame=frame,
            time_origin=time_origin,
            activation=activation,
            name=name,
            id=id,
        )


class ScopedSimpleAntennaFactory:
    """``magnet.add_simpleantenna`` and ``region.add_simpleantenna``: the target is bound."""

    def __init__(self, target: FieldTarget) -> None:
        self._target = target

    def arbitrary_mask(
        self,
        shape: object,
        position: Sequence[float] = (0.0, 0.0, 0.0),
        *,
        frame: str = "local",
        time_origin: str = "stage_local",
        activation: DriveActivation | None = None,
        name: str | None = None,
        id: str | None = None,
        target: object = _SCOPED_TARGET_UNSET,
    ) -> MaskAntenna:
        """Create a mask antenna on the bound magnet or region."""
        if target is not _SCOPED_TARGET_UNSET:
            raise ValueError(
                "scoped_target_override_not_allowed: this factory already acts on "
                f"{self._target.to_ir()}; use study.add_simpleantenna.arbitrary_mask(target, ...) "
                "for another target"
            )
        return _create_mask_antenna(
            self._target,
            shape,
            position,
            frame=frame,
            time_origin=time_origin,
            activation=activation,
            name=name,
            id=id,
        )


class StudyEnergyTermRegistry:
    """Explicit global energy terms that do not belong to material handles."""

    def add(self, term: RotatedInterfacialDMI) -> RotatedInterfacialDMI:
        if not isinstance(term, RotatedInterfacialDMI):
            raise TypeError(
                "study.terms.add() currently requires RotatedInterfacialDMI"
            )
        if any(
            isinstance(existing, RotatedInterfacialDMI)
            for existing in _state._explicit_energy_terms
        ):
            raise ValueError("rotated_interfacial_dmi may be authored only once")
        _state._explicit_energy_terms.append(term)
        return term

    def items(self) -> tuple[RotatedInterfacialDMI, ...]:
        return tuple(_state._explicit_energy_terms)


def _validate_compute_resources_runtime_intent(
    compute_resources: object,
    *,
    device: str,
    cpu_threads: int | None,
    gpu_count: int,
    device_index: int | None,
) -> None:
    """Reject contradictory typed resource and legacy runtime requests."""
    if not isinstance(compute_resources, dict):
        return

    cpu = compute_resources.get("cpu")
    if cpu_threads is not None and isinstance(cpu, dict):
        if cpu.get("threads") != cpu_threads:
            raise ValueError(
                "execution_intent_conflict: runtime_selection.cpu_threads differs "
                "from compute_resources.cpu.threads"
            )

    gpu = compute_resources.get("gpu")
    if not isinstance(gpu, dict):
        layout = compute_resources.get("parallelism")
        if (
            isinstance(layout, dict)
            and layout.get("kind") == "distributed"
            and layout.get("gpus_per_rank") == 0
            and (device in {"gpu", "cuda"} or gpu_count > 0 or device_index is not None)
        ):
            raise ValueError(
                "execution_intent_conflict: distributed CPU resources contradict a GPU request"
            )
        return
    if device == "cpu":
        raise ValueError(
            "execution_intent_conflict: GPU resources contradict runtime_selection.device=cpu"
        )
    if gpu_count > 0 and gpu.get("devices_per_task") != gpu_count:
        raise ValueError(
            "execution_intent_conflict: runtime_selection.gpu_count differs from "
            "compute_resources.gpu.devices_per_task"
        )
    device_uuids = gpu.get("device_uuids")
    if (
        isinstance(device_uuids, (list, tuple))
        and device_uuids
        and device_index is not None
    ):
        raise ValueError(
            "execution_intent_conflict: GPU UUID selector and legacy ordinal require "
            "explicit inventory resolution"
        )


def _validate_current_compute_resources_runtime_intent() -> None:
    _validate_compute_resources_runtime_intent(
        _state._extra_runtime_metadata.get("compute_resources"),
        device=_state._device,
        cpu_threads=_state._cpu_threads,
        gpu_count=_state._gpu_count,
        device_index=_state._device_index,
    )


def _check_legacy_execution_selection_call(selection: str) -> None:
    if "execution_profile" in _state._extra_runtime_metadata:
        raise ValueError(
            "execution_profile_selection_conflict: legacy "
            f"{selection} selection cannot be combined with study.execution_profile(); "
            "put the requested value in an ExecutionRequestLayer"
        )


def _record_legacy_execution_selection(selection: str) -> None:
    _state._legacy_execution_selection_calls.add(selection)


def _check_execution_profile_declaration_order() -> None:
    if _state._legacy_execution_selection_calls:
        selections = ", ".join(sorted(_state._legacy_execution_selection_calls))
        raise ValueError(
            "execution_profile_selection_conflict: declare the profile before legacy "
            f"execution selections ({selections}); use ExecutionRequestLayer values instead"
        )
    declared_stages = _state._declared_stages
    captured_stages = _capture_binding.current().stages
    if declared_stages or captured_stages:
        if any(
            isinstance(stage.action, Mapping)
            and stage.action.get("kind") == "change_device"
            for stage in (*declared_stages, *captured_stages)
        ):
            raise ValueError(
                "execution_profile_change_device_stage_conflict: declare the profile "
                "before stages; use per-step profile references in StudyPlan"
            )
        raise ValueError(
            "execution_profile_order_conflict: declare the profile before solver or "
            "pipeline stages; use per-step profile references in StudyPlan"
        )
    if _state._last_result is not None:
        raise ValueError(
            "execution_profile_order_conflict: declare the profile before direct "
            "solver execution"
        )


class StudyThermodynamicsHandle:
    """Study-level thermodynamic scaling and paramagnetic subdomain mask controls."""

    @property
    def scaling(self) -> StrainThermodynamicLaw | None:
        return _state._thermodynamics_scaling

    @scaling.setter
    def scaling(self, value: StrainThermodynamicLaw | None) -> None:
        if value is not None and not isinstance(value, StrainThermodynamicLaw):
            raise TypeError("study.thermodynamics.scaling must be a StrainThermodynamicLaw or None")
        _state._thermodynamics_scaling = value
        if value is not None:
            _state._allow_zero_ms = bool(value.allow_zero_ms)

    @property
    def allow_zero_ms(self) -> bool:
        return _state._allow_zero_ms

    @allow_zero_ms.setter
    def allow_zero_ms(self, value: bool) -> None:
        _state._allow_zero_ms = bool(value)


class StudyBuilder:
    """Study-root facade over the current script-local world state."""

    def __init__(self, problem_name: str | None = None) -> None:
        _state._api_surface = "study"
        self.stages = StudyStagesBuilder()
        self.field_drives = StudyFieldDriveRegistry()
        self.acoustic_drives = StudyAcousticDriveRegistry()
        self.mechanical_interfaces = StudyMechanicalInterfaceRegistry()
        self.add_simpleantenna = StudySimpleAntennaFactory()
        self.terms = StudyEnergyTermRegistry()
        self.monitors = StudyMonitorRegistry(
            _state._planar_monitors,
            texture_storage=_state._texture_monitors,
            texture_registrar=_register_study_texture_monitor,
        )
        self.universe = StudyUniverseHandle(self)
        self.airbox = StudyAirboxHandle(self)
        self.objects = StudyObjectsHandle(self)
        self.mesh = StudyMeshHandle(self)
        self.couplings = StudyCouplingsHandle(self)
        self.regions = StudyRegionRegistry()
        self.thermodynamics = StudyThermodynamicsHandle()
        if problem_name is not None:
            name(problem_name)

    def name(self, problem_name: str) -> "StudyBuilder":
        name(problem_name)
        return self

    def add(self, component: object) -> object:
        """Attach an MTJ component, mechanical interface, or external mechanical load."""
        if isinstance(component, ExchangeBiasInterface):
            if any(existing.id == component.id for existing in _state._exchange_bias_interfaces):
                raise ValueError(f"duplicate ExchangeBiasInterface id {component.id!r}")
            _state._exchange_bias_interfaces.append(component)
            return component
        if isinstance(component, InterfacialAnisotropy):
            if any(existing.id == component.id for existing in _state._interfacial_anisotropies):
                raise ValueError(f"duplicate InterfacialAnisotropy id {component.id!r}")
            _state._interfacial_anisotropies.append(component)
            return component
        if isinstance(component, TunnelBarrierInterface):
            if any(existing.id == component.id for existing in _state._tunnel_barriers):
                raise ValueError(f"duplicate TunnelBarrierInterface id {component.id!r}")
            _state._tunnel_barriers.append(component)
            return component
        if isinstance(component, ExternalCircuit):
            if any(existing.id == component.id for existing in _state._external_circuits):
                raise ValueError(f"duplicate ExternalCircuit id {component.id!r}")
            _state._external_circuits.append(component)
            return component
        if isinstance(component, InterlayerExchangeCoupling):
            coupling = component.to_coupling()
            if any(existing.coupling_id == coupling.coupling_id for existing in _state._couplings.items()):
                raise ValueError(f"duplicate coupling_id {coupling.coupling_id!r}")
            _state._couplings._items.append(coupling)
            return component
        if isinstance(component, FrozenSpins):
            if any(existing.id == component.id for existing in _state._magnetization_constraints):
                raise ValueError(f"duplicate magnetization constraint id {component.id!r}")
            _state._magnetization_constraints.append(component)
            return component
        if isinstance(component, SchoenbergInterface):
            return self.mechanical_interfaces.add(component)
        if isinstance(component, MechanicalLoad):
            _state._mechanical_loads.append(component)
            return component
        if isinstance(component, DipolarTipField):
            _state._explicit_energy_terms.append(component)
            return component
        raise TypeError(
            "study.add(...) expects ExchangeBiasInterface, InterfacialAnisotropy, "
            "TunnelBarrierInterface, ExternalCircuit, InterlayerExchangeCoupling, "
            f"FrozenSpins, SchoenbergInterface, or MechanicalLoad, got {type(component).__name__}"
        )

    def new_vector_mask(
        self,
        size: Sequence[int] | None = None,
        cell: Sequence[float] | None = None,
        origin: Sequence[float] | None = None,
    ) -> VectorMask:
        """An empty array mask (mumax3 ``newVectorMask``), by default on the FDM grid.

        The default lattice is the manual study universe divided into
        ``study.cell(...)`` cells; give ``size``, ``cell`` and ``origin`` for any
        other lattice (for example on FEM studies without a cell size).
        """
        if size is not None and cell is not None and origin is not None:
            return VectorMask(size, cell, origin)
        universe = _state._study_universe
        cell_size = cell if cell is not None else _state._cell
        if (
            cell_size is None
            or universe is None
            or universe.mode != "manual"
            or universe.size is None
            or any(value != 0.0 for value in universe.padding)
        ):
            raise ValueError(
                "new_vector_mask() takes its default lattice from study.cell(...) and a "
                "manual study.universe(...) without padding; otherwise give size, cell "
                "and origin"
            )
        counts = []
        for axis in range(3):
            ratio = universe.size[axis] / float(cell_size[axis])
            if abs(ratio - round(ratio)) > 1e-6 * max(1.0, ratio):
                raise ValueError(
                    "new_vector_mask(): the universe is not a whole number of cells; "
                    "give size, cell and origin"
                )
            counts.append(int(round(ratio)))
        lattice_origin = tuple(
            universe.center[axis] - 0.5 * universe.size[axis] for axis in range(3)
        )
        return VectorMask(
            size if size is not None else counts,
            cell_size,
            origin if origin is not None else lattice_origin,
        )

    def add_antenna_port_mode(self, *, port_mode: AntennaPortMode) -> AntennaPortMode:
        """Register one authored, signed antenna current-port mode."""
        if not isinstance(port_mode, AntennaPortMode):
            raise TypeError("port_mode must be an AntennaPortMode")
        if any(mode.id == port_mode.id for mode in _state._antenna_port_modes):
            raise ValueError(f"duplicate antenna port mode id {port_mode.id!r}")
        _state._antenna_port_modes.append(port_mode)
        return port_mode

    def _declare_antenna(self, collection: str, value: object) -> None:
        candidate = _state._antenna_authoring_inventory.declare(collection, value)
        active = AntennaAuthoringInventory(**{
            name: tuple(getattr(_state, f"_{name}"))
            for name in candidate.__dataclass_fields__
        })
        candidate.merge_with(active)
        _state._antenna_authoring_inventory = candidate

    def declare_antenna_field_solve(
        self, *, definition: AntennaFieldSolveStage
    ) -> AntennaFieldSolveStage:
        """Keep a static solve definition without scheduling its execution."""
        self._declare_antenna("antenna_field_solve_stages", definition)
        return definition

    def declare_antenna_target_projection(
        self, *, projection: AntennaTargetProjection
    ) -> AntennaTargetProjection:
        """Keep a target projection independently of a field drive."""
        self._declare_antenna("antenna_target_projections", projection)
        return projection

    def declare_solved_antenna_drive(
        self, *, drive: SolvedAntennaDrive
    ) -> SolvedAntennaDrive:
        """Keep a drive declaration without activating its field."""
        self._declare_antenna("solved_antenna_drives", drive)
        return drive

    def declare_antenna_spectrum_request(
        self, *, request: AntennaSpectrumRequest
    ) -> AntennaSpectrumRequest:
        """Keep a source-spectrum request without scheduling analysis."""
        self._declare_antenna("antenna_spectrum_requests", request)
        return request

    def add_solved_antenna_drive(
        self,
        *,
        drive: SolvedAntennaDrive,
        projection: AntennaTargetProjection,
    ) -> SolvedAntennaDrive:
        """Register a solved antenna drive and its target projection."""
        if not isinstance(drive, SolvedAntennaDrive):
            raise TypeError("drive must be a SolvedAntennaDrive")
        if not isinstance(projection, AntennaTargetProjection):
            raise TypeError("projection must be an AntennaTargetProjection")
        if drive.projection_ref != projection.id:
            raise ValueError(
                "drive.projection_ref must match the supplied projection.id"
            )
        for collection, value in (
            ("solved_antenna_drives", drive), ("antenna_target_projections", projection)
        ):
            declared = next((item for item in getattr(_state._antenna_authoring_inventory, collection)
                             if item.id == value.id), None)
            if declared is not None and declared != value:
                raise ValueError(f"conflicting {collection} declaration {value.id!r}")
        if isinstance(projection.solution, (AntennaStageOutputRef, AntennaFieldSolutionRef)):
            solve = next(
                (
                    stage
                    for stage in _state._antenna_field_solve_stages
                    if stage.id == projection.solution.stage_id
                ),
                None,
            )
            if solve is None:
                raise ValueError(
                    f"projection.solution references unknown antenna field solve "
                    f"{projection.solution.stage_id!r}"
                )
            if not any(
                output.id == projection.solution.output_id
                and output.quantity == "H_ant_basis"
                for output in solve.outputs
            ):
                raise ValueError(
                    f"projection.solution must reference an H_ant_basis output "
                    f"{projection.solution.output_id!r} on solve "
                    f"{projection.solution.stage_id!r}"
                )
            if drive.port_mode_id not in solve.port_mode_ids:
                raise ValueError(
                    f"drive.port_mode_id {drive.port_mode_id!r} is not in antenna "
                    f"field solve {solve.id!r}"
                )
        else:
            raise TypeError(
                "projection.solution must be an AntennaStageOutputRef or "
                "AntennaFieldSolutionRef"
            )
        existing_projection = next(
            (item for item in _state._antenna_target_projections if item.id == projection.id),
            None,
        )
        if existing_projection is not None and existing_projection != projection:
            raise ValueError(f"conflicting antenna projection id {projection.id!r}")
        if any(item.id == drive.id for item in _state._solved_antenna_drives):
            raise ValueError(f"duplicate solved antenna drive id {drive.id!r}")
        if drive.id in _state._used_pipeline_node_ids or any(
            stage.stage_id == drive.id
            for stage in _state._declared_stages
            if stage.stage_id is not None
        ):
            raise ValueError(f"duplicate stage_id {drive.id!r}")
        problem_before_action = _build_problem()
        if existing_projection is None:
            _state._antenna_target_projections.append(projection)
        _state._solved_antenna_drives.append(drive)
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_add_solved_antenna_drive",
                action={
                    "kind": "add_solved_antenna_drive",
                    "projection": projection.to_ir(),
                    "drive": drive.to_ir(),
                },
                stage_id=drive.id,
            )
        )
        return drive

    def add_antenna_spectrum_request(
        self,
        *,
        request: AntennaSpectrumRequest,
    ) -> AntennaSpectrumRequest:
        """Register a source-field spectrum for a declared antenna solve output."""
        if not isinstance(request, AntennaSpectrumRequest):
            raise TypeError("request must be an AntennaSpectrumRequest")
        declared = next((item for item in _state._antenna_authoring_inventory.antenna_spectrum_requests
                         if item.id == request.id), None)
        if declared is not None and declared != request:
            raise ValueError(f"conflicting antenna spectrum declaration {request.id!r}")
        if any(item.id == request.id for item in _state._antenna_spectrum_requests):
            raise ValueError(f"duplicate antenna spectrum request id {request.id!r}")
        if any(item.output_id == request.output_id for item in _state._antenna_spectrum_requests):
            raise ValueError(f"duplicate antenna spectrum output_id {request.output_id!r}")
        solve = next(
            (
                stage
                for stage in _state._antenna_field_solve_stages
                if stage.id == request.solution_ref.stage_id
            ),
            None,
        )
        if solve is None or not any(
            output.id == request.solution_ref.output_id
            and output.quantity == "H_ant_basis"
            for output in solve.outputs
        ):
            raise ValueError("antenna spectrum request must reference an H_ant_basis solve output")
        if request.port_mode_id is not None and request.port_mode_id not in solve.port_mode_ids:
            raise ValueError("antenna spectrum request port_mode_id is not in its solve stage")
        if request.id in _state._used_pipeline_node_ids or any(
            stage.stage_id == request.id
            for stage in _state._declared_stages
            if stage.stage_id is not None
        ):
            raise ValueError(f"duplicate stage_id {request.id!r}")
        problem_before_action = _build_problem()
        _state._antenna_spectrum_requests.append(request)
        _commit_pipeline_stage(
            CapturedStage(
                problem=problem_before_action,
                entrypoint_kind="flat_antenna_source_spectrum",
                action={"kind": "antenna_source_spectrum", "request": request.to_ir()},
                stage_id=request.id,
            )
        )
        return request

    def parameter(
        self,
        parameter_name: str,
        value: object,
        *,
        unit: str = "1",
        display_unit: str | None = None,
        description: str | None = None,
    ) -> ParameterDefinition:
        """Declare one versioned authoring parameter in this study."""

        return parameter(
            parameter_name,
            value,
            unit=unit,
            display_unit=display_unit,
            description=description,
        )

    def load(
        self,
        target: object,
        path: str | Path,
        **kwargs: object,
    ):
        loader = getattr(target, "load", None)
        if not callable(loader):
            raise TypeError("study.load() target must provide a load() method")
        return loader(path, **kwargs)

    def save(
        self,
        target: object,
        path: str | Path,
        **kwargs: object,
    ) -> Path:
        saver = getattr(target, "save", None)
        if not callable(saver):
            raise TypeError("study.save() target must provide a save() method")
        return saver(path, **kwargs)

    def engine(self, backend: str) -> "StudyBuilder":
        engine(backend)
        return self

    def execution_profile(
        self,
        profile: ExecutionProfile,
        *,
        layers: Sequence[ExecutionRequestLayer] = (),
    ) -> "StudyBuilder":
        """Attach an immutable profile and explicit layers for shared materialization."""
        if not isinstance(profile, ExecutionProfile):
            raise TypeError("execution_profile() requires an ExecutionProfile value")
        _check_execution_profile_declaration_order()
        if isinstance(layers, (str, bytes)) or not isinstance(layers, Sequence):
            raise TypeError("execution_profile() layers must be a sequence of ExecutionRequestLayer")
        layer_values = list(layers)
        if any(not isinstance(layer, ExecutionRequestLayer) for layer in layer_values):
            raise TypeError("execution_profile() layers must contain ExecutionRequestLayer values")
        profile_ir = profile.to_ir()
        layers_ir = [layer.to_ir() for layer in layer_values]
        _state._extra_runtime_metadata["execution_profile"] = profile_ir
        if layers_ir:
            _state._extra_runtime_metadata["execution_layers"] = layers_ir
        else:
            _state._extra_runtime_metadata.pop("execution_layers", None)
        return self

    def device(self, spec: str, *, precision: str | None = None) -> "StudyBuilder":
        previous = (
            _state._device,
            _state._gpu_count,
            _state._device_index,
            _state._precision,
        )
        previous_selection_calls = set(_state._legacy_execution_selection_calls)
        try:
            device(spec, precision=precision)
            _validate_current_compute_resources_runtime_intent()
        except Exception:
            (
                _state._device,
                _state._gpu_count,
                _state._device_index,
                _state._precision,
            ) = previous
            _state._legacy_execution_selection_calls = previous_selection_calls
            raise
        return self

    def mode(self, execution_mode: str) -> "StudyBuilder":
        mode(execution_mode)
        return self

    def threads(self, cpu_threads: int) -> "StudyBuilder":
        previous = _state._cpu_threads
        previous_selection_calls = set(_state._legacy_execution_selection_calls)
        try:
            threads(cpu_threads)
            _validate_current_compute_resources_runtime_intent()
        except Exception:
            _state._cpu_threads = previous
            _state._legacy_execution_selection_calls = previous_selection_calls
            raise
        return self

    def resources(self, value: ComputeResources) -> "StudyBuilder":
        """Set the typed compute-resource request preserved in ProblemIR."""
        if not isinstance(value, ComputeResources):
            raise TypeError("resources() requires a ComputeResources value")
        _check_legacy_execution_selection_call("resources")
        request = value.to_ir()
        _validate_compute_resources_runtime_intent(
            request,
            device=_state._device,
            cpu_threads=_state._cpu_threads,
            gpu_count=_state._gpu_count,
            device_index=_state._device_index,
        )
        _state._extra_runtime_metadata["compute_resources"] = request
        _record_legacy_execution_selection("resources")
        return self

    def gpu(
        self,
        target: object = "auto",
        *,
        policy: str = "auto",
        allocation: str | None = None,
        min_vram_gib: float | None = None,
        min_vram_bytes: int | None = None,
    ) -> "StudyBuilder":
        """Configure smart GPU selection and allocation policy in canonical ProblemIR."""
        gpu(
            target,
            policy=policy,
            allocation=allocation,
            min_vram_gib=min_vram_gib,
            min_vram_bytes=min_vram_bytes,
        )
        return self

    def parallel_execution(
        self,
        policy: ParallelExecutionPolicy | Mapping[str, object] | None = None,
        **kwargs: object,
    ) -> "StudyBuilder":
        parallel_execution(policy, **kwargs)
        return self

    def storage(
        self,
        output_storage: OutputStorage | None = None,
        *,
        output_dir: str | None = None,
        temp_dir: str | None = None,
        data_format: str | None = None,
        cleanup: str | None = None,
        existing_output: str | None = None,
    ) -> "StudyBuilder":
        """Set this study's result directory, data format, and scratch policy."""
        if output_storage is not None and any(
            value is not None
            for value in (output_dir, temp_dir, data_format, cleanup, existing_output)
        ):
            raise ValueError("pass either OutputStorage or storage fields, not both")
        if output_storage is None:
            output_storage = OutputStorage(
                output_dir=output_dir,
                temp_dir=temp_dir,
                data_format=data_format if data_format is not None else "zarr",
                cleanup=cleanup if cleanup is not None else "on_success",
                existing_output=(
                    existing_output if existing_output is not None else "timestamp"
                ),
            )
        elif not isinstance(output_storage, OutputStorage):
            raise TypeError("output_storage must be an OutputStorage value")
        _state._extra_runtime_metadata["output_storage"] = output_storage.to_ir()
        return self

    def fem_geometry_order(
        self,
        order: Annotated[
            Literal["auto", "linear", "quadratic"], ParamMeta(scene_field="fem_geometry_order")
        ],
    ) -> "StudyBuilder":
        """Choose the coordinate map for every FEM domain, including air.

        Args:
            order: Use auto to inspect CAD, linear for chords or quadratic for a required curved map.
        """
        fem_geometry_order(order)
        return self

    def fem_magnetization_order(
        self, order: Annotated[Literal[1, 2], ParamMeta(scene_field="fem_magnetization_order")]
    ) -> "StudyBuilder":
        """Select P1 linear or P2 quadratic magnetization on the entire FEM study.

        Args:
            order: Magnetization order, 1 for linear or 2 for quadratic. Geometry and potential stay unchanged.
        """
        fem_magnetization_order(order)
        return self

    def fem_p2_formulation(
        self, formulation: Annotated[FemP2Formulation, ParamMeta(scene_field="fem_p2_formulation")]
    ) -> "StudyBuilder":
        """Choose the formulation for all quadratic FEM magnetization stages.

        Args:
            formulation: Standard lumped Bernstein or consistent Lagrange with unit nodal values.
        """
        fem_p2_formulation(formulation)
        return self

    def fem_bb_preconditioner(self, policy: str) -> "StudyBuilder":
        """Select the GPU projected-gradient BB direction for this study."""
        fem_bb_preconditioner(policy)
        return self

    def fem_demag_solver(
        self,
        *,
        solver: str = "CG",
        preconditioner: str = "AMG",
        rtol: float = 1e-8,
        atol: float | None = None,
        max_iterations: int = 500,
        print_level: int = 0,
        gpu_strategy: str = "auto",
        newton_workspace_bytes: int | None = None,
    ) -> "StudyBuilder":
        fem_demag_solver(
            solver=solver,
            preconditioner=preconditioner,
            rtol=rtol,
            atol=atol,
            max_iterations=max_iterations,
            print_level=print_level,
            gpu_strategy=gpu_strategy,
            newton_workspace_bytes=newton_workspace_bytes,
        )
        return self

    def cell(self, dx: float, dy: float, dz: float) -> "StudyBuilder":
        cell(dx, dy, dz)
        return self

    def fdm(
        self,
        *,
        default_cell: Sequence[float] | None = None,
        per_magnet: Mapping[str, FDMGrid] | None = None,
        demag: FDMDemag | None = None,
        boundary_correction: str | None = None,
        boundary_phi_floor: float | None = None,
        boundary_delta_min: float | None = None,
    ) -> "StudyBuilder":
        fdm(
            default_cell=default_cell,
            per_magnet=per_magnet,
            demag=demag,
            boundary_correction=boundary_correction,
            boundary_phi_floor=boundary_phi_floor,
            boundary_delta_min=boundary_delta_min,
        )
        return self

    def boundary_correction(self, mode: str) -> "StudyBuilder":
        boundary_correction(mode)
        return self

    def pbc(
        self,
        x: bool = False,
        y: bool = False,
        z: bool = False,
        *,
        demag: Literal["open", "truncated_images", "periodic_airbox_k0"] = "open",
        images: tuple[int, int, int] | None = None,
    ) -> "StudyBuilder":
        pbc(x=x, y=y, z=z, demag=demag, images=images)
        return self

    def mesh(
        self,
        *args: object,
        **kwargs: object,
    ) -> "StudyBuilder":
        raise _mesh_api_migration_error(
            "study.mesh(...)",
            "study.objects.mesh.defaults(...) or body.mesh(...)",
        )

    def object_mesh_defaults(
        self,
        *args: object,
        **kwargs: object,
    ) -> "StudyBuilder":
        raise _mesh_api_migration_error(
            "study.object_mesh_defaults(...)",
            "study.objects.mesh.defaults(...)",
        )

    def hmax(self, value: float | str) -> "StudyBuilder":
        hmax(value)
        return self

    def fem_order(self, order_value: int) -> "StudyBuilder":
        fem_order(order_value)
        return self

    def build_mesh(self) -> "StudyBuilder":
        build_mesh()
        return self

    def build_domain_mesh(self) -> "StudyBuilder":
        build_domain_mesh()
        return self

    def interactive(self, enabled: bool = True) -> "StudyBuilder":
        interactive(enabled)
        return self

    def wait_for_solve(self, enabled: bool = True) -> "StudyBuilder":
        wait_for_solve(enabled)
        return self

    def adaptive_mesh(
        self,
        enabled: bool = True,
        *,
        policy: str = "manual",
        indicator: str = "geometric_only",
        target_quantity: str = "auto",
        convergence_metric: str = "energy_delta",
        theta: float = 0.3,
        h_min: float | None = None,
        h_max: float | None = None,
        max_passes: int = 5,
        error_tolerance: float | None = None,
        chunk_until_seconds: float | None = None,
        steps_per_pass: int | None = None,
    ) -> "StudyBuilder":
        adaptive_mesh(
            enabled,
            policy=policy,
            indicator=indicator,
            target_quantity=target_quantity,
            convergence_metric=convergence_metric,
            theta=theta,
            h_min=h_min,
            h_max=h_max,
            max_passes=max_passes,
            error_tolerance=error_tolerance,
            chunk_until_seconds=chunk_until_seconds,
            steps_per_pass=steps_per_pass,
        )
        return self

    def runtime_metadata(self, key: str, value: object) -> "StudyBuilder":
        runtime_metadata(key, value)
        return self

    def dispersion_validation(self, validation: object) -> "StudyBuilder":
        dispersion_validation(validation)
        return self

    def k0_kittel_validation(self, validation: object) -> "StudyBuilder":
        k0_kittel_validation(validation)
        return self

    def visualization(
        self,
        active_quantity_id: str | None = None,
        *,
        colormap: str | None = None,
        auto_contrast: bool | None = None,
        field_component: str | None = None,
        clip_enabled: bool | None = None,
        clip_axis: str | None = None,
        clip_position: float | None = None,
        render_mode: str | None = None,
        vector_density: int | None = None,
        vector_length_scale: float | None = None,
        vector_thickness: float | None = None,
        vector_alpha: float | None = None,
        vector_color_mode: str | None = None,
    ) -> "StudyBuilder":
        visualization(
            active_quantity_id,
            colormap=colormap,
            auto_contrast=auto_contrast,
            field_component=field_component,
            clip_enabled=clip_enabled,
            clip_axis=clip_axis,
            clip_position=clip_position,
            render_mode=render_mode,
            vector_density=vector_density,
            vector_length_scale=vector_length_scale,
            vector_thickness=vector_thickness,
            vector_alpha=vector_alpha,
            vector_color_mode=vector_color_mode,
        )
        return self

    def demag(
        self,
        *,
        enabled: bool = True,
        model: str | None = None,
        variant: str | None = None,
        realization: str | None = None,
        robin_beta_mode: str | None = None,
        robin_beta_factor: float | None = None,
    ) -> "StudyBuilder":
        demag(
            enabled=enabled,
            model=model,
            variant=variant,
            realization=realization,
            robin_beta_mode=robin_beta_mode,
            robin_beta_factor=robin_beta_factor,
        )
        return self

    def exchange(self, *, enabled: bool = True) -> "StudyBuilder":
        exchange(enabled=enabled)
        return self

    def disable_exchange(self) -> "StudyBuilder":
        disable_exchange()
        return self

    def disable_demag(self) -> "StudyBuilder":
        disable_demag()
        return self

    def thermal_noise(
        self, temperature: float, *, seed: int | None = None
    ) -> "StudyBuilder":
        thermal_noise(temperature, seed=seed)
        return self

    def llb(
        self,
        temperature: float,
        *,
        spin_s: float = 1.5,
        lambda_damp: float = 0.02,
        mu_at: float | None = None,
        gamma: float | None = None,
        gyromagnetic_ratio: float | None = None,
        integrator: str = "heun",
        dt: float | None = None,
        fixed_timestep: float | None = None,
        adaptive_timestep: AdaptiveTimestep | None = None,
        field_refresh: FieldRefreshPolicy | None = None,
        stochastic: bool = False,
        seed: int | None = None,
        m_reg: float = 1.0e-12,
    ) -> "StudyBuilder":
        llb(
            temperature,
            spin_s=spin_s,
            lambda_damp=lambda_damp,
            mu_at=mu_at,
            gamma=gamma,
            gyromagnetic_ratio=gyromagnetic_ratio,
            integrator=integrator,
            dt=dt,
            fixed_timestep=fixed_timestep,
            adaptive_timestep=adaptive_timestep,
            field_refresh=field_refresh,
            stochastic=stochastic,
            seed=seed,
            m_reg=m_reg,
        )
        return self

    def dipolar_tip_field(
        self,
        position_m: Sequence[float],
        moment_Am2: Sequence[float] = (0.0, 0.0, 0.0),
        monopole_Am: float = 0.0,
        *,
        id: str | None = None,
    ) -> "StudyBuilder":
        dipolar_tip_field(
            position_m=position_m,
            moment_Am2=moment_Am2,
            monopole_Am=monopole_Am,
            id=id,
        )
        return self

    def domain_mesh(
        self,
        source: str | Path,
        *,
        region_markers: Any,
        object_region_markers: Any | None = None,
        marker_owners: Any | None = None,
    ) -> "StudyBuilder":
        domain_mesh(
            source,
            region_markers=region_markers,
            object_region_markers=object_region_markers,
            marker_owners=marker_owners,
        )
        return self

    def frozen_magnetic_submesh(
        self,
        source: str | Path,
        *,
        region_markers: Any,
        air_mesh_source: str | Path | None = None,
    ) -> "StudyBuilder":
        frozen_magnetic_submesh(
            source,
            region_markers=region_markers,
            air_mesh_source=air_mesh_source,
        )
        return self

    def geometry(
        self,
        shape: object,
        name: str = "body",
        *,
        object_id: str | None = None,
        geometry_name: str | None = None,
    ) -> MagnetHandle:
        return geometry(shape, name=name, object_id=object_id, geometry_name=geometry_name)

    def geometry_object(
        self,
        shape: object,
        name: str = "object",
        *,
        type: str = "geometry",
        object_id: str | None = None,
        geometry_name: str | None = None,
    ) -> object:
        return geometry_object(shape, name=name, type=type, object_id=object_id, geometry_name=geometry_name)

    def solid(
        self,
        shape: object,
        *,
        name: str,
        object_id: str | None = None,
        geometry_name: str | None = None,
    ) -> SolidHandle:
        return solid(shape, name=name, object_id=object_id, geometry_name=geometry_name)

    def add_mechanical_bc(self, bc: MechanicalBoundaryCondition) -> MechanicalBoundaryCondition:
        """Append a pre-built MechanicalBoundaryCondition (e.g., periodic or unscoped)."""
        if not isinstance(bc, MechanicalBoundaryCondition):
            raise TypeError("bc must be a MechanicalBoundaryCondition instance")
        _state._mechanical_bcs.append(bc)
        return bc

    def add_mechanical_interface(self, interface: SchoenbergInterface) -> SchoenbergInterface:
        """Append a compliant SchoenbergInterface between two elastic bodies."""
        return self.mechanical_interfaces.add(interface)

    def add_electric_bc(self, bc: ElectricBoundary) -> ElectricBoundary:
        """Append a pre-built ElectricBoundary (e.g., electrode, grounded, open_circuit, IDT voltage)."""
        if not isinstance(bc, ElectricBoundary):
            raise TypeError("bc must be an ElectricBoundary instance")
        _state._electric_bcs.append(bc)
        return bc

    def to_problem(self, *, stage_index: int | None = None) -> Problem:
        """Materialize the current study world (or one declared stage) as a Problem."""
        _validate_all_texture_monitors_bound()
        if stage_index is not None:
            if stage_index < 0 or stage_index >= len(_state._declared_stages):
                raise IndexError(
                    f"stage_index {stage_index} out of range for {len(_state._declared_stages)} declared stage(s)"
                )
            return _state._declared_stages[stage_index].problem
        base = _build_problem()
        solver_stages = [stage for stage in _state._declared_stages if stage.action is None]
        if solver_stages:
            return replace(base, study=solver_stages[-1].problem.study)
        return base

    def to_ir(self, *, stage_index: int | None = None, **kwargs: Any) -> dict[str, object]:
        """Lower the study (including lazy magnetoelastic conversion) to ProblemIR JSON."""
        return self.to_problem(stage_index=stage_index).to_ir(**kwargs)

    def conductor(
        self, shape: object, name: str = "conductor", *, object_id: str | None = None, geometry_name: str | None = None
    ) -> object:
        return geometry_object(shape, name=name, type="conductor", object_id=object_id, geometry_name=geometry_name)

    def antenna_object(
        self, shape: object, name: str = "antenna", *, object_id: str | None = None, geometry_name: str | None = None
    ) -> object:
        return antenna_object(shape, name=name, object_id=object_id, geometry_name=geometry_name)

    def solver(
        self,
        *,
        fix_dt: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", scene_field="solver.fixed_timestep")] = None,
        dt_initial: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", scene_field="solver.dt_initial")] = None,
        dt_max: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", scene_field="solver.dt_max")] = None,
        max_err: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", scene_field="solver.max_err")] = None,
        adaptive_timestep: Annotated[AdaptiveTimestep | None, ParamMeta(group="timestep_mode", scene_field="solver.adaptive_timestep")] = None,
        dt: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", alias_of="fix_dt")] = None,
        max_error: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", alias_of="max_err")] = None,
        dt_min: Annotated[float | None, ParamMeta(unit="s", min=0.0, exclusive_min=True, control="scientific_number", group="timestep_mode", scene_field="solver.dt_min")] = None,
        integrator: Annotated[IntegratorLiteral | str | None, ParamMeta(choices_ref="SUPPORTED_INTEGRATORS", scene_field="solver.integrator")] = None,
        gamma: Annotated[float | None, ParamMeta(unit="m/(A*s)", min=0.0, exclusive_min=True, group="gyromagnetic", scene_field="solver.gamma")] = None,
        g: Annotated[float | None, ParamMeta(unit="1", min=0.0, exclusive_min=True, group="gyromagnetic", scene_field="solver.g")] = None,
        demag_interval_s: Annotated[float | None, ParamMeta(unit="s", min=0.0, scene_field="solver.demag_interval_s")] = None,
    ) -> "StudyBuilder":
        solver(
            fix_dt=fix_dt,
            dt_initial=dt_initial,
            dt_max=dt_max,
            max_err=max_err,
            adaptive_timestep=adaptive_timestep,
            dt=dt,
            max_error=max_error,
            dt_min=dt_min,
            integrator=integrator,
            gamma=gamma,
            g=g,
            demag_interval_s=demag_interval_s,
        )
        return self

    def b_ext(
        self,
        magnitude: Annotated[
            float | SweepParamRef,
            ParamMeta(unit="T", control="scientific_number", group="representation", scene_field="external_field"),
        ],
        by: Annotated[float | SweepParamRef | None, ParamMeta(unit="T", control="scientific_number", group="representation")] = None,
        bz: Annotated[float | SweepParamRef | None, ParamMeta(unit="T", control="scientific_number", group="representation")] = None,
        *,
        theta: Annotated[float | SweepParamRef | None, ParamMeta(unit="deg", group="representation")] = None,
        phi: Annotated[float | SweepParamRef | None, ParamMeta(unit="deg", group="representation")] = None,
        stage_id: str | None = None,
    ) -> "StudyBuilder":
        b_ext(magnitude, by, bz, theta=theta, phi=phi, stage_id=stage_id)
        return self

    def h_ext(
        self,
        hx: float | SweepParamRef,
        hy: float | SweepParamRef | None = None,
        hz: float | SweepParamRef | None = None,
        *,
        theta_rad: float | SweepParamRef | None = None,
        phi_rad: float | SweepParamRef | None = None,
        stage_id: str | None = None,
    ) -> "StudyBuilder":
        h_ext(
            hx,
            hy,
            hz,
            theta_rad=theta_rad,
            phi_rad=phi_rad,
            stage_id=stage_id,
        )
        return self

    def sweep(
        self,
        name: str | None = None,
        *,
        axes: Sequence[SweepAxis],
        combinator: str = "product",
        state_policy: str | SweepStatePolicy = "independent",
        field_retention: FieldRetention | None = None,
        adaptive_bisection: AdaptiveBisectionPolicy | None = None,
        compute_routing: SweepComputeRouting | None = None,
        label: str | None = None,
        enabled: bool = True,
        notes: str | None = None,
        source: str | None = "script_imported",
        invalidation_scope: str | None = None,
    ) -> _SweepContextManager:
        """Declare a structured parametric study loop (``study_pipeline.v3``)."""
        if isinstance(axes, (str, bytes, bytearray)) or not isinstance(axes, Sequence):
            raise TypeError("study.sweep(...) axes must be a non-empty sequence of SweepAxis")
        axis_list = list(axes)
        if not axis_list:
            raise ValueError("study.sweep(...) requires at least one SweepAxis")
        if any(not isinstance(axis, SweepAxis) for axis in axis_list):
            raise TypeError("study.sweep(...) axes must contain SweepAxis instances only")

        if name is not None:
            sweep_id = require_non_empty(name, "name")
        else:
            existing = _state._used_pipeline_node_ids | {
                stage.stage_id for stage in _state._declared_stages if stage.stage_id
            }
            index = 1
            while f"sweep_{index}" in existing:
                index += 1
            sweep_id = f"sweep_{index}"

        from fullmag.model.sweep import _validate_sweep_axis_combination

        _validate_sweep_axis_combination(sweep_id, axis_list, combinator)
        resolved_policy = SweepStatePolicy.coerce(state_policy)
        resolved_retention = (
            FieldRetention.all()
            if field_retention is None
            else (
                field_retention
                if isinstance(field_retention, FieldRetention)
                else FieldRetention.from_ir(field_retention)  # type: ignore[arg-type]
            )
        )
        resolved_bisection = (
            None
            if adaptive_bisection is None
            else (
                adaptive_bisection
                if isinstance(adaptive_bisection, AdaptiveBisectionPolicy)
                else AdaptiveBisectionPolicy.from_ir(adaptive_bisection)  # type: ignore[arg-type]
            )
        )
        resolved_routing = (
            None
            if compute_routing is None
            else (
                compute_routing
                if isinstance(compute_routing, SweepComputeRouting)
                else SweepComputeRouting.from_ir(compute_routing)  # type: ignore[arg-type]
            )
        )
        resolved_label = label if label is not None else sweep_id
        return _SweepContextManager(
            sweep_id=sweep_id,
            label=resolved_label,
            axes=axis_list,
            combinator=combinator,
            state_policy=resolved_policy,
            field_retention=resolved_retention,
            adaptive_bisection=resolved_bisection,
            compute_routing=resolved_routing,
            invalidation_scope=invalidation_scope,
            enabled=enabled,
            notes=notes,
            source=source,
        )

    def save(
        self,
        quantity: str,
        *,
        every: SamplingPeriod | None = None,
        indices: Sequence[int] | None = None,
        branches: Sequence[int] | None = None,
        all_modes: bool = False,
        sample_indices: Sequence[int] | None = None,
        sample_labels: Sequence[str] | None = None,
        field: str = "mode",
        profile: ModalStorageProfile = "scientific",
        legacy_export: bool = False,
        name: str = "dispersion",
        include_branch_table: bool = True,
        spectrum_quantity: str = "eigenfrequency",
        spectrum_scope: str = "per_sample",
        fourier_projection: FourierProjection | Mapping[str, object] | None = None,
        include_tracking: bool = True,
        include_residuals: bool = True,
        include_overlaps: bool = True,
        include_tangent_leakage: bool = True,
        include_orthogonality: bool = True,
    ) -> "StudyBuilder":
        save(
            quantity,
            every=every,
            indices=indices,
            branches=branches,
            all_modes=all_modes,
            sample_indices=sample_indices,
            sample_labels=sample_labels,
            field=field,
            profile=profile,
            legacy_export=legacy_export,
            name=name,
            include_branch_table=include_branch_table,
            spectrum_quantity=spectrum_quantity,
            spectrum_scope=spectrum_scope,
            fourier_projection=fourier_projection,
            include_tracking=include_tracking,
            include_residuals=include_residuals,
            include_overlaps=include_overlaps,
            include_tangent_leakage=include_tangent_leakage,
            include_orthogonality=include_orthogonality,
        )
        return self

    def save_response(self, observable: str = "susceptibility_tensor") -> "StudyBuilder":
        save_response(observable)
        return self

    def clear_outputs(self) -> "StudyBuilder":
        clear_outputs()
        return self

    def snapshot(
        self,
        layer_or_quantity: "str | MagnetHandle",
        quantity: str | None = None,
        *,
        every: float,
    ) -> "StudyBuilder":
        snapshot(layer_or_quantity, quantity, every=every)
        return self

    def tableautosave(
        self,
        every: SamplingPeriod | None = None,
        quantities: Sequence[str] | None = None,
        *,
        every_steps: int | None = None,
        table_id: str = "default",
        enabled: bool = True,
    ) -> "StudyBuilder":
        tableautosave(
            every,
            quantities=quantities,
            every_steps=every_steps,
            table_id=table_id,
            enabled=enabled,
        )
        return self

    def tableadd(self, expression: object) -> "StudyBuilder":
        tableadd(expression)
        return self

    table_add = tableadd

    def antenna_field_source(
        self,
        *,
        name: str,
        antenna: Antenna | None = None,
        drive: RfDrive | None = None,
        solver: str | None = None,
        air_box_factor: float | None = None,
        model: str = "mqs_2p5d_az",
        object: str | None = None,
        B: float | None = None,
        direction: Sequence[float] = (0.0, 0.0, 1.0),
        spatial_profile: dict[str, object] | None = None,
        waveform: TimeDependence | None = None,
    ) -> AntennaFieldSource:
        return antenna_field_source(
            name=name,
            antenna=antenna,
            drive=drive,
            solver=solver,
            air_box_factor=air_box_factor,
            model=model,
            object=object,
            B=B,
            direction=direction,
            spatial_profile=spatial_profile,
            waveform=waveform,
        )

    def current_transport(
        self,
        *,
        name: str,
        model: str = "prescribed_density",
        current_density: Sequence[float] | None = None,
        solve_region: str | None = None,
        conductivity_s_per_m: float | None = None,
        coupling: str = "one_way",
        domain: Sequence[RegionRef] = (),
        materials: Sequence[ChargeTransportMaterialAssignment] = (),
        boundaries: Sequence[ChargeBoundary] = (),
        gauge: ChargePotentialGauge | None = None,
        solver: ChargeSolverPolicy | None = None,
        time_envelope: TimeEnvelope | None = None,
        conservative_current_view: ConservativeCurrentView | None = None,
        structured_current_closure: StructuredCurrentClosure | None = None,
        conservative_current_source: ExternalLeadCurrentSource | None = None,
        external_lead_preparation: ExternalLeadPreparation | None = None,
    ) -> CurrentTransport:
        return current_transport(
            name=name,
            model=model,
            current_density=current_density,
            solve_region=solve_region,
            conductivity_s_per_m=conductivity_s_per_m,
            coupling=coupling,
            domain=domain,
            materials=materials,
            boundaries=boundaries,
            gauge=gauge,
            solver=solver,
            time_envelope=time_envelope,
            conservative_current_view=conservative_current_view,
            structured_current_closure=structured_current_closure,
            conservative_current_source=conservative_current_source,
            external_lead_preparation=external_lead_preparation,
        )

    def spin_torque(self, module: SpinTorqueModule) -> SpinTorqueModule:
        return spin_torque(module)

    def spin_transport(self, module: SpinDriftDiffusion) -> SpinDriftDiffusion:
        return spin_transport(module)

    def oersted(
        self, term: OerstedCylinder | OerstedField
    ) -> OerstedCylinder | OerstedField:
        return oersted(term)

    def spin_wave_excitation(
        self,
        *,
        source: str,
        method: str = "source_k_profile",
        propagation_axis: Sequence[float] = (1.0, 0.0, 0.0),
        k_max_rad_per_m: float | None = None,
        samples: int = 256,
    ) -> SpinWaveExcitationAnalysis:
        return spin_wave_excitation(
            source=source,
            method=method,
            propagation_axis=propagation_axis,
            k_max_rad_per_m=k_max_rad_per_m,
            samples=samples,
        )

    def static_probe(self, *, quantity: str) -> Any:
        """Measure the current magnetic-volume field average without advancing time.

        Use H_demag, H_ex, H_eff or H_ext for A/m, or the corresponding
        B_demag, B_exch, B_eff or B_ext alias for tesla. During script capture
        this only declares the measurement.
        """
        from fullmag.runtime import Simulation

        _state._last_static_probe = None
        stage = _static_probe_stage(quantity)
        capture = _capture_binding.current()
        if capture.enabled:
            capture.stages.append(_capture_magnetization_assignments(stage))
            _notify_provenance_stage_committed(None, fallback_kind="run")
            return stage.problem
        if _live_session_or_none() is not None:
            from fullmag.live import LiveModeError

            raise LiveModeError("static_probe requires a captured script or direct execution")
        _guard_profile_direct_execution()
        result = Simulation(stage.problem).run(until=0.0)
        _record_result(result)
        if result.status == "completed":
            if not result.output_dir:
                raise RuntimeError("static_probe completed without a result directory")
            average = read_static_field_average(
                result.output_dir, canonical_probe_quantity(quantity), expected_time_s=0.0
            )
            _state._last_static_probe = stage.problem, average
        return result

    def run(self, until: float) -> Any:
        return run(until)

    def run_while(
        self,
        condition: QuantityCondition | Callable[[], bool] | bool,
        *,
        chunk_time: float,
        max_time: float | None = None,
        max_steps: int | None = None,
        relax: bool = False,
        **kwargs: object,
    ) -> Any:
        return run_while(
            condition,
            chunk_time=chunk_time,
            max_time=max_time,
            max_steps=max_steps,
            relax=relax,
            **kwargs,
        )

    def RunWhile(
        self,
        condition: QuantityCondition | Callable[[], bool] | bool,
        *,
        chunk_time: float,
        max_time: float | None = None,
        max_steps: int | None = None,
        relax: bool = False,
        **kwargs: object,
    ) -> Any:
        return self.run_while(
            condition,
            chunk_time=chunk_time,
            max_time=max_time,
            max_steps=max_steps,
            relax=relax,
            **kwargs,
        )

    def relax(
        self,
        *,
        tol: object = _RELAX_UNSET,
        tolA: object = _RELAX_UNSET,
        tolT: object = _RELAX_UNSET,
        max_steps: object = _RELAX_UNSET,
        algorithm: str = _DEFAULT_RELAX_ALGORITHM,
        energy_tolerance: object = _RELAX_UNSET,
        max_relaxation_time_s: object = _RELAX_UNSET,
        max_pseudotime_s: object = _RELAX_UNSET,
        max_physical_time_s: object = _RELAX_UNSET,
        relax_alpha: object = _RELAX_UNSET,
        solver: str | None = None,
        dt: float | Literal["auto"] | None = None,
        max_error: float | None = None,
        dt_min: float | None = None,
        dt_max: float | None = None,
        field_refresh: FieldRefreshPolicy | None = None,
        stop: RelaxStop | None = None,
    ) -> Any:
        return relax(
            tol=tol,
            tolA=tolA,
            tolT=tolT,
            max_steps=max_steps,
            algorithm=algorithm,
            energy_tolerance=energy_tolerance,
            max_relaxation_time_s=max_relaxation_time_s,
            max_pseudotime_s=max_pseudotime_s,
            max_physical_time_s=max_physical_time_s,
            relax_alpha=relax_alpha,
            solver=solver,
            dt=dt,
            max_error=max_error,
            dt_min=dt_min,
            dt_max=dt_max,
            field_refresh=field_refresh,
            stop=stop,
        )

    def minimize(
        self,
        *,
        method: str = "bb",
        tol: object = _RELAX_UNSET,
        tolA: object = _RELAX_UNSET,
        tolT: object = _RELAX_UNSET,
        max_steps: int = 50_000,
        energy_tolerance: float | None = None,
    ) -> Any:
        return minimize(
            method=method,
            tol=tol,
            tolA=tolA,
            tolT=tolT,
            max_steps=max_steps,
            energy_tolerance=energy_tolerance,
        )

    def eigenmodes(
        self,
        *,
        method: str | None = None,
        basis: BlochBasis | None = None,
        count: int = 10,
        target: str = "lowest",
        target_frequency: float | None = None,
        frequency_min: float | None = None,
        frequency_max: float | None = None,
        operator: str = "linearized_llg",
        include_demag: bool | None = None,
        equilibrium_source: str = "relax",
        equilibrium_artifact: str | None = None,
        normalization: str = "unit_l2",
        damping_policy: str = "ignore",
        k_vector: tuple[float, float, float] | None = None,
        k_sampling: object | None = None,
        bias_field_sweep: BiasFieldSweep | None = None,
        mode_tracking: ModeTracking | ParametricModeTracking | None = None,
        bc: str = "free",
        magnetostatic_bc: str = "open",
        include_mechanics: bool | None = None,
    ) -> Any:
        return eigenmodes(
            method=method,
            basis=basis,
            count=count,
            target=target,
            target_frequency=target_frequency,
            frequency_min=frequency_min,
            frequency_max=frequency_max,
            operator=operator,
            include_demag=include_demag,
            equilibrium_source=equilibrium_source,
            equilibrium_artifact=equilibrium_artifact,
            normalization=normalization,
            damping_policy=damping_policy,
            k_vector=k_vector,
            k_sampling=k_sampling,
            bias_field_sweep=bias_field_sweep,
            mode_tracking=mode_tracking,
            bc=bc,
            magnetostatic_bc=magnetostatic_bc,
            include_mechanics=include_mechanics,
        )

    def frequency_response(
        self,
        *,
        frequencies_hz: Sequence[float],
        excitation_field_au_per_m: tuple[float, float, float] | None = None,
        excitation_phase_rad: float = 0.0,
        observable: str | None = None,
        include_demag: bool | None = None,
        equilibrium_source: str = "provided",
        equilibrium_artifact: str | None = None,
        normalization: str = "unit_l2",
        damping_policy: str = "ignore",
        k_vector: tuple[float, float, float] | None = None,
        k_sampling: object | None = None,
        bc: str | dict[str, object] = "free",
        magnetostatic_bc: str = "open",
        solver_method: str | None = None,
        solver_preconditioner: str | None = None,
        solver_preconditioner_workspace_bytes: int | None = None,
        solver_rtol: float | None = None,
        solver_max_iterations: int | None = None,
        solver_restart_iterations: int | None = None,
        MAX_ITERATIONS: int | None = None,
        include_mechanics: bool | None = None,
    ) -> Any:
        return frequency_response(
            frequencies_hz=frequencies_hz,
            excitation_field_au_per_m=excitation_field_au_per_m,
            excitation_phase_rad=excitation_phase_rad,
            observable=observable,
            include_demag=include_demag,
            equilibrium_source=equilibrium_source,
            equilibrium_artifact=equilibrium_artifact,
            normalization=normalization,
            damping_policy=damping_policy,
            k_vector=k_vector,
            k_sampling=k_sampling,
            bc=bc,
            magnetostatic_bc=magnetostatic_bc,
            solver_method=solver_method,
            solver_preconditioner=solver_preconditioner,
            solver_preconditioner_workspace_bytes=solver_preconditioner_workspace_bytes,
            solver_rtol=solver_rtol,
            solver_max_iterations=solver_max_iterations,
            solver_restart_iterations=solver_restart_iterations,
            MAX_ITERATIONS=MAX_ITERATIONS,
            include_mechanics=include_mechanics,
        )


@_not_in_live_mode('frequency-domain studies run through `fullmag script.py`')
def frequency_response(
    *,
    frequencies_hz: Sequence[float],
    excitation_field_au_per_m: tuple[float, float, float] | None = None,
    excitation_phase_rad: float = 0.0,
    excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None,
    excitation_field_t: tuple[float, float, float] | None = None,
    observable: str | None = None,
    include_demag: bool | None = None,
    equilibrium_source: str = "provided",
    equilibrium_artifact: str | None = None,
    normalization: str = "unit_l2",
    damping_policy: str = "include",
    k_vector: tuple[float, float, float] | None = None,
    k_sampling: object | None = None,
    bc: str | dict[str, object] = "free",
    magnetostatic_bc: str = "open",
    solver_method: str | None = None,
    solver_preconditioner: str | None = None,
    solver_preconditioner_workspace_bytes: int | None = None,
    solver_rtol: float | None = None,
    solver_max_iterations: int | None = None,
    solver_restart_iterations: int | None = None,
    MAX_ITERATIONS: int | None = None,
    include_mechanics: bool | None = None,
) -> Any:
    """Build the problem and queue/run a driven frequency-response analysis."""
    from fullmag.runtime import Simulation
    solver_policy = _frequency_response_solver_policy(
        solver_method=solver_method,
        solver_preconditioner=solver_preconditioner,
        solver_preconditioner_workspace_bytes=solver_preconditioner_workspace_bytes,
        solver_rtol=solver_rtol,
        solver_max_iterations=solver_max_iterations,
        solver_restart_iterations=solver_restart_iterations,
        MAX_ITERATIONS=MAX_ITERATIONS,
    )

    problem = _build_problem(
        study_kind="frequency_response",
        frequency_frequencies_hz=frequencies_hz,
        frequency_excitation_field_au_per_m=excitation_field_au_per_m,
        frequency_excitation_phase_rad=excitation_phase_rad,
        frequency_excitation_spatial_profile=excitation_spatial_profile,
        frequency_excitation_field_t=excitation_field_t,
        frequency_observable=observable,
        frequency_include_demag=include_demag,
        frequency_equilibrium_source=equilibrium_source,
        frequency_equilibrium_artifact=equilibrium_artifact,
        frequency_normalization=normalization,
        frequency_damping_policy=damping_policy,
        frequency_k_vector=k_vector,
        frequency_k_sampling=k_sampling,
        frequency_spin_wave_bc=bc,
        frequency_magnetostatic_bc=magnetostatic_bc,
        frequency_solver_policy=solver_policy,
        frequency_include_mechanics=include_mechanics,
    )

    if _capture_binding.current().enabled:
        _capture_binding.current().stages.append(
            CapturedStage(
                problem=problem,
                entrypoint_kind="flat_frequency_response",
                default_until_seconds=None,
            )
        )
        _notify_provenance_stage_committed(None, fallback_kind="frequency_response")
        return problem

    _guard_profile_direct_execution()
    result = Simulation(problem).run()
    _record_result(result)
    return result


def study(problem_name: str | None = None) -> StudyBuilder:
    """Return a study-root facade over the current script-local builder state."""
    if problem_name is not None:
        require_non_empty(problem_name, "problem_name")
    return StudyBuilder(problem_name)


def parameter(
    parameter_name: str,
    value: object,
    *,
    unit: str = "1",
    display_unit: str | None = None,
    description: str | None = None,
) -> ParameterDefinition:
    """Declare a versioned SI-normalized authoring parameter.

    A numeric ``value`` is converted to a constant expression using ``unit``.
    Callers can pass :class:`ParameterExpression` for references or arithmetic.
    The definition is stored in the current context and lowered into
    ``ProblemIR`` when a problem is materialized.
    """

    if isinstance(value, ParameterExpression):
        if unit != "1":
            raise ValueError("unit is only accepted for numeric parameter values")
        expression = value
    else:
        expression = ParameterExpression.constant(value, unit=unit)
    return _state._parameters.define(
        parameter_name,
        expression,
        display_unit=display_unit,
        description=description,
    )


def demag(
    *,
    enabled: bool = True,
    model: str | None = None,
    variant: str | None = None,
    realization: str | None = None,
    robin_beta_mode: str | None = None,
    robin_beta_factor: float | None = None,
) -> None:
    """Configure the demag model / realization for the flat API.

    New API::

        demag(model="airbox")
        demag(model="airbox", variant="robin", robin_beta_mode="local_dipole")

    Legacy API (still works)::

        demag(realization="poisson_robin", robin_beta_mode="local_dipole")
    """
    # Validate by constructing a Demag instance
    d = Demag(model=model, variant=variant, realization=realization)
    resolved = d._resolved_realization()
    if robin_beta_mode is not None or robin_beta_factor is not None:
        if resolved not in {"auto", "poisson_robin"}:
            raise ValueError(
                "robin_beta_mode and robin_beta_factor require a Robin airbox "
                f"demag realization, got {resolved!r}"
            )
        policy = AirBoxPolicy(
            robin_beta_mode=robin_beta_mode,
            robin_beta_factor=robin_beta_factor,
        )
        _state._air_box_policy = policy
    elif resolved not in {"auto", "poisson_robin"}:
        _state._air_box_policy = None
    _state._demag_enabled = bool(enabled)
    _state._demag_realization = resolved


def exchange(*, enabled: bool = True) -> None:
    """Configure whether exchange contributes to H_eff in the flat API."""
    _state._exchange_enabled = bool(enabled)


def disable_exchange() -> None:
    """Explicitly remove exchange from the authored effective field."""
    _state._exchange_enabled = False


def disable_demag() -> None:
    """Explicitly remove demagnetization from the authored effective field."""
    _state._demag_enabled = False


def thermal_noise(temperature: float, *, seed: int | None = None) -> ThermalNoise:
    """Configure Brown thermal noise for the flat/study scripting API.

    The returned term is also stored in the script-local world state, so the
    generated :class:`Problem` retains both temperature and an optional fixed
    seed through canonical script rewrites.
    """
    term = ThermalNoise(temperature=temperature, seed=seed)
    _state._thermal_noise = term
    return term


def llb(
    temperature: float,
    *,
    spin_s: float = 1.5,
    lambda_damp: float = 0.02,
    mu_at: float | None = None,
    gamma: float | None = None,
    gyromagnetic_ratio: float | None = None,
    integrator: str = "heun",
    dt: float | None = None,
    fixed_timestep: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    field_refresh: FieldRefreshPolicy | None = None,
    stochastic: bool = False,
    seed: int | None = None,
    m_reg: float = 1.0e-12,
) -> LLBDynamics:
    """Configure singularity-free Brillouin-Landau LLB dynamics for the current study."""
    dyn = LLBDynamics(
        temperature=temperature,
        spin_s=spin_s,
        lambda_damp=lambda_damp,
        mu_at=mu_at,
        gamma=gamma,
        gyromagnetic_ratio=gyromagnetic_ratio,
        integrator=integrator,
        dt=dt,
        fixed_timestep=fixed_timestep,
        adaptive_timestep=adaptive_timestep,
        field_refresh=field_refresh,
        stochastic=stochastic,
        seed=seed,
        m_reg=m_reg,
    )
    _state._llb_dynamics = dyn
    return dyn


def dipolar_tip_field(
    position_m: Sequence[float],
    moment_Am2: Sequence[float] = (0.0, 0.0, 0.0),
    monopole_Am: float = 0.0,
    *,
    id: str | None = None,
) -> DipolarTipField:
    """Add a static dipolar/monopolar MFM tip stray-field term to the current study."""
    term = DipolarTipField(
        position_m=position_m,
        moment_Am2=moment_Am2,
        monopole_Am=monopole_Am,
        id=id,
    )
    _state._explicit_energy_terms.append(term)
    return term


# ---------------------------------------------------------------------------
# Engine / backend
# ---------------------------------------------------------------------------

def engine(backend: str) -> None:
    """Set computation backend: ``"fdm"``, ``"fem"``, or ``"auto"``."""
    _check_legacy_execution_selection_call("backend")
    _state._backend = backend.lower()
    _record_legacy_execution_selection("backend")


def device(spec: str, *, precision: str | None = None) -> None:
    """Set device and optionally execution precision.

    Examples::

        fm.device("cpu")
        fm.device("cuda:0")
        fm.device("cuda:0", precision="single")
    """
    _check_legacy_execution_selection_call("device")
    spec = spec.lower()
    if spec == "cpu":
        _state._device = "cpu"
        _state._gpu_count = 0
        _state._device_index = None
    elif spec.startswith("cuda"):
        _state._device = "cuda"
        parts = spec.split(":")
        if len(parts) > 1:
            _state._device_index = int(parts[1])
        _state._gpu_count = 1
    elif spec == "gpu":
        _state._device = "gpu"
        _state._gpu_count = 1
    else:
        _state._device = spec
    if precision is not None:
        _state._precision = precision.lower()
    _record_legacy_execution_selection("device")
    if precision is not None:
        _record_legacy_execution_selection("precision")


def gpu(
    target: object = "auto",
    *,
    policy: str = "auto",
    allocation: str | None = None,
    min_vram_gib: float | None = None,
    min_vram_bytes: int | None = None,
) -> None:
    """Configure GPU target, smart selection policy, and allocation mode (ADR 0090).

    Lowers directly to canonical ``ComputeResources(gpu=GpuResources(...))``.
    Examples::

        fm.gpu("auto", policy="most_free_vram")
        fm.gpu("GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f")
        fm.gpu(["GPU-...", "GPU-..."], policy="least_utilized")
        fm.gpu(0)  # resolves local CUDA ordinal to canonical physical UUID
        with fm.reserve_gpu() as lease:
            fm.gpu(lease)
    """
    from fullmag.gpu_selection import GpuReservationLease, build_gpu_resources_from_target

    if _state._device == "cpu":
        raise ValueError(
            "execution_intent_conflict: GPU selection contradicts runtime_selection.device=cpu"
        )
    gpu_res = build_gpu_resources_from_target(
        target,  # type: ignore[arg-type]
        policy=policy,
        allocation=allocation,
        min_vram_gib=min_vram_gib,
        min_vram_bytes=min_vram_bytes,
    )
    existing_raw = _state._extra_runtime_metadata.get("compute_resources")
    if isinstance(existing_raw, dict):
        base = ComputeResources.from_ir(existing_raw)
        updated = ComputeResources(
            target=base.target,
            cpu=base.cpu,
            gpu=gpu_res,
            ram=base.ram,
            scratch=base.scratch,
            parallelism=base.parallelism,
            placement=base.placement,
        )
    else:
        updated = ComputeResources(gpu=gpu_res)

    if _state._device == "auto":
        _state._device = "gpu"
        _state._gpu_count = 1
    _state._device_index = None
    _state._extra_runtime_metadata["compute_resources"] = updated.to_ir()
    if isinstance(target, GpuReservationLease):
        _state._extra_runtime_metadata["gpu_reservation_owner_id"] = target.owner_id
    _record_legacy_execution_selection("resources")


def mode(execution_mode: str) -> None:
    """Set execution policy: ``"strict"``, ``"extended"``, or ``"hybrid"``."""
    _check_legacy_execution_selection_call("mode")
    normalized = str(execution_mode).strip().lower()
    if normalized not in {"strict", "extended", "hybrid"}:
        raise ValueError("execution_mode must be 'strict', 'extended', or 'hybrid'")
    _state._execution_mode = normalized
    _record_legacy_execution_selection("mode")


def threads(cpu_threads: int) -> None:
    """Set requested CPU thread count for the next run."""
    _check_legacy_execution_selection_call("threads")
    resolved = int(cpu_threads)
    if resolved < 1:
        raise ValueError("threads() requires cpu_threads >= 1")
    _state._cpu_threads = resolved
    _record_legacy_execution_selection("threads")


def parallel_execution(
    policy: ParallelExecutionPolicy | Mapping[str, object] | None = None,
    **kwargs: object,
) -> ParallelExecutionPolicy:
    """Set the policy for admitting independent work items.

    ``policy`` may be a :class:`ParallelExecutionPolicy` or an IR-shaped
    mapping.  Keyword arguments are a convenience for generated scripts.
    The policy controls admission targets; it does not replace the native
    runtime's process/thread limits.
    """
    if policy is not None and kwargs:
        raise TypeError("parallel_execution accepts either policy or keyword fields")
    candidate: ParallelExecutionPolicy | Mapping[str, object]
    candidate = kwargs if policy is None else policy
    resolved = ParallelExecutionPolicy.from_ir(candidate)
    _state._parallel_execution = resolved
    return resolved


def fem_geometry_order(
    order: Annotated[
        Literal["auto", "linear", "quadratic"], ParamMeta(scene_field="fem_geometry_order")
    ],
) -> None:
    """Choose one geometry order for all FEM materials independently of field order.

    Args:
        order: Use auto to inspect CAD, linear for chords or quadratic for a required curved map.
    """
    selected = validate_fem_geometry_order(order)
    if selected != _state._fem_geometry_order and (
        _state._declared_stages or _capture_binding.current().stages
    ):
        raise ValueError("Set fem_geometry_order before adding stages to the study")
    _state._fem_geometry_order = selected


def fem_magnetization_order(
    order: Annotated[Literal[1, 2], ParamMeta(scene_field="fem_magnetization_order")],
) -> None:
    """Choose the global FEM magnetization basis, independently of mesh and potential.

    The default is linear P1. Quadratic P2 requires FEM CPU double precision,
    Tet4 connectivity, one uniform magnet, exchange, Zeeman and Poisson
    demagnetization for PG-BB relaxation and driven frequency response.
    Curved geometry requires separate operator support.

    Args:
        order: Magnetization order, 1 for linear or 2 for quadratic. Geometry and potential stay unchanged.
    """
    selected = validate_fem_magnetization_order(order)
    if selected != _state._fem_magnetization_order and (
        _state._declared_stages or _capture_binding.current().stages
    ):
        raise ValueError("Set fem_magnetization_order before adding stages to the study")
    _state._fem_magnetization_order = selected


def fem_p2_formulation(
    formulation: Annotated[FemP2Formulation, ParamMeta(scene_field="fem_p2_formulation")],
) -> None:
    """Choose the P2 mass formulation before adding any stages.

    Set fem_magnetization_order(2) independently. The default is bernstein_lumped.
    lagrange_consistent selects tangent Newton equilibrium and a refined
    FP32 direct RF solve on FEM CPU with double precision. The default torque
    tolerance is 0.001 A/m. Use one uniform RF drive with zero phase and a
    preceding relaxation (equilibrium_source="relax").

    Args:
        formulation: bernstein_lumped or lagrange_consistent.
    """
    selected = validate_fem_p2_formulation(formulation)
    if selected != _state._fem_p2_formulation and (
        _state._declared_stages or _capture_binding.current().stages
    ):
        raise ValueError("Set fem_p2_formulation before adding stages to the study")
    _state._fem_p2_formulation = selected


def fem_bb_preconditioner(policy: str) -> str:
    """Set an explicit per-run GPU BB policy: auto, none, or exchange_mass."""
    if not isinstance(policy, str) or policy not in ("auto", "none", "exchange_mass"):
        raise ValueError("fem_bb_preconditioner must be auto, none, or exchange_mass")
    _state._fem_bb_preconditioner = policy
    return policy


def fem_demag_solver(
    *,
    solver: str = "CG",
    preconditioner: str = "AMG",
    rtol: float = 1e-8,
    atol: float | None = None,
    max_iterations: int = 500,
    print_level: int = 0,
    gpu_strategy: str = "auto",
    newton_workspace_bytes: int | None = None,
) -> FemLinearSolverPolicy:
    """Set the native FEM demag/Poisson linear-solver policy."""
    policy = FemLinearSolverPolicy(
        solver=solver,
        preconditioner=preconditioner,
        rtol=rtol,
        atol=atol,
        max_iterations=max_iterations,
        print_level=print_level,
        gpu_strategy=gpu_strategy,
        newton_workspace_bytes=newton_workspace_bytes,
    )
    _state._fem_demag_solver_policy = policy
    return policy


def cell(dx: float, dy: float, dz: float) -> None:
    """Set FDM cell size in meters."""
    _state._fdm = None
    _state._cell = (dx, dy, dz)


def fdm(
    *,
    default_cell: Sequence[float] | None = None,
    per_magnet: Mapping[str, FDMGrid] | None = None,
    demag: FDMDemag | None = None,
    boundary_correction: str | None = None,
    boundary_phi_floor: float | None = None,
    boundary_delta_min: float | None = None,
    projection_policy: str | None = None,
) -> FDM:
    """Set complete FDM hints, including native per-magnet grids."""
    warnings.warn(
        "study.fdm()/fm.fdm() is deprecated for ordinary FDM authoring; use "
        "body.mesh(cell_size=(dx, dy, dz)), "
        "study.universe.mesh(cell_size=(dx, dy, dz)), and study.demag()",
        DeprecationWarning,
        stacklevel=2,
    )
    policy = FDM(
        default_cell=default_cell,
        per_magnet=dict(per_magnet) if per_magnet is not None else None,
        demag=demag,
        projection_policy=projection_policy,
        boundary_correction=boundary_correction,
        boundary_phi_floor=boundary_phi_floor,
        boundary_delta_min=boundary_delta_min,
    )
    _state._fdm = policy
    if policy.default_cell is not None:
        _state._cell = policy.default_cell
    if policy.boundary_correction is not None:
        _state._boundary_correction = policy.boundary_correction
    return policy


def boundary_correction(mode: str) -> None:
    """Set FDM boundary correction mode.

    Parameters
    ----------
    mode : str
        ``"none"``  — standard binary mask (default).
        ``"volume"`` — T0: volume-fraction weighted exchange + demag (φ-weighted).
        ``"full"``   — T1: ECB boundary stencil + sparse demag correction (García-Cervera).
    """
    aliases = {"t0": "volume", "t1": "full"}
    normalized = aliases.get(str(mode).strip().lower(), str(mode).strip().lower())
    allowed = ("none", "volume", "full")
    if normalized not in allowed:
        raise ValueError(f"boundary_correction must be one of {allowed!r} (or 'T0'/'T1'), got {mode!r}")
    _state._boundary_correction = normalized


_PBC_AXIS_PAIR_IDS = ("x_faces", "y_faces", "z_faces")


def _periodic_pair_ids_for_axes(axes: tuple[bool, bool, bool]) -> list[str]:
    return [pair_id for pair_id, enabled in zip(_PBC_AXIS_PAIR_IDS, axes) if enabled]


def _sync_default_mesh_periodic_pair_ids_from_pbc(axes: tuple[bool, bool, bool]) -> None:
    pair_ids = _periodic_pair_ids_for_axes(axes)
    current = _state._default_mesh_spec.periodic_pair_ids
    if pair_ids:
        _state._default_mesh_spec.periodic_pair_ids = pair_ids
    elif current and all(pair_id in _PBC_AXIS_PAIR_IDS for pair_id in current):
        _state._default_mesh_spec.periodic_pair_ids = []


def pbc(
    x: bool = False,
    y: bool = False,
    z: bool = False,
    *,
    demag: Literal["open", "truncated_images", "periodic_airbox_k0"] = "open",
    images: tuple[int, int, int] | None = None,
) -> None:
    """Declare problem-level periodic boundary conditions along the given axes.

    For FEM, this also requests the matching periodic mesh pairs in the default
    mesh options. For FDM, ``demag="truncated_images"`` enables MuMax-style
    periodic image summation on supported FDM paths.

    Parameters
    ----------
    x, y, z : bool
        Set to ``True`` to make the corresponding axis periodic.
    demag : str
        ``"open"`` keeps the open-boundary FFT demag kernel. ``"truncated_images"``
        enables MuMax-style periodic image summation on the CPU FDM path.
        ``"periodic_airbox_k0"`` requests static k=0 FEM airbox demag PBC.
    images : tuple[int, int, int] | None
        Optional image counts for truncated-images demag. ``None`` uses backend defaults.
    """
    axes = (bool(x), bool(y), bool(z))
    if not any(axes):
        if demag != "open" or images is not None:
            raise ValueError("pbc demag/images require at least one periodic axis")
        _state._pbc = None
    else:
        _state._pbc = FdmPbc(axes=axes, demag=demag, image_counts=images)
    _sync_default_mesh_periodic_pair_ids_from_pbc(axes)


def _configure_object_mesh_defaults(
    *,
    cell_size: Sequence[float] | None = None,
    hmax: float | str | None = None,
    hmin: float | None = None,
    maximum_element_size: float | str | None = None,
    minimum_element_size: float | None = None,
    order: int | None = None,
    source: str | None = None,
    calibrate_for: str | None = None,
    size_preset: str | None = None,
    algorithm_2d: int | None = None,
    algorithm_3d: int | None = None,
    optimize: str | None = None,
    optimize_iterations: int | None = None,
    smoothing_steps: int | None = None,
    size_factor: float | None = None,
    size_from_curvature: int | None = None,
    curvature_factor: float | None = None,
    growth_rate: float | None = None,
    maximum_element_growth_rate: float | None = None,
    narrow_regions: int | None = None,
    narrow_region_resolution: float | None = None,
    interface_maximum_element_size: float | None = None,
    interface_hmax: float | None = None,
    interface_thickness: float | None = None,
    transition_distance: float | str | None = None,
    transition_growth: float | None = None,
    boundary_layer_count: int | None = None,
    boundary_layer_thickness: float | None = None,
    boundary_layer_stretching: float | None = None,
    boundary_layer_target_surface_tags: Sequence[int] | None = None,
    boundary_layer_target_curve_tags: Sequence[int] | None = None,
    boundary_layer_target_surface_selectors: Sequence[Mapping[str, object]] | None = None,
    boundary_layer_target_curve_selectors: Sequence[Mapping[str, object]] | None = None,
    compute_quality: bool | None = None,
    per_element_quality: bool | None = None,
    periodic_pair_ids: Sequence[str] | None = None,
) -> None:
    """Configure shared default mesher settings for magnetic objects in the flat API."""
    if cell_size is not None:
        if any(
            value is not None
            for value in (hmax, hmin, maximum_element_size, minimum_element_size)
        ) or replace(_state._default_mesh_spec, periodic_pair_ids=[]).is_configured():
            raise ValueError(
                "cell_size cannot be combined with maximum_element_size, "
                "minimum_element_size, hmax, hmin, or other FEM mesh controls"
            )
        vector = as_vector3(cell_size, "study.objects.mesh.defaults.cell_size")
        for index, component in enumerate(vector):
            require_positive(
                component,
                f"study.objects.mesh.defaults.cell_size[{index}]",
            )
        _state._default_fdm_cell_size = vector
        return
    if _state._default_fdm_cell_size is not None:
        raise ValueError(
            "maximum_element_size and other FEM mesh controls cannot be combined "
            "with cell_size"
        )
    resolved_hmax, resolved_hmin, resolved_growth_rate = _coalesce_mesh_size_controls(
        hmax=hmax,
        hmin=hmin,
        maximum_element_size=maximum_element_size,
        minimum_element_size=minimum_element_size,
        growth_rate=growth_rate,
        maximum_element_growth_rate=maximum_element_growth_rate,
    )
    _validate_mesh_control_values(
        maximum_element_size=resolved_hmax,
        minimum_element_size=resolved_hmin,
        growth_rate=resolved_growth_rate,
        narrow_regions=narrow_regions,
        context="study.objects.mesh.defaults",
    )
    if resolved_hmax is not None:
        _state._default_mesh_spec.hmax = resolved_hmax
        _state._hmax = resolved_hmax
    if resolved_hmin is not None:
        _state._default_mesh_spec.hmin = resolved_hmin
    if order is not None:
        _state._default_mesh_spec.order = order
        _state._fem_order = order
    if source is not None:
        _state._default_mesh_spec.source = source
        _state._mesh_source = source
    if calibrate_for is not None:
        _state._default_mesh_spec.calibrate_for = _normalize_mesh_calibration(calibrate_for)
    if size_preset is not None:
        _state._default_mesh_spec.size_preset = _normalize_mesh_preset(size_preset)
    if algorithm_2d is not None:
        _state._default_mesh_spec.algorithm_2d = algorithm_2d
    if algorithm_3d is not None:
        _state._default_mesh_spec.algorithm_3d = algorithm_3d
    if optimize is not None:
        _state._default_mesh_spec.optimize_method = optimize
    if optimize_iterations is not None:
        _state._default_mesh_spec.optimize_iterations = optimize_iterations
    if smoothing_steps is not None:
        _state._default_mesh_spec.smoothing_steps = smoothing_steps
    if size_factor is not None:
        _state._default_mesh_spec.size_factor = size_factor
    if size_from_curvature is not None:
        _state._default_mesh_spec.size_from_curvature = size_from_curvature
    if curvature_factor is not None:
        _state._default_mesh_spec.curvature_factor = float(curvature_factor)
    if resolved_growth_rate is not None:
        _state._default_mesh_spec.growth_rate = resolved_growth_rate
    if narrow_regions is not None:
        _state._default_mesh_spec.narrow_regions = narrow_regions
    if narrow_region_resolution is not None:
        _state._default_mesh_spec.narrow_region_resolution = float(narrow_region_resolution)
    resolved_interface_maximum_element_size = (
        interface_maximum_element_size
        if interface_maximum_element_size is not None
        else interface_hmax
    )
    if resolved_interface_maximum_element_size is not None:
        require_positive(
            float(resolved_interface_maximum_element_size),
            "study.objects.mesh.defaults.interface_maximum_element_size",
        )
        _state._default_mesh_spec.interface_hmax = float(
            resolved_interface_maximum_element_size
        )
    if interface_thickness is not None:
        require_positive(float(interface_thickness), "study.objects.mesh.defaults.interface_thickness")
        _state._default_mesh_spec.interface_thickness = float(interface_thickness)
    if transition_distance is not None:
        _state._default_mesh_spec.transition_distance = _normalize_transition_distance_value(
            transition_distance,
            context="study.objects.mesh.defaults.transition_distance",
            allow_zero=True,
        )
    if transition_growth is not None:
        require_positive(float(transition_growth), "study.objects.mesh.defaults.transition_growth")
        _state._default_mesh_spec.transition_growth = float(transition_growth)
    if boundary_layer_count is not None:
        count = int(boundary_layer_count)
        if count < 1:
            raise ValueError("study.objects.mesh.defaults.boundary_layer_count must be >= 1")
        _state._default_mesh_spec.boundary_layer_count = count
    if boundary_layer_thickness is not None:
        require_positive(
            float(boundary_layer_thickness),
            "study.objects.mesh.defaults.boundary_layer_thickness",
        )
        _state._default_mesh_spec.boundary_layer_thickness = float(boundary_layer_thickness)
    if boundary_layer_stretching is not None:
        require_positive(
            float(boundary_layer_stretching),
            "study.objects.mesh.defaults.boundary_layer_stretching",
        )
        _state._default_mesh_spec.boundary_layer_stretching = float(boundary_layer_stretching)
    if boundary_layer_target_surface_tags is not None:
        _state._default_mesh_spec.boundary_layer_target_surface_tags = _normalize_int_tags(
            boundary_layer_target_surface_tags,
            context="study.objects.mesh.defaults.boundary_layer_target_surface_tags",
        )
    if boundary_layer_target_curve_tags is not None:
        _state._default_mesh_spec.boundary_layer_target_curve_tags = _normalize_int_tags(
            boundary_layer_target_curve_tags,
            context="study.objects.mesh.defaults.boundary_layer_target_curve_tags",
        )
    if boundary_layer_target_surface_selectors is not None:
        _state._default_mesh_spec.boundary_layer_target_surface_selectors = _normalize_selector_list(
            boundary_layer_target_surface_selectors,
            context="study.objects.mesh.defaults.boundary_layer_target_surface_selectors",
        )
    if boundary_layer_target_curve_selectors is not None:
        _state._default_mesh_spec.boundary_layer_target_curve_selectors = _normalize_selector_list(
            boundary_layer_target_curve_selectors,
            context="study.objects.mesh.defaults.boundary_layer_target_curve_selectors",
        )
    if compute_quality is not None:
        _state._default_mesh_spec.compute_quality = compute_quality
        _state._default_mesh_spec.compute_quality_configured = True
    if per_element_quality is not None:
        _state._default_mesh_spec.per_element_quality = per_element_quality
        _state._default_mesh_spec.per_element_quality_configured = True
    if periodic_pair_ids is not None:
        normalized_pair_ids = [
            require_non_empty(str(pair_id), "study.objects.mesh.defaults.periodic_pair_ids")
            for pair_id in periodic_pair_ids
        ]
        if not normalized_pair_ids:
            raise ValueError("study.objects.mesh.defaults.periodic_pair_ids must not be empty")
        _state._default_mesh_spec.periodic_pair_ids = normalized_pair_ids


def object_mesh_defaults(*args: object, **kwargs: object) -> None:
    raise _mesh_api_migration_error(
        "fm.object_mesh_defaults(...)",
        "study.objects.mesh.defaults(...)",
    )


def mesh(
    *,
    hmax: float | str | None = None,
    hmin: float | None = None,
    maximum_element_size: float | str | None = None,
    minimum_element_size: float | None = None,
    order: int | None = None,
    source: str | None = None,
    calibrate_for: str | None = None,
    size_preset: str | None = None,
    algorithm_2d: int | None = None,
    algorithm_3d: int | None = None,
    optimize: str | None = None,
    optimize_iterations: int | None = None,
    smoothing_steps: int | None = None,
    size_factor: float | None = None,
    size_from_curvature: int | None = None,
    curvature_factor: float | None = None,
    growth_rate: float | None = None,
    maximum_element_growth_rate: float | None = None,
    narrow_regions: int | None = None,
    narrow_region_resolution: float | None = None,
    compute_quality: bool | None = None,
    per_element_quality: bool | None = None,
) -> None:
    raise _mesh_api_migration_error(
        "fm.mesh(...)",
        "study.objects.mesh.defaults(...) or body.mesh(...)",
    )


def hmax(val: float | str) -> None:
    """Compatibility alias for ``fm.object_mesh_defaults(hmax=...)``."""
    raise _mesh_api_migration_error("fm.hmax(...)", "body.mesh(...) or study.objects.mesh.defaults(...)")


def fem_order(order: int) -> None:
    """Compatibility alias for ``fm.object_mesh_defaults(order=...)``."""
    raise _mesh_api_migration_error("fm.fem_order(...)", "body.mesh(...) or study.objects.mesh.defaults(...)")


def build_mesh() -> None:
    """Materialize the shared FEM mesh asset for the current flat-script model."""
    _state._default_mesh_spec.build_requested = True
    if _capture_binding.current().enabled:
        return
    _build_explicit_mesh_assets(_include_mesh_ir=False)


def build_domain_mesh() -> None:
    """Materialize one shared-domain FEM mesh from the current airbox, object defaults and object overrides."""
    build_mesh()


def _canonical_mesh_source_path(source: str | Path, *, label: str) -> str:
    """Normalize authored mesh paths for portable IR and script round-trips.

    Mesh-source strings are part of the cross-platform authoring contract.  A
    native ``str(Path(...))`` leaks Windows backslashes into JSON and generated
    scripts, making the same declaration differ between Windows and POSIX
    hosts.  Keep the path relative/absolute as authored while using forward
    separators, which are accepted by ``Path`` on both platforms.
    """
    raw = str(source)
    if not raw.strip():
        raise ValueError(f"{label} source must not be empty")
    return str(Path(raw)).replace("\\", "/")


def domain_mesh(
    source: str | Path,
    *,
    region_markers: Any,
    object_region_markers: Any | None = None,
    marker_owners: Any | None = None,
) -> None:
    """Attach an explicit shared-domain FEM mesh asset.

    Parameters
    ----------
    source : str or Path
        Path to a precomputed shared-domain mesh asset (currently `.json` MeshIR).
    region_markers : mapping | sequence
        Magnetic-region marker table. Accepted forms:
        `{"left": 1, "right": 2}`,
        `[("left", 1), ("right", 2)]`,
        or `[{"geometry_name": "left", "marker": 1}, ...]`.
    object_region_markers : mapping | sequence, optional
        Authored object-region marker table for precomputed conformal region
        splits. These markers must already exist in the mesh element marker
        array; Fullmag does not synthesize conformal region markers from shapes.
    """
    if _curved_mesh_owners():
        raise ValueError("woodpile_shell cannot be combined with a domain mesh source")
    rendered_source = _canonical_mesh_source_path(source, label="domain_mesh")
    # Physical eligibility is checked on the complete Problem, after all
    # objects/stages are declared. A pure observation mesh has no magnetic map.
    normalized_region_markers = _normalize_domain_region_marker_table(
        region_markers, label="region_markers", allow_empty=True)
    normalized_object_region_markers = (
        _normalize_domain_region_marker_table(
            object_region_markers,
            label="object_region_markers", allow_empty=True,
        )
        if object_region_markers is not None
        else None
    )
    if normalized_object_region_markers:
        region_marker_ids = {
            int(entry["marker"])
            for entry in normalized_region_markers
        }
        for entry in normalized_object_region_markers:
            marker = int(entry["marker"])
            if marker in region_marker_ids:
                raise ValueError(
                    f"object_region_markers marker {marker} duplicates a region_markers marker"
                )
    normalized_marker_owners = None
    if marker_owners is not None:
        from fullmag.runtime.domain_mesh_source import normalize_shared_domain_mesh_source
        declaration = {
            "kind": "explicit", "source": rendered_source,
            "region_markers": normalized_region_markers, "marker_owners": marker_owners,
        }
        if normalized_object_region_markers is not None:
            declaration["object_region_markers"] = normalized_object_region_markers
        normalized_marker_owners = normalize_shared_domain_mesh_source(declaration)["marker_owners"]


    _state._domain_mesh_source = rendered_source
    _state._domain_region_markers = normalized_region_markers
    _state._domain_object_region_markers = normalized_object_region_markers
    _state._domain_marker_owners = normalized_marker_owners


def frozen_magnetic_submesh(
    source: str | Path,
    *,
    region_markers: Any,
    air_mesh_source: str | Path | None = None,
) -> None:
    """Use a frozen magnetic submesh source when building the FEM airbox domain."""
    rendered_source = _canonical_mesh_source_path(
        source,
        label="frozen_magnetic_submesh",
    )
    payload: dict[str, object] = {
        "mesh_source": rendered_source,
        "region_markers": _normalize_domain_region_markers(region_markers),
    }
    if air_mesh_source is not None:
        rendered_air_source = _canonical_mesh_source_path(
            air_mesh_source,
            label="frozen_magnetic_submesh air_mesh",
        )
        payload["air_mesh_source"] = rendered_air_source
    _state._frozen_magnetic_submesh_source = payload


def interactive(enabled: bool = True) -> None:
    """Request that the launcher keep the session open after the run.

    This is the script-owned counterpart of ``fullmag -i``.
    """
    _state._interactive = bool(enabled)


def wait_for_solve(enabled: bool = True) -> None:
    """Gate solver execution: parse/materialize → WAIT → user clicks Compute → solve.

    When enabled, the launcher pauses after mesh generation so the user can
    inspect the workspace in the GUI before committing to the solver.
    Supported for the interactive FDM and FEM solve paths. Mesh re-generation
    during the wait gate remains FEM-specific.
    """
    _state._wait_for_solve = bool(enabled)


def adaptive_mesh(
    enabled: bool = True,
    *,
    policy: str = "manual",
    indicator: str = "geometric_only",
    target_quantity: str = "auto",
    convergence_metric: str = "energy_delta",
    theta: float = 0.3,
    h_min: float | None = None,
    h_max: float | None = None,
    max_passes: int = 5,
    error_tolerance: float | None = None,
    chunk_until_seconds: float | None = None,
    steps_per_pass: int | None = None,
) -> None:
    """Configure FEM adaptive mesh policy metadata for the runtime/orchestrator.

    This call is declarative: it stores the requested adaptive-mesh policy
    in runtime metadata so the control room and future orchestration layers
    can inspect it. Current runtimes may ignore parts of this payload until
    the full AFEM execution loop is enabled.
    """
    if policy not in {"manual", "auto"}:
        raise ValueError("adaptive_mesh policy must be 'manual' or 'auto'")
    if indicator not in {
        "geometric_only",
        "micromagnetics_hybrid",
        "magnetostatic_potential",
        "frequency_domain_modal",
    }:
        raise ValueError(
            "adaptive_mesh indicator must be one of "
            "{'geometric_only','micromagnetics_hybrid','magnetostatic_potential','frequency_domain_modal'}"
        )
    if target_quantity not in {
        "auto",
        "h_demag_gradient",
        "phi_jump",
        "exchange_length",
        "mode_amplitude",
    }:
        raise ValueError(
            "adaptive_mesh target_quantity must be one of "
            "{'auto','h_demag_gradient','phi_jump','exchange_length','mode_amplitude'}"
        )
    if convergence_metric not in {
        "energy_delta",
        "max_torque_delta",
        "solution_change",
        "eigenfrequency_delta",
    }:
        raise ValueError(
            "adaptive_mesh convergence_metric must be one of "
            "{'energy_delta','max_torque_delta','solution_change','eigenfrequency_delta'}"
        )
    if theta <= 0.0 or theta > 1.0:
        raise ValueError("adaptive_mesh theta must satisfy 0 < theta <= 1")
    if max_passes < 0:
        raise ValueError("adaptive_mesh max_passes must be >= 0")
    if h_min is not None and h_min <= 0.0:
        raise ValueError("adaptive_mesh h_min must be positive")
    if h_max is not None and h_max <= 0.0:
        raise ValueError("adaptive_mesh h_max must be positive")
    if h_min is not None and h_max is not None and h_min > h_max:
        raise ValueError("adaptive_mesh h_min must be <= h_max")
    if error_tolerance is not None and error_tolerance <= 0.0:
        raise ValueError("adaptive_mesh error_tolerance must be positive")
    if chunk_until_seconds is not None and chunk_until_seconds <= 0.0:
        raise ValueError("adaptive_mesh chunk_until_seconds must be positive")
    if steps_per_pass is not None and steps_per_pass <= 0:
        raise ValueError("adaptive_mesh steps_per_pass must be > 0")

    _state._adaptive_mesh = {
        "enabled": bool(enabled),
        "policy": policy,
        "indicator": indicator,
        "target_quantity": target_quantity,
        "convergence_metric": convergence_metric,
        "theta": float(theta),
        "h_min": h_min,
        "h_max": h_max,
        "max_passes": int(max_passes),
        "error_tolerance": error_tolerance,
        "chunk_until_seconds": chunk_until_seconds,
        "steps_per_pass": steps_per_pass,
    }


def runtime_metadata(key: str, value: object) -> None:
    """Attach script-owned runtime metadata to the exported problem."""
    normalized_key = require_non_empty(str(key), "runtime_metadata key")
    if normalized_key == "static_field_probe":
        raise ValueError("use study.stages.add_static_probe() to declare a static field probe")
    if normalized_key in {"execution_profile", "execution_layers"}:
        raise ValueError(
            "execution profile metadata must be authored with "
            "study.execution_profile()"
        )
    _state._extra_runtime_metadata[normalized_key] = copy.deepcopy(value)


def dispersion_validation(validation: object) -> None:
    """Attach modal dispersion validation intent to the exported problem."""
    runtime_metadata(
        "dispersion_validation",
        serialize_dispersion_validation(validation),
    )


def k0_kittel_validation(validation: object) -> None:
    """Attach post-solve modal k=0 Kittel validation metadata."""
    warnings.warn(
        "k0_kittel_validation is post-solve validation metadata; "
        "use BiasFieldSweep to request a physical bias-field scan",
        DeprecationWarning,
        stacklevel=2,
    )
    runtime_metadata(
        "k0_kittel_validation",
        serialize_k0_kittel_validation(validation),
    )


def visualization(
    active_quantity_id: str | None = None,
    *,
    colormap: str | None = None,
    auto_contrast: bool | None = None,
    field_component: str | None = None,
    clip_enabled: bool | None = None,
    clip_axis: str | None = None,
    clip_position: float | None = None,
    render_mode: str | None = None,
    vector_density: int | None = None,
    vector_length_scale: float | None = None,
    vector_thickness: float | None = None,
    vector_alpha: float | None = None,
    vector_color_mode: str | None = None,
) -> None:
    """Declare initial global visualization settings for the control room.

    Parameters
    ----------
    active_quantity_id:
        Quantity to display on session open, e.g. ``"m"``, ``"h_eff"``.
    colormap:
        Colormap name: ``"viridis"``, ``"inferno"``, ``"magma"``,
        ``"coolwarm"``, ``"jet"``.
    auto_contrast:
        Enable automatic contrast/range scaling.
    field_component:
        Field component to show as surface colour: ``"x"``, ``"y"``, ``"z"``,
        ``"magnitude"``.
    clip_enabled:
        Enable the global clip plane.
    clip_axis:
        Clip plane normal axis: ``"x"``, ``"y"``, ``"z"``.
    clip_position:
        Clip plane position along the axis, 0–100 %.
    render_mode:
        Global mesh render preset: ``"surface"``, ``"wireframe"``,
        ``"surface+edges"``, ``"points"``.
    vector_density:
        Global vector glyph budget.
    vector_length_scale:
        Arrow length scale multiplier.
    vector_thickness:
        Arrow shaft thickness multiplier.
    vector_alpha:
        Arrow opacity, 0–1.
    vector_color_mode:
        Arrow coloring: ``"orientation"``, ``"x"``, ``"y"``, ``"z"``,
        ``"magnitude"``, ``"monochrome"``.
    """
    _VALID_CLIP_AXIS = {"x", "y", "z"}
    _VALID_RENDER_MODE = {"surface", "wireframe", "surface+edges", "points"}
    _VALID_VECTOR_COLOR_MODE = {"orientation", "x", "y", "z", "magnitude", "monochrome"}
    _VALID_FIELD_COMPONENT = {"x", "y", "z", "magnitude"}

    if active_quantity_id is not None and not isinstance(active_quantity_id, str):
        raise TypeError("active_quantity_id must be a string or None")
    if active_quantity_id is not None and not active_quantity_id.strip():
        raise ValueError("active_quantity_id must not be empty")

    def _set(key: str, value: object) -> None:
        if _state._visualization_hint is None:
            _state._visualization_hint = {}
        _state._visualization_hint[key] = value

    # Preserve existing sub-keys (airbox, geometry_hints) when updating.
    if active_quantity_id is not None:
        _set("active_quantity_id", active_quantity_id)
    else:
        if _state._visualization_hint is not None:
            _state._visualization_hint.pop("active_quantity_id", None)
            if not _state._visualization_hint:
                _state._visualization_hint = None
    if colormap is not None:
        _set("colormap", str(colormap))
    if auto_contrast is not None:
        _set("auto_contrast", bool(auto_contrast))
    if field_component is not None:
        fc = field_component.lower()
        if fc not in _VALID_FIELD_COMPONENT:
            raise ValueError(f"field_component must be one of {sorted(_VALID_FIELD_COMPONENT)}")
        _set("field_component", fc)
    if clip_enabled is not None:
        _set("clip_enabled", bool(clip_enabled))
    if clip_axis is not None:
        if clip_axis not in _VALID_CLIP_AXIS:
            raise ValueError(f"clip_axis must be one of {sorted(_VALID_CLIP_AXIS)}")
        _set("clip_axis", clip_axis)
    if clip_position is not None:
        pos = float(clip_position)
        if not 0.0 <= pos <= 100.0:
            raise ValueError("clip_position must be between 0 and 100")
        _set("clip_position", pos)
    if render_mode is not None:
        if render_mode not in _VALID_RENDER_MODE:
            raise ValueError(f"render_mode must be one of {sorted(_VALID_RENDER_MODE)}")
        _set("render_mode", render_mode)
    if vector_density is not None:
        vd = int(vector_density)
        if vd < 1:
            raise ValueError("vector_density must be a positive integer")
        _set("vector_density", vd)
    if vector_length_scale is not None:
        _set("vector_length_scale", float(vector_length_scale))
    if vector_thickness is not None:
        _set("vector_thickness", float(vector_thickness))
    if vector_alpha is not None:
        _set("vector_alpha", float(vector_alpha))
    if vector_color_mode is not None:
        if vector_color_mode not in _VALID_VECTOR_COLOR_MODE:
            raise ValueError(
                f"vector_color_mode must be one of {sorted(_VALID_VECTOR_COLOR_MODE)}"
            )
        _set("vector_color_mode", vector_color_mode)


def _mesh_source_root() -> Path:
    if _state._script_source_root is not None:
        return _state._script_source_root
    return Path.cwd()


def _collect_flat_geometries() -> list[object]:
    return [handle._resolved_geometry() for handle in _state._magnets] + list(_state._auxiliary_geometries)


def _resolve_flat_fem_hint() -> FEM | None:
    s = _state
    if s._fem_geometry_order is not None:
        backend, _ = _parallel_execution_lane(s._extra_runtime_metadata, s._backend, s._device)
        if backend != "fem":
            raise ValueError("fem_geometry_order requires an explicit FEM backend")
        if any(owner._mesh_spec.order not in (None, 1)
               for owner in [*s._magnets, *s._auxiliary_mesh_owners.values()]):
            raise ValueError("fem_geometry_order requires Tet4 connectivity (order=1)")
    if (s._fem_demag_solver_policy is not None
            and s._fem_demag_solver_policy.newton_workspace_bytes is not None
            and s._fem_p2_formulation != "lagrange_consistent"):
        raise ValueError("newton_workspace_bytes requires lagrange_consistent")
    if s._fem_p2_formulation is not None and s._fem_magnetization_order != 2:
        raise ValueError("fem_p2_formulation requires fem_magnetization_order(2)")
    if s._fem_magnetization_order is not None:
        backend, _ = _parallel_execution_lane(s._extra_runtime_metadata, s._backend, s._device)
        if backend != "fem":
            raise ValueError("fem_magnetization_order requires an explicit FEM backend")
        if any(
            owner._mesh_spec.order not in (None, 1)
            for owner in [*s._magnets, *s._auxiliary_mesh_owners.values()]
        ):
            raise ValueError("fem_magnetization_order requires Tet4 connectivity (order=1) on every object")

    def _mesh_api_explicitly_declared() -> bool:
        if s._domain_mesh_source is not None:
            return True
        if s._frozen_magnetic_submesh_source is not None:
            return True
        if s._default_mesh_spec.is_configured() or s._default_mesh_spec.build_requested:
            return True
        if s._default_mesh_spec.operations or s._default_mesh_spec.size_fields:
            return True
        for handle in [*s._magnets, *s._auxiliary_mesh_owners.values()]:
            if (
                handle._mesh_spec.is_configured()
                or handle._mesh_spec.build_requested
                or handle._mesh_spec.operations
                or handle._mesh_spec.size_fields
            ):
                return True
        return False

    fem_backend_requested = (
        s._backend in {"fem", "hybrid"}
        or s._fem_magnetization_order is not None or s._fem_geometry_order is not None
    )
    explicit_mesh_api = _mesh_api_explicitly_declared()
    if s._backend == "fdm" and (
        s._domain_mesh_source is None
        and s._frozen_magnetic_submesh_source is None
        and s._hmax is None
        and s._fem_order is None
        and s._mesh_source is None
        and s._default_mesh_spec.hmax is None
        and s._default_mesh_spec.order is None
        and s._default_mesh_spec.source is None
        and not s._default_mesh_spec.build_requested
        and not any(
            h._mesh_spec.hmax is not None
            or h._mesh_spec.order is not None
            or h._mesh_spec.source is not None
            or h._mesh_spec.build_requested
            for h in [*s._magnets, *s._auxiliary_mesh_owners.values()]
        )
    ):
        return None
    if not fem_backend_requested and not explicit_mesh_api:
        # Pure FDM/auto paths with no FEM mesh declarations should not be
        # forced through FEM maximum-element-size validation.
        return None

    def _explicit_object_hmaxs() -> list[float | str]:
        values: list[float | str] = []
        for handle in [*s._magnets, *s._auxiliary_mesh_owners.values()]:
            if handle._mesh_spec.hmax is not None:
                values.append(handle._mesh_spec.hmax)
        return values

    explicit_specs = [handle._mesh_spec for handle in [*s._magnets, *s._auxiliary_mesh_owners.values()] if handle._mesh_spec.is_configured()]
    build_requested = any(handle._mesh_spec.build_requested for handle in [*s._magnets, *s._auxiliary_mesh_owners.values()])
    operation_specs = [handle._mesh_spec for handle in [*s._magnets, *s._auxiliary_mesh_owners.values()] if handle._mesh_spec.operations]
    default_spec = s._default_mesh_spec
    build_requested = build_requested or default_spec.build_requested
    study_surface = s._api_surface == "study"
    explicit_domain_mesh = s._domain_mesh_source is not None
    frozen_magnetic_submesh = s._frozen_magnetic_submesh_source is not None
    default_mesh_declared = (
        default_spec.is_configured()
        or bool(default_spec.operations)
        or bool(default_spec.size_fields)
    )

    if study_surface:
        candidate_specs = [default_spec] if default_mesh_declared else []
    else:
        candidate_specs = explicit_specs or ([default_spec] if default_spec.is_configured() else [])
    if operation_specs and not candidate_specs:
        candidate_specs = operation_specs
    if build_requested and not candidate_specs:
        candidate_specs = [default_spec]

    if candidate_specs:
        shared_hmax = candidate_specs[0].hmax
        if not study_surface:
            explicit_hmaxs = [spec.hmax for spec in candidate_specs if spec.hmax is not None]
            if explicit_hmaxs:
                if all(isinstance(value, (int, float)) for value in explicit_hmaxs):
                    shared_hmax = max(float(value) for value in explicit_hmaxs)
                elif len({str(value) for value in explicit_hmaxs}) == 1:
                    shared_hmax = explicit_hmaxs[0]
                else:
                    raise ValueError(
                        "Per-geometry FEM maximum_element_size values currently support either all-numeric values "
                        "or one shared symbolic value (for example, all 'auto')."
                    )
    else:
        shared_hmax = s._hmax
    shared_order = candidate_specs[0].order if candidate_specs and candidate_specs[0].order is not None else s._fem_order
    shared_source = candidate_specs[0].source if candidate_specs else s._mesh_source

    if not study_surface:
        for spec in candidate_specs[1:]:
            if (
                spec.order is not None and spec.order != shared_order
            ) or (
                spec.source is not None and spec.source != shared_source
            ):
                raise ValueError(
                    "Per-geometry FEM mesh order/source settings are not yet supported in the flat-script IR. "
                    "Use one shared order/source for all geometries in this script."
                )

    # Binding a verified artifact changes the source of the realized mesh,
    # but must preserve the authored airbox and object sizing rules.
    shared_domain_sizing = (
        study_surface
        and s._study_universe is not None
        and (not explicit_domain_mesh or s._active_mesh_artifact is not None)
        and shared_source is None
    )

    def _resolve_object_base_hmax() -> float | str | None:
        explicit_hmaxs = _explicit_object_hmaxs()
        if isinstance(shared_hmax, (int, float)):
            return float(shared_hmax)
        if shared_hmax == "auto":
            return "auto"
        if explicit_hmaxs and all(isinstance(value, (int, float)) for value in explicit_hmaxs):
            return max(float(value) for value in explicit_hmaxs)
        if explicit_hmaxs and len(set(explicit_hmaxs)) == 1 and explicit_hmaxs[0] == "auto":
            return "auto"
        return None

    resolved_hmax = shared_hmax
    resolved_fem_hint_hmax: float | str | None = None
    if shared_domain_sizing:
        strict_domain_requirements = build_requested and not explicit_domain_mesh
        airbox_hmax = s._study_universe.airbox_hmax
        resolved_hmax = _resolve_object_base_hmax()
        if default_spec.hmax is not None and airbox_hmax is not None:
            resolved_fem_hint_hmax = float(airbox_hmax)
        if airbox_hmax is None:
            has_shared_base_hmax = isinstance(shared_hmax, (int, float)) or shared_hmax == "auto"
            if strict_domain_requirements and not has_shared_base_hmax:
                raise ValueError(
                    "Generated shared-domain FEM mesh requires an explicit airbox maximum_element_size. "
                    "Set study.universe.mesh(maximum_element_size=...)."
                )
            if resolved_hmax is None:
                resolved_hmax = "auto"
            emit_progress(
                "No explicit airbox maximum_element_size provided for generated shared-domain FEM mesh; "
                "falling back to implicit base mesh size"
            )
        missing_object_hmax = [
            handle._name for handle in s._magnets if handle._mesh_spec.hmax is None
        ] if default_spec.hmax is None else []
        if missing_object_hmax:
            if strict_domain_requirements:
                missing_names = ", ".join(repr(name) for name in missing_object_hmax)
                raise ValueError(
                    "Generated shared-domain FEM mesh requires an explicit object maximum_element_size for every "
                    "magnetic geometry unless study.objects.mesh.defaults(maximum_element_size=...) is set. "
                    f"Missing maximum_element_size for: {missing_names}."
                )
            emit_progress(
                "No explicit per-object maximum_element_size for all magnetic geometries; "
                "using implicit auto object mesh size as compatibility fallback"
            )
            if resolved_hmax is None:
                resolved_hmax = "auto"
        if isinstance(resolved_hmax, (int, float)):
            emit_progress(
                "Using magnetic-domain base mesh size "
                f"({resolved_hmax * 1e9:.2f} nm)"
            )
        if airbox_hmax is not None:
            emit_progress(
                "Using airbox maximum element size "
                f"({float(airbox_hmax) * 1e9:.2f} nm)"
            )
    elif resolved_hmax is None and study_surface:
        explicit_hmaxs = _explicit_object_hmaxs()
        if explicit_hmaxs:
            if all(isinstance(value, (int, float)) for value in explicit_hmaxs):
                resolved_hmax = max(float(value) for value in explicit_hmaxs)
                emit_progress(
                    "Using the coarsest explicit object maximum_element_size as the mesh base size "
                    f"({resolved_hmax * 1e9:.2f} nm)"
                )
            elif len(set(explicit_hmaxs)) == 1 and explicit_hmaxs[0] == "auto":
                resolved_hmax = "auto"

    if resolved_hmax is None and (
        shared_source is not None or explicit_domain_mesh or frozen_magnetic_submesh
    ):
        # A prebuilt mesh source does not need a generator-side maximum_element_size, but the
        # current FEM hint contract still requires one numeric placeholder.
        resolved_hmax = 5e-9

    if resolved_hmax is None and shared_source is None:
        # Keep legacy scripts runnable: when no explicit FEM mesh size is
        # provided, derive it from material exchange length heuristics.
        resolved_hmax = "auto"
        emit_progress(
            "No explicit FEM mesh maximum_element_size configured; falling back to implicit auto mesh-size heuristic"
        )

    # Resolve "auto" sentinel → exchange-length-based float (or elastic-solid default when elastic_only)
    if resolved_hmax == "auto":
        if not s._magnets and any(h._elasticity is not None for h in s._solids):
            resolved_hmax = 5e-9
        else:
            resolved_hmax = _estimate_auto_hmax()
    if resolved_fem_hint_hmax == "auto":
        if not s._magnets and any(h._elasticity is not None for h in s._solids):
            resolved_fem_hint_hmax = 5e-9
        else:
            resolved_fem_hint_hmax = _estimate_auto_hmax()

    return FEM(
        order=shared_order if shared_order is not None else 1,
        magnetization_order=s._fem_magnetization_order,
        p2_formulation=s._fem_p2_formulation,
        geometry_order=s._fem_geometry_order,
        hmax=resolved_fem_hint_hmax if resolved_fem_hint_hmax is not None else resolved_hmax,
        mesh=shared_source,
        demag_solver_policy=s._fem_demag_solver_policy,
        gpu_bb_preconditioner=s._fem_bb_preconditioner,
    )


def _mesh_spec_declares_override(spec: _MeshSpecState) -> bool:
    # In the flat DSL, neutral values have never selected the shared FEM mesh.
    # The study DSL preserves them as explicit per-object policy overrides.
    return spec.is_configured(preserve_neutral=_state._api_surface == "study")


def _mesh_spec_to_metadata(
    spec: _MeshSpecState, *, preserve_neutral: bool = False,
) -> dict[str, object]:
    _validate_layered_mesh_spec(
        spec,
        context="mesh",
        require_complete=True,
    )
    payload: dict[str, object] = {}
    if spec.hmax is not None:
        payload["hmax"] = spec.hmax
        payload["maximum_element_size"] = spec.hmax
    if spec.hmin is not None:
        payload["hmin"] = spec.hmin
        payload["minimum_element_size"] = spec.hmin
    if spec.order is not None:
        payload["order"] = spec.order
    if spec.source is not None:
        payload["source"] = spec.source
    if spec.calibrate_for is not None:
        payload["calibrate_for"] = spec.calibrate_for
    if spec.size_preset is not None:
        payload["size_preset"] = spec.size_preset
    if spec.build_requested:
        payload["build_requested"] = True
    if spec.algorithm_2d is not None:
        payload["algorithm_2d"] = spec.algorithm_2d
    if spec.algorithm_3d is not None:
        payload["algorithm_3d"] = spec.algorithm_3d
    if spec.optimize_method is not None:
        payload["optimize"] = spec.optimize_method
    if spec.optimize_iterations is not None and spec.optimize_iterations != 1:
        payload["optimize_iterations"] = spec.optimize_iterations
    if spec.smoothing_steps is not None and spec.smoothing_steps != 1:
        payload["smoothing_steps"] = spec.smoothing_steps
    if spec.size_factor is not None and not math.isclose(spec.size_factor, 1.0):
        payload["size_factor"] = spec.size_factor
    if spec.size_from_curvature is not None and spec.size_from_curvature != 0:
        payload["size_from_curvature"] = spec.size_from_curvature
    if spec.curvature_factor is not None:
        payload["curvature_factor"] = spec.curvature_factor
    if spec.growth_rate is not None:
        payload["growth_rate"] = spec.growth_rate
        payload["maximum_element_growth_rate"] = spec.growth_rate
    if spec.narrow_regions is not None and spec.narrow_regions != 0:
        payload["narrow_regions"] = spec.narrow_regions
    if spec.narrow_region_resolution is not None:
        payload["narrow_region_resolution"] = spec.narrow_region_resolution
    if spec.interface_hmax is not None:
        payload["interface_hmax"] = spec.interface_hmax
    if spec.interface_thickness is not None:
        payload["interface_thickness"] = spec.interface_thickness
    if spec.transition_distance is not None:
        payload["transition_distance"] = spec.transition_distance
    if spec.transition_growth is not None:
        payload["transition_growth"] = spec.transition_growth
    if spec.edge_hmax is not None:
        payload["edge_hmax"] = spec.edge_hmax
    if spec.edge_thickness is not None:
        payload["edge_thickness"] = spec.edge_thickness
    if spec.edge_transition_distance is not None:
        payload["edge_transition_distance"] = spec.edge_transition_distance
    if spec.corner_hmax is not None:
        payload["corner_hmax"] = spec.corner_hmax
    if spec.corner_extent is not None:
        payload["corner_extent"] = spec.corner_extent
    if spec.corner_transition_distance is not None:
        payload["corner_transition_distance"] = spec.corner_transition_distance
    if spec.boundary_layer_count is not None:
        payload["boundary_layer_count"] = spec.boundary_layer_count
    if spec.boundary_layer_thickness is not None:
        payload["boundary_layer_thickness"] = spec.boundary_layer_thickness
    if spec.boundary_layer_stretching is not None:
        payload["boundary_layer_stretching"] = spec.boundary_layer_stretching
    if spec.boundary_layer_target_surface_tags is not None:
        payload["boundary_layer_target_surface_tags"] = list(spec.boundary_layer_target_surface_tags)
    if spec.boundary_layer_target_curve_tags is not None:
        payload["boundary_layer_target_curve_tags"] = list(spec.boundary_layer_target_curve_tags)
    if spec.boundary_layer_target_surface_selectors is not None:
        payload["boundary_layer_target_surface_selectors"] = [
            dict(selector) for selector in spec.boundary_layer_target_surface_selectors
        ]
    if spec.boundary_layer_target_curve_selectors is not None:
        payload["boundary_layer_target_curve_selectors"] = [
            dict(selector) for selector in spec.boundary_layer_target_curve_selectors
        ]
    if spec.compute_quality_configured:
        payload["compute_quality"] = bool(spec.compute_quality)
    elif spec.compute_quality:
        payload["compute_quality"] = True
    if spec.per_element_quality_configured:
        payload["per_element_quality"] = bool(spec.per_element_quality)
    elif spec.per_element_quality:
        payload["per_element_quality"] = True
    if spec.size_fields:
        payload["size_fields"] = list(spec.size_fields)
    if spec.mesh_strategy is not None:
        payload["mesh_strategy"] = spec.mesh_strategy
    if spec.through_thickness_elements is not None:
        payload["through_thickness_elements"] = spec.through_thickness_elements
    if spec.through_thickness_distribution is not None:
        payload["through_thickness_distribution"] = spec.through_thickness_distribution
    if spec.through_thickness_element_ratio is not None:
        payload["through_thickness_element_ratio"] = spec.through_thickness_element_ratio
    if spec.through_thickness_symmetric:
        payload["through_thickness_symmetric"] = True
    if spec.sweep_face_meshing is not None:
        payload["sweep_face_meshing"] = spec.sweep_face_meshing
    if spec.topology is not None:
        payload["topology"] = spec.topology
    if spec.sweep_direction is not None:
        payload["sweep_direction"] = spec.sweep_direction
    if spec.element_family is not None:
        payload["element_family"] = spec.element_family
    if spec.transition_policy is not None:
        payload["transition_policy"] = spec.transition_policy
    if spec.exact_layer_count is not None:
        payload["exact_layer_count"] = spec.exact_layer_count
    if spec.periodic_pair_ids:
        payload["periodic_pair_ids"] = list(spec.periodic_pair_ids)
    if spec.operations:
        payload["operations"] = [
            {"kind": operation.kind, "params": copy.deepcopy(operation.params)}
            for operation in spec.operations
        ]
    if preserve_neutral:
        for name, default in _NEUTRAL_OBJECT_MESH_CONTROLS.items():
            value = getattr(spec, name)
            if _is_default_mesh_control(value, default):
                payload[name] = default
            elif value is not None:
                payload[name] = value
    return payload


def _curved_mesh_owners() -> dict[MagnetHandle, dict[str, str]]:
    """Keep the same ownership in the workflow and the mesh archive fingerprint."""
    return {
        handle: {
            "geometry": handle._resolved_geometry().geometry_name,
            "object_id": handle.object_id or handle._name,
        }
        for handle in _state._magnets
        if any(op.kind in CURVED_OPERATIONS for op in handle._mesh_spec.operations)
    }


def _collect_mesh_workflow_metadata() -> dict[str, object] | None:
    owners = [*_state._magnets, *_state._auxiliary_mesh_owners.values()]
    configured_handles = [handle for handle in owners if _mesh_spec_declares_override(handle._mesh_spec)]
    study_surface = _state._api_surface == "study"
    explicit_domain_mesh = _state._domain_mesh_source is not None
    frozen_magnetic_submesh = _state._frozen_magnetic_submesh_source is not None
    curved_owners = _curved_mesh_owners()
    if curved_owners and _state._backend == "fdm":
        raise ValueError("curved mesh operations require FEM")
    operations = []
    for handle in owners:
        for operation in handle._mesh_spec.operations:
            operations.append(
                {
                    **curved_owners.get(handle, {"geometry": handle._name}),
                    "kind": operation.kind,
                    "params": copy.deepcopy(operation.params),
                }
            )
    if _state._default_mesh_spec.operations:
        for operation in _state._default_mesh_spec.operations:
            operations.append(
                {
                    "geometry": "*",
                    "kind": operation.kind,
                    "params": dict(operation.params),
                }
            )
    build_requested = _state._default_mesh_spec.build_requested or any(
        handle._mesh_spec.build_requested for handle in [*_state._magnets, *_state._auxiliary_mesh_owners.values()]
    )
    explicit_mesh_api = bool(
        configured_handles
        or _state._default_mesh_spec.is_configured()
        or build_requested
        or operations
        or explicit_domain_mesh
        or frozen_magnetic_submesh
    )
    automatic: dict[str, object] = {}
    if _state._automatic_airbox is not None:
        automatic["airbox"] = dict(_state._automatic_airbox)
    if _state._automatic_mesh_objects:
        automatic["body_object_ids"] = sorted(_state._automatic_mesh_objects)
        forced = sorted(object_id for object_id, force in _state._automatic_mesh_objects.items() if force)
        if forced:
            automatic["forced_body_object_ids"] = forced
    if not explicit_mesh_api and not automatic:
        return None
    if automatic and _state._backend == "fdm":
        raise ValueError("automatic mesh preparation requires the FEM backend")
    fem_hint = _resolve_flat_fem_hint()

    # Collect MeshOptions from specs
    if study_surface:
        primary_spec = _state._default_mesh_spec
    else:
        all_specs = configured_handles + [_state._default_mesh_spec] if not configured_handles else configured_handles
        primary_spec = all_specs[0]._mesh_spec if hasattr(all_specs[0], "_mesh_spec") else all_specs[0]
        if hasattr(primary_spec, "_mesh_spec"):
            primary_spec = primary_spec._mesh_spec
    mesh_options = {}
    if primary_spec.algorithm_2d is not None:
        mesh_options["algorithm_2d"] = primary_spec.algorithm_2d
    if primary_spec.algorithm_3d is not None:
        mesh_options["algorithm_3d"] = primary_spec.algorithm_3d
    if primary_spec.hmin is not None:
        mesh_options["hmin"] = primary_spec.hmin
        mesh_options["minimum_element_size"] = primary_spec.hmin
    if primary_spec.hmax is not None:
        mesh_options["maximum_element_size"] = primary_spec.hmax
    if primary_spec.calibrate_for is not None:
        mesh_options["calibrate_for"] = primary_spec.calibrate_for
    if primary_spec.size_preset is not None:
        mesh_options["size_preset"] = primary_spec.size_preset
    if primary_spec.optimize_method is not None:
        mesh_options["optimize"] = primary_spec.optimize_method
    if primary_spec.optimize_iterations is not None and primary_spec.optimize_iterations != 1:
        mesh_options["optimize_iterations"] = primary_spec.optimize_iterations
    if primary_spec.smoothing_steps is not None and primary_spec.smoothing_steps != 1:
        mesh_options["smoothing_steps"] = primary_spec.smoothing_steps
    if primary_spec.size_factor is not None and primary_spec.size_factor != 1.0:
        mesh_options["size_factor"] = primary_spec.size_factor
    if primary_spec.size_from_curvature is not None and primary_spec.size_from_curvature > 0:
        mesh_options["size_from_curvature"] = primary_spec.size_from_curvature
    if primary_spec.curvature_factor is not None:
        mesh_options["curvature_factor"] = primary_spec.curvature_factor
    if primary_spec.growth_rate is not None:
        mesh_options["growth_rate"] = primary_spec.growth_rate
        mesh_options["maximum_element_growth_rate"] = primary_spec.growth_rate
    if primary_spec.narrow_regions is not None and primary_spec.narrow_regions > 0:
        mesh_options["narrow_regions"] = primary_spec.narrow_regions
    if primary_spec.narrow_region_resolution is not None:
        mesh_options["narrow_region_resolution"] = primary_spec.narrow_region_resolution
    if primary_spec.compute_quality_configured:
        mesh_options["compute_quality"] = bool(primary_spec.compute_quality)
    elif primary_spec.compute_quality:
        mesh_options["compute_quality"] = True
    if primary_spec.per_element_quality_configured:
        mesh_options["per_element_quality"] = bool(primary_spec.per_element_quality)
    elif primary_spec.per_element_quality:
        mesh_options["per_element_quality"] = True
    if primary_spec.size_fields:
        mesh_options["size_fields"] = list(primary_spec.size_fields)
    if primary_spec.mesh_strategy is not None:
        mesh_options["mesh_strategy"] = primary_spec.mesh_strategy
    if primary_spec.through_thickness_elements is not None:
        mesh_options["through_thickness_elements"] = primary_spec.through_thickness_elements
    if primary_spec.through_thickness_distribution is not None:
        mesh_options["through_thickness_distribution"] = primary_spec.through_thickness_distribution
    if primary_spec.through_thickness_element_ratio is not None:
        mesh_options["through_thickness_element_ratio"] = primary_spec.through_thickness_element_ratio
    if primary_spec.through_thickness_symmetric:
        mesh_options["through_thickness_symmetric"] = True
    if primary_spec.sweep_face_meshing is not None:
        mesh_options["sweep_face_meshing"] = primary_spec.sweep_face_meshing
    if primary_spec.sweep_direction is not None:
        mesh_options["sweep_direction"] = primary_spec.sweep_direction
    if primary_spec.periodic_pair_ids:
        mesh_options["periodic_pair_ids"] = list(primary_spec.periodic_pair_ids)
    if primary_spec.boundary_layer_count is not None:
        mesh_options["boundary_layer_count"] = primary_spec.boundary_layer_count
    if primary_spec.boundary_layer_thickness is not None:
        mesh_options["boundary_layer_thickness"] = primary_spec.boundary_layer_thickness
    if primary_spec.boundary_layer_stretching is not None:
        mesh_options["boundary_layer_stretching"] = primary_spec.boundary_layer_stretching
    if primary_spec.boundary_layer_target_surface_tags is not None:
        mesh_options["boundary_layer_target_surface_tags"] = list(
            primary_spec.boundary_layer_target_surface_tags
        )
    if primary_spec.boundary_layer_target_curve_tags is not None:
        mesh_options["boundary_layer_target_curve_tags"] = list(
            primary_spec.boundary_layer_target_curve_tags
        )
    if primary_spec.boundary_layer_target_surface_selectors is not None:
        mesh_options["boundary_layer_target_surface_selectors"] = [
            dict(selector)
            for selector in primary_spec.boundary_layer_target_surface_selectors
        ]
    if primary_spec.boundary_layer_target_curve_selectors is not None:
        mesh_options["boundary_layer_target_curve_selectors"] = [
            dict(selector)
            for selector in primary_spec.boundary_layer_target_curve_selectors
        ]

    per_geometry = []
    has_local_rules = any(
        f["kind"] == "LocalRule" for candidate in configured_handles for f in candidate._mesh_spec.size_fields
    )
    if has_local_rules and _state._backend == "fdm":
        raise ValueError("local mesh rules require FEM, local FDM refinement is unavailable")
    for handle in [*_state._magnets, *_state._auxiliary_mesh_owners.values()]:
        entry = {
            "geometry": (handle._resolved_geometry().geometry_name
                         if isinstance(handle, MagnetHandle) and handle._geometry_name is not None
                         and handle._geometry_name != f"{handle._name}_geom"
                         else handle._name),
            "mode": "custom" if _mesh_spec_declares_override(handle._mesh_spec) else "inherit",
        }
        entry.update(_mesh_spec_to_metadata(handle._mesh_spec, preserve_neutral=study_surface))
        if handle in curved_owners:
            entry.update(curved_owners[handle])
        if has_local_rules:
            entry["object_id"] = (getattr(handle, "_object_id", None)
                                  or _state._auxiliary_geometry_object_ids.get(handle._name)
                                  or handle._name)
        per_geometry.append(entry)

    mesh_workflow = {
        "explicit_mesh_api": True,
        "build_requested": build_requested,
        "build_target": (
            "domain"
            if (_state._study_universe is not None or explicit_domain_mesh or frozen_magnetic_submesh)
            else "mesh"
        ),
        "fem": fem_hint.to_mesh_ir() if fem_hint is not None else None,
        "operations": operations,
        "mesh_options": mesh_options if mesh_options else None,
        "default_mesh": _mesh_spec_to_metadata(_state._default_mesh_spec),
        "per_geometry": per_geometry,
    }
    if automatic:
        mesh_workflow["automatic"] = automatic
    if explicit_domain_mesh:
        mesh_workflow["domain_mesh_mode"] = "explicit_shared_domain_mesh"
        mesh_workflow["domain_mesh_source"] = _state._domain_mesh_source
        mesh_workflow["domain_region_markers"] = list(_state._domain_region_markers or [])
        if _state._domain_marker_owners is not None:
            mesh_workflow["domain_marker_owners"] = copy.deepcopy(_state._domain_marker_owners)
        reference = _state._extra_runtime_metadata.get("fem_domain_mesh")
        if (
            isinstance(reference, Mapping)
            and Path(str(reference.get("source", ""))).resolve()
            == Path(_state._domain_mesh_source).resolve()
            and isinstance(reference.get("sha256"), str)
            and _is_sha256_hex(reference["sha256"])
        ):
            mesh_workflow["domain_mesh_sha256"] = reference["sha256"]
        if _state._domain_object_region_markers is not None:
            mesh_workflow["domain_object_region_markers"] = list(
                _state._domain_object_region_markers
            )
    elif frozen_magnetic_submesh:
        mesh_workflow["domain_mesh_mode"] = "generated_frozen_magnetic_submesh"
        mesh_workflow["frozen_magnetic_submesh_source"] = dict(
            _state._frozen_magnetic_submesh_source or {}
        )
    elif _state._study_universe is not None:
        mesh_workflow["domain_mesh_mode"] = "generated_shared_domain_mesh"
    return mesh_workflow


def _archive_object_mesh_metadata(
    spec: _MeshSpecState, competing_controls: set[str],
) -> dict[str, object]:
    modern = _state._api_surface == "study"
    payload = _mesh_spec_to_metadata(spec, preserve_neutral=modern)
    if not modern:
        return payload
    if not spec.is_configured() or _state._automatic_airbox is not None or _state._automatic_mesh_objects:
        # Even neutral settings may select a custom policy or suppress automatic sizing.
        return payload
    for name, neutral in _NEUTRAL_OBJECT_MESH_CONTROLS.items():
        if name not in competing_controls and _is_default_mesh_control(payload.get(name), neutral):
            # Archives written before explicit neutral controls omitted this key.
            # With no competing value, Gmsh uses the same fallback.
            del payload[name]
    return payload


def _current_mesh_authoring_document() -> dict[str, object]:
    geometries = _collect_flat_geometries()
    geometry_payloads: list[dict[str, object]] = []
    for geometry in geometries:
        payload = dict(geometry.to_ir())
        source = payload.get("source")
        if isinstance(source, str):
            source_path = Path(source).expanduser()
            if not source_path.is_absolute():
                primary_source = _mesh_source_root() / source_path
                if not primary_source.is_file():
                    env_session_dir = os.environ.get("FULLMAG_SESSION_DIR")
                    if env_session_dir:
                        session_candidate = Path(env_session_dir) / source_path
                        if session_candidate.is_file():
                            primary_source = session_candidate
                source_path = primary_source
            if source_path.is_file():
                import hashlib

                payload["source_sha256"] = hashlib.sha256(source_path.read_bytes()).hexdigest()
        geometry_payloads.append(payload)
    fem_hint = _resolve_flat_fem_hint()
    if (
        _state._domain_mesh_source is not None
        and _state._backend != "fem"
        and not _state._default_mesh_spec.is_configured()
        and not any(handle._mesh_spec.is_configured() for handle in [*_state._magnets, *_state._auxiliary_mesh_owners.values()])
    ):
        fem_hint = None
    fem_payload = fem_hint.to_mesh_ir() if fem_hint is not None else None
    if isinstance(fem_payload, dict):
        fem_payload.pop("mesh", None)
        # The relaxation direction changes neither mesh authoring nor topology.
        fem_payload.pop("gpu_bb_preconditioner", None)
    owners = [*_state._magnets, *_state._auxiliary_mesh_owners.values()]
    mesh_specs = [_state._default_mesh_spec, *(owner._mesh_spec for owner in owners)]
    curved_owners = _curved_mesh_owners()
    competing_controls = {
        name for name, neutral in _NEUTRAL_OBJECT_MESH_CONTROLS.items()
        if any(
            (value := getattr(spec, name)) is not None and not _is_default_mesh_control(value, neutral)
            for spec in mesh_specs
        )
    }
    return {
        "geometries": geometry_payloads,
        "fem": fem_payload,
        "study_universe": (
            _state._study_universe.to_ir() if _state._study_universe is not None else None
        ),
        "default_mesh": _mesh_spec_to_metadata(_state._default_mesh_spec),
        "per_geometry_mesh": [
            {
                **curved_owners.get(handle, {"geometry": handle._name}),
                "mesh": _archive_object_mesh_metadata(handle._mesh_spec, competing_controls),
            }
            for handle in owners
        ],
        "periodic_boundary_conditions": (
            _state._pbc.to_ir() if _state._pbc is not None else None
        ),
        "object_regions": [
            region.to_ir()
            for handle in _state._magnets
            for region in handle._object_regions
        ],
    }


def _boundary_semantic_map(mesh: object) -> dict[str, int]:
    markers = getattr(mesh, "boundary_markers")
    roles = getattr(mesh, "facet_roles")
    result: dict[str, int] = {}
    for marker in sorted(set(int(value) for value in markers.tolist())):
        marker_roles = sorted(
            set(str(value) for value in roles[markers == marker].tolist())
        )
        role = marker_roles[0] if len(marker_roles) == 1 else "boundary"
        result[f"{role}_{marker}"] = marker
    return result


def _bind_mesh_artifact(
    artifact: object,
    source: Path,
) -> None:
    source_path = source.expanduser()
    _state._active_mesh_artifact = artifact
    _state._domain_mesh_source = str(source_path)
    _state._domain_region_markers = [dict(entry) for entry in artifact.region_markers]
    _state._domain_marker_owners = None
    _state._domain_object_region_markers = [
        dict(entry) for entry in artifact.object_region_markers
    ]
    _state._extra_runtime_metadata["mesh_persistence"] = {
        "source": str(source_path),
        "origin": (artifact.provenance or {}).get("origin", "native_load"),
        "topology_fingerprint": artifact.topology_fingerprint,
        "authoring_fingerprint": artifact.authoring_fingerprint,
    }
    source_sha256 = getattr(artifact, "source_sha256", None)
    if (
        source_path.suffix == ".fullmag-mesh"
        and isinstance(source_sha256, str)
        and _is_sha256_hex(source_sha256)
    ):
        reference = {
            "source": str(source_path.resolve()),
            "sha256": source_sha256,
            "build_requested": bool(_state._default_mesh_spec.build_requested),
        }
        _state._extra_runtime_metadata["fem_domain_mesh"] = reference
        _state._extra_runtime_metadata["mesh_persistence"]["sha256"] = source_sha256
    else:
        _state._extra_runtime_metadata.pop("fem_domain_mesh", None)


def _clear_bound_mesh_artifact() -> None:
    _state._active_mesh_artifact = None
    _state._domain_mesh_source = None
    _state._domain_region_markers = None
    _state._domain_marker_owners = None
    _state._domain_object_region_markers = None
    _state._extra_runtime_metadata.pop("mesh_persistence", None)
    _state._extra_runtime_metadata.pop("fem_domain_mesh", None)


def _is_sha256_hex(value: object) -> bool:
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(character in "0123456789abcdef" for character in value)
    )


def _build_explicit_mesh_assets(
    *,
    _include_mesh_ir: bool = True,
) -> dict[str, Any] | None:
    from fullmag.meshing.persistence import MeshArtifact, mesh_authoring_fingerprint, mesh_inputs_match

    active = _state._active_mesh_artifact
    if isinstance(active, MeshArtifact) and not mesh_inputs_match(
        active.authoring_document, _current_mesh_authoring_document()
    ):
        # A second Build after an edit must not reuse a stale in-memory result.
        # Keep imported sources pinned so a mismatch cannot regenerate them.
        if _state._domain_mesh_source is not None:
            raise ValueError("Mesh authoring changed after import. Load a matching mesh before Build.")
        _state._active_mesh_artifact = active = None
    if isinstance(active, MeshArtifact):
        domain_asset: dict[str, object] = {
            "mesh_source": str(_state._domain_mesh_source) if _state._domain_mesh_source else None,
            "mesh": (
                active.mesh.to_ir(active.mesh_name)
                if _include_mesh_ir
                else None
            ),
            "region_markers": [dict(entry) for entry in active.region_markers],
            "object_region_markers": [dict(entry) for entry in active.object_region_markers],
        }
        if active.build_report is not None:
            domain_asset["build_report"] = dict(active.build_report)
        return {
            "fdm_grid_assets": [],
            "fem_mesh_assets": [],
            "fem_domain_mesh_asset": domain_asset,
        }
    geometries = _collect_flat_geometries()
    if not geometries:
        raise ValueError("No geometries defined — call fm.geometry(...) before build_mesh()")

    fem_hint = _resolve_flat_fem_hint()
    if fem_hint is None:
        raise ValueError(
            "No FEM mesh configuration available. Set study.objects.mesh.defaults(...), call body.mesh(...), "
            "or choose the FEM backend before build_mesh()."
        )

    resolved_geometries = [
        resolve_geometry_sources(geometry, source_root=_mesh_source_root())
        for geometry in geometries
    ]
    realized_domain_meshes: list[tuple[object, list[dict[str, object]], object | None]] = []
    discretization_kwargs: dict[str, Any] = {"fem": fem_hint}
    if _state._cell is not None:
        discretization_kwargs["fdm"] = FDM(cell=_state._cell)
    emit_progress("Building explicit FEM mesh asset")
    alias_to_object_id: dict[str, str] = {}
    for handle in _state._magnets:
        canonical = handle._name if handle.object_id is None else handle.object_id
        alias_to_object_id[canonical] = canonical
        alias_to_object_id[handle._name] = canonical
        alias_to_object_id[handle._resolved_geometry().geometry_name] = canonical
    for aux_geom_name, aux_oid in _state._auxiliary_geometry_object_ids.items():
        alias_to_object_id[aux_geom_name] = aux_oid
        alias_to_object_id[aux_oid] = aux_oid
    spacer_kinds_by_pair, vcma_interface_hints = compute_coaxial_spacer_metadata(
        alias_to_object_id=alias_to_object_id,
        tunnel_barriers=_state._tunnel_barriers,
        couplings=_state._couplings.items(),
        interfacial_anisotropies=_state._interfacial_anisotropies,
    )
    assets = build_geometry_assets_for_request(
        requested_backend=BackendTarget.FEM,
        geometries=resolved_geometries,
        geometry_object_ids={
            **_state._auxiliary_geometry_object_ids,
            **{
                handle._resolved_geometry().geometry_name: (
                    handle._name if handle.object_id is None else handle.object_id
                )
                for handle in _state._magnets
            },
        },
        body_material_fields={
            handle._resolved_geometry().geometry_name: {
                "Ms": float(handle.Ms),
                "Aex": float(handle.Aex),
                "alpha": float(handle.alpha),
                "Ku1": float(handle.Ku1 or 0.0),
                "anisotropy_axis": (
                    list(handle.anisU)
                    if handle.anisU is not None
                    and not isinstance(handle.anisU, MaterialParameterField)
                    else [0.0, 0.0, 1.0]
                ),
            }
            for handle in _state._magnets
            if handle.Ms is not None and handle.Aex is not None
        },
        auxiliary_geometry_roles=dict(_state._auxiliary_geometry_roles),
        spacer_kinds_by_pair=spacer_kinds_by_pair,
        vcma_interface_hints=vcma_interface_hints,
        discretization=DiscretizationHints(**discretization_kwargs),
        study_universe=(
            _state._study_universe.to_ir()
            if _state._study_universe is not None
            else None
        ),
        mesh_workflow=_collect_mesh_workflow_metadata(),
        object_regions=[
            region.to_ir()
            for handle in _state._magnets
            for region in handle._object_regions
        ],
        asset_cache=_state._geometry_asset_cache,
        # This is an internal state-owned cache.  The realized asset is
        # immutable from the world's perspective and is immediately consumed
        # by ``study.mesh``/runtime serialization; copying the full JSON CSR
        # payload on every cache hit makes large mixed meshes spend minutes in
        # ``copy.deepcopy`` before persistence even starts.
        _copy_cached_assets=False,
        _include_domain_mesh_ir=_include_mesh_ir,
        _realized_domain_mesh_sink=realized_domain_meshes,
    )
    if len(realized_domain_meshes) == 1:
        # ``build_geometry_assets_for_request`` must still return JSON MeshIR
        # for ProblemIR consumers, but keep the exact typed object for the
        # state-owned persistence path.  Rehydrating the just-built 800k-cell
        # CSR payload from JSON would repeat validation and native bridging.
        mesh, region_markers, build_report = realized_domain_meshes[0]
        certificate = getattr(mesh, "mixed_layer_topology_certificate", None)
        pure_prism_certificate = getattr(mesh, "pure_prism_topology_certificate", None)
        if certificate is not None:
            topology_fingerprint = str(certificate.topology_fingerprint)
        elif pure_prism_certificate is not None:
            topology_fingerprint = str(pure_prism_certificate["topology_fingerprint"])
        else:
            topology_fingerprint = str(mesh.topology_fingerprint_v3())
        authoring_document = _current_mesh_authoring_document()
        report_payload = None
        if build_report is not None:
            to_dict = getattr(build_report, "to_dict", None)
            if callable(to_dict):
                report_payload = dict(to_dict())
            elif isinstance(build_report, Mapping):
                report_payload = dict(build_report)
        if isinstance(build_report, Mapping):
            object_region_markers = [
                dict(entry)
                for entry in build_report.get("object_region_markers", [])
                if isinstance(entry, Mapping)
            ]
        else:
            object_region_markers = (
                [
                    dict(entry)
                    for entry in getattr(build_report, "object_region_markers", [])
                ]
                if build_report is not None
                else []
            )
        _state._active_mesh_artifact = MeshArtifact(
            mesh=mesh,
            mesh_name="study_domain",
            authoring_document=authoring_document,
            authoring_fingerprint=mesh_authoring_fingerprint(authoring_document),
            topology_fingerprint=topology_fingerprint,
            region_markers=[dict(entry) for entry in region_markers],
            object_region_markers=object_region_markers,
            boundary_map=_boundary_semantic_map(mesh),
            build_report=report_payload,
            provenance={"origin": "generated"},
        )
    _cache_mesh_quality_reports(assets)
    return assets


def _mesh_quality_report_from_ir(payload: Mapping[str, object]) -> object | None:
    from fullmag.meshing.gmsh_bridge import MeshQualityReport

    try:
        return MeshQualityReport(
            n_elements=int(payload["n_elements"]),
            sicn_min=float(payload["sicn_min"]),
            sicn_max=float(payload["sicn_max"]),
            sicn_mean=float(payload["sicn_mean"]),
            sicn_p5=float(payload["sicn_p5"]),
            sicn_histogram=[int(value) for value in payload.get("sicn_histogram", [])],
            gamma_min=float(payload["gamma_min"]),
            gamma_mean=float(payload["gamma_mean"]),
            gamma_histogram=[int(value) for value in payload.get("gamma_histogram", [])],
            volume_min=float(payload["volume_min"]),
            volume_max=float(payload["volume_max"]),
            volume_mean=float(payload["volume_mean"]),
            volume_std=float(payload["volume_std"]),
            avg_quality=float(payload["avg_quality"]),
            element_sicn=None,
            element_gamma=None,
        )
    except (KeyError, TypeError, ValueError):
        return None


def _quality_payload_for_mesh_ir(mesh_ir: Mapping[str, object]) -> object | None:
    raw_per_domain = mesh_ir.get("per_domain_quality")
    if not isinstance(raw_per_domain, Mapping):
        return None

    per_domain: dict[int, object] = {}
    for marker_raw, report_raw in raw_per_domain.items():
        if not isinstance(report_raw, Mapping):
            continue
        report = _mesh_quality_report_from_ir(report_raw)
        if report is None:
            continue
        try:
            marker = int(marker_raw)
        except (TypeError, ValueError):
            continue
        per_domain[marker] = report

    if not per_domain:
        return None
    if len(per_domain) == 1:
        return next(iter(per_domain.values()))
    return per_domain


def _cache_mesh_quality_reports(assets: dict[str, Any] | None) -> None:
    for handle in [*_state._magnets, *_state._auxiliary_mesh_owners.values()]:
        handle._last_mesh_quality = None

    if not isinstance(assets, dict):
        return

    handles_by_alias: dict[str, MagnetHandle | _AuxiliaryMeshOwner] = {}
    for handle in [*_state._magnets, *_state._auxiliary_mesh_owners.values()]:
        handles_by_alias[handle._name] = handle
        resolved = handle._resolved_geometry()
        geometry_name = getattr(resolved, "geometry_name", None)
        if isinstance(geometry_name, str) and geometry_name:
            handles_by_alias[geometry_name] = handle

    for entry in assets.get("fem_mesh_assets", []):
        if not isinstance(entry, Mapping):
            continue
        geometry_name = entry.get("geometry_name")
        mesh_payload = entry.get("mesh")
        if not isinstance(geometry_name, str) or not isinstance(mesh_payload, Mapping):
            continue
        handle = handles_by_alias.get(geometry_name)
        if handle is None and geometry_name.endswith("_geom"):
            handle = handles_by_alias.get(geometry_name[: -len("_geom")])
        if handle is None:
            continue
        handle._last_mesh_quality = _quality_payload_for_mesh_ir(mesh_payload)


# ---------------------------------------------------------------------------
# Geometry → MagnetHandle
# ---------------------------------------------------------------------------

def _validate_geometry_key(value: str | None) -> str | None:
    if value is not None and (
        not isinstance(value, str) or not value or value.strip() != value
    ):
        raise ValueError("geometry_name must be nonempty without surrounding whitespace")
    return value


def _require_unique_geometry_key(key: str, *, exclude: MagnetHandle | None = None) -> None:
    keys = [magnet._resolved_geometry().geometry_name
            for magnet in _state._magnets if magnet is not exclude]
    keys.extend(geometry.geometry_name for geometry in _state._auxiliary_geometries)
    if key in keys:
        raise ValueError(f"duplicate geometry key {key!r}")


def geometry(
    shape: object,
    name: str = "body",
    *,
    object_id: str | None = None,
    geometry_name: str | None = None,
) -> MagnetHandle:
    """Register a magnet and return its configuration handle.

    Returns a ``MagnetHandle`` on which to set material parameters::

        layer = fm.geometry(fm.Box(1e-6, 1e-6, 1e-8), name="py")
        layer.Ms  = 800e3
        layer.Aex = 13e-12

    Multiple calls register multiple magnets.

    In live mode (ADR 0068) re-running ``fm.geometry(..., name=X)`` for an
    existing magnet ``X`` replaces its shape and returns the same handle, so a
    notebook cell can be executed again without a duplicate-object error.
    """
    if _live_session_or_none() is not None:
        live_id = require_non_empty(object_id, "object_id") if object_id is not None else name
        for existing in _state._magnets:
            if live_id == (existing.object_id if existing.object_id is not None else existing._name):
                key = _validate_geometry_key(geometry_name)
                _require_unique_geometry_key(key or f"{existing._name}_geom", exclude=existing)
                existing._shape = shape
                existing._geometry_name = key
                return existing
    handle = MagnetHandle(shape, name, object_id=object_id, geometry_name=geometry_name)
    _require_unique_geometry_key(handle._resolved_geometry().geometry_name)
    resolved_id = handle.object_id if handle.object_id is not None else handle._name
    if resolved_id in _state._auxiliary_geometry_object_ids.values() or any(
        resolved_id == (magnet.object_id if magnet.object_id is not None else magnet._name)
        for magnet in _state._magnets
    ):
        raise ValueError(f"duplicate object_id {resolved_id!r}")
    _state._magnets.append(handle)
    return handle


def geometry_object(
    shape: object,
    name: str = "object",
    *,
    type: str = "geometry",
    object_id: str | None = None,
    geometry_name: str | None = None,
) -> object:
    """Register a non-magnetic geometry with an explicit physical object type.

    ``type=\"conductor\"`` is the canonical declaration for a solved-current
    heavy-metal or electrode domain.  Antenna masks remain available through
    :func:`antenna_object` and are deliberately kept a separate role.
    """
    normalized_type = require_non_empty(type, "type").strip().lower()
    if normalized_type not in {"geometry", "conductor", "electrode", "antenna", "solid"}:
        raise ValueError(
            "geometry_object(type=...) must be one of: geometry, conductor, electrode, antenna, solid"
        )
    key = _validate_geometry_key(geometry_name)
    resolved = shape
    if hasattr(resolved, "name"):
        import copy

        resolved = copy.copy(resolved)
        object.__setattr__(resolved, "name", key or require_non_empty(name, "name"))
    geometry_name = getattr(resolved, "geometry_name", None)
    if not isinstance(geometry_name, str) or not geometry_name:
        raise TypeError("geometry_object() requires a geometry with a geometry_name")
    _require_unique_geometry_key(geometry_name)
    resolved_id = (
        require_non_empty(object_id, "object_id") if object_id is not None else require_non_empty(name, "name")
    )
    if resolved_id in _state._auxiliary_geometry_object_ids.values() or any(
        resolved_id == (magnet.object_id if magnet.object_id is not None else magnet._name)
        for magnet in _state._magnets
    ):
        raise ValueError(f"duplicate object_id {resolved_id!r}")
    _state._auxiliary_geometries.append(resolved)
    _state._auxiliary_mesh_owners[geometry_name] = _AuxiliaryMeshOwner(resolved, geometry_name)
    _state._auxiliary_geometry_roles[geometry_name] = normalized_type
    _state._auxiliary_geometry_names[geometry_name] = require_non_empty(name, "name")
    _state._auxiliary_geometry_object_ids[geometry_name] = resolved_id
    if normalized_type == "antenna":
        _state._register_geometry_visualization_hint(
            geometry_name,
            {"role": "antenna", "display": "shaded_frame"},
        )
    else:
        _state._register_geometry_visualization_hint(
            geometry_name,
            {"role": normalized_type, "display": "shaded_frame"},
        )
    return resolved


def antenna_object(
    shape: object, name: str = "antenna", *, object_id: str | None = None, geometry_name: str | None = None
) -> object:
    """Register a non-magnetic geometry object for prescribed antenna masks."""
    return geometry_object(shape, name=name, type="antenna", object_id=object_id, geometry_name=geometry_name)


def solid(
    shape: object,
    *,
    name: str,
    object_id: str | None = None,
    geometry_name: str | None = None,
) -> SolidHandle:
    """Register a non-magnetic elastic solid object (``Omega_NM``) and return its handle."""
    resolved_shape = geometry_object(
        shape,
        name=name,
        type="solid",
        object_id=object_id,
        geometry_name=geometry_name,
    )
    geom_key = getattr(resolved_shape, "geometry_name")
    resolved_id = _state._auxiliary_geometry_object_ids[geom_key]
    mesh_owner = _state._auxiliary_mesh_owners[geom_key]
    handle = SolidHandle(
        shape=resolved_shape,
        name=require_non_empty(name, "name"),
        object_id=resolved_id,
        geometry_name=geom_key,
        mesh_owner=mesh_owner,
    )
    _state._solids.append(handle)
    return handle


# ---------------------------------------------------------------------------
# Solver
# ---------------------------------------------------------------------------

# Named demag refresh quality profiles.
# "exact" = every step (no interval), "balanced" = moderate, "fast" = aggressive skip.
_DEMAG_QUALITY_PROFILES: dict[str, float | None] = {
    "exact": None,          # refresh every RHS evaluation
    "balanced": 5e-13,      # ~0.5 ps cadence
    "fast": 2e-12,          # ~2 ps cadence — aggressive, may lose accuracy
}


def demag_quality(profile: str) -> None:
    """Set demag refresh cadence from a named quality profile.

    Parameters
    ----------
    profile : str
        One of ``"exact"``, ``"balanced"``, or ``"fast"``.

        * ``"exact"``    — recompute demag every RHS evaluation (no skip).
        * ``"balanced"`` — refresh every ~0.5 ps (``demag_interval_s = 5e-13``).
        * ``"fast"``     — refresh every ~2 ps (``demag_interval_s = 2e-12``).

    The FEM GPU accepts only ``"exact"``. On the FEM CPU a held field can add
    energy to a weakly damped magnet.
    """
    profile_lower = profile.lower()
    if profile_lower not in _DEMAG_QUALITY_PROFILES:
        allowed = ", ".join(sorted(_DEMAG_QUALITY_PROFILES))
        raise ValueError(
            f"Unknown demag quality profile {profile!r}. Choose from: {allowed}"
        )
    interval = _DEMAG_QUALITY_PROFILES[profile_lower]
    if interval is not None:
        _state._demag_interval_s = interval
    else:
        _state._demag_interval_s = None


def solver(
    *,
    fix_dt: float | None = None,
    dt_initial: float | None = None,
    dt_max: float | None = None,
    max_err: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    dt: float | None = None,
    max_error: float | None = None,
    dt_min: float | None = None,
    integrator: str | None = None,
    gamma: float | None = None,
    g: float | None = None,
    demag_interval_s: float | None = None,
) -> None:
    """Configure the time integrator.

    Parameters
    ----------
    fix_dt : float, optional
        Fixed timestep in seconds. Mutually exclusive with adaptive controls.
    dt_initial : float, optional
        Initial adaptive timestep. Omission is preserved and resolves to
        ``dt_min`` at runtime.
    max_err : float, optional
        Absolute maximum embedded vector error for adaptive stepping.
    dt_min : float, optional
        Minimum adaptive timestep in seconds.
    integrator : str, optional
        Integrator name: ``"heun"``, ``"rk4"``, ``"rk23"``, ``"rk45"``.
    gamma : float, optional
        Gyromagnetic ratio in Fullmag internal units of ``m / (A s)``.
    g : float, optional
        Electron ``g``-factor. When provided, Fullmag derives
        ``gamma = mu0 * g * mu_B / hbar``.
    """
    if all(
        value is None
        for value in (
            fix_dt,
            dt_initial,
            dt_max,
            max_err,
            adaptive_timestep,
            dt,
            max_error,
            dt_min,
            integrator,
            gamma,
            g,
            demag_interval_s,
        )
    ):
        _state._fixed_timestep = None
        _state._adaptive_timestep_policy = None
        _state._integrator = "auto"
        _state._demag_interval_s = None
        _state._gamma = None
        return

    if gamma is not None and g is not None:
        raise ValueError("solver() accepts either gamma=... or g=..., not both")
    if dt is not None and (fix_dt is not None or dt_initial is not None or max_err is not None):
        raise ValueError("deprecated dt cannot be mixed with fix_dt, dt_initial, or max_err")
    if max_error is not None and max_err is not None:
        raise ValueError("deprecated max_error cannot be mixed with max_err")
    if dt is not None or max_error is not None:
        warnings.warn(
            "solver(dt=..., max_error=...) is deprecated; use fix_dt or "
            "dt_initial/max_err",
            DeprecationWarning,
            stacklevel=2,
        )

    legacy_adaptive = max_error is not None
    if dt is not None:
        if legacy_adaptive:
            dt_initial = dt
        else:
            fix_dt = dt
    if max_error is not None:
        max_err = max_error

    convenience_adaptive_requested = any(
        value is not None for value in (dt_initial, dt_min, dt_max, max_err)
    )
    if adaptive_timestep is not None and (
        fix_dt is not None or convenience_adaptive_requested
    ):
        raise ValueError(
            "adaptive_timestep cannot be mixed with fixed or convenience adaptive controls"
        )
    if fix_dt is not None and convenience_adaptive_requested:
        raise ValueError("fix_dt is mutually exclusive with adaptive timestep controls")
    canonical_integrator = (
        INTEGRATOR_ALIASES.get(integrator, integrator) if integrator is not None else None
    )
    if canonical_integrator is not None and canonical_integrator not in SUPPORTED_INTEGRATORS:
        supported = ", ".join(sorted(SUPPORTED_INTEGRATORS))
        raise ValueError(f"integrator must be one of: {supported}")
    policy_was_requested = (
        fix_dt is not None
        or convenience_adaptive_requested
        or adaptive_timestep is not None
    )
    resolved_fixed_timestep = _state._fixed_timestep
    resolved_adaptive = _state._adaptive_timestep_policy
    if fix_dt is not None:
        require_positive(fix_dt, "fix_dt")
        resolved_fixed_timestep = float(fix_dt)
        resolved_adaptive = None
    elif convenience_adaptive_requested:
        previous_max_error = (
            resolved_adaptive
            if resolved_adaptive is not None
            and resolved_adaptive._tolerance_mode == "max_error"
            else None
        )
        resolved_max_err = (
            float(max_err)
            if max_err is not None
            else previous_max_error.atol
            if previous_max_error is not None
            else None
        )
        if resolved_max_err is None:
            raise ValueError("adaptive timestep controls require max_err")
        resolved_adaptive = AdaptiveTimestep._from_max_error(
            max_err=resolved_max_err,
            dt_initial=(
                dt_initial
                if dt_initial is not None
                else previous_max_error.dt_initial
                if previous_max_error is not None
                else None
            ),
            dt_min=(
                dt_min
                if dt_min is not None
                else previous_max_error.dt_min
                if previous_max_error is not None
                else 1e-15
            ),
            dt_max=(
                dt_max
                if dt_max is not None
                else previous_max_error.dt_max
                if previous_max_error is not None
                else None
            ),
        )
        resolved_fixed_timestep = None
    elif adaptive_timestep is not None:
        if not isinstance(adaptive_timestep, AdaptiveTimestep):
            raise TypeError("adaptive_timestep must be an AdaptiveTimestep")
        resolved_adaptive = adaptive_timestep
        resolved_fixed_timestep = None

    effective_integrator = canonical_integrator or _state._integrator or "auto"
    if (
        resolved_adaptive is not None
        and effective_integrator not in ADAPTIVE_INTEGRATORS
        and effective_integrator != "auto"
    ):
        raise ValueError("adaptive timestep requires rk23, rk45, or auto")

    resolved_demag_interval = _state._demag_interval_s
    if demag_interval_s is not None:
        resolved_demag_interval = require_positive(
            demag_interval_s, "demag_interval_s"
        )
    resolved_gamma = _state._gamma
    if gamma is not None:
        resolved_gamma = require_positive(gamma, "gamma")
    elif g is not None:
        require_positive(g, "g")
        resolved_gamma = require_positive(_gamma_from_g_factor(g), "derived gamma")

    # Commit only after the complete proposed configuration is valid.
    if policy_was_requested:
        _state._fixed_timestep = resolved_fixed_timestep
        _state._adaptive_timestep_policy = resolved_adaptive
    if canonical_integrator is not None:
        _state._integrator = canonical_integrator
    _state._demag_interval_s = resolved_demag_interval
    _state._gamma = resolved_gamma


# ---------------------------------------------------------------------------
# External fields
# ---------------------------------------------------------------------------

def _require_finite_field_scalar(raw_val: object, context: str) -> float:
    if isinstance(raw_val, bool) or not isinstance(raw_val, (int, float)):
        raise TypeError(f"{context} must be a real number, got {type(raw_val).__name__}")
    val = float(raw_val)
    if not math.isfinite(val):
        raise ValueError(f"{context} must be finite, got {raw_val!r}")
    return val


def b_ext(
    magnitude: Annotated[
        float | SweepParamRef,
        ParamMeta(unit="T", control="scientific_number", group="representation", scene_field="external_field"),
    ],
    by: Annotated[float | SweepParamRef | None, ParamMeta(unit="T", control="scientific_number", group="representation")] = None,
    bz: Annotated[float | SweepParamRef | None, ParamMeta(unit="T", control="scientific_number", group="representation")] = None,
    *,
    theta: Annotated[float | SweepParamRef | None, ParamMeta(unit="deg", group="representation")] = None,
    phi: Annotated[float | SweepParamRef | None, ParamMeta(unit="deg", group="representation")] = None,
    stage_id: str | None = None,
) -> None:
    """Set uniform external field **B** in Tesla (or bind symbolic sweep references inside ``study.sweep``).

    Two calling conventions:

    * **Cartesian** – ``fm.b_ext(bx, by, bz)``
    * **Spherical** – ``fm.b_ext(magnitude, theta=…, phi=…)``
      where *theta* is the polar angle from +z (degrees)
      and *phi* is the azimuthal angle from +x in the xy-plane (degrees).
    """
    import math

    has_sweep_ref = any(
        isinstance(arg, SweepParamRef) for arg in (magnitude, by, bz, theta, phi)
    )
    if has_sweep_ref and not _state._active_sweep_stack:
        raise ValueError(
            "SweepParamRef can only be passed to b_ext() inside a `with study.sweep(...) as sw:` block"
        )

    if _state._active_sweep_stack:
        frame = _state._active_sweep_stack[-1]
        if theta is not None or phi is not None:
            if by is not None or bz is not None:
                raise TypeError(
                    "Cannot mix positional (bx,by,bz) with keyword (theta,phi) arguments"
                )
            if isinstance(magnitude, SweepParamRef):
                if magnitude.si_unit != "A/m":
                    raise ValueError(
                        f"b_ext() magnitude axis {magnitude.axis_name!r} must have SI unit 'A/m', "
                        f"got {magnitude.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(magnitude, "interactions.zeeman.field_a_per_m")
                mag_expr: object = magnitude.token
                pilot_mag_t = magnitude.pilot_value_si * _MU_0
            else:
                pilot_mag_t = _require_finite_field_scalar(magnitude, "b_ext() magnitude")
                mag_expr = pilot_mag_t / _MU_0

            if isinstance(theta, SweepParamRef):
                if theta.si_unit != "rad":
                    raise ValueError(
                        f"b_ext() theta axis {theta.axis_name!r} must have SI unit 'rad', "
                        f"got {theta.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(theta, "interactions.zeeman.field_a_per_m")
                theta_expr: object = theta.token
                pilot_theta_rad = theta.pilot_value_si
            else:
                theta_deg = (
                    _require_finite_field_scalar(theta, "b_ext() theta")
                    if theta is not None
                    else 0.0
                )
                pilot_theta_rad = math.radians(theta_deg)
                theta_expr = pilot_theta_rad

            if isinstance(phi, SweepParamRef):
                if phi.si_unit != "rad":
                    raise ValueError(
                        f"b_ext() phi axis {phi.axis_name!r} must have SI unit 'rad', "
                        f"got {phi.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(phi, "interactions.zeeman.field_a_per_m")
                phi_expr: object = phi.token
                pilot_phi_rad = phi.pilot_value_si
            else:
                phi_deg = (
                    _require_finite_field_scalar(phi, "b_ext() phi")
                    if phi is not None
                    else 0.0
                )
                pilot_phi_rad = math.radians(phi_deg)
                phi_expr = pilot_phi_rad

            pilot_b = (
                pilot_mag_t * math.sin(pilot_theta_rad) * math.cos(pilot_phi_rad),
                pilot_mag_t * math.sin(pilot_theta_rad) * math.sin(pilot_phi_rad),
                pilot_mag_t * math.cos(pilot_theta_rad),
            )
            _state._b_ext = pilot_b
            frame.pilot_field_t = list(pilot_b)
            node_id = _allocate_pipeline_node_id("set_field", stage_id)
            frame.children.append(
                (
                    "set_field",
                    node_id,
                    "Set External Field",
                    {
                        "h_ext_spherical_si_expr": {
                            "magnitude_a_per_m": mag_expr,
                            "theta_rad": theta_expr,
                            "phi_rad": phi_expr,
                        }
                    },
                )
            )
            return

        if by is None or bz is None:
            raise TypeError("b_ext() requires either (bx, by, bz) or (magnitude, theta=…, phi=…)")
        expr_vals: list[object] = []
        pilot_vals: list[float] = []
        for idx, raw_val in enumerate((magnitude, by, bz)):
            if isinstance(raw_val, SweepParamRef):
                if raw_val.si_unit != "A/m":
                    raise ValueError(
                        f"b_ext() component {idx} axis {raw_val.axis_name!r} must have SI unit 'A/m', "
                        f"got {raw_val.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(raw_val, f"interactions.zeeman.field_a_per_m[{idx}]")
                expr_vals.append(raw_val.token)
                pilot_vals.append(raw_val.pilot_value_si * _MU_0)
            else:
                val_t = _require_finite_field_scalar(raw_val, f"b_ext() component {idx}")
                expr_vals.append(val_t / _MU_0)
                pilot_vals.append(val_t)
        _state._b_ext = (pilot_vals[0], pilot_vals[1], pilot_vals[2])
        frame.pilot_field_t = list(pilot_vals)
        node_id = _allocate_pipeline_node_id("set_field", stage_id)
        frame.children.append(
            (
                "set_field",
                node_id,
                "Set External Field",
                {"h_ext_a_per_m_expr": expr_vals},
            )
        )
        return

    if theta is not None or phi is not None:
        # Spherical mode: magnitude + angles
        if by is not None or bz is not None:
            raise TypeError(
                "Cannot mix positional (bx,by,bz) with keyword (theta,phi) arguments"
            )
        mag_t = _require_finite_field_scalar(magnitude, "b_ext() magnitude")
        theta_deg = (
            _require_finite_field_scalar(theta, "b_ext() theta")
            if theta is not None
            else 0.0
        )
        phi_deg = (
            _require_finite_field_scalar(phi, "b_ext() phi")
            if phi is not None
            else 0.0
        )
        _theta = math.radians(theta_deg)
        _phi = math.radians(phi_deg)
        bx = mag_t * math.sin(_theta) * math.cos(_phi)
        by_val = mag_t * math.sin(_theta) * math.sin(_phi)
        bz_val = mag_t * math.cos(_theta)
        _state._b_ext = (bx, by_val, bz_val)
    else:
        # Cartesian mode: b_ext(bx, by, bz)
        if by is None or bz is None:
            raise TypeError("b_ext() requires either (bx, by, bz) or (magnitude, theta=…, phi=…)")
        bx = _require_finite_field_scalar(magnitude, "b_ext() bx")
        by_val = _require_finite_field_scalar(by, "b_ext() by")
        bz_val = _require_finite_field_scalar(bz, "b_ext() bz")
        _state._b_ext = (bx, by_val, bz_val)


def h_ext(
    hx: float | SweepParamRef,
    hy: float | SweepParamRef | None = None,
    hz: float | SweepParamRef | None = None,
    *,
    theta_rad: float | SweepParamRef | None = None,
    phi_rad: float | SweepParamRef | None = None,
    stage_id: str | None = None,
) -> None:
    """Set uniform external magnetic field **H** in SI A/m (Cartesian or spherical SI radians).

    Two calling conventions:

    * **Cartesian** – ``h_ext(hx, hy, hz)`` in A/m
    * **Spherical SI** – ``h_ext(magnitude_a_per_m, theta_rad=…, phi_rad=…)``
      in A/m and radians (zero conversion drift for bit-exact SI round-trips).
    """
    import math

    has_sweep_ref = any(
        isinstance(arg, SweepParamRef) for arg in (hx, hy, hz, theta_rad, phi_rad)
    )
    if has_sweep_ref and not _state._active_sweep_stack:
        raise ValueError(
            "SweepParamRef can only be passed to h_ext() inside a `with study.sweep(...) as sw:` block"
        )
    if _state._active_sweep_stack:
        frame = _state._active_sweep_stack[-1]
        if theta_rad is not None or phi_rad is not None:
            if hy is not None or hz is not None:
                raise TypeError(
                    "Cannot mix positional (hx,hy,hz) with keyword (theta_rad,phi_rad) arguments"
                )
            if isinstance(hx, SweepParamRef):
                if hx.si_unit != "A/m":
                    raise ValueError(
                        f"h_ext() magnitude axis {hx.axis_name!r} must have SI unit 'A/m', "
                        f"got {hx.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(hx, "interactions.zeeman.field_a_per_m")
                mag_expr: object = hx.token
                pilot_mag_t = hx.pilot_value_si * _MU_0
            else:
                mag_si = _require_finite_field_scalar(hx, "h_ext() magnitude")
                mag_expr = mag_si
                pilot_mag_t = mag_si * _MU_0

            if isinstance(theta_rad, SweepParamRef):
                if theta_rad.si_unit != "rad":
                    raise ValueError(
                        f"h_ext() theta_rad axis {theta_rad.axis_name!r} must have SI unit 'rad', "
                        f"got {theta_rad.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(theta_rad, "interactions.zeeman.field_a_per_m")
                theta_expr: object = theta_rad.token
                pilot_theta_rad = theta_rad.pilot_value_si
            else:
                pilot_theta_rad = (
                    _require_finite_field_scalar(theta_rad, "h_ext() theta_rad")
                    if theta_rad is not None
                    else 0.0
                )
                theta_expr = pilot_theta_rad

            if isinstance(phi_rad, SweepParamRef):
                if phi_rad.si_unit != "rad":
                    raise ValueError(
                        f"h_ext() phi_rad axis {phi_rad.axis_name!r} must have SI unit 'rad', "
                        f"got {phi_rad.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(phi_rad, "interactions.zeeman.field_a_per_m")
                phi_expr: object = phi_rad.token
                pilot_phi_rad = phi_rad.pilot_value_si
            else:
                pilot_phi_rad = (
                    _require_finite_field_scalar(phi_rad, "h_ext() phi_rad")
                    if phi_rad is not None
                    else 0.0
                )
                phi_expr = pilot_phi_rad

            pilot_b = (
                pilot_mag_t * math.sin(pilot_theta_rad) * math.cos(pilot_phi_rad),
                pilot_mag_t * math.sin(pilot_theta_rad) * math.sin(pilot_phi_rad),
                pilot_mag_t * math.cos(pilot_theta_rad),
            )
            _state._b_ext = pilot_b
            frame.pilot_field_t = list(pilot_b)
            node_id = _allocate_pipeline_node_id("set_field", stage_id)
            frame.children.append(
                (
                    "set_field",
                    node_id,
                    "Set External Field",
                    {
                        "h_ext_spherical_si_expr": {
                            "magnitude_a_per_m": mag_expr,
                            "theta_rad": theta_expr,
                            "phi_rad": phi_expr,
                        }
                    },
                )
            )
            return

        if hy is None or hz is None:
            raise TypeError(
                "h_ext() requires either (hx, hy, hz) or (magnitude, theta_rad=…, phi_rad=…)"
            )
        expr_vals: list[object] = []
        pilot_vals_t: list[float] = []
        for idx, raw_val in enumerate((hx, hy, hz)):
            if isinstance(raw_val, SweepParamRef):
                if raw_val.si_unit != "A/m":
                    raise ValueError(
                        f"h_ext() component {idx} axis {raw_val.axis_name!r} must have SI unit 'A/m', "
                        f"got {raw_val.si_unit!r}"
                    )
                _bind_sweep_axis_target_path(raw_val, f"interactions.zeeman.field_a_per_m[{idx}]")
                expr_vals.append(raw_val.token)
                pilot_vals_t.append(raw_val.pilot_value_si * _MU_0)
            else:
                val_si = _require_finite_field_scalar(raw_val, f"h_ext() component {idx}")
                expr_vals.append(val_si)
                pilot_vals_t.append(val_si * _MU_0)
        _state._b_ext = (pilot_vals_t[0], pilot_vals_t[1], pilot_vals_t[2])
        frame.pilot_field_t = list(pilot_vals_t)
        node_id = _allocate_pipeline_node_id("set_field", stage_id)
        frame.children.append(
            (
                "set_field",
                node_id,
                "Set External Field",
                {"h_ext_a_per_m_expr": expr_vals},
            )
        )
        return

    if theta_rad is not None or phi_rad is not None:
        if hy is not None or hz is not None:
            raise TypeError(
                "Cannot mix positional (hx,hy,hz) with keyword (theta_rad,phi_rad) arguments"
            )
        mag_si = _require_finite_field_scalar(hx, "h_ext() magnitude")
        t_rad = (
            _require_finite_field_scalar(theta_rad, "h_ext() theta_rad")
            if theta_rad is not None
            else 0.0
        )
        p_rad = (
            _require_finite_field_scalar(phi_rad, "h_ext() phi_rad")
            if phi_rad is not None
            else 0.0
        )
        mag_t = mag_si * _MU_0
        _state._b_ext = (
            mag_t * math.sin(t_rad) * math.cos(p_rad),
            mag_t * math.sin(t_rad) * math.sin(p_rad),
            mag_t * math.cos(t_rad),
        )
        return

    if hy is None or hz is None:
        raise TypeError(
            "h_ext() requires either (hx, hy, hz) or (magnitude, theta_rad=…, phi_rad=…)"
        )
    hx_si = _require_finite_field_scalar(hx, "h_ext() hx")
    hy_si = _require_finite_field_scalar(hy, "h_ext() hy")
    hz_si = _require_finite_field_scalar(hz, "h_ext() hz")
    _state._b_ext = (hx_si * _MU_0, hy_si * _MU_0, hz_si * _MU_0)


def antenna_field_source(
    *,
    name: str,
    antenna: Antenna | None = None,
    drive: RfDrive | None = None,
    solver: str | None = None,
    air_box_factor: float | None = None,
    model: str = "mqs_2p5d_az",
    object: str | None = None,
    B: float | None = None,
    direction: Sequence[float] = (0.0, 0.0, 1.0),
    spatial_profile: dict[str, object] | None = None,
    waveform: TimeDependence | None = None,
) -> AntennaFieldSource:
    source = AntennaFieldSource(
        name=name,
        antenna=antenna,
        drive=drive,
        solver=solver,
        air_box_factor=air_box_factor,
        model=model,
        object=object,
        B=B,
        direction=direction,
        spatial_profile=spatial_profile,
        waveform=waveform,
    )
    _state._current_modules.append(source)
    return source


def field_drive(drive: RegionalFieldDrive) -> RegionalFieldDrive:
    """Register a canonical regional magnetic-field drive in flat scripts."""
    return StudyFieldDriveRegistry().add(drive)


def current_transport(
    *,
    name: str,
    model: str = "prescribed_density",
    current_density: Sequence[float] | None = None,
    solve_region: str | None = None,
    conductivity_s_per_m: float | None = None,
    coupling: str = "one_way",
    domain: Sequence[RegionRef] = (),
    materials: Sequence[ChargeTransportMaterialAssignment] = (),
    boundaries: Sequence[ChargeBoundary] = (),
    gauge: ChargePotentialGauge | None = None,
    solver: ChargeSolverPolicy | None = None,
    time_envelope: TimeEnvelope | None = None,
    conservative_current_view: ConservativeCurrentView | None = None,
    structured_current_closure: StructuredCurrentClosure | None = None,
    conservative_current_source: ExternalLeadCurrentSource | None = None,
    external_lead_preparation: ExternalLeadPreparation | None = None,
) -> CurrentTransport:
    module = CurrentTransport(
        name=name,
        model=model,
        current_density=current_density,
        solve_region=solve_region,
        conductivity_s_per_m=conductivity_s_per_m,
        coupling=coupling,
        domain=domain,
        materials=materials,
        boundaries=boundaries,
        gauge=gauge,
        solver=solver,
        time_envelope=time_envelope,
        conservative_current_view=conservative_current_view,
        structured_current_closure=structured_current_closure,
        conservative_current_source=conservative_current_source,
        external_lead_preparation=external_lead_preparation,
    )
    _state._current_modules.append(module)
    return module


def spin_torque(module: SpinTorqueModule) -> SpinTorqueModule:
    if not isinstance(
        module,
        (
            SlonczewskiSTT,
            ZhangLiSTT,
            InterfaceCppSTT,
            DriftDiffusionSpinTorque,
            CanonicalDriftDiffusionSpinTorque,
            PrescribedSpinOrbitTorque,
            SpinOrbitTorque,
        ),
    ):
        raise TypeError("spin_torque() requires a canonical spin-torque module")
    _state._spin_torques.append(module)
    return module


def spin_transport(module: SpinDriftDiffusion) -> SpinDriftDiffusion:
    """Register a canonical steady/transient spin-transport solve."""
    if not isinstance(module, SpinDriftDiffusion):
        raise TypeError("spin_transport() requires a SpinDriftDiffusion module")
    _state._spin_transports.append(module)
    return module


def oersted(
    term: OerstedCylinder | OerstedField,
) -> OerstedCylinder | OerstedField:
    if not isinstance(term, (OerstedCylinder, OerstedField)):
        raise TypeError("oersted() requires OerstedCylinder or OerstedField")
    _state._oersted_terms.append(term)
    return term


def spin_wave_excitation(
    *,
    source: str,
    method: str = "source_k_profile",
    propagation_axis: Sequence[float] = (1.0, 0.0, 0.0),
    k_max_rad_per_m: float | None = None,
    samples: int = 256,
) -> SpinWaveExcitationAnalysis:
    analysis = SpinWaveExcitationAnalysis(
        source=source,
        method=method,
        propagation_axis=tuple(float(component) for component in propagation_axis),
        k_max_rad_per_m=k_max_rad_per_m,
        samples=samples,
    )
    _state._excitation_analysis = analysis
    return analysis


# ---------------------------------------------------------------------------
# Outputs
# ---------------------------------------------------------------------------

_SCALAR_QUANTITIES = {
    "E_ex",
    "E_demag",
    "E_ext",
    "E_ani",
    "E_dmi",
    "E_rotated_dmi",
    "E_total",
    "time",
    "step",
    "solver_dt",
    "mx",
    "my",
    "mz",
    "max_h_eff",
    "max_dm_dt",
    "max_h_demag",
    "mtj_resistance",
    "mtj_conductance",
    "mtj_voltage",
    "mtj_current",
    "mtj_tmr",
    "mtj_joule_power",
    "mtj_breakdown_ratio",
    "spin_diode_rectified_voltage",
    "spin_diode_in_phase",
    "spin_diode_quadrature",
    "spin_diode_sensitivity",
    "vortex_core_state",
    "vortex_core_local_energy",
}
_EIGEN_QUANTITIES = {"spectrum", "mode", "dispersion", "diagnostics"}


@_not_in_live_mode('read fields with fm.field(...)/fm.table(...) and save them with numpy')
def save(
    quantity: str,
    *,
    every: SamplingPeriod | None = None,
    indices: Sequence[int] | None = None,
    branches: Sequence[int] | None = None,
    all_modes: bool = False,
    sample_indices: Sequence[int] | None = None,
    sample_labels: Sequence[str] | None = None,
    field: str = "mode",
    profile: ModalStorageProfile = "scientific",
    legacy_export: bool = False,
    name: str = "dispersion",
    include_branch_table: bool = True,
    spectrum_quantity: str = "eigenfrequency",
    spectrum_scope: str = "per_sample",
    fourier_projection: FourierProjection | Mapping[str, object] | None = None,
    include_tracking: bool = True,
    include_residuals: bool = True,
    include_overlaps: bool = True,
    include_tangent_leakage: bool = True,
    include_orthogonality: bool = True,
) -> None:
    """Register an output quantity to save periodically.

    Parameters
    ----------
    quantity : str
        Field name (``"m"``, ``"H_demag"``, ``"H_eff"``),
        scalar name (``"E_ex"``, ``"E_total"``, ``"max_h_eff"``),
        or eigen quantity (``"spectrum"``, ``"mode"``, ``"dispersion"``,
        ``"diagnostics"``).
    every : float or "auto", optional
        Save interval in seconds, or automatic sampling derived from an active
        sinc drive. Required for field/scalar outputs, ignored for eigen outputs.
    indices, branches : sequence of int, optional
        Raw mode indices or tracked branch indices for ``"mode"`` output.
    all_modes : bool, optional
        Save every returned solver mode at selected samples. Cannot be
        combined with indices or branches; does not request extra eigenpairs.
    sample_indices, sample_labels : sequence, optional
        Optional sample selectors for ``"mode"`` output.
    profile : {"visualization", "scientific", "qualification"}, optional
        Modal artifact storage profile for ``"mode"`` output (default
        ``"scientific"``).
    legacy_export : bool, optional
        Emit legacy per-mode JSON and ``vector.bin`` compatibility files when
        ``True`` for ``"mode"`` output (default ``False``).
    fourier_projection : FourierProjection or dict, optional
        Optional FEM-volume-weighted Fourier projection specification for
        ``"spectrum"`` output (computes ``I(k, f_n)`` without saving full 3D
        eigenvectors).
    """
    if type(all_modes) is not bool:
        raise ValueError("all_modes must be a boolean")
    if all_modes and quantity != "mode":
        raise ValueError("all_modes applies only to mode output")
    validate_modal_storage_profile(profile)
    if type(legacy_export) is not bool:
        raise ValueError("legacy_export must be a boolean")
    if profile != "scientific" and quantity != "mode":
        raise ValueError("profile applies only to mode output")
    if legacy_export and quantity != "mode":
        raise ValueError("legacy_export applies only to mode output")
    if fourier_projection is not None and quantity != "spectrum":
        raise ValueError("fourier_projection applies only to spectrum output")
    if quantity == "spectrum":
        output = SaveSpectrum(
            quantity=spectrum_quantity,
            scope=spectrum_scope,
            fourier_projection=fourier_projection,
        )
        _state._outputs_explicit = True
        _state._outputs.append(output)
        return
    if quantity == "diagnostics":
        output = SaveEigenDiagnostics(
            include_tracking=include_tracking,
            include_residuals=include_residuals,
            include_overlaps=include_overlaps,
            include_tangent_leakage=include_tangent_leakage,
            include_orthogonality=include_orthogonality,
        )
        _state._outputs_explicit = True
        _state._outputs.append(output)
        return
    _state._outputs_explicit = True
    if quantity in _EIGEN_QUANTITIES:
        if quantity == "mode":
            _state._outputs.append(
                SaveMode(
                    field=field,
                    indices=(
                        tuple(indices) if indices is not None else ()
                    ),
                    branches=(
                        tuple(branches) if branches is not None else ()
                    ),
                    all_modes=all_modes,
                    sample_indices=(
                        tuple(sample_indices) if sample_indices is not None else ()
                    ),
                    sample_labels=(
                        tuple(sample_labels) if sample_labels is not None else ()
                    ),
                    profile=profile,
                    legacy_export=legacy_export,
                )
            )
        elif quantity == "dispersion":
            _state._outputs.append(
                SaveDispersion(
                    name=name,
                    include_branch_table=include_branch_table,
                )
            )
        return
    if every is None:
        raise ValueError("save() requires every= for field/scalar outputs")
    _state._outputs.append(_periodic_output(quantity, every))


def _periodic_output(quantity: str, every: SamplingPeriod) -> SaveField | SaveScalar:
    normalized = require_non_empty(quantity, "quantity")
    if normalized in _SCALAR_QUANTITIES or normalized.startswith("E_"):
        return SaveScalar(scalar=normalized, every=every)
    return SaveField(field=normalized, every=every)


def _periodic_output_name(output: object) -> str | None:
    if isinstance(output, SaveField):
        return output.field
    if isinstance(output, SaveScalar):
        return output.scalar
    return None


@_not_in_live_mode('read fields with fm.field(...)/fm.table(...) and save them with numpy')
def save_response(observable: str = "susceptibility_tensor") -> None:
    """Register a frequency-response observable output."""
    _state._outputs_explicit = True
    _state._outputs.append(SaveResponse(observable))


def clear_outputs() -> None:
    """Clear previously registered flat-script output quantities."""
    _state._outputs.clear()
    _state._outputs_explicit = True


@_not_in_live_mode('read fields with fm.field(...)/fm.table(...) and save them with numpy')
def snapshot(
    layer_or_quantity: "str | MagnetHandle",
    quantity: str | None = None,
    *,
    every: float,
) -> None:
    """Register a periodic field-component snapshot.

    Parameters
    ----------
    layer_or_quantity : str or MagnetHandle
        If a string, it is parsed as the quantity (e.g. ``"mz"``, ``"m"``,
        ``"H_demag_x"``).  If a :class:`MagnetHandle`, it selects the layer
        and the second positional argument is the quantity.
    quantity : str, optional
        Quantity string when *layer_or_quantity* is a layer handle.
    every : float
        Snapshot interval in seconds.

    Examples
    --------
    ::

        fm.snapshot("mz", every=1e-13)            # mz of all layers
        fm.snapshot(layer, "mz", every=1e-13)     # mz of specific layer
        fm.snapshot("H_demag_x", every=50e-12)    # x-component of demag field
    """
    layer_name: str | None = None

    if isinstance(layer_or_quantity, MagnetHandle):
        # fm.snapshot(layer, "mz", every=...)
        if quantity is None:
            raise TypeError(
                "snapshot(layer, quantity, *, every=...) requires a quantity string "
                "when the first arg is a layer handle"
            )
        layer_name = layer_or_quantity._name
        raw_quantity = quantity
    elif isinstance(layer_or_quantity, str):
        # fm.snapshot("mz", every=...)
        if quantity is not None:
            raise TypeError(
                "snapshot() got two string arguments — pass a layer handle as the "
                "first arg if you want layer-specific snapshots"
            )
        raw_quantity = layer_or_quantity
    else:
        raise TypeError(
            f"snapshot() first arg must be a str or MagnetHandle, got {type(layer_or_quantity).__name__}"
        )

    field, component = parse_snapshot_quantity(raw_quantity)
    _state._outputs_explicit = True
    _state._outputs.append(Snapshot(field=field, component=component, every=every, layer=layer_name))


def tableautosave(
    every: SamplingPeriod | None = None,
    quantities: Sequence[str] | None = None,
    *,
    every_steps: int | None = None,
    table_id: str = "default",
    enabled: bool = True,
) -> None:
    """Configure a mumax-style scalar table autosave cadence.

    Registers the canonical ``sampling.table_autosave`` observable table.
    ``quantities`` may use compatibility names such as ``time``, ``solver_dt``,
    and ``E_total``; the public table contract stores canonical quantity ids.
    ``enabled=False`` clears the clock for subsequent declarations without
    inserting a configuration stage. It cannot be combined with a cadence.
    """
    if type(enabled) is not bool:
        raise TypeError("tableautosave enabled must be a boolean")
    if not enabled:
        if every is not None or every_steps is not None or quantities is not None or table_id != "default":
            raise ValueError("disabled tableautosave cannot specify cadence, quantities or table_id")
        _state._table_autosave = None
        return
    _state._table_autosave = TableAutosave(
        t_sampl=every,
        every_steps=every_steps,
        quantities=quantities,
        table_id=table_id,
    )


def tableadd(expression: object) -> None:
    """Append one explicit object or quantity expression to the table."""
    if _state._table_autosave is None:
        raise ValueError("tableadd() requires tableautosave() to be configured first")
    _state._table_autosave = _state._table_autosave.add_expression(expression)


def name(problem_name: str) -> None:
    """Set the simulation name."""
    _state._name = problem_name


def _coerce_relax_dt(
    dt: float | Literal["auto"] | None,
) -> tuple[float | None, bool]:
    if dt is None or dt == "auto":
        return None, True
    dt_value = float(dt)
    if not math.isfinite(dt_value) or dt_value <= 0.0:
        raise ValueError("relax dt must be a positive finite float or 'auto'")
    return dt_value, False


def _resolve_relax_solver(solver: str | None) -> str:
    if solver is None:
        return "rk23"
    normalized = str(solver).strip().lower()
    if not normalized:
        return "rk23"
    canonical = INTEGRATOR_ALIASES.get(normalized, normalized)
    if canonical == "auto":
        return "rk23"
    if canonical not in SUPPORTED_INTEGRATORS:
        supported = ", ".join(sorted(SUPPORTED_INTEGRATORS))
        raise ValueError(f"relax solver must be one of: {supported}")
    return canonical


def _resolve_minimize_algorithm(method: str) -> str:
    normalized = str(method).strip().lower()
    if not normalized:
        raise ValueError("minimize method must be a non-empty string")
    algorithm = _MINIMIZE_METHOD_TO_ALGORITHM.get(normalized)
    if algorithm is None:
        supported = ", ".join(sorted(_MINIMIZE_METHOD_TO_ALGORITHM))
        raise ValueError(f"minimize method must be one of: {supported}")
    return algorithm


def _build_relax_llg_dynamics(
    *,
    algorithm: str,
    solver: str | None,
    dt: float | Literal["auto"] | None,
    max_error: float | None,
    dt_min: float | None,
    dt_max: float | None,
    dt_initial: float | None = None,
    max_err: float | None = None,
    adaptive_timestep: AdaptiveTimestep | None = None,
    field_refresh: FieldRefreshPolicy | None = None,
    relax_alpha: float | None = None,
    require_explicit_timestep: bool = False,
) -> LLG | None:
    if algorithm != "llg_overdamped":
        if (
            solver is not None
            or dt is not None
            or max_error is not None
            or dt_min is not None
            or dt_max is not None
            or dt_initial is not None
            or max_err is not None
            or adaptive_timestep is not None
            or field_refresh is not None
            or relax_alpha is not None
        ):
            raise TypeError(
                "solver/dt/max_error/dt_initial/max_err/dt_min/dt_max/"
                "adaptive_timestep/field_refresh/relax_alpha "
                "are supported only for algorithm='llg_overdamped'"
            )
        return None

    if dt is not None and (dt_initial is not None or max_err is not None):
        raise ValueError("deprecated dt cannot be mixed with dt_initial or max_err")
    if max_error is not None and max_err is not None:
        raise ValueError("deprecated max_error cannot be mixed with max_err")
    if max_error is not None and dt_initial is not None:
        raise ValueError("deprecated max_error cannot be mixed with dt_initial")

    integrator = _resolve_relax_solver(solver)
    fixed_timestep, dt_is_auto = _coerce_relax_dt(dt)
    if adaptive_timestep is not None:
        if not isinstance(adaptive_timestep, AdaptiveTimestep):
            raise TypeError("adaptive_timestep must be an AdaptiveTimestep")
        if any(
            value is not None
            for value in (dt, max_error, dt_initial, max_err, dt_min, dt_max)
        ):
            raise ValueError(
                "adaptive_timestep cannot be mixed with dt/max_error/"
                "dt_initial/max_err/dt_min/dt_max"
            )
        if integrator not in ADAPTIVE_INTEGRATORS:
            raise ValueError("adaptive_timestep requires an adaptive relax solver (rk23 or rk45)")
        if require_explicit_timestep and (
            not adaptive_timestep._dt_min_explicit
            or adaptive_timestep.dt_max is None
        ):
            raise ValueError(
                "executable adaptive relax stages require explicit dt_min and dt_max"
            )
    if dt_min is not None:
        if dt_min <= 0.0:
            raise ValueError("dt_min must be positive when provided")
        if fixed_timestep is not None:
            raise ValueError("dt_min requires dt='auto' for relax()")
    if dt_max is not None:
        if dt_max <= 0.0:
            raise ValueError("dt_max must be positive when provided")
        if fixed_timestep is not None:
            raise ValueError("dt_max requires dt='auto' for relax()")

    resolved_adaptive_timestep = adaptive_timestep
    resolved_max_err = max_err if max_err is not None else max_error
    if dt_initial is not None and resolved_max_err is None:
        raise ValueError("dt_initial requires max_err for relax()")
    if resolved_max_err is not None:
        max_err_name = "max_err" if max_err is not None else "max_error"
        if require_explicit_timestep and (dt_min is None or dt_max is None):
            raise ValueError(
                "executable adaptive relax stages require explicit dt_min and dt_max"
            )
        if resolved_max_err <= 0.0:
            raise ValueError(f"{max_err_name} must be positive when provided")
        if fixed_timestep is not None:
            raise ValueError(f"{max_err_name} requires adaptive stepping for relax()")
        if integrator not in ADAPTIVE_INTEGRATORS:
            raise ValueError(
                f"{max_err_name} requires an adaptive relax solver (rk23 or rk45)"
            )
        resolved_adaptive_timestep = AdaptiveTimestep._from_max_error(
            max_err=resolved_max_err,
            dt_initial=dt_initial,
            dt_min=dt_min if dt_min is not None else 1e-15,
            dt_max=dt_max,
        )
    elif resolved_adaptive_timestep is None and fixed_timestep is None:
        if require_explicit_timestep:
            raise ValueError(
                "LLG relaxation requires an explicit fixed or complete adaptive "
                "timestep policy"
            )
        if dt_is_auto and integrator in ADAPTIVE_INTEGRATORS:
            adaptive_kwargs = {}
            if dt_min is not None:
                adaptive_kwargs["dt_min"] = dt_min
            if dt_max is not None:
                adaptive_kwargs["dt_max"] = dt_max
            resolved_adaptive_timestep = AdaptiveTimestep(**adaptive_kwargs)

    if dt_is_auto and integrator not in ADAPTIVE_INTEGRATORS:
        raise ValueError(
            "dt='auto' requires an adaptive relax solver (rk23 or rk45)"
        )

    gamma = _state._gamma if _state._gamma is not None else DEFAULT_GAMMA
    return LLG(
        gamma=gamma,
        integrator=integrator,
        fixed_timestep=fixed_timestep,
        adaptive_timestep=resolved_adaptive_timestep,
        field_refresh=field_refresh,
    )


# ---------------------------------------------------------------------------
# Build Problem from accumulated state
# ---------------------------------------------------------------------------

def _build_problem(
    *,
    study_kind: str | None = None,
    static_probe_quantity: str | None = None,
    relax_algorithm: str = "llg_overdamped",
    relax_torque_tolerance: float = DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM,
    relax_torque_tolerance_unit: str = "T",
    relax_energy_tolerance: float | None = None,
    relax_max_steps: int = DEFAULT_RELAXATION_MAX_STEPS,
    relax_max_relaxation_time_s: float | None = None,
    relax_max_pseudotime_s: float | None = None,
    relax_max_physical_time_s: float | None = None,
    relax_stop: RelaxStop | None = None,
    relax_dynamics: LLG | None = None,
    relax_mechanics: Literal["none", "prescribed_strain", "quasistatic"] | None = None,
    relax_elastic_rtol: float = 1e-10,
    relax_mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
    relax_mechanical_layout: MechanicalLayoutLiteral | None = None,
    relax_kinematics: Literal["small_strain", "green_lagrange"] | None = None,
    relax_newton_max_iterations: int | None = None,
    relax_newton_rtol: float | None = None,
    relax_newton_atol: float | None = None,
    relax_load_steps: int | None = None,
    run_mechanics: Literal["none", "prescribed_strain", "quasistatic", "elastodynamics"] | None = None,
    run_mechanical_scheme: Literal[
        "auto",
        "verlet",
        "imex_z",
        "implicit_hht",
        "central_difference",
        "generalized_alpha",
    ] = "auto",
    run_mechanical_solver: Literal["auto", "direct", "iterative"] = "auto",
    run_elastic_rtol: float = 1e-10,
    run_mechanical_dt: float | None = None,
    run_mechanical_layout: MechanicalLayoutLiteral | None = None,
    run_rho_inf: float | None = None,
    run_kinematics: Literal["small_strain", "green_lagrange"] | None = None,
    run_newton_max_iterations: int | None = None,
    run_newton_rtol: float | None = None,
    run_newton_atol: float | None = None,
    run_load_steps: int | None = None,
    eigen_count: int = 10,
    eigen_target: str = "lowest",
    eigen_target_frequency: float | None = None,
    eigen_frequency_min: float | None = None,
    eigen_frequency_max: float | None = None,
    eigen_operator: str = "linearized_llg",
    eigen_method: str | None = None,
    eigen_basis: BlochBasis | None = None,
    eigen_include_demag: bool | None = None,
    eigen_equilibrium_source: str = "relax",
    eigen_equilibrium_artifact: str | None = None,
    eigen_normalization: str = "unit_l2",
    eigen_damping_policy: str = "ignore",
    eigen_k_vector: tuple[float, float, float] | None = None,
    eigen_k_sampling: object | None = None,
    eigen_bias_field_sweep: BiasFieldSweep | None = None,
    eigen_mode_tracking: ModeTracking | ParametricModeTracking | None = None,
    eigen_spin_wave_bc: str | dict[str, object] = "free",
    eigen_magnetostatic_bc: str = "open",
    eigen_solver_policy: FemEigenSolverPolicy | None = None,
    eigen_equilibrium_acceptance: str = "certified",
    eigen_include_mechanics: bool | None = None,
    eigen_equilibrium_mechanics: EquilibriumMechanicalState | None = None,
    eigen_mechanical_damping_policy: str | None = None,
    nonlinear_dispersion_spec: NonlinearDispersionStageSpec | None = None,
    nonlinear_frequency_response_spec: NonlinearFrequencyResponseStageSpec | None = None,
    nonlinear_auto_oscillator_spec: NonlinearAutoOscillatorStageSpec | None = None,
    floquet_stability_spec: FloquetStabilityStageSpec | None = None,
    dispersive_nep_spec: DispersiveNepStageSpec | None = None,
    frequency_frequencies_hz: Sequence[float] = (1.0e9,),
    frequency_excitation_field_au_per_m: tuple[float, float, float] | None = None,
    frequency_excitation_phase_rad: float = 0.0,
    frequency_excitation_spatial_profile: SpatialRfProfile | Mapping[str, object] | None = None,
    frequency_excitation_field_t: tuple[float, float, float] | None = None,
    frequency_observable: str | None = None,
    frequency_include_demag: bool | None = None,
    frequency_equilibrium_source: str = "provided",
    frequency_equilibrium_artifact: str | None = None,
    frequency_normalization: str = "unit_l2",
    frequency_damping_policy: str = "ignore",
    frequency_k_vector: tuple[float, float, float] | None = None,
    frequency_k_sampling: object | None = None,
    frequency_spin_wave_bc: str | dict[str, object] = "free",
    frequency_magnetostatic_bc: str = "open",
    frequency_solver_policy: FrequencyResponseSolverPolicy | None = None,
    frequency_include_mechanics: bool | None = None,
    frequency_equilibrium_mechanics: EquilibriumMechanicalState | None = None,
    frequency_mechanical_damping_policy: str | None = None,
    hysteresis_spec: Any = None,
    mtj_stage_spec: Any = None,
) -> Problem:
    """Construct a Problem from the current world state."""
    s = _state

    if study_kind is None:
        study_kind = "time_evolution"
        if s._declared_stages and s._declared_stages[-1].entrypoint_kind == "flat_antenna_field_solve":
            previous_study = s._declared_stages[-1].problem.study
            if isinstance(previous_study, AntennaFieldSolve):
                study_kind = "antenna_field_solve"
            elif isinstance(previous_study, FieldOnly) and not s._magnets:
                study_kind = "field_only"

    _validate_current_compute_resources_runtime_intent()

    # ── Validate ──
    has_solid_elasticity = any(solid_handle._elasticity is not None for solid_handle in s._solids)
    elastic_only = (
        not s._magnets
        and study_kind not in ("field_only", "antenna_field_solve")
        and has_solid_elasticity
    )
    field_only = (
        study_kind == "field_only"
        or (not s._magnets and not elastic_only and study_kind == "time_evolution")
    )
    if (
        not s._magnets
        and not elastic_only
        and study_kind != "antenna_field_solve"
        and not (field_only and s._auxiliary_geometries)
    ):
        raise ValueError("No magnets defined — call fm.geometry(...) first")

    dind = _uniform_material_dmi_coefficient(s._magnets, "Dind")
    dbulk = _uniform_material_dmi_coefficient(s._magnets, "Dbulk")
    # Convert handles to Ferromagnet objects
    magnets = [h._to_ferromagnet() for h in s._magnets]

    # Energy terms default to Exchange + Demag, but UI/Python authoring may
    # explicitly remove either contribution from H_eff.
    energy: list = []
    if s._magnets and s._exchange_enabled:
        energy.append(Exchange())
    if s._magnets and s._demag_enabled:
        energy.append(
            Demag(
                realization=s._demag_realization,
                air_box_policy=s._air_box_policy,
            )
        )
    # The legacy study surface lowers uniform material DMI to one explicit
    # global term. Mixed per-object values cannot be represented that way.
    if dind is not None:
        dind_normal = _uniform_material_dmi_interface_normal(s._magnets)
        energy.append(InterfacialDMI(D=dind, interface_normal=dind_normal))
    if dbulk is not None:
        energy.append(BulkDMI(D=dbulk))
    energy.extend(s._explicit_energy_terms)
    if s._b_ext is not None:
        energy.append(Zeeman(B=s._b_ext))
    energy.extend(s._oersted_terms)
    if s._thermal_noise is not None:
        energy.append(s._thermal_noise)

    # A run writes only what the script requests with save()/autosave()/
    # tableautosave(). No surface adds a default field, table or cadence.
    outputs = list(s._outputs)

    # Dynamics
    if field_only or study_kind == "antenna_field_solve":
        dynamics: MagneticDynamics | None = None
    elif s._llb_dynamics is not None:
        llb_dyn = s._llb_dynamics
        llb_dt = llb_dyn.fixed_timestep if llb_dyn.fixed_timestep is not None else s._fixed_timestep
        llb_adapt = llb_dyn.adaptive_timestep if llb_dyn.adaptive_timestep is not None else s._adaptive_timestep_policy
        if llb_adapt is not None and llb_dt is not None:
            llb_dt = None
        dynamics = LLBDynamics(
            temperature=llb_dyn.temperature,
            spin_s=llb_dyn.spin_s,
            lambda_damp=llb_dyn.lambda_damp,
            mu_at=llb_dyn.mu_at,
            gamma=llb_dyn.gamma,
            integrator=llb_dyn.integrator,
            fixed_timestep=llb_dt,
            adaptive_timestep=llb_adapt,
            field_refresh=llb_dyn.field_refresh
            or (
                FieldRefreshPolicy(demag_interval_s=s._demag_interval_s)
                if s._demag_interval_s is not None
                else None
            ),
            stochastic=llb_dyn.stochastic,
            seed=llb_dyn.seed,
            m_reg=llb_dyn.m_reg,
        )
    else:
        llg_kwargs: dict[str, Any] = {}
        if s._adaptive_timestep_policy is not None:
            llg_kwargs["adaptive_timestep"] = s._adaptive_timestep_policy
        elif s._fixed_timestep is not None:
            llg_kwargs["fixed_timestep"] = s._fixed_timestep
        if s._integrator is not None:
            llg_kwargs["integrator"] = s._integrator
        if s._gamma is not None and not math.isclose(s._gamma, DEFAULT_GAMMA):
            llg_kwargs["gamma"] = s._gamma
        if s._demag_interval_s is not None:
            llg_kwargs["field_refresh"] = FieldRefreshPolicy(
                demag_interval_s=s._demag_interval_s
            )
        dynamics = LLG(**llg_kwargs)

    # Discretization
    disc_kwargs: dict[str, Any] = {}
    authored_fdm_cells = {
        handle._name: FDMGrid(cell=handle._fdm_cell_size)
        for handle in s._magnets
        if handle._fdm_cell_size is not None
    }
    if authored_fdm_cells or s._default_fdm_cell_size is not None:
        missing = [
            handle._name
            for handle in s._magnets
            if handle._fdm_cell_size is None and s._default_fdm_cell_size is None
        ]
        if missing:
            raise ValueError(
                "FDM mesh cell_size is missing for magnetic object(s): "
                + ", ".join(missing)
            )
        effective_cells = {
            handle._fdm_cell_size or s._default_fdm_cell_size
            for handle in s._magnets
        }
        if len(effective_cells) > 1 and s._common_fdm_cell_size is None:
            raise ValueError(
                "unequal FDM native cell sizes require "
                "study.universe.mesh(cell_size=(dx, dy, dz))"
            )
        # Object mesh hints refine the requested policy; they must not erase
        # explicit multilayer mode, FFT backend, or projection settings.
        fdm_policy = s._fdm if s._fdm is not None else FDM(
            default_cell=s._default_fdm_cell_size,
            per_magnet=authored_fdm_cells or None,
        )
        demag_policy = fdm_policy.demag
        if s._common_fdm_cell_size is not None:
            if (
                demag_policy is not None
                and demag_policy.common_cell_size is not None
                and demag_policy.common_cell_size != s._common_fdm_cell_size
            ):
                raise ValueError(
                    "study.universe mesh cell_size conflicts with "
                    "study.fdm demag common_cell_size"
                )
            demag_policy = replace(
                demag_policy if demag_policy is not None else FDMDemag(),
                common_cell_size=s._common_fdm_cell_size,
            )
        disc_kwargs["fdm"] = replace(
            fdm_policy,
            default_cell=s._default_fdm_cell_size or fdm_policy.default_cell,
            per_magnet={**(fdm_policy.per_magnet or {}), **authored_fdm_cells} or None,
            demag=demag_policy,
            boundary_correction=(
                s._boundary_correction
                if s._boundary_correction is not None
                else fdm_policy.boundary_correction
            ),
        )
    elif s._fdm is not None:
        disc_kwargs["fdm"] = s._fdm
    elif s._cell is not None:
        fdm_kwargs: dict[str, Any] = {"cell": s._cell}
        if s._boundary_correction is not None:
            fdm_kwargs["boundary_correction"] = s._boundary_correction
        disc_kwargs["fdm"] = FDM(**fdm_kwargs)
    fem_hint = _resolve_flat_fem_hint()
    if fem_hint is not None:
        disc_kwargs["fem"] = fem_hint
    elif (
        s._fem_demag_solver_policy is not None
        and s._fem_demag_solver_policy.gpu_strategy == "cudss_fp32"
    ):
        raise ValueError("gpu_strategy='cudss_fp32' requires explicit FEM GPU Poisson demag")

    # Runtime
    rt = RuntimeSelection()
    if s._backend != "auto":
        rt = rt.engine(s._backend)
    if s._device == "cuda":
        rt = rt.cuda(s._gpu_count)
        if s._device_index is not None:
            rt = rt.device(s._device_index)
    elif s._device == "cpu":
        rt = rt.cpu()
    elif s._device == "gpu":
        rt = rt.gpu(s._gpu_count)
    if s._precision is not None:
        rt = rt.precision(s._precision)
    if s._execution_mode is not None:
        rt = rt.mode(s._execution_mode)
    if s._cpu_threads is not None:
        rt = rt.threads(s._cpu_threads)
    if s._parallel_execution is not None:
        if s._parallel_execution.mode == "adaptive" and "execution_profile" in s._extra_runtime_metadata:
            backend, device = _parallel_execution_lane(s._extra_runtime_metadata, rt.backend_target, rt.device_target)
            s._parallel_execution.validate_for_runtime(backend, device)
            # Capture the declared concrete lane without changing live state or
            # minting a materialization; Rust still replays all profile/layers.
            rt = rt.engine(backend).cpu()
        rt = rt.with_parallel_execution(s._parallel_execution)

    runtime_metadata: dict[str, Any] = {"interactive_session_requested": s._interactive}
    runtime_metadata["script_api_surface"] = s._api_surface
    if s._demag_realization is not None:
        runtime_metadata["authored_demag_realization"] = s._demag_realization
    if s._study_universe is not None:
        runtime_metadata["study_universe"] = s._study_universe.to_ir()
    if s._wait_for_solve:
        runtime_metadata["wait_for_solve"] = True
    if s._adaptive_mesh is not None:
        runtime_metadata["adaptive_mesh"] = dict(s._adaptive_mesh)
    if s._texture_monitors:
        runtime_metadata["texture_monitors"] = [
            monitor.to_ir() for monitor in s._texture_monitors
        ]
    # Assemble complete visualization_hint from all sources.
    viz_hint: dict[str, object] = dict(s._visualization_hint) if s._visualization_hint else {}
    if s._geometry_visualization_hints:
        viz_hint["geometry_hints"] = dict(s._geometry_visualization_hints)
    if viz_hint:
        runtime_metadata["visualization_hint"] = viz_hint
    mesh_workflow = _collect_mesh_workflow_metadata()
    if mesh_workflow is not None:
        runtime_metadata["mesh_workflow"] = mesh_workflow
    runtime_metadata.update(copy.deepcopy(s._extra_runtime_metadata))
    if static_probe_quantity is not None:
        runtime_metadata["static_field_probe"] = {"quantity": static_probe_quantity}
    published_assets = _collect_published_material_assets(
        s._magnets,
        runtime_metadata.get("material_assets"),
        solids=s._solids,
    )
    if published_assets is not None:
        runtime_metadata["material_assets"] = published_assets

    # Partition outputs by study family.
    _EIGEN_OUTPUT_TYPES = (SaveSpectrum, SaveMode, SaveDispersion, SaveEigenDiagnostics)
    _RESPONSE_OUTPUT_TYPES = (SaveResponse,)
    eigen_outputs = [o for o in outputs if isinstance(o, _EIGEN_OUTPUT_TYPES)]
    response_outputs = [o for o in outputs if isinstance(o, _RESPONSE_OUTPUT_TYPES)]
    td_outputs = [
        o
        for o in outputs
        if not isinstance(o, _EIGEN_OUTPUT_TYPES)
        and not isinstance(o, _RESPONSE_OUTPUT_TYPES)
    ]

    if field_only:
        study = FieldOnly(outputs=outputs)
    elif study_kind == "relaxation":
        if relax_stop is None:
            relax_kwargs = {
                "torque_tolerance": relax_torque_tolerance,
                "energy_tolerance": relax_energy_tolerance,
                "max_steps": relax_max_steps,
                "torque_tolerance_unit": relax_torque_tolerance_unit,
            }
            if relax_max_relaxation_time_s is not None:
                relax_kwargs["max_relaxation_time_s"] = relax_max_relaxation_time_s
            if relax_max_pseudotime_s is not None:
                relax_kwargs["max_pseudotime_s"] = relax_max_pseudotime_s
            if relax_max_physical_time_s is not None:
                relax_kwargs["max_physical_time_s"] = relax_max_physical_time_s
        else:
            relax_kwargs = {"torque_tolerance_unit": relax_torque_tolerance_unit}
        study = Relaxation(
            outputs=td_outputs,
            algorithm=relax_algorithm,
            stop=relax_stop,
            dynamics=relax_dynamics,
            table_autosave=s._table_autosave,
            mechanics=relax_mechanics,
            elastic_rtol=relax_elastic_rtol,
            mechanical_solver=relax_mechanical_solver,
            mechanical_layout=relax_mechanical_layout,
            kinematics=relax_kinematics,
            newton_max_iterations=relax_newton_max_iterations,
            newton_rtol=relax_newton_rtol,
            newton_atol=relax_newton_atol,
            load_steps=relax_load_steps,
            **relax_kwargs,
        )
    elif study_kind == "eigenmodes":
        if not eigen_outputs:
            eigen_outputs = [SaveSpectrum()]
        resolved_eigen_include_demag = (
            (False if elastic_only else True)
            if eigen_include_demag is None
            else eigen_include_demag
        )
        resolved_eigen_include_mechanics = (
            (True if elastic_only else False)
            if eigen_include_mechanics is None
            else eigen_include_mechanics
        )
        study = Eigenmodes(
            method=eigen_method,
            basis=eigen_basis,
            outputs=eigen_outputs,
            count=eigen_count,
            target=eigen_target,
            target_frequency=eigen_target_frequency,
            frequency_min=eigen_frequency_min,
            frequency_max=eigen_frequency_max,
            operator=eigen_operator,
            include_demag=resolved_eigen_include_demag,
            equilibrium_source=eigen_equilibrium_source,
            equilibrium_artifact=eigen_equilibrium_artifact,
            normalization=eigen_normalization,
            damping_policy=eigen_damping_policy,
            spin_wave_bc=eigen_spin_wave_bc,
            magnetostatic_bc=eigen_magnetostatic_bc,
            k_sampling=eigen_k_sampling,
            k_vector=eigen_k_vector,
            bias_field_sweep=eigen_bias_field_sweep,
            mode_tracking=eigen_mode_tracking,
            solver_policy=eigen_solver_policy,
            equilibrium_acceptance=eigen_equilibrium_acceptance,
            include_mechanics=resolved_eigen_include_mechanics,
            equilibrium_mechanics=eigen_equilibrium_mechanics,
            mechanical_damping_policy=eigen_mechanical_damping_policy,
            dynamics=dynamics,
        )
    elif study_kind == "nonlinear_dispersion":
        nonlinear_specs = (
            nonlinear_dispersion_spec,
            nonlinear_frequency_response_spec,
            nonlinear_auto_oscillator_spec,
        )
        if sum(spec is not None for spec in nonlinear_specs) != 1:
            raise ValueError("nonlinear_dispersion requires exactly one stage specification")
        if eigen_outputs or response_outputs:
            raise ValueError(
                "nonlinear periodic-orbit studies do not accept eigen or frequency-response output requests"
            )
        # The orbit writes its own phase samples through output_phase_count;
        # generic time-domain outputs stay attached to neighboring Run stages.
        if nonlinear_frequency_response_spec is not None:
            response_spec = nonlinear_frequency_response_spec
            study = NonlinearFrequencyResponse(
                dynamics=dynamics or LLG(),
                frequency_start_hz=response_spec.frequency_start_hz,
                frequency_stop_hz=response_spec.frequency_stop_hz,
                excitation_field_a_per_m=response_spec.excitation_field_a_per_m,
                excitation_quadrature_field_a_per_m=(
                    response_spec.excitation_quadrature_field_a_per_m
                ),
                excitation_phase_rad=response_spec.excitation_phase_rad,
                continuation=response_spec.continuation,
                harmonics=response_spec.harmonics,
                phase_samples=response_spec.phase_samples,
                validation_samples=response_spec.validation_samples,
                output_phase_count=response_spec.output_phase_count,
                llg_residual_rtol=response_spec.llg_residual_rtol,
            )
        elif nonlinear_auto_oscillator_spec is not None:
            auto_spec = nonlinear_auto_oscillator_spec
            study = NonlinearAutoOscillator(
                dynamics=dynamics or LLG(),
                seed_angle_rad=auto_spec.seed_angle_rad,
                frequency_seed_rad_s=auto_spec.frequency_seed_rad_s,
                current_density_a_per_m2=auto_spec.current_density_a_per_m2,
                power_balance_rtol=auto_spec.power_balance_rtol,
                second_current_density_a_per_m2=(
                    auto_spec.second_current_density_a_per_m2
                ),
                second_seed_angle_rad=auto_spec.second_seed_angle_rad,
                second_frequency_seed_rad_s=auto_spec.second_frequency_seed_rad_s,
                continuation=auto_spec.continuation,
                harmonics=auto_spec.harmonics,
                phase_samples=auto_spec.phase_samples,
                validation_samples=auto_spec.validation_samples,
                output_phase_count=auto_spec.output_phase_count,
                llg_residual_rtol=auto_spec.llg_residual_rtol,
            )
        else:
            assert nonlinear_dispersion_spec is not None
            study = NonlinearDispersion(
                dynamics=dynamics or LLG(),
                seed_angle_rad=nonlinear_dispersion_spec.seed_angle_rad,
                frequency_seed_rad_s=nonlinear_dispersion_spec.frequency_seed_rad_s,
                action_target_j_s=nonlinear_dispersion_spec.action_target_j_s,
                harmonics=nonlinear_dispersion_spec.harmonics,
                phase_samples=nonlinear_dispersion_spec.phase_samples,
                validation_samples=nonlinear_dispersion_spec.validation_samples,
                output_phase_count=nonlinear_dispersion_spec.output_phase_count,
                llg_residual_rtol=nonlinear_dispersion_spec.llg_residual_rtol,
                waveguide=nonlinear_dispersion_spec.waveguide,
            )
    elif study_kind == "floquet_stability":
        if floquet_stability_spec is None:
            raise ValueError("floquet_stability requires a stage specification")
        if eigen_outputs or response_outputs:
            raise ValueError("Floquet stability does not accept eigen or frequency-response output requests")
        study = FloquetStability(
            dynamics=dynamics or LLG(),
            orbit_stage_id=floquet_stability_spec.orbit_stage_id,
            orbit_method=floquet_stability_spec.orbit_method,
            arc_step_selector=floquet_stability_spec.arc_step_selector,
            modulation_q_grid=floquet_stability_spec.modulation_q_grid,
            hill_harmonics=floquet_stability_spec.hill_harmonics,
            num_exponents=floquet_stability_spec.num_exponents,
            goldstone_multiplier_tol=floquet_stability_spec.goldstone_multiplier_tol,
        )
    elif study_kind == "dispersive_nep":
        if dispersive_nep_spec is None:
            raise ValueError("dispersive_nep requires a stage specification")
        if eigen_outputs or response_outputs:
            raise ValueError("Dispersive NEP does not accept eigen or frequency-response output requests")
        study = DispersiveNep(
            dynamics=dynamics or LLG(),
            frequency_min_hz=dispersive_nep_spec.frequency_min_hz,
            frequency_max_hz=dispersive_nep_spec.frequency_max_hz,
            equilibrium_source=dispersive_nep_spec.equilibrium_source,
            k_vector=dispersive_nep_spec.k_vector,
            provider=dispersive_nep_spec.provider,
            engine=dispersive_nep_spec.engine,
            max_candidates=dispersive_nep_spec.max_candidates,
            backward_error_tol=dispersive_nep_spec.backward_error_tol,
            min_magnetic_participation=dispersive_nep_spec.min_magnetic_participation,
        )
    elif study_kind == "frequency_response":
        resolved_fr_observable = (
            ("u_complex" if elastic_only else "susceptibility_tensor")
            if frequency_observable is None
            else frequency_observable
        )
        if (
            frequency_excitation_field_au_per_m is not None
            and frequency_excitation_field_t is not None
        ):
            raise ValueError(
                "Cannot specify both excitation_field_au_per_m and excitation_field_t"
            )
        resolved_fr_excitation = (
            ((0.0, 0.0, 0.0) if elastic_only else (0.0, 0.0, 1.0))
            if frequency_excitation_field_au_per_m is None
            else frequency_excitation_field_au_per_m
        )
        resolved_fr_include_demag = (
            (False if elastic_only else True)
            if frequency_include_demag is None
            else frequency_include_demag
        )
        resolved_fr_include_mechanics = (
            (True if elastic_only else False)
            if frequency_include_mechanics is None
            else frequency_include_mechanics
        )
        frequency_outputs = [*response_outputs, *eigen_outputs]
        if not frequency_outputs:
            frequency_outputs = [SaveResponse(resolved_fr_observable)]
        study = FrequencyResponse(
            outputs=frequency_outputs,
            frequencies_hz=frequency_frequencies_hz,
            excitation_field_au_per_m=resolved_fr_excitation,
            excitation_phase_rad=frequency_excitation_phase_rad,
            excitation_spatial_profile=frequency_excitation_spatial_profile,
            excitation_field_t=frequency_excitation_field_t,
            include_demag=resolved_fr_include_demag,
            equilibrium_source=frequency_equilibrium_source,
            equilibrium_artifact=frequency_equilibrium_artifact,
            normalization=frequency_normalization,
            damping_policy=frequency_damping_policy,
            spin_wave_bc=frequency_spin_wave_bc,
            magnetostatic_bc=frequency_magnetostatic_bc,
            solver_policy=frequency_solver_policy,
            k_sampling=frequency_k_sampling,
            k_vector=frequency_k_vector,
            include_mechanics=resolved_fr_include_mechanics,
            equilibrium_mechanics=frequency_equilibrium_mechanics,
            mechanical_damping_policy=frequency_mechanical_damping_policy,
            dynamics=dynamics,
        )
    elif study_kind == "antenna_field_solve":
        study = AntennaFieldSolve()
    elif study_kind == "hysteresis":
        if hysteresis_spec.dynamics is not None:
            study = hysteresis_spec
        elif s._llb_dynamics is not None or (
            s._adaptive_timestep_policy is not None
            or s._fixed_timestep is not None
            or (s._integrator is not None and s._integrator != "auto")
            or (s._gamma is not None and not math.isclose(s._gamma, DEFAULT_GAMMA))
            or s._demag_interval_s is not None
        ):
            study = replace(hysteresis_spec, dynamics=dynamics)
        else:
            study = hysteresis_spec
    elif study_kind in {"iv_sweep", "bias_current_sweep", "rf_frequency_sweep"}:
        study = mtj_stage_spec
    else:
        resolved_run_mechanics = (
            ("elastodynamics" if elastic_only else None)
            if run_mechanics is None
            else run_mechanics
        )
        study = TimeEvolution(
            dynamics=dynamics,
            outputs=td_outputs if static_probe_quantity is None else (),
            table_autosave=s._table_autosave if static_probe_quantity is None else None,
            mechanics=resolved_run_mechanics,
            mechanical_scheme=run_mechanical_scheme,
            mechanical_solver=run_mechanical_solver,
            elastic_rtol=run_elastic_rtol,
            mechanical_dt=run_mechanical_dt,
            mechanical_layout=run_mechanical_layout,
            rho_inf=run_rho_inf,
            kinematics=run_kinematics,
            newton_max_iterations=run_newton_max_iterations,
            newton_rtol=run_newton_rtol,
            newton_atol=run_newton_atol,
            load_steps=run_load_steps,
        )

    elasticity_modules: list[ObjectElasticityModule] = []
    elasticity_by_object_id: dict[str, Elasticity] = {}
    for handle in s._magnets:
        if handle._elasticity is not None:
            oid = handle._object_id if handle._object_id is not None else handle._name
            elasticity_modules.append(
                ObjectElasticityModule(
                    id=f"{oid}:elasticity",
                    object_id=oid,
                    elasticity=handle._elasticity,
                )
            )
            elasticity_by_object_id[oid] = handle._elasticity
    for solid_handle in s._solids:
        if solid_handle._elasticity is not None:
            oid = solid_handle._object_id
            elasticity_modules.append(
                ObjectElasticityModule(
                    id=f"{oid}:elasticity",
                    object_id=oid,
                    elasticity=solid_handle._elasticity,
                )
            )
            elasticity_by_object_id[oid] = solid_handle._elasticity

    magnetoelastic_modules: list[ObjectMagnetoelasticModule] = []
    for handle in s._magnets:
        if handle._magnetoelastic is not None:
            oid = handle._object_id if handle._object_id is not None else handle._name
            resolved_law = handle._magnetoelastic.resolve_law_ir(
                elasticity_by_object_id.get(oid),
                default_name=f"{oid}_mel",
            )
            magnetoelastic_modules.append(
                ObjectMagnetoelasticModule(
                    id=f"{oid}:magnetoelastic",
                    object_id=oid,
                    coupling=handle._magnetoelastic,
                    resolved_law=resolved_law,
                )
            )

    piezoelectric_modules: list[ObjectPiezoelectricModule] = []
    for handle in s._magnets:
        if handle._piezoelectricity is not None:
            oid = handle._object_id if handle._object_id is not None else handle._name
            piezoelectric_modules.append(
                ObjectPiezoelectricModule(
                    id=f"{oid}:piezoelectric",
                    object_id=oid,
                    piezoelectricity=handle._piezoelectricity,
                )
            )
    for solid_handle in s._solids:
        if solid_handle._piezoelectricity is not None:
            oid = solid_handle._object_id
            piezoelectric_modules.append(
                ObjectPiezoelectricModule(
                    id=f"{oid}:piezoelectric",
                    object_id=oid,
                    piezoelectricity=solid_handle._piezoelectricity,
                )
            )

    problem = Problem(
        name=s._name,
        magnets=magnets,
        energy=energy,
        study=study,
        discretization=DiscretizationHints(**disc_kwargs) if disc_kwargs else None,
        runtime=rt,
        runtime_metadata=runtime_metadata,
        auxiliary_geometries=tuple(s._auxiliary_geometries),
        auxiliary_geometry_roles=dict(s._auxiliary_geometry_roles),
        auxiliary_geometry_names=dict(s._auxiliary_geometry_names),
        auxiliary_geometry_object_ids=dict(s._auxiliary_geometry_object_ids),
        current_modules=tuple(s._current_modules),
        antenna_port_modes=tuple(s._antenna_port_modes),
        antenna_field_solve_stages=tuple(s._antenna_field_solve_stages),
        antenna_target_projections=tuple(s._antenna_target_projections),
        solved_antenna_drives=tuple(s._solved_antenna_drives),
        antenna_spectrum_requests=tuple(s._antenna_spectrum_requests),
        field_drives=tuple(s._field_drives),
        mask_field_drives=tuple(s._mask_field_drives),
        monitors=tuple(s._planar_monitors),
        spin_torques=tuple(s._spin_torques),
        spin_torque_activation=dict(s._spin_torque_activation),
        spin_transports=tuple(s._spin_transports),
        couplings=s._couplings.items(),
        exchange_bias_interfaces=tuple(s._exchange_bias_interfaces),
        interfacial_anisotropies=tuple(s._interfacial_anisotropies),
        tunnel_barriers=tuple(s._tunnel_barriers),
        external_circuits=tuple(s._external_circuits),
        temperature=s._thermal_noise.temperature if s._thermal_noise is not None else None,
        thermodynamics=(
            Thermodynamics(
                scaling=s._thermodynamics_scaling,
                allow_zero_ms=s._allow_zero_ms,
            )
            if (s._thermodynamics_scaling is not None or s._allow_zero_ms)
            else None
        ),
        excitation_analysis=s._excitation_analysis,
        geometry_asset_cache=s._geometry_asset_cache,
        mechanical_bcs=tuple(s._mechanical_bcs),
        mechanical_interfaces=tuple(s._mechanical_interfaces),
        mechanical_loads=tuple(s._mechanical_loads),
        elasticity_modules=tuple(elasticity_modules),
        magnetoelastic_modules=tuple(magnetoelastic_modules),
        piezoelectric_modules=tuple(piezoelectric_modules),
        electric_bcs=tuple(s._electric_bcs),
        acoustic_drives=tuple(s._acoustic_drives),
        magnetization_constraints=tuple(s._magnetization_constraints),
        equilibrium_mechanical_state=(
            dispersive_nep_spec.equilibrium_mechanics
            if dispersive_nep_spec is not None
            else None
        ),
        pbc=s._pbc,
        parameters=s._parameters if s._parameters.names else None,
    )
    workflow = problem.runtime_metadata.get("mesh_workflow", {})
    if s._domain_mesh_source is not None and s._domain_marker_owners is None:
        s._domain_marker_owners = copy.deepcopy(workflow.get("domain_marker_owners"))
    return problem


def _collect_published_material_assets(
    magnets: Sequence[MagnetHandle],
    current: object,
    *,
    solids: Sequence[SolidHandle] = (),
) -> dict[str, Any] | None:
    selected_magnets = [
        (magnet, version)
        for magnet in magnets
        if (version := magnet._material_version) is not None
    ]
    selected_solids = [
        (solid_handle, version)
        for solid_handle in solids
        if (version := solid_handle._material_version) is not None
    ]
    if not selected_magnets and not selected_solids:
        return None

    from fullmag.runtime.material_assets import (
        MATERIAL_ASSETS_VERSION,
        _MAGNETOELASTIC_PROPERTY_KEYS,
        _MECHANICAL_PROPERTY_KEYS,
        add_published_material_asset,
        canonical_material_assets,
    )

    metadata = canonical_material_assets(current) if current is not None else {
        "version": MATERIAL_ASSETS_VERSION,
        "materials": [],
        "assignments": {},
        "object_ids": {},
    }
    for magnet, version in selected_magnets:
        mat_class = version.material_class
        props: dict[str, Any] = {
            "Ms": magnet.Ms,
            "Aex": magnet.Aex,
            "alpha": magnet._alpha_value,
            "Dind": magnet.Dind,
            "Dbulk": magnet.Dbulk,
        }
        if mat_class == "magnetoelastic":
            saved = version._source["properties"]
            for key in (*_MECHANICAL_PROPERTY_KEYS, *_MAGNETOELASTIC_PROPERTY_KEYS):
                if key in saved:
                    props[key] = saved[key]
            if magnet._elasticity is not None:
                try:
                    mech = elasticity_to_catalog_properties(magnet._elasticity)
                except ValueError:
                    mech = None
                if mech is not None:
                    for key in _MECHANICAL_PROPERTY_KEYS:
                        props.pop(key, None)
                    props.update(mech)
            if magnet._magnetoelastic is not None:
                mel = coupling_to_catalog_properties(magnet._magnetoelastic)
                for key in _MAGNETOELASTIC_PROPERTY_KEYS:
                    props.pop(key, None)
                props.update(mel)
        add_published_material_asset(
            metadata,
            name=magnet._name,
            object_id=magnet._object_id or magnet._name,
            display_name=version.display_name,
            source=version._copy_source(),
            properties=props,
            active_dmi=magnet._active_material_dmi,
            material_class=mat_class,
        )
    for solid_handle, version in selected_solids:
        props = dict(version._source["properties"])
        if solid_handle._elasticity is not None:
            try:
                mech = elasticity_to_catalog_properties(solid_handle._elasticity)
            except ValueError:
                mech = None
            if mech is not None:
                props = {
                    "Ms": None,
                    "Aex": None,
                    "Dind": None,
                    "Dbulk": None,
                    **mech,
                }
        add_published_material_asset(
            metadata,
            name=solid_handle._name,
            object_id=solid_handle._object_id,
            display_name=version.display_name,
            source=version._copy_source(),
            properties=props,
            active_dmi=set(),
            material_class="elastic_solid",
        )
    return metadata


def _uniform_material_dmi_coefficient(
    magnets: Sequence[MagnetHandle],
    parameter: str,
) -> float | None:
    """Return a legacy global DMI coefficient only when all objects agree."""
    if not magnets:
        return None
    values = [magnet._dmi_coefficient(parameter) for magnet in magnets]
    effective_values = [0.0 if value is None else value for value in values]
    if any(value != effective_values[0] for value in effective_values[1:]):
        details = ", ".join(
            f"{magnet._object_id or magnet._name}={value!r}"
            for magnet, value in zip(magnets, values)
        )
        raise ValueError(
            f"legacy study-level {parameter} lowering requires the same value for every "
            f"magnetic object; per-object values: {details}"
        )
    if all(value is None for value in values):
        return None
    return effective_values[0]


def _uniform_material_dmi_interface_normal(
    magnets: Sequence[MagnetHandle],
) -> tuple[float, float, float] | MaterialParameterField | None:
    """Resolve one shared interface normal (uniform 3-vector or MaterialParameterField)."""
    if not magnets:
        return None

    # Check whether any magnet authored a spatially varying MaterialParameterField.
    field_normals: list[tuple[MagnetHandle, MaterialParameterField]] = [
        (magnet, magnet.dmi_interface_normal)
        for magnet in magnets
        if isinstance(magnet.dmi_interface_normal, MaterialParameterField)
    ]
    if field_normals:
        first_field = field_normals[0][1]
        first_ir = first_field.to_ir()
        # If all magnets share the same field (or only one magnet exists), lower
        # directly to InterfacialDMI(interface_normal=first_field).
        for magnet in magnets:
            val = magnet.dmi_interface_normal
            if val is None:
                continue
            if isinstance(val, MaterialParameterField):
                if val.to_ir() != first_ir or val.values != first_field.values:
                    raise ValueError(
                        "legacy study-level InterfacialDMI interface_normal lowering requires "
                        "all magnets to agree on the interface_normal field"
                    )
            else:
                raise ValueError(
                    "legacy study-level InterfacialDMI interface_normal lowering cannot mix "
                    "uniform vector and MaterialParameterField across magnets"
                )
        return first_field

    default_normal = (0.0, 0.0, 1.0)
    effective_normals: list[tuple[float, float, float]] = []
    authored_normals: list[tuple[float, float, float]] = []
    for magnet in magnets:
        if magnet.dmi_interface_normal is None:
            effective_normals.append(default_normal)
            continue

        raw_normal = as_vector3(magnet.dmi_interface_normal, "dmi_interface_normal")
        if any(not math.isfinite(component) for component in raw_normal):
            raise ValueError("dmi_interface_normal must contain finite values")
        norm = math.hypot(*raw_normal)
        if not math.isfinite(norm) or norm <= 1.0e-15:
            raise ValueError("dmi_interface_normal must be non-zero")
        effective_normals.append(tuple(component / norm for component in raw_normal))
        authored_normals.append(raw_normal)

    if not authored_normals:
        return None

    reference = effective_normals[0]
    if any(
        abs(reference[axis] - normal[axis]) > 1e-12
        for normal in effective_normals[1:]
        for axis in range(3)
    ):
        details = ", ".join(
            f"{magnet._object_id or magnet._name}={normal!r}"
            for magnet, normal in zip(magnets, effective_normals)
        )
        raise ValueError(
            "legacy study-level InterfacialDMI interface_normal lowering requires "
            f"all magnets to agree on the effective normal; values: {details}"
        )
    return authored_normals[0]


# ---------------------------------------------------------------------------
# Run / Relax
# ---------------------------------------------------------------------------

def _guard_profile_direct_execution() -> None:
    if (
        "execution_profile" in _state._extra_runtime_metadata
        and not _capture_binding.current().enabled
    ):
        raise RuntimeError(
            "execution_profile_requires_shared_materialization: eager Python solver "
            "execution cannot resolve a profile; submit the authored IR through the "
            "shared application materializer"
        )


def _require_magnets_for_run() -> None:
    if not _state._magnets and not any(h._elasticity is not None for h in _state._solids):
        raise ValueError("No magnets defined. Run requires explicitly authored magnetic state.")


def run(until: float) -> Any:
    """Build the problem and run until the given simulation time."""
    _require_magnets_for_run()
    if until <= 0.0:
        raise ValueError("run(until) requires a positive stop time")
    from fullmag.runtime import Simulation
    problem = _build_problem(study_kind="time_evolution")
    live = _live_session_or_none()
    if live is not None:
        _require_live_timestep(problem)
        stage_index = live.author_physical_stage(
            CapturedStage(problem=problem, entrypoint_kind="flat_run", default_until_seconds=until)
        )
        return live.submit_stage("run", stage_index, until_seconds=float(until))
    if _capture_binding.current().enabled:
        _capture_binding.current().stages.append(
            _capture_magnetization_assignments(
                CapturedStage(
                    problem=problem,
                    entrypoint_kind="flat_run",
                    default_until_seconds=until,
                )
            )
        )
        _notify_provenance_stage_committed(None, fallback_kind="run")
        return problem
    _guard_profile_direct_execution()
    result = Simulation(problem).run(until=until)
    _record_result(result)
    return result


def _append_live_loop_stage(*, relax: bool, chunk_time: float) -> int:
    """Author one stage that every chunk of a live loop targets; return its index."""
    if relax:
        problem = _build_problem(study_kind="relaxation")
        stage = CapturedStage(problem=problem, entrypoint_kind="flat_relax", default_until_seconds=None)
    else:
        problem = _build_problem(study_kind="time_evolution")
        stage = CapturedStage(problem=problem, entrypoint_kind="flat_run", default_until_seconds=chunk_time)
    _require_live_timestep(problem)
    live = _live_session_or_none()
    if live is None:
        raise RuntimeError("live loop stages require an active session")
    return live.author_physical_stage(stage)


def _require_live_timestep(problem: Any) -> None:
    """Reject an LLG stage the accepted runner cannot execute, before it is submitted.

    Executable stages need a fixed timestep or an adaptive policy with an
    explicit ``dt_max``, exactly like ``study.stages.add_run``/``add_relax``.
    """
    dynamics = getattr(getattr(problem, "study", None), "dynamics", None)
    if dynamics is None:
        return
    adaptive = getattr(dynamics, "adaptive_timestep", None)
    if getattr(dynamics, "fixed_timestep", None) is not None:
        return
    if adaptive is not None and getattr(adaptive, "dt_max", None) is not None:
        return
    raise ValueError(
        "live LLG stages need an explicit timestep: call fm.solver(fix_dt=...) or "
        "fm.solver(integrator='rk23', dt_min=..., dt_max=..., max_err=...) first"
    )


def _evaluate_runwhile_condition(condition: QuantityCondition | Callable[[], bool] | bool) -> bool:
    if isinstance(condition, QuantityCondition):
        return condition.evaluate()
    if callable(condition):
        return bool(condition())
    return bool(condition)


def run_while(
    condition: QuantityCondition | Callable[[], bool] | bool,
    *,
    chunk_time: float,
    max_time: float | None = None,
    max_steps: int | None = None,
    relax: bool = False,
    **kwargs: object,
) -> Any:
    """Run in chunks while a condition is true, with explicit safety guards.

    Notes
    -----
    * `chunk_time` is in seconds of simulation time.
    * At least one guard (`max_time` or `max_steps`) is required.
    * `max_steps` guards the accumulated solver steps across all chunks.
    """
    live = _live_session_or_none()
    if live is not None:
        if kwargs:
            raise TypeError("run_while() in live mode accepts no extra relax keyword arguments")
        if max_time is None and max_steps is None:
            raise ValueError("run_while requires max_time or max_steps as a guard")
        return live.run_until(
            lambda _step: not _evaluate_runwhile_condition(condition),
            chunk_time=float(chunk_time),
            max_time=max_time,
            max_solver_steps=max_steps,
            relax=relax,
            stage_index=_append_live_loop_stage(relax=relax, chunk_time=float(chunk_time)),
        )
    _guard_profile_direct_execution()
    relax_kwargs: dict[str, object] = {}
    relax_fn = globals()["relax"]
    if kwargs:
        if relax:
            if "tol" in kwargs:
                raise ValueError("tol has been removed; use tolT or tolA")
            allowed = {
                "tolA",
                "tolT",
                "algorithm",
                "energy_tolerance",
                "relax_alpha",
                "solver",
                "dt",
                "max_error",
                "dt_min",
                "dt_max",
            }
            unsupported = sorted(set(kwargs) - allowed)
            if unsupported:
                names = ", ".join(unsupported)
                raise TypeError(f"Unsupported run_while keyword arguments: {names}")
            relax_kwargs = {key: kwargs[key] for key in allowed if key in kwargs}
        else:
            unsupported = ", ".join(sorted(kwargs))
            raise TypeError(f"Unsupported run_while keyword arguments: {unsupported}")
    cfg = RunWhileConfig(
        chunk_time=float(chunk_time),
        max_time=max_time,
        max_steps=max_steps,
        relax=relax,
    )
    relax_algorithm = str(relax_kwargs.get("algorithm", "llg_overdamped"))
    relax_alpha = relax_kwargs.get(
        "relax_alpha",
        1.0 if relax_algorithm == "llg_overdamped" else None,
    )

    def _relax_chunk_kwargs(chunk_steps: int) -> dict[str, object]:
        call_kwargs: dict[str, object] = {
            "max_steps": chunk_steps,
            "algorithm": relax_algorithm,
            "energy_tolerance": relax_kwargs.get("energy_tolerance"),
            "relax_alpha": relax_alpha,
        }
        for key in (
            "tolA",
            "tolT",
            "solver",
            "dt",
            "max_error",
            "dt_min",
            "dt_max",
        ):
            if key in relax_kwargs:
                call_kwargs[key] = relax_kwargs[key]
        return call_kwargs

    if _capture_binding.current().enabled:
        if cfg.relax:
            initial_dt = _safe_step_value(_state._last_step, "dt", 1e-13)
            dt_ref = initial_dt if initial_dt > 0.0 else 1e-13
            chunk_steps = max(1, int(math.ceil(cfg.chunk_time / dt_ref)))
            if cfg.max_steps is not None:
                chunk_steps = min(chunk_steps, cfg.max_steps)
            return relax_fn(**_relax_chunk_kwargs(chunk_steps))
        until = cfg.max_time if cfg.max_time is not None else cfg.chunk_time * float(cfg.max_steps)
        return run(until)

    total_time = 0.0
    total_solver_steps = 0
    last_result: Any | None = None
    needs_warmup = _state._last_step is None and isinstance(condition, QuantityCondition)

    while True:
        if cfg.max_steps is not None and total_solver_steps >= cfg.max_steps:
            break
        if cfg.max_time is not None and total_time >= cfg.max_time:
            break
        if not needs_warmup and not _evaluate_runwhile_condition(condition):
            break

        chunk = cfg.chunk_time
        if cfg.max_time is not None:
            chunk = min(chunk, cfg.max_time - total_time)
            if chunk <= 0.0:
                break

        if cfg.relax:
            dt_ref = _safe_step_value(_state._last_step, "dt", 1e-13)
            if not math.isfinite(dt_ref) or dt_ref <= 0.0:
                dt_ref = 1e-13
            chunk_steps = max(1, int(math.ceil(chunk / dt_ref)))
            if cfg.max_steps is not None:
                remaining = cfg.max_steps - total_solver_steps
                if remaining <= 0:
                    break
                chunk_steps = min(chunk_steps, remaining)
            last_result = relax_fn(**_relax_chunk_kwargs(chunk_steps))
        else:
            last_result = run(chunk)
        _set_magnetization_continuation_from_result(last_result)

        step_count = len(getattr(last_result, "steps", ()) or ())
        total_solver_steps += max(1, int(step_count))
        if step_count > 0:
            dt_used = _safe_step_value(_latest_step(), "dt", 0.0)
            if math.isfinite(dt_used) and dt_used > 0.0:
                total_time += float(step_count) * dt_used
            else:
                total_time += float(chunk)
        else:
            total_time += float(chunk)
        needs_warmup = False

        if getattr(last_result, "status", "completed") != "completed":
            break

    if last_result is not None:
        return last_result
    if _state._last_result is not None:
        return _state._last_result
    raise RuntimeError("run_while executed zero chunks and no prior result exists.")


def RunWhile(
    condition: QuantityCondition | Callable[[], bool] | bool,
    *,
    chunk_time: float,
    max_time: float | None = None,
    max_steps: int | None = None,
    relax: bool = False,
    **kwargs: object,
) -> Any:
    return run_while(
        condition,
        chunk_time=chunk_time,
        max_time=max_time,
        max_steps=max_steps,
        relax=relax,
        **kwargs,
    )


def relax(
    *,
    tol: object = _RELAX_UNSET,
    tolA: object = _RELAX_UNSET,
    tolT: object = _RELAX_UNSET,
    max_steps: object = _RELAX_UNSET,
    algorithm: str = _DEFAULT_RELAX_ALGORITHM,
    energy_tolerance: object = _RELAX_UNSET,
    max_relaxation_time_s: object = _RELAX_UNSET,
    max_pseudotime_s: object = _RELAX_UNSET,
    max_physical_time_s: object = _RELAX_UNSET,
    relax_alpha: object = _RELAX_UNSET,
    solver: str | None = None,
    dt: float | Literal["auto"] | None = None,
    max_error: float | None = None,
    dt_min: float | None = None,
    dt_max: float | None = None,
    field_refresh: FieldRefreshPolicy | None = None,
    stop: RelaxStop | None = None,
) -> Any:
    """Build the problem and run a relaxation study.

    Parameters
    ----------
    tolT : float, optional
        Torque convergence tolerance in tesla. Defaults to ``1e-6``.
    tolA : float, optional
        Torque convergence tolerance in A/m. Mutually exclusive with ``tolT``.
    max_steps : int
        Maximum number of relaxation steps.
    algorithm : str
        Relaxation algorithm: ``"llg_overdamped"``, ``"projected_gradient_bb"``,
        ``"nonlinear_cg"``, ``"tangent_plane_implicit"`` or ``"tangent_newton"``.
    energy_tolerance : float, optional
        Energy convergence tolerance (|ΔE| between steps).
    relax_alpha : float or None
        Gilbert damping override used *only* during relaxation.
        Default ``1.0`` gives optimal convergence for overdamped LLG.
        Set to ``None`` to keep each magnet's own material α.
        The original material α is automatically restored after relaxation.
    solver : str, optional
        Relaxation solver for ``algorithm="llg_overdamped"``.
        ``"auto"`` maps to ``"rk23"`` (mumax-like default).
    dt : float or "auto", optional
        Relaxation time-step policy for ``algorithm="llg_overdamped"``.
        ``"auto"`` enables adaptive/default stepping, while a numeric value
        enforces fixed timestep.
    max_error : float, optional
        Adaptive error tolerance for ``algorithm="llg_overdamped"``.
        Only meaningful with adaptive-capable solvers (``rk23``/``rk45``).
    dt_min : float, optional
        Minimum adaptive relaxation timestep in seconds.
    dt_max : float, optional
        Maximum adaptive relaxation timestep in seconds.
    """
    (
        stop,
        tol,
        energy_tolerance,
        max_steps,
        max_relaxation_time_s,
        tol_unit,
    ) = _resolve_flat_relax_stop(
        stop=stop,
        tol=tol,
        tolA=tolA,
        tolT=tolT,
        energy_tolerance=energy_tolerance,
        max_steps=max_steps,
        max_relaxation_time_s=max_relaxation_time_s,
        max_pseudotime_s=max_pseudotime_s,
        max_physical_time_s=max_physical_time_s,
    )
    algorithm = _resolve_relax_algorithm(algorithm)
    resolved_relax_alpha = (
        1.0
        if relax_alpha is _RELAX_UNSET and algorithm == "llg_overdamped"
        else None if relax_alpha is _RELAX_UNSET or relax_alpha is None
        else float(relax_alpha)
    )
    if algorithm != "llg_overdamped" and stop.max_relaxation_time_s is not None:
        raise ValueError(
            "max_relaxation_time_s is valid only for algorithm='llg_overdamped'"
        )

    relax_dynamics = _build_relax_llg_dynamics(
        algorithm=algorithm,
        solver=solver,
        dt=dt,
        max_error=max_error,
        dt_min=dt_min,
        dt_max=dt_max,
        field_refresh=field_refresh,
        relax_alpha=resolved_relax_alpha,
        # A live relax becomes an executable authored stage, which needs the
        # same explicit timestep policy as `study.stages.add_relax`.
        require_explicit_timestep=_live_session_or_none() is not None,
    )
    from fullmag.runtime import Simulation
    problem = _build_problem(
        study_kind="relaxation",
        relax_algorithm=algorithm,
        relax_torque_tolerance=tol,
        relax_torque_tolerance_unit=tol_unit,
        relax_energy_tolerance=energy_tolerance,
        relax_max_steps=max_steps,
        relax_max_relaxation_time_s=max_relaxation_time_s,
        relax_max_pseudotime_s=None,
        relax_max_physical_time_s=None,
        relax_stop=stop,
        relax_dynamics=relax_dynamics,
    )

    # Override damping for relaxation (does not affect subsequent fm.run()
    # calls because _build_problem() constructs a fresh Problem each time).
    if algorithm == "llg_overdamped" and resolved_relax_alpha is not None:
        import dataclasses
        new_magnets = [
            dataclasses.replace(
                magnet,
                material=dataclasses.replace(
                    magnet.material,
                    alpha=resolved_relax_alpha,
                ),
            )
            for magnet in problem.magnets
        ]
        problem = dataclasses.replace(problem, magnets=new_magnets)

    live = _live_session_or_none()
    if live is not None:
        stage_index = live.author_physical_stage(
            CapturedStage(problem=problem, entrypoint_kind="flat_relax", default_until_seconds=None)
        )
        return live.submit_stage(
            "relax",
            stage_index,
            **_drop_none_values(
                {
                    "relax_algorithm": algorithm,
                    "torque_tolerance_apm": stop.torque_tolerance_apm,
                    "energy_tolerance_j": stop.energy_tolerance_j,
                    "max_steps": stop.max_steps,
                    "max_relaxation_time_s": stop.max_relaxation_time_s,
                    "relax_alpha": resolved_relax_alpha,
                    "fixed_timestep": float(dt) if isinstance(dt, (int, float)) else None,
                    "max_error": max_error,
                }
            ),
        )

    if _capture_binding.current().enabled:
        _capture_binding.current().stages.append(
            _capture_magnetization_assignments(
                CapturedStage(
                    problem=problem,
                    entrypoint_kind="flat_relax",
                    default_until_seconds=None,
                )
            )
        )
        _notify_provenance_stage_committed(None, fallback_kind="relax")
        return problem

    _guard_profile_direct_execution()
    if isinstance(problem.study, Relaxation):
        until_seconds = _relaxation_default_until_seconds(problem.study)
    else:
        until_seconds = 1e-13 * max_steps
    result = Simulation(problem).run(until=until_seconds)
    _record_result(result)
    return result


def _relaxation_default_until_seconds(study: Relaxation) -> float:
    if study.stop.max_relaxation_time_s is not None:
        return study.stop.max_relaxation_time_s
    return float("inf")


def minimize(
    *,
    method: str = "bb",
    tol: object = _RELAX_UNSET,
    tolA: object = _RELAX_UNSET,
    tolT: object = _RELAX_UNSET,
    max_steps: int = 50_000,
    energy_tolerance: float | None = None,
) -> Any:
    """Run direct energy minimization (mumax-style Minimize alias).

    Parameters
    ----------
    method : str
        ``"bb"``/``"projected_gradient_bb"`` or ``"ncg"``/``"nonlinear_cg"``.
    tolT : float, optional
        Torque convergence tolerance in tesla. Defaults to ``1e-6``.
    tolA : float, optional
        Torque convergence tolerance in A/m. Mutually exclusive with ``tolT``.
    max_steps : int
        Maximum minimization iterations.
    energy_tolerance : float, optional
        Optional energy-delta convergence threshold.
    """
    algorithm = _resolve_minimize_algorithm(method)
    return relax(
        tol=tol,
        tolA=tolA,
        tolT=tolT,
        max_steps=max_steps,
        algorithm=algorithm,
        energy_tolerance=energy_tolerance,
        relax_alpha=None,
    )


def Minimize(
    *,
    method: str = "bb",
    tol: object = _RELAX_UNSET,
    tolA: object = _RELAX_UNSET,
    tolT: object = _RELAX_UNSET,
    max_steps: int = 50_000,
    energy_tolerance: float | None = None,
) -> Any:
    return minimize(
        method=method,
        tol=tol,
        tolA=tolA,
        tolT=tolT,
        max_steps=max_steps,
        energy_tolerance=energy_tolerance,
    )


@_not_in_live_mode('eigenmode studies run through `fullmag script.py`')
def eigenmodes(
    *,
    method: str | None = None,
    basis: BlochBasis | None = None,
    count: int = 10,
    target: str = "lowest",
    target_frequency: float | None = None,
    frequency_min: float | None = None,
    frequency_max: float | None = None,
    operator: str = "linearized_llg",
    include_demag: bool | None = None,
    equilibrium_source: str = "relax",
    equilibrium_artifact: str | None = None,
    normalization: str = "unit_l2",
    damping_policy: str = "ignore",
    k_vector: tuple[float, float, float] | None = None,
    k_sampling: object | None = None,
    bias_field_sweep: BiasFieldSweep | None = None,
    mode_tracking: ModeTracking | ParametricModeTracking | None = None,
    bc: str | dict[str, object] = "free",
    magnetostatic_bc: str = "open",
    include_mechanics: bool | None = None,
) -> Any:
    """Build the problem and queue/run an eigenmodes analysis.

    Parameters
    ----------
    count : int
        Number of eigenfrequencies/modes to compute.
    target : str
        ``"lowest"``, ``"nearest"``, or ``"frequency_window"`` target selection strategy.
    target_frequency : float, optional
        Target frequency in Hz when ``target="nearest"``.
    frequency_min, frequency_max : float, optional
        Frequency-window bounds in Hz when ``target="frequency_window"``.
    include_demag : bool
        Include demagnetization in the linearized operator.
    equilibrium_source : str
        ``"relax"`` — use preceding relaxation result,
        ``"provided"`` — use initial magnetization as-is,
        ``"artifact"`` — load from file.
    equilibrium_artifact : str, optional
        Path to equilibrium artifact when ``equilibrium_source="artifact"``.
    normalization : str
        ``"unit_l2"`` or ``"unit_max_amplitude"``.
    damping_policy : str
        ``"ignore"`` or ``"include"``.
    k_vector : tuple, optional
        Bloch k-vector for dispersion sampling.
    """
    from fullmag.runtime import Simulation
    problem = _build_problem(
        study_kind="eigenmodes",
        eigen_count=count,
        eigen_target=target,
        eigen_target_frequency=target_frequency,
        eigen_frequency_min=frequency_min,
        eigen_frequency_max=frequency_max,
        eigen_operator=operator,
        eigen_method=method,
        eigen_basis=basis,
        eigen_include_demag=include_demag,
        eigen_equilibrium_source=equilibrium_source,
        eigen_equilibrium_artifact=equilibrium_artifact,
        eigen_normalization=normalization,
        eigen_damping_policy=damping_policy,
        eigen_k_sampling=k_sampling,
        eigen_bias_field_sweep=bias_field_sweep,
        eigen_mode_tracking=mode_tracking,
        eigen_k_vector=k_vector,
        eigen_spin_wave_bc=bc,
        eigen_magnetostatic_bc=magnetostatic_bc,
        eigen_include_mechanics=include_mechanics,
    )

    if _capture_binding.current().enabled:
        _capture_binding.current().stages.append(
            CapturedStage(
                problem=problem,
                entrypoint_kind="flat_eigenmodes",
                default_until_seconds=None,
            )
        )
        _notify_provenance_stage_committed(None, fallback_kind="eigenmodes")
        return problem

    _guard_profile_direct_execution()
    result = Simulation(problem).run()
    _record_result(result)
    return result


# Inherit flat-API docstrings onto delegating StudyBuilder / StudyStagesBuilder methods
# so runtime help() and dsl_schema.v1 share one authoritative docstring source.
_STUDY_BUILDER_DOC_DELEGATES: tuple[tuple[str, Callable[..., Any]], ...] = (
    ("engine", engine),
    ("device", device),
    ("mode", mode),
    ("threads", threads),
    ("parallel_execution", parallel_execution),
    ("fem_magnetization_order", fem_magnetization_order),
    ("fem_p2_formulation", fem_p2_formulation),
    ("fem_geometry_order", fem_geometry_order),
    ("fem_demag_solver", fem_demag_solver),
    ("cell", cell),
    ("fdm", fdm),
    ("boundary_correction", boundary_correction),
    ("pbc", pbc),
    ("hmax", hmax),
    ("fem_order", fem_order),
    ("build_mesh", build_mesh),
    ("build_domain_mesh", build_domain_mesh),
    ("interactive", interactive),
    ("wait_for_solve", wait_for_solve),
    ("adaptive_mesh", adaptive_mesh),
    ("runtime_metadata", runtime_metadata),
    ("dispersion_validation", dispersion_validation),
    ("k0_kittel_validation", k0_kittel_validation),
    ("visualization", visualization),
    ("demag", demag),
    ("exchange", exchange),
    ("disable_exchange", disable_exchange),
    ("disable_demag", disable_demag),
    ("thermal_noise", thermal_noise),
    ("domain_mesh", domain_mesh),
    ("frozen_magnetic_submesh", frozen_magnetic_submesh),
    ("geometry", geometry),
    ("geometry_object", geometry_object),
    ("solid", solid),
    ("antenna_object", antenna_object),
    ("solver", solver),
    ("b_ext", b_ext),
    ("save", save),
    ("save_response", save_response),
    ("clear_outputs", clear_outputs),
    ("snapshot", snapshot),
    ("tableautosave", tableautosave),
    ("tableadd", tableadd),
    ("spin_transport", spin_transport),
    ("run", run),
    ("run_while", run_while),
    ("relax", relax),
    ("minimize", minimize),
    ("eigenmodes", eigenmodes),
    ("frequency_response", frequency_response),
)

for _sb_method_name, _sb_source_fn in _STUDY_BUILDER_DOC_DELEGATES:
    _sb_method = getattr(StudyBuilder, _sb_method_name, None)
    if _sb_method is not None:
        inherit_doc(_sb_source_fn)(_sb_method)

_STUDY_STAGES_DOC_DELEGATES: tuple[tuple[str, Callable[..., Any]], ...] = (
    ("add_relax", relax),
    ("add_run", run),
    ("add_minimize", minimize),
    ("add_eigenmodes", eigenmodes),
    ("add_frequency_response", frequency_response),
    ("add_frequency_response_stage", frequency_response),
    ("add_save_state", save_state_stage),
)

for _st_method_name, _st_source_fn in _STUDY_STAGES_DOC_DELEGATES:
    _st_method = getattr(StudyStagesBuilder, _st_method_name, None)
    if _st_method is not None:
        inherit_doc(_st_source_fn)(_st_method)
