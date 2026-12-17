"""Magnetoelastic checks for a loaded cube, a split bilayer and a YIG/GGG stack."""
from __future__ import annotations

import argparse
import csv
import json
import math
from pathlib import Path

import numpy as np

if __package__:
    from . import magnetoelastic_g1_variational_fd as g1
    from ._mechanical_run_evidence import extract_lane_and_receipt
else:
    import magnetoelastic_g1_variational_fd as g1
    from _mechanical_run_evidence import extract_lane_and_receipt


def check_multilayer_relaxation_samples(output: Path, steps: int) -> None:
    """Check the accepted-step clock and both copies of the YIG/GGG fields."""
    import zarr

    meta = json.loads((output / "metadata.json").read_bytes())
    proof = meta["execution_provenance"]
    assert proof["execution_engine"] == "cuda_native_multilayer_convolution"
    assert proof["resolved_energy_minimizer"] == "projected_gradient_bb"
    assert proof["lossy_fallback_used"] is False
    assert meta["accepted_solver_steps"] == steps
    expected = list(range(steps + 1))
    with (output / "scalars.csv").open(newline="", encoding="utf-8-sig") as src:
        csv_steps = [int(row["step"]) for row in csv.DictReader(src)]
    assert csv_steps == expected, (csv_steps, expected)
    assert meta["scalar_rows"] == len(expected)
    assert meta["field_snapshots"] == 3 * len(expected), meta["field_snapshots"]

    state = output / "state.zarr"
    stage, = (state / "stages").glob("stage_*")
    samples = [json.loads(line) for line in (state / "continuous/index.jsonl").read_text().splitlines()]
    assert all(row["coordinate"]["kind"] == "accepted_step" for row in samples)
    assert [
        row["coordinate"]["accepted_step"] for row in samples if row["sample_kind"] == "table"
    ] == expected
    fields = sorted(
        (row["coordinate"]["accepted_step"], row["payload_ref"].split("/")[-2])
        for row in samples if row["sample_kind"] == "field"
    )
    assert fields == [(k, q) for k in expected for q in ("eps", "m", "u")]
    table = zarr.open_array(str(stage / "table"), mode="r")
    values = dict(zip(table.attrs["quantities"], np.asarray(table[:]).T))
    np.testing.assert_array_equal(values["step"], expected)
    assert np.all(values["t"] == 0.0) and np.all(values["e_el"] > 0.0)
    # Homogeneous clamping, no loads, quadratic elasticity and linear magnetostriction.
    np.testing.assert_allclose(values["e_mel"], -2 * values["e_el"], rtol=1e-8, atol=0)
    for name in ("m", "u", "eps"):
        series = zarr.open_array(str(stage / "fields" / name), mode="r")
        assert series.shape[0] == len(expected)
        for k in expected:
            file = f"step_{k:06d}.json"
            folders = [output / "fields" / name]
            if name == "m":
                folders = [folders[0] / layer for layer in ("layer-yig1", "layer-yig2")]
            regular = [json.loads((folder / file).read_bytes()) for folder in folders]
            assert all(item["step"] == k and item["time"] == 0.0 for item in regular)
            row = np.concatenate([np.asarray(item["values"]).ravel() for item in regular])
            assert np.isfinite(row).all()
            np.testing.assert_array_equal(series[k], row)
        assert np.any(series[0] != series[steps]), name


def build_cube(engine: str, device: str, increment: float, *, loaded_step: str | None = None):
    fm = g1.fm
    fm.reset()
    study = fm.study(f"uniform_stress_{engine}_{device}")
    study.engine(engine)
    study.device(device, precision="double")
    study.mode("strict")
    size = 40e-9
    if engine == "fdm":
        study.cell(10e-9, 10e-9, 10e-9)
    else:
        study.objects.mesh.defaults(hmax=20e-9, order=1)
    cube = study.geometry(fm.Box(size, size, size), name="cube", object_id="cube-id")
    cube.Ms = 140e3
    cube.Aex = 3.7e-12
    cube.alpha = 0.05
    cube.m = fm.texture.uniform(0.96, 0.28, 0.0) if loaded_step else fm.texture.uniform(1, 0, 0)
    c11, c12, c44 = 269e9, 107.7e9, 76.4e9
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=-1.5 * 20e-6 * (c11 - c12), B2=-3 * 15e-6 * c44,
        include_rotation=False, anisotropy_reference="clamped",
    )
    study.exchange()
    study.disable_demag()
    stress = increment * (c11 - c12)
    study.add(fm.MechanicalLoad(
        kind="prescribed_stress", stress=(stress, -0.5 * stress, -0.5 * stress, 0., 0., 0.)
    ))
    study.stages.add_relax(
        algorithm=loaded_step or "projected_gradient_bb", mechanics="quasistatic",
        mechanical_solver="direct", elastic_rtol=1e-14,
        **({"tolA": 1e-12, "max_steps": 1} if loaded_step else {}),
    )
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    if len(ir["mechanical_loads"]) != 1 or ir["mechanical_loads"][0]["stress"][0] != stress:
        raise AssertionError("Study stage lost the signed external stress")
    nodes, tets = None, None
    if engine == "fem":
        ir["geometry_assets"], nodes, tets = g1.build_tet4_box_mesh(
            ir["geometry"]["entries"][0]["name"], 2, 2, 2, (size,) * 3, (-size / 2,) * 3,
        )
    ir = g1._attach_zarr_stage_autosave(
        ir, stage_id=f"stress_{engine}_{device}", fields=("m", "u", "eps", "sigma"),
        scalars=("E_el", "E_mel", "E_total"), every_s=1e-12,
    )
    return ir, nodes, tets


def _cube_response(spin: np.ndarray, sxx: float) -> tuple[float, float, float]:
    """Internal and loaded energy densities (J/m³) and signed xy torque (A/m)."""
    x, y, z = spin / np.linalg.norm(spin)
    b1, b2 = -4.839e6, -3.438e6
    stress = np.array([sxx, -sxx / 2, -sxx / 2, 0., 0., 0.])
    mel = np.array([b1 * (v * v - 1 / 3) for v in (x, y, z)] + [b2 * y * z, b2 * x * z, b2 * x * y])
    stiffness = np.diag([161.3e9] * 3 + [76.4e9] * 3)
    stiffness[:3, :3] += 107.7e9
    strain = np.linalg.solve(stiffness, stress - mel)
    energy = 0.5 * strain @ stiffness @ strain + mel @ strain
    gx = 2 * b1 * x * strain[0] + b2 * (y * strain[5] + z * strain[4])
    gy = 2 * b1 * y * strain[1] + b2 * (x * strain[5] + z * strain[3])
    torque = (y * gx - x * gy) / (4e-7 * math.pi * 140e3)
    return float(energy), float(energy - stress @ strain), float(torque)


def check_loaded_step(output: Path, summary: dict, sxx: float) -> dict:
    """Check a nonstationary step without interpreting the internal energy as a potential."""
    meta = json.loads((output / "metadata.json").read_text())
    frames = json.loads((output / "frames.json").read_text())["frames"]
    with (output / "scalars.csv").open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    if (summary["final_step"] != 1 or meta["accepted_solver_steps"] != 1
            or [int(r["step"]) for r in rows] != [0, 1]
            or [f["step"] for f in frames] != [0, 1]
            or any(set(f["quantity_ids"]) != {"m", "u", "eps", "sigma"} for f in frames)):
        raise AssertionError(f"{output}: expected an initial state and one accepted update")
    samples = []
    for index, row in enumerate(rows):
        spin = np.array([float(row[k]) for k in ("mx", "my", "mz")])
        if index == 0:
            np.testing.assert_allclose(spin, [0.96, 0.28, 0.0], rtol=0, atol=1e-12)
        field = g1.load_field(output, "m", index=index)
        np.testing.assert_allclose(field, np.broadcast_to(spin, field.shape), rtol=0, atol=1e-10)
        internal, potential, torque = _cube_response(spin, sxx)
        measured = [float(row["E_total"]) / (40e-9)**3, float(row["max_torque_Apm"])]
        np.testing.assert_allclose(measured, [internal, abs(torque)], rtol=1e-8, atol=1e-6)
        samples.append((internal, potential, spin[0]))
    delta_u, delta_phi, delta_mx = np.subtract(samples[1], samples[0])
    if not (delta_phi < -1e-7 and delta_mx * sxx > 0 and (sxx > 0 or delta_u > 0)):
        raise AssertionError(f"{output}: wrong energy change under fixed stress {samples}")
    return {"delta_potential_J_m3": float(delta_phi), "delta_internal_J_m3": float(delta_u)}


def check_tilted(work_dir: Path) -> list[dict]:
    work_dir.mkdir(parents=True, exist_ok=False)
    records = []
    lanes = (("fdm", "cpu", "fdm_cpu_reference"), ("fdm", "cpu", "fdm_cpu_native_hpc"),
             ("fdm", "gpu", "fdm_gpu_cuda"), ("fem", "cpu", "fem_cpu_native"), ("fem", "gpu", "fem_native_gpu"))
    for engine, device, expected in lanes:
        for algorithm in ("projected_gradient_bb", "nonlinear_cg"):
            for increment in (-1e-5, 1e-5):
                tag = "positive" if increment > 0 else "negative"
                output = work_dir / f"{expected}_{algorithm}_{tag}.zarr"
                ir, _, _ = build_cube(engine, device, increment, loaded_step=algorithm)
                env = {}
                if engine == "fdm" and device == "cpu":
                    env["FULLMAG_FDM_EXECUTION"] = "cpu" if expected == "fdm_cpu_reference" else expected
                summary, _ = g1.run_problem_direct(ir, until_s=1e-11, out_dir=output, extra_env=env)
                lane, receipt = g1.extract_lane_and_receipt(
                    output, summary, expected_engine=engine, expected_device=device, expected_minimizer=algorithm,
                )
                if lane != expected:
                    raise AssertionError(f"{output}: expected {expected}, got {lane}")
                sxx = ir["mechanical_loads"][0]["stress"][0]
                result = check_loaded_step(output, summary, sxx)
                records.append({"lane": lane, "receipt": receipt, "algorithm": algorithm, "sxx_Pa": sxx,
                                "archive": output.name, "sha256": g1.zarr_tree_sha256(output), **result})
                (work_dir / "results.json").write_text(json.dumps(records, indent=2, allow_nan=False))
    return records


def build_split_body(device: str, force: tuple[float, float, float]):
    """A freely translating bilayer. No interface spring can act in the exact solution."""
    fm = g1.fm
    fm.reset()
    study = fm.study("split_body")
    study.engine("fdm")
    study.device(device, precision="double")
    study.mode("strict")
    study.cell(10e-9, 10e-9, 10e-9)
    study.pbc(x=True, y=True, z=False, demag="open")
    block = fm.Box(20e-9, 20e-9, 40e-9)
    lower = study.geometry(block.translate((10e-9, 10e-9, 20e-9)), name="bottom", object_id="bottom-id")
    upper = study.solid(block.translate((10e-9, 10e-9, 60e-9)), name="top", object_id="top-id")
    for obj in (lower, upper):
        obj.elasticity = fm.Elasticity.isotropic(E=70e9, nu=0.3, rho=2700.0)
    # A uniform decoupled magnet selects the same coupled driver on all three lanes.
    lower.Ms = 140e3
    lower.Aex = 3.7e-12
    lower.alpha = 0.05
    lower.m = fm.texture.uniform(0.0, 0.0, 1.0)
    lower.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=0.0, B2=0.0, include_rotation=False, anisotropy_reference="clamped",
    )
    study.exchange()
    study.disable_demag()
    lower.mechanical_bc.traction_free(faces=("z-",))
    upper.mechanical_bc.traction_free(faces=("z+",))
    study.mechanical_interfaces.add_schoenberg(
        "contact", lower, upper, k_n=2e18, k_t=1e18, normal=(0.0, 0.0, 1.0),
    )
    study.add(fm.MechanicalLoad(kind="body_force", f=force))
    dt = 1e-13
    study.solver(integrator="heun", fix_dt=dt)
    study.stages.add_run(3 * dt, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    return g1._attach_zarr_stage_autosave(
        ir, stage_id="uniform_acceleration", fields=("u", "m"),
        scalars=("E_el", "E_kin_el", "E_total"), every_s=dt,
    )


def check_free_translation(output: Path, summary: dict, force: tuple[float, float, float]) -> dict:
    """Compare every cell and time, including the two layers next to the split faces."""
    frames = json.loads((output / "frames.json").read_text())["frames"]
    meta = json.loads((output / "metadata.json").read_text())
    if (summary["final_step"] != 3 or meta["accepted_solver_steps"] != 3
            or [row["step"] for row in frames] != [0, 1, 2, 3]):
        raise AssertionError(f"{output}: missing initial, intermediate or terminal state")
    worst = 0.0
    for step, frame in enumerate(frames):
        t = step * 1e-13
        if not math.isclose(t, frame["time_s"], rel_tol=2e-15, abs_tol=0.0):
            raise AssertionError(f"{output}: unexpected time for step {step}")
        expected = 0.5 * (np.asarray(force) / 2700.0) * t**2
        u = g1.load_field(output, "u", index=step)
        if u.shape != (32, 3) or not np.isfinite(u).all():
            raise AssertionError(f"{output}: expected 32 finite three-component displacements")
        error = float(np.max(np.abs(u - expected)))
        worst = max(worst, error)
        if error > 2e-25:
            raise AssertionError(f"{output}: step {step} translation error {error:.6g} m")
    return {"max_displacement_error_m": worst}


def check_split_body(work_dir: Path) -> list[dict]:
    work_dir.mkdir(parents=True, exist_ok=False)
    records = []
    for device, expected in (("cpu", "fdm_cpu_reference"), ("cpu", "fdm_cpu_native_hpc"), ("gpu", "fdm_gpu_cuda")):
        for tag, force in (("plus", (0.0, 0.0, 2.7e16)), ("minus", (0.0, 0.0, -2.7e16)),
                           ("mixed", (2.7e16, -1.35e16, 2.7e16))):
            output = work_dir / f"{expected}_{tag}.zarr"
            ir = build_split_body(device, force)
            env = {}
            if device == "cpu":
                env["FULLMAG_FDM_EXECUTION"] = "cpu" if expected == "fdm_cpu_reference" else expected
            summary, _ = g1.run_problem_direct(ir, until_s=3 * 1e-13, out_dir=output, extra_env=env)
            lane, receipt = extract_lane_and_receipt(
                output, summary, expected_engine="fdm", expected_device=device,
            )
            if lane != expected:
                raise AssertionError(f"{output}: expected {expected}, got {lane}")
            if device == "gpu":
                mask = receipt["fdm_gpu_execution_receipt"]["executed_device_operator_mask"]
                if not mask & (1 << 19) or not mask & (1 << 8):
                    raise AssertionError(f"{output}: expected coupled Verlet on CUDA")
            result = check_free_translation(output, summary, force)
            records.append({"lane": lane, "receipt": receipt, "force_N_m3": force,
                            "archive": output.name, "sha256": g1.zarr_tree_sha256(output), **result})
            (work_dir / "results.json").write_text(json.dumps(records, indent=2, allow_nan=False))
    return records


def check(work_dir: Path) -> list[dict]:
    work_dir.mkdir(parents=True, exist_ok=False)
    records = []
    for engine in ("fdm", "fem"):
        for device in ("cpu", "gpu"):
            for increment in (1e-5, -1e-5):
                tag = "positive" if increment > 0 else "negative"
                output = work_dir / f"stress_{tag}_{engine}_{device}.zarr"
                ir, nodes, tets = build_cube(engine, device, increment)
                summary, _ = g1.run_problem_direct(ir, until_s=1e-11, out_dir=output)
                lane, receipt = g1.extract_lane_and_receipt(
                    output, summary, expected_engine=engine, expected_device=device,
                )
                if engine == "fdm":
                    measured = g1.load_field(output, "eps")[:, 0]
                else:
                    # Infer every element's gradient from its four nodal displacements.
                    u = g1.load_field(output, "u")
                    tets = np.asarray(tets, dtype=np.int64)
                    edges = nodes[tets[:, 1:]] - nodes[tets[:, :1]]
                    du = u[tets[:, 1:]] - u[tets[:, :1]]
                    measured = np.linalg.solve(edges, du)[:, 0, 0]
                expected = 20e-6 + increment
                error = float(np.max(np.abs(measured - expected)))
                print(f"{lane} {tag}: expected {expected:.8e}, measured {np.mean(measured):.8e}, max error {error:.3e}")
                records.append({
                    "lane": lane, "receipt": receipt, "expected": expected,
                    "measured": float(np.mean(measured)), "max_abs_error": error,
                    "stress_pa": ir["mechanical_loads"][0]["stress"],
                    "archive": output.name, "sha256": g1.zarr_tree_sha256(output),
                    "passed": error < 1e-12,
                })
                (work_dir / "results.json").write_text(json.dumps(records, indent=2))
    failures = [r["archive"] for r in records if not r["passed"]]
    if failures:
        raise AssertionError(f"Incorrect signed stress response in {failures}")
    return records


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--split-body", action="store_true", help="Check uniform acceleration across a split interface")
    modes.add_argument("--loaded-step", action="store_true", help="Check tilted PG-BB and NCG steps on all five lanes")
    args = parser.parse_args()
    run = check_split_body if args.split_body else check_tilted if args.loaded_step else check
    run(args.out_dir)
