---
title: First FDM Simulation
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-first-fdm-simulation)=
# First FDM Simulation

Relax an $80 \times 120 \times 8\ \mathrm{nm}$ magnetic film with no applied
field. The magnetization starts along $x$. Exchange and demagnetization
determine how it changes.

The $160 \times 160 \times 24\ \mathrm{nm}$ domain contains $40 \times 40 \times 6$ cells, each $4\ \mathrm{nm}$ across. The film is two cells thick. Check the effect of this limited thickness
resolution before interpreting a small change in energy.

## Author the study

```python
# %% Film and mesh
import fullmag as fm

nm = 1.0e-9
study = fm.study("first_fdm_simulation")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(160 * nm, 160 * nm, 24 * nm),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.objects.mesh.defaults(cell_size=(4 * nm, 4 * nm, 4 * nm))

film = study.geometry(
    fm.Box(size=(80 * nm, 120 * nm, 8 * nm), name="film"),
    name="film",
)
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.1
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))

study.exchange()
study.demag()
study.solver(fix_dt=5.0e-13, gamma=2.211e5)

# %% Relaxation
study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=5.0e-13,
    tolA=1.0e-4,
    max_steps=2000,
).tableautosave(
    every_steps=50,
    quantities=["step", "t", "dt", "mx", "my", "mz", "E_total"],
)
```

## Check the setup

`cell_size` sets the grid spacing. `Ms` is saturation magnetization in A/m,
`Aex` is exchange stiffness in J/m and `alpha` is dimensionless Gilbert
damping. The solver uses `gamma` in $\mathrm{m\,A^{-1}\,s^{-1}}$.
The overdamped stage takes 0.5 ps steps until it reaches the torque
tolerance (`tolA` in A/m) or 2,000 steps.

## Run the study

Follow {doc}`installation`, save the code as `first_fdm_simulation.py` in the
checkout and run it from that directory.

```console
just fullmag-dev-container first_fdm_simulation.py "$PWD"
```

## Reading the result

The table records a sample every 50 steps. Check the spatial averages
`mx`, `my`, `mz` and total energy `E_total`. If the run reached the step
limit, check the final torque before treating the state as relaxed.

```{figure} /_static/images/ui/viewport-3d-interactive.png
:alt: Interactive 3D Viewport showing normalized magnetization glyphs and surface colormaps
:class: fm-ui-figure
:width: 100%

Inspecting relaxed 3D magnetization glyphs ($\mathbf{m}$ colored by $m_z$ / component colormaps) inside the Control Room 3D viewport.
```

## Check the resolution

Repeat with smaller cells and compare the final energy and magnetization.
For a different treatment of the boundary, try {doc}`first-fem-simulation`.
See {doc}`choosing-a-solver` for GPU options.

## Source-code index

- `packages/fullmag-py/src/fullmag/world.py` — `StudyBuilder`, `StudyStagesBuilder`: stage-first authoring and capture.
- `packages/fullmag-py/src/fullmag/model/problem.py` — `Problem.to_ir`: canonical serialization and validation.
- `justfile` — `docker-dev`, `docker-dev-script`, `fullmag-dev-container`: Docker Compose DEV launch and script execution recipes.
