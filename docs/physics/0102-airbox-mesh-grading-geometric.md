# Airbox mesh grading

- Status: geometric/legacy field generation implemented; scoped exact-layer candidate implemented; full 0105 production and managed-runtime evidence **NOT VERIFIED**
- Last updated: 2026-12-29
- Governing ADR: `docs/adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md`

(airbox-grading-problem-statement)=
## 1. Problem statement

Poisson-airbox FEM needs a conforming fine magnetic-air interface and a coarser
far field. Airbox policy controls only air-eligible zones; it cannot coarsen an
object/interface target selected by canonical
`Max(Min(upper), Max(lower))` composition.

(airbox-grading-governing-equations)=
## 2. Governing equations

In a source-free air region the scalar magnetostatic potential satisfies

```{math}
:label: eq-airbox-laplace

\nabla^2\phi=0.
```

For a localized source, the exterior multipole expansion has the asymptotic
orders

```{math}
:label: eq-airbox-multipole-decay

|\phi_\ell(r)|=O(r^{-(\ell+1)}),
\qquad
|\nabla\phi_\ell(r)|=O(r^{-(\ell+2)}),
\qquad r\to\infty,
```

where the dipole term ($\ell=1$) is commonly the leading nonzero far-field
contribution for a finite magnet. This decay motivates allocating smaller
elements near the magnetic interface and larger elements farther away. It
does not by itself prove an element-count reduction or a solution-error bound;
those are scenario- and discretization-dependent and require the 0105 measured
quality, convergence, and observable gates.

For distance $d$ over resolved span $[d_0,d_1]$:

```{math}
:label: eq-airbox-normalized-distance

s(d)=\operatorname{clamp}\!\left(\frac{d-d_0}{d_1-d_0},0,1\right).
```

The implemented normalized geometric profile is

```{math}
:label: eq-airbox-geometric-profile

\psi(s,g)=
\begin{cases}
s,&g\le1,\\
\dfrac{\log(1+(g-1)s)}{\log g},&g>1,
\end{cases}
\qquad
h(d)=h_\min\exp\!\left[\log\!\left(\frac{h_\max}{h_\min}\right)\psi(s,g)\right].
```

Thus $h(d_0)=h_\min$ and $h(d_1)=h_\max$. For explicit rectangular airboxes,
the envelope uses independent normalized side clearances and their maximum;
corner plumes additionally use diagonal clearance. Linear grading remains a
legacy explicit option, not the default scientific recommendation.

(airbox-grading-symbols-and-si-units)=
## 3. Symbols and SI units

| LaTeX token | Meaning | SI unit |
|---|---|---|
| $\phi$ | scalar magnetostatic potential in air | $\mathrm A$ |
| $r$ | radial distance in the exterior asymptotic model | $\mathrm m$ |
| $\ell$ | multipole order | $1$ |
| $O(\cdot)$ | asymptotic order | stated by its argument |
| $d$ | distance from the owning magnetic feature | $\mathrm m$ |
| $d_0$ | hold/start distance | $\mathrm m$ |
| $d_1$ | resolved outer transition distance | $\mathrm m$ |
| $s(d)$ | clamped normalized distance | $1$ |
| $g$ | geometric ramp-shape/growth parameter | $1$ |
| $\psi(s,g)$ | normalized geometric interpolation | $1$ |
| $h(d)$ | airbox target size at distance $d$ | $\mathrm m$ |
| $h_\min$ | eligible near-feature air target | $\mathrm m$ |
| $h_\max$ | far-air maximum target | $\mathrm m$ |
| $R$ | exact radius of the circular hole in a ring geometry | $\mathrm m$ |
| $i$ | index of a consecutive polygon edge, wrapping after the final vertex | $1$ |
| $\pi$ | ratio of a circle's circumference to its diameter | $1$ |
| $\sin$ | sine function applied to an angle in radians | $1$ |
| $\sum_i$ | sum over all consecutive polygon edges | $1$ |
| $\Delta\theta_i$ | positive angular gap between consecutive polygon vertices on the hole wall | $\mathrm{rad}$ |
| $\Delta\theta_\max$ | largest angular gap on the polygonal hole wall | $\mathrm{rad}$ |
| $A_\mathrm{poly}$ | cross-sectional area of the polygonal hole used by the straight-sided mesh | $\mathrm{m^2}$ |
| $\Delta A$ | circular-hole area minus polygonal-hole area | $\mathrm{m^2}$ |
| $t$ | axial thickness of the ring body | $\mathrm m$ |
| $V_\mathrm{tet}$ | volume represented by the straight-sided tetrahedra in the ring body | $\mathrm{m^3}$ |
| $V_\mathrm{CAD}$ | exact box-minus-cylinder volume of the ring body | $\mathrm{m^3}$ |

(airbox-grading-assumptions-and-validity)=
## 4. Assumptions and validity

- Surface, edge and corner air plumes are independent zones with independent
  spans; no implicit reuse is hidden after public lowering.
- `"airbox_boundary"` requires explicit/effective rectangular bounds and fails
  when those bounds cannot be resolved.
- Flat faces do not receive curvature refinement solely because curvature is
  enabled; curvature contributes an independent upper source only where a
  positive radius is sampled.
- The current spherical envelope has its own radial expression; production
  status still requires the same distance-band evidence.
- The Laplace and multipole equations apply to the source-free exterior model;
  material interfaces supply boundary data and the bounded airbox plus Robin
  truncation approximate the infinite exterior.
- The air policy never coarsens a magnetic body. When $h_\max^\mathrm{air}$
  exceeds the study body target $h_\max$, the shared background size is
  $\max(h_\max, h_\max^\mathrm{air})$, so every body without its own
  per-object recipe or body field receives a volume clamp at $h_\max$.
  Without that clamp, a body was meshed at the air size while the build
  report still listed $h_\max$ as its target.
- The decay order is physical motivation only. Mesh error also depends on
  polynomial order, element shape, boundary truncation, coefficients and the
  target observable; no universal $\varepsilon(h)$ law is asserted here.

(airbox-grading-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation / error | Meaning | Backend support | ProblemIR destination | Source |
|---|---|---|---|---|---|---|---|---|
| `study.universe.mesh.maximum_element_size` | `float \| None` | `None` | $\mathrm m$ | finite $>0$; malformed value gives `ValueError` | far-air upper target | FEM CPU/GPU | `runtime_metadata.mesh_workflow.airbox.maximum_element_size` | `packages/fullmag-py/src/fullmag/world.py::StudyUniverseHandle.mesh` |
| `study.universe.mesh.minimum_element_size` | `float \| None` | `None` | $\mathrm m$ | finite $>0$ and $\le$ maximum; conflict gives `ValueError` | near-air lower policy, never magnetic clamp | FEM CPU/GPU | `runtime_metadata.mesh_workflow.airbox.minimum_element_size` | `packages/fullmag-py/src/fullmag/world.py::StudyUniverseHandle.mesh` |
| `study.universe.mesh.maximum_element_growth_rate` | `float \| None` | `None` | $1$ | finite $0<g\le2.5$; otherwise `ValueError` | requested air growth/ramp shape | FEM CPU/GPU | `runtime_metadata.mesh_workflow.airbox.maximum_element_growth_rate` | `packages/fullmag-py/src/fullmag/world.py::StudyUniverseHandle.mesh` |
| `study.universe.mesh.grading` | `"auto" \| "geometric" \| "linear" \| None` | `None` | $1$ | other token gives `ValueError` | grading algorithm intent | FEM CPU/GPU | `runtime_metadata.mesh_workflow.airbox.grading` | `packages/fullmag-py/src/fullmag/world.py::StudyUniverseHandle.mesh` |

Compatibility aliases `hmax`, `hmin`, and `growth_rate` are accepted by the
current reader, but canonical exporters emit the long names.

```python
# %% Configure one conforming airbox grading policy.
import fullmag as fm

fm.reset()
study = fm.study("airbox-grading")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(300e-9, 220e-9, 180e-9))
study.universe.mesh(
    maximum_element_size=40e-9,
    minimum_element_size=2e-9,
    maximum_element_growth_rate=1.3,
    grading="geometric",
)
body = study.geometry(fm.Box(size=(80e-9, 40e-9, 4e-9)), name="film")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(maximum_element_size=4e-9, transition_distance="airbox_boundary")
study.exchange()
study.demag(realization="poisson_robin")
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
```

(airbox-grading-problem-ir)=
## 6. ProblemIR

Requested token/value stays in `runtime_metadata.mesh_workflow`. Resolved
numeric spans, Gmsh field descriptors, side/corner coverage and statuses belong
to the build report. The mesh asset is derived evidence, not authoring truth.

Typowany model V04 przechodzi wyłącznie w jednym atomic writer cutover z ADR
0024/0027; dual-write V03/V04 jest zabroniony.

(airbox-grading-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

Python/UI preserve requested intent; resolved execution records grading mode,
numeric spans and selected fields. Validation errors reject non-positive,
non-finite, reversed bounds and invalid tokens. Unsupported combinations fail
before meshing. A skipped plume is `degraded` with reason, never silently
equivalent. Empty near/mid/far/corner sampling bands fail the 0105 production
gate.

For an object in `mesh_workflow.per_geometry`, the target report and
the sizing fields read the same value in metres. The compatibility
adapter checks `bulk_hmax`, `hmax` and `maximum_element_size` in that
order. A missing, null or blank key leaves the next alias available.
An explicit legacy zero disables that override and the inherited target
applies. This rule does not permit zero as a public Python size. A typed
per-object recipe retains precedence.

(airbox-grading-discrete-realization)=
## 8. Discrete realization

| Solver | Device | Status |
|---|---|---|
| FDM | CPU | not applicable: FDM uses regular-grid padding |
| FDM | GPU | not applicable: FDM uses regular-grid padding |
| FEM | CPU | GEO/OCC geometric and linear fields implemented; full solver-quality gate pending |
| FEM | GPU | consumes the same realized mesh; device qualification remains separate |

Surface, edge, corner, transition-air and far-air zones enter the canonical
upper/lower composition independently. Growth is verified on face-adjacent
final cells, not inferred from the MathEval expression.

### Straight-sided boundary of an exact-layer ring

A linear tetrahedral mesh represents a cylindrical hole with a polygonal wall.
For the uniform ring prism used by the exact-layer regression, the chordal
volume bound below applies only if the test first verifies that every hole-wall
vertex lies on radius $R$ within a coordinate-roundoff tolerance scaled by the
largest model coordinate. All exact layer planes must have the same ordered
angular vertex set, with no hole-wall vertices between those planes; the end
caps and outer box must also be flat and unchanged. Those checks make the
represented hole an inscribed polygonal prism rather than an assumption inferred from one
cross-section. For polygon gaps $0<\Delta\theta_i\le\pi$ with
$\sum_i\Delta\theta_i=2\pi$:

```{math}
:label: eq-ring-polygon-hole-area

A_\mathrm{poly}=\frac{R^2}{2}\sum_i\sin(\Delta\theta_i),
\qquad
\Delta A=\pi R^2-A_\mathrm{poly}
=\frac{R^2}{2}\sum_i\left(\Delta\theta_i-\sin(\Delta\theta_i)\right),
\qquad
0\le\Delta A\le\frac{\pi R^2}{6}(\Delta\theta_\max)^2.
```

For each edge, $0\le\Delta\theta_i-\sin(\Delta\theta_i)\le(\Delta\theta_i)^3/6$.
Summing these bounds and using
$\sum_i\Delta\theta_i^3\le(\Delta\theta_\max)^2\sum_i\Delta\theta_i$
gives the stated area bound.
Because the outer box is exact, the mesh body's volume excess is exactly the
missing cylindrical-hole volume for this verified prism case:

```{math}
:label: eq-ring-polygon-hole-volume-bound

V_\mathrm{tet}-V_\mathrm{CAD}=t\,\Delta A,
\qquad
0\le V_\mathrm{tet}-V_\mathrm{CAD}
\le\frac{\pi tR^2}{6}(\Delta\theta_\max)^2.
```

This bounds only the geometric volume difference from straight-sided boundary
facets; it is not a solver-error or physics-accuracy bound. If the common
cross-section and cap conditions are not proven, this prism equation must not
be used to explain a volume difference; a conservative facet-based bound or an
explicit failed applicability check is required instead. The regression derives
the complete body boundary from faces with one incident body tetrahedron,
requires a closed two-facet incidence at every shell edge, and classifies each
face exactly once as a flat cap, an outer side, or the cylindrical hole wall.
For both caps and all four outer sides, planar triangle incidence, boundary
edges, and covered area are checked before the chordal volume bound is used.

(airbox-grading-implementation-mapping)=
## 9. Implementation mapping

`StudyUniverseHandle.mesh` owns public validation;
`_geometric_size_profile_expression` owns the scalar profile;
`_add_airbox_grading_field` applies it; and
`_resolve_airbox_boundary_transition_span` resolves object-to-boundary spans.
`_study_default_body_clamp_fields` keeps bodies without a per-object recipe
at the study target on the conformal and single-geometry OCC routes.

For a generated OCC or component-aware STL air domain, an omitted air
minimum starts the grading profile at the target size of each adjacent
body. Use the study target for a body without an override. A smaller
interface target still applies. Limit the start size to the outer air
target. An explicit air minimum retains its previous effect. Automatic
sizing and swept layers keep their own rules. A derived grading size
must not become a lower bound for curvature or narrow-gap refinement.
Keep the omitted value in the authored model.

For a uniform body without extra refinements, compare the nodes and cells
with an explicit air minimum equal to the body target. Vary only the growth
rate between pairs. Reject cache entries and geometry mesh bindings
that use the old implicit grading rule. Keep explicit air minima reusable.

(airbox-grading-validation)=
## 10. Validation

For an owner check, use two spheres of radius 50 nm at x = ±60 nm.
Set the air target to 30 nm and the study target to 18 nm. Assign 6 nm
and 18 nm to the two spheres, then swap their assignments. In both runs,
require the reported sizes to match the owners. For each sphere, multiply
the mean tetrahedron volume by 6√2 and take the cube root to obtain the
equivalent edge length of a regular tetrahedron. On the finer sphere this
length must be below 9 nm and below 75% of the other sphere's length.
The factor 1.5 allows unstructured element shapes. The ratio checks
locality independently of the global cell count. These diagnostic limits
apply only to this fixture.

Every final air cell is assigned to surface/edge/corner and near/mid/far bands
defined in note 0105. Required bands are nonempty; p50/p95 sizes grow
monotonically within $5\%$; far p95 is within $25\%$ of $h_\max$; interface
p95 obeys the finer object target; Jacobian and quality gates pass. These are
production criteria, not claims about the current partial report.

(airbox-grading-limitations)=
## 11. Limitations

- Current reports do not yet publish the complete canonical band/growth gate.
- Linear grading remains compatibility behavior and is not removed here.
- FMMQ v1 cannot carry mixed topology quality evidence.
- Before the magnetic-interval correction (integration baseline
  `c106fd3e3ad6f851d2bb81b0a06867a8d2165dea`), the scoped route created exact
  CAD partitions using geometry-only GEO extrusion, without `numElements`,
  `heights` or `recombine`, then generated one conforming 3D mesh after
  magnetic-owner and air-volume sizing fields were installed. The fields, rather than a copied
  source-face triangulation or cap projection, determine the in-plane density
  in each owner volume. Exact magnetic z planes and periodic surface pairings
  remain separate geometry/topology obligations. The GHA regressions must
  still establish exact planes, scoped body and air density in a common region,
  positive cells, shared-face incidence at body layer seams, mapped periodic
  node translations, and actual near-to-far air coarsening before this route
  is runtime-qualified.
- On the 2026-10-14 integration baseline, the four public Box/DE fixtures
  requesting $L=6$ magnetic layers were rejected because the realized magnetic
  nodes contained seven to nine intervals. These are interior magnetic planes,
  not additional airbox boundaries. CAD partitions alone therefore do not yet
  prove the ADR-0027 $L+1$ node-plane contract. The existing guard must remain
  fail closed; neither the requested layer count nor the guard tolerance is
  relaxed to accept this output.
- A diagnostic candidate may set `numElements=[1]` and `heights=[1.0]` for
  each scoped GEO interval, without restoring the old copied-cap field stack
  or enabling recombination. Gmsh documents these arguments as controlling
  elements and normalized layer heights in mesh extrusion (see its
  [extrusion API](https://gmsh.info/doc/texinfo/gmsh.html#index-gmsh_002fmodel_002fgeo_002fextrude)).
  This is an experimental candidate, not the implemented production route.
  It is admissible only if the same realization satisfies exact planes,
  owner-floor and body/air size separation, positive tet4, seam incidence,
  periodic translations and actual near-to-far air growth. Passing the count
  alone cannot justify copying one in-plane mesh through all air levels or
  losing independent owner-volume fields. An isolated diagnostic executes the
  candidate in memory; it does not change requested Python/ProblemIR intent,
  published capability status or numerical solver qualification.
- A second diagnostic candidate confines that mesh constraint to intervals
  whose midpoint lies inside the magnetic thickness. Exterior air intervals
  remain geometry-only so that their 3D size fields retain freedom to coarsen.
  For a ring, the grouped extrusion also constrains the complementary hole
  within those thickness intervals; this consequence must be measured, not
  treated as equivalent to unrestricted air meshing. Both candidates use the
  same authored $L$, original size fields and unchanged acceptance guards.
- A further diagnostic candidate (`magnetic_prism_partitions`) adds
  `recombine=True` only to the constrained magnetic-thickness intervals.
  Exterior air intervals remain geometry-only and all owner/air size fields
  remain unchanged. The existing `subdivide_layered_prisms` converter replaces
  prism6 and quad4 cells with tet4 and tri3 without adding nodes, using shared
  coordinate ordering to choose matching diagonals on periodic copies. This
  tests whether local tetrahedral extrusion splitting caused the failed face
  bijection; it is not a production correction or a proven diagnosis. The
  grouped ring-hole constraint and every exact-plane, density, positivity,
  seam and periodic acceptance gate still apply.
- The diagnostic stages below record the successive candidates before the
  body-first regression result. Their failures and pending steps describe
  those historical source variants, not a qualification of the current source.
- The initial prism candidate constrained scoped magnetic-thickness intervals
  to one recombined prism layer per CAD partition, then uses the existing
  coordinate-ordered, node-preserving tetrahedral converter. Exterior air
  intervals retain geometry-only extrusion and independent size fields; the
  unscoped route retains its premeshed extrusion settings. The later body-first
  ordering also applies to its CAD construction. Requested Python/ProblemIR layer
  counts, guards and tolerances are unchanged. For a ring, its hole shares the
  constraint inside magnetic-thickness intervals. The two isolated candidate
  regressions passed on Gmsh 4.15.2 before this correction was introduced;
  production Box/DE and owner-field regressions must still be executed on the
  corrected source. This implementation is not solver or device qualification.
- The working-source prism candidate passes the scoped-ring and implicit-cap
  regressions, but does not satisfy all production gates. With a fixed ring
  owner target of $20\,\mathrm{nm}$, changing the far-air target from
  $30$ to $50\,\mathrm{nm}$ changes seven magnetic XY nodes. The target
  report stays constant, so it does not prove invariant interface topology.
  The public Box series also reports extra air-only Z levels; its equality
  against every CAD boundary must be reconciled with the magnetic-only exact
  layer contract before changing assertions. Guards and tolerances remain
  unchanged. This candidate is unqualified and is not a completed correction.
- A bounded diagnostic will separate two hypotheses without editing production
  sources: (a) freeze the $30\,\mathrm{nm}$ air CAD level schedule while
  retaining the $50\,\mathrm{nm}$ size fields, and (b) retain the
  $50\,\mathrm{nm}$ level schedule while freezing downstream air and
  exterior upper-envelope values to their $30\,\mathrm{nm}$ controls.
  Both keep the magnetic layer count, owner target, outer domain and acceptance
  guards unchanged. These are experimental controls, not public authoring
  semantics; record source variants, level/tag counts, interface triangles
  and magnetic XY nodes before conversion. Neither experiment nor source
  inspection can establish FEM CPU/GPU solver qualification.
- The first isolation run collected all four observations on Gmsh 4.15.2.
  Reference $30\,\mathrm{nm}$ and baseline $50\,\mathrm{nm}$ had
  different magnetic XY sets. Both frozen controls produced the same third
  XY set, which matched neither reference. Consequently neither the level
  schedule nor the field values alone explain the observed result. Repeat
  both unchanged baselines after the controls in the same child process to
  test identical-input repeatability before attributing the effect to either
  factor. Record the actually executed function origin separately from any
  prepared source snapshot. This is a diagnostic requirement, not permission
  to relax XY equality, seed only a global cap or declare qualification.
- Before changing the generator, the next owner/air diagnostic keeps the
  magnetic mesh as the object of qualification, not merely an effective-target
  report. A proposed staged construction first meshes magnetic volumes using
  their owner and finite three-dimensional local fields, before enabling air
  grading. It then preserves the completed magnetic mesh while meshing the
  remaining air volumes. Gmsh documents `Mesh.MeshOnlyEmpty` for keeping
  already meshed entities, and `Mesh.MeshOnlyVisible` for selecting a subset;
  the latter is explicitly experimental in the official manual. Accordingly
  these controls are diagnostic candidates only, not a qualified production
  route. Prism-to-tetrahedron conversion timing, shared triangular interfaces,
  periodic correspondence, local ROI density and exact magnetic layers must
  all pass before adopting such a route. Premeshing one face with a global cap
  is not an equivalent substitute for finite three-dimensional local fields.
- A staged diagnostic on Gmsh 4.15.2 produced 96 magnetic prisms and converted
  them to 288 tetrahedra before air meshing. With all entities visible in
  phase two, Gmsh recreated 96 magnetic prisms despite `Mesh.MeshOnlyEmpty`.
  The next control excludes completed magnetic volumes from phase-two visible
  entities while keeping shared surfaces visible. Preserve the converted
  magnetic count and coordinates before converting any newly produced air
  prisms with the existing coordinate-based converter. Do not accept a
  regenerated magnetic prism mesh merely because a later conversion restores
  its element count; that would not prove preservation of the completed mesh.
- Excluding magnetic volume visibility in phase two also recreated the prisms.
  A further diagnostic may remove the consumed meshing constraints only from
  the completed magnetic **volume entities** with `model.mesh.removeConstraints`.
  Do not remove constraints globally or from shared/periodic surfaces. The
  purpose is to prevent replay of the magnetic extrusion after its mesh was
  validated and converted, not to relax exact-layer or periodic acceptance
  checks. Preserve the before/after node set and converted tetrahedra, and
  reject changed counts, topology or periodic correspondence.
- Subsequent staged observations changed magnetic XY even before the air
  phase, and again during air meshing. Visibility and volume-only constraint
  removal therefore do not establish isolation. A separate construction
  diagnostic builds the magnetic CAD intervals first from the magnetic lower
  cap, then extends air upward from its upper cap and downward from its lower
  cap. Preserve the exact same SI levels and reorder volume bookkeeping back
  into increasing-z interval order before assigning physical groups. This
  tests the source-entity dependency chain without removing local fields or
  changing authored air/owner targets. Stable construction is not accepted
  as a fix until owner XY, PBC, local finite ROI density, positive cells and
  full Box partition gates pass. The earlier staged route remains rejected.
- The body-first CAD diagnostic produced identical magnetic XY digests for
  authored air targets of $30$ and $50\,\mathrm{nm}$, with magnetic volume
  tags `[1, 3, 5]` in both cases. This supports applying the same construction
  ordering as a working-source candidate, while retaining owner, local-field,
  periodic and exact-layer guards unchanged. Production acceptance still
  requires the full Box, owner-field and scoped-ring regressions; these two
  observations alone do not qualify the generator or FEM solver lanes.
- After applying that exact body-first construction to the production
  function, managed interpreted regressions passed: full Box **45/45**
  (`409ccebf9ac340ec94f4b45b24bdf813`), owner-fields **2/2**
  (`e83f417a5e9a46fcb4eb4eeff955f2d9`) and scoped-ring **2/2**
  (`6ad52b15f503403daa8cc3e478e7263d`). Each receipt records stable sources
  and a waited child with exit 0, without timeout or skipped selected tests.
  These are meshing regression results; full Python CI, FEM solver/device
  execution and scientific/release qualification remain separate gates.
- Before changing the generator, the next owner/air diagnostic keeps the
  authored $50\,\mathrm{nm}$ air
  target and its CAD level schedule unchanged, and separates two controls:
  only the air grading field uses $30\,\mathrm{nm}$; or only owner `VOut`
  and the global air ceiling use $30\,\mathrm{nm}$. Compare both with the
  unchanged $50\,\mathrm{nm}$ baseline and the existing all-fields control.
  This experiment preserves owner $h_\max=20\,\mathrm{nm}$, local field
  scope, exact magnetic layers, periodic topology and all production guards.
  It does not authorize replacing local fields with one global cap or
  relaxing owner XY equality. Unchanged in-memory baseline clones were
  separately observed to reproduce the original baseline XY sets.
- The current scoped exact-layer candidate first creates exact CAD layer
  partitions. For intervals whose midpoint lies in the magnetic owner,
  `_generate_coincident_ring_airbox_mesh` calls GEO extrusion with
  `numElements=[1]`, `heights=[1.0]` and `recombine=True`; exterior-air
  intervals use geometry-only extrusion so their independent grading remains
  possible. For a ring, the grouped source entities also constrain the
  complementary hole-air volume in magnetic-thickness intervals; that is not
  equivalent to unrestricted air meshing. It then installs the owner-volume
  and air-volume fields and runs one conforming 3D mesh. This is an
  implemented source candidate, not a production qualification: managed runtime, the 0105 density gate, positive
  cells, seam incidence, periodic translations and measured air coarsening
  remain **NOT VERIFIED**.
- A scoped `ComponentRestrictedBox` can be evaluated correctly by Gmsh's
  three-dimensional background field and still be missed while the source
  face is triangulated: the first two-dimensional triangles may be larger than
  the box footprint. `_embed_mixed_source_face_seed_points` projects the
  authored box and lower-bound composition onto the actual source plane,
  filters trimmed CSG holes with `gmsh.model.isInside`, and embeds bounded
  point targets before 2-D generation. This is a realization of the existing
  local size policy; it does not thicken the box, change CAD boundaries, or
  claim a solver or production-runtime result. The focused interpreted Gmsh
  source-face and owner/ring/periodic consumers pass; managed runtime and
  0105 qualification remain **NOT VERIFIED**.
- The source-face path now accepts the rectangular
  `ComponentRestrictedBox` and the graded
  `ComponentRestrictedGradedBox`, `ComponentRestrictedGradedCylinder` and
  `ComponentRestrictedGradedSphere` descriptors. `_source_face_owner_matches`
  validates the owner binding for graded fields and excludes a descriptor
  bound to another geometry. `_localize_source_plane_seed_descriptor`
  projects accepted footprints into the exact source-plane axes, retains the
  complete graded parameter set (including `TransitionDistance`) for the later
  owner-volume field, and rejects invalid or non-parallel cylinder projections.
  `_embed_mixed_source_face_seed_points` composes the owner lower bounds and
  retains only points accepted by `gmsh.model.isInside`; malformed source
  bounding boxes fail closed. The focused interpreted source regression
  (`test_source_plane_seed_rejects_invalid_surface_bounding_box` and
  `test_source_plane_seed_supports_graded_component_fields`) passed with two
  tests and four subtests. This is source-level evidence; actual Gmsh mesh
  runtime, density, managed runtime and 0105 production qualification remain
  **NOT VERIFIED**. Follow-up focused real-Gmsh checks passed for the graded
  Box (805 nodes/3456 elements), graded Cylinder (777 nodes/3370 elements)
  and existing Box (819 nodes/3577 elements), with the expected cell-topology
  sets. The exact-plane cap remains z-directed; nonparallel graded projections
  and unsupported exact-cap variants fail closed. These mesh checks do not
  qualify the 0105 density gate or managed runtime.
- An earlier 2026-10-14 baseline omitted fixed layer arguments in the
  scoped branch, so public $L=6$ fixtures realized seven to nine magnetic
  intervals. Those were interior magnetic planes, not additional airbox
  boundaries. The current candidate constrains only magnetic intervals and
  keeps the exact-plane guard fail closed. The pre-seed baseline's four-public
  result (DE plus three Box cases) was recorded before the ring-only
  source-surface change; normalized source comparison shows
  that edit changed no implementation bytes. The evidence covers three public
  cases (DE plus the default-cap and explicit-minimum-above-hmax Box cases), six ring public
  cases, two owner-field consumers and six periodic-conforming cases. The
  explicit-cap-below-body-hmax Box rerun was interrupted after approximately
  120 seconds without a pytest result (exit 130), so it is not a fresh pass.
  Earlier implicit-cap and scoped-ring logs were not repeated after the later
  graded source-plane change. The two-test source-level regression and the
  three focused real-Gmsh graded runs are recorded above; they do not qualify
  managed runtime or 0105. The exact commands and dirty-source hashes are
  reported with the task checkpoint rather than treated as release evidence.
- The diagnostic variants in
  `scripts/verify_exact_layer_mesh_diagnostics.py` remain bounded historical
  comparisons. They are not the checked-in route and cannot establish
  production behavior. In particular, no variant may weaken exact magnetic
  planes, owner-floor and body/air separation, positive tet4 cells, seam
  incidence, periodic translations, or measured near-to-far air growth.
- The resolved exact-layer generator cap and the reported `effective_airbox_target`
  are currently distinct. `_resolve_box_airbox_layer_sizes` derives a finite
  outer target from the interface target and growth ratio when no maximum was
  authored: for $h_\min=10\times10^{-9}\,\mathrm m$ and $g=1.3$, the generated
  cap is $10\times10^{-9}\,\mathrm m\,g^4\approx2.8561\times10^{-8}\,\mathrm m$.
  With $h_\min=15\times10^{-9}\,\mathrm m$, it is approximately
  $4.2842\times10^{-8}\,\mathrm m$. Current GHA diagnostics still
  show `effective_airbox_target.hmax=10 nm` for these implicit-cap cases. The
  report therefore does not yet identify the generator's derived outer cap.
  The intended report correction is additive: expose the derived cap separately
  while preserving authored `None` in requested intent. A passing owner-floor
  status alone also does not prove the applied airbox cap or the owner/air
  sizing order. Until then, do not use this report field as evidence of the
  implicit generator cap.

(airbox-grading-scientific-bibliography)=
## 12. Scientific bibliography

- C. Geuzaine and J.-F. Remacle, Gmsh, <https://doi.org/10.1002/nme.2579>.
- Gmsh 4.15.2 background-field reference, <https://gmsh.info/doc/texinfo/gmsh.html>.

(airbox-grading-source-code-index)=
## 13. Source-code index

| Claim | Path | Stable symbol | Responsibility | Lane | Evidence |
|---|---|---|---|---|---|
| Public universe mesh API | `packages/fullmag-py/src/fullmag/world.py` | `class StudyUniverseHandle` | validates canonical universe mesh controls | FEM CPU/GPU | API tests |
| Geometric profile | `packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py` | `_geometric_size_profile_expression` | emits normalized geometric expression | FEM meshing | unit tests |
| Airbox field | `packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py` | `_add_airbox_grading_field` | creates GEO/OCC airbox grading field | FEM meshing | Gmsh tests |
| Object target | `packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py` | `_entry_hmax` | resolves blank and disabled aliases for the report and the field stack | FEM meshing | field plan tests |
| Body field | `packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py` | `_build_object_bulk_fields` | binds each upper target to its geometry | FEM meshing | two-sphere regression |
| Boundary span | `packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py` | `_resolve_airbox_boundary_transition_span` | resolves numeric side/corner transition spans | FEM meshing | planner tests |
| Physical model | `docs/physics/0102-airbox-mesh-grading-geometric.md` | `DOC-ANCHOR:airbox-grading-governing-equations` | source-free exterior equations motivating grading | FEM contract | publication review |
| Chordal ring volume bound | `docs/physics/0102-airbox-mesh-grading-geometric.md` | `DOC-ANCHOR:eq-ring-polygon-hole-volume-bound` | conditional geometric bound for a verified common polygonal hole prism | FEM mesh geometry | planned GHA regression |
| Exact-layer ring construction | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_generate_coincident_ring_airbox_mesh` | creates exact CAD volumes; uses one recombined extrusion layer only in magnetic intervals and geometry-only extrusion in exterior air, then composes scoped owner/air fields | FEM meshing | interpreted Gmsh regression passed; managed runtime/0105 **NOT VERIFIED** |
| Ring volume applicability regression | `packages/fullmag-py/tests/test_meshing.py` | `test_scoped_exact_ring_lower_bound_uses_layer_route_and_report` | verifies body planes, positive tetrahedra, closed boundary geometry, shared body-seam incidence, owner-floor provenance, regional density, and actual periodic node translations | FEM meshing | interpreted Gmsh regression passed; managed runtime/0105 **NOT VERIFIED** |
| Implicit exact-layer cap regression | `packages/fullmag-py/tests/test_meshing.py` | `test_exact_layer_implicit_airbox_cap_coarsens_far_air` | verifies measured far-air tetrahedral sizes coarsen relative to near-air sizes when only the growth ratio sets the outer cap | FEM meshing | interpreted Gmsh regression passed; managed runtime/0105 **NOT VERIFIED** |
| Pure chordal-bound regression | `packages/fullmag-py/tests/test_meshing.py` | `test_ring_chordal_bound_guard_and_refinement` | checks the analytic inequality, invalid geometry rejection, and bound tightening under refinement | FEM mesh geometry | source test added; GHA pending |
| Scoped magnetic extrusion | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_generate_coincident_ring_airbox_mesh` | applies one recombined GEO layer (`numElements=[1]`, `heights=[1.0]`) only to intervals inside the magnetic owner | FEM meshing | interpreted Gmsh regression passed; runtime/0105 **NOT VERIFIED** |
| Scoped exterior-air extrusion | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_generate_coincident_ring_airbox_mesh` | leaves exterior-air intervals geometry-only so air grading can add independent z levels | FEM meshing | interpreted Gmsh regression passed; runtime/0105 **NOT VERIFIED** |
| Owner/air boundary policy | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_generate_coincident_ring_airbox_mesh` | selects air `IncludeBoundary` from `h_inner <= body_hmax`, restricts the owner cap to body volumes, and pins ring `annulus`/`hole` source surfaces with a neutral-`VOut` owner seed | FEM meshing | focused interpreted Gmsh owner consumers passed; density/runtime **NOT VERIFIED** |
| Scoped source-plane target realization | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_embed_mixed_source_face_seed_points` | projects `ComponentRestrictedBox` and graded Box/Cylinder/Sphere descriptors into exact source-plane coordinates, validates the GeometryName owner, composes owner lower bounds, filters trimmed surfaces with `gmsh.model.isInside`, rejects malformed bounding boxes, and embeds bounded targets before 2-D generation | FEM meshing | focused source regression and real-Gmsh graded Box/Cylinder/existing-Box checks passed; mesh runtime, density and 0105 **NOT VERIFIED** |
| Graded source-plane policy | `packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py` | `_add_exact_plane_projected_cap_field` | evaluates owner-bound upper descriptors on each z-directed exact layer plane with the canonical upper/lower composition; nonparallel exact-cap projections fail closed | FEM meshing | focused real-Gmsh graded checks passed; managed runtime, density and 0105 **NOT VERIFIED** |
| Plane-projected graded descriptors | `packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py` | `_PLANE_PROJECTED_UPPER_KINDS` | allowlist consumed by the exact-plane cap and swept source-face route for graded Box/Cylinder/Sphere descriptors; unsupported exact-cap projections are rejected | FEM meshing | focused real-Gmsh graded checks passed; mesh runtime and density **NOT VERIFIED** |
| Public CAD/air guard | `scripts/test_box_layered_airbox_mesh.py` | `_assert_public_box_planes` | requires CAD boundaries, exact magnetic `L+1`, nonempty intervals, no CAD-crossing tetrahedra, positive cells and incident exterior-air planes while allowing extra air levels | FEM meshing | interpreted Gmsh regression passed; runtime/0105 **NOT VERIFIED** |
| Exact-layer airbox target resolution | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `_resolve_box_airbox_layer_sizes` | derives interface and finite outer cap for the exact-layer Box/ring generator | FEM meshing | implemented |
| Air interface target | `packages/fullmag-py/src/fullmag/meshing/_airbox_grading.py` | `_component_interface_size_targets` | Resolve the interface target separately for each body. | FEM meshing | Source and mesh regression |
| Air grading regression | `packages/fullmag-py/tests/test_meshing.py` | `test_growth_rate_warns_only_when_no_air_cell_can_grow` | Compare nodes and cell connectivity with an explicit air minimum. | FEM meshing | Source and mesh regression |
| Air mesh cache | `packages/fullmag-py/src/fullmag/model/problem.py` | `_air_grading_cache_contract` | Reject earlier mesh cache keys for implicit air grading. | FEM meshing | Source |
| Air mesh binding | `crates/fullmag-api/src/live_geometry_mesh_build.rs` | `mesh_input_sha256` | Reject earlier geometry mesh bindings with the same rule. | FEM meshing | Source |
| STL scale regression | `packages/fullmag-py/tests/test_stl_coordinate_conditioning.py` | `test_air_grading_uses_the_study_target_in_stl_work_coordinates` | Check the body target in both STL coordinate systems. | FEM meshing | Source |
| Study-default body clamp | `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_study_default_body_clamp_fields` | adds `ComponentVolumeConstant` at the study $h_\max$ for bodies without a recipe or body field when the air policy raised the background size | FEM meshing | interpreted Gmsh regression passed; managed runtime **NOT VERIFIED** |
| Body-target regression | `packages/fullmag-py/tests/test_shared_domain_body_hmax.py` | `SharedDomainBodyHmaxTests` | two spheres with `airbox_hmax` above the body target realize the body size and refine with it | FEM meshing | interpreted Gmsh regression passed |
| Effective-target report | `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_resolve_effective_shared_domain_targets` | reports resolved airbox intent, not yet the exact-layer generator's implicit cap | FEM meshing | report limitation |
