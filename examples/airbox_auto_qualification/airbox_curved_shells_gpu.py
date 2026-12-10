"""Standalone FEM automatic-airbox qualification fixture."""

from __future__ import annotations

import fullmag as fm

NM = 1e-9
FIELD_ATOL_APM = 3_000.0
FIELD_RTOL = 0.04
MAX_DOFS = 480_000
DEVICE = 'gpu'

study = fm.study('airbox_auto_curved_shells_gpu')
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


# Two OCC CSG cylinders of height 8 nm: 4 nm shells at r=8..12 and
# r=16..20 nm, separated by a 4 nm radial air gap.
inner_shell = fm.Difference(
    base=fm.Cylinder(radius=12 * NM, height=8 * NM, name="inner_shell_outer_cad"),
    tool=fm.Cylinder(radius=8 * NM, height=8 * NM, name="inner_shell_bore_cad"),
    name="inner_curved_layer_shape",
)
outer_shell = fm.Difference(
    base=fm.Cylinder(radius=20 * NM, height=8 * NM, name="outer_shell_outer_cad"),
    tool=fm.Cylinder(radius=16 * NM, height=8 * NM, name="outer_shell_bore_cad"),
    name="outer_curved_layer_shape",
)
inner = study.geometry(inner_shell, name="curved_inner_layer", object_id="curved_inner_layer")
outer = study.geometry(outer_shell, name="curved_outer_layer", object_id="curved_outer_layer")
configure_body(inner, (1.0, 0.0, 0.0))
configure_body(outer, (-1.0, 0.0, 0.0))

# Offset from z=0 to avoid symmetry-plane mesh degeneracies. Probe radii in
# both layers and the gap at three azimuths after the run is accepted.
add_monitor("curved_shells_xy", "Curved shells XY section", 0.37 * NM, 21 * NM)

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
