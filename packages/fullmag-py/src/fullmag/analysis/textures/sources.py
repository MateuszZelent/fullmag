"""Unified frame stream reader across in-memory arrays, Zarr v2/v3/ZIP, HDF5, and skyrmion.v1."""

from __future__ import annotations

from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass
import gzip
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Literal
import zipfile

import numpy as np
from numpy.typing import NDArray

from fullmag.analysis.skyrmion import SkyrmionFrame, SkyrmionReport, SkyrmionSample, SkyrmionStatus
from fullmag.init.zarr_layouts import (
    LAYOUT_FULLMAG_FIELD_SERIES,
    LAYOUT_FULLMAG_STAGE_AUTOSAVE,
    LAYOUT_MUMAX3_TZYXC,
    LAYOUT_MUMAX3_ZYXC,
    attrs_to_dict,
    classify_zarr_state_layout,
    find_zarr_state_dataset,
    read_structured_zarr_state,
    split_zarr_array_path,
)

from .models import (
    ALGORITHM_VERSION_V1,
    SKYRMION_SCHEMA_V1,
    TEXTURE_SCHEMA_V1,
    QualityCode,
    TextureConfigV1,
    TextureDetectionV1,
    TextureEventV1,
    TextureFrameResultV1,
    TextureFrameV1,
    TextureResultV1,
    TextureSourceV1,
    TextureSupportV1,
    TextureTrackSampleV1,
    TimeKind,
    array_sha256,
    canonical_sha256,
    deterministic_id,
)


def canonical_plane_frame(
    plane: str,
    *,
    extents_xyz_m: tuple[float, float, float] | None = None,
    orientation_sign: Literal[1, -1] = 1,
) -> tuple[
    Literal["xy", "xz", "yz"],
    Literal["xy", "xz", "yz", "auto"],
    tuple[float, float, float],
    tuple[float, float, float],
    tuple[float, float, float],
]:
    """Resolve canonical plane ``(u, v, n)`` matching ``docs/physics/0940`` §2.2."""
    if orientation_sign not in (1, -1):
        raise ValueError("orientation_sign must be 1 or -1")
    if plane not in ("xy", "xz", "yz", "auto"):
        raise ValueError(f"plane must be 'xy', 'xz', 'yz', or 'auto', got {plane!r}")
    requested: Literal["xy", "xz", "yz", "auto"] = plane  # type: ignore[assignment]
    if plane == "auto":
        if extents_xyz_m is None:
            resolved: Literal["xy", "xz", "yz"] = "xy"
        else:
            ex, ey, ez = (float(v) for v in extents_xyz_m)
            # Normal extents: xy -> z, xz -> y, yz -> x; ties break xy -> xz -> yz
            candidates: list[tuple[float, int, Literal["xy", "xz", "yz"]]] = [
                (ez, 0, "xy"),
                (ey, 1, "xz"),
                (ex, 2, "yz"),
            ]
            candidates.sort(key=lambda item: (item[0], item[1]))
            resolved = candidates[0][2]
    else:
        resolved = plane  # type: ignore[assignment]

    frames: dict[
        str,
        tuple[
            tuple[float, float, float],
            tuple[float, float, float],
            tuple[float, float, float],
        ],
    ] = {
        "xy": ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)),
        "xz": ((1.0, 0.0, 0.0), (0.0, 0.0, 1.0), (0.0, -1.0, 0.0)),
        "yz": ((0.0, 1.0, 0.0), (0.0, 0.0, 1.0), (1.0, 0.0, 0.0)),
    }
    u_ax, v_ax, n_ax = frames[resolved]
    if orientation_sign == -1:
        # Reverse support orientation while preserving right-handedness e_u' x e_v' = e_n'
        u_ax, v_ax = v_ax, u_ax
        n_ax = (-n_ax[0], -n_ax[1], -n_ax[2])
    return resolved, requested, u_ax, v_ax, n_ax


def validate_physical_time_axis(
    times_or_frames: Sequence[TextureFrameV1] | Sequence[float | None],
    *,
    time_kinds: Sequence[str] | str | None = None,
    purpose: str = "physical velocity or Hz spectrum",
    require_strictly_increasing: bool = True,
    require_uniform: bool = False,
    max_dt_jitter_rel: float = 1.0e-6,
) -> NDArray[np.float64]:
    """Validate timestamps and explicitly reject ``assumed_1ps`` / non-physical clocks."""
    if len(times_or_frames) == 0:
        raise ValueError(f"Cannot compute {purpose} on an empty frame sequence")

    first = times_or_frames[0]
    if isinstance(first, TextureFrameV1):
        frames: Sequence[TextureFrameV1] = times_or_frames  # type: ignore[assignment]
        kinds = [f.time_kind for f in frames]
        raw_times = [f.source_time_s for f in frames]
    else:
        raw_times = list(times_or_frames)  # type: ignore[arg-type]
        if isinstance(time_kinds, str):
            kinds = [time_kinds] * len(raw_times)
        elif time_kinds is not None:
            kinds = list(time_kinds)
        else:
            kinds = ["physical_s"] * len(raw_times)

    for idx, kind in enumerate(kinds):
        if kind == "assumed_1ps":
            raise ValueError(
                f"Cannot compute {purpose}: frame {idx} uses synthetic 'assumed_1ps' timestamps, "
                "which are not physical seconds."
            )
        if kind in ("static", "relaxation_iteration"):
            raise ValueError(
                f"Cannot compute {purpose}: frame {idx} has non-transport time_kind={kind!r}."
            )
        if kind != "physical_s":
            raise ValueError(f"Unsupported time_kind={kind!r} at frame {idx}")

    if any(t is None for t in raw_times):
        raise ValueError(f"Cannot compute {purpose}: missing physical timestamp (None)")

    t_arr = np.asarray(raw_times, dtype=np.float64)
    if not np.all(np.isfinite(t_arr)):
        raise ValueError(f"Cannot compute {purpose}: timestamps must be finite")

    if require_strictly_increasing and t_arr.size >= 2:
        dts = np.diff(t_arr)
        if np.any(dts <= 0.0) or not np.all(np.isfinite(dts)):
            raise ValueError(f"Cannot compute {purpose}: timestamps must be strictly increasing")
        if require_uniform:
            dt_med = float(np.median(dts))
            rel_jitter = float(np.max(np.abs(dts - dt_med))) / dt_med
            if rel_jitter > max_dt_jitter_rel:
                raise ValueError(
                    f"Cannot compute {purpose}: non-uniform timestamps "
                    f"(max relative jitter {rel_jitter:.3e} > {max_dt_jitter_rel:.3e})"
                )
    return t_arr


@dataclass
class TextureFrameStream:
    """Iterable stream of ``TextureFrameV1`` with resolved ``source`` and ``support``."""

    source: TextureSourceV1
    support: TextureSupportV1
    frame_count: int | None
    _factory: Any

    def __iter__(self) -> Iterator[TextureFrameV1]:
        return iter(self._factory())


# ---------------------------------------------------------------------------
# Lightweight Zarr v3 reader adapter (works seamlessly on Zarr 2.18+ and 3.x)
# ---------------------------------------------------------------------------

_ZARR_V3_DTYPES: dict[str, str] = {
    "float64": "<f8",
    "float32": "<f4",
    "int64": "<i8",
    "int32": "<i4",
    "int16": "<i2",
    "int8": "<i1",
    "uint64": "<u8",
    "uint32": "<u4",
    "uint16": "<u2",
    "uint8": "|u1",
    "bool": "|b1",
}


class _ZarrV3Backing:
    """Read Zarr v3 metadata/chunk bytes from either a directory or a ZIP archive."""

    def __init__(self, path: Path) -> None:
        self.path = path
        self._zip: zipfile.ZipFile | None = None
        if path.is_file() and path.name.lower().endswith(".zip"):
            self._zip = zipfile.ZipFile(path, mode="r")

    def close(self) -> None:
        if self._zip is not None:
            self._zip.close()
            self._zip = None

    def read_bytes(self, rel_key: str) -> bytes | None:
        clean = rel_key.strip("/")
        if self._zip is not None:
            try:
                return self._zip.read(clean)
            except KeyError:
                return None
        target = self.path / clean if clean else self.path
        if target.is_file():
            return target.read_bytes()
        return None

    def read_json(self, rel_key: str) -> dict[str, Any] | None:
        raw = self.read_bytes(rel_key)
        if raw is None:
            return None
        return json.loads(raw.decode("utf-8"))

    def list_zarr_v3_nodes(self, prefix: str = "") -> list[tuple[str, dict[str, Any]]]:
        clean_prefix = prefix.strip("/")
        results: list[tuple[str, dict[str, Any]]] = []
        if self._zip is not None:
            for name in sorted(self._zip.namelist()):
                if not name.endswith("zarr.json"):
                    continue
                node_rel = name[: -len("zarr.json")].strip("/")
                if clean_prefix:
                    if not (node_rel == clean_prefix or node_rel.startswith(clean_prefix + "/")):
                        continue
                    sub = node_rel[len(clean_prefix) :].strip("/")
                else:
                    sub = node_rel
                if sub:
                    meta = self.read_json(name)
                    if meta is not None:
                        results.append((sub, meta))
        else:
            base = self.path / clean_prefix if clean_prefix else self.path
            for meta_file in sorted(base.rglob("zarr.json")):
                if meta_file.parent == base:
                    continue
                sub = meta_file.parent.relative_to(base).as_posix()
                meta = json.loads(meta_file.read_text(encoding="utf-8"))
                results.append((sub, meta))
        return results


class _ZarrV3ArrayProxy:
    """NumPy-indexable read-only Zarr v3 array supporting standard chunk grids and codecs."""

    def __init__(self, backing: _ZarrV3Backing, prefix: str, meta: Mapping[str, Any]) -> None:
        self._backing = backing
        self._prefix = prefix.strip("/")
        self.path = self._prefix
        self._meta = dict(meta)
        self.shape = tuple(int(s) for s in meta["shape"])
        raw_dt = str(meta["data_type"])
        base_dt = _ZARR_V3_DTYPES.get(raw_dt, raw_dt)
        self._codecs = list(meta.get("codecs") or [])
        endian = "<"
        for codec in self._codecs:
            if isinstance(codec, Mapping) and codec.get("name") == "bytes":
                cfg = codec.get("configuration") or {}
                if cfg.get("endian") == "big":
                    endian = ">"
        if base_dt.startswith("<") and endian == ">":
            base_dt = ">" + base_dt[1:]
        self.dtype = np.dtype(base_dt)
        self.attrs = dict(meta.get("attributes") or {})
        grid = meta.get("chunk_grid") or {"name": "regular", "configuration": {"chunk_shape": list(self.shape)}}
        if grid.get("name") != "regular":
            raise ValueError(f"Unsupported Zarr v3 chunk_grid: {grid.get('name')!r}")
        self._chunk_shape = tuple(int(c) for c in (grid.get("configuration") or {})["chunk_shape"])
        enc = meta.get("chunk_key_encoding") or {"name": "default"}
        self._enc_name = enc.get("name", "default")
        cfg_enc = enc.get("configuration") or {}
        self._sep = cfg_enc.get("separator", "/" if self._enc_name == "default" else ".")
        self._fill_value = meta.get("fill_value", 0)

    def _chunk_key(self, coords: tuple[int, ...]) -> str:
        if len(coords) == 0:
            rel = "c" if self._enc_name == "default" else "0"
        elif self._enc_name == "default":
            rel = "c" + self._sep + self._sep.join(str(i) for i in coords)
        else:
            rel = self._sep.join(str(i) for i in coords)
        return f"{self._prefix}/{rel}".strip("/")

    def _decode_chunk(self, raw: bytes) -> NDArray[Any]:
        buf = raw
        transpose_order: list[int] | None = None
        for codec in reversed(self._codecs):
            if not isinstance(codec, Mapping):
                continue
            cname = codec.get("name")
            cfg = codec.get("configuration") or {}
            if cname in ("bytes", None):
                continue
            if cname == "gzip":
                buf = gzip.decompress(buf)
            elif cname in ("zstd", "blosc"):
                import numcodecs

                if cname == "zstd":
                    buf = numcodecs.Zstd(level=int(cfg.get("level", 1))).decode(buf)
                else:
                    buf = numcodecs.Blosc.from_config({"id": "blosc", **cfg}).decode(buf)
            elif cname == "transpose":
                transpose_order = [int(x) for x in cfg["order"]]
            else:
                raise ValueError(f"Unsupported Zarr v3 codec: {cname!r}")
        arr = np.frombuffer(buf, dtype=self.dtype)
        if transpose_order is not None:
            t_shape = tuple(self._chunk_shape[i] for i in transpose_order)
            inv = np.argsort(transpose_order)
            return arr.reshape(t_shape).transpose(inv)
        return arr.reshape(self._chunk_shape)

    def _materialize_full_or_slice(self, item: Any) -> NDArray[Any]:
        # Fast path when indexing a single leading frame [idx] on chunk_shape[0] == 1
        if (
            isinstance(item, (int, np.integer))
            and len(self.shape) >= 1
            and self._chunk_shape[0] == 1
        ):
            idx = int(item)
            if idx < 0:
                idx += self.shape[0]
            if not (0 <= idx < self.shape[0]):
                raise IndexError(f"Zarr v3 index {item} out of bounds for axis 0 of size {self.shape[0]}")
            out = np.full(self.shape[1:], self._fill_value, dtype=self.dtype)
            trailing_chunks = [math.ceil(s / c) for s, c in zip(self.shape[1:], self._chunk_shape[1:])]
            for trailing_idx in np.ndindex(*trailing_chunks):
                coords = (idx, *trailing_idx)
                raw = self._backing.read_bytes(self._chunk_key(coords))
                if raw is None:
                    continue
                decoded = self._decode_chunk(raw)[0]
                slices_dst = tuple(
                    slice(ci * cs, min((ci + 1) * cs, lim))
                    for ci, cs, lim in zip(trailing_idx, self._chunk_shape[1:], self.shape[1:])
                )
                slices_src = tuple(slice(0, s.stop - s.start) for s in slices_dst)
                out[slices_dst] = decoded[slices_src]
            return out

        out = np.full(self.shape, self._fill_value, dtype=self.dtype)
        n_chunks = [math.ceil(s / c) for s, c in zip(self.shape, self._chunk_shape)]
        for coords in np.ndindex(*n_chunks):
            raw = self._backing.read_bytes(self._chunk_key(coords))
            if raw is None:
                continue
            decoded = self._decode_chunk(raw)
            slices_dst = tuple(
                slice(ci * cs, min((ci + 1) * cs, lim))
                for ci, cs, lim in zip(coords, self._chunk_shape, self.shape)
            )
            slices_src = tuple(slice(0, s.stop - s.start) for s in slices_dst)
            out[slices_dst] = decoded[slices_src]
        return out[item]

    def __getitem__(self, item: Any) -> NDArray[Any]:
        return self._materialize_full_or_slice(item)


class _ZarrV3GroupProxy:
    """Group-like proxy exposing ``attrs``, ``__getitem__``, and ``visititems`` for ``zarr_layouts``."""

    def __init__(self, backing: _ZarrV3Backing, prefix: str, meta: Mapping[str, Any]) -> None:
        self._backing = backing
        self._prefix = prefix.strip("/")
        self.attrs = dict(meta.get("attributes") or {})

    def __getitem__(self, key: str) -> Any:
        sub = f"{self._prefix}/{key.strip('/')}".strip("/")
        meta = self._backing.read_json(f"{sub}/zarr.json" if sub else "zarr.json")
        if meta is None:
            raise KeyError(f"Zarr v3 node {key!r} not found")
        if meta.get("node_type") == "array":
            return _ZarrV3ArrayProxy(self._backing, sub, meta)
        if meta.get("node_type") == "group":
            return _ZarrV3GroupProxy(self._backing, sub, meta)
        raise ValueError(f"Invalid Zarr v3 node_type in {sub}: {meta.get('node_type')!r}")

    def visititems(self, visitor: Any) -> None:
        for rel, meta in self._backing.list_zarr_v3_nodes(self._prefix):
            full_sub = f"{self._prefix}/{rel}".strip("/")
            if meta.get("node_type") == "array":
                visitor(rel, _ZarrV3ArrayProxy(self._backing, full_sub, meta))
            elif meta.get("node_type") == "group":
                visitor(rel, _ZarrV3GroupProxy(self._backing, full_sub, meta))


def _is_zarr_v3_path(path: Path) -> bool:
    if path.is_dir() and (path / "zarr.json").is_file():
        try:
            meta = json.loads((path / "zarr.json").read_text(encoding="utf-8"))
            return int(meta.get("zarr_format", 0)) == 3
        except Exception:
            return False
    if path.is_file() and path.name.lower().endswith(".zip"):
        try:
            with zipfile.ZipFile(path, mode="r") as zf:
                if "zarr.json" in zf.namelist():
                    meta = json.loads(zf.read("zarr.json").decode("utf-8"))
                    return int(meta.get("zarr_format", 0)) == 3
        except Exception:
            return False
    return False


# ---------------------------------------------------------------------------
# Plane extraction & support metadata builders
# ---------------------------------------------------------------------------


def _build_fdm_support_metadata(
    *,
    grid_shape_xyz: tuple[int, int, int],
    cell_size_xyz_m: tuple[float, float, float],
    origin_xyz_m: tuple[float, float, float],
    plane: str,
    layer: int | None,
    slice_coordinate_m: float | None,
    object_id: str,
    active_mask: NDArray[np.bool_] | None,
    periodic_axes: tuple[bool, bool],
    period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None],
    roi_bounds_uv_m: tuple[float, float, float, float] | None,
    orientation_sign: Literal[1, -1] = 1,
) -> tuple[TextureSupportV1, int]:
    nx, ny, nz = (int(v) for v in grid_shape_xyz)
    dx, dy, dz = (float(v) for v in cell_size_xyz_m)
    ox, oy, oz = (float(v) for v in origin_xyz_m)
    if min(nx, ny, nz) <= 0:
        raise ValueError(f"grid_shape_xyz must contain positive counts, got {grid_shape_xyz}")
    if not all(math.isfinite(v) and v > 0.0 for v in (dx, dy, dz)):
        raise ValueError(f"cell_size_xyz_m must be finite and positive, got {cell_size_xyz_m}")

    extents = (nx * dx, ny * dy, nz * dz)
    resolved_plane, requested_plane, u_ax, v_ax, n_ax = canonical_plane_frame(
        plane, extents_xyz_m=extents, orientation_sign=orientation_sign
    )

    if resolved_plane == "xy":
        n_layers = nz
        dn = dz
        on = oz
        nu, nv = (nx, ny) if orientation_sign == 1 else (ny, nx)
        du, dv = (dx, dy) if orientation_sign == 1 else (dy, dx)
    elif resolved_plane == "xz":
        n_layers = ny
        dn = dy
        on = oy
        nu, nv = (nx, nz) if orientation_sign == 1 else (nz, nx)
        du, dv = (dx, dz) if orientation_sign == 1 else (dz, dx)
    else:  # "yz"
        n_layers = nx
        dn = dx
        on = ox
        nu, nv = (ny, nz) if orientation_sign == 1 else (nz, ny)
        du, dv = (dy, dz) if orientation_sign == 1 else (dz, dy)

    if layer is None:
        if slice_coordinate_m is not None:
            raw_idx = int(math.floor((float(slice_coordinate_m) - on) / dn))
            resolved_layer = max(0, min(n_layers - 1, raw_idx))
        else:
            resolved_layer = n_layers // 2
    else:
        if isinstance(layer, bool) or not isinstance(layer, (int, np.integer)):
            raise ValueError("layer must be an integer")
        resolved_layer = int(layer)
        if not (0 <= resolved_layer < n_layers):
            raise ValueError(f"layer {resolved_layer} is outside [0, {n_layers})")

    phys_coord_n = on + (resolved_layer + 0.5) * dn
    # Signed coordinate along normal_axis: for xz (+1 sign), n = (0, -1, 0), so s = -y
    normal_sign_along_cartesian = (
        n_ax[2] if resolved_plane == "xy" else (n_ax[1] if resolved_plane == "xz" else n_ax[0])
    )
    resolved_slice_s = float(normal_sign_along_cartesian * phys_coord_n)

    mask_2d: NDArray[np.bool_] | None = None
    if active_mask is not None:
        m_arr = np.asarray(active_mask, dtype=bool)
        if m_arr.ndim == 3:
            if m_arr.shape != (nz, ny, nx):
                raise ValueError(
                    f"3D active_mask shape {m_arr.shape} must match (nz, ny, nx)={(nz, ny, nx)}"
                )
            if resolved_plane == "xy":
                m_slice = m_arr[resolved_layer, :, :]
            elif resolved_plane == "xz":
                m_slice = m_arr[:, resolved_layer, :]
            else:
                m_slice = m_arr[:, :, resolved_layer]
            mask_2d = m_slice.T if orientation_sign == -1 else m_slice
        elif m_arr.ndim == 2:
            if m_arr.shape != (nv, nu):
                raise ValueError(
                    f"2D active_mask shape {m_arr.shape} must match (nv, nu)={(nv, nu)}"
                )
            mask_2d = m_arr.copy()
        else:
            raise ValueError(f"Unsupported active_mask dimensionality {m_arr.ndim}")

    pvec0, pvec1 = period_vectors_uv_m
    if periodic_axes[0] and pvec0 is None:
        pvec0 = (nu * du, 0.0)
    if periodic_axes[1] and pvec1 is None:
        pvec1 = (0.0, nv * dv)

    sup_id = deterministic_id(
        "sup",
        object_id,
        "fdm",
        resolved_plane,
        orientation_sign,
        (ox, oy, oz),
        (nu, nv),
        (du, dv),
        resolved_layer,
        periodic_axes,
        (pvec0, pvec1),
        roi_bounds_uv_m,
        array_sha256(mask_2d) if mask_2d is not None else None,
    )
    support = TextureSupportV1(
        support_id=sup_id,
        object_id=object_id,
        discretization="fdm",
        plane=resolved_plane,
        requested_plane=requested_plane,
        orientation_sign=orientation_sign,
        u_axis=u_ax,
        v_axis=v_ax,
        normal_axis=n_ax,
        origin_m=(ox, oy, oz),
        grid_shape_uv=(nu, nv),
        cell_size_uv_m=(du, dv),
        layer_index=resolved_layer,
        slice_coordinate_m=resolved_slice_s,
        thickness_weight_m=dn,
        slice_mode="fdm_layer",
        periodic_axes=periodic_axes,
        period_vectors_uv_m=(pvec0, pvec1),
        roi_bounds_uv_m=roi_bounds_uv_m,
        active_mask=mask_2d,
    )
    return support, resolved_layer


def _extract_fdm_plane_from_zyxc(
    volume_zyxc: NDArray[np.float64],
    support: TextureSupportV1,
    resolved_layer: int,
) -> NDArray[np.float64]:
    """Slice ``(nz, ny, nx, 3)`` world-component array into ``(nv, nu, 3)`` world vectors."""
    if support.plane == "xy":
        plane = volume_zyxc[resolved_layer, :, :, :]  # (ny, nx, 3)
    elif support.plane == "xz":
        plane = volume_zyxc[:, resolved_layer, :, :]  # (nz, nx, 3)
    else:  # "yz"
        plane = volume_zyxc[:, :, resolved_layer, :]  # (nz, ny, 3)
    if support.orientation_sign == -1:
        plane = np.swapaxes(plane, 0, 1)
    return np.ascontiguousarray(plane, dtype=np.float64)


# ---------------------------------------------------------------------------
# In-memory reader
# ---------------------------------------------------------------------------


def open_texture_frames_from_array(
    magnetization: NDArray[Any] | Sequence[SkyrmionFrame],
    *,
    cell_size_m: Sequence[float] = (1.0e-9, 1.0e-9, 1.0e-9),
    origin_m: Sequence[float] = (0.0, 0.0, 0.0),
    times_s: Sequence[float | None] | NDArray[np.floating] | None = None,
    time_kind: TimeKind | None = None,
    plane: str = "xy",
    layer: int | None = 0,
    slice_coordinate_m: float | None = None,
    object_id: str = "default",
    active_mask: NDArray[np.bool_] | None = None,
    periodic_axes: tuple[bool, bool] = (False, False),
    period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None] = (None, None),
    roi_bounds_uv_m: tuple[float, float, float, float] | None = None,
    orientation_sign: Literal[1, -1] = 1,
    energies_J: Sequence[float | None] | None = None,
    source_steps: Sequence[int | None] | None = None,
    source_label: str = "memory_array",
    run_id: str | None = None,
    stage_id: str | None = None,
    ownership_epoch: int | None = None,
) -> TextureFrameStream:
    """Create a deterministic ``TextureFrameStream`` from in-memory arrays or ``SkyrmionFrame``s."""
    c_tuple = tuple(float(v) for v in cell_size_m)
    if len(c_tuple) == 2:
        cell_xyz = (c_tuple[0], c_tuple[1], c_tuple[0])
    elif len(c_tuple) == 3:
        cell_xyz = (c_tuple[0], c_tuple[1], c_tuple[2])
    else:
        raise ValueError("cell_size_m must have 2 or 3 components")

    o_tuple = tuple(float(v) for v in origin_m)
    if len(o_tuple) == 2:
        orig_xyz = (o_tuple[0], o_tuple[1], 0.0)
    elif len(o_tuple) == 3:
        orig_xyz = (o_tuple[0], o_tuple[1], o_tuple[2])
    else:
        raise ValueError("origin_m must have 2 or 3 components")

    if isinstance(magnetization, Sequence) and len(magnetization) > 0 and isinstance(magnetization[0], SkyrmionFrame):
        sky_frames: list[SkyrmionFrame] = list(magnetization)  # type: ignore[arg-type]
        raw_stack = np.stack([np.asarray(f.magnetization, dtype=np.float64) for f in sky_frames], axis=0)
        times_s = [float(f.time_s) for f in sky_frames]
        energies_J = [f.energy_J for f in sky_frames]
        arr = raw_stack
    else:
        arr = np.asarray(magnetization, dtype=np.float64)

    def _expand_2d_planes_to_tzyxc(planes_4d: NDArray[np.float64], p_name: str) -> NDArray[np.float64]:
        # planes_4d has shape (nt, nv_canon, nu_canon, 3) in the canonical plane
        if p_name == "xz":
            # canonical u=x, v=z -> (nt, nz, 1, nx, 3)
            return planes_4d[:, :, None, :, :]
        if p_name == "yz":
            # canonical u=y, v=z -> (nt, nz, ny, 1, 3)
            return planes_4d[:, :, :, None, :]
        # "xy" or "auto" for 2D plane -> (nt, 1, ny, nx, 3)
        return planes_4d[:, None, :, :, :]

    # Normalize layout to (nt, nz, ny, nx, 3)
    has_explicit_time = times_s is not None
    if arr.ndim == 3 and arr.shape[-1] == 3:
        # Single 2D plane (nv_canon, nu_canon, 3) in the chosen plane
        vol_tzyxc = _expand_2d_planes_to_tzyxc(arr[None, :, :, :], plane)
        resolved_time_kind: TimeKind = time_kind or ("physical_s" if has_explicit_time else "static")
        if layer is None:
            layer = 0
    elif arr.ndim == 4:
        if arr.shape[-1] == 3 and has_explicit_time and len(times_s) == arr.shape[0]:  # type: ignore[arg-type]
            # Time series of 2D planes (nt, nv_canon, nu_canon, 3)
            vol_tzyxc = _expand_2d_planes_to_tzyxc(arr, plane)
            resolved_time_kind = time_kind or "physical_s"
            if layer is None:
                layer = 0
        elif arr.shape[-1] == 3 and not has_explicit_time:
            # Single 3D volume (nz, ny, nx, 3)
            vol_tzyxc = arr[None, :, :, :, :]
            resolved_time_kind = time_kind or "static"
        elif arr.shape[1] == 3 and has_explicit_time and len(times_s) == arr.shape[0]:  # type: ignore[arg-type]
            # SoA 2D time series (nt, 3, nv_canon, nu_canon)
            vol_tzyxc = _expand_2d_planes_to_tzyxc(np.moveaxis(arr, 1, -1), plane)
            resolved_time_kind = time_kind or "physical_s"
            if layer is None:
                layer = 0
        else:
            raise ValueError(
                f"Ambiguous or unsupported 4D magnetization shape {arr.shape} with times_s={times_s}"
            )
    elif arr.ndim == 5:
        if arr.shape[-1] == 3:
            vol_tzyxc = arr
        elif arr.shape[1] == 3:
            vol_tzyxc = np.moveaxis(arr, 1, -1)
        else:
            raise ValueError(f"5D magnetization must have component axis of size 3, got {arr.shape}")
        resolved_time_kind = time_kind or ("physical_s" if has_explicit_time else "static")
    else:
        raise ValueError(f"Unsupported magnetization array shape {arr.shape}")

    nt, nz, ny, nx, _ = vol_tzyxc.shape
    if times_s is not None:
        t_list: list[float | None] = [None if t is None else float(t) for t in times_s]
        if len(t_list) != nt:
            raise ValueError(f"times_s length {len(t_list)} does not match frame count {nt}")
    else:
        t_list = [None] * nt

    support, resolved_layer = _build_fdm_support_metadata(
        grid_shape_xyz=(nx, ny, nz),
        cell_size_xyz_m=cell_xyz,
        origin_xyz_m=orig_xyz,
        plane=plane,
        layer=layer,
        slice_coordinate_m=slice_coordinate_m,
        object_id=object_id,
        active_mask=active_mask,
        periodic_axes=periodic_axes,
        period_vectors_uv_m=period_vectors_uv_m,
        roi_bounds_uv_m=roi_bounds_uv_m,
        orientation_sign=orientation_sign,
    )

    c_hash = canonical_sha256(source_label, vol_tzyxc.shape, array_sha256(vol_tzyxc[0]), t_list)
    src = TextureSourceV1(
        source_id=deterministic_id("src", "memory", source_label, c_hash, run_id, stage_id),
        source_kind="memory",
        run_id=run_id,
        stage_id=stage_id,
        ownership_epoch=ownership_epoch,
        content_hash=c_hash,
    )

    def _iter() -> Iterator[TextureFrameV1]:
        for idx in range(nt):
            plane_arr = _extract_fdm_plane_from_zyxc(vol_tzyxc[idx], support, resolved_layer)
            e_val = energies_J[idx] if energies_J is not None else None
            step_val = source_steps[idx] if source_steps is not None else idx
            yield TextureFrameV1.build(
                sequence=idx,
                magnetization=plane_arr,
                support=support,
                source_id=src.source_id,
                source_step=step_val,
                source_time_s=t_list[idx],
                time_kind=resolved_time_kind,
                storage_index=idx,
                energy_J=e_val,
            )

    return TextureFrameStream(source=src, support=support, frame_count=nt, _factory=_iter)


# ---------------------------------------------------------------------------
# Zarr v2 / v3 / ZIP & HDF5 archive readers
# ---------------------------------------------------------------------------


def _extract_times_and_kind_from_attrs(
    attrs: Mapping[str, Any],
    frame_count: int,
    *,
    table_times: NDArray[np.float64] | None = None,
    override_time_kind: TimeKind | None = None,
) -> tuple[list[float | None], TimeKind]:
    raw_kind = override_time_kind or attrs.get("time_kind") or attrs.get("clock_kind")
    if attrs.get("assumed_1ps") is True or attrs.get("time_unit") == "assumed_1ps":
        raw_kind = "assumed_1ps"

    raw_times = attrs.get("time_s")
    if raw_times is None:
        raw_times = attrs.get("t")
    if raw_times is None:
        raw_times = attrs.get("timestamps_s")
    if raw_times is None and table_times is not None and len(table_times) == frame_count:
        raw_times = table_times

    if raw_times is None:
        resolved_kind: TimeKind = raw_kind if raw_kind in ("assumed_1ps", "relaxation_iteration") else "static"
        return [None] * frame_count, resolved_kind

    if hasattr(raw_times, "tolist"):
        raw_times = raw_times.tolist()
    if isinstance(raw_times, (int, float)):
        t_list: list[float | None] = [float(raw_times)]
    else:
        t_list = [None if v is None else float(v) for v in raw_times]
    if len(t_list) != frame_count:
        raise ValueError(
            f"Archive declares {len(t_list)} timestamps but array has {frame_count} samples"
        )
    resolved_kind = (
        raw_kind  # type: ignore[assignment]
        if raw_kind in ("physical_s", "static", "relaxation_iteration", "assumed_1ps")
        else "physical_s"
    )
    return t_list, resolved_kind


def _extract_periodic_from_attrs(
    attrs: Mapping[str, Any],
    resolved_plane: Literal["xy", "xz", "yz"],
) -> tuple[bool, bool]:
    pbc_x = bool(attrs.get("PBCx", 0))
    pbc_y = bool(attrs.get("PBCy", 0))
    pbc_z = bool(attrs.get("PBCz", 0))
    p_axes = attrs.get("periodic_axes")
    if isinstance(p_axes, (list, tuple)):
        if len(p_axes) == 2:
            return (bool(p_axes[0]), bool(p_axes[1]))
        if len(p_axes) == 3:
            pbc_x, pbc_y, pbc_z = bool(p_axes[0]), bool(p_axes[1]), bool(p_axes[2])
    if resolved_plane == "xy":
        return (pbc_x, pbc_y)
    if resolved_plane == "xz":
        return (pbc_x, pbc_z)
    return (pbc_y, pbc_z)


def _match_table_energies(
    table_arr: NDArray[np.float64] | None,
    quantities: Sequence[str] | None,
    times: Sequence[float | None],
) -> list[float | None]:
    if table_arr is None or quantities is None:
        return [None] * len(times)
    cols = [str(c).lower() for c in quantities]
    if "t" not in cols or "e_total" not in cols:
        return [None] * len(times)
    clock = np.asarray(table_arr[:, cols.index("t")], dtype=np.float64)
    energies = np.asarray(table_arr[:, cols.index("e_total")], dtype=np.float64)
    out: list[float | None] = []
    for t in times:
        if t is None or not math.isfinite(t):
            out.append(None)
            continue
        matches = np.flatnonzero(np.isclose(clock, t, rtol=1.0e-12, atol=1.0e-19))
        out.append(float(energies[matches[0]]) if len(matches) == 1 else None)
    return out


def _open_zarr_root_and_closer(
    store_path: Path,
) -> tuple[Any, Any, Literal["zarr", "zarr_zip"]]:
    is_zip = store_path.is_file() and store_path.name.lower().endswith(".zip")
    source_kind: Literal["zarr", "zarr_zip"] = "zarr_zip" if is_zip else "zarr"
    if _is_zarr_v3_path(store_path):
        backing = _ZarrV3Backing(store_path)
        meta = backing.read_json("zarr.json")
        if meta is None:
            backing.close()
            raise ValueError(f"Missing zarr.json in {store_path}")
        if meta.get("node_type") == "array":
            return _ZarrV3ArrayProxy(backing, "", meta), backing.close, source_kind
        return _ZarrV3GroupProxy(backing, "", meta), backing.close, source_kind

    import zarr
    from zarr.storage import ZipStore

    if is_zip:
        zstore = ZipStore(str(store_path), mode="r")
        try:
            root = zarr.open(store=zstore, mode="r")
        except Exception:
            zstore.close()
            raise
        return root, zstore.close, source_kind

    root = zarr.open(str(store_path), mode="r")
    return root, (lambda: None), source_kind


def open_texture_frames_from_zarr(
    path: str | Path,
    *,
    dataset: str | None = None,
    stage_id: str | None = None,
    plane: str = "xy",
    layer: int | None = None,
    slice_coordinate_m: float | None = None,
    object_id: str = "default",
    cell_size_m: Sequence[float] | None = None,
    origin_m: Sequence[float] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    periodic_axes: tuple[bool, bool] | None = None,
    period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None] = (None, None),
    roi_bounds_uv_m: tuple[float, float, float, float] | None = None,
    orientation_sign: Literal[1, -1] = 1,
    time_kind: TimeKind | None = None,
) -> TextureFrameStream:
    """Stream frames from a Zarr v2 directory, Zarr v3 directory, or Zarr ZIP archive."""
    resolved_path = Path(path).resolve()
    if not resolved_path.exists():
        raise FileNotFoundError(f"Zarr path does not exist: {resolved_path}")

    store_path, array_path = split_zarr_array_path(resolved_path)
    root, closer, source_kind = _open_zarr_root_and_closer(store_path)
    try:
        if array_path is not None:
            ds_path = array_path
        elif dataset is not None:
            ds_path = dataset
        elif stage_id is not None and not hasattr(root, "shape"):
            # Locate stage_<idx>_<stage_id>/fields/m
            ds_path = f"stages/{stage_id}/fields/m"
            try:
                _ = root[ds_path]
            except Exception:
                matched = None
                if hasattr(root, "visititems"):
                    candidates: list[str] = []
                    root.visititems(
                        lambda name, obj: candidates.append(name)
                        if hasattr(obj, "shape") and name.endswith("/fields/m") and stage_id in name.split("/")
                        else None
                    )
                    if candidates:
                        matched = sorted(candidates)[0]
                if matched is None:
                    raise ValueError(f"Stage {stage_id!r} not found in {resolved_path}")
                ds_path = matched
        else:
            found = find_zarr_state_dataset(root, resolved_path, vector_only=True)
            if found is None:
                raise ValueError(f"No vector magnetization dataset found in {resolved_path}")
            ds_path = found

        target = root[ds_path] if ds_path else root
        store_attrs = attrs_to_dict(getattr(root, "attrs", {}))
        array_attrs = attrs_to_dict(getattr(target, "attrs", {}))
        merged_attrs = {**store_attrs, **array_attrs}

        # Check run metadata layout fallback for stage autosave
        if "grid_cells" not in array_attrs:
            prov = array_attrs.get("provenance")
            if not (isinstance(prov, Mapping) and "layout" in prov) and store_path.is_dir():
                for parent in (store_path.parent, *store_path.parents[:2]):
                    for fname, lkey in (("metadata.json", "artifact_layout"), ("solver/m_final.json", "layout")):
                        cand = parent / fname
                        if cand.is_file():
                            layout_obj = json.loads(cand.read_text(encoding="utf-8")).get(lkey)
                            if layout_obj is not None:
                                array_attrs = {
                                    **array_attrs,
                                    "provenance": {**(prov if isinstance(prov, Mapping) else {}), "layout": layout_obj},
                                }
                                merged_attrs = {**store_attrs, **array_attrs}
                                break

        shape = tuple(int(s) for s in target.shape)
        layout = classify_zarr_state_layout(shape, array_attrs)
        has_time_axis = layout in (
            LAYOUT_MUMAX3_TZYXC,
            LAYOUT_FULLMAG_FIELD_SERIES,
            LAYOUT_FULLMAG_STAGE_AUTOSAVE,
        )
        frame_count = shape[0] if has_time_axis else 1

        first_state = read_structured_zarr_state(
            target,
            array_attrs=array_attrs,
            store_attrs=store_attrs,
            sample=0,
            label=str(ds_path or resolved_path.name),
        )
        grid_shape = first_state.grid_shape
        spacing = tuple(float(v) for v in cell_size_m) if cell_size_m is not None else first_state.grid_spacing  # type: ignore[assignment]
        origin = tuple(float(v) for v in origin_m) if origin_m is not None else (first_state.grid_origin or (0.0, 0.0, 0.0))  # type: ignore[assignment]
        if grid_shape is None or spacing is None:
            raise ValueError(
                f"Zarr dataset {ds_path!r} in {resolved_path} does not specify FDM grid_shape and cell_size_m"
            )
        if len(spacing) == 2:
            spacing = (spacing[0], spacing[1], spacing[0])
        if len(origin) == 2:
            origin = (origin[0], origin[1], 0.0)

        # Optional stage table energies
        table_arr: NDArray[np.float64] | None = None
        table_quantities: Sequence[str] | None = None
        if ds_path and "/fields/" in ds_path and not hasattr(root, "shape"):
            stage_prefix = ds_path.split("/fields/")[0]
            try:
                tbl = root[f"{stage_prefix}/table"]
                if hasattr(tbl, "shape"):
                    t_attrs = attrs_to_dict(getattr(tbl, "attrs", {}))
                    table_quantities = t_attrs.get("quantities")
                    table_arr = np.asarray(tbl[...], dtype=np.float64)
            except Exception:
                pass

        times_list, resolved_time_kind = _extract_times_and_kind_from_attrs(
            merged_attrs,
            frame_count,
            override_time_kind=time_kind,
        )
        energies_list = _match_table_energies(table_arr, table_quantities, times_list)

        extents = (grid_shape[0] * spacing[0], grid_shape[1] * spacing[1], grid_shape[2] * spacing[2])
        res_plane, _, _, _, _ = canonical_plane_frame(
            plane, extents_xyz_m=extents, orientation_sign=orientation_sign
        )
        resolved_pbc = (
            periodic_axes
            if periodic_axes is not None
            else _extract_periodic_from_attrs(merged_attrs, res_plane)
        )

        support, resolved_layer = _build_fdm_support_metadata(
            grid_shape_xyz=grid_shape,
            cell_size_xyz_m=spacing,
            origin_xyz_m=origin,
            plane=plane,
            layer=layer,
            slice_coordinate_m=slice_coordinate_m,
            object_id=object_id,
            active_mask=active_mask,
            periodic_axes=resolved_pbc,
            period_vectors_uv_m=period_vectors_uv_m,
            roi_bounds_uv_m=roi_bounds_uv_m,
            orientation_sign=orientation_sign,
        )

        c_hash = canonical_sha256(
            str(resolved_path),
            ds_path,
            shape,
            array_sha256(np.asarray(first_state.values, dtype=np.float64)),
            times_list,
        )
        src = TextureSourceV1.create_standalone(
            source_kind=source_kind,
            label=resolved_path.name,
            content_hash=c_hash,
            stage_id=stage_id or merged_attrs.get("stage_id"),
            dataset_id=ds_path or "root",
            run_id=merged_attrs.get("run_id"),
            path=str(resolved_path),
            manifest_meta={"layout": layout, "shape": list(shape)},
        )
    finally:
        closer()

    def _iter() -> Iterator[TextureFrameV1]:
        rt, close_fn, _ = _open_zarr_root_and_closer(store_path)
        try:
            arr_node = rt[ds_path] if ds_path else rt
            nx, ny, nz = grid_shape
            for idx in range(frame_count):
                decoded = read_structured_zarr_state(
                    arr_node,
                    array_attrs=array_attrs,
                    store_attrs=store_attrs,
                    sample=idx,
                    label=str(ds_path or resolved_path.name),
                )
                vol = np.asarray(decoded.values, dtype=np.float64).reshape((nz, ny, nx, 3))
                plane_arr = _extract_fdm_plane_from_zyxc(vol, support, resolved_layer)
                yield TextureFrameV1.build(
                    sequence=idx,
                    magnetization=plane_arr,
                    support=support,
                    source_id=src.source_id,
                    source_step=idx,
                    source_time_s=times_list[idx],
                    time_kind=resolved_time_kind,
                    storage_index=idx,
                    energy_J=energies_list[idx],
                )
        finally:
            close_fn()

    return TextureFrameStream(source=src, support=support, frame_count=frame_count, _factory=_iter)


def open_texture_frames_from_hdf5(
    path: str | Path,
    *,
    dataset: str | None = None,
    stage_id: str | None = None,
    plane: str = "xy",
    layer: int | None = None,
    slice_coordinate_m: float | None = None,
    object_id: str = "default",
    cell_size_m: Sequence[float] | None = None,
    origin_m: Sequence[float] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    periodic_axes: tuple[bool, bool] | None = None,
    period_vectors_uv_m: tuple[tuple[float, float] | None, tuple[float, float] | None] = (None, None),
    roi_bounds_uv_m: tuple[float, float, float, float] | None = None,
    orientation_sign: Literal[1, -1] = 1,
    time_kind: TimeKind | None = None,
) -> TextureFrameStream:
    """Stream frames from an HDF5 archive without mutating the source file."""
    try:
        import h5py
    except ModuleNotFoundError as exc:
        raise ModuleNotFoundError("HDF5 texture reading requires h5py") from exc

    resolved_path = Path(path).resolve()
    if not resolved_path.is_file():
        raise FileNotFoundError(f"HDF5 file does not exist: {resolved_path}")

    with h5py.File(resolved_path, "r") as handle:
        if dataset is not None:
            ds_path = dataset
        elif stage_id is not None:
            candidates: list[str] = []
            handle.visititems(
                lambda name, obj: candidates.append(name)
                if isinstance(obj, h5py.Dataset)
                and name.endswith("/fields/m")
                and stage_id in name.split("/")
                else None
            )
            if not candidates:
                raise ValueError(f"Stage {stage_id!r} not found in HDF5 {resolved_path}")
            ds_path = sorted(candidates)[0]
        else:
            found = find_zarr_state_dataset(handle, resolved_path, vector_only=True)
            if found is None:
                raise ValueError(f"No vector magnetization dataset found in HDF5 {resolved_path}")
            ds_path = found

        dset = handle[ds_path]
        if not isinstance(dset, h5py.Dataset):
            raise ValueError(f"{ds_path!r} in {resolved_path} is not an HDF5 Dataset")
        store_attrs = attrs_to_dict(handle.attrs)
        array_attrs = attrs_to_dict(dset.attrs)
        # Decode JSON-encoded dict attributes common in HDF5 writers
        for dct in (store_attrs, array_attrs):
            for k, v in list(dct.items()):
                if isinstance(v, str) and v.startswith(("{", "[")):
                    try:
                        dct[k] = json.loads(v)
                    except ValueError:
                        pass
        merged_attrs = {**store_attrs, **array_attrs}
        shape = tuple(int(s) for s in dset.shape)
        layout = classify_zarr_state_layout(shape, array_attrs)
        has_time_axis = layout in (
            LAYOUT_MUMAX3_TZYXC,
            LAYOUT_FULLMAG_FIELD_SERIES,
            LAYOUT_FULLMAG_STAGE_AUTOSAVE,
        )
        frame_count = shape[0] if has_time_axis else 1

        first_state = read_structured_zarr_state(
            dset,
            array_attrs=array_attrs,
            store_attrs=store_attrs,
            sample=0,
            label=str(ds_path),
        )
        grid_shape = first_state.grid_shape
        spacing = tuple(float(v) for v in cell_size_m) if cell_size_m is not None else first_state.grid_spacing  # type: ignore[assignment]
        origin = tuple(float(v) for v in origin_m) if origin_m is not None else (first_state.grid_origin or (0.0, 0.0, 0.0))  # type: ignore[assignment]
        if grid_shape is None or spacing is None:
            raise ValueError(
                f"HDF5 dataset {ds_path!r} in {resolved_path} does not specify FDM grid_shape and cell_size_m"
            )
        if len(spacing) == 2:
            spacing = (spacing[0], spacing[1], spacing[0])
        if len(origin) == 2:
            origin = (origin[0], origin[1], 0.0)

        table_arr: NDArray[np.float64] | None = None
        table_quantities: Sequence[str] | None = None
        if "/fields/" in ds_path:
            stage_prefix = ds_path.split("/fields/")[0]
            tbl_key = f"{stage_prefix}/table"
            if tbl_key in handle and isinstance(handle[tbl_key], h5py.Dataset):
                t_attrs = attrs_to_dict(handle[tbl_key].attrs)
                raw_q = t_attrs.get("quantities")
                if isinstance(raw_q, str) and raw_q.startswith("["):
                    raw_q = json.loads(raw_q)
                table_quantities = raw_q
                table_arr = np.asarray(handle[tbl_key][...], dtype=np.float64)

        times_list, resolved_time_kind = _extract_times_and_kind_from_attrs(
            merged_attrs,
            frame_count,
            override_time_kind=time_kind,
        )
        energies_list = _match_table_energies(table_arr, table_quantities, times_list)

        extents = (grid_shape[0] * spacing[0], grid_shape[1] * spacing[1], grid_shape[2] * spacing[2])
        res_plane, _, _, _, _ = canonical_plane_frame(
            plane, extents_xyz_m=extents, orientation_sign=orientation_sign
        )
        resolved_pbc = (
            periodic_axes
            if periodic_axes is not None
            else _extract_periodic_from_attrs(merged_attrs, res_plane)
        )

        support, resolved_layer = _build_fdm_support_metadata(
            grid_shape_xyz=grid_shape,
            cell_size_xyz_m=spacing,
            origin_xyz_m=origin,
            plane=plane,
            layer=layer,
            slice_coordinate_m=slice_coordinate_m,
            object_id=object_id,
            active_mask=active_mask,
            periodic_axes=resolved_pbc,
            period_vectors_uv_m=period_vectors_uv_m,
            roi_bounds_uv_m=roi_bounds_uv_m,
            orientation_sign=orientation_sign,
        )

        c_hash = canonical_sha256(
            str(resolved_path),
            ds_path,
            shape,
            array_sha256(np.asarray(first_state.values, dtype=np.float64)),
            times_list,
        )
        src = TextureSourceV1.create_standalone(
            source_kind="hdf5",
            label=resolved_path.name,
            content_hash=c_hash,
            stage_id=stage_id or merged_attrs.get("stage_id"),
            dataset_id=ds_path,
            run_id=merged_attrs.get("run_id"),
            path=str(resolved_path),
            manifest_meta={"layout": layout, "shape": list(shape)},
        )

    def _iter() -> Iterator[TextureFrameV1]:
        with h5py.File(resolved_path, "r") as h5f:
            dset_live = h5f[ds_path]
            nx, ny, nz = grid_shape
            for idx in range(frame_count):
                decoded = read_structured_zarr_state(
                    dset_live,
                    array_attrs=array_attrs,
                    store_attrs=store_attrs,
                    sample=idx,
                    label=str(ds_path),
                )
                vol = np.asarray(decoded.values, dtype=np.float64).reshape((nz, ny, nx, 3))
                plane_arr = _extract_fdm_plane_from_zyxc(vol, support, resolved_layer)
                yield TextureFrameV1.build(
                    sequence=idx,
                    magnetization=plane_arr,
                    support=support,
                    source_id=src.source_id,
                    source_step=idx,
                    source_time_s=times_list[idx],
                    time_kind=resolved_time_kind,
                    storage_index=idx,
                    energy_J=energies_list[idx],
                )

    return TextureFrameStream(source=src, support=support, frame_count=frame_count, _factory=_iter)


def _open_active_session_snapshot_frames(
    snapshot: Mapping[str, Any],
    **kwargs: Any,
) -> TextureFrameStream:
    """Build a ``TextureFrameStream`` from an API v2 ``active_session_snapshot`` mapping."""
    raw_mag = snapshot.get("latest_magnetization")
    if raw_mag is None:
        raise ValueError("ERR_CODE:missing_frame:active_session_snapshot has no latest_magnetization")

    grid = snapshot.get("grid")
    grid_map = dict(grid) if isinstance(grid, Mapping) else {}
    nx = int(grid_map.get("nx", grid_map.get("Nx", 0)) or 0)
    ny = int(grid_map.get("ny", grid_map.get("Ny", 0)) or 0)
    nz = int(grid_map.get("nz", grid_map.get("Nz", 1)) or 1)
    dx = float(grid_map.get("dx", 2.0e-9) or 2.0e-9)
    dy = float(grid_map.get("dy", 2.0e-9) or 2.0e-9)
    dz = float(grid_map.get("dz", 2.0e-9) or 2.0e-9)

    mag_arr = np.asarray(raw_mag, dtype=np.float64)
    if mag_arr.size == 0:
        raise ValueError("ERR_CODE:missing_frame:active_session_snapshot latest_magnetization is empty")

    if mag_arr.ndim == 1:
        if mag_arr.size % 3 != 0:
            raise ValueError(
                f"active_session_snapshot flat magnetization length {mag_arr.size} is not divisible by 3"
            )
        n_cells = mag_arr.size // 3
        if nx > 0 and ny > 0 and nz > 0 and nx * ny * nz == n_cells:
            mag_arr = mag_arr.reshape((1, nz, ny, nx, 3))
        elif nx > 0 and ny > 0 and nx * ny == n_cells:
            mag_arr = mag_arr.reshape((1, 1, ny, nx, 3))
        else:
            side = max(1, int(round(math.sqrt(n_cells))))
            if side * side != n_cells:
                raise ValueError(
                    f"Cannot infer 2D/3D grid shape for {n_cells} cells without explicit grid nx/ny/nz"
                )
            mag_arr = mag_arr.reshape((1, 1, side, side, 3))
    elif mag_arr.ndim == 2 and mag_arr.shape[1] == 3:
        n_cells = mag_arr.shape[0]
        if nx > 0 and ny > 0 and nz > 0 and nx * ny * nz == n_cells:
            mag_arr = mag_arr.reshape((1, nz, ny, nx, 3))
        elif nx > 0 and ny > 0 and nx * ny == n_cells:
            mag_arr = mag_arr.reshape((1, 1, ny, nx, 3))
        else:
            raise ValueError(
                f"Cannot reshape (N={n_cells}, 3) active_session_snapshot magnetization without matching grid"
            )

    call_kwargs = dict(kwargs)
    call_kwargs.setdefault("cell_size_m", (dx, dy, dz))
    t_raw = snapshot.get("time_s")
    t_kind_raw = snapshot.get("time_kind")
    if t_raw is not None and "times_s" not in call_kwargs:
        call_kwargs["times_s"] = [float(t_raw)]
        call_kwargs.setdefault(
            "time_kind",
            str(t_kind_raw) if t_kind_raw in ("physical_s", "static", "relaxation_iteration", "assumed_1ps") else "physical_s",
        )
    elif t_kind_raw in ("physical_s", "static", "relaxation_iteration", "assumed_1ps"):
        call_kwargs.setdefault("time_kind", str(t_kind_raw))
    if snapshot.get("stage_id") is not None and call_kwargs.get("stage_id") is None:
        call_kwargs.pop("stage_id", None)
    else:
        call_kwargs.pop("stage_id", None)
    call_kwargs.pop("dataset", None)
    return open_texture_frames_from_array(mag_arr, **call_kwargs)


def open_texture_source(
    source: str | Path | Mapping[str, Any] | NDArray[Any] | Sequence[SkyrmionFrame],
    *,
    format: Literal["auto", "memory", "zarr", "hdf5"] = "auto",
    **kwargs: Any,
) -> TextureFrameStream:
    """Unified dispatcher opening an in-memory array, active snapshot mapping, Zarr store, or HDF5 file."""
    if isinstance(source, Mapping):
        if source.get("kind") == "active_session_snapshot":
            return _open_active_session_snapshot_frames(source, **kwargs)
        raise ValueError(
            f"Unsupported mapping source kind {source.get('kind')!r} for frame stream; "
            "expected kind='active_session_snapshot'"
        )
    if isinstance(source, (np.ndarray, list, tuple)):
        return open_texture_frames_from_array(source, **kwargs)
    path = Path(source)
    if format == "zarr" or (
        format == "auto"
        and (
            path.is_dir()
            or path.name.lower().endswith((".zarr", ".zarr.zip", ".zip"))
        )
    ):
        return open_texture_frames_from_zarr(path, **kwargs)
    if format == "hdf5" or (
        format == "auto" and path.name.lower().endswith((".h5", ".hdf5"))
    ):
        return open_texture_frames_from_hdf5(path, **kwargs)
    raise ValueError(f"Cannot infer texture source format for {source!r} (format={format!r})")


# ---------------------------------------------------------------------------
# Lossless fullmag.skyrmion.v1 import / export adapter
# ---------------------------------------------------------------------------


def _map_skyrmion_v1_status(status: str) -> tuple[QualityCode, tuple[QualityCode, ...]]:
    if status == "ok":
        return "ok", ()
    if status == "under_resolved":
        return "under_resolved", ("under_resolved",)
    if status in ("topology_lost", "invalid"):
        return "not_identifiable", ("not_identifiable",)
    raise ValueError(f"Unknown fullmag.skyrmion.v1 sample status: {status!r}")


def import_skyrmion_v1_report(
    report_or_path: str | Path | Mapping[str, Any],
    *,
    object_id: str = "default",
) -> TextureResultV1:
    """Losslessly import a ``fullmag.skyrmion.v1`` trajectory report into ``TextureResultV1``."""
    path_str: str | None = None
    if isinstance(report_or_path, (str, Path)):
        resolved = Path(report_or_path).resolve()
        raw_bytes = resolved.read_bytes()
        payload = json.loads(raw_bytes.decode("utf-8"))
        content_hash = hashlib.sha256(raw_bytes).hexdigest()
        path_str = str(resolved)
    elif isinstance(report_or_path, Mapping):
        payload = dict(report_or_path)
        content_hash = canonical_sha256(payload)
    else:
        raise TypeError("report_or_path must be a file path or mapping")

    if payload.get("schema") != SKYRMION_SCHEMA_V1:
        raise ValueError(
            f"Expected schema {SKYRMION_SCHEMA_V1!r}, got {payload.get('schema')!r}"
        )
    source_name = payload.get("source")
    if not isinstance(source_name, str) or not source_name.strip():
        raise ValueError("skyrmion.v1 'source' must be a non-empty string")
    layer = payload.get("layer")
    if isinstance(layer, bool) or not isinstance(layer, int) or layer < 0:
        raise ValueError("skyrmion.v1 'layer' must be a non-negative integer")
    raw_samples = payload.get("samples")
    if not isinstance(raw_samples, list):
        raise ValueError("skyrmion.v1 'samples' must be a list")

    src = TextureSourceV1.create_standalone(
        source_kind="skyrmion_v1",
        label=source_name,
        content_hash=content_hash,
        dataset_id=source_name,
        path=path_str,
        manifest_meta={"legacy_schema": SKYRMION_SCHEMA_V1, "legacy_source": source_name, "layer": layer},
    )
    support = TextureSupportV1(
        support_id=deterministic_id("sup", src.source_id, object_id, "xy", layer),
        object_id=object_id,
        discretization="fdm",
        plane="xy",
        requested_plane="xy",
        layer_index=layer,
        slice_coordinate_m=0.0,
        slice_mode="fdm_layer",
        method_id="legacy_skyrmion_v1_signed_moment",
    )
    cfg = TextureConfigV1(texture_family="skyrmion")
    analysis_id = deterministic_id("ana", src.source_id, support.support_id, cfg.config_hash())
    track_id = deterministic_id("trk", analysis_id, 0, 0)

    frame_summaries: list[TextureFrameResultV1] = []
    detections: list[TextureDetectionV1] = []
    tracks: list[TextureTrackSampleV1] = []
    events: list[TextureEventV1] = []
    gaps: list[dict[str, Any]] = []

    seg_index = 0
    segment_id = deterministic_id("seg", track_id, seg_index)
    prev_sample_id: str | None = None
    prev_det_id: str | None = None
    was_active = False

    for seq, row in enumerate(raw_samples):
        t_s = float(row["time_s"])
        if not math.isfinite(t_s):
            raise ValueError(f"Non-finite time_s at sample {seq}")
        q_val = float(row["q"]) if row.get("q") is not None else None
        x_val = float(row["x_m"]) if row.get("x_m") is not None else None
        y_val = float(row["y_m"]) if row.get("y_m") is not None else None
        vx_val = float(row["vx_m_s"]) if row.get("vx_m_s") is not None else None
        vy_val = float(row["vy_m_s"]) if row.get("vy_m_s") is not None else None
        e_val = float(row["energy_J"]) if row.get("energy_J") is not None else None
        status = str(row["status"])
        qual, r_codes = _map_skyrmion_v1_status(status)

        frame_id = deterministic_id("frm", src.source_id, seq, t_s)
        has_pos = status == "ok" and x_val is not None and y_val is not None

        det_list: list[TextureDetectionV1] = []
        det_id: str | None = None
        if has_pos:
            assert x_val is not None and y_val is not None
            det_id = deterministic_id("det", frame_id, object_id, 0)
            det = TextureDetectionV1(
                detection_id=det_id,
                frame_id=frame_id,
                object_id=object_id,
                texture_class="skyrmion",
                center_m=(x_val, y_val),
                center_xyz_m=(x_val, y_val, 0.0),
                center_method="legacy_skyrmion_v1",
                q_local=q_val,
                topology_quality=qual,
                fit_quality=qual,
                quality=qual,
                reason_codes=r_codes,
            )
            det_list.append(det)
            detections.append(det)
            if not was_active and seq > 0:
                seg_index += 1
                segment_id = deterministic_id("seg", track_id, seg_index)
            was_active = True
        else:
            if was_active:
                events.append(
                    TextureEventV1(
                        event_id=deterministic_id("evt", analysis_id, "lost", seq, track_id),
                        kind="annihilation_candidate" if status == "topology_lost" else "lost",
                        status="candidate",
                        t_begin_s=t_s,
                        t_end_s=t_s,
                        frame_begin_seq=seq,
                        frame_end_seq=seq,
                        object_id=object_id,
                        before_ids=(track_id,),
                        reason_codes=r_codes,
                        details={"legacy_status": status},
                    )
                )
            was_active = False
            prev_sample_id = None
            prev_det_id = None
            gaps.append({"sequence": seq, "time_s": t_s, "legacy_status": status})

        pos_tuple = (x_val, y_val) if (x_val is not None and y_val is not None) else None
        vel_tuple = (vx_val, vy_val) if (vx_val is not None and vy_val is not None) else None
        sample_rec = TextureTrackSampleV1(
            analysis_id=analysis_id,
            track_id=track_id,
            segment_id=segment_id,
            frame_id=frame_id,
            sequence=seq,
            time_s=t_s,
            object_id=object_id,
            detection_id=det_id,
            texture_class="skyrmion",
            wrapped_m=pos_tuple,
            unwrapped_m=pos_tuple,
            image_shift=(0, 0),
            velocity_m_s=vel_tuple,
            q_local=q_val,
            energy_J=e_val,
            predecessor_sample_id=prev_sample_id if has_pos else None,
            predecessor_detection_id=prev_det_id if has_pos else None,
            legacy_status=status,
            quality=qual,
            reason_codes=r_codes,
        )
        tracks.append(sample_rec)
        if has_pos:
            prev_sample_id = sample_rec.sample_id
            prev_det_id = det_id

        frame_summaries.append(
            TextureFrameResultV1(
                frame_id=frame_id,
                sequence=seq,
                time_s=t_s,
                time_kind="physical_s",
                object_id=object_id,
                scene_class="localized_textures" if has_pos else ("invalid" if status == "invalid" else "uniform"),
                q_total=q_val,
                q_assigned=q_val if has_pos else 0.0,
                q_unassigned_residual=0.0 if (has_pos and q_val is not None) else q_val,
                total_area_m2=0.0,
                assigned_area_m2=0.0,
                unassigned_area_m2=0.0,
                detections=tuple(det_list),
                energy_J=e_val,
                quality=qual,
                reason_codes=r_codes,
            )
        )

    return TextureResultV1(
        schema=TEXTURE_SCHEMA_V1,
        algorithm_version=ALGORITHM_VERSION_V1,
        analysis_id=analysis_id,
        source=src,
        support=support,
        config=cfg,
        provenance={
            "imported_from_schema": SKYRMION_SCHEMA_V1,
            "legacy_source": source_name,
            "layer": layer,
            "requested_analysis_device": cfg.requested_device,
            "resolved_analysis_device": cfg.resolved_device,
            "field_frames_available": False,
        },
        frame_summaries=tuple(frame_summaries),
        detections=tuple(detections),
        tracks=tuple(tracks),
        events=tuple(events),
        gaps=tuple(gaps),
        coverage={
            "total_frames": len(raw_samples),
            "valid_position_frames": sum(1 for s in tracks if s.unwrapped_m is not None),
            "t_min_s": tracks[0].time_s if tracks else None,
            "t_max_s": tracks[-1].time_s if tracks else None,
        },
        data_hashes={"legacy_report_sha256": content_hash},
        complete=True,
    )


def export_skyrmion_v1_report(
    result: TextureResultV1,
    *,
    track_id: str | None = None,
    source_name: str | None = None,
    layer: int | None = None,
) -> SkyrmionReport:
    """Export a single-track ``TextureResultV1`` back to ``fullmag.skyrmion.v1`` JSON dict."""
    t_ids = result.track_ids()
    selected_track_id: str | None = track_id
    if selected_track_id is None:
        if len(t_ids) > 1:
            raise ValueError(
                f"Cannot export multi-core TextureResultV1 ({len(t_ids)} tracks) to single-core "
                "fullmag.skyrmion.v1 without specifying track_id="
            )
        selected_track_id = t_ids[0] if t_ids else None

    resolved_source = (
        source_name
        or result.source.manifest_meta.get("legacy_source")
        or result.source.dataset_id
        or result.source.source_id
    )
    resolved_layer = (
        layer
        if layer is not None
        else (
            result.support.layer_index
            if result.support.layer_index is not None
            else int(result.source.manifest_meta.get("layer", 0))
        )
    )

    by_seq: dict[int, TextureTrackSampleV1] = {}
    if selected_track_id is not None:
        for sample in result.get_track(selected_track_id):
            by_seq[sample.sequence] = sample

    samples_out: list[SkyrmionSample] = []
    for summary in result.frame_summaries:
        if summary.time_s is None:
            raise ValueError("fullmag.skyrmion.v1 export requires physical time_s on every frame")
        sample = by_seq.get(summary.sequence)
        if sample is not None and sample.legacy_status in ("ok", "topology_lost", "under_resolved", "invalid"):
            status: SkyrmionStatus = sample.legacy_status  # type: ignore[assignment]
            q_val = sample.q_local if sample.q_local is not None else summary.q_total
            pos = sample.unwrapped_m if sample.unwrapped_m is not None else sample.wrapped_m
            vel = sample.velocity_m_s
            e_val = sample.energy_J if sample.energy_J is not None else summary.energy_J
        elif sample is not None and sample.quality == "ok" and sample.x_m is not None and sample.y_m is not None:
            status = "ok"
            q_val = sample.q_local
            pos = (sample.x_m, sample.y_m)
            vel = sample.velocity_m_s
            e_val = sample.energy_J if sample.energy_J is not None else summary.energy_J
        else:
            if summary.quality == "under_resolved":
                status = "under_resolved"
            elif summary.scene_class == "invalid" or summary.q_total is None:
                status = "invalid"
            else:
                status = "topology_lost"
            q_val = summary.q_total
            pos = None
            vel = None
            e_val = summary.energy_J

        samples_out.append(
            {
                "time_s": float(summary.time_s),
                "q": q_val,
                "x_m": pos[0] if pos is not None else None,
                "y_m": pos[1] if pos is not None else None,
                "vx_m_s": vel[0] if vel is not None else None,
                "vy_m_s": vel[1] if vel is not None else None,
                "energy_J": e_val,
                "status": status,
            }
        )

    return {
        "schema": SKYRMION_SCHEMA_V1,
        "source": str(resolved_source),
        "layer": int(resolved_layer),
        "samples": samples_out,
    }
