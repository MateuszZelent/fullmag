---
title: Magnetoelastic and phonon examples
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-magnetoelastic-root)=
# Magnetoelastic and phonon examples

Start with a solid on its own to check the sound speed and boundary
conditions. Add a magnetic layer to see how coupling changes the spectrum.
The labels `G1` through `G13` identify the corresponding validation scripts.
A magnon is a quantized magnetic excitation and a phonon is a quantized
elastic vibration. Their coupling can shift or split the frequencies in
the spectrum.

| Question | Worked example |
|---|---|
| Which waves propagate in a bulk solid, plate or bilayer? | {doc}`isolated-phonons/index` |
| How does the magnetic resonance split near an acoustic mode? | {doc}`coupled-magnon-polarons/index` (`G4`–`G7`) |
| How does lattice rotation affect magnetization? What happens near incompressibility? | {doc}`v21-advanced-physics/index` (`G9`–`G11`) |
| How do electrodes, compliant interfaces or finite strain change the response? | {doc}`v22-piezo-nonlinear/index` (`G12`–`G13`) |

Each example lists the methods and devices used for its comparisons. For the
underlying equations, see {doc}`../../physics/interactions/magnetoelastic/index`
and {doc}`../../physics/interactions/magnetoelastic/boundary-conditions-and-meshing`.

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
