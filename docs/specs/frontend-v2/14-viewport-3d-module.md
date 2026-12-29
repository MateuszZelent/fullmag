# Frontend v2 - 3D Viewport Module

**Status:** Proposed implementation target
**Date:** 2026-05-11
**Decision:** one R3F viewport, one canvas, no split/multi-pane in Phase 5

## 1. Purpose

`viewport-3d` renders the physical domain, mesh, field quantities, vector glyphs, airbox, selection highlights, geometry overlays, and session-wide camera tools. It must stay domain-neutral at renderer level.

The renderer uses React Three Fiber (R3F), but R3F is not a substitute for resource ownership. The module must still prove cleanup of WebGL resources, decoded binary resources, workers, observers, subscriptions, and diagnostics state.

## 2. File Structure

```text
viewport-3d/
  manifest.ts
  Viewport3DModule.tsx
  store.ts
  components/
    Viewport3DCanvas.tsx
    ViewportToolbar.tsx
    ViewportOverlayStack.tsx
    OrbitCameraControls.tsx
  hooks/
    useViewport3DResources.ts
    useViewport3DResourceTracker.ts
    useViewport3DDiagnostics.ts
  layers/
    ObjectMeshLayer.tsx
    ScalarFieldLayer.tsx
    VectorGlyphLayer.tsx
    WireframeLayer.tsx
    AirboxLayer.tsx
    AxesGridLayer.tsx
    BoundsBoxLayer.tsx
    SelectionHighlightLayer.tsx
  model/
    buildViewport3DRenderModel.ts
    viewport3DTypes.ts
    fieldColorMapping.ts
    glyphSampling.ts
    lodStrategy.ts
```

Shared adapters and cache live outside the module:

```text
src/domain/adapters/
src/domain/render-models/
src/domain/resources/
src/kernel/api/
src/kernel/resources/
```

## 3. Render Model

The renderer consumes a render model:

```typescript
export interface Viewport3DRenderModel {
  objects: ObjectRenderData[];
  airbox: AirboxRenderData | null;
  universeBounds: Bounds3 | null;
  scalarField: ScalarFieldRenderData | null;
  vectorField: VectorFieldRenderData | null;
  layers: VisualizationLayerState;
  selection: SelectionRenderData;
  cameraHint: CameraHint | null;
  clip: ClipPlaneConfig | null;
  status: ResourceStatus;
  sampling: SamplingConfig;
  quantity: QuantityDisplayConfig;
  targetVisualization: VisualizationTargetDisplayState[];
}
```

No R3F layer receives raw API payloads. FDM/FEM resources are converted by adapters before rendering. Camera position, target, projection, and scale come from `VisualizationStateResource.camera`; WebSocket events invalidate that HTTP resource rather than carrying a separate camera snapshot.

## 4. Single Canvas Rule

Phase 5 mounts exactly one R3F `<Canvas frameloop="demand">`.

Not in Phase 5:

- multiple 3D viewports;
- multi-pane grid;
- synced cameras across panes;
- per-pane layer/quantity state;
- multiple WebGL canvases.

ADR 0070 permits a distinct explicit companion (for example 3D beside Analysis), while retaining one 3D canvas. A multi-view grid or multiple 3D views requires a separate ADR/performance plan. Multiple WebGL contexts are not allowed by default because they duplicate GPU uploads.

## 5. Dirty Rendering

The canvas renders only for dirty reasons:

- initial resource readiness;
- camera interaction;
- resize;
- topology revision change;
- field revision or quantity change;
- visualization layer/style change;
- selection change;
- context restoration;
- explicit solver animation mode.

Idle workspace must show zero viewport frames after settling. Status ticks, logs, tree expansion, unrelated inspector drafts, and unrelated resource invalidations must not invalidate the 3D canvas.

FDM cell hover picking is active only in Inspect mode. A displayed carrier of
5,000 or more instances samples once after the pointer stays still for one
second. For large regular grids, voxel traversal visits the ray's crossed
grid cells and tests only the rendered cuboids in those cells. Displaced
topography uses the rendered mesh for picking.
Dragging, leaving the canvas, or changing the displayed topology
cancels a pending sample. Click selection remains available separately.

## 6. Resource Lifecycle

Every module-owned resource must have an owner and release trigger:

| Resource | Owner | Release trigger |
|---|---|---|
| Three.js geometry/material/texture/render target | R3F layer + viewport tracker | topology/style change or layer/module unmount |
| decoded topology/field buffer | `ResourceCache` | eviction or consumer release |
| render-side color/glyph buffer | viewport layer | field/topology change or layer/module unmount |
| worker | hook or worker pool | abort, idle timeout, or module unmount |
| observer/subscription/listener | hook/component | unmount |

Disposal rules:

- field value update updates buffers, not topology geometry;
- topology revision change releases stale topology geometry and compatible derived buffers;
- scalar/vector upload retention keys include both field and topology identity;
- quantity style change updates uniforms/material state without rebuilding geometry when possible;
- module unmount releases all module-owned resources;
- context loss clears/rebuilds resource ownership from the current render model.

## 7. Layer Rules

| Layer | Update trigger |
|---|---|
| object mesh | topology revision, displayed object/part set, per-object display style |
| scalar field | field revision, quantity/component, color range, compatible topology, FMVP indexing map |
| vector glyphs | vector field revision, density, vector scope, per-object glyph visibility/style, FMVP indexing map for sampled/scoped payloads |
| wireframe | topology revision, per-object wireframe visibility/extent, motion preview policy |
| airbox | mesh/manifest revision or airbox visualization state |
| axes/grid/bounds | camera/domain setting |
| selection | kernel selection change |

Layers may share render-model inputs, but one layer cannot own another layer's disposal.

Visualization Settings → Quality stores two browser-local preferences shared
by FEM and FDM. The optional FPS monitor samples rendered frames and shows a dash
after rendering settles. Sampling never requests frames. Motion simplification
defaults to Auto, which starts at full detail and uses the prepared wireframe
preview after two consecutive slow frame windows during a gesture. A new
gesture or a pause starts at full detail again. On requests the available
preview during motion and Off keeps full detail. The preview affects FEM
wireframe edges and FDM object wireframe cells. Shaded surfaces, field data,
and Airbox cell representation retain their own render settings.

Object and airbox layers resolve display settings through the target visualization registry. A target can independently enable/disable shader surface, wireframe, points, vector glyphs, visibility, and opacity. The renderer applies those settings per manifest object/part where the backend supplies object/part mapping; otherwise it falls back to the domain-level target and marks the display as degraded.

FEM object/part wireframe has its own `wireframeGeometryScope`, serialized as
`display.wireframe_geometry_scope` and resolved `settings.wireframe_geometry_scope`.
The Inspector offers **Surface mesh** (default) and **Full volume mesh**. This
choice changes only mesh edges; `geometryScope`, point selection, vector sample
scope and vector budget remain independent. Missing legacy wireframe extent
uses surface edges. Airbox and structured FDM keep their existing extent rules.

During camera navigation a prepared surface preview uses at most 12000 evenly
distributed edge segments per visible FEM part. Once the camera settles or the
gesture is cancelled, the exact selected edge geometry returns. The preview
shares topology positions, owns only its sampled index buffer and uses the
existing upload/disposal pipeline; camera frames do not rebuild topology.
If the preview is not ready, the selected full-detail geometry remains visible.
This motion preview is an explicitly accepted presentation fallback, not a
change to scientific field values or saved full-detail mesh semantics.

The controls commit the final live camera pose only after 500 ms of quiet and
observed rest. Wheel impulses within that interval restart the same guarded
commit path; stale epochs, cancelled gestures and unmounted controls cannot
publish a late pose. OrbitControls remains the only zoom owner.

For multilayer FDM, Airbox owns cells whose centres are outside the active
native magnetic layers. The field API applies this mask before sampling and
computing statistics. The same ownership applies to planar Airbox samples and
3D Airbox geometry. Magnetic objects use their own native masks. The outer
Airbox bounds still describe the full observation volume.

Airbox wireframe has a different visual contract from magnetic-object wireframe. `geometryScope: "surface"` may show only boundary surface edges. `geometryScope: "full"` must show the airbox volume/bounds edge set as an overlay that is not hidden by the translucent airbox surface. Full mode uses the procedural interior volume/bounds overlay as the primary wireframe, even when backend mesh edge geometry exists, because backend-provided or fallback edge geometry can otherwise make the full airbox collapse visually to a surface-only display. Airbox surface opacity must not attenuate airbox wireframe opacity; those are separate display controls.

The multilayer FDM Airbox uses the explicit View quantity color range when
its quantity and component match the Airbox scalar or vector color mode.
The same finite limits and palette can be selected for the 2D Airbox slice.
Each view retains its own automatic scaling when no manual range is selected.

## 8. Picking

Picking emits canonical selection identity through the kernel. The viewport does not directly open inspector panels.

Phase 5 supports:

- object hit where mapping is reliable;
- mesh part hit where mapping is reliable;
- face index or instance id;
- world-space hit point;
- no-hit state.

Phase 5 does not claim numeric field probing unless a backend probe endpoint or topology extension supplies stable boundary face -> element/sample mapping and interpolation semantics.

## 9. Geometry Authoring in 3D

Geometry mode uses the same viewport module with authoring overlays when that feature is implemented. It must not mount a separate builder viewport.

Draft commits go through inspector/command transaction paths. The viewport may display draft overlays, but it does not define a second physical model.

Region overlays expose one local viewport mode with `auto`, `authored`,
`realized`, and `both` values. Auto mode renders authored primitive intent until
current mesh-backed region overlays exist, then renders the realized mesh-part
representation. Authored mode renders canonical primitive intent from model
resources. Realized mode renders only regions backed by current mesh parts. Both
mode renders the two representations together for comparison. This display mode
does not mutate physics, rebuild topology, or create a second visualization API
store.

Region overlay mode is diagnostic geometry/realization state, not physical field
visualization state. Overlay surfaces may use uniform materials to show authored,
realized, or projected region ownership. They must not be presented as HSL,
component, scalar colormap, or vector-field rendering. Physical region field
visualization uses the normal target registry and must resolve a region target
through current manifest `mesh_part_ids` into mesh-part render-model carriers.
Projection memberships and authored primitive overlays remain diagnostic-only
unless a future OpenAPI/runtime contract promotes them to field-capable carriers.

Newly committed objects render in primitive display immediately after `model/scene` refreshes. They must not wait for solver topology. If wireframe is enabled before a mesh exists, the layer renders a simplified procedural wireframe derived from primitive parameters and transform, and marks it as primitive/fallback. Mesh edges are used only when object topology is current for the scene revision.

Field, scalar, and vector layers never attach to primitive fallback geometry. They attach only to current solver topology and published field resources.

Variable-width antenna layouts follow the same intent-versus-realization rule.
Before conductor meshing, the viewport renders a procedural loft from ordered
width/gap stations and the antenna rigid transform. It may show signal/return
parts, terminal-face overlays, and current-direction arrows. After a successful
`AntennaFieldSolve`, the user may inspect realized conductor topology and attach
`V_electric` or `J_charge` only to that topology. `H_ant_basis` attaches to its
declared field-sampling domain or a compatible magnetic target projection, not
to the procedural antenna loft.

## 10. Tests and Profiling

### Appearance and capture contract (2026-10-20)

Appearance is private, versioned browser UI preference state. The default new
view uses a theme-token gradient and studio lighting for uniform geometry.
Solid background and flat geometry remain explicit alternatives. Quality profiles
control budgets and capture resolution; they do not decide whether quantitative
colors receive shading. Camera ownership remains in the session camera registry;
saved-dataset inspection retains its separate camera cache.

Reference frames have explicit continuous baselines, grids, ticks, labels and
overall dimensions. Baselines survive hiding labels. Tick coordinates explicitly
select `frame-center` (compatibility default) or `world`; geometry remains in SI
and is never stretched to simulate depth. Text layout uses projected bounds and
reserved HUD rectangles. Orientation widgets and reference text use a dedicated
render layer within the same scene and renderer, composited after geometry
effects. Picking must continue to include interactive orientation widgets.

In Scientific mode, quantitative field colors are unlit and un-tonemapped.
Presentation explicitly shades field surfaces as well as uniform geometry;
its surface brightness is visual and must not be used to read the HSL Z component.
Global AO/Bloom are suppressed while field buffers are displayed in Scientific;
requested and effective states and the protection reason remain visible. AO
radius is a fraction of the scene span, not a fixed number of meters. No effect
may silently change the color legend or trigger a topology rebuild/field fetch.

Image capture selects the viewport or transparent background and whether to
include annotations. Canvas pixels alone do not include DOM legends: export
must explicitly compose the displayed units, values and color ramp. Capture
must restore renderer and profile state and release offscreen resources on both
success and failure. A transparent pass must state any effect limitations.

Source implementation is not runtime qualification. The execution checkpoint
records current browser, color fidelity, idle/resource and integration evidence.

Required verification:

- one canvas mounts for `viewport-3d`;
- no split/multi-pane state exists in Phase 5 code;
- mount/unmount releases all tracked resources;
- quantity switch does not recreate topology geometry;
- selection change does not refetch field data;
- idle render loop stops after dirty frame;
- context loss recovery rebuilds without stale resource ownership;
- memory stress switches 3D/2D and quantities repeatedly with bounded growth;
- API hygiene proves no module-level fetch or raw `/v2/...` strings.
- per-object visualization changes update only affected layer style/field buffers and do not rebuild topology for unaffected objects.
- new object creation displays primitive geometry and fallback wireframe without object topology, then switches to current mesh topology after a successful mesh build.


## Presentation rendering and PNG export (2026-11-12)

The existing single viewport exposes two independent preferences: visualization
mode and render quality. Scientific mode is the default, including migrated
preferences. Presentation mode uses MeshStandardMaterial on uniform geometry
and field-colored surfaces,
a locally generated linear HDR studio panorama filtered through PMREM, and
filtered directional shadows. Roughness and metalness are visual preferences,
not solver material parameters. No remote asset request is required.

The Scientific/Presentation choice is always visible above the 3D View settings
tabs as a labelled two-option control. Quality profiles (Fast, Standard,
Detailed, Figure) stay in Quality and choose detail and rendering cost.
Their persisted identifiers remain `interactive-lite`, `interactive`,
`balanced`, and `figure`. Selecting a visualization mode never changes the
quality profile; selecting quality never changes the visualization mode.

Figure renders at 2 pixels per CSS pixel on both standard- and high-density
displays, improving edge sampling even at 100% display scaling. This requires
four times the live pixel count of a native-density 1x image. Other profiles
retain their existing native-density caps (1x, 1.25x, and 1.5x). Selecting
Figure in Presentation applies Studio lighting, soft shadows, and ambient
occlusion together. Entering Presentation with Figure already selected also
applies that preset. Individual effect controls remain editable afterward;
unrelated appearance changes and PNG capture do not reapply the preset.
Other profiles preserve effect switches. Scientific continues to protect
quantitative field colors regardless of the selected quality.

Scientific surfaces and glyphs retain their unlit palette and bypass tone
mapping. AO, bloom and presentation tone mapping are suppressed while field data
are visible in Scientific. Presentation field surfaces use the same scalar/vector
interpolation and palettes as Scientific as their PBR base color; shadows and
AO may change displayed brightness. Glyphs and legends remain unlit, with HUD
annotations composited after effects. UI explains that exact color reading uses
Scientific. Changing modes does not change field values or rebuild topology.
Fast disables AO/shadows;
Standard and Detailed use half-resolution AO and progressively larger
shadow maps; Figure uses full-resolution AO and 2048 shadow maps. One-shot
PNG retains the selected profile and data/glyph budget rather than forcing
a higher-cost capture profile.
The HDR compositor uses single-sample targets and FXAA where the selected
profile enables antialiasing. This avoids invalid HDR MSAA resolves observed
on the managed software WebGL renderer while preserving the quality controls.
All frame scheduling remains demand-driven. HDRI/PMREM and shadow resources
have explicit lifecycle ownership and are released on mode changes/unmount.

PNG renders at a selected 1, 2 or 4 times the CSS viewport size using the same
geometry/effects pipeline as the live view, for both viewport and transparent
backgrounds. Effect exports read linear RGBA16F from the final composed target,
so RGB and coverage use the same FXAA-filtered samples, independent of the
canvas alpha setting. The path without effects retains its raw RGBA capture. ACES maps
straight linear light before restoring coverage, avoiding bright translucent
edges. Pure additive glow outside geometry receives the smallest non-clipping
alpha derived from its linear RGB, retaining its black-background composition.
Standard PNG alpha cannot reproduce purely additive light on every background.
The annotation setting controls the reference frame and legend. A separate
switch includes the visible HSL sphere and orientation cube, both omitted by default.
An optional centered capture fits the scene bounds along the closest signed
coordinate axis using the active projection. This pose and the corresponding
camera-dependent draw layout apply only during the synchronous PNG draw. The
live camera is restored before redrawing, without publishing a camera change.
Limits
(8192 pixels per side, 16 million pixels and device texture limits) fail with
an actionable error before allocating oversized targets. Export restores
renderer/composer dimensions and state even on failure. Ray tracing is outside
this implementation.

Adapter N8AO stabilizuje normalne z pochodnych w jednostkach SI przez skalowanie operandów iloczynu wektorowego. Nie zmienia jednostek, geometrii ani kamery. Śledzenie nowej shadow map odbywa się po renderze sceny i HUD; dodatkowy callback nie renderuje sceny. Po zakończeniu gestu OrbitControls kompozycja współczynnika tłumienia według czasu ogranicza długi ogon przy wolnych klatkach; zapis pozycji wymaga zaobserwowanego spoczynku.

## 3D Trim, Interior Cut Caps, Dynamic Camera Proximity Peel, and Bilayer Depth Stability (2026-12-04)

`viewport-3d` provides local interactive **3D Trim / Cutaway** and **Dynamic Camera Proximity Peel** widget controls without mutating physical simulation state or triggering topology rebuilds or field refetches:

- **Trim modes and scopes**: `off`, arbitrary-angle `plane` (axis + normalized position + azimuth/elevation + flip), axis-aligned `box`, and three-plane `corner` (octant/quarter cutaway), scoped to either the `scene` or the currently `selected` object. Quick presets cover `Half X`, `Half Y`, `Half Z`, `Quarter`, `Octant`, and `Slab`.
- **Interior Cross-Section Caps**: When `showCap` is enabled, cut closed solids render filled interior cross-sections rather than hollow shells:
  - Authored 3D primitives (`sphere`, `cylinder`, `box`, `microstrip`, `cpw`, CSG) generate analytical cut-cap meshes clipped to the active trim planes; when an authored magnetic texture is active on the object, interior cap vertices are sampled directly at their 3D world coordinates through `textureTransformModel.sampleSurfaceColors`.
  - Volume FEM meshes slice active volume elements (`tet4`, `prism6`, `pyramid5`, `hex8`) with linear nodal field interpolation along intersected edges and render using the active Scientific or Presentation scalar-surface shader and palette.
  - Trimmed FDM volumes expose interior cut-plane cells even when `geometryScope === "surface"`.
- **Dynamic Camera Proximity Peel**: Shared imperative shader uniforms update inside `useFrame` only when camera pose or peel configuration changes (preserving zero idle redraws). As the camera approaches or enters a structure, nearest layers peel away via either a camera view-plane (`depth-plane`) or spherical camera lens (`radial-sphere`), using smooth alpha gradients (`alpha`) or interleaved-gradient-noise dithering (`dither`) that preserves exact depth writes. Quantitative Scientific colors remain unmodified outside the active fade band.
- **Bilayer Depth & Interface Stability**:
  - Perspective camera near-plane computation tightens `near` outside the scene bounding sphere to preserve 24-bit depth resolution on high-aspect-ratio thin bilayers and prevents near-plane collapse near the bounding-sphere boundary.
  - Authored texture previews (`TextureTransformGizmo`) align `polygonOffset` (`1, 1`) with `RENDER_POLICIES.solidSurface` and share FDM surface hiding semantics.
  - Closed outward-wound solids (`FdmCuboidLayer`, closed `PrimitiveObjectLayer`, derived outward-oriented `MeshPartLayer`) use `FrontSide` when opaque and uncut (switching to `DoubleSide` when clipped, trimmed, peeled, or for open `imported-surface` meshes), and render two-pass `BackSide` (`renderOrder: 10`) + `FrontSide` (`renderOrder: 11`) when transparent (`opacity < 1`).
  - Rendered FDM target views partition overlapping `object` and `region` cell ordinals so no cell is rendered twice at coplanar coordinates.

