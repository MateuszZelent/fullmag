"""Three independent Bloch phases in a tetrahedral ferromagnetic unit cell.

Run with the managed FEM CPU runtime, then pass the output directory to
``check_bdmm_fem.py bulk``. The lowest band has an analytic continuum limit
in terms of the squared norm of the three-dimensional Bloch vector.
"""

import math

import fullmag as fm


PERIOD_M = 32e-9
MESH_SIZE_M = 8e-9
Q = math.pi / (5 * PERIOD_M)
PAIRS = ["x_faces", "y_faces", "z_faces"]

study = fm.study("bdmm_fem_bulk")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.pbc(x=True, y=True, z=True)
study.objects.mesh.defaults(order=1, periodic_pair_ids=PAIRS)

cell = study.geometry(
    fm.Box(PERIOD_M, PERIOD_M, PERIOD_M), name="saturated cell", object_id="cell",
)
cell.Ms = 8.0e5
cell.Aex = 13.0e-12
cell.alpha = 0.02
cell.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
cell.mesh(maximum_element_size=MESH_SIZE_M, order=1)

study.b_ext(0.05, 0.0, 0.0)
study.exchange()
study.disable_demag()
study.solver(gamma=2.211e5)
study.build_mesh()
study.save("spectrum")
study.save("dispersion", include_branch_table=True)
study.save("diagnostics")
study.save("mode", indices=(0,), sample_indices=(0, 1, 2, 3), profile="qualification")

# The uniform state is already stationary in the applied field. Certify it
# through the same Relax-to-Eigen handoff used by nonuniform FEM problems.
study.stages.add_relax(
    stage_id="relax", algorithm="nonlinear_cg", max_steps=5000, tolT=1e-6,
)

study.stages.add_eigenmodes(
    stage_id="bulk_bloch", method="bdmm", operator="full_2x2",
    count=1, target="frequency_window", frequency_min=1.0e9, frequency_max=4.0e9,
    include_demag=False, equilibrium_source="relax", damping_policy="ignore",
    k_sampling=fm.KPath(
        [fm.KPoint("-Q", (-Q, -Q, -Q)), fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
         fm.KPoint("Z", (0.0, 0.0, Q)), fm.KPoint("+Q", (Q, Q, Q))], [1, 1, 1],
    ),
    bc=fm.FloquetBC(PAIRS, phase_convention="exp_minus_i_k_dot_delta_r"),
    magnetostatic_bc="open",
)
