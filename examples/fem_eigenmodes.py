"""FEM eigenmodes example with demag airbox.

Computes the normal modes of a small Permalloy box nearest a target frequency
under a 50 mT applied field along x. The equilibrium is relaxed first, then the
native CPU gyrotropic solver assembles static and dynamic demag on a
shared-domain Poisson-Robin airbox mesh.

Usage:
    fullmag examples/fem_eigenmodes.py --headless

or with explicit CPU execution:
    FULLMAG_FEM_EXECUTION=cpu fullmag examples/fem_eigenmodes.py --headless
"""

import fullmag as fm

N_MODES = 10
APPLIED_B_T = (0.05, 0.0, 0.0)
TARGET_FREQUENCY_HZ = 5.0e9


study = fm.study("fem_eigenmodes")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="auto",
    size=(180e-9, 120e-9, 80e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=120e-9)

body = study.geometry(fm.Box(size=(80e-9, 40e-9, 10e-9), name="body"), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.5
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(maximum_element_size=40e-9, order=1)

study.demag(realization="poisson_robin")
study.build_domain_mesh()
study.b_ext(*APPLIED_B_T)

study.save("spectrum")
study.save("mode", indices=tuple(range(N_MODES)))

study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=20_000, tolT=1e-6)
study.stages.add_eigenmodes(
    count=N_MODES,
    target="nearest",
    target_frequency=TARGET_FREQUENCY_HZ,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
)
