---
title: Magnetoelastic and phonon examples
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-root)=
# Magnetoelastic and phonon examples

This section collects worked FullMag studies for pure-phonon (`elastic_only`) and bidirectional
magnon–polaron simulations across FDM and FEM on CPU and GPU. For continuum theory, boundary
conditions, and numerical solvers, see
{doc}`../../physics/interactions/magnetoelastic/index`,
{doc}`../../physics/interactions/magnetoelastic/boundary-conditions-and-meshing`, and
{doc}`../../physics/interactions/magnetoelastic/numerical-methods-and-libraries`.

## Examples in this section

| Example | Physics regime | Solvers & lanes verified | Reference |
|---|---|---|---|
| **Isolated phonons (`elastic_only`)** | Pure-elastic bulk, Lamb, Rayleigh, Love, and Sezawa waves with zero `Ferromagnet` objects (`0` magnets) | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Eigenmodes`, `FrequencyResponse`, `Quasistatic`, and 4 time-domain integrators (`Verlet`, `IMEX-z`, `Generalized-α`, `Central Difference`) | {doc}`isolated-phonons/index` |
| **Coupled magnon–polarons (`G4`–`G7`)** | YIG Turov–Shavrov gap (`stress_free` vs. `clamped`), $5\,\mathrm{GHz}$ magnon–polaron anticrossing, YIG/GGG HBAR cavity pumping, and Melcher rotational birefringence | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Quasistatic`, `Elastodynamics`, `Eigenmodes`, and `FrequencyResponse` | {doc}`coupled-magnon-polarons/index` |

## Additional validation scripts in the repository

- **Variational derivatives & free cube (`G1`):** `examples/validation/magnetoelastic_g1_variational_fd.py`
- **Flauger Ni/Al bilayer & CoFeB/$\mathrm{SiO}_2$ cantilever (`G2`):** `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py`
- **Rayleigh SAW, Thomsen laser pulse & oblique PML/ABL (`G3`):** `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py`
- **Thermal FDT equipartition, 4-lane parity & 4-rank MPI (`G8`):** `examples/validation/magnetoelastic_g8_four_lane_parity.py`

```{toctree}
:maxdepth: 1

isolated-phonons/index
coupled-magnon-polarons/index
```
