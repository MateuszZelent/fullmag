---
title: Physics, Couplings, Frozen Spins, Antennas & Transport
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-physics-antennas-and-transport)=
# Physics, Antennas, Couplings, and Transport

Use the Physics inspectors to add interactions to an object or to the whole study. Available
controls depend on the selected object and active solver lane. Unsupported settings stay disabled
with an explanation.

## Magnetic interactions and constraints

Object and global Physics inspectors cover exchange, anisotropy, demagnetization, Zeeman fields,
DMI, RKKY and other supported coupling terms. For **Uniaxial Anisotropy** and **Interfacial DMI**
modules on curved 3D shells, the Physics Inspector exposes the canonical curvilinear normal-field
selector (**Uniform**, **Surface normal** with `polarity` and `source` tier, **Vector fn** with
`(fx, fy, fz)` expressions and frame, and **Sampled**), displays an explicit FDM FP64 precision
requirement when curvilinear fields are active, and exports identical canonical Python
(`fm.fields.surface_normal(...)` / `fm.fields.vector_function(...)`); see
{doc}`/physics/curvilinear-geometries`. Use **Field Drives** for time-dependent external fields.
**Frozen Spins** lets you constrain selected objects, regions, or cells and inspect the selected
area in the viewport.

Couplings connect two objects or regions. Enable, disable, or remove a coupling from its inspector.

```{image} /_static/images/ui/inspector-physics-couplings-frozen-spins.png
:alt: Frozen Spins inspector showing a region selection and its target object
:align: center
:width: 100%
```

## Antennas and waveforms

Antenna inspectors configure field direction and amplitude, waveform, conductor geometry, terminals,
and ports. When a field basis has been solved, it can be previewed in the 3D view. Waveform
inspectors provide a time-domain preview and export for supported data.

```{image} /_static/images/ui/inspector-antenna-rf-and-waveforms.png
:alt: Antenna drive inspector showing its waveform preview and export controls
:align: center
:width: 100%
```

## Spin transport and interfaces

The transport inspectors configure current and spin transport, spin-transfer and spin-orbit torques,
Oersted fields, and spin interfaces. Some options depend on solver lane or a previously solved
transport source. FEM spin-interface checks use mesh adjacency and report the matched interface area
and orientation.

```{image} /_static/images/ui/inspector-spin-transport-sot-stt.png
:alt: Spin torque inspector showing the selected model and transport source
:align: center
:width: 100%
```

## Mechanics, acoustics, and electric boundary conditions

The Mechanics & Acoustics controls include mechanical boundary conditions, acoustic drives,
electric boundary conditions, and compliant mechanical interfaces. The editors validate targets and
parameter ranges before applying changes. See the
{doc}`physics and numerics references </physics/index>` for model details and solver support.

In **Global Physics → Uniform mechanical loads**, a body force in N/m³ acts
throughout the mechanical domains. Use a boundary condition for a traction
in Pa on a single face. A uniform prescribed strain uses engineering shear
components in the order `xx, yy, zz, 2yz, 2xz, 2xy`. For a prescribed stress,
use `xx, yy, zz, yz, xz, xy` in Pa. Specify strain for one-way coupling.
For a displacement solve, choose a body force or a supported stress load.

To shape an IDT or electrode drive with samples, enter times in seconds in
strictly increasing order and supply one amplitude per time. Check the
target object and face after a geometry change. For a compliant interface,
use stiffness per unit area in Pa/m and damping in Pa·s/m.

## Python interoperability

Control Room edits supported settings through the session API and keeps them aligned with the Python
study model. Callable fields and solver-specific options without a dedicated editor remain
Python-authored. See the {doc}`capability register </frontend/capability-register>` for current UI
limits.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Object interactions | `apps/control-room/src/modules/inspector/inspectors/objects/physics/ObjectPhysicsSpec.tsx` | `ObjectPhysicsInspectorPanel` |
| Curvilinear anisotropy & DMI normal fields | `apps/control-room/src/modules/inspector/inspectors/objects/curvilinearNormalField.ts` | `function parseCurvilinearVectorField` |
| Field drives | `apps/control-room/src/modules/inspector/panels/RegionalFieldDrivePanel.tsx` | `RegionalFieldDrivePanel` |
| Couplings | `apps/control-room/src/modules/inspector/inspectors/objects/physics/DemagAndCouplingSpecs.tsx` | `CouplingInspectorPanel` |
| Frozen spins | `apps/control-room/src/modules/inspector/panels/constraint/FrozenSpinsInspectorPanel.tsx` | `FrozenSpinsInspectorPanel` |
| Antenna overview | `apps/control-room/src/modules/inspector/inspectors/objects/antenna/AntennaOverviewSpec.tsx` | `AntennaOverviewInspectorSpecPanel` |
| Current and spin transport | `apps/control-room/src/modules/inspector/panels/transport/CurrentTransportPanel.tsx`, `SpinTransportPanel.tsx` | `CurrentTransportInspectorPanel`, `SpinTransportInspectorPanel` |
| Spin torque and Oersted field | `apps/control-room/src/modules/inspector/inspectors/objects/transport/SpinTorqueSpec.tsx`, `apps/control-room/src/modules/inspector/panels/transport/OerstedFieldPanel.tsx` | `SpinTorqueInspectorPanel`, `OerstedFieldInspectorPanel` |
| Mechanical boundary conditions | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/MechanicalBoundaryConditionsSpec.tsx` | `MechanicalBoundaryConditionsInspectorPanel` |
| Acoustic drives | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/AcousticDrivesSpec.tsx` | `AcousticDrivesInspectorPanel` |
| Electric boundary conditions and interfaces | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/ElectricBoundaryConditionsSpec.tsx`, `MechanicalInterfacesSpec.tsx` | `ElectricBoundaryConditionsInspectorPanel`, `MechanicalInterfacesInspectorPanel` |
