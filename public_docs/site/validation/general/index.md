---
title: General
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-validation-general-root)=
# General

To investigate a discrepancy, change one setting at a time. This helps
separate a physical-model difference from a numerical one.

1. Check the signs and units with an {doc}`analytical solution <../analytical-cases>`.
2. Keep the discretization fixed for {doc}`../cpu-gpu-parity`.
3. Match the physical geometry and boundaries before comparing
   {doc}`FEM with FDM <../fem-fdm-comparison>`.
4. Check the exact scope of the published result in {doc}`../qualification-status`.

```{toctree}
:maxdepth: 1

../analytical-cases
../cpu-gpu-parity
../fem-fdm-comparison
../qualification-status
```
