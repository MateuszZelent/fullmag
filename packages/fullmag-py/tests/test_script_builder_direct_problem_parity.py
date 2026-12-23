"""Parity, zero-exec, context-isolation, and layout tests for Plan B Task 6 (direct_problem)."""

from __future__ import annotations

import ast
import builtins
import copy
import importlib
import sys
import tempfile
import unittest
from pathlib import Path

_TESTS_DIR = Path(__file__).resolve().parent
_REPO_ROOT = _TESTS_DIR.parents[2]
_SRC_DIR = _TESTS_DIR.parent / "src"
if str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

_PACKAGE_DIR = _SRC_DIR / "fullmag" / "runtime" / "script_builder"
_WORLD_PATH = _SRC_DIR / "fullmag" / "world.py"
_SCENE_IR_PATH = _SRC_DIR / "fullmag" / "runtime" / "scene_document_ir.py"

try:
    import numpy as _numpy  # noqa: F401
    _HAS_NUMPY = True
except ModuleNotFoundError:
    _HAS_NUMPY = False


def _load_script_builder_package():
    """Import ``fullmag.runtime.script_builder`` (with stdlib namespace shim when numpy is absent)."""
    if _HAS_NUMPY:
        import fullmag.runtime.script_builder as sb
        return sb
    import importlib
    import types

    for pkg_name, pkg_path in (
        ("fullmag", _SRC_DIR / "fullmag"),
        ("fullmag.init", _SRC_DIR / "fullmag" / "init"),
        ("fullmag.model", _SRC_DIR / "fullmag" / "model"),
        ("fullmag.runtime", _SRC_DIR / "fullmag" / "runtime"),
    ):
        if pkg_name not in sys.modules:
            stub = types.ModuleType(pkg_name)
            stub.__path__ = [str(pkg_path)]  # type: ignore[attr-defined]
            sys.modules[pkg_name] = stub

    def _missing_numpy_getattr(attr: str):
        if attr.startswith("__") and attr.endswith("__"):
            raise AttributeError(attr)
        raise ModuleNotFoundError("No module named 'numpy'", name="numpy")

    def _ensure_stub_module(mod_name: str, attrs: dict[str, object]) -> types.ModuleType:
        mod = sys.modules.get(mod_name)
        if mod is None:
            try:
                return importlib.import_module(mod_name)
            except ImportError:
                sys.modules.pop(mod_name, None)
                mod = types.ModuleType(mod_name)
                sys.modules[mod_name] = mod
        if getattr(mod, "__file__", None) is not None:
            return mod
        for key, value in attrs.items():
            if key not in mod.__dict__:
                setattr(mod, key, value)
        if "__getattr__" not in mod.__dict__:
            mod.__getattr__ = _missing_numpy_getattr  # type: ignore[attr-defined]
        return mod

    def _dummy_classes(*names: str) -> dict[str, object]:
        return {name: type(name, (), {}) for name in names}

    class _RotatedInterfacialDMI:
        def __init__(self, D: float, object_ids=None) -> None:
            self.D = D
            self.object_ids = tuple(object_ids) if object_ids is not None else None

    class _FdmPbc:
        def __init__(self, axes, demag="open", image_counts=None) -> None:
            self.axes = tuple(bool(x) for x in axes)
            self.demag = demag
            self.image_counts = image_counts

        def to_ir(self) -> dict[str, object]:
            payload: dict[str, object] = {
                "axes": ["periodic" if a else "open" for a in self.axes],
                "demag": self.demag,
            }
            if self.image_counts is not None:
                payload["image_counts"] = list(self.image_counts)
            return payload

    _ensure_stub_module(
        "fullmag.init.magnetization",
        _dummy_classes("RandomMagnetization", "SampledMagnetization", "UniformMagnetization"),
    )
    _ensure_stub_module(
        "fullmag.init.state_io",
        {"infer_magnetization_state_format": lambda *_a, **_kw: "ovf"},
    )
    _ensure_stub_module("fullmag.init.textures", _dummy_classes("PresetTexture"))
    _ensure_stub_module(
        "fullmag.model.antenna",
        _dummy_classes("AntennaFieldSource", "CPWAntenna", "MicrostripAntenna", "RegionalFieldDrive"),
    )
    _ensure_stub_module("fullmag.model.compute_resources", _dummy_classes("ComputeResources"))
    _ensure_stub_module(
        "fullmag.model.current_transport",
        {
            "_CURRENT_SOURCE_MAX_ITEMS": 1024,
            **_dummy_classes(
                "CurrentSourceDrive",
                "CurrentSourceInterfacePair",
                "CurrentSourceOuterTerminal",
                "CurrentSourceTerminalObservation",
                "CurrentTransport",
                "ExternalLeadCurrentSource",
                "ExternalLeadPreparation",
                "TerminalLeadExtension",
            ),
        },
    )
    _ensure_stub_module(
        "fullmag.model.discretization",
        _dummy_classes("FDM", "FDMDemag", "FDMGrid", "FEM", "FemLinearSolverPolicy"),
    )
    _ensure_stub_module(
        "fullmag.model.domain_frame",
        {
            "build_domain_frame": lambda *_a, **_kw: {},
            "geometry_bounds": lambda *_a, **_kw: None,
        },
    )
    _ensure_stub_module(
        "fullmag.model.dynamics",
        {"DEFAULT_GAMMA": 2.212761569e5, **_dummy_classes("AdaptiveTimestep")},
    )
    _ensure_stub_module(
        "fullmag.model.eigen",
        {"serialize_k_sampling": lambda val: val},
    )
    _ensure_stub_module(
        "fullmag.model.energy",
        {
            "RotatedInterfacialDMI": _RotatedInterfacialDMI,
            **_dummy_classes(
                "BulkDMI",
                "Demag",
                "Exchange",
                "InterfacialDMI",
                "OerstedCylinder",
                "OerstedField",
                "ThermalNoise",
                "Zeeman",
            ),
        },
    )
    _ensure_stub_module(
        "fullmag.model.execution_profile",
        _dummy_classes("ExecutionProfile", "ExecutionRequestLayer"),
    )
    _ensure_stub_module(
        "fullmag.model.geometry",
        {
            "ANTENNA_LAYOUT_TYPES": (),
            "quaternion_from_euler_xyz_deg": lambda *_a, **_kw: (1.0, 0.0, 0.0, 0.0),
            **_dummy_classes(
                "ArchWaveguide",
                "Array3D",
                "ArrayAxisSpec",
                "Box",
                "Cone",
                "Cylinder",
                "Difference",
                "Ellipse",
                "Ellipsoid",
                "ImportedGeometry",
                "Intersection",
                "PolygonPrism",
                "SinWaveguide",
                "SlicePlane",
                "Torus",
                "Transform",
                "Translate",
                "Union",
                "Xor",
            ),
        },
    )
    _ensure_stub_module("fullmag.model.output_storage", _dummy_classes("OutputStorage"))
    _ensure_stub_module("fullmag.model.outputs", _dummy_classes("Snapshot"))
    _ensure_stub_module(
        "fullmag.model.problem",
        {"FdmPbc": _FdmPbc, **_dummy_classes("Problem")},
    )
    _ensure_stub_module("fullmag.model.spin_transport", _dummy_classes("SpinDriftDiffusion"))
    _ensure_stub_module("fullmag.model.structure", _dummy_classes("Ferromagnet"))
    _ensure_stub_module(
        "fullmag.model.study",
        {
            "DEFAULT_RELAXATION_MAX_STEPS": 20000,
            "DEFAULT_RELAXATION_TORQUE_TOLERANCE_APM": 1e-4,
            **_dummy_classes(
                "AntennaFieldSolve",
                "Eigenmodes",
                "FieldOnly",
                "FrequencyResponse",
                "Hysteresis",
                "Relaxation",
                "TableAutosave",
                "TimeEvolution",
            ),
        },
    )
    _ensure_stub_module("fullmag.runtime.loader", _dummy_classes("LoadedProblem", "LoadedStage"))

    for stale_pkg in (
        "fullmag.runtime.script_builder.domains",
        "fullmag.runtime.script_builder.extractors",
        "fullmag.runtime.script_builder",
    ):
        existing = sys.modules.get(stale_pkg)
        if existing is not None and getattr(existing, "__file__", None) is None:
            # Replace bare namespace placeholder left by sibling stdlib unit tests.
            sys.modules.pop(stale_pkg, None)
    return importlib.import_module("fullmag.runtime.script_builder")


def _minimal_scene_document(
    *,
    name: str = "direct-parity-study",
    backend: str = "fdm",
    extra_study: dict[str, object] | None = None,
    extra_scene: dict[str, object] | None = None,
) -> dict[str, object]:
    study: dict[str, object] = {
        "backend": backend,
        "requested_backend": backend,
        "requested_device": "cpu",
        "requested_precision": "double",
        "requested_mode": "strict",
        "exchange_enabled": True,
        "demag_enabled": True,
        "external_field": [0.01, 0.0, 0.0],
        "solver": {
            "integrator": "rk23",
            "fixed_timestep": 1e-14,
        },
        "stages": [
            {
                "kind": "relax",
                "stage_id": "relax-1",
                "algorithm": "llg_overdamped",
                "torque_tolerance_apm": 1e-5,
                "max_steps": 50,
                "fixed_timestep": 1e-14,
            },
            {
                "kind": "run",
                "stage_id": "run-1",
                "until_seconds": 1e-11,
                "fixed_timestep": 1e-14,
            },
        ],
    }
    if extra_study:
        study.update(extra_study)
    scene: dict[str, object] = {
        "version": "scene.v2",
        "revision": 1,
        "scene": {"name": name},
        "materials": [
            {
                "id": "mat:permalloy",
                "name": "Permalloy",
                "properties": {
                    "Ms": 800000.0,
                    "Aex": 1.3e-11,
                    "alpha": 0.01,
                    "Ku1": 5000.0,
                    "anisU": [0.0, 0.0, 1.0],
                },
            }
        ],
        "magnetization_assets": [
            {
                "id": "mag:film",
                "kind": "uniform",
                "value": [1.0, 0.0, 0.0],
            }
        ],
        "objects": [
            {
                "id": "film",
                "name": "film",
                "role": "magnet",
                "material_ref": "mat:permalloy",
                "magnetization_ref": "mag:film",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [100e-9, 50e-9, 10e-9]},
                },
                "transform": {"translation": [10e-9, 0.0, 0.0]},
                "absorbing_boundary": {
                    "total_width": 20e-9,
                    "ramp_width": 10e-9,
                    "max_damping": 0.25,
                    "faces": ["x+"],
                },
            }
        ],
        "study": study,
    }
    if extra_scene:
        scene.update(extra_scene)
    return scene


def _without_source_identity(problem_ir: dict[str, object]) -> dict[str, object]:
    comparable = copy.deepcopy(problem_ir)
    problem_meta = dict(comparable["problem_meta"])  # type: ignore[index]
    problem_meta.pop("script_source", None)
    problem_meta.pop("source_hash", None)
    runtime_metadata = dict(problem_meta.get("runtime_metadata") or {})
    runtime_metadata.pop("output_storage_source_stem", None)
    runtime_metadata.pop("material_assets", None)
    runtime_metadata.pop("script_sync", None)
    problem_meta["runtime_metadata"] = runtime_metadata
    comparable["problem_meta"] = problem_meta
    return comparable


class TestDirectProblemStaticAndStdlib(unittest.TestCase):
    """Stdlib-runnable structural and guard tests for Plan B Task 6."""

    def test_legacy_module_is_deleted_and_direct_problem_exists(self) -> None:
        self.assertFalse(
            (_PACKAGE_DIR / "_legacy.py").exists(),
            "_legacy.py must be deleted in Plan B Task 6",
        )
        self.assertTrue(
            (_PACKAGE_DIR / "direct_problem.py").exists(),
            "script_builder/direct_problem.py must exist",
        )

    def test_scene_document_ir_no_longer_uses_tempdir_or_load_problem_from_script(self) -> None:
        source = _SCENE_IR_PATH.read_text(encoding="utf-8")
        tree = ast.parse(source)
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    self.assertNotEqual(
                        alias.name,
                        "tempfile",
                        "scene_document_ir.py must not import tempfile",
                    )
            elif isinstance(node, ast.ImportFrom):
                if node.module == "fullmag.runtime.loader":
                    imported = {alias.name for alias in node.names}
                    self.assertNotIn(
                        "load_problem_from_script",
                        imported,
                        "scene_document_ir.py must not import load_problem_from_script",
                    )
            elif isinstance(node, ast.Call):
                if isinstance(node.func, ast.Attribute) and node.func.attr == "TemporaryDirectory":
                    self.fail("scene_document_ir.py must not create TemporaryDirectory")
                if isinstance(node.func, ast.Name) and node.func.id == "load_problem_from_script":
                    self.fail("scene_document_ir.py must not call load_problem_from_script")

    def test_world_defines_scoped_world_state_with_finally_cleanup_and_live_suspension(self) -> None:
        source = _WORLD_PATH.read_text(encoding="utf-8")
        tree = ast.parse(source)
        fn = next(
            (
                node
                for node in tree.body
                if isinstance(node, ast.FunctionDef) and node.name == "scoped_world_state"
            ),
            None,
        )
        self.assertIsNotNone(fn, "world.py must define scoped_world_state")
        assert fn is not None
        kw_names = {arg.arg for arg in fn.args.kwonlyargs}
        pos_names = {arg.arg for arg in fn.args.args}
        self.assertIn("source_root", pos_names | kw_names)
        self.assertIn("lightweight_assets", kw_names)
        try_nodes = [node for node in ast.walk(fn) if isinstance(node, ast.Try) and node.finalbody]
        self.assertTrue(
            try_nodes,
            "scoped_world_state must reset ContextVar tokens inside a try/finally block",
        )
        fn_source = ast.get_source_segment(source, fn) or ""
        self.assertIn("_state.bind", fn_source)
        self.assertIn("_state.reset", fn_source)
        self.assertIn("_capture_binding.bind", fn_source)
        self.assertIn("_capture_binding.reset", fn_source)
        self.assertIn("_depth", fn_source)

    def test_direct_problem_exports_and_rejects_pinned_fem_mesh_outside_source_root(self) -> None:
        sb = _load_script_builder_package()
        PinnedFemMeshSourceOutsideRoot = sb.PinnedFemMeshSourceOutsideRoot
        direct_problem = sb.direct_problem
        materialize_loaded_problem = sb.materialize_loaded_problem

        self.assertIs(direct_problem.materialize_loaded_problem, materialize_loaded_problem)
        with tempfile.TemporaryDirectory(prefix="fullmag-direct-root-") as tmp:
            root = Path(tmp).resolve()
            # Inside root succeeds
            inside = direct_problem.resolve_pinned_fem_mesh_source(
                {"source": "meshes/domain.msh"},
                source_root=root,
            )
            self.assertEqual(inside, (root / "meshes" / "domain.msh").resolve())
            # Parent traversal rejected with PinnedFemMeshSourceOutsideRoot (a ValueError subclass)
            with self.assertRaises(PinnedFemMeshSourceOutsideRoot):
                direct_problem.resolve_pinned_fem_mesh_source(
                    {"source": "../outside.msh"},
                    source_root=root,
                )
            # Absolute path outside root rejected
            outside_abs = (root.parent / "escaped_outside_mesh.msh").resolve()
            with self.assertRaises(PinnedFemMeshSourceOutsideRoot):
                direct_problem.resolve_pinned_fem_mesh_source(
                    {"source": str(outside_abs)},
                    source_root=root,
                )
        # Verify _axis_vec3 maps axis strings and preserves 3-vectors (Task 6 Fix Round 1 #5)
        self.assertEqual(direct_problem._axis_vec3("x"), (1.0, 0.0, 0.0))
        self.assertEqual(direct_problem._axis_vec3("y"), (0.0, 1.0, 0.0))
        self.assertEqual(direct_problem._axis_vec3("z"), (0.0, 0.0, 1.0))
        self.assertEqual(direct_problem._axis_vec3("-z"), (0.0, 0.0, -1.0))
        self.assertEqual(direct_problem._axis_vec3([0.0, 1.0, 1.0]), (0.0, 1.0, 1.0))
        self.assertEqual(direct_problem._axis_vec3(None), (0.0, 0.0, 1.0))

    def test_direct_problem_all_model_init_and_world_calls_match_real_ast_signatures(self) -> None:
        """Cross-verify every fullmag.model.*/init.*/world call in direct_problem.py against real ASTs."""
        dp_path = _PACKAGE_DIR / "direct_problem.py"
        dp_source = dp_path.read_text(encoding="utf-8")
        dp_tree = ast.parse(dp_source)

        # Also assert Review Focus #3 fix (#94 Finding #8): load_pinned_mesh never bypassed via .exists()
        self.assertNotIn("load_pinned_mesh or resolved_pinned_mesh_path.exists()", dp_source)

        mod_cache: dict[str, dict[str, object] | None] = {}

        def _load_mod_ast(mod_name: str) -> dict[str, object] | None:
            if mod_name in mod_cache:
                return mod_cache[mod_name]
            rel = Path(*mod_name.split("."))
            path = _SRC_DIR / rel.with_suffix(".py")
            if not path.is_file():
                path = _SRC_DIR / rel / "__init__.py"
            if not path.is_file():
                mod_cache[mod_name] = None
                return None
            tree = ast.parse(path.read_text(encoding="utf-8"))
            raw_classes: dict[str, tuple[list[str], set[str], dict[str, tuple[set[str], bool]]]] = {}
            funcs: dict[str, tuple[set[str] | None, bool]] = {}
            globals_set: set[str] = set()
            for node in tree.body:
                if isinstance(node, ast.ClassDef):
                    bases = [
                        b.id for b in node.bases if isinstance(b, ast.Name)
                    ]
                    fields: set[str] = set()
                    methods: dict[str, tuple[set[str], bool]] = {}
                    for item in node.body:
                        if isinstance(item, ast.AnnAssign) and isinstance(item.target, ast.Name):
                            is_init_false = item.value is not None and "init=False" in ast.unparse(item.value)
                            if not is_init_false:
                                fields.add(item.target.id)
                        elif isinstance(item, ast.FunctionDef):
                            pos = [
                                a.arg
                                for a in item.args.posonlyargs + item.args.args
                                if a.arg not in ("self", "cls")
                            ]
                            kw = [a.arg for a in item.args.kwonlyargs]
                            methods[item.name] = (set(pos) | set(kw), item.args.kwarg is not None)
                    raw_classes[node.name] = (bases, fields, methods)
                elif isinstance(node, ast.FunctionDef):
                    pos = [a.arg for a in node.args.posonlyargs + node.args.args]
                    kw = [a.arg for a in node.args.kwonlyargs]
                    funcs[node.name] = (set(pos) | set(kw), node.args.kwarg is not None)
                elif isinstance(node, ast.Assign):
                    for t in node.targets:
                        if isinstance(t, ast.Name):
                            globals_set.add(t.id)
                elif isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
                    globals_set.add(node.target.id)
                elif isinstance(node, ast.ImportFrom) and node.module:
                    for alias in node.names:
                        funcs.setdefault(alias.asname or alias.name, (None, True))

            # Resolve same-module single/multi inheritance for fields and methods
            classes: dict[str, dict[str, object]] = {}
            for cname, (bases, fields, methods) in raw_classes.items():
                merged_fields = set(fields)
                merged_methods = dict(methods)
                stack = list(bases)
                seen_bases: set[str] = set()
                while stack:
                    bname = stack.pop()
                    if bname in seen_bases or bname not in raw_classes:
                        continue
                    seen_bases.add(bname)
                    bbases, bfields, bmethods = raw_classes[bname]
                    merged_fields |= bfields
                    for mname, msig in bmethods.items():
                        merged_methods.setdefault(mname, msig)
                    stack.extend(bbases)
                ctor = merged_methods["__init__"] if "__init__" in merged_methods else (merged_fields, False)
                classes[cname] = {"ctor": ctor, "methods": merged_methods, "fields": merged_fields}

            info: dict[str, object] = {"classes": classes, "funcs": funcs, "globals": globals_set}
            mod_cache[mod_name] = info
            return info

        errors: list[str] = []
        checked = 0

        for fn_node in dp_tree.body:
            if not isinstance(fn_node, ast.FunctionDef):
                continue
            mod_aliases: dict[str, str] = {}
            sym_bindings: dict[str, tuple[str, str]] = {}
            for node in ast.walk(fn_node):
                if isinstance(node, ast.ImportFrom) and node.level == 0 and node.module and node.module.startswith("fullmag."):
                    for alias in node.names:
                        local = alias.asname or alias.name
                        sub_mod = f"{node.module}.{alias.name}"
                        sub_p = _SRC_DIR / Path(*sub_mod.split(".")).with_suffix(".py")
                        if sub_p.is_file():
                            mod_aliases[local] = sub_mod
                        else:
                            sym_bindings[local] = (node.module, alias.name)
                elif isinstance(node, ast.Import):
                    for alias in node.names:
                        if alias.name.startswith("fullmag."):
                            mod_aliases[alias.asname or alias.name] = alias.name

            for node in ast.walk(fn_node):
                if not isinstance(node, ast.Call):
                    continue
                func = node.func
                if isinstance(func, ast.Name) and func.id in sym_bindings:
                    mod_name, real_name = sym_bindings[func.id]
                    info = _load_mod_ast(mod_name)
                    if not info:
                        continue
                    classes = info["classes"]  # type: ignore[assignment]
                    funcs = info["funcs"]  # type: ignore[assignment]
                    if real_name in classes:
                        checked += 1
                        allowed, has_kw = classes[real_name]["ctor"]  # type: ignore[index]
                        if not has_kw:
                            for kw in node.keywords:
                                if kw.arg is not None and kw.arg not in allowed:
                                    errors.append(f"L{node.lineno}: {real_name}(..., {kw.arg}=...) invalid")
                    elif real_name in funcs:
                        checked += 1
                        allowed, has_kw = funcs[real_name]  # type: ignore[index]
                        if not has_kw and allowed is not None:
                            for kw in node.keywords:
                                if kw.arg is not None and kw.arg not in allowed:
                                    errors.append(f"L{node.lineno}: {real_name}(..., {kw.arg}=...) invalid")
                elif isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name) and func.value.id in mod_aliases:
                    mod_name = mod_aliases[func.value.id]
                    info = _load_mod_ast(mod_name)
                    if not info:
                        continue
                    classes = info["classes"]  # type: ignore[assignment]
                    funcs = info["funcs"]  # type: ignore[assignment]
                    attr = func.attr
                    if attr in classes:
                        checked += 1
                        allowed, has_kw = classes[attr]["ctor"]  # type: ignore[index]
                        if not has_kw:
                            for kw in node.keywords:
                                if kw.arg is not None and kw.arg not in allowed:
                                    errors.append(f"L{node.lineno}: {mod_name}.{attr}(..., {kw.arg}=...) invalid")
                    elif attr in funcs:
                        checked += 1
                        allowed, has_kw = funcs[attr]  # type: ignore[index]
                        if not has_kw and allowed is not None:
                            for kw in node.keywords:
                                if kw.arg is not None and kw.arg not in allowed:
                                    errors.append(f"L{node.lineno}: {mod_name}.{attr}(..., {kw.arg}=...) invalid")
                    else:
                        errors.append(f"L{node.lineno}: {mod_name}.{attr} does not exist")
                elif (
                    isinstance(func, ast.Attribute)
                    and isinstance(func.value, ast.Attribute)
                    and isinstance(func.value.value, ast.Name)
                    and func.value.value.id in mod_aliases
                ):
                    mod_name = mod_aliases[func.value.value.id]
                    cls_name = func.value.attr
                    meth = func.attr
                    info = _load_mod_ast(mod_name)
                    if not info:
                        continue
                    classes = info["classes"]  # type: ignore[assignment]
                    globals_set = info["globals"]  # type: ignore[assignment]
                    if cls_name in globals_set:
                        continue
                    if cls_name not in classes:
                        errors.append(f"L{node.lineno}: {mod_name}.{cls_name} does not exist")
                        continue
                    methods = classes[cls_name]["methods"]  # type: ignore[index]
                    if meth not in methods:
                        errors.append(f"L{node.lineno}: {mod_name}.{cls_name}.{meth} does not exist")
                        continue
                    checked += 1
                    allowed, has_kw = methods[meth]
                    if not has_kw:
                        for kw in node.keywords:
                            if kw.arg is not None and kw.arg not in allowed:
                                errors.append(f"L{node.lineno}: {mod_name}.{cls_name}.{meth}(..., {kw.arg}=...) invalid")
                elif isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name) and func.value.id in sym_bindings:
                    mod_name, cls_name = sym_bindings[func.value.id]
                    meth = func.attr
                    info = _load_mod_ast(mod_name)
                    if not info:
                        continue
                    classes = info["classes"]  # type: ignore[assignment]
                    if cls_name in classes:
                        methods = classes[cls_name]["methods"]  # type: ignore[index]
                        if meth not in methods:
                            errors.append(f"L{node.lineno}: {cls_name}.{meth} does not exist")
                            continue
                        checked += 1
                        allowed, has_kw = methods[meth]
                        if not has_kw:
                            for kw in node.keywords:
                                if kw.arg is not None and kw.arg not in allowed:
                                    errors.append(f"L{node.lineno}: {cls_name}.{meth}(..., {kw.arg}=...) invalid")

        self.assertGreater(checked, 150, "AST signature verifier must cover direct_problem model/world calls")
        self.assertEqual(errors, [], "\n".join(errors))

    def test_script_builder_package_retires_compat_private_exports_without_legacy(self) -> None:
        sb = _load_script_builder_package()

        self.assertFalse(hasattr(sb, "_legacy"))
        self.assertFalse(hasattr(sb, "_COMPAT_PRIVATE_EXPORTS"))
        leaked = [name for name in dir(sb) if name.startswith("_") and not name.startswith("__")]
        self.assertEqual(leaked, [], f"Private symbols leaked on script_builder: {leaked}")
        # Verify _render_scene_stage_bootstrap works via its canonical submodule on stdlib host
        lines = sb.domains.stages._render_scene_stage_bootstrap(
            {
                "kind": "eigenmodes",
                "stage_id": "de",
                "eigen_count": 2,
                "eigen_k_vector": "0, 10000000, 0",
                "eigen_spin_wave_bc": "floquet",
                "eigen_spin_wave_bc_config": {"pair_ids": ["pair-y"]},
            },
            index=0,
            solver=None,
            magnet_vars={},
        )
        source = "\n".join(lines)
        ast.parse(source)
        self.assertIn("fm.eigenmodes_stage(", source)
        self.assertIn("fm.FloquetBC(", source)

    def test_mesh_workflow_parses_string_hmax_and_only_forwards_auto_as_string(self) -> None:
        _load_script_builder_package()
        dp = importlib.import_module("fullmag.runtime.script_builder.direct_problem")

        self.assertEqual(dp._parse_mesh_hmax("5e-09"), 5e-9)
        self.assertEqual(dp._parse_mesh_hmax(2.5e-9), 2.5e-9)
        self.assertEqual(dp._parse_mesh_hmax("AUTO"), "auto")
        self.assertEqual(dp._parse_mesh_hmax(" auto "), "auto")
        self.assertIsNone(dp._parse_mesh_hmax(""))
        self.assertIsNone(dp._parse_mesh_hmax("not-a-number"))
        self.assertIsNone(dp._parse_mesh_hmax(True))

        calls: list[dict[str, object]] = []

        class _FakeMeshHandle:
            def __call__(self, **kwargs: object) -> None:
                calls.append(dict(kwargs))

        applied = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {
                "mode": "custom",
                "maximum_element_size": "",
                "hmax": "5e-09",
                "minimum_element_size": "1e-09",
                "order": "2",
                "edge_maximum_element_size": "2e-09",
                "edge_transition_distance": "airbox_boundary",
            },
            source_root=Path("/tmp"),
        )
        self.assertTrue(applied)
        self.assertEqual(len(calls), 1)
        self.assertIsInstance(calls[0]["maximum_element_size"], float)
        self.assertEqual(calls[0]["maximum_element_size"], 5e-9)
        self.assertEqual(calls[0]["minimum_element_size"], 1e-9)
        self.assertEqual(calls[0]["order"], 2)
        self.assertEqual(calls[0]["edge_maximum_element_size"], 2e-9)
        self.assertEqual(calls[0]["edge_transition_distance"], "airbox_boundary")

        calls.clear()
        applied_auto = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {"mode": "custom", "maximum_element_size": "AUTO"},
            source_root=Path("/tmp"),
        )
        self.assertTrue(applied_auto)
        self.assertEqual(calls, [{"maximum_element_size": "auto"}])

    def test_mesh_workflow_filters_editor_defaults_isolates_cell_size_and_respects_inherit_mode(
        self,
    ) -> None:
        _load_script_builder_package()
        dp = importlib.import_module("fullmag.runtime.script_builder.direct_problem")

        editor_defaults: dict[str, object] = {
            "algorithm_2d": 6,
            "algorithm_3d": 1,
            "compute_quality": True,
            "per_element_quality": True,
            "size_factor": 1.0,
            "size_from_curvature": 0,
            "narrow_regions": 0,
            "smoothing_steps": 1,
            "optimize_iterations": 1,
        }

        calls: list[tuple[str, dict[str, object]]] = []

        class _FakeMeshHandle:
            def __call__(self, **kwargs: object) -> None:
                calls.append(("call", dict(kwargs)))

            def build(self) -> None:
                calls.append(("build", {}))

        # 1. mode="inherit" with editor defaults makes zero calls (does not shadow fdm_per_magnet)
        applied_inherit = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {"mode": "inherit", **editor_defaults},
            source_root=Path("/tmp"),
        )
        self.assertFalse(applied_inherit)
        self.assertEqual(calls, [])

        # 2. Missing mode with ONLY editor defaults makes zero calls
        applied_defaults_only = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            dict(editor_defaults),
            source_root=Path("/tmp"),
        )
        self.assertFalse(applied_defaults_only)
        self.assertEqual(calls, [])

        # 3. cell_size is handled exclusively even when editor defaults / FEM keys coexist
        applied_cell = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {
                "mode": "inherit",
                "cell_size": [5e-9, 5e-9, 5e-9],
                "maximum_element_size": "8e-09",
                **editor_defaults,
            },
            source_root=Path("/tmp"),
        )
        self.assertTrue(applied_cell)
        self.assertEqual(calls, [("call", {"cell_size": (5e-9, 5e-9, 5e-9)})])

        # 4. Legacy pinned meshes preserve algorithm_3d even without a custom mode.
        calls.clear()
        applied_pinned = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            dict(editor_defaults),
            source_root=Path("/tmp"),
            has_pinned_domain_mesh=True,
        )
        self.assertTrue(applied_pinned)
        self.assertEqual(calls, [("call", {"algorithm_3d": 1})])

        # 5. Explicit custom FEM overrides survive even when equal to editor defaults.
        calls.clear()
        applied_custom = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {"mode": "custom", **editor_defaults},
            source_root=Path("/tmp"),
        )
        self.assertTrue(applied_custom)
        self.assertEqual(calls, [("call", editor_defaults)])

        # 6. Pure FDM skips FEM workflow controls even when mode="custom"
        calls.clear()
        applied_pure_fdm = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {"mode": "custom", "maximum_element_size": "5e-09"},
            source_root=Path("/tmp"),
            is_pure_fdm=True,
        )
        self.assertFalse(applied_pure_fdm)
        self.assertEqual(calls, [])

        # 7. mode="inherit" with build_requested=True calls build() without forwarding stale kwargs
        calls.clear()
        applied_inherit_build = dp._apply_mesh_workflow(
            _FakeMeshHandle(),
            {"mode": "inherit", "maximum_element_size": "5e-09", "build_requested": True},
            source_root=Path("/tmp"),
        )
        self.assertTrue(applied_inherit_build)
        self.assertEqual(calls, [("build", {})])

    def test_flat_mesh_neutral_options_do_not_change_shared_fem_or_fdm_resolution(self) -> None:
        import fullmag as fm

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "legacy.py"
            for backend, mesh in (
                ("fem", "b.mesh(maximum_element_size=5e-9, order=2, algorithm_3d=4)"),
                ("fdm", "a.mesh(cell_size=(4e-9,) * 3)\nb.mesh(cell_size=(4e-9,) * 3)"),
                ("auto", ""),
            ):
                with self.subTest(backend=backend):
                    path.write_text(f"""
import fullmag as fm
fm.reset()
fm.engine({backend!r})
a = fm.geometry(fm.Box(20e-9, 20e-9, 10e-9), name="A")
b = fm.geometry(fm.Box(20e-9, 20e-9, 10e-9).translate((30e-9, 0, 0)), name="B")
for body in (a, b):
    body.Ms = 800e3
    body.Aex = 13e-12
    body.m = fm.texture.uniform(1, 0, 0)
a.mesh(size_factor=1, size_from_curvature=0, narrow_regions=0,
       smoothing_steps=1, optimize_iterations=1)
{mesh}
fm.exchange()
fm.relax()
""", encoding="utf-8")
                    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
                    problem = loaded.problem
                    fem = problem.discretization.fem if problem.discretization is not None else None
                    if backend == "fem":
                        self.assertEqual(fem.order, 2)
                        self.assertEqual(problem.runtime_metadata["mesh_workflow"]["mesh_options"]["algorithm_3d"], 4)
                    else:
                        self.assertIsNone(fem)

    def test_global_mesh_defaults_extracts_full_filtered_kwargs_and_coexists_with_fdm_cell(
        self,
    ) -> None:
        _load_script_builder_package()
        dp = importlib.import_module("fullmag.runtime.script_builder.direct_problem")

        # Editor defaults alone yield empty dict (so backend="auto" + study.cell does not collide)
        self.assertEqual(
            dp._extract_global_mesh_defaults_kwargs(
                {
                    "algorithm_2d": 6,
                    "algorithm_3d": 1,
                    "compute_quality": True,
                    "per_element_quality": True,
                    "size_factor": 1.0,
                    "size_from_curvature": 0,
                    "narrow_regions": 0,
                    "smoothing_steps": 1,
                    "optimize_iterations": 1,
                    "hmax": "",
                },
                source_root=Path("/tmp"),
            ),
            {},
        )

        # Full global FEM defaults include periodic_pair_ids and exclude per-object-only keys
        extracted = dp._extract_global_mesh_defaults_kwargs(
            {
                "maximum_element_size": "6e-09",
                "minimum_element_size": "1e-09",
                "order": 2,
                "calibrate_for": "general_physics",
                "size_preset": "fine",
                "algorithm_2d": 6,  # editor default -> omitted
                "algorithm_3d": 10,  # non-default -> kept
                "size_factor": 1.0,  # editor default -> omitted
                "curvature_factor": "0.4",
                "growth_rate": "1.4",
                "boundary_layer_count": 3,
                "boundary_layer_thickness": "4e-09",
                "periodic_pair_ids": ["pair_x"],
                "edge_maximum_element_size": "2e-09",  # per-object only -> excluded from defaults
                "mesh_strategy": "swept_prism",  # per-object only -> excluded from defaults
            },
            source_root=Path("/tmp"),
        )
        self.assertEqual(
            extracted,
            {
                "maximum_element_size": 6e-9,
                "minimum_element_size": 1e-9,
                "order": 2,
                "calibrate_for": "general_physics",
                "size_preset": "fine",
                "algorithm_3d": 10,
                "curvature_factor": 0.4,
                "maximum_element_growth_rate": 1.4,
                "boundary_layer_count": 3,
                "boundary_layer_thickness": 4e-9,
                "periodic_pair_ids": ["pair_x"],
            },
        )
        self.assertNotIn("edge_maximum_element_size", extracted)
        self.assertNotIn("mesh_strategy", extracted)

        # Cross-verify EVERY possible emitted kwarg against real world.py AST signatures
        world_tree = ast.parse(_WORLD_PATH.read_text(encoding="utf-8"))
        gmh_params: set[str] = set()
        defaults_params: set[str] = set()
        for node in world_tree.body:
            if isinstance(node, ast.ClassDef) and node.name == "GeometryMeshHandle":
                for item in node.body:
                    if isinstance(item, ast.FunctionDef) and item.name == "configure":
                        gmh_params = {
                            a.arg for a in item.args.args + item.args.kwonlyargs
                        } - {"self"}
            if isinstance(node, ast.FunctionDef) and node.name == "_configure_object_mesh_defaults":
                defaults_params = {a.arg for a in node.args.args + node.args.kwonlyargs}

        sample_all: dict[str, object] = {
            "maximum_element_size": "5e-09",
            "minimum_element_size": "1e-09",
            "order": 2,
            "source": "a.npz",
            "calibrate_for": "general_physics",
            "size_preset": "fine",
            "optimize": "Netgen",
            "mesh_strategy": "swept_prism",
            "topology": "prismatic",
            "through_thickness_distribution": "fixed",
            "sweep_face_meshing": "triangular",
            "sweep_direction": "auto",
            "element_family": "prism",
            "transition_policy": "pure_prism",
            "algorithm_2d": 5,
            "algorithm_3d": 10,
            "optimize_iterations": 2,
            "smoothing_steps": 3,
            "size_from_curvature": 12,
            "narrow_regions": 2,
            "boundary_layer_count": 3,
            "through_thickness_elements": 4,
            "size_factor": 0.8,
            "curvature_factor": 0.5,
            "narrow_region_resolution": 0.7,
            "interface_thickness": 2e-9,
            "transition_growth": 1.2,
            "edge_thickness": 3e-9,
            "corner_extent": 4e-9,
            "boundary_layer_thickness": 5e-9,
            "boundary_layer_stretching": 1.1,
            "through_thickness_element_ratio": 1.5,
            "maximum_element_growth_rate": 1.3,
            "interface_maximum_element_size": 2e-9,
            "edge_maximum_element_size": 2e-9,
            "corner_maximum_element_size": 2e-9,
            "transition_distance": "airbox_boundary",
            "edge_transition_distance": "airbox_boundary",
            "corner_transition_distance": "airbox_boundary",
            "boundary_layer_target_surface_tags": [1],
            "boundary_layer_target_curve_tags": [2],
            "boundary_layer_target_surface_selectors": [{"kind": "z_min"}],
            "boundary_layer_target_curve_selectors": [{"kind": "edge"}],
            "periodic_pair_ids": ["pair_x"],
            "compute_quality": False,
            "per_element_quality": False,
            "through_thickness_symmetric": True,
            "exact_layer_count": True,
        }
        obj_keys = set(
            dp._extract_filtered_mesh_kwargs(
                sample_all, source_root=Path("/tmp"), scope="object"
            ).keys()
        )
        def_keys = set(
            dp._extract_filtered_mesh_kwargs(
                sample_all, source_root=Path("/tmp"), scope="defaults"
            ).keys()
        )
        self.assertTrue(
            obj_keys <= gmh_params,
            f"object scope emitted invalid kwargs: {sorted(obj_keys - gmh_params)}",
        )
        self.assertTrue(
            def_keys <= defaults_params,
            f"defaults scope emitted invalid kwargs: {sorted(def_keys - defaults_params)}",
        )
        self.assertIn("periodic_pair_ids", def_keys)
        self.assertNotIn("periodic_pair_ids", obj_keys)

        # Verify _apply_fdm routes simple default_cell to study.cell() when FEM defaults coexist
        # and to study.objects.mesh.defaults(cell_size=...) when no FEM defaults are present.
        events: list[tuple[str, object]] = []

        class _FakeDefaults:
            def __call__(self, **kwargs: object) -> None:
                events.append(("mesh_defaults", dict(kwargs)))

        class _FakeObjectsMesh:
            defaults = _FakeDefaults()

        class _FakeObjects:
            mesh = _FakeObjectsMesh()

        class _FakeStudy:
            objects = _FakeObjects()

            def cell(self, dx: float, dy: float, dz: float) -> None:
                events.append(("cell", (dx, dy, dz)))

        dp._apply_fdm(
            _FakeStudy(),
            {"default_cell": [2e-9, 2e-9, 1e-9]},
            object_names_by_id={},
            carries_fem_mesh_controls=True,
        )
        dp._apply_fdm(
            _FakeStudy(),
            {"default_cell": [5e-9, 5e-9, 5e-9]},
            object_names_by_id={},
            carries_fem_mesh_controls=False,
        )
        self.assertEqual(
            events,
            [
                ("cell", (2e-9, 2e-9, 1e-9)),
                ("mesh_defaults", {"cell_size": (5e-9, 5e-9, 5e-9)}),
            ],
        )

    def test_render_scene_document_as_script_has_zero_exec_or_tempdir_in_source(self) -> None:
        for py_path in sorted(_PACKAGE_DIR.rglob("*.py")):
            source = py_path.read_text(encoding="utf-8")
            tree = ast.parse(source)
            for node in ast.walk(tree):
                if isinstance(node, ast.Call):
                    if isinstance(node.func, ast.Name) and node.func.id == "exec":
                        self.fail(f"{py_path.name} must not call exec()")
                    if (
                        isinstance(node.func, ast.Attribute)
                        and node.func.attr == "TemporaryDirectory"
                    ):
                        self.fail(f"{py_path.name} must not call TemporaryDirectory()")

    def test_audit_1_3_5b_7_stdlib_helpers_pbc_dmi_initial_state_adaptive_and_pinned_mesh(
        self,
    ) -> None:
        sb = _load_script_builder_package()
        dp = sb.direct_problem
        ad = sb.authoring_doc
        gm = importlib.import_module("fullmag.runtime.script_builder.domains.geometry_materials")

        # Audit #1: _pbc_kwargs_from_value decodes BOTH FdmPbc dataclass AND mapping
        pbc_from_dict = dp._pbc_kwargs_from_value(
            {
                "axes": ["periodic", "open", "periodic"],
                "demag": "truncated_images",
                "image_counts": [3, 0, 2],
            }
        )
        self.assertEqual(
            pbc_from_dict,
            {"x": True, "y": False, "z": True, "demag": "truncated_images", "images": (3, 0, 2)},
        )
        pbc_obj = ad.scene_pbc_from_ir(
            {"axes": ["periodic", "open", "open"], "demag": "truncated_images", "image_counts": [2, 0, 0]}
        )
        self.assertEqual(
            dp._pbc_kwargs_from_value(pbc_obj),
            {"x": True, "y": False, "z": False, "demag": "truncated_images", "images": (2, 0, 0)},
        )

        # Audit #3: shared DMI resolver uses active physics_stack over raw material and suppresses disabled
        dmi_active = gm._resolve_geometry_dmi_selection(
            [
                {"kind": "interfacial_dmi", "enabled": True, "params": {"dind": 2.5e-3, "interface_normal": [0.0, 1.0, 0.0]}},
                {"kind": "bulk_dmi", "enabled": False, "params": {"dbulk": 9e-3}},
            ],
            material={"Dind": 0.5e-3, "Dbulk": 1.2e-3},
        )
        self.assertAlmostEqual(dmi_active["dind"], 2.5e-3)
        self.assertEqual(dmi_active["dmi_interface_normal"], (0.0, 1.0, 0.0))
        self.assertIsNone(dmi_active["dbulk"])

        dmi_disabled = gm._resolve_geometry_dmi_selection(
            [{"kind": "interfacial_dmi", "enabled": False, "params": {"dind": 2.5e-3}}],
            material={"Dind": 1.5e-3},
        )
        self.assertIsNone(dmi_disabled["dind"])

        # Audit #3: shared initial magnetization resolver prioritizes matching study.initial_state
        init_sel = gm._resolve_initial_magnetization_selection(
            {"kind": "uniform", "value": [1.0, 0.0, 0.0]},
            initial_state_override={"source_path": "states/m0.json", "magnet_name": "film", "sample_index": 2},
            magnet_name="film",
            object_id="film",
        )
        self.assertEqual(init_sel["kind"], "initial_state_file")
        self.assertEqual(init_sel["source_path"], "states/m0.json")
        self.assertEqual(init_sel["sample_index"], 2)

        init_other = gm._resolve_initial_magnetization_selection(
            {"kind": "uniform", "value": [0.0, 1.0, 0.0]},
            initial_state_override={"source_path": "states/m0.json", "magnet_name": "other_layer"},
            magnet_name="film",
            object_id="film",
        )
        self.assertEqual(init_other["kind"], "object_magnetization")
        self.assertEqual(init_other["magnetization"]["value"], [0.0, 1.0, 0.0])

        # Audit #5b: normalize_adaptive_timestep_fields coerces numeric strings & omits blanks
        norm_adapt = ad.normalize_adaptive_timestep_fields(
            {"atol": "1e-5", "rtol": 1e-4, "dt_max": "", "dt_initial": None, "safety": "0.9"}
        )
        self.assertEqual(norm_adapt, {"atol": 1e-5, "rtol": 1e-4, "safety": 0.9})
        with self.assertRaises(ValueError):
            ad.normalize_adaptive_timestep_fields({"atol": "bad"})
        with self.assertRaises(ValueError):
            ad.normalize_adaptive_timestep_fields({"atol": True})

        # Audit #7: validate_fem_domain_mesh_reference lives in authoring_doc and rejects bad fields
        valid_ref = ad.validate_fem_domain_mesh_reference(
            {"source": "meshes/sample.fullmag-mesh", "sha256": "a" * 64, "build_requested": False}
        )
        self.assertEqual(valid_ref["sha256"], "a" * 64)
        for bad_ref in (
            {"source": "meshes/sample.msh", "sha256": "a" * 64, "build_requested": False},
            {"source": "meshes/sample.fullmag-mesh", "sha256": "zz", "build_requested": False},
            {"source": "meshes/sample.fullmag-mesh", "build_requested": False},
            {"source": "meshes/sample.fullmag-mesh", "sha256": "a" * 64, "build_requested": "false"},
        ):
            with self.assertRaises(ValueError):
                ad.validate_fem_domain_mesh_reference(bad_ref)


@unittest.skipUnless(_HAS_NUMPY, "requires fullmag runtime dependencies (numpy) in Docker DEV")
class TestDirectProblemRuntimeParity(unittest.TestCase):
    """Full in-memory runtime parity tests executed inside Docker DEV container."""

    def test_render_scene_document_and_capture_ir_never_invoke_exec_or_tempdir(self) -> None:
        from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
        from fullmag.runtime.script_builder import render_scene_document_as_script

        scene = _minimal_scene_document()
        orig_exec = builtins.exec
        orig_tempdir = tempfile.TemporaryDirectory

        def _forbid_exec(*args: object, **kwargs: object) -> None:
            raise AssertionError("builtins.exec() must NEVER be invoked by direct_problem!")

        def _forbid_tempdir(*args: object, **kwargs: object) -> None:
            raise AssertionError("tempfile.TemporaryDirectory() must NEVER be invoked by direct_problem!")

        with tempfile.TemporaryDirectory(prefix="fullmag-parity-root-") as tmp:
            root = Path(tmp).resolve()
            builtins.exec = _forbid_exec  # type: ignore[assignment]
            tempfile.TemporaryDirectory = _forbid_tempdir  # type: ignore[assignment]
            try:
                rendered_source = render_scene_document_as_script(scene, _source_root=root)
                ast.parse(rendered_source)
                problem_ir = scene_document_to_problem_ir(
                    scene,
                    requested_backend="fdm",
                    requested_device="cpu",
                    requested_precision="double",
                    requested_mode="strict",
                    source_root=root,
                )
            finally:
                builtins.exec = orig_exec
                tempfile.TemporaryDirectory = orig_tempdir

        self.assertEqual(problem_ir["problem_meta"]["name"], "direct-parity-study")
        self.assertEqual(len(problem_ir["magnets"]), 1)
        self.assertEqual(problem_ir["magnets"][0]["absorbing_boundary"]["max_damping"], 0.25)

    def test_scoped_world_state_restores_caller_state_on_exception(self) -> None:
        import fullmag as fm
        import fullmag.world as world
        from fullmag.live import _hooks as live_hooks

        world.reset()
        outer_study = fm.study("outer-caller-study")
        outer_film = outer_study.geometry(fm.Box(20e-9, 20e-9, 5e-9), name="outer_film", object_id="outer_film")
        outer_film.Ms = 800e3
        outer_film.Aex = 13e-12
        outer_film.m = fm.texture.uniform(0, 0, 1)

        outer_state_before = world._state.current()
        outer_capture_before = world._capture_binding.current()
        outer_depth_before = live_hooks._depth.get()

        hook_calls: list[str] = []

        class _FakeSession:
            closed = False

            def after_dsl_call(self) -> None:
                hook_calls.append("after_dsl_call")

        orig_session = live_hooks._active_session
        live_hooks.bind_active_session(lambda: _FakeSession())
        try:
            with self.assertRaisesRegex(RuntimeError, "intentional inner failure"):
                with world.scoped_world_state(source_root=Path.cwd(), lightweight_assets=True) as inner_state:
                    self.assertIsNot(inner_state, outer_state_before)
                    self.assertTrue(world._capture_binding.current().enabled)
                    self.assertTrue(world._capture_binding.current().skip_geometry_assets)
                    self.assertGreater(live_hooks._depth.get(), outer_depth_before)
                    self.assertIsNone(world._live_session_or_none())
                    inner_study = fm.study("inner-exploded-study")
                    inner_study.geometry(fm.Box(5e-9, 5e-9, 5e-9), name="inner_box", object_id="inner_box")
                    with live_hooks.dsl_call():
                        pass
                    raise RuntimeError("intentional inner failure")

            # Caller state MUST be 100% restored with zero leakage and zero live hook invocations
            self.assertIs(world._state.current(), outer_state_before)
            self.assertIs(world._capture_binding.current(), outer_capture_before)
            self.assertEqual(live_hooks._depth.get(), outer_depth_before)
            self.assertEqual([m._name for m in world._state._magnets], ["outer_film"])
            self.assertEqual(world._state._name, "outer-caller-study")
            self.assertEqual(hook_calls, [], "live after_dsl_call hook must never fire inside scoped_world_state")
        finally:
            live_hooks._active_session = orig_session
            world.reset()

    def test_direct_problem_rejects_pinned_fem_mesh_outside_source_root(self) -> None:
        from fullmag.runtime.script_builder import (
            PinnedFemMeshSourceOutsideRoot,
            authoring_doc_from_scene_document,
            materialize_loaded_problem,
        )

        with tempfile.TemporaryDirectory(prefix="fullmag-direct-pin-") as tmp:
            root = Path(tmp).resolve()
            scene = _minimal_scene_document(
                backend="fem",
                extra_study={
                    "fem_domain_mesh": {
                        "source": "../escaped_outside.fullmag-mesh",
                        "sha256": "a" * 64,
                        "build_requested": False,
                    }
                },
            )
            doc = authoring_doc_from_scene_document(scene)
            with self.assertRaises(PinnedFemMeshSourceOutsideRoot):
                materialize_loaded_problem(doc, source_root=root, lightweight_assets=True)

    def test_audit_7_authoring_doc_rejects_invalid_fem_domain_mesh_contract(self) -> None:
        from fullmag.runtime.script_builder import (
            AuthoringDoc,
            authoring_doc_from_scene_document,
            materialize_loaded_problem,
        )

        with tempfile.TemporaryDirectory(prefix="fullmag-direct-mesh-val-") as tmp:
            root = Path(tmp).resolve()
            base_scene = _minimal_scene_document(backend="fem")
            for bad_mesh in (
                {"source": "meshes/pinned.msh", "sha256": "a" * 64, "build_requested": False},
                {"source": "meshes/pinned.fullmag-mesh", "sha256": None, "build_requested": False},
                {"source": "meshes/pinned.fullmag-mesh", "sha256": "bad", "build_requested": False},
                {"source": "meshes/pinned.fullmag-mesh", "sha256": "a" * 64},
                {
                    "source": "meshes/pinned.fullmag-mesh",
                    "sha256": "a" * 64,
                    "build_requested": False,
                    "extra": True,
                },
            ):
                doc = authoring_doc_from_scene_document(base_scene)
                assert isinstance(doc, AuthoringDoc)
                doc.mesh["fem_domain_mesh"] = bad_mesh
                with self.subTest(bad_mesh=bad_mesh):
                    with self.assertRaises(ValueError):
                        materialize_loaded_problem(doc, source_root=root, lightweight_assets=True)

            # Also rejected when backend is FDM
            fdm_doc = authoring_doc_from_scene_document(_minimal_scene_document(backend="fdm"))
            fdm_doc.mesh["fem_domain_mesh"] = {
                "source": "meshes/pinned.fullmag-mesh",
                "sha256": "a" * 64,
                "build_requested": False,
            }
            with self.assertRaises(ValueError):
                materialize_loaded_problem(fdm_doc, source_root=root, lightweight_assets=True)

    def test_direct_problem_matches_rendered_script_ir_across_domains(self) -> None:
        from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
        from fullmag.model.canonical import canonical_json_bytes
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.script_builder import (
            materialize_loaded_problem,
            render_scene_document_as_script,
        )

        scene = _minimal_scene_document(
            name="multi-domain-parity",
            backend="fdm",
            extra_study={
                "pbc": {
                    "axes": ["periodic", "open", "open"],
                    "demag": "truncated_images",
                    "image_counts": [2, 0, 0],
                },
                "thermal_noise": {"temperature": 300.0, "seed": "42"},
                "fdm": {
                    "default_cell": [5e-9, 5e-9, 5e-9],
                },
            },
            extra_scene={
                "field_drives": {
                    "drives": [
                        {
                            "id": "rf_drive",
                            "name": "rf_drive",
                            "enabled": True,
                            "target": {"kind": "object", "object_id": "film"},
                            "amplitude_B_T": 0.002,
                            "direction": [0.0, 1.0, 0.0],
                            "spatial_profile": {"kind": "uniform"},
                            "waveform": {
                                "kind": "sinusoidal",
                                "frequency_hz": 5.0e9,
                                "phase_rad": 0.0,
                            },
                            "time_origin": "stage_local",
                            "activation": {"kind": "all_time_evolution"},
                        }
                    ],
                    "mask_drives": [],
                },
                "monitors": {
                    "planar": [
                        {
                            "id": "midplane",
                            "name": "midplane",
                            "target": {"kind": "object", "object_id": "film"},
                            "frame": {
                                "origin_m": [0.0, 0.0, 0.0],
                                "normal": [0.0, 0.0, 1.0],
                                "u_axis": [1.0, 0.0, 0.0],
                                "extent": {"kind": "target_bounds", "padding_m": 0.0},
                            },
                            "operator": {"kind": "plane_sample"},
                        }
                    ]
                },
            },
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-parity-cmp-") as tmp:
            root = Path(tmp).resolve()
            direct_loaded = materialize_loaded_problem(
                scene,
                source_root=root,
                lightweight_assets=True,
                include_authored_stages=True,
                include_legacy_relax_stages=True,
            )
            script_text = render_scene_document_as_script(
                scene,
                _source_root=root,
                include_authored_stages=True,
                include_legacy_relax_stages=True,
            )
            script_path = root / "scene_document.py"
            script_path.write_text(script_text, encoding="utf-8")
            script_loaded = load_problem_from_script(script_path, lightweight_assets=True)

            direct_ir = direct_loaded.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            script_ir = script_loaded.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            self.assertEqual(
                canonical_json_bytes(_without_source_identity(direct_ir)),
                canonical_json_bytes(_without_source_identity(script_ir)),
            )
            # Audit #1: explicitly assert PBC was NOT dropped on either compute or script path
            expected_pbc = {
                "axes": ["periodic", "open", "open"],
                "demag": "truncated_images",
                "image_counts": [2, 0, 0],
            }
            self.assertIsNotNone(direct_loaded.problem.pbc)
            self.assertEqual(direct_loaded.problem.pbc.to_ir(), expected_pbc)
            self.assertIsNotNone(script_loaded.problem.pbc)
            self.assertEqual(script_loaded.problem.pbc.to_ir(), expected_pbc)

    def test_audit_2_direct_materialization_preserves_translate_transform_slice_plane_geometry(
        self,
    ) -> None:
        import math

        import fullmag as fm
        from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
        from fullmag.model.canonical import canonical_json_bytes
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import (
            export_builder_draft,
            materialize_loaded_problem,
        )

        # Build a study with Translate, Transform (non-identity t/q/s/pivot), and SlicePlane
        theta = math.pi / 4.0
        quat = (0.0, 0.0, math.sin(theta / 2.0), math.cos(theta / 2.0))
        script_src = f"""import fullmag as fm
study = fm.study("geom_audit")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(4e-9, 4e-9, 4e-9)
b1 = study.geometry(
    fm.Translate(fm.Box(size=(20e-9, 10e-9, 4e-9)), (3e-9, -2e-9, 1e-9)),
    name="translated",
    object_id="translated",
)
b1.Ms = 800e3
b1.Aex = 13e-12
b1.alpha = 0.02
b1.m = fm.texture.uniform(1, 0, 0)
b2 = study.geometry(
    fm.Transform(
        fm.Box(size=(16e-9, 12e-9, 4e-9)),
        translation=(5e-9, 1e-9, 0.0),
        rotation_quat={quat!r},
        scale=(1.5, 0.8, 1.0),
        pivot=(1e-9, 2e-9, 0.0),
    ),
    name="transformed",
    object_id="transformed",
)
b2.Ms = 800e3
b2.Aex = 13e-12
b2.alpha = 0.02
b2.m = fm.texture.uniform(1, 0, 0)
b3 = study.geometry(
    fm.SlicePlane(
        fm.Box(size=(24e-9, 12e-9, 4e-9)),
        plane_origin=(2e-9, 0.0, 0.0),
        plane_normal=(1.0, 0.0, 0.0),
        keep_side="negative",
    ),
    name="sliced",
    object_id="sliced",
)
b3.Ms = 800e3
b3.Aex = 13e-12
b3.alpha = 0.02
b3.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(stage_id="r1", max_steps=10, dt=2e-14)
"""
        with tempfile.TemporaryDirectory(prefix="fullmag-geom-audit-") as tmp:
            root = Path(tmp).resolve()
            sp = root / "geom_audit.py"
            sp.write_text(script_src, encoding="utf-8")
            orig = load_problem_from_script(sp, lightweight_assets=True)
            draft = export_builder_draft(orig)
            scene = build_scene_document_from_builder(draft)
            direct = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)

            by_id = {m.object_id: m.geometry for m in direct.problem.magnets}
            # Translate preserved
            self.assertIsInstance(by_id["translated"], fm.Translate)
            self.assertEqual(by_id["translated"].offset, (3e-9, -2e-9, 1e-9))
            # Transform preserved (not silently reset to identity)
            self.assertIsInstance(by_id["transformed"], fm.Transform)
            self.assertEqual(by_id["transformed"].translation, (5e-9, 1e-9, 0.0))
            self.assertEqual(by_id["transformed"].scale, (1.5, 0.8, 1.0))
            self.assertEqual(by_id["transformed"].pivot, (1e-9, 2e-9, 0.0))
            for a, b in zip(by_id["transformed"].rotation_quat, quat):
                self.assertAlmostEqual(a, b, places=9)
            # SlicePlane preserved
            self.assertIsInstance(by_id["sliced"], fm.SlicePlane)
            self.assertEqual(by_id["sliced"].plane_origin, (2e-9, 0.0, 0.0))
            self.assertEqual(by_id["sliced"].keep_side, "negative")

            orig_ir = orig.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            direct_ir = direct.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            self.assertEqual(
                canonical_json_bytes(_without_source_identity(orig_ir)),
                canonical_json_bytes(_without_source_identity(direct_ir)),
            )

    def test_audit_3_compute_and_script_agree_on_dmi_and_initial_state(self) -> None:
        import json as _json

        from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
        from fullmag.model.canonical import canonical_json_bytes
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.script_builder import (
            materialize_loaded_problem,
            render_scene_document_as_script,
        )

        with tempfile.TemporaryDirectory(prefix="fullmag-dmi-init-audit-") as tmp:
            root = Path(tmp).resolve()
            state_file = root / "init_m.json"
            state_file.write_text(
                _json.dumps({"format": "fullmag_magnetization_v1", "values": [[0.0, 0.0, 1.0]] * 8}),
                encoding="utf-8",
            )
            scene = _minimal_scene_document(
                name="dmi-init-parity",
                backend="fdm",
                extra_study={
                    "fdm": {"default_cell": [5e-9, 5e-9, 5e-9]},
                    "initial_state": {
                        "source_path": "init_m.json",
                        "magnet_name": "film",
                    },
                },
            )
            # Divergent raw material Dind/Dbulk vs physics_stack: active physics_stack MUST win on BOTH paths
            scene["materials"][0]["properties"]["Dind"] = 0.4e-3
            scene["materials"][0]["properties"]["Dbulk"] = 0.8e-3
            scene["objects"][0]["physics_stack"] = [
                {"kind": "exchange", "enabled": True},
                {"kind": "demag", "enabled": True},
                {
                    "kind": "interfacial_dmi",
                    "enabled": True,
                    "params": {"dind": 2.2e-3, "interface_normal": [0.0, 1.0, 0.0]},
                },
                {"kind": "bulk_dmi", "enabled": False, "params": {"dbulk": 0.8e-3}},
            ]

            direct_loaded = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
            script_text = render_scene_document_as_script(scene, _source_root=root)
            script_path = root / "scene_document.py"
            script_path.write_text(script_text, encoding="utf-8")
            script_loaded = load_problem_from_script(script_path, lightweight_assets=True)

            direct_ir = direct_loaded.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            script_ir = script_loaded.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
                runtime_device_override="cpu",
                source_root=root,
            )
            self.assertEqual(
                canonical_json_bytes(_without_source_identity(direct_ir)),
                canonical_json_bytes(_without_source_identity(script_ir)),
            )
            # Verify active interfacial_dmi=2.2e-3 (NOT raw 0.4e-3) and disabled bulk_dmi absent
            direct_dmi = [
                t for t in direct_loaded.problem.energy if type(t).__name__ == "InterfacialDMI"
            ]
            self.assertEqual(len(direct_dmi), 1)
            self.assertAlmostEqual(direct_dmi[0].D, 2.2e-3)
            self.assertEqual(
                [t for t in direct_loaded.problem.energy if type(t).__name__ == "BulkDMI"],
                [],
            )
            # Verify study.initial_state loaded SampledMagnetization instead of uniform
            self.assertEqual(
                type(direct_loaded.problem.magnets[0].m0).__name__,
                "SampledMagnetization",
            )

    def test_audit_4_frozen_spins_round_trip_across_script_and_compute(self) -> None:
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import (
            export_builder_draft,
            materialize_loaded_problem,
            render_loaded_problem_as_script,
            render_scene_document_as_script,
        )

        example_path = _REPO_ROOT / "examples" / "scenario_frozen_overlap_m3.py"
        orig_example = load_problem_from_script(example_path, lightweight_assets=True)

        # Also test a 5-stage overlapping FrozenSpins script without mid-pipeline transport registration
        # so render_loaded_problem_as_script (full export) round-trips directly as well.
        five_stage_src = """import fullmag as fm
study = fm.study("frozen_overlap_5stage")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)
study.disable_demag()
study.exchange()
film = study.geometry(fm.Box(size=(16e-9, 8e-9, 2e-9)), name="Diagnostic film", object_id="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.1
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
study.b_ext(0.02, 0.0, 0.0)
study.solver(fix_dt=2e-14, integrator="heun")
study.save("m", every=2e-13)
left = fm.FrozenSpins(
    id="pin_a",
    selector=fm.select.inside(fm.shapes.box(size=(6e-9, 8e-9, 2e-9), center=(-3e-9, 0.0, 0.0))),
    reference="capture_current_at_activation",
    membership="static",
)
right = fm.FrozenSpins(
    id="pin_b",
    selector=fm.select.inside(fm.shapes.box(size=(6e-9, 8e-9, 2e-9), center=(1e-9, 0.0, 0.0))),
    reference="capture_current_at_activation",
    membership="static",
)
study.stages.add_relax(stage_id="relax_a", max_steps=8, tolT=1e-6, dt=2e-14, constraints=[left])
study.stages.add_run(stage_id="active_a", until=1e-12, constraints=[left])
study.stages.add_run(stage_id="overlap_ab", until=1e-12, constraints=[left, right])
study.stages.add_run(stage_id="inactive", until=1e-12, constraints=[])
study.stages.add_run(stage_id="reactivate_ab", until=1e-12, constraints=[left, right])
"""

        def _active_counts(loaded_prob) -> list[tuple[str | None, int]]:
            all_constraints = (
                loaded_prob.workspace_problem or loaded_prob.problem
            )._collect_magnetization_constraints()
            result: list[tuple[str | None, int]] = []
            for st in loaded_prob.stages:
                sid = st.stage_id
                count = sum(
                    1
                    for c in all_constraints
                    if c.activation.get("kind") == "all_stages"
                    or (
                        c.activation.get("kind") == "stage_ids"
                        and sid in (c.activation.get("stage_ids") or ())
                    )
                )
                result.append((sid, count))
            return result

        expected_counts = [
            ("relax_a", 1),
            ("active_a", 1),
            ("overlap_ab", 2),
            ("inactive", 0),
            ("reactivate_ab", 2),
        ]
        self.assertEqual(_active_counts(orig_example), expected_counts)

        with tempfile.TemporaryDirectory(prefix="fullmag-frozen-audit-") as tmp:
            root = Path(tmp).resolve()
            # 1. Direct LoadedProblem -> render_loaded_problem_as_script -> reload
            p0 = root / "five_stage.py"
            p0.write_text(five_stage_src, encoding="utf-8")
            orig = load_problem_from_script(p0, lightweight_assets=True)
            self.assertEqual(_active_counts(orig), expected_counts)
            rendered_from_loaded = render_loaded_problem_as_script(orig)
            p1 = root / "from_loaded.py"
            p1.write_text(rendered_from_loaded, encoding="utf-8")
            reloaded_from_loaded = load_problem_from_script(p1, lightweight_assets=True)
            self.assertEqual(_active_counts(reloaded_from_loaded), expected_counts)

            # 2. examples/scenario_frozen_overlap_m3.py -> SceneDocument -> materialize_loaded_problem
            scene_example = build_scene_document_from_builder(export_builder_draft(orig_example))
            self.assertEqual(len(scene_example.get("magnetization_constraints") or []), 2)
            direct_example = materialize_loaded_problem(
                scene_example, source_root=root, lightweight_assets=True
            )
            self.assertEqual(_active_counts(direct_example), expected_counts)

            # 3. examples/scenario_frozen_overlap_m3.py -> SceneDocument -> render_scene_document_as_script -> reload
            rendered_example_scene = render_scene_document_as_script(
                scene_example, _source_root=root
            )
            p2 = root / "from_example_scene.py"
            p2.write_text(rendered_example_scene, encoding="utf-8")
            reloaded_example_scene = load_problem_from_script(p2, lightweight_assets=True)
            self.assertEqual(_active_counts(reloaded_example_scene), expected_counts)

    def test_audit_5b_direct_solver_normalizes_stringified_adaptive_timestep(self) -> None:
        from fullmag.runtime.script_builder import materialize_loaded_problem

        scene = _minimal_scene_document(
            backend="fdm",
            extra_study={
                "fdm": {"default_cell": [5e-9, 5e-9, 5e-9]},
                "solver": {
                    "integrator": "rk45",
                    "adaptive_timestep": {
                        "tolerance_mode": "advanced",
                        "atol": "1e-5",
                        "rtol": "1e-4",
                        "dt_max": "",
                        "dt_initial": None,
                        "safety": "0.9",
                    },
                },
            },
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-adapt-audit-") as tmp:
            root = Path(tmp).resolve()
            loaded = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
            adapt = loaded.problem.study.dynamics.adaptive_timestep
            self.assertIsNotNone(adapt)
            self.assertAlmostEqual(adapt.atol, 1e-5)
            self.assertAlmostEqual(adapt.rtol, 1e-4)
            self.assertAlmostEqual(adapt.safety, 0.9)
            self.assertIsNone(adapt.dt_max)

            bad_scene = _minimal_scene_document(
                backend="fdm",
                extra_study={
                    "solver": {
                        "integrator": "rk45",
                        "adaptive_timestep": {"atol": "not-a-number"},
                    }
                },
            )
            with self.assertRaises(ValueError):
                materialize_loaded_problem(bad_scene, source_root=root, lightweight_assets=True)

    def test_fix_round1_translate_owner_offset_and_legacy_problem_constraints_surface(self) -> None:
        import fullmag as fm
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.script_builder import (
            materialize_loaded_problem,
            render_scene_document_as_script,
        )
        from fullmag.runtime.script_builder.extractors.extract_geometry import _script_api_surface

        # 1. Translate node with explicit `by` plus separate owner-frame `translation`
        scene = _minimal_scene_document(backend="fdm")
        scene["objects"][0]["transform"] = {"translation": [0.0, 10e-9, 0.0]}  # type: ignore[index]
        scene["objects"][0]["geometry"] = {  # type: ignore[index]
            "geometry_kind": "Translate",
            "geometry_params": {
                "base": {
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [40e-9, 20e-9, 10e-9]},
                },
                "by": [5e-9, 0.0, 0.0],
                "translation": [0.0, 10e-9, 0.0],
            },
        }
        with tempfile.TemporaryDirectory(prefix="fullmag-translate-owner-") as tmp:
            root = Path(tmp).resolve()
            direct = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
            rendered = render_scene_document_as_script(scene, _source_root=root)
            script_path = root / "translate_owner.py"
            script_path.write_text(rendered, encoding="utf-8")
            reloaded = load_problem_from_script(script_path, lightweight_assets=True)
            direct_ir = direct.problem.magnets[0].geometry.to_ir()
            reloaded_ir = reloaded.problem.magnets[0].geometry.to_ir()
            self.assertEqual(direct_ir, reloaded_ir)
            self.assertEqual(direct_ir["by"], [0.0, 10e-9, 0.0])
            self.assertEqual(direct_ir["base"]["by"], [5e-9, 0.0, 0.0])

        # 2. Legacy flat Problem carrying magnetization_constraints promotes to "study" surface
        legacy_prob = fm.Problem(
            name="legacy_frozen",
            magnets=(
                fm.Ferromagnet(
                    name="film",
                    object_id="film",
                    geometry=fm.Box(20e-9, 20e-9, 5e-9),
                    material=fm.Material(name="permalloy", Ms=800e3, A=13e-12, alpha=0.01),
                    m0=fm.init.UniformMagnetization((1.0, 0.0, 0.0)),
                ),
            ),
            energy=(fm.Exchange(),),
            study=fm.TimeEvolution(dynamics=fm.LLG(), outputs=(), constraints=()),
            magnetization_constraints=(
                fm.FrozenSpins(id="pin_film", selector=fm.select.in_object("film")),
            ),
        )
        self.assertEqual(_script_api_surface(legacy_prob), "study")

    def test_audit2_critical6_imported_geometry_scale_not_double_applied(self) -> None:
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import (
            export_builder_draft,
            materialize_loaded_problem,
            render_loaded_problem_as_script,
            render_scene_document_as_script,
        )

        # Minimal valid ASCII STL (1 triangle)
        minimal_stl = (
            "solid unit\n"
            "  facet normal 0 0 1\n"
            "    outer loop\n"
            "      vertex 0 0 0\n"
            "      vertex 1e-8 0 0\n"
            "      vertex 0 1e-8 0\n"
            "    endloop\n"
            "  endfacet\n"
            "endsolid unit\n"
        )
        script_src = (
            "import fullmag as fm\n"
            "study = fm.study('imported_scale_rt')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "part = study.geometry(\n"
            "    fm.ImportedGeometry(source='part.stl', scale=(2.0, 1.0, 1.0)),\n"
            "    name='part',\n"
            ")\n"
            "part.Ms = 800e3\n"
            "part.Aex = 13e-12\n"
            "part.alpha = 0.01\n"
            "part.m = fm.texture.uniform(1, 0, 0)\n"
            "moved = study.geometry(\n"
            "    fm.ImportedGeometry(source='part.stl', scale=(2.0, 1.0, 1.0)).translate((10e-9, 0.0, 0.0)),\n"
            "    name='moved',\n"
            ")\n"
            "moved.Ms = 800e3\n"
            "moved.Aex = 13e-12\n"
            "moved.alpha = 0.01\n"
            "moved.m = fm.texture.uniform(1, 0, 0)\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-imported-scale-") as tmp:
            root = Path(tmp).resolve()
            (root / "part.stl").write_text(minimal_stl, encoding="utf-8")
            src_path = root / "model.py"
            src_path.write_text(script_src, encoding="utf-8")

            def _norm_geom_ir(node: object) -> object:
                if isinstance(node, dict):
                    out: dict[str, object] = {}
                    for k, v in node.items():
                        if k == "source" and isinstance(v, str):
                            p = Path(v)
                            out[k] = str((p if p.is_absolute() else (root / p)).resolve())
                        else:
                            out[k] = _norm_geom_ir(v)
                    return out
                if isinstance(node, list):
                    return [_norm_geom_ir(item) for item in node]
                return node

            orig = load_problem_from_script(src_path, lightweight_assets=True)
            orig_part_ir = _norm_geom_ir(orig.problem.magnets[0].geometry.to_ir())
            orig_moved_ir = _norm_geom_ir(orig.problem.magnets[1].geometry.to_ir())
            self.assertEqual(orig_part_ir["kind"], "imported_geometry")  # type: ignore[index]
            self.assertEqual(orig_part_ir["scale"], [2.0, 1.0, 1.0])  # type: ignore[index]
            self.assertEqual(orig_moved_ir["kind"], "translate")  # type: ignore[index]
            self.assertEqual(orig_moved_ir["by"], [10e-9, 0.0, 0.0])  # type: ignore[index]
            self.assertEqual(orig_moved_ir["base"]["kind"], "imported_geometry")  # type: ignore[index]
            self.assertEqual(orig_moved_ir["base"]["scale"], [2.0, 1.0, 1.0])  # type: ignore[index]

            # 1. SceneDocument -> materialize_loaded_problem (direct ProblemIR)
            scene = build_scene_document_from_builder(export_builder_draft(orig))
            direct = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
            self.assertEqual(_norm_geom_ir(direct.problem.magnets[0].geometry.to_ir()), orig_part_ir)
            self.assertEqual(_norm_geom_ir(direct.problem.magnets[1].geometry.to_ir()), orig_moved_ir)

            # 2. SceneDocument -> render_scene_document_as_script -> reload
            rendered_scene = render_scene_document_as_script(scene, _source_root=root)
            p_scene = root / "from_scene.py"
            p_scene.write_text(rendered_scene, encoding="utf-8")
            reloaded_scene = load_problem_from_script(p_scene, lightweight_assets=True)
            self.assertEqual(_norm_geom_ir(reloaded_scene.problem.magnets[0].geometry.to_ir()), orig_part_ir)
            self.assertEqual(_norm_geom_ir(reloaded_scene.problem.magnets[1].geometry.to_ir()), orig_moved_ir)

            # 3. LoadedProblem -> render_loaded_problem_as_script -> reload
            rendered_loaded = render_loaded_problem_as_script(orig)
            p_loaded = root / "from_loaded.py"
            p_loaded.write_text(rendered_loaded, encoding="utf-8")
            reloaded_loaded = load_problem_from_script(p_loaded, lightweight_assets=True)
            self.assertEqual(_norm_geom_ir(reloaded_loaded.problem.magnets[0].geometry.to_ir()), orig_part_ir)
            self.assertEqual(_norm_geom_ir(reloaded_loaded.problem.magnets[1].geometry.to_ir()), orig_moved_ir)

    def test_audit2_critical6_spatial_frozen_spins_all_stages_preserved(self) -> None:
        from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import (
            export_builder_draft,
            materialize_loaded_problem,
            render_loaded_problem_as_script,
            render_scene_document_as_script,
        )

        def _constraints_ir(loaded) -> list[dict[str, object]]:
            ir = loaded.to_ir(
                requested_backend=BackendTarget.FDM,
                execution_mode=ExecutionMode.STRICT,
                execution_precision=ExecutionPrecision.DOUBLE,
                include_geometry_assets=False,
            )
            return list(ir.get("magnetization_constraints") or [])

        # Case A: Multi-stage study with spatial all_stages FrozenSpins + stage-scoped FrozenSpins
        multi_stage_src = (
            "import fullmag as fm\n"
            "study = fm.study('frozen_all_stages_multi')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "film = study.geometry(fm.Box(100e-9, 50e-9, 10e-9), name='film')\n"
            "film.Ms = 800e3\n"
            "film.Aex = 13e-12\n"
            "film.alpha = 0.01\n"
            "film.m = fm.texture.uniform(1, 0, 0)\n"
            "study.add(fm.FrozenSpins(id='pin_left', selector=fm.select.coordinate('x') < 0.0))\n"
            "study.solver(fix_dt=1e-13)\n"
            "study.stages.add_relax(stage_id='relax_1', max_steps=10, dt=1e-13)\n"
            "study.stages.add_run(\n"
            "    stage_id='run_1',\n"
            "    until=1e-12,\n"
            "    constraints=[fm.FrozenSpins(id='pin_run_only', selector=fm.select.coordinate('x') > 20e-9)],\n"
            ")\n"
        )
        # Case B: Zero-stage study with spatial all_stages FrozenSpins (inside box selector)
        zero_stage_src = (
            "import fullmag as fm\n"
            "study = fm.study('frozen_all_stages_zero')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "film = study.geometry(fm.Box(100e-9, 50e-9, 10e-9), name='film')\n"
            "film.Ms = 800e3\n"
            "film.Aex = 13e-12\n"
            "film.alpha = 0.01\n"
            "film.m = fm.texture.uniform(1, 0, 0)\n"
            "study.add(fm.FrozenSpins(id='pin_left', selector=fm.select.inside(fm.Box(20e-9, 50e-9, 10e-9))))\n"
        )

        # Case C: Non-constraint-capable stage (eigenmodes) targeted by stage-scoped FrozenSpins
        eigen_stage_src = (
            "import fullmag as fm\n"
            "study = fm.study('frozen_non_constraint_stage')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "film = study.geometry(fm.Box(100e-9, 50e-9, 10e-9), name='film')\n"
            "film.Ms = 800e3\n"
            "film.Aex = 13e-12\n"
            "film.alpha = 0.01\n"
            "film.m = fm.texture.uniform(1, 0, 0)\n"
            "study.add(fm.FrozenSpins(id='pin_eig_only', selector=fm.select.coordinate('x') < 0.0, stage_ids=['eig_1']))\n"
            "study.add(fm.FrozenSpins(id='pin_relax_and_eig', selector=fm.select.coordinate('x') > 20e-9, stage_ids=['relax_1', 'eig_1']))\n"
            "study.solver(fix_dt=1e-13)\n"
            "study.stages.add_relax(stage_id='relax_1', max_steps=10, dt=1e-13)\n"
            "study.stages.add_eigenmodes(stage_id='eig_1', count=2, include_demag=False)\n"
        )

        with tempfile.TemporaryDirectory(prefix="fullmag-frozen-all-stages-") as tmp:
            root = Path(tmp).resolve()
            for label, src, expected_ids in (
                ("multi", multi_stage_src, [("pin_left", {"kind": "all_stages"}), ("pin_run_only", {"kind": "stage_ids", "stage_ids": ["run_1"]})]),
                ("zero", zero_stage_src, [("pin_left", {"kind": "all_stages"})]),
                (
                    "eigen",
                    eigen_stage_src,
                    [
                        ("pin_eig_only", {"kind": "stage_ids", "stage_ids": ["eig_1"]}),
                        ("pin_relax_and_eig", {"kind": "stage_ids", "stage_ids": ["relax_1", "eig_1"]}),
                    ],
                ),
            ):
                p0 = root / f"{label}_orig.py"
                p0.write_text(src, encoding="utf-8")
                orig = load_problem_from_script(p0, lightweight_assets=True)
                orig_constraints = _constraints_ir(orig)
                self.assertEqual(
                    [(c["id"], c["activation"]) for c in orig_constraints],
                    expected_ids,
                )

                # 1. SceneDocument -> materialize_loaded_problem
                scene = build_scene_document_from_builder(export_builder_draft(orig))
                direct = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
                self.assertEqual(_constraints_ir(direct), orig_constraints)

                # 2. SceneDocument -> render_scene_document_as_script -> reload
                rendered_scene = render_scene_document_as_script(scene, _source_root=root)
                p1 = root / f"{label}_from_scene.py"
                p1.write_text(rendered_scene, encoding="utf-8")
                reloaded_scene = load_problem_from_script(p1, lightweight_assets=True)
                self.assertEqual(_constraints_ir(reloaded_scene), orig_constraints)

                # 3. LoadedProblem -> render_loaded_problem_as_script -> reload
                rendered_loaded = render_loaded_problem_as_script(orig)
                p2 = root / f"{label}_from_loaded.py"
                p2.write_text(rendered_loaded, encoding="utf-8")
                reloaded_loaded = load_problem_from_script(p2, lightweight_assets=True)
                self.assertEqual(_constraints_ir(reloaded_loaded), orig_constraints)


if __name__ == "__main__":
    unittest.main()
