---
title: Choosing a Solver
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-choosing-a-solver)=
# Choosing a Solver

Choose the discretization from the geometry and the measurement you need.
Then choose a device that supports the whole study.

| Task | Start with | What to check |
|---|---|---|
| Relax a film or follow a switching event | {doc}`FDM <first-fdm-simulation>` | Resolve the film thickness and the smallest magnetic feature with enough cells. |
| Model a curved edge, a narrow gap or a 3D interface | {doc}`FEM <first-fem-simulation>` | Inspect local element sizes and refine where the field changes rapidly. |
| Find frequencies and profiles of small magnetic oscillations | {doc}`FEM eigensolve <../tutorials/eigensolve>` | Check equilibrium, boundary conditions and mode residuals. |
| Measure how a drive excites the sample | {doc}`FEM frequency response <../python-api/studies/frequency-response>` or a {doc}`time-domain pulse <../tutorials/control-room-spin-wave-dispersion>` | Match the drive, damping and measured quantity. |
| Follow a nonlinear orbit, test stability or find dispersive slab modes | FEM CPU, double precision | Choose the {doc}`spectral stage <../tutorials/eigensolve>` for the question. |
| Study acoustic waves or magnon–phonon coupling | {doc}`Magnetoelastic examples <../examples/magnetoelastic/index>` | Match the mechanical boundaries, material symmetry and stage to the example. |

## Finite differences (FDM)

FDM samples the magnet on a regular grid. It works well for rectangular films
and layered structures. The cell spacing controls which spatial variations
the grid can resolve. The {doc}`FFT demagnetization calculation <../numerical-methods/demag-solvers/fdm-convolution>`
needs no surrounding air mesh. A curved edge becomes a staircase of cells.
Reduce the cell size and check how much the result changes.

## Finite elements (FEM)

FEM uses elements that follow the boundary. You can refine the edges of a hole
without using the same resolution everywhere. With a
{doc}`Poisson airbox <../numerical-methods/demag-solvers/fem-poisson-airbox>`,
check the result against both magnetic mesh size and airbox size. See also
{doc}`../numerical-methods/demag-solvers/fem-bem` for open boundaries.

## CPU or GPU

Set `study.engine("fdm")` or `study.engine("fem")` and choose a device
with `study.device("cpu", precision="double")` or
`study.device("gpu", precision="double")`. Use `study.mode("strict")`
for comparisons. A forced GPU request fails if the required CUDA path
is unavailable. With automatic selection, check the device actually used
in the {doc}`run record <../architecture/provenance>`.

GPU memory use depends on FFT workspaces for FDM and can depend on sparse
matrix factors for FEM. See {ref}`numerical-methods-performance` for measured
cases and {doc}`../validation/qualification-status` for the combinations
tested on FDM CPU, FDM GPU, FEM CPU and FEM GPU.
