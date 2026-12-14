"""Corpus verification and Fullmag DSL compliance tests for the MuMax3 (.mx3) importer."""

from __future__ import annotations

import ast
import copy
import json
import math
import os
import re
import subprocess
import sys
import unittest
from pathlib import Path
from typing import Any


def _find_stage_root() -> Path:
    here = Path(__file__).resolve()
    for parent in here.parents:
        if (parent / "packages" / "fullmag-py" / "src" / "fullmag" / "importers").is_dir():
            return parent
    raise RuntimeError(f"Could not locate Fullmag stage root from {here}")


def _find_main_repo_root(stage_root: Path) -> Path:
    for candidate in [stage_root, *stage_root.parents]:
        if (candidate / "external_solvers" / "3" / "test").is_dir():
            return candidate
    proc = subprocess.run(
        ["git", "-C", str(stage_root), "rev-parse", "--git-common-dir"],
        check=True,
        capture_output=True,
        text=True,
    )
    common_dir = Path(proc.stdout.strip())
    if not common_dir.is_absolute():
        common_dir = (stage_root / common_dir).resolve()
    repo_root = common_dir.parent
    if not (repo_root / "external_solvers" / "3" / "test").is_dir():
        raise RuntimeError(f"Could not locate external_solvers/3 under {repo_root}")
    return repo_root


STAGE_ROOT = _find_stage_root()
MAIN_REPO_ROOT = _find_main_repo_root(STAGE_ROOT)
PY_SRC_DIR = STAGE_ROOT / "packages" / "fullmag-py" / "src"
IMPORTERS_DIR = PY_SRC_DIR / "fullmag" / "importers"

try:
    import numpy as _np  # noqa: F401

    if str(PY_SRC_DIR) not in sys.path:
        sys.path.insert(0, str(PY_SRC_DIR))
    from fullmag._core import validate_ir as _validate_ir
    from fullmag.runtime.loader import load_problem_from_script as _load_problem_from_script
    from fullmag.runtime.output_storage_lowering import (
        configure_problem_ir_autosave as _configure_problem_ir_autosave,
    )

    _HAS_IR_LOADER = True
except Exception:  # noqa: BLE001
    _validate_ir = None
    _load_problem_from_script = None
    _configure_problem_ir_autosave = None
    _HAS_IR_LOADER = False
MX3_PKG_DIR = IMPORTERS_DIR / "mx3"
MUMAX_ROOT = MAIN_REPO_ROOT / "external_solvers" / "3"
MUMAX_TEST_DIR = MUMAX_ROOT / "test"
MUMAX_BENCH_FILE = MUMAX_ROOT / "bench" / "bench.mx3"

FULLMAG_REPO_MX3_FILES = [
    MAIN_REPO_ROOT / "apps/control-room/src/modules/start/model/__fixtures__/mx3/anisotropic_film.mx3",
    MAIN_REPO_ROOT / "apps/control-room/src/modules/start/model/__fixtures__/mx3/spin_torque_sweep.mx3",
    MAIN_REPO_ROOT / "apps/control-room/src/modules/start/model/__fixtures__/mx3/standardproblem4.mx3",
    MAIN_REPO_ROOT / "apps/control-room/src/modules/start/model/__fixtures__/mx3/uniform_relax.mx3",
    MAIN_REPO_ROOT / "docs/diagnostics/viewport-2d-mumax3-parity-2026-10-28/mumax3-vortex-initial.mx3",
    MAIN_REPO_ROOT / "tests/fem_fdm_mumax3_sinc_layer/mumax3_case.mx3",
    MAIN_REPO_ROOT / "tests/fem_fdm_mumax3_sinc_layer/mumax3_demag_static_probe.mx3",
    MAIN_REPO_ROOT / "tests/fem_fdm_mumax3_sinc_layer/mumax3_relax_case.mx3",
    MAIN_REPO_ROOT / "tests/standard_problems/transport/racetrack_m1_v1/mumax/common_limit.mx3",
]

FORK_ONLY_REFS = [
    "origin/master:test/abc_layers.mx3",
    "origin/master:test/skyrmionposition.mx3",
]

DISALLOWED_REGION_SHAPES = {
    "Ellipse",
    "Cone",
    "Torus",
    "PolygonPrism",
    "Xor",
    "Transform",
    "SlicePlane",
    "Array3D",
}

FORBIDDEN_FIELD_SAVE_NAMES = {
    "B_eff",
    "B_demag",
    "B_exch",
    "B_ext",
    "B_anis",
    "Edens_total",
    "Edens_exch",
    "Edens_demag",
    "Edens_anis",
    "Edens_Zeeman",
}

FORBIDDEN_TABLEADD_STRINGS = {
    "E_ex",
    "e_ex",
    "E_exch",
    "E_demag",
    "e_demag",
    "E_ext",
    "e_ext",
    "E_Zeeman",
    "E_ani",
    "e_ani",
    "E_anis",
    "E_dmi",
    "e_dmi",
    "E_total",
    "e_total",
    "B_ext",
    "maxTorque",
    "max_torque",
}


def _import_mx3():
    if str(IMPORTERS_DIR) not in sys.path:
        sys.path.insert(0, str(IMPORTERS_DIR))
    import mx3  # type: ignore[import-not-found]

    return mx3


def _const_number(node: ast.AST | None) -> float | None:
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)) and not isinstance(node.value, bool):
        return float(node.value)
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        inner = _const_number(node.operand)
        return -inner if inner is not None else None
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.UAdd):
        return _const_number(node.operand)
    return None


def _const_str(node: ast.AST | None) -> str | None:
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return node.value
    return None


def _call_name(node: ast.Call) -> str:
    if isinstance(node.func, ast.Name):
        return node.func.id
    if isinstance(node.func, ast.Attribute):
        return node.func.attr
    return ""


def _full_attr_chain(node: ast.AST) -> str:
    parts: list[str] = []
    cur = node
    while isinstance(cur, ast.Attribute):
        parts.append(cur.attr)
        cur = cur.value
    if isinstance(cur, ast.Name):
        parts.append(cur.id)
    return ".".join(reversed(parts))


def _audit_ir_sampling_contract(
    ir: dict[str, Any],
    prefix: str,
    errors: list[str],
    *,
    stage_idx: int,
    until_seconds: float | None,
    is_action: bool = False,
) -> None:
    """Enforce Fullmag relaxation vs time-evolution sampling, lowered stage_autosave, and core IR checks."""
    study = ir.get("study") or {}
    study_kind = study.get("kind")
    sampling = study.get("sampling") or {}
    ta = sampling.get("table_autosave")
    if isinstance(ta, dict):
        es = ta.get("every_steps")
        sp = ta.get("sample_period_s")
        has_steps = isinstance(es, int) and not isinstance(es, bool) and es > 0
        if study_kind == "relaxation" and (not has_steps or sp is not None):
            errors.append(
                f"{prefix}: relaxation table_autosave must use every_steps without sample_period_s, got {ta!r}"
            )
        if study_kind != "relaxation" and es is not None:
            errors.append(f"{prefix}: non-relaxation table_autosave cannot use every_steps, got {ta!r}")
    if study_kind == "relaxation":
        for out in sampling.get("outputs") or []:
            if isinstance(out, dict) and out.get("kind") in {"field", "snapshot", "scalar"}:
                errors.append(f"{prefix}: relaxation sampling.outputs must not include periodic output {out!r}")

    metadata = (ir.get("problem_meta") or {}).get("runtime_metadata") or {}
    if "static_field_probe" in metadata:
        if is_action or study_kind != "time_evolution" or until_seconds != 0.0:
            errors.append(f"{prefix}: a static probe must measure one zero-duration stage")
        if metadata["static_field_probe"] != {"quantity": "H_demag"}:
            errors.append(f"{prefix}: incorrect B_demag probe quantity")
        if sampling.get("stage_autosave") or ta or sampling.get("outputs"):
            errors.append(f"{prefix}: static probe may not request periodic output")
    elif _configure_problem_ir_autosave is not None and not is_action:
        lowered = copy.deepcopy(ir)
        lower_until = (
            float(until_seconds)
            if isinstance(until_seconds, (int, float)) and until_seconds > 0.0
            else (None if study_kind == "relaxation" else 1e-9)
        )
        try:
            _configure_problem_ir_autosave(
                lowered,
                {"output_dir": f"audit_stage_{stage_idx}", "data_format": "zarr"},
                until_seconds=lower_until,
            )
        except Exception as exc:  # noqa: BLE001
            errors.append(f"{prefix}: configure_problem_ir_autosave failed: {type(exc).__name__}: {exc}")
            lowered = None
        if lowered is not None:
            sa = ((lowered.get("study") or {}).get("sampling") or {}).get("stage_autosave")
            if isinstance(sa, dict):
                sa_table = sa.get("table")
                if isinstance(sa_table, dict):
                    es = sa_table.get("every_steps")
                    has_steps = isinstance(es, int) and not isinstance(es, bool) and es > 0
                    if study_kind == "relaxation" and not has_steps:
                        errors.append(f"{prefix}: relaxation stage_autosave.table must use every_steps, got {sa_table!r}")
                    if study_kind != "relaxation" and es is not None:
                        errors.append(f"{prefix}: non-relaxation stage_autosave.table cannot use every_steps, got {sa_table!r}")
                for sa_f in sa.get("fields") or []:
                    if isinstance(sa_f, dict):
                        es = sa_f.get("every_steps")
                        has_f_steps = isinstance(es, int) and not isinstance(es, bool) and es > 0
                        if study_kind == "relaxation" and not has_f_steps:
                            errors.append(f"{prefix}: relaxation stage_autosave.fields entry must use every_steps, got {sa_f!r}")
                        if study_kind != "relaxation" and es is not None:
                            errors.append(f"{prefix}: non-relaxation stage_autosave.fields entry cannot use every_steps, got {sa_f!r}")
            if _validate_ir is not None:
                try:
                    _validate_ir(lowered)
                except Exception as exc:  # noqa: BLE001
                    errors.append(f"{prefix}: _core.validate_ir(lowered) failed: {type(exc).__name__}: {exc}")

    if _validate_ir is not None:
        try:
            _validate_ir(ir)
        except Exception as exc:  # noqa: BLE001
            errors.append(f"{prefix}: _core.validate_ir failed: {type(exc).__name__}: {exc}")


def _audit_ir_and_planner(
    result: Any, label: str, *, source_path: Path | None = None, probe_ids: tuple[str, ...] = (),
) -> list[str]:
    """Validate public ProblemDSL execution, multi-stage ProblemIR lowering, and planner invariants."""
    if not _HAS_IR_LOADER or _load_problem_from_script is None:
        return []
    errors: list[str] = []
    safe_name = re.sub(r"[^A-Za-z0-9_.-]+", "_", label).strip("_") or "mx3_script"
    script_path = source_path.with_suffix(".py") if source_path is not None else Path(f"{safe_name}.py")
    try:
        loaded = _load_problem_from_script(
            script_path,
            source_bytes=getattr(result, "script", "").encode("utf-8"),
            lightweight_assets=True,
        )
        stages = getattr(loaded, "stages", ()) or ()
        if probe_ids and tuple(st.stage_id for st in stages) != probe_ids:
            errors.append(f"{label}: loaded probe stage IDs differ from the generated stage order")
        if stages:
            study_pipeline = (
                loaded.study_pipeline_document()
                if hasattr(loaded, "study_pipeline_document")
                else None
            )
            stage_entries = [
                (
                    (
                        st.to_ir(
                            requested_backend="fdm",
                            execution_mode="extended",
                            execution_precision="double",
                            script_source=getattr(loaded, "script_source", getattr(result, "script", "")),
                            until_seconds=getattr(st, "default_until_seconds", None),
                            include_geometry_assets=False,
                            study_pipeline=study_pipeline,
                        )
                        if hasattr(st, "to_ir")
                        else st.problem.to_ir(
                            requested_backend="fdm",
                            execution_mode="extended",
                            execution_precision="double",
                            include_geometry_assets=False,
                            study_pipeline=study_pipeline,
                        )
                    ),
                    getattr(st, "default_until_seconds", None),
                    getattr(st, "action", None) is not None,
                )
                for st in stages
            ]
        else:
            stage_entries = [
                (
                    loaded.to_ir(
                        requested_backend="fdm",
                        execution_mode="extended",
                        execution_precision="double",
                        include_geometry_assets=False,
                    ),
                    None,
                    False,
                )
            ]
    except Exception as exc:  # noqa: BLE001
        return [f"{label}: load_problem_from_script/to_ir failed: {type(exc).__name__}: {exc}"]

    if not stage_entries:
        return [f"{label}: runnable=True produced zero ProblemIR stages"]

    for stage_idx, (ir, stage_until, is_action) in enumerate(stage_entries):
        prefix = f"{label} [stage {stage_idx}]"
        metadata = (ir.get("problem_meta") or {}).get("runtime_metadata") or {}
        if probe_ids and "static_field_probe" not in metadata:
            errors.append(f"{prefix}: missing static_field_probe in ProblemIR")
        study = ir.get("study") or {}
        study_kind = study.get("kind")
        if not isinstance(study_kind, str) or not study_kind:
            errors.append(f"{prefix}: missing study.kind in ProblemIR")

        dynamics = study.get("dynamics") or {}
        adaptive = dynamics.get("adaptive_timestep")
        if isinstance(adaptive, dict):
            dt_max = adaptive.get("dt_max")
            if isinstance(dt_max, bool) or not isinstance(dt_max, (int, float)) or not math.isfinite(dt_max) or dt_max <= 0.0:
                errors.append(f"{prefix}: adaptive_timestep.dt_max must be finite > 0, got {dt_max!r}")

        stt_mods = ir.get("spin_torque_modules") or []
        if len(stt_mods) > 1:
            errors.append(f"{prefix}: multiple simultaneous spin_torque_modules ({len(stt_mods)})")

        materials = ir.get("materials") or []
        if study_kind == "relaxation":
            if stt_mods:
                errors.append(f"{prefix}: relaxation stage retains active spin_torque_modules")
            dyn_temp = dynamics.get("temperature")
            noise = study.get("thermal_noise")
            has_pos_temp = (isinstance(dyn_temp, (int, float)) and dyn_temp > 0.0) or (
                isinstance(noise, dict) and isinstance(noise.get("temperature"), (int, float)) and noise["temperature"] > 0.0
            ) or any(
                isinstance(m.get("temperature"), (int, float)) and m["temperature"] > 0.0
                for m in materials
                if isinstance(m, dict)
            )
            if has_pos_temp:
                errors.append(f"{prefix}: relaxation stage retains positive thermal noise temperature")

        for reg in ir.get("object_regions") or []:
            if not isinstance(reg, dict):
                continue
            for ov in reg.get("material_overrides") or []:
                if not isinstance(ov, dict):
                    continue
                param = str(ov.get("parameter", "")).lower()
                if param not in {"ms", "aex", "alpha"}:
                    errors.append(f"{prefix}: unsupported regional override {param!r}")

        energy_terms = ir.get("energy_terms") or []
        has_bulk_dmi = any(
            isinstance(t, dict) and t.get("kind") == "bulk_dmi" for t in energy_terms
        ) or any(
            isinstance(m, dict) and (m.get("bulk_dmi") not in (None, 0, 0.0) or m.get("dbulk_field") is not None)
            for m in materials
        )
        pbc = ir.get("pbc") or {}
        pbc_axes = pbc.get("axes") if isinstance(pbc, dict) else None
        if has_bulk_dmi and pbc_axes != ["periodic", "periodic", "periodic"]:
            errors.append(f"{prefix}: bulk_dmi requires 3D periodic axes, got pbc.axes={pbc_axes!r}")

        if isinstance(pbc_axes, list) and any(ax == "periodic" for ax in pbc_axes):
            fdm_hints = ((ir.get("backend_policy") or {}).get("discretization_hints") or {}).get("fdm") or {}
            bc = fdm_hints.get("boundary_correction")
            if bc not in (None, "none"):
                errors.append(f"{prefix}: periodic axes incompatible with boundary_correction={bc!r}")

        sampling = study.get("sampling") or {}
        for out in sampling.get("outputs") or []:
            if isinstance(out, dict) and out.get("kind") == "snapshot":
                field_name = str(out.get("field", ""))
                if field_name.lower().startswith("eden_"):
                    errors.append(f"{prefix}: snapshot outputs energy-density field {field_name!r}")
        ta = sampling.get("table_autosave")
        if isinstance(ta, dict):
            q_list = list(ta.get("quantities") or [])
            if len(q_list) != len(set(q_list)):
                errors.append(f"{prefix}: duplicate table_autosave quantities: {q_list!r}")

        _audit_ir_sampling_contract(
            ir,
            prefix,
            errors,
            stage_idx=stage_idx,
            until_seconds=stage_until,
            is_action=is_action,
        )

    return errors


def _audit_stage_observable_timeline(tree: ast.Module, label: str) -> list[str]:
    """Ensure time-based table/field/snapshot outputs are never active during Relax/Minimize."""
    errors: list[str] = []
    active_table_mode: str | None = None
    active_periodic_outputs: list[str] = []

    for stmt in tree.body:
        if not isinstance(stmt, ast.Expr) or not isinstance(stmt.value, ast.Call):
            continue
        call = stmt.value
        chain = _full_attr_chain(call.func)
        if chain == "study.tableautosave":
            enabled = True
            has_every_steps = False
            for kw in call.keywords:
                if kw.arg == "enabled" and isinstance(kw.value, ast.Constant):
                    enabled = bool(kw.value.value)
                elif kw.arg == "every_steps" and not (
                    isinstance(kw.value, ast.Constant) and kw.value.value is None
                ):
                    has_every_steps = True
            if not enabled:
                active_table_mode = None
            elif has_every_steps:
                active_table_mode = "steps"
            else:
                active_table_mode = "time"
        elif chain in {"study.save", "study.snapshot"}:
            active_periodic_outputs.append(chain)
        elif chain == "study.clear_outputs":
            active_periodic_outputs.clear()
        elif chain in {"study.stages.add_relax", "study.stages.add_minimize"}:
            if active_table_mode == "time":
                errors.append(
                    f"{label}: time-based study.tableautosave() active during {chain}() at line {call.lineno}"
                )
            if active_periodic_outputs:
                errors.append(
                    f"{label}: periodic {active_periodic_outputs[0]}() active during {chain}() at line {call.lineno}"
                )
    return errors


def audit_fullmag_script(result: Any, label: str, *, source_path: Path | None = None) -> list[str]:
    """Return a list of invariant violations for a translated Mx3TranslationResult."""
    errors: list[str] = []

    if not getattr(result, "ast_valid", False):
        errors.append(f"{label}: result.ast_valid is False")

    script = getattr(result, "script", "")
    try:
        tree = ast.parse(script)
    except SyntaxError as exc:
        errors.append(f"{label}: ast.parse failed: {exc}")
        return errors

    unknown = getattr(result, "unknown_symbols", None)
    if unknown != []:
        errors.append(f"{label}: unknown_symbols={unknown!r}")

    for idx, item in enumerate(getattr(result, "unsupported", [])):
        if isinstance(item, dict):
            reason = str(item.get("reason", "")).strip()
            symbol = str(item.get("symbol", "")).strip()
        else:
            reason = str(getattr(item, "reason", "")).strip()
            symbol = str(getattr(item, "symbol", "")).strip()
        if not reason or not symbol:
            errors.append(f"{label}: unsupported[{idx}] missing symbol/reason: {item!r}")

    tableautosave_lines: list[int] = []
    tableadd_calls: list[tuple[int, ast.Call]] = []
    has_study_geometry = False
    has_alpha_assign = False
    region_ms_or_aex = False
    region_sharp_transition = False
    emitted_solver_stages = 0
    probe_ids: list[str] = []

    for node in ast.walk(tree):
        if isinstance(node, ast.Assign):
            for target in node.targets:
                chain = _full_attr_chain(target)
                if chain.endswith(".alpha"):
                    has_alpha_assign = True
                if chain.endswith(".Aex") or chain.endswith(".Ms"):
                    num = _const_number(node.value)
                    if num is not None and num <= 0.0:
                        errors.append(f"{label}: invalid {chain} = {num} (must be > 0)")
                if ".material.Ms" in chain or ".material.Aex" in chain:
                    region_ms_or_aex = True

        if not isinstance(node, ast.Call):
            continue

        chain = _full_attr_chain(node.func)
        name = _call_name(node)

        if chain == "study.geometry":
            has_study_geometry = True

        if chain in {"study.stages.add_run", "study.stages.add_relax", "study.stages.add_minimize", "study.stages.add_static_probe"}:
            emitted_solver_stages += 1
        if chain == "study.stages.add_static_probe":
            args = {kw.arg: _const_str(kw.value) for kw in node.keywords}
            probe_id = f"probe_{len(probe_ids) + 1}"
            if node.args or args != {"stage_id": probe_id, "quantity": "B_demag"}:
                errors.append(f"{label}: invalid arguments for {probe_id} at line {node.lineno}")
            probe_ids.append(probe_id)

        if chain in {"study.mesh", "study.object_mesh_defaults", "study.stages.add_hysteresis", "study.stages.add_run_while", "fm.init.from_function"}:
            errors.append(f"{label}: forbidden Fullmag call {chain}() at line {node.lineno}")

        if chain in {"fm.Box", "fm.Cylinder", "fm.Sphere", "fm.Ellipsoid", "fm.Ellipse"} or name in {"Box", "Cylinder", "Sphere"}:
            shape_name = chain.split(".")[-1] if chain else name
            dim_nodes: list[ast.AST] = []
            if shape_name in {"Box", "Sphere"}:
                if node.args:
                    dim_nodes.append(node.args[0])
                for kw in node.keywords:
                    if kw.arg in {"size", "radius"}:
                        dim_nodes.append(kw.value)
            elif shape_name in {"Cylinder", "Ellipse"}:
                dim_nodes.extend(node.args[:2])
                for kw in node.keywords:
                    if kw.arg in {"radius", "height", "rx", "ry"}:
                        dim_nodes.append(kw.value)
            elif shape_name == "Ellipsoid":
                dim_nodes.extend(node.args[:3])
                for kw in node.keywords:
                    if kw.arg in {"rx", "ry", "rz"}:
                        dim_nodes.append(kw.value)
            dims: list[float] = []
            for arg in dim_nodes:
                num = _const_number(arg)
                if num is not None:
                    dims.append(num)
                elif isinstance(arg, (ast.Tuple, ast.List)):
                    for elt in arg.elts:
                        elt_num = _const_number(elt)
                        if elt_num is not None:
                            dims.append(elt_num)
            for dim in dims:
                if dim <= 0.0:
                    errors.append(f"{label}: non-positive {chain or name} dimension {dim} at line {node.lineno}")

        if name == "add_relax":
            for kw in node.keywords:
                if kw.arg in {"tol", "max_error"}:
                    errors.append(f"{label}: deprecated/removed keyword {kw.arg}= on add_relax() at line {node.lineno}")
                if kw.arg == "dt" and _const_str(kw.value) == "auto":
                    errors.append(f"{label}: deprecated dt='auto' on add_relax() at line {node.lineno}")

        if name == "solver":
            for kw in node.keywords:
                if kw.arg == "gamma":
                    gval = _const_number(kw.value)
                    if gval is not None and gval > 1e8:
                        errors.append(f"{label}: unscaled MuMax3 GammaLL emitted in study.solver(gamma={gval}) at line {node.lineno}")

        if name == "thermal_noise":
            temp = _const_number(node.args[0]) if node.args else None
            for kw in node.keywords:
                if kw.arg == "temperature":
                    temp = _const_number(kw.value)
                if kw.arg == "seed":
                    seed = _const_number(kw.value)
                    if seed is not None and seed <= 0:
                        errors.append(f"{label}: thermal_noise seed={seed} must be > 0 or None at line {node.lineno}")
            if temp is not None and temp <= 0:
                errors.append(f"{label}: thermal_noise temperature={temp} must be > 0 at line {node.lineno}")

        if name in {"ZhangLiSTT", "SlonczewskiSTT"}:
            for kw in node.keywords:
                if kw.arg == "degree":
                    deg = _const_number(kw.value)
                    if deg is not None and (deg <= 0 or deg > 1.0):
                        errors.append(f"{label}: {name} degree={deg} must be in (0, 1] at line {node.lineno}")
                if name == "SlonczewskiSTT" and kw.arg == "lambda_asymmetry":
                    lam = _const_number(kw.value)
                    if lam is not None and lam < 1.0:
                        errors.append(f"{label}: SlonczewskiSTT lambda_asymmetry={lam} must be >= 1.0 at line {node.lineno}")

        if chain in {"study.save", "study.snapshot"}:
            qty = _const_str(node.args[0]) if node.args else None
            for kw in node.keywords:
                if kw.arg == "quantity":
                    qty = _const_str(kw.value)
            if qty in FORBIDDEN_FIELD_SAVE_NAMES or (qty is not None and qty.startswith("Edens_")):
                errors.append(f"{label}: raw MuMax3 field/energy name {qty!r} in {chain}() at line {node.lineno}")

        if chain == "study.tableautosave":
            tableautosave_lines.append(node.lineno)

        if chain in {"study.tableadd", "study.table_add"}:
            tableadd_calls.append((node.lineno, node))
            arg = node.args[0] if node.args else None
            arg_str = _const_str(arg)
            if arg_str in FORBIDDEN_TABLEADD_STRINGS:
                errors.append(f"{label}: invalid tableadd({arg_str!r}) at line {node.lineno}; put scalars in tableautosave(quantities=...)")

        if name == "material_transition":
            for kw in node.keywords:
                if kw.arg == "kind" and _const_str(kw.value) == "sharp":
                    region_sharp_transition = True

        if name == "set_material" and node.args:
            param_name = _const_str(node.args[0])
            if param_name in {"Ms", "Aex", "a"}:
                region_ms_or_aex = True

        if name == "add_region":
            shape_node = node.args[1] if len(node.args) >= 2 else None
            for kw in node.keywords:
                if kw.arg == "shape":
                    shape_node = kw.value
            if shape_node is not None:
                for sub in ast.walk(shape_node):
                    if isinstance(sub, ast.Call) and _call_name(sub) in DISALLOWED_REGION_SHAPES:
                        errors.append(
                            f"{label}: disallowed ObjectRegion shape {_call_name(sub)} at line {node.lineno}"
                        )

    if tableadd_calls:
        if not tableautosave_lines or min(lineno for lineno, _ in tableadd_calls) < min(tableautosave_lines):
            errors.append(f"{label}: study.tableadd() emitted before study.tableautosave()")

    if region_ms_or_aex and not region_sharp_transition:
        errors.append(f"{label}: ObjectRegion overrides Ms/Aex without material_transition(kind='sharp')")

    if getattr(result, "runnable", False) and has_study_geometry and not has_alpha_assign:
        errors.append(f"{label}: runnable script with study.geometry lacks explicit body.alpha assignment")

    if getattr(result, "runnable", False) and emitted_solver_stages == 0:
        errors.append(f"{label}: runnable=True but script emits no solver or static probe stages")
    if probe_ids and (len(probe_ids) != emitted_solver_stages or len(probe_ids) != result.coverage_summary["stages_count"]):
        errors.append(f"{label}: inconsistent static probe and stage counts")

    errors.extend(_audit_stage_observable_timeline(tree, label))

    if not errors and getattr(result, "runnable", False) and _HAS_IR_LOADER:
        errors.extend(_audit_ir_and_planner(result, label, source_path=source_path, probe_ids=tuple(probe_ids)))

    return errors


class TestMx3Mumax3Corpus(unittest.TestCase):
    """Independent verification of the MuMax3 corpus, repo fixtures, CLI coverage, and hygiene."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.mx3 = _import_mx3()

    def _verify_file(self, path: Path, *, label: str) -> tuple[Any, list[str]]:
        source = path.read_text(encoding="utf-8", errors="replace")
        failures: list[str] = []
        try:
            program = self.mx3.parse_mx3(source, source_path=path)
        except Exception as exc:  # noqa: BLE001
            return None, [f"{label}: parse_mx3 raised {type(exc).__name__}: {exc}"]

        try:
            state = self.mx3.interpret_mx3(program, source_path=path)
        except Exception as exc:  # noqa: BLE001
            return None, [f"{label}: interpret_mx3 raised {type(exc).__name__}: {exc}"]

        try:
            result = self.mx3.emit_fullmag_script(state, study_name=path.stem)
        except Exception as exc:  # noqa: BLE001
            return None, [f"{label}: emit_fullmag_script raised {type(exc).__name__}: {exc}"]

        failures.extend(audit_fullmag_script(result, label, source_path=path))
        return result, failures

    def test_translate_mx3_file_api(self) -> None:
        fixture = MAIN_REPO_ROOT / "apps/control-room/src/modules/start/model/__fixtures__/mx3/standardproblem4.mx3"
        result = self.mx3.translate_mx3_file(fixture)
        failures = audit_fullmag_script(result, "standardproblem4.mx3")
        self.assertEqual(failures, [], "\n".join(failures))
        self.assertTrue(result.runnable)

    def test_external_solvers_pinned_corpus(self) -> None:
        # Match the gitlink, including additions, instead of accepting a stale file count.
        revision = subprocess.check_output(
            ["git", "-C", str(STAGE_ROOT), "rev-parse", "HEAD:external_solvers/3"], text=True
        ).strip()
        tracked = subprocess.check_output(
            ["git", "-C", str(MUMAX_ROOT), "ls-tree", "--name-only", f"{revision}:test"], text=True
        ).splitlines()
        expected = sorted(name for name in tracked if name.endswith(".mx3"))
        self.assertIn("anisenergy.mx3", expected)
        files = sorted(MUMAX_TEST_DIR.glob("*.mx3"))
        self.assertEqual([path.name for path in files], expected)
        subprocess.run(["git", "-C", str(MUMAX_ROOT), "diff", "--quiet", revision, "--", "test/*.mx3"], check=True)

        all_failures: list[str] = []
        for path in files:
            result, failures = self._verify_file(path, label=path.name)
            if path.name == "anisenergy.mx3" and result is not None:
                self.assertTrue(result.runnable, result.blockers)
                self.assertEqual(result.unsupported, [])
                self.assertEqual(result.coverage_summary["stages_count"], 2)
            if path.name == "demagcube.mx3" and result is not None:
                self.assertTrue(result.runnable, result.blockers)
                self.assertEqual(result.unsupported, [])
                self.assertEqual(result.coverage_summary["stages_count"], 3)
                self.assertEqual(result.script.count("study.stages.add_static_probe("), 3)
                self.assertEqual(len(result.harness), 9)
            all_failures.extend(failures)

        self.assertEqual(all_failures, [], "Corpus failures:\n" + "\n".join(all_failures))

    def test_external_solvers_bench(self) -> None:
        self.assertTrue(MUMAX_BENCH_FILE.is_file(), f"Missing {MUMAX_BENCH_FILE}")
        _, failures = self._verify_file(MUMAX_BENCH_FILE, label="bench/bench.mx3")
        self.assertEqual(failures, [], "\n".join(failures))

    def test_fullmag_repo_9_mx3_files(self) -> None:
        self.assertEqual(len(FULLMAG_REPO_MX3_FILES), 9)
        all_failures: list[str] = []
        results_by_name: dict[str, Any] = {}
        for path in FULLMAG_REPO_MX3_FILES:
            self.assertTrue(path.is_file(), f"Missing repo fixture {path}")
            rel = str(path.relative_to(MAIN_REPO_ROOT))
            result, failures = self._verify_file(path, label=rel)
            results_by_name[path.name] = result
            all_failures.extend(failures)

        self.assertEqual(all_failures, [], "Repo fixture failures:\n" + "\n".join(all_failures))

        for runnable_name in (
            "anisotropic_film.mx3",
            "standardproblem4.mx3",
            "uniform_relax.mx3",
            "mumax3_case.mx3",
            "mumax3_relax_case.mx3",
        ):
            res = results_by_name[runnable_name]
            self.assertIsNotNone(res)
            self.assertTrue(res.runnable, f"{runnable_name} expected runnable=True, blockers={res.blockers!r}")

        for static_name in ("mumax3-vortex-initial.mx3", "mumax3_demag_static_probe.mx3"):
            res = results_by_name[static_name]
            self.assertIsNotNone(res)
            self.assertFalse(res.runnable, f"{static_name} expected runnable=False (no solver stage)")
            self.assertTrue(res.blockers, f"{static_name} expected non-empty blockers")

    def test_fork_only_2_mx3_files(self) -> None:
        all_failures: list[str] = []
        for ref in FORK_ONLY_REFS:
            proc = subprocess.run(
                ["git", "-C", str(MUMAX_ROOT), "show", ref],
                check=True,
                capture_output=True,
                text=True,
            )
            source = proc.stdout
            try:
                program = self.mx3.parse_mx3(source)
                _ = self.mx3.interpret_mx3(program)
                result = self.mx3.translate_mx3(source, study_name=ref.split("/")[-1].replace(".mx3", ""))
                all_failures.extend(audit_fullmag_script(result, ref))
            except Exception as exc:  # noqa: BLE001
                all_failures.append(f"{ref}: {type(exc).__name__}: {exc}")

        self.assertEqual(all_failures, [], "\n".join(all_failures))

    def test_cli_api_coverage_423(self) -> None:
        env = dict(os.environ)
        env["PYTHONPATH"] = str(IMPORTERS_DIR)
        proc = subprocess.run(
            [
                sys.executable,
                "-m",
                "mx3",
                "api-coverage",
                "--mumax-root",
                str(MUMAX_ROOT),
                "--json",
            ],
            env=env,
            check=True,
            capture_output=True,
            text=True,
        )
        payload = json.loads(proc.stdout)
        self.assertEqual(payload.get("registry_total"), 423, f"Unexpected api-coverage payload: {payload!r}")
        scan = payload.get("source_scan") or {}
        self.assertGreaterEqual(int(scan.get("head_symbol_count") or 0), 334, f"Unexpected source_scan: {scan!r}")
        self.assertEqual(scan.get("head_missing_from_registry"), [], f"Uncovered HEAD symbols: {scan!r}")
        self.assertTrue(scan.get("fork_checked"), f"Fork scan was not executed: {scan!r}")
        self.assertEqual(scan.get("fork_missing_from_registry"), [], f"Uncovered fork symbols: {scan!r}")

    def test_cli_api_coverage_detects_missing_symbol(self) -> None:
        import importlib

        _import_mx3()
        cli_mod = importlib.import_module("mx3.cli")
        removed = cli_mod.API_REGISTRY.pop("run", None)
        self.assertIsNotNone(removed, "Expected 'run' in API_REGISTRY")
        try:
            scan = cli_mod._scan_mumax_repo(MUMAX_ROOT)
            self.assertIn("run", scan["head_missing_from_registry"])
        finally:
            if removed is not None:
                cli_mod.API_REGISTRY["run"] = removed

    def test_importers_mx3_stdlib_only(self) -> None:
        py_files = sorted(MX3_PKG_DIR.glob("*.py"))
        self.assertGreaterEqual(len(py_files), 10)
        stdlib_names = set(sys.stdlib_module_names)
        violations: list[str] = []
        for path in py_files:
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    for alias in node.names:
                        top = alias.name.split(".")[0]
                        if top not in stdlib_names:
                            violations.append(f"{path.name}:{node.lineno}: import {alias.name}")
                elif isinstance(node, ast.ImportFrom):
                    if node.level == 0:
                        top = (node.module or "").split(".")[0]
                        if top not in stdlib_names:
                            violations.append(f"{path.name}:{node.lineno}: from {node.module} import ...")
        self.assertEqual(violations, [], "Non-stdlib/non-relative imports found:\n" + "\n".join(violations))

    def test_importers_mx3_file_line_limit(self) -> None:
        self.assertTrue((IMPORTERS_DIR / "__init__.py").is_file(), "Missing packages/fullmag-py/src/fullmag/importers/__init__.py")
        py_files = sorted(MX3_PKG_DIR.glob("*.py"))
        self.assertGreaterEqual(len(py_files), 10)
        too_long = [
            f"{path.name}: {len(path.read_text(encoding='utf-8').splitlines())} lines (> 1000)"
            for path in py_files
            if len(path.read_text(encoding="utf-8").splitlines()) > 1000
        ]
        self.assertEqual(too_long, [], "Source files exceed 1000-line limit:\n" + "\n".join(too_long))

    def test_contract_doc_matches_registry_423(self) -> None:
        contract_path = STAGE_ROOT / "docs" / "specs" / "mumax3-mx3-interpretation-contract.md"
        self.assertTrue(contract_path.is_file(), f"Missing {contract_path}")
        doc_text = contract_path.read_text(encoding="utf-8")
        doc_statuses: dict[str, tuple[str, str]] = {}
        valid_tokens = {"EXACT", "PARTIAL", "UNSUPPORTED_IN_FULLMAG", "HARNESS_ONLY", "HARNESS"}
        for line in doc_text.splitlines():
            if not line.startswith("|"):
                continue
            cols = [c.strip() for c in line.strip("|").split("|")]
            if not cols:
                continue
            match = re.match(r"^`([A-Za-z_][A-Za-z0-9_]*)(\([^)]*\))?`", cols[0])
            if not match:
                continue
            status_col = next((c.strip("` ") for c in cols[1:] if c.strip("` ") in valid_tokens), None)
            if status_col:
                doc_statuses[match.group(1).lower()] = (match.group(1), status_col)

        reg = _import_mx3().registry
        reg_map = {k.lower(): (e.name, e.mapping_status) for k, e in reg.API_REGISTRY.items()}
        self.assertEqual(len(reg_map), 423)
        self.assertEqual(sorted(k for k in reg_map if k not in doc_statuses), [], "Registry symbols missing in contract doc")
        self.assertEqual(sorted(k for k in doc_statuses if k not in reg_map), [], "Extra symbols in contract doc not in registry")

        norm = {
            "EXACT": "exact",
            "PARTIAL": "partial",
            "UNSUPPORTED_IN_FULLMAG": "unsupported",
            "HARNESS_ONLY": "harness",
            "HARNESS": "harness",
        }
        drifts = [
            f"{reg_map[k][0]}: registry={reg_map[k][1]} vs contract={doc_statuses[k][1]}"
            for k in sorted(reg_map)
            if norm[doc_statuses[k][1]] != reg_map[k][1]
        ]
        self.assertEqual(drifts, [], f"Contract vs registry drifts ({len(drifts)}):\n" + "\n".join(drifts))


if __name__ == "__main__":
    unittest.main()
