---
title: Local FEM rules and Woodpile
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-meshing-fem-local-rules)=
# Local FEM rules and Woodpile

(python-api-local-rules-problem-statement)=
## Refine one crossing

To see whether a thin contact survives meshing, start with two layers of three rods.
Keep the geometry and all eight other crossings fixed. Compare the central
crossing before and after applying the rule. The same selection is available in
{doc}`Control Room </frontend/meshing/woodpile>`.

```python
# %% Choose an FEM study and a surrounding domain
import fullmag as fm

fm.reset()
nm = 1e-9
study = fm.study("one_crossing")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(600*nm, 600*nm, 200*nm))
study.universe.mesh(maximum_element_size=30*nm)

# %% Check the geometry before meshing
model = fm.Woodpile(layers=2, rods_per_layer=3, length=300*nm,
                    radius=30*nm, half_height=10*nm, pitch=90*nm,
                    axis_spacing=18*nm)
crossing = model.spec.crossings()[4]
assert crossing.id == "L0:R1/L1:R1"
assert abs(crossing.area / nm**2 - 684) < 1e-8
body = study.geometry(model, name="Sample", object_id="stack")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1., 0., 0.))

# %% Refine one of nine crossings
body.mesh(maximum_element_size=5*nm, order=1, compute_quality=True,
          per_element_quality=True)
body.mesh.local_rule(
    id="centre", name="Central crossing", hmax=2*nm, transition=10*nm,
    target={"kind": "crossing", "hit_id": crossing.id, "zone": "core",
            "radius": 20*nm},
)
study.exchange()
study.stages.add_relax(stage_id="check", algorithm="projected_gradient_bb",
                       max_steps=1)

# %% Inspect the captured geometry without building assets
problem = study.to_ir(include_geometry_assets=False)
assert problem["geometry"]["entries"][0]["kind"] == "woodpile"
workflow = problem["problem_meta"]["runtime_metadata"]["mesh_workflow"]
fields = workflow["per_geometry"][0]["size_fields"]
assert fields[0]["params"]["target"]["hit_id"] == crossing.id
depths = model.spec.penetration_series([-nm, 0., nm, 2*nm], size_fields=fields)
assert [row["rule_hits"]["centre"] for row in depths] == [0, 0, 1, 1]
assert [row["overlaps"] for row in depths] == [0, 0, 9, 9]
assert [row["valid"] for row in depths] == [True, False, True, True]
```

This example checks geometry and authoring. To generate the mesh, call
`study.build_domain_mesh()` after assigning the rules. The exchange-only
one-step stage is a workflow check. Use a converged physical study before
interpreting the magnetization. The material constants above are illustrative.

(python-api-local-rules-governing-equations)=
## How much do the rods overlap?

For perpendicular rods crossing on their straight spans, intersect the two
outer profiles in the plane halfway between their axes. Each contributes
one strip. The intersection is a square.

```{math}
:label: eq-public-woodpile-outer-crossing
p=2b-s,\qquad w=2r\sqrt{\max(0,1-(s/(2b))^2)},\qquad A=w^2 .
```

(python-api-local-rules-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $p$ | Signed penetration | $\mathrm{m}$ |
| $b$ | Vertical half-height | $\mathrm{m}$ |
| $s$ | Distance between adjacent layer axes | $\mathrm{m}$ |
| $r$ | Horizontal radius | $\mathrm{m}$ |
| $w$ | Width of the intersection | $\mathrm{m}$ |
| $A$ | Midplane area of the intersection | $\mathrm{m}^2$ |

The example has 2 nm penetration and a 684 nm² intersection. This reference
area describes the two outer envelopes before the Boolean operation. It
does not measure magnetic material inside a hollow coating. Penetration
specifies the geometry and implies no mechanical deformation law.

(python-api-local-rules-assumptions-and-validity)=
## Choose the physical domain first

- `union` fuses the outer solids. A nonzero coating removes the union of
  the inner cores. The smooth inner profiles use the inward normal offset.
  This construction avoids internal membranes. Check thickness at concave
  junctions separately.
- `partition` retains conforming subdivisions. A shared fragment is owned
  once, by the first rod in layer and rod order. A subdivision alone assigns
  no material and creates no additional interaction.
- `separate` requires a gap between adjacent layers. Exact outer or inner
  tangency is singular. Change the spacing or thickness before building.

For `partition` and `separate`, the shared-domain report stores
`woodpile_fragment` entries under `selector_resolution`. Inspect
`owner_object_id`, `rod_id`, `global_ordinal_start` and `cell_count`
for each fragment. The half-open ranges refer to global cell ordinals,
which may differ from solver array positions after packing. A volume tag
belongs to one build. These modes require a conforming OCC path that
preserves the fragment map. Nested Boolean operations, frozen submeshes
and conversion to a merged STL cannot carry that map.

For an eight-layer **geometric reconstruction**, try `layers=8`,
`rods_per_layer=3`, `length=4.31e-6`, `radius=125e-9`, `half_height=350e-9`,
`pitch=1e-6`, `stagger=0.5e-6`, `axis_spacing=2**0.5*1e-6/4` and
`shell_thickness=30e-9`. Assign Ni to the resulting shell. The vertical
repeat spans four layer spacings. This cropped model has 63 adjacent-layer
crossings. Its spacing is inferred from the idealized period. The source
STL, material values, boundaries and excitation need independent checks
before comparison with a measured resonance.

(python-api-local-rules-python-api)=
## Python API

`fm.WoodpileSpec` accepts the same geometric parameters as `fm.Woodpile`,
except for the display name. Use `model.spec.rods()` and `model.spec.crossings()`
to list stable selectors before creating the rules. Layer and rod indices
start at zero. The first layer runs along X.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR or workflow |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `fm.Woodpile.layers` | `int` | `2` | $1$ | Positive | Layer count | FEM CPU/GPU | `geometry.entries[].layers` |
| `fm.Woodpile.rods_per_layer` | `int` | `3` | $1$ | Positive, up to 2500 rods overall | Rods in each layer | FEM CPU/GPU | `geometry.entries[].rods_per_layer` |
| `fm.Woodpile.length` | `float` | `3e-7` | $\mathrm{m}$ | Greater than twice the radius | Tip-to-tip length | FEM CPU/GPU | `geometry.entries[].length` |
| `fm.Woodpile.radius` | `float` | `3e-8` | $\mathrm{m}$ | Positive | Horizontal radius | FEM CPU/GPU | `geometry.entries[].radius` |
| `fm.Woodpile.half_height` | `float` | `1e-8` | $\mathrm{m}$ | Positive | Vertical half-height | FEM CPU/GPU | `geometry.entries[].half_height` |
| `fm.Woodpile.pitch` | `float` | `9e-8` | $\mathrm{m}$ | Parallel rods must be disjoint | In-plane spacing | FEM CPU/GPU | `geometry.entries[].pitch` |
| `fm.Woodpile.axis_spacing` | `float` | `1.8e-8` | $\mathrm{m}$ | Positive, only adjacent layers can intersect | Vertical spacing | FEM CPU/GPU | `geometry.entries[].axis_spacing` |
| `fm.Woodpile.shell_thickness` | `float` | `0` | $\mathrm{m}$ | Below the smallest radius of curvature | Normal offset, zero for solid rods | FEM CPU/GPU | `geometry.entries[].shell_thickness` |
| `fm.Woodpile.stagger` | `float` | `0` | $\mathrm{m}$ | Crossings must remain on straight spans | Lateral shift on layers 2 and 3 of each repeat | FEM CPU/GPU | `geometry.entries[].stagger` |
| `fm.Woodpile.mode` | `str` | `union` | $1$ | union, partition or separate | Topology | FEM CPU/GPU | `geometry.entries[].mode` |
| `fm.Woodpile.name` | `str` | `woodpile` | $1$ | Nonempty | Geometry label | FEM CPU/GPU | `geometry.entries[].name` |

`body.mesh.local_rule(...)` and `study.objects.mesh.by_id("stack").local_rule(...)`
address the same owner. Call the method once per rule. Keep IDs stable when
renaming a rule. The table uses the captured Python workflow path.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR or workflow |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `GeometryMeshHandle.local_rule.id` | `str` | `required` | $1$ | Nonempty and unique on the owner. | Immutable rule identity. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.id` |
| `GeometryMeshHandle.local_rule.name` | `str` | `required` | $1$ | Nonempty. | Editable label. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.name` |
| `GeometryMeshHandle.local_rule.target` | `Mapping` | `required` | SI | Selector must resolve unambiguously. | Object, region, shape, pair or crossing. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.target` |
| `GeometryMeshHandle.local_rule.hmax` | `float` | `required` | $\mathrm{m}$ | Finite and positive. | Maximum target size. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.hmax` |
| `GeometryMeshHandle.local_rule.transition` | `float` | `0` | $\mathrm{m}$ | Finite and nonnegative. | Transition to the background. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.transition` |
| `GeometryMeshHandle.local_rule.frame` | `str` | `object` | $1$ | world or object. | Frame of manual coordinates. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.frame` |
| `GeometryMeshHandle.local_rule.enabled` | `bool` | `True` | $1$ | Boolean. | Whether to apply the rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.enabled` |
| `GeometryMeshHandle.local_rule.exclude` | `Sequence[str]` | `()` | $1$ | Unique resolved hit IDs. | Exceptions for this rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.exclude` |
| `GeometryMeshHandle.local_rule.overrides` | `Mapping` | `None` | $\mathrm{m}$ | Positive finite values on included hits. | Size by hit ID. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.overrides` |
| `GeometryMeshHandle.local_rule.origin` | `Mapping` | `None` | $1$ | Generation, element index and quality metric. | Evidence for a static quality rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.origin` |
| `GeometryMeshHandle.local_rule.field_origin` | `Mapping` | `None` | SI | Generation, revision, part, angle and edge length. | Evidence for a static angle rule. | FEM CPU/GPU | `runtime_metadata.mesh_workflow.per_geometry[].size_fields[].params.field_origin` |

### Choose the target

For crossing and layer selectors, let the DSL capture the current
`state` and, on hollow rods, `inner_state`. The latter describes contact
between the cores. For a 350 nm half-height and a 30 nm wall this changes
at 640 nm axis spacing. A saved rule must be rebound if either type of
contact changes. Review the affected crossings before recreating the
selector on the new geometry.

| `target["kind"]` | Fields and interpretation |
|---|---|
| `box` | `center` and full positive `size`, each with three coordinates. |
| `point`, `ball` | `center` and `radius`. An omitted point radius uses the target size. |
| `cylinder` | `center`, nonzero `axis`, `radius` and full `height`. |
| `surface` | Disk at `center` with normal `axis`, `radius` and optional `thickness`. |
| `cad` | Post-Boolean geometric entities, including the spatial intersection of two rod surfaces. |
| `edge` | Segment from `center` to `end` with a positive neighbourhood `radius`. |
| `object`, `region` | The owner or one of its enabled box, sphere or cylinder regions by `region_id`. |
| `pair` | `other_id` selects the second object. Add `center`, `radius` and `thickness` for one contact or gap. |
| `crossing` | `hit_id` selects one pair. Use `zone="core"`, `"rim"` or `"air"`. Optional `radius` and rim `thickness` control the spatial extent. |
| `layers` | All adjacent pairs, or specify the lower `layer`. Accepts the same zones. |
| `caps` | Both ends of every rod, optionally restricted to `layer`. A positive `radius` changes the end neighbourhood. |
| `wall` | Use the shell thickness or specify `thickness`. Integer `through_thickness_elements` requests a size at most the thickness divided by this count. |

For a repeated pattern, change the example target to `{"kind": "layers", "layer": 0}`,
add `exclude=["L0:R0/L1:R0"]` and set `overrides={"L0:R1/L1:R1": 1e-9}`.
This leaves eight active crossings and one exception. An excluded crossing
may still receive another rule or be affected by mesh conformity.

Use `body.mesh.material_pairs(other, id="ab", name="Interfaces", hmax=2e-9)`
with two distinct whole-object magnetic materials. The call expands the
current assignments to editable pairs. The optional `exclude` argument here
contains object IDs. For local materials reuse the assigned instances.
Catalog entries match by family and version. Nonadjacent pairs are reported
as skipped. Recreate the selection when material membership changes.

### Select the actual CAD intersection after Union

Use a CAD target to resolve the intersection of rod surfaces. To select
all such curves, replace the central rule in the first example with
the following call. The same object owns the rule even when the query
covers more than one object.

```python
# %% Add after defining body and nm in the first example
body.mesh.local_rule(
    id="joints", name="Intersection edges", hmax=1.5*nm, transition=12*nm,
    target={"kind": "cad", "level": "edge", "mode": "intersection",
            "include": [], "exclude": [], "scope": "both",
            "angle_deg": 45., "hmin": .25*nm, "thickness": 4*nm, "growth": 1.6},
)
```

For manual selection, call `fm.mesh_diagnostics.cad_catalog(model,
geometry_object_ids={model.geometry_name: "stack"})` with Gmsh installed.
For several bodies pass each geometry, in world coordinates, as a positional
argument. Map each geometry name to its object ID. Supply
`geometry_material_ids` keyed by those IDs, the same `object_regions`
and `declared_universe` as the study when applicable. This operation
uses OCC and a display triangulation. It does not start a solver.

Inspect the returned `entities` list. Each record includes `id`,
`level`, `object_ids`, SI `points`, `angle_deg`, `seam`, `ambiguous`,
`intersection` and `material`. Choose records at the desired level.
Set `mode="manual"` and copy their IDs into `target["include"]`.
A saved project or exported script needs only the target. Avoid
copying entity numbers from a Gmsh session. Recompute the catalog after
a geometry edit. A crossing may contain several separate arcs.

| Setting | Meaning |
|---|---|
| `level` | `edge`, `vertex`, `boundary` or `domain`. The latter sizes the material volume without a ramp outside it. |
| `mode` | `all` for the whole model, `object` for the owner, `manual` for explicit IDs or `material` for interfaces. Edges also accept `intersection` and `sharp`. |
| `include`, `exclude` | Add to the filter, then subtract exceptions. Use distinct IDs in each list and no ID in both. These lists belong inside the CAD target. |
| `angle_deg` | Minimum change of normal for sharp edges, from 0 to 180 degrees. |
| `scope` | `material`, `air` or `both`. Air-only sizing requires adjacent air. |
| `hmin`, `thickness` | Positive minimum size and width of the core in metres. The minimum cannot exceed `hmax`. Conflicting limits can block a build even if the overlap cannot be determined in advance. |
| `growth` | Factor above one. The transition extends to at least the positive difference between background and maximum size divided by the factor minus one. |

For a 12 nm background, 1.5 nm maximum and growth of 1.6, the effective
transition is at least 17.5 nm. It starts at the edge of the 4 nm core.
The measured element lengths can differ from target sizes. Inspect the
realized hit records for each incident side and compare measurements only
at the same thickness, scope and geometry.

(python-api-local-rules-problem-ir)=
## ProblemIR and captured intent

`geometry.entries[]` carries `kind="woodpile"` and the SI parameters.
The dictionary returned by `study.to_ir(include_geometry_assets=False)`
retains the named selectors under
`problem_meta.runtime_metadata.mesh_workflow.per_geometry[].size_fields[]`.
Each local entry contains `kind="LocalRule"` and `params`. This export
omits the geometry assets. Keep the editable script for authoring. The
realized shared mesh and build report supply the solver input and evidence.

(python-api-local-rules-round-trip-and-failure-semantics)=
## Round trip and failures

| Check | Interpretation |
|---|---|
| Requested intent | Owner and rule IDs, target, contact state, frame, exceptions and sizes survive script export. Inspect `model.spec.penetration_series(depths_m, size_fields=fields)` before changing spacing. It returns per-rule hits, missing bindings and required rebindings without meshing. |
| Resolved execution | Inspect `size_fields_realized` in the build report from the same generation. Compare the owner, hit ID, geometry, target size, status, reason and local measurement. |
| Validation errors | Rebind changed contact types, missing crossings, ambiguous anchors or scaled object frames. Lower a conflicting global or owner minimum explicitly. A disabled rule remains in the policy. |
| Unsupported combinations | Use free tetrahedra for local 3D zones. Fixed swept layers, local FDM refinement and automatic isolated-air meshing with periodic pairs cannot satisfy this request. |

Set the base size on each body with `body.mesh(maximum_element_size=...)`.
A blank compatibility field in an imported scene leaves this size in
effect. To check a multi-object model, compare each owner's effective
body target with its volume field and transition. For a local rule,
match the saved rule ID and the resolved hit ID after **Compute**.
The background size, the segment lengths on a CAD curve and the longest
edges of tetrahedra around the curve measure different things.

When two Python processes try to publish the same cached mesh, one
waits for the writer. `FULLMAG_FEM_CACHE_LOCK_TIMEOUT_S` sets the wait
in seconds and defaults to 120. It must be finite and positive.
A cache lock timeout concerns that file. A resource ledger timeout
during Compute concerns admission to the solver. Check the path and
the stage in the diagnostic before retrying. Leave the small hidden
guard file in place, even after a successful build. Its presence does
not indicate an active writer.

(python-api-local-rules-discrete-realization)=
## How a selection reaches the mesh

A rigid object transform moves object-frame coordinates. World coordinates
stay fixed. A manual surface or edge describes a geometric neighbourhood.
An imported STL has no implicit rod IDs. Check `fm.mesh_diagnostics.inspect_stl`
for scale, shells and defects and choose a manual target.

Gmsh combines eligible upper targets by their minimum. The target grows
toward the background across the transition. A zero width requests an abrupt
change. Curvature, minimum size, grading, other rules and conformity also
affect the realized edges. With explicit translational periodic pairs, the
report lists translated zones with integer offsets such as `@P[1,0,0]`.
Verify both faces and the mesh's periodic node and face mapping.

(python-api-local-rules-implementation-mapping)=
## Backend support

| Solver | Support |
|---|---|
| FEM CPU | Shared Tet4 domain. Validate size and physics for the chosen problem. |
| FEM GPU | Same geometric preparation. Inspect resolved device, operators and precision for each run. |
| FDM CPU | Local FEM rules are unsupported on a Cartesian grid. |
| FDM GPU | The same restriction applies to the GPU grid. |

(python-api-local-rules-validation)=
## Check the result

Import `mesh_diagnostics` from `fullmag`. These functions use a current mesh
with coordinates in metres and the same cell numbering as its evidence.

| Operation | How to use it |
|---|---|
| Cut and probe | `section_mesh(mesh, axis=2, offset=0.)` cuts at the midplane. `line_probe(mesh, start=a, end=b)` returns ordered material runs. Move the segment off shared faces if it is ambiguous. |
| Measure a neck or gap | `minimum_chord(mesh, start=a, end=b, axis=0, span=20*nm, count=5, marker=1)` translates the probe along X from −10 to +10 nm. Choose a nonparallel translation axis and an odd count from 3 to 33. Use marker 0 for air. |
| Locate defects | `weak_clusters(mesh, threshold=0.1)` groups weak tetrahedra by shared faces. `suggest_quality(mesh, id="q", generation_id=g)` returns arguments for `body.mesh.local_rule(**proposal)` on a breach, or `None` when both checks pass. |
| Find a change in direction | `suggest_magnetization_angle(mesh, values, id=..., marker=..., part_id=..., field_revision=..., generation_id=..., field_generation_id=..., topology_hash=..., field_topology_hash=...)` takes three components per node in global order. Use the actual identities of the mesh and field. Inspect the returned static point rule before applying it. |
| Compare resolutions | `compare_resolutions(levels, tolerances=limits)` needs at least two distinct generations with the same `geometry_sha256`, each with `generation_id`, `input_sha256` and `size_fields_realized`. Provide `observables` and per-observable `unit`, `atol` and `rtol` to test physical quantities. `save_convergence(report, path)` writes a new JSON file. |

On a tetrahedral mesh with `quadratic_geometry`, all three measurements use
the stored edge points, even when magnetization is linear. The section view
samples eight segments along each face edge. It can miss a shallow crossing.
Use `line_probe` or `minimum_chord` for lengths. They refine intersections
with the curved faces independently of the displayed lines. Each material
interval counts distinct original tetrahedra. A single cell can contribute
to two disjoint intervals. If a probe grazes an edge or runs along a face,
shift it slightly and repeat. A tangency can produce an ambiguous result
or a missed contact. A missing edge in a quadratic table raises an error.

For a chord scan, extend the endpoints past both sides of the feature.
The result gives the number of probes with a complete interval in
`measured`, the number of truncated intervals in `clipped` and the
shortest complete chord in `best`. Read `length_m`, `offset_m`,
`start_m`, `end_m` and `cells` from that chord. A value of `None`
for `best` means no complete intersection was found. Check the probe
direction and sampling density before interpreting this as thickness.

Compare the median and 95th percentile of each cell's longest edge in the
selected zone with the same metrics at the eight controls. Check the
number of cells, inverted cells, minimum quality, memory and elapsed time.
A missing centroid measurement gives no evidence of resolution. Repeat
with a smaller local size at fixed geometry and compare exchange energy
and moment before accepting a result.

At a CAD material interface, each distinct material assignment in the
selected scope must contribute a tetrahedron centroid. Region overrides
are part of the assignment. Splitting one assignment into several CAD
volumes does not create additional materials. If one side has no sample,
the report keeps the cell counts and marks the hit `unmeasured`. In
particular, `missing_material_side_centroids` means that a sampled
magnetic side could mask a missing one. The median and p95 are absent
and `coverage.complete` is false. Rebuild to evaluate a historical mesh
under this rule.

### What changes in a 3 × 3 sample?

For the solid geometry above, a Gmsh 4.15.2 run used a 5 nm background,
a 2 nm target in a 20 nm sphere and a 10 nm transition. The measurement
window was a smaller sphere of radius 12 nm around each intersection.
The table reports the median longest edge of magnetic tetrahedra whose
centroids fell inside that window. Node counts include the surrounding air.

| Selection | Centre | Corner L0:R0/L1:R0 | Nodes |
|---|---:|---:|---:|
| Background only | 8.35 nm | 8.79 nm | 20,478 |
| Centre only | 3.32 nm | 8.79 nm | 24,991 |
| All nine | 3.30 nm | 3.31 nm | 59,994 |
| All except the corner | 3.31 nm | 8.45 nm | 55,567 |

Several identical spheres in one rule can share a Gmsh distance field.
Identify individual measurements by the owner, rule ID and hit ID.
The centre-only rule changed the other eight medians by at most 5.2%.
Excluding the corner also reduced the lowest magnetic tetrahedron mean
ratio from 0.0198 to 0.0023 relative to the all-nine run. Inspect the
weakest cells even when the spatial selection works. These observations
describe one mesh generator and configuration. Exact node counts can vary.

### Check a four-arc selection on the nickel shell

The script `examples/fem_woodpile_ni_28.py` reconstructs the 28 rods of
`woodpile_14GHz_FULL_ROT.mph` in the [source archive](https://zenodo.org/records/18552513).
It subtracts the union of the inner rods from the union of the outer rods.
The outer semi-axes exceed the inner semi-axes by 30 nm. The regular
`shell_thickness` parameter instead measures an offset along the normal.

Set `refine_joint = False` for the baseline and `True` for the local rule.
With `penetration = 410.` in nm, a manual four-arc selection on the outer
central joint of layers 2 and 3 gave the following results. Use the CAD
catalog for the current model to choose IDs. Keep the 80 nm material and
300 nm air background fixed. Set `hmax=12e-9`, `transition=120e-9`,
`hmin=4e-9`, `thickness=20e-9`, `growth=1.5` and `scope="both"` as in the
CAD target above. The last four options belong inside the target.

| Measurement | Background | Local rule |
|---|---:|---:|
| Segments on selected outer loop | 28 | 176 |
| Median length along that loop | 75.11 nm | 12.00 nm |
| Median length on each of eight control loops | 75.11 nm | 75.11 nm |
| Tetrahedra in nickel and air combined | 500,172 | 524,889 |
| Nickel tetrahedra | 207,893 | 220,916 |
| Nickel tetrahedra within 20 nm of the loop | 56 | 4,818 |
| Median longest edge in this band | 84.42 nm | 19.83 nm |
| Median longest edge at least 900 nm from the joint centre | 82.64 nm | 82.65 nm |
| Median longest edge at the rod ends | 81.46 nm | 81.49 nm |

For the band, measure the distance from each nickel tetrahedron's
centroid to the nearest sample on any of the four arcs. The comparison
used 32 subdivisions per CAD polyline segment and counted a tetrahedron
only once. The far-field check uses distance to (0, 0, −353.55) nm.
The four individual reports can count the same cell near adjacent arcs.
For the end regions, select nickel tetrahedra with centroid coordinates
satisfying `max(abs(x), abs(y)) >= 1900e-9` in metres. This selects
the last 255 nm along either rod direction. These regions are a separate
control for the locality of the edit.

The loop measurement uses mesh edges whose two endpoints satisfy both
outer ellipse equations. Each incident-volume report instead measures
the longest edge per tetrahedron. Neither measurement establishes that
the discretization resolves the magnetic response through the wall.

### Check coverage and total cost

For 16 or 17 rods in each of two layers, check for 256 or 289 measured
crossings. A single shared distance field can cover them all. In two
Gmsh 4.15.2 trials with an 8 nm background, a 3 nm target, a 12 nm
radius and a 10 nm transition, all crossings had samples. The magnetic
median longest edges across the two arrays ranged from 4.90 to 5.14 nm
in 12 nm windows. Gmsh retried both meshes with Delaunay after HXT
produced degenerate elements. Check the effective algorithm and the
recorded fallback before comparing timings.

For hollow rods, count tetrahedra on each side of the material boundary.
In one eight-layer example with a 30 nm Ni shell, a 60 nm background
and 30 nm targets at the 63 crossings and 48 ends, the mesh contained
657,533 magnetic and 2,919,953 air tetrahedra. A global 30 nm target
gave 1,142,661 magnetic and 1,193,132 air tetrahedra. The local rules
saved magnetic elements but increased the total from 404,033 to
571,030 nodes. Repeat this comparison for your geometry and airbox.

(python-api-local-rules-limitations)=
## Limitations

When meshing a shared domain with a parametric Woodpile, all participating
geometries must support conformal OCC construction. Fix any reported
CAD or triangulation error before trying again. An automatic STL conversion
could change the cavity and is disabled on this path.

A size target cannot guarantee an exact layer count, a particular
element quality or convergence of a magnetic observable. The largest
neighbour angle is a heuristic that depends on the edge length. Suggestions
are applied to a new static build. They do not transfer a time-dependent
solution between meshes.

### Check the cost of a frequency sweep

After each mesh change, establish equilibrium on that mesh and check
the maximum torque against the requested threshold. A field array with
the correct length can still refer to a different ordering of nodes.
Verify the coordinates, magnetic volume elements and material assignments
before using a saved state with `equilibrium_source="provided"`.

For the production FEM CPU frequency response, budget for the Krylov
basis as well as the mesh. With $N$ magnetic nodes and GMRES restart
length $r$, one double-precision basis uses $32N(r+1)$ bytes. At 70,633
magnetic nodes this is about 17.25 GiB for $r=8192$ or 0.272 GiB for
$r=128$. A right preconditioner can require a second basis. The
magnetostatic solver and other arrays need additional memory.

On `study.stages.add_frequency_response`, set
`solver_restart_iterations` separately from `solver_max_iterations`.
A shorter cycle reduces storage and can slow convergence. Confirm the
final relative residual and the number of completed frequency points
before comparing end-cap and whole-volume integrals. A missing point
has no measured amplitude.

**The frequency response is diagnostic for this example.** In two
production FEM CPU runs on the 28-rod Ni shell at 0.794 T and 45°,
tightening the GMRES tolerance reduced the reported relative residual
from 0.000473 to 0.00000629. Substituting each field into the full
linearized Gilbert equation gave a relative residual of 1.82 in both
cases. Do not use these runs to infer resonance amplitudes or validate
a spectrum. Both runs predate the CPU corrections to drive phase,
P1 exchange and the static internal field. The revised open-boundary
operator still needs a new Ni run and an independent physical residual
check. Compare the complex response before taking the squared magnitude,
which hides a reversal of phase.

(python-api-local-rules-scientific-bibliography)=
## References

- Guo, Lenz, Gołębiewski and colleagues, [woodpile geometry and measurements](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/) and [associated data](https://zenodo.org/records/18552513).
- [Gmsh reference manual, mesh size fields](https://gmsh.info/doc/texinfo/gmsh.html#Specifying-mesh-element-sizes).

(python-api-local-rules-source-code-index)=
## Source-code index

| Repository path | Symbol | Purpose |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/model/geometry.py` | `class Woodpile` | Construct the parametric geometry |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `class WoodpileSpec` | Evaluate penetration and crossing widths |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `add_woodpile_to_occ` | Unite, hollow or partition the solids |
| `packages/fullmag-py/src/fullmag/world.py` | `local_rule` | Capture a named rule |
| `packages/fullmag-py/src/fullmag/world.py` | `material_pairs` | Expand material selections |
| `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `resolve_local_rules` | Resolve the current geometry and target size |
| `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `periodic_images` | Repeat a spatial zone on identified faces |
| `packages/fullmag-py/src/fullmag/meshing/_local_rules.py` | `install_local_zone` | Install the local size field |
| `packages/fullmag-py/src/fullmag/meshing/_section.py` | `section_mesh` | Cut parent cells by a coordinate plane |
| `packages/fullmag-py/src/fullmag/meshing/_quadratic_section.py` | `curved_section` | Draw the original cell faces on a quadratic map |
| `packages/fullmag-py/src/fullmag/meshing/_quadratic_section.py` | `curved_intervals` | Measure intervals on quadratic faces |
| `packages/fullmag-py/src/fullmag/meshing/_section.py` | `line_probe` | Measure material runs |
| `packages/fullmag-py/src/fullmag/meshing/_section.py` | `minimum_chord` | Shortest complete sampled chord for one material marker. |
| `packages/fullmag-py/src/fullmag/meshing/_suggestions.py` | `suggest_quality` | Propose a quality refinement |
| `packages/fullmag-py/src/fullmag/meshing/_suggestions.py` | `suggest_magnetization_angle` | Scan a nodal field |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `cad_catalog` | Inspect stable CAD identities |
| `packages/fullmag-py/src/fullmag/model/problem.py` | `_fem_cache_publication` | Publish an object or shared-domain cache under a verified writer lock |
| `packages/fullmag-py/src/fullmag/meshing/_cad_fields.py` | `apply_cad_fields` | Install scoped CAD size fields |
| `packages/fullmag-py/src/fullmag/meshing/_cad_fields.py` | `measure_cad_hits` | Sample cells in incident volumes |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `measure_hits` | Measure the realized selections |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `compare_resolutions` | Compare two or more levels |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `inspect_stl` | Inspect an imported surface before repair |
