---
title: Physics, Couplings, Frozen Spins, Antennas & Transport
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-physics-antennas-and-transport)=
# Physics, Couplings, Frozen Spins, Antennas & Transport

The Control Room splits micromagnetic and spintronic physics authoring into dedicated inspector
panels governed by lane capabilities (`useActiveLaneCapabilities` and `interactionSpecsForDiscretization`).
Every panel shares the `PhysicsInspectorOverview` header contract (`scope.kind`, `stableRef`, and
upstream dependency readiness) and enforces optimistic `scene_revision` concurrency on commit.

## Micromagnetic Interactions, Couplings, and Frozen Spins

```{image} /_static/images/ui/inspector-physics-couplings-frozen-spins.png
:alt: Frozen Spins inspector configuring constraint frz_edge_pin with In region selection targeting obj_yig_film and reg_pinning_ring
:align: center
:width: 100%
```

- **Local & Global Interactions (`ObjectPhysicsInspectorPanel`, `PhysicsModuleInspectorPanel`, `MagnetoelasticModuleCard`, `ElasticityModuleCard`, `PiezoelectricModuleCard`)**: Edits per-object or study-wide micromagnetic, magnetoelastic, finite-strain, and piezoelectric terms—exchange, uniaxial/cubic anisotropy (with opt-in material physics activation), external Zeeman bias, Dzyaloshinskii–Moriya interactions (`bulk`, `interfacial`, `D2d`), RKKY/surface coupling terms, stray/demagnetizing toggles, v2.1 magnetoelastic switches (`include_barnett_gyromagnetic`, `include_shape_rotation` with `ShapeNormalVectorEditor`, and automatic `IncompressibleMechanicsStatusBadge` when $\nu_{\mathrm{eff}} \ge 0.499$), v2.2 finite-strain `kinematics` / `constitutive_model` controls on `ElasticityModuleCard`, and v2.2 coupled piezoelectricity (`piezoelectricity` via `PiezoelectricModuleCard` with 5 SI presets and live Sylvester SPD permittivity checks)—showing active-lane availability and disabled reasons (`resolveActiveLaneOperation`) when a discretization or solver lane withholds a term.
- **Regional Field Drives & Mask Antennas (`FieldDriveInspectorPanel`, `RegionalFieldDrivePanel`, `AntennaRegionalMaskInspectorSpecPanel`)**: Configures spatially localized or masked external field waveforms (`sinc`, `sinusoidal`, `piecewise_linear`) with unit-aware scalar inputs (`ps`/`ns`, `GHz`/`Hz`, `m`/`nm`, `rad`, `mT`/`T`) and live `SincPulsePreview` plots.
- **Explicit Couplings (`CouplingInspectorPanel`)**: Inspects object-pair or region-pair couplings (`toggle-enabled`, `delete`) with immediate history-tracked mutations via `MODEL_COUPLINGS_RESOURCE_KEY`.
- **Frozen Spins Constraints (`FrozenSpinsInspectorPanel`)**: Authors `FrozenSpinsDefinition` policies using `SelectionExpressionBuilder` predicates, membership and reference-state policies, runtime preview visualization (`FrozenSpinsOverlay`), and solver activation controls across objects or regions.

## RF Antennas and Arbitrary Waveforms

- **Canonical Field-Drive & Solved Antennas (`inspectors/objects/antenna/*`, `AntennaObjectPanel`)**: Eleven dedicated antenna routes (`AntennaOverviewInspectorSpecPanel`, `AntennaRegionalMaskInspectorSpecPanel`, `AntennaGeometryInspectorSpecPanel`, `AntennaTerminalsInspectorSpecPanel`, `AntennaConductorInspectorSpecPanel`, `AntennaPortInspectorSpecPanel`, `AntennaSolutionInspectorSpecPanel`, `AntennaProjectionInspectorSpecPanel`, `AntennaDriveInspectorSpecPanel`, `AntennaSpectrumInspectorSpecPanel`, `AntennaVisualizationInspectorSpecPanel`) configure antenna excitation direction, field amplitude (`mT`/`T`), `sinc` / `sinusoidal` / piecewise waveform tables, conductor geometry, OCC terminals, resistive/lumped ports, pre-solved magnetic field basis overlays in 3D, and explicit antenna round trips with `scene_revision` conflict detection/rebase.

```{image} /_static/images/ui/inspector-antenna-rf-and-waveforms.png
:alt: Solved antenna drive inspector showing Preview t0, Current I(t) [A] waveform plot, CSV/TSV/PNG export controls, and preview sample scrubber
:align: center
:width: 100%
```

## Spin Transport, Spin Torques, Oersted Fields & Spin Interfaces

- **Current & Spin Transport (`CurrentTransportInspectorPanel`, `SpinTransportInspectorPanel`, `StructuredCurrentClosureInspectorPanel`, `StructuredCurrentSourceCutInspectorPanel`)**: Authors `current_transport` and `spin_transport` scene records (including conductor transport quantities on resolved object cells and staged spin Hall currents on continuous FDM grids), closure definitions, structured current source cuts, validation requests (`transport-authoring-validation.v1`), and prescribed density policies where supported by the active lane.
- **Spin-Transfer / Spin–Orbit Torques & Oersted Fields (`SpinTorqueInspectorPanel`, `OerstedFieldInspectorPanel`)**:
  - `spin_torque`: Supports `zhang_li` (adiabatic/non-adiabatic $\beta$), `slonczewski` ($\lambda$ asymmetry, $\epsilon'$, polarization, free-layer thickness, fixed-layer orientation), and `prescribed_sot` ($\xi_{\text{DL}}$, $\xi_{\text{FL}}$, stack normal), bound either directly to prescribed current density or to an upstream `current_transport` source.
  - `oersted_field`: Supports `oersted_cylinder` and `oersted_field` (`from_current_solution`) bound to current transport solutions.
- **Spin Interfaces (`SpinInterfaceInspectorPanel`)**: Authors `transparent` and normal/ferromagnet mixing interfaces across explicit regions. On tetrahedral FEM meshes, `verifySpinInterfaceMeshOrientation` queries shared `tet4` interface facet adjacency and verifies whether the authored interface normal agrees with side $A \to B$ orientation (reporting shared facet count and physical interface area in $\text{m}^2$).

```{image} /_static/images/ui/inspector-spin-transport-sot-stt.png
:alt: Transport torque inspector displaying st_sot_stack scope, lane, and status cards, Prescribed SOT model, and SOT drive JSON payload
:align: center
:width: 100%
```

## Mechanical Boundary Conditions, Acoustic Drives, Electric BCs & Schoenberg Interfaces

Control Room authors the complete v2/v2.1/v2.2 continuum mechanics, piezoelectric, and compliant
interface schemas (`mechanical_bcs`, `acoustic_drives`, `electric_bcs`, and `mechanical_interfaces`
in `crates/fullmag-ir/src/mechanics.rs`) through Model Explorer nodes
(`model:physics:mechanical-bcs`, `model:physics:acoustic-drives`, `model:physics:electric-bcs`, and
`model:physics:mechanical-interfaces`), Global Physics overview shortcut cards
(`PhysicsScopeRootSpecs.tsx`), and the **Physics → Mechanics & Acoustics** ribbon group
(`physics-mechanics` on `physicsTab`) with quick-create commands
(`ribbon.physics.create-mechanical-bc`, `ribbon.physics.create-acoustic-drive`,
`ribbon.physics.create-electric-bc` via split-button `physics-add-electric-bc`, and
`ribbon.physics.create-mechanical-interface` via `physics-add-mechanical-interface`):

- **Mechanical Boundary Conditions (`MechanicalBoundaryConditionsInspectorPanel`, `MechanicalBoundaryConditionInspectorPanel`)**: Collection and per-item inspectors supporting all eight IR boundary condition kinds (`traction_free`, `clamped`, `prescribed_displacement`, `prescribed_traction`, `roller_symmetry`, `periodic`, `lysmer_kuhlemeyer`, and `ade_cfs_pml`) with target object/face/region selection, SI vector/scalar inputs, and domain validation via `mechanicsAuthoring.ts`.
- **Acoustic Drives (`AcousticDrivesInspectorPanel`, `AcousticDriveInspectorPanel`)**: Collection and per-item inspectors supporting all three IR acoustic excitation kinds (`idt_surface_traction` with configurable `TimeEnvelopeIR`, `picosecond_laser_strain`, and `harmonic_surface_traction`) with physics-graph routing (`acoustic_drive`) and atomic `merge_patch` scene commits.
- **Electric Boundary Conditions (`ElectricBoundaryConditionsInspectorPanel`, `ElectricBoundaryConditionInspectorPanel`)**: Collection and per-item inspectors (`ElectricBoundaryConditionsSpec.tsx`, `electricBcDraft.ts`, `electricBcAuthoring.ts`) supporting all five v2.2 piezoelectric IR boundary variants (`open_circuit`, `grounded`, `dirichlet_potential`, `floating_electrode`, and `idt_voltage_drive`) with atomic `merge_patch` commits.
- **Compliant Schoenberg Linear-Slip Interfaces (`MechanicalInterfacesInspectorPanel`, `MechanicalInterfaceInspectorPanel`)**: Collection and per-item inspectors (`MechanicalInterfacesSpec.tsx`, `mechanicalInterfaceDraft.ts`, `mechanicalInterfaceAuthoring.ts`) authoring `schoenberg_linear_slip` interfaces with live validation enforcing `object_a !== object_b`, unique unordered object pairs, SPD stiffness $K > 0$, PSD damping $D \ge 0$, and non-collinear `normal`/`tangent_axis` vectors.

## Selection routes and Python interoperability

- **Selection routes**: `object.physics` / `physics.module` (`ObjectPhysicsInspectorPanel`, `PhysicsModuleInspectorPanel`), `physics.coupling` (`CouplingInspectorPanel`), `physics.field-drive` (`FieldDriveInspectorPanel`), `physics.mechanical-bcs` / `physics.mechanical-bc` (`MechanicalBoundaryConditionsInspectorPanel`, `MechanicalBoundaryConditionInspectorPanel`), `physics.acoustic-drives` / `physics.acoustic-drive` (`AcousticDrivesInspectorPanel`, `AcousticDriveInspectorPanel`), `physics.electric-bcs` / `physics.electric-bc` (`ElectricBoundaryConditionsInspectorPanel`, `ElectricBoundaryConditionInspectorPanel`), `physics.mechanical-interfaces` / `physics.mechanical-interface` (`MechanicalInterfacesInspectorPanel`, `MechanicalInterfaceInspectorPanel`), `object.frozen-spins` (`FrozenSpinsInspectorPanel`), `object.antenna*` (11 `Antenna*InspectorSpecPanel` routes), `physics.current-transport` / `physics.spin-transport` (`CurrentTransportInspectorPanel`, `SpinTransportInspectorPanel`), `physics.spin-torque` / `physics.oersted-field` (`SpinTorqueInspectorPanel`, `OerstedFieldInspectorPanel`), and `physics.spin-interface` (`SpinInterfaceInspectorPanel`).
- **Mutation discipline**: All authoring transactions run through `runAuthoringMutationWithHistory`, support Undo/Redo, and verify active lane capability matrices before enabling writes.
- **Python alignment**: Physics modules, field drives, antennas, frozen spins, current/spin transport, and spin interfaces map directly to their `packages/fullmag-py` constructors on objects, regions, and `Study`. Specialized material field closures or custom solver coefficients without a dedicated inspector form remain `Python-only` (see {doc}`/frontend/capability-register`).

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Local/global interaction panel | `apps/control-room/src/modules/inspector/inspectors/objects/physics/ObjectPhysicsSpec.tsx` | `ObjectPhysicsInspectorPanel` |
| Shared physics overview & dependency header | `apps/control-room/src/modules/inspector/panels/PhysicsInspectorOverview.tsx` | `PhysicsInspectorOverview` |
| Regional field drives & sinc preview | `apps/control-room/src/modules/inspector/panels/RegionalFieldDrivePanel.tsx` | `RegionalFieldDrivePanel` |
| Explicit inter-object/region couplings | `apps/control-room/src/modules/inspector/inspectors/objects/physics/DemagAndCouplingSpecs.tsx` | `CouplingInspectorPanel` |
| Frozen spins constraints & selection rules | `apps/control-room/src/modules/inspector/panels/constraint/FrozenSpinsInspectorPanel.tsx` | `FrozenSpinsInspectorPanel` |
| Antenna composition overview & sub-specs | `apps/control-room/src/modules/inspector/inspectors/objects/antenna/AntennaOverviewSpec.tsx` | `AntennaOverviewInspectorSpecPanel` |
| Antenna RF & waveform authoring | `apps/control-room/src/modules/inspector/panels/AntennaObjectPanel.tsx` | `AntennaObjectPanel` |
| Current transport closures | `apps/control-room/src/modules/inspector/panels/transport/CurrentTransportPanel.tsx` | `CurrentTransportInspectorPanel` |
| Spin transport closures | `apps/control-room/src/modules/inspector/panels/transport/SpinTransportPanel.tsx` | `SpinTransportInspectorPanel` |
| Spin torque | `apps/control-room/src/modules/inspector/inspectors/objects/transport/SpinTorqueSpec.tsx` | `SpinTorqueInspectorPanel` |
| Oersted field | `apps/control-room/src/modules/inspector/panels/transport/OerstedFieldPanel.tsx` | `OerstedFieldInspectorPanel` |
| Spin interface & tet4 orientation proof | `apps/control-room/src/modules/inspector/panels/transport/SpinInterfacePanel.tsx` | `SpinInterfaceInspectorPanel` |
| Mechanical boundary condition collection & item panels | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/MechanicalBoundaryConditionsSpec.tsx` | `MechanicalBoundaryConditionsInspectorPanel`, `MechanicalBoundaryConditionInspectorPanel` |
| Acoustic drive collection & item panels | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/AcousticDrivesSpec.tsx` | `AcousticDrivesInspectorPanel`, `AcousticDriveInspectorPanel` |
| Electric BC collection & item panels (5 variants) | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/ElectricBoundaryConditionsSpec.tsx` | `ElectricBoundaryConditionsInspectorPanel`, `ElectricBoundaryConditionInspectorPanel` |
| Schoenberg linear-slip interface panels | `apps/control-room/src/modules/inspector/inspectors/objects/mechanics/MechanicalInterfacesSpec.tsx` | `MechanicalInterfacesInspectorPanel`, `MechanicalInterfaceInspectorPanel` |
| Mechanics BC, acoustic drive, electric BC & interface builders | `apps/control-room/src/shared/domain/physics/mechanicsAuthoring.ts`, `electricBcAuthoring.ts`, `mechanicalInterfaceAuthoring.ts` | `mechanicsAuthoring.ts`, `electricBcAuthoring.ts`, `mechanicalInterfaceAuthoring.ts` |
