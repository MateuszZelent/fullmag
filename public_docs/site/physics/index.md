---
title: Physics reference
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/physics/0000-physics-documentation-standard.md
---

(public-docs-physics-root)=
# Physics reference

The reference starts with the physical problem and its continuous equations. It then explains how FDM and FEM represent those equations, where the implementation lives, and what the available tests and examples establish.

```{figure} /_static/diagrams/fullmag-object-interaction-architecture.svg
:alt: Fullmag architecture pipeline from fm.study and scene objects with immutable object_id, regions, SI materials, and explicit physics modules through ProblemIR requested intent and the fail-closed planner to four separate execution lanes (FDM CPU, FDM GPU, FEM CPU, FEM GPU) and materialized binary/scalar Zarr outputs.
:width: 100%
:name: fig-fullmag-object-interaction-architecture
:figclass: fm-physics-figure

Scene objects have a permanent `object_id`, a user-facing `name`, and a display `type`. Their geometry, regions and SI material values describe the sample. Explicitly enabled physics modules add fields, direct torques, coupled equations or links between regions. `ProblemIR` records the request, and `fullmag-plan` checks whether the selected FDM CPU, FDM GPU, FEM CPU or FEM GPU lane can execute it. The resulting observables are stored with their execution provenance.
```

```{toctree}
:hidden:
:maxdepth: 3

foundations/index
interactions/index
```

```{toctree}
:hidden:

conventions
geometry-and-materials
curvilinear-geometries
```

## Explore the physics library

Start with the shared definitions in Foundations, or go directly to the interaction you need. The sidebar also lists the pages in each section.

:::{dropdown} Foundations
:class-container: fm-physics-menu__group

Shared definitions used by every interaction and numerical backend:

- {doc}`foundations/conventions-and-units` — SI conventions, reduced magnetization, and canonical quantities.
- {doc}`foundations/micromagnetic-energy` — total energy functional and variational principle.
- {doc}`foundations/effective-field` — effective field, direct torque, and interaction composition.
- {doc}`foundations/llg-equation` — Landau–Lifshitz–Gilbert dynamics and overdamped relaxation.
- {doc}`foundations/boundary-conditions` — exchange, DMI, periodic, airbox, and mechanical boundaries.
- {doc}`foundations/observables` — fields, scalars, table output, and materialisation rules.
- {doc}`curvilinear-geometries` — moving Darboux frame, surface-normal PMA, curvilinear Form A interfacial DMI, FDM Bond-Moriya + T0+ cut-cell, conformal FEM quadrature CSR, and four-tier normal pipeline.
:::

:::{dropdown} Interactions
:class-container: fm-physics-menu__group

Physical energy and torque contributions. Open an interaction page to reach its solver-specific
FDM/FEM and CPU/GPU branches.

- {doc}`interactions/exchange/index` — exchange stiffness and discrete Laplacians.
- {doc}`interactions/demagnetization/index` — FDM convolution, FEM Poisson, BEM, periodic demag, and validation.
- {doc}`interactions/zeeman/index` — externally prescribed magnetic fields.
- {doc}`interactions/anisotropy/index` — uniaxial and cubic anisotropy.
- {doc}`interactions/dmi/index` — interfacial and bulk Dzyaloshinskii–Moriya interaction.
- {doc}`interactions/thermal-noise/index` — thermal stochastic field and reproducibility policy.
- {doc}`interactions/magnetoelastic/index` — magnetoelastic energy and strain coupling.
- {doc}`interactions/oersted-field/index` — current-generated Oersted fields.
- {doc}`interactions/spin-transfer-torque/index` — Slonczewski and Zhang–Li spin-transfer terms.
- {doc}`interactions/spin-orbit-torque/index` — prescribed local spin–orbit torque models.
- {doc}`interactions/drift-diffusion-spin-torque/index` — solved drift–diffusion spin Hall transport coupling.
- {doc}`interactions/inter-region-couplings/index` — exchange and chiral coupling terms across material regions.
:::

For GPU and CPU computational optimizations across these interactions, see {ref}`numerical-methods-performance`.
