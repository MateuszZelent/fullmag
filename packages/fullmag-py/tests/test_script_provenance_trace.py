"""Unit, contract, and runtime tests for dual call-site provenance (Plan C Task 2)."""

from __future__ import annotations

import contextlib
import gc
import importlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
import types
import unittest
import weakref

_TESTS_DIR = Path(__file__).resolve().parent
_SRC_DIR = _TESTS_DIR.parent / "src"
if str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

try:
    import numpy as _numpy  # noqa: F401
    _HAS_NUMPY = True
except ModuleNotFoundError:
    _HAS_NUMPY = False


def _load_stdlib_module(fqname: str, rel_path: Path):
    """Load pure-stdlib fullmag modules on host Python without requiring numpy."""
    if _HAS_NUMPY:
        return importlib.import_module(fqname)
    for pkg_name, pkg_path in (
        ("fullmag", _SRC_DIR / "fullmag"),
        ("fullmag.live", _SRC_DIR / "fullmag" / "live"),
        ("fullmag.runtime", _SRC_DIR / "fullmag" / "runtime"),
    ):
        existing = sys.modules.get(pkg_name)
        if existing is None:
            stub = types.ModuleType(pkg_name)
            stub.__path__ = [str(pkg_path)]  # type: ignore[attr-defined]
            sys.modules[pkg_name] = stub
    if fqname in sys.modules:
        return sys.modules[fqname]
    spec = importlib.util.spec_from_file_location(fqname, _SRC_DIR / rel_path)
    if spec is None or spec.loader is None:
        raise ModuleNotFoundError(f"No module named {fqname!r}", name=fqname)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[fqname] = mod
    try:
        spec.loader.exec_module(mod)
    except Exception:
        sys.modules.pop(fqname, None)
        raise
    return mod


class ProvenanceStdlibUnitTests(unittest.TestCase):
    """Pure-stdlib TDD tests for ProvenanceRecorder, _hooks integration, and Rust wire contract."""

    def _mods(self):
        hooks = _load_stdlib_module("fullmag.live._hooks", Path("fullmag/live/_hooks.py"))
        prov = _load_stdlib_module("fullmag.runtime.provenance", Path("fullmag/runtime/provenance.py"))
        return hooks, prov

    def _exec_script(self, tmp_dir: Path, filename: str, source: str, env: dict[str, object]):
        script_path = tmp_dir / filename
        script_path.write_text(source, encoding="utf-8")
        code = compile(source, str(script_path), "exec", dont_inherit=True)
        ns = dict(env)
        ns["__file__"] = str(script_path)
        ns["__name__"] = "__main__"
        exec(code, ns)
        return script_path, ns

    def test_multiline_chain_reports_exact_f_lineno_and_translate_callee(self) -> None:
        hooks, prov = self._mods()

        class _FakeGeom:
            def __init__(self, kind: str, children=(), offset=None) -> None:
                self.kind = kind
                self.children = children
                self.offset = offset

            def __sub__(self, other):
                return _FakeDifference(base=self, tool=other)

            @prov.provenance_traced_method(field_path="geometry.translate")
            def translate(self, offset):
                return _FakeTranslate(geometry=self, offset=offset)

        class _FakeCylinder(_FakeGeom):
            @prov.provenance_traced_init(callee_name="Cylinder", field_path="geometry")
            def __init__(self, radius: float, height: float) -> None:
                super().__init__("Cylinder")
                self.radius = radius
                self.height = height

        class _FakeDifference(_FakeGeom):
            @prov.provenance_traced_init(callee_name="Difference", field_path="geometry")
            def __init__(self, base, tool) -> None:
                super().__init__("Difference")
                self.base = base
                self.tool = tool

        class _FakeTranslate(_FakeGeom):
            @prov.provenance_traced_init(callee_name="Translate", field_path="geometry.translate")
            def __init__(self, geometry, offset) -> None:
                super().__init__("Translate", offset=offset)
                self.geometry = geometry

        class _FakeHandle:
            def __init__(self, object_id: str) -> None:
                self.object_id = object_id
                self._name = object_id

        class _FakeStudy:
            def geometry(self, shape, *, name: str):
                return _FakeHandle(name)

        hooks.install_handle_hooks((_FakeStudy,))

        source = (
            "ring = study.geometry(\n"
            "    (\n"
            "        Cylinder(radius=150e-9, height=20e-9)\n"
            "        - Cylinder(radius=80e-9, height=20e-9)\n"
            "    ).translate((0.0, 0.0, 10e-9)),\n"
            "    name='ring',\n"
            ")\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-chain-") as tmp:
            script_path = Path(tmp) / "ring_chain.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(
                    Path(tmp),
                    "ring_chain.py",
                    source,
                    {"study": _FakeStudy(), "Cylinder": _FakeCylinder},
                )

        translate_recs = [r for r in rec.records if r.callee_name == "translate"]
        self.assertEqual(len(translate_recs), 1, rec.records)
        trec = translate_recs[0]
        # Line 5 is `).translate((0.0, 0.0, 10e-9)),` -> call.func.end_lineno == 5
        self.assertEqual(trec.f_lineno, 5)
        self.assertEqual(trec.entity_id, "ring")
        self.assertEqual(trec.field_path, "geometry.translate")
        self.assertEqual(trec.stack_class, "direct_module")
        self.assertEqual(trec.evaluated_value, [0.0, 0.0, 10e-9])

        # Child Cylinder nodes also receive entity_id="ring" via bind_geometry_tree
        cyl_recs = [r for r in rec.records if r.callee_name == "Cylinder"]
        self.assertEqual(len(cyl_recs), 2)
        self.assertEqual([r.f_lineno for r in cyl_recs], [3, 4])
        self.assertTrue(all(r.entity_id == "ring" for r in cyl_recs))

    def test_bind_geometry_tree_propagates_entity_id_through_child_wrappers(self) -> None:
        hooks, prov = self._mods()

        class _FakeBox:
            @prov.provenance_traced_init(callee_name="Box", field_path="geometry")
            def __init__(self, size) -> None:
                self.size = size

        class _FakeTransform:
            @prov.provenance_traced_init(callee_name="Transform", field_path="geometry.transform")
            def __init__(self, child) -> None:
                self.child = child

        class _FakeSlicePlane:
            @prov.provenance_traced_init(callee_name="SlicePlane", field_path="geometry.slice_plane")
            def __init__(self, child) -> None:
                self.child = child

        class _FakeArray3D:
            @prov.provenance_traced_init(callee_name="Array3D", field_path="geometry.array_3d")
            def __init__(self, child) -> None:
                self.child = child

        class _FakeHandle:
            def __init__(self, object_id: str) -> None:
                self.object_id = object_id
                self._name = object_id

        class _FakeStudy:
            def geometry(self, shape, *, name: str):
                return _FakeHandle(name)

        hooks.install_handle_hooks((_FakeStudy,))

        source = (
            "b = Box((10e-9, 10e-9, 5e-9))\n"
            "t = Transform(b)\n"
            "s = SlicePlane(t)\n"
            "a = Array3D(s)\n"
            "study.geometry(shape=a, name='arrayed_film')\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-child-") as tmp:
            script_path = Path(tmp) / "child_wrappers.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(
                    Path(tmp),
                    "child_wrappers.py",
                    source,
                    {
                        "study": _FakeStudy(),
                        "Box": _FakeBox,
                        "Transform": _FakeTransform,
                        "SlicePlane": _FakeSlicePlane,
                        "Array3D": _FakeArray3D,
                    },
                )

        by_callee = {r.callee_name: r for r in rec.records}
        for callee in ("Box", "Transform", "SlicePlane", "Array3D", "geometry"):
            self.assertIn(callee, by_callee)
            self.assertEqual(
                by_callee[callee].entity_id,
                "arrayed_film",
                f"{callee} did not receive entity_id via .child wrapper propagation",
            )

    def test_semicolon_same_line_distinguished_by_line_ordinal(self) -> None:
        hooks, prov = self._mods()

        class _FakeMagnet:
            def __init__(self, name: str) -> None:
                self._name = name
                self.object_id = name

        hooks.install_handle_hooks((_FakeMagnet,))
        film = _FakeMagnet("film")

        source = "film.Aex = 13e-12 ; film.alpha = 0.01\n"
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-semi-") as tmp:
            script_path = Path(tmp) / "semi.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(Path(tmp), "semi.py", source, {"film": film})

        self.assertEqual(len(rec.records), 2)
        first, second = rec.records
        self.assertEqual(first.f_lineno, 1)
        self.assertEqual(second.f_lineno, 1)
        self.assertEqual(first.callee_name, "__setattr__:Aex")
        self.assertEqual(second.callee_name, "__setattr__:alpha")
        self.assertEqual(first.field_path, "Aex")
        self.assertEqual(second.field_path, "alpha")
        self.assertEqual(first.line_ordinal, 0)
        self.assertEqual(second.line_ordinal, 1)
        self.assertEqual(first.entity_id, "film")
        self.assertEqual(second.entity_id, "film")
        self.assertEqual(first.evaluated_value, 13e-12)
        self.assertEqual(second.evaluated_value, 0.01)

    def test_multistage_scope_separates_base_from_stage_overrides(self) -> None:
        hooks, prov = self._mods()

        class _FakeRelaxStageBuilder:
            def __init__(self, stage_id: str) -> None:
                self._stage_id = stage_id

            def autosave(self, policy):
                return self

        class _FakeStages:
            def add_relax(self, *, stage_id: str):
                active = hooks._provenance_recorder.get()
                if active is not None:
                    active.commit_stage(stage_id)
                return _FakeRelaxStageBuilder(stage_id)

        class _FakeMagnet:
            def __init__(self, name: str) -> None:
                self._name = name
                self.object_id = name

        class _FakeStudy:
            def __init__(self) -> None:
                self.stages = _FakeStages()

            def b_ext(self, bx: float, by: float, bz: float) -> None:
                pass

        hooks.install_handle_hooks((_FakeStudy, _FakeStages, _FakeRelaxStageBuilder, _FakeMagnet))

        source = (
            "film.m = (1, 0, 0)\n"
            "study.b_ext(0.0, 0.0, 0.05)\n"
            "s1 = study.stages.add_relax(stage_id='relax_1')\n"
            "study.b_ext(0.0, 0.0, 0.2)\n"
            "film.m = (0, 1, 0)\n"
            "s2 = study.stages.add_relax(stage_id='relax_2')\n"
            "s2.autosave({'every_steps': 50})\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-stage-") as tmp:
            script_path = Path(tmp) / "multistage.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(
                    Path(tmp),
                    "multistage.py",
                    source,
                    {"study": _FakeStudy(), "film": _FakeMagnet("film")},
                )

        by_line = {r.f_lineno: r for r in rec.records}
        # Pre-stage-1 setup stays in "base"
        self.assertEqual(by_line[1].scope, "base")
        self.assertEqual(by_line[2].scope, "base")
        # Stage 1 declaration itself belongs to stage:relax_1
        self.assertEqual(by_line[3].scope, "stage:relax_1")
        self.assertEqual(by_line[3].entity_id, "relax_1")
        # Reassignments between relax_1 and relax_2 bind retroactively to stage:relax_2!
        self.assertEqual(by_line[4].scope, "stage:relax_2")
        self.assertEqual(by_line[4].callee_name, "b_ext")
        self.assertEqual(by_line[5].scope, "stage:relax_2")
        self.assertEqual(by_line[5].field_path, "m")
        self.assertEqual(by_line[6].scope, "stage:relax_2")
        self.assertEqual(by_line[6].entity_id, "relax_2")
        # Post-declaration stage builder method also carries stage:relax_2
        self.assertEqual(by_line[7].scope, "stage:relax_2")
        self.assertEqual(by_line[7].entity_id, "relax_2")
        self.assertEqual(by_line[7].callee_name, "autosave")

    def test_loop_comprehension_and_helper_stack_classification(self) -> None:
        hooks, prov = self._mods()

        class _FakeMagnet:
            def __init__(self, name: str) -> None:
                self._name = name
                self.object_id = name

        @hooks.synced
        def make_box(x: float):
            return x

        hooks.install_handle_hooks((_FakeMagnet,))
        r1, r2, r3 = _FakeMagnet("r1"), _FakeMagnet("r2"), _FakeMagnet("r3")

        source = (
            "def make_ring(target):\n"
            "    target.Ms = 800e3\n"
            "\n"
            "make_ring(r3)\n"
            "for ring in (r1, r2):\n"
            "    ring.alpha = 0.01\n"
            "boxes = [make_box(v) for v in (10e-9, 20e-9)]\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-stack-") as tmp:
            script_path = Path(tmp) / "stack_kinds.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(
                    Path(tmp),
                    "stack_kinds.py",
                    source,
                    {"r1": r1, "r2": r2, "r3": r3, "make_box": make_box},
                )

        ms_recs = [r for r in rec.records if r.field_path == "Ms"]
        self.assertEqual(len(ms_recs), 1)
        self.assertEqual(ms_recs[0].stack_class, "helper_indirected")
        self.assertEqual(ms_recs[0].f_lineno, 2)
        self.assertEqual(ms_recs[0].entity_id, "r3")
        self.assertEqual([fn for _, _, fn in ms_recs[0].user_stack], ["make_ring", "<module>"])

        alpha_recs = [r for r in rec.records if r.field_path == "alpha"]
        self.assertEqual(len(alpha_recs), 2)
        self.assertTrue(all(r.stack_class == "loop_or_comprehension" for r in alpha_recs))
        self.assertEqual([r.entity_id for r in alpha_recs], ["r1", "r2"])

        comp_recs = [r for r in rec.records if r.callee_name == "make_box"]
        self.assertEqual(len(comp_recs), 2)
        self.assertTrue(all(r.stack_class == "loop_or_comprehension" for r in comp_recs))

    def test_def_build_id_side_table_binds_entities_and_cleans_up_in_finally(self) -> None:
        _, prov = self._mods()

        class _FakeBox:
            @prov.provenance_traced_init(callee_name="Box", field_path="geometry")
            def __init__(self, size) -> None:
                self.size = size

        class _FakeMaterial:
            @prov.provenance_traced_init(callee_name="Material", field_path="material")
            def __init__(self, Ms: float) -> None:
                self.Ms = Ms

        class _FakeFerromagnet:
            @prov.provenance_traced_init(callee_name="Ferromagnet", field_path="object")
            def __init__(self, name: str, geometry, material) -> None:
                self.name = name
                self.object_id = name
                self.geometry = geometry
                self.material = material
                self.m0 = None
                self.object_regions = ()

        class _FakeProblem:
            @prov.provenance_traced_init(callee_name="Problem", field_path="problem")
            def __init__(self, name: str, magnets) -> None:
                self.name = name
                self.magnets = tuple(magnets)
                self.auxiliary_geometries = ()
                self.auxiliary_geometry_object_ids = {}
                self.energy = ()
                self.study = None
                self.discretization = None

        source = (
            "def build():\n"
            "    geom = Box((100e-9, 50e-9, 5e-9))\n"
            "    mat = Material(Ms=800e3)\n"
            "    mag = Ferromagnet(name='film', geometry=geom, material=mat)\n"
            "    return Problem(name='build_test', magnets=[mag])\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-build-") as tmp:
            script_path = Path(tmp) / "build_script.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                _, ns = self._exec_script(
                    Path(tmp),
                    "build_script.py",
                    source,
                    {
                        "Box": _FakeBox,
                        "Material": _FakeMaterial,
                        "Ferromagnet": _FakeFerromagnet,
                        "Problem": _FakeProblem,
                    },
                )
                prob = ns["build"]()  # type: ignore[operator]
                box_ref = weakref.ref(prob.magnets[0].geometry)
                rec.bind_problem_objects(prob)
                self.assertGreater(len(rec._object_refs), 0)

            # After context exit, id(obj) side-table MUST be empty and not retain strong refs
            self.assertEqual(len(rec._object_refs), 0)
            self.assertEqual(len(rec._object_origins), 0)
            del prob, ns
            gc.collect()
            self.assertIsNone(box_ref(), "id(obj) side-table must release object refs in finally")

        by_callee = {r.callee_name: r for r in rec.records}
        self.assertEqual(by_callee["Box"].stack_class, "direct_build")
        self.assertEqual(by_callee["Box"].f_lineno, 2)
        self.assertEqual(by_callee["Box"].entity_id, "film")
        self.assertEqual(by_callee["Material"].stack_class, "direct_build")
        self.assertEqual(by_callee["Material"].f_lineno, 3)
        self.assertEqual(by_callee["Material"].entity_id, "film")
        self.assertEqual(by_callee["Ferromagnet"].entity_id, "film")
        self.assertEqual(by_callee["Problem"].stack_class, "direct_build")

    def test_zero_live_interference_when_recorder_inactive(self) -> None:
        hooks, _ = self._mods()
        self.assertIsNone(hooks._provenance_recorder.get())

        sync_calls: list[str] = []

        class _FakeLiveSession:
            def after_dsl_call(self) -> None:
                sync_calls.append("sync")

        class _FakeHandle:
            def __init__(self) -> None:
                self._name = "h"

            def inner(self) -> None:
                self.Ms = 800e3

            def outer(self) -> None:
                self.inner()

        hooks.install_handle_hooks((_FakeHandle,))
        orig_resolver = hooks._active_session
        hooks.bind_active_session(lambda: _FakeLiveSession())
        try:
            h = _FakeHandle()
            h.outer()
            # Nested DSL calls still emit exactly one live sync transaction
            self.assertEqual(sync_calls, ["sync"])
            h.alpha = 0.02
            self.assertEqual(sync_calls, ["sync", "sync"])
        finally:
            hooks._active_session = orig_resolver

    def test_region_proxy_and_callable_mesh_handle_provenance(self) -> None:
        import dataclasses

        hooks, prov = self._mods()

        class ObjectRegionMaterialProxy:
            def __init__(self, owner) -> None:
                object.__setattr__(self, "_owner", owner)

            def __setattr__(self, name: str, value: object) -> None:
                self._owner.set_material(name, value)

        @dataclasses.dataclass(slots=True)
        class ObjectRegion:
            owner_object: str
            name: str
            region_id: str | None = None
            material: ObjectRegionMaterialProxy = dataclasses.field(init=False, repr=False)

            def __post_init__(self) -> None:
                if self.region_id is None:
                    self.region_id = f"{self.owner_object}:{self.name}"
                self.material = ObjectRegionMaterialProxy(self)

            def set_material(self, param: str, value: object) -> None:
                pass

        class GeometryMeshHandle:
            def __init__(self, owner) -> None:
                self._owner = owner

            def __call__(self, **kwargs):
                return self.configure(**kwargs)

            def configure(self, **kwargs):
                return self

        class _Owner:
            object_id = "film"
            _name = "film"

        hooks.install_handle_hooks((ObjectRegion, ObjectRegionMaterialProxy, GeometryMeshHandle))
        prov.install_provenance_constructor_hooks(((ObjectRegion, "region"),))

        mesh_handle = GeometryMeshHandle(_Owner())
        source = (
            "reg = ObjectRegion('film', 'core')\n"
            "reg.material.Ms = 600e3\n"
            "mesh_h(maximum_element_size=5e-9)\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-reg-") as tmp:
            script_path = Path(tmp) / "reg_mesh.py"
            with prov.capture_provenance(script_path, source_text=source) as rec:
                self._exec_script(
                    Path(tmp),
                    "reg_mesh.py",
                    source,
                    {"ObjectRegion": ObjectRegion, "mesh_h": mesh_handle},
                )

        # Standalone ObjectRegion.__init__ emits ONE constructor record, ZERO __setattr__ noise
        self.assertEqual(len(rec.records), 3, rec.records)
        r_init, r_mat, r_mesh = rec.records
        self.assertEqual((r_init.callee_name, r_init.f_lineno, r_init.entity_id), ("ObjectRegion", 1, "film:core"))
        self.assertEqual((r_mat.callee_name, r_mat.field_path, r_mat.entity_id, r_mat.evaluated_value), ("__setattr__:Ms", "material.Ms", "film:core", 600e3))
        self.assertEqual((r_mesh.callee_name, r_mesh.field_path, r_mesh.entity_id), ("mesh", "mesh", "film"))

    def test_call_site_record_json_matches_rust_runtime_call_site_contract(self) -> None:
        _, prov = self._mods()

        rec = prov.CallSiteRecord(
            scope="stage:relax_2",
            entity_id="film",
            field_path="Aex",
            file="/opt/fullmag/source/demo.py",
            f_lineno=14,
            callee_name="__setattr__:Aex",
            line_ordinal=1,
            stack_class="direct_module",
            user_stack=[("/opt/fullmag/source/demo.py", 14, "<module>")],
            evaluated_value=1.3e-11,
        )
        wire = rec.to_dict()
        # Exact field set of crates/fullmag-script-cst/src/lib.rs::RuntimeCallSite
        allowed_keys = {
            "scope",
            "entity_id",
            "field_path",
            "file",
            "f_lineno",
            "callee_name",
            "line_ordinal",
            "stack_class",
            "user_stack",
            "evaluated_value",
        }
        self.assertTrue(set(wire.keys()) <= allowed_keys)
        self.assertEqual(wire["scope"], "stage:relax_2")
        self.assertEqual(wire["entity_id"], "film")
        self.assertEqual(wire["field_path"], "Aex")
        self.assertEqual(wire["f_lineno"], 14)
        self.assertEqual(wire["callee_name"], "__setattr__:Aex")
        self.assertEqual(wire["line_ordinal"], 1)
        self.assertEqual(wire["stack_class"], "direct_module")
        self.assertEqual(wire["user_stack"], [["/opt/fullmag/source/demo.py", 14, "<module>"]])
        self.assertEqual(wire["evaluated_value"], 1.3e-11)
        # Must round-trip through strict JSON (allow_nan=False)
        encoded = json.dumps(wire, allow_nan=False)
        self.assertEqual(json.loads(encoded), wire)

        # Non-finite floats must not crash JSON serialization
        nan_rec = prov.CallSiteRecord(
            scope="base",
            entity_id=None,
            field_path="x",
            file="demo.py",
            f_lineno=1,
            callee_name="foo",
            line_ordinal=0,
            stack_class="direct_module",
            user_stack=[],
            evaluated_value=float("nan"),
        )
        nan_wire = nan_rec.to_dict()
        self.assertNotIn("evaluated_value", nan_wire)
        json.dumps(nan_wire, allow_nan=False)

    def test_helper_export_scene_document_with_provenance_flag(self) -> None:
        _, prov = self._mods()
        if _HAS_NUMPY:
            helper = importlib.import_module("fullmag.runtime.helper")
        else:
            from test_script_builder_statement_ir import _import_runtime_helper

            helper = _import_runtime_helper()

        captured_flags: list[bool] = []
        captured_excluded: list[tuple[str, ...]] = []
        sample_rec = prov.CallSiteRecord(
            scope="base",
            entity_id="film",
            field_path="Ms",
            file="/tmp/demo.py",
            f_lineno=4,
            callee_name="__setattr__:Ms",
            line_ordinal=0,
            stack_class="direct_module",
            user_stack=[("/tmp/demo.py", 4, "<module>")],
            evaluated_value=800e3,
        )

        class _FakeLoaded:
            def __init__(self, with_prov: bool) -> None:
                self.provenance_trace = [sample_rec] if with_prov else []
                self.runtime_dependencies = ["/tmp/params.json"] if with_prov else []

        orig_load = helper.load_problem_from_script
        orig_draft = helper.export_builder_draft
        orig_scene = helper.build_scene_document_from_builder
        try:
            def _fake_load(path, **kwargs):
                with_prov = bool(kwargs.get("capture_provenance", False))
                captured_flags.append(with_prov)
                captured_excluded.append(tuple(str(p) for p in kwargs.get("excluded_dependency_paths", ())))
                return _FakeLoaded(with_prov)

            helper.load_problem_from_script = _fake_load
            helper.export_builder_draft = lambda loaded: {"ok": True}
            helper.build_scene_document_from_builder = lambda draft: {
                "schema_version": "scene.v2",
                "objects": [],
            }

            # 1. Without --with-provenance: unchanged payload, no provenance_trace / runtime_dependencies keys
            out1 = io.StringIO()
            with contextlib.redirect_stdout(out1):
                rc1 = helper.main(["export-scene-document", "--script", "/tmp/demo.py"])
            self.assertEqual(rc1, 0)
            payload1 = json.loads(out1.getvalue())
            self.assertNotIn("provenance_trace", payload1)
            self.assertNotIn("runtime_dependencies", payload1)

            # 2. With --with-provenance: includes provenance_trace & runtime_dependencies matching Rust wire format
            out2 = io.StringIO()
            with contextlib.redirect_stdout(out2):
                rc2 = helper.main(
                    ["export-scene-document", "--script", "/tmp/demo.py", "--with-provenance"]
                )
            self.assertEqual(rc2, 0)
            payload2 = json.loads(out2.getvalue())
            self.assertIn("provenance_trace", payload2)
            self.assertEqual(payload2["provenance_trace"], [sample_rec.to_dict()])
            self.assertEqual(payload2["runtime_dependencies"], ["/tmp/params.json"])
            self.assertEqual(captured_flags, [False, True])
            self.assertEqual(captured_excluded, [(), ()])
        finally:
            helper.load_problem_from_script = orig_load
            helper.export_builder_draft = orig_draft
            helper.build_scene_document_from_builder = orig_scene


@unittest.skipUnless(_HAS_NUMPY, "requires fullmag runtime dependencies (numpy) in Docker DEV")
class ProvenanceRuntimeIntegrationTests(unittest.TestCase):
    """End-to-end load_problem_from_script(..., capture_provenance=True) tests for Docker DEV."""

    def _load(self, tmp_dir: Path, name: str, source: str, *, capture_provenance: bool = True):
        from fullmag.runtime.loader import load_problem_from_script

        script = tmp_dir / name
        script.write_text(source, encoding="utf-8")
        return script, load_problem_from_script(
            script,
            lightweight_assets=True,
            capture_provenance=capture_provenance,
        )

    def test_study_builder_multiline_chain_semicolon_multistage_loop_and_helper(self) -> None:
        from fullmag.model import BackendTarget, ExecutionMode, ExecutionPrecision

        source = (
            "import fullmag as fm\n"
            "study = fm.study('prov_full')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "def configure_ring(handle):\n"
            "    handle.Ms = 800e3\n"
            "ring = study.geometry(\n"
            "    (\n"
            "        fm.Cylinder(radius=150e-9, height=20e-9)\n"
            "        - fm.Cylinder(radius=80e-9, height=20e-9)\n"
            "    ).translate((0.0, 0.0, 10e-9)),\n"
            "    name='ring',\n"
            ")\n"
            "r2 = study.geometry(fm.Box(20e-9, 20e-9, 5e-9), name='r2')\n"
            "configure_ring(ring)\n"
            "r2.Ms = 800e3\n"
            "ring.Aex = 13e-12 ; ring.alpha = 0.01\n"
            "r2.Aex = 13e-12\n"
            "for obj in (ring, r2):\n"
            "    obj.alpha = 0.02\n"
            "ring.m = fm.texture.uniform(1, 0, 0)\n"
            "r2.m = fm.texture.uniform(1, 0, 0)\n"
            "study.b_ext(0.0, 0.0, 0.05)\n"
            "study.solver(fix_dt=1e-13)\n"
            "study.stages.add_relax(stage_id='relax_1', max_steps=10, dt=1e-13)\n"
            "study.b_ext(0.0, 0.0, 0.2)\n"
            "ring.m = fm.texture.uniform(0, 1, 0)\n"
            "study.stages.add_relax(stage_id='relax_2', max_steps=10, dt=1e-13)\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-rt-") as tmp:
            _, loaded = self._load(Path(tmp), "full_prov.py", source, capture_provenance=True)
            _, loaded_off = self._load(Path(tmp), "full_prov_off.py", source, capture_provenance=False)

        self.assertEqual(loaded_off.provenance_trace, [])
        self.assertGreater(len(loaded.provenance_trace), 0)

        # (a) Multiline chain .translate reports line 11 and callee_name == "translate"
        translates = [r for r in loaded.provenance_trace if r.callee_name == "translate"]
        self.assertEqual(len(translates), 1)
        self.assertEqual(translates[0].f_lineno, 11)
        self.assertEqual(translates[0].entity_id, "ring")

        # (b) Semicolon line 17 distinguished by line_ordinal
        line17 = [r for r in loaded.provenance_trace if r.f_lineno == 17]
        self.assertEqual([r.field_path for r in line17], ["Aex", "alpha"])
        self.assertEqual([r.line_ordinal for r in line17], [0, 1])

        # (c) Multi-stage b_ext & m scopes: line 21/23 in base, line 26/27 in stage:relax_2
        b_ext_recs = [r for r in loaded.provenance_trace if r.callee_name == "b_ext"]
        self.assertEqual([(r.f_lineno, r.scope) for r in b_ext_recs], [(23, "base"), (26, "stage:relax_2")])
        ring_m_recs = [r for r in loaded.provenance_trace if r.entity_id == "ring" and r.field_path == "m"]
        self.assertEqual([(r.f_lineno, r.scope) for r in ring_m_recs], [(21, "base"), (27, "stage:relax_2")])

        # (d) Loop line 20 classified as loop_or_comprehension
        loop_recs = [r for r in loaded.provenance_trace if r.f_lineno == 20]
        self.assertEqual(len(loop_recs), 2)
        self.assertTrue(all(r.stack_class == "loop_or_comprehension" for r in loop_recs))

        # (e) Helper line 6 classified as helper_indirected
        helper_recs = [r for r in loaded.provenance_trace if r.f_lineno == 6]
        self.assertEqual(len(helper_recs), 1)
        self.assertEqual(helper_recs[0].stack_class, "helper_indirected")
        self.assertEqual(helper_recs[0].entity_id, "ring")

        # (g) ProblemIR NEVER includes provenance_trace
        ir = loaded.to_ir(
            requested_backend=BackendTarget.FDM,
            execution_mode=ExecutionMode.STRICT,
            execution_precision=ExecutionPrecision.DOUBLE,
            include_geometry_assets=False,
        )
        self.assertNotIn("provenance_trace", json.dumps(ir))

    def test_def_build_problem_tracks_entities_via_id_side_table(self) -> None:
        source = (
            "import fullmag as fm\n"
            "def build() -> fm.Problem:\n"
            "    geom = fm.Box(size=(100e-9, 50e-9, 5e-9))\n"
            "    mat = fm.Material(name='Py', Ms=800e3, A=13e-12, alpha=0.01)\n"
            "    mag = fm.Ferromagnet(\n"
            "        name='film',\n"
            "        geometry=geom,\n"
            "        material=mat,\n"
            "        m0=fm.texture.uniform((1.0, 0.0, 0.0)),\n"
            "    )\n"
            "    return fm.Problem(\n"
            "        name='build_prov',\n"
            "        magnets=[mag],\n"
            "        energy=[fm.Exchange()],\n"
            "        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=1e-13), outputs=()),\n"
            "        discretization=fm.DiscretizationHints(fdm=fm.FDM(cell=(5e-9, 5e-9, 5e-9))),\n"
            "    )\n"
        )
        with tempfile.TemporaryDirectory(prefix="fullmag-prov-build-rt-") as tmp:
            _, loaded = self._load(Path(tmp), "build_prov.py", source, capture_provenance=True)

        box_recs = [r for r in loaded.provenance_trace if r.callee_name == "Box"]
        mat_recs = [r for r in loaded.provenance_trace if r.callee_name == "Material"]
        self.assertEqual(len(box_recs), 1)
        self.assertEqual(box_recs[0].f_lineno, 3)
        self.assertEqual(box_recs[0].stack_class, "direct_build")
        self.assertEqual(box_recs[0].entity_id, "film")
        self.assertEqual(len(mat_recs), 1)
        self.assertEqual(mat_recs[0].f_lineno, 4)
        self.assertEqual(mat_recs[0].stack_class, "direct_build")
        self.assertEqual(mat_recs[0].entity_id, "film")

    def test_audit2_important6a_utf8_bom_script_loads_and_tracks_provenance(self) -> None:
        import os
        import subprocess
        from fullmag.runtime.loader import load_problem_from_script

        source = (
            "import fullmag as fm\n"
            "study = fm.study('bom_study')\n"
            "study.engine('fdm')\n"
            "study.cell(5e-9, 5e-9, 5e-9)\n"
            "film = study.geometry(fm.Box(100e-9, 50e-9, 5e-9), name='film')\n"
            "film.Ms = 850e3\n"
            "film.Aex = 13e-12\n"
            "film.alpha = 0.01\n"
            "film.m = fm.texture.uniform(1, 0, 0)\n"
        )
        bom_bytes = b"\xef\xbb\xbf" + source.encode("utf-8")

        with tempfile.TemporaryDirectory(prefix="fullmag-bom-") as tmp:
            root = Path(tmp).resolve()
            script = root / "bom_model.py"
            snapshot = root / "bom_snapshot.py"
            script.write_bytes(bom_bytes)
            snapshot.write_bytes(bom_bytes)

            # 1. Direct loader with source_bytes (snapshot path)
            loaded_bytes = load_problem_from_script(
                script,
                lightweight_assets=True,
                source_bytes=bom_bytes,
                capture_provenance=True,
            )
            self.assertEqual(loaded_bytes.problem.magnets[0].material.Ms, 850e3)
            ms_recs = [r for r in loaded_bytes.provenance_trace if r.field_path == "Ms"]
            self.assertEqual(len(ms_recs), 1)
            self.assertEqual(ms_recs[0].f_lineno, 6)
            self.assertEqual(ms_recs[0].entity_id, "film")

            # 2. Direct loader from disk (source_bytes=None)
            loaded_disk = load_problem_from_script(
                script,
                lightweight_assets=True,
                capture_provenance=True,
            )
            self.assertEqual(loaded_disk.problem.magnets[0].material.Ms, 850e3)
            disk_ms_recs = [r for r in loaded_disk.provenance_trace if r.field_path == "Ms"]
            self.assertEqual(len(disk_ms_recs), 1)
            self.assertEqual(disk_ms_recs[0].f_lineno, 6)

            # 3. Subprocess helper: check-syntax + export-scene-document --source-snapshot --with-provenance
            env = dict(os.environ)
            env["PYTHONDONTWRITEBYTECODE"] = "1"
            syntax_proc = subprocess.run(
                [sys.executable, "-B", "-m", "fullmag.runtime.helper", "check-syntax", "--script", str(script)],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(syntax_proc.returncode, 0, syntax_proc.stderr)
            self.assertEqual(json.loads(syntax_proc.stdout)["status"], "ok")

            export_proc = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    "-m",
                    "fullmag.runtime.helper",
                    "export-scene-document",
                    "--script",
                    str(script),
                    "--source-snapshot",
                    str(snapshot),
                    "--with-provenance",
                ],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(export_proc.returncode, 0, export_proc.stderr)
            payload = json.loads(export_proc.stdout)
            trace_ms = [r for r in payload["provenance_trace"] if r["field_path"] == "Ms"]
            self.assertEqual(len(trace_ms), 1)
            self.assertEqual(trace_ms[0]["f_lineno"], 6)
            self.assertEqual(payload["runtime_dependencies"], [])

    def test_audit2_critical2a_runtime_dependencies_captures_actual_reads_and_imports(self) -> None:
        import os
        import subprocess

        with tempfile.TemporaryDirectory(prefix="fullmag-rt-deps-") as tmp:
            root = Path(tmp).resolve()
            params_path = root / "params.json"
            params_path.write_text(json.dumps({"Ms": 825000.0}), encoding="utf-8")

            dep_b_path = root / "dep_b_mod.py"
            dep_b_path.write_text("AEX = 14e-12\n", encoding="utf-8")

            dep_a_path = root / "dep_a_mod.py"
            dep_a_path.write_text(
                "import dep_b_mod\n"
                "def get_aex():\n"
                "    return dep_b_mod.AEX\n",
                encoding="utf-8",
            )

            unused_path = root / "never_used_mod.py"
            unused_path.write_text("UNUSED = 1\n", encoding="utf-8")

            model_source = (
                "import json\n"
                "from pathlib import Path\n"
                "import fullmag as fm\n"
                "import dep_a_mod\n"
                "if False:\n"
                "    import never_used_mod\n"
                "cfg = json.loads((Path(__file__).parent / 'params.json').read_text(encoding='utf-8'))\n"
                "study = fm.study('rt_deps_study')\n"
                "study.engine('fdm')\n"
                "study.cell(5e-9, 5e-9, 5e-9)\n"
                "film = study.geometry(fm.Box(100e-9, 50e-9, 5e-9), name='film')\n"
                "film.Ms = float(cfg['Ms'])\n"
                "film.Aex = dep_a_mod.get_aex()\n"
                "film.alpha = 0.01\n"
                "film.m = fm.texture.uniform(1, 0, 0)\n"
            )
            script_path = root / "model.py"
            script_path.write_text(model_source, encoding="utf-8")

            snapshot_path = root / "source_snapshot_tmp.py"
            snapshot_path.write_text(model_source, encoding="utf-8")

            env = dict(os.environ)
            env["PYTHONDONTWRITEBYTECODE"] = "1"
            existing_py_path = env.get("PYTHONPATH", "")
            env["PYTHONPATH"] = f"{root}{os.pathsep}{existing_py_path}" if existing_py_path else str(root)

            proc = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    "-m",
                    "fullmag.runtime.helper",
                    "export-scene-document",
                    "--script",
                    str(script_path),
                    "--source-snapshot",
                    str(snapshot_path),
                    "--with-provenance",
                ],
                capture_output=True,
                text=True,
                env=env,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            payload = json.loads(proc.stdout)
            deps = payload.get("runtime_dependencies")
            self.assertIsInstance(deps, list)
            expected = sorted(
                [
                    str(params_path.resolve()),
                    str(dep_a_path.resolve()),
                    str(dep_b_path.resolve()),
                ]
            )
            self.assertEqual(deps, expected)
            self.assertNotIn(str(unused_path.resolve()), deps)
            self.assertNotIn(str(script_path.resolve()), deps)
            self.assertNotIn(str(snapshot_path.resolve()), deps)


if __name__ == "__main__":
    unittest.main()
