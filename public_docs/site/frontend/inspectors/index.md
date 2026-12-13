---
title: Semantic Inspectors
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-root)=
# Semantic Inspectors

Selecting an object, stage, mesh, or result opens its matching inspector. Inspectors use typed
controls, SI-aware inputs, and validation for the selected resource. Some changes are drafts that
you apply or revert. View settings can update immediately, and result inspectors are read-only.

```{image} /_static/images/ui/inspector-panel-draft.png
:alt: Staged Geometry inspector showing STATE modified badge, SI Size X edit, active Revert and Apply buttons, and Draft ready to apply footer
:align: center
:width: 100%
```

## When changes take effect

- **Drafts.** Press **Apply** (`Ctrl+Shift+Enter`) to save your edits or
  **Revert** to discard them. If Python changed the same object, check
  the new values before applying again.
- **View settings.** Camera and display options update the viewport as
  you edit them.
- **Commands.** Building a mesh or running a stage starts a separate job.
  Follow it in **Jobs**.

See {doc}`/frontend/capability-register` for the settings available in
the browser and those that require Python.

## Choose an inspector

```{toctree}
:maxdepth: 1

objects-and-materials
absorbing-boundaries
physics-antennas-and-transport
studies-and-stages
analysis-and-frequency-domain
```

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Selection-to-panel route catalog | `apps/control-room/src/modules/inspector/inspectorRouteCatalog.tsx` | `resolveInspectorRoute`, `INSPECTOR_ROUTES` |
| Panel registry resolver | `apps/control-room/src/modules/inspector/inspectorRegistry.tsx` | `resolveInspectorPanel` |
| Declarative inspector shell & template | `apps/control-room/src/modules/inspector/template/InspectorTemplate.tsx` | `InspectorTemplate` |
| Unit-aware scalar & vector draft rows | `apps/control-room/src/modules/inspector/template/PropertyRow.tsx` | `PropertyRow` |
| Staged / liveViewport / immediate session contract | `apps/control-room/src/modules/inspector/InspectorEditSession.tsx` | `useRegisterInspectorEditSession`, `inspectorActionState` |
| Optimistic revision reconciliation | `apps/control-room/src/modules/inspector/panels/objectEditAckReconciliation.ts` | `reconcileObjectEditAck` |
