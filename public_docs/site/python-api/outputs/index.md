---
title: Outputs
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-outputs-root)=
# Outputs

Choose outputs for the questions you want to answer. A scalar trace is enough to plot energy against time. To inspect a vortex core or mode profile, save the spatial field as well.

| Goal | Request |
|---|---|
| Follow a quantity over time | Choose a {doc}`field or scalar <fields-and-scalars>` and set an {doc}`autosave` interval. |
| Inspect a region or component | Select it with a {doc}`quantity handle <quantities>`. |
| View modes in Control Room | Save the {doc}`spectrum and selected mode vectors <modes-and-spectra>`. For a wave-vector path, save the dispersion too. |
| Analyse a driven response | See {doc}`dispersion-and-response` for `fm.SaveResponse` and `study.stages.fft_response(...)`. |
| Inspect a plane | Use a {doc}`snapshot or monitor <snapshots>` to record a slice, slab average or projection. |

Use `study.storage(...)` to choose the output directory and how to handle
existing data. On its own it saves nothing: request a field with `study.save(...)`,
a table with `study.tableautosave(...)`, or set an {doc}`autosave` policy.
See {doc}`../runtime/artifacts` for the files on disk.

## Analyse or export a result

`fullmag.analysis` includes `fft_from_trace`, `psd_from_trace`,
`fit_lorentzian_linewidth` and `track_vortex_core`. Use
`compare_relaxed_states` to compare configurations. For 3D output,
`fullmag.export3d` writes glTF/GLB and ParaView VTU/PVD files and
provides `export_mode_animation_3d` for complex mode profiles.

## Small nonlinear reference problems

For a small conservative system, `solve_conservative_orbit` in
`fullmag.analysis.nonlinear_eigenmodes` accepts a field function in A/m,
a periodic seed of shape `(phase, spin, 3)` and a frequency estimate in
rad/s. Check `relative_llg_residual` on the returned orbit.

`LayeredFilmField` in `fullmag.analysis.nonlinear_spin_wave_film` supplies
an effective field for a travelling wave in a layered film. Give the
layer intervals in metres and the in-plane wave vector in rad/m.
For a full FEM calculation, follow the {doc}`spectral tutorial <../../tutorials/eigensolve>`.

```{toctree}
:maxdepth: 1

fields-and-scalars
quantities
modes-and-spectra
dispersion-and-response
snapshots
autosave
```
