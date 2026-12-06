---
title: Tutorials
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-tutorials-root)=
# Tutorials

Build and run complete micromagnetic studies in the Control Room, from static relaxation
benchmarks to full GPU spin-wave dispersion analysis. Each tutorial starts with an empty
workspace and follows one solver through the verified result.

- {doc}`control-room-fdm-relaxation` relaxes a 200 nm sphere on a structured finite-difference grid.
- {doc}`control-room-fem-relaxation` relaxes a 200 nm sphere on a finite-element mesh with an airbox.
- {doc}`control-room-spin-wave-dispersion` walks step-by-step through a GPU FDM Damon–Eshbach spin-wave dispersion study in a Permalloy waveguide—including absorbing boundary layers, a broadband `sinc` antenna, continuous HDF5 streaming, GPU `cuFFT` postprocessing, interactive 2D/3D dispersion plots, and analytical Kalinikos–Slavin waveguide validation.

```{toctree}
:hidden:
:maxdepth: 1

control-room-fdm-relaxation
control-room-fem-relaxation
control-room-spin-wave-dispersion
```
