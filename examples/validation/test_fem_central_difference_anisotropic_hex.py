"""Native FEM CPU/GPU central difference on an exact anisotropic Hex8 mode."""

import math

import numpy as np

from test_task15b_pure_phonon_elastic_only import (
    _attach_fem_domain_mesh,
    _attach_zarr_stage_autosave,
    _read_provenance,
    _read_zarr_2d_array,
    fm,
    run_ir_direct,
)
from fullmag.model.mechanics import KelvinVoigtDamping


H = 10e-9
RHO = 1000.0
C11 = 100e9
TRACTION = 1e5
OMEGA = 2.0 * math.sqrt(C11 / RHO) / H


def axial_hex_problem(device, dt, duration, zeta, sample_dt):
    fm.reset()
    study = fm.study("central_difference_hex")
    study.engine("fem")
    study.device(device, precision="double")
    study.mode("strict")
    solid = study.solid(fm.Box(H, H, H), name="crystal", object_id="crystal")
    elastic = np.diag([C11, 1e9, 1e9, 1e9, 1e9, 1e9])
    viscosity = np.zeros((6, 6))
    viscosity[0, 0] = 0.5 * zeta * OMEGA * RHO * H**2
    solid.elasticity = fm.Elasticity(
        symmetry="anisotropic", rho=RHO, voigt_21=elastic[np.triu_indices(6)].tolist(),
        damping=KelvinVoigtDamping(viscosity[np.triu_indices(6)].tolist()) if zeta else None,
    )
    solid.mechanical_bc.prescribed_traction(faces=("x-",), t=(-TRACTION, 0.0, 0.0))
    solid.mechanical_bc.prescribed_traction(faces=("x+",), t=(TRACTION, 0.0, 0.0))
    study.solver(fix_dt=dt)
    study.save("u", every=sample_dt)
    study.stages.add_run(duration, mechanics="elastodynamics", mechanical_scheme="central_difference", mechanical_dt=dt)
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    # MFEM Hex8 vertex order and outward-oriented quadrilateral faces in x-,x+,y-,y+,z-,z+ order.
    corners = [(-1,-1,-1), (1,-1,-1), (1,1,-1), (-1,1,-1), (-1,-1,1), (1,-1,1), (1,1,1), (-1,1,1)]
    faces = [[0,4,7,3], [1,2,6,5], [0,1,5,4], [3,7,6,2], [0,3,2,1], [4,5,6,7]]
    mesh = {
        "mesh_name": "free_hex", "nodes": (0.5 * H * np.array(corners)).tolist(),
        "cells": {"types": ["hex8"], "offsets": [0,8], "nodes": list(range(8)), "global_ordinals": [0]},
        "element_markers": [1],
        "facets": {"types": ["quad4"] * 6, "offsets": list(range(0,25,4)),
                   "nodes": [node for face in faces for node in face], "global_ordinals": list(range(6)),
                   "roles": ["exterior"] * 6},
        "boundary_markers": list(range(1,7)),
    }
    ir = _attach_fem_domain_mesh(ir, mesh, ir["geometry"]["entries"][0]["name"], hmax=H)
    return _attach_zarr_stage_autosave(ir, stage_id="hex", fields=("u",), scalars=(), every_s=sample_dt)


def test_anisotropic_hex_rejects_supercritical_dt():
    # For opposite x faces u_x = +/-q, K u = (4 C11 / (rho h^2)) M_L u exactly.
    dt = 1.5e-12
    assert dt > 2.0 / OMEGA
    for device in ("cpu", "gpu"):
        ir = axial_hex_problem(device, dt, 3 * dt, 0.0, dt)
        status, _, _, diagnostic = run_ir_direct(ir, until_s=3 * dt, expect_ok=False)
        assert status != 0 and "cfl" in diagnostic.lower(), (device, diagnostic)


def test_nonproportional_kelvin_voigt_hex_decay():
    # Constant antisymmetric face traction selects only the longitudinal difference mode. With
    # eta11 as the sole viscosity, its overshoot decays by exp(-2 pi zeta / sqrt(1-zeta^2)).
    zeta = 0.12
    half_period = math.pi / (OMEGA * math.sqrt(1.0 - zeta**2))
    dt = half_period / 128
    q_eq = TRACTION * H / (2 * C11)
    expected_ratio = math.exp(-2 * zeta * OMEGA * half_period)
    for device in ("cpu", "gpu"):
        duration = 3 * half_period
        ir = axial_hex_problem(device, dt, duration, zeta, half_period)
        _, _, out, _ = run_ir_direct(ir, until_s=duration)
        assert _read_provenance(out)["execution_engine"] == {"cpu": "fem_cpu_native", "gpu": "fem_native_gpu"}[device]
        _, frames = _read_zarr_2d_array(out / "state.zarr/stages/stage_0000_hex/fields/u")
        # Half the face-to-face difference cancels rigid translation and is independent of node order.
        ux = frames.reshape(len(frames), 8, 3)[:, :, 0]
        q = 0.5 * np.ptp(ux, axis=1)
        peak1 = max(q)
        peak3 = q[-1]
        assert abs(peak1 / q_eq - 1 - math.exp(-zeta * OMEGA * half_period)) < 0.005, (device, q)
        assert abs((peak3 - q_eq) / (peak1 - q_eq) - expected_ratio) < 0.005, (device, q)


if __name__ == "__main__":
    test_anisotropic_hex_rejects_supercritical_dt()
    test_nonproportional_kelvin_voigt_hex_decay()
