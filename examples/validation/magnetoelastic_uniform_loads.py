"""Signed uniform stress on a free magnetostrictive cube in the four Fullmag solvers."""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np

if __package__:
    from . import magnetoelastic_g1_variational_fd as g1
else:
    import magnetoelastic_g1_variational_fd as g1


def build_cube(engine: str, device: str, increment: float):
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
    cube.m = fm.texture.uniform(1, 0, 0)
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
        algorithm="projected_gradient_bb", mechanics="quasistatic",
        mechanical_solver="direct", elastic_rtol=1e-14,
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
    check(parser.parse_args().out_dir)
