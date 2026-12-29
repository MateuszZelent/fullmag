# Thermal Brown noise

- Status: canonical interaction note for the public four-lane stochastic thermal-field contract
- Last updated: 2026-12-22
- Public owner: `public_docs/site/physics/interactions/thermal-noise/index.md`
- Python owner: `public_docs/site/python-api/interactions/thermal-noise.md`

(problem-statement)=
## 1. Scope and ownership

Fullmag represents thermal noise as an additive Brown stochastic effective field
in the LLG field assembly across all four solver/device lanes (`FDM CPU`, `FDM GPU`,
`FEM CPU`, and `FEM GPU`) under fixed-step FP64 Stratonovich Heun dynamics
(Milestone 3.3). It is not a deterministic conservative energy term, and the
current public contract does not expose a standalone thermal energy observable.
The canonical semantic term is `EnergyTermIR::ThermalNoise`, while the planner
retains temperature and the resolved seed policy (`Fixed` vs `SystemEntropy`
resolved to a nonzero 64-bit runtime seed) on the execution plan and provenance.

This note separates the common stochastic law from the four numerical lanes and
their exact fail-closed boundaries (`FP32`, GPU adaptive stepping, `RK4`/`ABM3`
on multilayer FDM, and conservative `Relaxation`/`Eigenmodes`). Stochastic
equipartition and B5 300 K verification in development builds remain distinct
from formal managed release qualification (`validation_state = "unvalidated"`
until source-bound managed release receipts are recorded).

(governing-equations)=
## 2. Implemented discrete law

For a magnetic degree of freedom `i`, the sampled field is

```{math}
:label: eq-thermal-field
\mathbf H_{\mathrm{therm},i}^{\,n}
=\sigma_i^{\,n}\,\boldsymbol\xi_i^{\,n},
\qquad
\boldsymbol\xi_i^{\,n}\sim\mathcal N(\mathbf 0,\mathbf I_3),
```

where the implemented standard deviation is

```{math}
:label: eq-thermal-sigma
\sigma_i^{\,n}
=
\sqrt{
\frac{2\,\alpha_i\,k_{\mathrm B}\,T}
{\gamma_{\mu0}\,\mu_0\,M_{s,i}\,V_i\,\Delta t_n}}
.
```

The field is assembled additively:

```{math}
:label: eq-thermal-effective-field
\mathbf H_{\mathrm{eff},i}^{\,n}
=\mathbf H_{\mathrm{det},i}^{\,n}
+\mathbf H_{\mathrm{therm},i}^{\,n},
```

and the surrounding Stratonovich Heun LLG integrator converts the resulting field
into the magnetization derivative. The thermal module does not apply the LLG
torque, the gyromagnetic factor, damping, or an additional `\mu_0` conversion
after the field has been sampled.

`\gamma_{\mu0}` is the bare gyromagnetic input used by the Brown sampler. It
must not be replaced by

```{math}
:label: eq-thermal-gamma-bar
\bar\gamma=\frac{\gamma_{\mu0}}{1+\alpha^2}
```

inside the Brown denominator. The Gilbert reduction is applied by the LLG RHS
where that lane implements it; applying the reduction both in the field
amplitude and in the RHS changes the realized variance.

The discrete magnetic moment volume is solver- and layer-dependent:

```{math}
:label: eq-thermal-fdm-volume
V_{i,l}=V_{\mathrm{cell},l}=\Delta x\,\Delta y\,\Delta z_l
\qquad\text{for variable-}\Delta z_l\text{ multilayer FDM layer }l,
```

with per-cell $M_{s,i}$ and $\alpha_i$ supported natively on both multilayer FDM
CPU and CUDA FP64 fixed-step Heun. For FEM P1 magnetization on tetrahedral,
swept-prism (`mixed_certificate_v3`), or mixed conformal meshes with uniform,
nodal, or sharp piecewise-constant DG0 saturation magnetization $M_{s,e}$, the
variational lumped nodal magnetic moment is assembled over active elements:

```{math}
:label: eq-thermal-fem-dg0-moment
W_i = \sum_{e} M_{s,e} \int_e N_i(\mathbf r)\,\mathrm dV,
\qquad
\sigma_i^{\,n}
=
\sqrt{
\frac{2\,\alpha_i\,k_{\mathrm B}\,T}
{\gamma_{\mu0}\,\mu_0\,W_i\,\Delta t_n}}
.
```

For uniform/nodal $M_s$, $W_i$ reduces to $M_{s,i} V_i$ using MFEM's lumped mass
row sums (and geometric tet4 nodal volumes when mass assembly is absent); FEM GPU
requires device-resident `node_volumes` and uploaded `ms_weighted_node_volumes`
for DG0/variational MTJ stacks before launch.

The variance implied by the source law is

```{math}
:label: eq-thermal-variance
\operatorname{Var}\!\left[H_{\mathrm{therm},i,k}^{\,n}\right]
=\sigma_i^{2,n}
=
\frac{2\,\alpha_i\,k_{\mathrm B}\,T}
{\gamma_{\mu0}\,\mu_0\,M_{s,i}\,V_i\,\Delta t_n}
```

for Cartesian component `k` when the component draw is standard normal. In
fixed-step Heun integration, reusing the same draw $\mathbf H_{\mathrm{therm},i}^{\,n}$
across predictor and corrector stages yields the Stratonovich equilibrium
interpretation tested against Boltzmann equipartition across all four lanes.

The draws are independent between Cartesian components, degrees of freedom and
accepted intervals:

```{math}
:label: eq-thermal-independence
\left\langle \xi_{i,k}^{\,n}\,\xi_{j,l}^{\,m}\right\rangle
=\delta_{ij}\,\delta_{kl}\,\delta_{nm}.
```

The factor $\delta_{nm}$ is a condition on the random streams. The variance of
one step does not test it. Its observable consequence is the covariance of the
impulse accumulated over $N$ accepted intervals,

```{math}
:label: eq-thermal-impulse
\mathbf J_i=\sum_{n=0}^{N-1}\mathbf H_{\mathrm{therm},i}^{\,n}\,\Delta t_n,
\qquad
\left\langle J_{i,k}\,J_{i,l}\right\rangle
=\delta_{kl}\sum_{n=0}^{N-1}\left(\sigma_i^{\,n}\right)^2\Delta t_n^2 .
```

The FDM CUDA lanes draw from cuRAND `Philox4x32-10`. The offset argument of
`curand_init` counts single 32-bit outputs, and one three-component FP64 draw
consumes several of them. Using the accepted-interval index as that offset
therefore makes consecutive intervals reuse the same words. Each interval
instead receives its own 64-bit generator key,

```{math}
:label: eq-thermal-stream-key
K_n=\mathcal S\!\left(s\oplus(n+1)\,\varphi_{64}\right),
\qquad
\varphi_{64}=\mathtt{0x9E3779B97F4A7C15},
```

with the cell index as the Philox subsequence and offset zero. The product is
taken modulo $2^{64}$. $\mathcal S$ is the SplitMix64 finalizer, which is
bijective, and $\varphi_{64}$ is odd, so different intervals of one seed have
different keys. The single exception is the zero key, which is replaced by
$\varphi_{64}$. When a stream needs a second index, such as a layer or a
half-kick of the mechanical Langevin bath, that index is mixed first and its
result replaces $s$. Combining both products in one exclusive-or would give
equal keys to different index pairs.

### 2.1 Statistical checks of realized fields

The Brown field contract checks each solver/device lane using 256 magnetic
cells or nodes over 256 successive accepted intervals (65,536 samples per
Cartesian component). For a fixed seed, require absolute mean divided by
sigma at most 0.03, variance divided by sigma squared in [0.95, 1.05], and
absolute Pearson correlation at most 0.03 for xy, xz, yz and for lag one
within each component. The checks use realized fields and report measured
statistics. Rejected trials reuse the same interval and do not add samples.
These finite sample gates test the generator and scaling; they do not establish
full physical qualification or bitwise equality between devices.

### 2.2 Stream identity and continuation

FEM CPU stream version 2 derives the seed for its `mt19937_64` engine as
$K_n=\mathcal S(s\oplus\mathcal S(n))$, where $s$ is the resolved
64-bit seed and $n$ is the zero-based accepted interval index. Here
$\mathcal S$ is the SplitMix64 mixing function including its increment.
The ordered construction separates seed and interval roles. For a fixed seed,
distinct interval indices yield distinct engine keys. Different seed/index
pairs can still map to the same 64-bit key. Historical FEM CPU streams used
$\mathcal S(\mathcal S(s)\oplus\mathcal S(n))$ and therefore repeated keys
for swapped pairs and on the diagonal. Replaying a historical realization
requires its original implementation and standard-library normal distribution.

W wielowarstwowym FDM dla zachowanego układu warstw każdy strumień
korzysta z własnego klucza warstwy oraz wspólnego numeru przedziału.
Po przejściu między etapami Run na CPU i CUDA numer tego przedziału
jest sumą przesunięcia z poprzedniego etapu i liczby kroków przyjętych
lokalnie. Pierwsza próbka stanu ma numer kroku zero. Zmiana liczby
zapisywanych wierszy nie może zmieniać przesunięcia. Test z dwiema
warstwami MTJ porównuje pięć kroków z podziałem na dwa i trzy kroki
dla ustalonego ziarna oraz ziarna już pobranego z entropii.

For single-grid FDM and FEM time evolution, the next accepted thermal index
must fit in an unsigned 64-bit counter. An exhausted stream fails before
starting a trial, preserving the previous accepted state.
A continuous sequence of Run stages carries the resolved seed and the next
accepted thermal interval into the following stage when the requested seed
policy is unchanged. A reused FEM session must start at the same interval
as a freshly created session bound to that continuation, even though its
local stage counter starts at zero.
An explicit seed change, a reset or a separately started
run begins a new stream. Rejected trials reuse the interval draw. Restoring a
solver checkpoint retains its own saved counter and seed. For an in-process UI pause, continuation must retain the backend's accepted
thermal counter and resolved seed together with its integrator caches and the
next proposed timestep. A pause is a boundary between accepted steps; it does
not consume a thermal interval. A new stage starts with its authored timestep
policy even if the physical backend is reused. Replacing the backend or the
magnetization is not an exact resume and must be rejected as such. Process
recovery uses the separate solver checkpoint contract.

The thermal counter
is independent of the output sampling cadence and of the physical clock.
The recorded generator identity is lane-specific and does not promise bitwise
replay across devices, standard libraries or generator versions.

For FEM CPU, the nodal moment weights are fixed by the imported mesh, magnetic
mask and saturation magnetization. Their cached assembly is valid for that
material realization's lifetime and must be invalidated when any of these
inputs is reimported. Temperature and timestep change the sigma scaling and
do not require reassembling the weights.

There is no current deterministic thermal energy term:

```{math}
:label: eq-thermal-no-energy
E_{\mathrm{therm}}\ \text{is not defined by the public interaction contract};
\qquad
\mathbf H_{\mathrm{therm}}\ \text{is a stochastic field drive only}.
```

(symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Definition | SI unit |
|---|---|---|
| $\mathbf H_{\mathrm{therm},i}^{\,n}$ | sampled thermal effective field at degree of freedom $i$ and accepted interval $n$ | $\mathrm{A\,m^{-1}}$ |
| $\sigma_i^{\,n}$ | standard deviation of one Cartesian thermal-field component | $\mathrm{A\,m^{-1}}$ |
| $\boldsymbol\xi_i^{\,n}$ | three-component standard-normal draw | $1$ |
| $\mathbf H_{\mathrm{eff},i}^{\,n}$ | total effective field passed to the LLG RHS | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm{det},i}^{\,n}$ | deterministic effective-field sum before Brown noise | $\mathrm{A\,m^{-1}}$ |
| $\alpha_i$ | Gilbert damping parameter, scalar or resolved field | $1$ |
| $k_{\mathrm B}$ | Boltzmann constant, $1.380649\times10^{-23}$ | $\mathrm{J\,K^{-1}}$ |
| $T$ | absolute temperature | $\mathrm{K}$ |
| $\gamma_{\mu0}$ | bare gyromagnetic input used in the Brown denominator | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\bar\gamma$ | Gilbert-reduced gyromagnetic ratio used only where the LLG RHS requires it | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{N\,A^{-2}}$ |
| $M_{s,i}$ | saturation magnetization at degree of freedom $i$ | $\mathrm{A\,m^{-1}}$ |
| $V_i$ | cell volume or FEM nodal volume | $\mathrm{m^3}$ |
| $V_{i,l}$ | variable-$\Delta z_l$ multilayer FDM cell volume | $\mathrm{m^3}$ |
| $W_i$ | variational DG0 $M_s$-weighted nodal magnetic moment integral | $\mathrm{A\,m^2}$ |
| $\Delta t_n$ | timestep used for the sampled accepted interval | $\mathrm{s}$ |
| $i$ | FDM cell or FEM node index | $1$ |
| $n$ | accepted stochastic interval index | $1$ |
| $k$ | Cartesian component index | $1$ |
| $j$ | second FDM cell or FEM node index | $1$ |
| $l$ | second Cartesian component index in a covariance; layer index in $\Delta z_l$ | $1$ |
| $m$ | second accepted interval index | $1$ |
| $\delta_{ij}$ | Kronecker delta, also used for component and interval indices | $1$ |
| $N$ | number of accumulated accepted intervals | $1$ |
| $\mathbf J_i$ | thermal field impulse accumulated over $N$ intervals | $\mathrm{A\,s\,m^{-1}}$ |
| $s$ | resolved nonzero 64-bit thermal seed | $1$ |
| $K_n$ | 64-bit Philox key of accepted interval $n$ | $1$ |
| $\mathcal S$ | SplitMix64 finalizer on 64-bit integers | $1$ |
| $\varphi_{64}$ | odd 64-bit SplitMix64 increment | $1$ |
| $\mathcal A$ | active magnetic FDM-cell set or FEM magnetic-node mask | $1$ |
| $\Delta x,\Delta y,\Delta z_l$ | FDM cell lateral dimensions and layer-$l$ thickness | $\mathrm{m}$ |
| $E_{\mathrm{therm}}$ | deliberately absent standalone deterministic thermal energy | $\mathrm{J}$ |

The unit in the `\mu_0` row is written as `\mathrm{N\,A^{-2}}`; the field
amplitude returned by the source is in `\mathrm{A\,m^{-1}}`, not tesla.

(assumptions-and-validity)=
## 4. Assumptions, validity, and non-claims

The current contract assumes a quasistatic material parameter set over each
accepted interval, positive temperature, positive damping, positive
gyromagnetic input, positive saturation magnetization, positive degree-of-
freedom volume/moment, and positive fixed timestep $\Delta t$. Native field
routines return zero when the required positive factors are not available. The
public Python `ThermalNoise` object is stricter and rejects non-positive
temperatures; `Problem.temperature=0` is instead allowed as an explicit disabled
state.

The implementation relies on fixed-step Stratonovich Heun (`integrator="heun"`,
FP64) across all four lanes for canonical thermal sLLG. It does **not** claim
support for temperature-dependent material laws $M_s(T)$, longitudinal
high-temperature fluctuations (an LLB model is required near $T_C$), heat
transport, FP32 thermal execution on multilayer FDM or FEM GPU, adaptive FEM GPU
thermal stepping, or stochastic `Relaxation`/`Eigenmodes` execution.

The sampled field has no FEM boundary condition, weak boundary integral,
Poisson operator, or mesh-interface term. A magnetic mask controls whether a
degree of freedom receives a draw; nonmagnetic FEM nodes (including non-magnetic
spacers) and inactive FDM cells are zeroed or skipped by their respective source
paths.

(discrete-realization)=
## 5. Backend and qualification matrix

| Solver family | Execution backend | Status | Implemented realization and qualification boundary |
|---|---|---|---|
| FDM | CPU | partial | FP64 counter-based `splitmix64` + Box–Muller field across single-grid and variable-$\Delta z_l$ multilayer stacks (`three_d` and `dense`) with fixed-step Heun and per-cell `ms_field`/`alpha_field`; Boltzmann equipartition FDT and B5 300 K Voronoi vortex tests pass in development builds; `validation_state` remains `unvalidated` pending managed release receipts. |
| FDM | GPU | partial | CUDA FP64 (`demag_fp64.cu` single-grid and `multilayer_heun.cu` cuRAND Philox, both with one SplitMix64 key per accepted interval) executes fixed-step Heun thermal sLLG with per-cell `ms_field`/`alpha_field` and zero warm-step H2D/D2H transfers; multilayer FP32, `RK4`, `ABM3`, adaptive stepping, and `Relaxation` fail closed; `validation_state` remains `unvalidated`. |
| FEM | CPU | partial | Native MFEM CPU nodal Brown sampler (`std::mt19937_64`) consumes lumped/variational DG0 $W_i$ across Tet4, Prism6 (`mixed_certificate_v3`), and mixed P1 topologies in FP64 dynamics; accepts `H_therm` output; `Relaxation`/`Eigenmodes` reject fail-closed; `validation_state` remains `unvalidated`. |
| FEM | GPU | partial | `CAP-THERM-GPU-001` lifted for **dynamic FP64 fixed-step Heun** on Tet4 and `mixed_certificate_v3` Prism6 MTJ stacks via deterministic `splitmix64` Box–Muller (`thermal_kernels.cu`) using uploaded `ms_weighted_node_volumes` with zero hot-loop host transfers and zero CPU fallback; FP32, GPU adaptive thermal, and `Relaxation`/`Eigenmodes` fail closed; `validation_state` remains `unvalidated`. |

The matrix is a support statement, not a claim of managed release qualification.
Requested solver/device/precision and resolved planner outcome remain separate
provenance values (`requested_seed_policy`, `resolved_seed_policy`,
`resolved_seed`, `accepted_interval_index`).

(python-api)=
## 6. Python API

(finite-fem-thermal-spectrum)=
### Thermal spin-wave spectrum of a finite film

The finite sample is evolved by the FEM CPU stochastic LLG with the Brown field above.
The equilibrium spectrum is estimated after a thermal warmup with the static bias applied.
Open exchange boundaries and the magnetostatic field of the finite sample are retained.
A wavevector labels the spatial Fourier projection of the fluctuations in the finite
sample. The actual normal modes can contain several spatial Fourier components.

The observable is the reduced magnetization component averaged over each magnetic cross-section.

```{math}
:label: eq-thermal-cross-section
s_c(x,t) = \frac{\int_{A_x} M_s m_c\,\mathrm{d}A}{\int_{A_x} M_s\,\mathrm{d}A}.
```

| Symbol | Definition | SI unit |
|---|---|---|
| $s_c$ | cross-section average of reduced magnetization | $1$ |
| $m_c$ | local reduced magnetization component | $1$ |
| $M_s$ | local saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $A_x$ | magnetic cross-section at coordinate $x$ | $\mathrm{m^2}$ |
| $\mathrm{d}A$ | cross-section area measure | $\mathrm{m^2}$ |
| $x$ | coordinate along the sample | $\mathrm{m}$ |
| $t$ | physical time | $\mathrm{s}$ |
| $c$ | selected Cartesian component index | $1$ |
The mean over the sampled time trace is removed at each probe. The temporal and
spatial Hann windows and one-sided power normalization follow the finite-k dynamic
structure factor contract. The use of a transverse average sets the detection
weighting. Comparing peak heights with BLS requires the experimental optical
weighting and frequency resolution.

`fm.FiniteKResponseAnalysis` accepts `thermal_sample_period_s` and
`thermal_warmup_s` in seconds. A positive sample period opts in explicitly.
Warmup defaults to zero and must be finite and nonnegative. Both values are
serialized without conversion in `problem_meta.runtime_metadata.spin_wave_response`
under the same names. The stage must be a FEM CPU time-evolution stage with a
positive Brown temperature, positive Gilbert damping, open boundaries, and a
P1 tetrahedral mesh. The thermal spectrum path rejects a driven configuration.
Only the selected component needs to be projected and no field autosave is required.

| Python parameter | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `FiniteKResponseAnalysis.thermal_sample_period_s` | `float \| None` | `None` | $\mathrm{s}$ | finite and positive when set | physical sampling period for thermal power | FEM CPU double | `problem_meta.runtime_metadata.spin_wave_response.thermal_sample_period_s` |
| `FiniteKResponseAnalysis.thermal_warmup_s` | `float` | `0.0` | $\mathrm{s}$ | finite and nonnegative; requires thermal sampling when nonzero | physical warmup before the first sample | FEM CPU double | `problem_meta.runtime_metadata.spin_wave_response.thermal_warmup_s` |

The computation reuses the P1 cross-section operator and signed finite-k FFT in
`crates/fullmag-runner/src/spin_wave_sampling.rs`. Acceptance requires the
synthetic transform and authoring regression checks, followed by stochastic
convergence in sampling length, timestep, mesh and seed ensemble on an executed
open sample. The FEM GPU status of the Brown field remains as in the table above.
The FDM lanes do not currently publish this finite-k observable.

The sample clock limits the integration step to hit each output time. A completed
record requires at least four samples and at most 4,194,304 samples times probes.
The reduced trace stays in memory. The output contains one-sided power per bin
and its axes in `analysis/dynamic_structure_factor.1d.v1.json`. Its source type
is `brown_thermal_equilibrium`. Antenna-source and phase arrays are absent.
The reference configuration is `examples/fem_cofeb_finite_thermal_spectrum.py`.

Reference: [Slöetjes, Hjörvarsson and Kapaklis, Appl. Phys. Lett. 118, 142407 (2021)](https://doi.org/10.1063/5.0048789).

The canonical public object is `fullmag.ThermalNoise`. The flat scripting API
and `StudyBuilder` convenience method configure the same canonical object.

```python
# %% Construct and inspect the canonical stage-first study
import fullmag as fm

nm = 1.0e-9
study = fm.study("thermal_noise_4lane")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
body = study.geometry(fm.Box(40 * nm, 40 * nm, 10 * nm), name="free_layer")
body.Ms = 8.0e5
body.Aex = 13.0e-12
body.alpha = 0.05
body.m = fm.texture.uniform(0.0, 0.0, 1.0)
study.exchange()
study.thermal_noise(temperature=300.0, seed=123)
study.solver(integrator="heun", fix_dt=3.0e-14)
study.stages.add_run(stage_id="thermal_heun", until=1.2e-11)
```

The `# %%` markers make the example directly usable as notebook cells. The
example serializes the authoring contract; it does not silently claim that a
managed release qualification run has been executed.

| Python parameter or entry point | Type | Default | SI unit | Validation domain and failure | Meaning | Backend support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `ThermalNoise.temperature` | `float` | required | $\mathrm{K}$ | strictly $T>0$; non-positive values raise `ValueError` | temperature used by the Brown law | FDM CPU/GPU (FP64 multilayer/single-grid) & FEM CPU/GPU (FP64 dynamic Heun) | `energy_terms[].temperature` |
| `ThermalNoise.seed` | `int \| None` | `None` | $1$ | `None` requests `system_entropy` resolved nonzero `resolved_seed`; supplied value must be $>0$ (`seed <= 0` raises `ValueError`) | requested stochastic replay policy | FDM CPU/GPU & FEM CPU/GPU (per-lane deterministic replay when fixed) | `energy_terms[].seed` |
| `Problem.temperature` | `float \| None` | `None` | $\mathrm{K}$ | `None` disables; zero is allowed; negative or conflicting values raise `ValueError` | top-level Brown temperature compatibility field | planner-dependent across FDM/FEM lanes | `temperature` |
| `fullmag.thermal_noise` | function `(temperature, seed=None)` | — | $\mathrm{K}$ | delegates to `ThermalNoise`; rejects conflicting duplicates | flat API authoring convenience | same as `ThermalNoise` | `energy_terms[]` |
| `StudyBuilder.thermal_noise` | method `(temperature, seed=None)` | — | $\mathrm{K}$ | delegates to `ThermalNoise` and returns the builder | fluent authoring convenience | same as `ThermalNoise` | `energy_terms[]` |
| `SaveField("H_therm")` or thermal snapshot output | `str` | not requested | $\mathrm{A\,m^{-1}}$ | FDM planners reject direct `H_therm` materialization (observe via `H_eff`); FEM CPU materializes nodal `H_therm` | requested sampled thermal field output | lane-specific (`FEM CPU` only for direct field; `H_eff` across all 4 lanes) | `study.sampling.outputs[]` |

`seed=None` is not the same as `seed=0`: Python omits the seed field for
`None` and records `requested_seed_policy = "system_entropy"` before resolving
and logging a nonzero 64-bit `resolved_seed` at execution time, while `seed=0`
is rejected fail-closed. A fixed seed requests replay within a single lane, not
bitwise identity across different RNG algorithms or solvers.

(problem-ir)=
## 7. ProblemIR, normalization, and failure semantics

The explicit object lowers to the following canonical term fragment:

```json
{"kind": "thermal_noise", "temperature": 300.0, "seed": 123}
```

When no fixed seed is supplied (`seed=None`), the serialized term is:

```json
{"kind": "thermal_noise", "temperature": 300.0}
```

`Problem.temperature` is a separate top-level IR field. When both the term and
the top-level field are authored, the Python and planner validators require
agreement within `1e-6 K`; they do not add the values. The planner resolves
the stochastic policy into `ThermalSeedConfig`:

```json
{"temperature": 300.0,
 "thermal_seed_config": {"policy": "fixed", "seed": 123}}
```

For an omitted seed, the planned policy is `system_entropy` and the runtime
resolves a nonzero entropy seed before execution so both CPU and CUDA kernels
execute deterministically inside each step and record `resolved_seed_policy`,
`resolved_seed`, and `accepted_interval_index` in `metadata.json`.

(round-trip-and-failure-semantics)=
## 8. Round-trip and failure semantics

Requested intent (`ThermalNoise.temperature`, optional positive `seed` or
`system_entropy`, requested backend/device/precision, and `"auto"` selection)
always remains distinct from resolved execution (resolved backend lane, resolved
nonzero runtime seed, integrator, volume/moment realization, and GPU execution
receipts).

Validation errors fail closed prior to planning/execution: non-finite or
non-positive `ThermalNoise.temperature`, negative `Problem.temperature`,
`seed <= 0` (including `seed=0`), duplicate `ThermalNoise` declarations, and
disagreement $>10^{-6}\;\mathrm{K}$ between `ThermalNoise.temperature` and
`Problem.temperature` all reject explicitly.

Unsupported combinations fail closed at planner, runner, and native C++/CUDA
boundaries without silent CPU fallback or silent temperature dropping:

| Unsupported combination | Fail-closed result |
|---|---|
| Two `ThermalNoise` terms or `T` mismatch | Planner/Python reject duplicate or conflicting declarations. |
| `seed=0` at planner, runner, or GPU dispatch | Rejected fail-closed (`thermal_seed == 0` never silently runs GPU replay). |
| Multilayer FDM with `FP32`, `RK4`, `ABM3`, adaptive stepping, or `Relaxation` | Rejected fail-closed; fixed-step FP64 Heun is the admitted stochastic scheme. |
| Single-grid FDM with adaptive timestep or `ABM3` | Rejected fail-closed; fixed-step Heun is required. |
| FEM GPU with `FP32`, adaptive timestep, or `v1/v2` legacy mixed-P1 without `mixed_certificate_v3` thermal admission | Rejected fail-closed at planner, runner, and C++ `fem_mesh.cpp` with `fallback=none`. |
| FEM CPU/GPU `Relaxation` or `Eigenmodes` with active temperature | Rejected fail-closed across planner, runner (`fem_temperature_present`), and C++ `precession_enabled == 0`. |
| Direct FDM `H_therm` output | Planner rejects direct materialization (`H_eff` carries the observable). |

(implementation-mapping)=
## 9. Implementation mapping

The implementation separates Python authoring, `ProblemIR`, planner admission,
runner provenance, and solver kernels so no single file hides solver-specific
units or volume definitions:

- **Python & `ProblemIR`**: `packages/fullmag-py/src/fullmag/model/energy.py` (`class ThermalNoise`) and `packages/fullmag-py/src/fullmag/model/problem.py` (`class Problem`) validate temperature and seed constraints and lower into `crates/fullmag-ir/src/study.rs` (`EnergyTermIR`, `ThermalSeedConfig`).
- **Planners & runtime scope**: `crates/fullmag-plan/src/fdm.rs` (`plan_fdm`, `plan_fdm_multilayer`) and `crates/fullmag-plan/src/fem.rs` (`plan_fem`) resolve `ThermalSeedConfig` and enforce fixed-step FP64 / GPU / adaptive / relaxation legality; `crates/fullmag-plan/src/mesh.rs` (`mixed_p1_v3_scope_failed_predicates`) and `crates/fullmag-runner/src/lib.rs` (`validate_and_check_mixed_v3_runtime_scope`) enforce identical dynamic fixed-step rules for `mixed_certificate_v3` MTJ stacks, paired with `backends/fem/core/fem_mesh.cpp` (`validate_supported_physics_topology`).
- **Provenance**: `crates/fullmag-runner/src/artifacts.rs` (`thermal_execution_provenance`) records `requested_seed_policy`, `resolved_seed_policy`, `resolved_seed`, and `accepted_interval_index`.
- **FDM solvers**: `crates/fullmag-engine/src/fdm/cpu/fields.rs` (`thermal_field_add_into_step`, `thermal_field_add_into_soa`) implements counter-based SplitMix64 + Box–Muller across cell volumes; `backends/fdm/gpu/cuda/runtime/thermal_stream.cuh` (`thermal_interval_key`) derives the Philox key of each accepted interval for every CUDA lane; `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` (`generate_thermal_noise_fp64_kernel`) and `demag_fp32.cu` (`generate_thermal_noise_fp32_kernel`) sample the single-grid field, which `combine_effective_field_fp64_kernel` and `combine_effective_field_fp32_kernel` add to the effective field; `backends/fdm/gpu/cuda/integrators/multilayer_heun.cu` (`generate_multilayer_thermal_noise_fp64_kernel`) executes variable-$\Delta z_l$ multilayer FP64 Philox thermal Heun with SplitMix64 per-layer/step keys and per-cell `ms_field`/`alpha_field`.
- **FEM solvers**: `backends/fem/core/fem_element_quadrature_material.cpp` (`ms_weighted_nodal_mass`) computes variational DG0 $W_i$; CPU sampling uses `backends/fem/cpu/mfem/interactions/thermal_brown_sigma.cpp` (`thermal_brown_sigma`), `thermal_brown_sampler.cpp` (`refresh_thermal_brown_field`), and `thermal_brown_field.cpp` (`add_thermal_brown_field`); GPU sampling uses `backends/fem/gpu/cuda/interactions/thermal/thermal_kernels.cu` (`fullmag_cuda_thermal_field_blocks`) dispatched via `backends/fem/gpu/cuda/integrators/rk/rk_thermal_field.cu` (`gpu_rk_compute_thermal_field_contribution`).

(validation)=
## 10. Validation

Development-build evidence in Milestone 3.3 spans five verification layers:

1. **Single-step FDT variance across variable $\Delta z_l$ & heterogeneity (`mtj_m3_3b_multilayer_fdm_thermal.rs`):** Test `m3_3b_multilayer_fdt_variance_scaling_across_dz_and_heterogeneity_cpu_and_gpu` verifies analytical $\langle \Delta m_\perp^2 \rangle$ on variable-$dz$ ($2\;\mathrm{nm} / 6\;\mathrm{nm}$) stacks with spatially split $(M_s, \alpha)$ fields on both FDM CPU and CUDA FP64, while `m3_3b_multilayer_mtj_variable_dz_cpu_gpu_replay_provenance_and_zero_transfers` checks deterministic replay, `SystemEntropy` nonzero `resolved_seed` provenance, and zero warm-step H2D/D2H transfers.
2. **Four-lane Boltzmann equipartition FDT (`mtj_m3_3c_four_lane_thermal_fdt_b5.rs`):** Test `four_lane_boltzmann_equipartition_fdt_replay_and_system_entropy` runs fixed-step Heun ($\alpha = 0.5$, $B_0 = 2.0\;\mathrm{T}$, $T = 300\;\mathrm{K}$, $dt = 3\times 10^{-14}\;\mathrm{s}$) across all four lanes on RTX 3080, obtaining equipartition ratios $R = \langle E_{\mathrm{tot}} - E_{\min}\rangle / (N k_{\mathrm B} T) \in [0.9987, 1.0206]$ (`fdm_cpu` $0.9987$, `fdm_gpu` $1.0205$, `fem_cpu` $1.0048$, `fem_gpu` $1.0206$), exact $T=0$ $E_{\min}$ controls, fixed-seed replay parity ($\le 10^{-13}$), `SystemEntropy` nonzero seed resolution, and zero hot-loop device transfers.
3. **B5 300 K Voronoi vortex & Prism6 split-interface MTJ parity (`mtj_m3_3c_four_lane_thermal_fdt_b5.rs`):** Test `four_lane_b5_voronoi_vortex_thermal_300k_and_prism6_mtj_parity` validates `Voronoi` + `ThermalNoise(300 K)` + `VortexCoreLocalEnergy` coexistence on multilayer FDM CPU/GPU and FEM Tet4 CPU/GPU plus 2-layer swept-prism (`mixed_certificate_v3`) `BrokenH1Robin` + `InterfaceCppSTT` + `ExternalCircuit` + `ThermalNoise(300 K)` on FEM CPU/GPU with zero CPU fallback.
4. **C++ / CUDA native contracts:** `fem_mesh_contract` (positive + fail-closed `mixed_certificate_v3` thermal gates) and `thermal_brown_contract` (`PASS`) verify native invariants.
5. **Fail-closed contract tests:** `m3_3b_multilayer_thermal_fail_closed_guards` and `four_lane_thermal_fail_closed_contract_guards` prove planner/runtime rejection for FP32, `RK4`/`ABM3`/adaptive multilayer & GPU thermal, `Relaxation`, `seed=0`, duplicate terms, and temperature conflicts.

6. **Accumulated impulse of the single-grid CUDA lane (`examples/validation/fdm_gpu_thermal_noise_stream.py`):** The script integrates 4096 uncoupled macrospins for 200 fixed Heun steps on the executed CUDA lane, in FP64 and FP32, with the magnetization along each axis. It compares both transverse variances with {eq}`eq-thermal-impulse`, requires zero transverse correlation and zero mean drift within five standard errors, and checks bit-exact replay of a fixed seed.

   | Executed lane, magnetization along $y$ | Correlation, step index as offset | Correlation, one key per interval | Acceptance bound |
   |---|---|---|---|
   | FDM CUDA FP64, RTX 4080 SUPER | $-0.974$ | $-0.010$ | $0.078$ |
   | FDM CUDA FP32, RTX 4080 SUPER | $-0.985$ | $-0.035$ | $0.078$ |

   In an exchange-coupled periodic $80\times80\times2\;\mathrm{nm}$ film at $300\;\mathrm{K}$ and zero field, six seeds with the overlapping streams rotated the mean magnetization by $-0.461\pm0.009\;\mathrm{rad}$ in $50\;\mathrm{ps}$. With one key per interval the rotation was $+0.012\pm0.012\;\mathrm{rad}$.

Layers 1 and 2 do not detect overlapping streams. A single step contains no
pair of intervals, and the equilibrium energy depends only weakly on the
correlation between intervals.

These development-build suites qualify the `implemented` FP64 fixed-step Heun
execution capability (`CAP-THERM-GPU-001` resolved for dynamic fixed-step FP64),
while `validation_state` in `docs/specs/capability-matrix-v0.json` remains
`unvalidated` pending formal source-bound managed release qualification
receipts and full B5 $P_{\mathrm{rf}}^t$ RF sweep workflows in Control Room API v2.

(limitations)=
## 11. Limitations and deferred qualification

- No standalone deterministic thermal energy `E_therm` is defined or reported.
- Temperature is a uniform scalar; spatial temperature gradients $T(\mathbf r,t)$ and temperature-dependent $M_s(T), K_u(T)$ laws are outside this contract.
- `LLG+Brown` assumes constant $|M_s|$ and does not model longitudinal relaxation near the Curie temperature (requiring a separate LLB model).
- Multilayer FDM FP32 thermal noise, `RK4`/`ABM3` multilayer thermal integration, FEM GPU adaptive thermal stepping, FEM GPU `FP32` thermal noise, and thermal `Relaxation`/`Eigenmodes` remain fail-closed.
- CPU, CUDA FP64, CUDA FP32, and FEM lanes do not promise trajectory-wise bitwise equality for the same fixed seed; cross-lane parity is statistical (Boltzmann FDT and ensemble observables).
- Single-grid FDM CUDA results at $T>0$ computed before 2026-12-22 used the accepted-interval index as the Philox offset. Consecutive intervals shared random words, the impulse covariance was anisotropic, and the magnetization drifted. Those results do not satisfy {eq}`eq-thermal-independence` and must be recomputed. Fixed-seed trajectories of this lane differ from the earlier ones. The multilayer FDM CUDA, FDM CPU and FEM lanes were not affected.
- Formal source-bound managed release qualification receipts remain pending (`validation_state = "unvalidated"`).

(scientific-bibliography)=
## 12. Scientific bibliography

1. W. F. Brown Jr., “Thermal Fluctuations of a Single-Domain Particle,”
   *Physical Review*, 130, 1677 (1963),
   [doi:10.1103/PhysRev.130.1677](https://doi.org/10.1103/PhysRev.130.1677).
2. J. L. García-Palacios and F. J. Lázaro, “Langevin-dynamics study of the
   dynamical properties of small magnetic particles,” *Physical Review B*, 58,
   14937 (1998),
   [doi:10.1103/PhysRevB.58.14937](https://doi.org/10.1103/PhysRevB.58.14937).
3. J. Leliaert, J. Mulkers, J. De Clercq, A. Coene, M. Dvornik, and B. Van
   Waeyenberge, “Adaptively time stepping the stochastic
   Landau-Lifshitz-Gilbert equation at nonzero temperature: Implementation and
   validation in MuMax3,” *AIP Advances*, 7(12), 125010 (2017),
   [doi:10.1063/1.5003957](https://doi.org/10.1063/1.5003957).

(source-code-index)=
## 13. Source-code index

The adjacent `0406-thermal-noise.source-map.json` is the machine-readable
source map linking equations, symbols, Python API parameters, backend lanes,
and verified code/test symbols.

| Claim | Repository path | Stable symbol | Responsibility |
|---|---|---|---|
| Pauza FEM | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fem_thermal_resume_preserves_stream` | sprawdza ciągłość szumu na CPU i GPU |
| Statystyki FDM CUDA | `backends/fdm/tests/thermal_brown_contract_statistics.cpp` | `main` → `sample_gpu` | mierzy wariancję i korelacje dla FP32 oraz FP64 |
| Statystyki FEM CUDA | `backends/fem/tests/thermal_brown_contract_statistics.cpp` | `main` → `sample_gpu` | mierzy statystyki generatora GPU |
| Statystyki FDM CPU | `crates/fullmag-engine/tests/thermal_brown_statistics.rs` | `thermal_brown_fdt_and_correlations` | bada rzeczywiste pole termiczne |
| Pauza w sesji | `crates/fullmag-runner/src/interactive/runtime.rs` | `resume_paused_stage` | wznawia pracę z zachowanym stanem solvera |
| Adaptacja FDM CPU | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fdm_adaptive_resume_preserves_next_dt_and_error` | porównuje krok i kontroler po wznowieniu |
| Szum FDM CPU | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fdm_thermal_resume_preserves_stream` | porównuje kolejne przedziały termiczne |
| Złącze MTJ | `crates/fullmag-runner/tests/mtj_m3_3b_multilayer_fdm_thermal.rs` | `m3_3b_multilayer_thermal_preserves_stream_between_runs` | sprawdza zachowanie strumienia przy podziale na etapy |
| Adaptacja FDM CUDA | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fdm_cuda_adaptive_resume_preserves_next_dt_and_error` | kontroluje propozycję pierwszego kroku po pauzie |
| Szum FDM CUDA | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fdm_cuda_thermal_resume_preserves_stream` | sprawdza stan i ciągłość kursora termicznego |
| Adaptacja FEM | `crates/fullmag-runner/src/interactive_runtime.rs` | `paused_fem_adaptive_resume_preserves_next_dt_and_error` | kontroluje regulator po wznowieniu na CPU i GPU |
| Statystyki FEM CPU | `backends/fem/tests/thermal_brown_contract_statistics.cpp` | `main` → `sample_cpu` | mierzy faktyczne pole termiczne w węzłach |
| Warstwy FDM CPU | `crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs` | `MultilayerThermalStepGuard` | uwzględnia globalny numer przedziału w każdym strumieniu |
| Public term and IR serialization | `packages/fullmag-py/src/fullmag/model/energy.py` | `class ThermalNoise` | validates temperature/seed and emits `thermal_noise` |
| Problem-level consistency | `packages/fullmag-py/src/fullmag/model/problem.py` | `class Problem` | validates top-level temperature, duplicates, and conflicts |
| IR term | `crates/fullmag-ir/src/study.rs` | `EnergyTermIR` | serializes temperature and optional seed |
| Seed provenance enum | `crates/fullmag-ir/src/study.rs` | `ThermalSeedConfig` | stores fixed vs `system_entropy` request policy |
| Single-grid FDM planner | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm` | resolves temperature/seed and fail-closed single-grid rules |
| Multilayer FDM planner | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_multilayer` | admits fixed-step FP64 Heun thermal sLLG and rejects FP32/`RK4`/`ABM3`/adaptive |
| FEM planner | `crates/fullmag-plan/src/fem.rs` | `plan_fem` | admits dynamic FP64 Tet4 thermal sLLG on CPU/GPU and rejects FP32/GPU-adaptive/`Relaxation` |
| Mixed v3 planner guard | `crates/fullmag-plan/src/mesh.rs` | `mixed_p1_v3_scope_failed_predicates` | enforces `mixed_certificate_v3` dynamic fixed-step thermal admission |
| Mixed v3 C++ topology guard | `backends/fem/core/fem_mesh.cpp` | `validate_supported_physics_topology` | enforces native C++ `mixed_certificate_v3` dynamic thermal admission (`fallback=none`) |
| Runtime thermal provenance | `crates/fullmag-runner/src/artifacts.rs` | `thermal_execution_provenance` | records `requested_seed_policy`, `resolved_seed_policy`, `resolved_seed`, `accepted_interval_index` |
| FDM CPU SoA amplitude/RNG | `crates/fullmag-engine/src/fdm/cpu/fields.rs` | `thermal_field_add_into_soa` | cell-volume SplitMix64 + Box–Muller thermal field (SoA) |
| FDM CPU step amplitude/RNG | `crates/fullmag-engine/src/fdm/cpu/fields.rs` | `thermal_field_add_into_step` | cell-volume SplitMix64 + Box–Muller thermal field (step-indexed AoS) |
| FDM GPU interval key | `backends/fdm/gpu/cuda/runtime/thermal_stream.cuh` | `thermal_interval_key` | SplitMix64 key of one accepted interval, shared by all CUDA lanes |
| FDM GPU single-grid FP64 sampling | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `generate_thermal_noise_fp64_kernel` | CUDA FP64 Philox thermal field (single-grid) |
| FDM GPU single-grid FP64 addition | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `combine_effective_field_fp64_kernel` | adds the cached thermal field to `H_eff` |
| FDM GPU single-grid FP32 sampling | `backends/fdm/gpu/cuda/interactions/demag_fp32.cu` | `generate_thermal_noise_fp32_kernel` | CUDA FP32 Philox thermal field (single-grid) |
| FDM GPU single-grid FP32 addition | `backends/fdm/gpu/cuda/interactions/demag_fp32.cu` | `combine_effective_field_fp32_kernel` | adds the cached thermal field to `H_eff` |
| FDM GPU multilayer FP64 | `backends/fdm/gpu/cuda/integrators/multilayer_heun.cu` | `generate_multilayer_thermal_noise_fp64_kernel` | CUDA FP64 multilayer Philox + SplitMix64 layer/step key generator |
| FEM variational DG0 moment | `backends/fem/core/fem_element_quadrature_material.cpp` | `ms_weighted_nodal_mass` | assembles $W_i = \sum_e M_{s,e}\int_e N_i\,\mathrm dV$ |
| FEM CPU sigma | `backends/fem/cpu/mfem/interactions/thermal_brown_sigma.cpp` | `thermal_brown_sigma` | nodal Brown standard deviation using bare $\gamma_{\mu0}$ |
| FEM CPU sampler | `backends/fem/cpu/mfem/interactions/thermal_brown_sampler.cpp` | `refresh_thermal_brown_field` | volumes/moments, `mt19937_64` RNG, retry raw-draw reuse, mask |
| FEM CPU field addition | `backends/fem/cpu/mfem/interactions/thermal_brown_field.cpp` | `add_thermal_brown_field` | additive `H_eff` composition |
| FEM GPU thermal kernel | `backends/fem/gpu/cuda/interactions/thermal/thermal_kernels.cu` | `fullmag_cuda_thermal_field_blocks` | CUDA `splitmix64` + Box–Muller kernel with `ms_weighted_node_volumes` |
| FEM GPU RK dispatch | `backends/fem/gpu/cuda/integrators/rk/rk_thermal_field.cu` | `gpu_rk_compute_thermal_field_contribution` | device-resident thermal cache, validation, and kernel launch |
| Multilayer FDT test | `crates/fullmag-runner/tests/mtj_m3_3b_multilayer_fdm_thermal.rs` | `m3_3b_multilayer_fdt_variance_scaling_across_dz_and_heterogeneity_cpu_and_gpu` | variable-$\Delta z_l$ & heterogeneous $(M_s,\alpha)$ FDT variance gate |
| Four-lane Boltzmann FDT test | `crates/fullmag-runner/tests/mtj_m3_3c_four_lane_thermal_fdt_b5.rs` | `four_lane_boltzmann_equipartition_fdt_replay_and_system_entropy` | 4-lane Boltzmann equipartition, replay, and `SystemEntropy` provenance gate |
| B5 300 K & Prism6 MTJ test | `crates/fullmag-runner/tests/mtj_m3_3c_four_lane_thermal_fdt_b5.rs` | `four_lane_b5_voronoi_vortex_thermal_300k_and_prism6_mtj_parity` | 4-lane 300 K Voronoi vortex & Prism6 MTJ thermal parity gate |
| Compact thermal spectrum | `crates/fullmag-runner/src/spin_wave_sampling.rs` | `ThermalSpectrumCapture` | samples a finite mesh on the physical time clock and publishes projected power |
| Thermal interpolation | `crates/fullmag-runner/src/spin_wave_sampling.rs` | `build_p1_x_cross_section_operator` | integrates P1 magnetization with the saturation weights of each section |
| Accumulated impulse check | `examples/validation/fdm_gpu_thermal_noise_stream.py` | `evaluate` | transverse variance, correlation and drift on the executed CUDA lane |
| FEM contract tests | `backends/fem/tests/thermal_brown_contract.cpp` | `thermal_brown_gamma_convention_is_documented` | source and physical contract regression |
