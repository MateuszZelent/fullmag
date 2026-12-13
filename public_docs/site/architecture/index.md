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

A study passes through three steps. Python or Control Room describes the
physical problem, the planner selects an implementation, and the runtime
executes the stages and saves the results.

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
