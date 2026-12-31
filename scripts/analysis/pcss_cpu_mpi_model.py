"""Print the canonical model for one lane of the 2026-12-31 PCSS benchmark."""
import argparse
import math

import fullmag as fm


def problem(engine):
    h = {"fdm": 3e-9, "fem": 6e-9}[engine]
    if engine == "fdm":
        grid = fm.DiscretizationHints(fdm=fm.FDM(cell=(h,) * 3))
        demag = fm.Demag()
    else:
        grid = fm.DiscretizationHints(fem=fm.FEM(order=1, maximum_element_size=h))
        demag = fm.Demag(model="airbox", variant="dirichlet")
    field_t = tuple(4e-7 * math.pi * value for value in (0.0, 40000.0, 12000.0))
    return fm.Problem(
        name="pcss_" + engine,
        magnets=[fm.Ferromagnet(
            name="body", geometry=fm.Box(name="body", size=(288e-9, 192e-9, 24e-9)),
            material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=0.02),
            m0=fm.texture.uniform(1, 0, 0),
        )],
        energy=[fm.Exchange(), fm.Zeeman(B=field_t), demag],
        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=2e-14, integrator="rk4"), outputs=[]),
        discretization=grid,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", choices=("fdm", "fem"))
    engine = parser.parse_args().engine
    print(fm.export_microlab_cpu_mpi_problem(problem(engine), engine=engine, steps=40), end="")
