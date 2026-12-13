"""Safe path containment and bounded asset readers for MuMax3 (.mx3) inputs."""

from __future__ import annotations

from pathlib import Path
import re
import stat

DEFAULT_MAX_ASSET_BYTES = 16 * 1024 * 1024  # 16 MiB
DEFAULT_MAX_OVF_HEADER_LINES = 100


def resolve_contained_asset_path(
    source_path: Path | None,
    raw_path: str,
    *,
    max_bytes: int = DEFAULT_MAX_ASSET_BYTES,
) -> tuple[Path | None, str | None, bool]:
    """Validate and resolve a relative asset path inside ``source_path.parent``.

    Returns ``(resolved_path, error_reason, is_security_violation)``.
    """
    if not raw_path or "\x00" in raw_path:
        return None, f"invalid empty or null-byte asset path {raw_path!r}", True

    # Reject Windows drive-prefixed paths, backslash roots, and POSIX absolutes uniformly.
    if raw_path.startswith(("/", "\\")) or (len(raw_path) >= 2 and raw_path[1] == ":"):
        return None, f"absolute asset path {raw_path!r} escapes script directory", True

    candidate = Path(raw_path)
    if candidate.is_absolute():
        return None, f"absolute asset path {raw_path!r} escapes script directory", True
    if ".." in candidate.parts:
        return None, f"parent-traversal asset path {raw_path!r} escapes script directory", True

    if source_path is None:
        return None, f"relative asset path {raw_path!r} cannot be verified without source_path", False

    base = source_path.resolve(strict=False).parent
    resolved = (base / candidate).resolve(strict=False)
    if not resolved.is_relative_to(base):
        return None, f"asset path {raw_path!r} escapes base directory", True

    try:
        st = resolved.stat()
    except OSError:
        return None, f"asset file {raw_path!r} does not exist or cannot be opened", False

    if not stat.S_ISREG(st.st_mode):
        return None, f"asset path {raw_path!r} is not a regular file", True

    if st.st_size > max_bytes:
        return (
            None,
            f"asset file {raw_path!r} exceeds maximum allowed size ({max_bytes} bytes)",
            True,
        )

    return resolved, None, False


def read_bounded_text(path: Path, *, max_bytes: int = DEFAULT_MAX_ASSET_BYTES) -> str:
    """Read UTF-8 text from an already-validated regular file with a byte cap."""
    with path.open("rb") as handle:
        raw = handle.read(max_bytes + 1)
    if len(raw) > max_bytes:
        raise ValueError(f"asset file {path.name!r} exceeds maximum allowed size ({max_bytes} bytes)")
    return raw.decode("utf-8", errors="replace")


def parse_ovf_header(path: Path) -> tuple[tuple[int, int, int], tuple[float, float, float]] | None:
    """Extract (grid_size, cell_size) from an OVF header block."""
    meta: dict[str, float] = {}
    try:
        with path.open("rb") as handle:
            for _ in range(DEFAULT_MAX_OVF_HEADER_LINES):
                raw = handle.readline(4096)
                if not raw:
                    break
                line = raw.decode("latin1").strip()
                if line.startswith("# Begin: Data"):
                    break
                match = re.match(r"^#\s*([a-zA-Z0-9_]+)\s*:\s*(.+)$", line)
                if match:
                    key = match.group(1).lower()
                    if key in {"xnodes", "ynodes", "znodes", "xstepsize", "ystepsize", "zstepsize"}:
                        meta[key] = float(match.group(2).strip())
    except (OSError, ValueError):
        return None
    required = ("xnodes", "ynodes", "znodes", "xstepsize", "ystepsize", "zstepsize")
    if not all(k in meta for k in required):
        return None
    return (
        (int(meta["xnodes"]), int(meta["ynodes"]), int(meta["znodes"])),
        (float(meta["xstepsize"]), float(meta["ystepsize"]), float(meta["zstepsize"])),
    )


def load_csv_datafile(
    path: Path, xcol: int, ycol: int, *, max_bytes: int = DEFAULT_MAX_ASSET_BYTES
) -> list[tuple[float, float]]:
    """Load bounded two-column tabular samples for FunctionFromDatafile."""
    points: list[tuple[float, float]] = []
    try:
        text = read_bounded_text(path, max_bytes=max_bytes)
    except (OSError, ValueError):
        return points
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = [p.strip() for p in re.split(r"[,;\s]+", line) if p.strip()]
        if max(xcol, ycol) < len(parts):
            try:
                points.append((float(parts[xcol]), float(parts[ycol])))
            except ValueError:
                continue
    return points


def eval_csv_points(points: list[tuple[float, float]], method: str, x: float) -> float:
    """Evaluate linear, step, or nearest interpolation over sorted CSV samples."""
    if not points:
        return 0.0
    mode = method.lower()
    if x <= points[0][0]:
        return points[0][1]
    if x >= points[-1][0]:
        return points[-1][1]
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        if x0 <= x <= x1:
            if mode == "step":
                return y0
            if mode == "nearest":
                return y0 if abs(x - x0) <= abs(x1 - x) else y1
            if x1 == x0:
                return y0
            return y0 + (y1 - y0) * ((x - x0) / (x1 - x0))
    return points[-1][1]


__all__ = [
    "DEFAULT_MAX_ASSET_BYTES",
    "eval_csv_points",
    "load_csv_datafile",
    "parse_ovf_header",
    "read_bounded_text",
    "resolve_contained_asset_path",
]
