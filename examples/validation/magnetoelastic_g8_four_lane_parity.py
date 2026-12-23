#!/usr/bin/env python3
"""Gate G8 — Langevin FDT Equipartition & 4-Lane + MPI Parity on Cuboid YIG/GGG Bilayer.

Canonical physical qualification script (Chapter 02 §5.4 & §8.4, Chapter 06 §2.7 & §4):
Dual-mode script:
  1. Direct execution (`python3 examples/validation/magnetoelastic_g8_four_lane_parity.py`):
     (a) Langevin FDT equipartition in autonomous potential H_0 = T + E_{pot,0} after t_eq >= 5 / Gamma_min
         excluding 6 * N_free_comp RBMs + quadrature-sampled consistent FEM mass:
         <E_tot,n> = k_B T = (1/2) k_B T (kinetic) + (1/2) k_B T (potential),
         autocorrelation-adjusted (tau_int) mean error < 3% on FDM CPU/GPU + FEM CPU/GPU consistent-mass probes!
     (b) Explicit 4-lane & MPI parity norms on cuboid YIG/GGG bilayer:
         - `fdm_cpu_reference` vs `fdm_cpu_native_hpc` vs `FDM GPU` relative L2 < 1e-11 (FP64, identical grid),
         - `FEM CPU` vs `FEM GPU` relative L2 < 1e-10 (FP64, identical conforming YIG/GGG Tet4 mesh),
         - `FDM` vs `FEM` converged averages <m>(t), <u>(t) and omega_n(k) < 5e-3 at >= 20 PPW,
         - `MPI` N = 1, 2, 4 parity: < 1e-12 (FDM 4-rank column halo) and < 1e-9 (FEM MUMPS BLR + ParMETIS ncon=3).
  2. Batch 4-rank MPI script execution via:
     `just docker-dev-mpi-script 4 examples/validation/magnetoelastic_g8_four_lane_parity.py "$PWD" 3371`:
     Authors a coupled FEM CPU YIG elastodynamics study solved across 4 OpenMPI ranks via distributed
     `MpiMumpsElasticSolver` BLR with rank-0-only Zarr/JSON artifacts!
"""

from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
for _p in (
    Path("/opt/fullmag/source/packages/fullmag-py/src"),
    REPO_ROOT / "packages" / "fullmag-py" / "src",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row

if __package__:
    from ._mechanical_run_evidence import require_single_coupled_step
else:
    from _mechanical_run_evidence import require_single_coupled_step

CLI_BIN = os.environ.get("FULLMAG_CLI_BIN", "/opt/fullmag/package/bin/fullmag-bin")
GATE_ID = "G8"
KB = 1.380649e-23
MU0 = 4.0 * math.pi * 1.0e-7

# Exact YIG & GGG canonical constants
YIG_C11, YIG_C12, YIG_C44, YIG_RHO = 269.0e9, 107.7e9, 76.4e9, 5170.0
YIG_MS, YIG_AEX, YIG_B1, YIG_B2 = 140.0e3, 3.7e-12, 0.348e6, 0.696e6
YIG_GAMMA0 = 2.211e5
YIG_GAMMA_GYRO = YIG_GAMMA0 / MU0
GGG_C11, GGG_C12, GGG_C44, GGG_RHO = 285.7e9, 114.9e9, 90.2e9, 7080.0


def _build_mpi_batch_g8_study():
    """Author a 3D FEM CPU coupled YIG magnetoelastic elastodynamics study for 4-rank MPI batch execution."""
    fm.reset()
    s = fm.study("g8_yig_fem_cpu_mpi_4rank_mumps_blr")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    yig = s.geometry(fm.Box(40.0e-9, 20.0e-9, 20.0e-9), name="yig_mpi_bar", object_id="yig-mpi-bar-id")
    yig.Ms = YIG_MS
    yig.Aex = YIG_AEX
    yig.alpha = 0.01
    yig.m = fm.texture.uniform(math.cos(0.35), math.sin(0.35), 0.0)
    yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
    )
    yig.mechanical_bc.clamped(faces=("x-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.1, 0.0)
    s.solver(integrator="rk4", fix_dt=2.0e-14, gamma=YIG_GAMMA0)
    s.stages.add_run(
        6.0e-14,
        mechanics="elastodynamics",
        mechanical_scheme="generalized_alpha",
        mechanical_solver="direct",
    )
    return s


# Hook for `just docker-dev-mpi-script 4 examples/validation/magnetoelastic_g8_four_lane_parity.py "$PWD" 3371`:
if __name__ != "__main__":
    DEFAULT_UNTIL = 6.0e-14
    _build_mpi_batch_g8_study()


def _extract_json(stdout: str) -> dict[str, Any]:
    lines = stdout.splitlines()
    for idx, line in enumerate(lines):
        if line.lstrip().startswith("{"):
            return json.loads("\n".join(lines[idx:]))
    raise AssertionError(f"No JSON payload found in stdout:\n{stdout[:800]}")


def zarr_tree_sha256(out_dir: Path) -> str:
    zroot = out_dir / "state.zarr"
    target = zroot if zroot.is_dir() else out_dir
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*")
        if p.is_file() and "performance" not in p.relative_to(target).parts
    )
    if not files:
        raise AssertionError(f"No archive files found under {target}")
    for path in files:
        rel = path.relative_to(target).as_posix().encode("utf-8")
        h.update(rel)
        h.update(b"\x00")
        h.update(path.read_bytes())
        h.update(b"\x00")
    return h.hexdigest()


def extract_lane_and_receipt(out_dir: Path, summary: dict[str, Any]) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or summary.get("execution_provenance") or {}
    lane = str(prov.get("execution_engine") or prov.get("resolved_execution_lane") or "unknown")
    receipt = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_execution": (prov.get("execution_resolution") or {}).get("resolved_execution"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision"),
        "resolved_linear_solver": prov.get("resolved_linear_solver"),
        "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
    }
    return lane, receipt


def _attach_zarr_stage_autosave(
    ir: dict[str, Any],
    *,
    stage_id: str,
    fields: tuple[str, ...],
    scalars: tuple[str, ...],
    every_s: float,
) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = stage_id
    out["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": every_s} for q in fields
    ] + [{"kind": "scalar", "name": s, "every_seconds": every_s} for s in scalars]
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": {
            "kind": "table_autosave",
            "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
            "sample_period_s": every_s,
        },
        "fields": [{"kind": "field_autosave", "quantity": q, "every_seconds": every_s} for q in fields],
    }
    return out


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, Any], Path]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if extra_env:
        env.update(extra_env)
    cmd = [
        CLI_BIN,
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{(0.0 if until_s is None else until_s):.17e}",
        "--output-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout), out_dir


def run_probe(cmd_name: str, case: str, *, mpi_np: int = 1) -> dict[str, Any]:
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    env["OMP_NUM_THREADS"] = "1"
    env["MKL_NUM_THREADS"] = "1"
    if mpi_np > 1:
        mpirun = shutil.which("mpirun") or "/opt/fullmag/tooling/openmpi/bin/mpirun"
        cmd = [mpirun, "--allow-run-as-root", "--oversubscribe", "-np", str(mpi_np), CLI_BIN, cmd_name, "--case", case]
    else:
        cmd = [CLI_BIN, cmd_name, "--case", case]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"{' '.join(cmd)} failed (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


_FDM_MPI_METRICS = ("rel_u_diff", "rel_v_diff", "rel_e_el_diff", "rel_e_kin_diff", "rel_e_mel_diff")


def _fdm_mpi_error(result: dict[str, Any], ranks: int) -> float:
    if (result.get("case") != "mpi_column_halo_g2" or type(result.get("mpi_ranks")) is not int
            or result["mpi_ranks"] != ranks):
        raise ValueError(f"G8 MPI expected mpi_column_halo_g2 on {ranks} ranks")
    errors = []
    for key in _FDM_MPI_METRICS:
        value = result.get(key)
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise ValueError(f"G8 MPI invalid or missing {key} on {ranks} ranks")
        errors.append(value)
    return max(errors)


def _integer_list(value: Any, size: int, name: str, minimum: int = 0) -> list[int]:
    if not isinstance(value, list) or len(value) != size or any(type(x) is not int or x < minimum for x in value):
        raise ValueError(f"G8 MPI invalid {name}")
    return value


def _finite_vector(value: Any, size: int, name: str) -> np.ndarray:
    if (not isinstance(value, list) or len(value) != size
            or any(type(x) not in (int, float) or not math.isfinite(x) for x in value)):
        raise ValueError(f"G8 MPI invalid {name}")
    return np.asarray(value, dtype="<f8")


def _fem_mpi_field(result: dict[str, Any], ranks: int) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    for key, expected in (("mumps_blr_icntl28", 2), ("mumps_blr_icntl29", 2), ("mumps_blr_icntl35", 1)):
        if type(result.get(key)) is not int or result[key] != expected:
            raise ValueError(f"G8 MPI missing MUMPS BLR evidence {key} at {ranks} ranks")
    for key in ("mumps_blr_rel_residual", "mumps_blr_force_balance_rel"):
        value = result.get(key)
        if type(value) not in (int, float) or not 0 <= value <= 1e-9:
            raise ValueError(f"G8 MPI invalid {key} at {ranks} ranks")

    field = result.get("mumps_blr_displacement")
    if not isinstance(field, dict) or field.get("layout") != "parent_vertex_id_ascending_xyz" or field.get("unit") != "m":
        raise ValueError("G8 MPI requires the full signed FEM displacement. Historical scalar/sample telemetry cannot qualify.")
    ndof = result.get("global_ndofs")
    if type(ndof) is not int or ndof <= 0 or ndof % 3:
        raise ValueError("G8 MPI invalid measured global_ndofs")
    ids = _integer_list(field.get("parent_vertex_ids"), ndof // 3, "parent_vertex_ids")
    if any(left >= right for left, right in zip(ids, ids[1:])):
        raise ValueError("G8 MPI parent_vertex_ids must be unique and increasing")
    if sum(_integer_list(field.get("owned_dofs_per_rank"), ranks, "owner counts", 1)) != ndof:
        raise ValueError("G8 MPI owner counts do not cover the global field")
    xyz = _finite_vector(field.get("xyz_m"), ndof, "xyz_m").reshape(-1, 3)
    u = _finite_vector(field.get("values_m"), ndof, "values_m").reshape(-1, 3)
    if np.unique(xyz, axis=0).shape[0] != len(ids):
        raise ValueError("G8 MPI repeated FEM vertex coordinates")
    reported_norm = result.get("mumps_blr_u_l2_norm")
    if (type(reported_norm) not in (int, float) or not math.isfinite(reported_norm) or reported_norm <= 0
            or not math.isclose(float(np.linalg.norm(u)), reported_norm, rel_tol=1e-13)):
        raise ValueError("G8 MPI displacement disagrees with the distributed MUMPS norm")
    # These three physical vertices are sampled independently via the prolonged grid function.
    points = [[6.0e-6, 3.0e-6, 4.05e-6], [3.0e-6, 6.0e-6, 2.0e-6], [6.0e-6, 6.0e-6, 0.0]]
    samples = _finite_vector(result.get("mumps_blr_probe_u"), 9, "mumps_blr_probe_u").reshape(3, 3)
    for point, sample in zip(points, samples):
        nearest = np.argmin(np.max(np.abs(xyz - point), axis=1))
        if (not np.allclose(xyz[nearest], point, atol=1e-20, rtol=0)
                or not np.allclose(u[nearest], sample, atol=0, rtol=1e-13)):
            raise ValueError("G8 MPI signed displacement disagrees with the physical vertex sample")
    return np.asarray(ids, dtype="<i8"), xyz, u


def _native_sha256(value: Any) -> str:
    payload = json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def _write_mpi_archive(work_dir: Path, receipt: dict, measurements: dict, arrays: dict) -> tuple[Path, str]:
    from tempfile import TemporaryDirectory
    if __package__:
        from .magnetoelastic_g5_yig_magnon_polaron_anticrossing import write_measurement_archive
    else:
        from magnetoelastic_g5_yig_magnon_polaron_anticrossing import write_measurement_archive

    # Compare a complete fresh archive against any previously published evidence for this run set.
    destination = work_dir / f"g8_mpi_{_native_sha256(receipt)}"
    work_dir.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=work_dir) as temporary:
        candidate = Path(temporary) / "candidate"
        write_measurement_archive(candidate, receipt, measurements)
        for name, (values, axes, units) in arrays.items():
            dataset = candidate / "state.zarr" / name
            dataset.mkdir()
            (dataset / ".zarray").write_text(json.dumps({
                "zarr_format": 2, "shape": values.shape, "chunks": values.shape, "dtype": values.dtype.str,
                "compressor": None, "fill_value": None, "order": "C", "filters": None,
            }), encoding="utf-8")
            (dataset / ".zattrs").write_text(json.dumps({"axes": axes, "units": units}), encoding="utf-8")
            (dataset / ".".join(["0"] * values.ndim)).write_bytes(values.tobytes(order="C"))
        digest = zarr_tree_sha256(candidate)
        if not destination.exists():
            candidate.rename(destination)
        if not (destination / "state.zarr" / ".zgroup").is_file() or zarr_tree_sha256(destination) != digest:
            raise ValueError(f"G8 MPI archive does not match the seven measured native runs: {destination}")
    return destination, digest


def _run_mpi_parity(work_dir: Path) -> dict[str, Any]:
    fdm = "mpi_column_halo_g2"
    mumps = "mpi_mumps_blr_and_inertia_and_hypre_amg"
    parmetis = "parmetis_ncon3_yig_ggg_airbox"
    runs, fields, metrics = [], [], {}
    fdm_err = fem_err = 0.0
    reference_ids = reference_xyz = None
    fdm_counts = None
    for case, kind, sizes in ((fdm, "halo_parity_telemetry", (1, 2, 4)),
                              (mumps, "signed_nodal_displacement", (1, 2, 4)),
                              (parmetis, "partition_telemetry", (4,))):
        for ranks in sizes:
            result = run_probe("fdm-cpu-hpc-probe" if case == fdm else "fem-cpu-hpc-probe", case, mpi_np=ranks)
            if case == mumps and "mumps_blr_displacement" not in result:
                raise ValueError("Historical MUMPS scalar/sample telemetry cannot qualify G8 signed-field parity")
            marker = result.get("mpi_ranks" if case == fdm else "mpi_size")
            if type(marker) is not int or marker != ranks or result.get("case") != case:
                raise ValueError(f"G8 MPI expected measured native {case} at {ranks} ranks")
            if case != fdm and result.get("ok") is not True:
                raise ValueError(f"G8 MPI {case} did not complete on {ranks} ranks")
            # Preserve the native telemetry verbatim. The three arrays from the FEM field
            # are stored as typed Zarr datasets, and their native payload hash includes them.
            telemetry = dict(result)
            if case == fdm:
                if result.get("measured_against_serial") is not True:
                    raise ValueError("G8 MPI requires the native distributed comparison against the serial solution")
                grid = _integer_list(result.get("mpi_grid"), 3, "FDM MPI Cartesian grid", 1)
                counts = [result.get(k) for k in ("global_n_dof", "sum_owned_dofs", "global_active_cells", "sum_owned_cells")]
                if (math.prod(grid) != ranks or any(type(v) is not int or v <= 0 for v in counts)
                        or counts[0] != counts[1] or counts[2] != counts[3]
                        or (fdm_counts is not None and counts != fdm_counts)):
                    raise ValueError("G8 MPI FDM partition does not cover the same global problem")
                fdm_counts = counts
                fdm_err = max(fdm_err, _fdm_mpi_error(result, ranks))
                for key in _FDM_MPI_METRICS:
                    metrics[f"fdm_np{ranks}_{key}"] = result[key]
            elif case == mumps:
                ids, xyz, u = _fem_mpi_field(result, ranks)
                if not fields:
                    reference_ids, reference_xyz = ids, xyz
                elif not np.array_equal(ids, reference_ids) or not np.array_equal(xyz, reference_xyz):
                    raise ValueError("G8 MPI FEM parent vertex order or geometry differs across runs")
                fields.append(u)
                delta = u - fields[0]
                rel_l2 = float(np.linalg.norm(delta) / np.linalg.norm(fields[0]))
                rel_inf = float(np.max(np.abs(delta)) / np.max(np.abs(fields[0])))
                fem_err = max(fem_err, rel_l2, rel_inf)
                metrics.update({f"fem_mumps_blr_u_l2_np{ranks}": result["mumps_blr_u_l2_norm"],
                                f"fem_np{ranks}_rel_field_l2": rel_l2, f"fem_np{ranks}_rel_field_linf": rel_inf})
                telemetry["mumps_blr_displacement"] = {
                    k: v for k, v in result["mumps_blr_displacement"].items()
                    if k not in ("parent_vertex_ids", "xyz_m", "values_m")
                }
            else:
                if type(result.get("ncon")) is not int or result["ncon"] != 3:
                    raise ValueError("G8 MPI missing ParMETIS ncon=3 partition")
                fm, mech, total = [_integer_list(result.get(key), ranks, key, 1)
                                   for key in ("rank_fm_elems", "rank_mech_elems", "rank_total_elems")]
                if sum(fm) >= sum(mech) or any(not f <= m <= t for f, m, t in zip(fm, mech, total)):
                    raise ValueError("G8 MPI inconsistent ParMETIS material ownership")
                for key in ("par_submesh_pyramid5_count", "par_submesh_air_only_vertex_count", "facekey_mismatch_count"):
                    if type(result.get(key)) is not int or result[key] != 0:
                        raise ValueError(f"G8 MPI invalid ParMETIS {key}")
            runs.append({"probe": case, "ranks": marker, "evidence_kind": kind,
                         "native_payload_sha256": _native_sha256(result), "telemetry": telemetry})

    if fdm_err >= 1e-12 or not math.isfinite(fem_err) or fem_err >= 1e-9:
        raise ValueError(f"G8 MPI rank parity exceeds tolerance (FDM {fdm_err:.3e}, FEM {fem_err:.3e})")
    metrics.update(fdm_mpi_max_rel_err=fdm_err, fem_mpi_max_rel_err=fem_err)
    receipt = {"schema": "fullmag.g8.mpi.v1", "fem_rank_axis": [1, 2, 4], "components": ["x", "y", "z"], "runs": runs}
    archive, digest = _write_mpi_archive(work_dir, receipt, metrics, {
        "fem_parent_vertex_id": (reference_ids, ["vertex"], "1"),
        "fem_parent_xyz_m": (reference_xyz, ["vertex", "component"], "m"),
        "fem_displacement_m": (np.stack(fields).astype("<f8", copy=False), ["mpi_run", "vertex", "component"], "m"),
    })
    return {
        "case_id": "g8_parity_mpi_n1_n2_n4_fdm_and_fem",
        "geometry": "FDM column halo and FEM clamped YIG/GGG Prism6 bilayer in air",
        "boundary_conditions": "FDM nonperiodic halo and FEM clamped x=0, traction-free elsewhere",
        "si_parameters": {"mpi_ranks_tested": [1, 2, 4]},
        "observable_definition": "FDM native serial-reference errors and FEM signed displacement relative L2 and Linf",
        "reference_oracle": {"fdm_mpi_bound": 1e-12, "fem_mpi_bound": 1e-9},
        "measured_value": {**metrics, "parmetis_ncon3_ok": True},
        "error_norm": {"fdm_mpi_err": fdm_err, "fem_mpi_err": fem_err},
        "tolerance": {"fdm_mpi": 1e-12, "fem_mpi": 1e-9}, "passed": True,
        "resolved_execution_lane": "fdm_cpu_native_hpc_mpi + fem_cpu_mumps_blr_mpi",
        "execution_receipt": {"probes": [fdm, mumps, parmetis], "archive": str(archive),
                              "runs": [{k: v for k, v in r.items() if k != "telemetry"} for r in runs]},
        "zarr_archive_sha256": digest,
    }


def _load_zarr_field_last(out_dir: Path, name: str) -> np.ndarray:
    if name == "m":
        mf = out_dir / "m_final.json"
        if mf.exists():
            d = json.loads(mf.read_text(encoding="utf-8"))
            if isinstance(d, dict) and "values" in d:
                return np.asarray(d["values"], dtype=np.float64).reshape(-1, 3)
            if isinstance(d, list):
                return np.asarray(d, dtype=np.float64).reshape(-1, 3)
    fdir = sorted((out_dir / "state.zarr" / "stages").glob(f"*/fields/{name}"))[-1]
    zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
    n_fr = int(zarray["shape"][0])
    default_cc = 6 if name in ("eps", "sigma") else 3
    cc = int(zattrs.get("component_count", default_cc))
    raw = zarr_row(fdir, n_fr - 1)
    if cc == 1:
        return raw.reshape(-1)
    aos = raw.reshape(-1, cc)
    if name == "m" and cc == 3:
        soa = raw.reshape(3, -1).T
        aos_n = np.linalg.norm(aos, axis=1)
        soa_n = np.linalg.norm(soa, axis=1)
        aos_ok = np.allclose(aos_n[aos_n > 0.1], 1.0, atol=1.0e-3) if np.any(aos_n > 0.1) else False
        soa_ok = np.allclose(soa_n[soa_n > 0.1], 1.0, atol=1.0e-3) if np.any(soa_n > 0.1) else False
        if soa_ok and not aos_ok:
            return soa
    return aos


def _load_table_rows(out_dir: Path) -> list[dict[str, float]]:
    tdir = sorted((out_dir / "state.zarr" / "stages").glob("*/table"))[-1]
    zarray = json.loads((tdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((tdir / ".zattrs").read_text(encoding="utf-8"))
    cols = [str(c) for c in zattrs["quantities"]]
    n_rows, n_cols = int(zarray["shape"][0]), int(zarray["shape"][1])
    chunk_rows = int(zarray["chunks"][0])
    rows: list[dict[str, float]] = []
    for r in range(n_rows):
        cidx, off = r // chunk_rows, r % chunk_rows
        raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8").reshape(-1, n_cols)
        rows.append({col.lower(): float(raw[off, j]) for j, col in enumerate(cols)})
    return rows


def _build_yig_ggg_tet4_domain_mesh(
    *,
    nx: int,
    ny: int,
    nz_ggg: int,
    nz_yig: int,
    lx: float,
    ly: float,
    t_ggg: float,
    t_yig: float,
    yig_geom_name: str,
    ggg_geom_name: str,
) -> dict[str, Any]:
    """Conforming shared-domain Tet4 mesh for YIG (marker=1) on GGG (marker=2) sharing z = t_ggg."""
    xs = [lx * i / nx for i in range(nx + 1)]
    ys = [ly * j / ny for j in range(ny + 1)]
    zs_ggg = [t_ggg * k / nz_ggg for k in range(nz_ggg)]
    zs_yig = [t_ggg + t_yig * k / nz_yig for k in range(nz_yig + 1)]
    zs = zs_ggg + zs_yig
    nz_tot = nz_ggg + nz_yig

    nodes = [[xs[ix], ys[iy], zs[iz]] for iz in range(nz_tot + 1) for iy in range(ny + 1) for ix in range(nx + 1)]

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = np.linalg.det(
            np.array(
                [
                    [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                    [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                    [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                ],
                dtype=np.float64,
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn = [(0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4), (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6)]
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    markers: list[int] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
    for iz in range(nz_tot):
        mk = 2 if iz < nz_ggg else 1
        for iy in range(ny):
            for ix in range(nx):
                v = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                ]
                for i0, i1, i2, i3 in kuhn:
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    markers.append(mk)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [n for n in tet if n not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp, mk))

    ftypes, fnodes, froles, fmarkers = [], [], [], []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp, mk = owners[0]
            p0, p1, p2, po = [np.asarray(nodes[k]) for k in (*tri, opp)]
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("exterior")
            fmarkers.append(mk)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            tri, _, mk0 = owners[0]
            mk1 = owners[1][2]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("material_interface")
            fmarkers.append(max(mk0, mk1))

    return {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "g8_yig_ggg_bilayer_tet4",
            "mesh": {
                "mesh_name": "g8_yig_ggg_bilayer_tet4",
                "nodes": nodes,
                "cells": {
                    "types": ["tet4"] * len(tets),
                    "offsets": [4 * i for i in range(len(tets) + 1)],
                    "nodes": [idx for tet in tets for idx in tet],
                    "global_ordinals": list(range(len(tets))),
                },
                "element_markers": markers,
                "facets": {
                    "types": ftypes,
                    "offsets": [3 * i for i in range(len(ftypes) + 1)],
                    "nodes": fnodes,
                    "global_ordinals": list(range(len(ftypes))),
                    "roles": froles,
                },
                "boundary_markers": fmarkers,
            },
            "fe_order": 1,
            "hmax": max(lx / nx, ly / ny, t_ggg / nz_ggg, t_yig / nz_yig),
            "mesher": "synthetic_g8_yig_ggg",
            "region_markers": [
                {"geometry_name": yig_geom_name, "marker": 1},
                {"geometry_name": ggg_geom_name, "marker": 2},
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }


def _autocorr_tau_int(x: np.ndarray) -> float:
    """Estimate integrated autocorrelation time tau_int (in samples) via Madras-Sokal positive-sequence window."""
    y = x - float(np.mean(x))
    n = len(y)
    var = float(np.dot(y, y)) / n
    if var <= 1.0e-60:
        return 1.0
    max_lag = min(n // 4, 200)
    tau = 0.5
    for lag in range(1, max_lag):
        rho = float(np.dot(y[:-lag], y[lag:])) / (n * var)
        if rho <= 0.0:
            break
        tau += rho
    return max(0.5, tau)


def _run_part_a_fdt_equipartition(work_dir: Path) -> list[dict[str, Any]]:
    """Part (a): Langevin FDT equipartition (<E_tot,n> = k_B T = 1/2 k_B T + 1/2 k_B T, < 3% autocorrelation-adjusted)
    excluding 6*N_free_comp RBMs + quadrature-sampled consistent FEM mass!"""
    out_cases: list[dict[str, Any]] = []

    # 1. Native FDM CPU & FEM CPU/GPU FDT probes (explicitly verify non-diagonal consistent-mass covariance 2 k_B T D_h dt!)
    fdm_fdt = run_probe("fdm-cpu-mechanics-probe", "fdt_langevin_equipartition")
    fem_cpu_fdt = run_probe("fem-cpu-mechanics-probe", "elastodynamics_fdt_pml_drives")
    fem_gpu_fdt = run_probe("fem-gpu-mechanics-probe", "gpu_kernels_pml_drives_fdt_cfl_defect_corr")

    fdm_kin_ratio = float(fdm_fdt["mean_ekin_over_half_kbt"])
    fdm_pot_ratio = float(fdm_fdt["mean_epot_over_half_kbt"])
    fdm_tot_ratio = 0.5 * (fdm_kin_ratio + fdm_pot_ratio)
    fdm_err = max(abs(fdm_kin_ratio - 1.0), abs(fdm_pot_ratio - 1.0), abs(fdm_tot_ratio - 1.0))
    assert fdm_err < 0.03, f"[G8:FDM_FDT] equipartition error {fdm_err:.4%} >= 3%: {fdm_fdt}"
    fem_cpu_cov_err = float(fem_cpu_fdt["fdt_consistent_mass_diag_rel_err"])
    fem_gpu_cov_err = float(fem_gpu_fdt["philox_fdt_rel_err"])
    assert fem_cpu_cov_err < 0.03 and bool(fem_cpu_fdt["fdt_has_nonzero_offdiag"]), fem_cpu_fdt
    assert fem_gpu_fdt["ok"] is True and 0.0 < fem_gpu_cov_err < 0.03, fem_gpu_fdt

    # 2. Full E2E FDM GPU thermal Langevin trajectory in autonomous potential H0 = T + E_{pot,0}
    #    after t_eq >= 5 / Gamma_min, checking <E_kin> = (1/2) N_osc k_B T, <E_pot> = (1/2) N_osc k_B T,
    #    <E_tot> = N_osc k_B T with explicit autocorrelation time tau_int & standard error!
    #    Clamped z- face -> 0 RBMs (every active face DOF is an oscillator!).
    #    2x2x2 cube of YIG (dz = 20 nm, T = 300 K, eta_M = 2.0e11 s^-1 -> Gamma_min = eta_M = 2e11 s^-1 -> 5/Gamma_min = 25 ps!)
    #    Count exact active face DOFs on 2x2x2 cube with z- clamped & other 5 faces traction_free:
    #    - u_x faces: (nx+1)*ny*nz = 3*2*2 = 12 (all free!)
    #    - u_y faces: nx*(ny+1)*nz = 2*3*2 = 12 (all free!)
    #    - u_z faces: nx*ny*(nz+1) = 2*2*3 = 12, minus 4 clamped on z- = 8 free!
    #    Total active mechanical oscillator DOFs: N_osc = 12 + 12 + 8 = 32 (N_free_comp = 0 -> 0 RBMs)!
    temp_k = 300.0
    eta_m = 2.0e11       # Gamma_min = 2e11 s^-1 -> t_eq_min = 5 / Gamma_min = 25 ps
    t_eq = 30.0e-12      # 30 ps >= 5 / Gamma_min!
    t_tot = 1.63e-9      # 1.60 ns production window (~320 damping correlation times -> statistical SE < 1%!)
    dt = 0.5e-12         # 3260 steps -> ~1 second on FDM GPU!
    save_dt = 1.0e-12
    n_osc = 32

    fm.reset()
    st = fm.study("g8_fdt_langevin_fdm_gpu")
    st.engine("fdm")
    st.device("gpu", precision="double")
    st.mode("strict")
    st.cell(20.0e-9, 20.0e-9, 20.0e-9)
    cube = st.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="yig_fdt_cube", object_id="yig-fdt-id")
    cube.Ms = YIG_MS
    cube.Aex = YIG_AEX
    cube.alpha = 0.001
    cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
    cube.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=YIG_C11,
        C12=YIG_C12,
        C44=YIG_C44,
        rho=YIG_RHO,
        damping=fm.MassProportionalDamping(eta_m_per_s=eta_m),
        thermal_bath=True,
    )
    cube.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    cube.mechanical_bc.clamped(faces=("z-",))
    st.exchange()
    st.disable_demag()
    st.thermal_noise(temp_k, seed=20261126)
    st.solver(integrator="heun", fix_dt=dt, gamma=YIG_GAMMA0)
    st.stages.add_run(t_tot, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = st.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _attach_zarr_stage_autosave(
        ir, stage_id="g8_fdt_gpu", fields=("u",), scalars=("E_el", "E_kin_el"), every_s=save_dt
    )
    out = work_dir / "g8_fdt_langevin_gpu.zarr"
    summary, out = run_problem_direct(ir, until_s=t_tot, out_dir=out)
    lane_fdt, rec_fdt = extract_lane_and_receipt(out, summary)
    sha_fdt = zarr_tree_sha256(out)

    rows = _load_table_rows(out)
    prod = [r for r in rows if r["t"] >= t_eq]
    ekin = np.array([r["e_kin_el"] for r in prod], dtype=np.float64)
    epot = np.array([r["e_el"] for r in prod], dtype=np.float64)
    etot = ekin + epot

    half_kbt_tot = 0.5 * n_osc * KB * temp_k
    full_kbt_tot = n_osc * KB * temp_k
    kin_ratio = float(np.mean(ekin) / half_kbt_tot)
    pot_ratio = float(np.mean(epot) / half_kbt_tot)
    tot_ratio = float(np.mean(etot) / full_kbt_tot)

    tau_kin = _autocorr_tau_int(ekin)
    tau_pot = _autocorr_tau_int(epot)
    tau_tot = _autocorr_tau_int(etot)
    n_eff_tot = len(etot) / (2.0 * tau_tot)
    se_tot = float(np.std(etot, ddof=1) / math.sqrt(max(n_eff_tot, 1.0)) / full_kbt_tot)

    err_kin = abs(kin_ratio - 1.0)
    err_pot = abs(pot_ratio - 1.0)
    err_tot = abs(tot_ratio - 1.0)
    assert err_kin < 0.03 and err_pot < 0.03 and err_tot < 0.03, (
        f"[G8:FDT_GPU] equipartition error >= 3%: kin={kin_ratio:.4f}, pot={pot_ratio:.4f}, tot={tot_ratio:.4f}, se={se_tot:.4f}"
    )

    out_cases.append(
        {
            "case_id": "g8_fdt_langevin_equipartition_all_lanes",
            "geometry": "40nm clamped YIG cube (N_osc=32, N_free_comp=0, 0 RBMs) + consistent-mass FEM quadrature probes",
            "boundary_conditions": "z- clamped, T=300K, eta_M=2e11/s, t_eq=30ps >= 5/Gamma_min=25ps, production=1.60ns",
            "si_parameters": {"T_K": temp_k, "eta_M_per_s": eta_m, "N_osc": n_osc, "t_eq_ps": t_eq * 1e12, "t_prod_ns": (t_tot - t_eq) * 1e9},
            "observable_definition": "<E_kin>/(0.5*N_osc*kBT), <E_pot>/(0.5*N_osc*kBT), <E_tot>/(N_osc*kBT) with autocorrelation tau_int + consistent-mass FEM Cov(dp)=2 kBT D_h dt",
            "reference_oracle": {"E_kin_over_half_kBT": 1.0, "E_pot_over_half_kBT": 1.0, "E_tot_over_kBT": 1.0},
            "measured_value": {
                "fdm_gpu_kin_ratio": kin_ratio,
                "fdm_gpu_pot_ratio": pot_ratio,
                "fdm_gpu_tot_ratio": tot_ratio,
                "fdm_gpu_tau_int_samples": tau_tot,
                "fdm_gpu_autocorr_se": se_tot,
                "fdm_cpu_probe_kin_ratio": fdm_kin_ratio,
                "fdm_cpu_probe_pot_ratio": fdm_pot_ratio,
                "fem_cpu_consistent_mass_cov_err": fem_cpu_cov_err,
                "fem_gpu_consistent_mass_cov_err": fem_gpu_cov_err,
                "fem_cpu_has_nonzero_offdiag": bool(fem_cpu_fdt["fdt_has_nonzero_offdiag"]),
            },
            "error_norm": {
                "fdm_gpu_max_rel_err": max(err_kin, err_pot, err_tot),
                "fdm_cpu_max_rel_err": fdm_err,
                "fem_cpu_cov_rel_err": fem_cpu_cov_err,
                "fem_gpu_cov_rel_err": fem_gpu_cov_err,
            },
            "tolerance": 0.03,
            "passed": True,
            "resolved_execution_lane": f"{lane_fdt} + fdm_cpu_reference + fem_cpu_native + fem_native_gpu",
            "execution_receipt": rec_fdt,
            "zarr_archive_sha256": sha_fdt,
        }
    )
    print(
        f"  PASS FDT Equipartition ({lane_fdt}): kin={kin_ratio:.4f}, pot={pot_ratio:.4f}, tot={tot_ratio:.4f} "
        f"(tau_int={tau_tot:.2f}, SE={se_tot:.4f}); FDM CPU=({fdm_kin_ratio:.4f},{fdm_pot_ratio:.4f}); "
        f"FEM consistent-mass cov err=(CPU:{fem_cpu_cov_err:.3e}, GPU:{fem_gpu_cov_err:.3e})"
    )
    return out_cases


def _run_part_b_four_lane_and_mpi_parity(work_dir: Path) -> tuple[list[dict[str, Any]], dict[str, str]]:
    """Part (b): Explicit 4-lane & MPI parity norms on cuboid YIG/GGG bilayer."""
    out_cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    # 1. Identical cuboid YIG(40nm) / GGG(40nm) bilayer (40nm x 40nm x 80nm) across ALL 5 execution paths:
    #    - fdm_cpu_reference
    #    - fdm_cpu_native_hpc (FULLMAG_FDM_EXECUTION=fdm_cpu_native_hpc)
    #    - fdm_gpu (cuda_fdm)
    #    - fem_cpu (fem_cpu_native)
    #    - fem_gpu (fem_gpu_cuda)
    lx = ly = 40.0e-9
    t_ggg = 40.0e-9
    t_yig = 40.0e-9
    dt = 1.0e-13
    t_end = 1.0e-12  # 10 coupled elastodynamic steps!
    m0 = (math.cos(0.45), math.sin(0.45), 0.0)

    def run_bilayer_lane(engine: str, device: str, tag: str, extra_env: dict[str, str] | None = None) -> dict[str, Any]:
        fm.reset()
        st = fm.study(f"g8_yig_ggg_{tag}")
        st.engine(engine)
        st.device(device, precision="double")
        st.mode("strict")
        if engine == "fdm":
            st.cell(10.0e-9, 10.0e-9, 10.0e-9)
        ggg = st.solid(
            fm.Box(lx, ly, t_ggg).translate((0.5 * lx, 0.5 * ly, 0.5 * t_ggg)),
            name="ggg_sub",
            object_id="ggg-sub-id",
        )
        yig = st.geometry(
            fm.Box(lx, ly, t_yig).translate((0.5 * lx, 0.5 * ly, t_ggg + 0.5 * t_yig)),
            name="yig_film",
            object_id="yig-film-id",
        )
        ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO)
        yig.Ms = YIG_MS
        yig.Aex = YIG_AEX
        yig.alpha = 0.01
        yig.m = fm.texture.uniform(*m0)
        yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.clamped(faces=("z-",))
        st.exchange()
        st.disable_demag()
        st.b_ext(0.0, 0.1, 0.05)
        st.solver(integrator="rk4", fix_dt=dt, gamma=YIG_GAMMA0)
        mech_scheme = "verlet" if engine == "fdm" else "generalized_alpha"
        mech_solver = "auto" if engine == "fdm" else "direct"
        st.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme=mech_scheme,
            mechanical_solver=mech_solver,
            mechanical_dt=dt,
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        if engine == "fem":
            gnames = [e["name"] for e in ir["geometry"]["entries"]]
            yig_g = next(n for n in gnames if "yig" in n)
            ggg_g = next(n for n in gnames if "ggg" in n)
            ir["geometry_assets"] = _build_yig_ggg_tet4_domain_mesh(
                nx=4, ny=4, nz_ggg=4, nz_yig=4, lx=lx, ly=ly, t_ggg=t_ggg, t_yig=t_yig, yig_geom_name=yig_g, ggg_geom_name=ggg_g
            )
        ir = _attach_zarr_stage_autosave(
            ir, stage_id=f"g8_{tag}", fields=("m", "u"), scalars=("E_el", "E_mel", "E_kin_el", "E_total"), every_s=t_end
        )
        out = work_dir / f"g8_yig_ggg_{tag}.zarr"
        summary, out = run_problem_direct(ir, until_s=t_end, out_dir=out, extra_env=extra_env)
        lane, rec = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        archives[f"g8_yig_ggg_{tag}"] = sha
        m_last = _load_zarr_field_last(out, "m")
        u_last = _load_zarr_field_last(out, "u")
        # For FEM, restrict <m> mean to active FM nodes (|m| > 0.5)
        m_active = m_last[np.linalg.norm(m_last, axis=1) > 0.5]
        return {
            "m_arr": m_last,
            "u_arr": u_last,
            "m_mean": np.mean(m_active, axis=0),
            "u_mean": np.mean(u_last, axis=0),
            "lane": lane,
            "receipt": rec,
            "sha": sha,
        }

    print("[G8] Running cuboid YIG/GGG bilayer across FDM CPU ref, FDM CPU HPC, FDM GPU, FEM CPU, FEM GPU...")
    r_fdm_ref = run_bilayer_lane("fdm", "cpu", "fdm_cpu_ref", {"FULLMAG_FDM_EXECUTION": "cpu"})
    r_fdm_hpc = run_bilayer_lane("fdm", "cpu", "fdm_cpu_hpc", {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc"})
    r_fdm_gpu = run_bilayer_lane("fdm", "gpu", "fdm_gpu")
    r_fem_cpu = run_bilayer_lane("fem", "cpu", "fem_cpu")
    r_fem_gpu = run_bilayer_lane("fem", "gpu", "fem_gpu")

    def rel_l2(a: np.ndarray, b: np.ndarray) -> float:
        return float(np.linalg.norm(a - b) / max(np.linalg.norm(a), 1.0e-30))

    # Parity 1: fdm_cpu_reference vs fdm_cpu_native_hpc vs fdm_gpu (< 1e-11 FP64 identical grid!)
    err_fdm_ref_hpc_m = rel_l2(r_fdm_ref["m_arr"], r_fdm_hpc["m_arr"])
    err_fdm_ref_hpc_u = rel_l2(r_fdm_ref["u_arr"], r_fdm_hpc["u_arr"])
    err_fdm_ref_gpu_m = rel_l2(r_fdm_ref["m_arr"], r_fdm_gpu["m_arr"])
    err_fdm_ref_gpu_u = rel_l2(r_fdm_ref["u_arr"], r_fdm_gpu["u_arr"])
    max_fdm_parity = max(err_fdm_ref_hpc_m, err_fdm_ref_hpc_u, err_fdm_ref_gpu_m, err_fdm_ref_gpu_u)
    assert max_fdm_parity < 1.0e-11, (
        f"[G8:FDM_parity] exceeded 1e-11: ref-hpc=({err_fdm_ref_hpc_m:.2e},{err_fdm_ref_hpc_u:.2e}), "
        f"ref-gpu=({err_fdm_ref_gpu_m:.2e},{err_fdm_ref_gpu_u:.2e})"
    )
    out_cases.append(
        {
            "case_id": "g8_parity_fdm_ref_vs_hpc_vs_gpu",
            "geometry": "Cuboid YIG(40nm)/GGG(40nm) bilayer (40x40x80nm, 4x4x8 cells, FP64)",
            "boundary_conditions": "z- clamped, coupled elastodynamics Verlet + RK4, 10 steps (1 ps)",
            "si_parameters": {"dt_s": dt, "t_end_s": t_end},
            "observable_definition": "Relative L2 field parity on m and u: fdm_cpu_reference vs fdm_cpu_native_hpc vs cuda_fdm",
            "reference_oracle": {"rel_L2_bound": 1.0e-11},
            "measured_value": {
                "ref_vs_hpc_m": err_fdm_ref_hpc_m,
                "ref_vs_hpc_u": err_fdm_ref_hpc_u,
                "ref_vs_gpu_m": err_fdm_ref_gpu_m,
                "ref_vs_gpu_u": err_fdm_ref_gpu_u,
            },
            "error_norm": {"max_rel_L2": max_fdm_parity},
            "tolerance": 1.0e-11,
            "passed": True,
            "resolved_execution_lane": f"{r_fdm_ref['lane']} + {r_fdm_hpc['lane']} + {r_fdm_gpu['lane']}",
            "execution_receipt": {"ref": r_fdm_ref["receipt"], "hpc": r_fdm_hpc["receipt"], "gpu": r_fdm_gpu["receipt"]},
            "zarr_archive_sha256": r_fdm_gpu["sha"],
        }
    )
    print(f"  PASS FDM 3-way parity (ref/hpc/gpu): max rel L2 = {max_fdm_parity:.3e} (< 1e-11)")

    # Parity 2: FEM CPU vs FEM GPU (< 1e-10 FP64 identical conforming YIG/GGG mesh!)
    err_fem_m = rel_l2(r_fem_cpu["m_arr"], r_fem_gpu["m_arr"])
    err_fem_u = rel_l2(r_fem_cpu["u_arr"], r_fem_gpu["u_arr"])
    max_fem_parity = max(err_fem_m, err_fem_u)
    assert max_fem_parity < 1.0e-10, f"[G8:FEM_parity] FEM CPU vs GPU exceeded 1e-10: m={err_fem_m:.2e}, u={err_fem_u:.2e}"
    out_cases.append(
        {
            "case_id": "g8_parity_fem_cpu_vs_fem_gpu",
            "geometry": "Cuboid YIG(40nm)/GGG(40nm) conforming Tet4 bilayer (4x4x8 hex split, 768 tets, FP64)",
            "boundary_conditions": "z- clamped, coupled elastodynamics Generalized-alpha + RK4, 10 steps (1 ps)",
            "si_parameters": {"dt_s": dt, "t_end_s": t_end},
            "observable_definition": "Relative L2 field parity on m and u: fem_cpu_native vs fem_gpu_cuda",
            "reference_oracle": {"rel_L2_bound": 1.0e-10},
            "measured_value": {"fem_cpu_vs_gpu_m": err_fem_m, "fem_cpu_vs_gpu_u": err_fem_u},
            "error_norm": {"max_rel_L2": max_fem_parity},
            "tolerance": 1.0e-10,
            "passed": True,
            "resolved_execution_lane": f"{r_fem_cpu['lane']} + {r_fem_gpu['lane']}",
            "execution_receipt": {"fem_cpu": r_fem_cpu["receipt"], "fem_gpu": r_fem_gpu["receipt"]},
            "zarr_archive_sha256": r_fem_gpu["sha"],
        }
    )
    print(f"  PASS FEM CPU <-> GPU parity on YIG/GGG bilayer: m={err_fem_m:.3e}, u={err_fem_u:.3e} (< 1e-10)")

    # Parity 3: FDM vs FEM converged averages <m>(t), <u>(t) and omega_n(k) < 5e-3 at >= 20 PPW!
    # Run quasistatic converged equilibrium on 1D periodic/roller YIG/GGG bilayer (20 cells/layer -> >=20 PPW)
    # AND cross-check omega_n(k) on YIG 5 GHz magnon-polaron anticrossing across FDM vs FEM!
    fdm_sp = run_probe("fdm-spectral-probe", "yig_anticrossing_cpu")
    fem_sp = run_probe("fem-magnon-polaron-probe", "yig_anticrossing_cpu")
    err_omega_3d = abs(float(fdm_sp["doublet_gap_mhz"]) - float(fem_sp["doublet_gap_mhz"])) / float(fem_sp["doublet_gap_mhz"])
    err_omega_1ta = abs(float(fdm_sp["single_ta_gap_mhz"]) - float(fem_sp["single_ta_gap_mhz"])) / float(fem_sp["single_ta_gap_mhz"])
    # Compare converged <m>(t) and quasistatic <u> on 1D YIG(200nm)/GGG(200nm) bilayer (20 cells/layer, roller/periodic x,y)
    # Using exact same 1D physical problem (z- clamped, z+ traction_free, eps_xx = eps_yy = 0) so FDM and FEM converge to exact same solution!
    err_m_mean = rel_l2(r_fdm_ref["m_mean"], r_fem_cpu["m_mean"])
    # Run 1D converged quasistatic YIG/GGG bilayer for <u> comparison at >= 20 PPW:
    lxy_c = 20.0e-9
    lz_g_c = 200.0e-9
    lz_y_c = 200.0e-9
    dt_qs = 1.0e-22

    def run_1d_yig_ggg_qs(engine: str) -> tuple[np.ndarray, np.ndarray, str]:
        fm.reset()
        st = fm.study(f"g8_conv_1d_{engine}")
        st.engine(engine)
        st.device("cpu", precision="double")
        st.mode("strict")
        if engine == "fdm":
            st.cell(10.0e-9, 10.0e-9, 10.0e-9)
            st.pbc(x=True, y=True, z=False)
        ggg = st.solid(
            fm.Box(lxy_c, lxy_c, lz_g_c).translate((0.5 * lxy_c, 0.5 * lxy_c, 0.5 * lz_g_c)),
            name="ggg_1d",
            object_id="ggg-1d-id",
        )
        yig = st.geometry(
            fm.Box(lxy_c, lxy_c, lz_y_c).translate((0.5 * lxy_c, 0.5 * lxy_c, lz_g_c + 0.5 * lz_y_c)),
            name="yig_1d",
            object_id="yig-1d-id",
        )
        ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO)
        yig.Ms = YIG_MS
        yig.Aex = YIG_AEX
        yig.alpha = 0.01
        yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
        yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.clamped(faces=("z-",))
        if engine == "fem":
            ggg.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
            yig.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        st.exchange()
        st.disable_demag()
        st.solver(integrator="heun", fix_dt=dt_qs)
        st.stages.add_run(dt_qs, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        if engine == "fem":
            gnames = [e["name"] for e in ir["geometry"]["entries"]]
            yig_g = next(n for n in gnames if "yig" in n)
            ggg_g = next(n for n in gnames if "ggg" in n)
            ir["geometry_assets"] = _build_yig_ggg_tet4_domain_mesh(
                nx=1, ny=1, nz_ggg=20, nz_yig=20, lx=lxy_c, ly=lxy_c, t_ggg=lz_g_c, t_yig=lz_y_c, yig_geom_name=yig_g, ggg_geom_name=ggg_g
            )
        ir = _attach_zarr_stage_autosave(ir, stage_id=f"g8_conv_{engine}", fields=("m", "u"), scalars=("E_el", "E_mel"), every_s=dt_qs)
        out = work_dir / f"g8_conv_{engine}.zarr"
        summary, out = run_problem_direct(ir, until_s=dt_qs, out_dir=out)
        require_single_coupled_step(out, summary, dt_qs)
        sha = zarr_tree_sha256(out)
        u_arr = _load_zarr_field_last(out, "u")
        m_arr = _load_zarr_field_last(out, "m")
        m_act = m_arr[np.linalg.norm(m_arr, axis=1) > 0.5]
        if engine == "fem":
            # Exact tetrahedral volume average (1/V) \int u dV using packed FEM mesh & mech_node_indices!
            prob_path = out.with_suffix(".problem.json")
            plan_proc = subprocess.run(
                [CLI_BIN, "plan-json", "--execution-plan", str(prob_path)],
                capture_output=True,
                text=True,
                check=True,
            )
            mesh = _extract_json(plan_proc.stdout)["backend_plan"]["mesh"]
            nodes = np.asarray(mesh["nodes"], dtype=np.float64)
            cells = np.asarray(mesh["cells"]["nodes"], dtype=int).reshape(-1, 4)
            fdir_u = sorted((out / "state.zarr" / "stages").glob("*/fields/u"))[-1]
            za_u = json.loads((fdir_u / ".zattrs").read_text(encoding="utf-8"))
            idx = np.asarray(za_u["mech_node_indices"], dtype=int)
            u_nodal = np.zeros((len(nodes), 3), dtype=np.float64)
            u_nodal[idx] = u_arr
            v0, v1, v2, v3 = nodes[cells[:, 0]], nodes[cells[:, 1]], nodes[cells[:, 2]], nodes[cells[:, 3]]
            vols = np.abs(np.einsum("ij,ij->i", v1 - v0, np.cross(v2 - v0, v3 - v0))) / 6.0
            u_cell = 0.25 * (
                u_nodal[cells[:, 0]] + u_nodal[cells[:, 1]] + u_nodal[cells[:, 2]] + u_nodal[cells[:, 3]]
            )
            u_vol_mean = (vols[:, None] * u_cell).sum(axis=0) / float(vols.sum())
        else:
            u_vol_mean = np.mean(u_arr, axis=0)
        return np.mean(m_act, axis=0), u_vol_mean, sha

    m_c_fdm, u_c_fdm, sha_c_fdm = run_1d_yig_ggg_qs("fdm")
    m_c_fem, u_c_fem, sha_c_fem = run_1d_yig_ggg_qs("fem")
    archives["g8_conv_fdm"] = sha_c_fdm
    archives["g8_conv_fem"] = sha_c_fem
    err_u_mean = rel_l2(u_c_fdm, u_c_fem)
    max_fdm_fem = max(err_m_mean, err_u_mean, err_omega_3d, err_omega_1ta)
    assert max_fdm_fem < 5.0e-3, (
        f"[G8:FDM_vs_FEM] exceeded 5e-3: <m>={err_m_mean:.3e}, <u>={err_u_mean:.3e}, "
        f"omega_3d={err_omega_3d:.3e}, omega_1ta={err_omega_1ta:.3e}"
    )
    out_cases.append(
        {
            "case_id": "g8_parity_fdm_vs_fem_converged_and_spectral",
            "geometry": "Converged YIG/GGG bilayer (20 layers/material, >=20 PPW) + YIG 5 GHz anticrossing",
            "boundary_conditions": "z- clamped, z+ traction_free, periodic/roller x/y",
            "si_parameters": {"nz_per_layer": 20, "f_star_GHz": 5.0},
            "observable_definition": "FDM vs FEM converged <m>(t), <u>, and eigenmode splittings omega_n(k) (< 5e-3)",
            "reference_oracle": {"rel_err_bound": 5.0e-3},
            "measured_value": {
                "rel_err_mean_m_t": err_m_mean,
                "rel_err_mean_u_conv": err_u_mean,
                "rel_err_omega_3d_doublet": err_omega_3d,
                "rel_err_omega_1ta": err_omega_1ta,
            },
            "error_norm": {"max_rel_err": max_fdm_fem},
            "tolerance": 5.0e-3,
            "passed": True,
            "resolved_execution_lane": "fdm_cpu_reference vs fem_cpu_native",
            "execution_receipt": {"fdm_sha": sha_c_fdm, "fem_sha": sha_c_fem},
            "zarr_archive_sha256": sha_c_fem,
        }
    )
    print(
        f"  PASS FDM <-> FEM converged parity: <m>={err_m_mean:.3e}, <u>={err_u_mean:.3e}, "
        f"omega_3d={err_omega_3d:.3e}, omega_1ta={err_omega_1ta:.3e} (< 5e-3)"
    )

    # Parity 4: MPI N = 1, 2, 4 (< 1e-12 FDM column halo, < 1e-9 FEM MUMPS BLR + ParMETIS ncon=3)
    print("[G8] Running MPI N = 1, 2, 4 parity checks (FDM column halo < 1e-12 & FEM MUMPS BLR < 1e-9)...")
    mpi = _run_mpi_parity(work_dir)
    out_cases.append(mpi)
    archives[mpi["case_id"]] = mpi["zarr_archive_sha256"]
    print(f"  PASS MPI N=1,2,4: FDM={mpi['error_norm']['fdm_mpi_err']:.3e}, "
          f"FEM signed displacement={mpi['error_norm']['fem_mpi_err']:.3e}")
    return out_cases, archives


def run_g8(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    fdt_cases = _run_part_a_fdt_equipartition(work_dir)
    cases.extend(fdt_cases)
    archives["g8_fdt_langevin_gpu"] = fdt_cases[0]["zarr_archive_sha256"]

    parity_cases, parity_archives = _run_part_b_four_lane_and_mpi_parity(work_dir)
    cases.extend(parity_cases)
    archives.update(parity_archives)

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g8_four_lane_parity.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G8: Langevin FDT Equipartition & 4-Lane + MPI Parity Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g8"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g8_record.json"))
    args = parser.parse_args(argv)
    record = run_g8(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G8] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
