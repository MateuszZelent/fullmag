"""Spatial errors of a two-material pure-damping rod against its continuum solution.

The public FEM path uses lumped-moment P1 exchange. The separate native CPU
benchmark in scripts/benchmarks/regional_fdm_fem_convergence.py uses consistent mass.
"""

from math import cos, pi, sin

import fullmag as fm

MU0 = 4.0e-7 * pi
L = 64.0e-9
W = 4.0e-9
NX = 32
DX = L / NX

MS1, A1 = 800.0e3, 13.0e-12
MS2, A2 = 1_600.0e3, 26.0e-12
ALPHA = 0.5
GAMMA = 2.211e5
DT = 10.0e-15
STEPS = 100
T_END = DT * STEPS
K = 2.0 * pi / L
A0 = 0.2


def periodic_rod_mesh(nx, length, width):
    """Keep the one-dimensional exchange mode in a conformal P1 space."""
    if nx < 2 or nx % 2:
        raise ValueError("The sharp interface at L/2 requires an even number of segments")
    nodes = [[length * (i / nx - 0.5), y, z] for i in range(nx + 1)
             for z in (-width / 2, width / 2) for y in (-width / 2, width / 2)]
    # Each slab has four nodes per section. The six tetrahedra share diagonal 0--7.
    ring = (4, 5, 1, 3, 2, 6, 4)
    cells = [[4*i, 4*i+a, 4*i+b, 4*i+7] for i in range(nx) for a, b in zip(ring, ring[1:])]
    # Outward faces on y-, y+, z-, z+. Only the x caps remain open.
    sides = ((0, 4, 6), (0, 6, 2), (1, 3, 7), (5, 1, 7),
             (0, 1, 5), (0, 5, 4), (2, 6, 7), (3, 2, 7))
    facets = [[4*i+j for j in face] for i in range(nx) for face in sides]
    end = 4 * nx
    facets.extend([[0, 2, 3], [0, 3, 1], [end, end+1, end+3], [end+2, end, end+3]])
    boundaries, pairs = [], []
    for axis, marker, translation, links in (
        ("y", 10, [0., width, 0.], [(0, 1), (2, 3)]),
        ("z", 12, [0., 0., width], [(0, 2), (1, 3)]),
    ):
        pair_id = axis + "_faces"
        boundaries.append(dict(pair_id=pair_id, axis_hint=axis, marker_a=marker, marker_b=marker + 1,
                               translation=translation, tolerance_m=1e-14))
        pairs.extend(dict(pair_id=pair_id, node_a=4*i+a, node_b=4*i+b)
                     for i in range(nx + 1) for a, b in links)
    return fm.MeshData.from_legacy_tet4(
        nodes=nodes, elements=cells, element_markers=[1] * (3 * nx) + [2] * (3 * nx),
        boundary_faces=facets, boundary_markers=[10, 10, 11, 11, 12, 12, 13, 13] * nx + [14] * 4,
        facet_roles=["periodic_seam"] * (8 * nx) + ["exterior"] * 4,
        periodic_boundary_pairs=boundaries, periodic_node_pairs=pairs,
    )


study = fm.study("regional_exchange_spatial_convergence")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(L, W, W),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(DX, W, W)
study.pbc(x=False, y=True, z=True, demag="open")

rod = study.geometry(fm.Box(L, W, W), name="rod")
rod.Ms = MS1
rod.Aex = A1
rod.alpha = ALPHA
rod.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))

use_fem = study.to_problem().runtime.backend_target == fm.BackendTarget.FEM
right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
    realization_policy="conformal" if use_fem else "inherit",
)
right_half.material_transition(kind="sharp")
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)

# The variant renderer has selected the backend and resolution here.
authored_mesh = None
if use_fem:
    from os import environ
    from pathlib import Path
    from tempfile import TemporaryDirectory

    from fullmag.meshing import save_mesh_artifact

    # The worker owns an output directory per attempt. Keep the input alive
    # across both lowerings during standalone script capture as well.
    mesh_directory = environ.get("TESTLAB_OUTPUT_DIR")
    if not mesh_directory:
        mesh_scratch = TemporaryDirectory(prefix="regional-rod-")
        mesh_directory = mesh_scratch.name
    owners = [dict(geometry_name=study.to_problem().magnets[0].geometry.geometry_name, marker=1)]
    regions = [dict(geometry_name=right_half.region_id, marker=2)]
    source = save_mesh_artifact(
        Path(mesh_directory) / f"rod-{NX}.fullmag-mesh",
        mesh=periodic_rod_mesh(NX, L, W), mesh_name="study_domain",
        authoring_document={"nx": NX, "length_m": L, "width_m": W},
        region_markers=owners, object_region_markers=regions,
        boundary_map={"y_min": 10, "y_max": 11, "z_min": 12, "z_max": 13, "end": 14},
    )
    study.domain_mesh(source, region_markers=owners, object_region_markers=regions)
    domain_asset = study.to_ir()["geometry_assets"]["fem_domain_mesh_asset"]
    authored_mesh = domain_asset["mesh"]
    if not authored_mesh:
        raise ValueError("Regional FEM initialization requires the realized inline domain topology")
    initial_x = [node[0] + L / 2.0 for node in authored_mesh["nodes"]]
else:
    initial_x = [(i + 0.5) * DX for i in range(NX)]

rod.m = fm.init.SampledMagnetization([
    (cos(A0 * cos(K * x)), sin(A0 * cos(K * x)), 0.0) for x in initial_x
])
study.save("E_ex", every=DT)
study.save("H_ex", every=T_END)
study.stages.add_relax(
    stage_id="exchange_decay",
    algorithm="llg_overdamped",
    relax_alpha=ALPHA,
    solver="rk4",
    dt=DT,
    stop=fm.RelaxStop(torque_tolerance_apm=None, energy_tolerance_j=None,
                      max_steps=STEPS, max_physical_time_s=T_END),
)
