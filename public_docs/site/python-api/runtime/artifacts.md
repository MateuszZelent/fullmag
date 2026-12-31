---
title: Artifacts
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-python-api-runtime-artifacts)=
# Artifacts

(python-api-runtime-artifacts-problem-statement)=
## Contract

Use `result.save_state(...)` to save final magnetization. For other scalar or vector fields, use `fm.FieldState` with `fm.load_field_state` and `fm.save_field_state`. A field file must retain its coordinates or mesh so each value can be located. See {doc}`../outputs/autosave` for storage settings.

(python-api-runtime-artifacts-governing-equations)=
## Governing equations

A field file needs its spatial coordinates or mesh to identify the value
at each point. Preserve both when moving a result between tools.

(python-api-runtime-artifacts-symbols-and-si-units)=
## Symbols and SI units
Reduced magnetization vectors are dimensionless ($1$). `FieldState` records its physical `units`
metadata string (e.g. $\mathrm{A\,m^{-1}}$ or $\mathrm{T}$) alongside optional structured-grid
geometry metadata (`grid_origin` and `grid_spacing` in $\mathrm{m}$, `grid_shape` dimensionless
counts $1$). Storage policy fields, paths, formats, dataset keys, and sample indices are
dimensionless ($1$).

(python-api-runtime-artifacts-assumptions-and-validity)=
## Assumptions and validity
Supported state formats are validated fail-closed against the live format tuples:

- `MAGNETIZATION_STATE_FORMATS = ("json", "zarr", "h5", "ovf", "npz", "npy")`
- `FIELD_STATE_FORMATS = ("zarr", "h5", "ovf", "npz", "npy", "json")`

When `format="auto"` is passed, `infer_magnetization_state_format(path)` derives the format from
the path suffix (`.json`, `.zarr`, `.h5`/`.hdf5`, `.ovf`/`.omf`, `.npz`, `.npy`) and raises on
unrecognized extensions. `sample` defaults to `-1` (the final frame in multi-sample archives).

Loading accepts more than saving writes. `load_magnetization`, `load_field_state` and a magnet's
`m.loadfile(...)` also read `ovf`, `npz` and `npy`. A Zarr store may hold fullmag's row arrays
($[N, 3]$, $[T, N, 3]$ or flat), a MuMax3 grid $[t, z, y, x, c]$ or one frame $[z, y, x, c]$ with
the mesh in the store attributes `Nx Ny Nz`, `dx dy dz` and `Tx Ty Tz`, or a fullmag field series
`fields/<quantity>.zarr` stored as $[\text{sample}, \text{component}, \text{cell}]$. The path may be
the store or the array itself; `dataset=` names the array when the store holds several. Grids are
flattened with x fastest, then y, then z, which is the OVF order and the FDM cell order, and
`sample=` selects the frame (the last one by default).

For a Zarr run with several autosave targets, `m.loadfile("run.zarr")` uses the final
stage's `artifacts/frames.json` to find the saved `m` array. If the frame does not record that
array's path, a stage id that occurs only once in the run selects it. Within a single target, it
uses the largest numeric stage index that saved `m`. Use `dataset=` to choose another
array or resolve an ambiguous stage order. Then `sample=` selects a frame in that array.
Older stage arrays without `storage_layout` or `component_count` cannot be decoded.

(python-api-runtime-artifacts-python-api)=
## Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Result.output_dir` | `str \| None` | `None` | $1$ | Resolved run directory path | Directory holding persisted run artifacts | FEM/FDM CPU/GPU runtime output | `resolved_output_storage.output_dir` |
| `Result.save_state.path` | `str \| Path` | `required` | $1$ | Non-empty filesystem path; requires `final_magnetization` | Destination path for final magnetization state | FEM/FDM CPU/GPU runtime output | none (runtime output) |
| `Result.save_state.format` | `str` | `"auto"` | $1$ | `"auto"` or member of `MAGNETIZATION_STATE_FORMATS` (`json`, `zarr`, `h5`, `ovf`, `npz`, `npy`) | Serialization format selector | FEM/FDM CPU/GPU runtime output | none (runtime output) |
| `Result.save_state.dataset` | `str` | `"values"` | $1$ | Dataset key for hierarchical formats (`zarr`, `h5`, `npz`) | Target dataset name inside archive | FEM/FDM CPU/GPU runtime output | none (runtime output) |
| `load_magnetization.path` | `str \| Path` | `required` | $1$ | Existing readable file/directory path | Source state file to load as `SampledMagnetization` | FEM/FDM CPU/GPU authoring/runtime | `magnets[].initial_magnetization` |
| `load_magnetization.format` | `str` | `"auto"` | $1$ | `"auto"` or `MAGNETIZATION_STATE_FORMATS` | Explicit or extension-inferred reader format | FEM/FDM CPU/GPU authoring/runtime | `magnets[].initial_magnetization.source_format` |
| `load_magnetization.dataset` | `str \| None` | `None` | $1$ | Optional dataset/key inside archive | Selects dataset in `zarr`/`h5`/`npz` files | FEM/FDM CPU/GPU authoring/runtime | `magnets[].initial_magnetization.dataset` |
| `load_magnetization.sample` | `int` | `-1` | $1$ | Frame index (`-1` selects final frame) | Sample index extracted from time-series state archive | FEM/FDM CPU/GPU authoring/runtime | `magnets[].initial_magnetization.sample_index` |
| `save_magnetization.format` | `str` | `"auto"` | $1$ | `"auto"` or `MAGNETIZATION_STATE_FORMATS` (`json`, `zarr`, `h5`, `ovf`, `npz`, `npy`) | Low-level magnetization state writer format | FEM/FDM CPU/GPU runtime I/O | none (file output) |
| `infer_magnetization_state_format.path` | `str \| Path` | `required` | $1$ | Path with recognized suffix (`.json`, `.zarr`, `.h5`, `.hdf5`, `.ovf`, `.omf`, `.npz`, `.npy`) | Returns canonical format token from file extension | FEM/FDM CPU/GPU authoring/runtime | none (helper) |
| `load_field_state.path` | `str \| Path` | `required` | $1$ | Readable path in `FIELD_STATE_FORMATS` (`zarr`, `h5`, `ovf`, `npz`, `npy`, `json`) | Loads arbitrary scalar or vector `FieldState` with metadata and optional grid geometry | FEM/FDM CPU/GPU authoring/runtime | external field state asset |
| `load_field_state.sample` | `int` | `-1` | $1$ | Frame index (`-1` selects last sample) | Sample index for multi-frame field archives | FEM/FDM CPU/GPU authoring/runtime | `FieldState.sample_index` |
| `load_field_state.source_origin` | `Sequence[float] \| None` | `None` | $\mathrm{m}$ | Optional finite 3-vector overriding grid origin | Explicit spatial origin when absent from file header | FEM/FDM CPU/GPU authoring/runtime | `FieldState.grid_origin` |
| `save_field_state.path` | `str \| Path` | `required` | $1$ | Writable destination path in `FIELD_STATE_FORMATS` | Persists a `FieldState`, `SampledMagnetization`, or array with quantity/target/unit metadata | FEM/FDM CPU/GPU runtime I/O | none (file output) |
| `OutputStorage.output_dir` | `str \| None` | `None` | $1$ | Optional non-empty directory path | Explicit output directory for study/run artifacts | FEM/FDM CPU/GPU authoring and runtime | `output_storage.output_dir` |
| `OutputStorage.temp_dir` | `str \| None` | `None` | $1$ | Optional non-empty parent directory for run scratch | Private scratch parent directory (never deleted itself) | FEM/FDM CPU/GPU authoring and runtime | `output_storage.temp_dir` |
| `OutputStorage.data_format` | `str` | `"zarr"` | $1$ | `"zarr"` or `"hdf5"` | Primary archive format for run outputs | FEM/FDM CPU/GPU authoring and runtime | `output_storage.data_format` |
| `OutputStorage.cleanup` | `str` | `"on_success"` | $1$ | `"on_success"`, `"always"`, or `"never"` | Private scratch cleanup policy | FEM/FDM CPU/GPU authoring and runtime | `output_storage.cleanup` |
| `OutputStorage.existing_output` | `str` | `"timestamp"` | $1$ | `"timestamp"`, `"error"`, or `"continue"` | Policy when `output_dir` already exists | FEM/FDM CPU/GPU. Only headless FEM scripts with Zarr support `"continue"`. | `output_storage.existing_output` |

(python-api-runtime-artifacts-continue)=
### Continue a stopped FEM script

Before the first run, set `study.storage(data_format="zarr", existing_output="continue")`.
Run the script with the native CLI, for example `fullmag --headless drive.py`.
If the first launch fails before a checkpoint or a completed relaxation,
correct the inputs and use the same output path. The CLI starts a new
attempt in a separate directory. If `auto` selects RK45, choose a
supported integrator and timestep policy before you retry.

To continue from saved state, run the same command with the same output
path. Keep the build, mesh, inputs, sampling, end time and device unchanged.
GPU runs require the same GPU UUID. A completed run returns its result
without another solve.

The CLI saves the first accepted step before the end of the run. It then
checks for a new checkpoint every 60 seconds of wall time. A managed stop
requests a checkpoint. After a crash the solver can repeat work since the
last valid checkpoint. If none was written, the time stage starts again.
Keep the original result, its hidden files and all sibling attempts. Each
retry writes a new sibling and prints its path. Allow disk space for the
checkpoints and another copy of the saved data.

Use one native FEM LLG time stage on CPU or GPU with P1 elements,
double precision and a single rank. LLB does not support continuation.
A completed uncoupled relaxation can precede the LLG stage.
Use fixed-step Heun or RK4, or adaptive RK23 with an upper timestep limit.
Thermal noise requires a fixed seed and a fixed step. Use physical-time
Zarr tables or magnetization fields. If you enable demagnetization, use
Robin or Dirichlet Poisson without a field update interval.

If a retry reuses a completed relaxation, the equilibrium for antenna
analysis stays in the attempt that ran the relaxation. Use that result's
`artifacts/antenna/accepted_equilibria/` directory.

### `FieldState` dataclass fields

`fm.FieldState` (`packages/fullmag-py/src/fullmag/init/state_io.py`) carries both sample values and
spatial/quantity metadata across all six `FIELD_STATE_FORMATS`:

- `values`: `list[tuple[float, ...]]` — per-point scalar or vector samples
- `quantity_id`, `target_kind`, `target_id`, `units`: quantity identity, target scope, and SI unit label
- `source_path`, `source_format`, `dataset`, `sample_index`: archive provenance
- `grid_shape`, `grid_origin`, `grid_spacing`, `origin_explicit`: optional regular-grid geometry metadata (for OVF/structured field transfer and resampling)

### Example

```python
# %% Stage-first study with OutputStorage policy and format inference check
import fullmag as fm

nm = 1.0e-9

study = fm.study("artifacts_api_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

storage = fm.OutputStorage(
    output_dir="runs/artifacts_api_example",
    data_format="zarr",
    cleanup="on_success",
    existing_output="timestamp",
)
study.storage(
    output_dir=storage.output_dir,
    data_format=storage.data_format,
    cleanup=storage.cleanup,
    existing_output=storage.existing_output,
)

study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 5 * nm))
film = study.geometry(fm.Box(100 * nm, 20 * nm, 5 * nm), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
study.exchange()
study.stages.add_run(stage_id="run", until=1.0e-12)
study.stages.add_save_state(artifact_name="final_m.zarr", format="zarr", dataset="values")

# Verify format inference across supported formats:
assert fm.infer_magnetization_state_format("relaxed.ovf") == "ovf"
assert fm.infer_magnetization_state_format("snapshot.npz") == "npz"
assert fm.infer_magnetization_state_format("state.zarr") == "zarr"
```

(python-api-runtime-artifacts-problem-ir)=
## ProblemIR
`study.storage(...)` stores `OutputStorage.to_ir()` in
`problem_meta.runtime_metadata.output_storage` (with `output_dir`, `temp_dir`, `data_format`,
`cleanup`, and `existing_output`). Saved field/magnetization files are runtime artifacts; when
loaded via `load_magnetization(...)` as an initial state, their provenance lowers into
`magnets[].initial_magnetization`.

(python-api-runtime-artifacts-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

| Check | What to look for |
|---|---|
| Requested intent | The format, dataset name and output path. |
| Resolved execution | Read the actual path and metadata, especially if a previous run used the same name. |
| Validation errors | Check the file extension, archive format and sample index. |
| Unsupported combinations | Saving the final state requires `final_magnetization`. Resample an unstructured field before writing a grid-only format. |

(python-api-runtime-artifacts-discrete-realization)=
## Discrete realization

| Solver | Device | Artifact & state I/O behavior | Qualification boundary |
| --- | --- | --- | --- |
| FDM | CPU | Full `json`, `zarr`, `h5`, `ovf`, `npz`, `npy` state read/write and `OutputStorage` archival | Grid ordering and OVF metadata covered by state I/O tests |
| FDM | GPU | Host-synchronized state export/import via the shared format layer | GPU solver parity qualified independently |
| FEM | CPU | Nodal/field state persistence (`zarr`, `h5`, `npz`, `npy`, `json`) and `OutputStorage` archival | Mesh-cardinality matching validated at load time |
| FEM | GPU | Host-synchronized state export/import via the shared format layer | GPU solver parity qualified independently |

State serialization lives in `packages/fullmag-py/src/fullmag/init/state_io.py` and supports JSON,
Zarr, HDF5 (`h5`), OVF (`ovf`), NumPy archives (`npz`), and raw NumPy arrays (`npy`).

(python-api-runtime-artifacts-implementation-mapping)=
## Implementation mapping
Anchors: `packages/fullmag-py/src/fullmag/runtime/simulation.py` (`class Result`, `Result.save_state`),
`packages/fullmag-py/src/fullmag/init/state_io.py` (`class FieldState`, `load_magnetization`,
`save_magnetization`, `save_magnetization_from_f64le_stream`, `load_field_state`, `save_field_state`,
`infer_magnetization_state_format`), `packages/fullmag-py/src/fullmag/init/zarr_layouts.py`
(`read_structured_zarr_state`, `newest_stage_array`), and `packages/fullmag-py/src/fullmag/model/output_storage.py`
(`class OutputStorage`).

The runner checks recovery support in `crates/fullmag-runner/src/fem/relax/mod.rs`
(`supports_recovery`).

(python-api-runtime-artifacts-validation)=
## Validation
State round-trip across `json`, `zarr`, `h5`, `ovf`, `npz`, and `npy`, `sample` indexing, and
`OutputStorage` policy validation are covered by read/write and API contract tests.
`test_zarr_state_layouts.py` checks separate autosave targets, a shared target, missing
or invalid frame indices, ZIP archives and explicit array and frame selection.

(python-api-runtime-artifacts-limitations)=
## Limitations
External tools (such as OOMMF or MuMax3 for `.ovf` files) expect regular Cartesian grids; loading
an unstructured FEM nodal vector into a grid-only OVF reader requires explicit resampling.

(python-api-runtime-artifacts-scientific-bibliography)=
## Scientific bibliography
See {doc}`../../numerical-methods/index` for references on the solvers.

## Control Room support

Open **Diagnostics** to review execution details. To change the settings for a future run,
use **Study → Execution**.

| Python/API surface | Control Room path | Status | Transaction |
|---|---|---|---|
| Parameters documented on this page | `Model Explorer -> Runtime` | `inspection-only` | No runtime-authoring transaction |
| Parameters without a named UI field | `Model Explorer -> Runtime` | `Python-only` | Authored in Python |

Runtime-selection and artifact-publication parameters outside the workspace runtime panel remain Python-only.
See [Control Room capability register](/frontend/capability-register) for the UI support matrix.
Frontend source owner: `apps/control-room/src/modules/inspector/panels/RuntimeExplorerInspectorPanels.tsx` (`RuntimeExplorerInspectorPanels`).

(python-api-runtime-artifacts-source-code-index)=
## Source-code index
| Claim | Path | Stable symbol | Responsibility | Evidence |
|---|---|---|---|---|
| Last saved magnetization | [`packages/fullmag-py/src/fullmag/init/zarr_layouts.py`](https://github.com/MateuszZelent/fullmag/blob/25f87f214b022286f0e86e50ca6124b55725e744/packages/fullmag-py/src/fullmag/init/zarr_layouts.py#L366) | [`newest_stage_array`](https://github.com/MateuszZelent/fullmag/blob/25f87f214b022286f0e86e50ca6124b55725e744/packages/fullmag-py/src/fullmag/init/zarr_layouts.py#L366) | Select the stage before selecting its frame | `test_whole_run_uses_the_final_stage_frame_index` |
| Artifact access and state persistence entrypoint | [`packages/fullmag-py/src/fullmag/runtime/simulation.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/runtime/simulation.py#L77) | [`class Result`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/runtime/simulation.py#L77) | Runtime artifact access and `Result.save_state` | Ownership and API contract tests |
| Magnetization state I/O | [`packages/fullmag-py/src/fullmag/init/state_io.py`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/init/state_io.py#L133) | [`save_magnetization`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/init/state_io.py#L133), `load_magnetization`, `infer_magnetization_state_format` | JSON/Zarr/HDF5/OVF/NPZ/NPY magnetization round-trip | Read/write tests |
| General field state container and I/O | [`packages/fullmag-py/src/fullmag/init/state_io.py`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/init/state_io.py#L37) | [`class FieldState`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/init/state_io.py#L37), `load_field_state`, `save_field_state` | Multi-format field-state container and metadata | Read/write tests |
| Run output storage policy | [`packages/fullmag-py/src/fullmag/model/output_storage.py`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/model/output_storage.py#L35) | [`class OutputStorage`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/packages/fullmag-py/src/fullmag/model/output_storage.py#L35) | Output directory, scratch, format, cleanup, and collision policies | Output storage tests |
| Headless FEM recovery | [`crates/fullmag-cli/src/script_recovery.rs`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/crates/fullmag-cli/src/script_recovery.rs#L203) | [`ScriptRecovery`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/crates/fullmag-cli/src/script_recovery.rs#L203) | Check the prior result before accepting corrected inputs or reusing saved state. | Script recovery tests |
| Reused relaxation | [`crates/fullmag-cli/src/orchestrator.rs`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/crates/fullmag-cli/src/orchestrator.rs#L14095) | [`run_script_mode`](https://github.com/MateuszZelent/fullmag/blob/4bb7361d7e8b3bd26c39f9871b6a390806ddefb5/crates/fullmag-cli/src/orchestrator.rs#L14095) | Keep the antenna equilibrium with the attempt that ran the relaxation. | Reuse a completed relaxation |
