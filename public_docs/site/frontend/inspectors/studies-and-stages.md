---
title: Study Authoring, Stages & Interactive Re-Execution
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-frontend-inspectors-studies-and-stages)=
# Study Authoring, Stages & Interactive Re-Execution

Use **Study** to choose when to run and which stages to include. Under
**Execution**, select the engine, device and precision. If you choose
`auto`, check the resolved settings before you compare runs.

```{image} /_static/images/ui/inspector-study-stages-and-rerun.png
:alt: Study Stage Hysteresis inspector displaying Study pipeline scope, stage identity metadata, completed execution revision, and valid stage authoring card
:align: center
:width: 100%
```

## Set up the stages

Select **Stages** to see the execution order. Open an individual stage
to edit its settings. For example, put relaxation before an eigensolve
when the initial magnetization still needs to settle. Select **Relax
stage** as the equilibrium source for the eigenmodes.

| Stage | What to check |
|---|---|
| `relax` | Relaxation algorithm, torque/energy tolerance, stage initial state, convergence readout |
| `run` | Integration duration, time step / solver scheme, wall-clock runtime |
| `hysteresis` | Field sweep schedule, min/max $B$, step count, per-branch relaxation threshold, `Supervisor & Nucleation Control` mode (`Off` / `Auto` / `PBC Realistic` / `Custom`), snapshot history |
| `eigenmodes` | Mode count, target, equilibrium, damping, boundary conditions and wave vectors |
| `frequency_response` | Driven harmonic frequency sweep bounds, damping/excitation binding, FMR response curve |
| `fft_response` | Sampling rate, window/detrending, excitation source reference |
| `add_field_drive` | Dynamic field-drive binding at a specific point in the stage sequence |
| `mask_field_drive` | Masked regional field-drive excitation binding within the stage sequence |
| `antenna_field_solve` | Read-only pipeline reference pointing back to the canonical antenna definition |
| `table_autosave` / `autosave` | Table observable sampling intervals and spatial field snapshot cadence |
| `save_state` | State checkpoint artifact key |
| `change_device` | Runtime compute device switch (`cpu` / `gpu`) between stages |

### Choose the mechanical model

Open **Mechanics** on a Run or Relax stage. Leave the mode inherited to use
the study settings. Selecting **None** disables mechanics only on this stage.
A prescribed strain affects the magnetic system without solving for displacement.
Quasistatic elasticity solves force balance. To propagate waves, use a Run
stage with elastodynamics and check the mechanical time step in seconds.

For FEM generalized alpha, the high-frequency spectral radius controls
damping introduced by the time integrator. The default is 0.8. A value of 1
removes high-frequency numerical damping, and 0 gives the strongest damping.
Viscous material losses have separate settings. For FDM, keep automatic grid selection unless the
model needs the four-grid Lebedev discretization on the reference CPU.

For coupled eigenmodes or frequency response, turn on mechanics, choose the
mechanical damping policy and check the source of the equilibrium displacement.
If you changed the geometry, material or loads, recompute the equilibrium
before reusing it for the spectrum.

## Apply changes and run again

1. Select the initial state for the stage. Check whether it comes from
   the previous stage, a saved result or a texture on the object or region.
2. Review the draft, then choose **Apply**. Use **Revert** to discard it.
   Resolve missing dependencies before starting the run.
3. Check the compute scope. With **Wait for Compute**, start the run
   explicitly. With **Auto-run on Apply**, applying can start a calculation.
4. Check the results for the stage you ran. If the scene, solver settings or
   domain changed between applying and computing, review the new settings
   before retrying.

```{image} /_static/images/ui/inspector-panel-draft.png
:alt: Staged Geometry inspector showing STATE modified badge, Revert and highlighted Apply buttons, and Draft ready to apply bar
:align: center
:width: 100%
```

Use **Recovery** to inspect available checkpoints. A stage imported from
a Python script may have a fixed identifier or read-only settings. Edit
the original script for options without a dedicated editor.

See {doc}`/tutorials/control-room-pbc-hysteresis-supervisor` for a worked
2D-PBC hysteresis and supervisor walkthrough, {doc}`/tutorials/eigensolve` for
a periodic strip, and {doc}`analysis-and-frequency-domain` for the resulting
spectrum.

## Source-code index

| Responsibility | Repository path | Stable symbol |
|---|---|---|
| Study overview, run control & pipeline | `apps/control-room/src/modules/inspector/inspectors/study/StudyRootSpec.tsx` | `StudyRootInspectorPanel` |
| Study execution profile & lane intent | `apps/control-room/src/modules/inspector/inspectors/study/StudyExecutionSpec.tsx` | `StudyExecutionInspectorPanel` |
| Study stages manager | `apps/control-room/src/modules/inspector/inspectors/study/StudyStagesSpec.tsx` | `StudyStagesInspectorPanel` |
| Study global backend/device/precision model | `apps/control-room/src/modules/inspector/panels/StudyGlobalAuthoringModel.ts` | `createStudyGlobalDraft`, `buildStudyGlobalMergePatch` |
| Stage form editor & validation | `apps/control-room/src/modules/inspector/panels/StudyStageDraftEditor.tsx` | `StudyStageDraftEditor` |
| Stage Apply & Re-Run transaction pin | `apps/control-room/src/modules/inspector/panels/studyStageApplyAndRun.ts` | `executeStageAfterApply` |
| Initial-state resolution model | `apps/control-room/src/modules/inspector/panels/stages/StageInitialStateSelector.model.ts` | `stageResultInitialState` |
