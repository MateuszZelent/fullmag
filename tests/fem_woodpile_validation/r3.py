"""One bounded CPU equilibrium or response measurement on a reconstructed Ni shell."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import tempfile
import time

import numpy as np

from convergence import execute_native, match_mesh, require_native_package, verify_device
from native_comparison import MAX_STEPS, validate_completion
from qualify import CASES, analyze, bounded_trial, field_coverage, mesh_violations
from reference import MU0, r3_script, response_signal

SCENARIOS = {
    "R1-static": ("R1", .8, 45, False),
    "R1-rf": ("R1", .79, 45, True),
    "R2-rf": ("R2-both", .79, 45, True),
    **{f"R2-{field}mT-{angle}deg": ("R2-both", field / 1000, angle, False)
       for field in (200, 800) for angle in (0, 45)},
}
SECONDS = 600
RSS_LIMIT = 4096 << 20
RF_CHUNK = "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0"


def budget(cgroup=Path("/sys/fs/cgroup")):
    """Retain at least 512 MiB of headroom under the service cgroup limit."""
    maximum = (cgroup / "memory.max").read_text().strip()
    if maximum == "max":
        return RSS_LIMIT
    current = int((cgroup / "memory.current").read_text())
    return min(RSS_LIMIT, max(0, int(maximum) - current - (512 << 20)))


def scenario_study(key):
    # Only the versioned generator and fixed numeric cases are admitted. No file input.
    case, field, angle, response = SCENARIOS[key]
    source = r3_script(field, angle, "cpu", case=case, response=response)
    namespace = {}
    exec(compile(source, f"<woodpile-r3-{key}>", "exec"), namespace)
    return namespace["study"], hashlib.sha256(source.encode()).hexdigest()


def bind_response(relax, response, m):
    """Reuse the accepted shared mesh and pass the full ordered endpoint to the planner."""
    from fullmag.init import SampledMagnetization

    for key in ("geometry", "energy_terms", "materials", "regions", "magnets", "backend_policy"):
        if relax[key] != response[key]:
            raise ValueError(f"{key} changed between static and RF stages")
    response["geometry_assets"] = relax["geometry_assets"]
    response["magnets"][0]["initial_magnetization"] = SampledMagnetization(m.tolist()).to_ir()


def equilibrium_evidence(done, certificate, m, topology, last, accepted_steps):
    # A PG-BB confirmation need not advance the step. Bind the latest scalar
    # observation to this cold-start endpoint and apply the same check as P1/P2.
    if (type(accepted_steps) is not int or not 0 <= accepted_steps <= MAX_STEPS
            or last["step"] != accepted_steps):
        raise ValueError("the final scalar does not match the accepted-step count")
    torque = last["max_torque_T"] / MU0
    validate_completion(done, accepted_steps, torque, diagnostic=False)
    # crates/fullmag-runner/src/types.rs::recomputed_fem_equilibrium_content_sha256
    h = hashlib.sha256(b"RecomputedFemLinearizationCertificate.m0.v1\0")
    h.update(len(m).to_bytes(8, "little"))
    h.update(np.asarray(m, dtype="<f8").tobytes())
    state = "sha256:" + h.hexdigest()
    if (certificate.get("schema_version") != "RecomputedFemLinearizationCertificate.v1"
            or certificate.get("status") != "matched" or certificate.get("node_count") != len(m)
            or certificate.get("mesh_topology_sha256") != topology
            or certificate.get("equilibrium_content_sha256") != state):
        raise ValueError("no matching native recomputation of the accepted endpoint")
    return dict(torque_a_m=done["metric_value"], torque_step_a_m=torque, equilibrium_sha256=state,
                refresh_sha256=certificate["content_sha256"], mesh_fingerprint_v3=topology)


def response_evidence(root, nodes, magnetic, m):
    manifest = json.loads((root / "frequency_domain/manifest.v1.json").read_text())
    lane = manifest["resolved_execution"]
    diag = manifest["diagnostics"]
    if (manifest["schema_version"] != "frequency_domain_manifest.v1" or manifest["status"] != "ready"
            or manifest["complete"] is not True or lane["production_solver"] is not True
            or lane["resolved_execution_lane"] != "production_cpu"
            or lane["requested_execution_lane"] != "production_cpu"
            or diag["validation_fallback_used"] is not False
            or diag["completed_frequency_point_count"] != 1
            or not 0 < diag["rhs_l2_norm"] < math.inf
            or diag["demag_tangent_operator_source"] != "matrix_free_demag_tangent_provider"):
        raise ValueError("missing production CPU response with dynamic demag")
    active = np.unique(magnetic)
    if not np.array_equal(active, np.flatnonzero(np.linalg.norm(m, axis=1) > 1e-12)):
        raise ValueError("compacted response support differs from Ni mesh")
    point = json.loads((root / "response/frequency_points/frequency_0000.json").read_text())
    shape = [len(active), 3, 2]
    chunk = root / RF_CHUNK
    if (point["schema_version"] != "frequency_response_point.v1" or point["frequency_index"] != 0
            or point["frequency_hz"] != 14.26e9 or not 0 <= point["relative_residual_l2_norm"] <= 1e-4
            or diag.get("residual_consistency_status") != "ok"
            or diag.get("last_recomputed_relative_residual_l2_norm") != point["relative_residual_l2_norm"]
            or not 0 < diag.get("solver_relative_tolerance", 0) <= 1e-5
            or point["relative_residual_l2_norm"] > diag["solver_relative_tolerance"]
            or point["component_basis"] != "global_xyz" or point["zarr_chunk_path"] != RF_CHUNK
            or point["zarr_shape"] != shape or point["zarr_chunk_shape"] != shape
            or point["zarr_dtype"] != "<f8" or point["zarr_compressor"] is not None
            or chunk.stat().st_size != len(active) * 48):
        raise ValueError("incomplete or inconsistent frequency point, convergence or XYZ payload")
    xyz = np.fromfile(chunk, dtype="<f8").reshape(shape)
    if not np.isfinite(xyz).all() or not np.any(xyz[:, 2, :]):
        raise ValueError("response field is empty or nonfinite")
    scale = np.linalg.norm(xyz, axis=(1, 2)).max()
    longitudinal = np.einsum("ij,ijk->ik", m[active], xyz)
    if not np.isfinite(scale) or not np.all(np.abs(longitudinal) <= 1e-8 * scale):
        raise ValueError("response must be tangent to the accepted equilibrium")
    mz = np.zeros(len(nodes), dtype=complex)
    mz[active] = xyz[:, 2, 0] + 1j * xyz[:, 2, 1]
    return dict(**response_signal(nodes, magnetic, mz), frequency_hz=point["frequency_hz"],
                # A small GMRES residual alone cannot certify the physical operator.
                physical_validation="NOT VERIFIED", maximum_abs_mz=float(np.max(np.abs(mz))),
                relative_residual=point["relative_residual_l2_norm"],
                field_sha256=hashlib.sha256(xyz.view(np.uint8)).hexdigest(),
                peak_mz_position_m=nodes[int(np.argmax(np.abs(mz)))].tolist())


def _check_response_plan(meta, m, asset, static_digest):
    native = meta["execution_provenance"]
    resolution = native["execution_resolution"]
    expected = dict(backend="fem", device="cpu", precision="double", mode="strict")
    if (native["execution_engine"] != "native_fem.frequency_domain.production_cpu"
            or resolution["fallback_occurred"] is not False
            or any(resolution[k] != expected for k in ("authored_request", "effective_request", "resolved_execution"))):
        raise ValueError("wrong RF engine or fallback")
    plan = meta["execution_plan"]["backend_plan"]
    proof = match_mesh(asset["mesh"], plan["mesh"])
    if proof["solver_topology_sha256"] != static_digest:
        raise ValueError("RF node or cell order differs from the static solver plan")
    if (plan["kind"] != "fem_frequency_response" or not plan["enable_demag"]
            or not plan["enable_exchange"] or plan["frequencies_hz"]["values_hz"] != [14.26e9]
            or not np.allclose(plan["excitation"]["field_au_per_m"], [0., 0., 1e-3/MU0], atol=0., rtol=1e-12)
            or not np.allclose(plan["equilibrium_magnetization"], m, atol=1e-12, rtol=0.)):
        raise ValueError("RF plan lost excitation, interactions or relaxed endpoint")
    return native["execution_engine"]


def run_trial(case, *, key, directory):
    from fullmag.meshing.persistence import mesh_data_from_ir

    require_native_package()
    started = time.monotonic()
    stage, digest = scenario_study(key)
    relax = stage.to_ir(stage_index=0, include_geometry_assets=True)
    asset = relax["geometry_assets"]["fem_domain_mesh_asset"]
    mesh = mesh_data_from_ir(asset["mesh"])
    if set(mesh.cell_types) != {"tet4"} or set(np.unique(mesh.element_markers)) != {0, 1}:
        raise ValueError("expected a Tet4 Airbox with one Ni region")
    coverage = field_coverage(case, asset["build_report"]["size_fields_realized"])
    metrics = analyze(case, mesh.nodes, mesh.elements, mesh.element_markers)
    violations = mesh_violations(case, metrics, coverage)
    info = dict(script_sha256=digest, mesh_and_check_s=time.monotonic() - started, nodes=len(mesh.nodes),
                magnetic_tets=metrics["magnetic"]["count"], air_tets=metrics["air"]["count"],
                volume_ni_m3=metrics["magnetic_volume_m3"], active_hits=coverage["applied"],
                thickness_samples=len(metrics["shell_profiles"]), violations=violations)
    if violations:
        return dict(**info, status="mesh_failed")
    del mesh
    started = time.monotonic()
    result, metadata, root = execute_native(relax, math.inf, Path(directory) / "static")
    info["static_s"] = time.monotonic() - started
    plan = metadata["execution_plan"]["backend_plan"]
    info.update(match_mesh(asset["mesh"], plan["mesh"]))
    # Solver fields and the equilibrium certificate use packed plan indices.
    mesh = mesh_data_from_ir(plan["mesh"])
    magnetic = mesh.elements[mesh.element_markers == 1]
    used = np.unique(magnetic)
    info["static_device"] = verify_device(metadata["execution_provenance"], "cpu")
    info["static_run_id"] = result["resolved_output_storage"]["run_id"]
    info["completion"] = result["completion"]
    if (plan["kind"] != "fem" or not plan["enable_exchange"] or not plan["enable_demag"]
            or not field_coverage(case, plan["mesh_build_report"]["size_fields_realized"])["complete"]):
        raise ValueError("solver plan lost shell refinement, exchange or demag")
    m = np.asarray(result["final_magnetization"])
    if (m.shape != mesh.nodes.shape or not np.isfinite(m).all()
            or not np.allclose(np.linalg.norm(m[used], axis=1), 1., atol=1e-6, rtol=0.)):
        raise ValueError("invalid magnetic endpoint")
    if not result["completion"].get("converged"):
        return dict(**info, status="not_converged")
    certificate = root / "equilibrium/recomputed_fem_linearization_certificate.v1.json"
    if not certificate.is_file():
        return dict(**info, status="uncertified")
    if not result["steps"] or not math.isfinite(result["steps"][-1]["e_total"]):
        raise ValueError("missing scalar record for equilibrium")
    info["energy_j"] = result["steps"][-1]["e_total"]
    info["accepted_steps"] = metadata["accepted_solver_steps"]
    info.update(equilibrium_evidence(result["completion"], json.loads(certificate.read_text()), m,
                                     mesh.topology_fingerprint_v3(), result["steps"][-1], info["accepted_steps"]))
    # Integrate the reduced magnetization over Ni only.
    volume, moment = 0., np.zeros(3)
    for i in range(0, len(magnetic), 32768):
        block = magnetic[i:i+32768]
        xyz = mesh.nodes[block]
        w = np.linalg.det(xyz[:, 1:] - xyz[:, :1]) / 6
        moment += w @ m[block].mean(axis=1)
        volume += w.sum()
    info["mean_m"] = (moment / volume).tolist()
    if not SCENARIOS[key][3]:
        return dict(**info, status="measured")
    del result, metadata, plan
    response = stage.to_ir(stage_index=1, include_geometry_assets=False)
    bind_response(relax, response, m)
    started = time.monotonic()
    try:
        rf, meta, root = execute_native(response, 0., Path(directory) / "rf")
        info["response_engine"] = _check_response_plan(meta, m, asset, info["solver_topology_sha256"])
        info["response_run_id"] = rf["resolved_output_storage"]["run_id"]
        info["response"] = response_evidence(root, mesh.nodes, magnetic, m)
    except (ValueError, KeyError, OSError, RuntimeError) as error:
        return dict(**info, status="response_failed", reason=str(error)[:1000])
    return dict(**info, status="measured", response_s=time.monotonic() - started)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scenario", required=True, choices=list(SCENARIOS))
    key = parser.parse_args().scenario
    case, field, angle, rf = SCENARIOS[key]
    limit = budget()
    report = dict(schema="woodpile.reconstruction.v1", scenario=key, device="cpu", case=case,
                  field_t=field, angle_deg=angle, response_requested=rf,
                  seconds=SECONDS, memory_bytes=limit, reproduction="NOT VERIFIED")
    if limit < 256 << 20:
        trial = dict(status="budget_exceeded", reason="insufficient service memory headroom",
                     elapsed_s=0., peak_rss_bytes=0)
    else:
        with tempfile.TemporaryDirectory(prefix="woodpile-r3-") as directory:
            trial = bounded_trial(case, SECONDS, limit, measurement=run_trial, key=key, directory=directory)
    print("WOODPILE_R3 " + json.dumps(dict(**report, trial=trial), allow_nan=False), flush=True)
    return 0 if trial["status"] == "measured" else 1


if __name__ == "__main__":
    raise SystemExit(main())
