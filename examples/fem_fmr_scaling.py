# %%
import fullmag as fm

study = fm.study("fmr-scaling")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.wait_for_solve(True)
film = study.geometry(fm.Box(100e-9, 100e-9, 10e-9), name="film")
film.Ms = 140e3
film.Aex = 3.5e-12
film.alpha = 0.01
film.m = fm.texture.uniform(1, 0, 0)
study.exchange()
study.demag(realization="poisson_robin")
study.universe(
    mode="auto", size=(240e-9, 240e-9, 90e-9),
    center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=90e-9)
film.mesh(maximum_element_size=30e-9, order=1)
study.build_domain_mesh()

# %%
# In Compute Engine > Study Sweep set 38 frequencies per band (8 bands).
with study.sweep(
    "bias",
    axes=[fm.SweepAxis("Bx", fm.linspace(0.030, 0.021, 10), unit="T")],
    state_policy="pipelined_continuation",
) as sw:
    study.b_ext(sw.Bx, 0.0, 0.0)
    study.stages.add_relax(
        stage_id="eq", algorithm="projected_gradient_bb", tolA=1e-4, max_steps=50000
    )
    study.stages.add_frequency_response(
        stage_id="rf",
        frequencies_hz=[1e9 + j * 10e6 for j in range(301)],
        excitation_field_au_per_m=(0.0, 1.0, 0.0),
        include_demag=True, equilibrium_source="relax", damping_policy="include",
        observable="absorbed_power_density",
    )
