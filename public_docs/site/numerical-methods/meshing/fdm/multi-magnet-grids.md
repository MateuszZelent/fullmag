---
title: "FDM multi-magnet grids"
description: "Per-magnet FDM grids and common convolution planning."
summary: "Native grids and demagnetization policy are lowered and fail closed before allocation when incompatible."
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
source_of_truth: "FDM schema, centered multilayer aligned embedding, XY-periodic multilayer FP64 CUDA PG-BB, face-coefficient exchange, and runner preflight"
---

(public-docs-numerical-methods-meshing-fdm-multi-magnet-grids)=
# FDM multi-magnet grids

(fdm-multi-magnet-grids-problem-statement)=
## Physical problem

`FDMGrid` sets the Cartesian spacing for each body. `FDMDemag` selects how the fields from those bodies are combined. The planner must find a compatible common convolution grid.

(fdm-multi-magnet-grids-governing-equations)=
## Governing equations

```{math}
:label: eq-fdm-multi-demag
\mathbf H_a=-\sum_b\mathcal N_{ab}*\mathbf M_b .
```

Each source layer $b$ contributes a field to target layer $a$. Here $\mathcal N_{ab}$ is the cross-layer demagnetizing tensor, and $*$ denotes spatial convolution. The sum adds the contributions from all source layers, and the minus sign gives the demagnetizing-field convention used by the runtime.

(fdm-multi-magnet-grids-symbols-and-si-units)=

## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\mathbf H_a$ | field on layer $a$ | $\mathrm{A\,m^{-1}}$ |
| $\mathcal N_{ab}$ | cross-kernel | $1$ |
| $\mathbf M_b$ | magnetization on layer $b$ | $\mathrm{A\,m^{-1}}$ |

(fdm-multi-magnet-grids-assumptions-and-validity)=
## Assumptions and validity

Names are non-empty and values are `FDMGrid`. With multiple magnets,
`strategy="single_grid"` is rejected; the executable strategy is
`multilayer_convolution`. Explicit `fftw` and `mkl` requests are unavailable in this build,
`rustfft` is the CPU realization, and `cufft` is the CUDA realization. Any explicit FFT
backend requires an active demag interaction.

`common_cell_size` is incompatible with explicit `mode="two_d_stack"`. For a 3-D plan, every
component must divide the corresponding common convolution extent into an integer cell count
within the planner tolerance; strict mode rejects a nonintegral ratio and does not round it.
Runner preflight additionally requires a compatible certificate, common grid, transfers, masks,
and memory accounting. This is not a convergence proof.

(fdm-multi-magnet-grids-python-api)=
## Python API

```python
# %%
import fullmag as fm
nm = 1e-9
study = fm.study("two-magnet-grid")
study.engine("fdm")
study.fdm(
    default_cell=(2 * nm, 2 * nm, nm),
    per_magnet={
        "free": fm.FDMGrid(cell=(2 * nm, 2 * nm, nm)),
        "reference": fm.FDMGrid(cell=(4 * nm, 4 * nm, nm)),
    },
    demag=fm.FDMDemag(
        strategy="multilayer_convolution",
        mode="two_d_stack",
        common_cells_xy=(256, 128),
        fft_backend="rustfft",
    ),
)
free = study.geometry(
    fm.Box(60 * nm, 40 * nm, nm).translate((-40 * nm, 0.0, 0.0)),
    name="free",
)
free.Ms = 800.0e3
free.Aex = 13.0e-12
free.m = fm.texture.uniform(1.0, 0.0, 0.0)
reference = study.geometry(
    fm.Box(60 * nm, 40 * nm, nm).translate((40 * nm, 0.0, 0.0)),
    name="reference",
)
reference.Ms = 800.0e3
reference.Aex = 13.0e-12
reference.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.demag()
study.stages.add_relax(stage_id="equilibrium", dt=5.0e-13, max_steps=1)
```

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `FDMGrid.cell` | `Sequence[float]` | required | $\mathrm{m}$ | exactly three positive finite values | native cell dimensions | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `per_magnet.<name>.cell` |
| `FDM.cell` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | exclusive with `default_cell`; three positive finite values | compatibility alias for default grid | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `cell` and `default_cell` |
| `FDM.default_cell` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | three positive finite values | default grid | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `default_cell` |
| `FDM.per_magnet` | `dict[str, FDMGrid] \| None` | `None` | $\mathrm{m}$ | non-empty names and `FDMGrid` values | named grid overrides | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `per_magnet` |
| `FDM.demag` | `FDMDemag \| None` | `None` | $1$ | `FDMDemag` annotation; no constructor type guard; `.to_ir()` is called when present | nested demag policy | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag` |
| `FDMDemag.strategy` | `str` | `auto` | $1$ | `auto`, `single_grid`, or `multilayer_convolution`; `single_grid` rejects multiple magnets | demag strategy | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag.strategy` |
| `FDMDemag.mode` | `str` | `auto` | $1$ | `auto`, `two_d_stack`, `three_d` | grid topology mode | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag.mode` |
| `FDMDemag.common_cells` | `tuple[int, int, int] \| None` | `None` | cells | three positive integers; exclusive with `common_cells_xy` and `common_cell_size`; incompatible with `two_d_stack` | common 3-D cell counts | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag.common_cells` |
| `FDMDemag.common_cells_xy` | `tuple[int, int] \| None` | `None` | cells | positive values; only `auto` or `two_d_stack` | common in-plane cells | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag.common_cells_xy` |
| `FDMDemag.common_cell_size` | `tuple[float, float, float] \| None` | `None` | $\mathrm{m}$ | positive finite; exclusive with count fields; forbidden with explicit `two_d_stack`; must divide every common extent without rounding | common convolution cell size | FDM CPU source-backed; GPU capability-gated; FEM not applicable | `demag.common_cell_size` |
| `FDMDemag.fft_backend` | `str` | `auto` | $1$ | explicit choice requires active demag; `fftw` and `mkl` unavailable; `rustfft` CPU; `cufft` CUDA | requested FFT backend | `auto` resolves by lane; `rustfft` CPU; `cufft` CUDA; `fftw`/`mkl` unsupported | `demag.fft_backend` |
| `FDMDemag.explain` | `bool` | `True` | $1$ | no runtime type guard | authoring-only explanation flag | authoring only; not a backend capability | not lowered |
| `FDMDemag.allow_single_grid_fallback` | `bool \| None` | `None` | $1$ | any non-`None` value raises `ValueError` | removed compatibility input | unsupported on all lanes | no field; construction fails |

(fdm-multi-magnet-grids-problem-ir)=
## ProblemIR

`StudyBuilder.fdm(...)` applies the complete FDM policy to the current study. `FDM(cell=...)` is
the compatibility form: it emits both `cell` and `default_cell`, and cannot be combined with
`default_cell`. `FDM.demag` nests `FDMDemag.to_ir()` as `demag`. That payload always contains
`strategy`, `mode`, and `fft_backend`, and conditionally contains `common_cells`,
`common_cells_xy`, or `common_cell_size`. `explain` is accepted by the Python object but
deliberately not lowered.

(fdm-multi-magnet-grids-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves native grids and the nested demag policy, including requested FFT
realization. Resolved execution requires a certified common grid and a lane-compatible FFT
backend. Validation errors cover malformed grids, conflicting common-grid controls, nondivisible
common extents, unknown enum values, unavailable/lane-incompatible FFT requests, explicit FFT
without active demag, multi-body `single_grid`, and every non-`None` request for the removed
fallback input. Unsupported combinations, transfers, certificates, or budgets reject before
allocation without fallback.

(fdm-multi-magnet-grids-discrete-realization)=
## Discrete realization

The planner checks that the grid certificate, layer grids, masks and kernel counts agree. On CPU,
`MultilayerDemagRuntime::compute_demag_fields_checked` maps each source to the convolution grid, transforms it, and sums the contributions for each destination. It then applies the inverse transform and maps the field back to each native grid. CUDA owns the analogous FP64/FP32 paths in
`launch_multilayer_demag_field_fp64` and `launch_multilayer_demag_field_fp32`, supporting centered aligned native-grid embedding with object-scoped rotated DMI, XY-periodic multilayer projected-gradient Barzilai–Borwein (`PG-BB`) relaxation on FP64 CUDA, and face-coefficient exchange decoupling bodies via region ownership rather than the retired 256×256 region-pair LUT. Interactive multilayer Z-slice sizing is exposed in Control Room through `MeshRootSpec.tsx` (`FdmMeshWorkflowCard.tsx`). See {ref}`numerical-methods-performance-fdm-core` for CUDA performance and workspace details.

| Solver | Device | Status | Reason / Limit |
| --- | --- | --- | --- |
| FDM | CPU | implemented | Checked `multilayer_convolution` with shifted Newell pair kernels and RustFFT |
| FDM | GPU | implemented (capability-gated) | FP64/FP32 CUDA `multilayer_convolution`, centered aligned native-grid embedding, scoped rDMI, and XY-periodic FP64 PG-BB |
| FEM | CPU | not applicable | Multi-body FEM uses [FEM shared-domain meshing](../fem-shared-domain.md) |
| FEM | GPU | not applicable | Multi-body FEM uses [FEM shared-domain meshing](../fem-shared-domain.md) |

(fdm-multi-magnet-grids-implementation-mapping)=
## Implementation mapping

Python owns schema/lowering and `StudyBuilder.fdm(...)` applies it to the active study.
`FdmDemagHintsIR::validate` owns the explicit `two_d_stack`/`common_cell_size` rejection;
`plan_fdm_multilayer` owns multi-body strategy and exact common-grid resolution;
`plan_fdm_fft` owns FFT lane selection. Runner owns preflight. The engine and native CUDA
functions listed below own convolution execution.

(fdm-multi-magnet-grids-validation)=
## Validation

Check IR names and grids, require a resolved certificate, then test invalid common-grid/certificate inputs. Sweep native and common cells for physical convergence.

(fdm-multi-magnet-grids-limitations)=
## Limitations

This contract does not prove `two_d_stack` equals `three_d` or GPU parity. `explain` has no
runtime type guard and is not represented in ProblemIR. `FDM.demag` likewise relies on its
annotation and calls `.to_ir()` when present. The example applies its per-magnet grids and FFT
policy directly through `StudyBuilder.fdm(...)`.

(fdm-multi-magnet-grids-scientific-bibliography)=
## Scientific bibliography

- C. Abert, *European Physical Journal B* **92**, 120 (2019), [doi:10.1140/epjb/e2019-90599-6](https://doi.org/10.1140/epjb/e2019-90599-6).
- A. J. Newell, W. Williams and D. J. Dunlop, *J. Geophys. Res.* **98** (1993), 9551-9555, [doi:10.1029/93JB00694](https://doi.org/10.1029/93JB00694).

(fdm-multi-magnet-grids-source-code-index)=
## Source-code index

| Source | Stable symbol | Evidence |
| --- | --- | --- |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6437) | [`class StudyBuilder`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/world.py#L6437) | public `fdm(...)` application route |
| [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L19) | [`class FDMGrid`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L19) | per-magnet grid |
| [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L51) | [`class FDMDemag`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L51) | policy validation |
| [`packages/fullmag-py/src/fullmag/model/discretization.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L19) | [`class FDM`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/discretization.py#L19) | FDM lowering |
| [`crates/fullmag-ir/src/mesh_hints.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/mesh_hints.rs#L71) | [`FdmDemagHintsIR`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-ir/src/mesh_hints.rs#L71) | IR validation, including `common_cell_size` mode restriction |
| [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L75) | [`plan_fdm_fft`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L75) | executable FFT backend and active-demag checks |
| [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L4573) | [`plan_fdm_multilayer`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/fdm.rs#L4573) | multi-body strategy and common-grid resolution |
| [`crates/fullmag-runner/src/fdm/mod.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/mod.rs#L377) | [`validate_multilayer_grid_budget`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/mod.rs#L377) | fail-closed preflight |
| [`crates/fullmag-runner/src/fdm/cpu/multilayer_reference/construction.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/cpu/multilayer_reference/construction.rs#L13) | [`build_contexts_and_states`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/cpu/multilayer_reference/construction.rs#L13) | CPU construction |
| [`crates/fullmag-engine/src/multilayer.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/multilayer.rs#L1141) | [`compute_demag_fields_checked`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-engine/src/multilayer.rs#L1141) | CPU convolution operator |
| [`backends/fdm/gpu/cuda/demag/multilayer_convolution.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/demag/multilayer_convolution.cu#L1669) | [`launch_multilayer_demag_field_fp64`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/demag/multilayer_convolution.cu#L1669) | CUDA FP64 convolution owner |
| [`backends/fdm/gpu/cuda/demag/multilayer_convolution.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/demag/multilayer_convolution.cu#L1702) | [`launch_multilayer_demag_field_fp32`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/demag/multilayer_convolution.cu#L1702) | CUDA FP32 convolution owner |
