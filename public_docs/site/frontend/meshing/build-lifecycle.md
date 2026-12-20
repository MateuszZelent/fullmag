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

| Action | What happens |
|---|---|
| **Revert** | Discards the current draft. Previously saved settings stay in effect. |
| **Apply Object Policy** | Saves local settings and marks the old object report and mesh as out of date. |
| **Apply Airbox Policy** | Updates the exterior domain and marks the shared mesh as out of date. |
| **Save & Build Grid** | Recomputes the FDM cells (`grid.build-fdm`). |
| **Build Mesh** for an FEM object | Builds the selected object (`mesh.build-selected`). |
| **Build Shared-Domain Mesh** | Builds a conforming FEM mesh across the domain (`mesh.build-shared-domain`). |

Follow the request in **Jobs**. If the build succeeds, open the
{doc}`quality report <quality-and-reports>`. If it fails, check **Problems**
and compare the revision of the last successful mesh with the current
model before trying again.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/kernel/authoring/geometryLifecycleCommandContributions.ts` | `GEOMETRY_LIFECYCLE_COMMANDS` | Registered build actions and lane gates |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshRootSpec.tsx` | `MeshRootInspectorSpecPanel` | FDM grid build and FEM shared-domain rebuild triggers |
| `apps/control-room/src/modules/inspector/inspectors/mesh/MeshBuildHistorySpec.tsx` | `MeshBuildsInspectorSpecPanel` | Current vs. latest-successful mesh build history |
| `apps/control-room/src/modules/inspector/panels/mesh-details/ObjectMeshSpecPanel.tsx` | `ObjectMeshInspectorSpecPanel` | Object mesh policy Apply and invalidation |
