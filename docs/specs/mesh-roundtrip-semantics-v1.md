# Mesh Round-Trip Semantics v1

Status: canonical  
Updated: 2026-12-19

## 1. Vocabulary

This spec freezes the three mesh levels used across Python authoring, canonical `ProblemIR`,
planner/runner, API resources, and UI mesh workspace.

The three levels are:

1. `universe_mesh_config` (authoring intent for outer domain / air policy),
2. `per_object_mesh_config` (authoring intent per object),
3. `solver_mesh` (derived shared-domain realization used by solver execution).

## 2. Canonical Rule: Render vs Physics

UI render controls (`visibility`, `isolate`, `preview scope`, clip-only display filters)
must never mutate solver-domain semantics.

Render controls can affect what is displayed in viewport only; they are not allowed to:

- change FEM domain membership,
- change shared-domain mesh assembly,
- change solver-mesh provenance identity.

## 3. Canonical Representation

### 3.1 Authoring level

- `universe_mesh_config` is the source of truth for universe/airbox policy.
- `per_object_mesh_config` is the source of truth for object-level mesh overrides.

Manual outer-domain policy must contain finite positive size; optional center retains the existing origin convention. Accepted `study.universe_mesh` takes precedence over a retained `scene.universe` projection. An authored body outside manual bounds blocks mesh build and solver run until bounds or placement are corrected; authoring edits remain allowed. Automatic policy may remain geometry-dependent before the first object. It does not require an executing engine. See [ADR 0053](../adr/0053-authoring-method-and-first-run-domain.md) for model method versus run resolution and readiness ownership.

#### Explicit object policy

The scene, canonical Python and ProblemIR retain controls explicitly set in a
custom object policy, including values equal to the generator defaults. An
inherited policy may still contain object-owned size rules or a build request.
The background settings in that policy are resolved from the study defaults.

Mesh reuse requires matching geometry and mesh-producing settings. The
compatibility check can disregard a redundant numeric control when the
object already had a custom policy,
automatic sizing is inactive and no mesh policy supplies a different value.
Qualified swept-prism builds accept redundant object defaults. Controls that
would alter the qualified recipe are rejected before mesh generation.

#### Object-owned size rules

The canonical Python writer emits `study.objects.mesh.by_id(object_id).local_rule(...)`
or its equivalent on the object handle. The corresponding record in
`runtime_metadata.mesh_workflow.per_geometry[].size_fields[]` has
`kind="LocalRule"`. Its `params` contain `id`, `name`, `enabled`, `frame`,
`target`, `hmax` and `transition`. All coordinates and lengths use metres.
`exclude` lists hit IDs and `overrides` maps included hits to positive sizes.
`origin` records an element from one mesh generation. `field_origin` records
a static magnetization angle and its field revision. These origins are
mutually exclusive. Legacy size fields retain their type, parameters and order.

A `woodpile` geometry stores counts `layers` and `rods_per_layer`, axial
`length`, transverse `radius` and `half_height`, `pitch`, `axis_spacing`,
`shell_thickness`, `stagger` and `mode`. A crossed pair uses a zero-based
ID such as `L0:R1/L1:R1` and a pinned `gap`, `tangent` or `overlap` state.
For a hollow stack the selector also pins `inner_state` to the state of
the two offset cores. Solids omit this key. An inner tangency is singular
even if the outer surfaces overlap. The signed spacing sweep reports
both states and requires renewed binding after either changes.
Losing an index, a referenced object or region, or changing the state blocks
application until the selector is rebound or disabled. Imported surfaces
have no parametric instance history.

The realized report belongs to one generation. Each hit has its own status,
resolved spatial target and measurement availability. Compare geometry,
owner and target support before comparing size distributions. A changed
generation alone proves neither local refinement nor solver convergence.
See [ADR 0027](../adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md)
and [geometry-only builds](../adr/0074-geometry-only-mesh-build.md).

#### CAD entity selection

An object-owned `LocalRule` with `target.kind="cad"` uses the resolved
geometry of the entire scene. The rule owner provides persistence and
the reference for object-scoped selection. A visibility change has no
effect. The query stores the following values in Python, ProblemIR and
the editable project.

| Key | Meaning |
|---|---|
| `level` | `domain`, `boundary`, `edge` or `vertex` in the post-Boolean CAD topology. |
| `mode` | `manual` starts empty, `all` covers the scene, `object` uses the rule owner, `material` uses identified material boundaries. Edge additionally supports `intersection` and `sharp`. |
| `include`, `exclude` | Distinct, disjoint stable IDs at the selected level, added and subtracted respectively. An active selection must resolve to a nonempty set. |
| `angle_deg` | Sharp-edge threshold between zero and 180 degrees. |
| `hmin`, `thickness` | Positive lengths in metres. The minimum cannot exceed the parent rule's `hmax`. |
| `growth` | Finite factor above one. The effective transition extends when necessary to bound the slope of the size field. |
| `scope` | `material`, `air` or `both`. A material domain excludes the air-only case. A one-sided rule retains one conforming surface mesh. |

Reevaluate predicates and resolve each explicit ID against the new CAD
model after every geometry edit. Never fall back to all curves on an
empty, missing or ambiguous reference. The legacy `edge` target with
two points is a spatial segment. Its meaning stays unchanged.

Preview reads the session's revision-bound `meshing/cad-entities.bin`.
The FMCE v1 payload begins with four ASCII magic bytes and a little-endian
uint32 UTF-8 header length. The header records the version, revision and
entities. Each entry supplies an ID, owning object IDs, level, angle or
null, intersection, material, seam and ambiguity flags, offset and count.
Offsets and counts refer to XYZ points in the remaining little-endian
float64 data, in metres. Curves use consecutive points. Surfaces and
domains use triples of points per triangle. Vertices use individual points.
Tessellation is for inspection and picking only. The generator resolves
the same selection against live CAD entities. Applying a choice requires
the corresponding scene revision and policy revision.

### 3.2 Derived solver level

- `solver_mesh` is a derived artifact/reference, not a replacement for authoring intent.
- `solver_mesh` must expose identity/provenance fields (`mesh_name`, `mesh_id`,
  `generation_id`, `domain_mesh_mode`) and diagnostics/build summary linkage.
- Canonical v2 cell and facet records carry immutable `global_ordinal` identities.
  Filtering, grouping, packing, slicing, serialization, and artifact selection preserve those
  identities. Combining multiple independently authored meshes creates a new canonical mesh
  namespace, so merge assigns a new unique sequential ordinal set instead of retaining colliding
  source ordinals; the merged mesh identity and fingerprint therefore describe a new realization.

## 4. Resource-First API Projection

The v1 live endpoint no longer exists. Mesh semantics are projected through the
session-scoped v2 meshing resources under `/v2/sessions/current/meshing/...`:

- `universe_config`,
- `shared_domain_config`,
- `object_configs[]`,
- `solver_mesh`,
- `mesh_build_diagnostics`,
- `render_only_controls_do_not_change_solver_domain`.

These resources remain thin and revisioned; heavy geometry stays on binary topology lanes.

### Stage continuation and modal handoff

An implicit Study transition may reuse a field only when the source and target
carry the same canonical discretization identity. For FEM this means the full
`sha256:` topology fingerprint, including node ordering, typed connectivity,
markers, boundary facets and periodic pairs. For FDM it additionally means the
same origin, cell counts, cell size, active mask, region mask and grid
certificate fingerprint. Equal vector length or equal node count is not an
identity proof.

The normal `relax -> dynamics/eigen/frequency-response` path is fail-closed:

- an unsupported transition is rejected before planning or state mutation;
- FDM-to-FEM is rejected unless a dedicated, explicit backend-transfer stage is
  selected;
- FEM-to-FEM with changed topology is rejected rather than interpolated;
- FDM-to-FDM direct reuse is legal only for an identical structured grid;
- adaptive remeshing of `SharedDomainMeshWithAir` is rejected until an
  airbox-preserving remesher and transfer certificate exist.

An explicit remesh or backend-transfer operation may produce a new realization,
but it must publish source and target identities plus transfer provenance. It
must never be represented as ordinary continuation.

Stage history publishes `mesh_generation_id`, `mesh_topology_fingerprint` and,
when owned by the stage, `mesh_revision`. A missing legacy value means
`unknown`; it must not be synthesized from a mesh name or element counts.

## 5. Round-Trip Contract

Round-trip is valid only if:

1. authoring `universe/per-object` intent survives export/import without semantic loss,
2. solver mesh remains inspectable as derived execution artifact,
3. UI mesh workspace shows config-level and solver-level data as distinct concepts,
4. render-only controls do not alter solver-domain provenance or mesh identity.

## 6. Persistence and interchange

Native reuse and external interchange are separate contracts:

- `.fullmag-mesh` is the lossless native artifact used by
  `study.mesh.save()`, `study.mesh.load()`, and `study.mesh.save_or_load()`;
- COMSOL Multiphysics text v4 `.mphtxt` plus an adjacent `.fullmag.json`
  sidecar is the direct COMSOL interchange representation;
- Gmsh 4.1 `.msh` plus `<mesh>.msh.fullmag.json` remains the general mesh-tool
  interchange representation.

Native loading requires equality of the canonical mesh-authoring fingerprint
and validates the topology fingerprint, member digests, semantic marker maps,
mesh parts, periodic data, and available certificates. External import creates
a new solver-mesh identity because node, element, and Physical Group numbering
may change in COMSOL or another tool. A returned COMSOL mesh without a matching
sidecar requires explicit semantic maps and external geometric-entity maps. In
all cases the accepted topology enters
the existing `fem_domain_mesh_asset`; neither representation replaces universe
or per-object authoring intent.


(mesh-object-id-recipe)=
## Per-object recipe by immutable ID

Zaimplementowane rozszerzenie publiczne: `study.objects.mesh.by_id(object_id)`
zwraca istniejący GeometryMeshHandle zarówno dla magnetic, jak auxiliary
geometry. Lookup używa exact immutable ID, odmawia unknown/ambiguous ID i
handle z innego study. Dotychczasowy raw geometry return pozostaje bez zmian.
Canonical recipe pozostaje `mesh_workflow.per_geometry`, bez nowego IR dialect.
Scene object_mesh/mesh_override → builder geometry.mesh → canonical Python
by_id(exact_id) → ten sam per_geometry intent. Eksport nie może pominąć recipe
nonmagnetic geometry ani inferować physics z nazwy. Independent sampling
recipe zachowuje actual XYZ/connectivity podczas refinements source.
Owner: note0105 DOC-ANCHOR:fem-object-mesh-by-id; runtime/science qualification
nie wynika z authoring lookup ani Gmsh proof.

Dowód E2/E4: publiczne auxiliary ID lookup, recipe, Python i Scene export/reimport
mają interpretowane regresje w `packages/fullmag-py/tests/test_auxiliary_geometry_mesh.py`.
Bitowa stabilność stałego sampling przy source min=max 0.15/0.10/0.075 um dotyczy
Gmsh 4.15.2 z `FULLMAG_GMSH_THREADS=1`; domyślne wielowątkowe ordering/coords
nie są kwalifikowane. To dowód authoring/meshing, bez rozwiązania V/J/H.

## Zachowanie klucza geometrii

geometry_name jest opcjonalnym jawnym kluczem istniejącego zasobu w builderze,
scenie i Python DSL. Etykieta name i object_id są oddzielne. Brak nowego pola
zachowuje legacy fallback; nowy eksport utrwala rzeczywisty klucz. Klucze są
unikalne globalnie, także pomiędzy rolami. Pełne drzewo Translate/CSG wraz z
nazwami i offsetami pozostaje bezstratne. Kontrakt parametrów i ograniczenia:
nota 0105, DOC-ANCHOR:fem-geometry-asset-identity. Samo zachowanie kluczy nie
kwalifikuje solvera, siatki lub reprodukcji publikacji.
