"""Unit, DSL-signature, and multi-stage ordering tests for Plan B Task 5 (domain group 2 + build_script_plan)."""

from __future__ import annotations

import ast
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


def _assert_world_dsl_calls_valid(test_case: unittest.TestCase, code: str) -> None:
    study_methods = _world_class_methods("StudyBuilder")
    stage_methods = _world_class_methods("StudyStagesBuilder")
    # study.universe is a callable StudyUniverseHandle attribute whose __call__ accepts (mode, size, center, padding)
    universe_call_kwargs = _world_class_methods("StudyUniverseHandle").get("__call__", set())
    if not universe_call_kwargs:
        world_path = PACKAGE_SRC / "fullmag" / "world.py"
        wtree = ast.parse(world_path.read_text(encoding="utf-8"), filename=str(world_path))
        for wnode in wtree.body:
            if isinstance(wnode, ast.ClassDef) and wnode.name == "StudyUniverseHandle":
                for item in wnode.body:
                    if isinstance(item, ast.FunctionDef) and item.name == "__call__":
                        universe_call_kwargs = {
                            arg.arg for arg in (*item.args.args[1:], *item.args.kwonlyargs)
                        }
    study_methods = {**study_methods, "universe": universe_call_kwargs}
    tree = ast.parse(code)
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        if (
            isinstance(func, ast.Attribute)
            and isinstance(func.value, ast.Name)
            and func.value.id == "study"
        ):
            test_case.assertIn(
                func.attr,
                study_methods,
                f"Emitted study.{func.attr}(...) does not exist on world.StudyBuilder",
            )
            allowed = study_methods[func.attr]
            if "**" not in allowed:
                for kw in node.keywords:
                    if kw.arg is not None:
                        test_case.assertIn(
                            kw.arg,
                            allowed,
                            f"Emitted study.{func.attr}(..., {kw.arg}=...) not in StudyBuilder.{func.attr}",
                        )
        elif (
            isinstance(func, ast.Attribute)
            and isinstance(func.value, ast.Attribute)
            and isinstance(func.value.value, ast.Name)
            and func.value.value.id == "study"
            and func.value.attr == "stages"
        ):
            test_case.assertIn(
                func.attr,
                stage_methods,
                f"Emitted study.stages.{func.attr}(...) does not exist on world.StudyStagesBuilder",
            )
            allowed = stage_methods[func.attr]
            if "**" not in allowed:
                for kw in node.keywords:
                    if kw.arg is not None:
                        test_case.assertIn(
                            kw.arg,
                            allowed,
                            f"Emitted study.stages.{func.attr}(..., {kw.arg}=...) not in StudyStagesBuilder.{func.attr}",
                        )


class DomainGroup2LayoutTests(unittest.TestCase):
    def test_all_nine_domain_modules_exist_and_avoid_scene_document_or_legacy_top_level_imports(
        self,
    ) -> None:
        expected = (
            "__init__.py",
            "runtime_solver.py",
            "geometry_materials.py",
            "couplings_boundaries.py",
            "mechanics.py",
            "transport_spin.py",
            "antennas_fields.py",
            "mesh_workflow.py",
            "outputs_monitors.py",
            "stages.py",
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

    def test_legacy_removes_group_2_and_canonical_renderer_2_functions(self) -> None:
        legacy_path = SCRIPT_BUILDER_DIR / "_legacy.py"
        self.assertFalse(
            legacy_path.exists(),
            "_legacy.py has been deleted in Plan B Task 6",
        )


class DomainGroup2EmitterTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sir = _load_submodule("statement_ir")
        self.render = _load_submodule("render")
        self.authoring_doc = _load_submodule("authoring_doc")
        self.domains = _load_submodule("domains")
        self.transport_spin = _load_submodule("domains.transport_spin")
        self.antennas_fields = _load_submodule("domains.antennas_fields")
        self.mesh_workflow = _load_submodule("domains.mesh_workflow")
        self.outputs_monitors = _load_submodule("domains.outputs_monitors")
        self.stages = _load_submodule("domains.stages")

    def test_all_nine_domains_registered_in_domain_emitters(self) -> None:
        expected = {
            "runtime_solver",
            "geometry_materials",
            "couplings_boundaries",
            "mechanics",
            "transport_spin",
            "antennas_fields",
            "mesh_workflow",
            "outputs_monitors",
            "stages",
        }
        self.assertTrue(
            expected.issubset(set(self.render.DOMAIN_EMITTERS)),
            f"Missing domain emitters: {sorted(expected - set(self.render.DOMAIN_EMITTERS))}",
        )

    def test_domain_group_2_transport_spin_fragment(self) -> None:
        payload = {
            "current_transports": [
                {
                    "kind": "current_transport",
                    "name": "charge_1",
                    "model": "ohmic_poisson",
                    "coupling": "one_way",
                    "domain": [{"object_id": "wire"}],
                    "materials": [
                        {
                            "region": {"object_id": "wire"},
                            "material": {"sigma_Spm": 4.0e7},
                        }
                    ],
                    "boundaries": [
                        {
                            "kind": "voltage_electrode",
                            "id": "left_v",
                            "surfaces": [
                                {"object_id": "wire", "surface_id": "x-", "orientation": [-1.0, 0.0, 0.0]}
                            ],
                            "potential_V": 0.05,
                        },
                        {
                            "kind": "insulating",
                            "id": "walls",
                            "surfaces": [
                                {"object_id": "wire", "surface_id": "y+", "orientation": [0.0, 1.0, 0.0]}
                            ],
                        },
                    ],
                    "gauge": "terminal_reference",
                    "solver": {
                        "engine": "hypre",
                        "linear": {"relative_tolerance": 1e-10, "max_iterations": 500},
                    },
                }
            ],
            "spin_transports": [
                {
                    "id": "sdd_1",
                    "current_source_id": "charge_1",
                    "domain": [{"object_id": "wire"}],
                    "materials": [
                        {
                            "region": {"object_id": "wire"},
                            "material": {
                                "sigma_s_Spm": 1.0e7,
                                "polarization_p": 0.5,
                                "theta_sh": 0.1,
                                "lambda_sf_m": 5.0e-9,
                            },
                        }
                    ],
                    "boundaries": [
                        {
                            "kind": "spin_insulating",
                            "id": "s_ins",
                            "surfaces": [
                                {"object_id": "wire", "surface_id": "z+", "orientation": [0.0, 0.0, 1.0]}
                            ],
                        }
                    ],
                    "solver": {"engine": "gmres", "linear": {"relative_tolerance": 1e-9}},
                }
            ],
            "spin_torques": [
                {
                    "kind": "prescribed_sot",
                    "schema_version": "prescribed_sot.v1",
                    "formula_version": "prescribed_sot.fullmag.v1",
                    "id": "sot_1",
                    "target": {"object_id": "film"},
                    "drive": {
                        "kind": "signed_scalar",
                        "current_density_Apm2": 1.0e11,
                        "sigma_hat": [0.0, 1.0, 0.0],
                        "envelope": {
                            "kind": "sinusoidal",
                            "amplitude": 1.0,
                            "frequency_hz": 5.0e9,
                            "phase_rad": 0.0,
                            "offset": 0.0,
                        },
                    },
                    "xi_dl": 0.15,
                    "xi_fl": 0.05,
                    "free_layer_thickness_m": 1.2e-9,
                }
            ],
            "oersted_fields": [
                {
                    "kind": "oersted_cylinder",
                    "id": "oe_1",
                    "current": 0.02,
                    "radius": 20e-9,
                    "center": [0.0, 0.0, 30e-9],
                    "axis": [1.0, 0.0, 0.0],
                    "time_dependence": {
                        "kind": "sinusoidal",
                        "frequency_hz": 2.0e9,
                        "phase_rad": 0.0,
                        "offset": 0.0,
                    },
                },
                {
                    "kind": "oersted_field",
                    "id": "oe_curr",
                    "model": "from_current_solution",
                    "source": "charge_1",
                },
            ],
        }
        code = self.render.render_domain_fragment("transport_spin", payload, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)
        self.assertIn("study.current_transport(", code)
        self.assertIn("study.spin_transport(fm.SpinDriftDiffusion(", code)
        self.assertIn("study.spin_torque(fm.PrescribedSpinOrbitTorque(", code)
        self.assertIn("study.oersted(fm.OerstedCylinder(", code)
        self.assertIn("study.oersted(fm.OerstedField(", code)

        flat_code = self.render.render_domain_fragment("transport_spin", payload, surface="flat")
        ast.parse(flat_code)
        self.assertIn("fm.current_transport(", flat_code)
        self.assertIn("fm.spin_transport(", flat_code)
        self.assertIn("fm.spin_torque(", flat_code)
        self.assertIn("fm.oersted(", flat_code)

    def test_domain_group_2_antennas_fields_and_mask_renderer(self) -> None:
        af = self.antennas_fields
        layout_expr = af._render_antenna_layout_expr(
            "MeanderAntennaLayout",
            {
                "length_m": 1e-6,
                "signal_width_m": 1e-7,
                "thickness_m": 5e-8,
                "conductivity_s_per_m": 4e7,
                "finger_count": 4,
                "pitch_m": 2e-7,
            },
            name="meander_1",
        )
        ast.parse(layout_expr)
        self.assertIn("fm.MeanderAntennaLayout(", layout_expr)

        payload = {
            "port_modes": [
                {
                    "schema_version": "antenna_port_mode.v2",
                    "id": "pm_1",
                    "source_object_id": "ant_1",
                    "current_transport_id": "charge_1",
                    "normalization_current_a": 1.0,
                    "branches": [
                        {
                            "id": "b1",
                            "inlet_terminal_ref": "in_1",
                            "outlet_terminal_ref": "out_1",
                            "signed_weight": 1.0,
                        }
                    ],
                }
            ],
            "field_solve_stages": [
                {
                    "id": "solve_1",
                    "source_object_id": "ant_1",
                    "current_transport_id": "charge_1",
                    "port_mode_ids": ["pm_1"],
                    "model": "biot_savart",
                    "oersted_realization": "direct_tet",
                    "conductor_mesh_policy": "inherit",
                    "solver_policy": "direct",
                    "field_sampling_domain": {"kind": "global"},
                    "target_refs": [{"kind": "object", "object_id": "film"}],
                    "outputs": [{"id": "h_ant", "quantity": "h_field"}],
                }
            ],
            "target_projections": [
                {
                    "id": "proj_1",
                    "solution": {"kind": "stage_output", "stage_id": "solve_1", "output_id": "h_ant"},
                    "target": {"kind": "object", "object_id": "film"},
                    "output_id": "h_proj",
                }
            ],
            "solved_drives": [
                {
                    "id": "sdrive_1",
                    "name": "CPW Drive",
                    "projection_ref": "proj_1",
                    "port_mode_id": "pm_1",
                    "peak_current_a": 0.01,
                    "time_origin": "stage_local",
                    "waveform": {"kind": "sinusoidal", "frequency_hz": 5e9},
                    "activation": {"kind": "all_time_evolution"},
                }
            ],
            "spectrum_requests": [
                {
                    "id": "spec_1",
                    "solution_ref": {"kind": "stage_output", "stage_id": "solve_1", "output_id": "h_ant"},
                    "target": {"kind": "object", "object_id": "film"},
                    "sampling_plane": {"axis": "z", "offset_m": 0.0},
                    "transform": "fft_1d",
                    "window": "hann",
                    "normalization": "unit_peak",
                    "component": "x",
                    "output_id": "spec_out",
                }
            ],
            "field_drives": [
                {
                    "id": "fdrive_1",
                    "name": "Local RF",
                    "target": {"kind": "object", "object_id": "film"},
                    "amplitude_B_T": 1e-3,
                    "direction": [0.0, 1.0, 0.0],
                    "spatial_profile": {"kind": "uniform"},
                    "waveform": {"kind": "sinc_pulse", "cutoff_hz": 20e9, "t0": 0.5e-9},
                    "time_origin": "stage_local",
                    "activation": {"kind": "all_time_evolution"},
                }
            ],
            "mask_field_drives": [
                {
                    "id": "mask_1",
                    "name": "Custom Mask",
                    "target": {"kind": "object", "object_id": "film"},
                    "shape": {"kind": "box", "size": [20e-9, 20e-9, 10e-9], "center": [0.0, 0.0, 0.0]},
                    "position_m": [0.0, 0.0, 0.0],
                    "frame": "local",
                    "time_origin": "stage_local",
                    "activation": {"kind": "all_time_evolution"},
                    "terms": [
                        {
                            "name": "term_0",
                            "mask": {
                                "kind": "function",
                                "function": {
                                    "name": "strip_profile",
                                    "parameters": [{"name": "amp", "value": 0.001}],
                                    "locals": [{"name": "r", "expression": "sqrt(x**2 + y**2)"}],
                                    "outputs": ["amp", "0.0", "0.0"],
                                },
                            },
                            "time": {
                                "name": "rf_wave",
                                "parameters": [{"name": "f", "value": 5e9}],
                                "locals": [],
                                "outputs": ["sin(2 * pi * f * t)"],
                            },
                        }
                    ],
                }
            ],
            "excitation_analysis": [
                {
                    "source": "ant_1",
                    "method": "source_k_profile",
                    "propagation_axis": [1.0, 0.0, 0.0],
                    "samples": 128,
                    "k_max_rad_per_m": 1e8,
                }
            ],
        }
        code = self.render.render_domain_fragment("antennas_fields", payload, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)
        self.assertIn("study.add_antenna_port_mode(port_mode=fm.AntennaPortMode(", code)
        self.assertIn("study.declare_antenna_field_solve(definition=fm.AntennaFieldSolveStage(", code)
        self.assertIn("study.declare_antenna_target_projection(projection=fm.AntennaTargetProjection(", code)
        self.assertIn("study.declare_solved_antenna_drive(drive=fm.SolvedAntennaDrive(", code)
        self.assertIn("study.declare_antenna_spectrum_request(request=fm.AntennaSpectrumRequest(", code)
        self.assertIn("study.field_drives.add(fm.RegionalFieldDrive(", code)
        self.assertIn("study.add_simpleantenna.arbitrary_mask(", code)
        self.assertIn("def strip_profile(x, y, z, amp):", code)
        self.assertIn("study.spin_wave_excitation(", code)

    def test_domain_group_2_mesh_workflow_and_pinned_source_outside_root(self) -> None:
        payload = {
            "source_root": "/tmp/fullmag_proj",
            "global_mesh": {
                "maximum_element_size": 5e-9,
                "order": 1,
                "build_requested": True,
            },
            "per_object": {
                "film": {
                    "var_name": "film",
                    "role": "magnet",
                    "mode": "custom",
                    "mesh_strategy": "thin_film_tetrahedral",
                    "maximum_element_size": 3e-9,
                    "through_thickness_elements": 2,
                    "build_requested": True,
                },
                "ant_1": {
                    "object_id": "ant_1",
                    "role": "antenna",
                    "mode": "custom",
                    "maximum_element_size": 10e-9,
                },
            },
            "universe": {"mode": "padded", "padding": [2e-7, 2e-7, 2e-7]},
            "universe_mesh": {"maximum_element_size": 40e-9},
            "fem_domain_mesh": {
                "source": "meshes/pinned.fullmag-mesh",
                "sha256": "a" * 64,
                "build_requested": False,
            },
        }
        code = self.render.render_domain_fragment("mesh_workflow", payload, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)
        self.assertIn('study.universe(mode="padded", padding=(2e-07, 2e-07, 2e-07))', code)
        self.assertIn("study.universe.mesh(maximum_element_size=4e-08)", code)
        self.assertIn("study.objects.mesh.defaults(maximum_element_size=5e-09, order=1)", code)
        self.assertIn("film.mesh.thin_film(", code)
        self.assertIn("film.mesh.build()", code)
        self.assertIn('study.objects.mesh.by_id("ant_1")(maximum_element_size=1e-08)', code)
        self.assertIn("study.build_mesh()", code)
        self.assertIn("study.mesh.load(", code)
        self.assertIn('expected_sha256="' + "a" * 64 + '"', code)

        # Pinned FEM mesh outside source_root MUST fail closed with PinnedFemMeshSourceOutsideRoot
        bad_payload = {
            "source_root": "/tmp/fullmag_proj",
            "fem_domain_mesh": {
                "source": "/etc/outside_escape.msh",
                "sha256": "b" * 64,
                "build_requested": False,
            },
        }
        with self.assertRaises(self.mesh_workflow.PinnedFemMeshSourceOutsideRoot):
            self.render.render_domain_fragment("mesh_workflow", bad_payload, surface="study")

        traversal_payload = {
            "source_root": "/tmp/fullmag_proj",
            "fem_domain_mesh": {
                "source": "../outside_escape.msh",
                "sha256": "b" * 64,
                "build_requested": False,
            },
        }
        with self.assertRaises(self.mesh_workflow.PinnedFemMeshSourceOutsideRoot):
            self.render.render_domain_fragment("mesh_workflow", traversal_payload, surface="study")

        # Audit #7: emit_mesh_workflow enforces validate_fem_domain_mesh_reference contract
        for invalid_mesh in (
            {"source": "meshes/pinned.msh", "sha256": "a" * 64, "build_requested": False},
            {"source": "meshes/pinned.fullmag-mesh", "sha256": "short", "build_requested": False},
            {"source": "meshes/pinned.fullmag-mesh", "build_requested": False},
            {"source": "meshes/pinned.fullmag-mesh", "sha256": "a" * 64, "build_requested": "no"},
            {
                "source": "meshes/pinned.fullmag-mesh",
                "sha256": "a" * 64,
                "build_requested": False,
                "extra_field": 1,
            },
        ):
            with self.subTest(invalid_mesh=invalid_mesh):
                with self.assertRaises(ValueError):
                    self.render.render_domain_fragment(
                        "mesh_workflow",
                        {"source_root": "/tmp/fullmag_proj", "fem_domain_mesh": invalid_mesh},
                        surface="study",
                    )

        # Fix Round 1 (Audit #7): pinned fem_domain_mesh on FDM backend must raise ValueError
        with self.assertRaisesRegex(ValueError, "FEM backend"):
            self.render.render_domain_fragment(
                "mesh_workflow",
                {
                    "backend": "fdm",
                    "source_root": "/tmp/fullmag_proj",
                    "fem_domain_mesh": {
                        "source": "meshes/pinned.fullmag-mesh",
                        "sha256": "a" * 64,
                        "build_requested": False,
                    },
                },
                surface="study",
            )

    def test_domain_group_2_outputs_monitors_and_frozen_spins(self) -> None:
        payload = {
            "output_storage": {
                "output_dir": "results/run1",
                "data_format": "zarr",
                "cleanup": "never",
                "existing_output": "error",
            },
            "save_outputs": [
                {"kind": "field", "name": "m", "every_seconds": 1e-11},
                {"kind": "scalar", "name": "E_total", "every_seconds": 5e-12},
            ],
            "table_autosave": {
                "kind": "table_autosave",
                "sample_period_s": 2e-12,
                "quantities": ["t", "m_avg", "E_ex"],
                "expressions": ["mx_center"],
            },
            "monitors": [
                {
                    "id": "mon_xy",
                    "name": "Midplane XY",
                    "target": {"kind": "magnetic_domain"},
                    "frame": {
                        "preset": "xy",
                        "origin_m": [0.0, 0.0, 0.0],
                        "extent": {"kind": "target_bounds", "padding_m": 0.0},
                    },
                    "operator": {"kind": "plane_sample"},
                }
            ],
            "magnetization_constraints": [
                {
                    "kind": "frozen_spins",
                    "id": "freeze_edge",
                    "name": "Pinned Edge",
                    "object_id": "film",
                    "target_var": "film",
                    "region_var": "film_edge",
                    "stage_ids": ["run_1"],
                }
            ],
        }
        code = self.render.render_domain_fragment("outputs_monitors", payload, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)
        self.assertIn(
            'study.storage(output_dir="results/run1", cleanup="never", existing_output="error")',
            code,
        )
        self.assertIn('study.save("m", every=1e-11)', code)
        self.assertIn('study.tableautosave(2e-12, quantities=["t", "m_avg", "E_ex"])', code)
        self.assertIn('study.tableadd("mx_center")', code)
        self.assertIn("study.monitors.add_planar(", code)
        self.assertIn("film_edge.freeze_spins(", code)

    def test_domain_group_2_multistage_deterministic_ordering_review_focus_5(self) -> None:
        """Review Focus #5: b_ext, solver, and m reassignments stay strictly ordered between stages."""
        payload = {
            "base_field": [0.0, 0.0, 0.01],
            "magnet_vars": {"film": "film"},
            "magnet_vars_by_id": {"mag_1": "film"},
            "region_vars": {("mag_1", "mag_1:edge"): "film_edge"},
            "stages": [
                {
                    "kind": "relax",
                    "stage_id": "relax_1",
                    "algorithm": "llg_overdamped",
                    "torque_tolerance": 1e-4,
                    "max_steps": 5000,
                    "external_field": [0.0, 0.0, 0.05],
                    "magnetization_assignments": [
                        {
                            "object_id": "mag_1",
                            "region_id": None,
                            "initializer": {"kind": "uniform", "direction": [0.0, 0.0, 1.0]},
                        }
                    ],
                    "table_autosave": {"every_steps": 50},
                },
                {
                    "kind": "minimize",
                    "stage_id": "min_1",
                    "method": "bb",
                    "max_steps": 2000,
                },
                {
                    "kind": "run",
                    "stage_id": "run_1",
                    "until_seconds": 1e-9,
                    "external_field": [0.02, 0.0, 0.0],
                    "solver": {"integrator": "rk45", "max_err": 1e-6, "dt_min": 1e-15},
                    "gilbert_damping_by_object": {"mag_1": 0.005},
                    "autosave": {
                        "target": "main",
                        "layout": "continuous",
                        "format": "zarr",
                        "fields": [{"quantity": "m", "every_seconds": 1e-11}],
                    },
                },
                {
                    "kind": "relax",
                    "stage_id": "relax_2",
                    "algorithm": "llg_overdamped",
                    "torque_tolerance": 1e-5,
                    "max_steps": 10000,
                    "external_field": [0.0, 0.0, 0.0],
                    "magnetization_assignments": [
                        {
                            "object_id": "mag_1",
                            "region_id": None,
                            "initializer": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
                        }
                    ],
                },
                {
                    "kind": "eigenmodes",
                    "stage_id": "eig_1",
                    "count": 8,
                    "target": "lowest",
                    "include_demag": True,
                },
                {
                    "kind": "hysteresis",
                    "stage_id": "hyst_1",
                    "field_min_mT": -100.0,
                    "field_max_mT": 100.0,
                    "field_step_mT": 10.0,
                    "direction": [1.0, 0.0, 0.0],
                    "measurement_axis": "field_axis",
                    "initial_protocol": "positive_saturation",
                    "branch_mode": "major_loop",
                },
                {
                    "kind": "save_state",
                    "stage_id": "save_1",
                    "artifact_name": "relaxed_eq",
                },
                {
                    "kind": "set_spin_torque_enabled",
                    "stage_id": "stt_off",
                    "module_id": "sot_1",
                    "enabled": False,
                },
            ],
        }
        code = self.render.render_domain_fragment("stages", payload, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)

        # Verify strict causal ordering (Review Focus #5)
        pos_m1 = code.index("film.m = fm.init.UniformMagnetization([0, 0, 1])")
        pos_b1 = code.index("study.b_ext(0.0, 0.0, 0.05)")
        pos_relax1 = code.index('study.stages.add_relax(stage_id="relax_1"')
        pos_min1 = code.index('study.stages.add_minimize(stage_id="min_1"')
        pos_b2 = code.index("study.b_ext(0.02, 0.0, 0.0)")
        pos_solver_change = code.index('study.solver(integrator="rk45"')
        pos_alpha_set = code.index("film.alpha = 0.005")
        pos_run1 = code.index('study.stages.add_run(stage_id="run_1"')
        pos_m2 = code.index("film.m = fm.init.UniformMagnetization([1, 0, 0])")
        pos_b3 = code.index("study.b_ext(0.0, 0.0, 0.0)")
        pos_relax2 = code.index('study.stages.add_relax(stage_id="relax_2"')
        pos_eig = code.index('study.stages.add_eigenmodes(stage_id="eig_1"')
        pos_hyst = code.index("study.stages.add_hysteresis_sweep(")
        pos_save = code.index("study.stages.add_stage(fm.save_state_stage(")
        pos_stt = code.index('study.stages.set_spin_torque_enabled(module_id="sot_1", enabled=False')
        pos_b_restore_min = code.index("study.b_ext(0.0, 0.0, 0.01)", pos_relax1)
        pos_b_restore_eig = code.index("study.b_ext(0.0, 0.0, 0.01)", pos_relax2)

        self.assertLess(pos_m1, pos_relax1)
        self.assertLess(pos_b1, pos_relax1)
        self.assertLess(pos_relax1, pos_b_restore_min)
        self.assertLess(pos_b_restore_min, pos_min1)
        self.assertLess(pos_min1, pos_b2)
        self.assertLess(pos_b2, pos_solver_change)
        self.assertLess(pos_solver_change, pos_alpha_set)
        self.assertLess(pos_alpha_set, pos_run1)
        self.assertLess(pos_run1, pos_m2)
        self.assertLess(pos_m2, pos_relax2)
        self.assertLess(pos_b3, pos_relax2)
        self.assertLess(pos_relax2, pos_b_restore_eig)
        self.assertLess(pos_b_restore_eig, pos_eig)
        self.assertLess(pos_eig, pos_hyst)
        self.assertLess(pos_hyst, pos_save)
        self.assertLess(pos_save, pos_stt)

        # Verify trailing base_field restoration when the final physical stage overrides external_field
        trailing_code = self.render.render_domain_fragment(
            "stages",
            {
                "base_field": [0.0, 0.0, 0.01],
                "stages": [
                    {
                        "kind": "relax",
                        "stage_id": "final_rel",
                        "torque_tolerance": 1e-4,
                        "max_steps": 1000,
                        "external_field": [0.0, 0.0, 0.08],
                    }
                ],
            },
            surface="study",
        )
        ast.parse(trailing_code)
        _assert_world_dsl_calls_valid(self, trailing_code)
        self.assertLess(
            trailing_code.index("study.b_ext(0.0, 0.0, 0.08)"),
            trailing_code.index('study.stages.add_relax(stage_id="final_rel"'),
        )
        self.assertLess(
            trailing_code.index('study.stages.add_relax(stage_id="final_rel"'),
            trailing_code.index("study.b_ext(0.0, 0.0, 0.01)"),
        )

    def test_build_script_plan_supports_study_flat_and_build_fn_surfaces(self) -> None:
        doc = self.authoring_doc.AuthoringDoc(
            name="full_multidomain_demo",
            surface="study",
            objects=[
                {
                    "id": "mag_1",
                    "name": "film",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"size": [100e-9, 50e-9, 10e-9]},
                    },
                    "material": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
                    "initial_state": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
                    "absorbing_boundary": {
                        "total_width_m": 20e-9,
                        "ramp_width_m": 10e-9,
                        "max_damping": 0.5,
                        "faces": ["x-"],
                        "profile": "smootherstep",
                        "frame": "object",
                    },
                }
            ],
            execution_intent={"requested_backend": "fdm", "requested_device": "cpu", "requested_precision": "double"},
            runtime={"external_field": [0.0, 0.0, 0.05], "exchange_enabled": True, "demag_enabled": True},
            mesh={"fdm": {"cell_size_m": [2.5e-9, 2.5e-9, 5e-9]}},
            solver={"integrator": "rk45", "max_err": 1e-6},
            outputs={"table_autosave": {"kind": "table_autosave", "sample_period_s": 5e-12}},
            stages=[
                {"kind": "relax", "stage_id": "eq", "torque_tolerance": 1e-4, "max_steps": 5000},
                {"kind": "run", "stage_id": "dyn", "until_seconds": 5e-10},
            ],
            metadata={"hidden_scene_object_ids": ["aux_hidden"]},
        )

        # 1. study surface
        plan_study = self.render.build_script_plan(doc, surface="study")
        self.assertIsInstance(plan_study, self.sir.ScriptPlan)
        self.assertEqual(plan_study.surface, "study")
        src_study = self.render.render_script_plan(plan_study)
        ast.parse(src_study)
        _assert_world_dsl_calls_valid(self, src_study)
        self.assertIn("import fullmag as fm", src_study)
        self.assertIn('study = fm.study("full_multidomain_demo")', src_study)
        self.assertIn('study.engine("fdm")', src_study)
        self.assertIn("film = study.geometry(", src_study)
        self.assertIn("study.b_ext(0.0, 0.0, 0.05)", src_study)
        self.assertIn('study.stages.add_relax(stage_id="eq"', src_study)
        self.assertIn('study.stages.add_run(stage_id="dyn"', src_study)
        self.assertIn('fm.runtime_metadata("hidden_scene_object_ids", ["aux_hidden"])', src_study)
        # Absorbing boundary MUST NOT be duplicated between geometry_materials and couplings_boundaries
        self.assertEqual(src_study.count("film.alpha.absorbing_boundary("), 1)
        # Determinism check
        self.assertEqual(src_study, self.render.render_script_plan(self.render.build_script_plan(doc, surface="study")))

        # 2. flat surface
        plan_flat = self.render.build_script_plan(doc, surface="flat")
        self.assertEqual(plan_flat.surface, "flat")
        src_flat = self.render.render_script_plan(plan_flat)
        ast.parse(src_flat)
        self.assertNotIn("study = fm.study(", src_flat)
        self.assertIn('fm.engine("fdm")', src_flat)
        self.assertIn("film = fm.geometry(", src_flat)
        self.assertIn("fm.b_ext(0.0, 0.0, 0.05)", src_flat)
        self.assertIn("fm.relax(", src_flat)
        self.assertIn("fm.run(", src_flat)

        # 3. build_fn surface (Important #4: trailers stay INSIDE def build(), never module scope)
        plan_build_fn = self.render.build_script_plan(doc, surface="build_fn")
        self.assertEqual(plan_build_fn.surface, "build_fn")
        self.assertEqual(plan_build_fn.trailers, ())
        src_build_fn = self.render.render_script_plan(plan_build_fn)
        ast.parse(src_build_fn)
        self.assertIn("def build() -> fm.Problem:", src_build_fn)
        self.assertIn('    study = fm.study("full_multidomain_demo")', src_build_fn)
        self.assertIn('    fm.runtime_metadata("hidden_scene_object_ids", ["aux_hidden"])', src_build_fn)
        self.assertIn("    return study.to_problem()", src_build_fn)
        self.assertLess(
            src_build_fn.index('    fm.runtime_metadata("hidden_scene_object_ids"'),
            src_build_fn.index("    return study.to_problem()"),
        )
        self.assertNotIn('\nfm.runtime_metadata("hidden_scene_object_ids"', src_build_fn)

    def test_task5_fix_round1_deferred_b_ext_and_solver_and_alpha_restoration(self) -> None:
        """Regressions for #83 Critical #1, Critical #2, and Important #5 (Review Focus #5)."""
        doc = self.authoring_doc.AuthoringDoc(
            name="causal_ordering_fix",
            surface="study",
            objects=[
                {
                    "id": "film",
                    "name": "film",
                    "role": "magnet",
                    "material_ref": "mat:py",
                    "geometry": {"geometry_kind": "Box", "geometry_params": {"size": [50e-9, 50e-9, 5e-9]}},
                }
            ],
            materials={
                "mat:py": {
                    "id": "mat:py",
                    "name": "Py",
                    "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.015},
                }
            },
            execution_intent={"requested_backend": "fdm"},
            runtime={"external_field": [0.0, 0.0, 0.05]},
            solver={"integrator": "rk45", "max_err": 1e-6},
            stages=[
                {
                    "kind": "relax",
                    "stage_id": "zero_field_eq",
                    "external_field": None,
                    "algorithm": "llg_overdamped",
                    "dt": 1e-14,
                    "max_relaxation_time_s": 5e-9,
                    "max_steps": 1000,
                },
                {
                    "kind": "run",
                    "stage_id": "heun_run",
                    "until_seconds": 1e-10,
                    "solver": {"integrator": "heun", "fixed_timestep": 5e-15},
                    "gilbert_damping_by_object": {"film": 0.002},
                },
                {
                    "kind": "run",
                    "stage_id": "restored_rk45_run",
                    "until_seconds": 2e-10,
                },
                {
                    "kind": "eigenmodes",
                    "stage_id": "disp",
                    "count": 4,
                    "target": "nearest",
                    "target_frequency": 10e9,
                    "k_sampling": {
                        "kind": "path",
                        "points": [
                            {"label": "G", "k_vector": [0.0, 0.0, 0.0]},
                            {"label": "X", "k_vector": [1e7, 0.0, 0.0]},
                        ],
                        "samples_per_segment": [5],
                        "closed": False,
                    },
                    "bc": {"kind": "floquet", "pair_ids": ["px"]},
                    "include_mechanics": True,
                },
                {
                    "kind": "frequency_response",
                    "stage_id": "fr",
                    "frequencies_hz": [5e9, 10e9],
                    "excitation_field_au_per_m": [0.0, 1.0, 0.0],
                    "observable": "susceptibility_tensor",
                    "include_mechanics": True,
                },
            ],
        )
        src = self.render.render_script_plan(self.render.build_script_plan(doc, surface="study"))
        ast.parse(src)
        _assert_world_dsl_calls_valid(self, src)
        # Critical #1: b_ext MUST NOT appear before zero_field_eq (stage 0 has external_field=None)
        idx_stage0 = src.index('study.stages.add_relax(stage_id="zero_field_eq"')
        idx_bext = src.index("study.b_ext(0.0, 0.0, 0.05)")
        idx_stage1 = src.index('study.stages.add_run(stage_id="heun_run"')
        self.assertGreater(idx_bext, idx_stage0)
        self.assertLess(idx_bext, idx_stage1)
        # Critical #2: stage 1 switches to heun, stage 2 restores base rk45 before restored_rk45_run
        idx_heun = src.index('study.solver(integrator="heun", fix_dt=5e-15)')
        idx_stage2 = src.index('study.stages.add_run(stage_id="restored_rk45_run"')
        idx_rk45_restore = src.rindex('study.solver(integrator="rk45", max_err=1e-06)')
        self.assertLess(idx_heun, idx_stage1)
        self.assertGreater(idx_rk45_restore, idx_stage1)
        self.assertLess(idx_rk45_restore, idx_stage2)
        # Important #5a: alpha from doc.materials[material_ref] restored after heun_run
        self.assertIn("film.alpha = 0.002", src)
        self.assertEqual(src.count("film.alpha = 0.015"), 2)
        self.assertGreater(src.rindex("film.alpha = 0.015"), idx_stage1)
        self.assertLess(src.rindex("film.alpha = 0.015"), idx_stage2)
        # Important #5b: relax dt/max_relaxation_time_s, eigenmodes k_sampling/bc/target_frequency, frequency_response kwargs
        self.assertIn("dt=1e-14", src)
        self.assertIn("max_relaxation_time_s=5e-09", src)
        self.assertIn("target_frequency=10000000000.0", src)
        self.assertIn("k_sampling=fm.KPath(", src)
        self.assertIn('bc=fm.FloquetBC(["px"])', src)
        self.assertIn("excitation_field_au_per_m=(0.0, 1.0, 0.0)", src)
        self.assertIn('observable="susceptibility_tensor"', src)

    def test_task5_fix_round1_frozen_spins_region_vs_stage_constraints_and_crlf_mask(self) -> None:
        """Regressions for #83 Critical #3, Minor #6, Minor #7, and Task 4 Minor."""
        # 1. Critical #3: ObjectRegion uses reg.freeze_spins; whole-object attaches via stage constraints=[fm.FrozenSpins(...)]
        doc = self.authoring_doc.AuthoringDoc(
            name="frozen_spins_contract",
            surface="study",
            objects=[
                {
                    "id": "film",
                    "name": "film",
                    "role": "magnet",
                    "geometry": {"geometry_kind": "Box", "geometry_params": {"size": [50e-9, 50e-9, 5e-9]}},
                    "material": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
                    "regions": [
                        {
                            "region_id": "film:edge",
                            "name": "edge",
                            "shape": {"kind": "box", "size": [10e-9, 50e-9, 5e-9]},
                        }
                    ],
                }
            ],
            outputs={
                "magnetization_constraints": [
                    {
                        "kind": "frozen_spins",
                        "id": "freeze_edge",
                        "name": "Pinned Edge",
                        "selector": {"kind": "in_region", "object_id": "film", "region_id": "film:edge"},
                        "membership": {"kind": "static"},
                        "reference": {"kind": "initial_state"},
                        "activation": {"kind": "stage_ids", "stage_ids": ["run_1"]},
                    },
                    {
                        "kind": "frozen_spins",
                        "id": "freeze_whole",
                        "name": "Pinned Whole",
                        "selector": {"kind": "in_object", "object_id": "film"},
                        "membership": {"kind": "static"},
                        "reference": {"kind": "capture_current_at_activation"},
                        "activation": {"kind": "stage_ids", "stage_ids": ["run_1"]},
                    },
                ]
            },
            stages=[{"kind": "run", "stage_id": "run_1", "until_seconds": 1e-10}],
        )
        src = self.render.render_script_plan(self.render.build_script_plan(doc, surface="study"))
        ast.parse(src)
        _assert_world_dsl_calls_valid(self, src)
        self.assertIn('film_edge.freeze_spins(id="freeze_edge", name="Pinned Edge", reference="initial_state", membership="static", stage_ids=["run_1"])', src)
        self.assertNotIn("film.freeze_spins(", src)
        self.assertNotIn("body.freeze_spins(", src)
        self.assertIn('constraints=[fm.FrozenSpins(id="freeze_whole", selector=fm.select.in_object("film")', src)

        # Standalone outputs_monitors fragment renders whole-object all_stages constraint via
        # study.add(fm.FrozenSpins(...)) on study surface (never invalid MagnetHandle.freeze_spins),
        # and still rejects it explicitly on flat surface.
        whole_study_frag = self.render.render_domain_fragment(
            "outputs_monitors",
            {
                "magnetization_constraints": [
                    {
                        "kind": "frozen_spins",
                        "id": "bad_whole",
                        "selector": {"kind": "in_object", "object_id": "film"},
                    }
                ]
            },
            surface="study",
        )
        self.assertIn('study.add(fm.FrozenSpins(id="bad_whole", selector=fm.select.in_object("film")))', whole_study_frag)
        self.assertNotIn("film.freeze_spins(", whole_study_frag)
        with self.assertRaises(ValueError):
            self.render.render_domain_fragment(
                "outputs_monitors",
                {
                    "magnetization_constraints": [
                        {
                            "kind": "frozen_spins",
                            "id": "bad_whole",
                            "selector": {"kind": "in_object", "object_id": "film"},
                        }
                    ]
                },
                surface="flat",
            )
        # Stage-scoped non-region FrozenSpins on flat surface must also fail closed (never silently dropped)
        with self.assertRaises(ValueError):
            self.render.build_script_plan(doc, surface="flat")

        # 2. Minor #6: mask arbitrary_mask under build_fn + CRLF has clean indentation and zero bare \n
        mask_doc = self.authoring_doc.AuthoringDoc(
            name="crlf_mask",
            surface="build_fn",
            objects=[
                {
                    "id": "film",
                    "name": "film",
                    "role": "magnet",
                    "geometry": {"geometry_kind": "Box", "geometry_params": {"size": [50e-9, 50e-9, 5e-9]}},
                    "material": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
                }
            ],
            antennas={
                "mask_field_drives": [
                    {
                        "id": "ant_1",
                        "name": "ant_1",
                        "target": {"kind": "object", "object_id": "film"},
                        "shape": {"kind": "box", "size": [10e-9, 50e-9, 5e-9]},
                        "position_m": [0.0, 0.0, 0.0],
                        "frame": "local",
                        "time_origin": "stage_local",
                        "activation": {"kind": "all_time_evolution"},
                        "enabled": True,
                        "terms": [
                            {
                                "mask": {
                                    "kind": "function",
                                    "function": {
                                        "expression_version": "field_expr.v1",
                                        "name": "my_mask",
                                        "parameters": [{"name": "B0", "value": 0.001}],
                                        "outputs": ["0.0", "B0", "0.0"],
                                    },
                                }
                            }
                        ],
                    }
                ]
            },
        )
        crlf_style = self.sir.StyleHints(newline="\r\n")
        crlf_src = self.render.render_script_plan(
            self.render.build_script_plan(mask_doc, surface="build_fn", style=crlf_style)
        )
        ast.parse(crlf_src.replace("\r\n", "\n"))
        self.assertNotIn("\n", crlf_src.replace("\r\n", ""))
        self.assertIn("    ant_1 = study.add_simpleantenna.arbitrary_mask(\r\n        ", crlf_src)

        # 3. Minor #7: chained study.objects.mesh.by_id(...)(cell_size=(...)) splits at outer call
        chained_stmt = self.domains.mesh_workflow._mesh_line_to_statement(
            'study.objects.mesh.by_id("film")(cell_size=(5e-9, 5e-9, 5e-9))',
            meta=self.sir.StatementMeta(domain="mesh_workflow"),
        )
        self.assertEqual(chained_stmt.callee, 'study.objects.mesh.by_id("film")')

        # 4. Task 4 Minor: _is_outer_parenthesized handles parens inside string literals
        self.assertFalse(
            self.render._is_outer_parenthesized('(fm.Box(name="a(b")) + (fm.Box(name="c)d"))')
        )

    def test_audit_5_stage_solver_restores_default_empty_base_and_normalizes_adaptive_timestep(
        self,
    ) -> None:
        # 1. Empty base_solver: stage 0 sets local fix_dt + heun; stage 1 omits solver -> must restore default!
        payload_empty_base = {
            "base_solver": {},
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "fixed_stage",
                    "until_seconds": 1e-12,
                    "integrator": "heun",
                    "fixed_timestep": 2e-14,
                },
                {
                    "kind": "run",
                    "stage_id": "default_stage",
                    "until_seconds": 2e-12,
                },
            ],
        }
        code = self.render.render_domain_fragment("stages", payload_empty_base, surface="study")
        ast.parse(code)
        _assert_world_dsl_calls_valid(self, code)
        fixed_idx = code.index('study.solver(integrator="heun", fix_dt=2e-14)')
        stage1_idx = code.index('study.stages.add_run(stage_id="fixed_stage", until=1e-12)')
        restore_idx = code.index(
            'study.solver(integrator="auto", adaptive_timestep=fm.AdaptiveTimestep())'
        )
        stage2_idx = code.index('study.stages.add_run(stage_id="default_stage", until=2e-12)')
        self.assertLess(fixed_idx, stage1_idx)
        self.assertLess(stage1_idx, restore_idx)
        self.assertLess(restore_idx, stage2_idx)

        # 2. Integrator-only base_solver (no timestep policy): stage 0 sets fix_dt -> stage 1 clears fix_dt!
        payload_integrator_base = {
            "base_solver": {"integrator": "rk45"},
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "fixed_stage",
                    "until_seconds": 1e-12,
                    "integrator": "heun",
                    "fixed_timestep": 2e-14,
                },
                {
                    "kind": "run",
                    "stage_id": "rk45_stage",
                    "until_seconds": 2e-12,
                },
            ],
        }
        code2 = self.render.render_domain_fragment("stages", payload_integrator_base, surface="study")
        ast.parse(code2)
        _assert_world_dsl_calls_valid(self, code2)
        self.assertIn(
            'study.solver(integrator="rk45", adaptive_timestep=fm.AdaptiveTimestep())',
            code2,
        )

        # 3. Trailing stage mutating solver from empty base_solver emits end-of-sequence restore
        payload_trailing = {
            "base_solver": {},
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "only_fixed",
                    "until_seconds": 1e-12,
                    "integrator": "heun",
                    "fixed_timestep": 1e-14,
                }
            ],
        }
        code3 = self.render.render_domain_fragment("stages", payload_trailing, surface="study")
        ast.parse(code3)
        self.assertGreater(
            code3.index('study.solver(integrator="auto", adaptive_timestep=fm.AdaptiveTimestep())'),
            code3.index('study.stages.add_run(stage_id="only_fixed", until=1e-12)'),
        )

        # 4. Stringified / blank adaptive_timestep fields coerce cleanly; non-numeric raises ValueError
        payload_str_adapt = {
            "base_solver": {},
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "adapt_str",
                    "until_seconds": 1e-12,
                    "solver": {
                        "integrator": "rk45",
                        "adaptive_timestep": {
                            "atol": "1e-5",
                            "rtol": "1e-4",
                            "dt_max": "",
                            "dt_initial": None,
                        },
                    },
                }
            ],
        }
        code4 = self.render.render_domain_fragment("stages", payload_str_adapt, surface="study")
        ast.parse(code4)
        self.assertIn("fm.AdaptiveTimestep(atol=1e-05, rtol=0.0001)", code4)
        self.assertNotIn("dt_max=", code4)

        with self.assertRaises(ValueError):
            self.render.render_domain_fragment(
                "stages",
                {
                    "stages": [
                        {
                            "kind": "run",
                            "stage_id": "bad_adapt",
                            "until_seconds": 1e-12,
                            "solver": {
                                "adaptive_timestep": {"atol": "not-a-number"},
                            },
                        }
                    ]
                },
                surface="study",
            )

    def test_scene_object_notes_roundtrip_scene_to_python_to_scene(self) -> None:
        """P2 #2: SceneDocument object `notes` round-trip by stable object.id."""
        import tempfile
        from pathlib import Path
        from fullmag.runtime.loader import load_problem_from_script
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder.extractors import export_builder_draft

        doc = self.authoring_doc.AuthoringDoc(
            name="notes_meta_demo",
            surface="study",
            objects=[
                {
                    "id": "film_primary",
                    "name": "film",
                    "role": "magnet",
                    "material_ref": "mat:py",
                    "geometry": {"geometry_kind": "Box", "geometry_params": {"size": [80e-9, 60e-9, 20e-9]}},
                }
            ],
            materials={
                "mat:py": {
                    "id": "mat:py",
                    "name": "Permalloy",
                    "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.015},
                }
            },
            runtime={"backend": "fdm"},
            metadata={"scene_object_notes": {"film_primary": "calibrated permalloy film"}},
        )
        src_build_fn = self.render.render_script_plan(
            self.render.build_script_plan(doc, surface="build_fn")
        )
        ast.parse(src_build_fn)
        self.assertIn(
            '    fm.runtime_metadata("scene_object_notes", {"film_primary": "calibrated permalloy film"})',
            src_build_fn,
        )

        # Full SceneDocument -> Python -> LoadedProblem -> builder draft -> SceneDocument roundtrip.
        with tempfile.TemporaryDirectory() as tmp:
            seed_path = Path(tmp) / "seed.py"
            seed_path.write_text(
                "\n".join(
                    [
                        "import fullmag as fm",
                        'study = fm.study("notes_roundtrip")',
                        'study.engine("fdm")',
                        'film = study.geometry(fm.Box(80e-9, 60e-9, 20e-9), name="film")',
                        "film.Ms = 800e3",
                        "film.Aex = 13e-12",
                        "film.alpha = 0.015",
                        "film.m = fm.texture.uniform(1, 0, 0)",
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            loaded = load_problem_from_script(seed_path, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            obj_id = scene["objects"][0]["id"]
            scene["objects"][0]["notes"] = "calibrated permalloy film"

            rendered = self.render.render_scene_document_as_script(scene)
            ast.parse(rendered)
            self.assertIn("scene_object_notes", rendered)
            self.assertIn("calibrated permalloy film", rendered)

            rendered_path = Path(tmp) / "rendered.py"
            rendered_path.write_text(rendered, encoding="utf-8")
            reloaded = load_problem_from_script(rendered_path, lightweight_assets=True)
            rebuilt_scene = build_scene_document_from_builder(export_builder_draft(reloaded))
            self.assertEqual(rebuilt_scene["objects"][0]["id"], obj_id)
            self.assertEqual(rebuilt_scene["objects"][0].get("notes"), "calibrated permalloy film")

            # Clearing notes omits the trailer on subsequent render.
            rebuilt_scene["objects"][0]["notes"] = None
            cleared_src = self.render.render_scene_document_as_script(rebuilt_scene)
            self.assertNotIn("scene_object_notes", cleared_src)


if __name__ == "__main__":
    unittest.main()
