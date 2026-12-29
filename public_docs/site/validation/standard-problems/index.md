---
title: Standard Problem Tests
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-standard-problems-root)=
# Standard Problem Tests

## Magnetization reversal

In µMAG Standard Problem 4 a field reverses a Permalloy strip.
The {doc}`comparison study <../mumag-sp4-fem-fdm-study>` shows the switching
time, energy and magnetization maps for FDM and FEM on a GPU. Check the two
applied fields separately. The FEM results meet the Field 1 timing criterion,
while the reported Field 2 crossings occur early.

## Current-driven motion and spin waves

The {doc}`benchmark overview <../mumag-standard-problems>` also covers
vortex motion under Zhang–Li spin-transfer torque in Standard Problem 5.
The separate COMSOL comparison uses a periodic film with a circular hole
to test spin-wave dispersion at nonzero wave vectors.

```{toctree}
:maxdepth: 1

../mumag-standard-problems
../mumag-sp4-fem-fdm-study
```
