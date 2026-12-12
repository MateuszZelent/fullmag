"""Evaluate the regional exchange Study using native fields and its executed topology."""

import csv
import json
from math import cos, exp, isclose, sin
from pathlib import Path

import numpy as np


FINEST_LIMITS = {"energy_relative": 0.03, "field_relative_l2": 0.05, "amplitude_relative": 0.01}


def exact_amplitude(t_s: float, parameters: dict) -> float:
    alpha, gamma, aex, mu0, ms = (
        parameters[name] for name in ("ALPHA", "GAMMA", "A1", "MU0", "MS1")
    )
    diffusivity = alpha * gamma / (1.0 + alpha * alpha) * 2.0 * aex / (mu0 * ms)
    return parameters["A0"] * exp(-diffusivity * parameters["K"]**2 * t_s)


def exact_energy(t_s: float, parameters: dict) -> float:
    width, length, a1, a2, k = (parameters[name] for name in ("W", "L", "A1", "A2", "K"))
    a = exact_amplitude(t_s, parameters)
    return width * width * length / 4.0 * (a1 + a2) * a * a * k * k


def validate_fem_mesh(mesh, authored_mesh):
    """Compare the executed mesh to the Python topology used to sample m0."""
    required = {"nodes", "cells", "element_markers", "periodic_boundary_pairs", "periodic_node_pairs"}
    if (not isinstance(authored_mesh, dict) or not required <= authored_mesh.keys()
            or not required <= mesh.keys()
            or any(mesh[key] != authored_mesh[key] for key in ("cells", "element_markers", "periodic_node_pairs"))
            or np.shape(mesh["nodes"]) != np.shape(authored_mesh["nodes"])
            or not np.allclose(mesh["nodes"], authored_mesh["nodes"], rtol=2e-14, atol=1e-24)):
        raise ValueError("Executed FEM topology differs from authored geometry")
    # MeshPeriodicBoundaryPairIR accepts tolerance_m in Python and emits tolerance in metres.
    boundaries = [dict(pair) for pair in authored_mesh["periodic_boundary_pairs"]]
    for pair in boundaries:
        if "tolerance_m" in pair:
            if "tolerance" in pair:
                raise ValueError("Ambiguous FEM topology pairing tolerance")
            pair["tolerance"] = pair.pop("tolerance_m")
    if (mesh["periodic_boundary_pairs"] != boundaries
            or {pair["axis_hint"] for pair in boundaries} != {"y", "z"}
            or {p["pair_id"] for p in mesh["periodic_node_pairs"]} != {p["pair_id"] for p in boundaries}):
        raise ValueError("Executed FEM topology differs from the transverse periodic constraints")


def _fem_quadrature(mesh, parts, ms_by_cell, a_by_cell, parameters):
    """Lump each magnetic Tet4's physical volume onto its four P1 nodes."""
    L, W, MS1, MS2, A1, A2 = (
        parameters[name] for name in ("L", "W", "MS1", "MS2", "A1", "A2")
    )
    nodes = np.asarray(mesh["nodes"], dtype=float)
    cells = mesh["cells"]
    count = len(cells["types"])
    if (nodes.ndim != 2 or nodes.shape[1] != 3 or not np.isfinite(nodes).all()
            or not count or cells["types"] != ["tet4"] * count
            or cells["offsets"] != list(range(0, 4 * count + 1, 4))):
        raise ValueError("Regional FEM measurement requires a finite P1 Tet4 mesh")
    tets = np.asarray(cells["nodes"])
    if (tets.shape != (4 * count,) or not np.issubdtype(tets.dtype, np.integer)
            or tets.min() < 0 or tets.max() >= len(nodes)):
        raise ValueError("Invalid FEM cell connectivity")
    tets = tets.reshape(-1, 4)
    magnetic = np.zeros(count, dtype=bool)
    for part in parts:
        if part["role"] != "magnetic_object":
            continue
        selector = part["element_selector"]
        if selector["kind"] == "element_marker_set":
            markers = mesh["element_markers"]
            if len(markers) != count or not selector["markers"]:
                raise ValueError("Invalid magnetic element markers")
            magnetic |= np.isin(markers, selector["markers"])
        elif selector["kind"] == "element_range":
            start, length = selector["start"], selector["count"]
            if not (0 <= start < count and 0 < length <= count - start):
                raise ValueError("Invalid magnetic element range")
            magnetic[start:start + length] = True
        else:
            raise ValueError("Unknown selector for magnetic elements")
    if not magnetic.any():
        raise ValueError("Missing magnetic FEM cells")
    active = tets[magnetic]
    coords = nodes[active]
    volumes = np.abs(np.linalg.det(coords[:, 1:] - coords[:, :1])) / 6.0
    if not np.all(np.isfinite(volumes) & (volumes > 0)):
        raise ValueError("Invalid magnetic tetrahedron volume")
    x = coords[:, :, 0]
    if np.any((x.min(axis=1) < -1e-15) & (x.max(axis=1) > 1e-15)):
        raise ValueError("Magnetic cells cross the sharp material interface")
    left = x.mean(axis=1) < 0
    for field, values in ((ms_by_cell, (MS1, MS2)), (a_by_cell, (A1, A2))):
        coefficients = np.asarray(field)
        if coefficients.shape != (count,) or not np.allclose(
            coefficients[magnetic], np.where(left, *values), rtol=1e-12, atol=0
        ):
            raise ValueError("Executed FEM coefficients differ from the sharp material halves")
    for half in (left, ~left):
        if not isclose(float(volumes[half].sum()), W * W * L / 2, rel_tol=1e-6):
            raise ValueError("Magnetic half-volume does not match the rod")
    weights = np.zeros(len(nodes))
    np.add.at(weights, active.ravel(), np.repeat(volumes / 4.0, 4))
    return nodes[:, 0] + L / 2.0, weights


def _read_exchange_frame(root, step, dt, count, backend):
    """Read the selected regular H_ex series, keeping legacy JSON results readable."""
    descriptor = root / "field-storage.v1.json"
    field = root / "fields/H_ex.zarr"
    storage = "json_snapshot_files"
    if descriptor.exists():
        policy = json.loads(descriptor.read_text(encoding="utf-8"))
        if policy.get("schema_version") != "fullmag_field_storage.v1" or policy.get("authoritative") is not True:
            raise ValueError("Invalid native field storage descriptor")
        storage = policy.get("storage")
    elif field.exists():
        raise ValueError("Native H_ex Zarr series requires a field storage descriptor")
    if storage == "json_snapshot_files":
        path = root / "fields/H_ex" / f"step_{step:06d}.json"
        return json.loads(path.read_text(encoding="utf-8"))
    if storage != "zarr_v2_uncompressed":
        raise ValueError("Unsupported native field storage")

    attrs = json.loads((field / ".zattrs").read_text(encoding="utf-8"))
    meta = json.loads((field / ".zarray").read_text(encoding="utf-8"))
    shape, dtype = meta.get("shape"), meta.get("dtype")
    if (attrs.get("axes") != ["sample", "component", "cell"]
            or attrs.get("component_order") != ["x", "y", "z"]
            or attrs.get("storage_layout") != "soa_component_major"
            or attrs.get("sample_index_file") != "samples.csv" or attrs.get("scope") != "full"
            or attrs.get("location") != ("node" if backend == "fem" else "sample")
            or meta.get("zarr_format") != 2 or meta.get("order") != "C"
            or meta.get("compressor") is not None or meta.get("filters") is not None
            or meta.get("dimension_separator", ".") != "." or dtype not in ("<f4", "<f8")
            or not isinstance(shape, list) or shape[1:] != [3, count]
            or any(type(n) is not int or n <= 0 for n in shape) or meta.get("chunks") != [1, 3, count]):
        raise ValueError("Invalid native H_ex Zarr layout")

    # A missing chunk would look like zero field through a fill-value based reader.
    width = np.dtype(dtype).itemsize
    last_step, samples = -1, 0
    with (field / "samples.csv").open(encoding="utf-8", newline="") as stream:
        for sample, row in enumerate(csv.DictReader(stream)):
            key = f"{sample}.0.0"
            current, stamp = int(row["step"]), float(row["time"])
            if (int(row["sample"]) != sample or row["chunk_key"] != key or row["dtype"] != dtype
                    or int(row["scalar_bytes"]) != width or int(row["cell_count"]) != count
                    or not last_step < current <= step
                    or not isclose(stamp, current * dt, rel_tol=1e-12, abs_tol=1e-25)
                    or (field / key).stat().st_size != 3 * count * width):
                raise ValueError("Invalid native H_ex Zarr sample")
            last_step, samples = current, sample + 1
    if samples != shape[0] or last_step != step:
        raise ValueError("Incomplete native H_ex Zarr series")
    values = np.frombuffer((field / key).read_bytes(), dtype=dtype).reshape(3, count).T
    # Preserve any frame identity in the attributes for the same checks as JSON.
    attrs.setdefault("step", last_step)
    attrs.setdefault("time", stamp)
    return dict(attrs, component_order="xyz", values=values)


def _vectors(frame, quantity, step, time_s, layout, metadata):
    """Read the named native frame with its unit, step, mesh and producing execution."""
    if (frame["observable"] != quantity or frame["unit"] != {"m": "1", "H_ex": "A/m"}[quantity]
            or frame["step"] != step or not isclose(frame["time"], time_s, rel_tol=1e-12, abs_tol=1e-25)):
        raise ValueError(f"{quantity} frame has the wrong quantity, unit, step or time")
    if any(frame["layout"].get(key) != value for key, value in layout.items()):
        raise ValueError(f"{quantity} frame layout differs from the executed plan")
    provenance = frame["provenance"]
    if (provenance["problem_name"] != metadata["problem_name"]
            or provenance["execution_engine"] != metadata["execution_provenance"]["execution_engine"]
            or provenance["build_identity"] != metadata["build_identity"]
            or provenance.get("source_hash") != metadata.get("source_hash")):
        raise ValueError(f"{quantity} frame provenance differs from the executed plan")
    values = np.asarray(frame["values"], dtype=float)
    if quantity == "H_ex":
        if frame["component_count"] != 3 or frame["component_order"] != "xyz":
            raise ValueError("Exchange field is not an xyz vector")
        if values.ndim == 1 and values.size % 3 == 0:
            values = values.reshape(-1, 3)
    if values.ndim != 2 or values.shape[1] != 3 or not np.isfinite(values).all():
        raise ValueError(f"{quantity} has invalid native vector values")
    return values


def _field_errors(x, weights, m, h, time_s, parameters):
    K, A1, MU0, MS1 = (parameters[name] for name in ("K", "A1", "MU0", "MS1"))
    if len(x) != len(weights) or m.shape != (len(x), 3) or h.shape != m.shape:
        raise ValueError("Magnetization, exchange field and mesh sample counts differ")
    active = weights > 0
    x, weights, m, h = x[active], weights[active], m[active], h[active]
    a = exact_amplitude(time_s, parameters)
    ck, sk = np.cos(K * x), np.sin(K * x)
    theta = a * ck
    em = np.column_stack((np.cos(theta), np.sin(theta), np.zeros_like(theta)))
    tangent = np.column_stack((-em[:, 1], em[:, 0], np.zeros_like(theta)))
    h_exact = 2 * A1 / (MU0 * MS1) * (
        (-a * K**2 * ck)[:, None] * tangent - (a * K * sk)[:, None]**2 * em
    )
    fit = np.dot(weights * ck, np.arctan2(m[:, 1], m[:, 0])) / np.dot(weights, ck**2)
    error = np.sum(weights[:, None] * (h - h_exact)**2)
    scale = np.sum(weights[:, None] * h_exact**2)
    return float(fit), float(np.sqrt(error / scale)), float(np.max(abs(np.linalg.norm(m, axis=1) - 1)))


def _finest_checks(nx, errors):
    if nx != 32:
        return []
    return [
        {"check_id": f"finest_{key}", "label": f"NX=32 {key} <= {limit}",
         "expected": limit, "observed": errors[key], "passed": errors[key] <= limit, "severity": "error"}
        for key, limit in FINEST_LIMITS.items()
    ]


def compute_observables(results: list[dict], script_globals: dict) -> dict:
    # Read the executed variant's grid and physical parameters, including swept NX.
    L, W, NX, DX = (script_globals[name] for name in ("L", "W", "NX", "DX"))
    MS1, A1, MS2, A2 = (script_globals[name] for name in ("MS1", "A1", "MS2", "A2"))
    ALPHA, GAMMA, DT, STEPS, T_END, K, A0 = (
        script_globals[name] for name in ("ALPHA", "GAMMA", "DT", "STEPS", "T_END", "K", "A0")
    )


    stage = results[-1]
    result = stage["result"]
    steps = stage["steps"]
    times = [float(st.time) for st in steps]
    energies = [float(st.e_ex) for st in steps]
    accepted = [int(st.step) for st in steps]
    if (not accepted or accepted != list(range(accepted[0], STEPS + 1)) or accepted[0] not in (0, 1)
            or any(not isclose(t, n * DT, rel_tol=1e-12, abs_tol=1e-25) for n, t in zip(accepted, times))
            or not np.isfinite(energies).all()):
        raise ValueError("Expected 100 accepted fixed physical RK4 steps at 10 fs")
    root = Path(result.output_dir)
    # Select one native layout for the whole measurement, including all field frames.
    if not (root / "metadata.json").exists() and (root / "fullmag-run.json").is_file():
        root = root / "artifacts"

    def read(name):
        return json.loads((root / name).read_text(encoding="utf-8"))

    metadata = read("metadata.json")
    plan = metadata["execution_plan"]["backend_plan"]
    layout = metadata["artifact_layout"]
    backend = layout["backend"]
    native = stage.get("provenance", {})
    stored_run = metadata.get("problem_meta", {}).get("runtime_metadata", {}).get("resolved_output_storage", {}).get("run_id")
    if (native.get("backend") is not None and native["backend"] != backend
            or native.get("run_id") and stored_run and native["run_id"] != stored_run):
        raise ValueError("Result provenance differs from the native artifact directory")
    if (metadata["problem_name"] != "regional_exchange_spatial_convergence"
            or plan["kind"] != backend or plan["relaxation"]["algorithm"] != "llg_overdamped"
            or plan["integrator"] != "rk4" or plan["enable_demag"] or not plan["enable_exchange"]
            or not isclose(plan["material"]["damping"], ALPHA, rel_tol=1e-12)
            or not isclose(plan["gyromagnetic_ratio"], GAMMA, rel_tol=1e-12)
            or metadata["pbc"]["axes"] != ["open", "periodic", "periodic"]):
        raise RuntimeError("Executed plan differs from the exchange-only pure-damping RK4 study")
    final = read("m_final.json")
    initial_frame = read("m_initial.json")
    initial = _vectors(initial_frame, "m", 0, 0.0, layout, metadata)
    m = _vectors(final, "m", STEPS, T_END, layout, metadata)
    h = _vectors(_read_exchange_frame(root, STEPS, DT, len(m), backend), "H_ex", STEPS, T_END, layout, metadata)
    if backend == "fem":
        mesh = plan["mesh"]
        validate_fem_mesh(mesh, script_globals.get("authored_mesh"))
        if (metadata["mesh"]["topology_fingerprint"] != layout["topology_fingerprint"]
                or plan.get("use_consistent_mass") is True):
            raise ValueError("Executed FEM topology or exchange mass differs from authored geometry")
        x, weights = _fem_quadrature(mesh, plan["mesh_parts"], plan["ms_element_field"], plan["a_element_field"], script_globals)
        active_nodes = (weights > 0).tolist()
        for frame in (initial_frame, final):
            mask = frame["layout"].get("field_semantics", {}).get("active_node_mask")
            if mask != active_nodes or not all(type(flag) is bool for flag in mask):
                raise ValueError("Magnetization support differs from the magnetic FEM cells")
    elif backend == "fdm":
        origin, cell_size = layout["origin_m"], layout["cell_size"]
        mask = plan.get("active_mask")
        if (plan.get("periodicity") != metadata["pbc"] or plan["grid"]["cells"] != layout["grid_cells"]
                or plan["origin_m"] != origin or plan["cell_size"] != cell_size
                or layout["grid_cells"] != [NX, 1, 1] or not np.allclose(cell_size, [DX, W, W], rtol=1e-12, atol=0)
                or not np.allclose(origin, [-L/2, -W/2, -W/2], rtol=1e-12, atol=1e-15)
                or mask != layout.get("active_mask")
                or (mask is not None and (len(mask) != NX or not all(flag is True for flag in mask)))
                or layout["active_cell_count"] != NX):
            raise ValueError("Executed FDM grid differs from the rod")
        x = origin[0] + L / 2.0 + (np.arange(NX) + 0.5) * cell_size[0]
        weights = np.full(NX, np.prod(cell_size))
        for key, values in (("ms_field", (MS1, MS2)), ("a_field", (A1, A2))):
            coefficients = np.asarray(plan["material"][key])
            if coefficients.shape != (NX,) or not np.allclose(coefficients, np.where(x < L / 2, *values), rtol=1e-12, atol=0):
                raise ValueError(f"Executed FDM {key} differs from the sharp material halves")
    else:
        raise ValueError(f"Unsupported regional exchange backend {backend!r}")
    active = weights > 0
    theta0 = A0 * np.cos(K * x[active])
    expected_initial = np.column_stack((np.cos(theta0), np.sin(theta0), np.zeros_like(theta0)))
    if initial.shape != (len(x), 3) or not np.allclose(initial[active], expected_initial, atol=1e-13, rtol=0):
        raise ValueError("Native initial state does not match the analytic rod on the executed nodes")
    fitted_amplitude, field_relative_l2, norm_error = _field_errors(x, weights, m, h, T_END, script_globals)
    a_exact = exact_amplitude(T_END, script_globals)
    e_exact = exact_energy(T_END, script_globals)
    errors = {
        "energy_relative": abs(energies[-1] - e_exact) / abs(e_exact),
        "field_relative_l2": field_relative_l2,
        "amplitude_relative": abs(fitted_amplitude - a_exact) / abs(a_exact),
    }

    monotonic_ok = all(e2 <= e1 + 1.0e-10 * abs(e1) for e1, e2 in zip(energies, energies[1:]))
    fidelity_checks = [
        {
            "check_id": "energy_monotonic_decay",
            "label": "Pure-damping exchange energy monotonically non-increasing",
            "expected": True,
            "observed": monotonic_ok,
            "passed": monotonic_ok,
            "severity": "error",
        },
        {
            "check_id": "magnetization_norm",
            "label": "Unit magnetization norm constraint | ||m|| - 1 | <= 1e-10",
            "expected": 1.0e-10,
            "observed": norm_error,
            "passed": norm_error <= 1.0e-10,
            "severity": "error",
        },
    ] + _finest_checks(NX, errors)

    return {
        "observables": {
            **errors,
            "amplitude_fitted": fitted_amplitude,
            "amplitude_exact": a_exact,
            "nx": NX,
            "h_nm": DX * 1.0e9,
            "dx_nm": DX * 1.0e9,
            "e_ex_final": energies[-1],
            "e_ex_exact_final": e_exact,
            "norm_error": norm_error,
        },
        "series": {
            "x_label": "t",
            "x_unit": "s",
            "x": times,
            "channels": {
                "e_ex": {"unit": "J", "values": energies},
                "e_ex_exact": {"unit": "J", "values": [exact_energy(t, script_globals) for t in times]},
            },
        },
        "fidelity_checks": fidelity_checks,
    }
