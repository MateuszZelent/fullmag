---
title: Mesh Quality and Reports
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-quality-and-reports)=
# Mesh Quality and Reports

Start with the build revision. If a rebuild failed, the viewport may
still show the last successful mesh.

1. Check element and boundary counts for each object, region and the airbox.
   Compare the requested topology and layer count with the generated mesh.
2. Check for inverted and degenerate elements. Review the minimum and lower
   percentiles of the quality distribution as well as the mean.
3. Hover over a histogram bin to locate the affected elements in the
   viewport. Use the edge-length, volume and size distributions to find
   unexpectedly small or large elements.
4. Open the raw report for the exact values, size field and any change
   of meshing strategy.

```{image} /_static/images/ui/explorer-jobs-and-diagnostics-tabs.png
:alt: Explorer Diagnostics tab opened alongside the Jobs tab showing Problem, Health, Capabilities, Solver, Mesh, Frequency Domain, and Performance nodes
:align: center
:width: 100%
```

A successful build tells you that the mesher completed. To check whether
the mesh resolves the physics, refine it and compare a quantity such as
the resonance frequency. Repeat until the change is small enough for your
study.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshQualitySpec.tsx` | `MeshQualityInspectorSpecPanel` | Declarative mesh quality route and scope presentation |
| `apps/control-room/src/modules/inspector/panels/MeshQualityStatisticsView.tsx` | `MeshQualityStatisticsView` | Distributions and quality presentation |
