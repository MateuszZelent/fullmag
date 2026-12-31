---
title: Tutorials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-root)=
# Tutorials

Start with a small film or choose a tutorial for the quantity you want to
measure.

## First simulations

- {doc}`control-room-fdm-relaxation` uses a regular grid.
- {doc}`control-room-fem-relaxation` uses a mesh that follows the film boundary.

## Hysteresis and magnetization reversal

- {doc}`control-room-pbc-hysteresis-supervisor` compares unsupervised saddle
  lock-in, online `auto` supervision, and `pbc_realistic` Voronoi grains along
  the easy and hard axes of an infinite 2D-PBC uniaxial thin film, with
  interactive loop, energy, and 2D texture figures.
- {doc}`control-room-pyramid-hysteresis` studies a finite $200 \times 200 \times 50\ \mathrm{nm}$
  Permalloy pyramid on FEM GPU across `[100]`, `[110]`, and `[001]` axes,
  comparing Supervisor `Off` vs. `Auto`, Voronoi polycrystalline grains, a
  corner `NucleationSpot`, and non-conservative `SlonczewskiSTT` spin injection
  with interactive loop and dual 3D FEM cross-section figures.

## Spin waves and spintronics

- {doc}`eigensolve` finds the lowest modes of a periodic strip in Python. It also
  explains when to use a driven response, nonlinear orbit or stability calculation.
- {doc}`control-room-spin-wave-dispersion` uses a pulse and an FFT to measure
  dispersion in a Permalloy waveguide.
- {doc}`control-room-bdmm-antidot` calculates Bloch bands and inspects
  mode profiles and Fourier weights in a perforated FEM bar.
- {doc}`control-room-magnonic-crystal-fmr` compares two time-domain spectra
  with FEM eigenfrequencies at $k=0$.
- {doc}`track-magnetic-textures` follows two skyrmions during a simulation
  and checks their positions against the saved magnetization.
- {doc}`skyrmion-fege` follows a single Bloch skyrmion during a current pulse
  and after switch-off, then compares its displacement with microscopy.
- {doc}`vortex-mtj-inl-vpw34` builds a multilayer magnetic tunnel junction
  with granular disorder, spin transport and an external circuit.

## Geometry, textures, and meshing

- {doc}`control-room-perforated-film` cuts three through-holes into a film.
- {doc}`control-room-3d-transforms` positions and rotates a box in 3D.
- {doc}`control-room-magnetic-textures` compares a uniform state and a vortex on a disk.
- {doc}`control-room-permalloy-pyramid-fem-mesh` compares two FEM mesh sizes on a Py pyramid.

```{toctree}
:hidden:
:maxdepth: 1

control-room-fdm-relaxation
control-room-fem-relaxation
control-room-pbc-hysteresis-supervisor
control-room-pyramid-hysteresis
eigensolve
control-room-spin-wave-dispersion
control-room-bdmm-antidot
control-room-magnonic-crystal-fmr
track-magnetic-textures
skyrmion-fege
control-room-perforated-film
control-room-3d-transforms
control-room-magnetic-textures
control-room-permalloy-pyramid-fem-mesh
vortex-mtj-inl-vpw34
```
