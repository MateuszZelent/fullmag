"""Two P1 field visits for checking the FMR scheduler, without demag.

Select the local Study Sweep in Compute Engine. The fixed transverse field
changes the equilibrium direction as Bx changes. This fixture checks state
transfer and frequency indexing on a deliberately coarse mesh.
"""
import fullmag as fm

study = fm.study("fem_fmr_sweep_smoke")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.wait_for_solve(True)
film = study.geometry(fm.Box(10e-9, 10e-9, 10e-9), name="sample")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1, 0, 0)
film.mesh(maximum_element_size=20e-9, order=1)
study.exchange()
study.demag(enabled=False)
study.build_mesh()

with study.sweep(
    "bias",
    axes=[fm.SweepAxis("Bx", fm.linspace(0.050, 0.080, 2), unit="T")],
    state_policy="pipelined_continuation",
) as sw:
    study.b_ext(sw.Bx, 0.010, 0.0)
    study.stages.add_relax(
        stage_id="eq", algorithm="projected_gradient_bb", tolA=1.0, max_steps=5000
    )
    study.stages.add_frequency_response(
        stage_id="rf",
        frequencies_hz=[1e9 + j * 10e6 for j in range(301)],
        excitation_field_au_per_m=(0.0, 0.0, 1.0),
        include_demag=False, equilibrium_source="relax", damping_policy="include",
        observable="absorbed_power_density",
    )
