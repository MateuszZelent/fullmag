"""Runtime value types for MuMax3 (.mx3) interpretation (re-exports time_expr & shapes)."""

from __future__ import annotations

from array import array
from dataclasses import dataclass, field
import math
from typing import Any, Callable, Sequence

from .ast_nodes import Mx3InterpretError
from .shapes import Mx3Shape
from .time_expr import (
    BinaryTimeExpr,
    CallTimeExpr,
    ConstExpr,
    TimeExpr,
    TimeVarExpr,
    UnaryTimeExpr,
    VarRefExpr,
    _is_symbolic,
    as_time_expr,
    fmt_float,
    is_time_dependent,
    symbolic_binary,
    symbolic_unary,
)

_MAX_DENSE_FLOATS = 262_144 * 3  # 786,432 float32s (~3 MiB)


@dataclass(frozen=True)
class Mx3Vector:
    """3-component MuMax3 vector supporting scalar or symbolic components."""

    x: float | TimeExpr | SymbolicRuntimeValue
    y: float | TimeExpr | SymbolicRuntimeValue
    z: float | TimeExpr | SymbolicRuntimeValue

    @property
    def is_symbolic(self) -> bool:
        return any(_is_symbolic(c) for c in (self.x, self.y, self.z))

    def depends_on_t(self) -> bool:
        return any(
            isinstance(c, TimeExpr) and c.depends_on_t()
            for c in (self.x, self.y, self.z)
        )

    def fix(self, resolve_var: Callable[[str], Any]) -> Mx3Vector:
        comps = [
            c.fix(resolve_var) if isinstance(c, TimeExpr) else c
            for c in (self.x, self.y, self.z)
        ]
        return Mx3Vector(comps[0], comps[1], comps[2])

    def as_float_tuple(self) -> tuple[float, float, float] | None:
        if self.is_symbolic:
            return None
        return (float(self.x), float(self.y), float(self.z))

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Mx3Vector:
        vals = []
        for c in (self.x, self.y, self.z):
            if isinstance(c, TimeExpr):
                vals.append(c.eval_at(t_val, resolve_var, call_func))
            else:
                vals.append(c)
        return Mx3Vector(vals[0], vals[1], vals[2])

    def __getitem__(self, index: int) -> Any:
        if not isinstance(index, int) or isinstance(index, bool):
            raise Mx3InterpretError("Vector index must be an integer")
        if index == 0:
            return self.x
        if index == 1:
            return self.y
        if index == 2:
            return self.z
        raise Mx3InterpretError(f"Vector index out of range: {index}")

    def X(self) -> Any:
        return self.x

    def Y(self) -> Any:
        return self.y

    def Z(self) -> Any:
        return self.z

    def _combine(self, other: Mx3Vector, op: str) -> Mx3Vector:
        if not isinstance(other, Mx3Vector):
            raise Mx3InterpretError(f"Vector.{op} expects a Vector, got {type(other).__name__}")
        out = []
        for a, b in zip((self.x, self.y, self.z), (other.x, other.y, other.z)):
            if _is_symbolic(a) or _is_symbolic(b):
                out.append(symbolic_binary(op, a, b))
            else:
                out.append(float(a) + float(b) if op == "+" else float(a) - float(b))
        return Mx3Vector(out[0], out[1], out[2])

    def Add(self, other: Mx3Vector) -> Mx3Vector:
        return self._combine(other, "+")

    def Sub(self, other: Mx3Vector) -> Mx3Vector:
        return self._combine(other, "-")

    def Mul(self, factor: Any) -> Mx3Vector:
        out = []
        for c in (self.x, self.y, self.z):
            if _is_symbolic(c) or _is_symbolic(factor):
                out.append(symbolic_binary("*", c, factor))
            else:
                out.append(float(c) * float(factor))
        return Mx3Vector(out[0], out[1], out[2])

    def Div(self, divisor: Any) -> Mx3Vector:
        out = []
        for c in (self.x, self.y, self.z):
            if _is_symbolic(c) or _is_symbolic(divisor):
                out.append(symbolic_binary("/", c, divisor))
            else:
                d = float(divisor)
                out.append(math.copysign(math.inf, float(c)) if d == 0.0 and float(c) != 0.0 else (math.nan if d == 0.0 else float(c) / d))
        return Mx3Vector(out[0], out[1], out[2])

    def MAdd(self, scale: Any, other: Mx3Vector) -> Mx3Vector:
        return self.Add(other.Mul(scale))

    def Dot(self, other: Mx3Vector) -> Any:
        if not isinstance(other, Mx3Vector):
            raise Mx3InterpretError("Vector.Dot expects a Vector")
        if self.is_symbolic or other.is_symbolic:
            t0 = symbolic_binary("*", self.x, other.x)
            t1 = symbolic_binary("*", self.y, other.y)
            t2 = symbolic_binary("*", self.z, other.z)
            return symbolic_binary("+", symbolic_binary("+", t0, t1), t2)
        return float(self.x) * float(other.x) + float(self.y) * float(other.y) + float(self.z) * float(other.z)

    def Cross(self, other: Mx3Vector) -> Mx3Vector:
        if not isinstance(other, Mx3Vector):
            raise Mx3InterpretError("Vector.Cross expects a Vector")
        ax, ay, az = self.x, self.y, self.z
        bx, by, bz = other.x, other.y, other.z
        if self.is_symbolic or other.is_symbolic:
            cx = symbolic_binary("-", symbolic_binary("*", ay, bz), symbolic_binary("*", az, by))
            cy = symbolic_binary("-", symbolic_binary("*", az, bx), symbolic_binary("*", ax, bz))
            cz = symbolic_binary("-", symbolic_binary("*", ax, by), symbolic_binary("*", ay, bx))
            return Mx3Vector(cx, cy, cz)
        return Mx3Vector(
            float(ay) * float(bz) - float(az) * float(by),
            float(az) * float(bx) - float(ax) * float(bz),
            float(ax) * float(by) - float(ay) * float(bx),
        )

    def Len(self) -> Any:
        if self.is_symbolic:
            sq = self.Dot(self)
            return CallTimeExpr("sqrt", (as_time_expr(sq),))
        return math.sqrt(float(self.x) ** 2 + float(self.y) ** 2 + float(self.z) ** 2)


@dataclass(frozen=True)
class Mx3Config:
    """Initial magnetization texture generator for MuMax3 Config."""

    kind: str
    args: tuple[Any, ...] = ()
    transforms: tuple[tuple[str, tuple[Any, ...]], ...] = ()
    overlays: tuple[tuple[float, Mx3Config], ...] = ()

    def Add(self, weight: Any, other: Mx3Config) -> Mx3Config:
        if not isinstance(other, Mx3Config):
            raise Mx3InterpretError("Config.Add expects a Config")
        return Mx3Config(
            kind=self.kind,
            args=self.args,
            transforms=self.transforms,
            overlays=self.overlays + ((float(weight), other),),
        )

    def Transl(self, dx: Any, dy: Any, dz: Any) -> Mx3Config:
        return Mx3Config(
            kind=self.kind,
            args=self.args,
            transforms=self.transforms + (("Transl", (float(dx), float(dy), float(dz))),),
            overlays=self.overlays,
        )

    def RotZ(self, theta: Any) -> Mx3Config:
        return Mx3Config(
            kind=self.kind,
            args=self.args,
            transforms=self.transforms + (("RotZ", (float(theta),)),),
            overlays=self.overlays,
        )

    def Scale(self, sx: Any, sy: Any, sz: Any) -> Mx3Config:
        return Mx3Config(
            kind=self.kind,
            args=self.args,
            transforms=self.transforms + (("Scale", (float(sx), float(sy), float(sz))),),
            overlays=self.overlays,
        )


class Mx3Slice:
    """Compact 4D float32-compatible slice matching MuMax3 ``data.Slice``."""

    _is_mx3_slice = True

    def __init__(
        self,
        ncomp: int,
        size: tuple[int, int, int],
        *,
        is_mask: bool = False,
        load_path: str | None = None,
    ) -> None:
        self.ncomp = int(ncomp)
        self.size = (int(size[0]), int(size[1]), int(size[2]))
        self.is_mask = bool(is_mask)
        self.load_path = load_path
        self.set_calls = 0
        self.disabled = False
        self.freed = False
        self._sparse_overflow = False
        nx, ny, nz = self.size
        total = max(0, self.ncomp) * max(0, nx) * max(0, ny) * max(0, nz)
        if 0 < total <= _MAX_DENSE_FLOATS:
            self._dense: array[float] | None = array("f", [0.0]) * total
            self._sparse: dict[tuple[int, int, int, int], float] | None = None
        else:
            self._dense = None
            self._sparse = {}

    def Size(self) -> tuple[int, int, int]:
        return self.size

    def NComp(self) -> int:
        return self.ncomp

    def Len(self) -> int:
        nx, ny, nz = self.size
        return nx * ny * nz

    def Index(self, ix: int, iy: int, iz: int) -> int:
        nx, ny, _ = self.size
        return (int(iz) * ny + int(iy)) * nx + int(ix)

    def _flat_index(self, comp: int, ix: int, iy: int, iz: int) -> int:
        nx, ny, nz = self.size
        if not (0 <= comp < self.ncomp and 0 <= ix < nx and 0 <= iy < ny and 0 <= iz < nz):
            raise Mx3InterpretError(
                f"Slice index out of bounds: ({comp}, {ix}, {iy}, {iz}) for shape ({self.ncomp}, {nx}, {ny}, {nz})"
            )
        return ((comp * nz + iz) * ny + iy) * nx + ix

    def Get(self, comp: int, ix: int, iy: int, iz: int) -> float:
        c, x, y, z = int(comp), int(ix), int(iy), int(iz)
        if self._dense is not None:
            return float(self._dense[self._flat_index(c, x, y, z)])
        self._flat_index(c, x, y, z)
        assert self._sparse is not None
        return float(self._sparse.get((c, x, y, z), 0.0))

    def Set(self, comp: int, ix: int, iy: int, iz: int, value: float) -> None:
        c, x, y, z = int(comp), int(ix), int(iy), int(iz)
        val = float(value)
        self.set_calls += 1
        if self._dense is not None:
            self._dense[self._flat_index(c, x, y, z)] = val
            return
        self._flat_index(c, x, y, z)
        assert self._sparse is not None
        key = (c, x, y, z)
        if val == 0.0:
            self._sparse.pop(key, None)
        elif key in self._sparse or len(self._sparse) < _MAX_DENSE_FLOATS:
            self._sparse[key] = val
        else:
            self._sparse_overflow = True

    def SetScalar(self, ix: int, iy: int, iz: int, value: float) -> None:
        self.Set(0, ix, iy, iz, value)

    def SetVector(self, ix: int, iy: int, iz: int, vec: Mx3Vector | Sequence[float]) -> None:
        if isinstance(vec, Mx3Vector):
            vx, vy, vz = float(vec.x), float(vec.y), float(vec.z)
        else:
            vx, vy, vz = float(vec[0]), float(vec[1]), float(vec[2])
        self.Set(0, ix, iy, iz, vx)
        if self.ncomp > 1:
            self.Set(1, ix, iy, iz, vy)
        if self.ncomp > 2:
            self.Set(2, ix, iy, iz, vz)

    def Comp(self, comp: int) -> Mx3Slice:
        c = int(comp)
        if not 0 <= c < self.ncomp:
            raise Mx3InterpretError(f"Slice component out of bounds: {c}")
        sub = Mx3Slice(1, self.size, is_mask=self.is_mask, load_path=self.load_path)
        nx, ny, nz = self.size
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    v = self.Get(c, ix, iy, iz)
                    if v != 0.0:
                        sub.Set(0, ix, iy, iz, v)
        return sub

    def HostCopy(self) -> Mx3Slice:
        copy_slice = Mx3Slice(self.ncomp, self.size, is_mask=self.is_mask, load_path=self.load_path)
        if self._dense is not None and copy_slice._dense is not None:
            copy_slice._dense[:] = self._dense[:]
        elif self._sparse is not None and copy_slice._sparse is not None:
            copy_slice._sparse.update(self._sparse)
        copy_slice.set_calls = self.set_calls
        copy_slice._sparse_overflow = self._sparse_overflow
        return copy_slice

    def CPUAccess(self) -> bool:
        return not self.freed

    def GPUAccess(self) -> bool:
        return not self.freed

    def IsNil(self) -> bool:
        return self.freed

    def MemType(self) -> int:
        return 0 if self.freed else 1

    def Disable(self) -> None:
        self.disabled = True

    def Free(self) -> None:
        self.freed = True
        self._dense = None
        self._sparse = {}

    def non_zero_vector_entries(
        self, limit: int = 262_144
    ) -> tuple[list[tuple[int, int, int, tuple[float, float, float]]], bool]:
        """Return ([(ix, iy, iz, (vx, vy, vz)), ...], truncated)."""
        nx, ny, nz = self.size
        entries: list[tuple[int, int, int, tuple[float, float, float]]] = []
        if self._dense is not None:
            stride_z = nx * ny
            plane_c = stride_z * nz
            for iz in range(nz):
                for iy in range(ny):
                    row_off = iz * stride_z + iy * nx
                    for ix in range(nx):
                        idx = row_off + ix
                        vx = float(self._dense[idx])
                        vy = float(self._dense[plane_c + idx]) if self.ncomp > 1 else 0.0
                        vz = float(self._dense[2 * plane_c + idx]) if self.ncomp > 2 else 0.0
                        if vx != 0.0 or vy != 0.0 or vz != 0.0:
                            entries.append((ix, iy, iz, (vx, vy, vz)))
                            if len(entries) > limit:
                                return entries[:limit], True
            return entries, False
        assert self._sparse is not None
        coords = {(x, y, z) for (_, x, y, z) in self._sparse}
        for x, y, z in sorted(coords, key=lambda item: (item[2], item[1], item[0])):
            vx = float(self._sparse.get((0, x, y, z), 0.0))
            vy = float(self._sparse.get((1, x, y, z), 0.0)) if self.ncomp > 1 else 0.0
            vz = float(self._sparse.get((2, x, y, z), 0.0)) if self.ncomp > 2 else 0.0
            if vx != 0.0 or vy != 0.0 or vz != 0.0:
                entries.append((x, y, z, (vx, vy, vz)))
                if len(entries) > limit:
                    return entries[:limit], True
        return entries, False


@dataclass(frozen=True)
class Mx3Mesh:
    size: tuple[int, int, int]
    cell_size: tuple[float, float, float]
    pbc: tuple[int, int, int] = (0, 0, 0)

    def Size(self) -> tuple[int, int, int]:
        return self.size

    def CellSize(self) -> tuple[float, float, float]:
        return self.cell_size

    def WorldSize(self) -> tuple[float, float, float]:
        return (
            self.size[0] * self.cell_size[0],
            self.size[1] * self.cell_size[1],
            self.size[2] * self.cell_size[2],
        )

    def NCell(self) -> int:
        return self.size[0] * self.size[1] * self.size[2]

    def PBC(self) -> tuple[int, int, int]:
        return self.pbc

    def PBC_code(self) -> int:
        return (1 if self.pbc[0] else 0) | (2 if self.pbc[1] else 0) | (4 if self.pbc[2] else 0)

    def SetPBC(self, nx: int, ny: int, nz: int) -> None:
        pass


@dataclass
class SymbolicRuntimeValue:
    """Symbolic placeholder for MuMax3 quantities evaluated at simulation runtime."""

    name: str
    ncomp: int = 1
    unit: str = ""
    kind: str = "quantity"
    children: tuple[Any, ...] = ()
    region_id: int | None = None
    comp_idx: int | None = None
    eval_fn: Callable[[], Any] | None = field(default=None, repr=False, compare=False)
    mesh_provider: Callable[[], Mx3Mesh] | None = field(default=None, repr=False, compare=False)
    cell_provider: Callable[[int, int, int], Any] | None = field(default=None, repr=False, compare=False)
    avg_provider: Callable[[], Any] | None = field(default=None, repr=False, compare=False)
    region_provider: Callable[[int], Any] | None = field(default=None, repr=False, compare=False)
    _is_symbolic_runtime: bool = field(default=True, init=False, repr=False, compare=False)

    @property
    def is_symbolic(self) -> bool:
        return True

    def Name(self) -> str:
        return self.name

    def Unit(self) -> str:
        return self.unit

    def NComp(self) -> int:
        return self.ncomp

    def IsUniform(self) -> bool:
        return True

    def Mesh(self) -> Mx3Mesh:
        if self.mesh_provider is not None:
            return self.mesh_provider()
        return Mx3Mesh((1, 1, 1), (1.0, 1.0, 1.0))

    def Average(self) -> Any:
        if self.avg_provider is not None:
            return self.avg_provider()
        if self.ncomp == 3:
            return Mx3Vector(
                SymbolicRuntimeValue(f"{self.name}.Average()[0]", 1, self.unit, "scalar"),
                SymbolicRuntimeValue(f"{self.name}.Average()[1]", 1, self.unit, "scalar"),
                SymbolicRuntimeValue(f"{self.name}.Average()[2]", 1, self.unit, "scalar"),
            )
        return SymbolicRuntimeValue(f"{self.name}.Average()", 1, self.unit, "scalar")

    def Get(self) -> Any:
        if self.eval_fn is not None:
            return self.eval_fn()
        return self

    def Comp(self, c: int) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(
            name=f"{self.name}.Comp({int(c)})",
            ncomp=1,
            unit=self.unit,
            kind="scalar_field",
            children=(self,),
            comp_idx=int(c),
            mesh_provider=self.mesh_provider,
        )

    def Region(self, r: int) -> SymbolicRuntimeValue:
        if self.region_provider is not None:
            val = self.region_provider(int(r))
            if isinstance(val, SymbolicRuntimeValue):
                return val
        return SymbolicRuntimeValue(
            name=f"{self.name}.Region({int(r)})",
            ncomp=self.ncomp,
            unit=self.unit,
            kind=self.kind,
            children=(self,),
            region_id=int(r),
            mesh_provider=self.mesh_provider,
        )

    def GetCell(self, ix: int, iy: int, iz: int) -> Any:
        if self.cell_provider is not None:
            return self.cell_provider(int(ix), int(iy), int(iz))
        if self.ncomp == 3:
            return Mx3Vector(
                SymbolicRuntimeValue(f"{self.name}.GetCell({ix},{iy},{iz})[0]", 1, self.unit, "scalar"),
                SymbolicRuntimeValue(f"{self.name}.GetCell({ix},{iy},{iz})[1]", 1, self.unit, "scalar"),
                SymbolicRuntimeValue(f"{self.name}.GetCell({ix},{iy},{iz})[2]", 1, self.unit, "scalar"),
            )
        return SymbolicRuntimeValue(f"{self.name}.GetCell({ix},{iy},{iz})", 1, self.unit, "scalar")

    def HostCopy(self) -> Mx3Slice:
        mesh = self.Mesh()
        return Mx3Slice(self.ncomp, mesh.Size())

    def Buffer(self) -> Mx3Slice:
        return self.HostCopy()

    def EvalTo(self, dst: Mx3Slice) -> None:
        return None

    def Quantity(self) -> tuple[float, ...]:
        return tuple(0.0 for _ in range(max(1, self.ncomp)))

    def __getitem__(self, idx: int) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(
            name=f"{self.name}[{int(idx)}]",
            ncomp=1,
            unit=self.unit,
            kind="scalar",
            children=(self,),
            comp_idx=int(idx),
        )

    def _bin(self, op: str, other: Any) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(
            name=f"({self.name} {op} {other})",
            ncomp=1,
            unit=self.unit,
            kind="expr",
            children=(self, other),
        )

    def __add__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("+", other)

    def __radd__(self, other: Any) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(f"({other} + {self.name})", 1, self.unit, "expr", (other, self))

    def __sub__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("-", other)

    def __rsub__(self, other: Any) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(f"({other} - {self.name})", 1, self.unit, "expr", (other, self))

    def __mul__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("*", other)

    def __rmul__(self, other: Any) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(f"({other} * {self.name})", 1, self.unit, "expr", (other, self))

    def __truediv__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("/", other)

    def __rtruediv__(self, other: Any) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(f"({other} / {self.name})", 1, self.unit, "expr", (other, self))

    def __neg__(self) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(f"(-{self.name})", self.ncomp, self.unit, "expr", (self,))

    def __lt__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("<", other)

    def __le__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin("<=", other)

    def __gt__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin(">", other)

    def __ge__(self, other: Any) -> SymbolicRuntimeValue:
        return self._bin(">=", other)


Mx3Quantity = SymbolicRuntimeValue


@dataclass
class Mx3Callable:
    """First-class callable returned by FunctionFromDatafile or ext_AllRegionShapes."""

    kind: str
    fn: Callable[..., Any]
    metadata: dict[str, Any] = field(default_factory=dict)

    def __call__(self, *args: Any) -> Any:
        return self.fn(*args)


@dataclass(frozen=True)
class Mx3Duration:
    seconds_val: float

    def Seconds(self) -> float:
        return float(self.seconds_val)

    def Milliseconds(self) -> int:
        return int(self.seconds_val * 1e3)

    def Microseconds(self) -> int:
        return int(self.seconds_val * 1e6)

    def Nanoseconds(self) -> int:
        return int(self.seconds_val * 1e9)

    def Minutes(self) -> float:
        return float(self.seconds_val) / 60.0

    def Hours(self) -> float:
        return float(self.seconds_val) / 3600.0

    def String(self) -> str:
        return f"{self.seconds_val}s"


@dataclass(frozen=True)
class Mx3Time:
    timestamp_s: float

    def Sub(self, other: Mx3Time) -> Mx3Duration:
        return Mx3Duration(self.timestamp_s - float(other.timestamp_s))

    def Unix(self) -> int:
        return int(self.timestamp_s)

    def UnixNano(self) -> int:
        return int(self.timestamp_s * 1e9)

    def String(self) -> str:
        return f"Time({self.timestamp_s})"


@dataclass(frozen=True)
class Mx3InputArray:
    values: tuple[float, ...]

    def Get(self, index: int) -> float:
        idx = int(index)
        if not 0 <= idx < len(self.values):
            raise Mx3InterpretError(f"InputArray index out of range: {idx}")
        return float(self.values[idx])

    def Len(self) -> int:
        return len(self.values)


@dataclass(frozen=True)
class Mx3Chunking:
    x: int
    y: int
    z: int
    components: int


@dataclass(frozen=True)
class Mx3Enum:
    group: str
    name: str
    value: int

    def __int__(self) -> int:
        return self.value


__all__ = [
    "BinaryTimeExpr",
    "CallTimeExpr",
    "ConstExpr",
    "Mx3Callable",
    "Mx3Chunking",
    "Mx3Config",
    "Mx3Duration",
    "Mx3Enum",
    "Mx3InputArray",
    "Mx3Mesh",
    "Mx3Quantity",
    "Mx3Shape",
    "Mx3Slice",
    "Mx3Time",
    "Mx3Vector",
    "SymbolicRuntimeValue",
    "TimeExpr",
    "TimeVarExpr",
    "UnaryTimeExpr",
    "VarRefExpr",
    "as_time_expr",
    "fmt_float",
    "is_time_dependent",
    "symbolic_binary",
    "symbolic_unary",
]
