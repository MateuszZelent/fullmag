---
title: Mesh Quality and Reports
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-quality-and-reports)=
# Mesh Quality and Reports

Open **Mesh → Build History** first. Match the successful generation
to the scene you want to inspect. A failed rebuild can leave the last
successful mesh visible.

## Check whether a build has finished

Open **Operations → Mesh builds** and compare the published, loaded and
rendered revisions. Use **Observe current build** to inspect the existing
job. A published mesh can appear in the viewport while the command still
shows **Accepted**.

For a geometry-only FEM build, if another operation is writing to the
session store, Fullmag retries saving the outcome in the background.
Keep the session open. The retry leaves the mesh unchanged and does
not start a second build or a simulation. Wait for the command to finish
before using **Compute**. If it stays pending, record the command ID,
mesh revision and build log for diagnosis.

## Check which fields took effect

Open **Mesh → Realized Size Fields**. **Filter by source** narrows the
list of reported fields. A rule can expand into many entries, one for
each selected location or *hit*. Check the status and reason on each
row. Select an object-owned row to return to its mesh policy.

| Display | Interpretation |
|---|---|
| **Requested** | The request was recorded. Application still needs confirmation. |
| **Applied** | The mesher used the field. Check the resulting edge sizes separately. |
| **Skipped** | The mesher omitted this entry. Check for an exclusion or an absent shared face. |
| **Rejected** | The requested field failed a check. Read the reason and correct the rule. |
| **Not reported** or **Inconsistent status** | The row lacks reliable evidence of application. |
| **0 fields** | The generator explicitly reported an empty list. |
| **No report** | The field count and application status are unknown. |
| **Out of date** or **Loading** | Wait for the current revision. Rebuild if the saved policy has changed. |

With explicit translational periodic conditions on a Tet4 mesh, check
each extra hit marked `@P[dx,dy,dz]` separately. The offsets count
periods. Creating a Woodpile leaves periodic conditions off by default.

## Compare local measurements

Under **Local measurements**, find a rule by name, object ID, hit ID
or measurement status. Use **Previous** and **Next** to step through
matches. Check **Current** and select an earlier completed generation
for the **Before** column.

Read the coverage line first. Compare expected, found and excluded
hits with applied, measured and unmeasured hits. **Complete coverage**
allows deliberate exclusions. Check the measured count even when
coverage is complete.

For each measured four-node tetrahedron (Tet4), the report takes the
longest of its six edges. **Median edge**, **P95 edge** and **Longest
edge** summarize these values in nm. For example, a P95 of 3 nm means
about 95% of the sampled tetrahedra have no edge longer than 3 nm.
Check the maximum as well. A requested size is a meshing target, so
some edges can exceed it.

- Check **Magnetic** and **Air** counts to see which domains the probe
  sampled. A small zone may contain no cell centroids, even if a cell
  intersects it.
- **Unmeasured** means the report could not obtain a measurement.
  Read the reason, for example `no_cell_centroids` or `requires_tet4`.
  **Excluded** records a deliberate exception. A dash means no value
  is available. Do not treat it as zero.
- **P95 change** is current minus previous. It requires a unique earlier
  match by object, rule and hit ID, the same resolved target and
  measurement basis, and valid measurements in both generations.
  Changing the geometry may leave matching IDs but prevent a meaningful
  difference. Check both models before interpreting the numbers.
- Review **Min mean ratio**, **Weak cells** and **Invalid**. Use **Show
  group 1 in 3D** or another listed group to locate the affected volume.
  **Clear highlight** removes the marker. When the report truncates the
  list, the displayed groups cover only part of the weak cells.

**Export measurements** downloads `local-mesh-measurements.json` with
all local-rule rows from the displayed generations, including rows
hidden by the filter. The file records generation IDs, input hashes
when available, lengths in metres and dimensionless mean ratios.
The schema is `fullmag.local-mesh-measurements.v1`.

## Compare the same section before and after a build

1. Open the object's **Mesh → Refinement & Fields** with a built Tet4
   volume. Select a rule with a center or choose a Woodpile crossing.
   For a **Woodpile shell**, the measurement tools appear under the
   current region preview and use the object center. You can measure
   the built volume with **Cap sizing** selected, even without regions.
   Check **Section normal** (X, Y or Z). The plane passes through the
   active center, selected crossing or object center in world coordinates.
2. Optionally enable **Line probe**. Enter distinct **From** and **To**
   coordinates in nm. For a wall, draw a short segment across it. For
   a gap, cross both neighbouring surfaces.
3. Choose **Pin section A**. Check the plane coordinate, intersected
   cell count and generation. **Hide controls** frees the view while
   keeping the section visible. **Show controls** restores your entries
   and measurements. **Replace A** replaces the reference on success.
4. Edit the size rule, apply it and rebuild. With a new, current mesh
   for the same object, choose **Compare B**. This reuses the saved
   plane and probe, even if the geometry moved.
5. Under **Show**, switch between **A**, **B** and **Overlay**. Compare
   the edge pattern across the neck or wall. **Clear sections** removes
   both cuts. Keep the viewport open for this comparison.

The line probe reports successive lengths and cell counts for **Air**,
each material marker and **Outside**. It needs complete cell markers.
If the segment runs along a shared face, offset it slightly and pin the
section again. Counts depend on the chosen line. Sample several places
along a curved wall.

Wait for the current mesh before pinning or replacing a section. If a
probe or scan fails, the previous pair stays pinned. Adjust the probe
and retry. The error describes the last attempt.

The label next to a saved cut describes the geometry of that mesh.
**Linear** uses the four corner vertices. **Q2** includes the stored
edge points on the material and air cells. The display samples each
face edge in eight steps. Very shallow crossings can be hard to see.
For a length, use the probe readout. It refines the intersections with
the curved faces independently of the drawing. Each interval counts
distinct original tetrahedra. One curved cell can appear in separate
intervals. Move the probe away from grazing contact before interpreting
very short intervals.

For a neck, a coating or a narrow gap, turn on **Scan for minimum
thickness**. Point the probe through the wall, extend its ends past
both boundaries and select a different axis under **Shift along**.
Set the full **Span** in nm, an odd number of probes from 3 to 33
and the cell **Marker** (0 for air). The middle line is the original
probe. The remaining lines are equally spaced on either side.

The length list describes the middle line. The viewport highlights
the shortest complete interval of the chosen marker across the scan.
Check how many probes crossed it and how many intervals were clipped.
A missing interval gives no thickness. Repeat with closer spacing
and check the direction of the probe. An oblique line can overestimate
wall thickness and the smallest sampled chord can miss a narrower neck.
**Compare B** keeps the original sampling positions and marker. Check
that the marker still identifies the same material after a geometry edit.

Sections and probes require tetrahedral volume connectivity. A surface
preview alone cannot supply it. The viewer limits a section to 100,000
intersected cells, a Q2 cut to 1,000,000 line segments and a probe to
100,000 intersections. Choose a smaller
cut or a shorter line if you reach a limit. Use **Cancel cut** to stop
a lengthy calculation. A failed cut retains the previous result.

## Check overall quality

Open **Mesh → Quality Gates**. Check for inverted or degenerate elements
and inspect the minimum and lower percentiles as well as the mean.
Hover over size bins to locate affected cells in the viewport. Review
the worst elements and their locations. Where available, **Refine worst
region** requests a shared-domain refinement. Check the resulting
generation and quality distribution again.

Check the raw report for exact values, the applied size field and any
change of meshing strategy.

```{image} /_static/images/ui/explorer-jobs-and-diagnostics-tabs.png
:alt: Explorer Diagnostics tab opened alongside the Jobs tab showing Problem, Health, Capabilities, Solver, Mesh, Frequency Domain, and Performance nodes
:align: center
:width: 100%
```

Compare part and region counts under **Mesh → Regions And Mesh Parts**.
For a swept film, also check the generated topology and layer count in
the thin-film diagnostics. Finally, repeat the solve with finer meshes
and compare a physical quantity such as a resonance frequency. Repeat
until the change is small enough for your study.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshQualitySpec.tsx` | `MeshQualityInspectorSpecPanel` | Declarative mesh quality route and scope presentation |
| `apps/control-room/src/modules/inspector/panels/MeshQualityStatisticsView.tsx` | `MeshQualityStatisticsView` | Distributions and quality presentation |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshSizeFieldSpec.tsx` | `MeshSizeFieldsInspectorSpecPanel` | Field status and report availability |
| `apps/control-room/src/modules/inspector/inspectors/mesh/LocalMeasurementView.tsx` | `LocalMeasurementView` | Comparison, weak groups and export |
| `apps/control-room/src/modules/viewport-3d/layers/MeshSections.tsx` | `SectionControls` | Section and line probe controls |
| `apps/control-room/src/modules/viewport-3d/layers/localMeshSection.ts` | `sectionMesh` | Compare complete intervals on a saved plane |
| `apps/control-room/src/modules/viewport-3d/layers/quadraticMeshSection.ts` | `quadraticQuery` | Apply the quadratic geometry to sections and probes |
| `packages/fullmag-py/src/fullmag/mesh_diagnostics.py` | `measure_hits` | Local Tet4 measurements and coverage |
