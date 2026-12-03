"""Unit tests for script_builder/extractors and canonical AuthoringDoc normalizers."""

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
EXTRACTORS_DIR = SCRIPT_BUILDER_DIR / "extractors"


def _sample_scene_document() -> dict[str, object]:
    return {
        "version": "scene.v2",
        "revision": 3,
        "scene": {"name": "multidomain_study"},
        "universe": {"kind": "box", "size_m": [1e-6, 1e-6, 2e-7]},
        "objects": [
            {
                "id": "mag_1",
                "name": "permalloy_strip",
                "role": "magnet",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": {"lx": 200e-9, "ly": 100e-9, "lz": 10e-9},
                },
                "material_ref": "mat:permalloy",
                "magnetization_ref": "mag:uniform_x",
                "physics_stack": [
                    {"kind": "exchange", "enabled": True, "params": None},
                    {"kind": "demag", "enabled": True, "params": None},
                ],
                "regions": [
                    {
                        "id": "reg_edge",
                        "name": "edge_region",
                        "selector": {"kind": "box", "min_m": [0.0, 0.0, 0.0], "max_m": [20e-9, 100e-9, 10e-9]},
                    }
                ],
                "object_mesh": {"hmax_m": 5e-9},
                "mesh_override": {"hmax_m": 5e-9},
            }
        ],
        "materials": [
            {
                "id": "mat:permalloy",
                "name": "permalloy",
                "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
            }
        ],
        "magnetization_assets": [
            {
                "id": "mag:uniform_x",
                "name": "uniform_x",
                "kind": "uniform",
                "direction": [1.0, 0.0, 0.0],
            }
        ],
        "couplings": [
            {
                "kind": "interlayer_exchange",
                "name": "rkky_1",
                "j_j_per_m2": -1e-3,
            }
        ],
        "current_modules": {
            "modules": [{"kind": "legacy_antenna", "name": "cpw_legacy"}],
            "excitation_analysis": {
                "source": "cpw_legacy",
                "method": "fft",
                "propagation_axis": [1.0, 0.0, 0.0],
                "k_max_rad_per_m": 5e7,
                "samples": 128,
            },
        },
        "current_transports": [
            {
                "kind": "current_transport",
                "name": "bar_current",
                "model": "ohmic_poisson",
            }
        ],
        "antenna_port_modes": [{"name": "port_1", "impedance_ohm": 50.0}],
        "antenna_field_solve_stages": [{"id": "af_1", "frequency_hz": 5e9}],
        "antenna_target_projections": [{"id": "proj_1", "target": "mag_1"}],
        "solved_antenna_drives": [{"id": "drive_1", "current_a": 1e-3}],
        "antenna_spectrum_requests": [{"id": "spec_1", "f_min_hz": 1e9, "f_max_hz": 10e9}],
        "field_drives": {
            "drives": [{"name": "rf_drive", "amplitude_t": 1e-3}],
            "mask_drives": [{"name": "mask_1", "expression": "sin(x)"}],
        },
        "monitors": {
            "planar": [{"name": "plane_z0", "axis": "z", "offset_m": 0.0}],
        },
        "spin_torques": [{"kind": "slonczewski_stt", "name": "stt_1"}],
        "spin_transports": [{"kind": "spin_drift_diffusion", "name": "sdd_1"}],
        "oersted_fields": [{"kind": "oersted_cylinder", "name": "wire_1"}],
        "elasticity_modules": [{"object_id": "mag_1", "youngs_modulus_pa": 2e11}],
        "magnetoelastic_modules": [{"object_id": "mag_1", "b1_j_per_m3": -5e6}],
        "acoustic_drives": [{"name": "saw_1", "frequency_hz": 2e9}],
        "mechanical_bcs": [{"kind": "clamped", "surface": "bottom"}],
        "selections": [{"name": "left_end", "kind": "box"}],
        "magnetization_constraints": [{"kind": "frozen_spins", "selection": "left_end"}],
        "study": {
            "backend": "fem",
            "requested_backend": "fem",
            "requested_device": "gpu",
            "requested_precision": "fp64",
            "requested_mode": "production",
            "requested_cpu_threads": 4,
            "interactive_session_requested": False,
            "wait_for_solve": True,
            "pbc": {"axes": ["periodic", "open", "open"], "demag": "open"},
            "exchange_enabled": True,
            "demag_enabled": True,
            "external_field": [0.0, 0.0, 0.05],
            "solver": {"integrator": "rk45", "max_err": "1e-6"},
            "mesh_defaults": {"hmax_m": 10e-9},
            "stages": [
                {"id": "relax_1", "kind": "relax", "label": "Equilibrium"},
                {"id": "run_1", "kind": "run", "label": "Excite", "until_seconds": "1e-9"},
            ],
            "study_pipeline": {
                "version": "study_pipeline.v1",
                "nodes": [
                    {"node_kind": "stage", "stage_kind": "relax", "id": "relax_1"},
                    {"node_kind": "stage", "stage_kind": "run", "id": "run_1"},
                ],
            },
            "table_autosave": {"table_id": "table", "every_steps": 10},
            "output_storage": {"data_format": "zarr", "cleanup": "on_success"},
            "initial_state": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
        },
        "outputs": {"save_fields": ["m"]},
    }


def _sample_builder_draft() -> dict[str, object]:
    return {
        "revision": 3,
        "study_name": "multidomain_study",
        "backend": "fem",
        "requested_backend": "fem",
        "requested_device": "gpu",
        "requested_precision": "fp64",
        "requested_mode": "production",
        "cpu_threads": 4,
        "pbc": {"axes": ["periodic", "open", "open"], "demag": "open"},
        "exchange_enabled": True,
        "demag_enabled": True,
        "external_field": [0.0, 0.0, 0.05],
        "solver": {"integrator": "rk45", "max_err": "1e-6"},
        "mesh": {"hmax_m": 10e-9},
        "universe": {"kind": "box", "size_m": [1e-6, 1e-6, 2e-7]},
        "stages": [
            {"id": "relax_1", "kind": "relax", "label": "Equilibrium"},
            {"id": "run_1", "kind": "run", "label": "Excite", "until_seconds": "1e-9"},
        ],
        "study_pipeline": {
            "version": "study_pipeline.v1",
            "nodes": [
                {"node_kind": "stage", "stage_kind": "relax", "id": "relax_1"},
                {"node_kind": "stage", "stage_kind": "run", "id": "run_1"},
            ],
        },
        "table_autosave": {"table_id": "table", "every_steps": 10},
        "output_storage": {"data_format": "zarr", "cleanup": "on_success"},
        "initial_state": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
        "geometries": [
            {
                "id": "mag_1",
                "name": "permalloy_strip",
                "role": "magnet",
                "geometry_kind": "Box",
                "geometry_params": {"lx": 200e-9, "ly": 100e-9, "lz": 10e-9},
                "material_name": "permalloy",
                "material": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.01},
                "object_regions": [
                    {
                        "id": "reg_edge",
                        "name": "edge_region",
                        "selector": {"kind": "box", "min_m": [0.0, 0.0, 0.0], "max_m": [20e-9, 100e-9, 10e-9]},
                    }
                ],
                "mesh": {"hmax_m": 5e-9},
            }
        ],
        "couplings": [
            {"kind": "interlayer_exchange", "name": "rkky_1", "j_j_per_m2": -1e-3}
        ],
        "current_modules": [
            {"kind": "legacy_antenna", "name": "cpw_legacy"},
            {"kind": "current_transport", "name": "bar_current", "model": "ohmic_poisson"},
        ],
        "excitation_analysis": {
            "source": "cpw_legacy",
            "method": "fft",
            "propagation_axis": [1.0, 0.0, 0.0],
            "k_max_rad_per_m": 5e7,
            "samples": 128,
        },
        "antenna_port_modes": [{"name": "port_1", "impedance_ohm": 50.0}],
        "antenna_field_solve_stages": [{"id": "af_1", "frequency_hz": 5e9}],
        "antenna_target_projections": [{"id": "proj_1", "target": "mag_1"}],
        "solved_antenna_drives": [{"id": "drive_1", "current_a": 1e-3}],
        "antenna_spectrum_requests": [{"id": "spec_1", "f_min_hz": 1e9, "f_max_hz": 10e9}],
        "field_drives": [{"name": "rf_drive", "amplitude_t": 1e-3}],
        "mask_field_drives": [{"name": "mask_1", "expression": "sin(x)"}],
        "planar_monitors": [{"name": "plane_z0", "axis": "z", "offset_m": 0.0}],
        "spin_torques": [{"kind": "slonczewski_stt", "name": "stt_1"}],
        "spin_transports": [{"kind": "spin_drift_diffusion", "name": "sdd_1"}],
        "oersted_terms": [{"kind": "oersted_cylinder", "name": "wire_1"}],
        "elasticity_modules": [{"object_id": "mag_1", "youngs_modulus_pa": 2e11}],
        "magnetoelastic_modules": [{"object_id": "mag_1", "b1_j_per_m3": -5e6}],
        "acoustic_drives": [{"name": "saw_1", "frequency_hz": 2e9}],
        "mechanical_bcs": [{"kind": "clamped", "surface": "bottom"}],
        "selections": [{"name": "left_end", "kind": "box"}],
        "magnetization_constraints": [{"kind": "frozen_spins", "selection": "left_end"}],
    }


def _import_authoring_doc():
    """Import authoring_doc cleanly in both full pytest and stdlib-only host runs."""
    fqname = "fullmag.runtime.script_builder.authoring_doc"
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
        # Host stdlib fallback: provide minimal model stubs only for types not
        # exercised by pure dict normalization when numpy is unavailable.
        for pkg_name, pkg_path in (
            ("fullmag", PACKAGE_SRC / "fullmag"),
            ("fullmag.model", PACKAGE_SRC / "fullmag" / "model"),
            ("fullmag.runtime", PACKAGE_SRC / "fullmag" / "runtime"),
            ("fullmag.runtime.script_builder", SCRIPT_BUILDER_DIR),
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

        spec = importlib.util.spec_from_file_location(
            fqname, SCRIPT_BUILDER_DIR / "authoring_doc.py"
        )
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        sys.modules[fqname] = module
        spec.loader.exec_module(module)
        return module


class ExtractorPackageLayoutTests(unittest.TestCase):
    def test_extractors_package_files_exist_and_have_valid_syntax(self) -> None:
        expected = (
            "__init__.py",
            "extract_problem.py",
            "extract_stages.py",
            "extract_geometry.py",
            "extract_physics.py",
        )
        for name in expected:
            path = EXTRACTORS_DIR / name
            self.assertTrue(path.is_file(), f"Missing extractor module: {path}")
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            for node in ast.walk(tree):
                if isinstance(node, ast.ImportFrom):
                    mod = node.module or ""
                    self.assertNotIn(
                        "_legacy",
                        mod,
                        f"{name} must not depend on _legacy ({mod!r} L{node.lineno})",
                    )
                    self.assertNotIn(
                        "scene_document",
                        mod,
                        f"{name} must not import scene_document ({mod!r} L{node.lineno})",
                    )
                elif isinstance(node, ast.Import):
                    for alias in node.names:
                        self.assertNotIn("_legacy", alias.name)
                        self.assertNotIn("scene_document", alias.name)

    def test_legacy_delegates_extracted_entrypoints_without_redefining_them(self) -> None:
        legacy_path = SCRIPT_BUILDER_DIR / "_legacy.py"
        self.assertFalse(
            legacy_path.exists(),
            "_legacy.py has been deleted in Plan B Task 6; all extractors live in extractors/",
        )


class AuthoringDocNormalizerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.adoc = _import_authoring_doc()

    def test_authoring_doc_from_scene_document_preserves_all_domains(self) -> None:
        scene = _sample_scene_document()
        doc = self.adoc.authoring_doc_from_scene_document(scene)

        self.assertIsInstance(doc, self.adoc.AuthoringDoc)
        self.assertEqual(doc.name, "multidomain_study")
        self.assertEqual(doc.source_kind, "scene_document")
        self.assertEqual(len(doc.objects), 1)
        self.assertEqual(doc.objects[0]["id"], "mag_1")
        self.assertIn("mat:permalloy", doc.materials)
        self.assertEqual(doc.materials["mat:permalloy"]["properties"]["Ms"], 800e3)
        self.assertEqual(len(doc.regions), 1)
        self.assertEqual(doc.regions[0]["id"], "reg_edge")
        self.assertEqual(doc.regions[0]["owner_object_id"], "mag_1")
        self.assertEqual(len(doc.couplings), 1)
        self.assertEqual(len(doc.antennas["port_modes"]), 1)
        self.assertEqual(len(doc.antennas["field_solve_stages"]), 1)
        self.assertEqual(len(doc.antennas["target_projections"]), 1)
        self.assertEqual(len(doc.antennas["solved_drives"]), 1)
        self.assertEqual(len(doc.antennas["spectrum_requests"]), 1)
        self.assertEqual(len(doc.antennas["field_drives"]), 1)
        self.assertEqual(len(doc.antennas["mask_field_drives"]), 1)
        self.assertEqual(len(doc.antennas["excitation_analysis"]), 1)
        self.assertEqual(doc.antennas["excitation_analysis"][0]["source"], "cpw_legacy")
        self.assertEqual(len(doc.transports["current_modules"]), 1)
        self.assertEqual(len(doc.transports["current_transports"]), 1)
        self.assertEqual(len(doc.transports["spin_transports"]), 1)
        self.assertEqual(len(doc.transports["spin_torques"]), 1)
        self.assertEqual(len(doc.transports["oersted_fields"]), 1)
        self.assertEqual(len(doc.mechanics["elasticity_modules"]), 1)
        self.assertEqual(len(doc.mechanics["magnetoelastic_modules"]), 1)
        self.assertEqual(len(doc.mechanics["acoustic_drives"]), 1)
        self.assertEqual(len(doc.mechanics["mechanical_bcs"]), 1)
        self.assertEqual(doc.mesh["global_mesh"], {"hmax_m": 10e-9})
        self.assertEqual(doc.mesh["per_object"], {"mag_1": {"hmax_m": 5e-9}})
        self.assertEqual(len(doc.stages), 2)
        self.assertEqual(doc.execution_intent["requested_backend"], "fem")
        self.assertEqual(doc.execution_intent["requested_device"], "gpu")
        self.assertEqual(doc.execution_intent["requested_precision"], "fp64")
        self.assertEqual(doc.execution_intent["requested_mode"], "production")
        self.assertEqual(doc.execution_intent["requested_cpu_threads"], 4)
        self.assertEqual(
            doc.runtime["pbc"],
            {"axes": ["periodic", "open", "open"], "demag": "open"},
        )
        self.assertEqual(doc.solver["integrator"], "rk45")
        self.assertEqual(len(doc.outputs["monitors"]), 1)
        self.assertEqual(doc.outputs["monitors"][0]["name"], "plane_z0")

    def test_authoring_doc_from_builder_draft_matches_scene_document_across_domains(self) -> None:
        scene_doc = self.adoc.authoring_doc_from_scene_document(_sample_scene_document())
        draft_doc = self.adoc.authoring_doc_from_builder_draft(
            _sample_builder_draft(),
            overrides={
                "external_field": [0.0, 0.0, 0.1],
                "runtime_selection": {
                    "device": "cpu",
                    "precision": "single",
                    "cpu_threads": 8,
                    "parallel_execution": {"mode": "shared_memory"},
                },
            },
        )

        self.assertEqual(draft_doc.name, scene_doc.name)
        self.assertEqual(len(draft_doc.objects), len(scene_doc.objects))
        self.assertEqual(draft_doc.materials.keys(), scene_doc.materials.keys())
        self.assertEqual(draft_doc.regions, scene_doc.regions)
        self.assertEqual(draft_doc.couplings, scene_doc.couplings)
        self.assertEqual(draft_doc.antennas, scene_doc.antennas)
        self.assertEqual(draft_doc.transports, scene_doc.transports)
        self.assertEqual(draft_doc.mechanics, scene_doc.mechanics)
        self.assertEqual(draft_doc.mesh["global_mesh"], scene_doc.mesh["global_mesh"])
        self.assertEqual(draft_doc.mesh["per_object"], scene_doc.mesh["per_object"])
        self.assertEqual(draft_doc.stages, scene_doc.stages)
        self.assertEqual(draft_doc.outputs["monitors"], scene_doc.outputs["monitors"])
        self.assertEqual(
            draft_doc.execution_intent["requested_backend"],
            scene_doc.execution_intent["requested_backend"],
        )
        # runtime_selection overrides take precedence over base draft
        self.assertEqual(draft_doc.execution_intent["requested_device"], "cpu")
        self.assertEqual(draft_doc.execution_intent["requested_precision"], "single")
        self.assertEqual(draft_doc.execution_intent["requested_cpu_threads"], 8)
        self.assertEqual(
            draft_doc.execution_intent["parallel_execution"],
            {"mode": "shared_memory"},
        )
        self.assertEqual(draft_doc.runtime["external_field"], [0.0, 0.0, 0.1])

    def test_authoring_doc_from_scene_document_enforces_dmi_exclusivity(self) -> None:
        scene = _sample_scene_document()
        scene["study"]["rotated_interfacial_dmi"] = 1e-3  # type: ignore[index]
        scene["objects"][0]["physics_stack"].append(  # type: ignore[index]
            {
                "kind": "interfacial_dmi",
                "enabled": True,
                "params": {"dind": 1e-3, "interface_normal": [0.0, 0.0, 1.0]},
            }
        )
        with self.assertRaises(ValueError):
            self.adoc.authoring_doc_from_scene_document(scene)

    def test_authoring_doc_from_loaded_problem_executes_surface_signature_correctly(self) -> None:
        self.assertTrue(callable(self.adoc.authoring_doc_from_loaded_problem))
        self.assertIn("authoring_doc_from_loaded_problem", self.adoc.__all__)
        self.assertIn("authoring_doc_from_scene_document", self.adoc.__all__)

        # Execute the real authoring_doc_from_loaded_problem function body from
        # extract_problem.py against the exact _script_api_surface(problem, *, overrides=...)
        # signature to prevent positional-argument TypeError regressions.
        extract_problem_src = (EXTRACTORS_DIR / "extract_problem.py").read_text(
            encoding="utf-8"
        )
        extract_problem_tree = ast.parse(extract_problem_src)
        fn_node = next(
            n
            for n in extract_problem_tree.body
            if isinstance(n, ast.FunctionDef)
            and n.name == "authoring_doc_from_loaded_problem"
        )
        fn_src = ast.get_source_segment(extract_problem_src, fn_node)
        assert fn_src is not None

        extract_geometry_src = (EXTRACTORS_DIR / "extract_geometry.py").read_text(
            encoding="utf-8"
        )
        geom_tree = ast.parse(extract_geometry_src)
        surface_node = next(
            n
            for n in geom_tree.body
            if isinstance(n, ast.FunctionDef) and n.name == "_script_api_surface"
        )
        self.assertEqual(len(surface_node.args.args), 1)
        self.assertEqual([a.arg for a in surface_node.args.kwonlyargs], ["overrides"])

        captured_calls: list[tuple[object, object]] = []

        def _strict_script_api_surface(problem, *, overrides=None):
            captured_calls.append((problem, overrides))
            return "study"

        ns: dict[str, object] = {
            "Mapping": dict,
            "LoadedProblem": object,
            "AuthoringDoc": self.adoc.AuthoringDoc,
            "export_builder_draft": lambda loaded, *, replay_initial_magnetization=True: _sample_builder_draft(),
            "_builder_base_problem": lambda loaded: "stub_base_problem",
            "_script_api_surface": _strict_script_api_surface,
            "authoring_doc_from_builder_draft": self.adoc.authoring_doc_from_builder_draft,
        }
        exec(compile(fn_src, str(EXTRACTORS_DIR / "extract_problem.py"), "exec"), ns)
        fn = ns["authoring_doc_from_loaded_problem"]
        doc = fn(
            object(),
            overrides={"runtime_selection": {"device": "cpu", "cpu_threads": 2}},
        )
        self.assertIsInstance(doc, self.adoc.AuthoringDoc)
        self.assertEqual(doc.surface, "study")
        self.assertEqual(doc.source_kind, "loaded_problem")
        self.assertEqual(doc.execution_intent["requested_device"], "cpu")
        self.assertEqual(doc.execution_intent["requested_cpu_threads"], 2)
        self.assertEqual(
            captured_calls,
            [("stub_base_problem", {"runtime_selection": {"device": "cpu", "cpu_threads": 2}})],
        )


if __name__ == "__main__":
    unittest.main()
