---
title: Inter-region couplings Python API
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-25
reviewed_revision: 15bcdaa1daca8451c7be52b375a597111db46562
---

# Inter-region couplings

(public-docs-python-api-interactions-inter-region-couplings)=
(python-api-interactions-inter-region-couplings-problem-statement)=
## Problem statement

Couplings connect magnetic regions or surfaces that have separate identities. Use `fm.CouplingRegistry` or `study.couplings` to name the endpoints, choose exchange or interlayer coupling, and state what should happen when a solver cannot run it. The registry preserves these choices in `ProblemIR`.

This page covers the Python authoring contract: construction validates endpoint kinds, averaging modes, finite coupling constants, and capability policies in Python, while `to_ir()` emits the canonical `ProblemIR` list of coupling records before planning.

(python-api-interactions-inter-region-couplings-governing-equations)=
## Governing equations

For bilinear and biquadratic interlayer coupling, the energy per unit area is $w_{\mathrm{inter}}=-J_1(\mathbf{m}_A\cdot\mathbf{m}_B)-J_2(\mathbf{m}_A\cdot\mathbf{m}_B)^2$. The dot product measures alignment between the two unit magnetizations. A positive $J_1$ favors parallel alignment; a negative $J_1$ favors antiparallel alignment. The squared term depends on alignment without distinguishing its sign. Continuous exchange across an interface uses its own stiffness or averaging rule. See {doc}`../../physics/interactions/inter-region-couplings/index`.

(python-api-interactions-inter-region-couplings-symbols-and-si-units)=
## Symbols and SI units

- RKKY and interlayer coupling constants `J1` and `J2` carry areal energy density in joules per square metre ($\mathrm{J\,m^{-2}}$), with $J_1 < 0$ favoring antiferromagnetic alignment and $J_1 > 0$ favoring ferromagnetic alignment.
- Explicit cross-interface exchange stiffness `inter_exchange` uses exchange-stiffness units ($\mathrm{J\,m^{-1}}$), while `scale` is a dimensionless multiplier ($1$).
- Endpoint descriptors (`source`, `target`), `coupling_id`, `mode`, `enabled`, and `capability_policy` are dimensionless identifiers or flags ($1$).

(python-api-interactions-inter-region-couplings-assumptions-and-validity)=
## Assumptions and validity

- `source` and `target` must resolve via `resolve_coupling_endpoint` to typed `fm.CouplingEndpoint` instances (from a `fm.CouplingEndpoint`, `ObjectRegion`, magnet/object handle with `_name` or `name`, or non-empty string).
- For `exchange(...)`, `mode` must be `"harmonic_mean"`, `"explicit"`, or `"disabled"`. `"harmonic_mean"` forbids `inter_exchange`, `"explicit"` requires `inter_exchange`, `"disabled"` requires `scale` to be `None` or `0.0`, and any supplied `scale` must be finite and $\ge 0$.
- For `rkky(...)` and `interlayer_exchange(...)`, both `source` and `target` MUST resolve to `"surface"` endpoints (for example `lower.surface("top")` or `fm.couplings.surface("lower", "top")`); object or region endpoints raise `ValueError`.
- Allowed surface selectors on `fm.CouplingEndpoint.surface(...)`, `fm.couplings.surface(...)`, and `magnet.surface(...)` are `"top"`, `"bottom"`, `"left"`, `"right"`, `"front"`, and `"back"` (case-insensitive, normalized to lowercase).
- `J1`, optional `J2`, and optional `inter_exchange` must be finite floats; `capability_policy` must be `"require_runtime"` or `"authored_only"`.

(python-api-interactions-inter-region-couplings-python-api)=
## Python API

### Constructor or function

`fm.CouplingRegistry().exchange/rkky/interlayer_exchange(...)` (and study handle `study.couplings.exchange/rkky/interlayer_exchange(...)`)

### Parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `source` | `CouplingEndpoint \| ObjectRegion \| object \| str` | `required` | $1$ | resolves to typed endpoint; must be `"surface"` for `rkky`/`interlayer_exchange` | source coupling endpoint | FEM/FDM CPU/GPU: IR; capability policy resolves runtime | `source` |
| `target` | `CouplingEndpoint \| ObjectRegion \| object \| str` | `required` | $1$ | resolves to typed endpoint; must be `"surface"` for `rkky`/`interlayer_exchange` | target coupling endpoint | FEM/FDM CPU/GPU: IR; capability policy resolves runtime | `target` |
| `mode` | `str` | `"harmonic_mean"` | $1$ | `"harmonic_mean"`, `"explicit"`, or `"disabled"` (`exchange` only) | cross-interface exchange averaging mode | FEM/FDM CPU/GPU: IR; capability policy resolves runtime | `parameters.mode` |
| `scale` | `float \| None` | `None` | $1$ | finite and `>= 0` when supplied (`exchange` only) | dimensionless exchange multiplier | FEM/FDM CPU/GPU: IR; capability policy resolves runtime | `parameters.scale` |
| `inter_exchange` | `float \| None` | `None` | $\mathrm{J\,m^{-1}}$ | required for `mode="explicit"`, forbidden for `mode="harmonic_mean"`, finite | explicit interfacial exchange stiffness | FEM/FDM CPU/GPU: IR; capability policy resolves runtime | `parameters.inter_exchange` |
| `J1` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | Required for constant IEC and for rkky. Omit for a table. | bilinear RKKY / interlayer exchange constant | Constant IEC on eligible FDM and FEM pairs on CPU and GPU | `parameters.j1` |
| `law` | `dict \| None` | `None` | $1$ | One iec_table.v1 Ru series. Excludes J1 and J2. | Thickness-dependent bilinear and biquadratic exchange | Physical Ru spacer in FDM and FEM on CPU and GPU | `parameters.law` |
| `J2` | `float \| None` | `None` (`interlayer_exchange` only) | $\mathrm{J\,m^{-2}}$ | Finite value when supplied | biquadratic interlayer exchange constant | Constant IEC on eligible FDM and FEM pairs on CPU and GPU | `parameters.j2` |
| `execution` | `str \| None` | `None` | $1$ | Use `"iec_v1"` for `rkky` only | Explicitly lower bilinear RKKY to constant IEC with J2 = 0 | FDM and FEM on CPU and GPU with an eligible pair | `parameters.binding.requested_kind` |
| `spacer` | `str \| None` | `None` | $1$ | Requires `spacer_material` | Object ID of the nonmagnetic conductor filling the gap | FDM and FEM on CPU and GPU with an eligible pair | `parameters.binding.spacer.object_id` |
| `spacer_material` | `str \| None` | `None` | $1$ | Requires `spacer` | Nonmagnetic material label for the spacer | FDM and FEM on CPU and GPU with an eligible pair | `parameters.binding.spacer.material` |
| `spacer_thickness_m` | `float \| None` | `None` | $\mathrm{m}$ | Positive and consistent with the physical gap | Optional nominal spacer thickness in metres | FDM and FEM on CPU and GPU with an eligible pair | `parameters.binding.spacer.thickness_m` |
| `spacer_thickness_map` | `dict \| None` | `None` | $\mathrm{m}$ | Requires law and an explicit Ru spacer. Cover the full active interface. | Local effective thickness in global XY | Planar FDM and certified FEM on CPU and GPU | `parameters.binding.spacer.thickness_map` |
| `surface_selector` | `object \| None` | `None` | $1$ | For `interlayer_exchange` with two objects | Select facing surfaces with `auto_facing` or specify the surface endpoints separately | FDM and FEM on CPU and GPU with an eligible pair | `source.selector and target.selector` |
| `coupling_id` | `str \| None` | `None` | $1$ | non-empty when supplied; auto-generated `<kind>:<src>:<dst>` if omitted | stable coupling identifier | FEM/FDM CPU/GPU: IR; resolver-specific | `coupling_id` |
| `enabled` | `bool` | `True` | $1$ | boolean | coupling activation flag | FEM/FDM CPU/GPU: IR; resolver-specific | `enabled` |
| `capability_policy` | `str` | `"require_runtime"` | $1$ | `"require_runtime"` or `"authored_only"` | runtime capability enforcement policy | FEM/FDM CPU/GPU: IR; resolver-specific | `capability_policy` |

### Endpoint builders, `fm.couplings`, and `study.couplings`

| API surface | Signature | Behavior |
|---|---|---|
| `fm.CouplingEndpoint.object` / `fm.couplings.object` | `(object_name: str) -> CouplingEndpoint` | creates `{"kind": "object", "object": object_name}` |
| `fm.CouplingEndpoint.region` / `fm.couplings.region` | `(object_name: str, region_id: str) -> CouplingEndpoint` | creates `{"kind": "region", "object": object_name, "region_id": region_id}` |
| `fm.CouplingEndpoint.surface` / `fm.couplings.surface` | `(object_name: str, selector: str) -> CouplingEndpoint` | creates `{"kind": "surface", "object": object_name, "selector": selector}` (`top`, `bottom`, `left`, `right`, `front`, `back`) |
| `magnet.surface(selector)` | `MagnetHandle.surface(selector: str) -> CouplingEndpoint` | shorthand surface endpoint bound to the magnet object |
| `fm.couplings.registry()` | `() -> CouplingRegistry` | constructs a standalone `fm.CouplingRegistry` |
| `study.couplings` | `StudyCouplingsHandle` (`.exchange(...)`, `.rkky(...)`, `.interlayer_exchange(...)`) | registers couplings directly on the study and returns `StudyBuilder` for chaining |
| `fm.Coupling` | `(coupling_id, kind, source, target, parameters, enabled=True, capability_policy="require_runtime")` | immutable coupling record produced by registry methods |

### Stage-first example

```python
# %%
import fullmag as fm

study = fm.study("inter-region-couplings-example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)
lower = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 1e-9)), name="lower")
upper = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 4e-9)), name="upper")
for layer, m0 in ((lower, (0., 1., 0.)), (upper, (1., 0., 0.))):
    layer.Ms = 1e6
    layer.Aex = 1e-11
    layer.alpha = 0.1
    layer.m = fm.init.UniformMagnetization(m0)
study.geometry_object(
    fm.Box(20e-9, 20e-9, 1e-9).translate((0, 0, 2.5e-9)),
    name="Ru", geometry_name="ru_volume", object_id="nm_id", type="conductor",
)
study.exchange()
study.disable_demag()

# %% Constant bilinear exchange with a 1 nm nonmagnetic spacer
study.couplings.rkky(
    lower.surface("top"), upper.surface("bottom"),
    J1=-5e-4, execution="iec_v1", coupling_id="saf_rkky",
    spacer="nm_id", spacer_material="Ru", spacer_thickness_m=1e-9,
)
study.solver(gamma=2.211e5, integrator="rk4", fix_dt=1e-14)
study.stages.add_run(until=2e-14)

# %% A separate registry illustrates the two-coefficient form.

registry = fm.couplings.registry()
registry.interlayer_exchange(
    fm.couplings.surface("lower", "top"),
    fm.couplings.surface("upper", "bottom"),
    J1=-1.0e-3,
    J2=0.2e-3,
)
canonical_ir = registry.to_ir()
```

### Coupling through a uniform Ru spacer

For a thickness scan, set the geometric gap and the conductor thickness
together. The following two knots are synthetic test values.

```python
# %%
import fullmag as fm

study = fm.study("inter-region-couplings-example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)
lower = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 1e-9)), name="lower")
upper = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 4e-9)), name="upper")
for layer, m0 in ((lower, (0., 1., 0.)), (upper, (1., 0., 0.))):
    layer.Ms = 1e6
    layer.Aex = 1e-11
    layer.alpha = 0.1
    layer.m = fm.init.UniformMagnetization(m0)
study.geometry_object(
    fm.Box(20e-9, 20e-9, 1e-9).translate((0, 0, 2.5e-9)),
    name="Ru", geometry_name="ru_volume", object_id="nm_id", type="conductor",
)
study.exchange()
study.disable_demag()

# %% One law for the physical gap
law = {
    "version": "iec_table.v1", "material": "Ru",
    "series_id": "demo.v1", "stack": "synthetic FM/Ru/FM",
    "source": "numerical example", "conditions": "synthetic",
    "interpolation": "linear", "thickness_unit": "m", "energy_unit": "J/m2",
    "points": [
        {"d_m": 0.8e-9, "j1": -0.25e-3, "j2": -0.1e-3},
        {"d_m": 1.2e-9, "j1": 0.25e-3, "j2": -0.2e-3},
    ],
}
study.couplings.interlayer_exchange(
    lower, upper, surface_selector="auto_facing",
    spacer="nm_id", spacer_material="Ru", law=law,
)
study.solver(gamma=2.211e5, integrator="rk4", fix_dt=1e-14)
study.stages.add_run(until=2e-14)
```

At the 1 nm gap, the bilinear coefficient is zero within roundoff and
the biquadratic coefficient is −0.15 mJ/m². Change the actual geometry
when varying thickness. The optional `spacer_thickness_m` only checks the
geometry. Supplying constants and a table together is an error.

A series may include `temperature_k` and `thickness_uncertainty_m`.
Each point may include absolute bounds `j1_error` and `j2_error` in J/m².
The full input travels in `parameters.law` with
`parameters.kind="interlayer_exchange_table"`. The planner records the
bracket, weights, coefficients and SHA-256 digest in `spacer.table`.
Missing uncertainty information gives an unknown sign classification.
The [Py/Ru/Py example](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/examples/rkky_ru.py)
loads 27 pairs of coefficients from the series measured on two 30 nm permalloy films.
Use this calibration only for a matching stack and preparation.

### A spatially varying Ru spacer

In the preceding example, pass `spacer_thickness_map=ru_map` to the same
`interlayer_exchange` call. Define `ru_map` first. The following two bins
put 0.8 nm on the left half and 1.2 nm on the right half.

```python
ru_map = {
    "version": "ru_thickness_map.v1",
    "interpolation": "piecewise_constant",
    "x_m": [-10e-9, 0.0, 10e-9],
    "y_m": [-10e-9, 10e-9],
    "values_m": [[0.8e-9, 1.2e-9]],
}
```

All lengths are in metres in global coordinates. Each row corresponds
to Y and each column to X. For `piecewise_constant`, axes are bin edges
and the array shape is `(len(y_m)-1, len(x_m)-1)`. The bin to the right
or above owns an internal edge. The last bin includes the upper endpoint.
For `bilinear`, use one thickness per node with shape
`(len(y_m), len(x_m))`. The [complete bilinear example](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/examples/rkky_ru_map.py)
uses a 4 × 4 grid on each film.

Axes need at least two finite entries, increasing by more than
$2\times10^{-15}$ m. Cover every overlap and every paired facet, including
its edges. The outer boundary tolerance is $10^{-15}$ m. All entries must
lie inside the calibration range, including unused bins. The optional
`spacer_thickness_m` still checks the reference gap. The map only changes
the exchange coefficients. It leaves the conductor and the mesh in place.

(python-api-interactions-inter-region-couplings-problem-ir)=
## ProblemIR

`registry.to_ir()` emits a list of typed coupling dictionaries, each containing `"coupling_id"`, `"kind"` (`"exchange"`, `"rkky"`, or `"interlayer_exchange"`), `"source"`, `"target"`, `"enabled"`, `"parameters"` (including `"kind"` plus `"mode"`/`"scale"`/`"inter_exchange"` or `"j1"`/`"j2"` for constant coefficients, or `"binding"` and `"law"` for a Ru table), and `"capability_policy"`.

(python-api-interactions-inter-region-couplings-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

The first study registers a single bilinear term. Its standalone registry
is a separate example. Adding both terms to one physical pair is an error.
For a constant law, the conductor is optional. To omit it, leave out its
geometry and all three `spacer` arguments. To set a nonzero `J2`, call
`interlayer_exchange` and omit `execution`.

The second study uses `binding.version="table_iec.v1"` and requires an
explicit Ru conductor. Author the knots in Python. Control Room displays
the stack, series and number of samples and preserves the table when the
enabled state changes. The model stores a copy of every knot. A subsequent
change to the original Python dictionary cannot alter that model. When
both a positive bath temperature and a series temperature are specified
they must agree. Neither the sample label nor a thickness declaration can
override the distance measured from the geometry.

With uniform thickness, read the stage metadata field
`execution_provenance.iec_tables[<coupling_id>].table` to check the resolved
values. Fields include `bracket_m`, `weights`, `j1_j_per_m2`, `j2_j_per_m2`,
`law_sha256` and sign classifications. The digest covers the entire typed
series. Any change to a knot or to its provenance changes the identity.

With a map, read `execution_provenance.iec_tables[<coupling_id>].spatial`.
It reports sample count, method, thickness and coefficient ranges, and
digests of the law, map and ordered samples. The ranges describe sampled
values. They do not quantify uncertainty. Use the original map in
`parameters.binding.spacer.thickness_map` to reproduce the calculation.

The explicit alias produces `kind="interlayer_exchange"`, `j2=0` and `binding.requested_kind="rkky"` under `parameters`. The binding version is `constant_iec.v1`. The optional conductor is recorded under `binding.spacer`. The material name identifies the spacer. Supply the measured or calibrated coupling coefficients separately. An unversioned `rkky` stays in its legacy representation and cannot run as an active coupling.

ProblemIR records the requested intent, including endpoint identity, coupling family, signed `J1`/`J2` constants or a full Ru series, exchange averaging mode, and `capability_policy` in `ProblemIR`. The resolved execution is recorded separately. Validation errors identify invalid endpoint kinds (such as non-surface endpoints for `rkky`/`interlayer_exchange`), invalid surface selectors, contradictory `exchange` mode/parameter combinations, or non-finite constants. The planner rejects unsupported combinations when a requested coupling family lacks solver support under `"require_runtime"`.

(python-api-interactions-inter-region-couplings-discrete-realization)=
## Discrete realization

The Python contract supplies typed endpoint records and capability policy in `ProblemIR`; discrete cross-interface stencils and surface pairings are executed by the solver planners and backends across the four execution lanes:

| Backend lane | Authoring & IR | Runtime status & discretization notes |
|---|---|---|
| FEM CPU | Supported | IEC uses certified v3 facet pairs. An explicit spacer requires a metallic volume. FDM region overrides do not apply. Constant, uniform and mapped IEC use double precision. |
| FEM GPU | Supported | IEC uses certified v3 facet pairs. An explicit spacer requires a metallic volume. FDM region overrides do not apply. Constant, uniform and mapped IEC use double precision. |
| FDM CPU | Supported | Multilayer IEC uses the overlap of opposing faces. Single-layer region exchange uses neighbouring cells. Constant, uniform and mapped IEC use double precision. |
| FDM GPU | Supported | Multilayer IEC uses the overlap of opposing faces. Single-layer region exchange uses neighbouring cells. Constant, uniform and mapped IEC use double precision. |

(python-api-interactions-inter-region-couplings-implementation-mapping)=
## Implementation mapping

The authoritative implementations are `packages/fullmag-py/src/fullmag/model/couplings.py` (`class CouplingRegistry`, `class Coupling`, `class CouplingEndpoint`), `packages/fullmag-py/src/fullmag/couplings.py` (`fm.couplings` convenience constructors), and `packages/fullmag-py/src/fullmag/world.py` (`class StudyCouplingsHandle` and `class MagnetHandle`).

(python-api-interactions-inter-region-couplings-validation)=
## Validation

Focused repository unit tests covering `fm.CouplingRegistry` lowering and round-tripping include `test_class_api_exchange_coupling_lowers_to_ir` and `test_coupling_registry_round_trips_all_families`. The table tests cover a mutable input dictionary, rewriting a study from its scene, unit and domain rejection, and the 27-point series. The [runtime tests](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-runner/tests/rkky_ab/table.rs) recover both coefficients from energies at several angles and compare the field, torque and remanence on CPU and GPU.

(python-api-interactions-inter-region-couplings-limitations)=
## Limitations and Control Room

Inter-object and inter-region couplings (`fm.CouplingRegistry`) are inspected and toggled (`toggle-enabled`, `delete`) in Control Room via `CouplingInspectorPanel` (`apps/control-room/src/modules/inspector/inspectors/objects/physics/DemagAndCouplingSpecs.tsx`, backed by `MODEL_COUPLINGS_RESOURCE_KEY` and undo/redo history). Creating new custom coupling formulas or asymmetric tensor couplings without inspector fields remains `Python-only`. Explicit spin-mixing interfaces additionally surface `SpinInterfaceInspectorPanel` and FEM `tet4` facet orientation verification.

### Control Room support

| Python/API surface | Control Room path | Status | Transaction |
|---|---|---|---|
| Enabled state & inspection of explicit object/region couplings | `Model Explorer -> Physics / Couplings -> <coupling>` (`CouplingInspectorPanel`) | `partial` | `runAuthoringMutationWithHistory` via `MODEL_COUPLINGS_RESOURCE_KEY` |
| Spin interface parameters & `tet4` facet orientation check | `Model Explorer -> Physics / Spin Interfaces` (`SpinInterfaceInspectorPanel`) | `partial` | `verifySpinInterfaceMeshOrientation` & scene transaction |
| Custom tensor coupling laws without UI widgets | Python DSL | `Python-only` | Author in Python |

```{image} /_static/images/ui/inspector-physics-couplings-frozen-spins.png
:alt: Control Room Frozen Spins constraint inspector showing region-scoped pinning selection (frz_edge_pin on reg_pinning_ring) inside the Physics constraints view
:align: center
:width: 100%
```

See {doc}`/frontend/capability-register` and {doc}`/frontend/inspectors/physics-antennas-and-transport`.

(python-api-interactions-inter-region-couplings-scientific-bibliography)=
## Scientific bibliography

- P. Grünberg, R. Schreiber, Y. Pang, M. B. Brodsky, and H. Sowers, “Layered Magnetic Structures: Evidence for Antiferromagnetic Coupling of Fe Layers across Cr Interlayers,” *Physical Review Letters* **57**(19), 2442–2445 (1986), [doi:10.1103/PhysRevLett.57.2442](https://doi.org/10.1103/PhysRevLett.57.2442).
- P. Bruno, “Theory of interlayer magnetic coupling,” *Physical Review B* **52**(1), 411–439 (1995), [doi:10.1103/PhysRevB.52.411](https://doi.org/10.1103/PhysRevB.52.411).
- D. Suess, S. Koraltan, F. Slanovc, F. Bruckner, and C. Abert, “Accurate finite-difference micromagnetics of magnets including RKKY interaction: Analytical solution and comparison to standard micromagnetic codes,” *Physical Review B* **107**(10), 104424 (2023), [doi:10.1103/PhysRevB.107.104424](https://doi.org/10.1103/PhysRevB.107.104424) | [arXiv:2206.11063](https://arxiv.org/abs/2206.11063).

(python-api-interactions-inter-region-couplings-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/model/couplings.py) | `class CouplingRegistry` | public coupling registry (`exchange`, `rkky`, `interlayer_exchange`) and IR lowering |
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/model/couplings.py) | `class Coupling` | immutable coupling record and `to_ir()` validation |
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/model/couplings.py) | `class CouplingEndpoint` | object, region, and surface endpoint selectors |
| [`packages/fullmag-py/src/fullmag/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/couplings.py) | `registry` | `fm.couplings` convenience namespace (`object`, `region`, `surface`, `registry`) |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/world.py) | `class StudyCouplingsHandle` | `study.couplings` chainable study registration handle |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/world.py) | `class MagnetHandle` | `magnet.surface(selector)` endpoint helper |
| [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-ir/src/model.rs) | `IecBindingIR` | Versioned request for a single surface operator and its optional spacer. |
| [`crates/fullmag-plan/src/iec_spacer.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-plan/src/iec_spacer.rs) | `resolve` | Checks the nonmagnetic object and physical gap against the facing surfaces. |
| [`crates/fullmag-plan/src/mtj.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-plan/src/mtj.rs) | `resolve_v3_pair_interface` | Validates magnetic body contacts, marker ownership and orientation. |
| [`scripts/run_rkky_qualification.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/scripts/run_rkky_qualification.py) | `main` | Runs the CPU and GPU checks for constant and tabulated coupling. |
| [`crates/fullmag-ir/src/iec_map.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-ir/src/iec_map.rs) | `IecThicknessMapIR` | Validate the spatial grid and interpolate local thickness. |
| [`crates/fullmag-plan/src/iec_spatial.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-plan/src/iec_spatial.rs) | `resolve_spatial` | Sample each overlap or quadrature point and record the coefficient ranges. |
| [`examples/rkky_ru_map.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/examples/rkky_ru_map.py) | `ru_map` | Set up a varying Ru spacer in a Py bilayer. |
| [`crates/fullmag-ir/src/iec_table.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-ir/src/iec_table.rs) | `IecTableIR` | Validate one signed Ru series and resolve both coefficients and their bounds. |
| [`packages/fullmag-py/src/fullmag/model/iec_table.py`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/packages/fullmag-py/src/fullmag/model/iec_table.py) | `snapshot_iec_table` | Copy and check a complete calibration in SI units. |
| [`crates/fullmag-runner/tests/rkky_ab/table.rs`](https://github.com/MateuszZelent/fullmag/blob/15bcdaa1daca8451c7be52b375a597111db46562/crates/fullmag-runner/tests/rkky_ab/table.rs) | `suite` | Compare the native energy, field and torque with an independent angular reference. |
