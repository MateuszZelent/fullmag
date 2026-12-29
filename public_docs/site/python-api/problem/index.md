---
title: Problem
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-problem-root)=
# Problem

A study combines geometry, materials, interactions and stages in a `Problem`. Fullmag checks these settings and serializes them as `ProblemIR` for the planner.

See {doc}`validation` to interpret input errors. Use {doc}`problem-ir` to
inspect the serialized model and {doc}`round-trip` to check what survives
an export and reload.

```{toctree}
:maxdepth: 1

problem
validation
problem-ir
round-trip
```
