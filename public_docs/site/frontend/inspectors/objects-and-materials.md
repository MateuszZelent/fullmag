---
title: Geometry, Materials, Regions & Magnetic Textures
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-objects-and-materials)=
# Geometry, Materials, Regions & Magnetic Textures

Domain entity panels edit scene objects, ferromagnetic, magnetoelastic, and non-magnetic elastic
material properties, absorbing boundaries, sub-object regions, topological charge extensions, and
initial magnetization textures using isolated drafts and unit-aware SI inputs (`PropertyRow` via
`InspectorTemplate`, supporting `m`, `mm`, `um`/`µm`, and `nm`).

## Geometry, CSG Stack, Array 3D & Placement (`GeometryObjectInspectorPanel`)

`GeometryObjectInspectorPanel` (`apps/control-room/src/modules/inspector/inspectors/objects/geometry/ObjectGeometrySpec.tsx`,
paired with `BuilderPrimitiveInspectorPanel` and `GeometryNodeInspectorPanel`) organizes editing
into **Geometry** and **Placement** mode tabs:

- **Parametric shapes, STL & CSG stack**: Authors nine parametric primitives (`box`, `thin_film`,
  `cylinder`, `sphere`, `ellipsoid`, `cone`, `torus`, `polygon_prism`) and `ImportedMesh` (STL),
  plus interactive **Modifiers & Boolean tools** (`PrimitiveModifiersBar`) and the **Geometry
  stack** (`GeometryStackEditor`, `BooleanNodeSection`) for composite CSG (`union`, `subtract`,
  `intersect`, `imprint_regions`) and **Array 3D** lattices (`Array3DLatticeTableSection` with
  instance-count budget validation). Object deletion surfaces dependent-impact previews
  (`DeleteObjectImpactDialog`).
- **Placement tab (`buildGeometryTransformSections`)**: Authors center translation $\mathbf{r}_0$
  (synchronized live with the 3D move gizmo / Ribbon `Move` `W`), **Rotation (Euler XYZ)** with
  `Centroid` / `World origin` / `Custom` pivot, and **Dimensionless scale multiplier**
  (`sx, sy, sz`, `Uniform aspect lock`, `Bake Scale into Dimensions`, `Reset Scale`). Ribbon
  `Rotate`/`Scale` buttons remain disabled with `PROBLEM_IR_03_RIGID_TRANSFORM_REASON`.
- **Optimistic revision reconciliation**: If a live Python script modifies an unrelated object while a Geometry draft is open, `reconcileObjectEditAck` / `reconcileObjectIdentityAck` preserves unconflicted local edits or presents explicit Refetch / Rebase / Retry controls.

```{image} /_static/images/ui/inspector-geometry-and-csg.png
:alt: Geometry inspector displaying primitive box shape, SI unit Size X/Y/Z inputs, summary cards, and Placement tab
:align: center
:width: 100%
```

## Materials, Absorbing Boundaries, Regions & Extensions

- **Three Material Classes, 7 Elastic Symmetries & 10-Material SI Library (`MaterialLibraryDialog`, `MaterialLibraryPickerDialog`)**: Organizes library entries across `ferromagnet`, `magnetoelastic`, and `elastic_solid` classes with filter chips (`All`, `Ferromagnet`, `Magnetoelastic`, `Elastic Solid`), class badges, and ten verified built-in SI entries (five magnetoelastic: `Permalloy Ni80Fe20`, `CoFeB`, `YIG`, `Ni`, `Fe`; five elastic solids: `GGG`, `Fused Silica (SiO2)`, `Silicon (Si)`, `Aluminum (Al)`, `YZ-LiNbO3`). The editor supports **all seven elastic crystal symmetries** (`isotropic`, `cubic`, `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, `orthorhombic`, and 21-constant `anisotropic` via `Voigt21MatrixEditor`), **crystal orientation rotations** (`CrystalOrientationEditor` with Miller-index `(x, z)` construction, standard wafer presets, Gram–Schmidt orthonormalization, and live $\lVert\mathbf{R}^\top\mathbf{R}-\mathbf{I}\rVert_{\max} \le 10^{-12}$ / $\det\mathbf{R}=+1$ verification), and **all five v2 mechanical damping models** (`MechanicalDampingEditor` covering `none`, `mass_proportional` $\eta_m$ in $\mathrm{s^{-1}}$, `kelvin_voigt` direct 21-entry viscosity tensor or Akhiezer `from_fQ` $fQ_L, fQ_T$, `rayleigh` $\alpha_R, \beta_R$ with inline `from_Q_window` calculator, and `combined` $\eta_m$ + Voigt-21 viscosity). Live validation enforces exact $6\times 6$ FP64 Cholesky Born positive-definiteness (`checkCholeskyBorn6x6`, `validateElasticBornStability`) and $6\times 6$ cyclic Jacobi viscosity positive semidefiniteness (`validateVoigt21Psd` in `elasticMath.ts`), and gates **Use in Model** against the selected body's `targetObjectRole` so an `elastic_solid` cannot be assigned to a magnet and a magnetic/magnetoelastic material cannot be assigned to a non-magnetic solid.
- **Role-Aware Material Inspector (`ObjectMaterialInspectorPanel`, `ObjectMaterialHeaderFacts.ts`, `materialCanonicalPatch.ts`)**: Edits both ferromagnetic/magnetoelastic bodies and non-magnetic elastic solids (`role == "solid"`). Magnetic targets display magnetic header facts ($\mu_0 M_s$, $l_{\mathrm{ex}}$, $\alpha$, uniaxial regime) and scalar magnetic, anisotropy, full 7-symmetry elastic (`isotropic`, `cubic`, `hexagonal`, `trigonal_3m`, `tetragonal_4mmm`, `orthorhombic`, `anisotropic` via `Voigt21MatrixEditor`), $SO(3)$ crystal orientation (`CrystalOrientationEditor`), 5-model mechanical damping (`MechanicalDampingEditor`), **v2.2 finite-strain Green–Lagrange elasticity** (`kinematics` `"small_strain" | "green_lagrange"` and `constitutive_model` `"saint_venant_kirchhoff" | "neo_hookean"`, omitting defaults on wire, with fail-closed validation via `validateFiniteStrainElasticityCompatibility` enforcing isotropic stiffness for `neo_hookean` and displaying `FINITE_STRAIN_SPECTRAL_COMPATIBILITY_NOTE` for linear `Eigenmodes`/`FrequencyResponse` stages), **v2.2 coupled piezoelectricity (`PiezoelectricModuleCard`, `piezoelectricPresets.ts`)** (5 verified SI presets `YZ-LiNbO3`, `128YX-LiNbO3`, `YX-LiTaO3`, `AlN`, `ZnO` that auto-sync companion elastic constants and $SO(3)$ cut matrices, editable $3\times 6$ `e_voigt_c_per_m2` coupling tensor, 6-entry `epsilon_s_upper_f_per_m` permittivity editor with $\epsilon_r$/$\mathrm{F\,m^{-1}}$ toggle and live $3\times 3$ Sylvester positive-definiteness check $\Delta_1, \Delta_2, \Delta_3 > 0$ via `analyzePermittivitySpd`, and `free_charge_density_c_per_m3`), and magnetostriction (`cubic`, `isotropic`, `hexagonal`, Melcher rotation, `stress_free`/`clamped` reference, plus interactive v2.1 toggles for `include_barnett_gyromagnetic` and `include_shape_rotation` paired with `ShapeNormalVectorEditor` for `[nx, ny, nz]` unit-vector editing with live normalization, zero-vector `role="alert"` validation, $\hat{\mathbf{x}}/\hat{\mathbf{y}}/\hat{\mathbf{z}}$ presets, and `PlaneStress2D` / $N_z = 1$ hint) sections; `role == "solid"` bodies hide magnetic sections and display mechanical header facts ($\rho$, symmetry, $E$ or $C_{11}$, longitudinal wave speed $v_L$, orientation/damping summaries, and a `taylor-hood` header fact when applicable). Whenever the Voigt effective Poisson ratio (`computeEffectiveVoigtPoissonRatio` in `elasticMath.ts`, matching `crates/fullmag-plan/src/mechanics.rs`) satisfies $\nu_{\mathrm{eff}} \ge 0.499$, `IncompressibleMechanicsStatusBadge` in `ObjectMaterialInspectorPanel` and `ElasticityModuleCard` automatically highlights the planner's Taylor–Hood `P2/P1` / staggered FDM mixed $u$–$p$ activation. Applying a draft atomically commits material properties, `elasticity_modules`, `piezoelectric_modules`, `magnetoelastic_modules`, and `physics_stack` (`buildCanonicalElasticityModuleIR`, `buildCanonicalPiezoelectricModuleIR`, `buildCanonicalMagnetoelasticModuleIR` in `materialMechanicsIrBuilders.ts` and `piezoelectricPresets.ts`), while session material selectors and Quick Picker filter candidates by object role (`isMaterialClassCompatibleWithObjectRole`).
- **Absorbing boundaries**: Select a magnet and choose **Physics → Add ABL**. Its **Absorbing Boundary** inspector (`ObjectAbsorbingBoundaryInspectorPanel`) edits independently positioned layers, region targets, frame, widths, peak contribution, and profile. See {doc}`/frontend/inspectors/absorbing-boundaries` for a strip and a region-clipped half-ring.
- **Topological charge extension (`TopologicalChargeExtensionPanel`)**: Dedicated per-object extension inspector (`object.extension.topological-charge`) for skyrmion / topological-charge postprocessing configuration.
- **Spatial Regions (`RegionsCollectionInspectorPanel`, `ObjectRegionOverviewInspectorPanel`)**: Organizes region authoring across declarative specs (`RegionsRootSpec.tsx`, `RegionDetailSpec.tsx`, `RegionMagneticParametersSpec.tsx`, `RegionMeshSpec.tsx`), validating bounds and scalar material/mesh/texture overrides before commit.

```{image} /_static/images/ui/inspector-material-and-regions.png
:alt: Object Regions inspector listing Pinning Annulus and Skyrmion Core cylindrical regions, priority and shape metadata, and YIG Film Core summary
:align: center
:width: 100%
```

## Magnetic Textures (`MagneticTextureInspectorPanel`)

`MagneticTextureInspectorPanel` (`apps/control-room/src/modules/inspector/panels/magnetic-texture/MagneticTextureInspectorPanel.tsx`)
writes initial magnetization assignments, presets, and imported OVF/NPZ field files targeting either
an entire object or a specific spatial region. `MAGNETIZATION_TEXTURE_PRESETS` (`texturePresets.ts`)
exposes **20** canonical preset builders (plus legacy `random_seeded` compatibility) grouped into
five categories:

- **Uniform & stochastic**: `uniform`, `random` (`Random seeded`);
- **Vortices & skyrmions**: `vortex`, `antivortex`, `bloch_skyrmion`, `neel_skyrmion`, `antiskyrmion`, `skyrmionium`, `bimeron`, `skyrmion_lattice`;
- **Domains & walls**: `domain_wall` (`normal_axis`, `center_offset`, `width`, `kind`, `left`, `right`), `two_domain`, `vortex_wall`, `artificial_spin_ice`;
- **Helices & cones**: `helical`, `conical`, `spiral`;
- **3D topological textures**: `hopfion` (`radius`, `hopf_charge`, `background_sign`, `axial_scale`, `phase_rad`), `hopfion_compact_support` (`major_radius`, `minor_radius`), `bloch_point`.

Each preset supports coordinate-mapping transforms (`mappingSpace`, `mappingProjection`, `pivot`,
`translation`, `rotationDeg`, `scale`, `clampMode`), through-axis extent thickness control, and
`tile_period` parity with Python/Rust, and automatically displays prepared magnetization in the 3D
viewport once applied.

```{image} /_static/images/ui/inspector-magnetic-texture.png
:alt: Magnetic Texture inspector displaying target metadata, magnetization reference, asset label, and Preset selector
:align: center
:width: 100%
```

## Selection routes and Python interoperability

- **Selection routes**: `object.root` (`ObjectOverviewInspectorPanel`), `object.geometry` / `object.geometry.node` / `builder.primitive` (`GeometryObjectInspectorPanel`, `GeometryNodeInspectorPanel`, `BuilderPrimitiveInspectorPanel`), `object.material` (`ObjectMaterialInspectorPanel`), `object.absorbing-boundary` (`ObjectAbsorbingBoundaryInspectorPanel`), `object.extension.topological-charge` (`TopologicalChargeExtensionPanel`), `object.regions` / `object.region` / `object.region.magnetic-parameters` / `object.region.mesh` (`RegionsCollectionInspectorPanel`, `ObjectRegionOverviewInspectorPanel`, `ObjectRegionMagneticParametersInspectorPanel`, `ObjectRegionMeshInspectorPanel`), and `object.magnetic-texture` / `object.region.texture` (`MagneticTextureInspectorPanel`).
- **Transaction boundary**: Changes stay staged in local draft stores until **Apply** commits with `runAuthoringMutationWithHistory`.
- **Python-only features**: General callable spatial material fields and custom Python callable magnetization textures remain `Python-only` (see {doc}`/frontend/capability-register`).
- **Python alignment**: Geometry primitives, CSG compositions, Array 3D lattices, materials, absorbing boundary frames, region overrides, and initial magnetization fields are constructed in `packages/fullmag-py` and preserved verbatim during live `fm.connect()` sessions; script export preserves authored region IDs and material assignments.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Geometry, CSG stack, Array 3D & Placement | `apps/control-room/src/modules/inspector/inspectors/objects/geometry/ObjectGeometrySpec.tsx` | `GeometryObjectInspectorPanel`, `BuilderPrimitiveInspectorPanel` |
| Placement transform sections (Euler, pivot, scale) | `apps/control-room/src/modules/inspector/inspectors/objects/geometry/GeometryTransformSections.tsx` | `buildGeometryTransformSections` |
| Role-aware material, elastic & magnetoelastic authoring | `apps/control-room/src/modules/inspector/inspectors/objects/material/ObjectMaterialSpec.tsx` | `ObjectMaterialInspectorPanel` |
| Material header facts & role compatibility | `apps/control-room/src/modules/inspector/inspectors/objects/material/ObjectMaterialHeaderFacts.ts` | `buildMaterialHeaderFacts`, `isMaterialClassCompatibleWithObjectRole` |
| Canonical elasticity & magnetoelastic IR builders | `apps/control-room/src/modules/inspector/inspectors/objects/material/materialMechanicsIrBuilders.ts` | `buildCanonicalElasticityModuleIR`, `buildCanonicalMagnetoelasticModuleIR` |
| 10-material SI library dialog & 7-symmetry validation | `apps/control-room/src/kernel/layout/MaterialLibraryDialog.tsx`, `apps/control-room/src/shared/domain/material/materialLibrary.ts` | `MaterialLibraryDialog`, `validateElasticBornStability` |
| 6×6 Cholesky Born SPD, SO(3) Miller, Voigt $\nu_{\mathrm{eff}}$, finite-strain & cyclic Jacobi PSD math | `apps/control-room/src/shared/domain/material/elasticMath.ts` | `checkCholeskyBorn6x6`, `analyzeCrystalRotationSo3`, `crystalRotationFromMiller`, `computeEffectiveVoigtPoissonRatio`, `validateVoigt21Psd`, `validateFiniteStrainElasticityCompatibility` |
| Shared Voigt-21, orientation, damping, shape-normal & Taylor–Hood editors | `apps/control-room/src/shared/ui/material/index.ts` | `Voigt21MatrixEditor`, `CrystalOrientationEditor`, `MechanicalDampingEditor`, `ShapeNormalVectorEditor`, `IncompressibleMechanicsStatusBadge` |
| Magnetoelastic, elasticity & piezoelectric physics module cards | `apps/control-room/src/modules/inspector/inspectors/objects/physics/MagnetoelasticModuleCard.tsx`, `ElasticityModuleCard.tsx`, `PiezoelectricModuleCard.tsx` | `MagnetoelasticModuleCard`, `ElasticityModuleCard`, `PiezoelectricModuleCard` |
| 5-preset SI piezoelectric catalog & Sylvester SPD permittivity check | `apps/control-room/src/shared/domain/physics/piezoelectricPresets.ts` | `PIEZOELECTRIC_PRESETS`, `analyzePermittivitySpd`, `buildCanonicalPiezoelectricModuleIR` |
| Absorbing boundary layer configuration | `apps/control-room/src/modules/inspector/panels/constraint/ObjectExtensionsSpecs.tsx` | `ObjectAbsorbingBoundaryInspectorPanel` |
| Topological charge extension | `apps/control-room/src/modules/inspector/extensions/topological-charge/TopologicalChargeExtensionPanel.tsx` | `TopologicalChargeExtensionPanel` |
| Object-owned regions & overrides | `apps/control-room/src/modules/inspector/inspectors/objects/regions/RegionsRootSpec.tsx` | `RegionsCollectionInspectorPanel` |
| Initial magnetization texture & transform editor | `apps/control-room/src/modules/inspector/panels/magnetic-texture/MagneticTextureInspectorPanel.tsx` | `MagneticTextureInspectorPanel` |
| Canonical preset catalog (20 presets) | `apps/control-room/src/shared/domain/magnetization-texture/texturePresets.ts` | `MAGNETIZATION_TEXTURE_PRESETS` |
