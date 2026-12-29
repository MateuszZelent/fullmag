---
title: UI and Python Round-Trip
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-meshing-python-round-trip)=
# UI and Python Round-Trip

Choose **File → Save canonical copy as…** to export a study. Compare
the mesh settings in your Python script with the Inspector.

- Lengths in the script use metres. A blank or **Inherited** value
  leaves the parent setting in effect. Zero is meaningful for some fields,
  such as the transition distance. Local maximum sizes must be positive.
- An explicit **Custom object policy** keeps its values in the export, even
  when a value equals the generator default. Check the object's `mesh(...)`
  call after export. An **Inherited** policy uses the study's background
  settings and can still have local size rules.
- Control Room combines **Advanced policy JSON** with the form fields, then
  validates the result. For `swept_prism`, check the layer count and
  the transition to tetrahedra.
- `config` records what you asked for. `effective_config` includes
  the settings used after defaults and constraints are resolved. Compare
  the mesh report and digest to check which mesh a run used.

For a {doc}`Woodpile <woodpile>`, compare the axis spacing and half-height
in the script with the penetration displayed in the Inspector. After
reopening the study, check the object and rule IDs, coordinate frame,
contact state, per-crossing exclusions and overrides. Rebuild and compare
coverage. A saved rule describes the request. The measured edge lengths
belong to a specific mesh generation.

See {doc}`the Python local rule API <../../python-api/meshing/fem/local-rules>`,
{doc}`../../python-api/meshing/index` for Python calls and
{doc}`../../numerical-methods/meshing/index` for mesh generation.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `apps/control-room/src/modules/inspector/panels/airbox/airboxMeshPolicyDraft.ts` | `buildAirboxMeshPolicyReplaceRequest` | Validation of typed fields and advanced JSON |
| `apps/control-room/src/modules/inspector/panels/ObjectMeshPolicyPanelModel.ts` | `buildObjectMeshPolicyReplaceRequest` | Canonical object policy payload |
| `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/mesh_workflow.py` | `_study_geometry_mesh_configs` | Object policy in canonical Python |
