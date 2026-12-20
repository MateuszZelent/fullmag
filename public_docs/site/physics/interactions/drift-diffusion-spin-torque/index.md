---
title: Spin Hall drift-diffusion transport
status: partial
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-11-26
reviewed_revision: 752450f8d259ab97c76c36fe666d5474b02abe9a
---

(public-docs-physics-interactions-drift-diffusion-stt)=
# Spin Hall drift-diffusion transport

The spin Hall effect (SHE) converts charge flow into transverse spin flow. Fullmag can solve for charge and spin accumulation, then use the absorbed transverse spin current to calculate torque on the ferromagnet. The spin-current tensor records both the flow direction and the spin component.

This terminal page collects the physical model, public Python API, capability envelope, and source index in one reference. Jump to [equations](#physics-drift-diffusion-spin-torque-governing-equations), [interfaces](#boundaries-and-interfaces), [Python](#physics-drift-diffusion-spin-torque-python-api), [numerics](#physics-drift-diffusion-spin-torque-discrete-realization), or [validation](#physics-drift-diffusion-spin-torque-validation).

(physics-drift-diffusion-spin-torque-problem-statement)=
## Physical problem

A heavy metal (HM) carries conventional charge current. Spin-orbit scattering generates transverse
spin current and spin accumulation $\boldsymbol\mu_s$. At an oriented HM/FM interface, longitudinal
spin is transmitted or reflected while absorbed transverse spin torques the ferromagnet (FM).

```{figure} /_static/diagrams/spin-hall-hm-fm.svg
:alt: HM and FM stack with charge current, electric field, spin Hall current, spin accumulation, interface normal, magnetization, and torque.
:width: 100%
:name: fig-spin-hall-hm-fm
:figclass: fm-physics-figure

Fullmag convention map. The first index of $Q_{ia}$ is flow direction and the second is spin
polarization. Here the normal points from HM to FM.
```

Fullmag uses $e>0$, conventional current, and $\mathbf E=-\nabla V$. Here $\sigma$ is charge
conductivity, distinct from spin conductivity $\sigma_s$. The direct-SHE contribution is
proportional to $\theta_{\mathrm{SH}}\sigma(\mathbf n\times\mathbf E)$. Reversing
$\theta_{\mathrm{SH}}$, current, $\mathbf n$, or HM/FM orientation reverses the corresponding
polarization or flux. A material sign is meaningful only with these definitions.

(physics-drift-diffusion-spin-torque-governing-equations)=
## Governing equations

$\boldsymbol\mu_s$ is the full spin-channel voltage splitting: the channels are
$V+\boldsymbol\mu_s/2$ and $V-\boldsymbol\mu_s/2$. $Q_{ia}$ is charge-equivalent spin current;
$(\hbar/2e)Q_{ia}$ is angular-momentum current.

```{math}
:label: eq-dd-gradients
E_i=-\partial_iV,\qquad
G_{ia}=-\frac12\partial_i\mu_{s,a},\qquad
\mathcal J^s_{ia}=\frac{\hbar}{2e}Q_{ia}.
```

The electric field is the negative gradient of voltage. The spin-potential gradient uses half the full spin-channel voltage splitting. Multiplication by $\hbar/(2e)$ converts the charge-equivalent spin current to angular-momentum current.

### M1 one-way FDM face flux

```{math}
:label: eq-dd-m1-face-flux
\mathbf Q_i=P_f\mathbf m_{\mathrm{up}}J_{c,i}
+\theta_{\mathrm{SH},f}\sigma_f(\mathbf e_i\times\mathbf E_f)
-\frac{\boldsymbol\mu_{s,R}-\boldsymbol\mu_{s,L}}
{h_L/(2\sigma_{s,L})+h_R/(2\sigma_{s,R})}.
```

The face flux combines spin-polarized charge flow, direct spin Hall injection and diffusion between the two cells. The denominator accounts for the spin conductivity and distance on each side of the face.

Here $\sigma_f$ is accepted face charge conductivity and $\sigma_{s,L/R}$ are spin
conductivities.

`fv_spin_upwind_v1` chooses $\mathbf m_{\mathrm{up}}$ from the sign of $P_fJ_{c,i}$;
the central reference operator averages neighbors. The steady balance is

```{math}
:label: eq-dd-spin-balance
\partial_iQ_{ia}+R_{\mathrm{sf},a}+R_{J,a}+R_{\phi,a}=0,
\quad
\mathbf R_{\mathrm{sf}}=\frac{\sigma_s}{2\lambda_{\mathrm{sf}}^2}\boldsymbol\mu_s,
\quad
\mathbf R_J=\frac{\sigma_s}{2\lambda_J^2}(\boldsymbol\mu_s\times\mathbf m),
\quad
\mathbf R_\phi=\frac{\sigma_s}{2\lambda_\phi^2}
\mathbf m\times(\boldsymbol\mu_s\times\mathbf m).
```

The divergence of spin current balances spin-flip relaxation, exchange rotation and transverse dephasing. The three reaction terms have different effects on spin accumulation.

Only exchange rotation and dephasing torque the FM:

```{math}
:label: eq-dd-transport-torque
\mathbf T_{\mathrm{tr},G}=
-\frac{\gamma_e}{M_s}\frac{\hbar}{2e}(\mathbf R_J+\mathbf R_\phi).
```

Exchange rotation and dephasing transfer angular momentum to the magnetization. The prefactor converts the reaction terms to the Gilbert-form torque rate.

Absorbed transverse interface flux uses the same negative convention after area-to-volume
conversion. Backends convert the Gilbert-form source $\mathbf T_{\mathrm{tr},G}$ to the explicit
LLG right-hand side exactly once via $(\mathbf T_{\mathrm{tr},G}+\alpha\,\mathbf m\times\mathbf T_{\mathrm{tr},G})/(1+\alpha^2)$ (including FEM CPU `add_transport_stage_rhs`, masked strictly to `magnetic_node_mask`).

### M2 reciprocal FDM block

The current FDM implementation uses $\sigma_s$ in reciprocal polarization and SHE blocks. Older
target-contract prose using scalar charge $\sigma$ in these terms is not the implemented FDM law:

```{math}
:label: eq-dd-m2-charge
J_{c,i}=\sigma_\perp E_i+(\sigma_\parallel-\sigma_\perp)
(\mathbf m\cdot\mathbf E)m_i+\sigma_{\mathrm{AHE}}(\mathbf m\times\mathbf E)_i
+P\sigma_s m_aG_{ia}+\theta_{\mathrm{SH}}\sigma_s\epsilon_{ija}G_{ja}.
```

The charge current includes isotropic and anisotropic conduction, the anomalous Hall term, and reciprocal contributions from the spin-potential gradient.

```{math}
:label: eq-dd-m2-spin
Q_{ia}=\sigma_sG_{ia}+P\sigma_sE_im_a
+\theta_{\mathrm{SH}}\sigma_s\epsilon_{ika}E_k.
```

The spin-current tensor combines diffusion, polarized conduction and the direct spin Hall term. In $Q_{ia}$, $i$ denotes flow direction and $a$ denotes spin component.

M2 solves $(V,\mu_{s,x},\mu_{s,y},\mu_{s,z})$ per cell. The last charge term is inverse SHE; the
symmetric anisotropic term contains AMR/PHE and the cross product contains AHE.

(physics-drift-diffusion-spin-torque-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $V$ | charge electrochemical potential | $\mathrm{V}$ |
| $\boldsymbol\mu_s$ | full spin-channel splitting | $\mathrm{V}$ |
| $E_i$ | electric field | $\mathrm{V\,m^{-1}}$ |
| $G_{ia}$ | negative half-gradient of spin voltage | $\mathrm{V\,m^{-1}}$ |
| $J_{c,i}$ | conventional charge-current density | $\mathrm{A\,m^{-2}}$ |
| $Q_{ia}$ | charge-equivalent spin-current tensor; flow index first | $\mathrm{A\,m^{-2}}$ |
| $\sigma_s$ | spin conductivity and implemented M2 reciprocal coefficient | $\mathrm{S\,m^{-1}}$ |
| $P$ | signed transport polarization | $1$ |
| $\theta_{\mathrm{SH}}$ | signed spin Hall angle in the Fullmag convention | $1$ |
| $\lambda_{\mathrm{sf}},\lambda_J,\lambda_\phi$ | active reaction lengths | $\mathrm{m}$ |
| $\mathbf R_{\mathrm{sf}},\mathbf R_J,\mathbf R_\phi$ | reaction densities | $\mathrm{A\,m^{-3}}$ |
| $G_\uparrow,G_\downarrow,G_r,G_i$ | interface conductances per area | $\mathrm{S\,m^{-2}}$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mathbf T_{\mathrm{tr},G}$ | Gilbert-form transport torque source | $\mathrm{s^{-1}}$ |

## Boundaries and interfaces

Authoring includes `SpinInsulating`, `SpinSink`, `SpecifiedSpinPotential`, outward `SpecifiedSpinFlux`, and `PeriodicSpin`. A negative-axis face reverses outward flux when stored in positive-axis
form. Transparent interfaces enforce continuity. With $\Delta V=V_N-V_F$ and
$\Delta\boldsymbol\mu_s=\boldsymbol\mu_{s,N}-\boldsymbol\mu_{s,F}$, M1 longitudinal
injection/backflow is

```{math}
:label: eq-dd-mixing-longitudinal
j_{c,n}^{\mathrm{M1}}=(G_\uparrow+G_\downarrow)\Delta V,
\qquad
\mathbf q_{s,\parallel}^{\mathrm{M1}}=
\left[(G_\uparrow-G_\downarrow)\Delta V+
\frac12(G_\uparrow+G_\downarrow)\mathbf m\cdot\Delta\boldsymbol\mu_s\right]\mathbf m.
```

The conductances $G_\uparrow$ and $G_\downarrow$ determine charge flow and longitudinal spin flow across the interface. The voltage and spin-potential differences use the stated normal convention.

The $G_r,G_i$ transverse absorption law is

```{math}
:label: eq-dd-mixing-absorption
\mathbf q_{\mathrm{abs},\perp}=G_r\mathbf m\times
(\Delta\boldsymbol\mu_s\times\mathbf m)+G_i(\Delta\boldsymbol\mu_s\times\mathbf m).
```

The first term absorbs spin transverse to $\mathbf m$. The second rotates the transverse component. The coefficients $G_r$ and $G_i$ specify the two parts of the mixing conductance.

For magnetic cell $K$ adjacent to face $f$, the interface torque contribution is

```{math}
:label: eq-dd-interface-torque-volume
\mathbf T_{f,K}=-\frac{\gamma_e}{M_s}\frac{\hbar}{2e}
\frac{A_f}{V_K}\mathbf q_{\mathrm{abs},\perp}.
```

The ratio $A_f/V_K$ converts the absorbed flux on a face to a source per magnetic-cell volume. The sign follows the torque convention above.

Optional spin-memory-loss reservoir data exists in authoring/reference FDM but is not generally
executable. The spin domain must be a subset of the conducting charge domain; material coverage
must be complete and non-overlapping.

```{figure} /_static/diagrams/drift-diffusion-reactions-and-interface.svg
:alt: Finite-volume spin-channel splitting and face flux Q_i, MixingConductanceSpinInterface transmission versus full transverse absorption, and volumetric FM spin reaction triad R_sf, R_J, and R_phi with computed 1D spatial decay profiles.
:width: 100%
:name: fig-drift-diffusion-reactions-and-interface
:figclass: fm-physics-figure

Finite-volume transport operators and interface/volumetric torque extraction in Fullmag (`SpinDriftDiffusion` $\to$ `DriftDiffusionSpinTorque`). **(a)** Spin-channel potential splitting $V \pm \boldsymbol\mu_s/2$ and the three additive face-flux contributions in $\mathbf Q_i$. **(b)** `MixingConductanceSpinInterface` separating longitudinal transmission and backflow ($G_\uparrow, G_\downarrow$) from full transverse absorption ($G_r, G_i$). **(c)** Volumetric spin-reaction triad inside the ferromagnet showing torque-free spin-flip relaxation $\mathbf R_{\mathrm{sf}}$ versus precessional $\mathbf R_J$ and dephasing $\mathbf R_\phi$ (with 1D steady spatial decay computed for $\lambda_{\mathrm{sf}} = 5\,\mathrm{nm}$, $\lambda_J = 1.0\,\mathrm{nm}$, $\lambda_\phi = 1.4\,\mathrm{nm}$).
```

### M1, M2, and prescribed SOT

| Model | Charge path | Spin/torque path |
|---|---|---|
| M1 | solved first; no spin-to-charge feedback | direct SHE, diffusion, reactions, absorbed-spin torque |
| M2 | coupled AMR/PHE/AHE, polarization, and iSHE | reciprocal block and named-solve torque |
| Prescribed SOT | no drift-diffusion solve | authored drive, efficiencies, and FM thickness |

Canonical `fm.DriftDiffusionSpinTorque(id, solve_id, target)` consumes a named solve. The identically named class in `fullmag.model.spin_torque` is a legacy internal signature using current density rather than the public `fullmag` API.

(physics-drift-diffusion-spin-torque-assumptions-and-validity)=
## Assumptions and validity

The model is diffusive and continuum-scale. Active conductivities and lengths are positive; absent
reactions use `None`. A realistic HM/FM model needs separate regions (non-magnetic conductor via
`study.conductor(...)` and magnetic free layer via `study.geometry(...)`), an oriented interface,
complete charge contacts/gauge, HM `theta_sh`, FM $M_s$ and $\mathbf m$, and complete materials.
FDM cells must resolve each layer and the shortest active length. FEM needs a conforming interface and
local refinement. Mesh convergence must be demonstrated.

(physics-drift-diffusion-spin-torque-python-api)=
## Python API

### A. HM/FM M1 authoring graph

```python
# %% Stage-first HM/FM model
import fullmag as fm

nm = 1.0e-9
study = fm.study("hm_fm_m1")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
hm_body = study.conductor(
    fm.Box(size=(80 * nm, 40 * nm, 3 * nm), name="hm").translate((0, 0, 1.5 * nm)),
    name="hm",
)
fm_body = study.geometry(
    fm.Box(size=(80 * nm, 40 * nm, 1 * nm), name="fm").translate((0, 0, 3.5 * nm)),
    name="fm",
)
fm_body.Ms, fm_body.Aex, fm_body.alpha = 5.8e5, 1.5e-11, 0.03
fm_body.m = fm.texture.uniform(1.0, 0.0, 0.0)
hm, ferromagnet = fm.RegionRef("hm"), fm.RegionRef("fm")
left_hm = fm.SurfaceRef("hm", "x-", (-1.0, 0.0, 0.0))
right_hm = fm.SurfaceRef("hm", "x+", (1.0, 0.0, 0.0))

# %% Solved charge, spin, and named-solve torque
charge = study.current_transport(
    name="charge",
    model="ohmic_poisson",
    coupling="one_way",
    domain=[hm, ferromagnet],
    materials=[
        fm.ChargeTransportMaterialAssignment(hm, fm.ChargeTransportMaterial(5.0e6)),
        fm.ChargeTransportMaterialAssignment(ferromagnet, fm.ChargeTransportMaterial(1.0e6)),
    ],
    boundaries=[
        fm.NormalCurrentElectrode("inlet", [left_hm], outward_current_density_Apm2=-1.0e11),
        fm.NormalCurrentElectrode("outlet", [right_hm], outward_current_density_Apm2=1.0e11),
    ],
    gauge=fm.ChargePotentialGauge("zero_mean"),
    solver=fm.ChargeSolverPolicy(engine="cg"),
)
spin = study.spin_transport(fm.SpinDriftDiffusion(
    id="spin",
    current_source_id=charge.name,
    domain=[hm, ferromagnet],
    materials=[
        fm.SpinTransportMaterialAssignment(
            hm, fm.SpinTransportMaterial(5.0e6, 0.0, 0.20, 1.5 * nm)
        ),
        fm.SpinTransportMaterialAssignment(
            ferromagnet, fm.SpinTransportMaterial(1.0e6, 0.4, 0.0, 5 * nm, 1 * nm, 1 * nm)
        ),
    ],
    interfaces=[fm.MixingConductanceSpinInterface(
        id="hm_fm",
        normal_to_ferromagnet=(0, 0, 1),
        normal_side=hm,
        ferromagnet_side=ferromagnet,
        g_up_Spm2=2.5e14,
        g_down_Spm2=2.5e14,
        g_r_Spm2=5.0e14,
        g_i_Spm2=5.0e13,
    )],
    requested_execution=fm.TransportExecution("fdm", "cpu", "double", "strict"),
))
study.spin_torque(fm.DriftDiffusionSpinTorque("transport_torque", spin.id, ferromagnet))
study.stages.add_run(1.0e-15, stage_id="m1_run")
```

This is a runnable stage-first authoring graph that lowers cleanly into `ProblemIR`. Full solver execution additionally requires a complete external face partition accepted by the selected lane.

### B. Bounded FEM M2 pattern

```python
# %% FEM CPU reciprocal reference
import fullmag as fm

study = fm.study("fem_m2_reference")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
body = study.geometry(fm.Box(size=(30e-9, 20e-9, 4e-9), name="film"), name="film")
body.Ms, body.Aex, body.alpha = 8.0e5, 13.0e-12, 0.02
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
region = fm.RegionRef("film")
operator = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
charge = study.current_transport(
    name="m2_charge",
    model="ohmic_poisson",
    coupling="bidirectional",
    domain=[region],
    materials=[fm.ChargeTransportMaterialAssignment(
        region, fm.ChargeTransportMaterial(4.0e6, 4.0e6, 4.0e6, 0.0)
    )],
    boundaries=[
        fm.VoltageElectrode(
            "left",
            [fm.SurfaceRef("film", "x-", (-1.0, 0.0, 0.0))],
            potential_V=1.0e-3,
        ),
        fm.VoltageElectrode(
            "right",
            [fm.SurfaceRef("film", "x+", (1.0, 0.0, 0.0))],
            potential_V=0.0,
        ),
    ],
    gauge=fm.ChargePotentialGauge("dirichlet_reference"),
    solver=fm.ChargeSolverPolicy(engine="block_gmres", operator_version=operator),
)
spin = study.spin_transport(fm.SpinDriftDiffusion(
    id="m2_spin",
    current_source_id=charge.name,
    domain=[region],
    materials=[fm.SpinTransportMaterialAssignment(
        region, fm.SpinTransportMaterial(3.0e6, 0.2, 0.1, 4e-9, 1e-9, 1e-9)
    )],
    solver=fm.SpinSolverPolicy(engine="gmres", operator_version=operator),
    requested_execution=fm.TransportExecution("fem", "cpu", "double", "strict"),
))
study.spin_torque(fm.DriftDiffusionSpinTorque("m2_torque", spin.id, region))
study.stages.add_run(1.0e-15, stage_id="m2_run")
```

This is a bounded reference pattern. The executable fixture
`examples/fem_reciprocal_m2_public.py` uses a reproducible, tagged P1 mesh of
the conducting body and resolves its complete electrode and insulating
boundary partition through the FEM planner. It contains no air region and
keeps demagnetization disabled; its small 12-tetrahedron mesh is a planner
fixture, not a convergence-quality simulation mesh. Regenerate the checked-in
asset with `python -B examples/generate_fem_reciprocal_m2_public_mesh.py`.

### C. Prescribed SOT comparison

```python
# %% Local prescribed SOT, without drift diffusion
import fullmag as fm

study = fm.study("prescribed_sot_comparison")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
film = study.geometry(fm.Box(40e-9, 20e-9, 1e-9), name="film")
film.Ms, film.Aex, film.alpha = 8.0e5, 13.0e-12, 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
target = fm.RegionRef("film")
drive = fm.SignedScalarDrive(1.0e11, sigma=(0.0, 1.0, 0.0))
study.spin_torque(fm.PrescribedSpinOrbitTorque(
    "local_sot", target, drive, xi_dl=0.12, xi_fl=0.01,
    free_layer_thickness_m=1.0e-9,
))
study.stages.add_run(1.0e-15, stage_id="sot_run")
```

### Exact core arguments

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `TransportExecution.discretization` | `str` | `fdm` | $1$ | `fdm`, `fem`, or `auto` | requested discretization | planner-resolved | `spin_transport_modules[].requested_execution.discretization` |
| `TransportExecution.device` | `str` | `cpu` | $1$ | `cpu`, `gpu`, or `auto` | requested device | planner-resolved | `spin_transport_modules[].requested_execution.device` |
| `SpinTransportMaterial.sigma_s_Spm` | `float` | required | $\mathrm{S\,m^{-1}}$ | finite and positive | spin conductivity | FDM/FEM bounded lanes | `spin_transport_modules[].materials[].material.sigma_s_spm` |
| `SpinTransportMaterial.polarization_p` | `float` | required | $1$ | finite in $[-1, 1]$ | signed drift polarization | FDM/FEM bounded lanes | `spin_transport_modules[].materials[].material.polarization_p` |
| `SpinTransportMaterial.theta_sh` | `float` | required | $1$ | finite | signed spin Hall angle | direct SHE; M2 also iSHE | `spin_transport_modules[].materials[].material.theta_sh` |
| `SpinTransportMaterial.lambda_sf_m` | `float` | required | $\mathrm{m}$ | finite and positive | spin-flip length | FDM/FEM bounded lanes | `spin_transport_modules[].materials[].material.lambda_sf_m` |
| `SpinDriftDiffusion.mode` | `str` | `steady` | $1$ | `steady` or `transient`; `transient` requires capacitance | temporal model | M3 transient coupled via `coupled_imex_ark2`, not production-qualified | `spin_transport_modules[].mode` |
| `SpinSolverPolicy.engine` | `str` | `auto` | $1$ | non-empty; lane whitelist applies | spatial solver | lane-specific | `spin_transport_modules[].solver.engine` |
| `DriftDiffusionSpinTorque.solve_id` | `str` | required | $1$ | active named spin solve | solved-spin consumer | canonical lane-specific | `spin_torque_modules[].solve_id` |
| `CurrentTransport.coupling` | `str` | `one_way` | $1$ | `one_way` or `bidirectional` | selects M1/M2 | bounded FDM/FEM lanes | `current_modules[].coupling` |
| `TransportExecution.precision` | `str` | `double` | $1$ | `single` or `double` | requested precision | transport lanes require `double` | `spin_transport_modules[].requested_execution.precision` |
| `TransportExecution.execution_mode` | `str` | `strict` | $1$ | `strict` or `extended` | fallback policy | strict lanes fail closed | `spin_transport_modules[].requested_execution.execution_mode` |
| `SpinTransportMaterial.lambda_j_m` | `float \| None` | `None` | $\mathrm{m}$ | positive when enabled | exchange length | magnetic reactions | `spin_transport_modules[].materials[].material.lambda_j_m` |
| `SpinTransportMaterial.lambda_phi_m` | `float \| None` | `None` | $\mathrm{m}$ | positive when enabled | dephasing length | magnetic reactions | `spin_transport_modules[].materials[].material.lambda_phi_m` |
| `SpinDriftDiffusion.interfaces` | `Sequence` | empty | $1$ | typed oriented interfaces | internal transfer | lane-specific | `spin_transport_modules[].interfaces` |
| `SpinDriftDiffusion.boundaries` | `Sequence` | empty | $1$ | typed non-conflicting faces | external spin BC | lane-specific | `spin_transport_modules[].boundaries` |
| `SpinSolverPolicy.relative_tolerance` | `float` | `1e-8` | $1$ | finite and positive | algebraic tolerance | bounded FDM/FEM lanes | `spin_transport_modules[].solver.linear.relative_tolerance` |
| `SpinSolverPolicy.operator_version` | `str` | `fv_spin_upwind_v1` | $1$ | exact lane identifier | discrete operator | lane-specific | `spin_transport_modules[].solver.operator_version` |
| `DriftDiffusionSpinTorque.target` | `RegionRef` | required | $1$ | magnetic subset with positive $M_s$ | torque target | canonical lane-specific | `spin_torque_modules[].target` |
| `MixingConductanceSpinInterface.g_r_Spm2` | `float` | required | $\mathrm{S\,m^{-2}}$ | finite and non-negative | real mixing conductance | FDM reference/native subsets | `spin_transport_modules[].interfaces[].g_r_spm2` |
| `PrescribedSpinOrbitTorque.xi_dl` | `float` | required | $1$ | finite | damping-like efficiency | separate prescribed-SOT lanes | `spin_torque_modules[].xi_dl` |
| `PrescribedSpinOrbitTorque.xi_fl` | `float` | `0` | $1$ | finite | field-like efficiency | separate prescribed-SOT lanes | `spin_torque_modules[].xi_fl` |
| `PrescribedSpinOrbitTorque.free_layer_thickness_m` | `float` | required | $\mathrm{m}$ | finite and positive | FM thickness | separate prescribed-SOT lanes | `spin_torque_modules[].free_layer_thickness_m` |

`TransportExecution` also defaults to double precision and strict mode. `SpinTransportMaterial` accepts optional exchange/dephasing lengths and versioned capacitance/DOS metadata. `SpinDriftDiffusion` requires keyword-only `id`, `current_source_id`, `domain`, and `materials`; `interfaces`, `boundaries`, `solver`, `requested_execution`, and `mode` have the defaults shown by the source. Interfaces, SML reservoir, and all five boundary constructors are typed public objects.

(physics-drift-diffusion-spin-torque-problem-ir)=
## ProblemIR

`SpinDriftDiffusion` lowers under `spin_transport_modules[]` with schema `spin_transport.v1`, current source, mode, domains, materials, interfaces, boundaries, solver, requested execution, and the one-way or reciprocal constitutive version. Canonical torque lowers with kind `drift_diffusion_spin_torque`, schema `drift_diffusion_spin_torque.v1`, `solve_id`, `target`, and formula `transport_torque_angular_momentum.fullmag.v1`.

```json
{
  "spin_transport_modules": [{
    "schema_version": "spin_transport.v1",
    "id": "spin",
    "current_source_id": "charge",
    "constitutive_version": "transport_constitutive.one_way.fullmag.v1"
  }],
  "spin_torque_modules": [{
    "kind": "drift_diffusion_spin_torque",
    "id": "transport_torque",
    "solve_id": "spin",
    "formula_version": "transport_torque_angular_momentum.fullmag.v1"
  }]
}
```

(physics-drift-diffusion-spin-torque-round-trip-and-failure-semantics)=
## Round trip and failure semantics

Requested intent preserves signs, orientations, materials, coupling, target, and execution request.
Resolved execution records backend, device, precision, operator, realization, and capability.
Validation errors reject malformed coverage, gauges, interfaces, and coefficients. Unsupported combinations
fail closed; they are not dropped, converted to prescribed SOT, or rebound to CPU.
Opaque round trip is not execution support.

(physics-drift-diffusion-spin-torque-discrete-realization)=
## Discrete realization

| Solver | Device | Executable boundary | Evidence and acceleration boundary |
|---|---|---|---|
| FDM | CPU | Reference M1 (`solve_coupled_module`), native strict steady one-way `native_m1_v1`, bounded CPU-double M2, and coupled M3 (`coupled_imex_ark2`) | M1/M2 verified in unit/contract tests; M3/SML/periodic/specified flux remain restricted and not broadly production-qualified |
| FDM | GPU | Bounded public steady M1 (`fdm_gpu_double`, gated by `bounded_public_fdm_gpu_m1_scope_reasons`) with CUDA charge AMG-PCG / opt-in `cuDSS` Cholesky and CUDA spin `solve_device` | Parallel CUDA spin field lookup + closure diagnostics, deferred full-SHE observation materialization until requested, zero implicit CPU fallbacks; M2/M3 fail closed |
| FEM | CPU | Strict steady conforming H1/P1 M1 (`SteadyTransportOracle::solve_spin`) and bounded reciprocal M2 (`SteadyTransportOracle::solve_reciprocal`), with single Gilbert-to-explicit RHS conversion in `add_transport_stage_rhs` | Factor-once multi-RHS charge (`petsc_mumps_cholesky_metis` / `hypre_boomeramg_pcg`) and stiff M1/M2 direct `petsc_mumps_lu` / Tier 2 `hypre_block_amg_gmres`; broad scientific qualification remains separate |
| FEM | GPU | Optional `cuda_cudss_spd` (charge) and `cuda_cudss_lu` (stiff M1/M2 sparse direct linear solves) inside the bounded FEM transport solver stack; no standalone GPU-resident coupled FEM LLG+transport lane | Strict GPU-resident FEM transport requests fail closed without silent CPU rebinding |

### Recent solver and GPU acceleration contracts

- **FDM GPU M1 charge solver ({ref}`numerical-methods-performance-fdm-transport`)**: The CUDA M1 charge solver uses a multi-block cooperative 6–7 level AMG-PCG preconditioner (`1.46×–7.48×` warm speedup, `-19.5%` peak VRAM) plus an opt-in `cuDSS` Cholesky path (`FULLMAG_FDM_CHARGE_GPU_DIRECT_SOLVER=cudss`, rank-1 center pin + GPU iterative refinement for `zero_mean`, `1.36×–8.53×` warm speedup, physical residual $\le 8.15 \times 10^{-15}$).
- **FDM GPU M1 spin solver and deferred observations ({ref}`numerical-methods-performance-fdm-transport`)**: CUDA steady-spin lookup uses sorted static face/cell records with parallel binary lookup and parallel closure diagnostics (lifting the former 4096-cell serial diagnostic cap; on RTX 4080 SUPER `32×16×7` 13 RK4 steps improved from `177.58 s` to `3.86 s`, median spin stage `2675.63 ms` to `14.27 ms`, with bit-identical `m`, `V_electric`, `J_charge`, `spin_potential`, `spin_current_tensor`, and `torque_stt`). Full-SHE field reconstruction during CUDA LLG stepping is deferred until accepted observations explicitly request those fields.
- **FEM M1/M2 sparse direct and preconditioned linear solvers ({ref}`numerical-methods-performance-fem-spectral-multiphysics`)**: Multi-terminal charge solves factor once across RHS columns (`5.82×–8.02×` speedup on 8-terminal `16×16×8` meshes via `petsc_mumps_cholesky_metis`, `hypre_boomeramg_pcg`, and `cuda_cudss_spd`, `err_V <= 2.04e-12`). Stiff M1/M2 precession regimes ($\lambda_J = 0.015 L$, $100\times$ conductivity contrast, AHE) solve in one factorization via Tier 1 `petsc_mumps_lu` (`4.25×` M1 / `5.50×` M2) or GPU `cuda_cudss_lu` (`res <= 5.74e-15`, parity `<= 4.99e-15` vs MUMPS), converging cleanly where unpreconditioned `GMRES(100)` diverged.

FDM M2 requires equal charge/spin domains, Dirichlet voltage gauge, no periodic spin, no transparent
cross-material interface, explicit mixing laws, reciprocal policy, and complete anisotropic charge
coefficients. FEM M2 requires one conforming domain, no internal interfaces, uniform anisotropic
coefficients, and a monolithic linear policy. Reciprocal transient is unavailable.

### Control Room and outputs

Control Room has current- and spin-transport CRUD panels with model, coupling, JSON
domain/material/interface/boundary data, solver, requested lane, qualification, and validation. Its
torque editor offers Zhang-Li, Slonczewski, and Prescribed SOT, not canonical drift-diffusion torque;
unknown variants are opaque/read-only.

M1 can carry spin potential, face spin current, reactions, balance diagnostics, torque, and
telemetry. M2 additionally carries solved charge potential, charge current, spin-current tensor,
and interface observations. The canonical quantity catalog registers `V_electric`, `J_charge`, `spin_potential`, `spin_current_tensor` (rank-2 $3\times 3$ flow-major $Q_{ia}$), and `torque_stt` (see {doc}`../../foundations/observables`). Dedicated browser visualization of every transport tensor component remains outside the verified scope of this page.

(physics-drift-diffusion-spin-torque-implementation-mapping)=
## Implementation mapping

Python owns typed authoring and serialization. ProblemIR owns canonical intent and graph edges.
The planner validates domains, policies, and bounded lane capability (including `bounded_public_fdm_gpu_m1_scope_reasons` and `resolve_m1_fem_spin_transport`). Backend operators own equations, signs, and single Gilbert-to-explicit RHS conversion. API/UI preservation does not prove runtime realization.

(physics-drift-diffusion-spin-torque-validation)=
## Validation

Python tests verify serialization, named-solve references, material validation, and round trip;
round-trip tests do not run a solver. FDM CPU tests cover one-dimensional SHE profile/sign, exact
removal at $\theta_{\mathrm{SH}}=0$, balance, and torque sign. FDM CUDA M1 contracts verify bit-identical parity against the pre-acceleration CUDA baseline across `m`, `V_electric`, `J_charge`, `spin_potential`, `spin_current_tensor`, and `torque_stt` with zero implicit fallbacks. FEM M1/M2 contracts verify multi-terminal charge parity ($\le 4.25 \times 10^{-12}$), stiff-precession convergence across Tier 1 MUMPS, Tier 2 HYPRE block-AMG GMRES, and GPU `cuda_cudss_lu` ($\le 4.99 \times 10^{-15}$ vs MUMPS), and Gilbert-to-explicit torque conversion in `add_transport_stage_rhs`.

Full scientific promotion additionally requires analytic diffusion and mesh convergence across all geometries; zero-SHE and sign reversal; charge conservation/gauge invariance; spin residuals; interface and angular-momentum balance; M1 recovery from M2; and FDM/FEM common-limit comparison.

(physics-drift-diffusion-spin-torque-limitations)=
## Limitations

- **Interface jump order**: At a mixing-conductance N/F interface, the FDM discrete jump evaluates cell-center potential differences $\Delta\boldsymbol{\mu}_s$ (and $\Delta V$ in M2) rather than extrapolated face traces, introducing an $\mathcal{O}(Gh/\sigma_s)$ first-order discretization bias that requires vertical mesh refinement near the interface.
- **Upwinding vs. central stencil**: `fv_spin_upwind_v1` uses first-order $\mathcal{O}(h)$ upwinding for the polarized drift term in domain walls, whereas the M2 reference operator averages face neighbors centrally.
- **Provenance and qualification boundaries**: M2 and M3 runtime provenance remain narrower than M1, and no drift-diffusion lane is claimed as universally production-qualified across arbitrary meshes, precisions, or browsers. Experimental parameters must be converted explicitly into Fullmag's SI units and sign conventions.

(physics-drift-diffusion-spin-torque-scientific-bibliography)=
## Scientific bibliography

1. S. Zhang, "Spin Hall Effect in the Presence of Spin Diffusion," *Physical Review Letters* **85**(2), 393–396 (2000), [doi:10.1103/PhysRevLett.85.393](https://doi.org/10.1103/PhysRevLett.85.393).
2. S. Zhang, P. M. Levy, and A. Fert, "Mechanisms of Spin-Polarized Current-Driven Magnetization Switching," *Physical Review Letters* **88**(23), 236601 (2002), [doi:10.1103/PhysRevLett.88.236601](https://doi.org/10.1103/PhysRevLett.88.236601) ([arXiv:cond-mat/0202363](https://arxiv.org/abs/cond-mat/0202363)).
3. Y. Tserkovnyak, A. Brataas, G. E. W. Bauer, and B. I. Halperin, "Nonlocal magnetization dynamics in ferromagnetic heterostructures," *Reviews of Modern Physics* **77**(4), 1375–1421 (2005), [doi:10.1103/RevModPhys.77.1375](https://doi.org/10.1103/RevModPhys.77.1375) ([arXiv:cond-mat/0409242](https://arxiv.org/abs/cond-mat/0409242)).
4. P. M. Haney, H.-W. Lee, K.-J. Lee, A. Manchon, and M. D. Stiles, "Current induced torques and interfacial spin-orbit coupling: Semiclassical modeling," *Physical Review B* **87**(17), 174411 (2013), [doi:10.1103/PhysRevB.87.174411](https://doi.org/10.1103/PhysRevB.87.174411) ([arXiv:1301.4513](https://arxiv.org/abs/1301.4513)).
5. J. Sinova, S. O. Valenzuela, J. Wunderlich, C. H. Back, and T. Jungwirth, "Spin Hall effects," *Reviews of Modern Physics* **87**(4), 1213–1260 (2015), [doi:10.1103/RevModPhys.87.1213](https://doi.org/10.1103/RevModPhys.87.1213) ([arXiv:1411.3249](https://arxiv.org/abs/1411.3249)).
6. C. Abert, M. Ruggeri, F. Bruckner, C. Vogler, G. Hrkac, D. Praetorius, and D. Suess, "A three-dimensional spin-diffusion model for micromagnetics," *Scientific Reports* **5**(1), 14855 (2015), [doi:10.1038/srep14855](https://doi.org/10.1038/srep14855) ([Nature PDF](https://www.nature.com/articles/srep14855.pdf), CC-BY; [arXiv:1410.6067](https://arxiv.org/abs/1410.6067)).
7. C. Abert, M. Ruggeri, F. Bruckner, C. Vogler, A. Manchon, D. Praetorius, and D. Suess, "A self-consistent spin-diffusion model for micromagnetics," *Scientific Reports* **6**(1), 16 (2016), [doi:10.1038/s41598-016-0019-y](https://doi.org/10.1038/s41598-016-0019-y) ([Nature PDF](https://www.nature.com/articles/s41598-016-0019-y.pdf), CC-BY; [arXiv:1512.05519](https://arxiv.org/abs/1512.05519)).
8. A. Manchon, J. Železný, I. M. Miron, T. Jungwirth, J. Sinova, A. Thiaville, K. Garello, and P. Gambardella, "Current-induced spin-orbit torques in ferromagnetic and antiferromagnetic systems," *Reviews of Modern Physics* **91**(3), 035004 (2019), [doi:10.1103/RevModPhys.91.035004](https://doi.org/10.1103/RevModPhys.91.035004) ([arXiv:1801.09636](https://arxiv.org/abs/1801.09636)).
9. N. P. Jørstad, W. Goes, S. Selberherr, and V. A. Sverdlov, "Modeling spin-orbit torque driven magnetization dynamics in emerging magnetoresistive devices: a finite element method approach," *npj Spintronics* **4**(1) (2026), [doi:10.1038/s44306-026-00162-y](https://doi.org/10.1038/s44306-026-00162-y) ([Nature PDF](https://www.nature.com/articles/s44306-026-00162-y.pdf), CC-BY).

(physics-drift-diffusion-spin-torque-source-code-index)=
## Source-code index

| Repository path | Stable symbol | Responsibility |
|---|---|---|
| [`packages/fullmag-py/src/fullmag/model/spin_transport.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_transport.py#L443) | [`class SpinDriftDiffusion`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_transport.py#L443) | public spin transport and IR lowering |
| [`packages/fullmag-py/src/fullmag/model/spin_transport.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_transport.py#L504) | [`class DriftDiffusionSpinTorque`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_transport.py#L504) | canonical named-solve torque |
| [`packages/fullmag-py/src/fullmag/model/current_transport.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/current_transport.py#L1467) | [`class CurrentTransport`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/current_transport.py#L1467) | charge authoring |
| [`packages/fullmag-py/src/fullmag/model/spin_torque.py`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_torque.py#L902) | [`class PrescribedSpinOrbitTorque`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/packages/fullmag-py/src/fullmag/model/spin_torque.py#L902) | separate prescribed SOT |
| [`crates/fullmag-plan/src/spin_transport.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/spin_transport.rs#L1144) | [`resolve_m1_fem_spin_transport`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/spin_transport.rs#L1144) | capability and FEM gates |
| [`crates/fullmag-plan/src/spin_transport.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/spin_transport.rs#L598) | [`bounded_public_fdm_gpu_m1_scope_reasons`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-plan/src/spin_transport.rs#L598) | bounded public FDM GPU M1 scope gate |
| [`crates/fullmag-runner/src/fdm/cpu/spin_transport.rs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/cpu/spin_transport.rs#L2015) | [`solve_coupled_module`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/crates/fullmag-runner/src/fdm/cpu/spin_transport.rs#L2015) | FDM CPU reference |
| [`backends/fdm/cpu/transport/spin_transport_v1.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/cpu/transport/spin_transport_v1.cpp#L1215) | [`solve`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/cpu/transport/spin_transport_v1.cpp#L1215) | native FDM M1 |
| [`backends/fdm/cpu/transport/spin_transport_validation_v1.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/cpu/transport/spin_transport_validation_v1.cpp#L23) | [`evaluate_local_residual_gate`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/cpu/transport/spin_transport_validation_v1.cpp#L23) | balance validation |
| [`backends/fem/cpu/mfem/transport/steady_transport.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/transport/steady_transport.cpp#L1744) | [`SteadyTransportOracle::solve_spin`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/transport/steady_transport.cpp#L1744) | FEM M1 |
| [`backends/fem/cpu/mfem/transport/steady_transport.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/transport/steady_transport.cpp#L1751) | [`SteadyTransportOracle::solve_reciprocal`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/transport/steady_transport.cpp#L1751) | FEM M2 |
| [`backends/fem/cpu/mfem/interactions/transport_stage.cpp`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/transport_stage.cpp#L183) | [`add_transport_stage_rhs`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fem/cpu/mfem/interactions/transport_stage.cpp#L183) | FEM CPU Gilbert-to-explicit transport RHS conversion |
| [`backends/fdm/gpu/cuda/transport/spin/device_solver.cu`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/transport/spin/device_solver.cu#L2089) | [`solve_device`](https://github.com/MateuszZelent/fullmag/blob/752450f8d259ab97c76c36fe666d5474b02abe9a/backends/fdm/gpu/cuda/transport/spin/device_solver.cu#L2089) | bounded CUDA M1 steady-spin solver |
