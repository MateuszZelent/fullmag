# Frontend v2 Specification Index

**Status:** Proposed architecture
**Date:** 2026-05-11
**Decision record:** `docs/adr/0013-frontend-v2-module-kernel.md`

Frontend v2 is a clean control-room frontend line for Fullmag. It retires the old `apps/legacy_web` architecture as a reference source and builds a new modular app root under `apps/control-room`.

This is not a second Fullmag product and not an FDM/FEM fork. It is one browser control room, one v2 resource-first API contract, one command vocabulary, one module kernel, and replaceable modules mounted into stable slots.

## Reading Order

1. `00-executive-summary.md` - why v2 exists and what is excluded.
2. `01-module-kernel-architecture.md` - kernel, manifests, slots, module lifecycle, events.
3. `02-module-catalog.md` - canonical module list and responsibilities.
4. `03-api-integration-layer.md` - OpenAPI v2, typed client, resource hooks, realtime invalidation.
5. `04-state-management.md` - store ownership and server-state boundaries.
6. `05-viewport-architecture.md` - viewport family overview.
7. `10-shell-menu-and-navigation.md` - app chrome, main menu, workspace modules.
8. `11-explorer-view.md` - explorer tree model and selection behavior.
9. `12-ribbon-toolbar-command-system.md` - ribbon, toolbar, command palette, shortcuts.
10. `13-inspector-and-property-editing.md` - inspector registry, transactions, validation.
11. `14-viewport-3d-module.md` - 3D viewport internals and WebGL lifecycle.
12. `15-viewport-2d-module.md` - 2D analysis surfaces and superseded live viewport notes.
13. `16-charts-analysis-module.md` - charts, analysis, scalar histories.
14. `17-performance-memory-profiler.md` - rendering, memory, profiling, budgets.
15. `18-testing-quality-gates.md` - required verification gates.
16. `19-feature-flags-module-lifecycle.md` - enable/disable, rollout, sunset rules.
17. `20-agent-governance.md` - rules for agents working on frontend v2.
18. `21-cutover-acceptance.md` - acceptance criteria before disabling legacy.
19. `22-implementation-plan.md` - phased build plan.
20. `23-per-object-visualization-control.md` - per-object and airbox visualization registry shared by ribbon, explorer, inspector, 3D viewport, and future 2D views.
21. `24-geometry-object-authoring-lifecycle.md` - end-to-end plan for adding scene objects, primitive display fallback, mesh rebuild synchronization, and explorer/ribbon/inspector/viewport integration.
22. `25-viewport-3d-field-data-architecture.md` - production field-data contract for scalar surfaces, vector glyphs, colorbars, scoped requests, worker builds, and no-duplicate shader/vector payloads.
23. `26-viewport-3d-surface-field-projection.md` - diagnostic projection modes for 3D surface shader coloring, including raw nodal, flat surface-face, and thickness-average views.
24. `33-ui-glossary.md` - user-facing vocabulary (Universe/Airbox, Compute Study/Compute Fields/Run stage/Solve, Relax/Minimize), label rules, disabled reasons, empty-state CTAs and command feedback states.
25. `34-export-3d-models.md` - shared 3D model export contract (`.glb`, `.gltf`, `.vtu`, `.pvd` / `.vtu.zip`) across Control Room (`apps/control-room/src/shared/export-3d`) and Python (`fullmag.export3d`).
26. `35-topological-excitation-analysis-and-pptx-export.md` - magnetic textures data, monitoring, spectroscopy, and ECMA-376 `.pptx` provenance contracts (split into 6 modular Stage 3 plugins per `36-analyze-studio.md`).
27. `36-analyze-studio.md` - Modular Analyze Studio (instances, 2-icon left rail, unified Inspector, Target Scope, Analytical Model Library, v2 persistence, and legacy migration).

## Analyze Studio

Start with [36 — Analyze Studio](36-analyze-studio.md) for the implemented
modular workflow, module catalog, shared analytical models, Target Scope, and v2
document persistence. The [migration plan and acceptance evidence matrix](../../architecture/analyze-studio-masterplan.md)
tracks Stage 1A–4 verification results, explicit `unsupported` / `NOT VERIFIED`
boundaries, and legacy evaluator retention rules.

- [16 — Chart ownership](16-charts-analysis-module.md) separates Analyze, Live Charts and Quick Chart.
- [32 — Hybrid A+B](32-results-analysis-feature-modules.md) documents the historical plugin baseline (monolithic `analysis.postprocess` retired from active UI in Stage 4; legacy IDs and `/v2/analysis/postprocessing/...` routes remain supported for read/migration).
- [35 — Magnetic textures](35-topological-excitation-analysis-and-pptx-export.md) defines the texture data, monitoring and report contracts preserved across the 6 modular texture plugins.

## Authority

These docs are subordinate to the physics notes, `ProblemIR`, `docs/specs/resource-first-control-room-api-v2.md`, and `docs/adr/0011-resource-first-api.md`. If frontend v2 needs an API shape that is not in OpenAPI v2, the frontend does not invent it locally; the API contract is updated first.

## Non-Goals

- No rewrite of physics semantics in the UI.
- No direct component networking.
- No screen-shaped API endpoints.
- No permanent dual frontend deployment.
- No microfrontend package system unless a future ADR proves the need.
- No copying legacy god contexts, normalization pipelines, mutable singleton diagnostics, or always-on render loops.
