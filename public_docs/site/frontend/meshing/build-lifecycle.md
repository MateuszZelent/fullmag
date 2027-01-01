---
title: Mesh Build Lifecycle
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-build-lifecycle)=
# Mesh Build Lifecycle

**Apply** saves mesh settings. **Build** creates a grid or mesh from
the saved settings. After changing geometry or mesh settings, compare the
mesh revision with the current model before running a study.
Before changing the size near a defect, you can
{doc}`pin a reference section <quality-and-reports>` through it.

## Choose a build action

| Location | Action | Effect |
|---|---|---|
| Object → Mesh | **Apply** | Save the object's policy. An older mesh can become out of date. |
| Object → Mesh → Policy & Strategy | **Build Domain from Selection** | Rebuild the shared FEM domain. Selection identifies the policy under inspection. |
| Same panel with unsaved edits | **Apply & Build Domain from Selection** | Save the pending policy first. If saving fails, the build stops. |
| Object → Mesh → Policy & Strategy | **Build Shared-Domain Mesh** | Apply pending object edits and request a shared-domain build. |
| Airbox → Mesh → Parameters | **Apply Policy** | Save the exterior settings. Use **Build Shared-Domain Mesh** after saving. |
| Mesh ribbon | **Build** or **Build All** | Request a shared FEM build from the saved model. Apply Inspector edits first. |
| FDM grid settings | **Save & Build Grid** or **Build Structured Grid** | Recompute cells, masks and membership for the structured grid. |

A shared FEM build includes participating objects and the exterior
domain. Refining one crossing can change the mesh in neighbouring
volumes. Review the scope before confirming a rebuild. Cancelling a
build request leaves settings that were already saved in effect.

## Follow a second meshing attempt

If **Mesh Extraction** or **Quality Analysis** returns to **Gmsh Meshing**,
choose **Open Mesh Jobs** and check the active build. A single build can
try another 3D algorithm when a candidate mesh contains a degenerate
tetrahedron. Extraction and quality checks run again for the new mesh.
The elapsed time in a Gmsh activity message can restart at zero.

For a local rule on a conformal tetrahedral mesh, Delaunay and HXT can
optimize very thin elements before validation. This automatic repair runs
only when you have not selected an optimizer. A successful build records
`conformal_occ_local_tet_optimization` in the report. The size targets
and validation thresholds stay in effect.

If both algorithms fail the determinant check, the build stops with the
element details. Fullmag avoids an automatic third attempt with Frontal
because it can use substantially more memory. You can still select
Frontal explicitly.

Use **Observe current build** to follow the same request. A periodic
activity message can repeat while the generator is busy. It gives no
element count or estimate of time remaining. Before submitting another
build, check the command status and the latest successful generation
in **Mesh → Build History**.

If memory use keeps increasing, use **Copy summary** to record the
current build. To stop it, choose **Cancel build** when available and
wait for confirmation. Review the saved sizes, the transition distance
and the number of selected crossings before trying again. For a cost
comparison, {doc}`test one crossing <woodpile>` with a fixed radius.

## Check a mesh supplied by the script

When the viewport says **CAD preview**, **Points** samples the display
surface. A rounded end can have many more display points than a straight
side. **Shaded + Wireframe** can also hide edges between coplanar faces.
Use **Mesh → Statistics** to check whether the solver mesh is available.
A revision number alone does not establish that it has been published.

For a script that attaches a native archive with `study.domain_mesh(...)`,
keep the `.fullmag-mesh` file beside the script or in a subdirectory.

In a local FEM session, open **Files → Upload files…** and select the
script and its archive together if both belong in the same folder.
Choose **Bind script** on the Python file. Check the contents in **Code**
before choosing **Apply to Scene**. Binding opens the file for review.
If the file changed during the operation, keep a copy of any edits, then
bind the file again.

1. Choose **Mesh → Build All**. The build reads the saved cells, material
   markers and any quadratic edge points. It does not need a body
   `h_max` or start a solve.
2. Open **Mesh → Statistics → Open mesh overview** and check the counts.
   **Mesh → Regions And Mesh Parts** lists cells per object and for the
   air domain. Interfaces and the outer boundary are surfaces. Their
   face counts are separate from the volume element total.
3. In **Objects → Visualization** switch to **Shaded + Wireframe**.
   For a uniformly magnetized object select **Surface Coloring → Color
   source → Solid (plain material)** to make the shape easier to see.
   For a thin coating, inspect a section through a side and a rounded end.
4. If the file changes, repeat Build and open **Mesh file SHA-256** in
   **Build History** to compare the two file digests. An invalid archive, a marker mismatch or a
   conflicting geometry order stops the import.

To test local refinement, use a separate copy of the model with a
generated domain. Sizing rules do not change the cells in a supplied
archive. Keep the original file as a reference for comparison.

## Recover from a conflict or failure

If **Object mesh policy changed** appears, compare the draft revision
with the saved revision. **Revert** loads the newer settings and discards
the draft. **Keep draft** keeps the local values for review. A subsequent
**Apply** replaces the saved object policy with those values. Copy any
edits you need to preserve before replacing the policy.

After an interrupted save, Control Room can read back the object policy
to check whether it was saved. If the result is still uncertain, inspect
the saved values and revision before retrying. An unconfirmed response
does not establish that the server rejected the change.

Follow the request in **Jobs** and open **Mesh → Build History**. If
the build fails, check **Problems** and the failed phase. The viewport
can continue to show an older successful generation. Correct the cause,
rebuild and confirm that **Domain Mesh** is current before interpreting
{doc}`quality and local measurements <quality-and-reports>`.

A successful mesh build and a completed solve are separate events.
When comparing simulation results, check the mesh identity recorded
for each run. **Build + Study** builds the saved model and checks the
published domain before starting the study. If the command queue is still
updating after a build, the operation stays pending. When prompted, select
**Build + Study** again to check the same build. Control Room verifies
ownership of the published domain and checks for newer commands before
starting Compute. This check reuses the completed build.

```{image} /_static/images/ui/explorer-jobs-and-diagnostics-tabs.png
:alt: Explorer Diagnostics tab opened alongside the Jobs tab showing Problem, Health, Capabilities, Solver, Mesh, Frequency Domain, and Performance nodes
:align: center
:width: 100%
```

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py` | `build_geometry_only_mesh` | Archive validation, mesh generation and publication data |
| `crates/fullmag-api/src/live_geometry_mesh_build.rs` | `geometry_only_mesh_payload` | Domain source and object ownership for Build |
| `apps/control-room/src/kernel/runtime/buildStudyCommands.ts` | `createBuildStudyCommands` | Domain verification and pending Build + Study checks |
| `apps/control-room/src/kernel/authoring/geometryLifecycleCommandContributions.ts` | `GEOMETRY_LIFECYCLE_COMMANDS` | Registered build actions and lane gates |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | FDM grid build and FEM shared-domain rebuild triggers |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshBuildHistorySpec.tsx` | `MeshBuildsInspectorSpecPanel` | Current vs. latest-successful mesh build history |
| `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | Object mesh policy Apply and invalidation |
| `apps/control-room/src/kernel/resources/meshPolicyResourceCache.ts` | `saveObjectPolicyWithReadback` | Confirmation after an interrupted save |
| `crates/fullmag-api/src/live_geometry_mesh_build.rs` | `next_geometry_mesh_phase` | Return to generation on a meshing retry before publication |
| `apps/control-room/src/modules/footer/MeshJobsPanel.tsx` | `MeshJobsPanelView` | Active build, observation, summary and cancellation controls |
