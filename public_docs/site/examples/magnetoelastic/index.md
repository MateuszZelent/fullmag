---
title: Magnetoelastic and phonon examples
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-root)=
# Magnetoelastic and phonon examples

This section collects end-to-end worked studies for FullMag's elastodynamics, pure-phonon
(`elastic_only`), and coupled magnon–polaron solvers across FDM and FEM on CPU and GPU. For the
underlying continuum theory, boundary conditions, and numerical solver architecture, see
{doc}`../../physics/interactions/magnetoelastic/index`,
{doc}`../../physics/interactions/magnetoelastic/boundary-conditions-and-meshing`, and
{doc}`../../physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

## Examples in this section

| Example | Physics regime | Solvers & lanes verified | Reference |
|---|---|---|---|
| **Isolated phonons (`elastic_only`)** | Pure-elastic bulk, plate, surface, and layered guided waves with zero `Ferromagnet` objects (`0` magnets) | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Eigenmodes`, `FrequencyResponse`, `Quasistatic`, and 4 time-domain integrators (`Verlet`, `IMEX-z`, `Generalized-α`, `Central Difference`) | {doc}`isolated-phonons/index` |

## Upcoming examples

- **YIG magnon–polaron anticrossing & Turov–Shavrov gap** (`G4` / `G5` coupled spectrum & time-domain FFT)
- **YIG/GGG HBAR cavity & acoustic impedance transmission** (`G6` overtone comb & MUMPS inertia)
- **Melcher rotational birefringence & nonreciprocal SAW** (`G7` $\mathrm{CoFeB}/\mathrm{LiNbO}_3$)
- **Four-lane & MPI thermal acoustic FDT parity** (`G8` Langevin phonon equipartition)

```{toctree}
:maxdepth: 1

isolated-phonons/index
```
