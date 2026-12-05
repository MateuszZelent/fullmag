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
| **Coupled magnon–polarons (`G4`–`G7`)** | YIG Turov–Shavrov gap (`stress_free` vs. `clamped`), $5\,\mathrm{GHz}$ magnon–polaron anticrossing, YIG/GGG HBAR cavity pumping (FDM & FEM `FrequencyResponse`), and Melcher rotational birefringence | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Quasistatic`, `Elastodynamics`, `Eigenmodes`, and `FrequencyResponse` | {doc}`coupled-magnon-polarons/index` |
| **Advanced v2.1 magnetoelastic physics (`G9`–`G11`)** | Barnett gyromagnetic & Einstein–de Haas conservation (`G9`), Nanson surface-tilt shape rotation & Xu *et al.* chiral SAW (`G10`), and near-incompressible Taylor–Hood `P2/P1` / mixed $u$–$p$ elasticity (`G11`) | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Quasistatic`, `Elastodynamics`, `Eigenmodes` (1D Floquet), and `FrequencyResponse` | {doc}`v21-advanced-physics/index` |
| **Piezoelectricity, compliant interfaces & finite-strain elasticity (`G12`–`G13`)** | Coupled 2D/3D piezoelectricity, 5-preset 8×8 Stroh SAW & `Ni / YZ-LiNbO3` SAW–FMR (`G12`), FEM Taylor–Hood `P2/P1` spectral (`G13.1`), Schoenberg linear-slip interfaces (`G13.2`), and finite-strain Green–Lagrange SVK / Neo-Hookean elasticity (`G13.3`) | `FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU` — `Quasistatic`, `Elastodynamics`, `Eigenmodes`, and `FrequencyResponse` | {doc}`v22-piezo-nonlinear/index` |

## Additional validation scripts in the repository

- **Variational derivatives & free cube (`G1`):** `examples/validation/magnetoelastic_g1_variational_fd.py`
- **Flauger Ni/Al bilayer & CoFeB/$\mathrm{SiO}_2$ cantilever (`G2`):** `examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py`
- **Rayleigh SAW, Thomsen laser pulse & oblique PML/ABL (`G3`):** `examples/validation/magnetoelastic_g3_rayleigh_saw_and_thomsen.py`
- **Thermal FDT equipartition, 4-lane parity & 4-rank MPI (`G8`):** `examples/validation/magnetoelastic_g8_four_lane_parity.py`
- **Barnett gyromagnetic effect, Einstein–de Haas conservation & $(k,\omega)$ cross-susceptibility (`G9`):** `examples/validation/magnetoelastic_g9_barnett_edh.py`
- **Nanson surface-tilt shape-anisotropy rotation, Goldstone mode & chiral SAW rectification (`G10`):** `examples/validation/magnetoelastic_g10_shape_rotation.py`
- **Near-incompressible FEM Taylor–Hood `P2/P1` & staggered FDM mixed $u$–$p$ elasticity ($\nu \in [0.499, 0.49999]$, `G11`):** `examples/validation/magnetoelastic_g11_taylor_hood.py`
- **Coupled 2D/3D piezoelectricity, 5-preset 8×8 Stroh SAW dispersion ($K^2$), IDT excitation, TX↔RX reciprocity & `Ni / YZ-LiNbO3` SAW-FMR (`G12`):** `examples/validation/magnetoelastic_g12_piezo_saw.py`
- **FEM Taylor–Hood `P2/P1` coupled spectral (`Eigenmodes` / `FrequencyResponse`), compliant Schoenberg linear-slip interfaces (`K_if`, `D_if`) & finite-strain Green–Lagrange nonlinear elasticity (`svk` / `neo_hookean`, `G13`):** `examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py`

```{toctree}
:maxdepth: 1

isolated-phonons/index
coupled-magnon-polarons/index
v21-advanced-physics/index
v22-piezo-nonlinear/index
```
