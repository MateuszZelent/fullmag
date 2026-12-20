---
title: First FEM Simulation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-first-fem-simulation)=
# First FEM Simulation

Relax the {doc}`same film as in the FDM example <first-fdm-simulation>`
on a tetrahedral mesh. The magnet is $80 \times 120 \times 8\ \mathrm{nm}$.
The surrounding air lets the solver calculate the demagnetizing field
with a scalar potential. The field extends outside the magnet, so the
outer boundary of the air mesh also affects the approximation.

## Author the study

```python
# %% Film and mesh
import fullmag as fm

nm = 1.0e-9
study = fm.study("first_fem_simulation")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(mode="manual", size=(160 * nm, 160 * nm, 24 * nm))
study.universe.mesh(maximum_element_size=40 * nm, maximum_element_growth_rate=1.7)

film = study.geometry(
    fm.Box(size=(80 * nm, 120 * nm, 8 * nm), name="film"),
    name="film",
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.1
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.mesh(maximum_element_size=4 * nm, order=1)

study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-10, max_iterations=500)
study.build_domain_mesh()

# %% Relaxation
study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=2000,
    tolT=5.0e-9,
).tableautosave(
    every_steps=10,
    quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "e_total", "max_torque_T"],
)
```

## Check the setup

`film.mesh` requests first-order elements up to 4 nm across in the magnet.
`study.universe.mesh` lets elements grow towards 40 nm in the surrounding
air. The Poisson solve uses conjugate gradients with algebraic multigrid.

The projected Barzilai–Borwein method minimizes energy directly. It needs no
time step. The stage stops at the requested torque tolerance (`tolT` in tesla)
or after 2,000 steps.

## Run the study

Follow {doc}`installation`, save the code as `first_fem_simulation.py` in the
checkout and run it from that directory.

```console
just fullmag-dev-container first_fem_simulation.py "$PWD"
```

## Reading the result

The table samples every ten steps. Compare `max_torque_T` with `tolT` and
check why the stage stopped. The columns `e_ex`, `e_demag` and `e_total`
give the exchange, demagnetizing and total energies.

```{figure} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: Control Room 3D Viewport rendering conformal FEM mesh body and Poisson airbox boundary
:class: fm-ui-figure
:width: 100%

Conformal tetrahedral ferromagnet mesh and surrounding Poisson airbox wireframe visualized in the Control Room 3D viewport.
```

## Check the resolution

The finite airbox approximates the exterior field. Refine the magnetic mesh
and enlarge the airbox separately to see how each affects the solution.
For a study that starts from equilibrium, see {doc}`../tutorials/eigensolve`.

## Source-code index

- `packages/fullmag-py/src/fullmag/world.py` — `StudyBuilder`, `StudyStagesBuilder`: stage-first authoring and capture.
- `packages/fullmag-py/src/fullmag/model/problem.py` — `Problem.to_ir`: canonical serialization and validation.
- `justfile` — `docker-dev-toolchain`, `docker-dev`, `docker-dev-script`, `fullmag-dev-container`: container launch and managed FEM execution recipes.
