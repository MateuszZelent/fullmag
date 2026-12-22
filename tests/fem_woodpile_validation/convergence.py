"""Cases C and E. Strict native exchange probe on three local levels and a global control."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import tempfile
import time

import numpy as np

from fullmag.runtime.static_field_probe import parse_static_field_averages
from qualify import CASES, NM, bounded_trial, coupon_study, field_coverage

MS = 800e3
AEX = 13e-12
WAVELENGTH = 300 * NM
LEVELS = ("B", "C1", "C0.5")
ABSOLUTE = {"energy_j": 1e-22, "moment_a_m2": 1e-19, "reduced_moment": 1e-3, "mean_m_window": 1e-3}
RELATIVE = .02


def probe_ir(case, device, *, include_geometry_assets):
    import fullmag as fm

    texture = fm.init.texture.spiral(WAVELENGTH, spin_plane_normal=(0., 0., 1.))
    study = coupon_study(case, device=device, magnetization=texture)
    study.disable_demag()
    study.stages.add_static_probe(quantity="H_ex", stage_id="probe")
    return study.to_ir(stage_index=0, include_geometry_assets=include_geometry_assets)


def verify_device(native, device):
    engine = {"cpu": "fem_cpu_native", "gpu": "fem_native_gpu"}[device]
    expected = dict(backend="fem", device=device, precision="double", mode="strict")
    resolution = native.get("execution_resolution") or {}
    if (native.get("execution_engine") != engine or native.get("precision") != "double"
            or any(resolution.get(k) != expected for k in (
                "authored_request", "effective_request", "resolved_execution"))
            or resolution.get("fallback_occurred") is not False or native.get("resolved_fallback")):
        raise ValueError(f"strict {device} request, resolution and engine must agree")
    evidence = dict(device=device, engine=engine, resolution=resolution)
    receipt = native.get("fem_gpu_execution_receipt")
    if device == "cpu":
        if receipt is not None:
            raise ValueError("unexpected GPU execution evidence on the CPU lane")
        return evidence
    # Match the runner's strict static exchange operator and transfer accounting.
    receipt = receipt or {}
    mask = receipt.get("required_operator_mask")
    required = 1 | (1 << 6) | (1 << 8)  # exchange, LLG RHS and reductions
    if (receipt.get("executed") != "cuda_fem_static_probe"
            or receipt.get("accounting_valid") is not True
            or receipt.get("integrator") != "not_used"
            or receipt.get("precision") != "double"
            or receipt.get("resolved") != "device_resident"
            or receipt.get("execution_class") != "device_resident"
            or type(receipt.get("device_ordinal")) is not int or receipt["device_ordinal"] < 0
            or type(mask) is not int or mask & required != required
            or receipt.get("resolved_device_operator_mask") != mask
            or receipt.get("executed_device_operator_mask") != mask
            or any(receipt.get(k) != 0 for k in (
                "fallback_count", "accepted_step_count", "rejected_attempt_count", "failed_attempt_count",
                "resolved_host_operator_mask", "resolved_unknown_operator_mask",
                "executed_host_operator_mask", "executed_unknown_operator_mask",
                "hot_loop_compute_h2d_bytes", "hot_loop_compute_d2h_bytes", "hot_loop_compute_host_sync_count"))):
        raise ValueError("missing or inconsistent native GPU exchange evidence")
    return dict(**evidence, receipt=receipt, gpu_selection=native.get("gpu_selection"))


def _aligned_entities(mesh, section):
    """Align the planner's packed entities with source rows by stable global ordinal."""
    if section == "cells":
        kind, width, markers, tags = "tet4", 4, "element_markers", "mesh_parts"
    else:
        kind, width, markers, tags = "tri3", 3, "boundary_markers", "roles"
    csr = mesh[section]
    n = len(mesh[markers])
    indices = np.asarray(csr["nodes"])
    ordinals = np.asarray(csr.get("global_ordinals", []))
    if (len(csr["types"]) != n or any(value != kind for value in csr["types"])
            or not np.array_equal(csr["offsets"], np.arange(n + 1) * width)
            or indices.shape != (n * width,) or ordinals.shape != (n,)
            or (n and (indices.dtype.kind not in "iu" or ordinals.dtype.kind not in "iu"
                        or indices.min() < 0 or indices.max() >= len(mesh["nodes"]) or ordinals.min() < 0))):
        raise ValueError(f"invalid {section} CSR or global ordinals")
    order = np.argsort(ordinals)
    aligned = ordinals[order]
    if np.any(aligned[1:] == aligned[:-1]):
        raise ValueError(f"duplicate {section} global ordinal")
    labels = np.asarray(csr.get(tags, []), dtype=object)
    if labels.shape != (n,) and not (tags == "mesh_parts" and labels.shape == (0,)):
        raise ValueError(f"invalid {section} {tags}")
    rows = indices.astype(np.intp, copy=False).reshape(n, width)[order]
    return rows, order, (aligned, np.asarray(mesh[markers])[order], labels[order] if labels.size else labels)


def match_mesh(generated, planned):
    """Prove equivalence under a single node bijection and region-based CSR packing."""
    nodes, actual = (np.asarray(obj["nodes"], dtype="<f8") for obj in (generated, planned))
    if (nodes.shape != actual.shape or not len(nodes) or nodes.shape != (len(nodes), 3)
            or not np.isfinite(nodes).all() or not np.isfinite(actual).all()):
        raise ValueError("invalid or unmatched solver coordinates")
    node_map = np.full(len(nodes), -1, dtype=np.intp)
    renumbered = False
    for section in ("cells", "facets"):
        raw, raw_order, source = _aligned_entities(generated, section)
        packed, solver_order, target = _aligned_entities(planned, section)
        if any(not np.array_equal(a, b) for a, b in zip(source, target)):
            raise ValueError(f"solver {section} differ in global ordinals, ownership or roles")
        renumbered |= not np.array_equal(raw_order, solver_order)
        if section == "cells":
            # Tet4 local slots keep their orientation. Every occurrence of a
            # shared node must agree, including those on boundary triangles.
            node_map[raw.ravel()] = packed.ravel()
            if not np.array_equal(np.sort(node_map), np.arange(len(nodes))):
                raise ValueError("solver node mapping is not bijective")
            renumbered |= not np.array_equal(node_map, np.arange(len(nodes)))
        if not np.array_equal(node_map[raw], packed):
            raise ValueError(f"solver {section} connectivity differs after packing")
    delta = np.abs(nodes - actual[node_map])
    if np.any(delta > 2 * np.abs(np.spacing(nodes))):
        raise ValueError("solver coordinates differ beyond JSON rounding tolerance")
    # Keep both physical orders in the report, using the mesh-only digest format.
    digests = []
    for mesh, coords in ((generated, nodes), (planned, actual)):
        digest = hashlib.sha256()
        for array in (coords, np.asarray(mesh["cells"]["nodes"], dtype="<i4"),
                      np.asarray(mesh["element_markers"], dtype="<u4")):
            digest.update(np.ascontiguousarray(array).view(np.uint8))
        digests.append(digest.hexdigest())
    return dict(topology_sha256=digests[0], solver_topology_sha256=digests[1],
                renumbered=renumbered, max_coordinate_difference_m=float(delta.max()))


def integrate_p1(nodes, cells, m):
    """Integrate the solver state independently on magnetic Tet4 cells."""
    volume, window, energy = 0., 0., 0.
    total, local = np.zeros(3), np.zeros(3)
    lengths = []
    for start in range(0, len(cells), 32768):
        block = cells[start:start + 32768]
        xyz, field = nodes[block], m[block]
        delta = xyz[:, 1:] - xyz[:, :1]
        weights = np.linalg.det(delta) / 6.
        if not np.all(np.isfinite(weights) & (weights > 0)) or not np.isfinite(field).all():
            raise ValueError("invalid magnetic tetrahedron or field")
        gradients = np.linalg.solve(delta, field[:, 1:] - field[:, :1])
        energy += float(weights @ np.sum(gradients**2, axis=(1, 2))) * AEX
        inside = np.linalg.norm(xyz.mean(axis=1), axis=1) <= 20 * NM
        moment = field.mean(axis=1) * weights[:, None]
        volume += float(weights.sum())
        total += moment.sum(axis=0)
        window += float(weights[inside].sum())
        local += moment[inside].sum(axis=0)
        selected = xyz[inside]
        lengths.append(np.maximum.reduce([np.linalg.norm(selected[:, i] - selected[:, j], axis=1)
                                           for i in range(4) for j in range(i)]))
    if window <= 0:
        raise ValueError("central window has no magnetic cells")
    return dict(energy_p1_j=energy, magnetic_m3=volume, window_m3=window,
                moment_a_m2=(MS * total).tolist(), reduced_moment=(total / volume).tolist(),
                mean_m_window=(local / window).tolist(),
                median_edge_m=float(np.median(np.concatenate(lengths))))


def _maximum_size(target):
    # The asset uses the Python name. Rust emits the public serialized name.
    values = [target[key] for key in ("maximum_element_size", "hmax") if key in target]
    if len(values) != 1 or type(values[0]) not in (int, float):
        raise ValueError("the global control requires a unique numerical size")
    return values[0]


def assess(case, device, asset, metadata, result):
    if (metadata.get("status") != "completed" or result.get("status") != "completed"
            or metadata.get("accepted_solver_steps") != 0 or metadata.get("scalar_rows") != 1
            or len(result["steps"]) != 1):
        raise ValueError("expected exactly one native initial observation")
    context = metadata["problem_meta"]["runtime_metadata"]
    storage = result["resolved_output_storage"]
    if (context.get("static_field_probe") != {"quantity": "H_ex"}
            or context.get("resolved_output_storage") != storage or not storage.get("run_id")):
        raise ValueError("native metadata does not belong to this static exchange run")
    row = result["steps"][0]
    if (row["step"], row["time"], row["dt"]) != (0, 0., 0.):
        raise ValueError("static exchange observation advanced time")
    native = verify_device(metadata["execution_provenance"], device)
    sample = metadata["static_field_probe"]
    field = parse_static_field_averages(sample, "H_ex", expected_time_s=0.)["H_ex"]
    plan = metadata["execution_plan"]["backend_plan"]
    if (plan["kind"] != "fem" or plan["fe_order"] != 1 or plan["enable_exchange"] is not True
            or plan["enable_demag"] is not False):
        raise ValueError("expected an exchange-only P1 FEM plan")
    mesh = plan["mesh"]
    identity = match_mesh(asset["mesh"], mesh)
    backgrounds = {}
    for index, report in enumerate((asset["build_report"], plan["mesh_build_report"])):
        # FemSharedDomainBuildReportIR omits an empty Vec on serialization.
        # Only accept this for a plan corroborated by an explicit empty source list.
        default_rows = [] if index and asset["build_report"].get("size_fields_realized") == [] else None
        coverage = field_coverage(case, report.get("size_fields_realized", default_rows))
        targets = report.get("effective_per_object_targets") or {}
        air = report.get("effective_airbox_target") or {}
        if set(targets) != {"sample"}:
            raise ValueError("the background target must belong to the coupon")
        body_size, air_size = _maximum_size(targets["sample"]), _maximum_size(air)
        if not math.isclose(body_size, case.hmax) or not math.isclose(air_size, 30 * NM):
            raise ValueError("the global material or Airbox size differs from the requested level")
        backgrounds["solver" if index else "asset"] = dict(body_hmax_m=body_size, airbox_hmax_m=air_size)
        if case == CASES["E"]:
            if not coverage["complete"] or coverage["fields"]:
                raise ValueError("the global control must not have local rules")
            zone, params = None, {"body_hmax_m": case.hmax, "airbox_hmax_m": _maximum_size(air)}
            continue
        if not coverage["complete"] or coverage["applied"] != 1:
            raise ValueError("the central refinement was not applied")
        rule, = coverage["fields"]
        zone = rule["resolved_target"]
        params = rule["params"]
        if (rule["rule_id"] != "joints" or rule["owner_object_id"] != "sample"
                or zone["kind"] != "ball" or zone["state"] != "overlap"
                or zone["center"] != [0., 0., 0.] or not math.isclose(zone["radius"], case.radius)
                or not math.isclose(params["SizeMin"], case.local)
                or not math.isclose(params["SizeMax"], case.hmax)
                or not math.isclose(params["Transition"], 10 * NM)):
            raise ValueError("refinement target differs from the requested level")
    markers = np.asarray(mesh["element_markers"])
    regions = asset["region_markers"]
    if (len(regions) != 1 or regions[0]["marker"] <= 0
            or set(np.unique(markers)) != {0, regions[0]["marker"]}):
        raise ValueError("ambiguous coupon or Airbox ownership")
    csr = mesh["cells"]
    if (set(csr["types"]) != {"tet4"} or len(csr["types"]) != len(markers)
            or not np.array_equal(csr["offsets"], np.arange(len(markers) + 1) * 4)):
        raise ValueError("invalid Tet4 mesh")
    nodes = np.asarray(mesh["nodes"])
    cells = np.asarray(csr["nodes"]).reshape(-1, 4)[markers != 0]
    m = np.asarray(result["final_magnetization"])
    used = np.unique(cells)
    angles = 2 * np.pi * nodes[used, 0] / WAVELENGTH
    expected = np.column_stack((np.cos(angles), np.sin(angles), np.zeros_like(angles)))
    for values in (m, np.asarray(plan["initial_magnetization"])):
        if values.shape != nodes.shape or not np.allclose(values[used], expected, atol=1e-10, rtol=0.):
            raise ValueError("initial or final field differs from the prescribed spiral")
    measures = integrate_p1(nodes, cells, m)
    volume = measures["magnetic_m3"]
    if not math.isclose(volume, sample["magnetic_volume_m3"], rel_tol=1e-9):
        raise ValueError("solver magnetic support differs from generated coupon volume")
    energy = row["e_ex"]
    if (not math.isfinite(energy) or energy <= 0
            or abs(energy - measures["energy_p1_j"]) > 1e-24 + 1e-5 * measures["energy_p1_j"]):
        raise ValueError(f"exchange energy {energy} J disagrees with Tet4 integral {measures['energy_p1_j']} J")
    return dict(status="measured", run_id=storage["run_id"], native=native, h_ex_a_m=field,
                applied_target=zone, size_parameters=params, background_targets=backgrounds,
                energy_j=energy, **measures,
                continuum_j=AEX * (2 * np.pi / WAVELENGTH)**2 * volume,
                nodes=len(nodes), magnetic_tets=len(cells), air_tets=len(markers) - len(cells), **identity)


def require_native_package():
    from fullmag import _core

    if (_core._native_core is None
            or not Path(_core._native_core.__file__).samefile("/opt/fullmag/package/_fullmag_core.so")):
        raise RuntimeError("native package from the managed backend is required")


def execute_native(ir, until, root):
    """Use one new owned output directory and verify its lease before reading results."""
    from fullmag import _core

    require_native_package()
    root = Path(root).resolve()
    result = _core.run_problem_json(
        ir, until, output_dir=str(root / "probe.zarr"), temp_dir=str(root / "scratch"),
        data_format="zarr", temp_cleanup="always", existing_output="error",
    )
    output = Path(result["output_dir"]).resolve()
    if output != root / "probe.zarr":
        raise ValueError("result outside the current managed trial")
    storage = json.loads((output / "output-storage.json").read_text())
    if (storage.get("schema") != "fullmag.output_storage.resolved.v1"
            or storage.get("state") != "succeeded"
            or storage.get("resolved") != result["resolved_output_storage"]):
        raise ValueError("storage receipt differs from the native result")
    paths = [p for p in (output / "metadata.json", output / "artifacts/metadata.json") if p.is_file()]
    if len(paths) != 1:
        raise ValueError("ambiguous or missing native metadata")
    with paths[0].open() as stream:
        metadata = json.load(stream)
    context = metadata["problem_meta"]["runtime_metadata"]
    if (context.get("resolved_output_storage") != storage["resolved"]
            or result["status"] != "completed" or metadata["status"] != "completed"):
        raise ValueError("metadata and output lease must belong to this completed run")
    return result, metadata, paths[0].parent


def run_native(case, *, device, directory):
    require_native_package()
    started = time.monotonic()
    ir = probe_ir(case, device, include_geometry_assets=True)
    asset = ir["geometry_assets"]["fem_domain_mesh_asset"]
    prepared = time.monotonic()
    result, metadata, _ = execute_native(ir, 0., directory)
    elapsed = time.monotonic() - prepared
    return dict(**assess(case, device, asset, metadata, result),
                prepare_s=prepared - started, native_and_output_s=elapsed)


def differences(candidate, reference):
    changes = {}
    for key, absolute in ABSOLUTE.items():
        value = np.asarray(reference[key])
        delta = float(np.linalg.norm(value - candidate[key]))
        magnitude = float(np.linalg.norm(value))
        tolerance = absolute + RELATIVE * magnitude
        changes[key] = dict(absolute=delta, relative=delta / magnitude if magnitude else None,
                            tolerance=tolerance, passed=delta <= tolerance)
    return changes


def compare_global(local, control):
    if any(row["status"] != "measured" for row in (local, control)):
        return dict(comparable=None, reason="unmeasured local or global control")
    if local["topology_sha256"] == control["topology_sha256"]:
        return dict(comparable=None, reason="local and global meshes must be distinct")
    changes = differences(local, control)
    return dict(comparable=all(v["passed"] for v in changes.values()), changes=changes,
                cost_B_over_E={k: local[k] / control[k] for k in ("nodes", "elapsed_s", "peak_rss_bytes")})


def convergence(rows):
    if any(rows[k].get("status") != "measured" for k in LEVELS):
        return dict(passed=False, reason="unmeasured level")
    if (len({rows[k]["topology_sha256"] for k in LEVELS}) != 3
            or not rows["B"]["median_edge_m"] > rows["C1"]["median_edge_m"] > rows["C0.5"]["median_edge_m"]):
        return dict(passed=False, reason="three distinct and progressively finer meshes required")
    pairs = {fine: differences(rows[previous], rows[fine]) for previous, fine in zip(LEVELS, LEVELS[1:])}
    return dict(pairs=pairs, passed=all(v["passed"] for v in pairs[LEVELS[-1]].values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", required=True, choices=["cpu", "gpu"])
    device = parser.parse_args().device
    trials = {}
    for key in (*LEVELS, "E"):
        # Keep cleanup in the supervisor even if it must terminate the measured child.
        with tempfile.TemporaryDirectory(prefix="woodpile-static-") as directory:
            case_name = "Compact-" + key if key in LEVELS else key
            trials[key] = bounded_trial(case_name, 600, 4096 * 1024**2, measurement=run_native,
                                        device=device, directory=directory)
    comparison = convergence(trials)
    control = compare_global(trials["B"], trials["E"])
    report = dict(schema="woodpile.convergence.v1", device=device, profile="Compact",
                  trials=trials, comparison=comparison,
                  global_control=control, absolute_tolerances=ABSOLUTE, relative_tolerance=RELATIVE, wavelength_m=WAVELENGTH)
    print("WOODPILE_CONVERGENCE " + json.dumps(report, allow_nan=False), flush=True)
    global_checked = control["comparable"] is not None or trials["E"]["status"] == "budget_exceeded"
    return 0 if comparison["passed"] and global_checked else 1


if __name__ == "__main__":
    raise SystemExit(main())
