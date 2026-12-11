"""Passive damped YIG/GGG modes of a finite coupled FEM slab."""

import math

import fullmag as fm

# %% Create the finite, conforming film and substrate.
study = fm.study("dispersive_nep_yig_ggg")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=28.0e-9, order=1)
study.disable_demag()
study.exchange()

width = 45.0e-9
substrate_thickness = 160.0e-9
film_thickness = 16.0e-9
margin = 12.0e-9
study.universe(
    mode="manual",
    size=(width + 2 * margin, width + 2 * margin, substrate_thickness + film_thickness + 2 * margin),
    center=(0.0, 0.0, 0.5 * (film_thickness - substrate_thickness)),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=40.0e-9)
ggg = study.solid(
    fm.Box(width, width, substrate_thickness).translate((0, 0, -0.5 * substrate_thickness)),
    name="ggg",
    object_id="ggg-slab",
)
yig = study.geometry(
    fm.Box(width, width, film_thickness).translate((0, 0, 0.5 * film_thickness)),
    name="yig",
    object_id="yig-film",
)
damping = fm.MassProportionalDamping(eta_m_per_s=2.0e7)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0, damping=damping,
)
ggg.mechanical_bc.clamped(faces=("z-",))
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0, damping=damping,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=False, anisotropy_reference="clamped",
)
bias_t = (4.0e-7 * math.pi) * (2.0 * math.pi * 5.0e9 / 2.211e5)
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve for static magnetization and displacement, then the complex spectrum.
study.save("u", every=1.0e-9)
study.stages.add_relax(
    stage_id="mechanical_equilibrium",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="direct",
    max_steps=2000,
    tolT=1.0e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_spectrum",
    equilibrium_source="relax",
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=3.0e9,
    frequency_max_hz=7.0e9,
    max_candidates=24,
)
