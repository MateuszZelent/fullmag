---
title: Dispersive magnetoelastic eigenmodes
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
source_of_truth: packages/fullmag-py/src/fullmag/world.py, crates/fullmag-plan/src/dispersive_nep.rs, backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp
---

(public-docs-python-api-studies-dispersive-nep)=
# Dispersive magnetoelastic eigenmodes

`study.stages.add_dispersive_nep(...)` finds coupled magnetic and elastic modes in a selected
frequency window. The elastic response makes the magnetic operator depend on frequency, so the
problem is a nonlinear eigenvalue problem (NEP). It is distinct from the ordinary magnetic
`study.stages.add_eigenmodes(...)` study, which has no dynamical displacement field.

The current provider models a finite magnetoelastic slab. It requires FEM CPU in FP64, linear P1 elements for magnetization and displacement, and active magnetostriction. The planner rejects unsupported configurations.

(python-api-studies-dispersive-nep-problem-statement)=
## Physical problem

The stage linearizes about a static magnetic equilibrium and a pinned elastic displacement. It
searches for complex frequencies inside the requested positive-Hz interval. Magnetic and acoustic
modes hybridize when their resonances approach. The equilibrium remains at $\mathbf k=0$; a nonzero
`k_vector` applies Bloch phase only to the dynamic perturbation.

(python-api-studies-dispersive-nep-governing-equations)=
## Governing equations

With the implementation convention $e^{+\mathrm i\omega t}$, the coupled finite-element equations
are

```{math}
:label: eq-dispersive-nep-coupled
\begin{aligned}
Z_m(\omega)\boldsymbol\psi + K_{qu}\mathbf u &= 0,
&Z_m(\omega)&=A_{qq}+\mathrm i\omega(G_{qq}+D_{qq}),\\
K_{uq}\boldsymbol\psi+Z_u(\omega)\mathbf u&=0,
&Z_u(\omega)&=K_{uu}+\mathrm i\omega D_{uu}-\omega^2M_{uu}.
\end{aligned}
```

Here $\boldsymbol\psi$ is the magnetic perturbation in the tangent plane and $\mathbf u$ is the elastic displacement perturbation. $Z_m$ contains the magnetic stiffness, gyrotropic and damping terms. $Z_u$ contains elastic stiffness, damping and inertia. The blocks $K_{qu}$ and $K_{uq}$ couple the two fields. When $Z_u(\omega)$ is invertible, eliminating displacement gives the frequency-dependent magnetic operator

```{math}
:label: eq-dispersive-nep-schur
T(\omega)\boldsymbol\psi=0,
\qquad
T(\omega)=Z_m(\omega)-K_{qu}Z_u(\omega)^{-1}K_{uq}.
```

The elimination uses $\mathbf u=-Z_u(\omega)^{-1}K_{uq}\boldsymbol\psi$. The inverse is undefined at an elastic pole, and the reduced problem becomes sensitive near one.

The reduced operator acts on the magnetic perturbation alone. The solver checks its residual and the residual of the original coupled system. Candidates near an
acoustic pole or with too little magnetic participation are rejected. The implementation uses a
real split of the complex pencil with SLEPc's rational EPS solver.

For periodic cells, the Bloch gradient is $\mathcal D_{\mathbf k}=\nabla-\mathrm i\mathbf k$.
Magnetic and elastic meshes must share the declared periodic seams. If demagnetization is active,
the current periodic NEP path uses a finite air region with an explicit Dirichlet boundary; it does
not claim an open-domain magnetostatic solution.

(python-api-studies-dispersive-nep-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
| --- | --- | --- |
| $\omega$ | Complex angular eigenfrequency | $\mathrm{s^{-1}}$ |
| $\mathbf k$ | Dynamic Bloch wave vector | $\mathrm{rad\,m^{-1}}$ |
| $\boldsymbol\psi$ | Magnetic tangent perturbation | $1$ |
| $\mathbf u$ | Elastic displacement perturbation | $\mathrm{m}$ |
| $A_{qq}$ | Static magnetic tangent stiffness block | $\mathrm{J}$ |
| $G_{qq}$, $D_{qq}$ | Gyrotropic and magnetic damping blocks | $\mathrm{J\,s}$ |
| $K_{qu}$ | Elastic-to-magnetic coupling block | $\mathrm{J\,m^{-1}}$ |
| $K_{uq}$ | Magnetic-to-elastic coupling block | $\mathrm{N}$ |
| $K_{uu}$ | Elastic stiffness block | $\mathrm{N\,m^{-1}}$ |
| $D_{uu}$ | Elastic damping block | $\mathrm{N\,s\,m^{-1}}$ |
| $M_{uu}$ | Elastic mass block | $\mathrm{kg}$ |
| $Z_m(\omega)$, $T(\omega)$ | Magnetic impedance and reduced NEP operator | $\mathrm{J}$ |
| $Z_u(\omega)$ | Mechanical impedance | $\mathrm{N\,m^{-1}}$ |
| $\mathbf m_0$ | Static unit magnetization | $1$ |
| $\mathbf u_0$ | Pinned static displacement | $\mathrm{m}$ |
| $f_{\min}$, $f_{\max}$ | Requested frequency-window bounds | $\mathrm{Hz}$ |
| $\epsilon_{\mathrm{back}}$ | Relative backward error | $1$ |
| $p_m$ | Magnetic participation fraction | $1$ |

(python-api-studies-dispersive-nep-assumptions-and-validity)=
## Supported configurations

| Solver | Device | Status | Scope |
| --- | --- | --- | --- |
| FEM | CPU | Implemented | FP64 P1 magnetization and displacement; finite magnetoelastic slab; SLEPc rational EPS |
| FEM | GPU | Unsupported | Planner requires native FEM CPU; no fallback |
| FDM | CPU | Unsupported | No FDM NEP implementation |
| FDM | GPU | Unsupported | No FDM NEP implementation |

The supported model is passive and static. It needs both magnetic and elastic degrees of freedom
coupled by magnetostriction. Active acoustic drives, piezoelectricity, absorbing mechanical
boundaries, nonzero current or torque, and the unsupported nonlinear elastic kinematics are rejected.
Mechanical boundaries must be clamped, traction-free, or matching periodic pairs.

For nonzero `k_vector`, provide matching magnetic and mechanical periodic pairs on a conforming FEM
cell. Periodic cells require a supplied pinned displacement because the current quasistatic FEM
relaxation does not solve mechanical periodic seams. When demagnetization is enabled on a periodic
cell, the planner selects the supported Dirichlet airbox boundary and rejects Robin closure.

(python-api-studies-dispersive-nep-python-api)=
## Python API

The stage needs a preceding relaxation when `equilibrium_source="relax"`. Save displacement output
with `study.save("u", ...)` so the runner can verify and pin the relaxed elastic state.

```python
# %% Build a finite YIG/GGG slab
import math
import fullmag as fm

study = fm.study("dispersive_nep_yig_ggg")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=28e-9, order=1)
study.disable_demag()
study.exchange()

width = 45e-9
substrate_thickness = 160e-9
film_thickness = 16e-9
margin = 12e-9
study.universe(
    mode="manual",
    size=(width + 2 * margin, width + 2 * margin,
          substrate_thickness + film_thickness + 2 * margin),
    center=(0.0, 0.0, 0.5 * (film_thickness - substrate_thickness)),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=40e-9)

ggg = study.solid(
    fm.Box(width, width, substrate_thickness).translate((0, 0, -0.5 * substrate_thickness)),
    name="ggg",
    object_id="ggg-slab",
)
yig = study.geometry(
    fm.Box(width, width, film_thickness).translate((0, 0, 0.5 * film_thickness)),
    name="yig",
    object_id="yig-film",
)
damping = fm.MassProportionalDamping(eta_m_per_s=2e7)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9,
    rho=7080.0, damping=damping,
)
ggg.mechanical_bc.clamped(faces=("z-",))
yig.Ms = 140e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9,
    rho=5170.0, damping=damping,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic", B1=0.348e6, B2=0.696e6,
    include_rotation=False, anisotropy_reference="clamped",
)
bias_t = (4e-7 * math.pi) * (2 * math.pi * 5e9 / 2.211e5)
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Save the elastic equilibrium, then solve the coupled spectrum
study.save("u", every=1e-9)
study.stages.add_relax(
    stage_id="mechanical_equilibrium",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="direct",
    max_steps=2000,
    tolT=1e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_spectrum",
    equilibrium_source="relax",
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=3e9,
    frequency_max_hz=7e9,
    max_candidates=24,
)
```

### Stage parameters

All quantities use SI units. `stage_id` is optional and identifies the stage in the study pipeline.

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `stage_id` | `str \| None` | `None` | $1$ | Non-empty when supplied; otherwise Fullmag assigns a stage ID | Optional identifier for the dispersive NEP stage | FEM CPU FP64; no GPU or FDM implementation | `pipeline.stages[*].stage_id` |
| `frequency_min_hz` | `float` | required | $\mathrm{Hz}$ | Finite and positive; less than `frequency_max_hz` | Lower endpoint of the requested frequency window | FEM CPU FP64; no GPU or FDM implementation | `study.frequency_min_hz` |
| `frequency_max_hz` | `float` | required | $\mathrm{Hz}$ | Finite, positive, and greater than the minimum | Upper endpoint of the requested frequency window | FEM CPU FP64; no GPU or FDM implementation | `study.frequency_max_hz` |
| `equilibrium_source` | `Literal["provided", "relax"]` | `"relax"` | $1$ | `"relax"` requires an earlier relaxation stage | Source of the static magnetic and mechanical equilibrium | FEM CPU FP64; no GPU or FDM implementation | `study.equilibrium_source` |
| `k_vector` | `Sequence[float]` | `(0, 0, 0)` | $\mathrm{rad\,m^{-1}}$ | Three finite values in rad/m; nonzero values require matching periodic seams | Bloch wave vector applied to dynamic perturbations | FEM CPU FP64; no GPU or FDM implementation | `study.k_vector` |
| `provider` | `Literal["finite_elastic_slab"]` | `"finite_elastic_slab"` | $1$ | Only this provider is supported | Finite-slab model used for the magnetoelastic problem | FEM CPU FP64; no GPU or FDM implementation | `study.provider` |
| `engine` | `Literal["auto", "slepc_real_eps_rational"]` | `"auto"` | $1$ | Other engines raise `ValueError` | Requested nonlinear eigensolver | FEM CPU FP64; no GPU or FDM implementation | `study.engine` |
| `max_candidates` | `int` | `24` | $1$ | Integer in `[1,256]` | Maximum candidate eigenpairs requested from the solver | FEM CPU FP64; no GPU or FDM implementation | `study.max_candidates` |
| `backward_error_tol` | `float` | `1e-8` | $1$ | Finite and in `(0,1e-3]` | Maximum accepted relative backward error | FEM CPU FP64; no GPU or FDM implementation | `study.backward_error_tol` |
| `min_magnetic_participation` | `float` | `1e-8` | $1$ | Finite and in `(0,1]` | Minimum magnetic fraction for a published mode | FEM CPU FP64; no GPU or FDM implementation | `study.min_magnetic_participation` |
| `equilibrium_mechanics` | `fm.EquilibriumMechanicalState \| None` | `None` | $1$ | Required SHA-256 pin for a provided displacement; independent residual must be supplied | Pinned displacement state, residual, and optional hash | FEM CPU FP64; no GPU or FDM implementation | top-level `equilibrium_mechanical_state` |

`fm.EquilibriumMechanicalState` identifies the displacement tensor, optional strain tensor, measured
elastic residual, and optional SHA-256 digest. If the stage uses a provided equilibrium, the digest
must pin the displacement data. With a relaxation handoff, the runner uses the measured residual and
the saved displacement from that earlier stage.

(python-api-studies-dispersive-nep-problem-ir)=
## ProblemIR

`add_dispersive_nep` serializes to `study.kind="dispersive_nep"`. The stage pipeline retains its
ID and order; `equilibrium_mechanics`, when supplied, is stored with the problem-level equilibrium
state. Requested provider, engine, frequency interval, and wave vector remain in IR. The planner
records the resolved FEM CPU, FP64, P1 lane and the resolved SLEPc engine in execution provenance.

The following fields show the canonical payload shape; numerical values come from the example above:

```json
{
  "kind": "dispersive_nep",
  "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "auto", "fixed_timestep": null},
  "equilibrium_source": "relax",
  "frequency_min_hz": 3000000000.0,
  "frequency_max_hz": 7000000000.0,
  "k_vector": [0.0, 0.0, 0.0],
  "provider": "finite_elastic_slab",
  "engine": "slepc_real_eps_rational",
  "max_candidates": 24,
  "backward_error_tol": 1e-8,
  "min_magnetic_participation": 1e-8,
  "sampling": {"outputs": []}
}
```

(python-api-studies-dispersive-nep-round-trip-and-failure-semantics)=
## Round-trip and failure behavior

Script loading and stage export preserve the NEP parameters and pipeline order. Requested intent
remains in ProblemIR; resolved execution records the FEM CPU FP64 P1 and SLEPc choices separately.
`equilibrium_source="relax"` without an earlier relaxation stage raises `ValueError`. A provided
elastic state without a valid SHA-256 pin is rejected by planning. Validation errors identify invalid
inputs; unsupported combinations involving mechanics, boundaries, coupling, mesh order, precision,
backend, or device fail closed before execution.

The runner checks the equilibrium displacement, magnetic torque, candidate poles, coupled residuals,
backward error, and magnetic participation before it publishes each mode. A stage with no accepted
candidate does not claim a completed spectrum.

(python-api-studies-dispersive-nep-discrete-realization)=
## FEM CPU realization

The FEM assembly forms magnetic, elastic, and magnetoelastic blocks on a P1 mesh. The finite slab
provider resolves the rational dependence by introducing auxiliary variables and solving a real-split
SLEPc EPS problem. Each published mode is checked against the original complex Schur operator and
the coupled equations. The imaginary part of frequency follows the documented $e^{+\mathrm i\omega t}$
convention; positive imaginary part describes decay.

For periodic cells, the static displacement and magnetization are checked against the same seam
classes. The dynamic magnetic and elastic fields use the same Bloch vector. If demagnetization is
requested, the planner uses a finite Dirichlet airbox and keeps the static equilibrium field at
$\mathbf k=0$.

(python-api-studies-dispersive-nep-implementation-mapping)=
## Implementation mapping

| Claim | Repository path + symbol | Evidence |
| --- | --- | --- |
| Public arguments and stage lowering | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_dispersive_nep` | Python API and export tests |
| Study validation and IR | `packages/fullmag-py/src/fullmag/model/study.py` + `class DispersiveNep` | Python round-trip tests |
| Equilibrium pin and capability gates | `crates/fullmag-plan/src/dispersive_nep.rs` + `plan_fem_dispersive_nep` | Planner tests |
| FEM CPU lane selection | `crates/fullmag-plan/src/lib.rs` + `plan` | Planner tests |
| Coupled spectral assembly | `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` + `assemble_coupled_magnon_polaron_3d` | Native coupled-operator tests |
| NEP solve and certification | `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` + `certify_original_schur_operator` | Native NEP tests |
| JSON result metadata | `crates/fullmag-runner/src/autosave_zarr.rs` + `write_json_atomic` | Atomic result metadata tests |

(python-api-studies-dispersive-nep-validation)=
## Validation and outputs

Python tests exercise stage validation, IR conversion, and script round trips in
`packages/fullmag-py/tests/test_floquet_dispersive_stages.py`. Planner and native tests cover supported
and rejected seams, equilibrium inputs, complex operators, and spectral certificates. The source
suite does not qualify every material, mesh, or runtime combination.

Accepted results are written under `Result.output_dir/dispersive_nep/`. `spectrum.json` contains the
frequency, decay rate, magnetic participation, and certificate fields. Complex mode vectors are stored
in `mode_fields.zarr`; the resolved plan is recorded in `resolved_fem_nep_plan.json`. These are output
artifacts, not fields on `Result`; see {doc}`../runtime/results`.

(python-api-studies-dispersive-nep-limitations)=
## Limitations

The supported provider is a finite elastic slab with passive magnetoelastic coupling. The API does
not model a semi-infinite acoustic substrate through an analytic radiation boundary, eddy-current
losses, active acoustic ports, piezoelectricity, or unsupported nonlinear mechanical kinematics.
FEM GPU and FDM CPU/GPU implementations are not available for this stage.

## Control Room support

Stage creation is currently Python-only. Inspect spectrum and mode-field artifacts through the result
folder; `Result` does not expose a dedicated NEP attribute.

(python-api-studies-dispersive-nep-scientific-bibliography)=
## Scientific bibliography

- S. Güttel and F. Tisseur, “The nonlinear eigenvalue problem,” *Acta Numerica* **26**, 1–94 (2017), [doi:10.1017/S0962492917000034](https://doi.org/10.1017/S0962492917000034).
- V. Mehrmann and H. Voss, “Nonlinear eigenvalue problems: a challenge for modern eigenvalue methods,” *GAMM-Mitteilungen* **27**, 121–152 (2004), [doi:10.1002/gamm.201490007](https://doi.org/10.1002/gamm.201490007).
- [SLEPc EPS documentation](https://slepc.upv.es/release/documentation/manual/eps.html).
- L. Körber et al., “Finite-element dynamic-matrix approach for propagating spin waves: Extension to mono- and multi-layers of arbitrary spacing and thickness,” *AIP Advances* **12**, 115206 (2022), [doi:10.1063/5.0107457](https://doi.org/10.1063/5.0107457). This paper describes wave-vector-dependent dipolar operators. FullMag uses a finite airbox here.

(python-api-studies-dispersive-nep-source-code-index)=
## Source-code index

| Equation or claim | Path + symbol | Responsibility | Evidence |
| --- | --- | --- | --- |
| Public stage arguments | `packages/fullmag-py/src/fullmag/world.py` + `StudyStagesBuilder.add_dispersive_nep` | Stage parameters and early validation | Python tests |
| Canonical study payload | `packages/fullmag-py/src/fullmag/model/study.py` + `class DispersiveNep` | Normalizes and serializes NEP inputs | Python IR tests |
| Planner support matrix | `crates/fullmag-plan/src/dispersive_nep.rs` + `plan_fem_dispersive_nep` | Checks P1 carrier, elastic coupling, equilibrium, and boundaries | Planner tests |
| Coupled equations | `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` + `assemble_coupled_magnon_polaron_3d` | Builds magnetic, elastic, demagnetizing, and coupling blocks | Native tests |
| Original NEP certificate | `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` + `certify_original_schur_operator` | Checks the original coupled problem and Schur residual | Native tests |
| Published JSON metadata | `crates/fullmag-runner/src/autosave_zarr.rs` + `write_json_atomic` | Atomically writes spectrum and resolved-plan metadata | Output tests |
