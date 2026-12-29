---
title: Examples
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-examples-root)=
# Examples

Choose an example by the quantity you want to calculate. The links include
worked guides and scripts from the repository.

## Magnetic films and spin waves

| Calculation | Example |
|---|---|
| Relax a film with exchange and demagnetization | {doc}`FDM grid <../getting-started/first-fdm-simulation>` or {doc}`FEM mesh <../getting-started/first-fem-simulation>` |
| Find frequencies and profiles along a wave-vector path | {doc}`../tutorials/eigensolve` |
| Compare eigenmodes with time-domain spectra | {doc}`../tutorials/control-room-magnonic-crystal-fmr` |
| Follow a driven resonance through a fold | [FEM CPU frequency sweep](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_driven_frc_foldover.py) |
| Test whether perturbations grow on a branch | [Floquet stability of the same sweep](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_floquet_frc_stability.py) |

## Elastic waves and coupled systems

- {doc}`magnetoelastic/isolated-phonons/index` starts with an elastic solid.
- {doc}`magnetoelastic/coupled-magnon-polarons/index` adds a magnet and examines
  how the magnetic and acoustic modes split near resonance.
- {doc}`magnetoelastic/v21-advanced-physics/index` covers lattice rotation and
  nearly incompressible materials.
- {doc}`magnetoelastic/v22-piezo-nonlinear/index` covers electrodes, imperfect
  bonding and large deformations.

For a finite substrate with mechanical damping, see the
[YIG/GGG dispersive eigenproblem](https://github.com/MateuszZelent/fullmag/blob/master/examples/fem_dispersive_nep_slab.py).
Use the {doc}`installation guide <../getting-started/installation>` to run
the scripts from the matching checkout.

```{toctree}
:maxdepth: 2

magnetoelastic/index
```
