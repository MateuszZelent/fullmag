"""Interactive 3 x 3 crossing coupon. Lengths are SI. Await a manual Compute."""

import fullmag as fm

fm.reset()
study = fm.study("woodpile_mesh_qa")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
# Managed browser fixture. Keep the checkout read-only and refuse overwrites.
study.storage(
    output_dir="/state/woodpile-mesh-qa/fem_woodpile_mesh_qa.zarr",
    temp_dir="/state/woodpile-mesh-qa/.fullmag-tmp",
    existing_output="error",
)
study.universe(mode="manual", size=(600e-9, 600e-9, 200e-9))
study.universe.mesh(maximum_element_size=30e-9)
coupon = study.geometry(
    fm.Woodpile(layers=2, rods_per_layer=3, length=300e-9, radius=30e-9,
                half_height=10e-9, pitch=90e-9, axis_spacing=18e-9),
    name="Woodpile coupon", object_id="woodpile-coupon",
)
coupon.Ms = 800e3
coupon.Aex = 13e-12
coupon.alpha = .02
coupon.m = fm.init.UniformMagnetization((1., 0., 0.))
coupon.mesh(maximum_element_size=5e-9, order=1, compute_quality=True, per_element_quality=True)
study.exchange()
study.build_domain_mesh()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
study.interactive(True)
study.wait_for_solve(True)
