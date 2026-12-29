"""Read single samples of an uncompressed ``[sample, value]`` Zarr v2 array.

Fullmag groups many samples in one chunk file. Older stores keep one sample per
chunk; both layouts are described by ``.zarray`` and read the same way here.
"""
from __future__ import annotations

import json
from pathlib import Path

import numpy as np


def zarr_row_bytes(array_dir: Path, index: int) -> bytes:
    """Return the little-endian FP64 bytes of one sample, or raise ``ValueError``."""
    meta = json.loads((array_dir / ".zarray").read_text(encoding="utf-8"))
    shape, chunks = meta.get("shape", []), meta.get("chunks", [])
    if (
        len(shape) != 2
        or len(chunks) != 2
        or chunks[0] < 1
        or chunks[1] != shape[1]
        or meta.get("dtype") != "<f8"
        or meta.get("order", "C") != "C"
        or meta.get("compressor") is not None
        or meta.get("filters")
    ):
        raise ValueError(f"{array_dir}: expected uncompressed FP64 rows, got {meta}")
    if not 0 <= index < shape[0]:
        raise ValueError(f"{array_dir}: sample {index} is outside {shape}")
    rows, row_bytes = chunks[0], 8 * shape[1]
    separator = meta.get("dimension_separator", ".")
    path = array_dir / f"{index // rows}{separator}0"
    try:
        size = path.stat().st_size
        with path.open("rb") as stream:
            stream.seek((index % rows) * row_bytes)
            payload = stream.read(row_bytes)
    except OSError as exc:
        raise ValueError(f"missing sample chunk {path}: {exc}") from exc
    if size != rows * row_bytes or len(payload) != row_bytes:
        raise ValueError(f"{path}: sample chunk has the wrong length")
    return payload


def zarr_row(array_dir: Path, index: int) -> np.ndarray:
    """Return one sample as a read-only FP64 vector."""
    return np.frombuffer(zarr_row_bytes(array_dir, index), dtype="<f8")
