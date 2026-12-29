---
title: Getting started
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-getting-started-root)=
# Getting started

Start by relaxing a small magnetic film towards a static state. You can
run the same problem on a regular grid or on a mesh that follows the film
boundary.

1. {doc}`Install FullMag <installation>`. You can write models locally with
   Python. To run them you also need a FullMag instance.
2. Follow the {doc}`first FDM simulation <first-fdm-simulation>` or the
   {doc}`first FEM simulation <first-fem-simulation>`. Each guide includes a
   script, a run command and the quantities to check.
3. Compare the energy and the reason each run stopped. See
   {doc}`choosing-a-solver` before changing the mesh or device.

## Work interactively

Use {doc}`control-room` to edit the geometry and inspect fields in the
browser. Use {doc}`interactive-python` to change parameters and read arrays
in a notebook.

## What to try next

- {doc}`Simulate 2D-PBC thin-film hysteresis with the online supervisor <../tutorials/control-room-pbc-hysteresis-supervisor>`.
- {doc}`Simulate 3D Permalloy pyramid hysteresis across axes, grains, and spin injection (FEM GPU) <../tutorials/control-room-pyramid-hysteresis>`.
- {doc}`Find the spin-wave modes of a periodic strip <../tutorials/eigensolve>`.
- {doc}`Excite a waveguide with a short pulse <../tutorials/control-room-spin-wave-dispersion>`.
- {doc}`Build a film with holes <../tutorials/control-room-perforated-film>`.

```{toctree}
:maxdepth: 1

installation
first-fdm-simulation
first-fem-simulation
choosing-a-solver
interactive-python
control-room
```
