---
title: Inter-region couplings
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
---

(public-docs-physics-interactions-inter-region-couplings)=
# Inter-region couplings

Inter-region couplings describe exchange between neighbouring regions or opposing surfaces. Fullmag can represent region `exchange`, `rkky` and bilinear/biquadratic `interlayer_exchange` in `ProblemIR`. The available runtime support is narrower than this list.

(physics-inter-region-couplings-problem-statement)=
## Physical problem

Inter-region couplings represent both discrete cell-to-cell exchange overrides ($A_{ab}$) across
adjacent `ObjectRegion` domains and opposing-surface bilinear/biquadratic RKKY interactions
($J_1, J_2$) across non-magnetic spacers.

(physics-inter-region-couplings-governing-equations)=
## Governing equations

For opposing surfaces,

```{math}
:label: eq-public-inter-region-couplings-coupling-surface-energy
\sigma_{\mathrm{surf}}
=
-J_1\,\mathbf m_a\cdot\mathbf m_b
-J_2(\mathbf m_a\cdot\mathbf m_b)^2,
\qquad
E_{\mathrm{surf}}=\int_{\Gamma_{ab}}\sigma_{\mathrm{surf}}\,\mathrm dS .
```

The dot product measures alignment across the interface. The bilinear term favours parallel alignment for positive $J_1$, while the squared term changes the energy of intermediate angles. Integrating over the interface gives the surface energy.

With this sign convention, positive $J_1$ favors parallel alignment. The sign and magnitude of
$J_2$ control whether collinear or canted configurations are favored and must be interpreted
from the full polynomial.

For adjacent material regions, the default exchange link is

```{math}
:label: eq-public-inter-region-couplings-coupling-harmonic
A_{ab}^{\mathrm{harm}}
=
\frac{2A_aA_b}{A_a+A_b},
\qquad
A_{ab}=sA_{ab}^{\mathrm{harm}},
\quad s\ge0.
```

The harmonic mean combines the positive stiffnesses on either side of an adjacent-cell link. The factor $s$ scales that link. This coefficient has units of exchange stiffness, while $J_1$ and $J_2$ describe energy per area.

An explicit mode uses authored $A_{ab}$; a disabled mode sets the link to zero. This cell-link
operator is not the same as a surface energy.

```{figure} /_static/diagrams/inter-region-couplings-exchange-rkky.svg
:alt: Cell-face exchange between adjacent regions and a separate interface energy between two magnetic layers. The oscillating curve illustrates possible material behaviour.
:width: 100%
:name: fig-inter-region-couplings-exchange-rkky
:figclass: fm-physics-figure

Panel (a) shows adjacent-cell exchange. Panel (b) shows an illustrative oscillation with spacer thickness. Its `authored_only` label refers to the original unversioned `rkky` request. The executable interface below uses given $J_1,J_2$ in each run. The curve is not a material law evaluated by the solver.
```

(physics-inter-region-couplings-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $J_1,J_2$ | surface-coupling coefficients | $\mathrm{J\,m^{-2}}$ |
| $A_a,A_b,A_{ab}$ | exchange stiffness/link coefficient | $\mathrm{J\,m^{-1}}$ |
| $\Gamma_{ab}$ | coupled surface set | $\mathrm{m^2}$ |
| $\mathrm dS$ | surface measure | $\mathrm{m^2}$ |
| $s$ | harmonic-mean scale | $1$ |

(physics-inter-region-couplings-discrete-realization)=
## Capability matrix

| Solver | Device | Authoring / IR | Executable realization | Scientific qualification | Exact boundary |
|---|---|---|---|---|---|
| FDM | CPU | `interlayer_exchange` or `rkky` with `execution="iec_v1"` | Multilayer surface pairs and single-layer region exchange | FP64 energy, variations and relaxation | The CPU reference uses face overlap. Region overrides require the array-of-structures path. |
| FDM | GPU | `interlayer_exchange` or `rkky` with `execution="iec_v1"` | CUDA multilayer surface pairs and single-layer region exchange | FP64 energy, variations and relaxation | A change of spacer thickness changes the dipolar separation. It does not rescale the specified IEC. |
| FEM | CPU | `interlayer_exchange` or `rkky` with `execution="iec_v1"` | Surface energy on paired P1 facets | FP64 energy, variations and relaxation | A v3 pair and a positive paired area are required. No FDM region-face overrides. |
| FEM | GPU | `interlayer_exchange` or `rkky` with `execution="iec_v1"` | Native GPU evaluation on the same certified P1 facets | FP64 energy, variations and relaxation | The same pairing rules apply. Unsupported requests fail during planning. |

(physics-inter-region-couplings-python-api)=
## Python API and stage-first example

### Public API parameters

| Python API | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR field |
|---|---|---|---|---|---|---|---|
| `study.couplings.exchange.mode` | `str` | `"harmonic_mean"` | — | `"harmonic_mean"`, `"explicit"`, or `"disabled"` | selects inter-region cell-face exchange rule | FDM CPU/GPU (single-layer), FEM unsupported | `couplings[].parameters.mode` |
| `study.couplings.exchange.scale` | `float \| None` | `None` | $1$ | non-negative float when `mode="harmonic_mean"` | dimensionless multiplier $s \ge 0$ on $A_{ab}^{\mathrm{harm}}$ | FDM CPU/GPU (single-layer), FEM unsupported | `couplings[].parameters.scale` |
| `study.couplings.exchange.inter_exchange` | `float \| None` | `None` | $\mathrm{J\,m^{-1}}$ | required non-negative float when `mode="explicit"` | explicit interface exchange stiffness $A_{ab}$ | FDM CPU/GPU (single-layer), FEM unsupported | `couplings[].parameters.inter_exchange` |
| `study.couplings.rkky.J1` | `float` | required | $\mathrm{J\,m^{-2}}$ | Finite signed coefficient | bilinear surface RKKY coupling constant $J_1$ | Constant IEC on eligible FDM and FEM pairs on CPU and GPU | `couplings[].parameters.j1` |
| `study.couplings.interlayer_exchange.J1` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | Required for constant IEC and for rkky. Omit for a table. | bilinear interlayer coupling constant $J_1$ | Constant IEC on eligible FDM and FEM pairs on CPU and GPU | `couplings[].parameters.j1` |
| `study.couplings.interlayer_exchange.law` | `dict \| None` | `None` | $1$ | One iec_table.v1 Ru series. Excludes J1 and J2. | Thickness-dependent bilinear and biquadratic exchange | Physical Ru spacer in FDM and FEM on CPU and GPU | `couplings[].parameters.law` |
| `study.couplings.interlayer_exchange.J2` | `float \| None` | `None` | $\mathrm{J\,m^{-2}}$ | Finite value when supplied | biquadratic interlayer coupling constant $J_2$ | Constant IEC on eligible FDM and FEM pairs on CPU and GPU | `couplings[].parameters.j2` |
| `study.couplings.rkky.execution` | `str \| None` | `None` | $1$ | Use `"iec_v1"` for `rkky` only | Explicitly lower bilinear RKKY to constant IEC with J2 = 0 | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.requested_kind` |
| `study.couplings.rkky.spacer` | `str \| None` | `None` | $1$ | Requires `spacer_material` | Object ID of the nonmagnetic conductor filling the gap | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.object_id` |
| `study.couplings.rkky.spacer_material` | `str \| None` | `None` | $1$ | Requires `spacer` | Nonmagnetic material label for the spacer | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.material` |
| `study.couplings.rkky.spacer_thickness_m` | `float \| None` | `None` | $\mathrm{m}$ | Positive and consistent with the physical gap | Optional nominal spacer thickness in metres | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.thickness_m` |
| `study.couplings.interlayer_exchange.spacer` | `str \| None` | `None` | $1$ | Requires `spacer_material` | Object ID of the nonmagnetic conductor filling the gap | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.object_id` |
| `study.couplings.interlayer_exchange.spacer_material` | `str \| None` | `None` | $1$ | Requires `spacer` | Nonmagnetic material label for the spacer | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.material` |
| `study.couplings.interlayer_exchange.spacer_thickness_m` | `float \| None` | `None` | $\mathrm{m}$ | Positive and consistent with the physical gap | Optional nominal spacer thickness in metres | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].parameters.binding.spacer.thickness_m` |
| `study.couplings.interlayer_exchange.spacer_thickness_map` | `dict \| None` | `None` | $\mathrm{m}$ | Requires law and an explicit Ru spacer. Cover the full active interface. | Local effective thickness in global XY | Planar FDM and certified FEM on CPU and GPU | `couplings[].parameters.binding.spacer.thickness_map` |
| `study.couplings.interlayer_exchange.surface_selector` | `object \| None` | `None` | $1$ | For `interlayer_exchange` with two objects | Select facing surfaces with `auto_facing` or specify the surface endpoints separately | FDM and FEM on CPU and GPU with an eligible pair | `couplings[].source.selector and target.selector` |
| `Coupling.capability_policy` | `str` | `"require_runtime"` | — | `"require_runtime"` or `"authored_only"` | controls whether non-executable IR entries reject at planning or remain schema-only | all lanes (planner gate) | `couplings[].capability_policy` |

### Stage-first example

```python
# %% Study, execution lane, and magnetic body
import fullmag as fm

nm = 1.0e-9
study = fm.study("region_exchange_reference")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(cell_size=(2 * nm, 2 * nm, 2 * nm))
body = study.geometry(fm.Box(40 * nm, 20 * nm, 4 * nm), name="film")
body.Ms = 8.0e5
body.Aex = 13.0e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

left = body.add_region("left", fm.Box(20 * nm, 20 * nm, 4 * nm).translate((-10 * nm, 0.0, 0.0)))
right = body.add_region("right", fm.Box(20 * nm, 20 * nm, 4 * nm).translate((10 * nm, 0.0, 0.0)))
study.couplings.exchange(source=left, target=right, mode="explicit", inter_exchange=13.0e-12)
study.stages.add_relax(stage_id="relax", algorithm="llg_overdamped", dt=5.0e-13, max_steps=500, tolT=1.0e-6)
```

The two region shapes are explicitly displaced; overlapping identical boxes must not be presented
as a left/right partition.

### Executable surface terms

Use `interlayer_exchange` for the full constant polynomial. For a bilinear term, use `rkky` with `execution="iec_v1"`. This lowers to the same operator with $J_2=0$. Enabling an unversioned `rkky` request under `require_runtime` still fails. Use `authored_only` for storage when no execution is intended.

An explicit conductor can fill the gap. Its object identifier, material label and optional nominal thickness travel with the coupling. The solver checks the geometry within $10^{-15}$ m. In multilayer FDM the separation enters magnetostatics and the two magnetic faces share overlap weights. In FEM a v3 certificate identifies the metallic region and paired facets. The nonmagnetic volume carries no independent magnetization. See the [executable Python example](../../../python-api/interactions/inter-region-couplings.md).

### Thickness dependence in a fixed Ru layer

Use `study.couplings.interlayer_exchange(..., law=...)` with a physical
conductor. With no map, the measured gap between the facing surfaces
selects a single pair of signed coefficients. A static
`spacer_thickness_map` supplies an effective thickness $d(x,y)$ for
interlayer exchange. First interpolate thickness, then evaluate the
piecewise-linear series for each coefficient. Interpolating $J_1$ and
$J_2$ directly on the spatial grid would miss knots crossed inside a cell.

FDM samples at the centre of each active overlap and weights by its area.
FEM samples at six [Dunavant points](https://doi.org/10.1002/nme.1620210612)
per certified triangle pair. At each set of barycentric coordinates use the
XY midpoint between the two traces, retaining the mean face area as weight.
This also covers tapered spacers. Both faces must lie inside the map.
At each point the local energy density is
$-J_1(d)c-J_2(d)c^2$ with $c=\mathbf m_1\cdot\mathbf m_2$. Both traces use
the same $J_1(d)+2J_2(d)c$ in the field. The modal operator also uses the
local second derivative. Refine the interface mesh near abrupt steps or
align element edges with them. A subcell step can otherwise be missed.

A useful check splits a uniform pair of noncollinear films into equal
halves with opposite $J_1$ and zero $J_2$. The integrated IEC energy and
net torque vanish, while the two halves start to precess in opposite
directions. Replacing the map by its spatial mean loses this response.

For a concrete calibration, see [Belmeguenai et al., Fig. 1(b)](https://doi.org/10.1103/PhysRevB.76.104414)
and the [Py/Ru/Py dynamics example](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/examples/rkky_ru.py).
This room-temperature series covers Ni81Fe19(30 nm)/Ru/Ni81Fe19(30 nm).
The two fitted coefficients were digitized separately. Effective coupling
from ferromagnetic resonance alone cannot determine both coefficients.
Changing either ferromagnet or its preparation requires a matching series.

(physics-inter-region-couplings-problem-ir)=
## ProblemIR

```json
{
  "coupling_id": "exchange:bilayer_left:bilayer_right",
  "kind": "exchange",
  "source": {"kind": "region", "object": "bilayer", "region_id": "bilayer:left"},
  "target": {"kind": "region", "object": "bilayer", "region_id": "bilayer:right"},
  "enabled": true,
  "parameters": {
    "kind": "exchange",
    "mode": "explicit",
    "inter_exchange": 1.3e-11
  },
  "capability_policy": "require_runtime"
}
```

(physics-inter-region-couplings-validation)=
## Validation boundary

Python (`packages/fullmag-py/src/fullmag/model/couplings.py`) validates endpoint kind, selector
names, mode/policy enums, and scalar consistency (with `coupling_id` uniqueness and canonical
identifiers checked during `to_ir()` lowering). The planner (`crates/fullmag-plan/src/fdm.rs`)
resolves region IDs, material coefficients, backend capability, and `ExchangeFaces` link
materialization before execution.

## Required numerical validation

For a uniform Ru spacer, test all 27 tabulated pairs plus an interior
point, and use a separate synthetic law with a known zero. Measure
interfacial energy at 0°, 60°, 90° and 180° and compare the field and torque
at 60° with their analytic values. With $e$ denoting energy per unit area,
$(e(180°)-e(0°))/2$ recovers $J_1$ and
$e(90°)-(e(0°)+e(180°))/2$ recovers $J_2$. Check a change in the input law
at fixed geometry and reject extrapolation. These checks exercise the
operator. Holding out interior samples tests interpolation within one
series. Neither check establishes the transferability of that series.

For each of the four FP64 implementations the constant-IEC tests compare 54 angular configurations with the analytic energy. They also check opposite torques, canted minima at 60° and 90°, and the energy difference between parallel and antiparallel alignment for three spacer thicknesses. At fixed `J1=-5e-4` and `J2=0` the latter difference, antiparallel minus parallel, is −1 mJ/m². The wider validation programme includes the following checks.

- parallel/antiparallel/canted energy ordering for $J_1,J_2$;
- derivative of surface energy versus torque/field;
- disabled-link exact decoupling;
- harmonic versus explicit region-link coefficients;
- interface and surface-area convergence;
- endpoint orientation and face-pair symmetry;
- rejection of duplicate surface pairs, inconsistent thickness and non-facing surfaces,
- verified CPU reference alongside any GPU surface-coupling implementation.

(physics-inter-region-couplings-limitations)=
## Limitations and roadmap

A static map changes only the interlayer exchange. Geometry, volume mesh,
magnetostatic separation and transport retain the reference gap. Moving
boundaries and an electronic-structure calculation of the coupling are
outside this model. Supply a series for the actual stack. No extrapolation
is allowed. Laterally uniform dynamic-matrix reductions reject maps.

(physics-inter-region-couplings-scientific-bibliography)=
## Scientific bibliography

1. P. Grünberg, R. Schreiber, Y. Pang, M. B. Brodsky, and H. Sowers, “Layered Magnetic Structures: Evidence for Antiferromagnetic Coupling of Fe Layers across Cr Interlayers,” *Physical Review Letters* **57**(19), 2442–2445 (1986). [doi:10.1103/PhysRevLett.57.2442](https://doi.org/10.1103/PhysRevLett.57.2442).
2. S. S. P. Parkin, N. More, and K. P. Roche, “Oscillations in exchange coupling and magnetoresistance in metallic superlattice structures: Co/Ru, Co/Cr, and Fe/Cr,” *Physical Review Letters* **64**(19), 2304–2307 (1990). [doi:10.1103/PhysRevLett.64.2304](https://doi.org/10.1103/PhysRevLett.64.2304).
3. P. Bruno, “Theory of interlayer magnetic coupling,” *Physical Review B* **52**(1), 411–439 (1995). [doi:10.1103/PhysRevB.52.411](https://doi.org/10.1103/PhysRevB.52.411).
4. D. Suess, S. Koraltan, F. Slanovc, F. Bruckner, and C. Abert, “Accurate finite-difference micromagnetics of magnets including RKKY interaction: Analytical solution and comparison to standard micromagnetic codes,” *Physical Review B* **107**(10), 104424 (2023). [doi:10.1103/PhysRevB.107.104424](https://doi.org/10.1103/PhysRevB.107.104424) | [arXiv:2206.11063](https://arxiv.org/abs/2206.11063) (CC-BY).
5. L. Körber, A. Hempel, A. Otto, R. Gallardo, Y. Henry, J. Lindner, and A. Kákay, “Finite-element dynamic-matrix approach for propagating spin waves: Extension to mono- and multi-layers of arbitrary spacing and thickness,” *AIP Advances* **12**(11), 115206 (2022). [doi:10.1063/5.0107457](https://doi.org/10.1063/5.0107457) | [Open-access PDF (CC-BY)](https://pubs.aip.org/aip/adv/article-pdf/doi/10.1063/5.0107457/16475837/115206_1_online.pdf) | [arXiv:2207.01519](https://arxiv.org/abs/2207.01519).

(physics-inter-region-couplings-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

Requested intent preserves the authored coupling kind (`exchange`, `rkky`, `interlayer_exchange`),
endpoint selectors, mode, coefficients, `capability_policy`, and execution request.
Resolved execution records the selected solver, device, precision, `ExchangeFaces` materialization, and
capability decision. Validation errors reject malformed endpoints, conflicting mode/parameter
combinations, duplicate `coupling_id` values, and non-finite coefficients before runtime.
An explicit `rkky` request records `binding.requested_kind="rkky"`. It produces one `interlayer_exchange` operator. Unsupported combinations include an illegal pair or an unversioned active `rkky` request. The planner rejects these cases without switching devices or changing the interaction.

(physics-inter-region-couplings-assumptions-and-validity)=
## Assumptions and validity

The authored model is valid only within the continuum, discretization, boundary, and capability
limits stated on this page. Region-to-region `exchange` overrides act only across adjacent active
FDM faces sharing a cell boundary; non-adjacent regions produce no link unless a surface-coupling
operator is explicitly implemented and qualified.

(physics-inter-region-couplings-implementation-mapping)=
## Implementation mapping

Python owns authoring and serialization (`packages/fullmag-py/src/fullmag/model/couplings.py`,
`packages/fullmag-py/src/fullmag/world.py`), `ProblemIR` (`crates/fullmag-ir/src/model.rs`) owns
canonical intent, `crates/fullmag-plan/src/fdm.rs` (`materialize_region_exchange_couplings`) owns
FDM legality and face-override materialization, and backend kernels (`crates/fullmag-engine/src/fdm/cpu/fields.rs`
AoS reference and CUDA `face_xp/yp/zp` buffers) own numerical evaluation. The interface planner validates both magnetic endpoints. The spacer resolver checks the conductor separately. In FEM a surface contribution is distributed by the magnetic mass matrix at the trace nodes.

(physics-inter-region-couplings-source-code-index)=
## Source-code index

| Repository path | Stable symbol / area | Responsibility |
|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/packages/fullmag-py/src/fullmag/model/couplings.py) | `class CouplingEndpoint` | typed region or surface endpoint descriptor |
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/packages/fullmag-py/src/fullmag/model/couplings.py) | `class Coupling` | validated coupling record and `to_ir()` lowering |
| [`packages/fullmag-py/src/fullmag/model/couplings.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/packages/fullmag-py/src/fullmag/model/couplings.py) | `class CouplingRegistry` | public `exchange`, `rkky`, and `interlayer_exchange` registry |
| [`packages/fullmag-py/src/fullmag/world.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/packages/fullmag-py/src/fullmag/world.py) | `class StudyCouplingsHandle` | stage-first `study.couplings` facade |
| [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/model.rs) | `CouplingIR` | canonical tagged coupling record |
| [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/model.rs) | `CouplingKindIR` | canonical coupling-kind enum (`Exchange`, `Rkky`, `InterlayerExchange`) |
| [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/model.rs) | `CouplingEndpointIR` | canonical region/surface endpoint IR enum |
| [`crates/fullmag-plan/src/fdm.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-plan/src/fdm.rs) | `materialize_region_exchange_couplings` | FDM region-to-region exchange face materialization and capability gate |
| [`crates/fullmag-engine/src/fdm/cpu/fields.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-engine/src/fdm/cpu/fields.rs) | `soa_fast_path_rejection_reason` | routes `exchange_faces` overrides to AoS CPU reference path |
| [`crates/fullmag-ir/src/model.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/model.rs) | `IecBindingIR` | Versioned request for a single surface operator and its optional spacer. |
| [`crates/fullmag-plan/src/iec_spacer.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-plan/src/iec_spacer.rs) | `resolve` | Checks the nonmagnetic object and physical gap against the facing surfaces. |
| [`crates/fullmag-plan/src/mtj.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-plan/src/mtj.rs) | `resolve_v3_pair_interface` | Validates magnetic body contacts, marker ownership and orientation. |
| [`scripts/run_rkky_qualification.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/scripts/run_rkky_qualification.py) | `main` | Runs the CPU and GPU checks for constant and tabulated coupling. |
| [`crates/fullmag-ir/src/iec_map.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/iec_map.rs) | `IecThicknessMapIR` | Validate the spatial grid and interpolate local thickness. |
| [`crates/fullmag-plan/src/iec_spatial.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-plan/src/iec_spatial.rs) | `resolve_spatial` | Sample each overlap or quadrature point and record the coefficient ranges. |
| [`examples/rkky_ru_map.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/examples/rkky_ru_map.py) | `ru_map` | Set up a varying Ru spacer in a Py bilayer. |
| [`crates/fullmag-ir/src/iec_table.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-ir/src/iec_table.rs) | `IecTableIR` | Validate one signed Ru series and resolve both coefficients and their bounds. |
| [`packages/fullmag-py/src/fullmag/model/iec_table.py`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/packages/fullmag-py/src/fullmag/model/iec_table.py) | `snapshot_iec_table` | Copy and check a complete calibration in SI units. |
| [`crates/fullmag-runner/tests/rkky_ab/table.rs`](https://github.com/MateuszZelent/fullmag/blob/91d4b45f5db74560c716c1093d4512477995a82f/crates/fullmag-runner/tests/rkky_ab/table.rs) | `suite` | Compare the native energy, field and torque with an independent angular reference. |
