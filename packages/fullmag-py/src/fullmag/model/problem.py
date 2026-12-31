from __future__ import annotations

from contextlib import contextmanager
import copy
import errno
import json
import math
import os
import re
import stat
import tempfile
import threading
import time
import uuid
from dataclasses import dataclass, field, replace
from enum import Enum
from hashlib import sha256
from numbers import Integral
from pathlib import Path
from typing import Any, Iterator, Mapping, Sequence

from fullmag._progress import (
    emit_progress,
    emit_progress_event,
    indeterminate_progress_phase,
)
from fullmag._validation import ensure_unique_names, require_non_empty
from fullmag.cuda_device_identity import legacy_cuda_binding
from fullmag.model._incomplete import IncompletePhysicsError
from fullmag.model.bb_pipeline import is_gpu_bb_only_pipeline
from fullmag.init.textures import PresetTexture
from fullmag.model.mask_field_drive import MaskAntenna
from fullmag.model.antenna import (
    AntennaFieldSolveStage,
    AntennaSpectrumRequest,
    AntennaTargetProjection,
    AntennaPortMode,
    AntennaFieldSource,
    DriveActivation,
    FieldTarget,
    GeometryMaskFieldProfile,
    RegionalFieldDrive,
    SincFieldProfile,
    SpinWaveExcitationAnalysis,
    SolvedAntennaDrive,
    UniformFieldProfile,
)
from fullmag.model.couplings import Coupling
from fullmag.model.constraints import FrozenSpins
from fullmag.model.circuit import ExternalCircuit
from fullmag.model.mtj import (
    ExchangeBiasInterface,
    InterfacialAnisotropy,
    TunnelBarrierInterface,
)
from fullmag.model.current_transport import CurrentTransport
from fullmag.model.discretization import DiscretizationHints, FEM, PerObjectMeshRecipe
from fullmag.model.dynamics import LLBDynamics, LLG, MagneticDynamics, PrescribedStrain
from fullmag.model.domain_frame import build_domain_frame, geometry_bounds
from fullmag.model.execution_profile import _profile_execution_selectors
from fullmag.model.energy import AirBoxPolicy, BulkDMI, CubicAnisotropy, Demag, DipolarTipField, Exchange, InterfacialDMI, Magnetoelastic, OerstedField, OerstedCylinder, PiecewiseLinear, RotatedInterfacialDMI, StaticFieldMap, ThermalNoise, UniaxialAnisotropy, Zeeman
from fullmag.model.spin_torque import (
    LegacySpinTorque,
    PrescribedSpinOrbitTorque,
    SignedScalarDrive,
    SlonczewskiSTT,
    SpinOrbitTorque,
    SpinTorqueModule,
    ZhangLiSTT,
)
from fullmag.model.spin_transport import DriftDiffusionSpinTorque, SpinDriftDiffusion
from fullmag.model.mechanics import (
    AcousticDrive,
    ElasticBody,
    ElasticMaterial,
    ElectricBoundary,
    EquilibriumMechanicalState,
    HarmonicSurfaceTraction,
    IdtSurfaceTraction,
    MagnetostrictionLaw,
    MechanicalBoundaryCondition,
    MechanicalLoad,
    ObjectElasticityModule,
    ObjectMagnetoelasticModule,
    ObjectPiezoelectricModule,
    PicosecondLaserStrain,
    PiezoelectricMaterial,
    SchoenbergInterface,
)
from fullmag.model.physics_scope import build_physics_graph
from fullmag.model.parameters import ParameterLibrary
from fullmag.model.outputs import (
    SaveDispersion,
    SaveEigenDiagnostics,
    SaveField,
    SaveMode,
    SaveQuantity,
    SaveResponse,
    SaveScalar,
    SaveSpectrum,
    Snapshot,
)
from fullmag.model.planar_monitor import PlanarMonitor
from fullmag.model.structure import (
    Ferromagnet,
    Material,
    MaterialParameterAssignment,
    MaterialParameterField,
    NonMagneticSolid,
    ObjectRegion,
    Region,
    StrainThermodynamicLaw,
    Thermodynamics,
    _parameter_name_to_ir,
)
from fullmag.model.study import (
    AntennaFieldSolve,
    BiasCurrentSweep,
    Eigenmodes,
    FieldOnly,
    FrequencyResponse,
    Hysteresis,
    IvSweep,
    NonlinearAutoOscillator,
    NonlinearDispersion,
    NonlinearFrequencyResponse,
    FloquetStability,
    DispersiveNep,
    Relaxation,
    RfFrequencySweep,
    TimeEvolution,
)
from fullmag.model.selection import SelectionDefinition

IR_VERSION = "0.3.0"
API_VERSION = "0.3.0"
SERIALIZER_VERSION = "0.3.0"

_FDM_M2_OPERATOR_VERSION = "fdm_coupled_charge_spin_fv_block_gmres.v1"
_FEM_M2_OPERATOR_VERSION = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"

# Keep the shared-domain cache namespace separate from the older per-object
# ``.npz`` cache.  The version is part of the digest, so changing the cache
# document or the generation contract cannot silently reuse an old artifact.
# v8 invalidated v7 source-face corner targets. v9 invalidates meshes generated
# with alias-shadowed per-geometry hmax policies; reusing them could retain a
# neighboring geometry's size field after canonical owner binding changes.
# v11 excludes isolated Gmsh construction points from mixed-v2 P1 state nodes.
# Retain old artifacts, but never reuse their unbound zero-support state DOFs.
# Shared-domain cache schema v2 also invalidates reports whose named Air
# physical-group tag was not normalized to canonical marker 0.
_FEM_MESH_CACHE_VERSION = "v12"
_FEM_SHARED_DOMAIN_CACHE_SCHEMA = "fullmag.fem.shared-domain-cache.v2"

_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


def _fem_verified_source_snapshot_sha256() -> str | None:
    """Return the launcher-provided source identity when it is well formed.

    The native Windows/managed launchers verify the source snapshot before
    exporting this value.  Local/source-only Python runs intentionally do not
    opt into the trusted cache when the value is absent or malformed.
    """
    raw = os.environ.get("FULLMAG_SOURCE_SNAPSHOT_SHA256", "").strip().lower()
    return raw if _SHA256_RE.fullmatch(raw) is not None else None


def _air_grading_cache_contract(
    universe: Mapping[str, object] | None,
    workflow: Mapping[str, object] | None,
) -> dict[str, str]:
    # Match live_geometry_mesh_build::mesh_input_sha256. Older air domains could
    # start at the outer size even when the adjacent body had a finer target.
    if not universe or universe.get("airbox_hmin") is not None or (workflow or {}).get("automatic"):
        return {}
    padding = universe.get("padding")
    if universe.get("size") is not None or (
        isinstance(padding, (tuple, list))
        and any(
            isinstance(value, (int, float)) and not isinstance(value, bool) and value > 0.0
            for value in padding
        )
    ):
        return {"air_grading_policy": "body_target.v1"}
    return {}


def _region_geometry_cache_contract(
    regions: Sequence[Mapping[str, object]] | None,
) -> dict[str, str]:
    # Older regional meshes could ignore rotations and cylinder end caps.
    # Keep unrelated cache entries valid, including material-only regions.
    if any(
        region.get("enabled", True)
        and (region.get("mesh_policy") is not None or region.get("realization_policy") == "conformal")
        for region in regions or ()
    ):
        return {"region_field_geometry": "rigid_finite.v1"}
    return {}


def _fem_resolved_mesh_policy_sha256(
    hints: FEM,
    *,
    study_universe: Mapping[str, object] | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
    object_regions: Sequence[Mapping[str, object]] | None,
) -> str:
    """Hash the complete resolved mixed-mesh policy used by the producer.

    This is deliberately separate from the authoring-document digest in the
    receipt.  It binds the execution policy (Gmsh/repair/certifier algorithms
    and thread contract) as well as every resolved mesh control, so a trusted
    artifact cannot survive a policy change merely because its geometry key
    stayed the same.
    """
    from fullmag.meshing._certification_receipt import (
        ARTIFACT_SCHEMA_V2,
        MIXED_CERTIFIER_ALGORITHM,
        MIXED_CERTIFIER_ALGORITHM_V2,
        MIXED_CERTIFIER_ALGORITHM_V3,
        MIXED_REPAIR_ALGORITHM,
    )
    from fullmag.meshing._gmsh_types import MIXED_SHARED_GMSH_VERSION

    policy = {
        "schema": "fullmag.fem.mixed-resolved-policy.v1",
        "cache_version": _FEM_MESH_CACHE_VERSION,
        "fem": hints.to_mesh_ir(),
        "study_universe": study_universe,
        "mesh_workflow": mesh_workflow,
        "per_object_recipes": {
            str(name): recipe.to_ir()
            for name, recipe in (per_object_recipes or {}).items()
        },
        "object_regions": [dict(region) for region in (object_regions or [])],
        **_region_geometry_cache_contract(object_regions),
        **_air_grading_cache_contract(study_universe, mesh_workflow),
        "gmsh_version": MIXED_SHARED_GMSH_VERSION,
        "gmsh_threads": 1,
        "repair_algorithm_id": MIXED_REPAIR_ALGORITHM,
        "repair_method": "Relocate3D",
        "repair_iterations": 1,
        "certifier_algorithm_ids": sorted(
            (
                MIXED_CERTIFIER_ALGORITHM,
                MIXED_CERTIFIER_ALGORITHM_V2,
                MIXED_CERTIFIER_ALGORITHM_V3,
            )
        ),
        "artifact_schema": ARTIFACT_SCHEMA_V2,
        "topology_fingerprint_versions": ["v2", "v3"],
    }
    encoded = json.dumps(
        policy,
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=False,
        allow_nan=False,
    ).encode("utf-8")
    return sha256(encoded).hexdigest()


def _fem_cache_contract_identity(
    *,
    resolved_policy_sha256: str | None = None,
) -> dict[str, object]:
    """Return producer compatibility fields shared by every FEM cache.

    The per-object cache predates the v2 artifact manifest and has no
    provenance document of its own. Keeping these fields in its canonical key
    prevents a Gmsh/repair/certifier or source-compatibility change from
    becoming a false warm hit. The launcher-provided snapshot is optional for
    local source-only runs; trusted shared-domain reuse still requires it.
    """
    from fullmag.meshing._certification_receipt import (
        ARTIFACT_SCHEMA_V2,
        MIXED_CERTIFIER_ALGORITHM,
        MIXED_CERTIFIER_ALGORITHM_V2,
        MIXED_CERTIFIER_ALGORITHM_V3,
        MIXED_REPAIR_ALGORITHM,
    )
    from fullmag.meshing._gmsh_types import MIXED_SHARED_GMSH_VERSION

    identity: dict[str, object] = {
        "source_snapshot_sha256": _fem_verified_source_snapshot_sha256(),
        "antenna_bridge_realization": "exact_identity_noop.v1",
        "source_compatibility_epoch": "fullmag.fem.meshing.production-closure.2026-08-31.v1",
        "gmsh_version": MIXED_SHARED_GMSH_VERSION,
        "gmsh_threads": 1,
        "repair_algorithm_id": MIXED_REPAIR_ALGORITHM,
        "repair_method": "Relocate3D",
        "repair_iterations": 1,
        "certifier_algorithm_ids": sorted(
            (
                MIXED_CERTIFIER_ALGORITHM,
                MIXED_CERTIFIER_ALGORITHM_V2,
                MIXED_CERTIFIER_ALGORITHM_V3,
            )
        ),
        "artifact_schema": ARTIFACT_SCHEMA_V2,
        "topology_fingerprint_versions": ["v2", "v3"],
    }
    if resolved_policy_sha256 is not None:
        identity["resolved_policy_sha256"] = resolved_policy_sha256
    return identity


@dataclass(frozen=True, slots=True)
class FdmPbc:
    axes: tuple[bool, bool, bool]
    demag: str = "open"
    image_counts: tuple[int, int, int] | None = None

    def __post_init__(self) -> None:
        axes = tuple(bool(value) for value in self.axes)
        if len(axes) != 3:
            raise ValueError("FdmPbc.axes must contain exactly three booleans")
        object.__setattr__(self, "axes", axes)

        demag = self.demag.strip().lower()
        if demag not in {"open", "truncated_images", "periodic_airbox_k0"}:
            raise ValueError(
                "FdmPbc.demag must be 'open', 'truncated_images', or 'periodic_airbox_k0'"
            )
        object.__setattr__(self, "demag", demag)

        if demag == "periodic_airbox_k0" and sum(axes) not in {1, 2}:
            raise ValueError(
                "FdmPbc.demag='periodic_airbox_k0' requires one or two periodic axes "
                "and at least one open axis"
            )

        if demag != "truncated_images" and self.image_counts is not None:
            raise ValueError("FdmPbc.image_counts require demag='truncated_images'")

        if self.image_counts is not None:
            counts = tuple(int(value) for value in self.image_counts)
            if len(counts) != 3:
                raise ValueError("FdmPbc.image_counts must contain exactly three integers")
            if any(value < 0 for value in counts):
                raise ValueError("FdmPbc.image_counts must be non-negative")
            object.__setattr__(self, "image_counts", counts)

    def to_ir(self) -> dict[str, object]:
        payload: dict[str, object] = {
            "axes": ["periodic" if enabled else "open" for enabled in self.axes],
            "demag": self.demag,
        }
        if self.image_counts is not None:
            payload["image_counts"] = list(self.image_counts)
        return payload


def _pbc_to_ir(pbc: FdmPbc | tuple[bool, bool, bool] | None) -> dict[str, object] | None:
    if pbc is None:
        return None
    if isinstance(pbc, FdmPbc):
        return pbc.to_ir()
    return FdmPbc(tuple(bool(value) for value in pbc)).to_ir()


def _fdm_cell_centers_from_asset(asset: dict[str, Any]) -> list[list[float]]:
    cells = [int(value) for value in asset.get("cells", [0, 0, 0])]
    cell_size = [float(value) for value in asset.get("cell_size", [0.0, 0.0, 0.0])]
    origin = [float(value) for value in asset.get("origin", [0.0, 0.0, 0.0])]
    points: list[list[float]] = []
    for kz in range(cells[2]):
        z = origin[2] + (kz + 0.5) * cell_size[2]
        for ky in range(cells[1]):
            y = origin[1] + (ky + 0.5) * cell_size[1]
            for kx in range(cells[0]):
                x = origin[0] + (kx + 0.5) * cell_size[0]
                points.append([x, y, z])
    return points


def _node_mask_for_region_marker(mesh_ir: dict[str, Any], marker: int) -> list[bool]:
    nodes = mesh_ir.get("nodes") or []
    elements = mesh_ir.get("elements") or []
    element_markers = mesh_ir.get("element_markers") or []
    active = [False] * len(nodes)
    for element, element_marker in zip(elements, element_markers, strict=False):
        if int(element_marker) != marker:
            continue
        for node_index in element:
            index = int(node_index)
            if 0 <= index < len(active):
                active[index] = True
    return active


def _object_transform_for_magnet_geometry(geometry: object) -> dict[str, object]:
    from fullmag.model.geometry import Translate

    translation = [0.0, 0.0, 0.0]
    cursor = geometry
    while isinstance(cursor, Translate):
        offset = cursor.offset
        translation[0] += float(offset[0])
        translation[1] += float(offset[1])
        translation[2] += float(offset[2])
        cursor = cursor.geometry

    bounds_min, bounds_max = geometry_bounds(geometry)
    transform: dict[str, object] = {
        "translation": translation,
        "rotation_quat": [0.0, 0.0, 0.0, 1.0],
        "scale": [1.0, 1.0, 1.0],
        "pivot": [0.0, 0.0, 0.0],
    }
    if bounds_min is not None and bounds_max is not None:
        transform["object_bounds_min"] = [float(value) for value in bounds_min]
        transform["object_bounds_max"] = [float(value) for value in bounds_max]
    return transform


def _materialize_preset_texture_initial_conditions(
    magnets_ir: list[dict[str, Any]],
    magnets: Sequence["Ferromagnet"],
    geometry_assets: dict[str, Any] | None,
    *,
    preserve_fdm_multilayer_presets: bool = False,
) -> list[dict[str, Any]]:
    if not geometry_assets:
        return magnets_ir

    from fullmag.runtime.initial_state import prepare_initial_magnetization

    fdm_assets = {
        str(asset.get("geometry_name")): dict(asset)
        for asset in (geometry_assets.get("fdm_grid_assets") or [])
    }
    fem_assets = {
        str(asset.get("geometry_name")): dict(asset)
        for asset in (geometry_assets.get("fem_mesh_assets") or [])
    }
    domain_asset = geometry_assets.get("fem_domain_mesh_asset")
    domain_mesh_ir = (
        dict(domain_asset.get("mesh"))
        if isinstance(domain_asset, dict) and isinstance(domain_asset.get("mesh"), dict)
        else None
    )
    region_markers = {
        str(entry.get("geometry_name")): int(entry.get("marker"))
        for entry in ((domain_asset or {}).get("region_markers") or [])
        if isinstance(entry, dict)
        and isinstance(entry.get("geometry_name"), str)
        and isinstance(entry.get("marker"), int)
    }

    materialized = copy.deepcopy(magnets_ir)
    for magnet_ir, magnet in zip(materialized, magnets, strict=True):
        initial = magnet_ir.get("initial_magnetization")
        if not isinstance(initial, dict) or initial.get("kind") != "preset_texture":
            continue
        if initial.get("preset_kind") == "uniform":
            params = initial.get("preset_params")
            direction = params.get("direction") if isinstance(params, dict) else None
            if isinstance(direction, list) and len(direction) == 3:
                from fullmag.init.preset_eval import evaluate_preset_texture

                value = evaluate_preset_texture(
                    "uniform", {"direction": direction}, [(0.0, 0.0, 0.0)]
                ).values[0]
                magnet_ir["initial_magnetization"] = {
                    "kind": "uniform",
                    "value": [float(component) for component in value],
                }
                continue
        object_transform = _object_transform_for_magnet_geometry(magnet.geometry)

        geometry_name = magnet.geometry.geometry_name
        sampled_values: list[list[float]] | None = None

        if domain_asset is not None and (
            geometry_name in region_markers or magnet.name in region_markers
        ):
            # Shared-domain FEM meshes are reordered by the Rust planner before
            # execution. Keep analytic preset_texture descriptors intact so they
            # are sampled on the final node ordering instead of pre-sampling a
            # fragile full-domain array here.
            continue
        elif geometry_name in fdm_assets:
            if preserve_fdm_multilayer_presets:
                # The FDM multilayer planner samples analytic presets after it
                # resolves each object's native grid and active mask. Sampling
                # here would instead bind the texture to the padded study-wide
                # asset grid, which may have a different cell count.
                continue
            asset = fdm_assets[geometry_name]
            sample_points = _fdm_cell_centers_from_asset(asset)
            sampled = prepare_initial_magnetization(
                initial,
                sample_points,
                object_transform=object_transform,
            )
            active_mask = asset.get("active_mask")
            if isinstance(active_mask, list) and len(active_mask) == len(sampled):
                sampled_values = [
                    vector.tolist() if bool(active_mask[index]) else [0.0, 0.0, 0.0]
                    for index, vector in enumerate(sampled)
                ]
            else:
                sampled_values = sampled.tolist()
        elif geometry_name in fem_assets:
            mesh_wrapper = fem_assets[geometry_name]
            mesh_ir = mesh_wrapper.get("mesh") if isinstance(mesh_wrapper.get("mesh"), dict) else None
            if mesh_ir is not None:
                sampled = prepare_initial_magnetization(
                    initial,
                    mesh_ir.get("nodes") or [],
                    object_transform=object_transform,
                )
                sampled_values = sampled.tolist()
        if sampled_values is None:
            raise ValueError(
                f"magnet '{magnet.name}' uses preset_texture but no executable mesh/grid assets were available for pre-sampling"
            )

        magnet_ir["initial_magnetization"] = {
            "kind": "sampled_field",
            "values": sampled_values,
        }

    return materialized


def _fem_mesh_cache_dir() -> Path | None:
    raw = os.environ.get("FULLMAG_FEM_MESH_CACHE_DIR")
    if raw is not None and not raw.strip():
        return None
    if raw:
        path = Path(raw).expanduser()
    elif (cache_root := os.environ.get("FULLMAG_CACHE_ROOT")) and cache_root.strip():
        path = Path(cache_root).expanduser() / "fem_mesh_assets"
    else:
        path = Path.cwd() / ".fullmag" / "local" / "cache" / "fem_meshes"
    if not path.is_dir():
        path.mkdir(parents=True, exist_ok=True)
    return path


def _fsync_cache_file(path: Path) -> None:
    """Flush a cache file before it is made visible to another process.

    NumPy writes the ``.npz`` archive directly.  Opening the completed file in
    read/write mode is intentional: on Windows ``FlushFileBuffers`` (used by
    ``os.fsync``) requires a writable handle, while POSIX accepts either mode.
    """
    with path.open("r+b") as stream:
        stream.flush()
        os.fsync(stream.fileno())


def _fsync_cache_directory(path: Path) -> None:
    """Best-effort directory barrier for a cache promotion."""
    try:
        descriptor = os.open(str(path), os.O_RDONLY)
    except OSError:
        return
    try:
        os.fsync(descriptor)
    except OSError:
        pass
    finally:
        os.close(descriptor)


def _save_fem_mesh_cache_atomically(mesh: MeshData, target: Path) -> None:
    """Save a per-object FEM archive without exposing partial bytes."""
    with _fem_cache_publication(target) as temporary_path:
        mesh.save(temporary_path)


@contextmanager
def _fem_cache_publication(target: Path) -> Iterator[Path]:
    """Stage both cache formats in a unique sibling and verify the owner at promotion."""
    target = Path(target)
    target.parent.mkdir(parents=True, exist_ok=True)
    with _fem_cache_write_lock(target) as token:
        temporary_dir = Path(
            tempfile.mkdtemp(prefix=f".{target.name}.", dir=str(target.parent))
        )
        temporary_path = temporary_dir / target.name
        try:
            yield temporary_path
            _fsync_cache_file(temporary_path)
            _require_fem_cache_owner(target.with_name(f".{target.name}.lock"), token)
            os.replace(temporary_path, target)
            _fsync_cache_directory(target.parent)
        finally:
            try:
                temporary_path.unlink()
            except FileNotFoundError:
                pass
            try:
                temporary_dir.rmdir()
            except OSError:
                # A failed cleanup is harmless and must not turn a valid
                # promoted cache into a failed build; the unique directory is
                # quarantinable by the next cache maintenance pass.
                pass


def _quarantine_fem_mesh_cache_entry(
    path: Path, *, reason: str, observed_lock: os.stat_result | None = None,
) -> Path | None:
    """Quarantine corrupt data best-effort. For lock metadata, preserve the
    identity inspected for staleness and surface errors other than disappearance.
    """
    path = Path(path)
    try:
        before = observed_lock if observed_lock is not None else path.stat()
        quarantine_dir = path.parent / "quarantine"
        quarantine_dir.mkdir(parents=True, exist_ok=True)
        current = path.lstat() if observed_lock is not None else path.stat()
        if (
            not os.path.samestat(current, before)
            or current.st_size != before.st_size
            or current.st_mtime_ns != before.st_mtime_ns
        ):
            return None
        reason_digest = sha256(reason.encode("utf-8", errors="replace")).hexdigest()[:12]
        destination = quarantine_dir / (
            f"{path.name}.{time.time_ns()}-{uuid.uuid4().hex}-r{reason_digest}.corrupt"
        )
        os.replace(path, destination)
        _fsync_cache_directory(quarantine_dir)
        _fsync_cache_directory(path.parent)
        return destination
    except FileNotFoundError:
        return None
    except OSError:
        if observed_lock is not None:
            raise
        return None


def _require_fem_cache_owner(path: Path, token: str) -> None:
    try:
        owner = json.loads(path.read_text(encoding="utf-8"))
    except (FileNotFoundError, ValueError) as error:
        raise RuntimeError(f"lost FEM cache writer ownership of '{path}'") from error
    if not isinstance(owner, dict) or owner.get("token") != token:
        raise RuntimeError(f"lost FEM cache writer ownership of '{path}'")


def _write_fem_cache_lock_metadata(path: Path, payload: Mapping[str, object]) -> None:
    """Refresh only this writer's marker while its native lock remains held."""
    descriptor, temporary_name = tempfile.mkstemp(
        prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent)
    )
    os.close(descriptor)
    temporary = Path(temporary_name)
    try:
        temporary.write_text(
            json.dumps(dict(payload), sort_keys=True, separators=(",", ":")),
            encoding="utf-8",
        )
        _fsync_cache_file(temporary)
        _require_fem_cache_owner(path, str(payload["token"]))
        os.replace(temporary, path)
        _fsync_cache_directory(path.parent)
    finally:
        temporary.unlink(missing_ok=True)


def _wait_for_fem_cache_writer(path: Path, deadline: float, reason: str) -> None:
    remaining = deadline - time.monotonic()
    if remaining > 0:
        time.sleep(min(remaining, 0.05))
    if time.monotonic() >= deadline:
        raise TimeoutError(f"timed out waiting for FEM cache writer lock '{path}': {reason}")


def _set_fem_cache_guard(descriptor: int, *, release: bool) -> None:
    if os.name == "nt":
        import msvcrt

        # The locked byte may extend beyond EOF. Never write or truncate the guard.
        msvcrt.locking(descriptor, msvcrt.LK_UNLCK if release else msvcrt.LK_NBLCK, 1)
    elif os.name == "posix":
        import fcntl

        fcntl.flock(descriptor, fcntl.LOCK_UN if release else fcntl.LOCK_EX | fcntl.LOCK_NB)
    else:
        raise OSError("FEM cache writers require native interprocess locking")


@contextmanager
def _native_fem_cache_guard(path: Path, deadline: float) -> Iterator[None]:
    # The descriptor must stay at the same path across owners. Unlinking it
    # would let a late opener lock a different inode while a waiter owns this one.
    key = sha256(os.fsencode(os.path.normcase(path.name))).hexdigest()
    guard = path.with_name(f".fullmag-fem-guard-{key}")
    flags = os.O_RDWR | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        descriptor = os.open(guard, flags | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        # Never create the destination of a link on systems without O_NOFOLLOW.
        existing = guard.lstat()
        if not stat.S_ISREG(existing.st_mode) or (
            getattr(existing, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
        ):
            raise OSError(f"invalid FEM cache lock descriptor '{guard}'")
        descriptor = os.open(guard, flags)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or opened.st_nlink != 1:
            raise OSError(f"invalid FEM cache lock descriptor '{guard}'")
        while True:
            try:
                _set_fem_cache_guard(descriptor, release=False)
                break
            except OSError as error:
                if error.errno not in (errno.EAGAIN, errno.EWOULDBLOCK) and not (
                    os.name == "nt" and error.errno == errno.EACCES
                ):
                    raise
                _wait_for_fem_cache_writer(path, deadline, "native lock is held")
        try:
            current = guard.lstat()
            if not stat.S_ISREG(current.st_mode) or not os.path.samestat(opened, current):
                raise OSError(f"FEM cache lock descriptor changed at '{guard}'")
            yield
        finally:
            _set_fem_cache_guard(descriptor, release=True)
    finally:
        os.close(descriptor)


def _legacy_fem_cache_owner_may_be_live(owner: dict[str, object], host: str) -> bool:
    # Pre-upgrade processes do not hold our native guard. PID/host evidence
    # may veto cleanup, but can never override a native lock.
    pid = owner.get("pid")
    if owner.get("guard") == "native-v1" or type(pid) is not int or pid <= 0:
        return False
    if os.name != "posix" or host == "unknown" or owner.get("host") != host:
        return True
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except (PermissionError, OverflowError):
        pass
    return True


def _claim_fem_cache_marker(
    path: Path, owner: dict[str, object], deadline: float, stale_after_s: float,
) -> None:
    while True:
        try:
            descriptor = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        except FileExistsError:
            payload = None
            try:
                observed = path.lstat()
                if not stat.S_ISREG(observed.st_mode):
                    raise OSError(f"invalid FEM cache lock metadata '{path}'")
                payload = json.loads(path.read_text(encoding="utf-8"))
                if not isinstance(payload, dict):
                    raise ValueError("invalid owner")
                heartbeat = int(payload["heartbeat_unix_ns"])
                if heartbeat <= 0:
                    raise ValueError("invalid heartbeat")
            except FileNotFoundError:
                # A legacy owner released the marker before we inspected it.
                heartbeat = None
            except (ValueError, KeyError, TypeError, OverflowError):
                # O_EXCL creates an empty file before the writer publishes JSON.
                heartbeat = observed.st_mtime_ns
            if heartbeat is not None:
                if time.time_ns() - heartbeat <= stale_after_s * 1.0e9 or (
                    isinstance(payload, dict)
                    and _legacy_fem_cache_owner_may_be_live(payload, str(owner["host"]))
                ):
                    _wait_for_fem_cache_writer(path, deadline, "owner metadata is still active")
                    continue
                moved = _quarantine_fem_mesh_cache_entry(
                    path, observed_lock=observed,
                    reason="stale-cache-lock" if payload else "stale-or-malformed-cache-lock",
                )
                if moved is None:
                    try:
                        path.lstat()
                    except FileNotFoundError:
                        pass
                    else:
                        _wait_for_fem_cache_writer(
                            path, deadline, "stale metadata could not be quarantined",
                        )
                        continue
            if time.monotonic() >= deadline:
                raise TimeoutError(f"timed out waiting for FEM cache writer lock '{path}'")
            continue
        created = None
        try:
            with os.fdopen(descriptor, "wb") as stream:
                created = os.fstat(descriptor)
                owner["heartbeat_unix_ns"] = time.time_ns()
                stream.write(json.dumps(owner, sort_keys=True, separators=(",", ":")).encode())
                stream.flush()
                os.fsync(descriptor)
        except BaseException:
            try:
                if created is not None and os.path.samestat(created, path.lstat()):
                    path.unlink()
            except FileNotFoundError:
                pass
            raise
        return


@contextmanager
def _fem_cache_write_lock(
    target: Path,
    *,
    timeout_s: float | None = None,
    stale_after_s: float = 300.0,
) -> Iterator[str]:
    """Serialize cache publication and expose an observable owner heartbeat."""
    target = Path(target)
    lock_path = target.with_name(f".{target.name}.lock")
    if timeout_s is None:
        raw_timeout = os.environ.get("FULLMAG_FEM_CACHE_LOCK_TIMEOUT_S", "120")
        try:
            timeout_s = float(raw_timeout)
        except (TypeError, ValueError):
            timeout_s = 120.0
    if not math.isfinite(timeout_s) or timeout_s <= 0.0:
        raise ValueError("FULLMAG_FEM_CACHE_LOCK_TIMEOUT_S must be finite and positive")
    if not math.isfinite(stale_after_s) or stale_after_s <= 0.0:
        raise ValueError("stale_after_s must be finite and positive")

    token = uuid.uuid4().hex
    started_ns = time.time_ns()
    owner: dict[str, object] = {
        "schema": "fullmag.fem.cache-lock.v1",
        "guard": "native-v1",
        "token": token,
        "pid": os.getpid(),
        "thread": threading.get_ident(),
        "host": os.environ.get("COMPUTERNAME") or os.environ.get("HOSTNAME") or "unknown",
        "target": str(target),
        "started_unix_ns": started_ns,
        "heartbeat_unix_ns": started_ns,
    }
    deadline = time.monotonic() + timeout_s
    with _native_fem_cache_guard(lock_path, deadline):
        _claim_fem_cache_marker(lock_path, owner, deadline, stale_after_s)
        stop_heartbeat = threading.Event()

        def heartbeat() -> None:
            while not stop_heartbeat.wait(15.0):
                owner["heartbeat_unix_ns"] = time.time_ns()
                try:
                    _write_fem_cache_lock_metadata(lock_path, owner)
                except (OSError, RuntimeError):
                    return

        heartbeat_thread = threading.Thread(
            target=heartbeat,
            name="fullmag-fem-cache-heartbeat",
            daemon=True,
        )
        try:
            heartbeat_thread.start()
            try:
                yield token
            finally:
                stop_heartbeat.set()
                # A pending heartbeat must finish before the next owner enters.
                heartbeat_thread.join()
        finally:
            try:
                _require_fem_cache_owner(lock_path, token)
            except RuntimeError:
                pass
            else:
                lock_path.unlink()
                _fsync_cache_directory(lock_path.parent)


def _file_content_sha256(path: Path) -> str:
    digest = sha256()
    with path.open("rb") as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def _geometry_cache_fingerprint(geometry: object) -> dict[str, object]:
    from fullmag.model.geometry import ImportedGeometry

    fingerprint: dict[str, object] = {
        "geometry": geometry.to_ir(),
    }
    if isinstance(geometry, ImportedGeometry):
        source_path = Path(geometry.source)
        fingerprint["source_path"] = str(source_path)
        if source_path.exists():
            stat = source_path.stat()
            fingerprint["source_stat"] = {
                "size": stat.st_size,
                "mtime_ns": stat.st_mtime_ns,
            }
            # Metadata alone can produce a false hit when an importer replaces
            # a file in place while preserving size and timestamps. Include a
            # content digest in the key; the chunked read keeps peak memory
            # bounded for large STEP/STL/MSH inputs.
            fingerprint["source_sha256"] = _file_content_sha256(source_path)
    return fingerprint


def _fem_mesh_cache_key(
    geometry: object,
    hints: FEM,
    *,
    study_universe: dict[str, object] | None = None,
    mesh_workflow: dict[str, object] | None = None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None = None,
    owner_geometry_names: Sequence[str] | None = None,
    object_id: str | None = None,
    _coincident_closure: object | None = None,
) -> str:
    resolved_owner_geometry_names = sorted(
        owner_geometry_names
        if owner_geometry_names is not None
        else (str(getattr(geometry, "geometry_name", "")),)
    )
    payload = {
        "version": _FEM_MESH_CACHE_VERSION,
        "geometry": _geometry_cache_fingerprint(geometry),
        "object_id": object_id,
        "fem": hints.to_mesh_ir(),
        "study_universe": study_universe,
        "mesh_workflow": mesh_workflow,
        "owner_geometry_names": resolved_owner_geometry_names,
        **_air_grading_cache_contract(study_universe, mesh_workflow),
        "per_object_recipes": {
            str(name): recipe.to_ir()
            for name, recipe in (per_object_recipes or {}).items()
        },
        "cache_identity": _fem_cache_contract_identity(),
    }
    # Older primitive mesh generators silently dropped periodic face pairs.
    # Invalidate affected per-object entries, retaining unrelated cached meshes.
    if any(
        isinstance(options, Mapping) and options.get("periodic_pair_ids")
        for options in ((mesh_workflow or {}).get("mesh_options"), (mesh_workflow or {}).get("default_mesh"))
    ):
        payload["periodic_mesh_dispatch"] = "occ_pairs.v1"
    if _coincident_closure is not None:
        payload["coincident_closure"] = _coincident_closure.to_ir()
    return sha256(
        json.dumps(
            payload,
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=False,
            allow_nan=False,
        ).encode("utf-8")
    ).hexdigest()


def _serialize_spacer_kinds_by_pair(
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None,
) -> list[dict[str, object]]:
    if not spacer_kinds_by_pair:
        return []
    items: list[tuple[tuple[str, str], str]] = []
    for raw_pair, kind in spacer_kinds_by_pair.items():
        a, b = str(raw_pair[0]), str(raw_pair[1])
        canon_pair = (a, b) if a <= b else (b, a)
        items.append((canon_pair, str(kind)))
    items.sort(key=lambda item: item[0])
    return [{"pair": [a, b], "spacer_kind": kind} for (a, b), kind in items]


def compute_coaxial_spacer_metadata(
    *,
    alias_to_object_id: Mapping[str, str],
    tunnel_barriers: Sequence[TunnelBarrierInterface],
    couplings: Sequence[object],
    interfacial_anisotropies: Sequence[InterfacialAnisotropy],
) -> tuple[dict[tuple[str, str], str], list[dict[str, object]]]:
    """Derive v3 coaxial spacer kinds and VCMA interface hints from explicit physics."""
    from fullmag.model.mtj import resolve_mtj_object_id

    def _resolve_oid(target: object, field_name: str) -> str:
        raw = resolve_mtj_object_id(target, field_name)
        return str(alias_to_object_id.get(raw, raw))

    def _canon_pair(a: str, b: str) -> tuple[str, str]:
        return (a, b) if a <= b else (b, a)

    spacer_kinds_by_pair: dict[tuple[str, str], str] = {}
    for tb in tunnel_barriers:
        if not bool(getattr(tb, "enabled", True)):
            continue
        ref_oid = _resolve_oid(tb.reference_side, "reference_side")
        free_oid = _resolve_oid(tb.free_side, "free_side")
        spacer_kinds_by_pair[_canon_pair(ref_oid, free_oid)] = "tunnel_barrier"

    for raw_coupling in couplings:
        coupling = (
            raw_coupling.to_coupling()
            if callable(getattr(raw_coupling, "to_coupling", None))
            else raw_coupling
        )
        if not bool(getattr(coupling, "enabled", True)):
            continue
        if getattr(coupling, "kind", None) != "interlayer_exchange":
            continue
        src_payload = getattr(getattr(coupling, "source", None), "payload", {})
        dst_payload = getattr(getattr(coupling, "target", None), "payload", {})
        raw_src = src_payload.get("object")
        raw_dst = dst_payload.get("object")
        if not isinstance(raw_src, str) or not isinstance(raw_dst, str):
            continue
        src_oid = str(alias_to_object_id.get(raw_src, raw_src))
        dst_oid = str(alias_to_object_id.get(raw_dst, raw_dst))
        pair = _canon_pair(src_oid, dst_oid)
        if pair not in spacer_kinds_by_pair:
            spacer_kinds_by_pair[pair] = "metallic_ohmic"

    vcma_hints: list[dict[str, object]] = []
    for ipma in interfacial_anisotropies:
        if not bool(getattr(ipma, "enabled", True)):
            continue
        if (
            float(getattr(ipma, "vcma_xi", 0.0) or 0.0) == 0.0
            and getattr(ipma, "barrier_thickness", None) is None
        ):
            continue
        raw_target = getattr(ipma, "_target_object_id", "") or resolve_mtj_object_id(
            ipma.target, "target"
        )
        target_oid = str(alias_to_object_id.get(raw_target, raw_target))
        normal = getattr(ipma, "_unit_normal", None) or getattr(
            ipma, "normal", (0.0, 0.0, 1.0)
        )
        vcma_hints.append({"object_id": target_oid, "normal_z": float(normal[2])})
    vcma_hints.sort(key=lambda item: (str(item["object_id"]), float(item["normal_z"])))
    return spacer_kinds_by_pair, vcma_hints


def _fem_shared_domain_cache_document(
    geometries: Sequence[object],
    hints: FEM,
    *,
    study_universe: dict[str, object] | None,
    mesh_workflow: dict[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
    object_regions: Sequence[dict[str, object]] | None,
    cache_identity: Mapping[str, object] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> tuple[str, dict[str, object]]:
    """Return the persistent identity for a generated shared FEM domain.

    The cache is deliberately keyed from the resolved source geometry
    fingerprints (including imported-file stat data), not only from object
    names.  This keeps a stale cache from surviving an STL/STEP replacement
    while avoiding a repository-wide source scan on every run.
    """
    document: dict[str, object] = {
        "schema": _FEM_SHARED_DOMAIN_CACHE_SCHEMA,
        "version": _FEM_MESH_CACHE_VERSION,
        "geometries": [
            _geometry_cache_fingerprint(geometry) for geometry in geometries
        ],
        "fem": hints.to_mesh_ir(),
        "study_universe": study_universe,
        "mesh_workflow": mesh_workflow,
        "per_object_recipes": {
            str(name): recipe.to_ir()
            for name, recipe in (per_object_recipes or {}).items()
        },
        "object_regions": [dict(region) for region in (object_regions or [])],
        **_region_geometry_cache_contract(object_regions),
        **_air_grading_cache_contract(study_universe, mesh_workflow),
        "geometry_object_ids": {
            str(name): str(oid)
            for name, oid in sorted((geometry_object_ids or {}).items())
        },
        "body_material_fields": {
            str(name): dict(values)
            for name, values in sorted((body_material_fields or {}).items())
        },
        "auxiliary_geometry_roles": {
            str(name): str(role)
            for name, role in sorted((auxiliary_geometry_roles or {}).items())
        },
        "spacer_kinds_by_pair": _serialize_spacer_kinds_by_pair(spacer_kinds_by_pair),
        "vcma_interface_hints": [dict(entry) for entry in (vcma_interface_hints or ())],
    }
    # CAD sizing semantics affect which curves are realized. Keep unrelated
    # meshes reusable while rejecting cached results from older CAD policies.
    from ..meshing._cad_entities import requires_cad

    if requires_cad(mesh_workflow):
        document["cad_centroid_coverage"] = "material_sides.v1"
        # Bump only active CAD recipes. See live_geometry_mesh_build::mesh_input_sha256.
        document["cad_selection_policy"] = "owner_sizing.v3"
    if cache_identity is not None:
        document["cache_identity"] = dict(cache_identity)
    encoded = json.dumps(
        document,
        sort_keys=True,
        separators=(",", ":"),
        ensure_ascii=False,
        allow_nan=False,
    ).encode("utf-8")
    return sha256(encoded).hexdigest(), document


def _mesh_boundary_semantic_map(mesh: object) -> dict[str, int]:
    """Build a stable boundary map without importing the world module.

    Cache persistence only needs semantic marker coverage.  Preserve a role in
    the name where the typed mesh exposes one, and fall back to a marker-only
    name for legacy meshes.
    """
    raw_markers = getattr(mesh, "boundary_markers", None)
    if raw_markers is None:
        return {}
    markers = [int(value) for value in raw_markers.tolist()]
    raw_roles = getattr(mesh, "facet_roles", None)
    roles = [str(value) for value in raw_roles.tolist()] if raw_roles is not None else []
    result: dict[str, int] = {}
    for marker in sorted(set(markers)):
        marker_roles = sorted(
            {
                roles[index]
                for index, value in enumerate(markers)
                if value == marker and index < len(roles)
            }
        )
        role = marker_roles[0] if len(marker_roles) == 1 else "boundary"
        result[f"{role}_{marker}"] = marker
    return result


def resolve_geometry_sources(
    geometry: object,
    *,
    source_root: str | Path | None,
) -> object:
    if source_root is None:
        return geometry

    from fullmag.model.geometry import (
        Difference,
        ImportedGeometry,
        Intersection,
        Translate,
        Union,
    )

    root = Path(source_root)

    if isinstance(geometry, ImportedGeometry):
        source_path = Path(geometry.source)
        if source_path.is_absolute():
            return geometry
        resolved_source = (root / source_path).resolve()
        if not resolved_source.exists():
            env_session_dir = os.environ.get("FULLMAG_SESSION_DIR")
            if env_session_dir:
                session_candidate = (Path(env_session_dir) / source_path).resolve()
                if session_candidate.exists():
                    resolved_source = session_candidate
        return ImportedGeometry(
            source=str(resolved_source),
            scale=geometry.scale,
            name=geometry.name,
            volume=geometry.volume,
        )
    if isinstance(geometry, Difference):
        return Difference(
            base=resolve_geometry_sources(geometry.base, source_root=source_root),
            tool=resolve_geometry_sources(geometry.tool, source_root=source_root),
            name=geometry.name,
        )
    if isinstance(geometry, Intersection):
        return Intersection(
            a=resolve_geometry_sources(geometry.a, source_root=source_root),
            b=resolve_geometry_sources(geometry.b, source_root=source_root),
            name=geometry.name,
        )
    if isinstance(geometry, Union):
        return Union(
            a=resolve_geometry_sources(geometry.a, source_root=source_root),
            b=resolve_geometry_sources(geometry.b, source_root=source_root),
            name=geometry.name,
        )
    if isinstance(geometry, Translate):
        return Translate(
            geometry=resolve_geometry_sources(geometry.geometry, source_root=source_root),
            offset=geometry.offset,
            name=geometry.name,
        )
    return geometry


def build_geometry_assets_for_request(
    *,
    requested_backend: "BackendTarget",
    geometries: Sequence[object],
    discretization: DiscretizationHints | None,
    source_root: str | Path | None = None,
    study_universe: dict[str, object] | None = None,
    mesh_workflow: dict[str, object] | None = None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None = None,
    object_regions: Sequence[dict[str, object]] | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
    asset_cache: dict[str, dict[str, Any] | None] | None = None,
    _copy_cached_assets: bool = True,
    _include_domain_mesh_ir: bool = True,
    _realized_domain_mesh_sink: list[
        tuple[object, list[dict[str, object]], object | None]
    ] | None = None,
    _realized_object_mesh_sink: dict[str, object] | None = None,
    _coincident_closures: Mapping[str, object] | None = None,
    _frozen_source_meshes: Mapping[str, dict] | None = None,
    _automatic_mesh_inputs: dict[str, object] | None = None,
    _periodic_boundary_conditions: Mapping[str, object] | None = None,
    _airbox_estimate_only: bool = False,
    _airbox_mesh_proposal: bool = False,
    _iec_body_only: bool = False,
    _realize_automatic_mesh_only: bool = False,
) -> dict[str, Any] | None:
    if discretization is None:
        if any(isinstance(entry, Mapping) and entry.get("source") is not None
               for entry in ((mesh_workflow or {}).get("per_geometry") or [])):
            raise ValueError("explicit owner-bound MeshData source requires FEM configuration")
        return None

    fdm_only = requested_backend == BackendTarget.FDM or (
        requested_backend == BackendTarget.AUTO
        and discretization.fdm is not None
        and discretization.fem is None
    )
    from fullmag.meshing._mesh_targets import _scope_per_geometry_entries

    if _automatic_mesh_inputs is not None:
        if fdm_only or discretization.fem is None:
            raise ValueError("automatic mesh preparation requires an executable FEM discretization")
        # A provisional envelope enables the shared builder even with no
        # authored universe. Its final bounds are resolved in preparation.
        study_universe = dict(study_universe or {"mode": "auto"})

    owner_geometry_names = tuple(dict.fromkeys(
        [*(geometry_object_ids or ()), *(geometry.geometry_name for geometry in geometries)]
    ))
    explicit_object_sources: dict[str, str] = {}
    for owner, entry in _scope_per_geometry_entries(
        (mesh_workflow or {}).get("per_geometry"),
        geometries=geometries, owner_geometry_names=owner_geometry_names,
    ):
        source = entry.get("source")
        if source is None:
            continue
        if not isinstance(source, str) or not source.strip() or Path(source).suffix.lower() != ".npz":
            raise ValueError("per-object mesh source requires a non-empty MeshData NPZ path")
        if entry.get("order") not in {None, 1}:
            raise ValueError("explicit owner-bound MeshData source requires FEM P1")
        if owner in explicit_object_sources and explicit_object_sources[owner] != source:
            raise ValueError(f"conflicting explicit mesh sources for owner '{owner}'")
        explicit_object_sources[owner] = source

    if explicit_object_sources and (fdm_only or discretization.fem is None):
        raise ValueError("explicit owner-bound MeshData source requires FEM configuration, not FDM-only")

    # Imported assets and preview-only builds bypass the shared-domain executor.
    # Do not silently drop authored region splits on any of those routes.
    from fullmag.meshing._curved_workflow import has_curved_operations

    curved = has_curved_operations(mesh_workflow)
    if curved:
        if (fdm_only or discretization.fem is None or study_universe is None
                or explicit_object_sources or _frozen_source_meshes or discretization.fem.mesh is not None):
            raise ValueError("woodpile_shell requires a generated shared FEM domain with air and no mesh source")
        source = mesh_workflow.get("domain_mesh_source")
        if source is not None:
            if (not isinstance(source, str) or Path(source).suffix != ".fullmag-mesh"
                    or not mesh_workflow.get("domain_mesh_sha256") or per_object_recipes or object_regions
                    or auxiliary_geometry_roles or spacer_kinds_by_pair or vcma_interface_hints):
                raise ValueError("woodpile_shell can only reuse its own pinned native mesh archive")
            # A mutable file can change after a successful materialization.
            # Reopen the pinned archive for a full audit before each use.
            asset_cache = None

    # A physical IEC spacer needs one shared, certified FEM domain. Preserve
    # an explicitly authored universe and explicit mesh sources.
    implicit_iec_universe = False
    if (
        requested_backend == BackendTarget.FEM and discretization.fem is not None
        and study_universe is None and not explicit_object_sources and not _frozen_source_meshes
        and not (mesh_workflow or {}).get("domain_mesh_source")
    ):
        from fullmag.meshing.asset_pipeline import _box_spacer_stack_auto_sweep

        if _box_spacer_stack_auto_sweep(
            geometries,
            body_material_fields=body_material_fields,
            auxiliary_geometry_roles=auxiliary_geometry_roles,
            spacer_kinds_by_pair=spacer_kinds_by_pair,
            mesh_workflow=mesh_workflow,
            per_object_recipes=per_object_recipes,
        ):
            bounds = [geometry_bounds(geometry, source_root=source_root) for geometry in geometries]
            if any(bound is None for bound in bounds):
                raise ValueError("certified box spacer stack requires known geometry bounds")
            lower = [min(bound[0][axis] for bound in bounds if bound is not None) for axis in range(3)]
            upper = [max(bound[1][axis] for bound in bounds if bound is not None) for axis in range(3)]
            study_universe = (
                {"mode": "auto", "_implicit_iec_body_only": True}
                if _iec_body_only else {
                    "mode": "auto",
                    "padding": [0.5 * (upper[axis] - lower[axis]) for axis in range(3)],
                }
            )
            implicit_iec_universe = True

    asset_cache_key = _geometry_asset_cache_key(
        requested_backend=requested_backend,
        geometries=geometries,
        discretization=discretization,
        study_universe=study_universe,
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
        object_regions=object_regions,
        geometry_object_ids=geometry_object_ids,
        body_material_fields=body_material_fields,
        auxiliary_geometry_roles=auxiliary_geometry_roles,
        spacer_kinds_by_pair=spacer_kinds_by_pair,
        vcma_interface_hints=vcma_interface_hints,
        fdm_only=fdm_only,
    )
    if _frozen_source_meshes:
        asset_cache_key += json.dumps(_frozen_source_meshes, sort_keys=True, allow_nan=False)
    if _automatic_mesh_inputs is not None:
        asset_cache_key += json.dumps(_automatic_mesh_inputs, sort_keys=True, allow_nan=False)
        if (
            explicit_object_sources or _frozen_source_meshes
            or discretization.fem.mesh is not None
            or (mesh_workflow or {}).get("domain_mesh_source")
            or (mesh_workflow or {}).get("frozen_magnetic_submesh_source")
            or (mesh_workflow or {}).get("operations")
        ):
            raise ValueError(
                "automatic FEM mesh requires generated CAD geometry without pinned meshes "
                "or explicit remeshing operations"
            )
        # The pilot samples one magnetic source per body marker. Sizing-only
        # regions retain that marker and use the same fields on every trial.
        for region in object_regions or ():
            if not region.get("enabled", True):
                continue
            region_id = region.get("region_id")
            if region.get("realization_policy") == "conformal":
                raise ValueError(
                    f"automatic FEM mesh region {region_id!r} requires a separate conformal "
                    "marker. Use manual meshing for conformal regions."
                )
            if region.get("material_overrides") or region.get("texture_override"):
                raise ValueError(
                    f"automatic FEM mesh region {region_id!r} changes the magnetic source. "
                    "Use manual meshing for regional material or texture overrides."
                )
            if region.get("mesh_policy") and region["shape"].get("kind") not in {"box", "cylinder", "sphere"}:
                raise ValueError(
                    f"automatic FEM mesh region {region_id!r} needs a box, cylinder or sphere for local sizing."
                )
    if _coincident_closures:
        from fullmag.runtime.transport_identity import tagged_json_digest
        asset_cache_key += tagged_json_digest({name: closure.to_ir() for name, closure in _coincident_closures.items()})
    if (not _airbox_estimate_only and not _realize_automatic_mesh_only and not explicit_object_sources and _realized_object_mesh_sink is None
            and asset_cache is not None and asset_cache_key in asset_cache):
        cached = asset_cache[asset_cache_key]
        return copy.deepcopy(cached) if _copy_cached_assets else cached

    assets: dict[str, Any] = {
        "fdm_grid_assets": [],
        "fem_mesh_assets": [],
    }
    explicit_domain_mesh_source = None
    explicit_domain_region_markers = None
    explicit_domain_object_region_markers = None
    if isinstance(mesh_workflow, dict):
        source_value = mesh_workflow.get("domain_mesh_source")
        region_markers_value = mesh_workflow.get("domain_region_markers")
        object_region_markers_value = mesh_workflow.get("domain_object_region_markers")
        if isinstance(source_value, str) and source_value.strip():
            explicit_domain_mesh_source = source_value
            if not isinstance(region_markers_value, list):
                raise ValueError(
                    "explicit shared-domain mesh assets require a domain_region_markers list"
                )
            explicit_domain_region_markers = []
            for entry in region_markers_value:
                if not isinstance(entry, dict):
                    raise ValueError(
                        "domain_region_markers entries must be mappings with geometry_name and marker"
                    )
                geometry_name = entry.get("geometry_name")
                marker = entry.get("marker")
                if not isinstance(geometry_name, str) or not geometry_name.strip():
                    raise ValueError("domain_region_markers geometry_name must be a non-empty string")
                if not isinstance(marker, int) or marker <= 0:
                    raise ValueError("domain_region_markers marker must be a positive int")
                explicit_domain_region_markers.append(
                    {"geometry_name": geometry_name, "marker": marker}
                )
            if object_region_markers_value is not None:
                if not isinstance(object_region_markers_value, list):
                    raise ValueError(
                        "domain_object_region_markers entries must be mappings with geometry_name and marker"
                    )
                explicit_domain_object_region_markers = []
                seen_object_region_markers: set[int] = set()
                seen_object_region_geometries: set[str] = set()
                for entry in object_region_markers_value:
                    if not isinstance(entry, dict):
                        raise ValueError(
                            "domain_object_region_markers entries must be mappings with geometry_name and marker"
                        )
                    geometry_name = entry.get("geometry_name")
                    marker = entry.get("marker")
                    if not isinstance(geometry_name, str) or not geometry_name.strip():
                        raise ValueError(
                            "domain_object_region_markers geometry_name must be a non-empty string"
                        )
                    if not isinstance(marker, int) or marker <= 0:
                        raise ValueError("domain_object_region_markers marker must be a positive int")
                    if geometry_name in seen_object_region_geometries:
                        raise ValueError(
                            f"domain_object_region_markers duplicates geometry_name {geometry_name!r}"
                        )
                    if marker in seen_object_region_markers:
                        raise ValueError(
                            f"domain_object_region_markers duplicates marker {marker}"
                        )
                    seen_object_region_geometries.add(geometry_name)
                    seen_object_region_markers.add(marker)
                    explicit_domain_object_region_markers.append(
                        {"geometry_name": geometry_name, "marker": marker}
                    )

    from fullmag.model.geometry import contains_woodpile
    woodpile_fem = any(contains_woodpile(item) for item in geometries)
    if woodpile_fem and (fdm_only or requested_backend == BackendTarget.HYBRID):
        raise ValueError("Woodpile requires FEM and cannot be voxelized for FDM")
    if (
        discretization.fdm is not None and not _airbox_estimate_only
        and not woodpile_fem and not implicit_iec_universe and not _realize_automatic_mesh_only
    ):
        from fullmag.model.geometry import (
            CPWAntennaLayout,
            Cylinder,
            ImportedGeometry,
            MicrostripAntennaLayout,
        )
        from fullmag.meshing import realize_fdm_grid_asset

        for geometry in geometries:
            # A conductor-backed antenna is an authoring/field-solve object,
            # never a magnetic FDM occupancy mask.  Keep it in the canonical
            # geometry list for bounds and visualization, but do not hand it
            # to the magnetic voxelizer when a study universe is present.
            if isinstance(geometry, (MicrostripAntennaLayout, CPWAntennaLayout)):
                continue
            should_realize = isinstance(geometry, (Cylinder, ImportedGeometry)) or study_universe is not None
            if should_realize:
                asset = realize_fdm_grid_asset(
                    geometry,
                    discretization.fdm,
                    study_universe=study_universe,
                )
                assets["fdm_grid_assets"].append(asset.to_ir(geometry.geometry_name))

    should_build_fem_assets = (
        requested_backend == BackendTarget.FEM
        or (
            requested_backend == BackendTarget.AUTO
            and discretization.fem is not None
            and (discretization.fem.mesh is not None or bool(explicit_object_sources)
                 or _automatic_mesh_inputs is not None or woodpile_fem)
        )
    )

    if should_build_fem_assets and discretization.fem is not None:
        from fullmag._core import validate_mesh_ir
        from fullmag.model.geometry import ImportedGeometry
        from fullmag.meshing import (
            realize_fem_mesh_asset,
        )
        from fullmag.meshing.asset_pipeline import (
            _drop_degenerate_tetrahedra,
            realize_fem_domain_mesh_asset_from_components_with_report,
        )
        from fullmag.meshing.gmsh_bridge import MeshData

        geometry_order = discretization.fem.geometry_order
        geometry_request = {"geometry_order": geometry_order} if geometry_order is not None else {}

        def check_coordinate_map(source: object) -> None:
            if source is None or geometry_order not in ("linear", "quadratic"):
                return
            geometry = (source.get("quadratic_geometry") if isinstance(source, Mapping)
                        else getattr(source, "quadratic_geometry", None))
            if (geometry is not None) != (geometry_order == "quadratic"):
                raise ValueError(f"Mesh geometry conflicts with fem_geometry_order={geometry_order!r}")
        authored_regions = list(object_regions or [])

        if _automatic_mesh_inputs is not None and per_object_recipes:
            from fullmag.meshing._automatic_mesh import resolve_automatic_mesh_recipes

            per_object_recipes = resolve_automatic_mesh_recipes(
                per_object_recipes, mesh_workflow, geometry_object_ids or {},
            )

        def build_shared_domain(universe, workflow):
            return realize_fem_domain_mesh_asset_from_components_with_report(
                list(geometries),
                discretization.fem,
                **geometry_request,
                study_universe=universe,
                mesh_workflow=workflow,
                per_object_recipes=dict(per_object_recipes or {}),
                object_regions=authored_regions,
                body_material_fields=body_material_fields,
                geometry_object_ids=geometry_object_ids,
                auxiliary_geometry_roles=auxiliary_geometry_roles,
                spacer_kinds_by_pair=spacer_kinds_by_pair,
                vcma_interface_hints=vcma_interface_hints,
            )

        if _airbox_estimate_only:
            from fullmag.meshing._automatic_mesh import estimate_automatic_airbox

            if _automatic_mesh_inputs is None:
                raise ValueError("airbox estimation requires FEM magnetization and boundary inputs")
            per_object_recipes = {
                name: replace(recipe, optimize=None, optimize_iters=None)
                for name, recipe in (per_object_recipes or {}).items()
            }
            result = estimate_automatic_airbox(
                list(geometries),
                discretization.fem,
                universe=study_universe,
                workflow=mesh_workflow,
                source_inputs=_automatic_mesh_inputs,
                materials=body_material_fields or {},
                object_ids=geometry_object_ids or {},
                build=build_shared_domain,
                per_object_recipes=per_object_recipes,
                include_mesh_proposal=_airbox_mesh_proposal,
            )
            return {"airbox_estimate": result}

        if _realize_automatic_mesh_only:
            from fullmag.meshing._automatic_mesh import realize_automatic_mesh

            if _automatic_mesh_inputs is None:
                raise ValueError(
                    "Enable Poisson demagnetization and assign a magnetic material before "
                    "building an automatic FEM mesh."
                )
            domain_mesh, region_markers, build_report = realize_automatic_mesh(
                list(geometries),
                discretization.fem,
                universe=study_universe,
                workflow=mesh_workflow,
                source_inputs=_automatic_mesh_inputs,
                materials=body_material_fields or {},
                object_ids=geometry_object_ids or {},
                build=build_shared_domain,
                per_object_recipes=per_object_recipes,
            )
            return {
                "automatic_mesh_bundle": (domain_mesh, region_markers, build_report),
            }

        fem_mesh_cache_dir: Path | None = None
        has_shared_domain_mesh_asset = (
            explicit_domain_mesh_source is not None or study_universe is not None
        )

        if not has_shared_domain_mesh_asset or explicit_object_sources or _frozen_source_meshes:
            for geometry in geometries:
                frozen = (_frozen_source_meshes or {}).get(geometry.geometry_name)
                if frozen is not None:
                    if geometry.geometry_name in explicit_object_sources:
                        raise ValueError("source preparation conflicts with an explicit owner mesh source")
                    assets["fem_mesh_assets"].append({"geometry_name": geometry.geometry_name,
                        "mesh_source": None, "mesh": copy.deepcopy(frozen)})
                    continue
                explicit_source = explicit_object_sources.get(geometry.geometry_name)
                if explicit_source is not None:
                    if discretization.fem.order != 1:
                        raise ValueError("explicit owner-bound MeshData source requires FEM P1")
                    mesh_path = Path(explicit_source).expanduser()
                    if not mesh_path.is_absolute() and source_root is not None:
                        mesh_path = (Path(source_root).expanduser() / mesh_path).resolve()
                    mesh = MeshData.load(mesh_path)
                    mesh.validate_strict(require_positive_orientation=True)
                    if any(cell_type != "tet4" for cell_type in mesh.cell_types):
                        raise ValueError("explicit owner-bound MeshData source requires Tet4 cells")
                    mesh_ir = mesh.to_ir(geometry.geometry_name)
                    if validate_mesh_ir(mesh_ir) is False:
                        raise ValueError(f"explicit mesh asset for '{geometry.geometry_name}' failed Rust validation")
                    assets["fem_mesh_assets"].append({
                        "geometry_name": geometry.geometry_name,
                        "mesh_source": explicit_source, "mesh": mesh_ir,
                    })
                    if _realized_object_mesh_sink is not None:
                        _realized_object_mesh_sink[geometry.geometry_name] = mesh
                    continue
                if has_shared_domain_mesh_asset:
                    continue
                imported_surface_only = (
                    discretization.fem.mesh is None
                    and isinstance(geometry, ImportedGeometry)
                    and geometry.volume == "surface"
                )
                mesh_source = discretization.fem.mesh
                if mesh_source is None and isinstance(geometry, ImportedGeometry):
                    mesh_source = geometry.source
                if mesh_source is not None and mesh_source.lower().endswith(".json"):
                    if _realized_object_mesh_sink is not None:
                        raise ValueError(
                            "antenna lead preparation requires actual MeshData vertex identity; "
                            "a serialized MeshIR JSON cannot supply it"
                        )
                    emit_progress(
                        f"Preparing FEM mesh asset for '{geometry.geometry_name}' from MeshIR JSON"
                    )
                    mesh_path = Path(mesh_source).expanduser()
                    with mesh_path.open("r", encoding="utf-8") as handle:
                        mesh_ir = json.load(handle)
                    is_valid = validate_mesh_ir(mesh_ir)
                    if is_valid is False:
                        raise ValueError(
                            f"MeshIR asset for '{geometry.geometry_name}' failed Rust validation"
                        )
                    assets["fem_mesh_assets"].append(
                        {
                            "geometry_name": geometry.geometry_name,
                            "mesh_source": mesh_source,
                            "mesh": mesh_ir,
                        }
                    )
                else:
                    if fem_mesh_cache_dir is None:
                        fem_mesh_cache_dir = _fem_mesh_cache_dir()
                    mesh_cache_key = _fem_mesh_cache_key(
                        geometry,
                        discretization.fem,
                        study_universe=study_universe,
                        mesh_workflow=mesh_workflow,
                        per_object_recipes=per_object_recipes,
                        owner_geometry_names=owner_geometry_names,
                        object_id=(geometry_object_ids or {}).get(geometry.geometry_name),
                        _coincident_closure=(_coincident_closures or {}).get(geometry.geometry_name),
                    )
                    cache_path = (
                        fem_mesh_cache_dir.joinpath(f"{mesh_cache_key}.npz")
                        if fem_mesh_cache_dir is not None
                        else None
                    )
                    mesh: MeshData | None = None
                    if cache_path is not None and cache_path.exists():
                        emit_progress(
                            f"Reusing cached FEM mesh for '{geometry.geometry_name}'"
                        )
                        try:
                            mesh = MeshData.load(cache_path)
                        except Exception as exc:
                            quarantined = _quarantine_fem_mesh_cache_entry(
                                cache_path,
                                reason=f"per-object-load:{type(exc).__name__}:{exc}",
                            )
                            emit_progress(
                                "Ignoring invalid cached FEM mesh "
                                f"'{cache_path}': {exc}"
                                + (
                                    f" (quarantined at '{quarantined}')"
                                    if quarantined is not None
                                    else ""
                                )
                            )
                            mesh = None
                    if mesh is None:
                        emit_progress(
                            f"Preparing FEM mesh asset for '{geometry.geometry_name}'"
                        )
                        mesh = realize_fem_mesh_asset(
                            geometry,
                            discretization.fem,
                            **geometry_request,
                            study_universe=study_universe,
                            mesh_workflow=mesh_workflow,
                            per_object_recipes=dict(per_object_recipes or {}),
                            _owner_geometry_names=owner_geometry_names,
                            object_id=(geometry_object_ids or {}).get(geometry.geometry_name),
                            _coincident_closure=(_coincident_closures or {}).get(geometry.geometry_name),
                        )
                        if geometry.geometry_name not in (_coincident_closures or {}):
                            mesh = _drop_degenerate_tetrahedra(
                                mesh,
                                context=f"Generated FEM mesh for '{geometry.geometry_name}'",
                                fallbacks_triggered=[],
                            )
                        check_coordinate_map(mesh)
                        if cache_path is not None and not imported_surface_only:
                            _save_fem_mesh_cache_atomically(mesh, cache_path)
                            emit_progress(
                                f"Cached FEM mesh for '{geometry.geometry_name}'"
                            )
                    if imported_surface_only:
                        raise ValueError(
                            f"geometry '{geometry.geometry_name}' uses "
                            "ImportedGeometry(volume='surface'), which is preview-only. "
                            "The FEM solver requires tetrahedral volume elements. "
                            "Use volume='full' to build an executable FEM mesh."
                        )
                    emit_progress(
                        f"FEM mesh ready for '{geometry.geometry_name}': "
                        f"{mesh.n_nodes} nodes, {mesh.n_elements} elements, "
                        f"{mesh.n_boundary_faces} boundary faces"
                    )
                    mesh_ir = mesh.to_ir(geometry.geometry_name)
                    if _realized_object_mesh_sink is not None:
                        _realized_object_mesh_sink[geometry.geometry_name] = mesh
                    is_valid = validate_mesh_ir(mesh_ir)
                    if is_valid is False:
                        raise ValueError(
                            f"generated mesh asset for '{geometry.geometry_name}' failed Rust validation"
                        )
                    assets["fem_mesh_assets"].append(
                        {
                            "geometry_name": geometry.geometry_name,
                            "mesh_source": None,
                            "mesh": mesh_ir,
                        }
                    )

        if explicit_domain_mesh_source is not None:
            source_suffix = Path(explicit_domain_mesh_source).suffix.lower()
            if source_suffix in {".fullmag-mesh", ".msh", ".mphtxt"}:
                from fullmag.meshing.persistence import (
                    import_comsol_mesh,
                    import_gmsh_mesh,
                    load_mesh_artifact,
                )

                if source_suffix == ".fullmag-mesh":
                    artifact = load_mesh_artifact(
                        explicit_domain_mesh_source,
                        expected_sha256=(mesh_workflow or {}).get("domain_mesh_sha256"),
                    )
                    if curved:
                        from fullmag.meshing._shell_archive import validate_shell_inputs

                        validate_shell_inputs(
                            artifact, mesh_workflow, geometries, geometry_object_ids=geometry_object_ids,
                            fem=discretization.fem, universe=study_universe,
                            periodic_boundary_conditions=_periodic_boundary_conditions,
                        )
                elif source_suffix == ".mphtxt":
                    artifact = import_comsol_mesh(explicit_domain_mesh_source)
                else:
                    artifact = import_gmsh_mesh(explicit_domain_mesh_source)
                if artifact.region_markers != explicit_domain_region_markers:
                    raise ValueError(
                        "explicit shared-domain mesh region markers do not match the persisted artifact"
                    )
                if (
                    explicit_domain_object_region_markers is not None
                    and artifact.object_region_markers
                    != explicit_domain_object_region_markers
                ):
                    raise ValueError(
                        "explicit shared-domain object-region markers do not match the persisted artifact"
                    )
                if not explicit_domain_region_markers:
                    if not artifact.mesh.n_elements or artifact.object_region_markers or any(int(marker) != 0 for marker in artifact.mesh.element_markers):
                        raise ValueError("empty domain region maps require an actual all-air observation mesh")
                persisted_domain_asset = {
                    "mesh_source": explicit_domain_mesh_source,
                    "mesh": artifact.mesh.to_ir(artifact.mesh_name),
                    "region_markers": artifact.region_markers,
                    "object_region_markers": artifact.object_region_markers,
                }
                if artifact.build_report is not None:
                    persisted_domain_asset["build_report"] = artifact.build_report
                assets["fem_domain_mesh_asset"] = persisted_domain_asset
            else:
                if not explicit_domain_region_markers:
                    raise ValueError("empty domain region maps require an inline audited all-air observation mesh")
                assets["fem_domain_mesh_asset"] = {
                    "mesh_source": explicit_domain_mesh_source,
                    "mesh": None,
                    "region_markers": explicit_domain_region_markers,
                    "object_region_markers": explicit_domain_object_region_markers or [],
                }
        elif study_universe is not None:
            # A generated shared-domain mesh is much more expensive than the
            # surrounding Python model assembly. Reuse a certified native
            # artifact between independent runs, while retaining the full
            # portable audit on every cache read. The cache is best-effort: a
            # corrupt, interrupted, or old entry is ignored and replaced only
            # after a fresh mesh has completed successfully.
            if fem_mesh_cache_dir is None:
                fem_mesh_cache_dir = _fem_mesh_cache_dir()
            shared_cache_path: Path | None = None
            shared_cache_document: dict[str, object] | None = None
            shared_cache_key: str | None = None
            verified_source_snapshot = _fem_verified_source_snapshot_sha256()
            resolved_policy_sha256 = _fem_resolved_mesh_policy_sha256(
                discretization.fem,
                study_universe=study_universe,
                mesh_workflow=mesh_workflow,
                per_object_recipes=per_object_recipes,
                object_regions=authored_regions,
            )
            from fullmag import _core as _fullmag_core

            v2_cache_enabled = bool(
                verified_source_snapshot
                and _fullmag_core._native_core is not None
                and callable(
                    getattr(_fullmag_core._native_core, "certify_mixed_mesh_arrays", None)
                )
                and callable(
                    getattr(_fullmag_core._native_core, "certify_mixed_mesh_arrays_v2", None)
                )
                and callable(
                    getattr(_fullmag_core._native_core, "certify_mixed_mesh_arrays_v3", None)
                )
                and callable(
                    getattr(_fullmag_core._native_core, "preflight_mixed_mesh_arrays", None)
                )
            )
            # v2 entries are internal, content-addressed artifacts produced
            # only after the launcher supplied a verified source snapshot and
            # native certifier.  Their cache hit can therefore use the native
            # structural preflight plus receipt bindings without rebuilding
            # the large Python topology fingerprint.  Keep an explicit
            # fail-safe opt-out for diagnostics and rollback.
            trusted_cache_mode = os.environ.get(
                "FULLMAG_FEM_MESH_TRUSTED_CACHE", ""
            ).strip().lower()
            use_trusted_cache = bool(
                v2_cache_enabled
                and trusted_cache_mode not in {"0", "false", "no", "off"}
            )
            if fem_mesh_cache_dir is not None:
                cache_identity = (
                    _fem_cache_contract_identity(
                        resolved_policy_sha256=resolved_policy_sha256,
                    )
                    if v2_cache_enabled
                    else None
                )
                (
                    shared_cache_key,
                    shared_cache_document,
                ) = _fem_shared_domain_cache_document(
                    geometries,
                    discretization.fem,
                    study_universe=study_universe,
                    mesh_workflow=mesh_workflow,
                    per_object_recipes=per_object_recipes,
                    object_regions=authored_regions,
                    cache_identity=cache_identity,
                    geometry_object_ids=geometry_object_ids,
                    body_material_fields=body_material_fields,
                    auxiliary_geometry_roles=auxiliary_geometry_roles,
                    spacer_kinds_by_pair=spacer_kinds_by_pair,
                    vcma_interface_hints=vcma_interface_hints,
                )
                if _automatic_mesh_inputs is not None:
                    from fullmag.meshing.persistence import _document_sha256

                    shared_cache_document["automatic_mesh_inputs"] = _automatic_mesh_inputs
                    shared_cache_key = _document_sha256(shared_cache_document)
                shared_cache_dir = fem_mesh_cache_dir / (
                    "shared_domains-v2" if v2_cache_enabled else "shared_domains"
                )
                shared_cache_dir.mkdir(parents=True, exist_ok=True)
                shared_cache_path = shared_cache_dir / f"{shared_cache_key}.fullmag-mesh"

            cached_shared_domain = False
            domain_mesh = None
            region_markers = None
            build_report = None
            if shared_cache_path is not None and shared_cache_path.exists():
                from fullmag.meshing.persistence import (
                    MeshArtifactError,
                    MeshArtifactVersionError,
                    _document_sha256,
                    _load_trusted_cached_mesh_artifact,
                    load_mesh_artifact,
                )

                try:
                    try:
                        if use_trusted_cache:
                            assert shared_cache_document is not None
                            assert verified_source_snapshot is not None
                            cached_artifact = _load_trusted_cached_mesh_artifact(
                                shared_cache_path,
                                expected_authoring_sha256=_document_sha256(
                                    shared_cache_document
                                ),
                                expected_policy_sha256=resolved_policy_sha256,
                                expected_source_snapshot_sha256=verified_source_snapshot,
                                expected_gmsh_version="4.15.2",
                                expected_repair_algorithm_id=(
                                    "fullmag.mixed-tet-repair.v1"
                                ),
                                expected_certifier_algorithm_id=(
                                    (
                                        "fullmag.mixed-certificate.rust-rayon.v1",
                                        "fullmag.mixed-certificate-v2.rust-rayon.v1",
                                        "fullmag.mixed-certificate-v3.rust-rayon.v1",
                                    )
                                ),
                                use_native_fingerprint=True,
                            )
                        else:
                            cached_artifact = load_mesh_artifact(
                                shared_cache_path,
                                expected_authoring_document=shared_cache_document,
                            )
                    except MeshArtifactVersionError:
                        # A v1 entry can only be consumed through the public
                        # full audit.  This compatibility branch is safe for a
                        # cache directory that predates the v2 producer.
                        cached_artifact = load_mesh_artifact(
                            shared_cache_path,
                            expected_authoring_document=shared_cache_document,
                        )
                    cached_provenance = dict(cached_artifact.provenance or {})
                    if cached_provenance.get("cache_key") != shared_cache_key:
                        raise MeshArtifactError(
                            "shared-domain cache provenance does not match cache key"
                        )
                except (
                    MeshArtifactError,
                    OSError,
                    RuntimeError,
                    ValueError,
                    TypeError,
                    KeyError,
                ) as exc:
                    quarantined = _quarantine_fem_mesh_cache_entry(
                        shared_cache_path,
                        reason=f"shared-domain-load:{type(exc).__name__}:{exc}",
                    )
                    emit_progress(
                        "Ignoring invalid cached shared-domain FEM mesh "
                        f"'{shared_cache_path}': {exc}"
                        + (
                            f" (quarantined at '{quarantined}')"
                            if quarantined is not None
                            else ""
                        )
                    )
                else:
                    domain_mesh = cached_artifact.mesh
                    region_markers = [
                        dict(entry) for entry in cached_artifact.region_markers
                    ]
                    build_report = cached_artifact.build_report
                    cached_shared_domain = True
                    emit_progress(
                        "Reusing cached shared-domain FEM mesh "
                        f"({domain_mesh.n_nodes} nodes, {domain_mesh.n_elements} elements)"
                    )

            if not cached_shared_domain:
                if _automatic_mesh_inputs is None:
                    domain_mesh, region_markers, build_report = build_shared_domain(study_universe, mesh_workflow)
                else:
                    from fullmag.meshing._automatic_mesh import realize_automatic_mesh

                    domain_mesh, region_markers, build_report = realize_automatic_mesh(
                        list(geometries), discretization.fem, universe=study_universe,
                        workflow=mesh_workflow, source_inputs=_automatic_mesh_inputs,
                        materials=body_material_fields or {}, object_ids=geometry_object_ids or {},
                        build=build_shared_domain, per_object_recipes=per_object_recipes,
                    )
                check_coordinate_map(domain_mesh)
                if shared_cache_path is not None:
                    from fullmag.meshing.persistence import save_mesh_artifact

                    if build_report is not None:
                        report_payload = (
                            dict(build_report.to_dict())
                            if callable(getattr(build_report, "to_dict", None))
                            else dict(build_report)
                        )
                    else:
                        report_payload = None
                    object_region_markers = (
                        report_payload.get("object_region_markers", [])
                        if report_payload is not None
                        else []
                    )
                    certification_bindings = None
                    native_certificate_result = None
                    from fullmag.meshing._gmsh_types import (
                        MixedLayerTopologyCertificateV2,
                        MixedLayerTopologyCertificateV3,
                    )

                    if (
                        v2_cache_enabled
                        and domain_mesh.mixed_layer_topology_certificate is not None
                        and getattr(domain_mesh, "pure_prism_topology_certificate", None) is None
                    ):
                        from fullmag._core import (
                            certify_mixed_mesh_arrays,
                            certify_mixed_mesh_arrays_v2,
                            certify_mixed_mesh_arrays_v3,
                        )
                        from fullmag.meshing._certification_receipt import (
                            CertificationReceiptBindingsV1,
                            MIXED_CERTIFIER_ALGORITHM,
                            MIXED_CERTIFIER_ALGORITHM_V2,
                            MIXED_CERTIFIER_ALGORITHM_V3,
                            MIXED_REPAIR_ALGORITHM,
                        )

                        certificate = domain_mesh.mixed_layer_topology_certificate
                        if certificate is None:
                            raise RuntimeError(
                                "trusted shared-domain cache requires a mixed certificate"
                            )

                        if isinstance(certificate, MixedLayerTopologyCertificateV3):
                            native_certificate_result = certify_mixed_mesh_arrays_v3(
                                mesh=domain_mesh,
                                metadata={"mesh_name": "study_domain"},
                                certificate=certificate.to_dict(),
                                require_native=True,
                            )
                            certifier_algorithm_id = MIXED_CERTIFIER_ALGORITHM_V3
                        elif isinstance(certificate, MixedLayerTopologyCertificateV2):
                            native_certificate_result = certify_mixed_mesh_arrays_v2(
                                mesh=domain_mesh,
                                metadata={"mesh_name": "study_domain"},
                                certificate=certificate.to_dict(),
                                require_native=True,
                            )
                            certifier_algorithm_id = MIXED_CERTIFIER_ALGORITHM_V2
                        else:
                            native_certificate_result = certify_mixed_mesh_arrays(
                                mesh=domain_mesh,
                                metadata={"mesh_name": "study_domain"},
                                certificate=certificate.to_dict(),
                                require_native=True,
                            )
                            certifier_algorithm_id = MIXED_CERTIFIER_ALGORITHM
                        if native_certificate_result is None:
                            raise RuntimeError(
                                "trusted shared-domain cache requires native mixed certification"
                            )
                        certification_bindings = CertificationReceiptBindingsV1(
                            resolved_policy_sha256=resolved_policy_sha256,
                            source_snapshot_sha256=verified_source_snapshot,
                            gmsh_version=certificate.gmsh_version,
                            repair_algorithm_id=MIXED_REPAIR_ALGORITHM,
                            repair_method="Relocate3D",
                            repair_iterations=1,
                            gmsh_threads=certificate.effective_gmsh_thread_count,
                            certifier_algorithm_id=certifier_algorithm_id,
                            certifier_backend="rust_rayon",
                            certifier_threads=native_certificate_result.rayon_threads,
                        )
                    with _fem_cache_publication(shared_cache_path) as temporary_path:
                        save_mesh_artifact(
                            temporary_path,
                            mesh=domain_mesh,
                            mesh_name="study_domain",
                            authoring_document=shared_cache_document or {},
                            region_markers=region_markers,
                            object_region_markers=object_region_markers,
                            boundary_map=_mesh_boundary_semantic_map(domain_mesh),
                            build_report=report_payload,
                            provenance={
                                "origin": "generated_shared_domain_cache",
                                "cache_key": shared_cache_key,
                                "cache_schema": _FEM_SHARED_DOMAIN_CACHE_SCHEMA,
                            },
                            certification_bindings=certification_bindings,
                            _native_certificate_result=native_certificate_result,
                        )
                    emit_progress(f"Cached shared-domain FEM mesh at '{shared_cache_path}'")

            assert domain_mesh is not None
            assert region_markers is not None
            if cached_shared_domain:
                check_coordinate_map(domain_mesh)
            if _include_domain_mesh_ir:
                with indeterminate_progress_phase(
                    phase="postprocessing",
                    progress_label="serializing and validating shared-domain mesh",
                    message="Serializing and validating the shared-domain mesh",
                ):
                    domain_mesh_ir = domain_mesh.to_ir("study_domain")
                    # ``MeshData.to_ir`` already performs the native mixed-mesh
                    # certificate audit for a certified prism/pyramid/tet mesh.
                    # Running the generic JSON validator immediately afterwards
                    # reparses and walks the same 800k-cell payload.  Keep that
                    # preflight for source-only/generic meshes, where no mixed
                    # certificate provides the stronger proof.
                    is_valid = (
                        True
                        if domain_mesh.mixed_layer_topology_certificate is not None
                        else validate_mesh_ir(domain_mesh_ir)
                    )
            else:
                # The world-level build path retains the exact typed mesh in
                # ``_realized_domain_mesh_sink`` and immediately binds it to
                # the active study artifact.  Materializing a JSON MeshIR here
                # would allocate and serialize the same large CSR payload only
                # to discard it.  ProblemIR callers keep the default True.
                domain_mesh_ir = None
                is_valid = True
            if is_valid is False:
                raise ValueError(
                    "generated shared FEM domain mesh asset failed Rust validation"
                )
            domain_asset = {
                "mesh_source": None,
                "mesh": domain_mesh_ir,
                "region_markers": region_markers,
                "object_region_markers": (
                    list(build_report.get("object_region_markers", []))
                    if isinstance(build_report, Mapping)
                    else (
                        list(build_report.object_region_markers)
                        if build_report is not None
                        else []
                    )
                ),
            }
            build_report_payload = None
            if isinstance(build_report, Mapping):
                build_report_payload = dict(build_report)
            elif build_report is not None:
                build_report_payload = build_report.to_dict()
            if build_report_payload is not None:
                mesh_statistics = (
                    domain_mesh_ir.get("mesh_statistics")
                    if isinstance(domain_mesh_ir, Mapping)
                    else None
                )
                if not isinstance(mesh_statistics, Mapping):
                    # MeshData.to_ir already computed this report for ProblemIR
                    # callers. Reuse it instead of repeating the mixed geometry
                    # and edge-statistics passes. The typed-mesh sink path skips
                    # MeshIR materialization, so compute the same report there.
                    mesh_statistics = domain_mesh.statistics_ir("study_domain")
                if isinstance(mesh_statistics, Mapping):
                    build_report_payload["mesh_statistics"] = dict(mesh_statistics)
                domain_asset["build_report"] = build_report_payload
            if _realized_domain_mesh_sink is not None:
                # Retain the typed mesh to avoid JSON -> NumPy rehydration, and
                # pass the same enriched report that the canonical MeshIR asset
                # publishes. The world persistence consumer accepts mappings.
                _realized_domain_mesh_sink.append(
                    (
                        domain_mesh,
                        [dict(entry) for entry in region_markers],
                        build_report_payload,
                    )
                )
            assets["fem_domain_mesh_asset"] = domain_asset

        # Check user-supplied meshes as well as generated and cached ones.
        for asset in assets["fem_mesh_assets"]:
            check_coordinate_map(asset.get("mesh"))
        if explicit_domain_mesh_source is not None:
            check_coordinate_map(assets["fem_domain_mesh_asset"].get("mesh"))

    if (
        not assets["fdm_grid_assets"]
        and not assets["fem_mesh_assets"]
        and assets.get("fem_domain_mesh_asset") is None
    ):
        result = None
    else:
        result = assets

    if not explicit_object_sources and asset_cache is not None and _include_domain_mesh_ir:
        asset_cache[asset_cache_key] = (
            copy.deepcopy(result) if _copy_cached_assets else result
        )

    return result


def _geometry_asset_cache_key(
    *,
    requested_backend: "BackendTarget",
    geometries: Sequence[object],
    discretization: DiscretizationHints,
    study_universe: dict[str, object] | None,
    mesh_workflow: dict[str, object] | None,
    per_object_recipes: Mapping[str, PerObjectMeshRecipe] | None,
    object_regions: Sequence[dict[str, object]] | None,
    fdm_only: bool,
    geometry_object_ids: Mapping[str, str] | None = None,
    body_material_fields: Mapping[str, Mapping[str, object]] | None = None,
    auxiliary_geometry_roles: Mapping[str, str] | None = None,
    spacer_kinds_by_pair: Mapping[tuple[str, str], str] | None = None,
    vcma_interface_hints: Sequence[Mapping[str, object]] | None = None,
) -> str:
    """Build a cache identity for the products actually realized.

    FDM grid voxelization consumes geometry, cell size and study-universe
    bounds.  Region coefficients, textures and FEM mesh policy are separate
    realization products and must not evict an identical grid asset.
    """
    geometry_hints = discretization.to_ir()
    if discretization.fem is not None:
        geometry_hints["fem"] = discretization.fem.to_mesh_ir()
    payload: dict[str, object] = {
        "requested_backend": requested_backend.value,
        "geometries": [_geometry_cache_fingerprint(geometry) for geometry in geometries],
        "discretization": geometry_hints,
        "study_universe": study_universe,
    }
    if not fdm_only:
        payload["geometry_object_ids"] = dict(geometry_object_ids or {})
        payload["body_material_fields"] = {
            str(name): dict(values)
            for name, values in (body_material_fields or {}).items()
        }
        payload["auxiliary_geometry_roles"] = {
            str(name): str(role)
            for name, role in sorted((auxiliary_geometry_roles or {}).items())
        }
        payload["spacer_kinds_by_pair"] = _serialize_spacer_kinds_by_pair(
            spacer_kinds_by_pair
        )
        payload["vcma_interface_hints"] = [
            dict(entry) for entry in (vcma_interface_hints or ())
        ]
        payload["mesh_workflow"] = mesh_workflow
        payload["per_object_recipes"] = {
            str(name): recipe.to_ir()
            for name, recipe in (per_object_recipes or {}).items()
        }
        payload["object_regions"] = list(object_regions or [])
        payload.update(_region_geometry_cache_contract(object_regions))
    return json.dumps(payload, sort_keys=True)


class ExecutionMode(str, Enum):
    STRICT = "strict"
    EXTENDED = "extended"
    HYBRID = "hybrid"


class BackendTarget(str, Enum):
    AUTO = "auto"
    FDM = "fdm"
    FEM = "fem"
    HYBRID = "hybrid"


class ExecutionPrecision(str, Enum):
    SINGLE = "single"
    DOUBLE = "double"


class FdmPrecisionPolicy(str, Enum):
    FULL_DOUBLE = "full_double"
    SINGLE_STORAGE_FP64_REDUCTION = "single_storage_fp64_reduction"

    @property
    def execution_precision(self) -> ExecutionPrecision:
        if self is FdmPrecisionPolicy.FULL_DOUBLE:
            return ExecutionPrecision.DOUBLE
        return ExecutionPrecision.SINGLE

    def to_ir(self) -> dict[str, str]:
        if self is FdmPrecisionPolicy.FULL_DOUBLE:
            return {
                "storage": "double",
                "compute": "double",
                "fft": "double",
                "reduction": "double",
                "realization_id": "fullmag.fdm.cuda.precision.full_double.v1",
            }
        return {
            "storage": "single",
            "compute": "single",
            "fft": "single",
            "reduction": "double",
            "realization_id": "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
        }


@dataclass(frozen=True, slots=True)
class ParallelExecutionPolicy:
    """Authoring policy for admitting independent work items.

    The CPU and memory percentages are soft admission targets inside the
    effective process/container allocation.  They do not replace the native
    runtime's hard resource limits or its existing Rayon pool.
    """

    mode: str = "serial"
    max_cpu_percent: float = 90.0
    max_memory_percent: float = 80.0
    memory_reserve_bytes: int = 1_073_741_824
    max_workers: int | None = None
    threads_per_worker: int = 1

    _U32_MAX = 4_294_967_295
    _U64_MAX = 18_446_744_073_709_551_615

    def __post_init__(self) -> None:
        mode = str(self.mode).strip().lower()
        if mode not in {"serial", "adaptive"}:
            raise ValueError("parallel execution mode must be 'serial' or 'adaptive'")
        object.__setattr__(self, "mode", mode)

        if isinstance(self.max_cpu_percent, bool) or not isinstance(
            self.max_cpu_percent, (int, float)
        ):
            raise ValueError("parallel_execution.max_cpu_percent must be numeric")
        if isinstance(self.max_memory_percent, bool) or not isinstance(
            self.max_memory_percent, (int, float)
        ):
            raise ValueError("parallel_execution.max_memory_percent must be numeric")
        max_cpu_percent = float(self.max_cpu_percent)
        max_memory_percent = float(self.max_memory_percent)
        for name, value in (
            ("max_cpu_percent", max_cpu_percent),
            ("max_memory_percent", max_memory_percent),
        ):
            if not math.isfinite(value) or value <= 0.0 or value > 100.0:
                raise ValueError(
                    f"parallel_execution.{name} must be finite and in (0, 100]"
                )
        object.__setattr__(self, "max_cpu_percent", max_cpu_percent)
        object.__setattr__(self, "max_memory_percent", max_memory_percent)

        memory_reserve_bytes = self._integral_value(
            self.memory_reserve_bytes,
            "memory_reserve_bytes",
            self._U64_MAX,
        )
        object.__setattr__(self, "memory_reserve_bytes", memory_reserve_bytes)

        max_workers = None if self.max_workers is None else self._integral_value(
            self.max_workers,
            "max_workers",
            self._U32_MAX,
        )
        if max_workers is not None and max_workers < 1:
            raise ValueError("parallel_execution.max_workers must be >= 1")
        object.__setattr__(self, "max_workers", max_workers)

        threads_per_worker = self._integral_value(
            self.threads_per_worker,
            "threads_per_worker",
            self._U32_MAX,
        )
        if threads_per_worker < 1:
            raise ValueError("parallel_execution.threads_per_worker must be >= 1")
        object.__setattr__(self, "threads_per_worker", threads_per_worker)

    @staticmethod
    def _integral_value(value: object, name: str, maximum: int) -> int:
        if isinstance(value, bool) or not isinstance(value, int):
            raise ValueError(f"parallel_execution.{name} must be an integer")
        if value < 0 or value > maximum:
            raise ValueError(
                f"parallel_execution.{name} must be in the range [0, {maximum}]"
            )
        return value

    @classmethod
    def from_ir(
        cls,
        value: "ParallelExecutionPolicy | Mapping[str, object] | None",
    ) -> "ParallelExecutionPolicy":
        if value is None:
            return cls()
        if isinstance(value, cls):
            return value
        if not isinstance(value, Mapping):
            raise TypeError("parallel_execution must be a mapping or ParallelExecutionPolicy")
        known = {
            "mode",
            "max_cpu_percent",
            "max_memory_percent",
            "memory_reserve_bytes",
            "max_workers",
            "threads_per_worker",
        }
        unknown = sorted(str(key) for key in set(value) - known)
        if unknown:
            raise ValueError(
                "parallel_execution contains unknown fields: " + ", ".join(unknown)
            )
        defaults = cls()
        return cls(
            mode=value.get("mode", defaults.mode),
            max_cpu_percent=value.get("max_cpu_percent", defaults.max_cpu_percent),
            max_memory_percent=value.get(
                "max_memory_percent", defaults.max_memory_percent
            ),
            memory_reserve_bytes=value.get(
                "memory_reserve_bytes", defaults.memory_reserve_bytes
            ),
            max_workers=value.get("max_workers", defaults.max_workers),
            threads_per_worker=value.get(
                "threads_per_worker", defaults.threads_per_worker
            ),
        )

    def to_ir(self) -> dict[str, object]:
        return {
            "mode": self.mode,
            "max_cpu_percent": self.max_cpu_percent,
            "max_memory_percent": self.max_memory_percent,
            "memory_reserve_bytes": self.memory_reserve_bytes,
            "max_workers": self.max_workers,
            "threads_per_worker": self.threads_per_worker,
        }

    def validate_for_runtime(self, backend: object, device: object) -> None:
        """Reject adaptive scheduling outside its qualified FEM CPU lane.

        The native runner additionally checks that the study is an independent
        eigen k-sweep.  The authoring layers can already fail closed on the
        requested backend and device, so an adaptive request is never silently
        ignored by an FDM or GPU realization.
        """
        if self.mode != "adaptive":
            return
        backend_value = getattr(backend, "value", backend)
        device_value = getattr(device, "value", device)
        if (
            str(backend_value).strip().lower() != "fem"
            or str(device_value).strip().lower() != "cpu"
        ):
            raise ValueError(
                "unsupported parallel_execution realization: adaptive mode "
                "requires requested_backend='fem' and requested_device='cpu' "
                "for independent eigen k execution"
            )


class DeviceTarget(str, Enum):
    AUTO = "auto"
    CPU = "cpu"
    CUDA = "cuda"
    GPU = "gpu"


@dataclass(frozen=True, slots=True)
class RuntimeSelection:
    backend_target: BackendTarget = BackendTarget.AUTO
    device_target: DeviceTarget = DeviceTarget.AUTO
    gpu_count: int = 0
    device_index: int | None = None
    cpu_threads: int | None = None
    execution_mode: ExecutionMode = ExecutionMode.STRICT
    execution_precision: ExecutionPrecision = ExecutionPrecision.DOUBLE
    fdm_precision_policy: FdmPrecisionPolicy | None = None
    parallel_execution: ParallelExecutionPolicy = field(
        default_factory=ParallelExecutionPolicy
    )

    def __post_init__(self) -> None:
        object.__setattr__(self, "backend_target", BackendTarget(self.backend_target))
        object.__setattr__(self, "device_target", DeviceTarget(self.device_target))
        object.__setattr__(self, "execution_mode", ExecutionMode(self.execution_mode))
        object.__setattr__(self, "execution_precision", ExecutionPrecision(self.execution_precision))
        if self.fdm_precision_policy is not None:
            policy = FdmPrecisionPolicy(self.fdm_precision_policy)
            object.__setattr__(self, "fdm_precision_policy", policy)
            if policy.execution_precision is not self.execution_precision:
                raise ValueError(
                    "fdm_precision_policy conflicts with execution_precision"
                )
        object.__setattr__(
            self,
            "parallel_execution",
            ParallelExecutionPolicy.from_ir(self.parallel_execution),
        )
        self.parallel_execution.validate_for_runtime(
            self.backend_target,
            self.device_target,
        )
        if self.gpu_count < 0:
            raise ValueError("gpu_count must be >= 0")
        if self.gpu_count > 1:
            raise ValueError(
                "gpu_count > 1 requests multi-GPU execution, but multi-GPU execution is not implemented"
            )
        if self.device_index is not None:
            if isinstance(self.device_index, bool) or not isinstance(
                self.device_index, Integral
            ):
                raise ValueError("device_index must be a nonnegative integer")
            object.__setattr__(self, "device_index", int(self.device_index))
            if self.device_index < 0:
                raise ValueError("device_index must be >= 0")
        if self.cpu_threads is not None and self.cpu_threads <= 0:
            raise ValueError("cpu_threads must be >= 1")
        if self.cpu_threads is not None and self.cpu_threads > 1:
            import logging
            logging.getLogger("fullmag.runtime").info(
                "cpu_threads=%d — rayon thread pool will use %d threads",
                self.cpu_threads,
                self.cpu_threads,
            )
        if self.device_target in {DeviceTarget.CPU, DeviceTarget.AUTO} and self.device_index is not None:
            raise ValueError("device_index requires device_target='cuda' or 'gpu'")
        if self.device_target in {DeviceTarget.CPU, DeviceTarget.AUTO} and self.gpu_count != 0:
            raise ValueError("gpu_count requires device_target='cuda' or 'gpu'")

    def engine(self, backend: BackendTarget | str) -> "RuntimeSelection":
        normalized_backend = backend.value if isinstance(backend, BackendTarget) else str(backend).lower()
        return RuntimeSelection(
            backend_target=BackendTarget(normalized_backend),
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def device(self, index: int) -> "RuntimeSelection":
        if self.device_target not in {DeviceTarget.CUDA, DeviceTarget.GPU}:
            raise ValueError("device(index) requires device_target='cuda' or 'gpu'")
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count or 1,
            device_index=index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def cpu(self) -> "RuntimeSelection":
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=DeviceTarget.CPU,
            gpu_count=0,
            device_index=None,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def cuda(self, gpu_count: int = 1) -> "RuntimeSelection":
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=DeviceTarget.CUDA,
            gpu_count=gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def gpu(self, gpu_count: int = 1) -> "RuntimeSelection":
        """Select the canonical public GPU execution target.

        ``cuda()`` remains the explicit legacy CUDA selector.  Keeping the
        targets distinct lets public SceneDocument/run-intent payloads use the
        canonical ``gpu`` vocabulary while preserving legacy ordinal input.
        """
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=DeviceTarget.GPU,
            gpu_count=gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def threads(self, cpu_threads: int) -> "RuntimeSelection":
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def mode(self, execution_mode: ExecutionMode | str) -> "RuntimeSelection":
        normalized_mode = (
            execution_mode.value if isinstance(execution_mode, ExecutionMode) else str(execution_mode).lower()
        )
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=ExecutionMode(normalized_mode),
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=self.parallel_execution,
        )

    def precision(self, execution_precision: ExecutionPrecision | str) -> "RuntimeSelection":
        normalized_precision = (
            execution_precision.value
            if isinstance(execution_precision, ExecutionPrecision)
            else str(execution_precision).lower()
        )
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=ExecutionPrecision(normalized_precision),
            parallel_execution=self.parallel_execution,
        )

    def precision_policy(
        self, policy: FdmPrecisionPolicy | str
    ) -> "RuntimeSelection":
        resolved_policy = FdmPrecisionPolicy(policy)
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=resolved_policy.execution_precision,
            fdm_precision_policy=resolved_policy,
            parallel_execution=self.parallel_execution,
        )

    def with_parallel_execution(
        self,
        policy: ParallelExecutionPolicy | Mapping[str, object],
    ) -> "RuntimeSelection":
        """Return a copy with the independent-work admission policy changed."""
        return RuntimeSelection(
            backend_target=self.backend_target,
            device_target=self.device_target,
            gpu_count=self.gpu_count,
            device_index=self.device_index,
            cpu_threads=self.cpu_threads,
            execution_mode=self.execution_mode,
            execution_precision=self.execution_precision,
            fdm_precision_policy=self.fdm_precision_policy,
            parallel_execution=ParallelExecutionPolicy.from_ir(policy),
        )

    def resolved(
        self,
        *,
        backend: BackendTarget | str | None = None,
        mode: ExecutionMode | str | None = None,
        precision: ExecutionPrecision | str | None = None,
    ) -> "RuntimeSelection":
        resolved = self
        if backend is not None:
            resolved = resolved.engine(backend)
        if mode is not None:
            resolved = resolved.mode(mode)
        if precision is not None:
            normalized_precision = ExecutionPrecision(precision)
            if normalized_precision is not resolved.execution_precision:
                resolved = resolved.precision(normalized_precision)
        return resolved

    def to_runtime_metadata(self) -> dict[str, object]:
        result: dict[str, object] = {
            "backend": self.backend_target.value,
            "device": self.device_target.value,
            "gpu_count": self.gpu_count,
            "device_index": self.device_index,
            "cpu_threads": self.cpu_threads,
            "execution_mode": self.execution_mode.value,
            "execution_precision": self.execution_precision.value,
        }
        if self.fdm_precision_policy is not None:
            result["fdm_precision_policy"] = self.fdm_precision_policy.to_ir()
        result["parallel_execution"] = self.parallel_execution.to_ir()
        if self.device_index is not None:
            result["legacy_cuda_binding"] = legacy_cuda_binding(self.device_index)
        return result


backend = RuntimeSelection()


EnergyTerm = Exchange | Demag | InterfacialDMI | RotatedInterfacialDMI | BulkDMI | Zeeman | StaticFieldMap | DipolarTipField | Magnetoelastic | UniaxialAnisotropy | OerstedCylinder | OerstedField | CubicAnisotropy | ThermalNoise
CurrentModule = AntennaFieldSource | CurrentTransport
LegacyOutputSpec = SaveField | SaveScalar | Snapshot
OutputSpec = LegacyOutputSpec | SaveSpectrum | SaveMode | SaveDispersion | SaveEigenDiagnostics


def _material_has_anisotropy(material: Material) -> bool:
    return any(
        value is not None
        for value in (
            material.Ku1,
            material.Ku2,
            material.Kc1,
            material.Kc2,
            material.Kc3,
            material.Ku_field,
            material.Ku2_field,
            material.Kc1_field,
            material.Kc2_field,
            material.Kc3_field,
        )
    )


def _merged_legacy_material_value(
    existing: object,
    requested: object,
    *,
    name: str,
) -> object:
    if existing is not None and existing != requested:
        raise ValueError(
            f"legacy anisotropy energy term conflicts with Material.{name}; "
            "author anisotropy only on the Material"
        )
    return requested


def _migrate_legacy_anisotropy_energy_terms(
    magnets: Sequence[Ferromagnet],
    energy: Sequence[EnergyTerm],
) -> tuple[Sequence[Ferromagnet], Sequence[EnergyTerm]]:
    legacy_terms = [
        term
        for term in energy
        if isinstance(term, (UniaxialAnisotropy, CubicAnisotropy))
    ]
    if not legacy_terms:
        return magnets, energy

    materials_by_name: dict[str, Material] = {}
    for magnet in magnets:
        existing = materials_by_name.get(magnet.material.name)
        if existing is not None and existing != magnet.material:
            raise ValueError(
                f"material '{magnet.material.name}' is defined multiple times with different values"
            )
        materials_by_name[magnet.material.name] = magnet.material
    if len(materials_by_name) != 1:
        raise ValueError(
            "legacy anisotropy energy terms require a single material target; "
            "set Ku1/Ku2/anisU or Kc1/Kc2/Kc3/anisC1/anisC2 on each Material instead"
        )

    material = next(iter(materials_by_name.values()))
    updates: dict[str, object] = {}
    for term in legacy_terms:
        if isinstance(term, UniaxialAnisotropy):
            updates["Ku1"] = _merged_legacy_material_value(
                updates.get("Ku1", material.Ku1), term.ku1, name="Ku1"
            )
            updates["Ku2"] = _merged_legacy_material_value(
                updates.get("Ku2", material.Ku2), term.ku2, name="Ku2"
            )
            updates["anisU"] = _merged_legacy_material_value(
                updates.get("anisU", material.anisU), term.axis, name="anisU"
            )
        else:
            updates["Kc1"] = _merged_legacy_material_value(
                updates.get("Kc1", material.Kc1), term.kc1, name="Kc1"
            )
            updates["Kc2"] = _merged_legacy_material_value(
                updates.get("Kc2", material.Kc2), term.kc2, name="Kc2"
            )
            updates["Kc3"] = _merged_legacy_material_value(
                updates.get("Kc3", material.Kc3), term.kc3, name="Kc3"
            )
            updates["anisC1"] = _merged_legacy_material_value(
                updates.get("anisC1", material.anisC1), term.axis1, name="anisC1"
            )
            updates["anisC2"] = _merged_legacy_material_value(
                updates.get("anisC2", material.anisC2), term.axis2, name="anisC2"
            )

    migrated_material = replace(material, **updates)
    return (
        [replace(magnet, material=migrated_material) for magnet in magnets],
        [term for term in energy if not isinstance(term, (UniaxialAnisotropy, CubicAnisotropy))],
    )


def _is_spin_torque_module(value: object) -> bool:
    return hasattr(value, "to_ir_module")


def _normalize_spin_torque_modules(
    legacy_spin_torque: LegacySpinTorque | None,
    spin_torques: Sequence[SpinTorqueModule] | SpinTorqueModule | None,
) -> tuple[SpinTorqueModule, ...]:
    has_canonical_modules = False
    if spin_torques is not None:
        if _is_spin_torque_module(spin_torques):
            has_canonical_modules = True
        else:
            has_canonical_modules = len(spin_torques) > 0

    if legacy_spin_torque is not None and has_canonical_modules:
        raise ValueError(
            "Use either spin_torque=... (legacy single-module API) or "
            "spin_torques=[...] (canonical multi-module API), not both"
        )

    if spin_torques in (None, ()):
        return (legacy_spin_torque,) if legacy_spin_torque is not None else ()

    if _is_spin_torque_module(spin_torques):
        return (spin_torques,)

    normalized: list[SpinTorqueModule] = []
    for index, module in enumerate(spin_torques):
        if not _is_spin_torque_module(module):
            raise TypeError(
                f"spin_torques[{index}] must be a spin torque module with to_ir_module(), "
                f"got {type(module).__name__}"
            )
        normalized.append(module)
    return tuple(normalized)


def _spin_torque_modules_ir(problem: "Problem") -> list[dict[str, object]]:
    return [module.to_ir_module() for module in problem.spin_torques]


def _legacy_spin_torque_fields(problem: "Problem") -> dict[str, object]:
    if len(problem.spin_torques) != 1:
        return {}
    to_ir_fields = getattr(problem.spin_torques[0], "to_ir_fields", None)
    if not callable(to_ir_fields):
        return {}
    fields = to_ir_fields()
    if not isinstance(fields, dict):
        raise TypeError("spin torque module to_ir_fields() must return dict[str, object]")
    return fields


def _current_module_name_map(
    current_modules: Sequence[CurrentModule],
) -> dict[str, CurrentModule]:
    return {module.name: module for module in current_modules}


def _spin_transport_modules_ir(problem: "Problem") -> list[dict[str, object]]:
    """Lower spin transport with the coupling owned by its charge source."""

    current_modules_by_name = _current_module_name_map(problem.current_modules)
    lowered: list[dict[str, object]] = []
    for module in problem.spin_transports:
        source = current_modules_by_name.get(module.current_source_id)
        coupling = source.coupling if isinstance(source, CurrentTransport) else None
        lowered.append(module.to_ir(coupling=coupling))
    return lowered


def _legacy_spatial_envelope(profile: dict[str, object] | None):
    payload = profile or {"kind": "uniform"}
    kind = str(payload.get("kind") or "").strip().lower()
    if kind == "uniform":
        return UniformFieldProfile()
    if kind == "sinc":
        return SincFieldProfile(
            axis=payload.get("axis", (1.0, 0.0, 0.0)),  # type: ignore[arg-type]
            period_m=float(payload.get("period_m", payload.get("period", 0.0))),
            center_m=float(payload.get("center_m", payload.get("center", 0.0))),
            width_m=(
                None
                if payload.get("width_m", payload.get("width")) is None
                else float(payload.get("width_m", payload.get("width")))
            ),
            window=str(payload.get("window") or "none"),
        )
    raise ValueError(f"unsupported legacy prescribed_zeeman_mask spatial profile {kind!r}")


def _migrate_legacy_prescribed_field_sources(
    current_modules: Sequence[CurrentModule],
    field_drives: Sequence[RegionalFieldDrive],
) -> tuple[tuple[CurrentModule, ...], tuple[RegionalFieldDrive, ...]]:
    retained: list[CurrentModule] = []
    migrated = list(field_drives)
    for module in current_modules:
        if not isinstance(module, AntennaFieldSource) or module.model != "prescribed_zeeman_mask":
            retained.append(module)
            continue
        assert module.object is not None
        assert module.B is not None
        migrated.append(
            RegionalFieldDrive(
                id=module.name,
                name=module.name,
                target=FieldTarget.global_domain(),
                amplitude_B_T=float(module.B),
                direction=module.direction,
                spatial_profile=GeometryMaskFieldProfile(
                    object_id=module.object,
                    envelope=_legacy_spatial_envelope(module.spatial_profile),
                ),
                waveform=module.waveform or Constant(),
                time_origin="stage_local",
                activation=DriveActivation.all_time_evolution(),
                migration={"migrated_from": "prescribed_zeeman_mask"},
            )
        )
    return tuple(retained), tuple(migrated)


def _module_kind(module: CurrentModule) -> str:
    if isinstance(module, AntennaFieldSource):
        return "antenna_field_source"
    if isinstance(module, CurrentTransport):
        return "current_transport"
    return type(module).__name__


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


def _builder_editable_scopes(
    problem: "Problem",
    *,
    mesh_workflow: dict[str, object] | None,
    study_universe: dict[str, object] | None,
) -> list[str]:
    scopes = ["runtime"]
    if study_universe is not None:
        scopes.append("universe")
    scopes.extend(["geometry", "materials", "energies", "study", "outputs"])
    if any(isinstance(module, AntennaFieldSource) for module in problem.current_modules):
        scopes.append("antennas")
    if any(isinstance(module, CurrentTransport) for module in problem.current_modules):
        scopes.append("current_transport")
    if problem.field_drives:
        scopes.append("field_drives")
    if problem.spin_transports:
        scopes.append("spin_transport")
    if mesh_workflow is not None or (
        problem.discretization is not None and problem.discretization.fem is not None
    ):
        scopes.append("meshing")
    # STNO scopes (F03)
    if problem.spin_torques:
        scopes.append("spin_torque")
    if problem.temperature is not None:
        scopes.append("thermal")
    if any(isinstance(t, (OerstedCylinder, OerstedField)) for t in problem.energy):
        scopes.append("oersted")
    return scopes


def build_problem_builder_manifest(
    problem: "Problem",
    *,
    runtime: "RuntimeSelection",
    entrypoint_kind: str,
    source_root: str | Path | None,
    mesh_workflow: dict[str, object] | None,
    study_pipeline: dict[str, object] | None = None,
) -> dict[str, object]:
    runtime_metadata = problem.runtime_metadata if isinstance(problem.runtime_metadata, dict) else {}
    study_universe = (
        runtime_metadata.get("study_universe")
        if isinstance(runtime_metadata.get("study_universe"), dict)
        else None
    )
    script_api_surface = (
        runtime_metadata.get("script_api_surface")
        if isinstance(runtime_metadata.get("script_api_surface"), str)
        else None
    )
    materials = problem._collect_materials()
    regions = problem._collect_regions()
    geometries = [
        resolve_geometry_sources(geometry, source_root=source_root)
        for geometry in problem._collect_geometries()
    ]
    domain_frame = build_domain_frame(
        geometries=list(geometries),
        source_root=source_root,
        study_universe=study_universe,
    )
    editable_scopes = _builder_editable_scopes(
        problem,
        mesh_workflow=mesh_workflow,
        study_universe=study_universe,
    )
    manifest = {
        "schema_version": "model_builder.v1",
        "source_kind": _builder_source_kind(entrypoint_kind),
        "entrypoint_kind": entrypoint_kind,
        "script_api_surface": script_api_surface,
        "editable_via_ui": True,
        "editable_scopes": editable_scopes,
        "canonical_script_strategy": "canonical_rewrite",
        "problem": {
            "name": problem.name,
            "description": problem.description,
            "runtime": runtime.to_runtime_metadata(),
            "universe": study_universe,
            "domain_frame": domain_frame,
            "geometry": [geometry.to_ir() for geometry in geometries],
            "regions": [region.to_ir() for region in regions],
            "materials": [material.to_ir() for material in materials],
            "magnets": [magnet.to_ir() for magnet in problem.magnets],
            "energy_terms": [term.to_ir() for term in problem.energy],
            "current_modules": [module.to_ir() for module in problem.current_modules],
            "field_drives": [drive.to_ir() for drive in problem.field_drives],
            "planar_monitors": [monitor.to_ir() for monitor in problem.monitors],
            "excitation_analysis": problem.excitation_analysis.to_ir()
            if problem.excitation_analysis is not None
            else None,
            "study": problem.study.to_ir(),
            "discretization": problem.discretization.to_ir() if problem.discretization else None,
            "mesh_workflow": mesh_workflow,
            # STNO / drive fields (F02)
            "spin_torque": _legacy_spin_torque_fields(problem) or None,
            "spin_torque_modules": _spin_torque_modules_ir(problem),
            "temperature": problem.temperature,
            **(
                {"thermodynamics": problem.thermodynamics.to_ir()}
                if problem.thermodynamics is not None
                else {}
            ),
        },
    }
    if study_pipeline is not None:
        manifest["study_pipeline"] = copy.deepcopy(study_pipeline)
    return manifest


def build_script_sync_manifest(
    *,
    entrypoint_kind: str,
    editable_scopes: Sequence[str],
    study_pipeline: dict[str, object] | None = None,
) -> dict[str, object]:
    manifest = {
        "schema_version": "script_sync.v1",
        "source_kind": _builder_source_kind(entrypoint_kind),
        "entrypoint_kind": entrypoint_kind,
        "source_of_truth": "model_builder",
        "rewrite_strategy": "canonical_rewrite",
        "editable_scopes": list(editable_scopes),
        "phase": "round_trip_canonical_sync",
    }
    if study_pipeline is not None:
        manifest["study_pipeline_version"] = study_pipeline.get("version")
        nodes = study_pipeline.get("nodes")
        manifest["study_pipeline_node_count"] = len(nodes) if isinstance(nodes, list) else 0
    return manifest


def _normalize_study_pipeline_value(value: object) -> dict[str, object] | None:
    if not isinstance(value, dict):
        return None
    version = value.get("version")
    nodes = value.get("nodes")
    if not isinstance(version, str) or not version.strip():
        return None
    if nodes is not None and not isinstance(nodes, list):
        return None
    return copy.deepcopy(value)


def _validate_constraint_frame_reference(
    frame: object, object_ids: set[str]
) -> None:
    if not isinstance(frame, Mapping) or frame.get("kind") != "object":
        return
    object_id = frame.get("object_id")
    if object_id not in object_ids:
        raise ValueError(f"selection_unknown_object: {object_id!r}")


def _validate_constraint_scalar_references(
    scalar: object, object_ids: set[str]
) -> None:
    if not isinstance(scalar, Mapping):
        return
    if scalar.get("kind") == "coordinate":
        _validate_constraint_frame_reference(scalar.get("frame"), object_ids)
    nested = scalar.get("value")
    if isinstance(nested, Mapping):
        _validate_constraint_scalar_references(nested, object_ids)


def _validate_constraint_selector_references(
    selector: object,
    definitions: Mapping[str, Mapping[str, object]],
    object_ids: set[str],
    region_ids: set[tuple[str, str]],
    resolving: frozenset[str] = frozenset(),
) -> None:
    if not isinstance(selector, Mapping):
        raise TypeError("constraint selector must be a selection mapping")
    kind = selector.get("kind")
    if kind == "in_object":
        object_id = selector.get("object_id")
        if object_id not in object_ids:
            raise ValueError(f"selection_unknown_object: {object_id!r}")
        return
    if kind == "in_region":
        reference = (selector.get("object_id"), selector.get("region_id"))
        if reference not in region_ids:
            raise ValueError(
                f"selection_unknown_region: {reference[0]!r}/{reference[1]!r}"
            )
        return
    if kind == "inside_geometry":
        _validate_constraint_frame_reference(selector.get("frame"), object_ids)
        return
    if kind in {"compare", "approx"}:
        for key in ("lhs", "rhs", "value", "target"):
            _validate_constraint_scalar_references(selector.get(key), object_ids)
        return
    if kind == "between":
        _validate_constraint_scalar_references(selector.get("value"), object_ids)
        return
    if kind in {"and", "or", "xor"}:
        expressions = selector.get("expressions")
        if isinstance(expressions, Sequence):
            for child in expressions:
                _validate_constraint_selector_references(
                    child, definitions, object_ids, region_ids, resolving
                )
        return
    if kind == "not":
        _validate_constraint_selector_references(
            selector.get("expression"),
            definitions,
            object_ids,
            region_ids,
            resolving,
        )
        return
    if kind == "ref":
        selection_id = selector.get("selection_id")
        definition = definitions.get(selection_id) if isinstance(selection_id, str) else None
        if definition is None:
            raise ValueError(f"selection_unknown_reference: {selection_id!r}")
        if selection_id in resolving:
            raise ValueError(f"selection_reference_cycle: {selection_id!r}")
        _validate_constraint_selector_references(
            definition.get("expression"),
            definitions,
            object_ids,
            region_ids,
            resolving | {selection_id},
        )


def _validate_authored_mixed_p1_scope(
    *,
    runtime_selection: dict[str, object],
    mesh_workflow: dict[str, object] | None,
    materials: Sequence[object],
    energy_terms: Sequence[object],
    mixed_v2_candidate: bool = False,
) -> None:
    if (
        runtime_selection.get("backend") != "fem"
        or runtime_selection.get("execution_mode") != "strict"
    ):
        return
    per_geometry = (
        mesh_workflow.get("per_geometry")
        if isinstance(mesh_workflow, dict)
        else None
    )
    if not isinstance(per_geometry, list):
        return
    requests_mixed_p1 = any(
        isinstance(recipe, dict)
        and recipe.get("mesh_strategy") == "swept_prism"
        and recipe.get("transition_policy") in {"pyramid_to_tetrahedra", "pure_prism"}
        and recipe.get("order") == 1
        for recipe in per_geometry
    )
    if not requests_mixed_p1:
        return

    material_payloads = [
        material.to_ir()
        for material in materials
        if hasattr(material, "to_ir")
    ]
    energy_payloads = [
        term.to_ir()
        for term in energy_terms
        if hasattr(term, "to_ir")
    ]
    device = runtime_selection.get("device")
    failed: list[str] = []
    if device not in {"cpu", "cuda", "gpu"}:
        failed.append("device_not_explicit_cpu_or_gpu")
    exchange_count = sum(
        payload.get("kind") == "exchange" for payload in energy_payloads
    )
    qualified_demag_count = sum(
        payload.get("kind") == "demag"
        and payload.get("realization")
        in {"auto", "poisson_robin", "poisson_dirichlet"}
        for payload in energy_payloads
    )
    if exchange_count == 0:
        failed.append("missing_exchange")
    elif exchange_count != 1:
        failed.append("exchange_term_count_not_one")
    if qualified_demag_count == 0:
        failed.append("missing_qualified_demag")
    elif qualified_demag_count != 1:
        failed.append("demag_term_count_not_one")
    if any(
        payload.get("kind")
        not in {
            "exchange",
            "demag",
            "zeeman",
            "interfacial_dmi",
            "bulk_dmi",
            "rotated_interfacial_dmi",
        }
        for payload in energy_payloads
    ):
        failed.append("unsupported_energy_term")
    if mixed_v2_candidate:
        if len(material_payloads) != 2:
            failed.append("material_count_not_two_for_mixed_v2")
    elif len(material_payloads) != 1:
        failed.append("material_count_not_one")
    if any(
        payload.get(key) is not None
        for payload in material_payloads
        for key in (
            "ms_field",
            "a_field",
            "alpha_field",
        )
    ):
        failed.append("unsupported_material_field_or_dmi")

    if failed:
        raise ValueError(
            "fem_mixed_p1_scope_rejected: "
            f"phase=authored_preflight; failed_predicates=[{','.join(failed)}]; "
            "qualified_scope=exchange+uniform_or_nodal_uniaxial_or_cubic_anisotropy+dmi_cpu_or_gpu+auto_or_poisson_open_boundary_order_one; fallback=none"
        )


@dataclass(frozen=True, slots=True)
class Problem:
    name: str
    magnets: Sequence[Ferromagnet]
    energy: Sequence[EnergyTerm]
    study: FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | NonlinearAutoOscillator | NonlinearDispersion | NonlinearFrequencyResponse | FloquetStability | DispersiveNep | FrequencyResponse | Hysteresis | IvSweep | BiasCurrentSweep | RfFrequencySweep | None = None
    dynamics: MagneticDynamics | None = None
    outputs: Sequence[LegacyOutputSpec] | None = None
    discretization: DiscretizationHints | None = None
    description: str | None = None
    runtime: RuntimeSelection = field(default_factory=RuntimeSelection)
    runtime_metadata: dict[str, object] = field(default_factory=dict)
    auxiliary_geometries: Sequence[object] = ()
    auxiliary_geometry_roles: Mapping[str, str] = field(default_factory=dict)
    auxiliary_geometry_names: Mapping[str, str] = field(default_factory=dict)
    auxiliary_geometry_object_ids: Mapping[str, str] = field(default_factory=dict)
    current_modules: Sequence[CurrentModule] = ()
    field_drives: Sequence[RegionalFieldDrive] = ()
    mask_field_drives: Sequence[MaskAntenna] = ()
    # Composition-first microwave antenna resources.  These are immutable
    # authoring records; the solved field asset is produced by a dedicated
    # stage and is never inferred from a field drive.
    antenna_port_modes: Sequence[AntennaPortMode] = ()
    antenna_field_solve_stages: Sequence[AntennaFieldSolveStage] = ()
    antenna_target_projections: Sequence[AntennaTargetProjection] = ()
    solved_antenna_drives: Sequence[SolvedAntennaDrive] = ()
    antenna_spectrum_requests: Sequence[AntennaSpectrumRequest] = ()
    couplings: Sequence[Coupling] = ()
    exchange_bias_interfaces: Sequence[ExchangeBiasInterface] = ()
    interfacial_anisotropies: Sequence[InterfacialAnisotropy] = ()
    tunnel_barriers: Sequence[TunnelBarrierInterface] = ()
    external_circuits: Sequence[ExternalCircuit] = ()
    monitors: Sequence[PlanarMonitor] = ()
    excitation_analysis: SpinWaveExcitationAnalysis | None = None
    geometry_asset_cache: dict[str, dict[str, Any] | None] = field(
        default_factory=dict,
        repr=False,
        compare=False,
    )
    # Legacy single-module spin-transfer torque.
    spin_torque: LegacySpinTorque | None = None
    # Canonical torque family. Allows more than one module to be authored.
    spin_torques: Sequence[SpinTorqueModule] = ()
    # Stage-local activation state for canonical torque modules.
    spin_torque_activation: Mapping[str, bool] = field(default_factory=dict)
    spin_transports: Sequence[SpinDriftDiffusion] = ()
    # Temperature for Brown thermal field [K] (optional, 0 = no noise)
    temperature: float | None = None
    # Thermodynamic Callen-Callen/Kuz'min scaling law and paramagnetic masking policy
    thermodynamics: Thermodynamics | None = None
    # Magnetoelastic (optional)
    elastic_materials: Sequence[ElasticMaterial] = ()
    elastic_bodies: Sequence[ElasticBody] = ()
    magnetostriction_laws: Sequence[MagnetostrictionLaw] = ()
    mechanical_bcs: Sequence[MechanicalBoundaryCondition] = ()
    mechanical_interfaces: Sequence[SchoenbergInterface] = ()
    mechanical_loads: Sequence[MechanicalLoad] = ()
    elasticity_modules: Sequence[ObjectElasticityModule] = ()
    magnetoelastic_modules: Sequence[ObjectMagnetoelasticModule] = ()
    piezoelectric_modules: Sequence[ObjectPiezoelectricModule] = ()
    electric_bcs: Sequence[ElectricBoundary] = ()
    solids: Sequence[NonMagneticSolid] = ()
    acoustic_drives: Sequence[AcousticDrive] = ()
    equilibrium_mechanical_state: EquilibriumMechanicalState | None = None
    _derived_elasticity_oids: frozenset[str] = field(default=frozenset(), init=False, repr=False, compare=False)
    _derived_magnetoelastic_oids: frozenset[str] = field(default=frozenset(), init=False, repr=False, compare=False)
    _derived_piezoelectric_oids: frozenset[str] = field(default=frozenset(), init=False, repr=False, compare=False)
    _merged_solid_geom_names: frozenset[str] = field(default=frozenset(), init=False, repr=False, compare=False)
    selections: Sequence[SelectionDefinition] = ()
    magnetization_constraints: Sequence[FrozenSpins] = ()
    # Optional versioned authoring parameter library.  It is lowered as
    # authoring metadata only; solver code continues to consume resolved SI
    # values through the existing material/physics contracts.
    parameters: ParameterLibrary | None = None

    # Periodic boundary conditions (per-axis, for FDM)
    pbc: FdmPbc | tuple[bool, bool, bool] | None = None

    def __post_init__(self) -> None:
        object.__setattr__(self, "name", require_non_empty(self.name, "name"))
        if self.parameters is not None:
            if not isinstance(self.parameters, ParameterLibrary):
                raise TypeError("Problem.parameters must be a ParameterLibrary or None")
            # Construction is the authoring → Problem boundary.  Resolve now
            # so unknown references, cycles and display-dimension conflicts
            # fail before any runtime or meshing path can consume this object.
            parameter_snapshot = ParameterLibrary.from_ir(self.parameters.to_ir())
            parameter_snapshot.resolve_all()
            object.__setattr__(self, "parameters", parameter_snapshot)
        if self.solids:
            if any(not isinstance(solid_item, NonMagneticSolid) for solid_item in self.solids):
                raise TypeError("Problem.solids must contain NonMagneticSolid objects")
            aux_geoms = list(self.auxiliary_geometries)
            aux_roles = dict(self.auxiliary_geometry_roles)
            aux_names = dict(self.auxiliary_geometry_names)
            aux_oids = dict(self.auxiliary_geometry_object_ids)
            merged_solid_names: set[str] = set()
            for solid_item in self.solids:
                gname = str(getattr(solid_item.geometry, "geometry_name", ""))
                already_merged = (
                    any(existing is solid_item.geometry for existing in aux_geoms)
                    and aux_roles.get(gname) == "solid"
                    and aux_names.get(gname) == solid_item.name
                    and aux_oids.get(gname) == solid_item.id
                )
                if not already_merged:
                    aux_geoms.append(solid_item.geometry)
                    aux_roles[gname] = "solid"
                    aux_names[gname] = solid_item.name
                    aux_oids[gname] = solid_item.id
                merged_solid_names.add(gname)
            object.__setattr__(self, "auxiliary_geometries", tuple(aux_geoms))
            object.__setattr__(self, "auxiliary_geometry_roles", aux_roles)
            object.__setattr__(self, "auxiliary_geometry_names", aux_names)
            object.__setattr__(self, "auxiliary_geometry_object_ids", aux_oids)
            object.__setattr__(self, "_merged_solid_geom_names", frozenset(merged_solid_names))

        # Auto-derive ObjectElasticityModule / ObjectMagnetoelasticModule from
        # NonMagneticSolid.material and Ferromagnet._magnetoelastic_material,
        # failing closed if a duplicate explicit module was also passed for the same object_id.
        existing_el_by_oid: dict[str, ObjectElasticityModule] = {}
        for module in self.elasticity_modules:
            if isinstance(module, ObjectElasticityModule):
                if module.object_id in existing_el_by_oid:
                    raise ValueError(
                        f"duplicate elasticity_modules object_id {module.object_id!r}"
                    )
                existing_el_by_oid[module.object_id] = module
        existing_mel_by_oid: dict[str, ObjectMagnetoelasticModule] = {}
        for module in self.magnetoelastic_modules:
            if isinstance(module, ObjectMagnetoelasticModule):
                if module.object_id in existing_mel_by_oid:
                    raise ValueError(
                        f"duplicate magnetoelastic_modules object_id {module.object_id!r}"
                    )
                existing_mel_by_oid[module.object_id] = module
        existing_piezo_by_oid: dict[str, ObjectPiezoelectricModule] = {}
        for module in self.piezoelectric_modules:
            if isinstance(module, ObjectPiezoelectricModule):
                if module.object_id in existing_piezo_by_oid:
                    raise ValueError(
                        f"duplicate piezoelectric_modules object_id {module.object_id!r}"
                    )
                existing_piezo_by_oid[module.object_id] = module

        derived_el_list = list(self.elasticity_modules)
        derived_mel_list = list(self.magnetoelastic_modules)
        derived_piezo_list = list(self.piezoelectric_modules)
        derived_el_oids: set[str] = set()
        derived_mel_oids: set[str] = set()
        derived_piezo_oids: set[str] = set()

        for solid_item in self.solids:
            if solid_item.material is None:
                continue
            oid = solid_item.id
            auto_el = ObjectElasticityModule(
                id=f"{oid}:elasticity",
                object_id=oid,
                elasticity=solid_item.material.to_elasticity(),
            )
            object.__setattr__(auto_el, "_auto_derived_from_material", True)
            if oid in existing_el_by_oid:
                if (
                    existing_el_by_oid[oid]._auto_derived_from_material
                    and existing_el_by_oid[oid].to_ir() == auto_el.to_ir()
                ):
                    derived_el_oids.add(oid)
                else:
                    raise ValueError(
                        f"Duplicate elasticity definition for solid object_id {oid!r}: "
                        "NonMagneticSolid already defines material; remove the explicit "
                        "ObjectElasticityModule or omit NonMagneticSolid.material."
                    )
            else:
                existing_el_by_oid[oid] = auto_el
                derived_el_list.append(auto_el)
                derived_el_oids.add(oid)

            if isinstance(solid_item.material, PiezoelectricMaterial):
                auto_piezo = ObjectPiezoelectricModule(
                    id=f"{oid}:piezoelectric",
                    object_id=oid,
                    piezoelectricity=solid_item.material.to_piezoelectricity(),
                )
                object.__setattr__(auto_piezo, "_auto_derived_from_material", True)
                if oid in existing_piezo_by_oid:
                    if (
                        existing_piezo_by_oid[oid]._auto_derived_from_material
                        and existing_piezo_by_oid[oid].to_ir() == auto_piezo.to_ir()
                    ):
                        derived_piezo_oids.add(oid)
                    else:
                        raise ValueError(
                            f"Duplicate piezoelectric definition for solid object_id {oid!r}: "
                            "NonMagneticSolid already defines PiezoelectricMaterial; remove the explicit "
                            "ObjectPiezoelectricModule or omit NonMagneticSolid.material."
                        )
                else:
                    existing_piezo_by_oid[oid] = auto_piezo
                    derived_piezo_list.append(auto_piezo)
                    derived_piezo_oids.add(oid)

        for magnet in self.magnets:
            mel_mat = getattr(magnet, "_magnetoelastic_material", None)
            if mel_mat is None:
                continue
            oid = magnet.object_id if magnet.object_id is not None else magnet.name
            el = mel_mat.to_elasticity()
            cpl = mel_mat.to_coupling()
            resolved_law = cpl.resolve_law_ir(el, default_name=f"{oid}_mel")
            auto_el = ObjectElasticityModule(
                id=f"{oid}:elasticity",
                object_id=oid,
                elasticity=el,
            )
            object.__setattr__(auto_el, "_auto_derived_from_material", True)
            auto_mel = ObjectMagnetoelasticModule(
                id=f"{oid}:magnetoelastic",
                object_id=oid,
                coupling=cpl,
                resolved_law=resolved_law,
            )
            object.__setattr__(auto_mel, "_auto_derived_from_material", True)
            if oid in existing_el_by_oid:
                if not (
                    existing_el_by_oid[oid]._auto_derived_from_material
                    and existing_el_by_oid[oid].to_ir() == auto_el.to_ir()
                ):
                    raise ValueError(
                        f"Duplicate elasticity module for object_id {oid!r}: "
                        "MagnetoelasticMaterial already supplies elasticity; either remove "
                        "the explicit ObjectElasticityModule or pass a plain Material."
                    )
                derived_el_oids.add(oid)
            else:
                existing_el_by_oid[oid] = auto_el
                derived_el_list.append(auto_el)
                derived_el_oids.add(oid)

            if oid in existing_mel_by_oid:
                if not (
                    existing_mel_by_oid[oid]._auto_derived_from_material
                    and existing_mel_by_oid[oid].to_ir(elasticity=el) == auto_mel.to_ir(elasticity=el)
                ):
                    raise ValueError(
                        f"Duplicate magnetoelastic module for object_id {oid!r}: "
                        "MagnetoelasticMaterial already supplies magnetoelastic coupling; either remove "
                        "the explicit ObjectMagnetoelasticModule or pass a plain Material."
                    )
                derived_mel_oids.add(oid)
            else:
                existing_mel_by_oid[oid] = auto_mel
                derived_mel_list.append(auto_mel)
                derived_mel_oids.add(oid)

        object.__setattr__(self, "elasticity_modules", tuple(derived_el_list))
        object.__setattr__(self, "magnetoelastic_modules", tuple(derived_mel_list))
        object.__setattr__(self, "piezoelectric_modules", tuple(derived_piezo_list))
        object.__setattr__(self, "_derived_elasticity_oids", frozenset(derived_el_oids))
        object.__setattr__(self, "_derived_magnetoelastic_oids", frozenset(derived_mel_oids))
        object.__setattr__(self, "_derived_piezoelectric_oids", frozenset(derived_piezo_oids))

        roles = {
            require_non_empty(str(name), "auxiliary_geometry_roles.name"): require_non_empty(
                str(role), "auxiliary_geometry_roles.role"
            ).lower()
            for name, role in self.auxiliary_geometry_roles.items()
        }
        allowed_roles = {"geometry", "conductor", "electrode", "antenna", "solid"}
        invalid_roles = sorted(set(roles.values()) - allowed_roles)
        if invalid_roles:
            raise ValueError(
                "auxiliary_geometry_roles contains unsupported type(s): "
                + ", ".join(invalid_roles)
            )
        auxiliary_names = {
            str(getattr(geometry, "geometry_name", ""))
            for geometry in self.auxiliary_geometries
        }
        unknown_roles = sorted(set(roles) - auxiliary_names)
        if unknown_roles:
            raise ValueError(
                "auxiliary_geometry_roles references unknown geometry object(s): "
                + ", ".join(unknown_roles)
            )
        object.__setattr__(self, "auxiliary_geometry_roles", roles)
        auxiliary_object_ids = {
            require_non_empty(name, "auxiliary_geometry_object_ids.name"):
            require_non_empty(object_id, "auxiliary_geometry_object_ids.object_id")
            for name, object_id in self.auxiliary_geometry_object_ids.items()
        }
        unknown_ids = sorted(set(auxiliary_object_ids) - set(roles))
        if unknown_ids:
            raise ValueError(
                "auxiliary_geometry_object_ids references unknown geometry object(s): "
                + ", ".join(unknown_ids)
            )
        object.__setattr__(self, "auxiliary_geometry_object_ids", auxiliary_object_ids)
        for coupling in self.couplings:
            binding = coupling.parameters.get("binding")
            if not isinstance(binding, Mapping) or binding.get("spacer") is None:
                continue
            volume = binding["spacer"]
            if not isinstance(volume, Mapping):
                raise ValueError(f"{coupling.coupling_id}: invalid IEC spacer")
            oid = volume.get("object_id")
            matches = [role for key, role in roles.items() if auxiliary_object_ids.get(key, key) == oid]
            if matches != ["conductor"]:
                raise ValueError(f"{coupling.coupling_id}: expected one nonmagnetic conductor {oid!r}")

        geometry_keys = [geometry.geometry_name for geometry in (
            *(magnet.geometry for magnet in self.magnets), *self.auxiliary_geometries
        )]
        if len(geometry_keys) != len(set(geometry_keys)):
            raise ValueError("duplicate geometry keys in Problem")
        labels = dict(self.auxiliary_geometry_names)
        if set(labels) - auxiliary_names:
            raise ValueError("auxiliary_geometry_names references unknown geometry")
        for label in labels.values():
            require_non_empty(label, "auxiliary_geometry_names.label")
        object.__setattr__(self, "auxiliary_geometry_names", labels)
        self._validate_explicit_domain_marker_intent()
        from fullmag.runtime.domain_mesh_source import accept_domain_mesh_source
        accept_domain_mesh_source(self)
        field_only = isinstance(self.study, FieldOnly)
        antenna_study = isinstance(self.study, AntennaFieldSolve)
        elastic_only = (
            not self.magnets
            and not field_only
            and not antenna_study
            and bool(self.elasticity_modules)
        )
        if not self.magnets and not (field_only or antenna_study or elastic_only):
            raise ValueError("Problem requires at least one magnet")
        if field_only:
            if not self.auxiliary_geometries:
                raise ValueError("FieldOnly requires explicitly authored non-magnetic geometry")
            if (
                self.magnets
                or self.energy
                or self.field_drives
                or self.mask_field_drives
                or self.solved_antenna_drives
            ):
                raise ValueError("FieldOnly cannot contain magnetic state, energy or LLG drives")
            if self.spin_torque is not None or self.spin_torques or self.spin_transports or self.magnetization_constraints:
                raise ValueError("FieldOnly cannot contain magnetic torque, spin transport or constraints")
            if self.piezoelectric_modules or self.electric_bcs:
                raise ValueError("FieldOnly cannot contain piezoelectric modules or electric boundary conditions")
        if elastic_only:
            if not self.auxiliary_geometries:
                raise ValueError("elastic_only requires explicitly authored NonMagneticSolid geometry")
            solid_object_ids = {
                self.auxiliary_geometry_object_ids.get(name, name)
                for name, role in self.auxiliary_geometry_roles.items()
                if role == "solid"
            }
            for module in self.elasticity_modules:
                if module.object_id not in solid_object_ids:
                    raise ValueError(
                        f"elastic_only elasticity module {module.id!r} must target a NonMagneticSolid object "
                        f"(got {module.object_id!r})"
                    )
            if self.energy:
                raise ValueError(
                    "elastic_only cannot contain magnetic energy terms (Exchange, Demag, Zeeman, DMI, Anisotropy, Oersted, ThermalNoise)"
                )
            if (
                self.field_drives
                or self.mask_field_drives
                or self.solved_antenna_drives
                or self.current_modules
                or self.antenna_port_modes
                or self.antenna_field_solve_stages
                or self.antenna_target_projections
                or self.antenna_spectrum_requests
                or self.excitation_analysis is not None
            ):
                raise ValueError("elastic_only cannot contain magnetic field drives, antenna sources, or excitation analysis")
            if (
                self.spin_torque is not None
                or self.spin_torques
                or self.spin_transports
                or self.magnetization_constraints
                or self.couplings
                or self.magnetoelastic_modules
                or self.magnetostriction_laws
                or self.temperature is not None
            ):
                raise ValueError(
                    "elastic_only cannot contain MagnetoelasticCoupling, magnetic torques, spin transport, couplings, or magnetic temperature"
                )
            if not isinstance(self.study, (TimeEvolution, Relaxation, Eigenmodes, FrequencyResponse)):
                raise ValueError(
                    f"elastic_only does not support study kind {type(self.study).__name__!r}"
                )
            if isinstance(self.study, (TimeEvolution, Relaxation)) and self.study.mechanics == "none":
                raise ValueError("elastic_only stage has no active degrees of freedom with mechanics='none'")
            if isinstance(self.study, TimeEvolution):
                if self.study.mechanics is None:
                    raise ValueError(
                        "elastic_only TimeEvolution requires mechanics ('elastodynamics' or 'quasistatic')"
                    )
                if self.study.mechanics == "prescribed_strain" or isinstance(
                    self.study.mechanics, PrescribedStrain
                ):
                    raise ValueError(
                        "elastic_only TimeEvolution forbids prescribed_strain mechanics"
                    )
            if isinstance(self.study, Relaxation):
                if self.study.mechanics == "prescribed_strain" or isinstance(
                    self.study.mechanics, PrescribedStrain
                ):
                    raise ValueError(
                        "elastic_only Relaxation forbids prescribed_strain mechanics"
                    )
            if isinstance(self.study, Eigenmodes):
                if self.study.include_demag:
                    raise ValueError("elastic_only Eigenmodes cannot enable include_demag=True")
                if not self.study.include_mechanics:
                    raise ValueError("elastic_only Eigenmodes requires include_mechanics=True")
                if self.study.bias_field_sweep is not None:
                    raise ValueError("elastic_only Eigenmodes cannot use bias_field_sweep")
            if isinstance(self.study, FrequencyResponse):
                if self.study.include_demag:
                    raise ValueError("elastic_only FrequencyResponse cannot enable include_demag=True")
                if not self.study.include_mechanics:
                    raise ValueError("elastic_only FrequencyResponse requires include_mechanics=True")
                if any(abs(v) > 0.0 for v in self.study.excitation_field_au_per_m):
                    raise ValueError(
                        "elastic_only FrequencyResponse cannot specify non-zero magnetic excitation_field_au_per_m"
                    )
            _ELASTIC_ONLY_FIELDS = {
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
            _ELASTIC_ONLY_SCALARS = {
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
            _ELASTIC_ONLY_RESPONSE_OBS = {
                "u_complex",
                "strain_complex",
                "stress_complex",
                "absorbed_power_density",
                "response_amplitude",
                "response_phase",
            }
            _ELASTIC_ONLY_MODE_FIELDS = {"mode", "eigenmode", "u", "u_dot", "eps", "sigma", "phi_e"}
            for out in getattr(self.study, "outputs", ()):
                if isinstance(out, SaveField):
                    if out.field not in _ELASTIC_ONLY_FIELDS:
                        raise ValueError(
                            f"elastic_only forbids magnetic field output {out.field!r}; "
                            f"allowed pure-mechanical fields: {sorted(_ELASTIC_ONLY_FIELDS)}"
                        )
                elif isinstance(out, Snapshot):
                    if out.field not in _ELASTIC_ONLY_FIELDS:
                        raise ValueError(
                            f"elastic_only forbids magnetic snapshot output {out.field!r}; "
                            f"allowed pure-mechanical fields: {sorted(_ELASTIC_ONLY_FIELDS)}"
                        )
                elif isinstance(out, SaveQuantity):
                    if out.quantity_id not in (_ELASTIC_ONLY_FIELDS | _ELASTIC_ONLY_SCALARS):
                        raise ValueError(
                            f"elastic_only forbids magnetic SaveQuantity output {out.quantity_id!r}"
                        )
                elif isinstance(out, SaveScalar):
                    if out.scalar not in _ELASTIC_ONLY_SCALARS:
                        raise ValueError(
                            f"elastic_only forbids magnetic scalar output {out.scalar!r}; "
                            f"allowed pure-mechanical scalars: {sorted(_ELASTIC_ONLY_SCALARS)}"
                        )
                elif isinstance(out, SaveResponse):
                    if out.observable not in _ELASTIC_ONLY_RESPONSE_OBS:
                        raise ValueError(
                            f"elastic_only forbids magnetic response observable {out.observable!r}; "
                            f"allowed pure-mechanical observables: {sorted(_ELASTIC_ONLY_RESPONSE_OBS)}"
                        )
                elif isinstance(out, SaveMode):
                    if out.field not in _ELASTIC_ONLY_MODE_FIELDS:
                        raise ValueError(
                            f"elastic_only forbids magnetic eigenmode field {out.field!r}"
                        )
            table_autosave = getattr(self.study, "_table_autosave", None)
            if table_autosave is not None:
                for q in (*(table_autosave.quantities or ()), *table_autosave.extra_quantities):
                    if q not in _ELASTIC_ONLY_SCALARS:
                        raise ValueError(
                            f"elastic_only forbids magnetic table_autosave quantity {q!r}"
                        )
            stage_autosave = getattr(self.study, "_stage_autosave", None) or getattr(
                self.study, "stage_autosave", None
            )
            if stage_autosave is not None:
                if getattr(stage_autosave, "table", None) is not None:
                    tbl = stage_autosave.table
                    for q in (*(tbl.quantities or ()), *getattr(tbl, "extra_quantities", ())):
                        if q not in _ELASTIC_ONLY_SCALARS:
                            raise ValueError(
                                f"elastic_only forbids magnetic stage_autosave.table quantity {q!r}"
                            )
                for fld in getattr(stage_autosave, "fields", ()):
                    if fld.quantity not in _ELASTIC_ONLY_FIELDS:
                        raise ValueError(
                            f"elastic_only forbids magnetic stage_autosave field {fld.quantity!r}"
                        )
        if not (field_only or antenna_study or elastic_only) and not self.energy and not any(
            _material_has_anisotropy(magnet.material) for magnet in self.magnets
        ):
            raise IncompletePhysicsError(
                "Problem requires at least one interaction or material anisotropy"
            )

        migrated_magnets, migrated_energy = _migrate_legacy_anisotropy_energy_terms(
            self.magnets,
            self.energy,
        )
        object.__setattr__(self, "magnets", migrated_magnets)
        object.__setattr__(self, "energy", migrated_energy)

        normalized_current_modules, normalized_field_drives = (
            _migrate_legacy_prescribed_field_sources(
                self.current_modules,
                self.field_drives,
            )
        )
        object.__setattr__(self, "current_modules", normalized_current_modules)
        object.__setattr__(self, "field_drives", normalized_field_drives)

        normalized_study = self._normalize_study()
        object.__setattr__(self, "study", normalized_study)
        normalized_spin_torques = _normalize_spin_torque_modules(
            self.spin_torque,
            self.spin_torques,
        )
        object.__setattr__(self, "spin_torque", None)
        object.__setattr__(self, "spin_torques", normalized_spin_torques)
        activation = {}
        for module_id, enabled in self.spin_torque_activation.items():
            normalized_id = require_non_empty(str(module_id), "spin_torque_activation.module_id")
            if not isinstance(enabled, bool):
                raise TypeError("spin_torque_activation values must be bool")
            activation[normalized_id] = enabled
        torque_ids = {
            str(payload.get("id") or payload.get("name"))
            for payload in (module.to_ir_module() for module in normalized_spin_torques)
        }
        unknown_activation = sorted(set(activation) - torque_ids)
        if unknown_activation:
            raise ValueError(
                "spin_torque_activation references unknown module id(s): "
                + ", ".join(unknown_activation)
            )
        object.__setattr__(self, "spin_torque_activation", activation)
        ensure_unique_names(
            (
                module.name
                for module in normalized_spin_torques
                if isinstance(module, (PrescribedSpinOrbitTorque, SpinOrbitTorque))
            ),
            "prescribed SOT ids",
        )

        # C-7: Fail-closed on active non-zero STT/SOT or spin/current transport
        # attached to an Eigenmodes study until non-Hermitian current-driven
        # linearization around m0(J) is implemented.
        if isinstance(normalized_study, Eigenmodes):
            if self.spin_transports:
                raise ValueError(
                    "Eigenmodes does not support spin_transports (spin-drift-diffusion "
                    "torques are not yet linearized in eigsolve)"
                )
            if any(isinstance(module, CurrentTransport) for module in self.current_modules):
                raise ValueError(
                    "Eigenmodes does not support CurrentTransport drives "
                    "(current-driven STT/SOT linearization is not yet implemented)"
                )
            for module in normalized_spin_torques:
                payload = module.to_ir_module()
                module_id = payload.get("id") or payload.get("name")
                if isinstance(module_id, str) and activation.get(module_id) is False:
                    continue
                if isinstance(module, (SlonczewskiSTT, ZhangLiSTT)):
                    has_nonzero_j = (
                        module.current_source is not None
                        or (
                            module.current_density is not None
                            and any(abs(float(c)) > 0.0 for c in module.current_density)
                        )
                    )
                    if has_nonzero_j:
                        raise ValueError(
                            "Eigenmodes does not yet support active non-zero STT "
                            f"({type(module).__name__}); set current_density=(0, 0, 0) "
                            "or disable the torque module"
                        )
                elif isinstance(module, (PrescribedSpinOrbitTorque, SpinOrbitTorque)):
                    canonical = (
                        module._canonical
                        if isinstance(module, SpinOrbitTorque)
                        else module
                    )
                    has_efficiency = (
                        abs(float(canonical.xi_dl)) > 0.0
                        or abs(float(canonical.xi_fl)) > 0.0
                    )
                    drive = canonical.drive
                    if drive is not None:
                        if isinstance(drive, SignedScalarDrive):
                            drive_nonzero = abs(float(drive.current_density_Apm2)) > 0.0
                        else:
                            drive_nonzero = True
                    else:
                        drive_nonzero = True
                    if has_efficiency and drive_nonzero:
                        raise ValueError(
                            "Eigenmodes does not yet support active non-zero SOT "
                            f"({canonical.name!r}); set J=0 or disable the torque module"
                        )
                else:
                    raise ValueError(
                        "Eigenmodes does not yet support active spin-torque module "
                        f"{type(module).__name__}"
                    )

        if self.temperature is not None and self.temperature < 0.0:
            raise ValueError("temperature must be >= 0")

        # Validate ThermalNoise ↔ temperature consistency (F01)
        thermal_terms = [t for t in self.energy if isinstance(t, ThermalNoise)]
        if len(thermal_terms) > 1:
            raise ValueError(
                "at most one ThermalNoise energy term is allowed"
            )
        if thermal_terms and self.temperature is not None:
            tn = thermal_terms[0]
            if abs(tn.temperature - self.temperature) > 1e-6:
                raise ValueError(
                    f"ThermalNoise.temperature ({tn.temperature} K) conflicts with "
                    f"Problem.temperature ({self.temperature} K); use one or the other, "
                    f"or ensure they match"
                )

        ensure_unique_names((magnet.name for magnet in self.magnets), "magnet names")
        explicit_object_ids = [
            magnet.object_id for magnet in self.magnets if magnet.object_id is not None
        ]
        ensure_unique_names(explicit_object_ids, "magnet object_ids")
        ensure_unique_names(
            [
                *(magnet.object_id if magnet.object_id is not None else magnet.name
                  for magnet in self.magnets),
                *(self.auxiliary_geometry_object_ids.get(name, name)
                  for name in self.auxiliary_geometry_roles),
            ],
            "object_ids",
        )
        magnetic_object_ids = {
            magnet.object_id if magnet.object_id is not None else magnet.name
            for magnet in self.magnets
        }
        for term in self.energy:
            if not isinstance(term, RotatedInterfacialDMI) or term.object_ids is None:
                continue
            unknown_dmi_object_ids = sorted(set(term.object_ids) - magnetic_object_ids)
            if unknown_dmi_object_ids:
                raise ValueError(
                    "rotated_interfacial_dmi references unknown magnetic object_id(s): "
                    + ", ".join(unknown_dmi_object_ids)
                )
        self._validate_magnetization_constraints()
        ensure_unique_names(
            (module.name for module in self.current_modules), "current module names"
        )
        ensure_unique_names((drive.id for drive in self.field_drives), "field drive ids")
        ensure_unique_names((drive.name for drive in self.field_drives), "field drive names")
        if any(not isinstance(drive, RegionalFieldDrive) for drive in self.field_drives):
            raise TypeError("Problem.field_drives must contain RegionalFieldDrive objects")
        if any(not isinstance(drive, MaskAntenna) for drive in self.mask_field_drives):
            raise TypeError("Problem.mask_field_drives must contain MaskAntenna objects")
        ensure_unique_names(
            [drive.id for drive in self.field_drives]
            + [drive.id for drive in self.mask_field_drives],
            "field drive ids",
        )
        for name, values, expected in (
            ("antenna_port_modes", self.antenna_port_modes, AntennaPortMode),
            ("antenna_field_solve_stages", self.antenna_field_solve_stages, AntennaFieldSolveStage),
            ("antenna_target_projections", self.antenna_target_projections, AntennaTargetProjection),
            ("solved_antenna_drives", self.solved_antenna_drives, SolvedAntennaDrive),
            ("antenna_spectrum_requests", self.antenna_spectrum_requests, AntennaSpectrumRequest),
        ):
            if any(not isinstance(value, expected) for value in values):
                raise TypeError(f"Problem.{name} must contain {expected.__name__} objects")
            ensure_unique_names((value.id for value in values), f"{name} ids")
        known_object_ids = {
            *(magnet.object_id if magnet.object_id is not None else magnet.name for magnet in self.magnets),
            *(self.auxiliary_geometry_object_ids.get(name, name) for name in self.auxiliary_geometry_roles),
        }
        if any(not isinstance(module, ObjectElasticityModule) for module in self.elasticity_modules):
            raise TypeError("Problem.elasticity_modules must contain ObjectElasticityModule objects")
        ensure_unique_names((module.id for module in self.elasticity_modules), "elasticity_modules ids")
        ensure_unique_names(
            (module.object_id for module in self.elasticity_modules),
            "elasticity_modules object_ids",
        )
        for module in self.elasticity_modules:
            if module.object_id not in known_object_ids:
                raise ValueError(
                    f"elasticity module {module.id!r} references unknown object_id {module.object_id!r}"
                )
        if any(not isinstance(module, ObjectMagnetoelasticModule) for module in self.magnetoelastic_modules):
            raise TypeError(
                "Problem.magnetoelastic_modules must contain ObjectMagnetoelasticModule objects"
            )
        ensure_unique_names(
            (module.id for module in self.magnetoelastic_modules),
            "magnetoelastic_modules ids",
        )
        ensure_unique_names(
            (module.object_id for module in self.magnetoelastic_modules),
            "magnetoelastic_modules object_ids",
        )
        for module in self.magnetoelastic_modules:
            if module.object_id not in known_object_ids:
                raise ValueError(
                    f"magnetoelastic module {module.id!r} references unknown object_id {module.object_id!r}"
                )
            if module.object_id not in magnetic_object_ids:
                raise ValueError(
                    f"magnetoelastic module {module.id!r} targets non-magnetic object {module.object_id!r}; "
                    "magnetoelastic coupling requires a ferromagnetic object"
                )
        elasticity_object_ids = {module.object_id for module in self.elasticity_modules}
        if any(not isinstance(module, ObjectPiezoelectricModule) for module in self.piezoelectric_modules):
            raise TypeError(
                "Problem.piezoelectric_modules must contain ObjectPiezoelectricModule objects"
            )
        ensure_unique_names(
            (module.id for module in self.piezoelectric_modules),
            "piezoelectric_modules ids",
        )
        ensure_unique_names(
            (module.object_id for module in self.piezoelectric_modules),
            "piezoelectric_modules object_ids",
        )
        for module in self.piezoelectric_modules:
            if module.object_id not in known_object_ids:
                raise ValueError(
                    f"piezoelectric module {module.id!r} references unknown object_id {module.object_id!r}"
                )
            if module.object_id not in elasticity_object_ids:
                raise ValueError(
                    f"piezoelectric_requires_object_elasticity: piezoelectric module {module.id!r} "
                    f"targets object_id {module.object_id!r} which has no Elasticity module"
                )
        if any(not isinstance(bc, ElectricBoundary) for bc in self.electric_bcs):
            raise TypeError("Problem.electric_bcs must contain ElectricBoundary objects")
        if self.electric_bcs and not self.piezoelectric_modules:
            raise ValueError(
                "electric_bc_requires_piezoelectric_module: electric_bcs requires at least one piezoelectric module"
            )
        ensure_unique_names(
            (bc.electrode_id for bc in self.electric_bcs if bc.electrode_id is not None),
            "electric_bcs electrode_ids",
        )
        ensure_unique_names(
            (bc.drive_id for bc in self.electric_bcs if bc.drive_id is not None),
            "electric_bcs drive_ids",
        )
        for bc in self.electric_bcs:
            if bc.object_id is not None and bc.object_id not in known_object_ids:
                raise ValueError(
                    f"electric boundary {bc.drive_id or bc.kind!r} references unknown object_id {bc.object_id!r}"
                )
        if any(
            not isinstance(drive, (IdtSurfaceTraction, PicosecondLaserStrain, HarmonicSurfaceTraction))
            for drive in self.acoustic_drives
        ):
            raise TypeError("Problem.acoustic_drives must contain canonical AcousticDrive objects")
        ensure_unique_names((drive.drive_id for drive in self.acoustic_drives), "acoustic_drives drive_ids")
        for drive in self.acoustic_drives:
            if drive.object_id not in known_object_ids:
                raise ValueError(
                    f"acoustic drive {drive.drive_id!r} references unknown object_id {drive.object_id!r}"
                )
        if any(not isinstance(iface, SchoenbergInterface) for iface in self.mechanical_interfaces):
            raise TypeError(
                "Problem.mechanical_interfaces must contain SchoenbergInterface objects"
            )
        ensure_unique_names(
            (iface.id for iface in self.mechanical_interfaces),
            "mechanical_interfaces ids",
        )
        elasticity_object_ids = {module.object_id for module in self.elasticity_modules}
        seen_interface_pairs: set[tuple[str, str]] = set()
        for iface in self.mechanical_interfaces:
            for endpoint_name, oid in (("object_a", iface.object_a), ("object_b", iface.object_b)):
                if oid not in known_object_ids:
                    raise ValueError(
                        f"mechanical_interface {iface.id!r} {endpoint_name} references unknown object_id {oid!r}"
                    )
                if elasticity_object_ids and oid not in elasticity_object_ids:
                    raise ValueError(
                        f"mechanical_interface {iface.id!r} {endpoint_name} references object {oid!r} without an elasticity module"
                    )
            pair = (iface.object_a, iface.object_b) if iface.object_a <= iface.object_b else (iface.object_b, iface.object_a)
            if pair in seen_interface_pairs:
                raise ValueError(
                    f"duplicate mechanical_interface pair ({pair[0]!r}, {pair[1]!r}) for interface {iface.id!r}"
                )
            seen_interface_pairs.add(pair)
        if self.equilibrium_mechanical_state is not None and not isinstance(
            self.equilibrium_mechanical_state, EquilibriumMechanicalState
        ):
            raise TypeError(
                "Problem.equilibrium_mechanical_state must be an EquilibriumMechanicalState or None"
            )
        magnet_by_object_id = {
            magnet.object_id: magnet
            for magnet in self.magnets
            if magnet.object_id is not None
        }
        magnet_by_name = {magnet.name: magnet for magnet in self.magnets}

        def _resolve_magnet_owner_key(owner: str) -> str:
            owner_magnet = magnet_by_object_id.get(owner)
            if owner_magnet is None:
                owner_magnet = magnet_by_name.get(owner)
            if owner_magnet is None:
                return owner
            return (
                owner_magnet.object_id
                if owner_magnet.object_id is not None
                else owner_magnet.name
            )

        magnetic_object_ids = {magnet.name for magnet in self.magnets}
        region_ids = {
            (_resolve_magnet_owner_key(region.owner_object), region.region_id)
            for region in self._collect_object_regions()
        }
        geometry_ids = {
            getattr(geometry, "geometry_name", "") for geometry in self._collect_geometries()
        }
        magnet_aliases = magnetic_object_ids | {
            magnet.object_id for magnet in self.magnets if magnet.object_id is not None
        }
        for antenna in self.mask_field_drives:
            target = antenna.target
            if target.kind == "object" and target.object_id not in magnet_aliases:
                raise ValueError(
                    f"mask_target_unknown: antenna {antenna.id!r} target "
                    f"{target.object_id!r} is not a magnet"
                )
            if target.kind == "region" and (
                _resolve_magnet_owner_key(target.object_id),
                target.region_id,
            ) not in region_ids:
                raise ValueError(
                    f"mask_target_unknown: antenna {antenna.id!r} target region "
                    f"{target.object_id!r}/{target.region_id!r} does not exist"
                )
        for drive in self.field_drives:
            target = drive.target
            if target.kind in {"object", "region"} and target.object_id not in magnet_aliases:
                raise ValueError(
                    f"field drive {drive.id!r} target object {target.object_id!r} is not magnetic"
                )
            if target.kind == "region" and (
                _resolve_magnet_owner_key(target.object_id),
                target.region_id,
            ) not in region_ids:
                raise ValueError(
                    f"field drive {drive.id!r} target region {target.region_id!r} does not exist"
                )
            if isinstance(drive.spatial_profile, GeometryMaskFieldProfile):
                if drive.spatial_profile.object_id not in geometry_ids:
                    raise ValueError(
                        f"field drive {drive.id!r} geometry mask {drive.spatial_profile.object_id!r} does not exist"
                    )
        ensure_unique_names(
            (coupling.coupling_id for coupling in self.couplings), "coupling ids"
        )
        for attr, expected in (
            ("exchange_bias_interfaces", ExchangeBiasInterface),
            ("interfacial_anisotropies", InterfacialAnisotropy),
            ("tunnel_barriers", TunnelBarrierInterface),
            ("external_circuits", ExternalCircuit),
        ):
            seq = getattr(self, attr)
            if any(not isinstance(item, expected) for item in seq):
                raise TypeError(f"Problem.{attr} must contain {expected.__name__} objects")
            ensure_unique_names((item.id for item in seq), f"{attr} ids")
        for eb in self.exchange_bias_interfaces:
            if eb.target_object_id not in magnet_aliases:
                raise ValueError(
                    f"exchange_bias_interfaces entry {eb.id!r} targets unknown magnetic object {eb.target_object_id!r}"
                )
        for ipma in self.interfacial_anisotropies:
            if ipma.target_object_id not in magnet_aliases:
                raise ValueError(
                    f"interfacial_anisotropies entry {ipma.id!r} targets unknown magnetic object {ipma.target_object_id!r}"
                )
        barrier_ids = {barrier.id for barrier in self.tunnel_barriers}
        for circuit in self.external_circuits:
            resolved_bid = circuit.tunnel_barrier_id or (
                self.tunnel_barriers[0].id if len(self.tunnel_barriers) == 1 else None
            )
            if barrier_ids and resolved_bid is not None and resolved_bid not in barrier_ids:
                raise ValueError(
                    f"external_circuits entry {circuit.id!r} references unknown tunnel_barrier_id {resolved_bid!r}"
                )
        if any(not isinstance(monitor, PlanarMonitor) for monitor in self.monitors):
            raise TypeError("Problem.monitors must contain PlanarMonitor objects")
        ensure_unique_names((monitor.id for monitor in self.monitors), "planar monitor ids")
        ensure_unique_names(
            (monitor.name for monitor in self.monitors),
            "planar monitor names",
        )
        current_modules_by_name = _current_module_name_map(self.current_modules)
        ensure_unique_names((module.id for module in self.spin_transports), "spin transport ids")
        spin_transports_by_id = {module.id: module for module in self.spin_transports}
        for module in self.spin_transports:
            source_module = current_modules_by_name.get(module.current_source_id)
            if not isinstance(source_module, CurrentTransport):
                raise ValueError(
                    f"spin transport current_source_id={module.current_source_id!r} must reference a CurrentTransport"
                )
            if source_module.coupling == "bidirectional":
                if module.mode != "steady":
                    raise ValueError(
                        "bidirectional charge-spin transport currently requires mode='steady'"
                    )
                fem_m2 = (
                    module.solver.operator_version == _FEM_M2_OPERATOR_VERSION
                    or (
                        source_module.solver is not None
                        and source_module.solver.operator_version == _FEM_M2_OPERATOR_VERSION
                    )
                )
                if fem_m2:
                    if module.solver.operator_version != _FEM_M2_OPERATOR_VERSION:
                        raise ValueError(
                            "FEM bidirectional charge-spin transport requires spin "
                            f"operator_version='{_FEM_M2_OPERATOR_VERSION}'"
                        )
                    if (
                        source_module.solver is None
                        or source_module.solver.operator_version != _FEM_M2_OPERATOR_VERSION
                    ):
                        raise ValueError(
                            "FEM bidirectional charge-spin transport requires charge "
                            f"operator_version='{_FEM_M2_OPERATOR_VERSION}'"
                        )
                    if module.solver.reciprocal_nonlinear is not None:
                        raise ValueError(
                            "bounded FEM bidirectional charge-spin transport does not "
                            "accept reciprocal_nonlinear solver policy"
                        )
                else:
                    if module.solver.reciprocal_nonlinear is None:
                        raise ValueError(
                            "FDM bidirectional charge-spin transport requires "
                            "reciprocal_nonlinear solver policy"
                        )
                    if module.solver.operator_version != _FDM_M2_OPERATOR_VERSION:
                        raise ValueError(
                            "FDM bidirectional charge-spin transport requires "
                            f"operator_version='{_FDM_M2_OPERATOR_VERSION}'"
                        )
                    if (
                        source_module.solver is None
                        or source_module.solver.operator_version != _FDM_M2_OPERATOR_VERSION
                    ):
                        raise ValueError(
                            "FDM bidirectional charge-spin transport requires charge "
                            f"operator_version='{_FDM_M2_OPERATOR_VERSION}'"
                        )
            elif module.solver.reciprocal_nonlinear is not None:
                raise ValueError(
                    "reciprocal_nonlinear solver policy requires a bidirectional CurrentTransport source"
                )
        if self.excitation_analysis is not None:
            source_module = current_modules_by_name.get(self.excitation_analysis.source)
            if source_module is None:
                raise ValueError(
                    "excitation_analysis.source must reference one of Problem.current_modules"
                )
            if not isinstance(source_module, AntennaFieldSource):
                raise ValueError(
                    "excitation_analysis.source must reference an AntennaFieldSource"
                )
        for module in self.spin_torques:
            if isinstance(module, DriftDiffusionSpinTorque):
                if module.solve_id not in spin_transports_by_id:
                    raise ValueError(
                        f"drift-diffusion torque solve_id={module.solve_id!r} must reference Problem.spin_transports"
                    )
                continue
            current_source = getattr(module, "current_source", None)
            if current_source is None:
                continue
            source_module = current_modules_by_name.get(current_source)
            if source_module is None:
                raise ValueError(
                    f"spin torque current_source={current_source!r} must reference one of Problem.current_modules"
                )
            if not isinstance(source_module, CurrentTransport):
                raise ValueError(
                    f"spin torque current_source={current_source!r} must reference a CurrentTransport, got {_module_kind(source_module)}"
                )
        for term in self.energy:
            if not isinstance(term, OerstedField):
                continue
            source_module = current_modules_by_name.get(term.source)
            if source_module is None:
                raise ValueError(
                    f"OerstedField source={term.source!r} must reference one of Problem.current_modules"
                )
            if not isinstance(source_module, CurrentTransport):
                raise ValueError(
                    f"OerstedField source={term.source!r} must reference a CurrentTransport, got {_module_kind(source_module)}"
                )
        self._validate_material_consistency()
        self._validate_geometry_consistency()
        self._validate_region_consistency()

    def _validate_explicit_domain_marker_intent(self) -> None:
        workflow = self.runtime_metadata.get("mesh_workflow")
        if not isinstance(workflow, dict) or not workflow.get("domain_mesh_source"):
            return
        markers = workflow.get("domain_region_markers")
        if not isinstance(markers, list):
            raise ValueError("explicit domain mesh requires a domain_region_markers list")
        if not markers:
            if (not isinstance(self.study, (FieldOnly, AntennaFieldSolve)) or self.magnets or self.energy
                    or self.field_drives or self.solved_antenna_drives or self.spin_torque is not None
                    or self.spin_torques or self.spin_transports or self.magnetization_constraints):
                raise ValueError("empty domain region maps are only valid for nonmagnetic FieldOnly/AntennaFieldSolve observation")
            if workflow.get("domain_object_region_markers"):
                raise ValueError("an all-air observation domain cannot contain object-region markers")

    def to_ir(
        self,
        *,
        requested_backend: BackendTarget | None = None,
        execution_mode: ExecutionMode | None = None,
        execution_precision: ExecutionPrecision | None = None,
        script_source: str | None = None,
        source_root: str | Path | None = None,
        entrypoint_kind: str = "direct",
          asset_cache: dict[str, dict[str, Any] | None] | None = None,
          include_geometry_assets: bool = True,
          study_pipeline: dict[str, object] | None = None,
          runtime_device_override: str | None = None,
          _copy_cached_geometry_assets: bool = True,
          _accepted_preparation: dict[str, object] | None = None,
          _airbox_estimate_only: bool = False,
          _airbox_mesh_proposal: bool = False,
          _domain_mesh_build_only: bool = False,
          _realize_automatic_mesh_only: bool = False,
    ) -> dict[str, object]:
        if (
            isinstance(self.study, NonlinearDispersion) and self.study.waveguide is not None
        ) or (
            isinstance(self.study, FloquetStability) and self.study.orbit_method == "tw_bloch_s2"
        ):
            # The authored waveguide cross section is already the solver mesh.
            # Keep geometry/material identity in ProblemIR without generating a
            # separate full 3D tetrahedral mesh for this study.
            include_geometry_assets = False
        self._validate_explicit_domain_marker_intent()
        from fullmag.runtime.domain_mesh_source import accept_domain_mesh_source
        accept_domain_mesh_source(self)
        runtime = self.runtime.resolved(
            backend=requested_backend,
            mode=execution_mode,
            precision=execution_precision,
        )
        materials = self._collect_materials()
        regions = self._collect_regions()
        object_regions = self._collect_object_regions()
        geometries = [
            resolve_geometry_sources(geometry, source_root=source_root)
            for geometry in self._collect_geometries()
        ]
        discretization = self._resolve_discretization(runtime.backend_target)
        fem = discretization.fem if discretization is not None else None
        lagrange = fem is not None and fem.p2_formulation == "lagrange_consistent"
        newton = isinstance(self.study, Relaxation) and self.study.algorithm == "tangent_newton"
        direct = (
            isinstance(self.study, FrequencyResponse)
            and self.study.solver_policy is not None
            and self.study.solver_policy.method == "lagrange_direct_fp32"
        )
        if lagrange and isinstance(self.study, FrequencyResponse) and (
            self.study.equilibrium_source != "relax"
            or self.study.excitation_spatial_profile is not None
            or self.study.excitation_phase_rad != 0.0
            or self.study.damping_policy != "include"
            or not self.study.include_demag
        ):
            raise ValueError(
                "lagrange_consistent requires equilibrium_source='relax', a uniform RF "
                "drive at zero phase, damping and demagnetization"
            )
        # The workspace carries the staged Study until the Rust materializer
        # binds each physical stage. It is not itself a time integration.
        pipeline = study_pipeline if study_pipeline is not None else self.runtime_metadata.get("study_pipeline")
        carrier = (
            isinstance(self.study, TimeEvolution)
            and entrypoint_kind in ("flat_workspace", "flat_sequence")
            and "active_stage_id" not in self.runtime_metadata
            and isinstance(pipeline, Mapping) and bool(pipeline.get("nodes"))
        )
        if lagrange != (newton or direct) and not carrier:
            raise ValueError(
                "fem_p2_formulation('lagrange_consistent') requires tangent_newton relaxation "
                "or lagrange_direct_fp32 frequency response, and vice versa"
            )
        if (discretization is not None and discretization.fem is not None
                and (discretization.fem.magnetization_order is not None
                     or discretization.fem.geometry_order is not None)):
            magnetic_order = discretization.fem.magnetization_order
            profile = (
                _profile_execution_selectors(self.runtime_metadata, include_precision=True)
                if "execution_profile" in self.runtime_metadata else {}
            )
            backend = profile.get("backend", runtime.backend_target.value)
            device = profile.get("device", runtime.device_target.value)
            precision = profile.get("precision", runtime.execution_precision.value)
            if backend != "fem" or requested_backend not in (None, BackendTarget.FEM, BackendTarget.AUTO):
                name = "fem_magnetization_order" if magnetic_order is not None else "fem_geometry_order"
                raise ValueError(f"{name} requires an explicit FEM backend")
            if magnetic_order == 2 and (
                device != "cpu" or precision != "double"
                or runtime_device_override not in (None, "cpu")
                or execution_precision not in (None, ExecutionPrecision.DOUBLE)
            ):
                raise ValueError("fem_magnetization_order(2) requires explicit FEM CPU double precision")
        if runtime.backend_target in {BackendTarget.FDM, BackendTarget.HYBRID} or (
            runtime.backend_target == BackendTarget.AUTO
            and discretization is not None and discretization.fdm is not None and discretization.fem is None
        ):
            from fullmag.model.geometry import contains_woodpile
            if any(contains_woodpile(geometry) for geometry in geometries):
                raise ValueError("Woodpile requires FEM and cannot be voxelized for FDM")
        if discretization is not None and discretization.fem is not None and discretization.fem.gpu_bb_preconditioner is not None:
            effective_device_is_gpu = (
                runtime_device_override == "gpu"
                if runtime_device_override is not None
                else runtime.device_target is DeviceTarget.GPU
            )
            hysteresis_uses_pgbb = False
            if isinstance(self.study, Hysteresis) and self.study.settle_pipeline is not None:
                pipeline_ir = self.study.settle_pipeline.to_ir()
                if pipeline_ir.get("kind") == "sequence":
                    steps = pipeline_ir.get("steps") or ()
                    hysteresis_uses_pgbb = any(
                        isinstance(step, dict) and step.get("method") == "projected_gradient_bb"
                        for step in steps
                    )
                elif pipeline_ir.get("kind") == "tree":
                    default_step = pipeline_ir.get("default")
                    branches = pipeline_ir.get("branches") or ()
                    hysteresis_uses_pgbb = (
                        isinstance(default_step, dict) and default_step.get("method") == "projected_gradient_bb"
                    ) or any(
                        isinstance(branch, dict)
                        and isinstance(branch.get("run"), dict)
                        and branch["run"].get("method") == "projected_gradient_bb"
                        for branch in branches
                    )
            if (runtime.backend_target is not BackendTarget.FEM
                    or not effective_device_is_gpu
                    or not (
                        isinstance(self.study, Relaxation) and self.study.algorithm == "projected_gradient_bb"
                        or hysteresis_uses_pgbb
                        or isinstance(self.study, TimeEvolution)
                        and entrypoint_kind == "flat_workspace"
                        and "active_stage_id" not in self.runtime_metadata
                        and is_gpu_bb_only_pipeline(study_pipeline if study_pipeline is not None else self.runtime_metadata.get("study_pipeline"))
                    )):
                raise ValueError("gpu_bb_preconditioner requires explicit FEM GPU projected_gradient_bb relaxation")
        pbc_ir = _pbc_to_ir(self.pbc)
        if (
            runtime.backend_target == BackendTarget.FDM
            and pbc_ir is not None
            and pbc_ir.get("demag") == "periodic_airbox_k0"
        ):
            raise ValueError(
                "pbc.demag='periodic_airbox_k0' is FEM-only; FDM supports "
                "'open' and 'truncated_images' demag policies"
            )
        source_hash = sha256(script_source.encode("utf-8")).hexdigest() if script_source else None
        effective_asset_cache = asset_cache if asset_cache is not None else self.geometry_asset_cache
        runtime_metadata = dict(self.runtime_metadata)
        runtime_metadata["runtime_selection"] = runtime.to_runtime_metadata()
        if _accepted_preparation is not None:
            if not include_geometry_assets:
                raise ValueError("accepted preparation requires geometry materialization")
            if not isinstance(_accepted_preparation, dict):
                raise ValueError("accepted preparation requires a bound ProblemIR")
            problem_meta = _accepted_preparation.get("problem_meta")
            metadata = problem_meta.get("runtime_metadata") if isinstance(problem_meta, dict) else None
            if not isinstance(metadata, dict):
                raise ValueError("accepted preparation requires bound runtime metadata")
            selection = metadata.get("runtime_selection")
            materialization = metadata.get("execution_materialization")
            if not isinstance(selection, dict) or not isinstance(materialization, dict):
                raise ValueError("accepted preparation requires the canonical bound execution handoff")
            requested = materialization.get("requested")
            if not isinstance(requested, dict) or materialization.get("schema_version") != "execution_request.v1":
                raise ValueError("accepted preparation requires materialized execution_request.v1")
            if (requested.get("backend") != runtime.backend_target.value
                    or requested.get("precision") != runtime.execution_precision.value
                    or requested.get("mode") != runtime.execution_mode.value
                    or requested.get("device") != selection.get("device")
                    or selection.get("backend") != requested.get("backend")
                    or selection.get("execution_precision") != requested.get("precision")
                    or selection.get("execution_mode") != requested.get("mode")
                    or not isinstance(metadata.get("compute_resources"), dict)):
                raise ValueError("accepted preparation execution differs from the bound request")
            for key in ("runtime_selection", "compute_resources", "execution_materialization"):
                runtime_metadata[key] = copy.deepcopy(metadata[key])
            runtime_metadata.pop("execution_profile", None)
            runtime_metadata.pop("execution_layers", None)
        if isinstance(self.study, Eigenmodes) and self.study.solver_policy is not None:
            runtime_metadata["modal_solver_policy"] = self.study.solver_policy.to_ir()
        if isinstance(self.study, Eigenmodes) and self.study.equilibrium_acceptance == "force":
            runtime_metadata["modal_equilibrium_acceptance"] = "force"
        if isinstance(self.study, TimeEvolution):
            mech_policy: dict[str, object] = {}
            if self.study.mechanical_scheme != "auto":
                mech_policy["mechanical_scheme"] = self.study.mechanical_scheme
            if self.study.mechanical_solver != "auto":
                mech_policy["mechanical_solver"] = self.study.mechanical_solver
            if self.study.kinematics is not None:
                mech_policy["kinematics"] = self.study.kinematics
            if self.study.newton_max_iterations is not None:
                mech_policy["newton_max_iterations"] = self.study.newton_max_iterations
            if self.study.newton_rtol is not None:
                mech_policy["newton_rtol"] = self.study.newton_rtol
            if self.study.newton_atol is not None:
                mech_policy["newton_atol"] = self.study.newton_atol
            if self.study.load_steps is not None:
                mech_policy["load_steps"] = self.study.load_steps
            if self.study.mechanical_layout is not None:
                mech_policy["mechanical_layout"] = self.study.mechanical_layout
            if self.study.rho_inf is not None:
                mech_policy["rho_inf"] = self.study.rho_inf
            if mech_policy:
                runtime_metadata["mechanical_policy"] = mech_policy
        elif isinstance(self.study, Relaxation):
            mech_policy = {}
            if self.study.mechanical_solver != "auto":
                mech_policy["mechanical_solver"] = self.study.mechanical_solver
            if self.study.kinematics is not None:
                mech_policy["kinematics"] = self.study.kinematics
            if self.study.newton_max_iterations is not None:
                mech_policy["newton_max_iterations"] = self.study.newton_max_iterations
            if self.study.newton_rtol is not None:
                mech_policy["newton_rtol"] = self.study.newton_rtol
            if self.study.newton_atol is not None:
                mech_policy["newton_atol"] = self.study.newton_atol
            if self.study.load_steps is not None:
                mech_policy["load_steps"] = self.study.load_steps
            if self.study.mechanical_layout is not None:
                mech_policy["mechanical_layout"] = self.study.mechanical_layout
            if mech_policy:
                runtime_metadata["mechanical_policy"] = mech_policy
        effective_study_pipeline = _normalize_study_pipeline_value(study_pipeline)
        if effective_study_pipeline is None:
            effective_study_pipeline = _normalize_study_pipeline_value(
                runtime_metadata.get("study_pipeline")
            )
        if effective_study_pipeline is not None:
            runtime_metadata["study_pipeline"] = copy.deepcopy(effective_study_pipeline)
        if self.discretization is not None and discretization is not self.discretization:
            runtime_metadata["derived_discretization"] = {
                "policy": "fem_from_fdm_cell",
                "fem": discretization.fem.to_ir() if discretization.fem else None,
            }
        mesh_workflow = runtime_metadata.get("mesh_workflow")
        if not isinstance(mesh_workflow, dict):
            mesh_workflow = None
        authored_runtime_selection = runtime_metadata["runtime_selection"]
        if runtime_device_override in {"cpu", "gpu"}:
            authored_runtime_selection = {
                **authored_runtime_selection,
                "device": runtime_device_override,
            }
        from fullmag.meshing._gmsh_swept import _disconnected_mixed_p1_pair

        mixed_v2_candidate = _disconnected_mixed_p1_pair(geometries) is not None
        _validate_authored_mixed_p1_scope(
            runtime_selection=authored_runtime_selection,
            mesh_workflow=mesh_workflow,
            materials=materials,
            energy_terms=self.energy,
            mixed_v2_candidate=mixed_v2_candidate,
        )
        study_universe = (
            runtime_metadata.get("study_universe")
            if isinstance(runtime_metadata.get("study_universe"), dict)
            else None
        )
        domain_frame = build_domain_frame(
            geometries=list(geometries),
            source_root=source_root,
            study_universe=study_universe,
        )
        if domain_frame is not None:
            runtime_metadata["domain_frame"] = domain_frame
        builder_manifest = build_problem_builder_manifest(
            self,
            runtime=runtime,
            entrypoint_kind=entrypoint_kind,
            source_root=source_root,
            mesh_workflow=mesh_workflow,
            study_pipeline=effective_study_pipeline,
        )
        runtime_metadata["model_builder"] = builder_manifest
        runtime_metadata["script_sync"] = build_script_sync_manifest(
            entrypoint_kind=entrypoint_kind,
            editable_scopes=builder_manifest.get("editable_scopes", []),
            study_pipeline=effective_study_pipeline,
        )
        from fullmag.runtime.antenna_source_preparation import resolve_source_preparations
        source_preparations = resolve_source_preparations(self, source_root=source_root,
            mesh_workflow=mesh_workflow, runtime=runtime, discretization=discretization)
        geometry_mesh_workflow = mesh_workflow
        if source_preparations and mesh_workflow and mesh_workflow.get("domain_mesh_source"):
            # Resolve the independently authored observation input against the
            # same captured script root; the process cwd is not input authority.
            geometry_mesh_workflow = copy.deepcopy(mesh_workflow)
            target_source = Path(mesh_workflow["domain_mesh_source"]).expanduser()
            if not target_source.is_absolute():
                target_source = Path(source_root or Path.cwd()) / target_source
            geometry_mesh_workflow["domain_mesh_source"] = str(target_source)
        geometry_assets = None
        automatic_mesh = (mesh_workflow or {}).get("automatic")
        automatic_inputs = None
        if automatic_mesh:
            if runtime.backend_target in {BackendTarget.FDM, BackendTarget.HYBRID} or (
                runtime.backend_target == BackendTarget.AUTO
                and (discretization is None or discretization.fdm is not None)
            ):
                raise ValueError("automatic mesh preparation requires the FEM backend")
            if pbc_ir is not None and "periodic" in pbc_ir.get("axes", ()):
                raise ValueError("automatic FEM mesh is currently qualified for isolated open geometries")
            demag = next((term for term in self.energy if isinstance(term, Demag)), None)
            mode = demag.to_ir()["realization"] if demag is not None else None
            if mode not in {None, "auto", "poisson_robin", "poisson_dirichlet"}:
                raise ValueError("automatic mesh preparation supports isolated Poisson demag or exchange only")
            if automatic_mesh.get("airbox") is not None:
                if mode is None:
                    raise ValueError("study.airbox.auto requires enabled Poisson demagnetization")
                policy = self.air_box_policy
                if policy is not None and (
                    policy.shape not in {None, "bbox"}
                    or (mode != "poisson_dirichlet" and (
                        policy.robin_beta_mode not in {None, "dipole"}
                        or policy.robin_beta_factor not in {None, 2.0}
                    ))
                ):
                    raise ValueError("study.airbox.auto requires a rectangular domain with dipole Robin or Dirichlet")
            if include_geometry_assets:
                from fullmag.meshing._automatic_mesh import ALGORITHM
                from fullmag.model.domain_frame import geometry_bounds

                automatic_inputs = {
                    "algorithm": ALGORITHM,
                    "boundary": ("dirichlet" if mode == "poisson_dirichlet" else "robin" if mode else None),
                    "textures": {
                        magnet.geometry.geometry_name: {
                            "spec": magnet.to_ir()["initial_magnetization"],
                            "transform": _object_transform_for_magnet_geometry(magnet.geometry),
                            "bounds": geometry_bounds(magnet.geometry, source_root=source_root),
                        }
                        for magnet in self.magnets
                    },
                }
        if include_geometry_assets:
            from ..meshing._cad_entities import requires_cad

            if requires_cad(geometry_mesh_workflow):
                # Scene material references are shared across objects. The DSL
                # also creates per-magnet material names for solver parameters.
                from ..runtime.material_assets import canonical_material_assets

                object_ids = self._geometry_object_ids()
                assets = runtime_metadata.get("material_assets")
                assignments = canonical_material_assets(assets)["assignments"] if assets is not None else {}
                geometry_mesh_workflow = {
                    **geometry_mesh_workflow,
                    "geometry_material_ids": {
                        object_ids[m.geometry.geometry_name]: assignments.get(
                            object_ids[m.geometry.geometry_name], m.material.name
                        )
                        for m in self.magnets
                    },
                }
            per_object_recipes = {
                magnet.geometry.geometry_name: magnet.mesh
                for magnet in self.magnets
                if isinstance(magnet.mesh, PerObjectMeshRecipe)
            }
            body_material_fields = {
                magnet.geometry.geometry_name: {
                    "Ms": float(magnet.material.Ms),
                    "Aex": float(magnet.material.A),
                    "alpha": float(magnet.material.alpha),
                    "Ku1": float(magnet.material.Ku1 or 0.0),
                    "anisotropy_axis": (
                        list(magnet.material.anisU)
                        if magnet.material.anisU is not None
                        and not isinstance(magnet.material.anisU, MaterialParameterField)
                        else [0.0, 0.0, 1.0]
                    ),
                }
                for magnet in self.magnets
            }
            owner_geometry_by_object_id = {
                magnet.object_id: magnet.geometry.geometry_name
                for magnet in self.magnets
                if magnet.object_id is not None
            }
            owner_geometry_by_name = {
                magnet.name: magnet.geometry.geometry_name for magnet in self.magnets
            }
            object_region_mesh_specs = []
            for region in object_regions:
                payload = region.to_ir()
                owner_geometry_name = owner_geometry_by_object_id.get(
                    region.owner_object
                )
                if owner_geometry_name is None:
                    owner_geometry_name = owner_geometry_by_name.get(
                        region.owner_object,
                        "",
                    )
                payload["owner_geometry_name"] = owner_geometry_name
                object_region_mesh_specs.append(payload)
            spacer_kinds_by_pair, vcma_interface_hints = self._coaxial_spacer_metadata()
            realized_domain_sink: list[tuple[object, list[dict[str, object]], object | None]] | None = (
                [] if _domain_mesh_build_only else None
            )
            geometry_assets = build_geometry_assets_for_request(
                requested_backend=runtime.backend_target,
                geometries=geometries,
                discretization=discretization,
                source_root=source_root,
                study_universe=study_universe,
                mesh_workflow=geometry_mesh_workflow,
                per_object_recipes=per_object_recipes,
                object_regions=object_region_mesh_specs,
                geometry_object_ids=self._geometry_object_ids(),
                body_material_fields=body_material_fields,
                auxiliary_geometry_roles=dict(self.auxiliary_geometry_roles),
                spacer_kinds_by_pair=spacer_kinds_by_pair,
                vcma_interface_hints=vcma_interface_hints,
                asset_cache=None if _domain_mesh_build_only else effective_asset_cache,
                _copy_cached_assets=_copy_cached_geometry_assets,
                _include_domain_mesh_ir=not _domain_mesh_build_only,
                _realized_domain_mesh_sink=realized_domain_sink,
                _frozen_source_meshes={name: item["document"]["source_mesh"] for name, item in source_preparations.items()},
                _automatic_mesh_inputs=automatic_inputs,
                _periodic_boundary_conditions=pbc_ir,
                _airbox_estimate_only=_airbox_estimate_only,
                _airbox_mesh_proposal=_airbox_mesh_proposal,
                _iec_body_only=not any(isinstance(term, Demag) for term in self.energy),
                _realize_automatic_mesh_only=_realize_automatic_mesh_only,
            )
            if _airbox_estimate_only:
                if not isinstance(geometry_assets, dict) or not isinstance(
                    geometry_assets.get("airbox_estimate"), dict
                ):
                    raise ValueError("airbox estimate did not produce dimension bounds")
                return geometry_assets["airbox_estimate"]
            if _domain_mesh_build_only:
                if (
                    realized_domain_sink is None
                    or len(realized_domain_sink) != 1
                    or discretization is None
                    or discretization.fem is None
                ):
                    raise ValueError("shared-domain FEM mesh build did not produce a domain mesh")
                domain_mesh, region_markers, report_payload = realized_domain_sink[0]
                return {
                    "domain_mesh": domain_mesh,
                    "region_markers": region_markers,
                    "build_report": report_payload,
                    "hmax": float(discretization.fem.hmax),
                    "order": int(discretization.fem.order),
                    "geometry_order": discretization.fem.geometry_order,
                }
            if _realize_automatic_mesh_only:
                if not isinstance(geometry_assets, dict) or "automatic_mesh_bundle" not in geometry_assets:
                    raise ValueError("automatic FEM mesh build did not produce a domain mesh")
                return geometry_assets["automatic_mesh_bundle"]
            if automatic_inputs is not None and geometry_assets is not None:
                operations = geometry_assets["fem_domain_mesh_asset"]["build_report"]["operation_statuses"]
                report = next(operation["details"] for operation in operations
                              if operation["kind"] == "automatic_mesh")
                runtime_metadata["automatic_mesh_result"] = copy.deepcopy(report)
        magnets_ir = [magnet.to_ir() for magnet in self.magnets]
        fdm_hints = discretization.fdm if discretization is not None else None
        demag_strategy = (
            fdm_hints.demag.strategy
            if fdm_hints is not None and fdm_hints.demag is not None
            else "auto"
        )
        preserve_fdm_multilayer_presets = (
            runtime.backend_target == BackendTarget.FDM
            and (
                demag_strategy == "multilayer_convolution"
                or (len(self.magnets) > 1 and demag_strategy == "auto")
            )
        )
        magnets_ir = _materialize_preset_texture_initial_conditions(
            magnets_ir,
            self.magnets,
            geometry_assets,
            preserve_fdm_multilayer_presets=preserve_fdm_multilayer_presets,
        )

        spin_torque_payload: dict[str, object] = {}
        if self.spin_torques:
            spin_torque_payload["spin_torque_modules"] = _spin_torque_modules_ir(self)
        spin_torque_payload.update(_legacy_spin_torque_fields(self))

        physics_objects = [
            {
                "schema_version": "physics_object.v1",
                "object_id": self.auxiliary_geometry_object_ids.get(name, name),
                "name": self.auxiliary_geometry_names.get(name, name),
                "type": role,
                "geometry_id": name,
                "material_assignment_ids": [],
            }
            for name, role in self.auxiliary_geometry_roles.items()
        ]

        elasticity_by_object = {
            module.object_id: module.elasticity for module in self.elasticity_modules
        }
        elasticity_modules_ir = [module.to_ir() for module in self.elasticity_modules]
        magnetoelastic_modules_ir = [
            module.to_ir(elasticity=elasticity_by_object.get(module.object_id))
            for module in self.magnetoelastic_modules
        ]
        piezoelectric_modules_ir = [module.to_ir() for module in self.piezoelectric_modules]
        electric_bcs_ir = [bc.to_ir() for bc in self.electric_bcs]
        acoustic_drives_ir = [drive.to_ir() for drive in self.acoustic_drives]

        default_mtj_barrier_id = (
            self.tunnel_barriers[0].id if len(self.tunnel_barriers) == 1 else None
        )
        voronoi_fields_ir = self._collect_voronoi_fields()
        material_field_assets_ir = self._collect_material_field_assets()
        has_mtj_fields = bool(
            self.exchange_bias_interfaces
            or self.interfacial_anisotropies
            or self.tunnel_barriers
            or self.external_circuits
            or voronoi_fields_ir
            or isinstance(self.study, (IvSweep, BiasCurrentSweep, RfFrequencySweep))
            or (
                isinstance(self.study, Hysteresis)
                and (
                    self.study.record_electrical
                    or self.study.per_layer_magnetization
                    or self.study.dc_bias_current != 0.0
                    or self.study.circuit_id is not None
                )
            )
        )
        result = {
            "ir_version": IR_VERSION,
            **({"mtj_schema_version": "1.0.0"} if has_mtj_fields else {}),
            "problem_meta": {
                "name": self.name,
                "description": self.description,
                "script_language": "python",
                "script_source": script_source,
                "script_api_version": API_VERSION,
                "serializer_version": SERIALIZER_VERSION,
                "entrypoint_kind": entrypoint_kind,
                "source_hash": source_hash,
                "runtime_metadata": runtime_metadata,
                "backend_revision": None,
                "seeds": [],
            },
            "geometry": {"entries": [geometry.to_ir() for geometry in geometries]},
            **(
                {"parameters": self.parameters.to_ir()}
                if self.parameters is not None
                else {}
            ),
            "geometry_assets": geometry_assets,
            "regions": [region.to_ir() for region in regions],
            "object_regions": [
                region.to_ir() for region in object_regions
            ],
            "materials": [material.to_ir() for material in materials],
            "material_parameter_fields": [
                assignment.to_ir()
                for assignment in self._collect_material_parameter_fields()
            ],
            **(
                {"voronoi_fields": voronoi_fields_ir}
                if voronoi_fields_ir
                else {}
            ),
            **(
                {"material_field_assets": material_field_assets_ir}
                if material_field_assets_ir
                else {}
            ),
            "couplings": [coupling.to_ir() for coupling in self.couplings],
            **(
                {"exchange_bias_interfaces": [item.to_ir() for item in self.exchange_bias_interfaces]}
                if self.exchange_bias_interfaces
                else {}
            ),
            **(
                {"interfacial_anisotropies": [item.to_ir() for item in self.interfacial_anisotropies]}
                if self.interfacial_anisotropies
                else {}
            ),
            **(
                {"tunnel_barriers": [item.to_ir() for item in self.tunnel_barriers]}
                if self.tunnel_barriers
                else {}
            ),
            **(
                {
                    "external_circuits": [
                        item.to_ir(default_tunnel_barrier_id=default_mtj_barrier_id)
                        for item in self.external_circuits
                    ]
                }
                if self.external_circuits
                else {}
            ),
            "planar_monitors": [monitor.to_ir() for monitor in self.monitors],
            "field_drives": [drive.to_ir() for drive in self.field_drives],
            **(
                {"mask_field_drives": [antenna.to_ir() for antenna in self.mask_field_drives]}
                if self.mask_field_drives
                else {}
            ),
            "antenna_port_modes": [mode.to_ir() for mode in self.antenna_port_modes],
            "antenna_field_solve_stages": [
                stage.to_ir(source_root=source_root) for stage in self.antenna_field_solve_stages
            ],
            "antenna_target_projections": [
                projection.to_ir() for projection in self.antenna_target_projections
            ],
            "solved_antenna_drives": [
                drive.to_ir() for drive in self.solved_antenna_drives
            ],
            "antenna_spectrum_requests": [
                request.to_ir() for request in self.antenna_spectrum_requests
            ],
            "magnets": magnets_ir,
            "selections": [selection.to_ir() for selection in self.selections],
            "magnetization_constraints": [
                constraint.to_ir(selections=self.selections)
                for constraint in self._collect_magnetization_constraints()
            ],
            "energy_terms": [term.to_ir() for term in self.energy],
            "current_modules": [module.to_ir() for module in self.current_modules],
            "spin_transport_modules": _spin_transport_modules_ir(self),
            # Presence/scope/activation is canonical and independent of the
            # constitutive family payloads above.
            "physics_graph": build_physics_graph(self).to_ir(),
            "excitation_analysis": self.excitation_analysis.to_ir()
            if self.excitation_analysis is not None
            else None,
            "study": self.study.to_ir(),
            "backend_policy": {
                "requested_backend": runtime.backend_target.value,
                "execution_precision": runtime.execution_precision.value,
                **(
                    {"fdm_precision_policy": runtime.fdm_precision_policy.to_ir()}
                    if runtime.fdm_precision_policy is not None
                    else {}
                ),
                "discretization_hints": discretization.to_ir() if discretization else None,
            },
            "validation_profile": {"execution_mode": runtime.execution_mode.value},
            # Spin-torque family
            **spin_torque_payload,
            # Temperature
            **({
                "temperature": self.temperature,
            } if self.temperature is not None else {}),
            # Thermodynamics (Callen-Callen / Kuz'min scaling & paramagnetic masking)
            **({
                "thermodynamics": self.thermodynamics.to_ir(),
            } if self.thermodynamics is not None else {}),
            # Magnetoelastic extensions
            "elastic_materials": [em.to_ir() for em in self.elastic_materials],
            "elastic_bodies": [eb.to_ir() for eb in self.elastic_bodies],
            "magnetostriction_laws": [ml.to_ir() for ml in self.magnetostriction_laws],
            "mechanical_bcs": [bc.to_ir() for bc in self.mechanical_bcs],
            **(
                {"mechanical_interfaces": [iface.to_ir() for iface in self.mechanical_interfaces]}
                if self.mechanical_interfaces
                else {}
            ),
            "mechanical_loads": [ml.to_ir() for ml in self.mechanical_loads],
            **({"elasticity_modules": elasticity_modules_ir} if elasticity_modules_ir else {}),
            **(
                {"magnetoelastic_modules": magnetoelastic_modules_ir}
                if magnetoelastic_modules_ir
                else {}
            ),
            **(
                {"piezoelectric_modules": piezoelectric_modules_ir}
                if piezoelectric_modules_ir
                else {}
            ),
            **({"electric_bcs": electric_bcs_ir} if electric_bcs_ir else {}),
            **({"acoustic_drives": acoustic_drives_ir} if acoustic_drives_ir else {}),
            **(
                {"equilibrium_mechanical_state": self.equilibrium_mechanical_state.to_ir()}
                if self.equilibrium_mechanical_state is not None
                else {}
            ),
            # Periodic boundary conditions
            **({"pbc": pbc_ir} if pbc_ir is not None else {}),
            # FEM airbox / Robin boundary policy
            **(
                {"air_box_policy": self.air_box_policy.to_ir()}
                if self.air_box_policy is not None
                else {}
            ),
        }
        if physics_objects:
            result["physics_objects"] = physics_objects
        if source_preparations:
            from fullmag.runtime.antenna_source_preparation import materialize_source_preparations
            materialize_source_preparations(self, result, source_preparations)
        if include_geometry_assets:
            from fullmag.runtime.antenna_coincident_materialization import materialize_antenna_coincident_loops

            materialize_antenna_coincident_loops(
                self, result, geometries=geometries, discretization=discretization,
                mesh_workflow=mesh_workflow, runtime_device_override=runtime_device_override,
            )
            from fullmag.runtime.antenna_lead_materialization import materialize_antenna_lead_preparations

            materialize_antenna_lead_preparations(
                self, result, geometries=geometries, discretization=discretization,
                mesh_workflow=mesh_workflow,
                runtime_device_override=runtime_device_override,
            )
        return result

    @property
    def air_box_policy(self) -> AirBoxPolicy | None:
        for term in self.energy:
            if isinstance(term, Demag):
                policy = term.resolved_air_box_policy()
                if policy is not None:
                    return policy
        raw = self.runtime_metadata.get("air_box_policy")
        if isinstance(raw, AirBoxPolicy):
            return raw
        if isinstance(raw, Mapping):
            return AirBoxPolicy.from_ir(raw)
        return None

    def to_model_definition(self, *, model_id: str | None = None) -> "ModelDefinition":
        """Return the read-only authoring projection for this problem.

        The projection is an authoring/document boundary only.  It does not
        materialize meshes, select a runtime, or create a second mutable
        problem state.
        """

        from fullmag.model.authoring import ModelDefinition

        return ModelDefinition.from_problem(self, model_id=model_id)

    def _collect_magnetization_constraints(self) -> tuple[FrozenSpins, ...]:
        collected: list[FrozenSpins] = list(self.magnetization_constraints)
        study_constraints = getattr(self.study, "constraints", ())
        collected.extend(study_constraints)
        for magnet in self.magnets:
            collected.extend(magnet._magnetization_constraints)
            for region in magnet.object_regions:
                collected.extend(region._magnetization_constraints)
        return tuple(collected)

    def _validate_magnetization_constraints(self) -> None:
        if any(not isinstance(selection, SelectionDefinition) for selection in self.selections):
            raise TypeError("Problem.selections must contain SelectionDefinition objects")
        ensure_unique_names(
            (selection.selection_id for selection in self.selections),
            "selection ids",
        )
        constraints = self._collect_magnetization_constraints()
        if any(not isinstance(constraint, FrozenSpins) for constraint in constraints):
            raise TypeError(
                "Problem.magnetization_constraints must contain FrozenSpins objects"
            )
        ids: set[str] = set()
        object_ids = {
            magnet.object_id for magnet in self.magnets if magnet.object_id is not None
        }
        region_ids = {
            (region.owner_object, region.region_id)
            for region in self._collect_object_regions()
        }
        stage_ids = {
            str(node.get("id"))
            for node in (
                self.runtime_metadata.get("study_pipeline", {}).get("nodes", [])
                if isinstance(self.runtime_metadata.get("study_pipeline"), Mapping)
                else []
            )
            if isinstance(node, Mapping) and isinstance(node.get("id"), str)
        }
        has_study_pipeline = isinstance(
            self.runtime_metadata.get("study_pipeline"), Mapping
        )
        definitions = {selection.selection_id: selection.to_ir() for selection in self.selections}
        for selection in self.selections:
            _validate_constraint_selector_references(
                selection.expression.to_ir(),
                definitions,
                object_ids,
                region_ids,
                frozenset({selection.selection_id}),
            )
        for constraint in constraints:
            if constraint.id in ids:
                raise ValueError(
                    f"duplicate magnetization constraint id {constraint.id!r}"
                )
            ids.add(constraint.id)
            _validate_constraint_selector_references(
                constraint.selector.to_ir(), definitions, object_ids, region_ids
            )
            payload = constraint.to_ir(selections=self.selections)
            activation = payload["activation"]
            if activation["kind"] == "stage_ids" and has_study_pipeline:
                for stage_id in activation["stage_ids"]:
                    if stage_id not in stage_ids:
                        raise ValueError(
                            f"magnetization constraint {constraint.id!r} activation stage id {stage_id!r} does not exist"
                        )

    def _resolve_discretization(
        self,
        requested_backend: BackendTarget,
    ) -> DiscretizationHints | None:
        if self.discretization is None:
            return None

        if requested_backend != BackendTarget.FEM:
            return self.discretization
        if self.discretization.fem is not None:
            return self.discretization

        fdm = self.discretization.fdm
        if fdm is None or fdm.default_cell is None:
            return self.discretization

        # Bootstrap policy: when the user requests FEM but only provides an
        # FDM reference cell, derive a first mesh size from the finest FDM
        # spacing. This keeps one script runnable on both backends, while more
        # advanced meshing controls remain an explicit FEM API feature.
        derived_fem = FEM(order=1, maximum_element_size=min(fdm.default_cell))
        return DiscretizationHints(
            fdm=self.discretization.fdm,
            fem=derived_fem,
            hybrid=self.discretization.hybrid,
        )

    def _normalize_study(self) -> FieldOnly | AntennaFieldSolve | TimeEvolution | Relaxation | Eigenmodes | NonlinearAutoOscillator | NonlinearDispersion | NonlinearFrequencyResponse | FloquetStability | DispersiveNep | FrequencyResponse | Hysteresis | IvSweep | BiasCurrentSweep | RfFrequencySweep:
        if self.study is not None and (self.dynamics is not None or self.outputs is not None):
            raise ValueError(
                "Problem accepts either study=... or the legacy dynamics=... and outputs=... shape, not both"
            )
        if self.study is not None:
            return self.study
        if self.dynamics is None:
            raise ValueError("Problem requires study=... or legacy dynamics=...")
        if not self.outputs:
            raise ValueError("Problem requires study outputs or legacy outputs=...")
        return TimeEvolution(dynamics=self.dynamics, outputs=self.outputs)

    def _collect_geometries(self) -> list[object]:
        geometries: list[object] = []
        seen: set[str] = set()
        for magnet in self.magnets:
            name = magnet.geometry.geometry_name
            if name not in seen:
                geometries.append(magnet.geometry)
                seen.add(name)
        for geometry in self.auxiliary_geometries:
            name = geometry.geometry_name
            if name not in seen:
                geometries.append(geometry)
                seen.add(name)
        return geometries

    def _validate_geometry_consistency(self) -> None:
        seen: dict[str, dict[str, object]] = {}
        for magnet in self.magnets:
            geometry = magnet.geometry
            geometry_ir = geometry.to_ir()
            if geometry.geometry_name in seen and seen[geometry.geometry_name] != geometry_ir:
                raise ValueError(
                    f"geometry '{geometry.geometry_name}' is defined multiple times with different values"
                )
            seen[geometry.geometry_name] = geometry_ir
        for geometry in self.auxiliary_geometries:
            geometry_ir = geometry.to_ir()
            if geometry.geometry_name in seen and seen[geometry.geometry_name] != geometry_ir:
                raise ValueError(
                    f"geometry '{geometry.geometry_name}' is defined multiple times with different values"
                )
            seen[geometry.geometry_name] = geometry_ir

    def _collect_materials(self) -> list[Material]:
        materials: list[Material] = []
        seen: set[str] = set()
        for magnet in self.magnets:
            if magnet.material.name not in seen:
                materials.append(magnet.material)
                seen.add(magnet.material.name)
        return materials

    def _validate_material_consistency(self) -> None:
        seen: dict[str, dict[str, object]] = {}
        for magnet in self.magnets:
            material_ir = magnet.material.to_ir()
            if magnet.material.name in seen and seen[magnet.material.name] != material_ir:
                raise ValueError(
                    f"material '{magnet.material.name}' is defined multiple times with different values"
                )
            seen[magnet.material.name] = material_ir

    def _collect_regions(self) -> list[Region]:
        regions: list[Region] = []
        seen: set[str] = set()
        for magnet in self.magnets:
            if magnet.region is not None:
                region = magnet.region
            else:
                region = Region(name=magnet.region_name, geometry=magnet.geometry)
            if region.name not in seen:
                regions.append(region)
                seen.add(region.name)
        for geometry in self.auxiliary_geometries:
            geometry_name = geometry.geometry_name
            role = self.auxiliary_geometry_roles.get(geometry_name)
            if role is None or geometry_name in seen:
                continue
            regions.append(Region(name=geometry_name, geometry=geometry))
            seen.add(geometry_name)
        return regions

    def _collect_object_regions(self) -> list[ObjectRegion]:
        regions: list[ObjectRegion] = []
        seen: set[str] = set()
        for magnet in self.magnets:
            for region in magnet.object_regions:
                if region.region_id in seen:
                    raise ValueError(
                        f"object region_id '{region.region_id}' is defined multiple times"
                    )
                regions.append(region)
                seen.add(region.region_id)
        return regions

    def _collect_material_parameter_fields(self) -> list[MaterialParameterAssignment]:
        assignments: list[MaterialParameterAssignment] = []
        seen: set[str] = set()
        for magnet in self.magnets:
            has_whole_object_axis = False
            has_whole_object_a_perp = False
            has_whole_object_tc = False
            for assignment in magnet.material_parameter_fields:
                if assignment.assignment_id in seen:
                    raise ValueError(
                        f"material parameter assignment_id '{assignment.assignment_id}' is defined multiple times"
                    )
                if assignment.region_id is None:
                    if assignment.parameter in {"anisotropy_axis", "AnisotropyAxis"}:
                        has_whole_object_axis = True
                    elif assignment.parameter in {"aex_perp", "AexPerp"}:
                        has_whole_object_a_perp = True
                    elif assignment.parameter in {"tc", "Tc"}:
                        has_whole_object_tc = True
                assignments.append(assignment)
                seen.add(assignment.assignment_id)
            owner_id = magnet.object_id or magnet.name
            if (
                not has_whole_object_axis
                and isinstance(magnet.material.anisU, MaterialParameterField)
            ):
                assignment_id = f"{owner_id}:object:anisotropy_axis"
                if assignment_id not in seen:
                    assignments.append(
                        MaterialParameterAssignment(
                            assignment_id=assignment_id,
                            owner_object=owner_id,
                            parameter="AnisotropyAxis",
                            value=magnet.material.anisU,
                        )
                    )
                    seen.add(assignment_id)
            if (
                not has_whole_object_a_perp
                and isinstance(magnet.material.A_perp, MaterialParameterField)
            ):
                assignment_id = f"{owner_id}:object:aex_perp"
                if assignment_id not in seen:
                    assignments.append(
                        MaterialParameterAssignment(
                            assignment_id=assignment_id,
                            owner_object=owner_id,
                            parameter="AexPerp",
                            value=magnet.material.A_perp,
                        )
                    )
                    seen.add(assignment_id)
            if (
                not has_whole_object_tc
                and isinstance(magnet.material.Tc_field, MaterialParameterField)
            ):
                assignment_id = f"{owner_id}:object:tc"
                if assignment_id not in seen:
                    assignments.append(
                        MaterialParameterAssignment(
                            assignment_id=assignment_id,
                            owner_object=owner_id,
                            parameter="Tc",
                            value=magnet.material.Tc_field,
                        )
                    )
                    seen.add(assignment_id)
        return assignments

    def _collect_voronoi_fields(self) -> list[dict[str, object]]:
        fields_ir: list[dict[str, object]] = []
        seen_owners: set[str] = set()
        for magnet in self.magnets:
            owner_id = magnet.object_id or magnet.name
            for vf in magnet.voronoi_fields:
                if owner_id in seen_owners:
                    raise ValueError(
                        f"voronoi_fields object_id '{owner_id}' is defined multiple times"
                    )
                seen_owners.add(owner_id)
                fields_ir.append(vf.to_ir(owner_id))
        return fields_ir

    def _collect_material_field_assets(self) -> list[dict[str, object]]:
        assets: list[dict[str, object]] = []
        seen: dict[str, dict[str, object]] = {}
        for magnet in self.magnets:
            owner_object_id = magnet.object_id or magnet.name
            entries: list[tuple[str, str | None, MaterialParameterField]] = [
                (assignment.parameter, assignment.region_id, assignment.value)
                for assignment in magnet.material_parameter_fields
            ]
            for region in magnet.object_regions:
                for override in region.material_overrides or ():
                    entries.append((override.parameter, region.region_id, override.value))
            for parameter, source_region_id, field_value in entries:
                if field_value.values is None:
                    continue
                payload = field_value.to_ir()
                if payload.get("kind") != "sampled":
                    continue
                asset_id = str(payload["asset_id"])
                vals = [float(v) for v in field_value.values]
                asset: dict[str, object] = {
                    "asset_id": asset_id,
                    "parameter": _parameter_name_to_ir(parameter),
                    "owner_object_id": owner_object_id,
                    **({"source_region_id": source_region_id} if source_region_id is not None else {}),
                    "mesh_id": "inline",
                    "mesh_generation_id": "inline",
                    "location": str(payload["location"]),
                    "component_count": int(payload["component_count"]),
                    "unit": str(payload["unit"]),
                    "values": vals,
                    "min": min(vals),
                    "max": max(vals),
                    "mean": sum(vals) / len(vals),
                    "provenance": {
                        "source_kind": "override",
                        "algorithm": "authored_sampled_inline",
                        "timing_ms": 0.0,
                    },
                }
                if asset_id in seen:
                    if seen[asset_id] != asset:
                        raise ValueError(
                            f"material field asset_id {asset_id!r} has conflicting inline definitions"
                        )
                    continue
                seen[asset_id] = asset
                assets.append(asset)
        # Also collect inline sampled assets attached directly to InterfacialDMI terms.
        default_owner_id = (
            (self.magnets[0].object_id or self.magnets[0].name) if self.magnets else "study"
        )
        for term in self.energy:
            if isinstance(term, InterfacialDMI) and isinstance(
                term.interface_normal, MaterialParameterField
            ):
                field_value = term.interface_normal
                if field_value.values is None:
                    continue
                payload = field_value.to_ir()
                if payload.get("kind") != "sampled":
                    continue
                asset_id = str(payload["asset_id"])
                vals = [float(v) for v in field_value.values]
                asset = {
                    "asset_id": asset_id,
                    "parameter": "dmi_interface_normal",
                    "owner_object_id": default_owner_id,
                    "mesh_id": "inline",
                    "mesh_generation_id": "inline",
                    "location": str(payload["location"]),
                    "component_count": int(payload["component_count"]),
                    "unit": str(payload["unit"]),
                    "values": vals,
                    "min": min(vals),
                    "max": max(vals),
                    "mean": sum(vals) / len(vals),
                    "provenance": {
                        "source_kind": "override",
                        "algorithm": "authored_sampled_inline",
                        "timing_ms": 0.0,
                    },
                }
                if asset_id in seen:
                    if seen[asset_id] != asset:
                        raise ValueError(
                            f"material field asset_id {asset_id!r} has conflicting inline definitions"
                        )
                    continue
                seen[asset_id] = asset
                assets.append(asset)
        return assets

    def _validate_region_consistency(self) -> None:
        seen: dict[str, str] = {}
        for magnet in self.magnets:
            region_name = magnet.region_name
            geometry_name = magnet.geometry.geometry_name
            if region_name in seen and seen[region_name] != geometry_name:
                raise ValueError(
                    f"region '{region_name}' is bound to conflicting geometries"
                )
            seen[region_name] = geometry_name
        for geometry in self.auxiliary_geometries:
            geometry_name = geometry.geometry_name
            role = self.auxiliary_geometry_roles.get(geometry_name)
            if role not in {"conductor", "electrode", "geometry", "antenna", "solid"}:
                continue
            if geometry_name in seen and seen[geometry_name] != geometry_name:
                raise ValueError(
                    f"region '{geometry_name}' is bound to conflicting geometries"
                )
            seen[geometry_name] = geometry_name

    def _geometry_object_ids(self) -> dict[str, str]:
        return {
            **self.auxiliary_geometry_object_ids,
            **{
                magnet.geometry.geometry_name: (
                    magnet.name if magnet.object_id is None else magnet.object_id
                )
                for magnet in self.magnets
            },
        }

    def _coaxial_spacer_metadata(
        self,
    ) -> tuple[dict[tuple[str, str], str], list[dict[str, object]]]:
        alias_to_object_id: dict[str, str] = {}
        for magnet in self.magnets:
            canonical = magnet.name if magnet.object_id is None else magnet.object_id
            alias_to_object_id[canonical] = canonical
            alias_to_object_id[magnet.name] = canonical
            alias_to_object_id[magnet.geometry.geometry_name] = canonical
        for aux_geom_name, aux_oid in self.auxiliary_geometry_object_ids.items():
            alias_to_object_id[aux_geom_name] = aux_oid
            alias_to_object_id[aux_oid] = aux_oid
        return compute_coaxial_spacer_metadata(
            alias_to_object_id=alias_to_object_id,
            tunnel_barriers=self.tunnel_barriers,
            couplings=self.couplings,
            interfacial_anisotropies=self.interfacial_anisotropies,
        )

    def _build_geometry_assets(
        self,
        *,
        requested_backend: BackendTarget,
        geometries: Sequence[object],
        discretization: DiscretizationHints | None,
        asset_cache: dict[str, dict[str, Any] | None] | None = None,
    ) -> dict[str, Any] | None:
        spacer_kinds_by_pair, vcma_interface_hints = self._coaxial_spacer_metadata()
        return build_geometry_assets_for_request(
            requested_backend=requested_backend,
            geometries=geometries,
            discretization=discretization,
            geometry_object_ids=self._geometry_object_ids(),
            per_object_recipes={
                magnet.geometry.geometry_name: magnet.mesh
                for magnet in self.magnets
                if isinstance(magnet.mesh, PerObjectMeshRecipe)
            },
            body_material_fields={
                magnet.geometry.geometry_name: {
                    "Ms": float(magnet.material.Ms),
                    "Aex": float(magnet.material.A),
                    "alpha": float(magnet.material.alpha),
                    "Ku1": float(magnet.material.Ku1 or 0.0),
                    "anisotropy_axis": (
                        list(magnet.material.anisU)
                        if magnet.material.anisU is not None
                        and not isinstance(magnet.material.anisU, MaterialParameterField)
                        else [0.0, 0.0, 1.0]
                    ),
                }
                for magnet in self.magnets
            },
            auxiliary_geometry_roles=dict(self.auxiliary_geometry_roles),
            _iec_body_only=not any(isinstance(term, Demag) for term in self.energy),
            spacer_kinds_by_pair=spacer_kinds_by_pair,
            vcma_interface_hints=vcma_interface_hints,
            mesh_workflow=(
                self.runtime_metadata.get("mesh_workflow")
                if isinstance(self.runtime_metadata.get("mesh_workflow"), dict)
                else None
            ),
            _periodic_boundary_conditions=_pbc_to_ir(self.pbc),
            asset_cache=asset_cache,
        )

    def _resolve_geometry_sources(
        self,
        geometry: object,
        *,
        source_root: str | Path | None,
    ) -> object:
        return resolve_geometry_sources(geometry, source_root=source_root)
