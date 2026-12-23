# Hysteresis Supervisor and Nucleation Control

- Status: implemented_pending_managed_verification (Section 5.2 item 1, the stability certificate on single-grid FP64 FDM, is verified by managed runs; the other gates are pending)
- Owners: Fullmag Core
- Last updated: 2026-12-22
- Related physics notes: [Hysteresis Sweep Semantics](0930-hysteresis-sweep-semantics.md), [Thermal Brown Noise](0406-thermal-noise.md), [Frozen Spins Constraint](0996-frozen-spins-constraint.md)
- Related ADRs: `docs/adr/0011-resource-first-api.md`
- Related specs: `docs/superpowers/specs/2026-12-19-hysteresis-supervisor-design.md`, `docs/specs/resource-first-control-room-api-v2.md`

(problem-statement)=
## 1. Problem Statement

Deterministic $T = 0$ quasistatic hysteresis sweeps ([0930-hysteresis-sweep-semantics.md](0930-hysteresis-sweep-semantics.md)) suffer from three coupled numerical and physical failure modes—especially in high-symmetry thin films and under periodic boundary conditions (**PBC**):

1. **Saddle-point lock-in and artificially inflated coercivity $H_c$:** When an ideal uniform state is anti-aligned with the applied field ($\mathbf{m}(\mathbf{r}) \parallel -\mathbf{H}_{\text{ext}}$) in a geometry lacking edge demagnetizing charges (e.g., 2D/3D PBC with spatially uniform $M_s$ and $K_{u1}$), the Landau-Lifshitz torque $\boldsymbol{\tau} = -\mathbf{m} \times \mathbf{H}_{\text{eff}} \equiv \mathbf{0}$ identically even past the micromagnetic nucleation threshold ($\delta^2 E < 0$). Local energy minimizers (projected-gradient Barzilai-Borwein, PG-BB) and overdamped LLG remain trapped on the unstable branch until floating-point roundoff breaks symmetry, dramatically overstating $H_c$.
2. **Coarse-step overshoot near switching and remanence:** A globally coarse field increment $\Delta H$ can step across narrow nucleation, domain-wall, or vortex-core transitions and converge into a distinct metastable basin. Post-hoc `AdaptiveRefinement` executes only after a branch finishes and therefore cannot rewind a trajectory that has already jumped onto the wrong branch.
3. **Excessive compute on saturated plateaus:** Choosing a globally tiny $\Delta H$ to resolve switching spends 70–85% of wall-clock time recomputing flat saturation tails where $\langle\mathbf{m}\rangle$ and internal energy components are nearly constant.

This note defines the canonical scientific, numerical, `ProblemIR`, Python DSL, and four-lane implementation contract for **`HysteresisSupervisor`**—an online, zero-overhead control loop with **two-layer Hamiltonian integrity**, strict $T = 0$ **variational certification** for saddle escape probes, explicit Mode 2 **isothermal finite-temperature sweeps**, and auditable preflight sample realism (`GrainsPreset`, `NucleationSpot`).

## 2. Physical Model and Two-Layer Hamiltonian Integrity

### 2.0 Two-Layer Separation of Concerns

`HysteresisSupervisor` enforces a strict boundary between numerical path control and physical sample modeling:

- **Layer 1 — In-Loop Numerical Interventions (Hamiltonian-Preserving):** Adaptive field stepping ($\Delta H$ shrink/grow), bounded state rollback ($K \in \{1,\dots,4\}$), in-place solver escalation (`PG-BB` $\to$ overdamped `LLG`), the smallest-eigenvalue stability test of the energy Hessian, the Stage A descent along the unstable mode (or, on lanes without the stability test, a deterministic transverse + low-$k$ search kick), and Stage B `thermal_kick` + quench back to $T = 0$ **never permanently modify the sample Hamiltonian**. Every $T = 0$ escape probe is accepted if and only if the re-quenched state achieves a strictly lower total energy $E_{\text{tot}}$ at the same applied field; otherwise the exact pre-probe magnetization $\mathbf{m}_{\text{base}}$ is restored bit-identically.
- **Layer 2 — Model-Level Sample Realism (Never Mutated Mid-Branch):** Polycrystalline Voronoi grain disorder (`GrainsPreset`), localized radial nucleation softening (`NucleationSpot`), and explicit finite-temperature isothermal dynamics (`IsothermalPolicy`, $T > 0$) **never mutate mid-branch**. `GrainsPreset` and `NucleationSpot` lower in `fullmag-plan` **before `ExecutionPlanIR` is frozen** (preflight before point 0) or—exclusively in standalone runner execution—trigger at most one whole-loop restart (`restart_auto`, `max_restarts = 1`) via a fresh `plan()` from point 0. Under CAS-pinned API / Control Room runs, `restart_auto` never mutates an immutable session; instead it emits an advisory for a 1-click comparison variant run.

(governing-equations)=
### 2.1 Governing Equations

At each candidate sweep point $i$ along a branch of sign $s \in \{-1, +1\}$ with applied field $\mathbf{H}_{\text{ext}, i} = \mathbf{H}_{\text{bias}} + h_i \mathbf{u}_H$ ([0930-hysteresis-sweep-semantics.md](0930-hysteresis-sweep-semantics.md)), the supervisor reads only terminal per-point scalars—the moment-weighted magnetization average $\langle\mathbf{m}\rangle_i$, terminal maximum torque $\tau_{\max, i} = \max_{\mathbf{r} \in \Omega_{\text{mag}}} \lvert\mathbf{m}(\mathbf{r}) \times \mathbf{H}_{\text{eff}}(\mathbf{r})\rvert$, settle status, and per-term total SI energies in Joules:

(supervisor-detectors-contract)=
```{math}
:label: supervisor-energy-scale
\begin{aligned}
E_{\text{tot}, i} &= E_{\text{ex}, i} + E_{\text{demag}, i} + E_{\text{ani}, i} + E_{\text{DMI}, i} + E_{\text{Z}, i}, \\
E_{\text{struct}, i} &= E_{\text{ex}, i} + E_{\text{demag}, i} + E_{\text{ani}, i} + E_{\text{DMI}, i} = E_{\text{tot}, i} - E_{\text{Z}, i}, \\
V_{\text{mag}} &= \int_{\Omega_{\text{mag}}} dV, \qquad
M_{s,\text{eff}} = \frac{1}{V_{\text{mag}}} \int_{\Omega_{\text{mag}}} M_s(\mathbf{r})\,dV, \\
E_{\text{scale}, i} &= \max\!\left(\lvert E_{\text{struct}, i-1}\rvert,\ \lvert E_{\text{tot}, i-1}\rvert,\ \mu_0 M_{s,\text{eff}} V_{\text{mag}} \cdot 10^{-3}\,\text{T}\right).
\end{aligned}
```

The strictly positive scale $E_{\text{scale}, i}$ prevents division-by-zero in zero-anisotropy or zero-field states.

#### Priority-Ordered Online Detectors (Detectors 1–5)

After a candidate settle at $h_{\text{cand}} = h_{i-1} + s\,\Delta H$ completes, five deterministic $O(1)$ detectors evaluate in strict priority order:

**Detector 1 — Energy Monotonicity Guard ($T = 0$ conservative sweeps only).**
For a conservative Hamiltonian with uniform applied field change $\Delta\mathbf{H}_{\text{ext}} = \mathbf{H}_{\text{ext,cand}} - \mathbf{H}_{\text{ext}, i-1}$, the exact energy of the previous equilibrium state $\mathbf{m}_{i-1}$ evaluated at the candidate field $h_{\text{cand}}$ requires zero extra backend evaluations:

```{math}
:label: supervisor-zeeman-shift
\begin{aligned}
E_{\text{tot}}(\mathbf{m}_{i-1}; h_{\text{cand}}) &= E_{\text{tot}}(\mathbf{m}_{i-1}; h_{i-1}) - \mu_0 M_{s,\text{eff}} V_{\text{mag}}\,\langle\mathbf{m}\rangle_{i-1} \cdot \left(\mathbf{H}_{\text{ext,cand}} - \mathbf{H}_{\text{ext}, i-1}\right), \\
E_{\text{tot}}(\mathbf{m}_{\text{cand}}; h_{\text{cand}}) &> E_{\text{tot}}(\mathbf{m}_{i-1}; h_{\text{cand}}) + \epsilon_{\text{mono}} E_{\text{scale}, i}.
\end{aligned}
```

When this inequality holds (default $\epsilon_{\text{mono}} = 10^{-6}$), the candidate is rejected, $\mathbf{m}_{i-1}$ is restored from the ring buffer, and the supervisor escalates the settle solver in place (`PG-BB` $\to$ overdamped `LLG` $\alpha = 0.5$ $\to$ `LLG` $\alpha = 0.1, \Delta t/2$); if energy still rises and step shrinking is enabled, $\Delta H$ is halved.

**Detector 2 — Stall / Non-Convergence Guard.**
If the authored settle pipeline finishes non-converged (`has_non_converged_steps == true`), and `solver_escalation == Auto`, the supervisor executes in-place escalation (`PG-BB` $\to$ `LLG` $\alpha = 0.5$ $\to$ `LLG` $\alpha = 0.1, \Delta t/2$) **before** honoring `on_non_convergence = "stop_stage"`. If still non-converged and `enable_shrink == true` with $\Delta H > \Delta H_{\min}$, the supervisor rolls back to $\mathbf{m}_{i-1}$ and shrinks $\Delta H \leftarrow \max(\Delta H_{\min}, \gamma_{\text{shrink}} \Delta H)$.

**Detector 3 — Overshoot and Switching Jump Detector.**
A coarse candidate triggers rollback and step halving whenever $\Delta H > \Delta H_{\min}$ and any of the three jump criteria exceeds its threshold:

```{math}
:label: supervisor-overshoot-jump
\begin{aligned}
\Delta m_i &= \left\lVert\langle\mathbf{m}\rangle_{\text{cand}} - \langle\mathbf{m}\rangle_{i-1}\right\rVert_2 > \Delta m_{\max}, \\
\frac{\lvert E_{\text{struct}}(\mathbf{m}_{\text{cand}}) - E_{\text{struct}}(\mathbf{m}_{i-1})\rvert}{E_{\text{scale}, i}} &> \epsilon_{E,\text{struct}}, \\
\Delta\theta_i &= \arccos\!\left(\operatorname{clamp}\!\left(\hat{\mathbf{m}}_{\text{cand}} \cdot \hat{\mathbf{m}}_{i-1},\ -1,\ 1\right)\right) > \theta_{\max}, \\
\Delta H_{\text{next}} &= \max\!\left(\Delta H_{\min},\ \gamma_{\text{shrink}} \Delta H\right),
\end{aligned}
```

where $\hat{\mathbf{m}}_k = \langle\mathbf{m}\rangle_k / \lVert\langle\mathbf{m}\rangle_k\rVert_2$ (evaluated when both norms exceed $10^{-12}$), with defaults $\Delta m_{\max} = 0.06$, $\epsilon_{E,\text{struct}} = 0.10$ (disabled in Mode 2 isothermal sweeps), $\theta_{\max} = 15^\circ$ ($0.2618\,\text{rad}$), and $\gamma_{\text{shrink}} = 0.5$. The supervisor rolls back to $\mathbf{m}_{i-1}$—or to $\mathbf{m}_{i-2}$ if two consecutive rollbacks occur at the same locus and $K \ge 2$ (`rollback_depth` default $2$, valid $1 \le K \le 4$)—then marches forward densely through the transition.

**Detector 4 — Saddle / PBC Lock-In Detector ($T = 0$ conservative sweeps only).**
With unit opposing field direction $\hat{\mathbf{h}}_{\text{cand}} = \operatorname{sign}(h_{\text{cand}})\,\mathbf{u}_H$ and branch saturation direction $\hat{\mathbf{s}}_{\text{sat}} = -s\,\mathbf{u}_H$, a converged uniform candidate ($\lVert\langle\mathbf{m}\rangle_{\text{cand}}\rVert_2 > 0.97$, $\tau_{\max,\text{cand}} \le \tau_{\text{tol}}$) is flagged as a suspect saddle state when either:
- **(4a) Easy-axis / anti-aligned lock-in:** sweeping into opposing polarity past $H = 0$, or
- **(4b) Hard-axis / co-aligned unloading lock-in:** unloading from saturation along a hard axis perpendicular to a positive uniform uniaxial easy axis $\hat{\mathbf{u}}_K$ ($\lvert\mathbf{u}_H \cdot \hat{\mathbf{u}}_K\rvert < 0.05$, $K_{u1} > 0$, after the initial saturation vertex):

```{math}
:label: supervisor-saddle-lockin
\begin{aligned}
\text{(4a)}\quad & s \cdot h_{\text{cand}} > 0, \quad
\langle\mathbf{m}\rangle_{\text{cand}} \cdot \hat{\mathbf{h}}_{\text{cand}} < -0.95, \quad
\left\lVert\langle\mathbf{m}\rangle_{\text{cand}}\right\rVert_2 > 0.97, \quad
\tau_{\max,\text{cand}} \le \tau_{\text{tol}}, \\
\text{(4b)}\quad & s \cdot h_{\text{cand}} \le 0, \quad
\langle\mathbf{m}\rangle_{\text{cand}} \cdot \hat{\mathbf{s}}_{\text{sat}} > 0.995, \quad
\left\lvert\langle\mathbf{m}\rangle_{\text{cand}} \cdot \hat{\mathbf{u}}_K\right\rvert < 0.05, \quad
\left\lvert\mathbf{u}_H \cdot \hat{\mathbf{u}}_K\right\rvert < 0.05,
\end{aligned}
```

and the probe cadence is satisfied (first locked point with $\lvert h_{\text{cand}}\rvert \ge H_{\text{probe,min}}$ for 4a or any unloading point after saturation for 4b, or every `probe_every_n_locked` locked points, default `2`), subject to the per-branch probe budget. The budget counts nonlinear re-settles (Stage A, Stage B, search kick); a stability test alone does not consume it. Condition (4b) resolves the classic uniaxial Stoner–Wohlfarth hard-axis bifurcation at $\lvert h\rvert = H_K = 2 K_{u1}/(\mu_0 M_s)$, where $\mathbf{m} \parallel \mathbf{H} \perp \hat{\mathbf{u}}_K$ has identically zero torque yet becomes unstable for $\lvert h\rvert < H_K$.

**Detector 5 — Flat Plateau Accelerator (post-accept).**
After a candidate is accepted cleanly on the first attempt without intervention, if the last $N_{\text{flat}}$ (default `3`) consecutive accepted points satisfy $\Delta m < \Delta m_{\text{flat}}$ (`0.004`), $\lvert\chi_{\Delta}\rvert = \lvert\Delta m_{\parallel} / \Delta H_{\text{mT}}\rvert < \chi_{\text{flat}}$ (`0.001` $\text{mT}^{-1}$), and $\lvert\Delta E_{\text{struct}}\rvert / E_{\text{scale}} < 0.005$ (the structural energy clause is skipped in Mode 2 isothermal sweeps), the next step grows while remaining clamped against every pinned milestone field $h_{\text{pin}} \in \mathcal{H}_{\text{pin}}$:

```{math}
:label: supervisor-plateau-growth
\Delta H_{\text{next}} = \min\!\left(\Delta H_{\max},\ \gamma_{\text{grow}} \Delta H,\ \min_{\substack{h_{\text{pin}} \in \mathcal{H}_{\text{pin}} \\ s(h_{\text{pin}} - h_i) > 0}} s\,(h_{\text{pin}} - h_i)\right),
```

with default $\gamma_{\text{grow}} = 1.6$. The pinned set $\mathcal{H}_{\text{pin}}$ always includes `preserve_exact_fields_mT` (default `[0.0]` so remanence $M_r$ at $h = 0$ is hit exactly), branch endpoints, minor-loop reversal/return turnaround fields, and authored `FieldWindow` edges.

#### Mode 1: $T = 0$ Stability Certificate and Saddle Escape (Stages A and B)

Detector 4 is only a geometric trigger. It selects candidates that may be zero-torque saddles; it does not decide whether they are. When it fires, the supervisor copies $\mathbf{m}_{\text{base}} \leftarrow \mathbf{m}_{\text{cand}}$ into reserved scratch slot `ring[K]`, records $E_{\text{base}} = E_{\text{tot}}(\mathbf{m}_{\text{base}}; h_{\text{cand}})$ and runs the stability test below.

(supervisor-hessian-contract)=
**Stability test — smallest eigenvalue of the tangent-space energy Hessian.**
A state is a local minimum only if its energy grows along every direction that preserves $\lvert\mathbf{m}\rvert = 1$. For a tangent field $\mathbf{v}(\mathbf{r}_j) \perp \mathbf{m}_{\text{base}}(\mathbf{r}_j)$, the second variation along the geodesic through $\mathbf{m}_{\text{base}}$ is

```{math}
:label: supervisor-hessian-operator
\begin{aligned}
\mathbf{m}_{\pm\varepsilon}(\mathbf{r}_j) &= \cos(\varepsilon\lvert\mathbf{v}_j\rvert)\,\mathbf{m}_{\text{base}}(\mathbf{r}_j) \pm \sin(\varepsilon\lvert\mathbf{v}_j\rvert)\,\frac{\mathbf{v}_j}{\lvert\mathbf{v}_j\rvert}, \\
(\mathcal{A}\mathbf{v})_j &= \left(\mathbf{I} - \mathbf{m}_{\text{base}}\mathbf{m}_{\text{base}}^{\mathsf T}\right)\!\left[-\frac{\mathbf{H}_{\text{eff}}[\mathbf{m}_{+\varepsilon}]_j - \mathbf{H}_{\text{eff}}[\mathbf{m}_{-\varepsilon}]_j}{2\varepsilon} + \left(\mathbf{m}_{\text{base}} \cdot \mathbf{H}_{\text{eff}}[\mathbf{m}_{\text{base}}]\right)_j \mathbf{v}_j\right], \\
\delta^2 E[\mathbf{v}] &= \mu_0 \sum_j W_j\,\mathbf{v}_j \cdot (\mathcal{A}\mathbf{v})_j,
\qquad
\lambda_{\min} = \min_{\mathbf{v} \perp \mathbf{m}_{\text{base}}} \frac{\sum_j W_j\,\mathbf{v}_j \cdot (\mathcal{A}\mathbf{v})_j}{\sum_j W_j\,\lvert\mathbf{v}_j\rvert^2},
\end{aligned}
```

with cell moments $W_j = M_{s,j} V_j$ (including the volume fraction of cut cells). The curvature term $(\mathbf{m}\cdot\mathbf{H}_{\text{eff}})\mathbf{v}$ comes from the unit-length constraint; without it the anti-aligned state of a film would never look unstable. $\mathcal{A}$ is self-adjoint in the $W$-weighted inner product, has the unit of a field, and its sign is the sign of the energy Hessian. For the uniform anti-aligned easy-axis state $\lambda_{\min} = H_K - \lvert h\rvert$; for the uniform hard-axis state $\lambda_{\min} = \lvert h\rvert - H_K$. Both cross zero exactly at the Stoner–Wohlfarth bifurcation $\lvert h\rvert = H_K = 2K_{u1}/(\mu_0 M_s)$. Inactive cells, cells with zero moment and frozen spins are excluded from $\mathbf{v}$.

The operator is applied matrix-free: one application costs two evaluations of the effective field of the executing lane, so exchange, demagnetization, anisotropy, DMI, static fields and periodic images enter exactly as in the solver. The step is $\varepsilon = 10^{-4}$ with $\max_j\lvert\mathbf{v}_j\rvert = 1$; field terms linear in $\mathbf{m}$ carry only the relative error $\varepsilon^2/6 \approx 1.7\times 10^{-9}$ of the sine. $\lambda_{\min}$ is computed with a block Davidson iteration (Rayleigh–Ritz on an orthonormal basis, three lowest pairs) preconditioned by the periodic finite-difference exchange operator $(\ell(\mathbf{k}) + c)^{-1}$ through a host FFT. The starting block contains the projected Cartesian axes (coherent modes) and deterministic random fields, and additional random fields are injected after convergence, so a lower mode orthogonal to the coherent ones is found as well.

(supervisor-stability-verdict-contract)=
The result is a verdict, not a single number:

```{math}
:label: supervisor-stability-verdict
\begin{aligned}
\text{minimum:}\quad & \lambda_{\min} - \rho_\lambda - \kappa_{\text{asym}} > \epsilon_\lambda, \\
\text{saddle:}\quad & \lambda_{\min} + \kappa_{\text{asym}} < -\epsilon_\lambda, \\
\text{marginal:}\quad & \text{converged and neither of the above}, \\
\text{undetermined:}\quad & \text{not converged within } N_{\mathcal{A},\max} \text{ applications, or } \kappa_{\text{asym}} \text{ not small}, \\
\epsilon_\lambda &= \max\!\left(10^{-5} M_s,\ 10^{-7} \sum_q \frac{8 A_{\text{ex}}}{\mu_0 M_s \Delta_q^2}\right),
\end{aligned}
```

where $\rho_\lambda$ is the norm of the eigen-residual, $\kappa_{\text{asym}}$ the largest antisymmetric entry of the projected operator (a runtime check that the executed field really is the gradient of an energy) and the sum runs over grid axes with more than one cell of size $\Delta_q$. For $M_s = 800\,\text{kA/m}$ and $4\,\text{nm}$ cells $\epsilon_\lambda = 8\,\text{A/m} \approx 0.01\,\text{mT}$, well below the smallest adaptive step $0.05\,\text{mT}$. The saddle verdict is a proof: a trial field with negative Rayleigh quotient is an explicit direction of decreasing energy, converged or not. The minimum verdict is numerical: a Krylov-type method can in principle miss a mode orthogonal to every starting vector, which the random vectors make improbable but not impossible.

**Only the minimum verdict is logged as `minimum_certified`.** The search kick described next cannot certify a minimum: its default coherent tilt is $\theta_{\text{probe}} \cdot 0.5 \cdot 0.6 = 0.006\,\text{rad}$, which leaves a torque below the usual $50\,\text{A/m}$ settle tolerance whenever $\lvert\lambda_{\min}\rvert$ is below about $8\,\text{kA/m}$ ($10\,\text{mT}$), so within roughly $10\,\%$ of the bifurcation of a $100\,\text{mT}$ film the kicked saddle returned to itself and used to be certified.

(supervisor-mode-descent-contract)=
**Stage A — descent along the unstable mode.**
For a saddle or marginal verdict and `perturbation_probe.policy == Auto`, the state is moved along the geodesic of the lowest eigenvector $\mathbf{v}_{\min}$ (scaled to $\max_j\lvert\mathbf{v}_{\min,j}\rvert = 1$) to the first zero of the directional derivative of the energy:

```{math}
:label: supervisor-mode-descent
\begin{aligned}
\mathbf{m}_\theta(\mathbf{r}_j) &= \cos(\theta\lvert\mathbf{v}_{\min,j}\rvert)\,\mathbf{m}_{\text{base}}(\mathbf{r}_j) + \sin(\theta\lvert\mathbf{v}_{\min,j}\rvert)\,\frac{\mathbf{v}_{\min,j}}{\lvert\mathbf{v}_{\min,j}\rvert}, \\
\frac{dE}{d\theta} &= -\mu_0 \sum_j W_j\,\mathbf{H}_{\text{eff}}[\mathbf{m}_\theta]_j \cdot \frac{d\mathbf{m}_\theta(\mathbf{r}_j)}{d\theta},
\qquad
\theta^\ast = \min\left\{\theta \in (0, \theta_{\text{cap}}] : \frac{dE}{d\theta}(\theta) \ge 0\right\} \cup \{\theta_{\text{cap}}\},
\end{aligned}
```

with $\theta_{\text{cap}} = 0.5\,\text{rad}$. Of the two directions $\pm\mathbf{v}_{\min}$ the one with the lower energy is followed; an exact tie is broken by `SaddleProbe.seed`. The solver then settles from $\mathbf{m}_{\theta^\ast}$. Starting at $\theta^\ast$ instead of at an infinitesimal tilt matters because the settle stops at a finite torque: near the bifurcation the true minimum lies closer to the saddle than the torque dead zone, and only the line minimum gets there. If both directions raise the energy (a marginal state that is a degenerate minimum, e.g. a hard-axis film exactly at $H_K$) there is no descent.

(supervisor-perturbation-contract)=
**Search kick on lanes without the stability test — Deterministic Transverse + Low-$k$ PBC Spatial Mode Perturbation.**
Where the stability test is not available (see the support matrix in Section 4.5) and `perturbation_probe.policy == Auto`, the supervisor can only search for a lower state. It may prove an instability by finding one; failing to find one proves nothing and is logged as `no_escape_found`, never as `minimum_certified`. Each active, unfrozen magnetic degree of freedom $j$ ($a_j = 1$, $f_j = 0$) is perturbed strictly perpendicular to $\mathbf{m}_{\text{base}}(\mathbf{r}_j)$ and re-normalized:

```{math}
:label: supervisor-perturbation-field
\begin{aligned}
\tilde{\mathbf{m}}(\mathbf{r}_j) &= \mathbf{m}_{\text{base}}(\mathbf{r}_j) + a_j (1 - f_j)\,\theta_{\text{probe}}\left[\mathbf{e}_1(\mathbf{r}_j)\,\eta_1(j) + \mathbf{e}_2(\mathbf{r}_j)\,\eta_2(j)\right], \\
\mathbf{m}'(\mathbf{r}_j) &= \frac{\tilde{\mathbf{m}}(\mathbf{r}_j)}{\left\lVert\tilde{\mathbf{m}}(\mathbf{r}_j)\right\rVert_2}, \\
\eta_1(j) &= c_{\text{rand}}\,u_1^{\text{Philox}}(j;\, S_{\text{probe}}) + \frac{c_{\text{mode}}}{\sqrt{d_{\text{act}}}}\sum_{q \in \mathcal{A}_{\text{mode}}} \cos\!\left(\frac{2\pi r_{j,q}}{L_q} + \phi_q\right), \\
\eta_2(j) &= c_{\text{rand}}\,u_2^{\text{Philox}}(j;\, S_{\text{probe}}) + \frac{c_{\text{mode}}}{\sqrt{d_{\text{act}}}}\sum_{q \in \mathcal{A}_{\text{mode}}} \sin\!\left(\frac{2\pi r_{j,q}}{L_q} + \phi_q\right),
\end{aligned}
```

where $(\mathbf{e}_1(\mathbf{r}_j), \mathbf{e}_2(\mathbf{r}_j))$ is a deterministic right-handed orthonormal tangent basis perpendicular to $\mathbf{m}_{\text{base}}(\mathbf{r}_j)$ constructed identically on every lane ($\mathbf{e}_1 = \operatorname{normalize}(-m_{\text{base}, y}, m_{\text{base}, x}, 0)$ if $\lvert m_{\text{base}, z}\rvert < 0.9$, else $\mathbf{e}_1 = \operatorname{normalize}(0, -m_{\text{base}, z}, m_{\text{base}, y})$, and $\mathbf{e}_2 = \mathbf{m}_{\text{base}} \times \mathbf{e}_1$). The counter-based **Philox-4x32-10** bijection (Salmon et al., 2011; multipliers `0xD2511F53`, `0xCD9E8D57`, Weyl steps `0x9E3779B9`, `0xBB67AE85`, 10 rounds, key `(S_probe_lo, S_probe_hi)`) supplies both:
- per-DOF bounded uniform transverse draws (`mode_flags & 1`, counter `(j_lo, j_hi, stream_tag, 0x53555052)`) mapped to $u_\nu^{\text{Philox}} = (r_\nu + 0.5)\cdot 2^{-31} - 1 \in (-1, 1)$, and
- optional PBC-compatible coherent ($k = 0$) plus low-wavenumber ($k_q = 2\pi / L_q$) spatial modes (`mode_flags & 2`, phase draw `(0xFFFFFFFF, 0xFFFFFFFF, stream_tag, 0x4D4F4445)` $\to$ uniform phases $\phi_q \in [0, 2\pi)$): blends a zero-exchange-barrier coherent transverse tilt ($\operatorname{sign}(\pi - \phi_z)$ along $\mathbf{e}_1$, $\sin\phi_z$ along $\mathbf{e}_2$, weight $0.6$) with the normalized periodic wave sum over active in-plane periodic axes $\mathcal{A}_{\text{mode}} \subseteq \{x, y\}$ (falling back to $\{z\}$ for 1D $z$-only stacks, with $d_{\text{act}} = \lvert\mathcal{A}_{\text{mode}}\rvert$, weight $0.4$) using normalized coordinates $r_{j,q}/L_q$ (cell-centered $(i_q + 0.5)/N_q$ on FDM, vertex bounding-box coordinates on FEM).

When both flags are enabled, $c_{\text{rand}} = c_{\text{mode}} = 0.5$; otherwise the enabled component carries unit weight. Combining the uniform $k = 0$ coherent component (which has zero exchange stiffness $\frac{2 A_{\text{ex}}}{\mu_0 M_s} k^2 = 0$, immediately triggering coherent Stoner–Wohlfarth easy-axis reversal and hard-axis unloading instabilities even on small periodic unit cells where $k_1 = 2\pi/L$ remains exchange-stabilized) with the $k_q = 2\pi/L_q$ periodic modes (which directly seed long-wavelength PBC-compatible domain nucleation) and cellwise Philox noise ensures all four lanes (FDM CUDA, FEM CUDA, FDM CPU Rayon, FEM CPU C++) reproduce bit-identical perturbation streams. Inactive cells ($a_j = 0$), airbox nodes, zero-$M_s$ cells, and frozen spins ($f_j = 1$, see [0996-frozen-spins-constraint.md](0996-frozen-spins-constraint.md)) are left identically unchanged.

After perturbing $\mathbf{m}'$, the solver runs deterministic $T = 0$ settle (`PG-BB` with overdamped `LLG` fallback) to produce $\mathbf{m}_{\text{probe}}$, evaluated by the **strict variational acceptance criterion**:

```{math}
:label: supervisor-variational-acceptance
E_{\text{tot}}(\mathbf{m}_{\text{probe}}; h_{\text{cand}}) < E_{\text{base}} - \Delta E_{\text{accept}},
\qquad
\Delta E_{\text{accept}} = \max\!\left(\epsilon_{\text{accept}} E_{\text{scale}, i},\ \Delta E_{\text{abs}}\right),
```

with defaults $\epsilon_{\text{accept}} = 10^{-6}$ (`min_energy_drop_rel`) and $\Delta E_{\text{abs}} = 10^{-22}\,\text{J}$ (`min_energy_drop_abs_j`). These two thresholds guard the search kick against accepting numerical drift. After a saddle or marginal verdict they would be too coarse: a hard-axis film just below $H_K$ gains only $K_{u1}V_{\text{mag}}(1 - \lvert h\rvert/H_K)^2$. For Stage A and Stage B following the stability test, $\Delta E_{\text{accept}} = 10^{-12} E_{\text{scale}, i}$, i.e. a strict decrease above summation roundoff.

(supervisor-thermal-contract)=
**Stage B — Thermal Kick + $T = 0$ Quench.**
If the verdict is saddle or marginal ($\lambda_{\min} \le 0$ within its resolution), Stage A does not escape and `thermal_kick.policy == Auto` on a thermal-qualified lane, the supervisor restores exact $\mathbf{m}_{\text{base}}$ from `ring[K]`, switches the pre-allocated Brown thermal bath on in place (`set_thermal_v1(T_kick, derived_seed)`), integrates fixed-step Stratonovich Heun sLLG for `duration_s` at `timestep_s` (defaults: $T_{\text{kick}} = 150\,\text{K}$, $t_{\text{kick}} = 50\,\text{ps}$, $\Delta t_{\text{kick}} = 10^{-13}\,\text{s}$ $\Rightarrow 500$ steps), switches the bath back to $T = 0$ in place (`set_thermal_v1(0.0, 0)`), performs a full deterministic $T = 0$ quench (`PG-BB` $\to$ `LLG`), and applies the **identical variational test** of equation {eq}`supervisor-variational-acceptance`.

- **If escaped:** accept $\mathbf{m}_{\text{probe}}$ and log `saddle_escaped` with $(E_{\text{base}}, E_{\text{probe}}, \Delta E_{\text{tot}}, \Delta\langle\mathbf{m}\rangle)$. If `adaptive_step.enable_shrink == true`, $\Delta H > \Delta H_{\min}$, and $\lVert\langle\mathbf{m}_{\text{probe}}\rangle - \langle\mathbf{m}\rangle_{i-1}\rVert_2 > \Delta m_{\max}$, the supervisor may bisect by rolling back to $\mathbf{m}_{i-1}$ and halving $\Delta H$ to pinpoint the instability onset field $H_{\text{nuc}}$.
- **If not escaped:** restore bit-exact $\mathbf{m}_{\text{base}}$ from `ring[K]` and log the verdict (Section 3.3).

Stage B never runs on a certified minimum and never without a stability test. A $150\,\text{K}$ kick crosses real barriers of a few $k_B T_{\text{kick}}$, so running it on a metastable state switches the film below its $T = 0$ coercive field at a random, volume-dependent and seed-dependent field; the variational test does not catch this because the reversed state really is lower in energy.

#### Mode 2: Explicit Isothermal Finite-Temperature Sweep (`IsothermalPolicy`)

Both Stage B thermal kicks and Mode 2 isothermal sweeps reuse Fullmag's canonical Brown stochastic effective field ([0406-thermal-noise.md](0406-thermal-noise.md)):

```{math}
:label: supervisor-brown-thermal-kick
\mathbf{H}_{\text{therm}, j}^{\,n} = \sigma_j^{\,n}\,\boldsymbol{\xi}_j^{\,n},
\qquad
\sigma_j^{\,n} = \sqrt{\frac{2\,\alpha_j\,k_B\,T}{\gamma_{\mu 0}\,\mu_0\,M_{s,j}\,V_j\,\Delta t_n}},
\qquad
\overline{\langle\mathbf{m}\rangle}_i = \frac{1}{t_{\text{avg}}} \int_{t_{\text{dwell}} - t_{\text{avg}}}^{t_{\text{dwell}}} \langle\mathbf{m}(t)\rangle\,dt,
```

where $\boldsymbol{\xi}_j^{\,n} \sim \mathcal{N}(\mathbf{0}, \mathbf{I}_3)$ and on FEM P1 meshes $M_{s,j} V_j$ is replaced by the variational lumped nodal moment $W_j = \sum_e M_{s,e} \int_e N_j(\mathbf{r})\,dV$. Under `IsothermalPolicy`, every sweep point integrates fixed-step Heun sLLG at constant $T$ for `dwell_time_s` ($t_{\text{dwell}}$) and reports the time average $\overline{\langle\mathbf{m}\rangle}_i$ over the trailing `average_window_s` ($t_{\text{avg}} \le t_{\text{dwell}}$). Detectors 1 and 4 (and the structural-energy clause of Detectors 3 and 5) are disabled because thermal fluctuations legitimately raise $E_{\text{tot}}$ by $\sim k_B T$, and provenance records `regime = "finite_temperature_isothermal"` so $H_c(T)$ is never conflated with $H_c(0)$.

#### Composition with `auto_field_schedule` and Preflight Model Realism

When combined with `auto_field_schedule` ([0930-hysteresis-sweep-semantics.md](0930-hysteresis-sweep-semantics.md)), the supervisor does not intervene during the initial Layer-B saturation bracketing probe; once `resolved_field_step_mT` ($\Delta H_0$) is known, omitted adaptive bounds default to:

```{math}
:label: supervisor-auto-step-bounds
\Delta H_{\min} = \max\!\left(0.05\,\text{mT},\ \frac{\Delta H_0}{16}\right),
\qquad
\Delta H_{\max} = \max\!\left(4\,\Delta H_0,\ 10.0\,\text{mT}\right).
```

(supervisor-preflight-lowering)=
When `nucleation_spot_policy == "preflight_auto"`, `fullmag-plan` lowers `NucleationSpot` before `ExecutionPlanIR` freeze into a world-frame radial `MaterialParameterFieldIR::Radial` centered at $\mathbf{r}_{\text{spot}} = \mathbf{r}_{\min} + \mathbf{f}_{\text{pos}} \odot (\mathbf{r}_{\max} - \mathbf{r}_{\min})$ on the target object, targeting $K_{u1}$ when $K_{u1} > 0$ else $M_s$ (when `parameter == "auto"`):

```{math}
:label: supervisor-nucleation-spot-profile
p_{\text{spot}}(\mathbf{r}) = \begin{cases}
\kappa_{\text{spot}}\,p_0, & \left\lVert\mathbf{r} - \mathbf{r}_{\text{spot}}\right\rVert_2 \le r_{\text{spot}}, \\
p_0, & \left\lVert\mathbf{r} - \mathbf{r}_{\text{spot}}\right\rVert_2 > r_{\text{spot}},
\end{cases}
```

with spherical spot radius $r_{\text{spot}} > 0$ (`radius_m`) and positive multiplicative scale $\kappa_{\text{spot}} > 0$ (`scale`, default `0.85`). Analogously, when `grains_policy == "preflight_auto"`, `fullmag-plan` lowers `GrainsPreset` before `ExecutionPlanIR` freeze into one `VoronoiParameterFieldIR` (`kind = "voronoi_granular"`, `schema_version = "voronoi_granular_field.v1"`) per target magnetic `object_id`, deriving absolute `ms_std = ms_std_rel * Ms` and `ku1_std = ku1_std_rel * |Ku1|` from each target material.

(symbols-and-si-units)=
### 2.2 Symbols and SI Units

| Symbol | Meaning | SI Unit |
|---|---|---|
| $i$ | Sweep point index along the active branch | $1$ |
| $j$ | Active magnetic spatial cell or FEM node index | $1$ |
| $n$ | Discrete time-step index during stochastic thermal integration | $1$ |
| $s$ | Branch sweep sign in $\{-1, +1\}$ | $1$ |
| $\mathbf{H}_{\text{ext}, i}$ | External magnetic field vector applied at sweep point $i$ | $\text{A/m}$ |
| $\mathbf{H}_{\text{ext,cand}}$ | External magnetic field vector at candidate point $h_{\text{cand}}$ | $\text{A/m}$ |
| $\mathbf{H}_{\text{bias}}$ | Constant laboratory-frame bias field of the hysteresis stage | $\text{A/m}$ |
| $h_i$ | Swept magnetic field amplitude at settled point $i$ | $\text{A/m}$ |
| $h_{\text{cand}}$ | Candidate swept field amplitude $h_{i-1} + s\,\Delta H$ | $\text{A/m}$ |
| $\mathbf{u}_H$ | Unit direction vector of the swept magnetic field | $1$ |
| $\hat{\mathbf{h}}_{\text{cand}}$ | Signed unit vector $\operatorname{sign}(h_{\text{cand}})\,\mathbf{u}_H$ | $1$ |
| $\Delta H$ | Active online field increment magnitude | $\text{mT}$ |
| $\Delta H_0$ | Initial coarse field step resolved by `auto_field_schedule` or schedule | $\text{mT}$ |
| $\Delta H_{\min}, \Delta H_{\max}$ | Minimum and maximum adaptive field step bounds | $\text{mT}$ |
| $\Delta H_{\text{next}}$ | Next branch field step selected by Detector 3 or Detector 5 | $\text{mT}$ |
| $\mathcal{H}_{\text{pin}}$ | Set of pinned milestone field amplitudes (including $0\,\text{mT}$, endpoints, turnarounds) | $\text{mT}$ |
| $h_{\text{pin}}$ | Element of the pinned milestone field set $\mathcal{H}_{\text{pin}}$ | $\text{mT}$ |
| $\mu_0$ | Vacuum permeability ($4\pi \times 10^{-7}$) | $\text{H/m}$ |
| $k_B$ | Boltzmann constant ($1.380649 \times 10^{-23}$) | $\text{J/K}$ |
| $\gamma_{\mu 0}$ | Bare gyromagnetic ratio input used by the Brown thermal sampler | $\text{m/(A}\cdot\text{s)}$ |
| $\mathbf{r}, \mathbf{r}_j$ | Position vector and position of magnetic DOF $j$ | $\text{m}$ |
| $dV, \Omega_{\text{mag}}$ | Volume element and active magnetic domain | $\text{m}^3$ |
| $V_{\text{mag}}, V_j$ | Total active magnetic volume and discrete cell volume of DOF $j$ | $\text{m}^3$ |
| $M_s, M_{s,\text{eff}}, M_{s,j}$ | Local, volume-averaged effective, and per-DOF saturation magnetization | $\text{A/m}$ |
| $K_{u1}$ | First-order uniaxial magnetocrystalline anisotropy constant | $\text{J/m}^3$ |
| $\alpha_j$ | Dimensionless Gilbert damping parameter at DOF $j$ | $1$ |
| $\mathbf{m}, \mathbf{m}_{\text{base}}, \mathbf{m}_{\text{cand}}, \mathbf{m}_{\text{probe}}$ | Normalized local magnetization vectors for current, saved base, candidate, and re-quenched probe states | $1$ |
| $\mathbf{m}'$ | Normalized post-perturbation magnetization vector before re-settle | $1$ |
| $\langle\mathbf{m}\rangle_i, \langle\mathbf{m}\rangle_{\text{cand}}$ | Moment-weighted average magnetization vector at point $i$ and candidate | $1$ |
| $\hat{\mathbf{m}}_{\text{cand}}, \hat{\mathbf{m}}_{i-1}$ | Unit directions of $\langle\mathbf{m}\rangle_{\text{cand}}$ and $\langle\mathbf{m}\rangle_{i-1}$ | $1$ |
| $\overline{\langle\mathbf{m}\rangle}_i$ | Time-averaged magnetization over the isothermal averaging window | $1$ |
| $\mathbf{H}_{\text{eff}}$ | Effective micromagnetic field | $\text{A/m}$ |
| $\tau_{\max,\text{cand}}, \tau_{\text{tol}}$ | Candidate maximum torque norm and configured settle torque tolerance | $\text{A/m}$ |
| $E_{\text{tot}, i}, E_{\text{ex}, i}, E_{\text{demag}, i}, E_{\text{ani}, i}, E_{\text{DMI}, i}, E_{\text{Z}, i}$ | Total, exchange, demagnetizing, anisotropy, DMI, and Zeeman energies at point $i$ | $\text{J}$ |
| $E_{\text{struct}, i}$ | Internal structural energy $E_{\text{tot}, i} - E_{\text{Z}, i}$ excluding Zeeman energy | $\text{J}$ |
| $E_{\text{scale}, i}$ | Positive reference energy scale preventing zero division | $\text{J}$ |
| $E_{\text{base}}, \Delta E_{\text{accept}}$ | Base state total energy and variational energy-drop acceptance threshold | $\text{J}$ |
| $\Delta E_{\text{abs}}$ | Absolute minimum energy drop floor for variational probe acceptance | $\text{J}$ |
| $\epsilon_{\text{mono}}, \epsilon_{E,\text{struct}}, \epsilon_{\text{accept}}$ | Relative tolerance thresholds for energy monotonicity, structural jump, and probe acceptance | $1$ |
| $\Delta m_i, \Delta m_{\max}, \Delta m_{\text{flat}}$ | Magnetization jump norm, overshoot threshold, and plateau flatness threshold | $1$ |
| $\Delta\theta_i, \theta_{\max}$ | Angular jump of $\langle\mathbf{m}\rangle$ and maximum allowed angular jump | $\text{rad}$ |
| $\chi_{\Delta}, \chi_{\text{flat}}$ | Finite-difference differential susceptibility and plateau susceptibility threshold | $1/\text{mT}$ |
| $\gamma_{\text{shrink}}, \gamma_{\text{grow}}$ | Adaptive step shrink and growth multipliers | $1$ |
| $K$ | Rollback ring-buffer depth ($1 \le K \le 4$; allocates $K + 1$ slots) | $1$ |
| $N_{\text{flat}}$ | Required streak of clean flat points before plateau step growth | $1$ |
| $a_j, f_j$ | Binary active-material mask and frozen-spin mask at DOF $j$ | $1$ |
| $\theta_{\text{probe}}$ | Stage A transverse perturbation amplitude angle | $\text{rad}$ |
| $\mathbf{e}_1, \mathbf{e}_2$ | Orthonormal tangent basis vectors perpendicular to $\mathbf{m}_{\text{base}}$ | $1$ |
| $\eta_1, \eta_2, u_\nu^{\text{Philox}}$ | Combined perturbation weights and zero-mean Philox-4x32-10 noise components | $1$ |
| $c_{\text{rand}}, c_{\text{mode}}$ | Relative weights of Philox random and low-wavenumber periodic components | $1$ |
| $S_{\text{probe}}$ | Deterministic 64-bit seed derived from `SaddleProbe.seed`, branch, and point | $1$ |
| $r_{j,q}, L_q, \phi_q$ | Coordinate component along periodic axis $q$, domain length, and Philox mode phase | $\text{m}$ ($\phi_q$: $\text{rad}$) |
| $\mathcal{A}_{\text{mode}}, d_{\text{act}}$ | Set of active periodic axes for low-$k$ modes and its cardinality | $1$ |
| $\mathbf{H}_{\text{therm}, j}^{\,n}, \sigma_j^{\,n}, \boldsymbol{\xi}_j^{\,n}$ | Brown stochastic thermal field, standard deviation, and unit Gaussian vector | $\text{A/m}$ ($\boldsymbol{\xi}$: $1$) |
| $T, T_{\text{kick}}$ | Bath temperature and Stage B thermal kick temperature | $\text{K}$ |
| $\Delta t_n, t_{\text{dwell}}, t_{\text{avg}}$ | Fixed stochastic timestep, isothermal dwell duration, and averaging window | $\text{s}$ |
| $p_{\text{spot}}, p_0, \kappa_{\text{spot}}$ | Nucleation-spot local material field, nominal material value, and multiplicative scale | $\text{J/m}^3$ or $\text{A/m}$ ($\kappa$: $1$) |
| $\mathbf{r}_{\text{spot}}, r_{\text{spot}}$ | Nucleation-spot center and spherical radius | $\text{m}$ |
| $\mathbf{v}, \mathbf{v}_j, \mathbf{v}_{\min}$ | Tangent trial field, its value at DOF $j$, and the eigenvector of the smallest eigenvalue | $1$ |
| $\mathcal{A}, \delta^2 E$ | Tangent-space energy Hessian operator in field units and the second variation of the energy | $\text{A/m}$ ($\delta^2 E$: $\text{J}$) |
| $\lambda_{\min}, \rho_\lambda, \kappa_{\text{asym}}, \epsilon_\lambda$ | Smallest Hessian eigenvalue, its residual norm, measured operator asymmetry, and decision tolerance | $\text{A/m}$ |
| $\varepsilon, \mathbf{m}_{\pm\varepsilon}$ | Finite-difference angle of the Hessian application and the two displaced states | $\text{rad}$ ($\mathbf{m}$: $1$) |
| $W_j$ | Magnetic moment of DOF $j$, $M_{s,j}V_j$ including the volume fraction | $\text{A}\cdot\text{m}^2$ |
| $\theta, \theta^\ast, \theta_{\text{cap}}, \mathbf{m}_\theta$ | Rotation along the unstable mode, its line minimum, its upper limit, and the rotated state | $\text{rad}$ ($\mathbf{m}$: $1$) |
| $A_{\text{ex}}, \Delta_q, \ell(\mathbf{k}), c$ | Exchange stiffness, cell size along axis $q$, exchange symbol of the preconditioner, and its positive shift | $\text{J/m}$, $\text{m}$, $\text{A/m}$, $\text{A/m}$ |
| $N_{\mathcal{A},\max}$ | Largest allowed number of Hessian applications per test | $1$ |
| $H_K$ | Uniaxial anisotropy field $2K_{u1}/(\mu_0 M_s)$ | $\text{A/m}$ |

(assumptions-and-validity)=
### 2.3 Assumptions, Validity Domain, and Preset Composition

1. **Conservative vs. non-conservative sweeps:** Equation {eq}`supervisor-zeeman-shift` and variational certification {eq}`supervisor-variational-acceptance` require total energy $E_{\text{tot}}$ to be a Lyapunov functional of the zero-temperature dynamics. Under non-conservative STT, SOT, or MTJ sweeps with `dc_bias_current != 0`, Detector 1 and Mode 1 variational $E_{\text{tot}}$ acceptance are **automatically disabled** with an explicit `energy_lyapunov_disabled_reason` provenance record, while Detectors 2, 3 ($\Delta m$ and $\Delta\theta$ criteria), and 5 remain active. Explicitly forcing `perturbation_probe=Auto` or `thermal_kick=Auto` on a non-conservative sweep **fails closed** at planning.
2. **Deterministic $T = 0$ vs. isothermal $T > 0$:** Stage B `thermal_kick` always quenches back to $T = 0$ and tests strict $T = 0$ energy decrease; therefore it preserves the $T = 0$ physics contract. Mode 2 `IsothermalPolicy` samples finite-$T$ canonical dynamics and **fails closed** if `problem.temperature` is explicitly positive and differs from `isothermal.temperature_K`, or if an explicit `MinimizeStep` is authored in `settle_pipeline`.
3. **Explicit `field_values_mT` schedules:** When a user authors explicit `field_values_mT`, `adaptive_step.enable_shrink` and `adaptive_step.enable_grow` default to `false` so authored field coordinates remain unchanged, while Detectors 1, 2, and 4 remain active.
4. **Suppression of redundant post-hoc refinement:** When online `adaptive_step.enable_shrink == true`, `auto_field_schedule` does not auto-synthesize post-hoc `AdaptiveRefinement` (preventing double passes), while an explicitly authored `adaptive_refinement` remains respected.
5. **Hard termination guarantees:** Every intervention is bounded per branch by `SupervisorBudget` (`max_rollbacks_per_branch = 40`, `max_probes_per_branch = 16`, `max_points_per_branch = 500`, `max_restarts = 1`). Minor-loop reversal/return turnaround fields are always included in $\mathcal{H}_{\text{pin}}$.
6. **Domain of the stability test:** the test assumes that $\mathbf{H}_{\text{eff}}$ is the negative gradient of an energy at fixed field and that the state is (nearly) stationary. It is not run for STT/SOT/transport-coupled or time-dependent field terms, LLB, or elastodynamics. The settle tolerance $\tau_{\text{tol}}$ limits how well stationarity holds: a residual tilt $\tau_{\text{tol}}/\lvert\lambda\rvert$ changes $\lambda_{\min}$ only in second order.
7. **Preset expansion matrix:**

| Preset (`mode`) | `shrink` | `grow` | $K$ (`rollback_depth`) | `solver_escalation` | `perturbation_probe` | `thermal_kick` | `grains_policy` | `nucleation_spot_policy` |
|---|---|---|---|---|---|---|---|---|
| `off` | `false` | `false` | `0` | `Off` | `Off` | `Off` | `Off` | `Off` |
| `conservative` | `true` | `false` | `2` | `Auto` | `Advise` | `Off` | `Advise` | `Advise` |
| `auto` | `true` | `true` | `2` | `Auto` | `Auto` | `Auto` (degrades gracefully to `Off` with provenance reason if lane unqualified) | `Advise` | `Advise` |
| `pbc_realistic` | `true` | `true` | `2` | `Auto` | `Auto` | `Auto` (same lane-qualification degradation) | `PreflightAuto` (applies default `GrainsPreset` only when PBC active and no spatial disorder exists) | `Advise` |
| `custom` | explicit | explicit | explicit (`1..=4`) | explicit | explicit | explicit (fails closed at planning if forced `Auto` on unqualified lane) | explicit | explicit |

## 3. Public Python API and `ProblemIR` Contract

(python-api)=
### 3.1 Python Authoring Surface

`study.stages.add_hysteresis_sweep(..., supervisor=...)` accepts `None`, string preset shortcuts (`"off"`, `"conservative"`, `"auto"`, `"pbc_realistic"`), or a canonical `fm.HysteresisSupervisor(...)` instance. Top-level exports are `HysteresisSupervisor`, `AdaptiveFieldStep`, `SaddleProbe`, `ThermalKickPolicy`, `IsothermalPolicy`, `GrainsPreset`, `NucleationSpot`, and `SupervisorBudget`, plus the explicit preflight realism helper `magnet.apply_realism(grains=..., nucleation_spot=...)`.

```python
# %% Supervised hysteresis sweep on a 2D-PBC uniaxial film (GPU FP64)
import fullmag as fm

nm = 1.0e-9

# %% Study, execution lane, and periodic universe
study = fm.study("pbc_uniaxial_supervised_hysteresis")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(256 * nm, 256 * nm, 10 * nm), center=(0.0, 0.0, 0.0))
study.cell(4 * nm, 4 * nm, 10 * nm)
study.pbc(x=True, y=True, z=False)

# %% Geometry, material, initial magnetization, and interactions
film = study.geometry(fm.Box(size=(256 * nm, 256 * nm, 10 * nm), name="film"), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.Ku1 = 50.0e3
film.anisU = (1.0, 0.0, 0.0)
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.exchange()
study.demag()

# %% Hysteresis stage with online supervisor (adaptive step + variational saddle escape)
study.stages.add_hysteresis_sweep(
    field_min_mT="auto",
    field_max_mT="auto",
    field_step_mT="auto",
    direction=(1.0, 0.0, 0.0),
    branch_mode="major_loop",
    supervisor=fm.HysteresisSupervisor(
        mode="auto",
        adaptive_step=fm.AdaptiveFieldStep(
            enable_shrink=True,
            enable_grow=True,
            rollback_depth=2,
            preserve_exact_fields_mT=(0.0,),
        ),
        perturbation_probe=fm.SaddleProbe(
            policy="auto",
            angle_rad=0.02,
            include_low_k_modes=True,
            min_energy_drop_rel=1e-6,
            probe_every_n_locked=2,
            seed=1337,
        ),
        thermal_kick=fm.ThermalKickPolicy(
            policy="auto",
            temperature_K=150.0,
            duration_s=50e-12,
            timestep_s=1e-13,
            quench_to_zero_K=True,
            seed=271828,
        ),
        grains_policy="advise",
        budget=fm.SupervisorBudget(
            max_rollbacks_per_branch=40,
            max_probes_per_branch=16,
            max_points_per_branch=500,
            max_restarts=1,
        ),
    ),
    storage=fm.HysteresisStorage(magnetization="key_events", scalar_history=True),
)
```

*(Support state: example executed and lowered cleanly via `fullmag.runtime.loader.load_problem_from_script(...)`; managed CPU/GPU runtime qualification is tracked in Section 5.)*

(supervisor-python-api-contract)=
#### Exhaustive Public Parameter Contract

| Python | type | default | SI unit | validation | meaning | backend_support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `Hysteresis.supervisor` | `Optional[str or HysteresisSupervisor]` | None | $1$ | None, preset string in off/conservative/auto/pbc_realistic, or HysteresisSupervisor | online hysteresis control, rollback, saddle-escape, and realism policy | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor` |
| `HysteresisSupervisor.mode` | `str` | auto | $1$ | off, conservative, auto, pbc_realistic, or custom | preset or custom supervisor operating mode | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.mode` |
| `HysteresisSupervisor.adaptive_step` | `Optional[AdaptiveFieldStep]` | None | $1$ (steps in $\text{mT}$) | validated AdaptiveFieldStep | online rollback, overshoot shrink, and plateau step-growth configuration | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step` |
| `HysteresisSupervisor.solver_escalation` | `Optional[str]` | None | $1$ | off, advise, or auto | in-place settle escalation policy before honoring stop_stage | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.solver_escalation` |
| `HysteresisSupervisor.perturbation_probe` | `Optional[SaddleProbe]` | None | $1$ (angle in $\text{rad}$, floor in $\text{J}$) | validated SaddleProbe; fails closed if forced auto on non-conservative sweep | Stage A deterministic Philox and low-k PBC transverse saddle probe | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe` |
| `HysteresisSupervisor.thermal_kick` | `Optional[ThermalKickPolicy]` | None | $1$ ($T$ in $\text{K}$, times in $\text{s}$) | validated ThermalKickPolicy; degrades in auto preset or fails closed if forced on unqualified lane | Stage B finite-temperature Brown kick followed by T=0 variational quench | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick` |
| `HysteresisSupervisor.isothermal` | `Optional[IsothermalPolicy]` | None | $1$ ($T$ in $\text{K}$, times in $\text{s}$) | validated IsothermalPolicy; conflicts with differing problem.temperature or explicit MinimizeStep | Mode 2 constant-temperature Heun dwell and time-averaging sweep | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal` |
| `HysteresisSupervisor.grains_policy` | `Optional[str]` | None | $1$ | off, advise, preflight_auto, or restart_auto | policy for Voronoi polycrystalline disorder (restart_auto is standalone-runner only) | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_policy` |
| `HysteresisSupervisor.grains_preset` | `Optional[GrainsPreset]` | None | $1$ ($d$ in $\text{m}$, cone in $\text{rad}$) | validated GrainsPreset | parameters lowered in fullmag-plan to VoronoiParameterFieldIR per target magnetic object | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset` |
| `HysteresisSupervisor.nucleation_spot_policy` | `Optional[str]` | None | $1$ | off, advise, preflight_auto, or restart_auto | policy for localized radial nucleation defect | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot_policy` |
| `HysteresisSupervisor.nucleation_spot` | `Optional[NucleationSpot]` | None | $1$ ($r$ in $\text{m}$) | validated NucleationSpot | localized radial softening lowered to MaterialParameterField on ku1 if positive else ms | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot` |
| `HysteresisSupervisor.budget` | `Optional[SupervisorBudget]` | None | $1$ | validated SupervisorBudget with positive per-branch limits | hard per-branch rollback, probe, point, and restart termination limits | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.budget` |
| `AdaptiveFieldStep.enable_shrink` | `bool` | True | $1$ | bool | enable online rollback and step halving on overshoot or stall | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.enable_shrink` |
| `AdaptiveFieldStep.enable_grow` | `bool` | True | $1$ | bool | enable plateau step acceleration clamped to pinned milestones | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.enable_grow` |
| `AdaptiveFieldStep.min_step_mT` | `Optional[float]` | None | $\text{mT}$ | finite > 0 and <= max_step_mT when set; defaults to max(0.05, dH0/16) | minimum allowed adaptive field increment | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.min_step_mT` |
| `AdaptiveFieldStep.max_step_mT` | `Optional[float]` | None | $\text{mT}$ | finite > 0 and >= min_step_mT when set; defaults to max(4*dH0, 10.0) | maximum allowed adaptive field increment | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.max_step_mT` |
| `AdaptiveFieldStep.max_dm` | `float` | 0.06 | $1$ | finite in (0, 2] | Detector 3 magnetization jump norm threshold | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.max_dm` |
| `AdaptiveFieldStep.max_angle_deg` | `float` | 15.0 | $\text{deg}$ | finite in (0, 180] | Detector 3 maximum angular jump of average magnetization | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.max_angle_deg` |
| `AdaptiveFieldStep.max_structural_energy_jump_rel` | `float` | 0.10 | $1$ | finite > 0 | Detector 3 relative structural-energy jump threshold | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.max_structural_energy_jump_rel` |
| `AdaptiveFieldStep.flat_dm` | `float` | 0.004 | $1$ | finite in (0, 2] | Detector 5 plateau magnetization flatness threshold | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.flat_dm` |
| `AdaptiveFieldStep.flat_chi_per_mT` | `float` | 0.001 | $1/\text{mT}$ | finite > 0 | Detector 5 plateau differential susceptibility threshold | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.flat_chi_per_mT` |
| `AdaptiveFieldStep.flat_streak` | `int` | 3 | $1$ | integer >= 1 | consecutive clean flat points required before step growth | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.flat_streak` |
| `AdaptiveFieldStep.grow_factor` | `float` | 1.6 | $1$ | finite > 1 | plateau step-growth multiplier | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.grow_factor` |
| `AdaptiveFieldStep.shrink_factor` | `float` | 0.5 | $1$ | finite in (0, 1) | rollback step-shrink multiplier | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.shrink_factor` |
| `AdaptiveFieldStep.rollback_depth` | `int` | 2 | $1$ | integer in 1..=4 | number of prior states retained in ring buffer (allocates K+1 slots) | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.rollback_depth` |
| `AdaptiveFieldStep.preserve_exact_fields_mT` | `Sequence[float]` | (0.0,) | $\text{mT}$ | finite float values | exact milestone fields never skipped during plateau acceleration | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.adaptive_step.preserve_exact_fields_mT` |
| `SaddleProbe.policy` | `str` | auto | $1$ | off, advise, or auto | Stage A saddle-probe execution authority | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.policy` |
| `SaddleProbe.angle_rad` | `float` | 0.02 | $\text{rad}$ | finite in (0, pi] | transverse perturbation amplitude angle | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.angle_rad` |
| `SaddleProbe.include_low_k_modes` | `bool` | True | $1$ | bool | include low-wavenumber PBC-compatible spatial modes with Philox noise | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.include_low_k_modes` |
| `SaddleProbe.min_energy_drop_rel` | `float` | 1e-6 | $1$ | finite > 0 | relative total-energy drop threshold for variational acceptance | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.min_energy_drop_rel` |
| `SaddleProbe.min_energy_drop_abs_j` | `float` | 1e-22 | $\text{J}$ | finite >= 0 | absolute total-energy drop floor for variational acceptance | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.min_energy_drop_abs_j` |
| `SaddleProbe.probe_every_n_locked` | `int` | 2 | $1$ | integer >= 1 | probe cadence measured in consecutive anti-aligned locked points | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.probe_every_n_locked` |
| `SaddleProbe.seed` | `int` | 1337 | $1$ | non-negative 64-bit integer | deterministic base seed for Philox-4x32-10 perturbation streams | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.perturbation_probe.seed` |
| `ThermalKickPolicy.policy` | `str` | auto | $1$ | off, advise, or auto | Stage B thermal-kick plus T=0 quench execution authority | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.policy` |
| `ThermalKickPolicy.temperature_K` | `float` | 150.0 | $\text{K}$ | finite > 0 | temporary Brown bath temperature during Stage B kick | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.temperature_K` |
| `ThermalKickPolicy.duration_s` | `float` | 50e-12 | $\text{s}$ | finite > 0 | duration of fixed-step Heun stochastic kick before T=0 quench | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.duration_s` |
| `ThermalKickPolicy.timestep_s` | `float` | 1e-13 | $\text{s}$ | finite > 0 and <= duration_s | fixed Stratonovich Heun timestep for Stage B kick | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.timestep_s` |
| `ThermalKickPolicy.quench_to_zero_K` | `bool` | True | $1$ | must be True for Mode 1 variational T=0 sweeps | enforce deterministic T=0 quench and variational acceptance after kick | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.quench_to_zero_K` |
| `ThermalKickPolicy.seed` | `int` | 271828 | $1$ | non-negative 64-bit integer | deterministic base seed for Stage B Brown thermal noise | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.thermal_kick.seed` |
| `IsothermalPolicy.temperature_K` | `float` | required | $\text{K}$ | finite > 0; must match positive problem.temperature if set | constant finite bath temperature for Mode 2 isothermal hysteresis | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal.temperature_K` |
| `IsothermalPolicy.dwell_time_s` | `float` | 500e-12 | $\text{s}$ | finite > 0 | fixed-step Heun sLLG dwell duration per field point | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal.dwell_time_s` |
| `IsothermalPolicy.average_window_s` | `float` | 100e-12 | $\text{s}$ | finite > 0 and <= dwell_time_s | trailing time-averaging window at end of isothermal dwell | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal.average_window_s` |
| `IsothermalPolicy.timestep_s` | `float` | 1e-13 | $\text{s}$ | finite > 0 and <= average_window_s | fixed Stratonovich Heun timestep for Mode 2 dwell | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal.timestep_s` |
| `IsothermalPolicy.seed` | `int` | 42 | $1$ | non-negative 64-bit integer | deterministic seed for Mode 2 Brown stochastic dynamics | Thermal-qualified FP64 Heun lanes (see support matrix) | `study.supervisor.isothermal.seed` |
| `GrainsPreset.grain_size_m` | `float` | 25e-9 | $\text{m}$ | finite > 0 | mean Voronoi grain diameter lowered into VoronoiParameterFieldIR.grain_size | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.grain_size_m` |
| `GrainsPreset.seed` | `int` | 1337 | $1$ | non-negative 64-bit integer | deterministic Voronoi tessellation and disorder seed | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.seed` |
| `GrainsPreset.ms_std_rel` | `float` | 0.03 | $1$ | finite in [0, 0.5] | relative grain-to-grain standard deviation of Ms | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.ms_std_rel` |
| `GrainsPreset.ku1_std_rel` | `float` | 0.05 | $1$ | finite >= 0 | relative grain-to-grain standard deviation of Ku1 | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.ku1_std_rel` |
| `GrainsPreset.axis_distribution` | `str` | cone | $1$ | cone, cone_around_axis, uniform_3d, or uniform_in_plane | easy-axis orientation distribution across Voronoi grains | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.axis_distribution` |
| `GrainsPreset.cone_angle_rad` | `float` | 0.05 | $\text{rad}$ | finite in (0, pi] | cone half-angle when axis_distribution is cone | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.cone_angle_rad` |
| `GrainsPreset.gb_exchange_scale` | `float` | 1.0 | $1$ | finite in [0, 1] | inter-grain boundary exchange scaling factor | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.gb_exchange_scale` |
| `GrainsPreset.object_ids` | `Optional[Sequence[str]]` | None | $1$ | non-empty object ids when specified; None targets all active magnetic objects | target magnetic objects for preflight Voronoi lowering | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.grains_preset.object_ids` |
| `NucleationSpot.position_frac` | `tuple[float, float, float]` | (0.25, 0.25, 0.5) | $1$ | 3 finite fractions in [0, 1] | fractional center coordinates inside target object bounding box | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot.position_frac` |
| `NucleationSpot.radius_m` | `float` | 20e-9 | $\text{m}$ | finite > 0 | radial extent of localized softening defect | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot.radius_m` |
| `NucleationSpot.parameter` | `str` | auto | $1$ | auto, ku1, or ms | material parameter softened by spot (auto picks ku1 if positive else ms) | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot.parameter` |
| `NucleationSpot.scale` | `float` | 0.85 | $1$ | finite > 0 | multiplicative softening factor at spot center | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot.scale` |
| `NucleationSpot.object_id` | `Optional[str]` | None | $1$ | non-empty object id when set; None targets primary magnetic object | target magnetic object receiving the radial MaterialParameterField | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.nucleation_spot.object_id` |
| `SupervisorBudget.max_rollbacks_per_branch` | `int` | 40 | $1$ | integer >= 0 | hard maximum rollback count per hysteresis branch | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.budget.max_rollbacks_per_branch` |
| `SupervisorBudget.max_probes_per_branch` | `int` | 16 | $1$ | integer >= 0 | hard maximum saddle-probe count per hysteresis branch | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.budget.max_probes_per_branch` |
| `SupervisorBudget.max_points_per_branch` | `int` | 500 | $1$ | integer >= 1 | hard maximum settled points per hysteresis branch | FDM CPU/GPU, FEM CPU/GPU (see support matrix) | `study.supervisor.budget.max_points_per_branch` |
| `SupervisorBudget.max_restarts` | `int` | 1 | $1$ | integer >= 0 (standalone runner caps at 1) | hard maximum standalone restart_auto attempts from point 0 | Standalone runner only (API emits comparison advisory) | `study.supervisor.budget.max_restarts` |

(problem-ir)=
### 3.2 Canonical `ProblemIR` Representation

`StudyIR::Hysteresis` adds `supervisor: Option<HysteresisSupervisorIR>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`, guaranteeing byte-identical backward compatibility for existing studies when omitted. Canonical serialized fragment for the example in Section 3.1:

(supervisor-ir-contract)=
```json
{
  "kind": "hysteresis",
  "supervisor": {
    "mode": "auto",
    "adaptive_step": {
      "enable_shrink": true,
      "enable_grow": true,
      "max_dm": 0.06,
      "max_angle_deg": 15.0,
      "max_structural_energy_jump_rel": 0.1,
      "flat_dm": 0.004,
      "flat_chi_per_mT": 0.001,
      "flat_streak": 3,
      "grow_factor": 1.6,
      "shrink_factor": 0.5,
      "rollback_depth": 2,
      "preserve_exact_fields_mT": [0.0]
    },
    "perturbation_probe": {
      "policy": "auto",
      "angle_rad": 0.02,
      "include_low_k_modes": true,
      "min_energy_drop_rel": 1e-06,
      "min_energy_drop_abs_j": 1e-22,
      "probe_every_n_locked": 2,
      "seed": 1337
    },
    "thermal_kick": {
      "policy": "auto",
      "temperature_K": 150.0,
      "duration_s": 5e-11,
      "timestep_s": 1e-13,
      "quench_to_zero_K": true,
      "seed": 271828
    },
    "grains_policy": "advise",
    "budget": {
      "max_rollbacks_per_branch": 40,
      "max_probes_per_branch": 16,
      "max_points_per_branch": 500,
      "max_restarts": 1
    }
  }
}
```

#### Planner Lowering and Resolved Execution Plan

In `fullmag-plan`, `PlannedHysteresisSupervisor` separates authored intent from resolved runtime capabilities before freezing `ExecutionPlanIR`:
- Expands preset modes (`off`, `conservative`, `auto`, `pbc_realistic`, `custom`) into resolved per-tool policies.
- Computes `ring_buffer_slot_count = rollback_depth + 1` (0 when `off`) and `needs_thermal_prealloc` (`true` when `thermal_kick` resolves to `Auto` or `isothermal` is active) so the backend allocates VRAM/host ring slots and thermal noise buffers **once during session creation**.
- Checks lane thermal qualification (FP64 fixed-step Heun support), setting `thermal_kick_qualified` and `thermal_kick_unavailable_reason` (degrading gracefully inside `auto`/`pbc_realistic` presets while failing closed if explicitly forced in `custom`).
- Checks whether the lane supports the stability test, setting `stability_test_qualified` and `stability_test_unavailable_reason`. Where it does not, `thermal_kick` resolves to `Off` with a recorded reason and a preflight advisory, because Stage B needs a $\lambda_{\min} \le 0$ verdict.
- Checks conservative Lyapunov validity (`energy_lyapunov_enabled`, `energy_lyapunov_disabled_reason`) against STT/SOT/`dc_bias_current != 0` and `isothermal`.
- Performs preflight symmetry risk scoring (PBC active, uniform $M_s$ and $K_{u1}$, absent or collinear bias, zero thermal noise, field aligned within $0.5^\circ$ of symmetry/easy axis) and lowers `PreflightAuto` `GrainsPresetIR` / `NucleationSpotIR` directly into `VoronoiParameterFieldIR` / radial `MaterialParameterField` before `ExecutionPlanIR` freeze, recording `preflight_realism_applied` and `preflight_advisories`.

(round-trip-and-failure-semantics)=
### 3.3 Round-Trip, Provenance, and Failure Semantics

- **Requested intent:** `ProblemIR` preserves the exact authored `supervisor.mode` (including `"auto"`, `"conservative"`, `"pbc_realistic"`, `"custom"`), explicit sub-policies, presets, and seeds verbatim across Python DSL, `ProblemIR`, canonical script export (`script_builder/domains/stages.py`), scene import (`direct_problem.py`), and `SceneDocument` round trips. When `supervisor=None`, the `"supervisor"` key is omitted completely.
- **Resolved execution:** Runtime artifacts record resolved mode expansion, regime (`"deterministic_zero_k"`, `"finite_temperature_isothermal"`, or `"non_conservative_spin_torque"`), lane thermal qualification and any auto-preset degradation reason, Lyapunov enablement status, preflight realism fields applied, session Zero-Rebuild counters (`create_count`, `step_device_allocation_count`, `step_fft_plan_creation_count`, `hot_loop_full_vector_h2d_count`, `hot_loop_full_vector_d2h_count`), structured decision events (`hysteresis_supervisor_log.json`, schema `fullmag.hysteresis_supervisor_log.v1` containing `HysteresisSupervisorEvent` entries with `seq`, `timestamp_ms`, `branch_id`, `field_mT`, `step_mT_before`/`after`, `detector`, `action`, `outcome`, `metrics`, `message`, and optional `advisory_payload`), and aggregated counters (`hysteresis_supervisor_summary.json`, schema `fullmag.hysteresis_supervisor_summary.v1`, linked via `hysteresis_execution_provenance.json`). During live out-of-process API runs, workers append each event non-blockingly as one JSON line to `hysteresis_supervisor_live.jsonl` (also mirrored to `FULLMAG_HYSTERESIS_SUPERVISOR_LIVE_JSONL` when configured), served via `GET /v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log`.
- **Outcomes of the saddle detector:** `minimum_certified` (stability test ran and gave the minimum verdict — the only certificate), `saddle_escaped` (a strictly lower state was found and accepted), `saddle_not_escaped` (saddle verdict, but neither Stage A nor Stage B found a lower state; the retained point is known to be unstable), `stability_marginal`, `stability_undetermined` (test ran without a verdict), and `no_escape_found` (stability test unavailable; the search kick found nothing). Event `metrics` carry `lambda_min_apm`, `lambda_residual_apm`, `lambda_tolerance_apm`, `hessian_applications` and `stability_verdict`; the summary carries `stability_test_qualified`, `stability_test_unavailable_reason`, `stability_tests`, `saddles_detected`, `stability_undetermined` and `minima_certified`.
- **Validation errors:** Python constructors and `crates/fullmag-ir` `validate_study_contracts` reject out-of-range `rollback_depth` (outside `1..=4`), non-positive `min_step_mT`/`max_step_mT` or `min_step_mT > max_step_mT`, non-finite thresholds, `grow_factor <= 1`, `shrink_factor` outside `(0, 1)`, `angle_rad` outside $(0, \pi/2]$, non-positive temperatures or durations, `average_window_s > dwell_time_s`, `quench_to_zero_K = False` in Mode 1, invalid enum strings, `scale` outside $(0, 1]$, and `position_frac` outside $[0, 1]^3$.
- **Unsupported combinations:** Planning fails closed without silent GPU-to-CPU fallback on: (1) explicit `ThermalKickPolicy(policy="auto")` or `IsothermalPolicy` on a lane that does not qualify fixed-step FP64 Heun Brown thermal noise (e.g. FP32 GPU or explicit GPU when thermal kernel unavailable); (2) `IsothermalPolicy` combined with a differing positive `problem.temperature` or an explicit `MinimizeStep` in `settle_pipeline`; (3) explicitly forced `perturbation_probe=Auto` or `thermal_kick=Auto` under non-conservative STT/SOT/`dc_bias_current != 0`; (4) `restart_auto` under CAS-pinned API execution is downgraded cleanly to a structured comparison-variant advisory rather than mutating immutable session state.

(discrete-realization)=
## 4. Discrete Realization Across the Four Solver Lanes

All four lanes preserve the **Zero-Rebuild** invariant when `supervisor != Off`: `create_count == 1`, `step_device_allocation_count == 0`, `step_fft_plan_creation_count == 0`, `hot_loop_full_vector_h2d_count == 0`, and `hot_loop_full_vector_d2h_count == 0`. When `supervisor == Off`, literally zero ring buffers, zero thermal pre-allocations, and zero extra checks execute. Rollbacks of rejected candidates never invoke full-vector D2H `copy_m`. The stability test is the exception: between settles it uploads trial states and downloads $\mathbf{H}_{\text{eff}}$ (two round trips of the full vector per Hessian application, outside the time-integration hot loop and without device allocations) and then restores $\mathbf{m}_{\text{base}}$ bit-exactly from the ring slot.

(supervisor-native-ffi-contract)=
### 4.1 FDM GPU (Single-Grid FP32/FP64 and Multilayer)

- **Ring buffer storage:** `fullmag_fdm_backend_supervisor_alloc_ring_v1(handle, slot_count)` pre-allocates $K + 1$ (`slot_count <= 5`) device buffers in matching storage precision (`float` for FP32, `double` for FP64, per-layer buffers for multilayer) once during session setup, accounted under `setup_device_allocation_bytes`. Save (`supervisor_save_slot_v1`) and restore (`supervisor_restore_slot_v1`) perform async D2D `cudaMemcpyAsync` on the solver stream; restore resets BB/integrator history and invalidates cached endpoint/energy state.
- **Perturbation kernel:** Native CUDA kernel `supervisor_perturb_kernel` (`backends/fdm/kernels/supervisor_perturb.cu`) invoked via `fullmag_fdm_backend_supervisor_perturb_v1` runs Philox-4x32-10 + optional PBC low-$k$ spatial modes directly on `d_m` using `(ix, iy, nx, ny)`, skipping `active_mask[j] == 0` and `frozen_spins[j] != 0`, and re-normalizing in native precision.
- **Thermal kick, integrator switch & isothermal toggle:** `fullmag_fdm_backend_supervisor_prepare_thermal_v1` pre-allocates the `thermal_noise` device buffer once at setup (`T = 0`), `fullmag_fdm_backend_set_thermal_v1(handle, temperature_k, thermal_seed)` toggles Brown noise in place (zero kernel launches when $T = 0$), and `fullmag_fdm_backend_set_integrator_v1(handle, integrator)` switches integrators (e.g. to fixed-step `HEUN` for Stage B kick and back to the authored integrator) with zero allocations. Available on FP64 fixed-step Heun lanes; FP32 lanes do not qualify Brown thermal noise (`auto` preset degrades `thermal_kick` to `Off` with provenance; explicit forced `thermal_kick` or `isothermal` fails closed).
- **Stability test:** single-grid FP64 only. `PersistentCudaFdmSession::supervisor_effective_field` evaluates $\mathbf{H}_{\text{eff}}$ of a trial state on the persistent CUDA context through the existing `upload_magnetization`, `refresh_observables` and `copy_h_eff` entry points; the eigen-iteration itself runs on the host. FP32 (roundoff of the finite difference exceeds $\epsilon_\lambda$) and multilayer sessions are unsupported.

### 4.2 FDM CPU

- **Ring buffer storage:** Pre-allocated Rust `Vec<Vec<f64>>` ($K + 1$ slots) allocated once at session creation with zero per-point allocations; save/restore uses contiguous slice `memcpy`.
- **Perturbation:** Rayon parallel CPU implementation using the **bit-identical** Philox-4x32-10 bijection and low-$k$ periodic mode formula as CUDA, strictly skipping inactive and frozen cells.
- **Thermal kick & isothermal toggle:** Direct in-place `temperature_k` and `thermal_seed` update on the persistent CPU workspace under FP64 fixed-step Stratonovich Heun dynamics, reusing the bounded 32 MiB Newell demag kernel cache.
- **Stability test:** FP64 single grid. $\mathbf{H}_{\text{eff}}$ comes from `effective_field_from_vectors_ws` of the reference problem built for the same plan and field.

### 4.3 FEM GPU

- **Ring buffer storage:** `fullmag_fem_backend_supervisor_alloc_ring_v1(handle, slot_count)` pre-allocates $K + 1$ VRAM buffers in `FemGpuState` once at setup; save/restore performs async D2D `cudaMemcpyAsync` while keeping MFEM meshes, exchange/mass operators, hypre AMG preconditioners, cuDSS factorizations, and dormant `gpu_bb_preconditioner` intact (`create_count = 1`).
- **Perturbation kernel:** Native CUDA kernel (`backends/fem/gpu/cuda/kernels/`) invoked via `fullmag_fem_backend_supervisor_perturb_v1` evaluates Philox-4x32-10 + vertex-coordinate (`d_coords`) low-$k$ modes directly on `d_m`, masking non-magnetic airbox and frozen DOFs.
- **Thermal kick, integrator switch & isothermal toggle:** `fullmag_fem_backend_supervisor_prepare_thermal_v1` pre-allocates `thermal_brown`, `nodes_xyz`, and lumped nodal moment weights once at setup; `fullmag_fem_backend_set_thermal_v1` and `fullmag_fem_backend_set_integrator_v1` toggle Brown noise and switch to/from fixed-step `HEUN` in place without rebuilding MFEM/cuDSS state.
- **Stability test:** not supported. The nodal $\mathbf{H}_{\text{eff}}$ of the FEM backends is a recovered field; that it is the lumped-mass gradient of the discrete energy (including the open-boundary demagnetizing term and periodic slave nodes) has not been established, so no verdict is given and no certificate is issued.

### 4.4 FEM CPU

- **Ring buffer storage:** Pre-allocated host `std::vector<double>` ring slots ($K + 1$) inside the persistent native FEM CPU `Context`, retaining MFEM operators and hypre AMG preconditioners (`create_count = 1`).
- **Perturbation & thermal toggle:** C++ Philox-4x32-10 + vertex-coordinate low-$k$ mode perturbation and in-place `fullmag_fem_backend_set_thermal_v1` / `fullmag_fem_backend_set_integrator_v1` on the persistent CPU `Context`, using lumped P1 nodal moment weights $W_j$ (`Tet4`, `Hex8`, mixed conformal meshes).
- **Stability test:** not supported, for the same reason as on FEM GPU.

(implementation-mapping)=
### 4.5 Implementation Mapping and Four-Lane Support Matrix

| Solver | Device | Ring Buffer & Perturbation | $\lambda_{\min}$ stability test (certificate, Stage A descent, Stage B gate) | Thermal Kick / Isothermal | Status |
|---|---|---|---|---|---|
| FDM | CPU | Pre-allocated Rust `CpuHostRingBuffer` (`Vec<Vec<f64>>`) + Rayon `philox4x32_10` / `perturb_grid_slice_rayon` | Yes, FP64 single grid | In-place FP64 fixed-step Heun Brown noise | `implemented_pending_docker_test` |
| FDM | GPU | Pre-allocated CUDA VRAM ring (FP32/FP64 & multilayer) + `supervisor_perturb_kernel` | Yes, FP64 single grid; no for FP32 and multilayer | Pre-allocated `thermal_noise` + in-place `set_thermal_v1` & `set_integrator_v1` (FP64 Heun qualified; FP32 degrades in `auto` / fails closed if forced) | `implemented_pending_docker_test` |
| FEM | CPU | Pre-allocated C++ host ring (`hysteresis_supervisor.cpp`) + vertex-coordinate `supervisor_perturb` | No: search kick only, `no_escape_found`, no Stage B | In-place `fullmag_fem_backend_set_thermal_v1` & `set_integrator_v1` (FP64 Heun, lumped $W_j$) | `implemented_pending_docker_test` |
| FEM | GPU | Pre-allocated CUDA VRAM ring in `FemGpuState` + `fem_supervisor_perturb_kernel` | No: search kick only, `no_escape_found`, no Stage B | Pre-allocated `thermal_brown` + in-place `fullmag_fem_backend_set_thermal_v1` & `set_integrator_v1` (FP64 Heun, lumped $W_j$) | `implemented_pending_docker_test` |

(validation)=
## 5. Validation and Qualification Gates

No runtime parity or GPU performance claim is asserted until executed evidence is recorded from the managed Docker Compose worktree group:

### 5.1 Unit and Contract Gates (Phase 1)
1. **Ring-buffer bit-exactness:** Save/restore round-trip on FDM CPU, FDM GPU (single-grid FP32/FP64 & multilayer), FEM CPU, and FEM GPU restores magnetization bit-identically and clears cached BB/integrator histories.
2. **Mask and frozen-spin invariance:** `supervisor_perturb_v1` and CPU Rayon perturbation leave every inactive cell (`active_mask == 0`), airbox node, and frozen spin (`frozen_spins != 0`) strictly bitwise unchanged, preserve unit norm $\lVert\mathbf{m}'\rVert_2 = 1$ to machine precision, and produce identical Philox-4x32-10 streams on CPU and GPU.
3. **Detector 1–5 state machine & hard budgets:** Deterministic tests verify exact $O(1)$ shifted Zeeman monotonicity detection, in-place escalation preceding `stop_stage`, $K=1,2$ rollback and step halving, stability verdicts of an analytical macrospin/exchange Hessian on both sides of the bifurcation, saddle-escape variational acceptance vs. bit-exact restoration, no `minimum_certified` without a stability test, plateau acceleration clamped to pinned `0.0 mT` and minor-loop turnarounds, non-conservative STT/SOT auto-disablement, and deterministic termination under `SupervisorBudget`.
4. **IR, planner, and Python round-trip:** `ProblemIR` serde omission when `supervisor=None`, preset expansion matrix, preflight lowering of `GrainsPreset` $\to$ `VoronoiParameterFieldIR` and `NucleationSpot` $\to$ radial `MaterialParameterField`, fail-closed `isothermal` and thermal-unqualified errors, and lossless `SceneDocument` $\leftrightarrow$ Python script $\leftrightarrow$ `ProblemIR` round-trip.

### 5.2 Managed GPU Physics Qualification Benchmarks (RTX 4080 SUPER)
1. **Ideal 2D-PBC Uniaxial Stoner-Wohlfarth Film:** Unsupervised $T = 0$ sweep locks on the anti-aligned saddle with artificially inflated $H_c$. With `supervisor="auto"` the easy-axis loop must switch at $\lvert H_c\rvert = H_K$ within the final field step for every seed, with $H_c^+ = \lvert H_c^-\rvert$; no state with $\lvert h\rvert > H_K$ (easy axis) or $\lvert h\rvert < H_K$ (uniform hard-axis state) may carry `minimum_certified`; and the measured $\lambda_{\min}$ must equal $H_K - \lvert h\rvert$ and $\lvert h\rvert - H_K$. Checked by `examples/validation/hysteresis_stability_certificate.py`.

   Managed-run result (2026-12-22, `cuda_fdm`, FP64, RTX 4080 SUPER, $4\,\text{nm}$ cells, truncated periodic images): the measured $\lambda_{\min}$ of every uniform state agrees with theory to better than $10^{-3}\,\text{mT}$. With a $10\,\text{mT}$ initial step, which visits $H_K$ exactly, the last field step on both branches is $99.375 \to 100.0\,\text{mT}$ for three seeds. With a $7\,\text{mT}$ step, which does not, it is $99.75 \to 100.1875\,\text{mT}$ for three seeds and for cells of $20$, $80$, $160$ and $320\,\text{nm}$. No easy-axis run used a thermal kick and no saddle was certified on either axis.

   The CPU lane (`cpu_reference`, $40\,\text{nm}$ cell, no demagnetizing field, seed 1337, $10\,\text{mT}$ initial step) passes the same checks over complete loops on both axes: the measured $\lambda_{\min}$ agrees with theory to better than $10^{-3}\,\text{mT}$, the last easy-axis field step is $99.375 \to 100.0\,\text{mT}$ on the descending and the ascending branch, the hard-axis $m_y$ follows $H/H_K$ within $0.005$, and no saddle is certified. Its preparation settle starts exactly torque-free and converges with reason `torque` after zero steps (`0500`, section 5.7).
2. **Permalloy $500\times 500\times 10\,\text{nm}$ Thin-Film Square:** `supervisor="auto"` shrinks $\Delta H$ around switching ($H_c \approx 6\,\text{mT}$), preserves exact $0.0\,\text{mT}$ remanence, accelerates across $\pm 35\text{..}\pm 80\,\text{mT}$ plateaus, matches the dense 89-point reference $H_c$ and $M_r$ in fewer points and shorter wall time, and verifies `create_count == 1`, `step_device_allocation_count == 0`, `step_fft_plan_creation_count == 0`, `hot_loop_full_vector_h2d_count == 0`, `hot_loop_full_vector_d2h_count == 0`.
3. **Strict GPU fail-closed verification:** Forced GPU with unsupported explicit `isothermal` or `ThermalKickPolicy(policy="auto")` on an unqualified precision fails closed at planning with zero silent CPU fallback.

### 5.3 Phase 2 API v2 and Control Room Gates
- OpenAPI v2 contract check for `GET /v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log` reading both live `hysteresis_supervisor_live.jsonl` and finalized JSON logs.
- Control Room authoring round-trip (`HysteresisStageSpec.tsx`, `StudyStageAuthoringModel.ts`), live Decision Log rendering (`HysteresisSupervisorInspector.tsx`), $M(H)$ event markers, 1-click comparison variant launch, and browser WebGL health verification.

(limitations)=
## 6. Limitations and Deferred Work

- `HysteresisSupervisor` does not compute minimum-energy transition paths or energy barriers; use dedicated Nudged Elastic Band (NEB) methods for barrier heights.
- Only the lowest Hessian mode is computed, and only at states selected by the geometric conditions of Detector 4. A non-uniform state ($\lVert\langle\mathbf{m}\rangle\rVert_2 \le 0.97$) or an easy axis that is not a common uniaxial axis does not trigger the test and therefore carries neither a certificate nor a warning.
- FEM (CPU and GPU), FP32 and multilayer FDM have no stability test. There the supervisor cannot certify minima, and Stage B is disabled.
- The certificate says nothing about how well a settle converged. Just past the bifurcation the energy landscape is flat and the projected-gradient minimizer slows down critically; hard-axis sweeps can then record `non_converged` points for a few millitesla after a correct escape. Near $H_K$ the settle tolerance alone also leaves an error of up to $0.005$ in $m_y$.
- The search for the bifurcation field is bisection of the field step; $\lambda_{\min}(h)$ is recorded but not yet used to predict the zero crossing.
- `restart_auto` is limited to standalone runner execution (`max_restarts = 1`); CAS-pinned API / Control Room sessions remain immutable and surface a 1-click comparison-variant advisory instead.
- Stage B `thermal_kick` and Mode 2 `isothermal` require lanes qualified for FP64 fixed-step Stratonovich Heun Brown thermal noise; FP32 GPU lanes cannot run stochastic Brown fields and either degrade gracefully (under `auto`/`pbc_realistic` presets) or fail closed (when explicitly forced).
- Runtime qualification evidence on CPU and NVIDIA GeForce RTX 4080 SUPER will replace `planned_contract` source-map statuses once Phase 1 and Phase 2 verification completes.

(scientific-bibliography)=
## 7. Scientific Bibliography

1. E. C. Stoner and E. P. Wohlfarth, "A mechanism of magnetic hysteresis in heterogeneous alloys", *Phil. Trans. R. Soc. Lond. A* 240, 599–642 (1948), DOI: `10.1098/rsta.1948.0007`.
2. W. F. Brown, Jr., "Thermal fluctuations of a single-domain particle", *Physical Review* 130, 1677–1686 (1963), DOI: `10.1103/PhysRev.130.1677`.
3. W. F. Brown, Jr., *Micromagnetics*, Interscience Publishers, New York (1963).
4. J. L. García-Palacios and F. J. Lázaro, "Langevin-dynamics study of the dynamical properties of small magnetic particles", *Physical Review B* 58, 14937–14958 (1998), DOI: `10.1103/PhysRevB.58.14937`.
5. A. Hubert and R. Schäfer, *Magnetic Domains*, Springer (1998), DOI: `10.1007/978-3-540-85054-0`.
6. J. K. Salmon, M. A. Moraes, R. O. Dror, and D. E. Shaw, "Parallel random numbers: as easy as 1, 2, 3", *Proceedings of 2011 International Conference for High Performance Computing, Networking, Storage and Analysis (SC '11)*, Article 16 (2011), DOI: `10.1145/2063384.2063405`.
7. L. Exl, S. Bance, F. Reichel, T. Schrefl, H. P. Stimming, and N. J. Mauser, "LaBonte's method revisited: An effective steepest descent method for micromagnetic energy minimization", *Journal of Applied Physics* 115, 17D118 (2014), DOI: `10.1063/1.4862839`.
8. A. Vansteenkiste et al., "The design and verification of MuMax3", *AIP Advances* 4, 107133 (2014), DOI: `10.1063/1.4899186`.
9. E. R. Davidson, "The iterative calculation of a few of the lowest eigenvalues and corresponding eigenvectors of large real-symmetric matrices", *Journal of Computational Physics* 17, 87–94 (1975), DOI: `10.1016/0021-9991(75)90065-0`.

(source-code-index)=
## 8. Source-Code Index

The complete machine-readable mapping of equations, symbols, public parameters, four-lane backend matrix, and landed source symbols is maintained in `0935-hysteresis-supervisor-and-nucleation-control.source-map.json`.

| Claim / Subsystem | Path | Symbol | Responsibility | Evidence Status |
|---|---|---|---|---|
| Hysteresis stage object | `packages/fullmag-py/src/fullmag/model/study.py` | `class Hysteresis` | Public hysteresis stage accepting `supervisor` and lowering to `ProblemIR`. | `python_verified` |
| Public supervisor dataclasses | `packages/fullmag-py/src/fullmag/model/study.py` | `class HysteresisSupervisor` | Top-level Python supervisor policy and preset factory (with `AdaptiveFieldStep`, `SaddleProbe`, `ThermalKickPolicy`, `IsothermalPolicy`, `GrainsPreset`, `NucleationSpot`, `SupervisorBudget`). | `python_verified` |
| Hysteresis stage builder | `packages/fullmag-py/src/fullmag/world.py` | `add_hysteresis_sweep` | Stage-first authoring entrypoint expanding supervisor presets and configurations. | `python_verified` |
| Explicit preflight realism helper | `packages/fullmag-py/src/fullmag/world.py` | `apply_realism` | Lowers `GrainsPreset` and `NucleationSpot` directly onto a magnetic object via `fm.fields.voronoi` / `fm.fields.radial`. | `python_verified` |
| Python supervisor test suite | `packages/fullmag-py/tests/test_hysteresis_supervisor.py` | `class HysteresisSupervisorDslTests` | Python unit tests for presets, validation errors, `apply_realism`, IR serialization, and canonical script round-trip. | `python_verified` |
| Hysteresis IR study variant | `crates/fullmag-ir/src/study.rs` | `StudyIR` | Canonical `ProblemIR` `Hysteresis` variant hosting optional `supervisor`. | `implemented_pending_docker_test` |
| Supervisor ProblemIR schema | `crates/fullmag-ir/src/hysteresis_supervisor.rs` | `HysteresisSupervisorIR` | Canonical `ProblemIR` supervisor schema, enums, validation, and `PlannedHysteresisSupervisorIR`. | `implemented_pending_docker_test` |
| Voronoi grain IR target | `crates/fullmag-ir/src/mtj.rs` | `VoronoiParameterFieldIR` | Existing polycrystalline grain field IR produced by preflight `GrainsPreset` lowering. | `existing_anchor` |
| Study contract validation | `crates/fullmag-ir/src/lib.rs` | `validate_study_contracts` | `ProblemIR` validation entry point rejecting invalid hysteresis supervisor contracts. | `implemented_pending_docker_test` |
| Layer-A auto field estimator | `crates/fullmag-plan/src/hysteresis_auto.rs` | `estimate_hysteresis_auto_field_from_inputs` | Provides $\Delta H_0$ composed with supervisor default adaptive bounds. | `existing_anchor` |
| Supervisor planner resolution & preflight lowering | `crates/fullmag-plan/src/hysteresis_supervisor.rs` | `resolve_and_lower_hysteresis_supervisor` | Preset expansion, thermal lane qualification, Lyapunov gating, symmetry audit, and preflight Voronoi/radial lowering prior to plan freeze. | `implemented_pending_docker_test` |
| FDM CUDA ring-buffer allocation C API | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_supervisor_alloc_ring_v1` | Zero-rebuild setup-time VRAM ring-buffer allocation for single-grid FP32/FP64 and multilayer FDM GPU. | `implemented_pending_docker_test` |
| FDM CUDA Philox + low-$k$ perturbation C API | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_supervisor_perturb_v1` | Dispatches native CUDA Philox-4x32-10 + PBC low-$k$ mode perturbation directly on `d_m`. | `implemented_pending_docker_test` |
| FDM CUDA in-place thermal toggle C API | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_set_thermal_v1` | Zero-allocation runtime Brown noise toggle on pre-allocated `thermal_noise` buffer. | `implemented_pending_docker_test` |
| FDM CUDA in-place integrator switch C API | `backends/fdm/api/c_api.cpp` | `fullmag_fdm_backend_set_integrator_v1` | Zero-allocation runtime integrator switching (e.g. to/from fixed-step `HEUN`). | `implemented_pending_docker_test` |
| FDM CUDA perturbation kernel | `backends/fdm/kernels/supervisor_perturb.cu` | `supervisor_perturb_kernel` | Native CUDA Philox-4x32-10 transverse + low-$k$ periodic kernel skipping inactive/frozen cells. | `implemented_pending_docker_test` |
| FEM ring-buffer allocation C API | `backends/fem/src/api.cpp` | `fullmag_fem_backend_supervisor_alloc_ring_v1` | Zero-rebuild setup-time host/VRAM ring-buffer allocation for native FEM CPU and GPU. | `implemented_pending_docker_test` |
| FEM Philox + low-$k$ perturbation C API | `backends/fem/src/api.cpp` | `fullmag_fem_backend_supervisor_perturb_v1` | Dispatches vertex-coordinate Philox-4x32-10 + low-$k$ perturbation on FEM CPU/GPU. | `implemented_pending_docker_test` |
| FEM in-place thermal toggle C API | `backends/fem/src/api.cpp` | `fullmag_fem_backend_set_thermal_v1` | Zero-allocation runtime Brown noise toggle on pre-allocated `thermal_brown` buffer. | `implemented_pending_docker_test` |
| FEM in-place integrator switch C API | `backends/fem/src/api.cpp` | `fullmag_fem_backend_set_integrator_v1` | Zero-allocation runtime integrator switching for FEM CPU and GPU. | `implemented_pending_docker_test` |
| FEM GPU CUDA perturbation kernel | `backends/fem/gpu/cuda/kernels/supervisor_perturb.cu` | `fem_supervisor_perturb_kernel` | Native CUDA Philox-4x32-10 + vertex-coordinate low-$k$ perturbation kernel for FEM GPU. | `implemented_pending_docker_test` |
| FEM CPU supervisor runtime | `backends/fem/cpu/mfem/runtime/hysteresis_supervisor.cpp` | `supervisor_perturb` | Native C++ host ring-buffer, Philox-4x32-10 + low-$k$ perturbation, and in-place thermal/integrator controls for FEM CPU. | `implemented_pending_docker_test` |
| Persistent 4-lane hysteresis session | `crates/fullmag-runner/src/hysteresis.rs` | `HysteresisBackendSession` | Persistent FDM/FEM CPU/GPU session extended with ring buffer, perturbation, and thermal toggle hooks. | `implemented_pending_docker_test` |
| Hysteresis stage runtime entry | `crates/fullmag-runner/src/hysteresis.rs` | `run_planned_hysteresis_with_live_preview_and_session` | Stage execution loop integrating the online supervisor state machine and Zarr/live logging. | `implemented_pending_docker_test` |
| Positive reference energy scale | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `characteristic_energy_scale_j` | Computes $E_{\text{scale}, i}$ from structural/total energy and magnetic volume moment floor. | `implemented_pending_docker_test` |
| Detector 1 shifted Zeeman monotonicity | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `zeeman_shifted_energy_j` | Exact $O(1)$ shifted energy $E_{\text{tot}}(\mathbf{m}_{i-1}; h_{\text{cand}})$ with zero extra backend evaluations. | `implemented_pending_docker_test` |
| Detector 1 monotonicity check | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `check_energy_monotonicity_violation` | $T = 0$ conservative Lyapunov energy-rise rejection guard. | `implemented_pending_docker_test` |
| Detector 3 overshoot & switching jump | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `check_overshoot_jump` | Evaluates $\Delta m$, relative structural energy jump, and angular jump thresholds. | `implemented_pending_docker_test` |
| Detector 4 anti-aligned saddle check | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `is_anti_aligned_saddle_locked` | Flags anti-aligned uniform low-torque lock-in states for saddle probing. | `implemented_pending_docker_test` |
| Variational $T = 0$ escape acceptance | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `is_variational_escape_accepted` | Enforces strict $E_{\text{probe}} < E_{\text{base}} - \Delta E_{\text{accept}}$ acceptance test. | `implemented_pending_docker_test` |
| Detector 5 flat plateau check | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `is_clean_flat_step` | Evaluates plateau flatness criteria ($\Delta m$, $\chi_{\Delta}$, $\Delta E_{\text{struct}}$) prior to step growth. | `implemented_pending_docker_test` |
| Adaptive branch cursor & milestone pinning | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `AdaptiveBranchCursor` | Advances $\Delta H$ shrink/grow clamped against pinned milestones $\mathcal{H}_{\text{pin}}$ and per-branch budgets. | `implemented_pending_docker_test` |
| FDM CPU host ring buffer | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `CpuHostRingBuffer` | Pre-allocated zero-loop-allocation host ring buffer for FDM CPU rollback and probe scratch. | `implemented_pending_docker_test` |
| CPU Philox-4x32-10 bijection | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `philox4x32_10` | Bit-identical counter-based Philox-4x32-10 generator matching CUDA and C++ backends. | `implemented_pending_docker_test` |
| FDM CPU Rayon perturbation | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `perturb_grid_slice_rayon` | Parallel transverse + PBC low-$k$ mode perturbation respecting active and frozen cell masks. | `implemented_pending_docker_test` |
| Supervisor event & live JSONL recorder | `crates/fullmag-runner/src/hysteresis_supervisor.rs` | `HysteresisSupervisorRecorder` | Emits `hysteresis_supervisor_log.json`, `hysteresis_supervisor_summary.json`, and live `hysteresis_supervisor_live.jsonl`. | `implemented_pending_docker_test` |
| Tangent-space Hessian stability test | `crates/fullmag-runner/src/hysteresis_stability.rs` | `test_tangent_stability` | Matrix-free block Davidson solve for the smallest energy-Hessian eigenvalue and the stability verdict. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| Matrix-free Hessian application | `crates/fullmag-runner/src/hysteresis_stability.rs` | `apply_hessian` | Geodesic central difference of the effective field plus the unit-length curvature term. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| Descent along the unstable mode | `crates/fullmag-runner/src/hysteresis_stability.rs` | `descend_along_mode` | Line minimum of the energy along the geodesic of the lowest eigenvector. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| Runtime lane gate of the stability test | `crates/fullmag-runner/src/hysteresis_stability.rs` | `stability_lane_unsupported_reason` | Names the reason why a resolved plan cannot be certified. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| Planner lane gate of the stability test | `crates/fullmag-plan/src/hysteresis_supervisor.rs` | `assess_stability_test_qualification` | Resolves stability_test_qualified and disables Stage B where no verdict is available. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| CUDA effective field of a trial state | `crates/fullmag-runner/src/fdm/gpu/cuda/execute.rs` | `supervisor_effective_field` | Upload, refresh and download of the effective field on the persistent single-grid CUDA context. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
| Managed stability-certificate validation | `examples/validation/hysteresis_stability_certificate.py` | `check_easy_axis` | Runs the periodic uniaxial cell on both axes and compares verdicts and eigenvalues with Stoner-Wohlfarth theory. | `managed_runtime_verified_fdm_fp64_2026-12-22` |
