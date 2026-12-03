"""Compatibility and import-cycle guard tests for the modular script_builder package."""

from __future__ import annotations

import ast
import itertools
import os
import subprocess
import sys
from pathlib import Path

import pytest


PACKAGE_SRC = Path(__file__).resolve().parents[1] / "src"
REPO_ROOT = Path(__file__).resolve().parents[3]
RUNTIME_DIR = PACKAGE_SRC / "fullmag" / "runtime"
SCRIPT_BUILDER_PACKAGE_DIR = RUNTIME_DIR / "script_builder"
LEGACY_MONOLITH_FILE = RUNTIME_DIR / "script_builder.py"
SCENE_DOCUMENT_FILE = RUNTIME_DIR / "scene_document.py"

PUBLIC_EXPORTS = (
    "AuthoringDoc",
    "DEFAULT_ADAPTIVE_ATOL",
    "DEFAULT_ADAPTIVE_DT_MIN",
    "DOMAIN_EMITTERS",
    "PinnedFemMeshSourceOutsideRoot",
    "ScriptPlan",
    "StyleHints",
    "authoring_doc_from_builder_draft",
    "authoring_doc_from_loaded_problem",
    "authoring_doc_from_scene_document",
    "build_script_plan",
    "export_builder_draft",
    "export_study_pipeline_document",
    "materialize_loaded_problem",
    "render_domain_fragment",
    "render_domain_fragment_payload",
    "render_loaded_problem_as_flat_script",
    "render_loaded_problem_as_script",
    "render_scene_document_as_script",
    "render_script_plan",
    "resolve_pinned_fem_mesh_source",
    "rewrite_loaded_problem_script",
)

RETIRED_PRIVATE_SHIMS = (
    "_MaskAntennaRenderer",
    "_canonical_function_ir",
    "_enabled_scene_stages",
    "_export_fem_demag_solver_policy",
    "_export_geometry_descriptor",
    "_export_geometry_entry",
    "_export_geometry_kind_params",
    "_export_spin_torque_entry",
    "_fem_demag_solver_policy_from_value",
    "_library_call_runs",
    "_mask_library_imports",
    "_omit_scene_mesh_editor_defaults",
    "_render_antenna_field_solve_definition_expr",
    "_render_antenna_layout_expr",
    "_render_antenna_port_mode_payload_line",
    "_render_antenna_spectrum_request_expr",
    "_render_current_modules",
    "_render_current_transport_payload",
    "_render_external_lead_preparation_payload",
    "_render_fem_demag_solver_call",
    "_render_field_drives",
    "_render_geometry_expr",
    "_render_geometry_expr_from_override",
    "_render_mask_function_def",
    "_render_object_id_mesh_workflow",
    "_render_oersted_terms",
    "_render_output_storage",
    "_render_preset_texture_expr",
    "_render_scene_stage_autosave_suffix",
    "_render_scene_stage_bootstrap",
    "_render_shape_expression",
    "_render_solved_antenna_drive_expr",
    "_render_spin_torques",
    "_render_spin_transports",
    "_render_stage_autosave",
    "_render_texture_factory_call",
    "_requested_sampling_period_from_ir",
    "_scene_antenna_stage_sequence",
    "_source_preparation_capture_records",
    "_source_preparation_from_capture",
    "_stage_signature",
    "_study_global_mesh_config",
)


def _subprocess_env() -> dict[str, str]:
    env = dict(os.environ)
    existing = env.get("PYTHONPATH", "")
    src_str = str(PACKAGE_SRC)
    env["PYTHONPATH"] = f"{src_str}{os.pathsep}{existing}" if existing else src_str
    return env


def test_script_builder_is_a_package_with_authoring_doc() -> None:
    assert not LEGACY_MONOLITH_FILE.exists(), (
        "Monolithic script_builder.py must be replaced by the script_builder/ package"
    )
    assert (SCRIPT_BUILDER_PACKAGE_DIR / "__init__.py").is_file()
    assert (SCRIPT_BUILDER_PACKAGE_DIR / "authoring_doc.py").is_file()

    import fullmag.runtime.script_builder as sb
    import fullmag.runtime.script_builder.authoring_doc as authoring_doc

    assert hasattr(sb, "__path__")
    assert Path(sb.__file__).name == "__init__.py"
    for name in (
        "AuthoringDoc",
        "canonical_material_constitutive_hint",
        "decode_conservative_current_source",
        "decode_external_lead_preparation",
        "scene_pbc_from_ir",
        "validate_physics_stack_compatibility",
    ):
        assert hasattr(authoring_doc, name), f"authoring_doc missing {name}"


@pytest.mark.parametrize(
    "module_name",
    [
        "fullmag.runtime.script_builder",
        "fullmag.runtime.scene_document",
        "fullmag.runtime.scene_document_ir",
        "fullmag.runtime.script_builder.authoring_doc",
    ],
)
def test_independent_subprocess_import_of_runtime_module(module_name: str) -> None:
    result = subprocess.run(
        [sys.executable, "-B", "-c", f"import {module_name}"],
        env=_subprocess_env(),
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, (
        f"Importing {module_name} in a fresh subprocess failed:\n"
        f"STDOUT:\n{result.stdout}\nSTDERR:\n{result.stderr}"
    )


@pytest.mark.parametrize(
    "import_order",
    list(
        itertools.permutations(
            [
                "fullmag.runtime.script_builder",
                "fullmag.runtime.scene_document",
                "fullmag.runtime.scene_document_ir",
            ]
        )
    ),
)
def test_all_import_orders_succeed_in_fresh_subprocess(
    import_order: tuple[str, str, str],
) -> None:
    snippet = "; ".join(f"import {name}" for name in import_order)
    result = subprocess.run(
        [sys.executable, "-B", "-c", snippet],
        env=_subprocess_env(),
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, (
        f"Import order {import_order} failed:\n"
        f"STDOUT:\n{result.stdout}\nSTDERR:\n{result.stderr}"
    )


def test_public_exports_only_and_private_shims_are_retired() -> None:
    import fullmag.runtime.script_builder as sb

    for name in PUBLIC_EXPORTS:
        assert name in sb.__all__, f"{name} missing from script_builder.__all__"
        assert getattr(sb, name, None) is not None, f"{name} missing on script_builder"

    # Zero private symbols in __all__, __dict__, or dir(sb), and no _COMPAT_PRIVATE_EXPORTS / __getattr__ shim
    assert all(not name.startswith("_") for name in sb.__all__), (
        f"Private entries leaked into script_builder.__all__: "
        f"{[n for n in sb.__all__ if n.startswith('_')]}"
    )
    assert not hasattr(sb, "_COMPAT_PRIVATE_EXPORTS"), (
        "_COMPAT_PRIVATE_EXPORTS must be retired from script_builder.__init__"
    )
    assert "__getattr__" not in sb.__dict__, (
        "Legacy __getattr__ compatibility shim must be removed from script_builder.__init__"
    )
    leaked_attrs = sorted(
        name for name in set(dir(sb)) | set(sb.__dict__)
        if name.startswith("_") and not name.startswith("__")
    )
    assert not leaked_attrs, f"Private shim attributes leaked on script_builder: {leaked_attrs}"

    assert len(RETIRED_PRIVATE_SHIMS) == 42
    for name in RETIRED_PRIVATE_SHIMS:
        assert not hasattr(sb, name), f"Retired private shim {name} still exposed on script_builder"
        with pytest.raises(AttributeError):
            getattr(sb, name)


def test_zero_callers_import_private_symbols_from_top_level_script_builder() -> None:
    roots = [Path(__file__).resolve().parents[1]]
    scripts_dir = REPO_ROOT / "scripts"
    if scripts_dir.is_dir():
        roots.append(scripts_dir)

    offenders: list[str] = []
    for root in roots:
        for py_file in sorted(root.rglob("*.py")):
            if "__pycache__" in py_file.parts:
                continue
            source = py_file.read_text(encoding="utf-8", errors="ignore")
            if "script_builder" not in source:
                continue
            tree = ast.parse(source, filename=str(py_file))
            aliases: set[str] = set()
            for node in ast.walk(tree):
                if isinstance(node, ast.ImportFrom):
                    mod = node.module or ""
                    if mod == "fullmag.runtime.script_builder" or (
                        mod == "script_builder" and node.level > 0
                    ):
                        priv = [
                            alias.name
                            for alias in node.names
                            if alias.name.startswith("_")
                        ]
                        if priv:
                            offenders.append(f"{py_file}:{node.lineno}: imports {priv}")
                    elif mod == "fullmag.runtime":
                        for alias in node.names:
                            if alias.name == "script_builder":
                                aliases.add(alias.asname or alias.name)
                elif isinstance(node, ast.Import):
                    for alias in node.names:
                        if alias.name == "fullmag.runtime.script_builder":
                            aliases.add(alias.asname or alias.name)
            if aliases:
                for node in ast.walk(tree):
                    if (
                        isinstance(node, ast.Attribute)
                        and isinstance(node.value, ast.Name)
                        and node.value.id in aliases
                        and node.attr.startswith("_")
                        and not node.attr.startswith("__")
                    ):
                        offenders.append(
                            f"{py_file}:{node.lineno}: accesses {node.value.id}.{node.attr}"
                        )
    assert not offenders, (
        "Private symbols must be imported from canonical script_builder submodules, not top-level "
        f"script_builder:\n" + "\n".join(offenders)
    )


def test_scene_document_and_script_builder_have_acyclic_import_graph() -> None:
    scene_tree = ast.parse(
        SCENE_DOCUMENT_FILE.read_text(encoding="utf-8"),
        filename=str(SCENE_DOCUMENT_FILE),
    )
    for node in ast.walk(scene_tree):
        if isinstance(node, ast.Import):
            for alias in node.names:
                assert not alias.name.startswith("fullmag.runtime.script_builder"), (
                    f"scene_document.py must not import {alias.name} directly (line {node.lineno})"
                )
        elif isinstance(node, ast.ImportFrom):
            mod = node.module or ""
            if mod == "fullmag.runtime" or (node.level > 0 and mod in ("", "runtime")):
                for alias in node.names:
                    assert alias.name != "script_builder", (
                        f"scene_document.py must not import script_builder (line {node.lineno})"
                    )
            if "script_builder" in mod:
                assert mod == "fullmag.runtime.script_builder.authoring_doc", (
                    f"scene_document.py may only import the leaf authoring_doc module, "
                    f"found {mod!r} at line {node.lineno}"
                )

    authoring_doc_file = SCRIPT_BUILDER_PACKAGE_DIR / "authoring_doc.py"
    authoring_tree = ast.parse(
        authoring_doc_file.read_text(encoding="utf-8"),
        filename=str(authoring_doc_file),
    )
    for node in ast.walk(authoring_tree):
        if isinstance(node, ast.ImportFrom):
            mod = node.module or ""
            assert "scene_document" not in mod, (
                f"authoring_doc.py must not import scene_document ({mod!r} at line {node.lineno})"
            )
            assert "_legacy" not in mod, (
                f"authoring_doc.py must not import _legacy ({mod!r} at line {node.lineno})"
            )
            assert "fullmag.runtime.loader" not in mod, (
                f"authoring_doc.py must not import loader ({mod!r} at line {node.lineno})"
            )
        elif isinstance(node, ast.Import):
            for alias in node.names:
                assert "scene_document" not in alias.name
                assert "_legacy" not in alias.name

    init_file = SCRIPT_BUILDER_PACKAGE_DIR / "__init__.py"
    init_tree = ast.parse(
        init_file.read_text(encoding="utf-8"),
        filename=str(init_file),
    )
    for node in ast.walk(init_tree):
        if isinstance(node, ast.ImportFrom):
            mod = node.module or ""
            assert "scene_document" not in mod, (
                f"script_builder/__init__.py must not import scene_document (line {node.lineno})"
            )
        elif isinstance(node, ast.Import):
            for alias in node.names:
                assert "scene_document" not in alias.name

    # Top-level imports of any eagerly loaded script_builder submodule must never
    # import scene_document or scene_document_ir (prevents parent-package cycles
    # when scene_document imports script_builder.authoring_doc).
    for submodule_file in sorted(SCRIPT_BUILDER_PACKAGE_DIR.rglob("*.py")):
        if "__pycache__" in submodule_file.parts:
            continue
        sub_tree = ast.parse(
            submodule_file.read_text(encoding="utf-8"),
            filename=str(submodule_file),
        )
        for node in sub_tree.body:
            if isinstance(node, ast.ImportFrom):
                mod = node.module or ""
                assert "scene_document" not in mod, (
                    f"{submodule_file.name} must not have top-level scene_document import "
                    f"({mod!r} at line {node.lineno})"
                )
            elif isinstance(node, ast.Import):
                for alias in node.names:
                    assert "scene_document" not in alias.name, (
                        f"{submodule_file.name} must not have top-level scene_document import "
                        f"({alias.name!r} at line {node.lineno})"
                    )


def test_scene_document_reexports_lifted_decoders_from_authoring_doc() -> None:
    import fullmag.runtime.scene_document as scene_document
    import fullmag.runtime.script_builder.authoring_doc as authoring_doc

    assert scene_document._scene_pbc_from_ir is authoring_doc.scene_pbc_from_ir
    assert scene_document._scene_pbc_to_ir is authoring_doc.scene_pbc_to_ir
    assert (
        scene_document._decode_conservative_current_source
        is authoring_doc.decode_conservative_current_source
    )
    assert (
        scene_document._decode_external_lead_preparation
        is authoring_doc.decode_external_lead_preparation
    )
    assert (
        scene_document.canonical_material_constitutive_hint
        is authoring_doc.canonical_material_constitutive_hint
    )
    assert (
        scene_document.validate_physics_stack_compatibility
        is authoring_doc.validate_physics_stack_compatibility
    )


def test_authoring_doc_dataclass_and_lifted_validators_behavior() -> None:
    from fullmag.runtime.script_builder.authoring_doc import (
        AuthoringDoc,
        scene_pbc_from_ir,
        validate_physics_stack_compatibility,
    )

    doc = AuthoringDoc()
    for field_name in (
        "objects",
        "materials",
        "regions",
        "couplings",
        "antennas",
        "transports",
        "mechanics",
        "mesh",
        "stages",
        "execution_intent",
    ):
        assert hasattr(doc, field_name), f"AuthoringDoc missing field {field_name}"

    pbc = scene_pbc_from_ir({"axes": ["periodic", "open", "open"], "demag": "open"})
    assert pbc is not None
    assert pbc.axes == (True, False, False)
    assert pbc.demag == "open"
    assert pbc.image_counts is None

    # Rotated interfacial DMI cannot coexist with object-scoped interfacial DMI.
    with pytest.raises(ValueError, match="rotated_interfacial_dmi"):
        validate_physics_stack_compatibility(
            [
                {
                    "id": "mag_1",
                    "role": "magnet",
                    "physics_stack": [
                        {"kind": "exchange", "enabled": True, "params": None},
                        {"kind": "demag", "enabled": True, "params": None},
                        {
                            "kind": "interfacial_dmi",
                            "enabled": True,
                            "params": {"dind": 1e-3, "interface_normal": [0.0, 0.0, 1.0]},
                        },
                    ],
                }
            ],
            rotated_interfacial_dmi=1e-3,
            exchange_enabled=True,
        )

    # Open magnetic boundaries require Exchange when rotated interfacial DMI is nonzero.
    with pytest.raises(ValueError, match="requires Exchange"):
        validate_physics_stack_compatibility(
            [{"id": "mag_1", "role": "magnet", "physics_stack": []}],
            rotated_interfacial_dmi=1e-3,
            exchange_enabled=False,
            pbc={"axes": ["periodic", "open", "open"], "demag": "open"},
        )

    # Fully periodic 3D PBC has no open magnetic boundary and does not raise.
    assert (
        validate_physics_stack_compatibility(
            [{"id": "mag_1", "role": "magnet", "physics_stack": []}],
            rotated_interfacial_dmi=1e-3,
            exchange_enabled=False,
            pbc={"axes": ["periodic", "periodic", "periodic"], "demag": "open"},
        )
        is None
    )
