"""Open 200 x 200 x 10 nm Permalloy film in an airbox, relaxed, then driven."""
import os

import fullmag as fm

NM = 1e-9
HMAX = float(os.environ["MEASURE_FILM_HMAX_NM"]) * NM
RELAX_MAX_STEPS = int(os.environ.get("FULLMAG_FMR_RELAX_MAX_STEPS", "2000"))
RELAX_TOL = float(os.environ.get("FULLMAG_FMR_RELAX_TOL", "3e-3"))
FMR_EQUILIBRIUM_SOURCE = os.environ.get("FULLMAG_FMR_EQUILIBRIUM_SOURCE", "relax")

study = fm.study("open_film_demag_tolerance")
study.engine("fem")
study.device("cpu", precision="double")
study.universe(mode="manual", size=(600 * NM, 600 * NM, 300 * NM), center=(0.0, 0.0, 0.0),
               padding=(0.0, 0.0, 0.0))
study.universe.mesh(minimum_element_size=float(os.environ.get("MEASURE_AIR_HMIN_NM", "8")) * NM, maximum_element_size=60 * NM,
                    growth_rate=1.5, grading="linear")
body = study.geometry(fm.Box(size=(200 * NM, 200 * NM, 10 * NM), name="body"), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(maximum_element_size=HMAX, order=1)
study.b_ext(50e-3, 0.0, 0.0)
study.demag(realization="poisson_robin")
study.build_domain_mesh()
study.solver(dt=1e-13, g=2.115)
study.save_response("susceptibility_tensor")
if FMR_EQUILIBRIUM_SOURCE == "relax":
    study.stages.add_relax(
        algorithm="projected_gradient_bb",
        max_steps=RELAX_MAX_STEPS,
        tolA=RELAX_TOL,
    )
study.stages.add_frequency_response(
    frequencies_hz=[1e9 * float(f) for f in os.environ["FULLMAG_FMR_FREQUENCIES_GHZ"].split(",")],
    excitation_field_au_per_m=(0.0, 0.0, 1.0),
    include_demag=True,
    equilibrium_source=FMR_EQUILIBRIUM_SOURCE,
    damping_policy="include",
    bc="free",
)
