---
title: Geometry, Materials, Regions & Magnetic Textures
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-objects-and-materials)=
# Geometry, Materials, Regions, and Textures

Select an object in **Model Explorer** to edit its geometry, material, physics, regions, or initial
magnetization. Most edits stay in a draft until you choose **Apply**. The inspectors use SI values
and allow common display units such as nm and µm.

## Geometry and placement

The Geometry Inspector supports parametric shapes, STL imports, Boolean operations, and 3D arrays.
Use **Placement** to set an object's position, Euler XYZ rotation, pivot, and scale. The Move tool
also changes position in the viewport. The Rotate and Scale ribbon buttons are currently disabled.

If another client changes the same session while a draft is open, the Inspector reports the revision
conflict and lets you refresh or rebase the draft.

```{image} /_static/images/ui/inspector-geometry-and-csg.png
:alt: Geometry Inspector with shape dimensions and a Placement tab
:align: center
:width: 100%
```

## Materials and physics modules

The Material Inspector supports magnetic materials, magnetoelastic materials, and elastic solids.
Available controls include magnetic constants, elastic properties and symmetry, magnetostriction,
mechanical damping, finite-strain settings, and piezoelectric modules. The Material Library provides
built-in materials and piezoelectric presets. Editors validate material role and parameter
compatibility before applying changes.

For a cubic magnetostrictive material, choose the energy coefficients or
the saturation strains in ppm. The conversion uses the current elastic
constants. Check the crystal axes before comparing signs with measured
values. Hexagonal coupling has four independent coefficients with different
roles. A nonmagnetic elastic substrate needs density and stiffness and can
carry a wave without a magnetostriction law.

For FEM with active magnetostriction use small strain. Finite-strain FEM
can describe a purely elastic body. In an absorbing layer, width and ramp
control the spatial profile. Mechanical mass damping has units of inverse
seconds and differs from the dimensionless Gilbert damping.

The Control Room does not edit arbitrary callable material fields. Use Python for spatial functions
that need custom code. For physics support by solver lane, see the
{doc}`capability register </frontend/capability-register>`.

## Regions, absorbing layers, and extensions

Regions let you assign local material, mesh, or texture settings to part of an object. The Control
Room checks that a region belongs to the selected object and lies within its bounds.

Use **Physics → Add ABL** to create absorbing damping layers. Layers can target object faces,
regions, or other supported geometry. See {doc}`absorbing boundaries <absorbing-boundaries>` for setup steps and example
profiles. The **Topological Charge** extension provides settings for topological-charge
postprocessing.

```{image} /_static/images/ui/inspector-material-and-regions.png
:alt: Object Regions inspector showing region names, shapes, and material summaries
:align: center
:width: 100%
```

## Initial magnetization

The **Magnetic Texture** Inspector assigns an initial state to an object or region. Choose a built-in
texture, adjust its parameters or transform, or import an OVF/NPZ field. The UI previews the
prepared magnetization in the viewport. Custom Python texture functions remain Python-only.

```{image} /_static/images/ui/inspector-magnetic-texture.png
:alt: Magnetic Texture inspector with preset and target controls
:align: center
:width: 100%
```

## Python interoperability

Geometry, material, region, absorbing-layer, and texture settings use the same session model as the
Python API. Export the current model as a Python script from **File → Save canonical copy as…**.
The exported script preserves object and region identities.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Geometry and placement editor | `apps/control-room/src/modules/inspector/inspectors/objects/geometry/ObjectGeometrySpec.tsx` | `GeometryObjectInspectorPanel` |
| Placement transforms | `apps/control-room/src/modules/inspector/inspectors/objects/geometry/GeometryTransformSections.tsx` | `buildGeometryTransformSections` |
| Material editor | `apps/control-room/src/modules/inspector/inspectors/objects/material/ObjectMaterialSpec.tsx` | `ObjectMaterialInspectorPanel` |
| Material role validation | `apps/control-room/src/modules/inspector/inspectors/objects/material/ObjectMaterialHeaderFacts.ts` | `isMaterialClassCompatibleWithObjectRole` |
| Elasticity, magnetoelasticity, and piezoelectricity | `apps/control-room/src/modules/inspector/inspectors/objects/physics/ElasticityModuleCard.tsx` | `ElasticityModuleCard` |
| Absorbing boundary editor | `apps/control-room/src/modules/inspector/panels/constraint/ObjectExtensionsSpecs.tsx` | `ObjectAbsorbingBoundaryInspectorPanel` |
| Topological charge extension | `apps/control-room/src/modules/inspector/extensions/topological-charge/TopologicalChargeExtensionPanel.tsx` | `TopologicalChargeExtensionPanel` |
| Region editor | `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionsRootSpec.tsx` | `RegionsCollectionInspectorPanel` |
| Magnetic texture editor | `apps/control-room/src/modules/inspector/panels/magnetic-texture/MagneticTextureInspectorPanel.tsx` | `MagneticTextureInspectorPanel` |
