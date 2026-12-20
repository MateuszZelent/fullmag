---
title: Dynamics
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-dynamics-root)=
# Dynamics

Use `study.solver(...)` to select the integration method. `fm.LLG` specifies the equation of motion, `fm.AdaptiveTimestep` controls the step size, and `fm.FieldRefreshPolicy` controls demagnetizing-field updates.

Add a {doc}`time interval <../studies/time-evolution>` to follow the motion or a {doc}`relaxation stage <../studies/relaxation>` to seek equilibrium. See {ref}`numerical-methods-performance` for GPU measurements.

```{toctree}
:maxdepth: 1

llg
integrators
adaptive-timestep
field-refresh
```
