---
title: Dynamics
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-dynamics-root)=
# Dynamics

Set the integration method with `study.solver(...)`. Use `fm.LLG` for
magnetization dynamics, `fm.AdaptiveTimestep` for error control and
`fm.FieldRefreshPolicy` to choose how often to update the demagnetizing
field.

Add a {doc}`time interval <../studies/time-evolution>` to follow the
motion or a {doc}`relaxation stage <../studies/relaxation>` to seek
equilibrium. See {ref}`numerical-methods-performance` for GPU measurements.

```{toctree}
:maxdepth: 1

llg
integrators
adaptive-timestep
field-refresh
```
