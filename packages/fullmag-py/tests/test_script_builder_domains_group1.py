"""Unit and golden-syntax tests for Plan B Task 4 (domain group 1 StatementIR emitters)."""

from __future__ import annotations

import ast
from fractions import Fraction
import importlib
import importlib.util
from pathlib import Path
import sys
import types
import unittest


PACKAGE_SRC = Path(__file__).resolve().parents[1] / "src"
SCRIPT_BUILDER_DIR = PACKAGE_SRC / "fullmag" / "runtime" / "script_builder"
DOMAINS_DIR = SCRIPT_BUILDER_DIR / "domains"


def _ensure_stdlib_stubs() -> None:
    """Install minimal fullmag namespace stubs only when third-party numpy is absent on host."""
    if str(PACKAGE_SRC) not in sys.path:
        sys.path.insert(0, str(PACKAGE_SRC))
    try:
        import numpy  # noqa: F401
        return
    except ModuleNotFoundError:
        pass

    for pkg_name, pkg_path in (
        ("fullmag", PACKAGE_SRC / "fullmag"),
        ("fullmag.model", PACKAGE_SRC / "fullmag" / "model"),
        ("fullmag.runtime", PACKAGE_SRC / "fullmag" / "runtime"),
        ("fullmag.runtime.script_builder", SCRIPT_BUILDER_DIR),
        ("fullmag.runtime.script_builder.domains", DOMAINS_DIR),
    ):
        if pkg_name not in sys.modules:
            stub = types.ModuleType(pkg_name)
            stub.__path__ = [str(pkg_path)]  # type: ignore[attr-defined]
            sys.modules[pkg_name] = stub
    def _missing_numpy_getattr(attr: str):
        if attr.startswith("__") and attr.endswith("__"):
            raise AttributeError(attr)
        raise ModuleNotFoundError("No module named 'numpy'", name="numpy")

    if "fullmag.model.current_transport" not in sys.modules:
        ct = types.ModuleType("fullmag.model.current_transport")
        ct._CURRENT_SOURCE_MAX_ITEMS = 1024  # type: ignore[attr-defined]
        for cls_name in (
            "CurrentSourceDrive",
            "CurrentSourceInterfacePair",
            "CurrentSourceOuterTerminal",
            "CurrentSourceTerminalObservation",
            "ExternalLeadCurrentSource",
            "ExternalLeadPreparation",
            "TerminalLeadExtension",
        ):
            setattr(ct, cls_name, type(cls_name, (), {}))
        ct.__getattr__ = _missing_numpy_getattr  # type: ignore[attr-defined]
        sys.modules["fullmag.model.current_transport"] = ct
    if "fullmag.model.energy" not in sys.modules:
        en = types.ModuleType("fullmag.model.energy")

        class _RotatedInterfacialDMI:
            def __init__(self, D: float, object_ids=None) -> None:
                self.D = D
                self.object_ids = tuple(object_ids) if object_ids is not None else None

        en.RotatedInterfacialDMI = _RotatedInterfacialDMI  # type: ignore[attr-defined]
        en.__getattr__ = _missing_numpy_getattr  # type: ignore[attr-defined]
        sys.modules["fullmag.model.energy"] = en
    if "fullmag.model.problem" not in sys.modules:
        pr = types.ModuleType("fullmag.model.problem")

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

        pr.FdmPbc = _FdmPbc  # type: ignore[attr-defined]
        pr.__getattr__ = _missing_numpy_getattr  # type: ignore[attr-defined]
        sys.modules["fullmag.model.problem"] = pr


def _load_submodule(rel_mod: str):
    _ensure_stdlib_stubs()
    fqname = f"fullmag.runtime.script_builder.{rel_mod}"
    if fqname in sys.modules:
        return sys.modules[fqname]
    try:
        return importlib.import_module(fqname)
    except ModuleNotFoundError:
        parts = rel_mod.split(".")
        path = SCRIPT_BUILDER_DIR.joinpath(*parts).with_suffix(".py")
        if not path.is_file():
            path = SCRIPT_BUILDER_DIR.joinpath(*parts) / "__init__.py"
        if not path.is_file():
            raise ModuleNotFoundError(f"No module named {fqname!r}", name=fqname)
        spec = importlib.util.spec_from_file_location(fqname, path)
        assert spec is not None and spec.loader is not None
        mod = importlib.util.module_from_spec(spec)
        sys.modules[fqname] = mod
        spec.loader.exec_module(mod)
        return mod


class StatementIRAndRenderHardeningTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sir = _load_submodule("statement_ir")
        self.render = _load_submodule("render")

    def test_numbers_abc_real_and_integral_scalars_supported(self) -> None:
        self.assertEqual(self.sir.format_literal(Fraction(1, 4)), "0.25")
        self.assertEqual(self.sir.format_float_roundtrip(Fraction(1, 2)), "0.5")
        self.assertEqual(self.sir.format_number(Fraction(3, 4), exact=True), "0.75")

    def test_render_expression_supports_nested_call_containers(self) -> None:
        sir = self.sir
        nested = sir.CallStmt(
            callee="fm.StageAutosave",
            kwargs=(
                (
                    "fields",
                    [
                        sir.CallStmt(
                            callee="fm.FieldAutosave",
                            args=("m",),
                            kwargs=(("every", 1e-11),),
                            meta=sir.StatementMeta(domain="outputs_monitors"),
                        )
                    ],
                ),
                (
                    "meta",
                    {
                        "pair": (
                            sir.CallStmt(
                                callee="fm.Box",
                                args=(1e-7, 1e-7, 1e-8),
                                meta=sir.StatementMeta(domain="geometry_materials"),
                            ),
                        )
                    },
                ),
            ),
            multiline=True,
            meta=sir.StatementMeta(domain="outputs_monitors"),
        )
        rendered = self.render.render_script_plan(sir.ScriptPlan(statements=(nested,)))
        ast.parse(rendered)
        self.assertIn('fields=[fm.FieldAutosave("m", every=1e-11)],', rendered)
        self.assertIn('meta={"pair": (fm.Box(1e-07, 1e-07, 1e-08),)},', rendered)

    def test_method_chain_parenthesizes_binary_raw_expr_single_and_multiline(self) -> None:
        sir = self.sir
        chain = sir.MethodChainStmt(
            base=sir.RawExpr("fm.Box(1e-7, 1e-7, 1e-8) - fm.Cylinder(1e-8, 1e-8)"),
            calls=(
                sir.CallStmt(
                    callee="translate",
                    args=((1e-9, 0.0, 0.0),),
                    meta=sir.StatementMeta(domain="geometry_materials"),
                ),
            ),
            multiline=False,
            meta=sir.StatementMeta(domain="geometry_materials"),
        )
        rendered = self.render.render_script_plan(sir.ScriptPlan(statements=(chain,)))
        ast.parse(rendered)
        self.assertEqual(
            rendered.strip(),
            "(fm.Box(1e-7, 1e-7, 1e-8) - fm.Cylinder(1e-8, 1e-8)).translate((1e-09, 0.0, 0.0))",
        )

        # Already outer-parenthesized RawExpr should not be double-wrapped.
        already_wrapped = sir.MethodChainStmt(
            base=sir.RawExpr("(a - b)"),
            calls=(
                sir.CallStmt(
                    callee="rotate",
                    args=(45.0,),
                    meta=sir.StatementMeta(domain="geometry_materials"),
                ),
            ),
            multiline=False,
            meta=sir.StatementMeta(domain="geometry_materials"),
        )
        rendered_wrapped = self.render.render_script_plan(
            sir.ScriptPlan(statements=(already_wrapped,))
        )
        ast.parse(rendered_wrapped)
        self.assertEqual(rendered_wrapped.strip(), "(a - b).rotate(45.0)")

        # Separate parenthesized operands around a binary op MUST still be wrapped.
        split_parens = sir.MethodChainStmt(
            base=sir.RawExpr("(a) - (b)"),
            calls=(
                sir.CallStmt(
                    callee="translate",
                    args=((1.0, 0.0, 0.0),),
                    meta=sir.StatementMeta(domain="geometry_materials"),
                ),
            ),
            multiline=False,
            meta=sir.StatementMeta(domain="geometry_materials"),
        )
        rendered_split = self.render.render_script_plan(
            sir.ScriptPlan(statements=(split_parens,))
        )
        ast.parse(rendered_split)
        self.assertEqual(rendered_split.strip(), "((a) - (b)).translate((1.0, 0.0, 0.0))")


class DomainGroup1LayoutTests(unittest.TestCase):
    def test_domain_group_1_files_exist_and_avoid_top_level_scene_document_imports(self) -> None:
        expected = (
            "__init__.py",
            "runtime_solver.py",
            "geometry_materials.py",
            "couplings_boundaries.py",
            "mechanics.py",
        )
        for name in expected:
            path = DOMAINS_DIR / name
            self.assertTrue(path.is_file(), f"Missing domain module: {path}")
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            for node in tree.body:
                if isinstance(node, ast.ImportFrom):
                    mod = node.module or ""
                    self.assertNotIn("scene_document", mod)
                    self.assertNotIn("_legacy", mod)
                elif isinstance(node, ast.Import):
                    for alias in node.names:
                        self.assertNotIn("scene_document", alias.name)
                        self.assertNotIn("_legacy", alias.name)

    def test_legacy_removes_migrated_group_1_renderers(self) -> None:
        legacy_path = SCRIPT_BUILDER_DIR / "_legacy.py"
        self.assertFalse(
            legacy_path.exists(),
            "_legacy.py has been deleted in Plan B Task 6",
        )


class DomainGroup1EmitterTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sir = _load_submodule("statement_ir")
        self.render = _load_submodule("render")
        self.runtime_solver = _load_submodule("domains.runtime_solver")
        self.geometry_materials = _load_submodule("domains.geometry_materials")
        self.couplings_boundaries = _load_submodule("domains.couplings_boundaries")
        self.mechanics = _load_submodule("domains.mechanics")
        self.domains = _load_submodule("domains")

    def test_all_four_domains_registered_in_domain_emitters(self) -> None:
        for domain_name in (
            "runtime_solver",
            "geometry_materials",
            "couplings_boundaries",
            "mechanics",
        ):
            self.assertIn(domain_name, self.render.DOMAIN_EMITTERS)

    @staticmethod
    def _world_class_methods(class_name: str) -> dict[str, set[str]]:
        world_path = PACKAGE_SRC / "fullmag" / "world.py"
        tree = ast.parse(world_path.read_text(encoding="utf-8"), filename=str(world_path))
        methods: dict[str, set[str]] = {}
        for node in tree.body:
            if isinstance(node, ast.ClassDef) and node.name == class_name:
                for item in node.body:
                    if isinstance(item, ast.FunctionDef) and not item.name.startswith("_"):
                        kw_names = {
                            arg.arg
                            for arg in (*item.args.args[1:], *item.args.kwonlyargs)
                        }
                        if item.args.kwarg is not None:
                            kw_names.add("**")
                        methods[item.name] = kw_names
        return methods

    def _assert_study_calls_exist_in_world(self, code: str) -> None:
        study_methods = self._world_class_methods("StudyBuilder")
        tree = ast.parse(code)
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call):
                continue
            func = node.func
            if isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name) and func.value.id == "study":
                self.assertIn(
                    func.attr,
                    study_methods,
                    f"Emitted study.{func.attr}(...) does not exist on world.StudyBuilder",
                )
                allowed_kwargs = study_methods[func.attr]
                if "**" not in allowed_kwargs:
                    for kw in node.keywords:
                        if kw.arg is not None:
                            self.assertIn(
                                kw.arg,
                                allowed_kwargs,
                                f"Emitted study.{func.attr}(..., {kw.arg}=...) not in StudyBuilder.{func.attr}",
                            )

    def test_domain_group_1_runtime_solver_fragment_and_pbc(self) -> None:
        payload = {
            "name": "spin_wave_bar",
            "backend": "fem",
            "requested_device": "gpu",
            "requested_precision": "double",
            "requested_cpu_threads": 8,
            "pbc": {"axes": ["periodic", "open", "open"], "demag": "truncated_images", "image_counts": [4, 0, 0]},
            "fdm": {"cell_size_m": [2e-9, 2e-9, 5e-9], "boundary_correction": "default"},
            "exchange_enabled": False,
            "demag_enabled": False,
            "demag_realization": "poisson_robin",
            "external_field": [0.0, 0.0, 0.05],
            "rotated_interfacial_dmi": 1.2e-3,
            "rotated_interfacial_dmi_object_ids": ["mag_1"],
            "solver": {"integrator": "rk45", "max_err": 1e-6, "dt_min": 1e-15},
        }
        code = self.render.render_domain_fragment("runtime_solver", payload, surface="study")
        ast.parse(code)
        self._assert_study_calls_exist_in_world(code)
        self.assertIn('study = fm.study("spin_wave_bar")', code)
        self.assertIn('study.engine("fem")', code)
        self.assertNotIn("study.engine(\"fem\",", code)
        self.assertIn('study.device("gpu", precision="double")', code)
        self.assertIn("study.threads(8)", code)
        self.assertIn("study.fdm(default_cell=(2e-09, 2e-09, 5e-09)", code)
        self.assertNotIn("cell_size=", code)
        self.assertNotIn("grid_size=", code)
        self.assertIn("study.disable_exchange()", code)
        self.assertNotIn("study.exchange(False)", code)
        self.assertIn('study.demag(realization="poisson_robin")', code)
        self.assertIn("study.disable_demag()", code)
        self.assertNotIn("study.demag(False)", code)
        self.assertIn("study.b_ext(0.0, 0.0, 0.05)", code)
        self.assertNotIn("study.b_ext =", code)
        self.assertIn('study.terms.add(fm.RotatedInterfacialDMI(D=0.0012, object_ids=("mag_1",)))', code)
        self.assertNotIn("study.add(", code)
        self.assertIn("study.pbc(", code)
        self.assertIn("x=True", code)
        self.assertIn('demag="truncated_images"', code)
        self.assertIn("images=(4, 0, 0)", code)
        self.assertIn("study.solver(", code)

        with self.assertRaises(ValueError):
            self.render.render_domain_fragment("runtime_solver", payload, surface="flat")

        flat_payload = {k: v for k, v in payload.items() if not k.startswith("rotated_interfacial_dmi")}
        flat_code = self.render.render_domain_fragment(
            "runtime_solver",
            flat_payload,
            surface="flat",
            style=self.sir.StyleHints(quote="'", study_var=None),
        )
        ast.parse(flat_code)
        self.assertIn("fm.engine('fem')", flat_code)
        self.assertIn("fm.device('gpu', precision='double')", flat_code)
        self.assertIn("fm.threads(8)", flat_code)
        self.assertIn("fm.disable_exchange()", flat_code)
        self.assertIn("fm.disable_demag()", flat_code)
        self.assertIn("fm.b_ext(0.0, 0.0, 0.05)", flat_code)
        self.assertIn("fm.pbc(", flat_code)

    def test_domain_group_1_unified_geometry_engine_primitives_csg_array3d_stl(self) -> None:
        gm = self.geometry_materials
        box_expr = gm._render_shape_expression(
            {"geometry_kind": "Box", "geometry_params": {"size": [100e-9, 50e-9, 10e-9]}}
        )
        ast.parse(box_expr)
        self.assertIn("fm.Box(size=(1e-07, 5e-08, 1e-08))", box_expr)

        override_box = gm._render_geometry_expr_from_override(
            "Box", {"size": [100e-9, 50e-9, 10e-9]}, name="bar", source_root=Path("/tmp")
        )
        ast.parse(override_box)
        self.assertIn('fm.Box(1e-07, 5e-08, 1e-08, name="bar")', override_box)

        csg_expr = gm._render_shape_expression(
            {
                "geometry_kind": "Difference",
                "geometry_params": {
                    "base": {"geometry_kind": "Box", "geometry_params": {"size": [200e-9, 100e-9, 10e-9]}},
                    "tool": {"geometry_kind": "Cylinder", "geometry_params": {"radius": 20e-9, "height": 10e-9}},
                    "translation": [10e-9, 0.0, 0.0],
                },
            }
        )
        ast.parse(csg_expr)
        self.assertIn(".subtract(", csg_expr)
        self.assertIn(".translate((1e-08, 0.0, 0.0))", csg_expr)

        # Parenthesization of binary CSG RawExpr before .translate() (#54 Finding #3)
        parenthesized = gm.parenthesize_if_binary_csg("fm.Box(1e-7, 1e-7, 1e-8) - fm.Cylinder(1e-8, 1e-8)")
        self.assertEqual(parenthesized, "(fm.Box(1e-7, 1e-7, 1e-8) - fm.Cylinder(1e-8, 1e-8))")
        ast.parse(f"{parenthesized}.translate((1e-9, 0.0, 0.0))")

        stl_expr = gm._render_geometry_expr_from_override(
            "ImportedGeometry",
            {"source": "/tmp/assets/part.stl", "scale": 1e-3, "units": "mm"},
            name="mesh_part",
            source_root=Path("/tmp"),
        )
        ast.parse(stl_expr)
        self.assertIn('source="assets/part.stl"', stl_expr)
        self.assertIn('units="mm"', stl_expr)

        arr_expr = gm._render_shape_expression(
            {
                "geometry_kind": "Array3D",
                "geometry_params": {
                    "child": {"geometry_kind": "Sphere", "geometry_params": {"radius": 15e-9}},
                    "axes": [
                        {"axis": "x", "enabled": True, "count": 3, "pitch_m": 40e-9},
                        {"axis": "y", "enabled": False, "count": 1, "pitch_m": 0.0},
                        {"axis": "z", "enabled": False, "count": 1, "pitch_m": 0.0},
                    ],
                    "merge_overlapping": True,
                },
            }
        )
        ast.parse(arr_expr)
        self.assertIn("fm.Sphere(1.5e-08).array_3d(", arr_expr)
        self.assertIn("merge=True", arr_expr)

        # Exercise the 3rd unified entrypoint (_render_geometry_expr) on real model.geometry objects
        from fullmag.model.geometry import Box as ModelBox, Cylinder as ModelCylinder

        model_csg = ModelBox(100e-9, 50e-9, 10e-9, name="bar").subtract(
            ModelCylinder(radius=10e-9, height=10e-9, name="hole")
        ).translate((5e-9, 0.0, 0.0))
        obj_expr = gm._render_geometry_expr(model_csg, magnet_name="bar", source_root=Path("/tmp"))
        ast.parse(obj_expr)
        self.assertIn('fm.Box(1e-07, 5e-08, 1e-08, name="bar").subtract(', obj_expr)
        self.assertIn(".translate((5e-09, 0.0, 0.0))", obj_expr)

        # Verify antenna layout preserves entry geometry_name in mode="shape" (#72 Finding #3)
        from unittest.mock import patch

        with patch.object(
            gm,
            "_render_antenna_layout_expr",
            side_effect=lambda kind, params, *, name: f"fm.CPWAntennaLayout(name={name!r})",
        ) as mock_layout:
            layout_expr = gm._render_shape_expression(
                {
                    "name": "Antenna Display",
                    "geometry_name": "cpw_geom_1",
                    "geometry_kind": "CPWAntennaLayout",
                    "geometry_params": {"length_m": 1e-6},
                }
            )
            self.assertEqual(layout_expr, "fm.CPWAntennaLayout(name='cpw_geom_1')")
            self.assertEqual(mock_layout.call_args.kwargs["name"], "cpw_geom_1")

        fragment = self.render.render_domain_fragment(
            "geometry_materials",
            {
                "objects": [
                    {
                        "id": "mag_1",
                        "name": "permalloy",
                        "role": "magnet",
                        "region_name": "core",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [100e-9, 50e-9, 10e-9]},
                        },
                        "material": {
                            "Ms": 800e3,
                            "Aex": 13e-12,
                            "alpha": 0.01,
                            "anisU": [0.0, 0.0, 1.0],
                            "dmi_interface_normal": [1.0, 0.0, 0.0],
                        },
                        "physics_stack": [
                            {
                                "kind": "interfacial_dmi",
                                "enabled": True,
                                "params": {"dind": 1.5e-3, "interface_normal": [1.0, 0.0, 0.0]},
                            },
                            {
                                "kind": "uniaxial_anisotropy",
                                "enabled": True,
                                "params": {"ku1": 5e4, "axis": [0.0, 0.0, 1.0]},
                            },
                        ],
                        "initial_state": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
                        "absorbing_boundary": {
                            "total_width_m": 40e-9,
                            "ramp_width_m": 20e-9,
                            "max_damping": 0.4,
                            "faces": ["x-", "x+"],
                            "profile": "smootherstep",
                            "frame": "object",
                        },
                        "regions": [
                            {
                                "id": "mag_1:edge",
                                "name": "edge_region",
                                "selector": {
                                    "kind": "box",
                                    "min_m": [0.0, 0.0, 0.0],
                                    "max_m": [20e-9, 50e-9, 10e-9],
                                },
                                "alpha": 0.2,
                            }
                        ],
                    },
                    {
                        "id": "ant_1",
                        "name": "rf_strip",
                        "role": "antenna",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [100e-9, 10e-9, 5e-9]},
                        },
                    },
                    {
                        "id": "sub_1",
                        "name": "substrate",
                        "role": "nonmagnetic",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [200e-9, 200e-9, 20e-9]},
                        },
                    },
                    {
                        "id": "mag_2",
                        "name": "loaded_layer",
                        "role": "magnet",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [100e-9, 50e-9, 10e-9]},
                        },
                        "material": {"Ms": 800e3},
                        "magnetization": {
                            "kind": "loadfile",
                            "source_path": "states/eq.zarr",
                            "format": "zarr",
                            "dataset": "m",
                            "sample_index": 2,
                        },
                    },
                ]
            },
            surface="study",
        )
        ast.parse(fragment)
        self._assert_study_calls_exist_in_world(fragment)
        self.assertIn("permalloy = study.geometry(", fragment)
        self.assertIn("rf_strip = study.antenna_object(", fragment)
        self.assertIn('substrate = study.geometry_object(', fragment)
        self.assertIn('type="nonmagnetic"', fragment)
        self.assertNotIn("auxiliary_geometry", fragment)
        self.assertIn('permalloy.region_name = "core"', fragment)
        self.assertIn("permalloy.Ms = 800000.0", fragment)
        self.assertIn("permalloy.Aex = 1.3e-11", fragment)
        self.assertIn("permalloy.alpha = 0.01", fragment)
        self.assertIn("permalloy.anisU = (0.0, 0.0, 1.0)", fragment)
        self.assertIn("permalloy.Dind = 0.0015", fragment)
        self.assertIn("permalloy.Ku1 = 50000.0", fragment)
        self.assertIn("permalloy.dmi_interface_normal = (1.0, 0.0, 0.0)", fragment)
        self.assertIn("permalloy.m = fm.texture.uniform(1.0, 0.0, 0.0)", fragment)
        self.assertIn("permalloy.alpha.absorbing_boundary(", fragment)
        self.assertIn('permalloy_edge_region = permalloy.add_region("edge_region", fm.Box(', fragment)
        self.assertIn('.set_material("alpha", 0.2)', fragment)
        self.assertNotIn("fm.select.box", fragment)
        self.assertNotIn("permalloy.region(", fragment)
        self.assertNotIn("permalloy_edge_region.alpha =", fragment)
        self.assertIn(
            'loaded_layer.m.loadfile("states/eq.zarr", format="zarr", dataset="m", sample=2)',
            fragment,
        )

    def test_domain_group_1_couplings_boundaries_fragment(self) -> None:
        payload = {
            "magnet_vars": {"layer_a": "layer_a", "layer_b": "layer_b"},
            "couplings": [
                {
                    "kind": "rkky",
                    "coupling_id": "rkky_1",
                    "source": {"kind": "surface", "object": "layer_a", "selector": "top"},
                    "target": {"kind": "surface", "object": "layer_b", "selector": "bottom"},
                    "parameters": {"j1": -1e-3},
                }
            ],
            "absorbing_boundaries": [
                {
                    "target": "layer_a",
                    "total_width_m": 100e-9,
                    "ramp_width_m": 60e-9,
                    "max_damping": 0.5,
                    "faces": ["x-", "x+"],
                    "profile": "smootherstep",
                    "frame": "object",
                }
            ],
        }
        code = self.render.render_domain_fragment("couplings_boundaries", payload, surface="study")
        ast.parse(code)
        self.assertIn("study.couplings.rkky(", code)
        self.assertIn('J1=-0.001', code)
        self.assertIn('coupling_id="rkky_1"', code)
        self.assertIn("layer_a.alpha.absorbing_boundary(", code)

        # AuthoringDoc with spaces/hyphens in object names must sanitize identifiers (#72 Finding #4).
        ad = _load_submodule("authoring_doc")
        doc = ad.AuthoringDoc(
            name="sanitized_test",
            objects=[
                {
                    "id": "free-1",
                    "name": "Free Layer-1",
                    "role": "magnet",
                    "absorbing_boundary": {
                        "total_width_m": 40e-9,
                        "ramp_width_m": 20e-9,
                        "max_damping": 0.5,
                        "faces": ["x-"],
                        "profile": "smootherstep",
                        "frame": "object",
                    },
                },
                {"id": "fixed-2", "name": "Fixed Layer-2", "role": "magnet"},
            ],
            couplings=[
                {
                    "kind": "rkky",
                    "coupling_id": "rkky_sanitized",
                    "source": {"kind": "surface", "object": "Free Layer-1", "selector": "top"},
                    "target": {"kind": "surface", "object": "Fixed Layer-2", "selector": "bottom"},
                    "parameters": {"j1": -2e-3},
                }
            ],
        )
        stmts = self.couplings_boundaries.emit_couplings_boundaries(doc, surface="study")
        sanitized_code = self.render.render_script_plan(self.sir.ScriptPlan(statements=tuple(stmts)))
        ast.parse(sanitized_code)
        self.assertIn("free_layer_1.surface(", sanitized_code)
        self.assertIn("fixed_layer_2.surface(", sanitized_code)
        self.assertIn("free_layer_1.alpha.absorbing_boundary(", sanitized_code)

    def test_domain_group_1_mechanics_fragment(self) -> None:
        payload = {
            "vars_by_object_id": {"mag_1": "permalloy"},
            "elasticity_modules": [
                {
                    "object_id": "mag_1",
                    "density_kg_m3": 7870.0,
                    "stiffness": {"symmetry": "cubic", "c11_pa": 2.3e11, "c12_pa": 1.3e11, "c44_pa": 1.1e11},
                    "damping": {"kind": "rayleigh", "alpha_r_per_s": 1e6, "beta_r_s": 1e-12},
                }
            ],
            "magnetoelastic_modules": [
                {
                    "object_id": "mag_1",
                    "law": {"kind": "cubic", "b1": -3.4e6, "b2": 6.4e6},
                }
            ],
            "mechanical_bcs": [
                {"kind": "clamped", "surface": "mag_1:bottom"},
                {"kind": "periodic", "pair_id": "px"},
            ],
            "acoustic_drives": [
                {
                    "kind": "idt_surface_traction",
                    "drive_id": "idt_1",
                    "object_id": "mag_1",
                    "surface": "top",
                    "center_m": [0.0, 0.0, 1e-8],
                    "direction": [1.0, 0.0, 0.0],
                    "pitch_m": 2e-7,
                    "finger_pairs": 4,
                    "aperture_m": 5e-7,
                    "traction_amplitude_pa": [0.0, 0.0, 1e6],
                    "frequency_hz": 2e9,
                    "envelope": {"kind": "sinusoidal", "amplitude": 1.0, "frequency_hz": 2e9},
                }
            ],
        }
        code = self.render.render_domain_fragment("mechanics", payload, surface="study")
        ast.parse(code)
        self.assertIn("permalloy.elasticity = fm.Elasticity(", code)
        self.assertIn("permalloy.magnetoelastic = fm.MagnetoelasticCoupling(", code)
        self.assertIn('permalloy.mechanical_bc.clamped(faces=("bottom",))', code)
        self.assertIn("study.acoustic_drives.add_idt(", code)

        with self.assertRaises(ValueError):
            self.render.render_domain_fragment("mechanics", payload, surface="flat")


if __name__ == "__main__":
    unittest.main()
