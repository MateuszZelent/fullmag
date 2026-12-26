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
published domain before starting the study.

```{image} /_static/images/ui/explorer-jobs-and-diagnostics-tabs.png
:alt: Explorer Diagnostics tab opened alongside the Jobs tab showing Problem, Health, Capabilities, Solver, Mesh, Frequency Domain, and Performance nodes
:align: center
:width: 100%
```

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/kernel/authoring/geometryLifecycleCommandContributions.ts` | `GEOMETRY_LIFECYCLE_COMMANDS` | Registered build actions and lane gates |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | FDM grid build and FEM shared-domain rebuild triggers |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshBuildHistorySpec.tsx` | `MeshBuildsInspectorSpecPanel` | Current vs. latest-successful mesh build history |
| `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | Object mesh policy Apply and invalidation |
| `apps/control-room/src/kernel/resources/meshPolicyResourceCache.ts` | `saveObjectPolicyWithReadback` | Confirmation after an interrupted save |
