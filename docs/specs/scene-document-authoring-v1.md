# SceneDocument Authoring v1

## Status

Draft

## Goal

`SceneDocument` v1 is the canonical control-room authoring document for geometry, material
assignment, magnetization initialization, study defaults, and editor metadata.

It replaces `script_builder` and `model_builder_graph` in the public live-session payload.

Model tree nodes, inspector panels, and authoring ribbons are projections over this document and
its narrow semantic subresources. They do not define a second persisted physics model.

## Version

- Document version string: `scene.v1`
- Revision field: monotonic `u64`, incremented by the API when the live scene is updated

## Top-level shape

```json
{
  "version": "scene.v1",
  "revision": 3,
  "scene": {},
  "universe": null,
  "objects": [],
  "materials": [],
  "magnetization_assets": [],
  "current_modules": {
    "modules": [],
    "excitation_analysis": null
  },
  "study": {},
  "outputs": {},
  "editor": {}
}
```

## Fields

### `scene`

- metadata for the authored scene
- `id` and `name` are authoring identifiers only

### `universe`

- same semantic universe contract already used by the study authoring path
- optional in v1

### `objects`

Each `SceneObject` contains:

- `id`
- `name`
- `geometry`
- `transform`
- `material_ref`
- `region_name`
- `magnetization_ref`
- `mesh_override`
- `visible`
- `locked`
- `tags`

`transform` serializes only:

- `translation`
- `rotation_quat`
- `scale`
- `pivot`

Editor-local transform space such as local/world stays in `editor`, not in physical object
semantics.

### `materials`

Each material asset contains:

- `id`
- `name`
- `properties`

`properties` carries the current material subset already supported by the builder-driven workflows:
`Ms`, `Aex`, `alpha`, and optional `Dind`.

### `magnetization_assets`

Supported `kind` values in v1:

- `uniform`
- `random`
- `file`
- `sampled`
- `preset_texture`

Each asset stores:

- source/value payload fields needed by the current executable paths
- `mapping`
- `texture_transform`

Concrete authoring examples:

- object magnetization "uniform" maps to `kind = "uniform"` and `value = [mx, my, mz]`
- object magnetization "vortex" maps to `kind = "preset_texture"`,
  `preset_kind = "vortex"`, and `preset_params`

Default migration values:

- `mapping.space = "object"`
- `mapping.projection = "object_local"`
- `mapping.clamp_mode = "clamp"`
- identity `texture_transform`

### `current_modules`

Stored as a top-level module block with:

- `modules`
- `excitation_analysis`

### `study`

Stored study defaults:

- `exchange_enabled`
- `demag_enabled`
- `demag_realization`
- `solver`
- `mesh_defaults`
- `stages`
- `initial_state`

`exchange_enabled` and `demag_enabled` are global active effective-field term switches. A disabled
term must project to absence from canonical `ProblemIR.energy_terms`; it is not a per-object
interaction mask.

### `outputs`

Reserved authoring container. In this slice it round-trips but does not expand executable coverage.

### `editor`

Editor-only metadata such as selection and gizmo mode. This block must not leak into `ProblemIR`.

## Projection rules

### `SceneDocument -> ScriptBuilderState`

- object transform translation is flattened into builder `geometry_params.translation`
- material and magnetization refs are dereferenced into per-geometry builder payloads
- study/current-module fields project directly to their existing builder counterparts

### `SceneDocument -> ProblemIR`

In v1 the execution path remains:

1. `SceneDocument -> ScriptBuilderState`
2. builder-compatible overrides for canonical rewrite
3. Python canonical rewrite / load
4. canonical `ProblemIR`

This keeps the public `ProblemIR` wire shape unchanged while making `SceneDocument` the authoring
source of truth.

## Live API changes

- `GET /v1/live/current/authoring/scene` returns `SceneDocument`
- `PUT /v1/live/current/authoring/scene` replaces `SceneDocument`
- `PATCH /v1/live/current/authoring/scene` applies coarse scene-level patches
- `POST /v1/live/current/authoring/transactions` commits semantic authoring transactions against
  the same scene revision
- websocket `session_state` continues using the same event kind, but the payload now contains
  `scene_document`
- `script_builder` and `model_builder_graph` are removed from the public payload
- `POST /v1/live/current/authoring/script/sync` derives its input from `SceneDocument`, not from a
  manually mutated public builder payload
- narrow routes such as `authoring/model/materials/:material_id` or
  `authoring/model/magnetization-assets/:asset_id` are allowed only as projections over the same
  canonical scene state

## Validation

The API must reject:

- unsupported `version`
- duplicate object/material/magnetization ids
- objects referencing missing `material_ref`
- objects referencing missing `magnetization_ref`
- unsupported v1 magnetization kinds

## Explicit non-goals for v1

- no texture gizmo
- no procedural/composite magnetization authoring
- no hierarchy or parenting
- no undo/redo
- no direct `ProblemIR -> SceneDocument` reconstruction contract

## Obecność `study.pbc` przy synchronizacji skryptu

Adapter rozróżnia trzy stany: brak pola zachowuje PBC istniejącego skryptu,
jawne `null` usuwa PBC, a wartość ustawia zadane osie i politykę demag.
Brak pola w starszym dokumencie pozostaje brakiem po serializacji i nie
tworzy nadpisania `pbc`. Dokument utworzony z buildera zapisuje jawny stan,
również `null` dla modelu bez PBC. Typ JSON wartości pozostaje bez zmian.
Walidacja polityki fizycznej dotyczy wyłącznie obecnej wartości.

---

## Bidirectional Python script authoring, direct lowering, and paired undo (ADR 0090)

- Governing ADR: [`docs/adr/0090-bidirectional-python-script-authoring-and-surgical-sync.md`](../adr/0090-bidirectional-python-script-authoring-and-surgical-sync.md)
- Implementation status (2026-12-01): **target contract (planned across Plans B–D)**. Public `/v1/live/current/...` paths listed in the historical v1 section above were already superseded by `/v2/sessions/current/...` (`docs/specs/resource-first-control-room-api-v2.md`); `direct_problem.py`, `S2_applied`, the 32-revision ring buffer, and paired undo are planned work until verified by their respective plan gates.

### Direct `SceneDocument -> ProblemIR` lowering and unified `StatementIR`

To eliminate the two temporary-file `exec()` hops and duplicated renderers in legacy `script_builder.py`, `packages/fullmag-py/src/fullmag/runtime/script_builder/` splits into a modular domain package centered on one normalized `AuthoringDoc`:

1. **`SceneDocument -> AuthoringDoc -> direct_problem.py -> LoadedProblem -> ProblemIR`:** Materializes `LoadedProblem` directly in memory inside `world.scoped_world_state(...)` (zero temp files, zero `exec()`), preserving all `world._build_problem` invariants and guarded by CI parity tests against `load_problem_from_script(render_scene_document_as_script(scene)).to_ir()`.
2. **`AuthoringDoc -> domains/* -> StatementIR -> render.py`:** Feeds both canonical script export and `render_domain_fragment(domain, payload, surface, style_hints)` across 100% of Fullmag domains so structural surgical insertions share one emitter.

### Server-owned `S2_applied` and 32-revision `SceneDocument` ring buffer

The active session in `fullmag-api` maintains two bounded structures alongside the live `SceneDocument` (`scene.v2`, monotonic `revision: u64`):

- **`S2_applied` (`AppliedScriptSnapshot`):** Stores `{ source, source_sha256, scene_revision, bindings, unpatched_scene_drift }` together with monotonic `script_revision: u64`. Surgical patches applied from UI transactions keep `S2_applied` synchronized with `SceneDocument` (`IN_SYNC`) so `Compute` can execute exact user script bytes directly (ADR 0090 Option 1A). If a UI change targets an Option-A-protected expression, loop, helper, or `**kwargs` call, `unpatched_scene_drift` flips to `true` (`SCENE_AHEAD_UNPATCHED`) until resolved in script or explicitly overridden.
- **32-revision `SceneDocument` ring buffer (`scene_history`):** Retains up to the latest 32 committed `SceneDocument` revisions in session memory (`~2–5 MiB`) so `POST /v2/sessions/current/model/script/patch` can compute exact server-side diffs between `S2_applied.scene_revision` and any recent `target_scene_revision`.

### Paired Scene + Script undo (`AuthoringHistoryController`)

While historical `SceneDocument` v1 listed undo/redo as a v1 non-goal, bidirectional authoring requires paired reversible history:

- **Level 1 (Editor / Command Inspector -> Buffer):** Handled inside CodeMirror's transaction stack (`userEvent: "inspector.patch"` for Inspector edits, ~300 ms slider coalescing), without mutating `SceneDocument` until `Apply` (or hybrid fast-path commit when `IN_SYNC`).
- **Level 2 (Committed Scene + Script history):** `AuthoringHistoryController` keeps a bounded stack (50 entries, `<1 MiB`) of `{ scene_before, scene_after, script_before, script_after, source }`. Undo/redo dispatches an atomic server-side paired restore via `POST /v2/sessions/current/model/script/restore` accepting `{ expected_scene_revision, expected_script_revision, target_scene_revision | scene_document, applied_source, applied_source_sha256, bindings? }`. The server verifies optimistic concurrency (`409` on revision mismatch) and run-lock rules (`409 accepted_execution_input_locked` during active runs), atomically restores BOTH `SceneDocument` (`S3`) and exact historical `S2_applied` bytes WITHOUT re-executing Python, bumps `scene_revision` + `script_revision`, and emits thin WS invalidation (`SceneDocument` + `Script`), keeping comments, formatting, and custom code intact.
