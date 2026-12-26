"""Generate pinned Python inputs for the CPU source contract in a fresh directory."""
from hashlib import sha256
from pathlib import Path
import runpy

import numpy as np

from quadratic_reference import grid, surfaces, volume_by_faces

SHELL_SHAPE = '''# The magnetic coupon occupies a 45 degree sector, spanning radii 125 to 155 nm.
ring = fm.Difference(fm.Cylinder(155e-9, 60e-9), fm.Cylinder(125e-9, 62e-9))
positive_x = fm.Box(500e-9, 500e-9, 200e-9).translate((250e-9, 0.0, 0.0))
shape = ring.intersect(positive_x.rotate(euler_deg=(0., 0., 67.5))).intersect(
    positive_x.rotate(euler_deg=(0., 0., -67.5)), name="Ni")'''
BALL_SHAPE = 'shape = fm.Sphere(15e-9, name="Ni")'
SCRIPT = '''"""Cell-by-cell comparison with the independent curved {case} reference."""

import hashlib
import math
from pathlib import Path

import fullmag as fm


FIELD_T = 0.7734693876390623
ANGLE_DEG = {angle}
MAGNETIZATION_ORDER = {order}
MESH_SHA256 = "{digest}"
mesh_path = Path(__file__).with_name("{mesh_name}")
mesh_digest = hashlib.sha256()
with mesh_path.open("rb") as mesh_file:
    for block in iter(lambda: mesh_file.read(1024 * 1024), b""):
        mesh_digest.update(block)
if mesh_digest.hexdigest() != MESH_SHA256:
    raise ValueError("The pinned validation geometry has changed.")

fm.reset()
study = fm.study("{stem}")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.threads(2)
study.fem_geometry_order("quadratic")
study.fem_magnetization_order(MAGNETIZATION_ORDER)
study.universe(mode="manual", size=(500e-9, 500e-9, 500e-9))
{shape}
body = study.geometry(shape, name="Ni", object_id="nickel", geometry_name="Ni")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = 0.008
azimuth = math.radians(ANGLE_DEG)
direction = (math.cos(azimuth), math.sin(azimuth), 0.0)
start = math.radians(ANGLE_DEG + 25.)
body.m = fm.texture.uniform(math.cos(start), math.sin(start), 0.)
study.b_ext(*(FIELD_T * component for component in direction))
study.exchange()
study.demag(realization="poisson_dirichlet")
study.fem_demag_solver(rtol=1e-12)
study.solver(fix_dt=1e-13, gamma=193.6e9 * 4e-7 * math.pi)
study.domain_mesh(mesh_path, region_markers={{"Ni": 1}})
study.save_response("m_complex")
study.stages.add_relax(
    stage_id="relax", algorithm="projected_gradient_bb", max_steps=500, tolA=3e-3,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=1,
            quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "E_total", "max_torque_T"],
        ),
    )
)
study.stages.add_frequency_response(
    stage_id="rf", frequencies_hz=[14.263e9],
    excitation_field_t=(0.0, 0.0, 1e-3), equilibrium_source="relax",
    include_demag=True, damping_policy="include", bc="free",
    magnetostatic_bc="open", solver_rtol=1e-9,
    solver_restart_iterations=512, solver_max_iterations=512,{preconditioner}
)
study.interactive(False)
'''


def file_hash(path):
    return sha256(path.read_bytes()).hexdigest()


def prepare(directory: Path, case: str, order: int, *, two_level=False, coupled=False, ras=False, fp32=False):
    from fullmag.meshing.gmsh_bridge import MeshData
    from fullmag.meshing._quadratic_mesh import QuadraticGeometry
    from fullmag.meshing.persistence import load_mesh_artifact, save_mesh_artifact

    if (ras or fp32) and (not coupled or (ras and fp32)):
        raise ValueError("Choose only one coupled magnetic and potential preconditioner")
    if order not in (1, 2) or ((two_level or coupled) and order != 2) or (two_level and coupled):
        raise ValueError("The two-level control is specific to P2")
    x, cells, nt, edges = grid(case)
    f, interfaces = surfaces(cells, nt)
    shape = QuadraticGeometry(edges=edges, points_m=x[-len(edges):])
    body = MeshData.from_legacy_tet4(
        nodes=x[:-len(edges)], elements=cells[:, :4],
        element_markers=np.r_[np.ones(nt, int), np.zeros(len(cells)-nt, int)],
        boundary_faces=np.r_[f, interfaces], boundary_markers=[10]*len(f) + [20]*len(interfaces),
        facet_roles=["exterior"]*len(f) + ["material_interface"]*len(interfaces),
        quadratic_geometry=shape,
    )
    choice = ("bernstein_poisson_fp32" if fp32 else "bernstein_poisson_ras" if ras
              else "bernstein_poisson" if coupled else "bernstein_two_level" if two_level else "")
    stem = f"{case}_q2_fixed_p{order}" + (
        "_fp32" if fp32 else "_ras" if ras else "_poisson" if coupled else "_two_level" if two_level else "")
    options = f'\n    solver_preconditioner="{choice}",' if choice else ""
    if fp32:
        options += "\n    solver_preconditioner_workspace_bytes=1073741824,"
    target = directory / stem
    target.mkdir()
    artifact = target / f"{case}-q2.fullmag-mesh"
    src = {
        "source": file_hash(Path(__file__).with_name("quadratic_reference.py")),
        "fixture": case, "boundary": "Dirichlet on the outer mesh hull",
    }
    save_mesh_artifact(
        artifact, mesh=body, mesh_name="reference_" + case, authoring_document=src,
        region_markers=[dict(geometry_name="Ni", marker=1)],
        boundary_map=dict(outer=10, Ni_air=20), provenance=src,
    )
    saved = load_mesh_artifact(artifact, expected_authoring_document=src).mesh
    np.testing.assert_array_equal(saved.nodes, body.nodes)
    np.testing.assert_array_equal(saved.elements, body.elements)
    np.testing.assert_array_equal(saved.quadratic_geometry.edges, edges)
    np.testing.assert_array_equal(saved.quadratic_geometry.points_m, shape.points_m)
    script = target / (stem + ".py")
    script.write_text(SCRIPT.format(
        case=case, angle=0. if case == "ball" else 45., order=order, digest=file_hash(artifact),
        mesh_name=artifact.name, stem=stem, shape=BALL_SHAPE if case == "ball" else SHELL_SHAPE,
        preconditioner=options,
    ), encoding="utf-8")
    # Exercise both public IR stages before submitting to the separate CLI process.
    study = runpy.run_path(str(script))["study"]
    volume = volume_by_faces(x, cells, nt)
    for index in (0, 1):
        ir = study.to_ir(stage_index=index, include_geometry_assets=True)
        hints = ir["backend_policy"]["discretization_hints"]["fem"]
        if hints["geometry_order"] != "quadratic" or hints["order"] != order:
            raise ValueError("Geometry or magnetic order was lost during lowering")
        if index == 1 and fp32:
            policy = ir["study"]["solver_policy"]
            if policy.get("preconditioner") != choice or policy.get("preconditioner_workspace_bytes") != 1 << 30:
                raise ValueError("Mixed FP32 selection or memory budget was lost during lowering")
        mesh = ir["geometry_assets"]["fem_domain_mesh_asset"]["mesh"]
        np.testing.assert_array_equal(mesh["quadratic_geometry"]["edges"], edges)
        np.testing.assert_array_equal(mesh["quadratic_geometry"]["points_m"], shape.points_m)
        scopes = {s["id"]: s for s in mesh["mesh_statistics"]["scopes"]}
        metal = scopes["marker:1"]["volume"]
        if (metal["definition"] != "quadratic_tet10_jacobian_integral"
                or not abs(metal["total"] / volume - 1) <= 1e-12
                or scopes["boundary:gamma_out"]["boundary_face_count"] != len(f)
                or scopes["boundary:mag_air_interface"]["boundary_face_count"] != len(interfaces)):
            raise ValueError("The material measure or surface incidence is inconsistent")
    return script, {
        "script_sha256": file_hash(script), "mesh_sha256": file_hash(artifact),
        "source": src, "cell_count": len(cells), "magnetic_cells": nt,
        "magnetic_volume_m3": float(volume), "outer_faces": len(f), "interface_faces": len(interfaces),
    }
