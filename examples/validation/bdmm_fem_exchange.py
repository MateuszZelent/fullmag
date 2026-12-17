"""Signed Bloch dispersion of a saturated 3D exchange-only bar.

The periodic direction is x. The free transverse boundaries admit a uniform
cross-section mode with an exact continuum frequency for each folded order.
Run with the managed FEM CPU runtime, then pass the output directory to
``check_bdmm_fem.py exchange``. The mesh contains ordinary P1 tetrahedra.
"""

import math

import fullmag as fm


PERIOD_M = 160e-9
WIDTH_M = 20e-9
THICKNESS_M = 10e-9
MESH_SIZE_M = 6e-9
Q_MAX = math.pi / (2 * PERIOD_M)

study = fm.study("bdmm_fem_exchange")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.pbc(x=True)
study.objects.mesh.defaults(order=1, periodic_pair_ids=["x_faces"])

bar = study.geometry(
    fm.Box(PERIOD_M, WIDTH_M, THICKNESS_M), name="saturated bar", object_id="bar",
)
bar.Ms = 8.0e5
bar.Aex = 13.0e-12
bar.alpha = 0.02
bar.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
bar.mesh(maximum_element_size=MESH_SIZE_M, order=1)

study.b_ext(0.05, 0.0, 0.0)
study.exchange()
study.disable_demag()
study.solver(gamma=2.211e5)
study.build_mesh()
study.save("spectrum")
study.save("dispersion", include_branch_table=True)
study.save("diagnostics")
study.save("mode", indices=(0,), sample_indices=(0, 2, 4), profile="qualification")

# The uniform state is already stationary in the applied field. Certify it
# through the same Relax-to-Eigen handoff used by nonuniform FEM problems.
study.stages.add_relax(
    stage_id="relax", algorithm="nonlinear_cg", max_steps=5000, tolT=1e-6,
)

# The first three folded bands lie inside the window for every sampled q.
study.stages.add_eigenmodes(
    stage_id="exchange_bloch", method="bdmm", operator="full_2x2",
    count=3, target="frequency_window", frequency_min=1.0e9, frequency_max=4.5e9,
    include_demag=False, equilibrium_source="relax", damping_policy="ignore",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-Q_MAX, 0.0, 0.0)), fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
         fm.KPoint("+q", (Q_MAX, 0.0, 0.0))], [2, 2],
    ),
    bc=fm.FloquetBC(["x_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    magnetostatic_bc="open",
)
