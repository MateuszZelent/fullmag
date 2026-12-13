"""Model state, dataclasses, and symbol classification tables for MuMax3 interpretation."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .shapes import Mx3Shape
from .values import Mx3Config, Mx3Enum, Mx3Slice, Mx3Vector, SymbolicRuntimeValue

# Parameter & symbol classification tables (keys are lowercase).
_SCALAR_PARAMS = frozenset(
    {
        "msat",
        "aex",
        "alpha",
        "ku1",
        "ku2",
        "kc1",
        "kc2",
        "kc3",
        "dind",
        "dbulk",
        "temp",
        "pol",
        "xi",
        "lambda",
        "epsilonprime",
        "freelayerthickness",
        "frozenspins",
        "nodemagspins",
        "b1",
        "b2",
    }
)

_VECTOR_PARAMS = frozenset({"anisu", "anisc1", "anisc2"})

_VECTOR_EXCITATIONS = frozenset({"b_ext", "j", "fixedlayer", "j_oersted"})

_SCALAR_EXCITATIONS = frozenset(
    {"exx", "eyy", "ezz", "exy", "exz", "eyz", "i_oersted", "spongealpha"}
)

_DEFERRED_CAPABLE_LVALUES = (
    _SCALAR_PARAMS | _VECTOR_PARAMS | _VECTOR_EXCITATIONS | _SCALAR_EXCITATIONS
)

_COMPAT_MESH_VARS = frozenset(
    {"nx", "ny", "nz", "dx", "dy", "dz", "tx", "ty", "tz", "pbcx", "pbcy", "pbcz"}
)

_GLOBAL_SCALAR_OR_BOOL_VARS = frozenset(
    {
        "gammall",
        "enabledemag",
        "demagaccuracy",
        "doprecess",
        "openbc",
        "edgesmooth",
        "disablezhanglitorque",
        "disableslonczewskitorque",
        "fixdt",
        "mindt",
        "maxdt",
        "maxerr",
        "headroom",
        "relaxtorquethreshold",
        "relaxwallclocktime",
        "minimizerstop",
        "minimizersamples",
        "minimizewallclocktime",
        "minimizemaxsteps",
        "minimizemaxtimeseconds",
        "step",
        "snapshotformat",
        "filenameformat",
        "outputformat",
        "storageformat",
        "fixedlayerposition",
        "mfmlift",
        "mfmdipole",
        "edgecarryshift",
        "shiftgeom",
        "shiftm",
        "shiftregions",
        "totalshift",
        "enableoersted",
        "corelayer",
        "skyrmionlayer",
        "skyrmionpolarity",
        "skyrmionbackground",
        "skyrmionthreshold",
        "skyrmionseedx",
        "skyrmionseedy",
        "skyrmionsearchradius",
        "skyrmionmaxdisplacement",
        "previewxdatapoints",
        "previewydatapoints",
        "ext_backgroundtilt",
        "ext_bubblemz",
        "ext_bubblelayer",
        "ext_enablecenterbubblex",
        "ext_enablecenterbubbley",
        "ext_grainboundary_edgex",
        "ext_grainboundary_edgey",
        "ext_grainboundary_edgez",
        "ext_graincutshape",
    }
)

_GLOBAL_VECTOR_VARS = frozenset({"shiftmagl", "shiftmagr", "shiftmagu", "shiftmagd"})

_READONLY_SCALAR_VALS = frozenset(
    {
        "e_total",
        "e_exch",
        "e_demag",
        "e_zeeman",
        "e_anis",
        "e_mel",
        "e_therm",
        "e_custom",
        "dt",
        "lasterr",
        "peakerr",
        "neval",
        "maxtorque",
        "maxangle",
        "ext_dwpos",
        "ext_dwxpos",
        "ext_dwspeed",
        "ext_dwtilt",
        "ext_bubbledist",
        "ext_bubblespeed",
        "ext_topologicalcharge",
        "ext_topologicalchargelattice",
        "ext_hopfindex_fivepointstencil",
        "ext_hopfindex_solidangle",
        "ext_hopfindex_solidanglefourier",
        "ext_hopfindex_twopointstencil",
        "ext_corevalid",
        "ext_skyrmionvalid",
        "ext_skyrmionpol",
    }
)

_READONLY_VECTOR_VALS = frozenset({"ext_bubblepos", "ext_corepos", "ext_skyrmionpos"})

_READONLY_SCALAR_FIELDS = frozenset(
    {
        "edens_total",
        "edens_exch",
        "edens_demag",
        "edens_zeeman",
        "edens_anis",
        "edens_mel",
        "edens_therm",
        "edens_custom",
        "exchcoupling",
        "dindcoupling",
        "mfm",
        "spinangle",
        "b_therm",
        "ext_phi",
        "ext_theta",
        "ext_topologicalchargedensity",
        "ext_topologicalchargedensitylattice",
        "ext_hopfindexdensity_fivepointstencil",
        "ext_hopfindexdensity_solidangle",
        "ext_hopfindexdensity_twopointstencil",
    }
)

_READONLY_VECTOR_FIELDS = frozenset(
    {
        "b_eff",
        "b_demag",
        "b_exch",
        "b_anis",
        "b_mel",
        "b_custom",
        "b_oersted",
        "f_mel",
        "m_full",
        "torque",
        "lltorque",
        "sttorque",
        "ext_emergentmagneticfield_fivepointstencil",
        "ext_emergentmagneticfield_solidangle",
        "ext_emergentmagneticfield_twopointstencil",
    }
)

_ENUM_READONLIES: dict[str, Mx3Enum] = {
    "ovf1_text": Mx3Enum("OutputFormat", "OVF1_TEXT", 1),
    "ovf1_binary": Mx3Enum("OutputFormat", "OVF1_BINARY", 2),
    "ovf2_text": Mx3Enum("OutputFormat", "OVF2_TEXT", 3),
    "ovf2_binary": Mx3Enum("OutputFormat", "OVF2_BINARY", 4),
    "dump": Mx3Enum("OutputFormat", "DUMP", 5),
    "ovf": Mx3Enum("StorageFormat", "OVF", 0),
    "zarr": Mx3Enum("StorageFormat", "ZARR", 1),
    "hdf5": Mx3Enum("StorageFormat", "HDF5", 2),
    "fixedlayer_top": Mx3Enum("FixedLayerPosition", "FIXEDLAYER_TOP", 1),
    "fixedlayer_bottom": Mx3Enum("FixedLayerPosition", "FIXEDLAYER_BOTTOM", 2),
}

_HARNESS_FUNCS = frozenset(
    {
        "expect",
        "expectv",
        "expectb",
        "print",
        "fprintln",
        "tableprint",
        "flush",
    }
)

_SHAPE_CONSTRUCTOR_NAMES: dict[str, tuple[str, int]] = {
    "universe": ("Universe", 0),
    "cuboid": ("Cuboid", 3),
    "rect": ("Rect", 2),
    "square": ("Square", 1),
    "circle": ("Circle", 1),
    "cylinder": ("Cylinder", 2),
    "ellipsoid": ("Ellipsoid", 3),
    "ellipse": ("Ellipse", 2),
    "cone": ("Cone", 2),
    "superball": ("Superball", 2),
    "triangle": ("Triangle", 6),
    "xrange": ("XRange", 2),
    "yrange": ("YRange", 2),
    "zrange": ("ZRange", 2),
    "layer": ("Layer", 1),
    "layers": ("Layers", 2),
    "cell": ("Cell", 3),
    "line": ("Line", 8),
    "line2d": ("Line2D", 6),
    "imageshape": ("ImageShape", 1),
    "voxelshape": ("VoxelShape", 4),
    "grainroughness": ("GrainRoughness", 4),
    "wave": ("Wave", 3),
    "sinwaveguide": ("SinWaveguide", 5),
    "sinwaveguide2": ("SinWaveguide2", 7),
    "archwaveguide": ("ArchWaveguide", 5),
    "eqtriangle": ("EqTriangle", 1),
    "rtriangle": ("RTriangle", 2),
    "hexagon": ("Hexagon", 1),
    "diamond": ("Diamond", 2),
    "squircle": ("Squircle", 4),
}

_CONFIG_CONSTRUCTOR_NAMES: dict[str, tuple[str, int]] = {
    "uniform": ("Uniform", 3),
    "randommag": ("RandomMag", 0),
    "randommagseed": ("RandomMagSeed", 1),
    "vortex": ("Vortex", 2),
    "antivortex": ("Antivortex", 2),
    "blochskyrmion": ("BlochSkyrmion", 2),
    "neelskyrmion": ("NeelSkyrmion", 2),
    "twodomain": ("TwoDomain", 9),
    "vortexwall": ("VortexWall", 4),
    "conical": ("Conical", 3),
    "helical": ("Helical", 1),
    "hopfioncompactsupport": ("HopfionCompactSupport", 2),
    "currentmag": ("CurrentMag", 0),
    "radial": ("Radial", 2),
}


@dataclass(frozen=True)
class UnsupportedItem:
    line: int
    text: str
    symbol: str
    reason: str
    status: str = "unsupported"

    def to_dict(self) -> dict[str, Any]:
        return {
            "line": self.line,
            "text": self.text,
            "symbol": self.symbol,
            "reason": self.reason,
            "status": self.status,
        }


@dataclass
class FieldAddTerm:
    target: str
    mask: Mx3Slice | SymbolicRuntimeValue | str
    multiplier: Any
    line: int


@dataclass
class RegionDef:
    region_id: int
    shape: Mx3Shape
    line: int
    params: dict[str, Any] = field(default_factory=dict)
    texture: Mx3Config | str | None = None
    cells: list[tuple[int, int, int]] = field(default_factory=list)
    has_geometry: bool = True


@dataclass(frozen=True)
class ExchangeCouplingDef:
    region1: int
    region2: int
    kind: str
    value: float
    line: int


@dataclass
class AbsorbingBoundaryDef:
    kind: str
    width_m: float
    ramp_width_m: float | None
    max_alpha: float
    direction: str
    profile: str
    param: float
    line: int


@dataclass(frozen=True)
class StaticExpectation:
    line: int
    label: str
    observable_key: str
    stage_id: str
    component: int
    expected_value: float
    tolerance: float
    direction: tuple[float, float, float]


@dataclass
class StageEvent:
    kind: str
    line: int
    duration_s: float | None = None
    steps_count: int | None = None
    run_while_cond: Any = None
    save_target: str | None = None
    save_filename: str | None = None
    params_snapshot: dict[str, Any] = field(default_factory=dict)
    region_overrides_snapshot: dict[int, dict[str, Any]] = field(default_factory=dict)
    start_time_s: float = 0.0


@dataclass
class Mx3ModelState:
    source_path: Path | None = None
    grid_size: tuple[int, int, int] | None = None
    cell_size: tuple[float, float, float] | None = None
    pbc: tuple[int, int, int] = (0, 0, 0)
    mesh_history: list[dict[str, Any]] = field(default_factory=list)
    remesh_detected: bool = False
    compat_mesh: dict[str, Any] = field(default_factory=dict)
    geom_shape: Mx3Shape | None = None
    ovf_geom_path: str | None = None
    globals_map: dict[str, Any] = field(default_factory=dict)
    assigned_vars: set[str] = field(default_factory=set)
    alpha_explicit: bool = False
    m_explicit: bool = False
    m_initial: Mx3Config | tuple[str, Any] | None = None
    m_in_shape_ops: list[tuple[Mx3Shape, Mx3Config, int]] = field(default_factory=list)
    m_set_cell_count: int = 0
    regions: dict[int, RegionDef] = field(default_factory=dict)
    region_paint_ops: list[tuple[int, Mx3Shape, int]] = field(default_factory=list)
    redef_regions: list[tuple[int, int, int]] = field(default_factory=list)
    couplings: list[ExchangeCouplingDef] = field(default_factory=list)
    b_ext_extra_terms: list[FieldAddTerm] = field(default_factory=list)
    scalar_excitation_extra_terms: dict[str, list[FieldAddTerm]] = field(default_factory=dict)
    absorbing_boundary: AbsorbingBoundaryDef | None = None
    solver_id: int = 5
    solver_history: list[tuple[int, int]] = field(default_factory=list)
    therm_seed: int | None = None
    stages: list[StageEvent] = field(default_factory=list)
    static_expects: list[StaticExpectation] = field(default_factory=list)
    table_autosave_period: float | None = None
    table_add: list[tuple[str, int]] = field(default_factory=list)
    table_add_vars: list[tuple[str, str, str, int]] = field(default_factory=list)
    auto_saves: list[tuple[str, float, int]] = field(default_factory=list)
    auto_snapshots: list[tuple[str, float, int]] = field(default_factory=list)
    one_shot_saves: list[tuple[str, str | None, int]] = field(default_factory=list)
    one_shot_snapshots: list[tuple[str, str | None, int]] = field(default_factory=list)
    supported_statements: list[str] = field(default_factory=list)
    unsupported: list[UnsupportedItem] = field(default_factory=list)
    blockers: list[str] = field(default_factory=list)
    harness: list[str] = field(default_factory=list)
    symbols_used: set[str] = field(default_factory=set)
    unknown_symbols: set[str] = field(default_factory=set)
    warnings: list[str] = field(default_factory=list)
    final_env: dict[str, Any] = field(default_factory=dict)
    datafiles: dict[str, dict[str, Any]] = field(default_factory=dict)
    current_time_s: float = 0.0
    m_dirty_since_stage: bool = False
    m_evolved: bool = False


def _default_globals() -> dict[str, Any]:
    return {
        "gammall": 1.7595e11,
        "enabledemag": True,
        "demagaccuracy": 6.0,
        "doprecess": True,
        "openbc": False,
        "edgesmooth": 0,
        "pol": 1.0,
        "lambda": 1.0,
        "epsilonprime": 0.0,
        "xi": 0.0,
        "freelayerthickness": 0.0,
        "fixedlayerposition": _ENUM_READONLIES["fixedlayer_top"],
        "disablezhanglitorque": False,
        "disableslonczewskitorque": False,
        "fixdt": 0.0,
        "mindt": 0.0,
        "maxdt": 0.0,
        "maxerr": 1e-5,
        "headroom": 0.8,
        "maxangle": 0.0,
        "minimizerstop": 1e-6,
        "minimizersamples": 10,
        "minimizewallclocktime": -1.0,
        "minimizemaxsteps": 1_000_000,
        "minimizemaxtimeseconds": 7 * 24 * 3600.0,
        "relaxtorquethreshold": -1.0,
        "relaxwallclocktime": -1.0,
        "temp": 0.0,
        "msat": 0.0,
        "aex": 0.0,
        "alpha": 0.0,
        "ku1": 0.0,
        "ku2": 0.0,
        "kc1": 0.0,
        "kc2": 0.0,
        "kc3": 0.0,
        "dind": 0.0,
        "dbulk": 0.0,
        "frozenspins": 0.0,
        "nodemagspins": 0.0,
        "b1": 0.0,
        "b2": 0.0,
        "anisu": Mx3Vector(0.0, 0.0, 0.0),
        "anisc1": Mx3Vector(0.0, 0.0, 0.0),
        "anisc2": Mx3Vector(0.0, 0.0, 0.0),
        "b_ext": Mx3Vector(0.0, 0.0, 0.0),
        "j": Mx3Vector(0.0, 0.0, 0.0),
        "fixedlayer": Mx3Vector(0.0, 0.0, 0.0),
        "j_oersted": Mx3Vector(0.0, 0.0, 0.0),
        "i_oersted": 1.0,
        "spongealpha": 0.0,
        "exx": 0.0,
        "eyy": 0.0,
        "ezz": 0.0,
        "exy": 0.0,
        "exz": 0.0,
        "eyz": 0.0,
        "outputformat": _ENUM_READONLIES["ovf2_binary"],
        "storageformat": _ENUM_READONLIES["zarr"],
        "snapshotformat": "jpg",
        "filenameformat": "%s%06d",
        "mfmlift": 50e-9,
        "mfmdipole": 1e-3,
        "edgecarryshift": False,
        "shiftgeom": True,
        "shiftm": True,
        "shiftregions": True,
        "shiftmagl": Mx3Vector(0.0, 0.0, 0.0),
        "shiftmagr": Mx3Vector(0.0, 0.0, 0.0),
        "shiftmagu": Mx3Vector(0.0, 0.0, 0.0),
        "shiftmagd": Mx3Vector(0.0, 0.0, 0.0),
        "totalshift": 0.0,
        "enableoersted": False,
        "step": 0,
        "t": 0.0,
    }
