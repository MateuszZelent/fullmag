"""Disposable OCC coupon for the managed Geometry order browser check. No Solve."""

import fullmag as fm

fm.reset()
study = fm.study("quadratic_geometry_qa")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.fem_geometry_order("auto")
study.fem_magnetization_order(1)
study.storage(
    output_dir="/state/quadratic-geometry-qa/fem_quadratic_geometry_qa.zarr",
    temp_dir="/state/quadratic-geometry-qa/.fullmag-tmp",
    existing_output="error",
)
# Keep dimensions and sizing aligned with test_real_generators_dispatch_by_cad_independently_of_field_order.
study.universe(mode="manual", size=(120e-9, 120e-9, 120e-9))
study.universe.mesh(maximum_element_size=15e-9)
coupon = study.geometry(
    fm.Cylinder(radius=20e-9, height=40e-9, name="magnet"),
    name="Curved cylinder", object_id="quadratic-cylinder",
)
coupon.Ms = 800e3
coupon.Aex = 13e-12
coupon.alpha = 0.02
coupon.m = fm.texture.uniform(1., 0., 0.)
coupon.mesh(maximum_element_size=6e-9, order=1)
study.exchange()
study.b_ext(0.1, 0.0, 0.0)  # Uniform 100 mT bias along the initial magnetization.
study.demag(realization="poisson_robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
study.stages.add_frequency_response(
    stage_id="response", frequencies_hz=[14.263e9], include_demag=True,
    excitation_field_au_per_m=(0., 0., 1.), damping_policy="include",
    equilibrium_source="provided", bc="free",
)
study.interactive(True)
study.wait_for_solve(True)
