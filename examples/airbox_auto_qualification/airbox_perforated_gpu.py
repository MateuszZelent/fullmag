"""Two magnetic strips with an off-centre 3 nm through-hole in the upper strip."""

from __future__ import annotations

import fullmag as fm

NM = 1e-9
FIELD_ATOL_APM = 3_000.0
FIELD_RTOL = 0.04
MAX_DOFS = 480_000
DEVICE = 'gpu'

study = fm.study('airbox_auto_perforated_gpu')
study.engine("fem")
study.device(DEVICE, precision="double")
study.universe(mode="auto")

def configure_body(body, initial_m):
    body.Ms = 800e3
    body.Aex = 13e-12
    body.alpha = 1.0
    body.m = fm.texture.uniform(*initial_m)
    # 4 nm is only an initial upper bound; automatic sizing may refine it.
    # Explicit HXT volume meshing plus Netgen repair improves curved OCC cases.
    body.mesh(
        hmax=4 * NM,
        algorithm_3d=10,
        optimize="Netgen",
        compute_quality=True,
    )
    body.mesh.auto(True)
    return body


def add_monitor(monitor_id, name, z_m, extent_m):
    study.monitors.add_planar(
        name=name,
        monitor_id=monitor_id,
        target=fm.MonitorTarget.domain(),
        frame=fm.PlanarFrame.xy(
            position=z_m,
            extent=fm.PlanarExtent.explicit(
                u=(-extent_m, extent_m),
                v=(-extent_m, extent_m),
            ),
        ),
        operator=fm.PlaneSample(),
    )


lower = study.geometry(
    fm.Box(size=(24 * NM, 12 * NM, 4 * NM), name="bilayer_lower_shape").translate(
        (0.0, 0.0, -4 * NM)
    ),
    name="bilayer_lower",
    object_id="bilayer_lower",
)

# The cutter extends beyond both faces. Only the upper strip is perforated.
upper_shape = fm.Difference(
    base=fm.Box(size=(24 * NM, 12 * NM, 4 * NM), name="upper_blank"),
    tool=fm.Cylinder(radius=1.5 * NM, height=6 * NM, name="upper_hole").translate(
        (4 * NM, 0.0, 0.0)
    ),
    name="bilayer_upper_shape",
)
upper = study.geometry(
    upper_shape.translate((0.0, 0.0, 4 * NM)),
    name="bilayer_upper",
    object_id="bilayer_upper",
)
configure_body(lower, (1.0, 0.0, 0.0))
configure_body(upper, (-1.0, 0.0, 0.0))

# z=[-6,-2] nm and z=[2,6] nm leave a 4 nm air gap.
add_monitor("bilayer_lower_mid", "Bilayer lower midplane", -4 * NM, 15 * NM)
add_monitor("bilayer_gap_mid", "Bilayer gap midplane", 0.0, 15 * NM)
add_monitor("bilayer_upper_mid", "Bilayer upper midplane", 4 * NM, 15 * NM)

study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1e-10,
    max_iterations=500,
)
study.airbox.auto(
    True,
    field_atol=FIELD_ATOL_APM,
    field_rtol=FIELD_RTOL,
    max_dofs=MAX_DOFS,
)
study.solver(dt=1e-15, integrator="heun", g=2.115)
study.save("m", every=1e-15)
study.save("H_demag", every=1e-15)
# A single active relaxation step requests native H_demag output; this is a
# runtime smoke only, not a convergence or equilibrium qualification.
study.stages.add_relax(
    stage_id="airbox_probe_step",
    algorithm="llg_overdamped",
    solver="rk23",
    max_error=1e-3,
    dt_min=1e-17,
    dt_max=1e-14,
    max_steps=1,
    tolA=1e-3,
)
# Stage authoring may enable the interactive wait gate; set the final intent
# afterward so the managed script submits Compute automatically.
study.interactive(True)
study.wait_for_solve(False)
