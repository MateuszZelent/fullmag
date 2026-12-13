---
title: Frontend
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-root)=
# Frontend

The **Control Room** is FullMag's browser workspace for building FDM and FEM studies, running them,
and exploring their results. It and the Python API work with the same study resources, although some
advanced options are available only in Python. Use mesh reports to check mesh quality and readiness.

```{image} /_static/images/ui/control-room-workspace-overview.png
:alt: FullMag Control Room v2 workspace overview showing Start/Session tabs, Contextual Ribbon, Explorer, 3D Viewport, Semantic Inspector, and Footer Dock
:align: center
:width: 100%
```

For a first simulation, follow the {doc}`FDM </tutorials/control-room-fdm-relaxation>`
or {doc}`FEM </tutorials/control-room-fem-relaxation>` walkthrough.
With saved data, open {doc}`Analyze Studio <visualization/charts-and-playback>`
to inspect a spectrum, compare runs or process a trajectory.
For a first modal calculation, follow the {doc}`/tutorials/eigensolve` tutorial.

See {doc}`capability-register` for the settings available in Control Room
and {doc}`../python-api/index` for scripting.

```{toctree}
:maxdepth: 3

control-room/index
inspectors/index
capability-register
meshing/index
visualization/index
state-and-commands/index
```
