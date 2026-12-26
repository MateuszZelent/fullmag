"""Partition an exchange operator, keeping owned rows before unique ghost rows."""
from __future__ import annotations

from bisect import bisect_right
from dataclasses import dataclass
import math


MU0 = 4e-7 * math.pi
MS = 8e5
A = 13e-12
VECTOR_BYTES = 3 * 8  # Row-major FP64 xyz.


@dataclass(frozen=True)
class Problem:
    name: str
    volumes: tuple[float, ...]
    # One (i, j, weight in joules) entry for each undirected connection.
    edges: tuple[tuple[int, int, float], ...]
    row_width: int


def film(nx: int = 17, ny: int = 11) -> Problem:
    """Open, uniform, one-cell-thick film. Only whole x rows change owner."""
    if nx < 1 or ny < 1 or nx * ny < 2:
        raise ValueError("the film needs at least two cells")
    dx, dy, dz = 3e-9, 4e-9, 2e-9
    volume = dx * dy * dz
    edges = []
    for i in range(nx * ny):
        if i % nx + 1 < nx:
            edges.append((i, i + 1, A * volume / dx**2))
        if i + nx < nx * ny:
            edges.append((i, i + nx, A * volume / dy**2))
    return Problem("fdm_film", (volume,) * (nx * ny), tuple(edges), nx)


def p1_pair() -> Problem:
    """Exact P1 fixture: origin, +x, +y, +z, -z. Shared face (0,1,2)."""
    length = 6e-9
    quarter_volume = length**3 / 24
    multiplicity = (2, 2, 2, 1, 1)
    weights = tuple((0, j, multiplicity[j] * A * length / 6) for j in range(1, 5))
    return Problem("fem_p1_pair", tuple(n * quarter_volume for n in multiplicity), weights, 1)


@dataclass(frozen=True)
class Transfer:
    owner: int
    source: int  # Local row on the owner.
    destination: int  # Local row in the recipient's halo.
    count: int


@dataclass(frozen=True)
class Block:
    start: int
    rows: int
    ghosts: tuple[int, ...]
    transfers: tuple[Transfer, ...]
    offsets: tuple[int, ...]
    columns: tuple[int, ...]
    values: tuple[float, ...]


def partition(problem: Problem, parts: int) -> tuple[Block, ...]:
    """Build the CSR and transfer schedule once, outside field evaluations."""
    n, width = len(problem.volumes), problem.row_width
    if type(parts) is not int or parts not in (1, 2, 4):
        raise ValueError("expected 1, 2 or 4 partitions")
    if width <= 0 or n % width or n // width < parts or n >= 2**31:
        raise ValueError("incomplete or empty partitions, or int32 overflow")
    if not all(math.isfinite(v) and v > 0 for v in problem.volumes):
        raise ValueError("invalid volume")
    rows = [{} for _ in range(n)]
    for i, j, weight in problem.edges:
        if not (0 <= i < j < n) or j in rows[i] or not math.isfinite(weight):
            raise ValueError("invalid or duplicate connection")
        rows[i][j] = rows[j][i] = weight
    quotient, remainder = divmod(n // width, parts)
    cuts = [(p * quotient + min(p, remainder)) * width for p in range(parts + 1)]
    blocks = []
    for start, stop in zip(cuts, cuts[1:]):
        size = stop - start
        ghosts = sorted({j for row in rows[start:stop] for j in row if not start <= j < stop})
        local = {j: size + k for k, j in enumerate(ghosts)}
        transfers: list[Transfer] = []
        for j in ghosts:
            owner = bisect_right(cuts, j) - 1
            source = j - cuts[owner]
            if (transfers and transfers[-1].owner == owner
                    and transfers[-1].source + transfers[-1].count == source):
                prev = transfers[-1]
                transfers[-1] = Transfer(owner, prev.source, prev.destination, prev.count + 1)
            else:
                transfers.append(Transfer(owner, source, local[j], 1))

        offsets, columns, values = [0], [], []
        for i in range(start, stop):
            scale = 2 / (MU0 * MS * problem.volumes[i])
            entries = {j - start if start <= j < stop else local[j]: w * scale
                       for j, w in rows[i].items()}
            entries[i - start] = -math.fsum(entries.values())
            for col, value in sorted(entries.items()):
                if not math.isfinite(value):
                    raise ValueError("nonfinite exchange coefficient")
                columns.append(col)
                values.append(value)
            offsets.append(len(columns))
        if len(values) >= 2**31:
            raise ValueError("CSR exceeds int32 indexing")
        blocks.append(Block(start, size, tuple(ghosts), tuple(transfers),
                            tuple(offsets), tuple(columns), tuple(values)))
    return tuple(blocks)


def states(problem: Problem):
    """Reuse the same three inputs for every physical and virtual partition count."""
    n = len(problem.volumes)
    yield "uniform", (1.0, 0.0, 0.0) * n
    texture = []
    for i in range(n):
        v = (math.cos(i * 0.31), math.sin(i * 0.31), 0.33 * math.cos(i * 0.59))
        norm = math.hypot(*v)
        texture.extend(x / norm for x in v)
    yield "texture", tuple(texture)
    impulse = list((1.0, 0.0, 0.0) * n)
    # First row of the second half for both two and four parts in these fixtures.
    pivot = ((n // problem.row_width + 1) // 2) * problem.row_width
    pivot = min(pivot, n - 1)
    impulse[3 * pivot:3 * pivot + 3] = [0.0, 0.0, 1.0]
    yield "interface", tuple(impulse)


def reference(problem: Problem, m: tuple[float, ...]) -> tuple[list[float], float]:
    """Independent pair sum. No CSR, ghost indices or device reduction."""
    if len(m) != 3 * len(problem.volumes) or not all(map(math.isfinite, m)):
        raise ValueError("invalid magnetization")
    field = [0.0] * len(m)
    energy = 0.0
    for i, j, weight in problem.edges:
        for component in range(3):
            a, b = 3 * i + component, 3 * j + component
            diff = m[b] - m[a]
            field[a] += weight * diff
            field[b] -= weight * diff
            energy += weight * diff**2
    for k in range(len(field)):
        field[k] *= 2 / (MU0 * MS * problem.volumes[k // 3])
    return field, energy


def check_result(problem: Problem, m: tuple[float, ...], field: list[float]) -> dict:
    expected, energy = reference(problem, m)
    if len(field) != len(expected) or not all(map(math.isfinite, field)):
        raise ValueError("incomplete or nonfinite exchange field")
    errors = [abs(x - y) for x, y in zip(field, expected)]
    for index, (err, target) in enumerate(zip(errors, expected)):
        if err > 1e-7 + 1e-12 * abs(target):
            raise ValueError(f"{problem.name}: H[{index}] error {err} A/m")
    measured = -0.5 * MU0 * MS * math.fsum(
        problem.volumes[k // 3] * x * field[k] for k, x in enumerate(m))
    if not math.isfinite(measured) or abs(measured - energy) > 1e-30 + 1e-12 * abs(energy):
        raise ValueError(f"{problem.name}: exchange energy mismatch {measured} vs {energy} J")
    return {"max_field_error_A_per_m": max(errors), "energy_J": measured,
            "energy_error_J": abs(measured - energy)}

def validate_blocks(blocks: tuple[Block, ...]) -> None:
    """Check all pointer ranges before constructing any CUDA descriptors."""
    start = 0
    for b in blocks:
        if b.start != start or b.rows <= 0:
            raise ValueError("noncontiguous row ownership")
        start += b.rows
        if (len(b.offsets) != b.rows + 1 or b.offsets[0] != 0
                or b.offsets[-1] != len(b.values) or len(b.columns) != len(b.values)
                or any(a >= z for a, z in zip(b.offsets, b.offsets[1:]))
                or any(not 0 <= j < b.rows + len(b.ghosts) for j in b.columns)):
            raise ValueError("invalid local CSR")
        next_row = b.rows
        for t in b.transfers:
            if not 0 <= t.owner < len(blocks):
                raise ValueError("unknown halo owner")
            src = blocks[t.owner]
            if (src is b or t.count <= 0 or t.source < 0 or t.source + t.count > src.rows
                    or t.destination != next_row):
                raise ValueError("invalid transfer range")
            lo = src.start + t.source
            if b.ghosts[next_row - b.rows:next_row - b.rows + t.count] != tuple(range(lo, lo + t.count)):
                raise ValueError("incorrect global halo indices")
            next_row += t.count
        if next_row != b.rows + len(b.ghosts):
            raise ValueError("incomplete halo")
