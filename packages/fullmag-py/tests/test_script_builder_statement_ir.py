"""Unit tests for typed StatementIR, unified literal formatting, and deterministic rendering."""

from __future__ import annotations

import ast
import contextlib
import importlib
import importlib.util
import io
import json
import math
from pathlib import Path
import sys
import tempfile
import types
import unittest


PACKAGE_SRC = Path(__file__).resolve().parents[1] / "src"
SCRIPT_BUILDER_DIR = PACKAGE_SRC / "fullmag" / "runtime" / "script_builder"


def _import_script_builder_submodule(name: str):
    """Import a pure-stdlib script_builder submodule in both pytest and stdlib-only host runs."""
    fqname = f"fullmag.runtime.script_builder.{name}"
    if fqname in sys.modules:
        return sys.modules[fqname]
    if str(PACKAGE_SRC) not in sys.path:
        sys.path.insert(0, str(PACKAGE_SRC))
    try:
        return importlib.import_module(fqname)
    except ModuleNotFoundError as exc:
        if exc.name in {
            "fullmag",
            "fullmag.runtime",
            "fullmag.runtime.script_builder",
            fqname,
        }:
            raise
        module_path = SCRIPT_BUILDER_DIR / f"{name}.py"
        if not module_path.is_file():
            raise ModuleNotFoundError(
                f"No module named {fqname!r}", name=fqname
            ) from exc
        for pkg_name, pkg_path in (
            ("fullmag", PACKAGE_SRC / "fullmag"),
            ("fullmag.runtime", PACKAGE_SRC / "fullmag" / "runtime"),
            ("fullmag.runtime.script_builder", SCRIPT_BUILDER_DIR),
        ):
            if pkg_name not in sys.modules:
                stub = types.ModuleType(pkg_name)
                stub.__path__ = [str(pkg_path)]  # type: ignore[attr-defined]
                sys.modules[pkg_name] = stub
        spec = importlib.util.spec_from_file_location(fqname, module_path)
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        sys.modules[fqname] = module
        spec.loader.exec_module(module)
        return module


class UnifiedLiteralFormatterTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sir = _import_script_builder_submodule("statement_ir")

    def test_rejects_non_finite_floats_everywhere(self) -> None:
        for bad in (float("nan"), float("inf"), float("-inf")):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    self.sir.format_float_roundtrip(bad)
                with self.assertRaises(ValueError):
                    self.sir.format_literal(bad)
                with self.assertRaises(ValueError):
                    self.sir.format_literal([1.0, bad])
                with self.assertRaises(ValueError):
                    self.sir.format_literal((bad, 0.0, 0.0))
                with self.assertRaises(ValueError):
                    self.sir.format_literal({"bad": bad})
                with self.assertRaises(ValueError):
                    self.sir.format_literal(bad, float_mode="compact")

    def test_rejects_bool_in_float_roundtrip_and_number_formatter(self) -> None:
        with self.assertRaises(ValueError):
            self.sir.format_float_roundtrip(True)  # type: ignore[arg-type]
        with self.assertRaises(ValueError):
            self.sir.format_number(False)  # type: ignore[arg-type]

    def test_float_roundtrip_preserves_ieee754_precision(self) -> None:
        samples = (
            1e-12,
            4e-7 * math.pi,
            800e3,
            -1.2345678901234567e-15,
            0.0,
            1.7976931348623157e308,
            2.2250738585072014e-308,
        )
        for value in samples:
            with self.subTest(value=value):
                rendered = self.sir.format_float_roundtrip(value)
                parsed = ast.literal_eval(rendered)
                self.assertEqual(parsed, value)
                self.assertEqual(ast.literal_eval(self.sir.format_literal(value)), value)
                if value != 0.0:
                    self.assertLessEqual(abs(parsed - value) / abs(value), 1e-15)

    def test_format_literal_primitives_containers_quotes_and_raw_expr(self) -> None:
        double_style = self.sir.StyleHints(quote='"')
        single_style = self.sir.StyleHints(quote="'")

        self.assertEqual(self.sir.format_literal(None), "None")
        self.assertEqual(self.sir.format_literal(True), "True")
        self.assertEqual(self.sir.format_literal(False), "False")
        self.assertEqual(self.sir.format_literal(42), "42")
        self.assertEqual(self.sir.format_literal((1,)), "(1,)")
        self.assertEqual(self.sir.format_literal(()), "()")
        self.assertEqual(self.sir.format_literal((1, 2)), "(1, 2)")
        self.assertEqual(self.sir.format_literal([1, 2.5]), "[1, 2.5]")
        self.assertEqual(
            self.sir.format_literal({"b": 2, "a": 1}, style=double_style),
            '{"a": 1, "b": 2}',
        )
        self.assertEqual(
            self.sir.format_literal({"b": 2, "a": 1}, style=single_style),
            "{'a': 1, 'b': 2}",
        )
        self.assertEqual(
            self.sir.format_literal(self.sir.RawExpr("20 * NM")),
            "20 * NM",
        )

        tricky_strings = (
            "permalloy",
            "it's a \"quote\"",
            r'a\"b\\c',
            "line1\nline2\t\r",
            "alpha = 0.01 \x00",
            "",
        )
        for text in tricky_strings:
            for style in (double_style, single_style):
                with self.subTest(text=text, quote=style.quote):
                    rendered = self.sir.format_literal(text, style=style)
                    self.assertTrue(rendered.startswith(style.quote))
                    self.assertTrue(rendered.endswith(style.quote))
                    self.assertEqual(ast.literal_eval(rendered), text)

        with self.assertRaises(ValueError):
            self.sir.format_literal(object())
        with self.assertRaises(ValueError):
            self.sir.format_literal(None, allow_none=False)


class StatementIRAndRendererTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sir = _import_script_builder_submodule("statement_ir")
        self.render = _import_script_builder_submodule("render")

    def test_style_hints_validation(self) -> None:
        with self.assertRaises(ValueError):
            self.sir.StyleHints(quote="`")  # type: ignore[arg-type]
        with self.assertRaises(ValueError):
            self.sir.StyleHints(newline="\r")  # type: ignore[arg-type]
        with self.assertRaises(ValueError):
            self.sir.StyleHints(indent="")
        with self.assertRaises(ValueError):
            self.sir.StyleHints(fm_alias="not-valid")
        with self.assertRaises(ValueError):
            self.sir.StyleHints(study_var="123invalid")

    def test_render_all_statement_node_kinds_and_ast_parse(self) -> None:
        sir = self.sir
        plan = sir.ScriptPlan(
            surface="study",
            statements=(
                sir.ImportStmt(module="fullmag", use_fm_alias=True),
                sir.ImportStmt(module="math", names=(("pi", None),)),
                sir.CommentBanner(
                    text="Study setup",
                    blank_before=True,
                    meta=sir.StatementMeta(domain="runtime_solver"),
                ),
                sir.AssignStmt(
                    target="study",
                    value=sir.CallStmt(
                        callee="fm.study",
                        args=("spintronics_demo",),
                        meta=sir.StatementMeta(domain="runtime_solver"),
                    ),
                    meta=sir.StatementMeta(domain="runtime_solver"),
                ),
                sir.CallStmt(
                    callee="study.engine",
                    args=("fem",),
                    kwargs=(("device", "gpu"),),
                    meta=sir.StatementMeta(
                        domain="runtime_solver",
                        field_path="study.backend",
                    ),
                ),
                sir.MethodChainStmt(
                    assign_to="body",
                    base=sir.CallStmt(
                        callee="study.geometry",
                        args=(
                            sir.CallStmt(
                                callee="fm.Box",
                                args=(100e-9, 50e-9, 10e-9),
                                multiline=True,
                                meta=sir.StatementMeta(
                                    domain="geometry_materials",
                                    entity_id="mag_1",
                                ),
                            ),
                        ),
                        kwargs=(("name", "permalloy"),),
                        meta=sir.StatementMeta(
                            domain="geometry_materials",
                            entity_id="mag_1",
                        ),
                    ),
                    calls=(
                        sir.CallStmt(
                            callee="translate",
                            args=(0.0, 0.0, 5e-9),
                            meta=sir.StatementMeta(
                                domain="geometry_materials",
                                entity_id="mag_1",
                            ),
                        ),
                    ),
                    meta=sir.StatementMeta(
                        domain="geometry_materials",
                        entity_id="mag_1",
                    ),
                ),
                sir.AssignStmt(
                    target="body.Ms",
                    value=800e3,
                    meta=sir.StatementMeta(
                        domain="geometry_materials",
                        entity_id="mag_1",
                        field_path="material.Ms",
                    ),
                ),
                sir.FuncDefStmt(
                    name="build_helper",
                    params=("scale",),
                    return_annotation="float",
                    body=(
                        sir.AssignStmt(
                            target="mu0",
                            value=4e-7 * math.pi,
                            meta=sir.StatementMeta(domain="antennas_fields"),
                        ),
                    ),
                    return_expr=sir.RawExpr("mu0 * scale"),
                    meta=sir.StatementMeta(domain="antennas_fields"),
                ),
            ),
            trailers=(
                sir.MetadataTrailer(
                    key="hidden_scene_object_ids",
                    value=["aux_1"],
                ),
            ),
        )

        rendered_first = self.render.render_script_plan(plan)
        rendered_second = self.render.render_script_plan(plan)
        self.assertEqual(rendered_first, rendered_second)
        ast.parse(rendered_first)
        self.assertIn("import fullmag as fm\n", rendered_first)
        self.assertIn("from math import pi\n", rendered_first)
        self.assertIn("# Study setup\n", rendered_first)
        self.assertIn('study = fm.study("spintronics_demo")\n', rendered_first)
        self.assertIn('study.engine("fem", device="gpu")\n', rendered_first)
        self.assertIn("body.Ms = 800000.0\n", rendered_first)
        self.assertIn("def build_helper(scale) -> float:\n", rendered_first)
        self.assertIn("    return mu0 * scale\n", rendered_first)
        self.assertIn(
            'fm.runtime_metadata("hidden_scene_object_ids", ["aux_1"])\n',
            rendered_first,
        )

    def test_style_hints_adaptation_quotes_indent_crlf_aliases_and_trailing_comma(self) -> None:
        sir = self.sir
        plan = sir.ScriptPlan(
            surface="study",
            statements=(
                sir.ImportStmt(module="fullmag", use_fm_alias=True),
                sir.AssignStmt(
                    target="study",
                    value=sir.CallStmt(
                        callee="fm.study",
                        args=("demo",),
                        meta=sir.StatementMeta(domain="runtime_solver"),
                    ),
                    meta=sir.StatementMeta(domain="runtime_solver"),
                ),
                sir.CallStmt(
                    callee="study.engine",
                    args=("fdm",),
                    kwargs=(("device", "cpu"),),
                    multiline=True,
                    meta=sir.StatementMeta(domain="runtime_solver"),
                ),
                sir.FuncDefStmt(
                    name="build",
                    return_annotation="fm.Problem",
                    body=(
                        sir.CallStmt(
                            callee="study.stages.relax",
                            kwargs=(("label", "eq"),),
                            meta=sir.StatementMeta(domain="stages", stage_id="relax_1"),
                        ),
                    ),
                    return_expr=sir.CallStmt(
                        callee="fm.Problem",
                        kwargs=(("name", "demo"),),
                        meta=sir.StatementMeta(domain="runtime_solver"),
                    ),
                    meta=sir.StatementMeta(domain="runtime_solver", surface="build_fn"),
                ),
            ),
            trailers=(
                sir.MetadataTrailer(
                    key="study_pipeline",
                    value={"version": "study_pipeline.v1"},
                ),
            ),
        )

        custom_style = sir.StyleHints(
            indent="  ",
            quote="'",
            newline="\r\n",
            trailing_comma=False,
            fm_alias="fmag",
            study_var="s",
        )
        rendered = self.render.render_script_plan(plan, style=custom_style)
        ast.parse(rendered)
        self.assertIn("\r\n", rendered)
        self.assertNotIn("\n", rendered.replace("\r\n", ""))
        self.assertIn("import fullmag as fmag\r\n", rendered)
        self.assertIn("s = fmag.study('demo')\r\n", rendered)
        self.assertIn("s.engine(\r\n  'fdm',\r\n  device='cpu'\r\n)\r\n", rendered)
        self.assertIn("def build() -> fmag.Problem:\r\n", rendered)
        self.assertIn("  s.stages.relax(label='eq')\r\n", rendered)
        self.assertIn("  return fmag.Problem(name='demo')\r\n", rendered)
        self.assertIn(
            "fmag.runtime_metadata('study_pipeline', {'version': 'study_pipeline.v1'})\r\n",
            rendered,
        )

        # Flat surface with study_var=None and fm_alias="fullmag"
        flat_style = sir.StyleHints(
            indent="    ",
            quote='"',
            newline="\n",
            trailing_comma=True,
            fm_alias="fullmag",
            study_var=None,
        )
        flat_plan = sir.ScriptPlan(
            surface="flat",
            statements=(
                sir.ImportStmt(module="fullmag", use_fm_alias=True),
                sir.CallStmt(
                    callee="study.engine",
                    args=("fdm",),
                    multiline=True,
                    meta=sir.StatementMeta(domain="runtime_solver", surface="flat"),
                ),
            ),
        )
        flat_rendered = self.render.render_script_plan(flat_plan, style=flat_style)
        ast.parse(flat_rendered)
        self.assertIn("import fullmag\n", flat_rendered)
        self.assertIn('fullmag.engine(\n    "fdm",\n)\n', flat_rendered)

    def test_empty_func_def_emits_pass_and_parses(self) -> None:
        sir = self.sir
        fn = sir.FuncDefStmt(
            name="placeholder",
            meta=sir.StatementMeta(domain="runtime_solver"),
        )
        rendered = self.render.render_script_plan(sir.ScriptPlan(statements=(fn,)))
        ast.parse(rendered)
        self.assertEqual(rendered, "def placeholder():\n    pass\n")

    def test_multiline_method_chain_and_func_def_edge_cases(self) -> None:
        sir = self.sir
        chain = sir.MethodChainStmt(
            assign_to="body",
            base=sir.CallStmt(
                callee="fm.Box",
                args=(100e-9, 50e-9, 10e-9),
                meta=sir.StatementMeta(domain="geometry_materials"),
            ),
            calls=(
                sir.CallStmt(
                    callee="translate",
                    args=(1e-9, 2e-9, 3e-9),
                    meta=sir.StatementMeta(domain="geometry_materials"),
                ),
                sir.CallStmt(
                    callee="rotate_z",
                    kwargs={"angle_deg": 45.0},  # type: ignore[arg-type]
                    meta=sir.StatementMeta(domain="geometry_materials"),
                ),
            ),
            multiline=True,
            comment="positioned bar",
            meta=sir.StatementMeta(domain="geometry_materials"),
        )
        explicit_none_fn = sir.FuncDefStmt(
            name="noop",
            decorators=("fm.mask",),
            return_expr=None,
            meta=sir.StatementMeta(domain="antennas_fields"),
        )
        multiline_return_fn = sir.FuncDefStmt(
            name="build",
            return_annotation="fm.Problem",
            return_expr=sir.CallStmt(
                callee="fm.Problem",
                kwargs=(("name", "multi"), ("backend", "fem")),
                multiline=True,
                meta=sir.StatementMeta(domain="runtime_solver"),
            ),
            meta=sir.StatementMeta(domain="runtime_solver", surface="build_fn"),
        )
        rendered = self.render.render_script_plan(
            sir.ScriptPlan(statements=(chain, explicit_none_fn, multiline_return_fn))
        )
        ast.parse(rendered)
        self.assertIn("body = (\n    fm.Box(", rendered)
        self.assertIn("    .translate(1e-09, 2e-09, 3e-09)\n", rendered)
        self.assertIn("    .rotate_z(angle_deg=45.0)\n", rendered)
        self.assertIn(")  # positioned bar\n", rendered)
        self.assertIn("@fm.mask\ndef noop():\n    return None\n", rendered)
        self.assertIn(
            'def build() -> fm.Problem:\n    return fm.Problem(\n        name="multi",\n        backend="fem",\n    )\n',
            rendered,
        )

    def test_compact_vs_roundtrip_literal_parity(self) -> None:
        sir = self.sir
        self.assertEqual(sir.format_literal(5, float_mode="compact"), "5")
        self.assertEqual(sir.format_literal(1.0, float_mode="compact"), "1")
        self.assertEqual(sir.format_literal(800e3, float_mode="compact"), "800000")
        self.assertEqual(sir.format_literal(1e-12, float_mode="compact"), "1e-12")
        self.assertEqual(sir.format_literal((1,), float_mode="compact"), "(1,)")
        self.assertEqual(sir.format_literal(5, float_mode="roundtrip"), "5")
        self.assertEqual(
            sir.format_literal(4e-7 * math.pi, float_mode="roundtrip"),
            repr(4e-7 * math.pi),
        )

    def test_render_domain_fragment_registry_and_validation(self) -> None:
        sir = self.sir
        with self.assertRaises(ValueError):
            self.render.render_domain_fragment("nonexistent_domain", {})
        with self.assertRaises(ValueError):
            self.render.render_domain_fragment(
                "runtime_solver", {}, surface="invalid"  # type: ignore[arg-type]
            )

        def _dummy_emitter(payload, surface):
            return [
                sir.AssignStmt(
                    target="mag.Ms",
                    value=payload["Ms"],
                    meta=sir.StatementMeta(
                        domain="_test_dummy",
                        entity_id=str(payload["id"]),
                        field_path="material.Ms",
                        surface=surface,
                    ),
                )
            ]

        self.render.register_domain_emitter("_test_dummy", _dummy_emitter)
        try:
            code = self.render.render_domain_fragment(
                "_test_dummy",
                {"id": "mag_1", "Ms": 800e3},
                surface="study",
                style=sir.StyleHints(quote="'"),
            )
            ast.parse(code)
            self.assertEqual(code, "mag.Ms = 800000.0\n")
        finally:
            self.render.DOMAIN_EMITTERS.pop("_test_dummy", None)

    def test_legacy_formatters_delegate_to_statement_ir(self) -> None:
        legacy_path = SCRIPT_BUILDER_DIR / "_legacy.py"
        self.assertFalse(
            legacy_path.exists(),
            "_legacy.py has been deleted in Plan B Task 6; all formatters live in statement_ir",
        )


def _import_runtime_helper():
    """Import ``fullmag.runtime.helper`` cleanly in both Docker DEV and stdlib-only host runs."""
    if str(PACKAGE_SRC) not in sys.path:
        sys.path.insert(0, str(PACKAGE_SRC))
    try:
        import numpy  # noqa: F401

        return importlib.import_module("fullmag.runtime.helper")
    except ModuleNotFoundError:
        pass

    import enum

    for pkg_name, pkg_path in (
        ("fullmag", PACKAGE_SRC / "fullmag"),
        ("fullmag.init", PACKAGE_SRC / "fullmag" / "init"),
        ("fullmag.model", PACKAGE_SRC / "fullmag" / "model"),
        ("fullmag.runtime", PACKAGE_SRC / "fullmag" / "runtime"),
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

    class _BackendTarget(enum.Enum):
        AUTO = "auto"
        FDM = "fdm"
        FEM = "fem"

    class _ExecutionMode(enum.Enum):
        STRICT = "strict"
        RELAXED = "relaxed"

    class _ExecutionPrecision(enum.Enum):
        DOUBLE = "double"
        SINGLE = "single"

    class _IncompletePhysicsError(Exception):
        pass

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

    model_pkg = sys.modules["fullmag.model"]
    for attr_name, attr_val in (
        ("BackendTarget", _BackendTarget),
        ("ExecutionMode", _ExecutionMode),
        ("ExecutionPrecision", _ExecutionPrecision),
    ):
        if attr_name not in model_pkg.__dict__:
            setattr(model_pkg, attr_name, attr_val)

    _ensure_stub_module("fullmag._progress", {"emit_progress": lambda *_a, **_kw: None})
    _ensure_stub_module(
        "fullmag.model.canonical",
        {"canonical_json_sha256": lambda *_a, **_kw: "0" * 64},
    )
    _ensure_stub_module(
        "fullmag.model._incomplete",
        {"IncompletePhysicsError": _IncompletePhysicsError},
    )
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
        {"build_domain_frame": lambda *_a, **_kw: {}, "geometry_bounds": lambda *_a, **_kw: None},
    )
    _ensure_stub_module(
        "fullmag.model.dynamics",
        {"DEFAULT_GAMMA": 2.212761569e5, **_dummy_classes("AdaptiveTimestep")},
    )
    _ensure_stub_module("fullmag.model.eigen", {"serialize_k_sampling": lambda val: val})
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
    _ensure_stub_module("fullmag.model.geometry", {})
    _ensure_stub_module("fullmag.model.output_storage", _dummy_classes("OutputStorage"))
    _ensure_stub_module("fullmag.model.outputs", _dummy_classes("Snapshot"))
    _ensure_stub_module("fullmag.model.problem", {"FdmPbc": _FdmPbc, **_dummy_classes("Problem")})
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
    _ensure_stub_module(
        "fullmag.runtime.accepted_source_capture",
        {"read_material_catalog_stdin": lambda: None},
    )
    _ensure_stub_module(
        "fullmag.runtime.loader",
        {
            "load_problem_from_script": lambda *_a, **_kw: None,
            **_dummy_classes("LoadedProblem", "LoadedStage"),
        },
    )
    _ensure_stub_module(
        "fullmag.runtime.scene_document",
        {
            "build_builder_from_scene_document": lambda *_a, **_kw: {},
            "build_scene_document_from_builder": lambda *_a, **_kw: {},
            "builder_overrides_from_scene_document": lambda *_a, **_kw: {},
        },
    )
    _ensure_stub_module(
        "fullmag.runtime.scene_document_ir",
        {
            "scene_document_to_execution_config": lambda *_a, **_kw: {},
            "scene_document_to_problem_ir": lambda *_a, **_kw: {},
        },
    )
    _ensure_stub_module(
        "fullmag.runtime.run_config_export",
        {
            "RunConfigExportOptions": type("RunConfigExportOptions", (), {}),
            "_change_device_action_device": lambda *_a, **_kw: None,
            "_compact_stage_ir": lambda *_a, **_kw: {},
            "_geometry_assets_semantically_equal": lambda *_a, **_kw: True,
            "_prepare_run_config_geometry_assets": lambda *_a, **_kw: {},
            "_requires_analytic_fdm_transport_grid": lambda *_a, **_kw: False,
            "export_run_config": lambda *_a, **_kw: {},
        },
    )

    for stale_pkg in (
        "fullmag.runtime.script_builder.domains",
        "fullmag.runtime.script_builder.extractors",
        "fullmag.runtime.script_builder",
    ):
        existing = sys.modules.get(stale_pkg)
        if existing is not None and getattr(existing, "__file__", None) is None:
            sys.modules.pop(stale_pkg, None)

    return importlib.import_module("fullmag.runtime.helper")


class RenderDomainFragmentCliTests(unittest.TestCase):
    """CLI tests for `helper.py render-domain-fragment` (Plan B Task 7)."""

    def setUp(self) -> None:
        self.helper = _import_runtime_helper()
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp_dir = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _write_json(self, name: str, data: object) -> Path:
        path = self.tmp_dir / name
        path.write_text(json.dumps(data), encoding="utf-8")
        return path

    def _run_cli(self, argv: list[str], *, stdin_text: str | None = None) -> tuple[int, str]:
        stdout = io.StringIO()
        if stdin_text is not None:
            stdin = io.StringIO(stdin_text)
            orig_stdin = sys.stdin
            sys.stdin = stdin
            try:
                with contextlib.redirect_stdout(stdout):
                    exit_code = self.helper.main(argv)
            finally:
                sys.stdin = orig_stdin
        else:
            with contextlib.redirect_stdout(stdout):
                exit_code = self.helper.main(argv)
        return exit_code, stdout.getvalue()

    def _domain_payloads(self) -> dict[str, dict[str, object]]:
        return {
            "runtime_solver": {
                "name": "cli_all_nine_study",
                "backend": "fdm",
                "requested_device": "cpu",
                "requested_precision": "double",
                "external_field": [0.0, 0.0, 0.05],
                "solver": {"integrator": "rk45", "max_err": 1e-6},
            },
            "geometry_materials": {
                "objects": [
                    {
                        "id": "mag_1",
                        "name": "permalloy",
                        "role": "magnet",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [100e-9, 50e-9, 10e-9]},
                        },
                        "material": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
                    }
                ]
            },
            "couplings_boundaries": {
                "magnet_vars": {"permalloy": "permalloy"},
                "object_ids": {"permalloy": "mag_1"},
                "region_vars": {"mag_1::core": "permalloy_core", "mag_1::shell": "permalloy_shell"},
                "couplings": [
                    {
                        "kind": "exchange",
                        "coupling_id": "core_shell",
                        "source": {"kind": "region", "object": "permalloy", "region_id": "core"},
                        "target": {"kind": "region", "object": "permalloy", "region_id": "shell"},
                        "A_inter_j_per_m": 1e-11,
                    }
                ],
            },
            "mechanics": {
                "vars_by_object_id": {"mag_1": "permalloy"},
                "elasticity_modules": [
                    {
                        "object_id": "mag_1",
                        "density_kg_m3": 7870.0,
                        "stiffness": {
                            "symmetry": "cubic",
                            "c11_pa": 2.3e11,
                            "c12_pa": 1.3e11,
                            "c44_pa": 1.1e11,
                        },
                    }
                ],
                "mechanical_bcs": [{"kind": "clamped", "surface": "mag_1:bottom"}],
            },
            "transport_spin": {
                "oersted_fields": [
                    {
                        "kind": "oersted_cylinder",
                        "id": "oe_1",
                        "current": 0.02,
                        "radius": 20e-9,
                        "center": [0.0, 0.0, 30e-9],
                        "axis": [1.0, 0.0, 0.0],
                    }
                ]
            },
            "antennas_fields": {
                "field_drives": [
                    {
                        "id": "fdrive_1",
                        "name": "Local RF",
                        "target": {"kind": "object", "object_id": "mag_1"},
                        "amplitude_B_T": 1e-3,
                        "direction": [0.0, 1.0, 0.0],
                        "spatial_profile": {"kind": "uniform"},
                        "waveform": {"kind": "sinc_pulse", "cutoff_hz": 20e9, "t0": 0.5e-9},
                        "time_origin": "stage_local",
                        "activation": {"kind": "all_time_evolution"},
                    }
                ]
            },
            "mesh_workflow": {
                "backend": "fem",
                "global_mesh": {"maximum_element_size": 5e-9, "order": 1, "build_requested": True},
            },
            "outputs_monitors": {
                "region_vars": {"mag_1::edge": "permalloy_edge"},
                "save_outputs": [{"kind": "field", "name": "m", "every_seconds": 1e-11}],
                "magnetization_constraints": [
                    {
                        "kind": "frozen_spins",
                        "id": "freeze_edge",
                        "name": "Pinned Edge",
                        "selector": {"kind": "in_region", "object_id": "mag_1", "region_id": "edge"},
                        "stage_ids": ["dyn"],
                    }
                ],
            },
            "stages": {
                "stages": [
                    {
                        "kind": "relax",
                        "stage_id": "eq",
                        "algorithm": "llg_overdamped",
                        "max_steps": 500,
                    },
                    {
                        "kind": "run",
                        "stage_id": "dyn",
                        "until_seconds": 1e-10,
                    },
                ]
            },
        }

    def test_render_domain_fragment_cli_five_domains_and_surfaces(self) -> None:
        payloads = self._domain_payloads()
        expected_tokens = {
            "runtime_solver": 'study = fm.study("cli_all_nine_study")',
            "geometry_materials": "study.geometry(",
            "couplings_boundaries": "study.couplings.exchange(permalloy_core, permalloy_shell,",
            "mechanics": "permalloy.elasticity = fm.Elasticity(",
            "transport_spin": "study.oersted(fm.OerstedCylinder(",
            "antennas_fields": "study.field_drives.add(",
            "mesh_workflow": "study.objects.mesh.defaults(",
            "outputs_monitors": "permalloy_edge.freeze_spins(",
            "stages": "study.stages.add_relax(",
        }
        self.assertEqual(len(payloads), 9)
        self.assertEqual(set(payloads.keys()), set(expected_tokens.keys()))
        for domain, payload in payloads.items():
            with self.subTest(domain=domain, surface="study"):
                pfile = self._write_json(f"{domain}.json", payload)
                rc, out = self._run_cli(
                    [
                        "render-domain-fragment",
                        "--domain",
                        domain,
                        "--payload-json",
                        str(pfile),
                        "--surface",
                        "study",
                    ]
                )
                self.assertEqual(rc, 0, out)
                parsed = json.loads(out)
                self.assertEqual(set(parsed.keys()), {"domain", "surface", "code", "statements"})
                self.assertEqual(parsed["domain"], domain)
                self.assertEqual(parsed["surface"], "study")
                self.assertIn(expected_tokens[domain], parsed["code"])
                ast.parse(parsed["code"])
                self.assertIsInstance(parsed["statements"], list)
                self.assertGreater(len(parsed["statements"]), 0)
                for stmt in parsed["statements"]:
                    self.assertEqual(set(stmt.keys()), {"kind", "code", "meta"})
                    self.assertEqual(
                        set(stmt["meta"].keys()),
                        {"domain", "entity_id", "stage_id", "field_path", "surface"},
                    )
                    self.assertEqual(stmt["meta"]["surface"], "study")

        # Also verify flat and build_fn surfaces + stdin payload ('-')
        for surface, expected in (
            ("flat", "fm.oersted(fm.OerstedCylinder("),
            ("build_fn", "study.oersted(fm.OerstedCylinder("),
        ):
            with self.subTest(domain="transport_spin", surface=surface):
                rc, out = self._run_cli(
                    [
                        "render-domain-fragment",
                        "--domain",
                        "transport_spin",
                        "--payload-json",
                        "-",
                        "--surface",
                        surface,
                    ],
                    stdin_text=json.dumps(payloads["transport_spin"]),
                )
                self.assertEqual(rc, 0, out)
                parsed = json.loads(out)
                self.assertEqual(parsed["surface"], surface)
                self.assertIn(expected, parsed["code"])
                ast.parse(parsed["code"])

    def test_render_domain_fragment_cli_style_json_python_and_rust_detected_style(self) -> None:
        pfile = self._write_json("geom.json", self._domain_payloads()["geometry_materials"])
        py_style_file = self._write_json(
            "py_style.json",
            {
                "indent": "  ",
                "quote": "'",
                "newline": "\r\n",
                "trailing_comma": False,
                "fm_alias": "fullmag",
                "study_var": "sim",
            },
        )
        rust_style_file = self._write_json(
            "rust_style.json",
            {
                "line_ending": "crlf",
                "quote_style": "single",
                "indent_width": 2,
                "uses_tabs": False,
                "trailing_comma": False,
                "fm_alias": "fullmag",
                "study_var": "sim",
                "has_bom": False,
            },
        )

        rc_py, out_py = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "geometry_materials",
                "--payload-json",
                str(pfile),
                "--surface",
                "study",
                "--style-json",
                str(py_style_file),
            ]
        )
        rc_rs, out_rs = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "geometry_materials",
                "--payload-json",
                str(pfile),
                "--surface",
                "study",
                "--style-json",
                str(rust_style_file),
            ]
        )
        self.assertEqual(rc_py, 0, out_py)
        self.assertEqual(rc_rs, 0, out_rs)
        res_py = json.loads(out_py)
        res_rs = json.loads(out_rs)
        self.assertEqual(res_py, res_rs)
        self.assertIn("sim.geometry(", res_rs["code"])
        self.assertIn("fullmag.Box(", res_rs["code"])
        self.assertIn("name='permalloy'", res_rs["code"])
        self.assertIn("\r\n", res_rs["code"])
        ast.parse(res_rs["code"])

        # Rust DetectedStyle with uses_tabs=True, omitted study_var, and string containing "fm." stays lossless
        tricky_geom = self._write_json(
            "tricky_geom.json",
            {
                "objects": [
                    {
                        "id": "mag_tricky",
                        "name": "fm.literal_name",
                        "role": "magnet",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": {"size": [10e-9, 10e-9, 5e-9]},
                        },
                    }
                ]
            },
        )
        rust_tabs_style = self._write_json(
            "rust_tabs.json",
            {
                "line_ending": "lf",
                "quote_style": "double",
                "indent_width": 4,
                "uses_tabs": True,
                "trailing_comma": True,
                "fm_alias": "fullmag",
                "has_bom": True,
            },
        )
        rc_t, out_t = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "geometry_materials",
                "--payload-json",
                str(tricky_geom),
                "--surface",
                "build_fn",
                "--style-json",
                str(rust_tabs_style),
            ]
        )
        self.assertEqual(rc_t, 0, out_t)
        res_t = json.loads(out_t)
        self.assertIn("study.geometry(fullmag.Box(", res_t["code"])
        self.assertIn('name="fm.literal_name"', res_t["code"])
        self.assertEqual(res_t["statements"][0]["meta"]["surface"], "build_fn")
        ast.parse(res_t["code"])

        # Mechanics works on build_fn surface (same study.* surface inside def build())
        mech_file = self._write_json("mech.json", self._domain_payloads()["mechanics"])
        rc_m, out_m = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "mechanics",
                "--payload-json",
                str(mech_file),
                "--surface",
                "build_fn",
            ]
        )
        self.assertEqual(rc_m, 0, out_m)
        res_m = json.loads(out_m)
        self.assertIn("permalloy.elasticity = fm.Elasticity(", res_m["code"])
        self.assertEqual(res_m["statements"][0]["meta"]["surface"], "build_fn")
        ast.parse(res_m["code"])

    def test_render_domain_fragment_cli_error_handling(self) -> None:
        valid_file = self._write_json("ok.json", self._domain_payloads()["stages"])

        # 1. Invalid domain -> exit 3 with structured rejection JSON
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "nonexistent_domain",
                "--payload-json",
                str(valid_file),
            ]
        )
        self.assertEqual(rc, 3)
        err = json.loads(out)
        self.assertEqual(err["schema"], "fullmag.domain-fragment-rejection.v1")
        self.assertIn("nonexistent_domain", err["message"])

        # 2. Malformed JSON payload -> exit 3
        bad_json = self.tmp_dir / "bad.json"
        bad_json.write_text("{not-json", encoding="utf-8")
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "stages",
                "--payload-json",
                str(bad_json),
            ]
        )
        self.assertEqual(rc, 3)
        self.assertEqual(json.loads(out)["schema"], "fullmag.domain-fragment-rejection.v1")

        # 3. Non-object JSON payload -> exit 3
        list_json = self._write_json("list.json", [1, 2, 3])
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "stages",
                "--payload-json",
                str(list_json),
            ]
        )
        self.assertEqual(rc, 3)
        self.assertEqual(json.loads(out)["schema"], "fullmag.domain-fragment-rejection.v1")

        # 4. Invalid style JSON -> exit 3
        bad_style = self._write_json("bad_style.json", {"quote_style": "backtick"})
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "stages",
                "--payload-json",
                str(valid_file),
                "--style-json",
                str(bad_style),
            ]
        )
        self.assertEqual(rc, 3)
        self.assertEqual(json.loads(out)["schema"], "fullmag.domain-fragment-rejection.v1")

        # 5. Both --payload-json - and --style-json - rejected cleanly (exit 3)
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "stages",
                "--payload-json",
                "-",
                "--style-json",
                "-",
            ],
            stdin_text="{}",
        )
        self.assertEqual(rc, 3)
        self.assertEqual(json.loads(out)["schema"], "fullmag.domain-fragment-rejection.v1")

        # 6. Invalid --surface rejected by argparse (exit 2)
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit) as cm:
            self._run_cli(
                [
                    "render-domain-fragment",
                    "--domain",
                    "stages",
                    "--payload-json",
                    str(valid_file),
                    "--surface",
                    "bogus",
                ]
            )
        self.assertEqual(cm.exception.code, 2)

    def test_adapt_raw_expr_maps_study_prefix_to_fm_alias_when_study_var_is_none(self) -> None:
        render_mod = importlib.import_module("fullmag.runtime.script_builder.render")
        stmt_mod = importlib.import_module("fullmag.runtime.script_builder.statement_ir")
        self.assertEqual(
            render_mod._adapt_raw_expr(
                "study.b_ext(0, 0, 0.1)",
                stmt_mod.StyleHints(fm_alias="fm", study_var=None),
            ),
            "fm.b_ext(0, 0, 0.1)",
        )
        self.assertEqual(
            render_mod._adapt_raw_expr(
                "study.b_ext(0, 0, 0.1)",
                stmt_mod.StyleHints(fm_alias="fullmag", study_var=None),
            ),
            "fullmag.b_ext(0, 0, 0.1)",
        )

    def test_audit_6_build_fn_rejects_raw_problem_scripts_and_preserves_study_backed_build_fn(
        self,
    ) -> None:
        render_mod = importlib.import_module("fullmag.runtime.script_builder.render")
        stmt_mod = importlib.import_module("fullmag.runtime.script_builder.statement_ir")
        payload = {"external_field": [0.0, 0.0, 0.05]}

        # 1. study_var=None on build_fn raises ValueError (raw `def build() -> fm.Problem:` has no study var)
        with self.assertRaisesRegex(ValueError, "build_fn_raw_problem_unsupported"):
            render_mod.render_domain_fragment(
                "runtime_solver",
                payload,
                surface="build_fn",
                style=stmt_mod.StyleHints(study_var=None),
            )

        # 2. Explicit build_style="problem_ctor" or "raw_problem" rejected
        for bad_style in ("problem_ctor", "raw_problem"):
            with self.assertRaisesRegex(ValueError, "build_fn_raw_problem_unsupported"):
                render_mod.render_domain_fragment_payload(
                    "runtime_solver",
                    {**payload, "build_style": bad_style},
                    surface="build_fn",
                )

        # 3. CLI render-domain-fragment returns exit code 3 + structured rejection JSON
        payload_file = self._write_json("raw_build_payload.json", payload)
        null_study_style = self._write_json("null_study_style.json", {"study_var": None})
        rc, out = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "runtime_solver",
                "--payload-json",
                str(payload_file),
                "--surface",
                "build_fn",
                "--style-json",
                str(null_study_style),
            ]
        )
        self.assertEqual(rc, 3)
        rej = json.loads(out)
        self.assertEqual(rej["schema"], "fullmag.domain-fragment-rejection.v1")
        self.assertIn("build_fn_raw_problem_unsupported", rej["message"])

        # 4. Study-backed build_fn (explicit study_var="sim" + build_style="study") still succeeds
        ok_style = self._write_json("sim_study_style.json", {"study_var": "sim"})
        ok_payload = self._write_json(
            "study_build_payload.json", {**payload, "build_style": "study"}
        )
        rc_ok, out_ok = self._run_cli(
            [
                "render-domain-fragment",
                "--domain",
                "runtime_solver",
                "--payload-json",
                str(ok_payload),
                "--surface",
                "build_fn",
                "--style-json",
                str(ok_style),
            ]
        )
        self.assertEqual(rc_ok, 0)
        parsed_ok = json.loads(out_ok)
        self.assertIn("sim.b_ext(0.0, 0.0, 0.05)", parsed_ok["code"])

    def test_audit_8_json_safe_region_vars_over_cli_and_all_encodings(self) -> None:
        base_stage = {
            "kind": "run",
            "stage_id": "reinit_run",
            "until_seconds": 1e-12,
            "magnetization_assignments": {
                "assignments": [
                    {
                        "object_id": "film",
                        "region_id": "film:core",
                        "initializer": {"kind": "uniform", "value": [0.0, 0.0, 1.0]},
                    }
                ]
            },
        }
        encodings: list[tuple[str, object]] = [
            ("double_colon_key", {"film::film:core": "film_core"}),
            ("single_colon_key", {"film:core": "film_core"}),
            (
                "list_of_dicts",
                [{"object_id": "film", "region_id": "film:core", "var": "film_core"}],
            ),
            ("list_of_triples", [["film", "film:core", "film_core"]]),
        ]
        for label, rv_value in encodings:
            with self.subTest(encoding=label):
                payload_file = self._write_json(
                    f"stages_rv_{label}.json",
                    {
                        "magnet_vars_by_id": {"film": "film"},
                        "region_vars": rv_value,
                        "stages": [base_stage],
                    },
                )
                rc, out = self._run_cli(
                    [
                        "render-domain-fragment",
                        "--domain",
                        "stages",
                        "--payload-json",
                        str(payload_file),
                        "--surface",
                        "study",
                    ]
                )
                self.assertEqual(rc, 0, f"failed for {label}: {out}")
                parsed = json.loads(out)
                self.assertIn(
                    "film_core.texture = fm.init.UniformMagnetization([0, 0, 1])",
                    parsed["code"],
                )
                ast.parse(parsed["code"])


if __name__ == "__main__":
    unittest.main()
