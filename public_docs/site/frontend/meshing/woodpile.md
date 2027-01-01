---
title: Refine a Woodpile crossing
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-woodpile)=
# Refine a Woodpile crossing

Two layers of three perpendicular rods give nine crossings. Use one
crossing to test a smaller element size before applying it to every
crossing. The example uses solid rods with an elliptical cross-section
and rounded ends.

## Create the geometry

In an FEM study, choose **Geometry → Woodpile**. The geometry requires
OpenCASCADE support. Choose **Solid 3 × 3** and check the draft.

| Parameter | Value |
|---|---|
| Layers, rods per layer | 2, 3 |
| Total length, in-plane pitch | 300 nm, 90 nm |
| Horizontal radius, half-height | 30 nm, 10 nm |
| Axis spacing, penetration | 18 nm, 2 nm |
| Shell thickness, lateral stagger | 0 nm, 0 nm |

**Penetration** is twice the half-height minus the axis spacing. Editing
it moves the layers by changing their spacing. At 2 nm penetration,
the outer profiles overlap over a square about 26.15 nm wide at the
midplane, with an area of 684 nm² per crossing. These are geometric
reference values. For a shell they describe only the outer envelopes.

Choose **Union** for a continuous body. **Partition** keeps internal
divisions and assigns the common volume to the first rod in layer and
rod order. **Separate** requires a gap. These choices do not assign
materials or magnetic coupling. Save the geometry and assign material
and physics separately.

## Test one crossing

1. On the saved object, choose **Open local mesh rules** or open
   **Mesh → Refinement & Fields**. In the 3D viewport choose **Layers**
   0 / 1 and **Crossing** `L0:R1/L1:R1`. Layer and rod numbers start at
   zero. This is the central crossing.
2. Select **Refine one** or click its marker. Name the rule *Center*.
   Check **Geometry state** is **Overlap**, choose **Zone → Core** and
   try **Max size** 2 nm with **Transition** 6 nm. Adjust the background
   and minimum size if necessary.
3. Choose **Apply**. Under **Policy & Strategy**, choose **Build Domain
   from Selection**. The build covers all participating objects and air.
4. Open **Mesh → Realized Size Fields**. Find the crossing ID under
   **Local measurements**. Check coverage, element counts and the
   distribution of longest edges. Return to the rule and
   {doc}`pin a section <quality-and-reports>` through the crossing.
5. Keep the same rule, geometry and zone. Try a smaller maximum size
   and rebuild. Compare the section and local measurements before
   deciding whether to extend the rule. The example sizes are trial
   values. Verify convergence of the physical quantity you need.

**Core** places a sphere at the crossing. **Rim** follows the border of
the nominal square overlap at the midplane, with an adjustable band
thickness. **Air** restricts the crossing neighbourhood to the airbox.
Check the air count if you want to resolve a gap. A core selection
can include both magnetic material and air.

### Measure the cost of a smaller target

Keep the solid geometry above. Edit the existing *Center* rule for
the central crossing. If you use the Python example below, replace
that rule so only one rule applies to this crossing.
For this comparison, use a **Core** radius of 10 nm, a transition of
10 nm and a body maximum of 5 nm. Use a centred 600 × 600 × 200 nm
airbox with a 30 nm maximum. Start with a 2 nm target. Change only
the target between builds. Record the generation and local measurements
before moving to the next size.

In an editable Fullmag script, use the saved object's ID in place of
`sample`. Put this rule after creating the solid and before
`study.build_mesh()`. Edit the same rule for each build.

```python
study.fem_geometry_order("linear")
study.objects.mesh.by_id("sample").local_rule(
    id="joints", name="crossing", hmax=2e-9, transition=10e-9,
    target={"kind": "crossing", "hit_id": "L0:R1/L1:R1",
            "state": "overlap", "radius": 10e-9},
)
```

The following Fullmag builds used linear Tet4 geometry and Gmsh 4.15.2.
Each row counts cells whose centroids lie inside the selected sphere.
The median and 95th percentile describe the longest edge of each of
those cells. The counts exclude the transition zone. The weak count includes
invalid cells and cells with a tetrahedral mean ratio below 0.1.

| Target | Cells in the core | Median | 95th percentile | Weak cells |
|---|---:|---:|---:|---:|
| 2 nm | 2,327 | 3.309 nm | 3.784 nm | 0 |
| 1 nm | 18,455 | 1.657 nm | 1.880 nm | 4 |
| 0.5 nm | 127,494 | 0.883 nm | 1.026 nm | 41 |

The 0.5 nm build used HXT after a Delaunay attempt. All three builds
reported zero invalid cells in the core. The sizing target guides the
generator. Individual edges can exceed it. Check the weak cells and
the quantity of physical interest before extending the rule to a layer.

Doubling the radius to 20 nm multiplies the volume of the sphere by
eight. The cell count also depends on the surrounding geometry and
the size transition. If the build becomes expensive, check for a
{doc}`second meshing attempt <build-lifecycle>`. Changing the radius
starts a separate comparison series.

## Follow the actual edge of the joint

After **Union**, use **Mesh → Edge** when the *line where the two rod
surfaces meet* matters. This line moves in three dimensions. A spherical
core or the outline of the midplane square answers a different question.

1. Select the object that will own the rule, then click **Edge** in
   the **Mesh** ribbon. The viewport highlights CAD curves across the
   scene. The legend distinguishes available, selected, excluded and
   reference curves. **Edge** opens the 3D view even from **Live Charts**.
   With the same Inspector open, switching away and back restores the
   highlighted curves and the draft zone.
2. Choose **Intersection Edges** for the joints. One crossing may be
   split into several curves. Compare the selected count with the
   highlighted arcs before applying. To restrict the rule to one joint,
   choose **Manual**, click each required arc and use **Exclude** or
   Alt-click to remove an arc. Use the searchable list for obscured
   curves. **Clear selection** resets both lists and returns to Manual.
3. Try **Min size** 0.25 nm, **Max size** 1.5 nm, **Thickness** 4 nm,
   **Transition** 12 nm and **Growth** 1.6. Choose **Both** for the
   material and neighbouring air. The translucent zone shows the extent
   before clipping to the selected side. The two sides share surface
   nodes, so refining one can affect the first layer on the other.
4. Choose **Apply**, then **Build Domain from Selection**. Check the
   applied, skipped and measured counts in the rule. Compare the longest
   edges of tetrahedra near a selected arc and outside the band. Zero
   samples mean the band contains no eligible centroids.
5. Change **Penetration**, save the geometry and reopen **Edge**.
   Recheck the highlighted arcs. Filters run again on the current solid.
   If a hand-picked arc disappears or splits ambiguously, remove its
   missing ID and select again, or disable that rule.

Use **All Edges** for all participating bodies, **Object Edges** for
the owner, **Sharp Edges** for a minimum angle between surface normals
and **Material Boundary Edges** for the boundary of a material interface.
Automatic sets omit smooth parameter seams. They retain manual additions
and exclusions. An exclusion affects only this rule. If you manually
add two arcs and exclude one, the report lists two expected hits, one
excluded and one applied. The excluded arc has no measurement for this
rule. You can save an empty manual selection while the rule is disabled.
Select an entity before enabling it again.

A manually selected edge or vertex follows its owner's placement. Recheck
older drafts made on an already moved or rotated solid. Early previews
identified those entities by their previous world coordinates. When a
binding is missing or ambiguous, select it again. Reference solids
remain visible but cannot receive a solver mesh assignment.

The preview estimates the transition using the owner's background
size. After Build, check the realized distance on each side. If an
edge touches two materials with different backgrounds, each material
has its own transition. For a local maximum of 1 nm, growth 1.5 and
zero requested transition, backgrounds of 4 and 24 nm require ramps of
6 and 46 nm respectively. The reported material distance is the larger
of the two. The shared surface can affect the first cells on either side.

The same editor selects **Domain**, **Boundary** or **Vertex**. Changing
level clears the explicit lists. Domain sizing applies inside the volume.
Use a spatial rule for an imported STL surface. A reference STL stays
visible through the ordinary geometry layer. The CAD catalog continues to
show exact entities on the other objects. See the {doc}`Python example </python-api/meshing/fem/local-rules>`
for reusable selectors.

## Check the mesh used by Compute

1. After **Build Domain from Selection**, open **Realized Size Fields**.
   Record the crossing and edge IDs, their status, the number of cells
   measured in each zone and the median longest tetrahedron edge.
2. Save the project, export the editable Python and reopen it. Check the
   body size, both rule IDs and the excluded arc. Keep the same penetration
   and airbox for the comparison.
3. Run **Compute**. Reopen **Realized Size Fields** for the current domain.
   Publishing a solver mesh can change the generation ID even when all
   node coordinates and elements are unchanged. Compare the current
   measurements and the selected curves. A report from an earlier
   generation describes the earlier build.

At a material boundary, inspect the coverage as well as the cell count.
**Unmeasured** can mean that the selected zone contains centroids on
only one side. Check the material assignments, then refine the missing
side or widen the zone. Rebuild before comparing local sizes.

When the browser times out waiting for **Compute**, the job may already
be in preparation. Keep the same session open and check **Operations**
and **Telemetry**. Fullmag checks the original submission in the session
command history. A pending confirmation does not trigger a second
submission. Wait for the status of the first command before retrying.

If **Compute** stops at preparation or worker startup, open the stage
failure and expand **Technical details**. A busy resource ledger can
prevent the solver from starting. The reported count measures busy
checks, independent of the number of mesh cells or relaxation steps.
Wait for writes to finish and use the stage retry when available.

In a solid 3 × 3 test with a 5 nm body target, a 2 nm centre rule and
a 1.5 nm edge target, the median segment on the selected arc was 1.44 nm.
The median longest edge of the 2,644 tetrahedra in the 4 nm band was
2.45 nm. These measurements describe the line and its neighbourhood
respectively. Three weak tetrahedra remained in the band. Inspect their
locations before using the result for a convergence study.

## Expand to more crossings

Choose **Refine layer pair** or Shift-click a marker to add a **Layer
pairs** rule. Set **First layer** to 0 for layers 0 and 1, or leave
it blank to include every adjacent pair. Disable the first test rule
if you want to measure the effect of this new rule alone.

With the layer rule selected, choose a crossing and use **Exclude** or
**Include**. Alt-clicking its marker toggles that exception. If the
current rule does not cover that pair, select the matching enabled
layer rule first. Alt-click never creates a new refinement. Under
**Crossing exceptions**, enter an ID and choose **Override size** to
give that crossing a different maximum. **Reset** returns it to the
layer rule. Excluding one crossing from the 3 × 3 pair leaves eight
selected. A separate rule can still refine the excluded location.

The viewport shows the current layer pair. Above 64 rods per layer,
**Preview row** limits the displayed markers to one row. The layer rule
still covers the whole pair. Use the crossing list to disambiguate
markers that overlap on screen. Check **Expected targets** for the full
rule and verify coverage after building.

## Compare different penetrations

Open **Penetration series** in the Woodpile geometry editor. Enter up
to 100 space-separated depths in nm, for example `-1 0 0.5 1 2 4`.
For the solid example, compare these three rows.

| Depth | Contact | Overlaps / adjacent rod pairs | Next action |
|---|---|---|---|
| −1 nm | Gap | 0 / 9 | Check the air between rods. |
| 0 nm | Tangent | 0 / 9 | Choose a gap or positive penetration. A point contact is singular and cannot be built. |
| 2 nm | Overlap | 9 / 9 | Compare the neck with the nominal midplane area. |

Expand **Rule hits** to see how many crossings each saved, enabled
crossing or layer rule selects. **Rebind** means the contact state has
changed. **Missing target** means an ID or exception falls outside the
selection. Click a valid depth to edit the geometry draft. This changes
the vertical period as well as penetration. The table previews geometry
and saved rules without running a mesh build or solve.

For hollow rods, **Inner contact** tracks the cores separately. A 350 nm
half-height with a 30 nm wall gives a core tangency at 640 nm axis spacing.
At 650 nm the outer shapes still overlap, while the two cores have separated.
Choose **Rebind contact** to accept the current geometry for this rule.

After a change from overlap to gap or back, review **Geometry state**,
**Zone** and the crossing IDs on each affected rule. Reassign or disable
the rule before rebuilding. Confirm the geometry and build each case
separately. Check mesh convergence at each depth so that a change in
resolution does not obscure the effect of changing the geometry.

## Inspect a hollow structure

**Shell · 2 layers**, **Shell · 4 layers** and **Shell · 8 layers** use
three rods per layer and a 30 nm wall. The eight-layer example has
24 rods and 63 adjacent crossings. The presets are finite reconstructions.
Check the dimensions and material against your sample. The viewport
previews the outer envelope. Inspect a section of the built volume
to verify the hollow interior.

Choose **Shell wall** and set **Elements through thickness** to request
a size based on wall thickness divided by this count. The smaller of
that size and **Max size** applies. Use a line probe to check the actual
number of cells crossed. An unstructured mesh can produce different
counts along different lines. **End caps** selects both ends of each
rod on a chosen layer or on all layers when the layer is blank.

Check both surfaces at the rounded ends. In an eight-layer reconstruction
with a 60 nm background and a 30 nm target at all 63 crossings, every
sampled thickness was within 3 nm of nominal. The inner surface still
missed its intended position by up to 3.019 nm. Adding a 30 nm **End
caps** rule on all layers reduced that error to 1.07 nm across the same
216 probes. Compare the air and body counts before keeping both rules.
In this example a global 30 nm mesh needed fewer total nodes.

The editor accepts up to 2,500 rods. Large structures can reach memory
or meshing limits well before that count. Keep the pitch larger than
the horizontal diameter, keep crossings clear of the end caps and
avoid tangency of either the outer surfaces or the inner cores.
For more than two layers, axis spacing must exceed the half-height
to prevent overlap of nonadjacent layers.

## Open the 28-rod nickel model

To follow the geometry of the [archived COMSOL model](https://zenodo.org/records/18552513),
open `examples/fem_woodpile_ni_28.py` from the Fullmag checkout. The eight
sublayers contain 4, 4, 3, 3, 4, 4, 3 and 3 rods from bottom to top.
The outside and the cavity each form a union. Subtracting the cavity
produces one connected shell. The 30 nm dimension is an increment to each
semi-axis. The distance between the two surfaces along a normal can vary.
The regular eight-layer preset above has a different layout and wall model.

Before building, rotate the view so that both ends and long sides are
visible. Each direction has 14 rods at four distinct heights. The red
lines in the object preview follow the display triangles. Use **Mesh →
Edge** to see the CAD curves. Build the domain and inspect a section
through the junction to check the cavity and the tetrahedra in nickel.

1. Set `refine_joint = False` for the first build. Leave `penetration` at 410 nm for the reference shape. This gives
   350 nm between the two axes within a pair. Edit the script to change
   that spacing while keeping each pair centred.
2. Build the background mesh. Use **Mesh → Edge** and **Intersection Edges**
   to inspect the inner and outer contours. The reference build had
   86 joints and 688 intersection arcs. A global selection can be expensive.
3. For one joint, choose **Manual**. Select the four outer arcs of the
   central crossing of sublayers 2 and 3, counting from zero. The joint
   is centred at (0, 0, −353.55) nm. Use the list and the 3D highlight
   to distinguish the inner contour. Review manual selections after
   changing the geometry.
4. Try **Max size** 12 nm, **Min size** 4 nm, **Thickness** 20 nm,
   **Transition** 120 nm, **Growth** 1.5 and **Both**. With 80 nm in nickel
   and 300 nm in air, the growth limit extended the transition to 136 nm
   in nickel and 576 nm in air. Apply and rebuild.

```{image} /_static/images/ui/woodpile-ni-edges.jpg
:alt: Control Room with Mesh Edge active. The Inspector shows four selected CAD curves out of 1368, a 20 nm zone and refinement on both sides.
:align: center
:width: 100%
```

The preview highlights the selected arcs in green. The count includes
the four quarters of the outer loop. The other curves stay available
for selection. Build the mesh to check the actual segment lengths.

In the reference run the median segment length on this loop fell from
75.11 to 12.00 nm. It stayed at 75.11 nm on the other eight outer loops
of this layer pair. The report measures the longest edge per nearby
tetrahedron, so its medians were higher, between 19.37 and 19.76 nm.
Inspect the flagged elements and the resolution through the shell.
If you are studying modes at the rod ends, check those ends separately.
In the last 255 nm of each rod the median longest tetrahedron edge was
81.46 nm before and 81.49 nm after this edit. Add a separate rule there
and compare the observable across successive meshes. The example requests
one relaxation step for testing. A spectrum needs a converged equilibrium
and a separate excitation study.

### Test the end caps separately

Keep the four joint arcs, the shell and the airbox fixed. Add both
skins of each end cap to a boundary rule and check the coverage of all
56 ends. In a separate comparison, we kept the 80 nm background and
used a **Boundary** rule on 112 surfaces. Set the minimum to 4 nm, the
maximum to 30 nm, thickness to 20 nm, transition to 100 nm and growth
to 1.6. Choose both nickel and air. The median of the longest edge
per nickel tetrahedron at each end fell to
48.2–48.9% of its former length. The median changed by less than 1% in
the distant nickel and air. The two sides of the shell still shared
many of the same tetrahedra. In the measured cap core, 126,704 of
126,706 nickel tetrahedra had vertices on both skins. To check a mode
that varies through the thickness, inspect a section and repeat the
calculation with more resolution across the shell.

### Rebuild the Ni-28 end caps from a script

Open `examples/fem_woodpile_ni28_refinement.py` from the Fullmag checkout.
Set `LEVEL` near the top and run **Build Mesh** to inspect the domain.
**Solve** also runs equilibrium and driven response at 14.263 GHz, with
a 0.7734693876390623 T bias at 45°. This is a large CPU study. Each
solver stage requests a 32 GiB workspace budget. Allow additional memory
for the model, mesh and operating system.

| LEVEL | Starting point | Requested edge splits |
|---|---|---|
| 0 | Coated rods minus their cores | None |
| 1 | Level 0 | 6,500 across all 56 ends |
| 2 | Level 0 | 14,500 across all 56 ends |
| 3 | Level 2 | 1,000 more near one negative Y end |

In the **Build Mesh** summary, **Tet4** describes connectivity. Each
tetrahedron references four vertices. **Geometry P2** uses additional
edge points to represent curvature. **Magnetization P2** requests quadratic
interpolation of the magnetization and requires double precision on the FEM CPU backend.
For **Geometry auto**, check `mesh_provenance.resolved_geometry_order`
in the mesh history after the build.

To check the nickel volume, choose **Mesh → Quality → Open quality gates**.
Expand **Geometry mapping → Cells and volume by domain**. In this example,
**Domain 1** is nickel. **Air** includes the hollow cores and the surrounding air.
Compare the same domain across builds. Splitting elements on the existing
quadratic mapping can increase the cell count while preserving its volume.
For quadratic geometry the panel uses the integral of the Tet10 Jacobian.
**Volume unavailable** means the report lacks a valid total in cubic metres
with the matching geometry definition. The panel never substitutes the
volume of a straight tetrahedron for a curved one.

For a new Tet10 build, the same section shows **Relative det J bound**.
Read the minimum, fifth percentile and median separately for each domain.
These dimensionless values compare the Jacobian determinant with the
one from the straight corner tetrahedron. Each cell has the same weight.
The lower bound includes the numerical safety margin. A positive bound
supports local orientation, but very thin cells can still have poor
shape quality. Inspect the corner metrics separately. The domain
summaries do not provide a per-cell Jacobian map.

Python exposes these summaries in
`mesh_statistics.geometry_diagnostics.relative_det_j_by_marker`.
Use the marker as a decimal string, for example `"1"` for this nickel
domain. Each entry contains `element_count`, `min`, `p05` and `median`.
A saved project from an earlier version can lack these entries. Build
the mesh in a separate copy to obtain new statistics while keeping the
original mesh for comparison. The panel omits the distribution if the
reported domains, cell counts or global minimum disagree.

Every run starts from CAD. No earlier result file is required.
The script uses `body.mesh.woodpile_shell(...)` on a single magnetic
object with a manual airbox. Set the size limits on the body and
set the air maximum and growth factor on the universe. Lengths are
in metres. The example uses a 136 nm body size, a 100 nm end size
and a 160 nm transition. The profile uses world coordinates.
`interface_tolerance` limits the displacement of curved interface nodes
during mesh correction. Reduce the initial size if a correction fails.

Each `body.mesh.refine_region(...)` call selects the midpoints of
quadratic tetrahedral edges. Choose `outside_xy` to include points beyond
a centred square or `bounds` to select a closed box in world coordinates.
The split follows each selected edge into all adjoining tetrahedra,
including air. Check `operation_statuses` in the shared mesh report for
the applied count, rejected candidates and lower bound on the relative
Jacobian determinant. A request exceeding the available splits fails.
Keep this profile separate from **Mesh → Edge**, other size rules and
external mesh imports. Use **Mesh → Edge** for individual CAD curves.
The shell profile splits eligible FEM edges inside a region.

### Edit cap and joint refinement in Control Room

For a quick check, open `examples/fem_woodpile_shell_editor.py`.
This model has two crossed rods, a 30 nm nickel coating and air inside
and outside the shell. To work on all 28 rods, use the example above.
In a FEM session, choose **Files → Upload files**, **Bind script** and
**Apply to Scene**. Wait for **In sync**.

1. Open **Objects → Ni 30 nm → Mesh → Refinement & Fields**. The first
   row sets **Cap sizing**. Numbered rows run in order after the initial
   shared mesh. The panel shows the budget for each pass and the total.
   The viewport outlines the area that contains candidate midpoints.
   The actual set of edges depends on the mesh produced by earlier passes.
2. Select **Cap sizing**. The **Cap maximum** applies from **Cap start**
   outward. The distance used here is the larger of the absolute X and Y
   coordinates. **Transition** extends inward toward the body size.
   **Air grading half-size** sets the three distances from the world
   origin at which the air mesh starts growing. Set the body minimum
   and maximum on **Policy & Strategy**. The cap size must lie between
   them. The Inspector displays lengths in nm and Python stores metres.
3. Choose **Add cap region** to split edges whose midpoints lie outside
   the square defined by **Outside XY**. For level 2, enter 1900 nm
   and 14,500 splits. **Add priority ramp** increases the priority of
   longer edges toward the ends. Enter 1975 and 2125 nm for this example.
   At and beyond the second distance, the length used for ranking gets
   a 25% boost. The ramp leaves the selection boundary unchanged.
4. Choose **Add box region** for a joint. Set both XYZ corners in world
   coordinates. In the two-rod model the box extends from (−200, −200,
   −120) nm to (200, 200, 120) nm. Five splits apply across that entire
   box. Use the arrow buttons to reorder passes. If a box spans several
   joints, its split budget is shared.
5. Choose **Apply** and **Mesh → Build All → Accept & Build**. Select
   each row again to check the domain cell count after that pass, the
   applied splits, rejected candidates and the lower bound on the relative
   Jacobian determinant. A changed draft needs a new build. Inspect
   **Quality** separately. A very small fraction of poor elements can
   still affect the result. Check the count below the target, especially
   when a percentage is close to 100%.
6. Before saving, choose **Review Python** or open **Code**. Editing
   a mesh rule can leave a bound script behind the scene. When you
   see **Unpatched drift**, keep a copy of custom Python and select
   **Sync Script from Scene** to regenerate the script. Choosing
   **Apply to Scene** at this point would restore the old settings.
   Wait for **In sync** and check the order, limits and units. For
   example, after changing the box to 25 splits, look for
   `refine_region(splits=25, bounds=...)`.
7. Choose **File → Save Workspace with Results** to include the mesh.
   This saves a session snapshot. Use **Home → Import → Choose file**
   to inspect its type. **Check session archive** offers a viewing
   session. Review the target name before confirming. Save any work
   there first. An active session with the same ID prevents a second
   copy from being imported into another session.
8. To rebuild in a separate FEM session, keep the synchronized Python
   script. The session archive also contains it in `project/main.py`.
   Use **Files → Upload files → Bind script → Apply to Scene** and
   **Build All**. Check the cap settings, region order and applied
   counts. The script calls `body.mesh.woodpile_shell(...)` followed
   by one `body.mesh.refine_region(...)` per row.
9. After **Compute**, reopen **Refinement & Fields** and select each
   pass. In the two-rod example with 25 box splits, the cap sizing
   pass produced 35,835 domain cells, followed by 35,853 and 35,976
   cells. Compare your numbers with the report for your mesh.
   A new mesh revision may appear after Compute. Fullmag checks that
   the results belong to the selected magnetic volume and the current
   mesh. If it cannot confirm the match, inspect **Mesh Jobs** and the
   current object settings before rebuilding.

**Revert** discards edits before Apply. **Remove shell and regions**
stages removal of the profile and all passes together.

To start a new profile, use **Add woodpile shell** on the difference of
two aligned solid stacks. Each stack is a union of one-layer Woodpile
shapes. Use a single magnetic body, quadratic geometry and a manual
Airbox with linear grading, a growth factor above 1 and a maximum at
least as large as the body maximum. Disable automatic meshing and clear
unrelated mesh overrides first. If body sizes are missing, the editor
proposes a maximum of one sixteenth of the largest absolute extent from
the origin and a minimum of one fifth of the maximum. Review these
initial values and the interface tolerance before Apply. Build All checks the actual CAD solids
and certifies the curved elements. If there are too few admissible edges,
reduce the split budget or expand the region.

### Save a reusable domain

To keep the generated domain, call `study.mesh.save("ni28.fullmag-mesh")`
after Build. For a later run with the same geometry and rules, replace
`study.build_mesh()` with
`study.mesh.load("ni28.fullmag-mesh", build_requested=True)`. Keep the
archive next to the script for project export. Fullmag verifies the saved
inputs and applied operations, then pins the file by its SHA-256 digest.
Changing the geometry or a rule requires a fresh Build. You can also use
`study.mesh.save_or_load(...)` to rebuild a mismatched native archive.

Install the `meshing` extra when using the Python package. During P2
correction Fullmag limits BLAS to one thread and restores the previous
settings on exit. This keeps changes in solver parallelism from changing
the geometry. Use the same library versions for repeat builds. Compare
the curved coordinates as well as the vertices after a library upgrade.

Use the same excitation, frequency, phase reference and spatial samples
at every level. The study uses quadratic geometry and the CPU Lagrange
P2 formulation with consistent mass. These splits preserve the curved
parent geometry. An imported COMSOL mesh provides an independent
comparison. For a strict comparison also verify the positions of all
quadratic nodes, beyond the four corner vertices of each tetrahedron.

### Separate the shape of the cap from the magnetic field

1. Open **Study → Execution** and select **FEM**. Keep the study and object
   mesh orders at 1 for tetrahedral connectivity.
2. Select **Geometry order → Auto**, press **Apply**, then run **Mesh → Build**.
   For a curved CAD cap this requests quadratic geometry in nickel and air.
   Keep the same edge refinement rules at the crossings.
3. Inspect a section through a cap. In {doc}`Refinement & Fields <quality-and-reports>`,
   check for **Q2** beside the pinned cut. Use **Line probe** to measure
   the distance between the inner and outer skins along several surface
   normals. Repeat along the side of the rod. Use matching endpoints for
   each mesh and record the length and cell count separately.
   A single cut can miss variations of the shell thickness. Check the
   Jacobian diagnostics on both sides of the interface. A positive
   Jacobian establishes local orientation. Thickness needs a separate check.
4. Save the mesh and compare P1 and P2 magnetization on that same geometry.
   To isolate the effect of geometry, repeat the build with **Linear** and
   the same magnetic order. Recompute the equilibrium on each new mesh.
   Keep the applied field, drive frequency, damping and boundary conditions
   fixed. A failed solver check leaves the comparison open.

A surface imported as triangles has already lost the underlying CAD curvature.
Start from the solids or an imported mesh that includes its quadratic map.
The Python setting is `study.fem_geometry_order("auto")`. See
[coordinate maps and solver limits](../../python-api/discretization/fem.md).

### Diagnose a curved element during assembly

A cell can have a positive Jacobian even when its inverse varies rapidly
near a corner. In the MFEM CPU diffusion integrator, Fullmag compares
consecutive local matrices with a relative tolerance of 10⁻⁸. A difficult
cell can use 32, 40 and finally 48 Gauss points per axis. This happens
automatically and leaves the mesh unchanged.

If the final comparison still fails, record the element number from the
error together with the mesh revision. Inspect the local shape and shell
thickness, refine that region, rebuild and verify the Jacobian again.
Element numbering can change between builds. A failure during assembly
provides no equilibrium for the driven response.

### Compare magnetization orders

For this single, uniform Ni body, choose **Study → Execution** and
select **FEM**, **CPU** and **double** precision. Under **Magnetization
order**, choose **P1 linear** or **P2 quadratic**, then **Apply**.
Keep the same geometry order and Tet4 connectivity. In Python the corresponding setting
is `study.fem_magnetization_order(2)`. For the default Bernstein P2 comparison use
projected-gradient BB relaxation with exchange, a static applied field
and Poisson demagnetization with a Robin boundary. For a P2 driven
response in Control Room use a provided equilibrium, free spin-wave
boundaries and k = 0 (Γ). The response needs the full preceding
vertex and edge data. See the [staged Python example](../../python-api/discretization/fem.md).

P1 uses vertex coefficients. The default Bernstein P2 stores one control
vector per edge. An edge coefficient controls the curvature along an edge.
Evaluate the basis functions to obtain the midpoint value.
Compare the two fields at the same physical points or integrate their
difference over the same nickel volume. Changing interpolation order
does not add a layer of tetrahedra. Keep the two outputs separate and
verify the stopping reason and maximum torque in each run.

### Compare the magnetic texture in 3D

Use an oblique view so that both families of rods are visible. For a
comparison with [Figure 2d by Guo and colleagues](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/#smll71873-fig-0002),
locate the same end caps first. Match the camera direction, up vector
and crop. Keep the colour scale for the reduced out-of-plane component
$m_z$ fixed at −0.7 to +0.7. Show the magnetization directions on the
surface. Projecting the top and bottom layers onto a single plane can
hide individual rods and mix different end caps.

```{image} /_static/images/validation/woodpile-ni-texture.jpg
:alt: Nickel shell with a white frame marking the enlarged group of curved caps. Colour shows the out-of-plane component and cones show the magnetization direction.
:align: center
:width: 100%
```

Both views show a separate FEM CPU calculation on the same refined
mesh at 0.794 T and 45°. After 22 accepted steps, a correction to the
initial state of a second run reduced the maximum torque from 0.02771
to 0.000511 A/m, below the requested 0.003 A/m. The solver recomputed
the full field at step zero. The image uses the resulting certified
vectors. The one-step example alone does not produce this state.

**If Armijo stops near equilibrium, check the last accepted state.**
In this case, reconstructing all 21 trial lengths from step 22 showed
that small errors in vector length could mask the energy decrease from
a change of direction. For the first trial, recomputing the demagnetizing
field gave an energy change of +6.30 × 10⁻³¹ J for the double-precision
vectors and −1.50 × 10⁻³¹ J for the same directions normalized at higher
precision. This independent calculation explains why shortening the step
may fail. It does not certify a new step. Keep the last accepted state
and check its torque before using it for a frequency study.

Check the field magnitude and angle, the stopping reason and the maximum
torque before comparing textures. At 45° the paper shows a static state
at 0.8 T and a dynamic response at 0.794 T. A similar static texture
alone cannot establish a resonance. In particular, a mesh refined at a
crossing can leave the end caps too coarse to resolve a mode there.

### Compare a field sweep with Figure 4a

For the [consistent P2 example](../../python-api/discretization/fem.md#use-consistent-p2-for-both-stages),
open the Python file in a double-precision FEM CPU session, bind it and
choose **Apply to Scene**. Check **Relax** for **Tangent Newton** and
a torque tolerance in A/m. Use 0.001 A/m in this example. The maximum
allowed value is 0.003 A/m. In **Frequency Response → Solver & Outputs**,
check **Lagrange direct** and the workspace limit in bytes. Change the
method and budget in the Python script. The direct solver checks the
residual in double precision after using a single-precision factorization.

1. Reuse the same verified mesh. Hold the in-plane angle at 45° and the
   drive at 14.263 GHz. Keep a spatially uniform, nonzero drive with zero
   initial phase, Gilbert damping, free spins and open magnetostatics.
2. For each bias field, update both its components and the initial state
   as specified by your field history. Relax at that field and use the
   relaxed state for RF. The immediately preceding enabled stage must be
   Tangent Newton. Keep demagnetization enabled in the study and in
   the response operator. The direct P2 solver accepts one
   frequency per stage. Changing frequency at fixed bias addresses a
   separate question.
3. Save the complex out-of-plane response and compute Q = ∫Ω δm_z dV for
   the whole nickel shell and separately for the caps. For reduced
   magnetization Q has units of m³. Keep the complex values.
   [Equation (1) in the paper](https://doi.org/10.1002/smll.202508983)
   defines the intensity as I = |Q|² in m⁶. The authors’ [archived
   notebook](https://zenodo.org/records/18552513) `fmr_rot.ipynb` takes
   the square root of the sum of squared real and imaginary parts before
   plotting (cell 60, counting from zero). To compare the shapes of the
   traces in Figure 4a, normalize |Q| by its maximum along the 45° cut,
   separately for nickel and caps. Record the normalization and keep
   unscaled values for comparisons of absolute amplitude.
4. Compare the movie field (0.773469 T) with the next two samples
   (0.793878 T and 0.814286 T). These values are rounded for display.
   Use the [archived fields](https://zenodo.org/records/18552513) for
   calculations. A single sample cannot establish the position or width
   of a peak. Repeat the field scan at each angle to construct the map.

**Case Table** in a parametric sweep shows the requested inputs, including
the order of the field samples. The Inspector disables **Run Pilot Case**
and **Preview Case in 3D** when those actions are unavailable. A row in
the table alone does not establish that the solver accepted a job.
When testing locally one field at a time, keep a separate result for
each field, angle and drive frequency. Confirm the relaxation and the
RF stage in **Results** before adding the complex integral to the plot.
Leave any points that failed or have no solution blank.

### Check a driven response

The earlier P1 check below uses the squared magnitude |Q|² in m⁶.
Compute the complex integral before squaring it. Averaging local phases
or integrating the squared amplitude gives a different quantity.

Two early FEM CPU results had relative residuals of 1.82 when checked
against the full linearized Gilbert equation. Discard these results.
After corrections to the drive sign, exchange and static internal
field, a P1 calculation at 0.794 T and 45° gave a relative nodal
residual of 8.72 × 10⁻⁶ in an independent check. Reducing the GMRES
tolerance from 10⁻⁵ to 10⁻⁷ changed the phase at any nickel node by
at most 0.022°. The starting equilibrium used an external correction
and passed the native torque check.

For the whole shell, the squared integral reached 80.8% of the nearest
[archived result](https://zenodo.org/records/18552513) at 0.793880 T.
For the ends it reached 43.6%. This single point leaves the spectrum
and the phase progression in [Figure 5](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/#smll71873-fig-0005)
unverified. The GIF label gives 0.77347 T at 45° and 14.26 GHz.
The archived COMSOL solution group gives 615,507.381865 A/m
(approximately 0.7734693876 T) and the study specifies 14.263 GHz.
Prepare a separate equilibrium at this field. Use the complex response
at 14.263 GHz for the cap comparison and preserve the same phase
reference across all four caps. The COMSOL dynamic potential uses
**Magnetic Insulation**. A Fullmag run using Poisson–Dirichlet is a
comparison with a different boundary condition. [Model and GIF archive](https://zenodo.org/records/18552513)

### Compare the phase at the ends

For the **LEVEL = 2** CPU example, retain the complex RF field and
sample the curved outer surface at the same locations as in movie S6.
There are 56 ends, of which 28 are visible in that view. Average the
complex out-of-plane component over each projected disk before computing
its phase relative to the same reference end. Compare wrapped phase
differences within each layer. The movie provides a colour signal,
so use its first harmonic as the reference for a visual comparison.

Inspect both ends of each rod. In **Analyze 3D**, pause playback,
choose **Vector component → z** and select **|m̃|** for amplitude.
Keep the colour range fixed and rotate the view by 180° about the
vertical axis. In a row of four rods, the first rod now appears fourth.
Track the same rod to compare its two ends. To compare the pattern in
the two views, pair the first rod with the fourth and the second with
the third.

With the field at 45°, a quarter turn can hide the strongest motion
behind the curved cap. Use **Phasor** to follow a period. A green
point on the Jet scale in one frame may be crossing zero. Quantify
the amplitude before inferring that the motion vanishes.
Check multiple frequencies and mesh
levels before drawing conclusions about resonance or convergence.
The 3D phasor view labelled **Vertex samples only** omits mid-edge
samples. Use the full P2 response for quantitative comparisons.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/objects/geometry/WoodpileFields.tsx` | `WoodpileFields` | Geometry inputs, presets and series |
| `apps/control-room/src/shared/domain/geometry/woodpile.ts` | `woodpileMetrics` | Contact geometry and nominal dimensions |
| `apps/control-room/src/shared/domain/mesh/woodpileSeries.ts` | `woodpilePenetrationSeries` | Preview of saved rule selections |
| `apps/control-room/src/modules/viewport-3d/layers/LocalMeshLayer.tsx` | `LocalMeshToolbar` | Crossing selection and exclusions |
| `apps/control-room/src/modules/inspector/panels/mesh-details/CadRuleEditor.tsx` | `CadRuleEditor` | CAD query, sizing and report |
| `apps/control-room/src/modules/viewport-3d/layers/CadMeshLayer.tsx` | `CadMeshLayer` | CAD overlay and direct picking |
| `apps/control-room/src/modules/inspector/panels/mesh-details/WoodpileShellEditor.tsx` | `WoodpileShellEditor` | Shell sizing, ordered passes and report |
| `apps/control-room/src/shared/domain/mesh/woodpileShell.ts` | `shellZones`, `shellPolicyError` | Preview coordinates and policy validation |
| `packages/fullmag-py/src/fullmag/meshing/_curved_workflow.py` | `shell_recipe`, `build_shell` | Shared domain and operation order |
| `packages/fullmag-py/src/fullmag/meshing/_quadratic_refinement.py` | `_ranked_edges`, `refine_region` | Candidate selection and element splitting |
| `apps/control-room/src/kernel/events/cadPreview.ts` | `observeCadPreview` | Restore the current selection on return to 3D |
| `tests/fem_woodpile_validation/verify_ni_caps.py` | `main` | Distances on all 56 caps and across the shell |
| `tests/fem_woodpile_validation/native_comparison.py` | `compare_cases` | State, torque, energy and volume comparison |
| `packages/fullmag-py/src/fullmag/meshing/_gmsh_quadratic.py` | `curved_occ_entities` | Identify curved CAD entities across the final volumes. |
| `apps/control-room/src/modules/inspector/inspectors/study/StudyExecutionModelAndSolver.tsx` | `buildExecutionDeviceRows` | Author the coordinate map separately from the magnetic order. |
| `packages/fullmag-py/tests/test_fem_geometry_order.py` | `class FemGeometryOrderTest` | Check the scene, script, cache key and ProblemIR for both magnetic orders. |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `measure_hits` | Local longest edges and weak cells in each selected zone |
| `tests/fem_woodpile_validation/qualify.py` | `coupon_study` | Solid crossing comparison with a fixed radius and transition |
