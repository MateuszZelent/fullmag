---
title: FullMag architecture
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/fullmag-application-architecture-v2.md
---

(public-docs-architecture-root)=
# FullMag architecture

A study starts with a physical model in Python or Control Room. The planner
checks the requested solver and device against the model. The runtime
then executes the stages and saves the requested results.

| Question | Guide |
|---|---|
| Which part of FullMag handles my request? | {doc}`product` |
| How do edits and plots stay in sync? | {doc}`ui-architecture` |
| What does the model record? | {doc}`semantic-model` |
| Why was a solver selected or rejected? | {doc}`planner-and-capabilities` |
| Where do fields and scalar samples go? | {doc}`runtime` |
| Which settings do I need to reproduce a result? | {doc}`provenance` |

```{toctree}
:maxdepth: 2

product
ui-architecture
semantic-model
runtime
planner-and-capabilities
provenance
```
