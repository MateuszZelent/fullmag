---
title: Control Room Architecture
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-architecture-ui-architecture)=
# Control Room Architecture

Control Room shares a session with the Python client. Changing the camera
affects only your view. Applying a change to the model updates the scene for
every client using that session.

## Follow an edit

1. Select an object in **Model**. The inspector uses the object's stable
   `object_id`. Renaming it leaves its physics settings unchanged.
2. Edit a value in a staged form. **Apply** sends the draft with the scene
   revision that the form loaded. A conflicting Python edit can make that
   revision stale.
3. The server reports a new revision. Resource hooks refresh the affected
   data. A geometry edit can require a new mesh before the next solve.

The shell and shared API live under `apps/control-room/src/kernel/`.
Features under `src/modules/` register panels and commands through module
manifests. The same selection can drive the explorer, inspector and viewport.

## Display fields and modes

The 3D viewport uses Three.js and React Three Fiber. It can reuse element
connectivity while field samples change. A worker computes FDM surface
colors so the browser can still respond while a new frame is prepared.
The 2D view shows sections through the sample. ECharts plots time traces
and spectra.

**Analyze → Eigensolve** reads an `eigen_spectrum` from the active study or
a saved run. Select a mode to view its profile in 2D or 3D. A comparison can
show two profiles side by side. The vector cache uses the available session,
run, stage and field identifiers as well as the mode ID. This matters when
two studies both have a mode numbered zero.

See {doc}`../frontend/visualization/index` for controls and
{doc}`../tutorials/eigensolve` for the Python outputs needed to inspect modes.

## Source-code index

| Claim | Repository path | Stable symbol |
|---|---|---|
| Spectral datasets and available views | `apps/control-room/src/modules/analysis-eigensolve/eigensolveAnalysisPlugin.tsx` | `eigensolveAnalysisPlugin` |
| Mode cache identity | `apps/control-room/src/modules/analysis-eigensolve/bulkModeLoader.ts` | `buildModeVectorCacheKey` |
| Module and slot contracts | `apps/control-room/src/kernel/types.ts` | `ModuleManifest`, `SlotId` |
| Actual Inspector manifest | `apps/control-room/src/modules/inspector/manifest.ts` | `inspectorManifest` |
| HTTP resource facade | `apps/control-room/src/kernel/api/ControlRoomApi.ts` | `ControlRoomApi` |
| WebSocket transport | `apps/control-room/src/kernel/realtime/RealtimeClient.ts` | `RealtimeClient` |
| Event-to-resource invalidation | `apps/control-room/src/kernel/realtime/RealtimeInvalidationBridge.ts` | `RealtimeInvalidationBridge` |
| Resource revision ownership | `apps/control-room/src/kernel/resources/ResourceInvalidationController.ts` | `ResourceInvalidationController` |
| FP64 field decoding | `apps/control-room/src/kernel/api/codecs/fieldVectorCodec.ts` | `decodeFieldVector` |
| Persistent session error store | `apps/control-room/src/kernel/diagnostics/sessionErrorStore.ts` | `useSessionErrors` |
| Off-main-thread FDM scalar colors | `apps/control-room/src/modules/viewport-3d/hooks/useViewport3DFdmSampledScalarColors.ts` | `useViewport3DFdmSampledScalarColors` |
