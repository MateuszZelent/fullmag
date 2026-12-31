"""Topological spin-texture excitation spectroscopy and cylindrical harmonic mode classifier.

Implements the physical and numerical contract of
``docs/physics/1080-topological-spin-texture-excitation-spectroscopy.md`` (§2.1–2.4)
and ``docs/specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md``:

- Equilibrium topological invariants ``(Q, P, C, W, gamma_hel, center_xy_m, core_radius_m,
  multi_core_detected, texture_class)`` with Berg–Lüscher solid-angle trust gates (``0940``).
- Right-handed spherical local tangent basis ``(e_1, e_2, m_0)`` with explicit pole-singularity
  masking and smooth azimuthal continuation at ``theta_0 in {0, pi}``.
- Physical-coordinate bilinear interpolation on structured FDM grids AND unstructured FEM P1
  triangle/tetrahedron quadrature & barycentric interpolation over ``FMMT v1/v2`` + ``FMVP v2-v6``
  carriers (strictly honouring ``node_indices`` — never indexing by raw array order).
- Cylindrical harmonic projection ``c_m(r, z)``, normalized weights ``w_m``, purity ``Pi_m``,
  rotary asymmetry ``A_rot`` under ``exp(+i*omega*t)`` (``m < 0 -> ccw``, ``m > 0 -> cw``) with
  exact complex-conjugation boundary conversion for ``exp(-i*omega*t)``, interior radial node
  counter ``n_r`` with envelope-minimum & phase-jump verification, thickness index ``n_z``
  (``None`` in 2D), ``hybrid_unclassified`` fallback with top-3 harmonics, core localization
  ``eta_core``, and gyroscopic doublet pairing ``Delta f_{n_r, |m|}``.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import hashlib
import json
import math
import struct
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from fullmag.client.fmvp import FieldVector, decode_field_vector

MU_0: float = 4.0e-7 * math.pi
DEFAULT_GAMMA_0: float = 2.211e5  # m / (A * s), matching dynamics.DEFAULT_GAMMA
_TRAPEZOID = getattr(np, "trapezoid", getattr(np, "trapz", None))

PhasorConventionLiteral = Literal["exp_plus_i_omega_t", "exp_minus_i_omega_t"]
CenterModeLiteral = Literal["auto_core", "manual"]
ProjectionKindLiteral = Literal["tangent_psi", "mz"]
ZModeLiteral = Literal["midplane", "mean", "profile_nz"]
RotarySenseLiteral = Literal["ccw", "cw", "standing", "radial", "hybrid"]
ClassificationStatusLiteral = Literal[
    "classified",
    "hybrid_unclassified",
    "under_resolved",
    "unsupported",
]
TopologicalTrustLiteral = Literal["Qualified", "Diagnostic", "Unavailable"]
ModeSourceKindLiteral = Literal[
    "modal_eigen",
    "driven_response",
    "spatial_fft",
    "phase_reconstruction",
]


# ── Configuration & Output Records ────────────────────────────────────────────


@dataclass(frozen=True)
class TopologicalModeConfig:
    """Configuration parameters for cylindrical-harmonic topological mode classification.

    Matches the normative parameter table in ``docs/physics/1080`` §5.2.
    """

    center_mode: CenterModeLiteral = "auto_core"
    center_xy_m: tuple[float, float] | None = None
    r_min_m: float | None = None
    r_max_m: float | None = None
    m_max: int = 8
    n_r: int = 128
    n_phi: int = 256
    purity_threshold: float = 0.70
    standing_asymmetry_threshold: float = 0.20
    radial_node_noise_rel: float = 0.05
    projection: ProjectionKindLiteral = "tangent_psi"
    aperture_radius_m: float = 16.0e-9
    phasor_convention: PhasorConventionLiteral = "exp_plus_i_omega_t"
    z_mode: ZModeLiteral = "profile_nz"
    include_profiles: bool = True
    pole_sin_theta_tol: float = 1.0e-3
    min_ring_coverage: float = 0.75

    def __post_init__(self) -> None:
        if self.center_mode not in {"auto_core", "manual"}:
            raise ValueError(
                f"center_mode must be 'auto_core' or 'manual', got {self.center_mode!r}"
            )
        if self.center_mode == "manual" and self.center_xy_m is None:
            raise ValueError("center_mode='manual' requires explicit center_xy_m")
        if self.center_xy_m is not None:
            if len(self.center_xy_m) != 2 or any(
                isinstance(v, bool) or not math.isfinite(float(v))
                for v in self.center_xy_m
            ):
                raise ValueError("center_xy_m must be two finite floats (x_m, y_m)")
            object.__setattr__(
                self,
                "center_xy_m",
                (float(self.center_xy_m[0]), float(self.center_xy_m[1])),
            )
        if isinstance(self.m_max, bool) or not isinstance(self.m_max, int) or not (
            1 <= self.m_max <= 24
        ):
            raise ValueError(f"m_max must be an integer in [1, 24], got {self.m_max!r}")
        if isinstance(self.n_r, bool) or not isinstance(self.n_r, int) or not (
            16 <= self.n_r <= 512
        ):
            raise ValueError(f"n_r must be an integer in [16, 512], got {self.n_r!r}")
        if isinstance(self.n_phi, bool) or not isinstance(self.n_phi, int) or not (
            32 <= self.n_phi <= 1024
        ):
            raise ValueError(
                f"n_phi must be an integer in [32, 1024], got {self.n_phi!r}"
            )
        if self.n_phi <= 2 * self.m_max:
            raise ValueError(
                f"n_phi ({self.n_phi}) must satisfy Nyquist condition n_phi > 2 * m_max ({2 * self.m_max})"
            )
        for attr_name in ("purity_threshold", "standing_asymmetry_threshold"):
            val = float(getattr(self, attr_name))
            if not math.isfinite(val) or not (0.0 <= val <= 1.0):
                raise ValueError(f"{attr_name} must lie in [0.0, 1.0]")
            object.__setattr__(self, attr_name, val)

        noise_rel = float(self.radial_node_noise_rel)
        if not math.isfinite(noise_rel) or not (0.0 < noise_rel < 1.0):
            raise ValueError("radial_node_noise_rel must lie in (0.0, 1.0)")
        object.__setattr__(self, "radial_node_noise_rel", noise_rel)

        if self.projection not in {"tangent_psi", "mz"}:
            raise ValueError(
                f"projection must be 'tangent_psi' or 'mz', got {self.projection!r}"
            )
        ap_r = float(self.aperture_radius_m)
        if not math.isfinite(ap_r) or ap_r <= 0.0:
            raise ValueError("aperture_radius_m must be finite and > 0")
        object.__setattr__(self, "aperture_radius_m", ap_r)

        if self.phasor_convention not in {"exp_plus_i_omega_t", "exp_minus_i_omega_t"}:
            raise ValueError(
                "phasor_convention must be 'exp_plus_i_omega_t' or 'exp_minus_i_omega_t'"
            )
        if self.z_mode not in {"midplane", "mean", "profile_nz"}:
            raise ValueError("z_mode must be 'midplane', 'mean', or 'profile_nz'")

        if self.r_min_m is not None:
            r0 = float(self.r_min_m)
            if not math.isfinite(r0) or r0 < 0.0:
                raise ValueError("r_min_m must be finite and >= 0")
            object.__setattr__(self, "r_min_m", r0)
        if self.r_max_m is not None:
            r1 = float(self.r_max_m)
            if not math.isfinite(r1) or r1 <= 0.0:
                raise ValueError("r_max_m must be finite and > 0")
            object.__setattr__(self, "r_max_m", r1)
        if (
            self.r_min_m is not None
            and self.r_max_m is not None
            and self.r_min_m >= self.r_max_m
        ):
            raise ValueError("r_min_m must be strictly less than r_max_m")

        pole_tol = float(self.pole_sin_theta_tol)
        if not math.isfinite(pole_tol) or pole_tol <= 0.0 or pole_tol >= 0.1:
            raise ValueError("pole_sin_theta_tol must lie in (0, 0.1)")
        object.__setattr__(self, "pole_sin_theta_tol", pole_tol)

        min_cov = float(self.min_ring_coverage)
        if not math.isfinite(min_cov) or not (0.25 <= min_cov <= 1.0):
            raise ValueError("min_ring_coverage must lie in [0.25, 1.0]")
        object.__setattr__(self, "min_ring_coverage", min_cov)


@dataclass(frozen=True)
class EquilibriumTextureInvariants:
    """Equilibrium spin-texture topological invariants (1080 §2.1 & Spec 35 §2.1)."""

    Q: float
    trust: TopologicalTrustLiteral
    P: int
    C: int
    W: int
    helicity_rad: float
    texture_class: str
    center_xy_m: tuple[float, float]
    core_radius_m: float
    core_local_energy_j: float | None = None
    multi_core_detected: bool = False
    secondary_core_distance_m: float | None = None


@dataclass(frozen=True)
class LocalTangentBasis:
    """Orthonormal right-handed spherical & stereographic tangent frames (1080 Eq. 2.2)."""

    e1: NDArray[np.float64]
    e2: NDArray[np.float64]
    m0_unit: NDArray[np.float64]
    pole_mask: NDArray[np.bool_]
    phi_0_continued: NDArray[np.float64]
    chi_pole: NDArray[np.float64] = field(default_factory=lambda: np.empty(0, dtype=np.float64))
    stereographic_e1: NDArray[np.float64] = field(
        default_factory=lambda: np.empty(0, dtype=np.float64)
    )
    stereographic_e2: NDArray[np.float64] = field(
        default_factory=lambda: np.empty(0, dtype=np.float64)
    )
    polarity: int = 1

    @property
    def e_theta(self) -> NDArray[np.float64]:
        return self.e1

    @property
    def e_phi(self) -> NDArray[np.float64]:
        return self.e2


@dataclass(frozen=True)
class HarmonicContribution:
    """Single azimuthal harmonic energy weight entry."""

    m: int
    weight: float


@dataclass(frozen=True)
class RadialHarmonicProfile:
    """Radial complex amplitude profile c_{m*}(r) on [R_min, R_max]."""

    r_m: NDArray[np.float64]
    re: NDArray[np.float64]
    im: NDArray[np.float64]
    amplitude: NDArray[np.float64]


@dataclass(frozen=True)
class PolarModeMap:
    """Unwrapped polar (r, varphi) map of the projected complex mode."""

    r_m: NDArray[np.float64]
    varphi_rad: NDArray[np.float64]
    psi_complex: NDArray[np.complex128]  # shape (n_phi, n_r)
    amplitude: NDArray[np.float64]  # |m_tilde(r, varphi)|, shape (n_phi, n_r)
    coverage_mask: NDArray[np.bool_]  # active domain mask, shape (n_phi, n_r)


@dataclass(frozen=True)
class ClassifiedTopologicalMode:
    """Classification record for one eigenmode, driven response slice, or spatial FFT peak."""

    mode_id: str
    frequency_hz: float
    source_kind: ModeSourceKindLiteral
    n_r: int
    m: int
    m_lab_plus: int
    m_lab_minus: int
    n_z: int | None
    rotary_sense: RotarySenseLiteral
    purity: float
    rotary_asymmetry: float
    classification_confidence: float
    classification_status: ClassificationStatusLiteral
    core_localization_eta: float
    ring_coverage: float
    outside_roi_energy_fraction: float
    top_harmonics: tuple[HarmonicContribution, ...]
    harmonic_weights: dict[int, float]
    radial_nodes_m: tuple[float, ...]
    radial_profile: RadialHarmonicProfile | None = None
    polar_map: PolarModeMap | None = None


@dataclass(frozen=True)
class GyroscopicDoublet:
    """Paired counter-rotating azimuthal doublet (n_r, +|m|) and (n_r, -|m|)."""

    n_r: int
    abs_m: int
    n_z: int | None
    mode_plus_id: str
    mode_minus_id: str
    frequency_plus_hz: float
    frequency_minus_hz: float
    splitting_hz: float


@dataclass(frozen=True)
class AnalyticalGyrotropicReference:
    """Analytical massless Thiele gyrotropic frequency reference (1080 Eq. 2.4)."""

    frequency_hz: float
    gyrocoupling_z_n_s_per_m: float
    kappa_n_per_m: float
    q_top: float
    model_tag: Literal["ANALYTIC MODEL"] = "ANALYTIC MODEL"


@dataclass(frozen=True)
class TopologicalModeClassificationResult:
    """Complete schema-versioned topological mode spectroscopy result."""

    schema_version: Literal["topological_modes.v1"]
    cache_key: str
    phasor_convention: PhasorConventionLiteral
    discretization: Literal["fdm", "fem"]
    texture_invariants: EquilibriumTextureInvariants
    modes: tuple[ClassifiedTopologicalMode, ...]
    doublets: tuple[GyroscopicDoublet, ...]
    r_range_m: tuple[float, float]
    provenance: dict[str, Any]
    warnings: tuple[str, ...]


@dataclass(frozen=True)
class TopologicalModeInput:
    """Input wrapper for a single complex mode field (array or FMVP v2-v6 payload)."""

    mode_id: str
    frequency_hz: float
    mode_field: NDArray[Any] | FieldVector
    source_kind: ModeSourceKindLiteral = "modal_eigen"
    node_indices: NDArray[np.uint32] | None = None

    @classmethod
    def from_fmvp(
        cls,
        mode_id: str,
        frequency_hz: float,
        fmvp_bytes: bytes,
        *,
        source_kind: ModeSourceKindLiteral = "modal_eigen",
    ) -> "TopologicalModeInput":
        fv = decode_field_vector(fmvp_bytes)
        return cls(
            mode_id=mode_id,
            frequency_hz=frequency_hz,
            mode_field=fv,
            source_kind=source_kind,
        )


# ── Pure-Python FMMT v1/v2 Binary Topology Decoder & FEM Carrier ─────────────


@dataclass(frozen=True)
class DecodedFmmtTopology:
    """Decoded FMMT v1/v2 mesh topology matching ``topologyCodec.ts``."""

    version: Literal[1, 2]
    node_count: int
    positions_m: NDArray[np.float64]  # (node_count, 3)
    cell_types: NDArray[np.uint32]
    cell_offsets: NDArray[np.uint32]
    cell_nodes: NDArray[np.uint32]
    facet_types: NDArray[np.uint32]
    facet_roles: NDArray[np.uint32]
    facet_offsets: NDArray[np.uint32]
    facet_nodes: NDArray[np.uint32]


def _align8_offset(offset: int) -> int:
    return offset + ((8 - (offset % 8)) % 8)


def decode_fmmt_topology(payload: bytes) -> DecodedFmmtTopology:
    """Decode an ``FMMT`` v1 or v2 binary topology payload."""
    data = memoryview(payload).cast("B")
    if len(data) < 32:
        raise ValueError(f"FMMT buffer too short: {len(data)} bytes")
    if bytes(data[0:4]) != b"FMMT":
        raise ValueError(f"Invalid FMMT magic: {bytes(data[0:4])!r}")
    version = int(data[4])
    if version not in (1, 2):
        raise ValueError(f"Unsupported FMMT version: {version}")
    if int(data[5]) != 1:
        raise ValueError(f"Unsupported FMMT kind: {int(data[5])}")

    if version == 1:
        node_count, cell_count, facet_count, cell_m_cnt, facet_m_cnt = struct.unpack_from(
            "<5I", data, 8
        )
        pos_bytes = node_count * 3 * 8
        cell_conn = cell_count * 4
        facet_conn = facet_count * 3
        expected = 32 + pos_bytes + (cell_conn + facet_conn + cell_m_cnt + facet_m_cnt) * 4
        if len(data) != expected:
            raise ValueError(
                f"FMMT v1 buffer size mismatch: expected {expected}, got {len(data)}"
            )
        offset = 32
        positions = (
            np.frombuffer(data, dtype="<f8", count=node_count * 3, offset=offset)
            .astype(np.float64, copy=True)
            .reshape(node_count, 3)
        )
        offset += pos_bytes
        cell_nodes = np.frombuffer(
            data, dtype="<u4", count=cell_conn, offset=offset
        ).copy()
        offset += cell_conn * 4
        facet_nodes = np.frombuffer(
            data, dtype="<u4", count=facet_conn, offset=offset
        ).copy()
        if not np.all(np.isfinite(positions)):
            raise ValueError("FMMT v1 contains non-finite node coordinates")
        if (cell_nodes.size and int(np.max(cell_nodes)) >= node_count) or (
            facet_nodes.size and int(np.max(facet_nodes)) >= node_count
        ):
            raise ValueError("FMMT v1 connectivity index out of node range")
        return DecodedFmmtTopology(
            version=1,
            node_count=node_count,
            positions_m=positions,
            cell_types=np.ones(cell_count, dtype=np.uint32),
            cell_offsets=np.arange(0, cell_conn + 1, 4, dtype=np.uint32),
            cell_nodes=cell_nodes,
            facet_types=np.ones(facet_count, dtype=np.uint32),
            facet_roles=np.ones(facet_count, dtype=np.uint32),
            facet_offsets=np.arange(0, facet_conn + 1, 3, dtype=np.uint32),
            facet_nodes=facet_nodes,
        )

    if len(data) < 64:
        raise ValueError(f"FMMT v2 buffer too short: {len(data)} bytes")
    (
        node_count,
        cell_count,
        facet_count,
        cell_conn_count,
        facet_conn_count,
        cell_marker_count,
        facet_marker_count,
        header_len,
        cell_ord_count,
        facet_ord_count,
    ) = struct.unpack_from("<10I", data, 8)
    if header_len != 64:
        raise ValueError(f"FMMT v2 header length must be 64, got {header_len}")

    offset = 64

    def _read_sec(count: int, dtype: str, elem_bytes: int) -> NDArray[Any]:
        nonlocal offset
        if offset % 8 != 0:
            raise ValueError(f"FMMT v2 section misaligned at {offset}")
        byte_len = count * elem_bytes
        if offset + byte_len > len(data):
            raise ValueError("FMMT v2 section exceeds buffer length")
        arr = np.frombuffer(data, dtype=dtype, count=count, offset=offset).copy()
        offset = _align8_offset(offset + byte_len)
        return arr

    positions = (
        _read_sec(node_count * 3, "<f8", 8)
        .astype(np.float64, copy=False)
        .reshape(node_count, 3)
    )
    cell_types = _read_sec(cell_count, "<u4", 4)
    cell_offsets = _read_sec(cell_count + 1, "<u4", 4)
    cell_nodes = _read_sec(cell_conn_count, "<u4", 4)
    facet_types = _read_sec(facet_count, "<u4", 4)
    facet_roles = _read_sec(facet_count, "<u4", 4)
    facet_offsets = _read_sec(facet_count + 1, "<u4", 4)
    facet_nodes = _read_sec(facet_conn_count, "<u4", 4)
    _ = _read_sec(cell_marker_count, "<u4", 4)
    _ = _read_sec(facet_marker_count, "<u4", 4)
    if cell_ord_count > 0:
        _ = _read_sec(cell_ord_count, "<u8", 8)
    if facet_ord_count > 0:
        _ = _read_sec(facet_ord_count, "<u8", 8)

    if not np.all(np.isfinite(positions)):
        raise ValueError("FMMT v2 contains non-finite node coordinates")
    if (cell_nodes.size and int(np.max(cell_nodes)) >= node_count) or (
        facet_nodes.size and int(np.max(facet_nodes)) >= node_count
    ):
        raise ValueError("FMMT v2 connectivity index out of node range")

    return DecodedFmmtTopology(
        version=2,
        node_count=node_count,
        positions_m=positions,
        cell_types=cell_types,
        cell_offsets=cell_offsets,
        cell_nodes=cell_nodes,
        facet_types=facet_types,
        facet_roles=facet_roles,
        facet_offsets=facet_offsets,
        facet_nodes=facet_nodes,
    )


def _map_fmvp_to_mesh_nodes(
    fv: FieldVector,
    node_count: int,
    *,
    expect_complex: bool,
) -> tuple[NDArray[Any], NDArray[np.bool_]]:
    """Scatter an FMVP FieldVector onto canonical mesh vertex indices [0..node_count)."""
    if expect_complex:
        raw_vals = fv.as_complex()
        if raw_vals.shape[1] != 3:
            raise ValueError(
                f"expected 3 complex components (6 real), got {fv.n_comp} components"
            )
        out = np.zeros((node_count, 3), dtype=np.complex128)
    else:
        raw_vals = fv.to_numpy()
        if raw_vals.shape[1] != 3:
            raise ValueError(f"expected 3 real components, got {fv.n_comp} components")
        out = np.zeros((node_count, 3), dtype=np.float64)

    active = np.zeros(node_count, dtype=bool)
    if fv.indexing in {"explicit_node_indices", "sampled_node_indices"}:
        if fv.node_indices is None:
            raise ValueError(f"FMVP {fv.indexing} missing node_indices")
        idx = np.asarray(fv.node_indices, dtype=np.int64)
        if np.any(idx < 0) or np.any(idx >= node_count):
            raise ValueError("FMVP node_indices exceed FMMT topology node_count")
        out[idx] = raw_vals
        active[idx] = True
    elif fv.indexing == "source_nodes" and fv.artifact_identity_ids is not None:
        idx = np.asarray(fv.artifact_identity_ids, dtype=np.int64)
        if np.any(idx < 0) or np.any(idx >= node_count):
            raise ValueError("FMVP v6 source_nodes exceed FMMT topology node_count")
        out[idx] = raw_vals
        active[idx] = True
    elif fv.indexing in {"full_domain", "legacy_count_only"}:
        if raw_vals.shape[0] != node_count:
            raise ValueError(
                f"FMVP {fv.indexing} point_count ({raw_vals.shape[0]}) != mesh node_count ({node_count})"
            )
        out[:] = raw_vals
        active[:] = True
    else:
        raise ValueError(
            f"Unsupported FMVP indexing mode {fv.indexing!r} for nodal FEM topology"
        )
    return out, active


def _slice_tet4_plane_z(
    positions: NDArray[np.float64],
    tets: NDArray[np.uint32],
    z_plane: float,
    *nodal_fields: NDArray[Any],
) -> tuple[NDArray[np.float64], NDArray[np.uint32], list[NDArray[Any]]]:
    """Exact P1 plane-tetrahedron intersection at z = z_plane with edge deduplication."""
    z = positions[:, 2]
    # Perturb exact nodal hits slightly on sign classification while keeping exact t in [0, 1]
    eps = 1e-15 * max(1.0, float(np.ptp(z)))
    dz = z - z_plane

    edge_cache: dict[tuple[int, int], int] = {}
    cut_xy: list[tuple[float, float]] = []
    cut_fields: list[list[Any]] = [[] for _ in nodal_fields]
    triangles: list[tuple[int, int, int]] = []

    def _edge_vertex(u: int, v: int) -> int:
        a, b = (u, v) if u < v else (v, u)
        key = (a, b)
        if key in edge_cache:
            return edge_cache[key]
        dza = float(dz[a])
        dzb = float(dz[b])
        denom = dza - dzb
        t = 0.5 if abs(denom) <= 1e-30 else max(0.0, min(1.0, dza / denom))
        xy = (1.0 - t) * positions[a, :2] + t * positions[b, :2]
        vid = len(cut_xy)
        cut_xy.append((float(xy[0]), float(xy[1])))
        for f_idx, fld in enumerate(nodal_fields):
            cut_fields[f_idx].append((1.0 - t) * fld[a] + t * fld[b])
        edge_cache[key] = vid
        return vid

    tet_edges = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
    for tet in tets:
        n0, n1, n2, n3 = int(tet[0]), int(tet[1]), int(tet[2]), int(tet[3])
        nodes = (n0, n1, n2, n3)
        d = (float(dz[n0]), float(dz[n1]), float(dz[n2]), float(dz[n3]))
        if min(d) > eps or max(d) < -eps:
            continue
        pts: list[int] = []
        for i, j in tet_edges:
            di, dj = d[i], d[j]
            if (di <= eps and dj >= -eps) or (di >= -eps and dj <= eps):
                if abs(di - dj) <= eps and abs(di) > eps:
                    continue
                vid = _edge_vertex(nodes[i], nodes[j])
                if vid not in pts:
                    pts.append(vid)
        if len(pts) < 3:
            continue
        # Order polygon vertices counter-clockwise in (x, y)
        coords = np.array([cut_xy[p] for p in pts], dtype=np.float64)
        c = np.mean(coords, axis=0)
        angles = np.arctan2(coords[:, 1] - c[1], coords[:, 0] - c[0])
        order = np.argsort(angles)
        ordered = [pts[int(k)] for k in order]
        for k in range(1, len(ordered) - 1):
            p_a, p_b, p_c = ordered[0], ordered[k], ordered[k + 1]
            ca, cb, cc = cut_xy[p_a], cut_xy[p_b], cut_xy[p_c]
            area2 = (cb[0] - ca[0]) * (cc[1] - ca[1]) - (cb[1] - ca[1]) * (
                cc[0] - ca[0]
            )
            if area2 > 1e-30:
                triangles.append((p_a, p_b, p_c))
            elif area2 < -1e-30:
                triangles.append((p_a, p_c, p_b))

    if not triangles:
        raise ValueError(f"z_plane={z_plane} does not intersect any Tet4 elements")

    xy_arr = np.asarray(cut_xy, dtype=np.float64)
    pos_out = np.column_stack([xy_arr, np.full(xy_arr.shape[0], z_plane)])
    tri_arr = np.asarray(triangles, dtype=np.uint32)
    fields_out = [np.asarray(cf) for cf in cut_fields]
    return pos_out, tri_arr, fields_out


@dataclass(frozen=True)
class FemMeshModeCarrier:
    """Unstructured P1 FEM planar or volumetric mode carrier."""

    positions_m: NDArray[np.float64]  # (N, 3)
    equilibrium_m0: NDArray[np.float64]  # (N, 3) mapped to mesh nodes
    triangles: NDArray[np.uint32] | None = None  # (Nt, 3)
    tetrahedra: NDArray[np.uint32] | None = None  # (Ne, 4)
    active_nodes: NDArray[np.bool_] | None = None
    z_slice_m: float | None = None

    @classmethod
    def from_binary(
        cls,
        *,
        fmmt_bytes: bytes,
        equilibrium_fmvp_bytes: bytes,
        z_slice_m: float | None = None,
    ) -> "FemMeshModeCarrier":
        topo = decode_fmmt_topology(fmmt_bytes)
        eq_fv = decode_field_vector(equilibrium_fmvp_bytes)
        m0_nodes, active = _map_fmvp_to_mesh_nodes(
            eq_fv, topo.node_count, expect_complex=False
        )
        tets: NDArray[np.uint32] | None = None
        if topo.cell_types.size > 0:
            if not np.all(topo.cell_types == 1):
                raise ValueError(
                    "Only Tet4 P1 volumetric FEM cells (type=1) are supported for plane sectioning"
                )
            tets = topo.cell_nodes.reshape(-1, 4)

        tris: NDArray[np.uint32] | None = None
        if topo.facet_types.size > 0 and np.all(topo.facet_types == 1):
            tris = topo.facet_nodes.reshape(-1, 3)

        if tets is None and tris is None:
            raise ValueError(
                "FMMT topology contains neither Tet4 cells nor Tri3 facets"
            )
        return cls(
            positions_m=topo.positions_m,
            equilibrium_m0=m0_nodes,
            triangles=tris,
            tetrahedra=tets,
            active_nodes=active,
            z_slice_m=z_slice_m,
        )


# ── Planar Triangle Barycentric Lookup Accelerator ────────────────────────────


class _PlanarTriInterpolator:
    """Exact P1 triangle barycentric evaluator with uniform bounding-box grid index."""

    def __init__(
        self,
        xy: NDArray[np.float64],
        triangles: NDArray[np.uint32],
        active_nodes: NDArray[np.bool_] | None = None,
    ) -> None:
        tris = np.asarray(triangles, dtype=np.int64)
        if active_nodes is not None:
            valid_tri = (
                active_nodes[tris[:, 0]]
                & active_nodes[tris[:, 1]]
                & active_nodes[tris[:, 2]]
            )
            tris = tris[valid_tri]
        if tris.shape[0] == 0:
            raise ValueError("FEM planar support has zero active triangles")

        p0 = xy[tris[:, 0]]
        p1 = xy[tris[:, 1]]
        p2 = xy[tris[:, 2]]
        det = (p1[:, 0] - p0[:, 0]) * (p2[:, 1] - p0[:, 1]) - (
            p1[:, 1] - p0[:, 1]
        ) * (p2[:, 0] - p0[:, 0])
        non_deg = np.abs(det) > 1e-32
        tris = tris[non_deg]
        p0, p1, p2, det = p0[non_deg], p1[non_deg], p2[non_deg], det[non_deg]
        flip = det < 0.0
        if np.any(flip):
            tris[flip, 1], tris[flip, 2] = tris[flip, 2].copy(), tris[flip, 1].copy()
            p1[flip], p2[flip] = p2[flip].copy(), p1[flip].copy()
            det[flip] = -det[flip]

        self.xy = xy
        self.triangles = tris
        self.p0 = p0
        self.p1 = p1
        self.p2 = p2
        self.inv_det = 1.0 / det
        self.areas = 0.5 * det

        # Nodal lumped areas (exact P1 mass lumping: A_tri / 3 per vertex)
        nodal_area = np.zeros(xy.shape[0], dtype=np.float64)
        for c in range(3):
            np.add.at(nodal_area, tris[:, c], self.areas / 3.0)
        self.nodal_areas = nodal_area

        x_min, y_min = float(np.min(xy[:, 0])), float(np.min(xy[:, 1]))
        x_max, y_max = float(np.max(xy[:, 0])), float(np.max(xy[:, 1]))
        span_x = max(x_max - x_min, 1e-18)
        span_y = max(y_max - y_min, 1e-18)
        nb = max(8, min(64, int(math.sqrt(tris.shape[0]))))
        self._x_min = x_min
        self._y_min = y_min
        self._dx = span_x / nb
        self._dy = span_y / nb
        self._nb = nb

        bins: list[list[int]] = [[] for _ in range(nb * nb)]
        tri_xmin = np.minimum(np.minimum(p0[:, 0], p1[:, 0]), p2[:, 0])
        tri_xmax = np.maximum(np.maximum(p0[:, 0], p1[:, 0]), p2[:, 0])
        tri_ymin = np.minimum(np.minimum(p0[:, 1], p1[:, 1]), p2[:, 1])
        tri_ymax = np.maximum(np.maximum(p0[:, 1], p1[:, 1]), p2[:, 1])

        ix0 = np.clip(((tri_xmin - x_min) / self._dx).astype(int), 0, nb - 1)
        ix1 = np.clip(((tri_xmax - x_min) / self._dx).astype(int), 0, nb - 1)
        iy0 = np.clip(((tri_ymin - y_min) / self._dy).astype(int), 0, nb - 1)
        iy1 = np.clip(((tri_ymax - y_min) / self._dy).astype(int), 0, nb - 1)

        for tid in range(tris.shape[0]):
            for iy in range(int(iy0[tid]), int(iy1[tid]) + 1):
                base = iy * nb
                for ix in range(int(ix0[tid]), int(ix1[tid]) + 1):
                    bins[base + ix].append(tid)
        self._bins = [np.asarray(b, dtype=np.int64) for b in bins]

    def locate(
        self, qx: NDArray[np.float64], qy: NDArray[np.float64]
    ) -> tuple[NDArray[np.int64], NDArray[np.float64], NDArray[np.bool_]]:
        """Locate query points -> (tri_idx, bary_weights (M, 3), hit_mask (M,))."""
        qx_f = qx.ravel()
        qy_f = qy.ravel()
        m = qx_f.size
        tri_idx = np.full(m, -1, dtype=np.int64)
        bary = np.zeros((m, 3), dtype=np.float64)
        hit = np.zeros(m, dtype=bool)
        tol = -1e-9

        ix = ((qx_f - self._x_min) / self._dx).astype(int)
        iy = ((qy_f - self._y_min) / self._dy).astype(int)
        in_box = (ix >= 0) & (ix < self._nb) & (iy >= 0) & (iy < self._nb)

        for q in np.where(in_box)[0]:
            cands = self._bins[int(iy[q]) * self._nb + int(ix[q])]
            if cands.size == 0:
                continue
            px, py = float(qx_f[q]), float(qy_f[q])
            p0 = self.p0[cands]
            p1 = self.p1[cands]
            p2 = self.p2[cands]
            inv_d = self.inv_det[cands]
            l1 = ((p2[:, 1] - p0[:, 1]) * (px - p0[:, 0]) - (p2[:, 0] - p0[:, 0]) * (py - p0[:, 1])) * inv_d
            l2 = ((p0[:, 1] - p1[:, 1]) * (px - p0[:, 0]) - (p0[:, 0] - p1[:, 0]) * (py - p0[:, 1])) * inv_d
            l0 = 1.0 - l1 - l2
            inside = (l0 >= tol) & (l1 >= tol) & (l2 >= tol)
            if np.any(inside):
                k = int(np.argmax(inside))
                tri_idx[q] = int(cands[k])
                bary[q, 0] = float(l0[k])
                bary[q, 1] = float(l1[k])
                bary[q, 2] = float(l2[k])
                hit[q] = True
        return tri_idx, bary, hit

    def evaluate(
        self,
        nodal_values: NDArray[Any],
        tri_idx: NDArray[np.int64],
        bary: NDArray[np.float64],
        hit: NDArray[np.bool_],
        out_shape: tuple[int, ...],
    ) -> NDArray[Any]:
        trailing = nodal_values.shape[1:]
        out = np.zeros((hit.size, *trailing), dtype=nodal_values.dtype)
        if np.any(hit):
            t_hit = tri_idx[hit]
            verts = self.triangles[t_hit]
            w = bary[hit]
            if trailing:
                w0 = w[:, 0][:, None]
                w1 = w[:, 1][:, None]
                w2 = w[:, 2][:, None]
            else:
                w0, w1, w2 = w[:, 0], w[:, 1], w[:, 2]
            out[hit] = (
                w0 * nodal_values[verts[:, 0]]
                + w1 * nodal_values[verts[:, 1]]
                + w2 * nodal_values[verts[:, 2]]
            )
        return out.reshape((*out_shape, *trailing))


# ── Physical-Coordinate Structured FDM Bilinear Interpolator ──────────────────


class _FdmBilinearGrid:
    """Physical-coordinate bilinear interpolator over cell- or node-centered 2D grids."""

    def __init__(
        self,
        x_coords_m: NDArray[np.floating],
        y_coords_m: NDArray[np.floating],
        shape_yx: tuple[int, int],
        active_mask: NDArray[np.bool_] | None = None,
    ) -> None:
        ny, nx = shape_yx
        x_arr = np.asarray(x_coords_m, dtype=np.float64)
        y_arr = np.asarray(y_coords_m, dtype=np.float64)
        if x_arr.ndim == 1 and y_arr.ndim == 1:
            if x_arr.size != nx or y_arr.size != ny:
                raise ValueError(
                    f"1D x ({x_arr.size}), y ({y_arr.size}) do not match (Ny={ny}, Nx={nx})"
                )
            x_1d = x_arr
            y_1d = y_arr
            xx, yy = np.meshgrid(x_1d, y_1d, indexing="xy")
        elif x_arr.ndim == 2 and y_arr.ndim == 2:
            if x_arr.shape != (ny, nx) or y_arr.shape != (ny, nx):
                raise ValueError(
                    f"2D x {x_arr.shape}, y {y_arr.shape} do not match (Ny={ny}, Nx={nx})"
                )
            x_1d = x_arr[0, :]
            y_1d = y_arr[:, 0]
            xx, yy = x_arr, y_arr
        else:
            raise ValueError("x_coords_m and y_coords_m must both be 1D or both 2D")

        if nx < 2 or ny < 2:
            raise ValueError("FDM planar grid requires at least 2 x 2 samples")
        dx_steps = np.diff(x_1d)
        dy_steps = np.diff(y_1d)
        if np.any(dx_steps <= 0.0) or np.any(dy_steps <= 0.0):
            raise ValueError("FDM x_coords_m and y_coords_m must be strictly increasing")

        self.ny = ny
        self.nx = nx
        self.x_1d = x_1d
        self.y_1d = y_1d
        self.xx = xx
        self.yy = yy
        self.dx = float(np.median(dx_steps))
        self.dy = float(np.median(dy_steps))
        self.cell_area = self.dx * self.dy
        if active_mask is None:
            self.mask = np.ones((ny, nx), dtype=bool)
        else:
            m = np.asarray(active_mask, dtype=bool)
            if m.shape != (ny, nx):
                raise ValueError(
                    f"active_mask shape {m.shape} does not match (Ny={ny}, Nx={nx})"
                )
            self.mask = m

    def evaluate(
        self,
        field_2d: NDArray[Any],
        qx: NDArray[np.float64],
        qy: NDArray[np.float64],
    ) -> tuple[NDArray[Any], NDArray[np.bool_]]:
        """Bilinearly interpolate ``field_2d`` (Ny, Nx[, C]) at physical (qx, qy)."""
        out_shape = qx.shape
        qx_f = qx.ravel()
        qy_f = qy.ravel()

        in_bounds = (
            (qx_f >= self.x_1d[0] - 1e-18)
            & (qx_f <= self.x_1d[-1] + 1e-18)
            & (qy_f >= self.y_1d[0] - 1e-18)
            & (qy_f <= self.y_1d[-1] + 1e-18)
        )
        qx_c = np.clip(qx_f, self.x_1d[0], self.x_1d[-1])
        qy_c = np.clip(qy_f, self.y_1d[0], self.y_1d[-1])

        ix = np.clip(np.searchsorted(self.x_1d, qx_c, side="right") - 1, 0, self.nx - 2)
        iy = np.clip(np.searchsorted(self.y_1d, qy_c, side="right") - 1, 0, self.ny - 2)

        x0 = self.x_1d[ix]
        x1 = self.x_1d[ix + 1]
        y0 = self.y_1d[iy]
        y1 = self.y_1d[iy + 1]
        tx = np.clip((qx_c - x0) / np.maximum(x1 - x0, 1e-30), 0.0, 1.0)
        ty = np.clip((qy_c - y0) / np.maximum(y1 - y0, 1e-30), 0.0, 1.0)

        m00 = self.mask[iy, ix]
        m10 = self.mask[iy, ix + 1]
        m01 = self.mask[iy + 1, ix]
        m11 = self.mask[iy + 1, ix + 1]
        # Require all 4 surrounding grid corners active (4-corner plaquette ownership)
        valid = in_bounds & m00 & m10 & m01 & m11

        trailing = field_2d.shape[2:]
        w00 = (1.0 - tx) * (1.0 - ty)
        w10 = tx * (1.0 - ty)
        w01 = (1.0 - tx) * ty
        w11 = tx * ty
        if trailing:
            w00, w10, w01, w11 = (
                w00[:, None],
                w10[:, None],
                w01[:, None],
                w11[:, None],
            )

        vals = (
            w00 * field_2d[iy, ix]
            + w10 * field_2d[iy, ix + 1]
            + w01 * field_2d[iy + 1, ix]
            + w11 * field_2d[iy + 1, ix + 1]
        )
        out = np.zeros_like(vals)
        out[valid] = vals[valid]
        return out.reshape((*out_shape, *trailing)), valid.reshape(out_shape)


# ── Berg–Lüscher Solid-Angle Charge & Tangent Basis ───────────────────────────


def _normalize_unit_vectors(
    vec: NDArray[np.floating],
    active: NDArray[np.bool_],
) -> NDArray[np.float64]:
    arr = np.asarray(vec, dtype=np.float64)
    if not np.all(np.isfinite(arr[active])):
        raise ValueError("magnetization contains NaN or Inf values on active domain")
    norms = np.linalg.norm(arr, axis=-1)
    out = np.zeros_like(arr, dtype=np.float64)
    good = active & (norms > 1e-12)
    out[good] = arr[good] / norms[good][..., None]
    return out


def _berg_luscher_triangles(
    p0: NDArray[np.float64],
    p1: NDArray[np.float64],
    p2: NDArray[np.float64],
) -> tuple[float, TopologicalTrustLiteral]:
    """Compute oriented Berg–Lüscher topological charge over oriented triangles (0940)."""
    if p0.shape[0] == 0:
        return 0.0, "Unavailable"
    ab = np.einsum("ij,ij->i", p0, p1)
    bc = np.einsum("ij,ij->i", p1, p2)
    ca = np.einsum("ij,ij->i", p2, p0)
    angles = [np.arccos(np.clip(d, -1.0, 1.0)) for d in (ab, bc, ca)]
    if any(bool(np.any(math.pi - ang <= 1e-8)) for ang in angles):
        return float("nan"), "Unavailable"
    num = np.einsum("ij,ij->i", p0, np.cross(p1, p2))
    den = 1.0 + ab + bc + ca
    if bool(np.any((np.abs(num) <= 1e-14) & (np.abs(den) <= 1e-14))):
        return float("nan"), "Unavailable"
    under_resolved = any(bool(np.any(ang >= 0.5 * math.pi)) for ang in angles)
    omega = 2.0 * np.arctan2(num, den)
    q = float(math.fsum(omega.tolist()) / (4.0 * math.pi))
    return q, ("Diagnostic" if under_resolved else "Qualified")


def build_local_tangent_basis(
    m0: NDArray[np.floating],
    x_coords_m: NDArray[np.floating],
    y_coords_m: NDArray[np.floating],
    *,
    center_xy_m: tuple[float, float] = (0.0, 0.0),
    vorticity: int = 1,
    helicity_rad: float = 0.0,
    polarity: int = 1,
    active_mask: NDArray[np.bool_] | None = None,
    pole_sin_theta_tol: float = 1.0e-3,
) -> LocalTangentBasis:
    """Construct right-handed spherical & stereographic tangent frames (1080 Eq. 2.2).

    Produces both:
    - The spherical tangent frame ``(e_theta, e_phi)`` (accessible as ``(e1, e2)`` and
      ``(e_theta, e_phi)``) with explicit pole mask ``chi_pole = Theta(sin(theta_0) - eps_pole)``
      and smooth azimuthal continuation ``phi_0 = W * varphi + gamma_hel`` at ``theta_0 in {0, pi}``;
    - The continuous stereographic tangent frame ``(stereographic_e1, stereographic_e2)`` smooth
      ($C^\\infty$) across the core pole ``m_{0,z} = P in {+1, -1}`` and satisfying the exact
      gauge identity ``(e_1,st + i e_2,st) = P * exp(i * P * phi_0) * (e_theta + i e_phi)``.
    """
    p_sign = -1 if polarity < 0 else 1
    p_f = float(p_sign)
    m0_arr = np.asarray(m0, dtype=np.float64)
    if m0_arr.shape[-1] != 3:
        raise ValueError(f"m0 must have trailing dimension 3, got {m0_arr.shape}")
    spatial_shape = m0_arr.shape[:-1]
    xx = np.broadcast_to(np.asarray(x_coords_m, dtype=np.float64), spatial_shape)
    yy = np.broadcast_to(np.asarray(y_coords_m, dtype=np.float64), spatial_shape)
    act = (
        np.ones(spatial_shape, dtype=bool)
        if active_mask is None
        else np.broadcast_to(np.asarray(active_mask, dtype=bool), spatial_shape)
    )

    m0_u = _normalize_unit_vectors(m0_arr, act)
    mx = m0_u[..., 0]
    my = m0_u[..., 1]
    mz = m0_u[..., 2]

    sin_t = np.hypot(mx, my)
    pole_mask = act & (sin_t <= pole_sin_theta_tol)
    chi_pole = np.where(act & (~pole_mask), 1.0, 0.0)

    varphi = np.arctan2(yy - center_xy_m[1], xx - center_xy_m[0])
    phi_cont_model = (
        (float(vorticity) * varphi + float(helicity_rad))
        if vorticity != 0
        else np.zeros_like(varphi)
    )
    raw_phi = np.arctan2(my, mx)
    phi_0 = np.where(pole_mask, phi_cont_model, raw_phi)

    cos_p = np.cos(phi_0)
    sin_p = np.sin(phi_0)
    cos_t_pole = np.where(mz >= 0.0, 1.0, -1.0)
    cos_t = np.where(pole_mask, cos_t_pole, mz)
    sin_t_eff = np.where(pole_mask, 0.0, sin_t)

    e1 = np.stack([cos_t * cos_p, cos_t * sin_p, -sin_t_eff], axis=-1)
    e2 = np.stack([-sin_p, cos_p, np.zeros_like(mz)], axis=-1)
    m0_eff = np.where(
        pole_mask[..., None],
        np.stack([np.zeros_like(mz), np.zeros_like(mz), cos_t_pole], axis=-1),
        m0_u,
    )

    # Geodesic stereographic frame (C^infty at core pole m_{0,z} = P; continued at antipodal pole)
    mx_eff = m0_eff[..., 0]
    my_eff = m0_eff[..., 1]
    mz_eff = m0_eff[..., 2]
    denom = 1.0 + p_f * mz_eff
    antipodal = denom <= 0.5 * (pole_sin_theta_tol ** 2)
    safe_denom = np.where(antipodal, 1.0, denom)
    st_e1_cart = np.stack(
        [
            1.0 - (mx_eff * mx_eff) / safe_denom,
            -(mx_eff * my_eff) / safe_denom,
            -p_f * mx_eff,
        ],
        axis=-1,
    )
    st_e2_cart = np.stack(
        [
            -p_f * (mx_eff * my_eff) / safe_denom,
            p_f * (1.0 - (my_eff * my_eff) / safe_denom),
            -my_eff,
        ],
        axis=-1,
    )
    st_e1_sph = p_f * cos_p[..., None] * e1 - sin_p[..., None] * e2
    st_e2_sph = sin_p[..., None] * e1 + p_f * cos_p[..., None] * e2
    st_e1 = np.where(antipodal[..., None], st_e1_sph, st_e1_cart)
    st_e2 = np.where(antipodal[..., None], st_e2_sph, st_e2_cart)

    e1 = np.where(act[..., None], e1, 0.0)
    e2 = np.where(act[..., None], e2, 0.0)
    m0_eff = np.where(act[..., None], m0_eff, 0.0)
    st_e1 = np.where(act[..., None], st_e1, 0.0)
    st_e2 = np.where(act[..., None], st_e2, 0.0)
    return LocalTangentBasis(
        e1=e1,
        e2=e2,
        m0_unit=m0_eff,
        pole_mask=pole_mask,
        phi_0_continued=phi_0,
        chi_pole=chi_pole,
        stereographic_e1=st_e1,
        stereographic_e2=st_e2,
        polarity=p_sign,
    )


# ── Equilibrium Invariants Extractor ──────────────────────────────────────────


def compute_equilibrium_texture_invariants(
    m0: NDArray[np.floating] | None = None,
    *,
    x_coords_m: NDArray[np.floating] | None = None,
    y_coords_m: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    fem_carrier: FemMeshModeCarrier | None = None,
    manual_center_xy_m: tuple[float, float] | None = None,
) -> EquilibriumTextureInvariants:
    """Compute equilibrium topological invariants ``(Q, P, C, W, gamma_hel, R_0, r_core)``."""
    if fem_carrier is not None:
        if fem_carrier.triangles is not None:
            pos = fem_carrier.positions_m
            tris = fem_carrier.triangles
            m0_nodes = fem_carrier.equilibrium_m0
            act_nodes = (
                np.ones(pos.shape[0], dtype=bool)
                if fem_carrier.active_nodes is None
                else fem_carrier.active_nodes
            )
        else:
            assert fem_carrier.tetrahedra is not None
            z_mid = (
                fem_carrier.z_slice_m
                if fem_carrier.z_slice_m is not None
                else float(0.5 * (np.min(fem_carrier.positions_m[:, 2]) + np.max(fem_carrier.positions_m[:, 2])))
            )
            pos, tris, [m0_nodes] = _slice_tet4_plane_z(
                fem_carrier.positions_m,
                fem_carrier.tetrahedra,
                z_mid,
                fem_carrier.equilibrium_m0,
            )
            act_nodes = np.ones(pos.shape[0], dtype=bool)

        interp = _PlanarTriInterpolator(pos[:, :2], tris, act_nodes)
        m0_u = _normalize_unit_vectors(m0_nodes, act_nodes)
        t_arr = interp.triangles
        q_val, trust = _berg_luscher_triangles(
            m0_u[t_arr[:, 0]], m0_u[t_arr[:, 1]], m0_u[t_arr[:, 2]]
        )
        px = pos[act_nodes, 0]
        py = pos[act_nodes, 1]
        weights_pt = interp.nodal_areas[act_nodes]
        m_pts = m0_u[act_nodes]

        def _eval_m0_polar(qx: NDArray[np.float64], qy: NDArray[np.float64]):
            ti, bw, h = interp.locate(qx, qy)
            return interp.evaluate(m0_u, ti, bw, h, qx.shape), h.reshape(qx.shape)

    else:
        if m0 is None or x_coords_m is None or y_coords_m is None:
            raise ValueError(
                "m0, x_coords_m, and y_coords_m are required when fem_carrier is None"
            )
        m0_arr = np.asarray(m0, dtype=np.float64)
        if m0_arr.ndim == 4:
            # Take midplane for planar topological invariants
            mid = m0_arr.shape[0] // 2
            m0_2d = m0_arr[mid]
            mask_2d = (
                None
                if active_mask is None
                else (
                    np.asarray(active_mask, dtype=bool)[mid]
                    if np.asarray(active_mask).ndim == 3
                    else np.asarray(active_mask, dtype=bool)
                )
            )
        elif m0_arr.ndim == 3:
            m0_2d = m0_arr
            mask_2d = (
                None
                if active_mask is None
                else np.asarray(active_mask, dtype=bool)
            )
        else:
            raise ValueError(
                f"FDM equilibrium m0 must have shape (Ny, Nx, 3) or (Nz, Ny, Nx, 3), got {m0_arr.shape}"
            )

        grid = _FdmBilinearGrid(
            x_coords_m, y_coords_m, m0_2d.shape[:2], active_mask=mask_2d
        )
        m0_u = _normalize_unit_vectors(m0_2d, grid.mask)

        # Build active 4-corner plaquette triangles (2 oriented triangles per active cell)
        m_act = grid.mask
        plaq = m_act[:-1, :-1] & m_act[:-1, 1:] & m_act[1:, 1:] & m_act[1:, :-1]
        p00 = m0_u[:-1, :-1][plaq]
        p10 = m0_u[:-1, 1:][plaq]
        p11 = m0_u[1:, 1:][plaq]
        p01 = m0_u[1:, :-1][plaq]
        tri_a = np.concatenate([p00, p00], axis=0)
        tri_b = np.concatenate([p10, p11], axis=0)
        tri_c = np.concatenate([p11, p01], axis=0)
        q_val, trust = _berg_luscher_triangles(tri_a, tri_b, tri_c)

        px = grid.xx[grid.mask]
        py = grid.yy[grid.mask]
        weights_pt = np.full(px.size, grid.cell_area, dtype=np.float64)
        m_pts = m0_u[grid.mask]

        def _eval_m0_polar(qx: NDArray[np.float64], qy: NDArray[np.float64]):
            return grid.evaluate(m0_u, qx, qy)

    # Determine outer-rim background magnetization
    dom_cx = float(np.average(px, weights=weights_pt))
    dom_cy = float(np.average(py, weights=weights_pt))
    r_dom = np.hypot(px - dom_cx, py - dom_cy)
    r_dom_max = float(np.max(r_dom))
    rim_sel = r_dom >= 0.82 * r_dom_max
    mz_pts = m_pts[:, 2]
    mz_bg = float(np.median(mz_pts[rim_sel])) if np.any(rim_sel) else 0.0

    # Core deviation profile: [0, 1] peaking where spin opposes background (skyrmion)
    # or turns out-of-plane from in-plane background (vortex)
    if abs(mz_bg) > 0.5:
        bg_sign = 1.0 if mz_bg > 0.0 else -1.0
        core_dev = np.clip(0.5 * (1.0 - bg_sign * mz_pts), 0.0, 1.0)
    else:
        core_dev = np.abs(mz_pts)

    max_dev = float(np.max(core_dev)) if core_dev.size else 0.0
    if max_dev < 0.35:
        cx_0 = manual_center_xy_m[0] if manual_center_xy_m is not None else dom_cx
        cy_0 = manual_center_xy_m[1] if manual_center_xy_m is not None else dom_cy
        return EquilibriumTextureInvariants(
            Q=q_val,
            trust=trust,
            P=0,
            C=0,
            W=0,
            helicity_rad=0.0,
            texture_class="Uniform / Trivial",
            center_xy_m=(cx_0, cy_0),
            core_radius_m=0.0,
            multi_core_detected=False,
        )

    # Candidate global weighted center vs localized peak center
    w_global = (core_dev ** 4) * weights_pt
    w_sum = float(np.sum(w_global))
    gx = float(np.sum(px * w_global) / w_sum)
    gy = float(np.sum(py * w_global) / w_sum)

    # Check value at global center (distinguishes Skyrmionium ring from single/multi-core!)
    g_val_arr, g_hit = _eval_m0_polar(
        np.array([[gx]], dtype=np.float64), np.array([[gy]], dtype=np.float64)
    )
    mz_at_global = float(g_val_arr[0, 0, 2]) if bool(g_hit[0, 0]) else 0.0

    is_skyrmionium = False
    if abs(mz_bg) > 0.5 and (mz_at_global * mz_bg) > 0.5 and abs(q_val) < 0.25:
        # Check if core_dev forms a closed azimuthal ring around (gx, gy)
        r_from_g = np.hypot(px - gx, py - gy)
        r_ring = float(np.sum(r_from_g * w_global) / w_sum)
        phis_chk = np.linspace(-math.pi, math.pi, 64, endpoint=False)
        rx_chk = gx + r_ring * np.cos(phis_chk)
        ry_chk = gy + r_ring * np.sin(phis_chk)
        ring_m, ring_h = _eval_m0_polar(rx_chk, ry_chk)
        if np.mean(ring_h) > 0.9:
            ring_dev = 0.5 * (1.0 - (1.0 if mz_bg > 0.0 else -1.0) * ring_m[:, 2])
            if float(np.mean(ring_dev > 0.5)) > 0.85:
                is_skyrmionium = True

    multi_core = False
    secondary_dist: float | None = None

    if manual_center_xy_m is not None:
        cx_0, cy_0 = manual_center_xy_m
    elif is_skyrmionium:
        cx_0, cy_0 = gx, gy
    else:
        # Localize around primary extremum so multi-core setups do not average two separate cores!
        idx_peak = int(np.argmax(core_dev))
        px_0, py_0 = float(px[idx_peak]), float(py[idx_peak])
        local_rad = max(0.30 * r_dom_max, 25.0e-9)
        near = np.hypot(px - px_0, py - py_0) <= local_rad
        if abs(mz_bg) <= 0.5:
            peak_pol = 1.0 if float(mz_pts[idx_peak]) >= 0.0 else -1.0
            w_loc = (np.maximum(peak_pol * mz_pts[near], 0.0) ** 4) * weights_pt[near]
        else:
            w_loc = (core_dev[near] ** 4) * weights_pt[near]
        wl_sum = float(np.sum(w_loc))
        cx_0 = float(np.sum(px[near] * w_loc) / wl_sum) if wl_sum > 1e-30 else px_0
        cy_0 = float(np.sum(py[near] * w_loc) / wl_sum) if wl_sum > 1e-30 else py_0

    r_rel = np.hypot(px - cx_0, py - cy_0)
    if is_skyrmionium:
        core_radius_m = float(np.sum(r_rel * w_global) / w_sum)
    else:
        local_mask = r_rel <= max(0.35 * r_dom_max, 30.0e-9)
        w_core = (core_dev[local_mask] ** 4) * weights_pt[local_mask]
        wc_sum = float(np.sum(w_core))
        r_rms = (
            math.sqrt(max(0.0, float(np.sum(w_core * (r_rel[local_mask] ** 2)) / wc_sum)))
            if wc_sum > 1e-30
            else 10.0e-9
        )
        # Estimate mz=0 crossing radius when out-of-plane background opposes core
        if abs(mz_bg) > 0.5:
            crossing_pts = np.abs(mz_pts[local_mask]) < 0.20
            core_radius_m = (
                float(np.median(r_rel[local_mask][crossing_pts]))
                if np.any(crossing_pts)
                else math.sqrt(2.0) * r_rms
            )
        else:
            core_radius_m = r_rms

        excl_r = max(3.2 * max(core_radius_m, r_rms), 25.0e-9)
        far = (r_rel > excl_r) & (core_dev >= 0.50)
        if np.any(far):
            multi_core = True
            secondary_dist = float(np.min(r_rel[far]))

    # Core polarity P at center_xy_m
    c_val_arr, c_hit = _eval_m0_polar(
        np.array([[cx_0]], dtype=np.float64), np.array([[cy_0]], dtype=np.float64)
    )
    if bool(c_hit[0, 0]):
        mz_center = float(c_val_arr[0, 0, 2])
    else:
        nearest = int(np.argmin(r_rel))
        mz_center = float(mz_pts[nearest])
    polarity = 1 if mz_center > 0.15 else (-1 if mz_center < -0.15 else 0)

    # Winding W & Helicity gamma_hel on optimal high-in-plane contour around (cx_0, cy_0)
    max_probe_r = (
        min(0.45 * secondary_dist, 0.90 * r_dom_max)
        if (multi_core and secondary_dist is not None)
        else 0.85 * r_dom_max
    )
    probe_radii = np.linspace(max(4.0e-9, 0.4 * core_radius_m), max(8.0e-9, max_probe_r), 24)
    probe_phis = np.linspace(-math.pi, math.pi, 256, endpoint=False)
    cos_ph = np.cos(probe_phis)[None, :]
    sin_ph = np.sin(probe_phis)[None, :]
    qx_p = cx_0 + probe_radii[:, None] * cos_ph
    qy_p = cy_0 + probe_radii[:, None] * sin_ph
    m_rings, h_rings = _eval_m0_polar(qx_p, qy_p)
    m_perp_rings = np.hypot(m_rings[..., 0], m_rings[..., 1])
    full_rings = np.mean(h_rings, axis=1) > 0.98
    ring_scores = np.where(full_rings, np.mean(m_perp_rings, axis=1), -1.0)

    if float(np.max(ring_scores)) > 0.15:
        best_ir = int(np.argmax(ring_scores))
        candidate_irs = [
            ir
            for ir in (max(0, best_ir - 1), best_ir, min(len(probe_radii) - 1, best_ir + 1))
            if ring_scores[ir] > 0.15
        ]
        windings: list[int] = []
        for ir in candidate_irs:
            phi_ring = np.arctan2(m_rings[ir, :, 1], m_rings[ir, :, 0])
            dphi = np.arctan2(
                np.sin(np.roll(phi_ring, -1) - phi_ring),
                np.cos(np.roll(phi_ring, -1) - phi_ring),
            )
            windings.append(int(round(float(np.sum(dphi)) / (2.0 * math.pi))))
        vorticity = windings[len(windings) // 2]
        if len(set(windings)) > 1 and trust == "Qualified":
            trust = "Diagnostic"

        phi_best = np.arctan2(m_rings[best_ir, :, 1], m_rings[best_ir, :, 0])
        mp_best = m_perp_rings[best_ir]
        diff_ang = phi_best - float(vorticity) * probe_phis
        helicity_rad = float(
            math.atan2(
                float(np.sum(mp_best * np.sin(diff_ang))),
                float(np.sum(mp_best * np.cos(diff_ang))),
            )
        )
    else:
        vorticity = 0
        helicity_rad = 0.0

    sin_g = math.sin(helicity_rad)
    chirality = 1 if sin_g > 0.25 else (-1 if sin_g < -0.25 else 0)

    # Canonical texture family classification
    if multi_core and manual_center_xy_m is None:
        tex_class = "Multi-Core / Hybrid"
    elif is_skyrmionium:
        tex_class = "Skyrmionium"
    elif abs(q_val) >= 0.72:
        if abs(mz_bg) < 0.30:
            tex_class = "Bimeron"
        elif vorticity < 0:
            tex_class = "Antiskyrmion"
        elif abs(math.cos(helicity_rad)) >= math.cos(math.pi / 4.0):
            tex_class = "Néel Skyrmion"
        else:
            tex_class = "Bloch Skyrmion"
    elif 0.25 <= abs(q_val) < 0.72:
        tex_class = "Antivortex" if vorticity < 0 else "Vortex"
    else:
        tex_class = "Multi-Core / Hybrid" if vorticity != 0 else "Uniform / Trivial"

    return EquilibriumTextureInvariants(
        Q=q_val,
        trust=trust,
        P=polarity,
        C=chirality,
        W=vorticity,
        helicity_rad=helicity_rad,
        texture_class=tex_class,
        center_xy_m=(cx_0, cy_0),
        core_radius_m=core_radius_m,
        multi_core_detected=multi_core,
        secondary_core_distance_m=secondary_dist,
    )


# ── Radial Node Counter & Cylindrical Harmonics ───────────────────────────────


def _count_radial_nodes(
    r_m: NDArray[np.float64],
    c_profile: NDArray[np.complex128],
    noise_rel: float,
) -> tuple[int, tuple[float, ...]]:
    """Count genuine interior radial nodes of ``c_profile(r)`` with envelope & phase checks."""
    amp = np.abs(c_profile)
    peak = float(np.max(amp))
    if peak <= 1e-30:
        return 0, ()

    # Principal phase axis maximising projected real energy
    re = c_profile.real
    im = c_profile.imag
    theta_0 = 0.5 * math.atan2(
        float(np.sum(2.0 * re * im * r_m)),
        float(np.sum((re * re - im * im) * r_m)),
    )
    rot = c_profile * complex(math.cos(-theta_0), math.sin(-theta_0))
    s = rot.real
    lobe_thresh = noise_rel * peak

    # Find significant sign changes of s(r)
    raw_crossings: list[int] = []
    last_nonzero_idx: int | None = None
    for i in range(s.size):
        if abs(float(s[i])) <= 1e-14 * peak:
            continue
        if last_nonzero_idx is not None and float(s[last_nonzero_idx]) * float(s[i]) < 0.0:
            raw_crossings.append(last_nonzero_idx)
        last_nonzero_idx = i

    if not raw_crossings:
        return 0, ()

    # Filter crossings so every accepted node separates two lobes >= lobe_thresh
    # AND exhibits a genuine envelope dip (< 0.5 * min(left_lobe, right_lobe))
    accepted_indices: list[int] = []
    prev_bound = 0
    for idx_pos, c_idx in enumerate(raw_crossings):
        next_bound = (
            raw_crossings[idx_pos + 1] + 1
            if idx_pos + 1 < len(raw_crossings)
            else s.size
        )
        left_peak = float(np.max(amp[prev_bound : c_idx + 1]))
        right_peak = float(np.max(amp[c_idx + 1 : next_bound]))
        win_lo = max(0, c_idx - 2)
        win_hi = min(s.size, c_idx + 4)
        local_min = float(np.min(amp[win_lo:win_hi]))
        if left_peak >= lobe_thresh and right_peak >= lobe_thresh:
            if local_min <= 0.55 * min(left_peak, right_peak):
                accepted_indices.append(c_idx)
                prev_bound = c_idx + 1

    node_radii: list[float] = []
    for c_idx in accepted_indices:
        j = min(c_idx + 1, s.size - 1)
        s0, s1 = float(s[c_idx]), float(s[j])
        denom = abs(s0) + abs(s1)
        frac = abs(s0) / denom if denom > 1e-30 else 0.5
        r_node = float(r_m[c_idx] + frac * (r_m[j] - r_m[c_idx]))
        node_radii.append(r_node)

    return len(node_radii), tuple(node_radii)


def _coerce_complex_mode_array(raw: NDArray[Any]) -> NDArray[np.complex128]:
    arr = np.asarray(raw)
    if np.iscomplexobj(arr):
        if arr.shape[-1] != 3:
            raise ValueError(
                f"complex mode_field must have trailing axis 3, got {arr.shape}"
            )
        out = arr.astype(np.complex128, copy=False)
    else:
        f_arr = arr.astype(np.float64, copy=False)
        if f_arr.shape[-1] == 6:
            out = f_arr[..., 0::2] + 1j * f_arr[..., 1::2]
        elif f_arr.shape[-1] == 3:
            out = f_arr.astype(np.complex128)
        else:
            raise ValueError(
                f"real mode_field must have trailing axis 6 (interleaved re/im) or 3, got {f_arr.shape}"
            )
    if not np.all(np.isfinite(out.real)) or not np.all(np.isfinite(out.imag)):
        raise ValueError("mode_field contains NaN or Inf values")
    return out


# ── Main Public Classifier & Analytical Gyrotropic Helper ────────────────────


def compute_analytical_gyrotropic_frequency_hz(
    *,
    kappa_n_per_m: float,
    ms_a_per_m: float,
    thickness_m: float,
    q_top: float,
    gamma_0: float = DEFAULT_GAMMA_0,
) -> AnalyticalGyrotropicReference:
    """Return ``f_{G_0} = kappa / (2 * pi * |G_z|)`` tagged ``ANALYTIC MODEL`` (1080 Eq. 2.4)."""
    for name, val in (
        ("kappa_n_per_m", kappa_n_per_m),
        ("ms_a_per_m", ms_a_per_m),
        ("thickness_m", thickness_m),
        ("gamma_0", gamma_0),
    ):
        if not math.isfinite(val) or val <= 0.0:
            raise ValueError(f"{name} must be finite and positive")
    if not math.isfinite(q_top) or abs(q_top) <= 1e-9:
        raise ValueError("q_top must be finite and non-zero")
    g_z = -(4.0 * math.pi * MU_0 * ms_a_per_m * thickness_m / gamma_0) * q_top
    f_g0 = kappa_n_per_m / (2.0 * math.pi * abs(g_z))
    return AnalyticalGyrotropicReference(
        frequency_hz=float(f_g0),
        gyrocoupling_z_n_s_per_m=float(g_z),
        kappa_n_per_m=float(kappa_n_per_m),
        q_top=float(q_top),
    )


def classify_topological_modes(
    modes: Sequence[TopologicalModeInput],
    *,
    equilibrium: NDArray[np.floating] | None = None,
    x_coords_m: NDArray[np.floating] | None = None,
    y_coords_m: NDArray[np.floating] | None = None,
    z_coords_m: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    fem_carrier: FemMeshModeCarrier | None = None,
    selection: Mapping[str, Any] | Any | None = None,
    config: TopologicalModeConfig | None = None,
) -> TopologicalModeClassificationResult:
    """Classify spin-wave modes around an equilibrium topological texture (1080 §2–5)."""
    cfg = config if config is not None else TopologicalModeConfig()
    if not modes:
        raise ValueError("modes sequence must contain at least one TopologicalModeInput")

    # Resolve manual or tracked core center override from selection or config
    manual_center: tuple[float, float] | None = cfg.center_xy_m
    if manual_center is None and selection is not None:
        if isinstance(selection, Mapping):
            c_raw = selection.get("center_xy_m") or selection.get("center_m")
            if c_raw is not None and len(c_raw) >= 2:
                manual_center = (float(c_raw[0]), float(c_raw[1]))
        elif hasattr(selection, "center_m"):
            cm = getattr(selection, "center_m")
            if cm is not None and len(cm) >= 2:
                manual_center = (float(cm[0]), float(cm[1]))

    invariants = compute_equilibrium_texture_invariants(
        equilibrium,
        x_coords_m=x_coords_m,
        y_coords_m=y_coords_m,
        active_mask=active_mask,
        fem_carrier=fem_carrier,
        manual_center_xy_m=manual_center,
    )
    cx_0, cy_0 = invariants.center_xy_m
    warnings_list: list[str] = []

    # Prepare discretization evaluator
    is_3d = False
    nz_layers = 1
    z_vals_m = np.array([0.0], dtype=np.float64)

    if fem_carrier is not None:
        discretization: Literal["fdm", "fem"] = "fem"
        if fem_carrier.triangles is not None:
            fem_pos = fem_carrier.positions_m
            fem_tris = fem_carrier.triangles
            fem_m0 = fem_carrier.equilibrium_m0
            fem_act = (
                np.ones(fem_pos.shape[0], dtype=bool)
                if fem_carrier.active_nodes is None
                else fem_carrier.active_nodes
            )
            tet_slice_z: float | None = None
        else:
            assert fem_carrier.tetrahedra is not None
            tet_slice_z = (
                fem_carrier.z_slice_m
                if fem_carrier.z_slice_m is not None
                else float(
                    0.5
                    * (
                        np.min(fem_carrier.positions_m[:, 2])
                        + np.max(fem_carrier.positions_m[:, 2])
                    )
                )
            )
            fem_pos, fem_tris, [fem_m0] = _slice_tet4_plane_z(
                fem_carrier.positions_m,
                fem_carrier.tetrahedra,
                tet_slice_z,
                fem_carrier.equilibrium_m0,
            )
            fem_act = np.ones(fem_pos.shape[0], dtype=bool)

        tri_interp = _PlanarTriInterpolator(fem_pos[:, :2], fem_tris, fem_act)
        fem_basis = build_local_tangent_basis(
            fem_m0,
            fem_pos[:, 0],
            fem_pos[:, 1],
            center_xy_m=(cx_0, cy_0),
            vorticity=invariants.W,
            helicity_rad=invariants.helicity_rad,
            polarity=invariants.P if invariants.P != 0 else 1,
            active_mask=fem_act,
            pole_sin_theta_tol=cfg.pole_sin_theta_tol,
        )
        r_all = np.hypot(fem_pos[fem_act, 0] - cx_0, fem_pos[fem_act, 1] - cy_0)
        domain_r_max = float(np.max(r_all))
        pt_r = np.hypot(fem_pos[:, 0] - cx_0, fem_pos[:, 1] - cy_0)
        pt_weights = tri_interp.nodal_areas
    else:
        discretization = "fdm"
        if equilibrium is None or x_coords_m is None or y_coords_m is None:
            raise ValueError("equilibrium, x_coords_m, and y_coords_m are required for FDM")
        m0_arr = np.asarray(equilibrium, dtype=np.float64)
        if m0_arr.ndim == 4:
            is_3d = m0_arr.shape[0] > 1
            nz_layers = m0_arr.shape[0]
            m0_stack = m0_arr
            if z_coords_m is not None:
                z_vals_m = np.asarray(z_coords_m, dtype=np.float64)
                if z_vals_m.shape != (nz_layers,):
                    raise ValueError(
                        f"z_coords_m shape {z_vals_m.shape} does not match Nz={nz_layers}"
                    )
            else:
                z_vals_m = np.linspace(0.0, float(nz_layers - 1), nz_layers)
            if active_mask is None:
                mask_2d = None
                mask_stack = np.ones(m0_arr.shape[:3], dtype=bool)
            else:
                am = np.asarray(active_mask, dtype=bool)
                if am.ndim == 3:
                    mask_stack = am
                    mask_2d = np.all(am, axis=0)
                else:
                    mask_2d = am
                    mask_stack = np.broadcast_to(am[None, :, :], m0_arr.shape[:3])
        elif m0_arr.ndim == 3:
            m0_stack = m0_arr[None, ...]
            mask_2d = (
                None if active_mask is None else np.asarray(active_mask, dtype=bool)
            )
            mask_stack = (
                np.ones((1, *m0_arr.shape[:2]), dtype=bool)
                if mask_2d is None
                else mask_2d[None, ...]
            )
        else:
            raise ValueError(
                f"FDM equilibrium must be 3D (Ny,Nx,3) or 4D (Nz,Ny,Nx,3), got {m0_arr.shape}"
            )

        fdm_grid = _FdmBilinearGrid(
            x_coords_m, y_coords_m, m0_stack.shape[1:3], active_mask=mask_2d
        )
        fdm_bases = [
            build_local_tangent_basis(
                m0_stack[iz],
                fdm_grid.xx,
                fdm_grid.yy,
                center_xy_m=(cx_0, cy_0),
                vorticity=invariants.W,
                helicity_rad=invariants.helicity_rad,
                polarity=invariants.P if invariants.P != 0 else 1,
                active_mask=mask_stack[iz],
                pole_sin_theta_tol=cfg.pole_sin_theta_tol,
            )
            for iz in range(nz_layers)
        ]
        r_all = np.hypot(
            fdm_grid.xx[fdm_grid.mask] - cx_0, fdm_grid.yy[fdm_grid.mask] - cy_0
        )
        domain_r_max = float(np.max(r_all))
        pt_r = np.hypot(fdm_grid.xx - cx_0, fdm_grid.yy - cy_0)
        pt_weights = np.where(mask_stack, fdm_grid.cell_area, 0.0)

    r_min = cfg.r_min_m if cfg.r_min_m is not None else 0.0
    r_max = cfg.r_max_m if cfg.r_max_m is not None else 0.97 * domain_r_max
    if r_min >= r_max:
        raise ValueError(
            f"Resolved radial window [{r_min:.3e}, {r_max:.3e}] m is empty (r_min >= r_max)"
        )

    # Multi-core safety gate (1080 §4.1 & §7): refuse global classification unless ROI excludes secondary cores
    multi_core_blocked = False
    if invariants.multi_core_detected:
        sec_d = invariants.secondary_core_distance_m
        if cfg.r_max_m is None or (sec_d is not None and r_max >= 0.75 * sec_d):
            multi_core_blocked = True
            warnings_list.append(
                "multi_core_detected=True without localized [r_min_m, r_max_m] excluding neighbouring cores."
            )

    r_grid = np.linspace(r_min, r_max, cfg.n_r, dtype=np.float64)
    varphi_grid = np.linspace(-math.pi, math.pi, cfg.n_phi, endpoint=False, dtype=np.float64)
    qx_polar = cx_0 + np.outer(np.cos(varphi_grid), r_grid)  # (n_phi, n_r)
    qy_polar = cy_0 + np.outer(np.sin(varphi_grid), r_grid)  # (n_phi, n_r)

    if fem_carrier is not None:
        fem_tri_idx, fem_bary, fem_hit = tri_interp.locate(qx_polar, qy_polar)
        polar_domain_mask = fem_hit.reshape(qx_polar.shape)
        if cfg.projection == "tangent_psi":
            chi_polar = tri_interp.evaluate(
                fem_basis.chi_pole, fem_tri_idx, fem_bary, fem_hit, qx_polar.shape
            )
            polar_coverage_mask = polar_domain_mask & (chi_polar >= 0.5)
        else:
            polar_coverage_mask = polar_domain_mask
    else:
        _, polar_domain_mask = fdm_grid.evaluate(
            np.zeros((fdm_grid.ny, fdm_grid.nx), dtype=np.float64),
            qx_polar,
            qy_polar,
        )
        if cfg.projection == "tangent_psi":
            chi_mid, _ = fdm_grid.evaluate(
                fdm_bases[nz_layers // 2].chi_pole,
                qx_polar,
                qy_polar,
            )
            polar_coverage_mask = polar_domain_mask & (chi_mid >= 0.5)
        else:
            polar_coverage_mask = polar_domain_mask

    ring_cov_by_r = np.mean(polar_coverage_mask, axis=0)  # (n_r,)
    accepted_rings = ring_cov_by_r >= cfg.min_ring_coverage
    accepted_ring_count = int(np.sum(accepted_rings))
    ring_coverage = (
        float(np.mean(ring_cov_by_r[accepted_rings]))
        if accepted_ring_count > 0
        else float(np.mean(ring_cov_by_r))
    )
    r_weight_eff = np.where(accepted_rings, r_grid, 0.0)
    m_orders = np.arange(-cfg.m_max, cfg.m_max + 1, dtype=np.int64)
    # Fourier projector matrix: (2*m_max + 1, n_phi) for (1 / N_phi) sum_k psi(r, phi_k) e^{-i m phi_k}
    fourier_exp = np.exp(-1j * np.outer(m_orders.astype(np.float64), varphi_grid)) / float(
        cfg.n_phi
    )

    classified_modes: list[ClassifiedTopologicalMode] = []

    for mode_in in modes:
        freq_hz = float(mode_in.frequency_hz)
        if not math.isfinite(freq_hz):
            raise ValueError(f"mode {mode_in.mode_id!r} has non-finite frequency_hz")

        if fem_carrier is not None:
            if isinstance(mode_in.mode_field, FieldVector):
                raw_nodal, _ = _map_fmvp_to_mesh_nodes(
                    mode_in.mode_field,
                    fem_carrier.positions_m.shape[0],
                    expect_complex=True,
                )
            else:
                arr = _coerce_complex_mode_array(mode_in.mode_field)
                if mode_in.node_indices is not None:
                    raw_nodal = np.zeros(
                        (fem_carrier.positions_m.shape[0], 3), dtype=np.complex128
                    )
                    raw_nodal[np.asarray(mode_in.node_indices, dtype=np.int64)] = arr
                else:
                    if arr.shape[0] != fem_carrier.positions_m.shape[0]:
                        raise ValueError(
                            f"FEM mode {mode_in.mode_id!r} length {arr.shape[0]} != mesh node_count {fem_carrier.positions_m.shape[0]}"
                        )
                    raw_nodal = arr

            if tet_slice_z is not None and fem_carrier.tetrahedra is not None:
                _, _, [nodal_mode] = _slice_tet4_plane_z(
                    fem_carrier.positions_m,
                    fem_carrier.tetrahedra,
                    tet_slice_z,
                    raw_nodal,
                )
            else:
                nodal_mode = raw_nodal

            # Boundary conversion to canonical exp(+i*omega*t) ONCE (zero double reversal!)
            if cfg.phasor_convention == "exp_minus_i_omega_t":
                nodal_mode = np.conj(nodal_mode)

            if cfg.projection == "tangent_psi":
                psi_nodes = fem_basis.chi_pole * (
                    np.sum(fem_basis.e1 * nodal_mode, axis=-1)
                    + 1j * np.sum(fem_basis.e2 * nodal_mode, axis=-1)
                )
            else:
                psi_nodes = nodal_mode[:, 2]

            amp_nodes = np.linalg.norm(nodal_mode, axis=-1)
            psi_polar_z = tri_interp.evaluate(
                psi_nodes, fem_tri_idx, fem_bary, fem_hit, qx_polar.shape
            )[None, ...]  # (1, n_phi, n_r)
            amp_polar = tri_interp.evaluate(
                amp_nodes, fem_tri_idx, fem_bary, fem_hit, qx_polar.shape
            )

            m2_weights = (amp_nodes.real ** 2) * pt_weights
            tot_e = float(np.sum(m2_weights))
            core_e = float(np.sum(m2_weights[pt_r <= cfg.aperture_radius_m]))
            outside_e = float(np.sum(m2_weights[(pt_r < r_min) | (pt_r > r_max)]))
        else:
            if isinstance(mode_in.mode_field, FieldVector):
                grid_arr = mode_in.mode_field.as_grid()
                mode_c = _coerce_complex_mode_array(grid_arr)
            else:
                mode_c = _coerce_complex_mode_array(mode_in.mode_field)

            if mode_c.ndim == 3:
                mode_stack = mode_c[None, ...]
            elif mode_c.ndim == 4:
                mode_stack = mode_c
            else:
                raise ValueError(
                    f"FDM mode_field must be (Ny,Nx,3) or (Nz,Ny,Nx,3), got {mode_c.shape}"
                )
            if mode_stack.shape[:3] != (nz_layers, fdm_grid.ny, fdm_grid.nx):
                raise ValueError(
                    f"mode_field spatial shape {mode_stack.shape[:3]} != equilibrium {(nz_layers, fdm_grid.ny, fdm_grid.nx)}"
                )

            # Single boundary conversion to canonical exp(+i*omega*t)
            if cfg.phasor_convention == "exp_minus_i_omega_t":
                mode_stack = np.conj(mode_stack)

            psi_layers: list[NDArray[np.complex128]] = []
            amp_layers: list[NDArray[np.float64]] = []
            for iz in range(nz_layers):
                b_iz = fdm_bases[iz]
                m_iz = mode_stack[iz]
                if cfg.projection == "tangent_psi":
                    psi_2d = b_iz.chi_pole * (
                        np.sum(b_iz.e1 * m_iz, axis=-1)
                        + 1j * np.sum(b_iz.e2 * m_iz, axis=-1)
                    )
                else:
                    psi_2d = m_iz[..., 2]
                psi_p, _ = fdm_grid.evaluate(psi_2d, qx_polar, qy_polar)
                amp_p, _ = fdm_grid.evaluate(
                    np.linalg.norm(m_iz, axis=-1), qx_polar, qy_polar
                )
                psi_layers.append(psi_p)
                amp_layers.append(amp_p)

            psi_polar_z = np.stack(psi_layers, axis=0)  # (nz, n_phi, n_r)
            amp_polar = np.mean(np.stack(amp_layers, axis=0), axis=0)

            m2_3d = np.sum(np.abs(mode_stack) ** 2, axis=-1) * pt_weights
            tot_e = float(np.sum(m2_3d))
            r_bcast = np.broadcast_to(pt_r[None, :, :], m2_3d.shape)
            core_e = float(np.sum(m2_3d[r_bcast <= cfg.aperture_radius_m]))
            outside_e = float(np.sum(m2_3d[(r_bcast < r_min) | (r_bcast > r_max)]))

        eta_core = (core_e / tot_e) if tot_e > 1e-30 else 0.0
        outside_frac = (outside_e / tot_e) if tot_e > 1e-30 else 0.0

        # Cylindrical harmonics c_m(r, z) = (1 / N_phi) sum_phi psi(z, phi, r) e^{-i m phi}
        # Shape: (nz, 2*m_max + 1, n_r)
        c_mzr = np.einsum("mf,zfr->zmr", fourier_exp, psi_polar_z)

        # Integrate harmonic energy over accepted rings (>= min_ring_coverage, 1080 §2.2-2.3)
        abs_sq = np.abs(c_mzr) ** 2
        radial_integrals_zm = _TRAPEZOID(
            abs_sq * r_weight_eff[None, None, :], r_grid, axis=-1
        )  # (nz, 2*m_max + 1)
        harmonic_energies = np.sum(radial_integrals_zm, axis=0)
        total_harm_e = float(np.sum(harmonic_energies))

        if total_harm_e <= 1e-30:
            weights_arr = np.zeros_like(harmonic_energies)
        else:
            weights_arr = harmonic_energies / total_harm_e

        weights_map: dict[int, float] = {
            int(m_val): float(w_val)
            for m_val, w_val in zip(m_orders, weights_arr, strict=True)
        }
        sorted_harms = sorted(
            (HarmonicContribution(m=k, weight=v) for k, v in weights_map.items()),
            key=lambda item: (-item.weight, abs(item.m), item.m),
        )
        top_harms = tuple(sorted_harms[: max(3, min(5, len(sorted_harms)))])

        # Evaluate candidate |m| sectors (0 and 1..m_max)
        best_abs_m = 0
        best_sector_score = weights_map.get(0, 0.0)
        for a in range(1, cfg.m_max + 1):
            wp = weights_map.get(a, 0.0)
            wm = weights_map.get(-a, 0.0)
            pair_sum = wp + wm
            if pair_sum <= 1e-30:
                continue
            asym_a = (wm - wp) / pair_sum
            is_st_a = abs(asym_a) < cfg.standing_asymmetry_threshold
            score_a = pair_sum if is_st_a else max(wp, wm)
            if score_a > best_sector_score:
                best_sector_score = score_a
                best_abs_m = a

        if best_abs_m == 0:
            m_star = 0
            a_rot = 0.0
            purity = weights_map.get(0, 0.0)
            sense: RotarySenseLiteral = "radial"
        else:
            wp = weights_map.get(best_abs_m, 0.0)
            wm = weights_map.get(-best_abs_m, 0.0)
            pair_sum = wp + wm
            a_rot = ((wm - wp) / pair_sum) if pair_sum > 1e-30 else 0.0
            if abs(a_rot) < cfg.standing_asymmetry_threshold:
                m_star = best_abs_m if wp >= wm else -best_abs_m
                purity = pair_sum
                sense = "standing"
            elif wm >= wp:
                m_star = -best_abs_m
                purity = wm
                sense = "ccw"
            else:
                m_star = +best_abs_m
                purity = wp
                sense = "cw"

        # Thickness index n_z (strictly None in 2D; cosine projection in 3D!)
        n_z_val: int | None = None
        if is_3d and nz_layers >= 2:
            lz = float(z_vals_m[-1] - z_vals_m[0])
            z_norm = (z_vals_m - z_vals_m[0]) / max(lz, 1e-30)
            m_idx_pos = int(m_star + cfg.m_max)
            if sense == "standing" and best_abs_m > 0:
                c_zr = c_mzr[:, cfg.m_max + best_abs_m, :] + c_mzr[:, cfg.m_max - best_abs_m, :]
            else:
                c_zr = c_mzr[:, m_idx_pos, :]
            kz_max = min(nz_layers - 1, 6)
            kz_scores: list[float] = []
            for kz in range(kz_max + 1):
                basis_z = np.cos(float(kz) * math.pi * z_norm)
                norm_bz = float(np.linalg.norm(basis_z))
                proj_r = np.einsum("z,zr->r", basis_z / max(norm_bz, 1e-30), c_zr)
                kz_scores.append(
                    float(_TRAPEZOID((np.abs(proj_r) ** 2) * r_grid, r_grid))
                )
            if cfg.z_mode == "profile_nz":
                n_z_val = int(np.argmax(kz_scores))
            best_kz = int(np.argmax(kz_scores))
            basis_best = np.cos(float(best_kz) * math.pi * z_norm)
            c_r_dom = np.einsum(
                "z,zr->r", basis_best / max(float(np.linalg.norm(basis_best)), 1e-30), c_zr
            )
            mid_z = nz_layers // 2
            psi_2d_map = psi_polar_z[mid_z]
        else:
            n_z_val = None
            if sense == "standing" and best_abs_m > 0:
                # Align phase between +|m| and -|m| branches to extract shared radial envelope
                cp = c_mzr[0, cfg.m_max + best_abs_m, :]
                cm = c_mzr[0, cfg.m_max - best_abs_m, :]
                ov = complex(np.sum(np.conj(cp) * cm * r_grid))
                ph = cmath_unit(ov)
                c_r_dom = (cp + np.conj(ph) * cm) / math.sqrt(2.0)
            else:
                c_r_dom = c_mzr[0, int(m_star + cfg.m_max), :]
            psi_2d_map = psi_polar_z[0]

        if accepted_ring_count >= max(4, cfg.n_r // 8):
            n_r_nodes, radial_nodes = _count_radial_nodes(
                r_grid[accepted_rings], c_r_dom[accepted_rings], cfg.radial_node_noise_rel
            )
        else:
            n_r_nodes, radial_nodes = 0, ()

        # Determine final classification_status
        if multi_core_blocked:
            status: ClassificationStatusLiteral = "unsupported"
            final_sense: RotarySenseLiteral = "hybrid"
        elif accepted_ring_count < max(4, cfg.n_r // 8) or ring_coverage < cfg.min_ring_coverage:
            status = "under_resolved"
            final_sense = "hybrid"
        elif purity < cfg.purity_threshold:
            status = "hybrid_unclassified"
            final_sense = "hybrid"
        else:
            status = "classified"
            final_sense = sense

        confidence = float(np.clip(purity * ring_coverage, 0.0, 1.0))
        radial_prof = (
            RadialHarmonicProfile(
                r_m=r_grid.copy(),
                re=c_r_dom.real.astype(np.float64, copy=True),
                im=c_r_dom.imag.astype(np.float64, copy=True),
                amplitude=np.abs(c_r_dom).astype(np.float64, copy=True),
            )
            if cfg.include_profiles
            else None
        )
        polar_map = (
            PolarModeMap(
                r_m=r_grid.copy(),
                varphi_rad=varphi_grid.copy(),
                psi_complex=psi_2d_map.copy(),
                amplitude=amp_polar.astype(np.float64, copy=True),
                coverage_mask=polar_coverage_mask.copy(),
            )
            if cfg.include_profiles
            else None
        )

        classified_modes.append(
            ClassifiedTopologicalMode(
                mode_id=mode_in.mode_id,
                frequency_hz=freq_hz,
                source_kind=mode_in.source_kind,
                n_r=n_r_nodes,
                m=m_star,
                m_lab_plus=m_star + invariants.W,
                m_lab_minus=m_star - invariants.W,
                n_z=n_z_val,
                rotary_sense=final_sense,
                purity=float(purity),
                rotary_asymmetry=float(a_rot),
                classification_confidence=confidence,
                classification_status=status,
                core_localization_eta=float(eta_core),
                ring_coverage=ring_coverage,
                outside_roi_energy_fraction=float(outside_frac),
                top_harmonics=top_harms,
                harmonic_weights=weights_map,
                radial_nodes_m=radial_nodes,
                radial_profile=radial_prof,
                polar_map=polar_map,
            )
        )

    # Pair gyroscopic counter-rotating doublets (n_r, n_z, +|m|) <-> (n_r, n_z, -|m|)
    plus_buckets: dict[tuple[int, int | None, int, str], list[ClassifiedTopologicalMode]] = {}
    minus_buckets: dict[tuple[int, int | None, int, str], list[ClassifiedTopologicalMode]] = {}
    for rec in classified_modes:
        if rec.classification_status != "classified" or rec.m == 0 or rec.rotary_sense == "standing":
            continue
        key = (rec.n_r, rec.n_z, abs(rec.m), rec.source_kind)
        if rec.m > 0:
            plus_buckets.setdefault(key, []).append(rec)
        else:
            minus_buckets.setdefault(key, []).append(rec)

    doublets: list[GyroscopicDoublet] = []
    for key in sorted(set(plus_buckets.keys()) & set(minus_buckets.keys()), key=lambda k: (k[0], -1 if k[1] is None else k[1], k[2], k[3])):
        p_list = sorted(plus_buckets[key], key=lambda r: r.frequency_hz)
        m_list = sorted(minus_buckets[key], key=lambda r: r.frequency_hz)
        for p_rec, m_rec in zip(p_list, m_list):
            doublets.append(
                GyroscopicDoublet(
                    n_r=key[0],
                    abs_m=key[2],
                    n_z=key[1],
                    mode_plus_id=p_rec.mode_id,
                    mode_minus_id=m_rec.mode_id,
                    frequency_plus_hz=p_rec.frequency_hz,
                    frequency_minus_hz=m_rec.frequency_hz,
                    splitting_hz=abs(p_rec.frequency_hz - m_rec.frequency_hz),
                )
            )

    cache_payload = {
        "schema": "topological_modes.v1",
        "discretization": discretization,
        "phasor_convention": cfg.phasor_convention,
        "center_xy_m": [round(cx_0, 15), round(cy_0, 15)],
        "r_range_m": [round(r_min, 15), round(r_max, 15)],
        "m_max": cfg.m_max,
        "n_r": cfg.n_r,
        "n_phi": cfg.n_phi,
        "projection": cfg.projection,
        "purity_threshold": cfg.purity_threshold,
        "modes": [(m.mode_id, round(m.frequency_hz, 6), m.source_kind) for m in classified_modes],
    }
    cache_key = hashlib.sha256(
        json.dumps(cache_payload, sort_keys=True).encode("utf-8")
    ).hexdigest()

    provenance = {
        "requested_config": {
            "center_mode": cfg.center_mode,
            "m_max": cfg.m_max,
            "n_r": cfg.n_r,
            "n_phi": cfg.n_phi,
            "projection": cfg.projection,
            "purity_threshold": cfg.purity_threshold,
            "standing_asymmetry_threshold": cfg.standing_asymmetry_threshold,
            "phasor_convention": cfg.phasor_convention,
            "z_mode": cfg.z_mode,
        },
        "resolved_execution": {
            "discretization": discretization,
            "analysis_device": "cpu",
            "precision": "double",
            "resolved_center_xy_m": [cx_0, cy_0],
            "resolved_r_range_m": [r_min, r_max],
            "nz_layers": nz_layers,
        },
    }

    return TopologicalModeClassificationResult(
        schema_version="topological_modes.v1",
        cache_key=cache_key,
        phasor_convention=cfg.phasor_convention,
        discretization=discretization,
        texture_invariants=invariants,
        modes=tuple(classified_modes),
        doublets=tuple(doublets),
        r_range_m=(r_min, r_max),
        provenance=provenance,
        warnings=tuple(warnings_list),
    )


def cmath_unit(z: complex) -> complex:
    mag = abs(z)
    return (z / mag) if mag > 1e-30 else (1.0 + 0.0j)


__all__ = [
    "AnalyticalGyrotropicReference",
    "ClassifiedTopologicalMode",
    "DecodedFmmtTopology",
    "EquilibriumTextureInvariants",
    "FemMeshModeCarrier",
    "GyroscopicDoublet",
    "HarmonicContribution",
    "LocalTangentBasis",
    "PolarModeMap",
    "RadialHarmonicProfile",
    "TopologicalModeClassificationResult",
    "TopologicalModeConfig",
    "TopologicalModeInput",
    "build_local_tangent_basis",
    "classify_topological_modes",
    "compute_analytical_gyrotropic_frequency_hz",
    "compute_equilibrium_texture_invariants",
    "decode_fmmt_topology",
]
