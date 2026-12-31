# Frontend v2 - Inspector and Property Editing

**Status:** Implemented (`InspectorTemplate` unified across Model, Study, Results, and Modular Analyze Studio; updated 2026-12-30)
**Date:** 2026-12-30

## 1. Purpose

The inspector edits or inspects the selected resource. It is not a second model store. It reads resource snapshots, creates local drafts, validates them, and commits semantic transactions.

## 1a. One Inspector template (2026-11-20, binding)

Reference: `docs/design/inspector-redesign/src/inspector/` (`types.ts`,
`InspectorTemplate.tsx`, `controls.tsx`). Every semantic Explorer node keeps its
own Inspector view, but every view is rendered by one `InspectorTemplate` from a
panel specification. Panels do not render their own identity header, status
tiles or group chrome; `InspectorShell`, `ScientificInspectorTemplate` and
`DedicatedInspectorRouteFrame` converge on this template.

Slots, in fixed order:

1. **Path and node actions** — breadcrumb, find property, fit view, actions menu.
2. **Identity** — domain-hue glyph, name (inline rename when the node allows it), kind, copyable ID, one state pill.
3. **Facts** — at most four key values chosen per node kind. Unknown values are omitted; "unknown" is never displayed. Values wrap instead of truncating. Facts collapse while the body scrolls.
4. **Tabs** — only when the node has modes.
5. **Notices** — tone, title, text and a quick fix or a jump to the field. Validation errors are also attached to the field.
6. **Sections** — one collapsible section component for every panel, with a value summary when collapsed and a dirty/error marker.
7. **Property row** — label, physics symbol with a definition card (name, definition, SI unit, typical range), control with in-field unit menu, per-field revert, message. Numeric values can be scrubbed by dragging the symbol. Context menu: copy value, copy as Python, revert field.
8. **Commit bar** — floating; modes `staged`, `liveViewport`, `immediate`, `scriptBuffer` (ADR 0091), and none as defined in the presentation contract below. Revert/Apply appear only when there is something to commit; Ctrl+Enter applies; costly operations (grid rebuild, re-voxelize, stop run) ask for confirmation.

Charts, tables and previews enter as a `custom` row inside a regular section.
Raw JSON belongs in an explicitly labelled advanced section or a preview dialog.

## 2. Inspector Registry

Panels are registered by selection kind:

```typescript
export interface InspectorPanelContribution {
  id: string;
  title: string;
  selectionKinds: SelectionKind[];
  capabilityGate?: CapabilityGate;
  component: React.ComponentType<InspectorPanelProps>;
}
```

Examples:

- `geometry-object-panel`;
- `object-visualization-panel`;
- `airbox-visualization-panel`;
- `object-regions-panel`;
- `object-magnetic-parameters-panel`;
- `object-magnetic-texture-panel`;
- `physics-interaction-panel`;
- `universe-mesh-panel`;
- `object-mesh-panel`;
- `shared-domain-mesh-report-panel`;
- `study-stage-panel`;
- `run-provenance-panel`;
- `field-resource-panel`;
- `analyze-studio-inspector` (`modules/inspector/inspectors/results/analyze-studio/AnalyzeStudioInspector.tsx`: unified `InspectorTemplate` owner for `Analyze Tree` selections — `source`, `analysis-instance`, `analytical-model`, `analysis-reference`, `folder` — embedding shared `AnalysisTargetScopeSection` and `AnalyticalModelsReferenceSection` from `@/shared/analysis`).

The Airbox subtree has one panel owner per semantic selection:

| Selection | Panel owner |
|---|---|
| `airbox.root` | `AirboxOverviewPanel` |
| `airbox.mesh` | `AirboxMeshOverviewPanel` |
| `airbox.mesh.parameters` | `AirboxMeshParametersPanel` |
| `airbox.mesh.quality-gates` | `AirboxMeshQualityGatesPanel` |
| `airbox.mesh.statistics` | `AirboxMeshStatisticsPanel` |
| `airbox.mesh.topology` | `AirboxMeshTopologyPanel` |
| `airbox.mesh.build` | `AirboxMeshBuildPanel` |
| `airbox.visualization` | existing Airbox visualization control panel |
| `airbox.visualization.debug` | `VisualizationDebugPanel` |
| `object.visualization.debug` | `VisualizationDebugPanel` |
| `object.region.visualization.debug` | `VisualizationDebugPanel` |

The mesh panels may share pure adapters and formatters, but each panel fetches
only the resources required by its selection. They must not route distinct
Airbox selections through one multi-purpose policy panel. The ordinary
Visualization panel remains the owner of display controls. The shared Debug
panel is read-only observation/export UI and resolves exactly the canonical
target selected by its parent Visualization node.

The inspector host chooses the best panel from selection, active context, and capability gates.

## 3. Draft Transaction Flow

```mermaid
sequenceDiagram
  participant User
  participant Panel
  participant Draft
  participant Api
  participant Resource
  User->>Panel: edit value
  Panel->>Draft: update local draft
  Draft->>Panel: validation result
  User->>Panel: apply
  Panel->>Api: semantic transaction
  Api->>Resource: revision changes
  Resource->>Panel: fresh snapshot
```

Auto-apply is allowed only for safe display preferences. Physics, mesh, material, geometry, and study edits need explicit transaction semantics.

Per-object visualization edits are safe display preferences. They may auto-apply to the visualization registry because they do not mutate physics, mesh, material, geometry, study, or field resources. The panel must still show whether a value is inherited, overridden, or reset to default.

Geometry object edits are not safe display preferences. Creating an object, changing primitive dimensions, changing transform, deleting an object, changing mesh-affecting material/region data, and changing universe bounds use explicit transactions against the model API. The inspector keeps a local draft, validates SI units and primitive constraints, submits the transaction with the current scene revision, and refreshes from `model/scene` after commit.

## 4. Validation

Validation layers:

1. input-level bounds and units;
2. panel-level consistency;
3. resource transaction validation;
4. planner/capability validation;
5. runtime rejection diagnostics.

The UI must not hide server/planner rejection behind a generic toast. It should pin the error to the relevant inspector field or section when possible.

## 5. Units and Physical Labels

Inspector fields show:

- symbol where useful;
- SI unit;
- display unit conversion if supported;
- allowed range;
- source of value: user, default, inherited, resolved, backend-reported;
- stale/degraded state when the resource revision is behind.

No frontend-only naming for canonical physics concepts.

The Relax stage offers named torque thresholds next to the editable value:
Light (1e-5 T), Medium (1e-6 T, the default shared with Python), Strong
(1e-7 T), Very strong (0.003 A/m) and Custom. The preset is derived from the
value. Only the number in A/m is stored, so existing studies keep their
threshold and show Custom when it matches no preset. Presets never change the
step limit or the energy tolerance. Hysteresis settle steps keep their own
default of 1e-4 A/m.

## 6. Panel Composition

Panel files stay small:

```text
inspector/
  manifest.ts
  InspectorModule.tsx
  registry.ts
  panels/
    GeometryObjectPanel.tsx
    ObjectVisualizationPanel.tsx
    ObjectRegionsPanel.tsx
    ObjectMaterialPanel.tsx
    ObjectMagneticTexturePanel.tsx
    PhysicsInteractionPanel.tsx
    ObjectMeshPanel.tsx
    StudyStagePanel.tsx
  primitives/
    InspectorSection.tsx
    FieldRow.tsx
    UnitNumberInput.tsx
    VectorInput.tsx
    ValidationMessage.tsx
```

Primitives are visual and form helpers only. They do not know Fullmag resource endpoints.

## 7. Undo and Revert

The first v2 implementation supports:

- revert draft to current resource snapshot;
- apply draft as a transaction;
- show dirty state.

Undo/redo requires a canonical transaction log. Do not fake undo by keeping hidden local copies of server resources.

## 7.1 Geometry Object Panel Requirements

`GeometryObjectPanel` covers:

- identity, name, and region name;
- primitive type and type-specific dimensions in SI units;
- position, rotation, and scale where supported;
- material and magnetization references as object-owned refs;
- mesh status and stale/building/failed diagnostics;
- links to object mesh settings, report, and quality resources;
- scene revision and last successful mesh-build source scene revision when available.

For a new object, Apply commits the create transaction, selects the committed object, and lets the viewport render it in primitive mode before mesh topology exists. Failed commits keep the draft and show the backend error near the responsible field or section.

## 7.2 Per-Object Authoring Panels

Object selections expose required authoring panels:

- `object.regions`: reads `model/scene` and `model/regions`, patches `/v2/sessions/current/model/regions/{region_id}`, and invalidates scene, regions, geometry diagnostics, and mesh build resources.
- `object.magnetic-parameters`: odczytuje wybrany obiekt z `model/scene` i przypisany materiał, zmienia `material_ref` przez `/model/objects/{object_id}` oraz obsługuje tworzenie i przypisanie materiału i authoring anizotropii jednoosiowej. Ten węzeł nie renderuje pól scalars materiału.
- `object.material`: odczytuje przypisany materiał przez `/v2/sessions/current/model/materials/{material_id}` i zmienia jego parametry skalarne przez `/model/materials/{material_id}`. Przypisanie oraz tworzenie materiału pozostają w osobnym węźle `object.magnetic-parameters`.
- `object.physics`: reads and patches `/v2/sessions/current/model/objects/{object_id}/interactions/{interaction_kind}` for required and optional interaction entries.
- `object.magnetic-texture`: reads the object `magnetization_ref` and referenced `magnetization_assets` from `model/scene`, patches the object reference through `/model/objects/{object_id}`, and treats texture asset editing as deferred until a typed magnetization-asset endpoint exists.

The inspector may show material and texture assets, but they are secondary resources owned by object context in the workspace. A standalone top-level Materials branch in the Model explorer is not the canonical navigation path.

## 7.3 Object topological-charge extension

The selected-object topological-charge extension is a read-only analysis panel
backed by
`GET /v2/sessions/current/analysis/extensions/objects/{object_id}/topological-charge`.
Its scientific contract is
`docs/physics/0940-topological-charge-observable.md`.

Availability rules:

- the selection is a committed magnetic object;
- the object has current materialized `m` or the panel explains
  `no_current_magnetization`;
- FDM requests have an object mask and FEM requests have an object-scoped P1
  tetrahedral mesh plus explicit field-node mapping;
- high-order FEM and nonplanar supports remain visible only as typed unsupported
  explanations, never as runnable-looking `ready` rows.

Panel controls and defaults:

- evaluation mode defaults to `on_demand`; `continuous` is explicit;
- plane control is `auto|xy|xz|yz`;
- support control is `midplane|layer_profile`;
- profile sample count is visible only for `layer_profile`;
- snapshot and stage controls appear only when snapshot resources exist;
- the Compute command remains available in on-demand mode and continuous mode
  may also be manually refreshed.

The result view shows:

- computation status and scientific trust as separate concepts;
- `Q` and integer qualification only when allowed by the resource;
- the resolved ordered `(u,v,n)` support frame and physical cut coordinate;
- a bounded table containing every profile sample, `coordinate_m`, and
  `integration_weight_m`;
- topology, boundary, edge-angle, valid-triangle, field, mesh, domain, snapshot,
  method, cache, and timestamp provenance;
- every warning in deterministic severity order;
- equations and symbol definitions rendered as accessible MathML or normal
  prose, never raw LaTeX text.

The Explorer child status is derived from the same resource snapshot and may be
`idle`, `loading`, `ready`, `under-resolved`, `stale`, `unsupported`, or
`error`. Here `idle`, `loading`, `stale`, and `error` are hook lifecycle states;
they must not be read from or written into the scientific payload status.
Enabling an extension must not hardcode `ready`. Activation is
session/workspace UI state owned by the kernel and is cleared or re-keyed when
the active session changes. It is not a module-global mutable singleton and is
not serialized into Python or `ProblemIR`.

The Inspector must not import Explorer internals or an analysis-plots module.
Explorer, Inspector, and optional analysis surfaces communicate through kernel
selection, resource hooks, and commands. The extension must not mutate viewport
quantity, layers, colorbar, camera, or render-loop state.

### 7.4 Inspector Quick Chart

The Inspector may host a Quick Chart through a shared neutral chart descriptor,
resource hook/cache, and renderer boundary. It must not import private
`analysis-plots` code, own a second server payload, or implement a separate
ECharts lifecycle. Hover stays renderer-local; point click publishes a small
semantic selection. Loading a field or snapshot in 3D requires an explicit,
cancellable command. With Quick Chart open, the mounted 3D viewport must retain
its camera, topology, field buffers, WebGL context, and idle-frame budget.

### 7.5 Dynamic Script Command Inspector (ADR 0091)

- Governing ADR: [`docs/adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md`](../../adr/0091-bidirectional-python-script-authoring-and-surgical-sync.md)
- Implementation status (2026-12-01): **target contract (planned in Plan D Tasks 3–4)**.

When the user works in the `Script` center tab (`script-editor`), cursor context drives the same single 8-slot `InspectorTemplate` through `script-cursor` selection kinds (`ScriptCursorSelectionRef`) without introducing separate Inspector chrome:

| Selection kind | Purpose & controls |
|---|---|
| `script.command` | Recognized DSL call or attribute assignment. Uses domain hue, `dsl_schema.v1`-generated `PropertyRow` controls, SI units, STIX symbols, Option-A editability notices, and `+ / × Optional parameters`. |
| `script.incomplete` | Error-tolerant `@lezer/python` recovery on half-typed calls; preserves already typed arguments and exposes a *Complete call template* action. |
| `script.constant` | Top-level constant/symbol definition (`MS_PY = 800e3`) with all usage locations and explicit Option-A choice (*Edit definition (N usages)* vs *Override locally*). |
| `script.cell` | `# %%` cell header title editor, list of commands inside the cell, and fold toggle. |
| `script.document` | Script overview, sync/disk policy status, and style-matched Quick-Insert cards (`study`, `fm`, or `def build()`). |

**Focus non-fighting & Option-A rules:**
- Cursor movement in `Script` updates `SelectionController` only while the editor has focus (clicks immediate; arrow keys ~30 ms debounce).
- Selecting an object in `3D Viewport` or `Model Explorer` highlights and scrolls the bound line range in `Script` **without** stealing focus or dispatching a reverse `script.command` selection loop.
- Expressions classified as `complex_expr`, `env_read`, `dict_lookup`, `loop_generated`, `unpacked_kwargs`, `branch_bound`, or `helper_indirected` are never silently overwritten; the Inspector displays the evaluated SI value, a line-jump button, and an explicit opt-in override action only.
- Paired undo (`AuthoringHistoryController`, bounded to 50 entries) records `{ scene_before, scene_after, script_before, script_after, source }` so undo restores both `replace_scene` and byte-exact `script_before`.

### 7.6 Analyze Instance & Analytical Model Inspectors (ADR 0096)

Every `AnalysisInstance` and `AnalyticalModelInstance` selected in `Analyze Tree` renders inside the shared 8-slot `InspectorTemplate` (while keeping `Model Builder` `Selection` mounted via `forceMount + hidden + inert`):

- **Shared `Target` section (`AnalysisTargetScopeSection`):** `Entire magnetic domain | Ferromagnet | Region | Spatial ROI | Custom selection` backed by `.zarr` `target_domains.json` / `fem_mesh.json`.
- **Auto-generated `Analytical Model` Inspector:** generated directly from the backend `AnalyticalModelManifest` (`Formulation`, composable `Physical effects` with live combination legality checks, SI parameters with `Import from Ferromagnet/Region`, and `Evaluate | Fit | Validate` modes).
- **Shared `Analytical Models` reference section:** automatically mounted on every `Analyze` module whose `acceptedReferenceQuantities` intersect library model outputs; supports `Link existing model`, `Create independent copy`, and `Pin current result`, display-only toggles (never marking the host analysis `Stale`), and explicit `Applicability Status` (`Compatible | Approximation | Outside validity range | Incompatible | Unknown`) separated from model `Validation Status`.
- **Explicit `Compute` footer:** editing parameters transitions the instance (and downstream computational dependents) to `Stale` without discarding the last computed plot; nothing computes implicitly on view clicks.

## 8. Tests

Required tests:

- selected node chooses expected inspector panel;
- editing creates draft without mutating resource snapshot;
- validation blocks invalid local value;
- commit dispatches one semantic transaction;
- failed commit keeps draft and displays server error;
- successful commit refreshes from resource revision.
- visualization panel edits update the same target registry observed by the View ribbon and viewport.
- new-object create flow keeps draft state isolated before commit, selects the committed object after refresh, and marks the object primitive-only or mesh-stale until mesh resources catch up.
- topological-charge activation is session-scoped and produces an Explorer child whose status follows the resource;
- topological-charge panel defaults to on-demand and sends the exact plane, support, profile, snapshot, stage, and method query;
- topological-charge panel renders every scientific computation/trust state and every resource lifecycle/error state, every warning, orientation, SI coordinates, full profile rows, and provenance;
- unsupported object, missing field, high-order FEM, stale provenance, transport error, and invalidated on-demand result remain visibly distinct;
- enabling or refreshing topological charge does not change visualization state or mount another viewport.


## Shared Inspector presentation and action contract (2026-10-13)

All semantic Explorer selections use `InspectorShell` for identity,
breadcrumbs, tabs, scrolling and the shared action footer. The selected node
kind determines its Inspector view; typed resource/carrier refs remain the
address for visualization and resource access. In particular, unassigned mesh
parent and part selections retain distinct Inspector routes with a `mesh-part`
ref. Coverage must exercise node -> selection -> panel resolution.

Use these presentation variants, sharing `InspectorGroup`, `FieldRow`,
`InspectorPropertyRow`, feedback and the central `--fm-*` tokens:

| View responsibility | Composition | Families |
|---|---|---|
| Display / physical overview | `InspectorOverviewFrame`: metrics, primary card, semantic sections | Visualization, Physics, Field Quantity |
| Authored draft | Validated fields in stable semantic groups | Geometry, Placement, Material, Regions, Mesh parameters, Texture, Constraints, Study and transport editors |
| Resource / scientific result | `ScientificInspectorTemplate` or typed read-only groups with status and provenance | Results, definitions/navigators, runtime resources, jobs and diagnostics |
| Project library | Start project/script/result composition | Start Inspectors |

These are variants of the same design system, not a requirement to copy
Visualization-specific metrics or Display controls into an authoring form.
Every actionable view must describe the selected target, readable units,
resource/draft state and the actions that actually apply to it. Raw JSON, when
needed, belongs to an explicitly labeled advanced/debug section.

Footer behavior is owned by the active panel's `InspectorEditSession`:

- `staged`: show Apply and Revert connected to the real commit and draft-reset
  callbacks. Apply requires dirty, valid, unlocked state and no pending commit;
  rejected writes keep the draft and an actionable error. Revert discards local
  edits to the last acknowledged baseline, not domain defaults.
- `liveViewport`: show Reset display and explain immediate application; do not
  show Apply. Reset restores the panel's display baseline.
- `immediate`: use the panel's named operation buttons; do not show global Apply
  or Revert that have no draft to operate on.
- `scriptBuffer` (ADR 0091, two-level script sync):
  - *Level 1 (Command Inspector -> Script Buffer):* excluded from
    `InspectorDirtySelectionGuard` so moving the cursor across script lines
    never opens an "unsaved changes" dialog. Each Inspector edit dispatches an
    atomic CodeMirror transaction (`userEvent: "inspector.patch"`, ~300 ms
    slider coalescing) unified into the editor's `Ctrl+Z` / `Ctrl+Y` stack.
    When `IN_SYNC`, editing a simple `literal` or `unit_scaled_literal` may
    execute the hybrid fast path (simultaneous `<2 ms` CST buffer patch, typed
    `SceneDocument` transaction, and `S2_applied` update for immediate 3D
    preview without Python `exec()`).
  - *Level 2 (Script Buffer -> SceneDocument):* registered as a single
    `scriptBuffer` entry in `PendingFormRegistry`. `Compute` while
    `BUFFER_AHEAD` shows a 2-button confirmation (*Apply Script & Compute*
    default vs *Compute last applied scene (ignore buffer)*), and
    session-destructive transitions (`New Problem`, `Open Project`,
    `Open Saved Results`, `ScriptProjectActivation`) require explicit
    confirmation instead of a silent `reset()`. `Ctrl+Enter` runs `Apply to
    Scene` identically from both the editor and the Inspector.
- no edit session: no global mutation buttons. The footer explains that this
  view has no staged edits. Read-only panels need no dummy session.

The footer identifies staged changes as **Draft**, viewport preferences as
**Live**, immediate actions as **Immediate**, and unapplied script buffer edits
as **Buffer**. A geometric draft may have a
viewport preview without changing the applied model; Apply still commits it.
Where a staged panel also exposes immediate display controls, group and label
those controls as Live and explain that the draft's Apply and Revert do not
operate on them. Do not offer automatic application for physics, mesh, material,
geometry or study drafts.

The footer must not advertise unsupported operations, including an always
disabled Isolate placeholder. Blocked staged actions expose their reason as
visible text, associated with the controls. Async actions must avoid duplicate
submits and report rejection without discarding the draft. Only one active
form owns the shared session; an overview must not override its nested editor.

Persistent Inspector controls keep their opacity during resource invalidation,
pending and ACK of the same target; these events never replay entry motion.
Motion is allowed where the user caused a change: disclosure to natural height,
entry of content for a newly selected target or tab, View Transitions between
targets, sliding indicators and overlay animations, all within the motion rules
of `09-css-design-system.md` §6. Same-target refreshes preserve root identity,
focus, scroll and drafts. Browser regression uses the
production shell and controls, verifies Object/Airbox where applicable, and
separates controlled fixtures from backend/runtime qualification.
