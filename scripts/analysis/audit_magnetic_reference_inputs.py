#!/usr/bin/env python3
"""Read-only preflight for the five reference scenarios in plan section 20.

No example is imported or executed. Zarr chunks are read only when explicitly
requested with a bounded hash budget.
"""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import math
import operator
import os
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = {
    "fege": "examples/skyrmion_fege.py",
    "fege_analysis": "examples/analyze_skyrmion_fege.py",
    "mtj": "examples/vortex_mtj_inl_vpw34_workflow.py",
    "racetrack": "examples/fdm_gpu_solved_current_skyrmion_racetrack.py",
    "finite_k": "examples/fem_antidot_waveguide_time_domain_finite_k.py",
}
PATTERNS = {
    "fege": "*skyrmion_fege*.zarr", "fege_analysis": "*skyrmion_fege*.zarr",
    "mtj": "*vpw34*.zarr", "racetrack": "*solved_current_skyrmion_racetrack*.zarr",
    "finite_k": "*antidot_waveguide_time_domain_finite_k*.zarr",
}
REQUIRED_CALLS = {
    "fege": ("study.engine", "study.device", "study.mode", "study.pbc", "study.spin_torque",
             "study.stages.add_relax", "study.stages.add_run", "study.stages.set_spin_torque_enabled",
             "fm.FieldAutosave", "fm.ZhangLiSTT"),
    "fege_analysis": ("_stages", "read_structured_zarr_state", "track_skyrmion", "zarr.open_array"),
    "mtj": ("study.engine", "study.device", "study.mode", "study.couplings.rkky",
            "study.stages.add_relax", "study.stages.add_hysteresis_sweep", "study.stages.add_iv_sweep",
            "study.stages.add_bias_current_sweep", "study.stages.add_rf_frequency_sweep",
            "begin_script_capture", "capture_declared_stages", "finish_script_capture"),
    "racetrack": ("study.engine", "study.device", "study.mode", "study.current_transport",
                  "study.spin_transport", "study.spin_torque", "study.stages.add_relax",
                  "study.stages.add_save_state", "study.stages.add_load_state",
                  "study.stages.set_transport_current", "study.stages.add_run", "study.save"),
    "finite_k": ("study.engine", "study.device", "study.pbc", "study.build_domain_mesh",
                 "study.field_drives.add", "fm.SincPulse", "study.save",
                 "study.stages.add_minimize", "study.stages.add_run"),
}
FIELDS = {
    "fege": ("m",), "fege_analysis": ("m",),
    "mtj": ("m",), "racetrack": ("m", "V_electric", "J_charge", "spin_potential",
                                 "spin_current_tensor", "torque_stt"),
    "finite_k": ("m", "H_drive"),
}
ENV_KEYS = frozenset({
    "FULLMAG_SKYRMION_PROFILE", "FULLMAG_SKYRMION_CURRENT", "FULLMAG_SKYRMION_FIELD_T",
    "FULLMAG_RACETRACK_DRIVE_DURATION", "FULLMAG_RACETRACK_OUTPUT_PERIOD",
    "FULLMAG_RACETRACK_RELAX_MAX_STEPS", "FULLMAG_RACETRACK_RELAX_TOLT",
    "FULLMAG_RACETRACK_AMPLITUDES", "FULLMAG_FEM_EXECUTION", "FULLMAG_FINITE_K_LENGTH_M",
    "FULLMAG_FINITE_K_WIDTH_M", "FULLMAG_FINITE_K_THICKNESS_M", "FULLMAG_FINITE_K_ABSORBER_M",
    "FULLMAG_FINITE_K_DT_S", "FULLMAG_FINITE_K_SAMPLE_DT_S", "FULLMAG_FINITE_K_UNTIL_S",
    "FULLMAG_FINITE_K_PROBE_COUNT", "FULLMAG_FINITE_K_RELAX_STEPS",
    "FULLMAG_FINITE_K_CUTOFF_HZ", "FULLMAG_FINITE_K_T0_S", "FULLMAG_FINITE_K_MESH_SCALE",
})


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def name(node):
    if isinstance(node, ast.Name):
        return node.id
    if isinstance(node, ast.Attribute):
        return name(node.value) + "." + node.attr
    return ""


def value(node, variables, env):
    """Evaluate only literals, arithmetic, conditionals and declared env defaults."""
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Name) and node.id in variables:
        return variables[node.id]
    if isinstance(node, (ast.List, ast.Tuple)):
        return tuple(value(x, variables, env) for x in node.elts)
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.UAdd, ast.USub)):
        return (1 if isinstance(node.op, ast.UAdd) else -1) * value(node.operand, variables, env)
    if isinstance(node, ast.BinOp):
        ops = {ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv}
        if type(node.op) in ops:
            left, right = value(node.left, variables, env), value(node.right, variables, env)
            if not all(type(v) in (int, float) and abs(v) < 1e100 for v in (left, right)):
                raise ValueError("Only bounded numeric arithmetic is allowed")
            result = ops[type(node.op)](left, right)
            if not math.isfinite(result) or abs(result) >= 1e100:
                raise ValueError("Arithmetic result is outside the static range")
            return result
    if isinstance(node, ast.Compare) and len(node.ops) == 1 and isinstance(node.ops[0], (ast.Eq, ast.NotEq)):
        result = value(node.left, variables, env) == value(node.comparators[0], variables, env)
        return result if isinstance(node.ops[0], ast.Eq) else not result
    if isinstance(node, ast.IfExp):
        return value(node.body if value(node.test, variables, env) else node.orelse, variables, env)
    if isinstance(node, ast.Call) and not node.keywords:
        if isinstance(node.func, ast.Attribute) and not node.args and node.func.attr in ("strip", "lower"):
            receiver = value(node.func.value, variables, env)
            if isinstance(receiver, str):
                return getattr(receiver, node.func.attr)()
        fn = name(node.func)
        if fn == "os.environ.get" and len(node.args) == 2:
            key, default = (value(arg, variables, env) for arg in node.args)
            if key not in ENV_KEYS:
                raise ValueError(f"Unknown environment key {key}")
            return env.get(key, default)
        if fn in ("float", "int") and len(node.args) == 1:
            result = {"float": float, "int": int}[fn](value(node.args[0], variables, env))
            if isinstance(result, float) and not math.isfinite(result):
                raise ValueError("Non-finite numeric parameter")
            return result
    raise ValueError("Expression is outside the static evaluator")


def variables_for(tree, env):
    variables = {}
    for stmt in tree.body:
        if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name):
            try:
                variables[stmt.targets[0].id] = value(stmt.value, variables, env)
            except (ValueError, TypeError, ZeroDivisionError, OverflowError):
                continue
    return variables


def calls_for(tree):
    return sorted((n for n in ast.walk(tree) if isinstance(n, ast.Call)),
                  key=lambda n: (n.lineno, n.col_offset))


def keyword(call, key):
    return next((k.value for k in call.keywords if k.arg == key), None)


def call_literal(call, key):
    item = keyword(call, key)
    try:
        return ast.literal_eval(item) if item is not None else None
    except (ValueError, TypeError):
        return None


def saved_quantities(tree, variables, env):
    """Resolve literal saves and the simple literal loop used by the racetrack."""
    saved = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Call) and name(node.func) == "study.save" and node.args:
            try:
                saved.add(value(node.args[0], variables, env))
            except (ValueError, TypeError):
                continue
        if isinstance(node, ast.For) and isinstance(node.target, ast.Name):
            try:
                items = value(node.iter, variables, env)
            except (ValueError, TypeError):
                continue
            if not isinstance(items, tuple):
                continue
            for call in ast.walk(node):
                if (isinstance(call, ast.Call) and name(call.func) == "study.save" and call.args
                        and isinstance(call.args[0], ast.Name) and call.args[0].id == node.target.id):
                    saved.update(items)
    return sorted(item for item in saved if isinstance(item, str))


def execution_requests(tree, indexed, variables, env):
    requested = {}
    for key in ("engine", "device", "mode"):
        calls = indexed.get("study." + key, [])
        if not calls:
            requested[key] = None
            continue
        call = calls[0]
        if not call.args:
            requested[key] = None
            continue
        try:
            requested[key] = value(call.args[0], variables, env)
        except (ValueError, TypeError):
            defaults = {}
            for fn in ast.walk(tree):
                if isinstance(fn, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    for arg, default in zip(fn.args.kwonlyargs, fn.args.kw_defaults):
                        if default is not None:
                            try:
                                defaults[arg.arg] = ast.literal_eval(default)
                            except (ValueError, TypeError):
                                pass
            requested[key] = defaults.get(getattr(call.args[0], "id", ""), {"expression": ast.unparse(call.args[0])})
    return requested


def source_check(root, scenario, env):
    path = root / SCRIPTS[scenario]
    text = path.read_text(encoding="utf-8")
    tree = ast.parse(text, filename=str(path))
    calls = calls_for(tree)
    indexed = {}
    for call in calls:
        indexed.setdefault(name(call.func), []).append(call)
    missing = [c for c in REQUIRED_CALLS[scenario] if c not in indexed]
    facts = {"script": SCRIPTS[scenario], "sha256": sha(path),
             "required_calls_present": not missing, "missing_calls": missing,
             "source_anchors": {c: [n.lineno for n in indexed.get(c, [])] for c in REQUIRED_CALLS[scenario]},
             "scope": "static_source_only", "issues": [], "warnings": []}
    vals = variables_for(tree, env)
    facts["requested_execution"] = execution_requests(tree, indexed, vals, env)
    facts["saved_quantities"] = saved_quantities(tree, vals, env)

    def issue(condition, message):
        if not condition:
            facts["issues"].append(message)

    def get(key):
        if key not in vals:
            raise ValueError(f"{scenario}: cannot statically resolve {key}")
        return vals[key]

    def stages():
        out = []
        for call in calls:
            fn = name(call.func)
            if fn.startswith("study.stages.add_") or fn == "study.stages.set_spin_torque_enabled":
                stage_expr = keyword(call, "stage_id")
                out.append({"operation": fn.rsplit(".", 1)[-1], "line": call.lineno,
                            "stage_id": call_literal(call, "stage_id"),
                            "stage_id_expression": ast.unparse(stage_expr) if stage_expr is not None else None})
        return out

    facts["declared_stage_calls"] = stages()
    execution = facts["requested_execution"]
    if scenario in ("fege", "mtj", "racetrack"):
        issue(execution["mode"] == "strict", "Strict execution is not explicitly requested")
    if scenario in ("fege", "racetrack"):
        issue(execution["engine"] == "fdm" and execution["device"] in ("gpu", "cuda:0"),
              "The reference requires FDM GPU without fallback")
    if scenario == "fege":
        profile, current, field = get("PROFILE"), get("CURRENT"), get("FIELD_T")
        cell, size, sample, dt = get("CELL"), get("SIZE"), get("SAMPLE_PERIOD"), get("DT_MAX")
        issue(profile in ("pilot", "paper"), "Invalid FeGe profile")
        issue(all(math.isfinite(x) for x in (current, field)), "Non-finite FeGe field or current")
        issue(get("PULSE") == 5e-9 and get("FREE") == 10e-9, "FeGe stage durations changed")
        issue(any(call_literal(c, "stage_id") == "pulse" for c in indexed.get("study.stages.add_run", []))
              and any(call_literal(c, "stage_id") == "free" for c in indexed.get("study.stages.add_run", [])),
              "Missing pulse/free stage declarations")
        switches = [(call_literal(c, "stage_id"), call_literal(c, "enabled"))
                    for c in indexed.get("study.stages.set_spin_torque_enabled", [])]
        issue(switches == [("disable_stt_for_relax", False), ("enable_stt_for_pulse", True),
                           ("disable_stt_for_free", False)], "FeGe torque schedule changed")
        saved_fields = [ast.literal_eval(c.args[0]) for c in indexed.get("fm.FieldAutosave", [])
                        if c.args and isinstance(c.args[0], ast.Constant)]
        issue("m" in saved_fields, "FeGe magnetization autosave is missing")
        facts["parameters"] = {"profile": profile, "current_A_m2": current, "field_T": field,
                               "size_m": size, "cell_m": cell, "sample_s": sample, "dt_max_s": dt,
                               "pulse_s": get("PULSE"), "free_s": get("FREE"),
                               "grid_cells_nominal": [round(a/b) for a, b in zip(size, cell)]}
        facts["required_evidence"] = ["relaxation with torque disabled", "pulse and free m fields with physical clocks",
                                      "same run and grid, pulse/free boundary match", "optional e_total table",
                                      "solver GPU identity and actual source parameters"]
    elif scenario == "fege_analysis":
        facts["parameters"] = {"layer": "middle by default", "unwrap_x": "optional, displacement < half-period"}
        facts["required_evidence"] = ["one completed pulse and free from same run", "fields/m with grid and physical times",
                                      "5 ns pulse endpoints and continuous switch-off field", "optional matching e_total table"]
        issue("fields/m" in text and '"time_s"' in text, "FeGe analyzer field/clock contract changed")
    elif scenario == "mtj":
        rkky = indexed.get("study.couplings.rkky", [])
        iec = any(call_literal(c, "execution") == "iec_v1" for c in rkky)
        issue(iec, "RKKY execution must remain iec_v1")
        bias = indexed.get("study.stages.add_bias_current_sweep", [])
        issue(any(call_literal(c, "record_vortex_core") is True for c in bias), "Vortex-core recording is not enabled")
        facts["parameters"] = {"default_engine": "fem", "default_device": "cpu",
                               "default_diameter_nm": 300.0, "rkky_execution": "iec_v1" if iec else None}
        facts["required_evidence"] = ["relax_vortex, hysteresis, iv_curve, stno_bias and spin_diode_rf execution receipts",
                                      "actual stno_bias vortex-core records and field m plus mesh for spatial analysis",
                                      "circuit/transport observables and resolved backend; main() only prints definitions"]
    elif scenario == "racetrack":
        duration, sample = get("DRIVE_DURATION"), get("OUTPUT_PERIOD")
        dt, steps, tol = get("FIXED_TIMESTEP"), get("RELAX_MAX_STEPS"), get("RELAX_TOLT")
        defaults = [n for n in ast.walk(tree) if isinstance(n, ast.Call) and name(n.func) == "os.environ.get"
                    and n.args and isinstance(n.args[0], ast.Constant)
                    and n.args[0].value == "FULLMAG_RACETRACK_AMPLITUDES"]
        if len(defaults) != 1:
            raise ValueError("Cannot identify racetrack drive schedule")
        raw = env.get("FULLMAG_RACETRACK_AMPLITUDES", ast.literal_eval(defaults[0].args[1]))
        amps = tuple(float(v.strip()) for v in raw.split(",") if v.strip())
        if not all(math.isfinite(v) for v in amps):
            raise ValueError("Racetrack currents must be finite")
        issue(len(amps) >= 3 and len(set(amps)) == len(amps) and all(math.isfinite(v) for v in amps),
              "Racetrack requires at least three distinct finite currents")
        labels = [("minus" if v < 0 else "plus", f"{abs(v)/1e12:.1f}") for v in amps]
        issue(len(set(labels)) == len(labels), "Racetrack current labels collide at the authored precision")
        issue(all(math.isfinite(v) and v > 0 for v in (duration, sample, dt, tol)) and steps >= 1,
              "Racetrack time and relaxation controls must be positive")
        issue(sample >= dt and sample <= duration, "Racetrack output cadence is incompatible with duration or timestep")
        save_names = set(facts["saved_quantities"])
        issue(set(FIELDS["racetrack"]) <= save_names, "Racetrack saved quantities are incomplete")
        saves = indexed.get("study.stages.add_save_state", [])
        loads = indexed.get("study.stages.add_load_state", [])
        issue(any(call_literal(c, "artifact_name") == "relaxed_zero_current" for c in saves)
              and any(call_literal(c, "artifact_name") == "relaxed_zero_current" for c in loads)
              and min(c.lineno for c in saves) < min(c.lineno for c in loads),
              "Racetrack drives must restore the relaxed zero-current checkpoint")
        facts["parameters"] = {"current_density_A_m2": amps, "duration_s": duration, "sample_s": sample,
                               "fixed_dt_s": dt, "relax_max_steps": steps, "relax_tol_T": tol,
                               "cell_m": get("CELL"), "track_length_m": get("TRACK_LENGTH"),
                               "track_width_m": get("TRACK_WIDTH")}
        facts["required_evidence"] = ["relaxed_zero_current checkpoint and load before each signed drive",
                                      "m, V_electric, J_charge, spin_potential, spin_current_tensor, torque_stt",
                                      "fm magnetic object and hm conductor geometry; resolved solved-current GPU"]
    else:
        length, width, thickness, absorber = (get(k) for k in ("LENGTH", "WIDTH", "THICKNESS", "ABSORBER"))
        dt, sample, until, cutoff, t0 = (get(k) for k in ("DT", "SAMPLE_DT", "UNTIL", "CUTOFF", "T0"))
        mesh, count, steps, device = (get(k) for k in ("MESH_SCALE", "PROBE_COUNT", "RELAX_STEPS", "DEVICE"))
        issue(all(math.isfinite(v) and v > 0 for v in (length, width, thickness, absorber, dt, sample,
                                                         until, cutoff, mesh)), "Finite-k dimensions and timing must be positive")
        issue(2*absorber < length and 0 <= t0 < until and dt <= sample <= until and count >= 2 and steps >= 1,
              "Finite-k analysis interval, clock, probe count or relaxation controls are invalid")
        issue(sample > 0 and cutoff < 0.5/sample, "Finite-k requested bandwidth exceeds the output Nyquist limit")
        issue(device in ("cpu", "gpu", "auto"), "Unknown FEM execution device")
        if "study.mode" not in indexed:
            facts["warnings"].append("Strict execution is not explicit; inspect resolved runtime before qualification")
        save_names = set(facts["saved_quantities"])
        issue(set(FIELDS["finite_k"]) <= save_names, "Finite-k saved m/H_drive fields are incomplete")
        facts["parameters"] = {"requested_device": device, "length_m": length, "width_m": width,
                               "thickness_m": thickness, "absorber_m": absorber, "dt_s": dt,
                               "sample_s": sample, "duration_s": until, "cutoff_hz": cutoff,
                               "pulse_center_s": t0, "probe_count": count, "mesh_scale": mesh,
                               "relax_steps": steps, "strict_mode_explicit": "study.mode" in indexed}
        facts["required_evidence"] = ["propagate m and H_drive on the same physical clock",
                                      "FEM mesh, P1 node ordering and source-region identity",
                                      "exclude x absorbers and retain periodic y, probe interval and resolved device",
                                      "no skyrmion is authored in this uniform waveguide"]
    facts["source_preflight_passed"] = not missing and not facts["issues"]
    facts["runtime_verified"] = False
    return facts


def permitted_path(root, supplied):
    path = (root / supplied).resolve()
    allowed = (root / "examples", root / "storage/results",
               root / "public_docs/site/_static/tutorials/skyrmion-fege")
    if not any(path.is_relative_to(p.resolve()) for p in allowed):
        raise ValueError("Result must be inside examples, storage/results or the FeGe tutorial data")
    return path


def find_results(root, scenario):
    """Find only named result stores; never descend into Zarr chunks."""
    results = []
    import fnmatch
    for base in (root / "examples", root / "storage/results"):
        if not base.is_dir():
            continue
        for parent, dirs, files in os.walk(base, followlinks=False):
            for d in list(dirs):
                path = Path(parent) / d
                if d.endswith((".zarr", ".zarr.zip")):
                    if fnmatch.fnmatch(d.lower(), PATTERNS[scenario]):
                        results.append(path)
                    dirs.remove(d)
            for f in files:
                if f.endswith(".zarr.zip") and fnmatch.fnmatch(f.lower(), PATTERNS[scenario] + ".zip"):
                    results.append(Path(parent) / f)
    return sorted(set(results))


def digest_store(path, max_bytes):
    entries, size = [], 0
    for parent, dirs, files in os.walk(path, followlinks=False):
        for name_ in dirs + files:
            if (Path(parent) / name_).is_symlink():
                return {"status": "not_hashed_symlink"}
        for name_ in files:
            p = Path(parent) / name_
            size += p.stat().st_size
            if size > max_bytes or len(entries) >= 100000:
                return {"status": "not_hashed_budget_exceeded", "bytes_seen_at_least": size}
            entries.append(p)
    digest = hashlib.sha256()
    for p in sorted(entries, key=lambda x: x.relative_to(path).as_posix()):
        rel = p.relative_to(path).as_posix().encode()
        digest.update(len(rel).to_bytes(8, "little"))
        digest.update(rel)
        digest.update(p.stat().st_size.to_bytes(8, "little"))
        with p.open("rb") as f:
            for chunk in iter(lambda: f.read(1024 * 1024), b""):
                digest.update(chunk)
    return {"status": "hashed", "algorithm": "sha256-name-length-size-content-v1",
            "sha256": digest.hexdigest(), "bytes": size}


def safe_member(root, member):
    """Reject symlinks anywhere between a result root and a metadata member."""
    relative = member.relative_to(root)
    current = root
    if current.is_symlink():
        raise ValueError(f"Symlink result root is not inspected: {root}")
    for part in relative.parts:
        current = current / part
        if current.is_symlink():
            raise ValueError(f"Symlink result member is not inspected: {current}")
    return member


def stage_metadata(manifest):
    obj = json.loads(manifest.read_text(encoding="utf-8"))
    provenance = obj.get("provenance") or {}
    fields = {}
    for p in sorted((manifest.parent / "fields").glob("*/.zarray")):
        safe_member(manifest.parent, p)
        attrs_path = safe_member(manifest.parent, p.parent / ".zattrs")
        attrs = json.loads(attrs_path.read_text()) if attrs_path.is_file() else {}
        array = json.loads(p.read_text())
        layout = (attrs.get("provenance") or {}).get("layout") or provenance.get("layout") or {}
        times = attrs.get("time_s")
        good_times = (isinstance(times, list) and len(times) >= 2 and
                      all(isinstance(t, (int, float)) and math.isfinite(t) for t in times))
        diffs = [b-a for a, b in zip(times, times[1:])] if good_times else []
        has_chunks = any(not c.is_symlink() and c.is_file() and re.fullmatch(r"\d+(?:\.\d+)*", c.name)
                         for c in p.parent.iterdir())
        fields[p.parent.name] = {"shape": array.get("shape"), "unit": attrs.get("unit"),
                                 "quantity": attrs.get("quantity"), "time_count": len(times) if good_times else None,
                                 "time_start_s": times[0] if good_times else None,
                                 "time_end_s": times[-1] if good_times else None,
                                 "clock_non_decreasing": bool(diffs and min(diffs) >= 0),
                                 "clock_strictly_increasing": bool(diffs and min(diffs) > 0),
                                 "clock_shape_matches": bool(good_times and array.get("shape")
                                                             and array["shape"][0] == len(times)),
                                 "duplicate_or_near_endpoint": sum(0 <= d < 1e-20 for d in diffs),
                                 "grid": {k: layout.get(k) for k in ("backend", "grid_cells", "cell_size", "origin_m",
                                          "magnetic_object_id", "grid_fingerprint")},
                                 "metadata_sha256": sha(attrs_path) if attrs_path.is_file() else None,
                                 "chunk_present": has_chunks}
    return {"stage_id": obj.get("stage_id"), "complete": obj.get("complete"),
            "manifest_sha256": sha(manifest), "problem_name": provenance.get("problem_name"),
            "source_hash": provenance.get("source_hash"), "execution_engine": provenance.get("execution_engine"),
            "execution_mode": provenance.get("execution_mode"), "precision": provenance.get("precision"),
            "device_name": provenance.get("device_name"), "execution_resolution": provenance.get("execution_resolution"),
            "lossy_fallback_used": provenance.get("lossy_fallback_used"), "fields": fields}


def inspect_result(path, scenario, hash_budget=None):
    if not path.is_dir() or path.is_symlink():
        return {"path": str(path), "status": "not_inspected_archive_or_missing"}
    manifests = sorted(set(path.glob("stages/*/manifest.json")) |
                       set(path.glob("main.zarr/stages/*/manifest.json")) |
                       set(path.glob("run-live-*/*/main.zarr/stages/*/manifest.json")))
    stages = [{"location": str(p.parent.relative_to(path)), **stage_metadata(safe_member(path, p))}
              for p in manifests]
    required = {"fege": ("pulse", "free"), "fege_analysis": ("pulse", "free"),
                "mtj": ("relax_vortex", "iv_curve", "stno_bias", "spin_diode_rf"),
                "finite_k": ("propagate",), "racetrack": ()}[scenario]
    by_id = {}
    for stage in stages:
        by_id.setdefault(stage["stage_id"], []).append(stage)
    issues = []
    if not stages:
        issues.append("No native stage manifests found")
    for stage_id in required:
        if len(by_id.get(stage_id, [])) != 1 or by_id[stage_id][0]["complete"] is not True:
            issues.append("Missing, duplicate or incomplete stage " + stage_id)
    if scenario == "racetrack":
        drive_stages = [s for s in stages if str(s["stage_id"]).startswith("drive_solved_current_")]
        if len(drive_stages) < 3 or any(s["complete"] is not True for s in drive_stages):
            issues.append("At least three completed solved-current drive stages are required")
        checked = drive_stages
    elif scenario == "mtj":
        if not any("hysteresis" in str(stage["stage_id"]).lower() and stage["complete"] is True for stage in stages):
            issues.append("Completed hysteresis stage not found")
        checked = by_id.get("stno_bias", [])
    else:
        checked = [s for key in required for s in by_id.get(key, [])]
    for stage in checked:
        for field in FIELDS[scenario]:
            meta = stage["fields"].get(field)
            if (not meta or not meta["chunk_present"] or not meta["clock_strictly_increasing"]
                    or not meta["clock_shape_matches"]):
                issues.append(f"{stage['stage_id']}: missing usable {field} field metadata/chunks")
    if scenario in ("fege", "fege_analysis") and all(len(by_id.get(s, [])) == 1 for s in ("pulse", "free")):
        p = by_id["pulse"][0]["location"]
        f = by_id["free"][0]["location"]
        if Path(p).parent.parent != Path(f).parent.parent:
            issues.append("Pulse and free belong to different result roots")
    for stage in stages:
        expected = {"fege": "skyrmion_fege", "fege_analysis": "skyrmion_fege",
                    "mtj": "inl_vpw34_tj8562_d300", "racetrack": "racetrack_m1_v1_solved_current",
                    "finite_k": "fem_antidot_waveguide_time_domain_finite_k"}[scenario]
        stage["expected_default_problem_name"] = expected
        if stage["lossy_fallback_used"] is True:
            issues.append(f"{stage['stage_id']}: lossy execution fallback reported")
        if stage["problem_name"] is None:
            issues.append(f"{stage['stage_id']}: problem identity missing")
        elif ((scenario == "mtj" and not re.fullmatch(r"inl_vpw34_tj8562_d[0-9]+", str(stage["problem_name"])))
              or (scenario != "mtj" and stage["problem_name"] != expected)):
            issues.append(f"{stage['stage_id']}: unexpected problem identity")
    result = {"path": str(path), "status": "metadata_checked", "stages": stages,
              "metadata_issues": issues, "runtime_qualified": False,
              "data_hash": {"status": "not_requested"}}
    if hash_budget is not None:
        result["data_hash"] = digest_store(path, hash_budget)
    return result


def legacy_fege(root):
    path = root / "public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json"
    if not path.is_file():
        return {"status": "missing"}
    data = json.loads(path.read_text(encoding="utf-8"))
    rows = data.get("samples", [])
    times = [r.get("time_s") for r in rows]
    valid = (data.get("schema") == "fullmag.skyrmion.v1" and isinstance(data.get("layer"), int)
             and bool(times) and all(isinstance(t, (int, float)) and math.isfinite(t) for t in times)
             and all(b > a for a, b in zip(times, times[1:])))
    source = data.get("source")
    raw = path.parent / source if isinstance(source, str) and Path(source).name == source else None
    return {"path": str(path.relative_to(root)), "sha256": sha(path), "schema": data.get("schema"),
            "layer": data.get("layer"), "samples": len(rows), "clock_valid": valid,
            "source_name": source, "raw_source_present_beside_report": bool(raw and raw.exists()),
            "role": "legacy_trajectory_only"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env", action="append", default=[], metavar="KEY=VALUE",
                        help="Override a documented model parameter without reading process environment")
    parser.add_argument("--result", action="append", default=[], metavar="SCENARIO=PATH",
                        help="Inspect a specifically selected project result directory")
    parser.add_argument("--hash-stores", action="store_true", help="Hash inspected stores within the byte budget")
    parser.add_argument("--max-hash-mib", type=int, default=256)
    parser.add_argument("--output", type=Path, help="Write a new JSON file instead of stdout")
    args = parser.parse_args()
    if args.max_hash_mib < 1 or (args.output and args.output.exists()):
        parser.error("Use a positive hash budget and a new output path")
    env, explicit = {}, {}
    try:
        for item in args.env:
            key, val = item.split("=", 1)
            if key not in ENV_KEYS or key in env:
                raise ValueError(f"Unknown or duplicate parameter {key}")
            env[key] = val
        for item in args.result:
            key, val = item.split("=", 1)
            if key not in SCRIPTS or key in explicit:
                raise ValueError(f"Unknown or duplicate scenario {key}")
            explicit[key] = permitted_path(ROOT, val)
        report = {"schema": "fullmag.magnetic_reference_preflight.v1", "environment_overrides": env,
                  "scenarios": {}, "legacy_fege": legacy_fege(ROOT),
                  "storage_results_present": (ROOT / "storage/results").is_dir()}
        for scenario in SCRIPTS:
            facts = source_check(ROOT, scenario, env)
            paths = [explicit[scenario]] if scenario in explicit else find_results(ROOT, scenario)
            facts["results"] = [inspect_result(p, scenario, args.max_hash_mib*1024**2 if args.hash_stores else None)
                                for p in paths]
            facts["result_status"] = "metadata_only" if paths else "no_named_result_found"
            report["scenarios"][scenario] = facts
    except (OSError, ValueError, KeyError, TypeError, SyntaxError, ZeroDivisionError) as exc:
        parser.error(str(exc))
    data = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8") as f:
            f.write(data)
    else:
        print(data, end="")
    return 0 if all(s["source_preflight_passed"] for s in report["scenarios"].values()) else 2


if __name__ == "__main__":
    raise SystemExit(main())
