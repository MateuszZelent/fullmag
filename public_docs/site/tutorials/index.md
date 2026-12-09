---
title: Tutorials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-root)=
# Tutorials

Build models and run micromagnetic studies in Control Room, from static relaxation walkthroughs to full GPU spin-wave dispersion analysis. Start with a solver walkthrough or choose a tutorial for a particular modeling task.

## First simulations

- {doc}`control-room-fdm-relaxation` uses a structured finite-difference grid.
- {doc}`control-room-fem-relaxation` uses a finite-element mesh and an airbox.

## Spin-wave dynamics, spintronics, and spectral analysis

- {doc}`control-room-spin-wave-dispersion` walks step-by-step through a GPU FDM Damon–Eshbach spin-wave dispersion study in a Permalloy waveguide—including absorbing boundary layers, a broadband `sinc` antenna, continuous HDF5 streaming, GPU `cuFFT` postprocessing, interactive 2D/3D dispersion plots, and analytical Kalinikos–Slavin waveguide validation.
- {doc}`control-room-magnonic-crystal-fmr` benchmarks ferromagnetic resonance (FMR) modes and spatial mode profiles in a 1 µm × 1 µm × 20 nm Permalloy antidot magnonic crystal across three solvers—**FDM Time-Domain FFT**, **FEM Time-Domain FFT**, and **FEM $k = 0$ Eigensolve** from the relaxed equilibrium state—with step-by-step Control Room workflows and an interactive cross-solver benchmark comparison.
- {doc}`vortex-mtj-inl-vpw34` sets up the INL Braga `VPW34-TJ8562` multilayer vortex magnetic tunnel junction (`IrMn / CoFe / Ru / CoFeB / MgO / CoFeB / Ta / CoFeSiB`), including Voronoi granular disorder, RKKY spacers, exchange bias, interfacial PMA + VCMA, tunnel barrier transport, external circuit coupling, and five-stage electro-magnetic characterization.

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
control-room-spin-wave-dispersion
control-room-magnonic-crystal-fmr
control-room-perforated-film
control-room-3d-transforms
control-room-magnetic-textures
control-room-permalloy-pyramid-fem-mesh
vortex-mtj-inl-vpw34
```
