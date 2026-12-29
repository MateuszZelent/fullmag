---
title: Product architecture
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: docs/specs/fullmag-application-architecture-v2.md
---

(public-docs-architecture-product)=
# Product architecture

Consider a film that you relax before calculating its resonances. The
relaxation produces the magnetic state for the next stage. The eigenmode
calculation uses that state to find the frequencies and spatial patterns of small oscillations.

## From model to result

1. **Define the film.** In Python, `fm.study(...)` collects geometry, material,
   interactions and stages. In Control Room, the inspector applies edits to
   the scene. You can export the model as a Python script.
2. **Check the request.** FullMag describes the problem in `ProblemIR`.
   The planner checks that the solver supports the mesh, interactions,
   precision and device together.
3. **Run the stages.** The runtime executes the plan in a session. If the
   equilibrium fails the checks required by the next stage, inspect the
   relaxation before changing eigenvalue tolerances.
4. **Inspect the output.** A frequency table lets you locate a resonance.
   To see where the magnet moves, request the corresponding mode profile.
   Check the run's {doc}`provenance` when comparing results.

Try the {doc}`eigensolve tutorial <../tutorials/eigensolve>` for a case
with a known equilibrium. See {doc}`../getting-started/interactive-python`
to control a session from a notebook.

## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/world.py` | `StudyBuilder` | stage-first public authoring and capture |
| `packages/fullmag-py/src/fullmag/live/_session.py` | `LiveSession` | interactive live Python HTTP/WebSocket bridge |
| `crates/fullmag-cli/src/main.rs` | `main` | local/container launcher entry point |
| `crates/fullmag-ir/src/lib.rs` | `ProblemIR` | canonical backend-neutral problem representation |
| `crates/fullmag-plan/src/lib.rs` | `plan` | validation and dispatch planning for the physical problem |
| `crates/fullmag-runner/src/artifact_pipeline.rs` | `ZarrFieldMetadataBatch` | batched scientific artifact persistence |
| `apps/control-room/src/kernel/api/ControlRoomApi.ts` | `ControlRoomApi` | typed browser API facade |
