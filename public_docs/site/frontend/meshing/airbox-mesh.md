---
title: FEM Airbox Mesh Panel
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-airbox-mesh)=
# FEM Airbox Mesh Panel

Select **Airbox** to set the size and position of the surrounding
domain. In FEM, you can also control how the mesh grows away from a
magnet. FDM uses a regular grid and only shows the domain geometry.

## Airbox controls

| UI field | Backend key | Unit |
|---|---|---|
| Domain mode | `mode` | 1 |
| Padding X/Y/Z | `padding` | m |
| Size X/Y/Z | `size` | m |
| Center X/Y/Z | `center` | m |
| Maximum / minimum element size | `airbox_hmax`, `airbox_hmin` | m |
| Maximum element growth rate | `airbox_growth_rate` | 1 |
| Element grading | `airbox_grading` | `auto`, `geometric`, `linear` |
| Curvature factor | `airbox_curvature_factor` (alias `curvature_factor`) | 1 |
| Narrow-region resolution | `airbox_narrow_region_resolution` (alias `narrow_region_resolution`) | 1 |
| Advanced JSON | complete universe policy | mixed |

Curvature factor refines the air near curved magnet surfaces.
Narrow-region resolution refines the air across small gaps. Both settings
require a maximum element size. They are
exported to Python as `study.universe.mesh(curvature_factor=..., narrow_region_resolution=...)`.
Exact-layer, swept and mixed air routes reject them.

In **Airbox Mesh Parameters**, choose **Apply Policy** to save edits.
**Build Shared-Domain Mesh** applies pending edits and rebuilds the
participating bodies and air. Read `effective_config` for the resolved
settings.

For a single Woodpile gap, use **Zone → Air** on a
{doc}`crossing rule <woodpile>`. Check the **Air** count in
{doc}`Local measurements <quality-and-reports>` and run a line probe
across the gap to verify the resulting cell distribution.

```{image} /_static/images/ui/inspector-fem-mesh-and-airbox.png
:alt: Airbox Mesh Overview inspector showing policy and manifest revision 4 match, carrier part_airbox, element size limits, and build growth rate
:align: center
:width: 100%
```

```{image} /_static/images/ui/viewport-3d-fem-mesh-airbox.png
:alt: 3D Viewport showing exterior airbox domain wireframe framing the FEM object geometry
:align: center
:width: 100%
```

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshSizingSpecs.tsx` | `AirboxMeshParametersInspectorSpecPanel` | Controls and explicit Apply/build transaction |
| `apps/control-room/src/modules/inspector/inspectors/universe/AirboxMeshOverviewSpec.tsx` | `AirboxMeshInspectorSpecPanel` | Airbox overview, revision match, and effective config readout |
| `apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts` | `buildAirboxMeshPolicyReplaceRequest` | Typed/JSON policy merge and FDM filtering |
